//! Release qualification of the LLVM toolchain (#796, docs/llvm-toolchain.md).
//!
//! Every case runs `tinox build` with PATH set to an isolated toolchain: symlinks to everything in
//! /usr/bin except `opt`, which each case replaces (absent, not executable, crashing, rejecting
//! its arguments, rejecting the IR, or the real one). The passing case keeps its toolchain record
//! in target/qualification/llvm-toolchain/<arch>.json.
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PROGRAM: &str = "class Main\n{\n    fnc main() -> Int32\n    {\n        println(\"qualified\")\n        return 0\n    }\n}\n";

struct Fixture {
    root: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Fixture {
    fn new(tag: &str) -> Option<Fixture> {
        if !Path::new("/usr/bin/opt").exists() {
            eprintln!("SKIP llvm qualification (no /usr/bin/opt)");
            return None;
        }
        let root = std::env::temp_dir().join(format!("tinox-qualify-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("project")).unwrap();
        for entry in fs::read_dir("/usr/bin").unwrap() {
            let entry = entry.unwrap();
            if entry.file_name() != "opt" {
                symlink(entry.path(), root.join("bin").join(entry.file_name())).unwrap();
            }
        }
        fs::write(root.join("project/Main.tnx"), PROGRAM).unwrap();
        Some(Fixture { root })
    }

    fn opt_script(&self, body: &str) {
        let path = self.root.join("bin/opt");
        let _ = fs::remove_file(&path);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn real_opt(&self) {
        let _ = fs::remove_file(self.root.join("bin/opt"));
        symlink("/usr/bin/opt", self.root.join("bin/opt")).unwrap();
    }

    fn output(&self) -> PathBuf {
        self.root.join("project/app")
    }

    fn record(&self) -> PathBuf {
        self.root.join("project/app.toolchain.json")
    }

    /// Builds with an executable from an earlier build already in place.
    fn build(&self, qualify: bool) -> Output {
        if !self.output().exists() {
            fs::write(self.output(), "#!/bin/sh\necho stale\n").unwrap();
            fs::set_permissions(self.output(), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tinox"));
        cmd.args(["build", "Main.tnx", "-o", "app"]).current_dir(self.root.join("project"))
            .env("PATH", self.root.join("bin")).env("TINOX_CACHE_TRACE", "1");
        if qualify {
            cmd.arg("--qualify");
        }
        cmd.output().unwrap()
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// A qualification build that must fail: visible error code, no executable, no record.
fn assert_rejected(fx: &Fixture, code: &str) {
    let out = fx.build(true);
    let err = stderr(&out);
    assert!(!out.status.success(), "qualification build succeeded:\n{err}");
    assert!(err.contains(&format!("error[{code}]")), "expected {code}:\n{err}");
    assert!(!err.contains("Compiled successfully"), "{err}");
    assert!(!fx.output().exists(), "the earlier executable survived a failed qualification build");
    assert!(!fx.record().exists());
}

#[test]
fn absent_opt_is_a_warned_fallback_in_development_and_an_error_when_qualifying() {
    let Some(fx) = Fixture::new("absent") else { return };
    let out = fx.build(false);
    let err = stderr(&out);
    assert!(out.status.success(), "{err}");
    assert!(err.contains("warning: generated LLVM IR is not verified: `opt` was not found on PATH"), "{err}");
    assert!(err.contains("warning: release build without `opt -O3`"), "{err}");
    assert_rejected(&fx, "TINOX-LLVM-TOOL-MISSING");
}

#[test]
fn a_cached_development_build_is_not_reused_by_a_failing_qualification_build() {
    let Some(fx) = Fixture::new("cache") else { return };
    fx.real_opt();
    let out = fx.build(false);
    assert!(out.status.success(), "{}", stderr(&out));
    let again = fx.build(false);
    assert!(again.status.success(), "{}", stderr(&again));
    assert!(stderr(&again).contains("[build-cache] hit"), "the development build was not cached:\n{}", stderr(&again));
    fs::remove_file(fx.root.join("bin/opt")).unwrap();
    assert_rejected(&fx, "TINOX-LLVM-TOOL-MISSING");
}

#[test]
fn non_executable_opt_fails_qualification() {
    let Some(fx) = Fixture::new("noexec") else { return };
    fx.opt_script("exit 0");
    fs::set_permissions(fx.root.join("bin/opt"), fs::Permissions::from_mode(0o644)).unwrap();
    assert_rejected(&fx, "TINOX-LLVM-TOOL-NOT-EXECUTABLE");
}

#[test]
fn crashing_opt_fails_in_both_modes() {
    let Some(fx) = Fixture::new("crash") else { return };
    fx.opt_script("kill -SEGV $$");
    assert_rejected(&fx, "TINOX-LLVM-TOOL-FAILED");
    let out = fx.build(false);
    let err = stderr(&out);
    assert!(!out.status.success() && err.contains("killed by signal 11"), "{err}");
}

#[test]
fn opt_rejecting_its_invocation_is_not_reported_as_invalid_ir() {
    let Some(fx) = Fixture::new("args") else { return };
    // `--version` works, the verifier invocation is refused like an unknown option.
    fx.opt_script("case \"$1\" in --version) exec /usr/bin/opt --version;; esac\necho \"opt: Unknown command line argument '$1'.\" >&2\nexit 1");
    assert_rejected(&fx, "TINOX-LLVM-TOOL-FAILED");
}

#[test]
fn invalid_ir_is_reported_as_a_codegen_bug() {
    let Some(fx) = Fixture::new("invalid") else { return };
    // Corrupt the module the compiler generated, then let the real verifier judge it.
    fx.opt_script("for a; do last=$a; done\ncase \"$*\" in *passes=verify*) printf 'define i32 @broken() {\\n  ret i64 0\\n}\\n' >> \"$last\";; esac\nexec /usr/bin/opt \"$@\"");
    assert_rejected(&fx, "TINOX-LLVM-VERIFIER");
    let err = stderr(&fx.build(true));
    assert!(err.contains("value doesn't match function result type"), "{err}");
}

#[test]
fn a_passing_qualification_build_records_its_toolchain() {
    let Some(fx) = Fixture::new("pass") else { return };
    fx.real_opt();
    let out = fx.build(true);
    let err = stderr(&out);
    assert!(out.status.success(), "{err}");
    assert!(!err.contains("warning:"), "{err}");
    let run = Command::new(fx.output()).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), "qualified\n");
    let record: serde_json::Value = serde_json::from_str(&fs::read_to_string(fx.record()).unwrap()).unwrap();
    assert_eq!(record["ir_verified"], true);
    assert_eq!(record["optimization"], "Release");
    for tool in ["opt", "llc", "cc"] {
        assert!(record["tools"][tool].as_str().is_some_and(|v| !v.is_empty()), "{record}");
        assert!(record["paths"][tool].as_str().is_some_and(|p| Path::new(p).is_file()), "{record}");
    }
    assert!(record["tools"]["opt"].as_str().unwrap().contains("LLVM version"), "{record}");
    let triple = record["target_triple"].as_str().unwrap();
    assert!(triple.starts_with(std::env::consts::ARCH), "{triple}");
    // Keep the record of this machine's toolchain (CI uploads it as qualification evidence).
    let kept = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/qualification/llvm-toolchain");
    fs::create_dir_all(&kept).unwrap();
    fs::copy(fx.record(), kept.join(format!("{}.json", std::env::consts::ARCH))).unwrap();
    assert_eq!(record["flags"]["opt"], serde_json::json!(["-O3"]));
    assert_eq!(record["flags"]["llc"][0], "-O3");
    assert!(record["flags"]["runtime_cc"].as_array().unwrap().iter().any(|f| f == "-O3"), "{record}");
    // A second qualification build does not reuse the first one's cached executable.
    let again = fx.build(true);
    let err = stderr(&again);
    assert!(again.status.success(), "{err}");
    assert!(!err.contains("[build-cache] hit"), "a qualification build reused the build cache:\n{err}");
}

#[test]
fn qualification_rejects_debug_builds() {
    let Some(fx) = Fixture::new("debug") else { return };
    fx.real_opt();
    let out = Command::new(env!("CARGO_BIN_EXE_tinox"))
        .args(["build", "Main.tnx", "-o", "app", "--debug", "--qualify"])
        .current_dir(fx.root.join("project")).env("PATH", fx.root.join("bin")).output().unwrap();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("a qualification build is a release build"), "{}", stderr(&out));
}
