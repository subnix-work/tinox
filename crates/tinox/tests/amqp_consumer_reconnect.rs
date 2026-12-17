//! Bug 523: annotated AMQP consumers (0-9-1 and 1.0) must survive the broker dropping the
//! connection. Before the fix the 0-9-1 consumer silently blocked forever and the 1.0 consumer
//! busy-looped, both with zero consumers on the broker. Against a REAL RabbitMQ, observed
//! independently through rabbitmqctl: a broker-initiated close, a full broker application restart
//! and a shutdown while the broker is down.
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

mod rabbit_common;
use rabbit_common::Broker;

const V091: &str = r#"import tinox.core.amqp091

@Amqp091Consumer("127.0.0.1", PORT, "/", "tinox", "tinox", "r091")
class Consumer091
{
    @OnMessage
    fn onMessage(msg: AmqpMessage091) -> Nothing
    {
        println("handled 091 " + msg.messageId)
    }
}
"#;

const V10: &str = r#"import tinox.core.amqp10

@Amqp10Consumer("127.0.0.1", PORT, "tinox", "tinox", "/queues/r10")
class Consumer10
{
    @OnMessage
    fn onMessage(msg: Amqp10Message) -> Nothing
    {
        var text: String = ""
        for i in 0..msg.body.len() {
            text = text + fromCharCode(msg.body[i])
        }
        println("handled 10 " + text)
    }
}
"#;

const MAIN: &str = "import Consumer091\nimport Consumer10\n\n@Service(8000, 4000)\nclass Main\n{\n    fnc main() -> Int32\n    {\n        serviceAwaitShutdown()\n        return 0\n    }\n}\n";

struct App {
    child: Child,
    dir: PathBuf,
}
impl App {
    fn start(dir: &Path) -> App {
        let out = std::fs::File::create(dir.join("out.log")).unwrap();
        let err = std::fs::File::create(dir.join("err.log")).unwrap();
        let child = Command::new(dir.join("app")).current_dir(dir).stdout(out).stderr(err).spawn().unwrap();
        App { child, dir: dir.to_path_buf() }
    }
    fn out(&self) -> String {
        std::fs::read_to_string(self.dir.join("out.log")).unwrap_or_default()
    }
    fn err(&self) -> String {
        std::fs::read_to_string(self.dir.join("err.log")).unwrap_or_default()
    }
    fn report(&self) -> String {
        format!("--- stdout\n{}\n--- stderr\n{}", self.out(), self.err())
    }
}
impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn version(root: &Path, module: &str) -> String {
    std::fs::read_to_string(root.join(format!("crates/tinox-core-ext/{module}/tinox.toml")))
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("version = ").map(|v| v.trim_matches('"').to_string()))
        .unwrap()
}

fn build(broker: &Broker) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let dir = std::env::temp_dir().join(format!("tinox-amqp-reconnect-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut manifest = "[package]\ncompiler = \"2.9.11\"\nname = \"reconnect\"\nversion = \"0.0.0\"\ndescription = \"\"\n\n[startup]\nbanner = false\n".to_string();
    for module in ["amqp091", "amqp10"] {
        manifest.push_str(&format!(
            "\n[[dependencies]]\ngroup = \"tinox.core\"\nartifactId = \"{module}\"\nversion = \"{}\"\n\n[[overrides]]\ngroup = \"tinox.core\"\nartifactId = \"{module}\"\npath = \"{}\"\n",
            version(&root, module),
            root.join("crates/tinox-core-ext").join(module).display()
        ));
    }
    std::fs::write(dir.join("tinox.toml"), manifest).unwrap();
    let port = broker.amqp.to_string();
    std::fs::write(dir.join("Consumer091.tnx"), V091.replace("PORT", &port)).unwrap();
    std::fs::write(dir.join("Consumer10.tnx"), V10.replace("PORT", &port)).unwrap();
    std::fs::write(dir.join("Main.tnx"), MAIN).unwrap();
    let tinox = env!("CARGO_BIN_EXE_tinox");
    let install = Command::new(tinox).arg("install").current_dir(&dir).output().unwrap();
    assert!(install.status.success(), "{}", String::from_utf8_lossy(&install.stderr));
    let build = Command::new(tinox).args(["build", "Main.tnx", "-o", "app"]).current_dir(&dir).stdout(Stdio::null()).output().unwrap();
    assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));
    dir
}

/// Publishes `id` to both queues and waits until both consumers handled it.
fn round_trip(broker: &Broker, app: &App, id: &str) {
    broker.publish("r091", id, id);
    broker.publish("r10", id, id);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !(app.out().contains(&format!("handled 091 {id}\n")) && app.out().contains(&format!("handled 10 {id}\n"))) {
        assert!(Instant::now() < deadline, "{id} not handled by both consumers\n{}", app.report());
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(broker.depth("r091"), (0, 0), "{}", app.report());
    assert_eq!(broker.depth("r10"), (0, 0), "{}", app.report());
}

fn wait_consumers(broker: &Broker, app: &App) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !(broker.consumers("r091") == 1 && broker.consumers("r10") == 1) {
        assert!(Instant::now() < deadline, "consumers did not re-attach\n{}", app.report());
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn annotated_consumers_reconnect_after_the_broker_drops_them() {
    if Command::new("docker").arg("--version").output().is_err() {
        assert!(std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true"), "docker required in CI");
        eprintln!("SKIP amqp consumer reconnect (docker not installed)");
        return;
    }
    let broker = Broker::start();
    broker.declare("r091", "{}");
    broker.declare("r10", "{}");
    let dir = build(&broker);
    let mut app = App::start(&dir);
    wait_consumers(&broker, &app);
    round_trip(&broker, &app, "m1");

    // A broker-initiated connection.close.
    let out = Command::new("docker").args(["exec", &broker.name, "rabbitmqctl", "close_all_connections", "test"]).output().unwrap();
    assert!(out.status.success());
    wait_consumers(&broker, &app);
    round_trip(&broker, &app, "m2");

    // A full broker application restart: the consumers wait with backoff while it is down.
    broker.stop_app();
    std::thread::sleep(Duration::from_secs(2));
    broker.start_app();
    wait_consumers(&broker, &app);
    round_trip(&broker, &app, "m3");
    let err = app.err();
    assert!(err.contains("AMQP consumer Consumer091 (queue r091)") && err.contains("reconnecting"), "{}", app.report());
    assert!(err.contains("AMQP consumer Consumer10 (address /queues/r10)") && err.contains("broker unreachable"), "{}", app.report());
    // Not a busy loop: the process is idle again.
    let fds = std::fs::read_dir(format!("/proc/{}/fd", app.child.id())).unwrap().count();
    assert!(fds < 16, "file descriptors leak across reconnects: {fds}\n{}", app.report());

    // Shutdown while the broker is down: the backoff must not delay it.
    broker.stop_app();
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.err().matches("broker unreachable").count() < 4 {
        assert!(Instant::now() < deadline, "no reconnect attempts while down\n{}", app.report());
        std::thread::sleep(Duration::from_millis(100));
    }
    let stop = Instant::now();
    unsafe { libc_kill(app.child.id() as i32, 15) };
    let status = loop {
        if let Some(status) = app.child.try_wait().unwrap() {
            break status;
        }
        assert!(stop.elapsed() < Duration::from_secs(5), "shutdown delayed while reconnecting\n{}", app.report());
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status:?}\n{}", app.report());
    broker.start_app();
    let _ = std::fs::remove_dir_all(&dir);
}

extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}
