//! @Scheduled jobs (issue #536) running in a real compiled process. The schedule evaluation itself
//! is verified against an independent reference in tests/e2e/scheduled_job_schedule; this checks the
//! runner: it fires on a real minute boundary, exactly once per minute (it polls 4x per second), a
//! failing job is reported without stopping anything, a job whose schedule never matches stays quiet,
//! and the process stops on SIGTERM.

use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const JOBS: &str = r#"import tinox.core.cron
import tinox.core.time

class Jobs
{
    @Scheduled("* * * * *")
    fn everyMinute() -> Nothing
    {
        println("JOB ok " + (Time::now() / 60000).toString())
    }

    @Scheduled("* * * * *")
    fn failing() -> Nothing
    {
        throw "boom"
    }

    @Scheduled("0 0 1 1 *")
    fn newYear() -> Nothing
    {
        println("JOB newyear")
    }
}
"#;

const FAILURE: &str = "scheduled job Jobs.failing failed: boom";

struct JobProcess {
    child: Child,
    dir: PathBuf,
}

impl JobProcess {
    fn start(dir: PathBuf) -> Self {
        let child = Command::new(dir.join("app"))
            .current_dir(&dir)
            .stdout(Stdio::from(std::fs::File::create(dir.join("out.txt")).unwrap()))
            .stderr(Stdio::from(std::fs::File::create(dir.join("err.txt")).unwrap()))
            .spawn()
            .unwrap();
        Self { child, dir }
    }

    fn logs(&self) -> (String, String) {
        let read = |file| std::fs::read_to_string(self.dir.join(file)).unwrap();
        (read("out.txt"), read("err.txt"))
    }

    fn stop(&mut self, timeout: Duration) -> ExitStatus {
        let deadline = Instant::now() + timeout;
        let (out, err) = self.logs();
        assert!(self.child.try_wait().unwrap().is_none(), "process exited early\nstdout: {out}\nstderr: {err}");
        let rc = unsafe { libc_kill(self.child.id() as i32, 15) };
        assert_eq!(rc, 0, "SIGTERM failed\nstdout: {out}\nstderr: {err}");
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            if Instant::now() >= deadline {
                let (out, err) = self.logs();
                panic!("process did not stop on SIGTERM\nstdout: {out}\nstderr: {err}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for JobProcess {
    fn drop(&mut self) {
        // Also reap the child when an assertion unwinds or graceful shutdown times out.
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn observed_both_jobs(out: &str, err: &str) -> bool {
    out.ends_with('\n')
        && out.lines().filter(|line| line.starts_with("JOB ok ")).count() >= 2
        && err.matches(FAILURE).count() >= 2
}

#[test]
fn neither_stream_alone_completes_the_observation() {
    let successes = "JOB ok 10\nJOB ok 11\n";
    let failures = format!("{FAILURE}\n{FAILURE}\n");
    assert!(!observed_both_jobs(successes, FAILURE));
    assert!(!observed_both_jobs("JOB ok 10\n", &failures));
    assert!(!observed_both_jobs("JOB ok 10\nJOB ok 1", &failures));
    assert!(observed_both_jobs(successes, &failures));
}

#[test]
fn jobs_fire_once_per_minute_report_failures_and_stop_with_the_process() {
    let dir = std::env::temp_dir().join(format!("tinox-scheduled-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Jobs.tnx"), JOBS).unwrap();
    std::fs::write(dir.join("Main.tnx"), "import Jobs\n\nclass Main\n{\n    fnc main() -> Int32 {\n        return 0\n    }\n}\n").unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_tinox")).args(["build", "Main.tnx", "-o", "app"]).current_dir(&dir).output().unwrap();
    assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));

    let mut process = JobProcess::start(dir);
    // Each job runs on its own thread. Either stream may lag at a minute boundary.
    let deadline = Instant::now() + Duration::from_secs(150);
    let (out, err) = loop {
        let (out, err) = process.logs();
        if observed_both_jobs(&out, &err) {
            break (out, err);
        }
        assert!(process.child.try_wait().unwrap().is_none(), "process exited early\nstdout: {out}\nstderr: {err}");
        assert!(Instant::now() < deadline, "timed out waiting for both jobs\nstdout: {out}\nstderr: {err}");
        std::thread::sleep(Duration::from_millis(500));
    };
    let logs = format!("stdout: {out}\nstderr: {err}");
    let minutes: Vec<u64> = out.lines().filter_map(|line| line.strip_prefix("JOB ok "))
        .map(|minute| minute.parse().unwrap_or_else(|_| panic!("invalid minute\n{logs}"))).collect();
    assert!(minutes.len() >= 2, "expected two runs\n{logs}");
    assert!(minutes.windows(2).all(|pair| pair[1] == pair[0] + 1), "expected consecutive, distinct minutes\n{logs}");
    assert!(!out.contains("newyear"), "a schedule that does not match must not run\n{logs}");
    process.stop(Duration::from_secs(5));
}

/// A managed `@Service` with a `@Scheduled` runner must become ready (issue #675): before the fix the
/// runner never reported readiness and the startup deadline killed the process after 5 s.
#[test]
fn scheduled_runner_reports_readiness_to_a_managed_service() {
    let dir = std::env::temp_dir().join(format!("tinox-scheduled-service-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("Jobs.tnx"),
        "import tinox.core.cron\n\nclass Jobs\n{\n    @Scheduled(\"* * * * *\")\n    fn tick() -> Nothing\n    {\n        println(\"JOB tick\")\n    }\n}\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("Main.tnx"),
        "import Jobs\n\n@Service(5000, 4000)\nclass Main\n{\n    fnc main() -> Int32\n    {\n        println(\"READY\")\n        serviceAwaitShutdown()\n        return 0\n    }\n}\n",
    )
    .unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_tinox")).args(["build", "Main.tnx", "-o", "app"]).current_dir(&dir).output().unwrap();
    assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));

    let mut process = JobProcess::start(dir);
    // Past the 5 s startup deadline the service must still be running.
    std::thread::sleep(Duration::from_secs(7));
    let status = process.stop(Duration::from_secs(6));
    let (out, err) = process.logs();
    assert!(out.contains("READY"), "stdout: {out}\nstderr: {err}");
    assert!(status.success(), "graceful stop expected, got {status:?}\nstdout: {out}\nstderr: {err}");
    assert!(!err.contains("deadline exceeded"), "stdout: {out}\nstderr: {err}");
}

extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}
