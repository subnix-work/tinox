//! #795: collector root audit (tests/fixtures/gc_roots, docs/gc-roots.md).
//!
//! Per collector (Tinox and Boehm) and seed, the fixture keeps payloads alive through one root kind
//! at a time while collections are forced, and prints a checksum per kind:
//! - stack, closure capture, task argument and task result;
//! - a list and a map resized across collections, and jobs queued in a one-worker executor;
//! - a cyclic structure;
//! - a native global, a native register, and an attached foreign thread's TLS and stack.
//!
//! Each checksum is compared with an oracle computed here from the same Park-Miller sequences.
//!
//! Probes then store objects only in one native location each and report whether the collector
//! treated that location as a root. The expected outcome is listed in `PROBES` and documented in
//! docs/gc-roots.md. An unreachable ring must be reclaimed.
//!
//! Every run's outcome goes to target/qualification/gc-roots/results.json. To replay a seed, run
//! with TINOX_GC_ROOTS_SEED=<seed> TINOX_GC_ROOTS_RUNS=1. The ARM64 lane runs this file natively.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const TIMEOUT: Duration = Duration::from_secs(60);
const ITEMS: u64 = 2000;
const PROBE_OBJECTS: i64 = 16;
const MOD: u64 = 1_000_000_007;

/// Native locations probed by the fixture and whether both collectors must treat them as roots.
const PROBES: [(&str, bool); 8] = [
    ("control", false),
    ("malloc-held", false),
    ("hidden-pointer", false),
    ("shared-library-global", true),
    ("attached-tls", true),
    ("shared-library-tls", true),
    ("main-executable-tls", true),
    ("main-shared-library-tls", true),
];

const ROOTS: [&str; 12] = [
    "stack",
    "closure",
    "task-argument",
    "task-result",
    "resize-list",
    "resize-map",
    "queued-jobs",
    "cycle",
    "native-global",
    "native-register",
    "attached-tls",
    "attached-stack",
];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn build(collector: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tinox-gc-roots-{collector}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["Main.tnx", "Node.tnx", "roots.c", "gcrootlib.c"] {
        std::fs::copy(root().join("tests/fixtures/gc_roots").join(f), dir.join(f)).unwrap();
    }
    // A real shared object, so library globals and library TLS are probed as such.
    let cc = Command::new("cc")
        .current_dir(&dir)
        .args(["-shared", "-fPIC", "-O2", "-o", "libgcrootlib.so", "gcrootlib.c"])
        .output()
        .unwrap();
    assert!(cc.status.success(), "building libgcrootlib.so failed:\n{}", String::from_utf8_lossy(&cc.stderr));
    std::fs::write(
        dir.join("tinox.toml"),
        format!(
            "[package]\ncompiler = \"{}\"\nname = \"gc_roots\"\nversion = \"0.1.0\"\n\n[native]\nsources = [\"roots.c\"]\nlibs = [\"pthread\", \"gcrootlib\"]\nlib_dirs = [\".\"]\nrpath = [\"$ORIGIN\"]\n",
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

fn seed_for(base: u64, k: u64) -> u64 {
    1 + (base * 31 + k) % 2_147_483_646
}

/// Sum (mod 1e9+7) of the n values following `seed` in the Park-Miller sequence.
fn sequence_sum(seed: u64, n: u64) -> u64 {
    let (mut s, mut sum) = (seed, 0);
    for _ in 0..n {
        s = s * 16807 % 2_147_483_647;
        sum = (sum + s) % MOD;
    }
    sum
}

fn expected(base: u64, kind: &str) -> u64 {
    let k = ROOTS.iter().position(|r| *r == kind).unwrap() as u64 + 1;
    let seed = seed_for(base, k);
    if kind == "queued-jobs" {
        return (0..8).fold(0, |acc, j| (acc + sequence_sum(seed_for(seed, j), ITEMS / 8)) % MOD);
    }
    sequence_sum(seed, ITEMS)
}

fn line_fields<'a>(output: &'a str, prefix: &str) -> Option<Vec<&'a str>> {
    output.lines().find_map(|l| l.strip_prefix(prefix)).map(|rest| rest.split_whitespace().collect())
}

struct Run {
    seed: u64,
    elapsed_ms: u128,
    output: String,
    errors: Vec<String>,
    probes: serde_json::Value,
}

fn run_once(app: &Path, seed: u64) -> Run {
    let started = Instant::now();
    let mut child = Command::new(app)
        .env("SEED", seed.to_string())
        .env("N", ITEMS.to_string())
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
        std::thread::sleep(Duration::from_millis(5));
    };
    let elapsed_ms = started.elapsed().as_millis();
    let mut output = String::new();
    child.stdout.take().unwrap().read_to_string(&mut output).unwrap();
    child.stderr.take().unwrap().read_to_string(&mut output).unwrap();
    if let Some(status) = status {
        if !status.success() {
            errors.push(format!("exit status {status}"));
        }
    }
    for kind in ROOTS {
        let want = expected(seed, kind);
        match line_fields(&output, &format!("root {kind} ")) {
            Some(f) if f.first().and_then(|v| v.parse::<u64>().ok()) == Some(want) => {}
            Some(f) => errors.push(format!("root {kind}: checksum {} != oracle {want}", f.join(" "))),
            None => errors.push(format!("root {kind}: no result")),
        }
    }
    let mut probes = serde_json::Map::new();
    for (location, rooted) in PROBES {
        let f = line_fields(&output, &format!("probe {location} ")).unwrap_or_default();
        let nums: Vec<i64> = f.iter().filter_map(|v| v.parse().ok()).collect();
        let (retained, intact) = match nums[..] {
            [r, i] => (r, i),
            _ => {
                errors.push(format!("probe {location}: no result"));
                continue;
            }
        };
        // The fixture reads the objects back once at least half were retained: then all of them
        // must be intact. Fewer retained = not a root (a conservative collector may keep a few
        // through stale words). Anything else means objects of a rooted location were lost.
        let outcome = match intact {
            PROBE_OBJECTS => "rooted",
            -1 if retained < PROBE_OBJECTS / 2 => "not-rooted",
            _ => "objects-lost",
        };
        if outcome != if rooted { "rooted" } else { "not-rooted" } {
            errors.push(format!(
                "probe {location}: {outcome} (retained {retained}/{PROBE_OBJECTS}, intact {intact}), expected {}",
                if rooted { "rooted" } else { "not-rooted" }
            ));
        }
        probes.insert(location.into(), serde_json::json!({"retained": retained, "intact": intact, "outcome": outcome}));
    }
    match line_fields(&output, "probe unreachable-cycle ").as_deref() {
        Some([ring, left]) => {
            let (ring, left): (i64, i64) = (ring.parse().unwrap_or(0), left.parse().unwrap_or(i64::MAX));
            if ring < 1 << 20 || left > ring / 4 {
                errors.push(format!("unreachable cycle: {left} of {ring} bytes still live"));
            }
            probes.insert("unreachable-cycle".into(), serde_json::json!({"ring_bytes": ring, "left_bytes": left}));
        }
        _ => errors.push("probe unreachable-cycle: no result".into()),
    }
    Run { seed, elapsed_ms, output, errors, probes: probes.into() }
}

