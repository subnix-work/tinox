//! Bug 508 (#834): `new X()` for a class that is neither declared nor imported is rejected at the
//! expression in `check` and `build`, in explicit-file and project mode, with the frontend cache cold
//! and warm. Declared, imported and generic construction keep working.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn dir(tag: &str, project: bool) -> Dir {
    let d = std::env::temp_dir().join(format!("tinox-new-unknown-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    if project {
        fs::write(d.join("tinox.toml"), "[package]\ncompiler = \"2.9.11\"\nname = \"newcheck\"\nversion = \"0.1.0\"\nentry = \"Main.tnx\"\n").unwrap();
    }
    Dir(d)
}

fn tinox(d: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tinox"))
        .args(args)
        .current_dir(d)
        .env("TINOX_FRONTEND_CACHE_DIR", d.join(".cache"))
        .env("TINOX_RUNTIME_CACHE_DIR", d.join(".runtime"))
        .env("TINOX_FRONTEND_CACHE", "1")
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

const ABSENT: &str = "class Main {\n    fnc missing() -> Int64 {\n        const a = new Absent()\n        return 0\n    }\n    fnc main() -> Int32 {\n        return 0\n    }\n}\n";

fn rejected(o: &Output, what: &str) {
    let t = text(o);
    assert!(!o.status.success(), "{what} must fail:\n{t}");
    assert!(t.contains("Main.tnx:3:19: error: unknown class 'Absent'"), "{what} must point at the `new` expression:\n{t}");
}

#[test]
fn constructing_an_unknown_class_is_rejected_everywhere() {
    for project in [false, true] {
        let d = dir(if project { "project" } else { "file" }, project);
        fs::write(d.0.join("Main.tnx"), ABSENT).unwrap();
        // Twice each: the second run is served from a warm frontend cache and must report the same error.
        for round in ["cold", "warm"] {
            rejected(&tinox(&d.0, &["check", "Main.tnx"]), &format!("check ({round}, project={project})"));
            rejected(&tinox(&d.0, &["build", "Main.tnx", "-o", "app"]), &format!("build ({round}, project={project})"));
        }
        if project {
            rejected(&tinox(&d.0, &["check"]), "project-wide check");
        }
    }
}

#[test]
fn declared_imported_and_generic_construction_still_work() {
    let d = dir("ok", true);
    fs::write(d.0.join("Point.tnx"), "class Point {\n    var x: Int64\n    fn sum() -> Int64 {\n        return this.x + 1\n    }\n}\n").unwrap();
    fs::write(d.0.join("Box.tnx"), "class Box<T> {\n    var value: T\n}\n").unwrap();
    fs::write(
        d.0.join("Main.tnx"),
        "import Point\nimport Box\n\nclass Main {\n    fnc main() -> Int32 {\n        const p = new Point()\n        p.x = 41\n        const b = new Box<Int64>()\n        b.value = 8\n        println((p.sum() + b.value).toString())\n        return 0\n    }\n}\n",
    )
    .unwrap();
    let check = tinox(&d.0, &["check", "Main.tnx"]);
    assert!(check.status.success(), "{}", text(&check));
    let run = tinox(&d.0, &["run", "Main.tnx"]);
    assert!(run.status.success(), "{}", text(&run));
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim().lines().last(), Some("50"), "{}", text(&run));
}

/// Bug 521 (#877): `new Box<Int64>()` binds `T`, so a field of the wrong type and a wrong number of
/// type arguments are rejected at their expressions.
#[test]
fn explicit_type_arguments_bind_and_are_checked() {
    let d = dir("typeargs", false);
    fs::write(d.0.join("Box.tnx"), "class Box<T> {\n    var value: T\n}\n").unwrap();
    fs::write(
        d.0.join("Main.tnx"),
        "import Box\nclass Main {\n    fnc main() -> Int32 {\n        const s = new Box<String>()\n        s.value = 3\n        const two = new Box<Int64, String>()\n        return 0\n    }\n}\n",
    )
    .unwrap();
    let out = tinox(&d.0, &["check", "Main.tnx"]);
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(t.contains("Main.tnx:5:9: error: expected String, found Int64"), "{t}");
    assert!(t.contains("Main.tnx:6:21: error: 'Box' takes 1 type argument(s), but 2 were given"), "{t}");
}
