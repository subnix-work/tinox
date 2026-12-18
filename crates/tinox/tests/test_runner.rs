//! #794: `tinox test` discovery, filtering, listing and a mixed suite, run in the human and the
//! NDJSON format. Both formats must agree on test identity, outcomes, counts and the exit status,
//! and a failed `assert` must keep its source location in both.
#![cfg(unix)]

use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("tinox-test-runner-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::write(
            root.join("tinox.toml"),
            format!("[package]\ncompiler = \"{}\"\nname = \"runner\"\nversion = \"0.1.0\"\n", env!("CARGO_PKG_VERSION")),
        )
        .unwrap();
        fs::write(root.join("tests/MixedTest.tnx"), MIXED).unwrap();
        fs::write(root.join("tests/OtherTest.tnx"), OTHER).unwrap();
        Self(root.canonicalize().unwrap())
    }

    fn run(&self, args: &[&str]) -> (Option<i32>, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_tinox")).arg("test").args(args).current_dir(&self.0).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    }

    fn file(&self, name: &str) -> String {
        self.0.join("tests").join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// The assert sits on line 16, column 9 (`assert(` starts the line's code).
const MIXED: &str = r#"class MixedTest {
    @Test("passes")
    fn passes() -> Bool {
        return 1 + 1 == 2
    }

    @Test("returns false")
    fn returnsFalse() -> Bool {
        return false
    }

    @Test("asserts")
    fn asserts() -> Bool {
        const total = 2 + 2
        println("before the assertion")
        assert(total == 5)
        return true
    }

    @Test("throws")
    fn fails() -> Bool {
        throw "boom"
        return true
    }
}
"#;

const OTHER: &str = r#"class OtherTest {
    @Test("other passes")
    fn otherPasses() -> Bool {
        return true
    }
}
"#;

fn events(stdout: &str) -> Vec<Value> {
    stdout.lines().map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("non-JSON line {l:?}: {e}"))).collect()
}

/// description -> outcome, from the human format's PASS/FAIL lines.
fn human_outcomes(stdout: &str) -> BTreeMap<String, &'static str> {
    stdout
        .lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let (outcome, rest) = if let Some(r) = l.strip_prefix("PASS  ") {
                ("passed", r)
            } else {
                ("failed", l.strip_prefix("FAIL  ")?)
            };
            Some((rest.split(" — ").next().unwrap().to_string(), outcome))
        })
        .collect()
}

/// description -> outcome, from the NDJSON events.
fn json_outcomes(events: &[Value]) -> BTreeMap<String, &'static str> {
    events
        .iter()
        .filter_map(|e| {
            let outcome = match e["reason"].as_str()? {
                "test-passed" => "passed",
                "test-failed" => "failed",
                _ => return None,
            };
            Some((e["description"].as_str()?.to_string(), outcome))
        })
        .collect()
}

/// (total, passed, failed) from the human summary line "N tests — P passed, F failed".
fn human_counts(stdout: &str) -> (u64, u64, u64) {
    let line = stdout.lines().find(|l| l.contains(" passed, ")).expect("summary line");
    let nums: Vec<u64> = line.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
    (nums[0], nums[1], nums[2])
}

fn finished(events: &[Value]) -> &Value {
    let last = events.last().expect("events");
    assert_eq!(last["reason"], "test-run-finished", "{last}");
    last
}

