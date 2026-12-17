//! #827: stateful WebSocket reference workload (examples/reference_ws_sessions), driven by an
//! independent raw-socket client (common/reference_ws_sessions.py): distinct concurrent sessions,
//! reconnect, slow and dropped clients, expiry, resource cleanup and graceful shutdown.
//!
//! The same scenario runs twice: against the published package set the example pins, then after
//! an upgrade to the workspace sources of the next release (`[[overrides]]`). Each run is a fresh
//! process, so it also checks the declared restart behavior (sessions start empty).
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const SESSIONS: &str = "64";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn run(command: &mut Command) -> String {
    let output = command.output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{command:?} failed:\n{text}");
    text
}

/// Copies the example into `dir`, with an OS-assigned port and no banner.
fn stage(dir: &Path, extra_manifest: &str) {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir).unwrap();
    let example = repo_root().join("examples/reference_ws_sessions");
    for name in ["Main.tnx", "SessionStore.tnx", "SessionEndpoint.tnx", "tinox.toml"] {
        let mut text = fs::read_to_string(example.join(name)).unwrap();
        if name == "SessionEndpoint.tnx" {
            assert!(text.contains("(\"/sessions\", 8794)"));
            text = text.replace("(\"/sessions\", 8794)", "(\"/sessions\", 0)");
        }
        if name == "tinox.toml" {
            text.push_str("\n[startup]\nbanner = false\n");
            text.push_str(extra_manifest);
        }
        fs::write(dir.join(name), text).unwrap();
    }
}

fn scenario(lane: &str, extra_manifest: &str) {
    let dir = std::env::temp_dir().join(format!("tinox-ws-reference-{lane}-{}", std::process::id()));
    stage(&dir, extra_manifest);
    let tinox = env!("CARGO_BIN_EXE_tinox");
    run(Command::new(tinox).current_dir(&dir).arg("install"));
    let build = run(Command::new(tinox).current_dir(&dir).args(["build", "Main.tnx", "-o", "service"]));
    if lane == "workspace" {
        assert!(build.contains("resolved from local override"), "override not applied:\n{build}");
    }
    let report = run(Command::new("python3")
        .arg(repo_root().join("crates/tinox/tests/common/reference_ws_sessions.py"))
        .arg(dir.join("service"))
        .arg(SESSIONS));
    eprintln!("--- {lane}\n{report}");
    assert!(report.contains("reference-ws-sessions: ok"), "{report}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reference_websocket_sessions_survive_load_cleanup_shutdown_and_upgrade() {
    scenario("published", "");
    let websocket = repo_root().join("crates/tinox-core-ext/websocket");
    scenario(
        "workspace",
        &format!(
            "\n[[overrides]]\ngroup = \"tinox.core\"\nartifactId = \"websocket\"\npath = \"{}\"\n",
            websocket.display()
        ),
    );
}
