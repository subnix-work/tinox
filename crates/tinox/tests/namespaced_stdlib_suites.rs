//! Bug 514 (#850): the namespace-mirrored stdlib test suites (`tests/<namespace-path>/<Type>Test.tnx`)
//! must collect and pass when run directly. A suite that silently collects zero tests is a failure here,
//! not a pass: the exact test count is asserted.

use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn run_suite(rel: &str, expected: usize) {
    let out = Command::new(env!("CARGO_BIN_EXE_tinox")).args(["test", rel]).current_dir(repo_root()).output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{rel} failed:\n{text}");
    assert!(
        text.contains(&format!("{expected} tests — {expected} passed, 0 failed")),
        "{rel} must collect and pass exactly {expected} tests:\n{text}"
    );
    assert!(text.contains("0 collection errors"), "{text}");
}

#[test]
fn core_array_suite_collects_through_its_directory_import() {
    run_suite("crates/tinox-core/tests/tinox/core/array/ArraysTest.tnx", 2);
}

#[test]
fn extended_crypto_suite_collects_through_its_directory_import() {
    run_suite("crates/tinox-core-ext/crypto/tests/tinox/core/crypto/CryptoTest.tnx", 2);
}
