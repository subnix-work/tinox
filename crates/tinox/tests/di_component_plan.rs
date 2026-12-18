//! Component plan diagnostics (#788): a cycle, a missing provider, an ambiguous provider and an
//! invalid scope relationship fail `tinox check` and `tinox build` with the documented message,
//! before any native code is linked.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Workspace(PathBuf);
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn project(tag: &str, files: &[(&str, &str)]) -> Workspace {
    let dir = std::env::temp_dir().join(format!("tinox-di-plan-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("tinox.toml"),
        format!("[package]\ncompiler = \"{}\"\nname = \"di_plan\"\nversion = \"0.0.0\"\n\n[analysis]\nlevel = \"off\"\n", env!("CARGO_PKG_VERSION")),
    )
    .unwrap();
    for (name, source) in files {
        std::fs::write(dir.join(name), source).unwrap();
    }
    Workspace(dir)
}

fn fails_with(dir: &Path, expected: &str) {
    for args in [vec!["check", "Main.tnx"], vec!["build", "Main.tnx", "-o", "app"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_tinox")).args(&args).current_dir(dir).output().unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(!out.status.success(), "{args:?} succeeded:\n{text}");
        assert!(text.contains(expected), "{args:?}: expected {expected:?} in:\n{text}");
    }
    assert!(!dir.join("app").exists(), "a binary was linked");
    assert!(!dir.join("app.ll").exists(), "IR was emitted");
}

const MAIN: &str = "import A\nclass Main { fnc main() -> Int32 { return 0 } }\n";

#[test]
fn cycle_is_reported_with_its_path() {
    let p = project("cycle", &[
        ("Main.tnx", MAIN),
        ("A.tnx", "import B\n@ApplicationComponent class A { @Inject var b: B }\n"),
        ("B.tnx", "import C\n@ApplicationComponent class B { @Inject var c: C }\n"),
        ("C.tnx", "import A\n@Startup class C { @Inject var a: A }\n"),
    ]);
    fails_with(&p.0, "Cyclic @Inject dependency: A -> B -> C -> A");
}

#[test]
fn missing_provider_names_the_field() {
    let p = project("missing", &[
        ("Main.tnx", MAIN),
        ("A.tnx", "import Plain\n@ApplicationComponent class A { @Inject var plain: Plain }\n"),
        ("Plain.tnx", "class Plain { var x: Int64 = 0 }\n"),
    ]);
    fails_with(&p.0, "Missing provider for @Inject 'A.plain'");
}

#[test]
fn ambiguous_provider_asks_for_a_qualifier() {
    let p = project("ambiguous", &[
        ("Main.tnx", MAIN),
        ("Store.tnx", "interface Store { fn get() -> Int64 }\n"),
        ("One.tnx", "import Store\n@ApplicationComponent class One implements Store { fn get() -> Int64 { return 1 } }\n"),
        ("Two.tnx", "import Store\n@ApplicationComponent class Two implements Store { fn get() -> Int64 { return 2 } }\n"),
        ("A.tnx", "import Store\nimport One\nimport Two\n@ApplicationComponent class A { @Inject var store: Store }\n"),
    ]);
    fails_with(&p.0, "Ambiguous providers for @Inject 'A.store': One, Two");
}

#[test]
fn singleton_cannot_capture_a_request_component() {
    let p = project("scope", &[
        ("Main.tnx", MAIN),
        ("R.tnx", "@HttpRequestScoped class R { var n: Int64 = 0 }\n"),
        ("A.tnx", "import R\n@Startup class A { @Inject var r: R }\n"),
    ]);
    fails_with(&p.0, "Singleton cannot capture request-scoped state: A.r -> R");
}
