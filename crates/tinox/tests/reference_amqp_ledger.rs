//! #826: idempotent RabbitMQ + PostgreSQL reference workload (examples/reference_amqp_ledger).
//!
//! A real RabbitMQ and a real PostgreSQL in Docker. An independent publisher (the management HTTP API)
//! sends identified, persistent messages; independent observers (rabbitmqctl for queue depths and
//! consumers, psql for the ledger) reconcile the outcome. Two consumers share one queue with prefetch
//! 1 each, so the parallelism bound is 2. Covered: every logical credit applied exactly once despite
//! duplicates, transient failures (retried), permanent failures (dead-lettered after 3 attempts), a
//! broker restart mid-stream (redelivery), and SIGTERM with work in flight (drained, acknowledged).
//! The scenario runs on the pinned published packages, then again after an upgrade to the workspace
//! sources on the SAME database (migrations re-run as no-ops, idempotency survives the restart).
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

mod pg_common;
mod rabbit_common;
use pg_common::{repo_root, tool_available, PgContainer};
use rabbit_common::Broker;

const VALID: usize = 120;
const DUPLICATES: usize = 20;
const FLAKY: usize = 5;
const POISON: [&str; 3] = ["acct-1 -5", "acct-2 x", "malformed"];

struct App {
    child: Child,
    dir: PathBuf,
}

impl App {
    fn start(dir: &Path) -> App {
        let out = fs::File::create(dir.join("out.log")).unwrap();
        let err = fs::File::create(dir.join("err.log")).unwrap();
        let child = Command::new(dir.join("service")).current_dir(dir).stdout(out).stderr(err).spawn().unwrap();
        let app = App { child, dir: dir.to_path_buf() };
        app.wait_for("ready", |out| out.contains("ready\n"));
        app
    }
    fn out(&self) -> String {
        fs::read_to_string(self.dir.join("out.log")).unwrap_or_default()
    }
    fn report(&self) -> String {
        let err = fs::read_to_string(self.dir.join("err.log")).unwrap_or_default();
        let out = self.out();
        let tail: Vec<&str> = out.lines().rev().take(40).collect();
        format!("--- stdout (last 40 lines)\n{}\n--- stderr\n{err}", tail.into_iter().rev().collect::<Vec<_>>().join("\n"))
    }
    fn wait_for(&self, what: &str, mut ok: impl FnMut(&str) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(90);
        while !ok(&self.out()) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}\n{}", self.report());
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    fn sample(&self) -> (usize, u64) {
        let pid = self.child.id();
        let threads = fs::read_dir(format!("/proc/{pid}/task")).map(|d| d.count()).unwrap_or(0);
        let rss = fs::read_to_string(format!("/proc/{pid}/status"))
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:").map(|v| v.trim().trim_end_matches(" kB").trim().parse().unwrap_or(0)))
            .unwrap_or(0);
        (threads, rss)
    }
    /// SIGTERM, then the process must exit 0 within the shutdown deadline; returns its "stopped" line.
    fn terminate(mut self) -> String {
        unsafe { kill(self.child.id() as i32, 15) };
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "shutdown did not finish\n{}", self.report());
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(status.success(), "{status:?}\n{}", self.report());
        let out = self.out();
        out.lines().rev().find(|l| l.starts_with("stopped ")).unwrap_or_else(|| panic!("no stopped line\n{}", self.report())).to_string()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

/// Independent publisher: a persistent message with an explicit message-id.
fn publish(broker: &Broker, id: &str, body: &str) {
    let payload = format!(
        "{{\"properties\":{{\"message_id\":\"{id}\",\"delivery_mode\":2,\"content_type\":\"text/plain\"}},\"routing_key\":\"ledger.credits\",\"payload\":\"{body}\",\"payload_encoding\":\"string\"}}"
    );
    let r = broker.api("POST", "exchanges/%2F/amq.default/publish", Some(&payload)).expect("publish");
    assert!(r.contains("\"routed\":true"), "{r}");
}

fn stats(line: &str) -> BTreeMap<String, i64> {
    line.trim_start_matches("stopped ")
        .split_whitespace()
        .filter_map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.parse().unwrap())))
        .collect()
}

