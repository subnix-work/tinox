//! #801: task, queue and worker limits qualified together (tests/fixtures/task_admission).
//!
//! `combined` exhausts the task budget (TINOX_MAX_TASKS=4), fills an executor queue, cancels a queued
//! job, shuts the executor down during running work, reconciles every submission against the outcomes
//! and executorStat, and checks the budget recovers and all worker threads exit. `cycle` builds a
//! cross-executor wait cycle (A's only worker waits on B, B's job waits on a job queued on A) and
//! shows the scope deadline breaks it within bounds. Each scenario runs 40 times under a watchdog.
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const RUNS: usize = 40;
const WATCHDOG: Duration = Duration::from_secs(20);

fn build() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("tinox-task-admission-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let app = dir.join("app");
    let out = Command::new(env!("CARGO_BIN_EXE_tinox"))
        .arg("build").arg(root.join("tests/fixtures/task_admission/Main.tnx")).arg("-o").arg(&app)
        .output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    app
}

fn run(app: &PathBuf, mode: &str) -> String {
    let mut child = Command::new(app)
        .env("MODE", mode).env("TINOX_MAX_TASKS", "4").env("TINOX_QUEUE_WAIT_MS", "0")
        .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let started = Instant::now();
    loop {
        if child.try_wait().unwrap().is_some() { break; }
        if started.elapsed() > WATCHDOG {
            let _ = child.kill();
            let out = child.wait_with_output().unwrap();
            panic!("{mode}: watchdog fired after {WATCHDOG:?}\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = child.wait_with_output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{mode}: {:?}\n{text}", out.status);
    text
}

#[test]
fn task_queue_and_worker_limits_reconcile_together() {
    let app = build();
    let expected = [
        "budget: task budget exhausted: too many concurrently running tasks (TINOX_MAX_TASKS)",
        "queue full: executor queue full: too many waiting jobs / executor queue full: too many waiting jobs",
        "cancelled while queued: Task cancelled",
        "after shutdown: Task cancelled | Task cancelled | executor shut down before the job started | executor shut down before the job started",
        "late: executor is shut down",
        "submitted 8 = completed 0 + cancelled 3 + rejected 5",
        "stat accepted=5 completed=2 cancelled=1 rejected=5 active=0 queued=0",
        "reconciled: true",
        "budget recovered: 42",
        "threads back to baseline: true",
    ];
    for i in 0..RUNS {
        let out = run(&app, "combined");
        assert_eq!(out.lines().collect::<Vec<_>>(), expected, "run {i}");
    }
}

#[test]
fn cross_executor_wait_cycle_is_broken_by_the_deadline() {
    let app = build();
    for i in 0..RUNS {
        let started = Instant::now();
        let out = run(&app, "cycle");
        assert_eq!(out.lines().collect::<Vec<_>>(), ["cycle: Task deadline exceeded", "bounded: true", "executors shut down: active=0"], "run {i}");
        assert!(started.elapsed() < Duration::from_secs(4), "run {i}: cycle not bounded ({:?})", started.elapsed());
    }
}
