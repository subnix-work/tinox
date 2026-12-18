//! #799: collector coordination while managed tasks and attached foreign threads enter, block and exit
//! during allocation (tests/fixtures/gc_thread_stress).
//!
//! Per collector (Tinox and Boehm), 40 bounded runs, each with its own seed. A run covers:
//! - repeated (nested) attach and detach on foreign threads that are created and exit;
//! - tasks blocked in a native call across forced collections, holding payloads;
//! - waves of task creation and exit;
//! - a live payload on the main thread.
//!
//! A run fails on a timeout, a non-zero exit, any lost or corrupted value, missing collections, or a
//! thread count that does not return to its baseline. Every run's seed, elapsed time and thread
//! counts are written to target/qualification/gc-thread-stress/results.json. Replay one with
//! TINOX_STRESS_SEED=<seed> TINOX_STRESS_RUNS=1. The ARM64 lane runs this file natively.
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const TIMEOUT: Duration = Duration::from_secs(20);

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn build(collector: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tinox-gc-thread-stress-{collector}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["Main.tnx", "stress.c"] {
        std::fs::copy(root().join("tests/fixtures/gc_thread_stress").join(f), dir.join(f)).unwrap();
    }
    std::fs::write(
        dir.join("tinox.toml"),
        format!(
            "[package]\ncompiler = \"{}\"\nname = \"gc_thread_stress\"\nversion = \"0.1.0\"\n\n[native]\nsources = [\"stress.c\"]\nlibs = [\"pthread\"]\n",
            env!("CARGO_PKG_VERSION")
        ),
    )
    .unwrap();
    let app = dir.join("app");
    let out = Command::new(env!("CARGO_BIN_EXE_tinox"))
        .current_dir(&dir)
        .env("TINOX_GC", collector)
        .args(["build", "Main.tnx", "-o"])
        .arg(&app)
        .output()
        .unwrap();
    assert!(out.status.success(), "{collector} build failed:\n{}", String::from_utf8_lossy(&out.stderr));
    app
}

struct Run {
    seed: u64,
    elapsed_ms: u128,
    exit: Option<i32>,
    output: String,
    errors: Vec<String>,
    threads: [i64; 3],
}

fn field(output: &str, prefix: &str, key: &str) -> Option<String> {
    let line = output.lines().find(|l| l.starts_with(prefix))?;
    let rest = &line[line.find(&format!("{key}="))? + key.len() + 1..];
    Some(rest.split_whitespace().next().unwrap_or("").to_string())
}

fn run_once(app: &PathBuf, seed: u64) -> Run {
    let started = Instant::now();
    let mut child = Command::new(app)
        .env("SEED", seed.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut errors = Vec::new();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if started.elapsed() > TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            errors.push(format!("timeout after {TIMEOUT:?}"));
            break None;
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    let elapsed_ms = started.elapsed().as_millis();
    let mut output = String::new();
    child.stdout.take().unwrap().read_to_string(&mut output).unwrap();
    child.stderr.take().unwrap().read_to_string(&mut output).unwrap();
    let exit = status.and_then(|s| s.code());
    if status.is_some() && exit != Some(0) {
        errors.push(format!("exit status {status:?}"));
    }
    let get = |p: &str, k: &str| field(&output, p, k).unwrap_or_default();
    let threads = ["baseline", "peak", "final"].map(|k| get("threads:", k).parse::<i64>().unwrap_or(-1));
    if errors.is_empty() {
        let blocked = get("params:", "blocked");
        let total = get("params:", "foreign").parse::<i64>().unwrap_or(-1) * get("params:", "rounds").parse::<i64>().unwrap_or(-1);
        let checks = [
            (get("blocked:", "entered") == "true", "not every blocked call entered native code"),
            (get("blocked:", "intact") == format!("{blocked}/{blocked}"), "payload of a blocked native call lost"),
            (get("attach churn:", "verified") == format!("{total}/{total}"), "foreign-thread chain lost or attach failed"),
            (get("tasks:", "lost") == "0", "task result lost"),
            (get("live payload", "intact") == "true", "live payload of the main thread lost"),
            (get("collections:", "extra") == "true", "no collection beyond the forced ones"),
            (threads[0] > 0 && threads[2] == threads[0], "thread count did not return to baseline (incomplete teardown)"),
        ];
        errors.extend(checks.iter().filter(|(ok, _)| !ok).map(|(_, why)| why.to_string()));
    }
    Run { seed, elapsed_ms, exit, output, errors, threads }
}

#[test]
fn collection_during_thread_churn_and_native_calls_keeps_every_value() {
    let runs: u64 = std::env::var("TINOX_STRESS_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(40);
    let base: u64 = std::env::var("TINOX_STRESS_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| {
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos() as u64 % 1_000_000_000
    });
    let mut report = Vec::new();
    let mut failures = Vec::new();
    for collector in ["tinox", "boehm"] {
        let app = build(collector);
        for i in 0..runs {
            let r = run_once(&app, base + i);
            if !r.errors.is_empty() {
                failures.push(format!(
                    "{collector} seed {} ({} ms): {}\nreplay: TINOX_STRESS_SEED={} TINOX_STRESS_RUNS=1 cargo test --release -p tinox --test gc_thread_stress\n{}",
                    r.seed, r.elapsed_ms, r.errors.join("; "), r.seed, r.output
                ));
            }
            report.push(serde_json::json!({
                "collector": collector, "seed": r.seed, "elapsed_ms": r.elapsed_ms as u64, "exit": r.exit,
                "threads": {"baseline": r.threads[0], "peak": r.threads[1], "final": r.threads[2]},
                "outcome": if r.errors.is_empty() { "pass" } else { "fail" }, "errors": r.errors,
            }));
        }
    }
    let out_dir = root().join("target/qualification/gc-thread-stress");
    std::fs::create_dir_all(&out_dir).unwrap();
    let results = serde_json::json!({
        "base_seed": base, "runs_per_collector": runs, "arch": std::env::consts::ARCH,
        "verdict": if failures.is_empty() { "pass" } else { "fail" }, "runs": report,
    });
    std::fs::write(out_dir.join("results.json"), serde_json::to_string_pretty(&results).unwrap()).unwrap();
    assert!(failures.is_empty(), "{} of {} runs failed (base seed {base}):\n{}", failures.len(), 2 * runs, failures.join("\n---\n"));
}
