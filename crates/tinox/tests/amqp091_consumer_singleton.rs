//! An `@Amqp091Consumer` that is an `@ApplicationComponent` runs on the shared singleton, so its
//! `@Inject` fields are wired (they used to stay null: the generated loop allocated a bare object).
//! Against a real RabbitMQ; the proof is that the injected component's field survives two messages.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

mod rabbit_common;
use rabbit_common::Broker;

const SINK: &str = r#"@ApplicationComponent
@Synchronized
class Sink
{
    private var total: Int64 = 0

    fn add() -> Int64
    {
        this.total = this.total + 1
        return this.total
    }
}
"#;

const CONSUMER: &str = r#"import tinox.core.amqp091
import Sink

@ApplicationComponent
@Amqp091Consumer("127.0.0.1", PORT, "/", "tinox", "tinox", "tasks")
class Tasks
{
    @Inject var sink: Sink

    @OnMessage
    fn onMessage(msg: AmqpMessage091) -> Nothing
    {
        println("handled total=" + this.sink.add().toString())
    }
}
"#;

const MAIN: &str = r#"import Tasks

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
fn consumer_component_gets_its_injected_dependencies() {
    if Command::new("docker").arg("--version").output().is_err() {
        eprintln!("SKIP amqp091 consumer singleton (docker not installed)");
        return;
    }
    let broker = Broker::start();
    broker.declare("tasks", "{}");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let dir = std::env::temp_dir().join(format!("tinox-amqp-singleton-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let version = std::fs::read_to_string(root.join("crates/tinox-core-ext/amqp091/tinox.toml"))
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("version = ").map(|v| v.trim_matches('"').to_string()))
        .unwrap();
    std::fs::write(
        dir.join("tinox.toml"),
        format!(
            "[package]\ncompiler = \"{}\"\nname = \"singleton\"\nversion = \"0.0.0\"\ndescription = \"\"\n\n[[dependencies]]\ngroup = \"tinox.core\"\nartifactId = \"amqp091\"\nversion = \"{version}\"\n\n[[overrides]]\ngroup = \"tinox.core\"\nartifactId = \"amqp091\"\npath = \"{}\"\n",
            env!("CARGO_PKG_VERSION"),
            root.join("crates/tinox-core-ext/amqp091").display()
        ),
    )
    .unwrap();
    std::fs::write(dir.join("Sink.tnx"), SINK).unwrap();
    std::fs::write(dir.join("Tasks.tnx"), CONSUMER.replace("PORT", &broker.amqp.to_string())).unwrap();
    std::fs::write(dir.join("Main.tnx"), MAIN).unwrap();
    let tinox = env!("CARGO_BIN_EXE_tinox");
    let install = Command::new(tinox).arg("install").current_dir(&dir).output().unwrap();
    assert!(install.status.success(), "{}", String::from_utf8_lossy(&install.stderr));
    let build = Command::new(tinox).args(["build", "Main.tnx", "-o", "app"]).current_dir(&dir).output().unwrap();
    assert!(build.status.success(), "build failed:\n{}", String::from_utf8_lossy(&build.stderr));

    let mut child = Command::new(dir.join("app")).current_dir(&dir).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut ready = false;
    while Instant::now() < deadline {
        match lines.next() {
            Some(Ok(l)) if l == "READY" => {
                ready = true;
                break;
            }
            Some(Ok(_)) => continue,
            _ => break,
        }
    }
    assert!(ready, "the service never reported READY");
    broker.publish("tasks", "first", "m-1");
    broker.publish("tasks", "second", "m-2");
    let mut seen = Vec::new();
    while Instant::now() < deadline + Duration::from_secs(20) {
        match lines.next() {
            Some(Ok(l)) if l.starts_with("handled") => {
                seen.push(l);
                if seen.len() == 2 {
                    break;
                }
            }
            Some(Ok(_)) => continue,
            _ => break,
        }
    }
    Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap();
    let _ = child.wait();
    assert_eq!(seen, vec!["handled total=1".to_string(), "handled total=2".to_string()], "the injected component must keep its state");
    let _ = std::fs::remove_dir_all(&dir);
}
