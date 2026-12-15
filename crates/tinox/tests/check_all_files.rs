//! Issue #475: `tinox check` without a file argument checks every source file
//! of the project, not only the code reachable from the entry point.

use std::fs;
use std::process::Command;

fn project(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("tinox-check-all-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("tinox.toml"),
        format!("[package]\ncompiler = \"{}\"\nname = \"checkall\"\nversion = \"0.1.0\"\n", env!("CARGO_PKG_VERSION")),
    )
    .unwrap();
    fs::write(
        dir.join("src/Main.tnx"),
        "class Main\n{\n    fnc main() -> Int32\n    {\n        return 0\n    }\n}\n",
    )
    .unwrap();
    dir
}

#[test]
fn check_reports_errors_in_files_not_reachable_from_main() {
    let dir = project("broken");
    fs::write(dir.join("src/Unused.tnx"), "class Unused\n{\n    fn f() -> Int64\n    {\n        return \"x\"\n    }\n}\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tinox")).arg("check").current_dir(&dir).output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("Unused.tnx"), "{text}");
}

#[test]
fn check_success_message_states_what_was_checked() {
    let dir = project("ok");
    fs::write(dir.join("src/Other.tnx"), "class Other\n{\n    fn f() -> Int64\n    {\n        return 1\n    }\n}\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tinox")).arg("check").current_dir(&dir).output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{text}");
    assert!(text.contains("checked 2 source files"), "{text}");
}

fn shared_project(name: &str) -> std::path::PathBuf {
    let dir = project(name);
    let tests = dir.join("tests");
    fs::create_dir(&tests).unwrap();
    for entry in ["Alpha", "Beta"] {
        fs::write(
            tests.join(format!("{entry}.tnx")),
            format!("import Shared\nclass {entry} {{}}\n"),
        )
        .unwrap();
    }
    fs::write(tests.join("Shared.tnx"), "import Value\nclass Shared {}\n").unwrap();
    fs::write(
        tests.join("Value.tnx"),
        "class Value {\n    fn sum(a: Int64, b: Int64) -> Int64 {\n        return a + b\n    }\n}\n",
    )
    .unwrap();
    dir
}

fn trace_check(dir: &std::path::Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_tinox"))
        .arg("check")
        .args(args)
        .current_dir(dir)
        .env("TINOX_TIMINGS", "1")
        .env("TINOX_FRONTEND_CACHE", "0")
        .output()
        .unwrap();
    (out.status.success(), String::from_utf8(out.stderr).unwrap())
}

#[test]
fn shared_imports_are_checked_once_even_with_the_disk_cache_disabled() {
    let dir = shared_project("shared");
    let manifest = dir.join("tinox.toml");
    let config = fs::read_to_string(&manifest).unwrap();
    fs::write(
        manifest,
        format!("{config}\n[analysis]\nlevel = \"warn\"\nmax_params = 1\n"),
    )
    .unwrap();
    let (ok, log) = trace_check(&dir, &[]);
    assert!(ok, "{log}");
    // Main, Alpha, Beta, Shared and Value. Alpha and Beta have independent programs.
    assert_eq!(
        log.matches("[frontend-timing] file-typecheck ").count(),
        5,
        "{log}"
    );
    assert_eq!(log.matches("max_params = 1").count(), 1, "{log}");
    let (ok, log) = trace_check(&dir, &["tests/Beta.tnx"]);
    assert!(ok, "{log}");
    assert_eq!(
        log.matches("[frontend-timing] file-typecheck ").count(),
        3,
        "{log}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shared_failures_block_each_program_and_independent_errors_are_preserved() {
    let dir = shared_project("shared-errors");
    fs::write(
        dir.join("tests/Value.tnx"),
        "class Value {\n    fn bad() -> Int64 {\n        return missingValue\n    }\n}\n",
    )
    .unwrap();
    let (ok, log) = trace_check(&dir, &[]);
    assert!(!ok, "{log}");
    assert!(log.contains("Value.tnx") && log.contains("missingValue"), "{log}");
    // Only Main should reach whole-program checking, even on a visibility cache hit.
    assert_eq!(log.matches("[frontend-timing] typecheck ").count(), 1, "{log}");

    fs::write(dir.join("tests/Value.tnx"), "class Value {}\n").unwrap();
    for (entry, other) in [("Alpha", "Beta"), ("Beta", "Alpha")] {
        fs::write(dir.join(format!("tests/{entry}.tnx")), format!("import Shared\nclass {entry} {{\n    fnc value() -> Int64 {{ return 1 }}\n    fn bad() -> Int64 {{\n        return {other}::value()\n    }}\n}}\n")).unwrap();
    }
    // Compare all fields, including locations and import notes, with isolated checks.
    let diagnostics = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_tinox"))
            .args(["check", "--json"])
            .args(args)
            .current_dir(&dir)
            .env("TINOX_FRONTEND_CACHE_DIR", dir.join(".cache"))
            .output()
            .unwrap();
        assert!(!out.status.success());
        let reply: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        reply["diagnostics"].as_array().unwrap().clone()
    };
    let mut expected = diagnostics(&["tests/Alpha.tnx"]);
    expected.extend(diagnostics(&["tests/Beta.tnx"]));
    assert_eq!(expected.len(), 2);
    assert!(expected
        .iter()
        .all(|d| d["message"].as_str().unwrap().contains("unresolved")));
    assert_eq!(diagnostics(&[]), expected);
    fs::remove_dir_all(dir).unwrap();
}
