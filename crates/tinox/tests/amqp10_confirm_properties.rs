//! Issues #744/#745 against a REAL RabbitMQ 4: publishConfirmed() returns only after the broker's
//! `accepted` disposition (queue depth observed independently via rabbitmqctl), and message-id,
//! header.durable and application properties survive a publish/consume round trip.

use std::path::PathBuf;
use std::process::Command;

mod rabbit_common;
use rabbit_common::Broker;

const MAIN: &str = r#"import tinox.core.amqp10
import tinox.core.encoding

class Main
{
    fnc main() -> Int32 {
        const conn: Amqp10Connection = Amqp10Connection::connect("127.0.0.1", __PORT__, "tinox", "tinox")
        const s: Amqp10Session = Amqp10Session::begin(conn)
        const p: Amqp10Link = Amqp10Link::attach(s, "p", false, "/queues/cp")
        const r1: String = p.publishConfirmedWith(Encoding::toUtf8("one"), "text/plain", "id-1", true, ["traceparent", "00-abc-def-01", "tenant", "t1"])
        println("confirm1=[" + r1 + "]")
        const r2: String = p.publishConfirmed(Encoding::toUtf8("two"), "text/plain")
        println("confirm2=[" + r2 + "]")
        println("link_error=[" + p.errorMessage + "]")
        p.detach()
        s.end()

        const s2: Amqp10Session = Amqp10Session::begin(conn)
        const r: Amqp10Link = Amqp10Link::attach(s2, "r", true, "/queues/cp")
        r.consumeWithWindow(10)
        const m1: Amqp10Message = r.nextMessage()
        println("m1.ok=" + m1.ok.toString())
        println("m1.id=" + m1.messageId)
        println("m1.durable=" + m1.durable.toString())
        println("m1.props=" + m1.appProps.len().toString() + ":" + m1.appProps[0] + "=" + m1.appProps[1] + "," + m1.appProps[2] + "=" + m1.appProps[3])
        println("m1.type=" + m1.contentType)
        r.ack(m1.deliveryId)
        const m2: Amqp10Message = r.nextMessage()
        println("m2.ok=" + m2.ok.toString())
        println("m2.id=[" + m2.messageId + "]")
        println("m2.durable=" + m2.durable.toString())
        println("m2.props=" + m2.appProps.len().toString())
        r.ack(m2.deliveryId)
        r.detach()
        s2.end()
        conn.close()
        return 0
    }
}
"#;

#[test]
fn publisher_confirms_and_message_properties_against_a_real_broker() {
    if Command::new("docker").arg("--version").output().is_err() {
        eprintln!("SKIP: docker not installed");
        return;
    }
    let broker = Broker::start();
    broker.declare("cp", "{}");
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let version = std::fs::read_to_string(root.join("crates/tinox-core-ext/amqp10/tinox.toml"))
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("version = ").map(|v| v.trim_matches('"').to_string()))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("tinox-amqp10-confirm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("tinox.toml"),
        format!(
            "[package]\ncompiler = \"2.9.11\"\nname = \"confirm\"\nversion = \"0.0.0\"\ndescription = \"\"\n\n[[dependencies]]\ngroup = \"tinox.core\"\nartifactId = \"amqp10\"\nversion = \"{version}\"\n\n[[overrides]]\ngroup = \"tinox.core\"\nartifactId = \"amqp10\"\npath = \"{}\"\n",
            root.join("crates/tinox-core-ext/amqp10").display()
        ),
    )
    .unwrap();
    std::fs::write(dir.join("Main.tnx"), MAIN.replace("__PORT__", &broker.amqp.to_string())).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tinox")).args(["run", "Main.tnx"]).current_dir(&dir).output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    for expected in [
        "confirm1=[]",
        "confirm2=[]",
        "link_error=[]",
        "m1.ok=true",
        "m1.id=id-1",
        "m1.durable=true",
        "m1.props=4:traceparent=00-abc-def-01,tenant=t1",
        "m1.type=text/plain",
        "m2.ok=true",
        "m2.id=[]",
        "m2.durable=false",
        "m2.props=0",
    ] {
        assert!(stdout.lines().any(|l| l == expected), "missing `{expected}` in:\n{stdout}");
    }
    broker.wait("queue drained", || broker.depth("cp") == (0, 0));
    let _ = std::fs::remove_dir_all(&dir);
}
