//! #791 / Bug 559: `@WebsocketEndpoint` callbacks across a connection's whole life, driven by an
//! independent client (the Python `websockets` library). Two endpoints in one program: one with a
//! fresh instance per connection, one `@ApplicationComponent` singleton. Covered: open, message,
//! close, a throwing callback, an abrupt client disconnect, and service shutdown with active
//! connections. Every connection must see exactly one `@OnClose`.
#![cfg(unix)]

use std::fs;
use std::io::Read;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const PER_CONNECTION: &str = r#"import tinox.core.websocket

@WebsocketEndpoint("/own", PORT_A)
class PerConnection
{
    var count: Int64

    @OnOpen
    fn onOpen(conn: Int64) -> Nothing
    {
        println("own open")
    }

    @OnMessage
    fn onMessage(conn: Int64, msg: String) -> Nothing
    {
        if (msg == "boom") { throw "own handler failed" }
        this.count = this.count + 1
        Ws::sendText(conn, "own " + this.count.toString() + " " + msg)
    }

    @OnClose
    fn onClose(conn: Int64) -> Nothing
    {
        println("own close " + this.count.toString())
    }
}
"#;

const SHARED: &str = r#"import tinox.core.websocket

@ApplicationComponent
@WebsocketEndpoint("/shared", PORT_B)
class Shared
{
    private var count: Int64

    @OnMessage
    @Synchronized
    fn onMessage(conn: Int64, msg: String) -> Nothing
    {
        this.count = this.count + 1
        Ws::sendText(conn, "shared " + this.count.toString())
    }

    @OnClose
    fn onClose(conn: Int64) -> Nothing
    {
        println("shared close")
    }
}
"#;

const UNMANAGED_MAIN: &str = "import PerConnection\nimport Shared\n\nclass Main\n{\n    fnc main() -> Int32\n    {\n        println(\"READY\")\n        return 0\n    }\n}\n";

const MANAGED_MAIN: &str = "import PerConnection\nimport Shared\n\n@Service(8000, 4000)\nclass Main\n{\n    fnc main() -> Int32\n    {\n        while (!serviceIsReady())\n        {\n            sleep(20)\n        }\n        println(\"READY\")\n        serviceAwaitShutdown()\n        return 0\n    }\n}\n";

// Prints one line per observation; `close <code>` is the close code the server sent (None when the
// TCP connection ended without a close frame).
const UNMANAGED_CLIENT: &str = r#"
import asyncio, sys, websockets
A, B = sys.argv[1], sys.argv[2]

async def closed(ws):
    try:
        await asyncio.wait_for(ws.recv(), 5)
        return "open"
    except websockets.ConnectionClosed as e:
        return "close %s" % (e.rcvd.code if e.rcvd else None)

async def main():
    async with websockets.connect("ws://127.0.0.1:%s/own" % A) as a1, websockets.connect("ws://127.0.0.1:%s/own" % A) as a2:
        for ws, m in [(a1, "x"), (a1, "y"), (a2, "z")]:
            await ws.send(m)
            print(await ws.recv())
    async with websockets.connect("ws://127.0.0.1:%s/shared" % B) as b1, websockets.connect("ws://127.0.0.1:%s/shared" % B) as b2:
        for ws in [b1, b2, b1]:
            await ws.send("m")
            print(await ws.recv())
    bystander = await websockets.connect("ws://127.0.0.1:%s/own" % A)
    failing = await websockets.connect("ws://127.0.0.1:%s/own" % A)
    await failing.send("ok")
    print(await failing.recv())
    await failing.send("boom")
    print("failing", await closed(failing))
    await bystander.send("after")
    print(await bystander.recv())
    await bystander.close()
    reader, writer = await asyncio.open_connection("127.0.0.1", int(A))
    writer.write(b"GET /own HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n")
    await writer.drain()
    print((await reader.readuntil(b"\r\n\r\n")).split(b"\r\n")[0].decode())
    writer.transport.abort()
    async with websockets.connect("ws://127.0.0.1:%s/own" % A) as fresh:
        await fresh.send("again")
        print(await fresh.recv())
    await asyncio.sleep(0.5)

asyncio.run(main())
"#;