fn stage(dir: &Path, broker: &Broker, pg: &PgContainer, upgrade: bool) {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir.join("migrations")).unwrap();
    let root = repo_root();
    let example = root.join("examples/reference_amqp_ledger");
    for entry in fs::read_dir(&example).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if name.ends_with(".tnx") {
            let text = fs::read_to_string(&path).unwrap().replace("\"127.0.0.1\", 5672,", &format!("\"127.0.0.1\", {},", broker.amqp));
            fs::write(dir.join(&name), text).unwrap();
        }
    }
    fs::copy(example.join("migrations/changelog.yaml"), dir.join("migrations/changelog.yaml")).unwrap();
    let mut manifest = fs::read_to_string(example.join("tinox.toml")).unwrap();
    assert!(manifest.contains("url = \"postgres://tinox:tinox@127.0.0.1:5432/ledger\""));
    manifest = manifest.replace("postgres://tinox:tinox@127.0.0.1:5432/ledger", &pg.url());
    manifest.push_str("\n[startup]\nbanner = false\n");
    if upgrade {
        for module in ["amqp091", "db"] {
            manifest.push_str(&format!(
                "\n[[overrides]]\ngroup = \"tinox.core\"\nartifactId = \"{module}\"\npath = \"{}\"\n",
                root.join("crates/tinox-core-ext").join(module).display()
            ));
        }
    }
    fs::write(dir.join("tinox.toml"), manifest).unwrap();
    let tinox = env!("CARGO_BIN_EXE_tinox");
    for args in [vec!["install"], vec!["build", "Main.tnx", "-o", "service"]] {
        let out = Command::new(tinox).args(&args).current_dir(dir).stdout(Stdio::null()).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        if upgrade && args[0] == "build" {
            assert!(String::from_utf8_lossy(&out.stderr).contains("resolved from local override"), "override not applied");
        }
    }
}

fn wait_drained(broker: &Broker, app: &App) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while broker.depth("ledger.credits") != (0, 0) {
        assert!(Instant::now() < deadline, "queue not drained: {:?}\n{}", broker.depth("ledger.credits"), app.report());
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// One full run; `round` keeps message-ids of different rounds distinct.
fn scenario(broker: &Broker, pg: &PgContainer, dir: &Path, round: &str) {
    let app = App::start(dir);
    let mut expected: BTreeMap<String, i64> = BTreeMap::new();
    let mut peak_threads = 0;
    let mut peak_depth = 0;
    let (base_threads, base_rss) = app.sample();

    // First half, then a broker restart while it is being processed, then the rest.
    let publish_valid = |range: std::ops::Range<usize>, expected: &mut BTreeMap<String, i64>| {
        for i in range {
            let account = format!("acct-{}", i % 7);
            let amount = (i % 9 + 1) as i64;
            publish(broker, &format!("{round}-c{i}"), &format!("{account} {amount}"));
            *expected.entry(account).or_default() += amount;
        }
    };
    publish_valid(0..VALID / 2, &mut expected);
    app.wait_for("first credits applied", |out| out.matches("\napplied ").count() >= 10);
    // A slow credit is in its handler when the broker goes away: it commits, but its ack is lost,
    // so the broker redelivers it and the idempotency key must turn the redelivery into a duplicate.
    publish(broker, &format!("{round}-r0"), "acct-restart slow");
    *expected.entry("acct-restart".into()).or_default() += 1;
    app.wait_for("slow credit in flight", |out| out.contains(&format!("handle {round}-r0 ")));
    broker.stop_app();
    std::thread::sleep(Duration::from_secs(1));
    broker.start_app();
    publish_valid(VALID / 2..VALID, &mut expected);
    // Duplicates of already-published ids (same body) and transient failures.
    for i in 0..DUPLICATES {
        let i = i * 3;
        publish(broker, &format!("{round}-c{i}"), &format!("acct-{} {}", i % 7, i % 9 + 1));
    }
    for i in 0..FLAKY {
        publish(broker, &format!("{round}-f{i}"), "acct-flaky flaky");
    }
    *expected.entry("acct-flaky".into()).or_default() += FLAKY as i64;
    for (i, body) in POISON.iter().enumerate() {
        publish(broker, &format!("{round}-p{i}"), body);
    }
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let depth = broker.depth("ledger.credits");
        peak_depth = peak_depth.max(depth.0 + depth.1);
        peak_threads = peak_threads.max(app.sample().0);
        if depth == (0, 0) && broker.depth("ledger.dlq").0 >= POISON.len() as u64 {
            break;
        }
        assert!(Instant::now() < deadline, "not settled: credits {depth:?} dlq {:?}\n{}", broker.depth("ledger.dlq"), app.report());
        std::thread::sleep(Duration::from_millis(200));
    }

    // Reconcile against the database, independently of the service's own log.
    let rows = pg.psql(&format!("SELECT account || '=' || sum(amount) FROM credits WHERE message_id LIKE '{round}-%' GROUP BY account ORDER BY account"));
    let actual: BTreeMap<String, i64> = rows.lines().filter_map(|l| l.split_once('=')).map(|(a, s)| (a.to_string(), s.parse().unwrap())).collect();
    assert_eq!(actual, expected, "ledger totals differ\n{}", app.report());
    let count: usize = pg.psql(&format!("SELECT count(*) FROM credits WHERE message_id LIKE '{round}-%'")).parse().unwrap();
    assert_eq!(count, VALID + FLAKY + 1, "every logical credit exactly once\n{}", app.report());

    // Reconcile the log: delivered, retried and settled.
    let out = app.out();
    for i in 0..VALID {
        assert_eq!(out.matches(&format!("\napplied {round}-c{i}\n")).count(), 1, "{round}-c{i} applied once\n{}", app.report());
    }
    let duplicates = out.lines().filter(|l| l.starts_with(&format!("duplicate {round}-"))).count();
    assert!(duplicates >= DUPLICATES, "published duplicates acknowledged without applying: {duplicates}\n{}", app.report());
    for i in 0..FLAKY {
        assert!(out.contains(&format!("handle {round}-f{i} ")) && out.contains(&format!("applied {round}-f{i}\n")), "{}", app.report());
        assert!(out.lines().any(|l| l.starts_with(&format!("handle {round}-f{i} ")) && l.contains(" attempt 2 ")), "flaky retried\n{}", app.report());
    }
    for i in 0..POISON.len() {
        let attempts = out.lines().filter(|l| l.starts_with(&format!("handle {round}-p{i} "))).count();
        assert_eq!(attempts, 3, "poison {i}: bounded retries\n{}", app.report());
        assert!(!out.contains(&format!("applied {round}-p{i}\n")), "{}", app.report());
    }
    let dead = broker.api("POST", "queues/%2F/ledger.dlq/get", Some("{\"count\":50,\"ackmode\":\"ack_requeue_false\",\"encoding\":\"auto\"}")).unwrap();
    for (i, body) in POISON.iter().enumerate() {
        assert!(dead.contains(&format!("\"message_id\":\"{round}-p{i}\"")) && dead.contains(&format!("\"payload\":\"{body}\"")), "{dead}");
    }
    assert_eq!(out.matches(&format!("\napplied {round}-r0\n")).count(), 1, "{}", app.report());
    assert!(out.contains(&format!("\nduplicate {round}-r0\n")), "the in-flight credit was redelivered after the restart\n{}", app.report());
    let redelivered = out.lines().filter(|l| l.starts_with(&format!("handle {round}-")) && l.ends_with("redelivered=true")).count();

    // Graceful shutdown with two credits in flight: both finish, are applied and acknowledged.
    publish(broker, &format!("{round}-s0"), "acct-slow slow");
    publish(broker, &format!("{round}-s1"), "acct-slow slow");
    app.wait_for("two slow credits in flight", |out| out.contains(&format!("handle {round}-s0 ")) && out.contains(&format!("handle {round}-s1 ")));
    let (load_threads, load_rss) = app.sample();
    let dir_report = app.report();
    let stopped = app.terminate();
    let s = stats(&stopped);
    assert_eq!(s["inFlight"], 0, "{stopped}");
    assert!(s["maxInFlight"] >= 1 && s["maxInFlight"] <= 2, "parallelism bound of two consumers x prefetch 1: {stopped}");
    assert_eq!(pg.psql(&format!("SELECT count(*) FROM credits WHERE message_id IN ('{round}-s0', '{round}-s1')")), "2", "in-flight work drained\n{dir_report}");
    assert_eq!(broker.depth("ledger.credits"), (0, 0), "in-flight work acknowledged before exit");
    eprintln!(
        "observation {round}: published={} peak_queue_depth={peak_depth} redelivered_handles={redelivered} duplicates={duplicates} {stopped}",
        VALID + DUPLICATES + FLAKY + POISON.len() + 3
    );
    eprintln!("observation {round}: threads idle={base_threads} peak={peak_threads} in-flight={load_threads}; rss_kb idle={base_rss} in-flight={load_rss}");
}