#[test]
fn human_and_json_agree_on_identity_counts_exit_status_and_assert_location() {
    let p = Project::new("mixed");
    let (human_code, human, human_err) = p.run(&[]);
    let (json_code, json, _) = p.run(&["--format", "json"]);
    let ev = events(&json);

    let expected: BTreeMap<String, &str> = [
        ("passes", "passed"),
        ("returns false", "failed"),
        ("asserts", "failed"),
        ("throws", "failed"),
        ("other passes", "passed"),
    ]
    .into_iter()
    .map(|(d, o)| (d.to_string(), o))
    .collect();
    assert_eq!(human_outcomes(&human), expected, "{human}");
    assert_eq!(json_outcomes(&ev), expected, "{json}");

    let done = finished(&ev);
    let json_counts = (done["total"].as_u64().unwrap(), done["passed"].as_u64().unwrap(), done["failed"].as_u64().unwrap());
    assert_eq!(human_counts(&human), (5, 2, 3), "{human}");
    assert_eq!(json_counts, (5, 2, 3), "{json}");
    assert_eq!(done["success"], false);
    assert_eq!((human_code, json_code), (Some(1), Some(1)));

    // Every started test reaches exactly one outcome, with the same identity.
    let started: Vec<_> = ev.iter().filter(|e| e["reason"] == "test-started").map(|e| (e["class"].clone(), e["method"].clone())).collect();
    let ended: Vec<_> = ev
        .iter()
        .filter(|e| e["reason"] == "test-passed" || e["reason"] == "test-failed")
        .map(|e| (e["class"].clone(), e["method"].clone()))
        .collect();
    assert_eq!(started, ended);

    // The failed assertion keeps its source location in both formats.
    let mixed = p.file("MixedTest.tnx");
    let location = format!("assertion failed at {mixed}:16:9");
    assert!(human.contains(&location) || human_err.contains(&location), "{human}\n{human_err}");
    let asserts = ev.iter().find(|e| e["reason"] == "test-failed" && e["method"] == "asserts").unwrap();
    assert_eq!(asserts["failure_location"], serde_json::json!({"file": mixed, "line": 16, "column": 9}), "{asserts}");
    assert!(asserts["output"].as_str().unwrap().contains("before the assertion"), "{asserts}");
    let returns_false = ev.iter().find(|e| e["reason"] == "test-failed" && e["method"] == "returnsFalse").unwrap();
    assert!(returns_false.get("failure_location").is_none(), "{returns_false}");
}

#[test]
fn listing_and_filtering_select_the_same_identities_in_both_formats() {
    let p = Project::new("list");
    let (code, human, _) = p.run(&["--list"]);
    assert_eq!(code, Some(0));
    let (code, json, _) = p.run(&["--list", "--format", "json"]);
    assert_eq!(code, Some(0));
    let ev = events(&json);

    let human_ids: Vec<String> = human
        .lines()
        .filter_map(|l| Some(l[l.rfind('(')? + 1..l.rfind(')')?].to_string()))
        .collect();
    let json_ids: Vec<String> = ev
        .iter()
        .filter(|e| e["reason"] == "test-discovered")
        .map(|e| format!("{}::{}", e["class"].as_str().unwrap(), e["method"].as_str().unwrap()))
        .collect();
    assert_eq!(human_ids, json_ids);
    assert_eq!(
        json_ids,
        ["MixedTest::passes", "MixedTest::returnsFalse", "MixedTest::asserts", "MixedTest::fails", "OtherTest::otherPasses"]
    );
    assert!(human.contains("5 tests found"), "{human}");
    assert_eq!((finished(&ev)["total"].as_u64(), finished(&ev)["listed_only"].as_bool()), (Some(5), Some(true)));
    // Discovery reports the line of each test method's declaration.
    let passes = ev.iter().find(|e| e["method"] == "passes").unwrap();
    assert_eq!((passes["file"].as_str().unwrap(), passes["line"].as_u64()), (p.file("MixedTest.tnx").as_str(), Some(3)));

    // A filter runs exactly the selected tests and nothing is compiled for the other file.
    let (code, human, _) = p.run(&["--filter", "MixedTest::passes", "--filter", "OtherTest::otherPasses"]);
    assert_eq!(code, Some(0), "{human}");
    assert_eq!(human_counts(&human), (2, 2, 0));
    let (code, json, _) = p.run(&["--filter", "MixedTest::asserts", "--format", "json"]);
    assert_eq!(code, Some(1));
    let ev = events(&json);
    assert_eq!(json_outcomes(&ev).into_iter().collect::<Vec<_>>(), [("asserts".to_string(), "failed")]);
    assert_eq!(finished(&ev)["total"], 1);

    // An unmatched selector is a collection error in both formats, never an empty success.
    let (code, _, err) = p.run(&["--filter", "MixedTest::missing"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("matched no @Test method"), "{err}");
    let (code, json, _) = p.run(&["--filter", "MixedTest::missing", "--format", "json"]);
    assert_eq!(code, Some(1));
    assert_eq!(finished(&events(&json))["collection_errors"], 1);
}

#[test]
fn the_test_executable_is_removed_after_the_run() {
    let p = Project::new("cleanup");
    p.run(&[]);
    let leftovers: Vec<_> = fs::read_dir(Path::new(&p.0))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".tinox_test_"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}