// Holds connections open, reports READY-to-signal, then waits for the server's close frames.
const MANAGED_CLIENT: &str = r#"
import asyncio, sys, websockets
A, B, mode = sys.argv[1], sys.argv[2], sys.argv[3]

async def closed(ws):
    try:
        await asyncio.wait_for(ws.recv(), 10)
        return "open"
    except websockets.ConnectionClosed as e:
        return "close %s" % (e.rcvd.code if e.rcvd else None)

async def main():
    own = await websockets.connect("ws://127.0.0.1:%s/own" % A)
    shared = await websockets.connect("ws://127.0.0.1:%s/shared" % B)
    await own.send("x")
    print(await own.recv())
    await shared.send("m")
    print(await shared.recv())
    if mode == "fail":
        failing = await websockets.connect("ws://127.0.0.1:%s/own" % A)
        await failing.send("boom")
        print("failing", await closed(failing))
    else:
        print("HOLDING", flush=True)
    print("own", await closed(own))
    print("shared", await closed(shared))

asyncio.run(main())
"#;

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn has_websockets() -> bool {
    Command::new("python3").args(["-I", "-c", "import websockets"]).status().is_ok_and(|s| s.success())
}

fn build(name: &str, main: &str) -> (Project, PathBuf, u16, u16) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let dir = std::env::temp_dir().join(format!("tinox-ws-lifecycle-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let version = fs::read_to_string(root.join("crates/tinox-core-ext/websocket/tinox.toml"))
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("version = ").map(|v| v.trim_matches('"').to_string()))
        .unwrap();
    fs::write(
        dir.join("tinox.toml"),
        format!(
            "[package]\ncompiler = \"{}\"\nname = \"wslife\"\nversion = \"0.0.0\"\ndescription = \"\"\n\n[[dependencies]]\ngroup = \"tinox.core\"\nartifactId = \"websocket\"\nversion = \"{version}\"\n\n[[overrides]]\ngroup = \"tinox.core\"\nartifactId = \"websocket\"\npath = \"{}\"\n",
            env!("CARGO_PKG_VERSION"),
            root.join("crates/tinox-core-ext/websocket").display()
        ),
    )
    .unwrap();
    let (a, b) = (free_port(), free_port());
    fs::write(dir.join("PerConnection.tnx"), PER_CONNECTION.replace("PORT_A", &a.to_string())).unwrap();
    fs::write(dir.join("Shared.tnx"), SHARED.replace("PORT_B", &b.to_string())).unwrap();
    fs::write(dir.join("Main.tnx"), main).unwrap();
    let tinox = env!("CARGO_BIN_EXE_tinox");
    let install = Command::new(tinox).arg("install").current_dir(&dir).output().unwrap();
    assert!(install.status.success(), "{}", String::from_utf8_lossy(&install.stderr));
    let exe = dir.join("app");
    let build = Command::new(tinox).args(["build", "Main.tnx", "-o"]).arg(&exe).current_dir(&dir).output().unwrap();
    assert!(build.status.success(), "build failed:\n{}", String::from_utf8_lossy(&build.stderr));
    (Project(dir), exe, a, b)
}

fn start(exe: &Path, dir: &Path) -> Child {
    let child = Command::new(exe)
        .current_dir(dir)
        .stdout(Stdio::from(fs::File::create(dir.join("server.out")).unwrap()))
        .stderr(Stdio::from(fs::File::create(dir.join("server.err")).unwrap()))
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !fs::read_to_string(dir.join("server.out")).unwrap_or_default().contains("READY") {
        assert!(Instant::now() < deadline, "server never reported READY");
        std::thread::sleep(Duration::from_millis(20));
    }
    child
}

fn client(script: &str, args: &[String]) -> Child {
    Command::new("python3").args(["-I", "-c", script]).args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
}

fn finish(mut c: Child) -> Vec<String> {
    let status = c.wait().unwrap();
    let mut out = String::new();
    c.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    let mut err = String::new();
    c.stderr.take().unwrap().read_to_string(&mut err).unwrap();
    assert!(status.success(), "client failed:\n{out}\n{err}");
    out.lines().map(str::to_owned).collect()
}

