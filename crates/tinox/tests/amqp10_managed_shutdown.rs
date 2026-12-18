//! #792: two managed `@Amqp10Consumer`s against a real RabbitMQ (AMQP 1.0). Each first consumes
//! and settles a message on its own queue; then, idle in the blocking receive, the service gets
//! SIGTERM and must stop cleanly: the cancelled receive returns without a message, and the
//! connection is closed. Repeated, because the 0-9-1 crash this mirrors (#676) was intermittent.
//! Queue depths are observed independently through the broker.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

mod rabbit_common;
use rabbit_common::Broker;

const CONSUMER: &str = r#"import tinox.core.amqp10

@Amqp10Consumer("127.0.0.1", PORT, "tinox", "tinox", "/queues/QUEUE")
class NAME
{
    @OnMessage
    fn onMessage(msg: Amqp10Message) -> Nothing
    {
        var text: String = ""
        for i in 0..msg.body.len() {
            text = text + fromCharCode(msg.body[i])
        }
        println("NAME handled " + text)
    }
}
"#;

const MAIN: &str = r#"import Left
import Right

@Service(8000, 4000)
class Main
{
    fnc main() -> Int32
    {
        while (!serviceIsReady())
        {
            sleep(20)
        }
        println("READY")
        serviceAwaitShutdown()
        return 0
    }
}
"#;

#[test]
fn two_idle_amqp10_consumers_stop_cleanly_on_sigterm() {
    if Command::new("docker").arg("--version").output().is_err() {
        eprintln!("SKIP amqp10 managed shutdown (docker not installed)");
        return;
    }
    let broker = Broker::start();
    broker.declare("left10", "{}");
    broker.declare("right10", "{}");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let dir = std::env::temp_dir().join(format!("tinox-amqp10-shutdown-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let version = std::fs::read_to_string(root.join("crates/tinox-core-ext/amqp10/tinox.toml"))
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("version = ").map(|v| v.trim_matches('"').to_string()))
        .unwrap();
    std::fs::write(
        dir.join("tinox.toml"),
        format!(
            "[package]\ncompiler = \"{}\"\nname = \"shutdown10\"\nversion = \"0.0.0\"\ndescription = \"\"\n\n[[dependencies]]\ngroup = \"tinox.core\"\nartifactId = \"amqp10\"\nversion = \"{version}\"\n\n[[overrides]]\ngroup = \"tinox.core\"\nartifactId = \"amqp10\"\npath = \"{}\"\n",
            env!("CARGO_PKG_VERSION"),
            root.join("crates/tinox-core-ext/amqp10").display()
        ),
    )
    .unwrap();
    let port = broker.amqp.to_string();
    for (name, queue) in [("Left", "left10"), ("Right", "right10")] {
        let source = CONSUMER.replace("PORT", &port).replace("QUEUE", queue).replace("NAME", name);
        std::fs::write(dir.join(format!("{name}.tnx")), source).unwrap();
    }
    std::fs::write(dir.join("Main.tnx"), MAIN).unwrap();
    let tinox = env!("CARGO_BIN_EXE_tinox");
    let install = Command::new(tinox).arg("install").current_dir(&dir).output().unwrap();
    assert!(install.status.success(), "{}", String::from_utf8_lossy(&install.stderr));
    let build = Command::new(tinox).args(["build", "Main.tnx", "-o", "app"]).current_dir(&dir).output().unwrap();
    assert!(build.status.success(), "build failed:\n{}", String::from_utf8_lossy(&build.stderr));

    let mut statuses = Vec::new();
    for round in 0..10 {
        let mut child = Command::new(dir.join("app")).current_dir(&dir).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut next_line = |what: &str| -> String {
            let deadline = Instant::now() + Duration::from_secs(20);
            while Instant::now() < deadline {
                match lines.next() {
                    Some(Ok(l)) if l.starts_with(what) => return l,
                    Some(Ok(_)) => continue,
                    _ => break,
                }
            }
            panic!("round {round}: no line starting with {what:?}");
        };
        next_line("READY");
        // Both consumers deliver and settle: each message reaches its own handler once, and both
        // queues end with nothing ready and nothing unacknowledged.
        broker.publish("left10", &format!("l{round}"), &format!("ml-{round}"));
        broker.publish("right10", &format!("r{round}"), &format!("mr-{round}"));
        let mut handled = [next_line(""), String::new()];
        while !handled[0].contains("handled") {
            handled[0] = next_line("");
        }
        handled[1] = next_line("");
        while !handled[1].contains("handled") {
            handled[1] = next_line("");
        }
        handled.sort();
        assert_eq!(handled, [format!("Left handled l{round}"), format!("Right handled r{round}")], "round {round}");
        broker.wait("both queues settled", || broker.depth("left10") == (0, 0) && broker.depth("right10") == (0, 0));
        std::thread::sleep(Duration::from_millis(300));
        Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap();
        let start = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().unwrap() {
                break s;
            }
            assert!(start.elapsed() < Duration::from_secs(15), "round {round}: no exit after SIGTERM");
            std::thread::sleep(Duration::from_millis(20));
        };
        statuses.push(status.code());
    }
    // Signal termination (-11 on SIGSEGV) shows up as `None` here; a clean stop has an exit code.
    assert!(statuses.iter().all(|c| matches!(c, Some(0))), "exit codes after SIGTERM: {statuses:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