#[test]
fn every_root_kind_keeps_its_payload_and_probes_match_the_inventory() {
    let runs: u64 = std::env::var("TINOX_GC_ROOTS_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
    let base: u64 = std::env::var("TINOX_GC_ROOTS_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| {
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
                    "{collector} seed {} ({} ms): {}\nreplay: TINOX_GC_ROOTS_SEED={} TINOX_GC_ROOTS_RUNS=1 cargo test --release -p tinox --test gc_roots\n{}",
                    r.seed,
                    r.elapsed_ms,
                    r.errors.join("; "),
                    r.seed,
                    r.output
                ));
            }
            report.push(serde_json::json!({
                "collector": collector, "seed": r.seed, "items": ITEMS, "elapsed_ms": r.elapsed_ms as u64,
                "outcome": if r.errors.is_empty() { "pass" } else { "fail" }, "errors": r.errors,
                "roots": ROOTS, "probes": r.probes,
            }));
        }
    }
    let out_dir = root().join("target/qualification/gc-roots");
    std::fs::create_dir_all(&out_dir).unwrap();
    let results = serde_json::json!({
        "base_seed": base, "runs_per_collector": runs, "arch": std::env::consts::ARCH,
        "verdict": if failures.is_empty() { "pass" } else { "fail" }, "runs": report,
    });
    std::fs::write(out_dir.join("results.json"), serde_json::to_string_pretty(&results).unwrap()).unwrap();
    assert!(failures.is_empty(), "{} of {} runs failed (base seed {base}):\n{}", failures.len(), 2 * runs, failures.join("\n---\n"));
}

#[test]
fn oracle_matches_a_hand_checked_sequence() {
    // 16807, 16807^2 mod (2^31-1) = 282475249, then 1622650073.
    assert_eq!(sequence_sum(1, 3), (16807 + 282_475_249 + 1_622_650_073) % MOD);
}