fn wait_exit(child: &mut Child, within: Duration) -> Option<i32> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code();
        }
        assert!(start.elapsed() < within, "server did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn callback_lines(dir: &Path) -> Vec<String> {
    let out = fs::read_to_string(dir.join("server.out")).unwrap();
    out.lines().filter(|l| l.starts_with("own ") || l.starts_with("shared ")).map(str::to_owned).collect()
}

fn count(lines: &[String], prefix: &str) -> usize {
    lines.iter().filter(|l| l.starts_with(prefix)).count()
}

#[test]
fn unmanaged_endpoints_isolate_instances_failures_and_cleanup() {
    if !has_websockets() {
        eprintln!("SKIP ws endpoint lifecycle (python3 websockets missing)");
        return;
    }
    let (project, exe, a, b) = build("unmanaged", UNMANAGED_MAIN);
    let mut server = start(&exe, &project.0);
    let seen = finish(client(UNMANAGED_CLIENT, &[a.to_string(), b.to_string()]));
    let _ = server.kill();
    let _ = server.wait();
    assert_eq!(
        seen,
        [
            // A fresh instance per connection: each connection counts from 1.
            "own 1 x", "own 2 y", "own 1 z",
            // One shared singleton: the count runs across connections.
            "shared 1", "shared 2", "shared 3",
            // A throwing handler ends only its own connection, with close code 1011.
            "own 1 ok", "failing close 1011", "own 1 after",
            "HTTP/1.1 101 Switching Protocols",
            "own 1 again",
        ],
    );
    let lines = callback_lines(&project.0);
    // own: a1, a2, bystander, failing, abrupt, fresh; shared: b1, b2.
    assert_eq!(count(&lines, "own open"), 6, "{lines:?}");
    assert_eq!(count(&lines, "own close"), 6, "one cleanup per connection: {lines:?}");
    assert_eq!(count(&lines, "shared close"), 2, "{lines:?}");
    let err = fs::read_to_string(project.0.join("server.err")).unwrap();
    assert_eq!(err.matches("PerConnection.onMessage (@OnMessage) failed: own handler failed").count(), 1, "{err}");
}

#[test]
fn managed_endpoints_close_active_connections_once_on_shutdown_and_failure() {
    if !has_websockets() {
        eprintln!("SKIP ws endpoint lifecycle (python3 websockets missing)");
        return;
    }
    let (project, exe, a, b) = build("managed", MANAGED_MAIN);

    // SIGTERM with active connections on both endpoints: each gets 1001 and one @OnClose.
    for round in 0..3 {
        let mut server = start(&exe, &project.0);
        let c = client(MANAGED_CLIENT, &[a.to_string(), b.to_string(), "hold".into()]);
        let deadline = Instant::now() + Duration::from_secs(20);
        while count(&callback_lines(&project.0), "own open") < 1 {
            assert!(Instant::now() < deadline, "round {round}: no connection");
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(500));
        Command::new("kill").args(["-TERM", &server.id().to_string()]).status().unwrap();
        assert_eq!(wait_exit(&mut server, Duration::from_secs(15)), Some(0), "round {round}");
        let seen = finish(c);
        assert_eq!(seen, ["own 1 x", "shared 1", "HOLDING", "own close 1001", "shared close 1001"], "round {round}");
        let lines = callback_lines(&project.0);
        assert_eq!((count(&lines, "own close"), count(&lines, "shared close")), (1, 1), "round {round}: {lines:?}");
    }

    // A throwing callback fails the managed service (fail-fast): exit 1 with the reason, and every
    // connection still gets exactly one @OnClose.
    let mut server = start(&exe, &project.0);
    let seen = finish(client(MANAGED_CLIENT, &[a.to_string(), b.to_string(), "fail".into()]));
    assert_eq!(wait_exit(&mut server, Duration::from_secs(15)), Some(1));
    assert_eq!(seen, ["own 1 x", "shared 1", "failing close 1001", "own close 1001", "shared close 1001"]);
    let lines = callback_lines(&project.0);
    assert_eq!((count(&lines, "own open"), count(&lines, "own close"), count(&lines, "shared close")), (2, 2, 1), "{lines:?}");
    let err = fs::read_to_string(project.0.join("server.err")).unwrap();
    assert!(err.contains("service failed: WebSocket callback failed: own handler failed"), "{err}");
}
