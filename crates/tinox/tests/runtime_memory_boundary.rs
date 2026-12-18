//! #804: the runtime memory boundary (`tinox_mem_*`, docs/runtime-memory-boundary.md).
//!
//! - Equivalent initialization, allocation, task threads and shutdown with the Tinox GC, Boehm and the
//!   TINOX_NO_GC instrumentation configuration: identical output, and each binary links the expected
//!   collector.
//! - The public ABI in runtime.h is defined by the compiled runtime object in every configuration.
//! - A release archive builds a program with the repository hidden, uses the runtime it ships
//!   (Bug 545), and a changed runtime.c invalidates the runtime cache.
#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tinox-mem-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// (name, TINOX_GC, TINOX_CFLAGS, links libgc). The TINOX_NO_GC build still links libgc
// (the link line only distinguishes the Tinox GC) but never calls it.
type Config = (&'static str, Option<&'static str>, Option<&'static str>, Option<bool>);
const CONFIGS: [Config; 3] = [
    ("tinox", None, None, Some(false)),
    ("boehm", Some("boehm"), None, Some(true)),
    ("none", Some("boehm"), Some("-DTINOX_NO_GC"), None),
];

#[test]
fn collectors_behave_identically_through_the_boundary() {
    let dir = temp("equiv");
    let fixture = root().join("tests/fixtures/memory_boundary/Main.tnx");
    let mut outputs = Vec::new();
    for (name, gc, cflags, links_libgc) in CONFIGS {
        let exe = dir.join(name);
        let mut build = Command::new(env!("CARGO_BIN_EXE_tinox"));
        build.env_remove("TINOX_GC").env_remove("TINOX_CFLAGS");
        if let Some(v) = gc { build.env("TINOX_GC", v); }
        if let Some(v) = cflags { build.env("TINOX_CFLAGS", v); }
        let out = build.arg("build").arg(&fixture).arg("--release").arg("-o").arg(&exe).output().unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        let ldd = String::from_utf8_lossy(&Command::new("ldd").arg(&exe).output().unwrap().stdout).into_owned();
        if let Some(links) = links_libgc {
            assert_eq!(ldd.contains("libgc.so"), links, "{name}: unexpected collector linkage\n{ldd}");
        }
        for _ in 0..5 {
            let run = Command::new(&exe).output().unwrap();
            assert!(run.status.success(), "{name}: {:?} {}", run.status, String::from_utf8_lossy(&run.stderr));
            outputs.push((name, String::from_utf8_lossy(&run.stdout).into_owned()));
        }
    }
    let first = outputs[0].1.clone();
    assert!(first.ends_with("done\n"), "{first}");
    for (name, out) in &outputs {
        assert_eq!(out, &first, "{name} differs");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn header_functions() -> Vec<String> {
    let header = std::fs::read_to_string(root().join("runtime/runtime.h")).unwrap();
    header
        .lines()
        .filter(|l| !l.starts_with(' ') && !l.starts_with('#') && !l.starts_with("//") && l.contains('(') && l.trim_end().ends_with(");"))
        .filter_map(|l| {
            let name = l[..l.find('(').unwrap()].split(|c: char| c.is_whitespace() || c == '*').rfind(|s| !s.is_empty())?;
            Some(name.to_string())
        })
        .collect()
}

#[test]
fn public_abi_is_defined_in_every_collector_configuration() {
    let names = header_functions();
    assert!(names.len() > 20 && names.contains(&"tinox_thread_attach".to_string()), "{names:?}");
    let dir = temp("abi");
    for (name, gc, cflags, _) in CONFIGS {
        let mut args = vec!["-c", "-O0", "-w", "-DTINOX_TLS"];
        if gc.is_none() { args.push("-DTINOX_LOCAL_GC"); }
        if let Some(f) = cflags { args.push(f); }
        let obj = dir.join(format!("{name}.o"));
        let cc = Command::new("cc").args(&args).arg(root().join("runtime/runtime.c")).arg("-o").arg(&obj).output().unwrap();
        assert!(cc.status.success(), "{name}: {}", String::from_utf8_lossy(&cc.stderr));
        let nm = String::from_utf8_lossy(&Command::new("nm").args(["-g", "--defined-only"]).arg(&obj).output().unwrap().stdout).into_owned();
        let defined: std::collections::HashSet<&str> = nm.lines().filter_map(|l| l.split_whitespace().nth(2)).collect();
        let missing: Vec<&String> = names.iter().filter(|n| !defined.contains(n.as_str())).collect();
        assert!(missing.is_empty(), "{name}: runtime.h functions not defined: {missing:?}");
        // The boundary stays internal: it must not leak into the public ABI.
        assert!(!defined.iter().any(|s| s.starts_with("tinox_mem_")), "{name}: tinox_mem_* exported");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn release_archive_builds_without_the_repository_and_tracks_its_runtime() {
    if Command::new("bwrap").arg("--version").output().is_err() {
        eprintln!("SKIP release archive check (bwrap not installed)");
        return;
    }
    let version = env!("CARGO_PKG_VERSION");
    let compiler = PathBuf::from(env!("CARGO_BIN_EXE_tinox"));
    let dir = temp("archive");
    // Stage exactly what scripts/package-release.sh ships, with this test's compiler.
    let pkg = dir.join(format!("tinox-{version}"));
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::copy(&compiler, pkg.join("tinox")).unwrap();
    for f in ["runtime/runtime.c", "runtime/runtime.h"] {
        std::fs::copy(root().join(f), pkg.join(Path::new(f).file_name().unwrap())).unwrap();
    }
    let cp = Command::new("cp").arg("-r").arg(root().join("crates/tinox-core")).arg(pkg.join("core")).status().unwrap();
    assert!(cp.success());
    let app = dir.join("app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("Main.tnx"), "import tinox.core.option\n\nclass Main\n{\n    fnc main() -> Int32\n    {\n        println(\"ok\")\n        return 0\n    }\n}\n").unwrap();
    let cache = dir.join("cache");
    let run = |label: &str| {
        let out = Command::new("bwrap")
            .args(["--dev-bind", "/", "/", "--tmpfs"])
            .arg(root())
            .arg("--chdir").arg(&app)
            .arg("env").arg("TINOX_CACHE_TRACE=1")
            .arg(format!("TINOX_PATH={}", pkg.join("core").display()))
            .arg(format!("XDG_CACHE_HOME={}", cache.display()))
            .arg(pkg.join("tinox"))
            .args(["run", "Main.tnx", "--force"])
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ok", "{label}: {stderr}");
        assert!(stderr.contains(&format!("runtime source {}", pkg.join("runtime.c").display())), "{label}: wrong runtime\n{stderr}");
        stderr
    };
    let first = run("cold");
    assert!(first.contains("[runtime-cache] miss"), "{first}");
    let warm = run("warm");
    assert!(warm.contains("[runtime-cache] hit"), "{warm}");
    let mut source = std::fs::read_to_string(pkg.join("runtime.c")).unwrap();
    source.push_str("\nint tinox_cache_probe_804(void) { return 804; }\n");
    std::fs::write(pkg.join("runtime.c"), source).unwrap();
    let changed = run("changed runtime");
    assert!(changed.contains("[runtime-cache] miss"), "changed runtime.c must invalidate the cache\n{changed}");
    let _ = std::fs::remove_dir_all(&dir);
}