#[test]
fn reference_amqp_ledger_reconciles_failures_restart_shutdown_and_upgrade() {
    if !tool_available("docker", &["--version"]) || !tool_available("psql", &["--version"]) {
        assert!(std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true"), "docker and psql are required in CI");
        eprintln!("SKIP reference amqp ledger: docker and psql required");
        return;
    }
    let broker = Broker::start();
    broker.declare("ledger.credits", "{}");
    broker.declare("ledger.dlq", "{}");
    let pg = PgContainer::start("postgres:16-alpine");
    let dir = std::env::temp_dir().join(format!("tinox-amqp-ledger-{}", std::process::id()));

    stage(&dir, &broker, &pg, false);
    scenario(&broker, &pg, &dir, "published");

    // Upgrade: workspace sources, same database. The schema is already migrated; ids applied before
    // the upgrade are still duplicates afterwards.
    stage(&dir, &broker, &pg, true);
    let app = App::start(&dir);
    publish(&broker, "published-c0", "acct-0 1");
    app.wait_for("pre-upgrade id recognised", |out| out.contains("duplicate published-c0\n"));
    wait_drained(&broker, &app);
    drop(app);
    assert_eq!(pg.psql("SELECT count(*) FROM credits WHERE message_id = 'published-c0'"), "1");
    scenario(&broker, &pg, &dir, "upgraded");
    let _ = fs::remove_dir_all(&dir);
}
