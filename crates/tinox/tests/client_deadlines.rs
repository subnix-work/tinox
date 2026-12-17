//! Issue #808: deadline and cancellation contracts of the network clients (docs/network-deadlines.md).
//!
//! `tests/fixtures/client_deadlines` runs every client stage against controlled delayed peers: a
//! connect that never completes, a handshake peer that never answers, and a WebSocket peer that stops
//! reading. Each stage must stop at a 150 ms task deadline and release its socket. Then the same
//! clients must complete an exchange with independent servers: a Python WebSocket echo server, Python's
//! http.server and, when docker is available, a real RabbitMQ for AMQP 0-9-1 and 1.0. 40 rounds run in
//! one process, and the open descriptor count must not grow beyond the known WebSocket leak (Bug 540).
mod rabbit_common;

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn package_version(module: &str) -> String {
    std::fs::read_to_string(root().join(format!("crates/tinox-core-ext/{module}/tinox.toml")))
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("version = ").map(|v| v.trim_matches('"').to_string()))
        .unwrap()
}

struct Peers(Child);

impl Drop for Peers {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn clients_stop_at_task_deadlines_release_sockets_and_recover() {
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("SKIP client deadlines (python3 not installed)");
        return;
    }
    let tinox = env!("CARGO_BIN_EXE_tinox");
    let dir = std::env::temp_dir().join(format!("tinox-client-deadlines-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let fixture = root().join("tests/fixtures/client_deadlines");
    std::fs::copy(fixture.join("src/Main.tnx"), dir.join("src/Main.tnx")).unwrap();
    let mut manifest = format!("[package]\ncompiler = \"{}\"\nname = \"deadlines\"\nversion = \"0.0.0\"\ndescription = \"\"\n\n[analysis]\nlevel = \"off\"\n", env!("CARGO_PKG_VERSION"));
    for module in ["websocket", "amqp091", "amqp10", "http"] {
        manifest += &format!(
            "\n[[dependencies]]\ngroup = \"tinox.core\"\nartifactId = \"{module}\"\nversion = \"{}\"\n\n[[overrides]]\ngroup = \"tinox.core\"\nartifactId = \"{module}\"\npath = \"{}\"\n",
            package_version(module),
            root().join("crates/tinox-core-ext").join(module).display()
        );
    }
    std::fs::write(dir.join("tinox.toml"), manifest).unwrap();
    let install = Command::new(tinox).arg("install").current_dir(&dir).output().unwrap();
    assert!(install.status.success(), "{}", String::from_utf8_lossy(&install.stderr));
    let build = Command::new(tinox).args(["build", "src/Main.tnx", "-o", "deadlines"]).current_dir(&dir).output().unwrap();
    assert!(build.status.success(), "{}{}", String::from_utf8_lossy(&build.stdout), String::from_utf8_lossy(&build.stderr));

    let mut child = Command::new("python3").arg(fixture.join("peers.py")).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let _peers = Peers(child);
    let ports: Vec<&str> = line.split_whitespace().collect();
    assert_eq!(ports.len(), 5, "peer ports: {line:?}");

    let broker = if Command::new("docker").arg("version").output().is_ok_and(|o| o.status.success()) {
        Some(rabbit_common::Broker::start())
    } else {
        eprintln!("NOTE client deadlines: docker not installed, AMQP broker exchanges skipped (loopback cases still run)");
        None
    };
    let broker_port = broker.as_ref().map_or(0, |b| b.amqp);
    let out = Command::new(dir.join("deadlines"))
        .envs([
            ("PORT_BLACKHOLE", ports[0]),
            ("PORT_SILENT", ports[1]),
            ("PORT_DEAF", ports[2]),
            ("PORT_ECHO", ports[3]),
            ("PORT_HTTP", ports[4]),
            ("ROUNDS", "40"),
            // Bug 540 (#932): the published websocket package does not close the socket of a connect or
            // handshake that a deadline stopped (fix pending a websocket release). Two per round.
            ("KNOWN_LEAKS_PER_ROUND", "2"),
        ])
        .env("BROKER_PORT", broker_port.to_string())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "stdout:\n{stdout}\nstderr:\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("rounds 40, failures 0, leaked descriptors 80 (known 80)"), "{stdout}");
    if let Some(b) = &broker {
        // Independent confirmation that the AMQP 0-9-1 publishes reached the broker (warm-up + 40 rounds).
        let (ready, _) = b.depth("deadline-808");
        assert_eq!(ready, 41, "messages published to the real broker");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
