//! #806: observable aliasing and copy semantics of list, map and stdlib sort operations.
//!
//! `tests/fixtures/collection_contracts` exercises every covered operation with empty,
//! singleton, duplicate and nested inputs. It checks the return value and the original,
//! then mutates the result to tell independent copies from shared ones. Its `// expect:`
//! lines are the contract, and they must hold in Debug and Release builds alike. The same
//! contract is published as `collection_contracts` in `tinox reference`, and every key there
//! must name a real builtin.
use std::path::Path;
use std::process::Command;

fn fixture() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/collection_contracts/Main.tnx")
}

#[test]
fn collection_contracts_hold_in_debug_and_release() {
    let source = std::fs::read_to_string(fixture()).unwrap();
    let expected: Vec<&str> = source.lines().filter_map(|l| l.strip_prefix("// expect: ")).collect();
    assert!(expected.len() > 30, "expect lines missing");
    let dir = std::env::temp_dir().join(format!("tinox-collection-contracts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for profile in ["--debug", "--release"] {
        let exe = dir.join(profile.trim_start_matches('-'));
        let build = Command::new(env!("CARGO_BIN_EXE_tinox"))
            .args(["build", fixture().to_str().unwrap(), profile, "-o"])
            .arg(&exe)
            .output()
            .unwrap();
        assert!(build.status.success(), "{profile}: {}", String::from_utf8_lossy(&build.stderr));
        let run = Command::new(&exe).output().unwrap();
        assert!(run.status.success(), "{profile}: {}", String::from_utf8_lossy(&run.stderr));
        let stdout = String::from_utf8_lossy(&run.stdout);
        let actual: Vec<&str> = stdout.lines().collect();
        assert_eq!(actual, expected, "{profile} build differs from the documented contract");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reference_publishes_a_contract_for_real_builtins_only() {
    let out = Command::new(env!("CARGO_BIN_EXE_tinox")).arg("reference").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let builtins = value["builtins"].as_object().unwrap();
    let contracts = value["collection_contracts"].as_object().unwrap();
    for key in ["List_sort", "List_reverse", "List_slice", "List_filter", "List_map", "List_push", "Map_keys", "Map_values"] {
        assert!(contracts.contains_key(key), "no contract for {key}");
    }
    for key in contracts.keys() {
        assert!(builtins.contains_key(key), "contract for unknown builtin {key}");
    }
}
