//! #800: the versioned C ABI and ownership contract of runtime/runtime.h (docs/c-abi.md).
//!
//! - tests/fixtures/c_abi/abi.c is compiled by an independent C compiler invocation and linked through
//!   `[native] objects`; the program checks ABI version, scalar width and signedness in both directions,
//!   borrowed/adopted/retained strings and a foreign thread, on the Tinox and the Boehm collector.
//! - scripts/c_abi.py check holds header, recorded baseline and runtime together; temporary copies with
//!   unintended changes must be rejected with an actionable message.
//!
//! The ARM64 lane in check.yml runs this file natively on ARM64.
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("tinox-c-abi-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn text(out: &std::process::Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

const EXPECTED: [&str; 11] = [
    "abi: header=1 runtime=1",
    "args: -128 255 -32768 65535 -2147483648 4294967295 1 233",
    "returns: -1 255 -32768 65535 -2147483648 4294967295 true 128512",
    "wide: 1 18446744073709551615 9223372036854775807 5 40005.25",
    "borrowed: 7 0",
    "adopted: static text | ünïcödé",
    "retained: kept by C 42",
    "concat: 5",
    "attach known: 1",
    "foreign thread: attach=0 chain ok=true",
    "",
];

#[test]
fn native_object_built_independently_follows_the_contract_on_both_collectors() {
    let root = root();
    let dir = temp("fixture");
    // The independent compiler invocation: strict C11, only runtime.h from Tinox.
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let out = Command::new(&cc)
        .args(["-c", "-std=c11", "-Wall", "-Wextra", "-Werror", "-pedantic", "-I"])
        .arg(root.join("runtime"))
        .arg(root.join("tests/fixtures/c_abi/abi.c"))
        .arg("-o")
        .arg(dir.join("abi.o"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{cc} failed:\n{}", text(&out));
    std::fs::copy(root.join("tests/fixtures/c_abi/Main.tnx"), dir.join("Main.tnx")).unwrap();
    std::fs::write(
        dir.join("tinox.toml"),
        format!(
            "[package]\ncompiler = \"{}\"\nname = \"c_abi\"\nversion = \"0.1.0\"\n\n[native]\nobjects = [\"abi.o\"]\nlibs = [\"pthread\"]\n",
            env!("CARGO_PKG_VERSION")
        ),
    )
    .unwrap();
    for collector in ["tinox", "boehm"] {
        let app = dir.join(format!("app-{collector}"));
        let out = Command::new(env!("CARGO_BIN_EXE_tinox"))
            .current_dir(&dir)
            .env("TINOX_GC", collector)
            .args(["build", "Main.tnx", "-o"])
            .arg(&app)
            .output()
            .unwrap();
        assert!(out.status.success(), "{collector} build failed:\n{}", text(&out));
        for run in 0..5 {
            let out = Command::new(&app).output().unwrap();
            assert!(out.status.success(), "{collector} run {run}: {:?}\n{}", out.status, text(&out));
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert_eq!(stdout.split('\n').collect::<Vec<_>>(), EXPECTED, "{collector} run {run}\n{}", text(&out));
        }
    }
}

fn abi_check(args: &[&str]) -> std::process::Output {
    Command::new("python3").arg(root().join("scripts/c_abi.py")).arg("check").args(args).output().unwrap()
}

#[test]
fn header_baseline_and_runtime_agree() {
    let out = abi_check(&[]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("header, baseline and runtime agree (tinox, boehm)"), "{}", text(&out));
}

/// Writes `file` (runtime.h or runtime.c) with `from` replaced by `to` and returns its path.
fn altered(dir: &Path, file: &str, from: &str, to: &str) -> PathBuf {
    let source = std::fs::read_to_string(root().join("runtime").join(file)).unwrap();
    assert!(source.contains(from), "{file} no longer contains `{from}`");
    let path = dir.join(file);
    std::fs::write(&path, source.replacen(from, to, 1)).unwrap();
    path
}

fn rejected(args: &[&str], needles: &[&str]) {
    let out = abi_check(args);
    let t = text(&out);
    assert!(!out.status.success(), "unintended change accepted ({args:?}):\n{t}");
    for n in needles {
        assert!(t.contains(n), "expected `{n}` in:\n{t}");
    }
}

#[test]
fn unintended_header_or_symbol_changes_are_rejected() {
    let dir = temp("changes");
    let s = |p: &PathBuf| p.to_str().unwrap().to_string();

    // A changed declaration without a version bump.
    let h = altered(&dir.join(""), "runtime.h", "int64_t tinox_map_len(void* map);", "int32_t tinox_map_len(void* map);");
    rejected(&["--header", &s(&h)], &[
        "changed: int64_t tinox_map_len(void* map)  ->  int32_t tinox_map_len(void* map)",
        "set TINOX_ABI_VERSION to 2",
        "runtime.c does not compile against runtime.h",
    ]);

    // A removed declaration without a version bump.
    let h = altered(&dir, "runtime.h", "void tinox_print_newline(void);\n", "");
    rejected(&["--header", &s(&h)], &["removed: void tinox_print_newline(void)", "set TINOX_ABI_VERSION to 2"]);

    // A new declaration the runtime does not define.
    let h = altered(&dir, "runtime.h", "void tinox_print_newline(void);", "void tinox_print_newline(void);\nvoid tinox_print_tab(void);");
    rejected(&["--header", &s(&h)], &[
        "added: void tinox_print_tab(void)",
        "not exported by the tinox runtime: tinox_print_tab",
        "python3 scripts/c_abi.py bless",
    ]);

    // A public function that stopped being exported.
    let c = altered(&dir, "runtime.c", "int64_t tinox_string_length(const char* str) {", "static int64_t tinox_string_length(const char* str) {");
    rejected(&["--runtime", &s(&c)], &["tinox_string_length"]);

    // A definition whose type differs from the header.
    let c = altered(&dir, "runtime.c", "int64_t tinox_abi_version(void) {", "int tinox_abi_version(void) {");
    rejected(&["--runtime", &s(&c)], &["runtime.c does not compile against runtime.h", "tinox_abi_version"]);
}

#[test]
fn incompatible_extern_signature_names_the_way_out() {
    let dir = temp("diag");
    std::fs::write(
        dir.join("Main.tnx"),
        "extern fn f(cb: fnc(Int64) -> Int64) -> Int64\n\nclass Main\n{\n    fnc main() -> Int32 { return 0 }\n}\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tinox")).arg("check").arg(dir.join("Main.tnx")).output().unwrap();
    let t = text(&out);
    assert!(!out.status.success());
    assert!(t.contains("extern fn `f`: parameter `cb` uses function types"), "{t}");
    assert!(t.contains("wrap the C function in one taking and returning only scalars, `String` or `Int64` handles (see docs/c-abi.md)"), "{t}");
}
