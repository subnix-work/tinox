//! #742: a route with `@Auth("bearer")` and no `AuthValidator` in the program used to compile and then answer 401 to
//! every request. It is a compile error now, and a program that defines (and imports) the validator still builds.

use std::path::{Path, PathBuf};
use std::process::Command;

const CONTROLLER: &str = r#"import tinox.core.http_server

class Ctl
{
    @GET
    @Path("/secret")
    @Auth("bearer")
    fn secret(@HttpContext ctx: HttpContext) -> HttpContext
    {
        ctx.response.json("{}")
        return ctx
    }
}
"#;

const VALIDATOR: &str = r#"class AuthValidator
{
    fnc validate(authType: String, credential: String) -> Bool
    {
        return credential == "ok"
    }
}
"#;

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let module = root.join("crates/tinox-core-ext/http_server");
    let version = std::fs::read_to_string(module.join("tinox.toml"))
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("version = ").map(|v| v.trim_matches('"').to_string()))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("tinox-auth-diag-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("tinox.toml"),
        format!(
            "[package]\ncompiler = \"{}\"\nname = \"authdiag\"\nversion = \"0.0.0\"\ndescription = \"\"\n\n[[dependencies]]\ngroup = \"tinox.core\"\nartifactId = \"http_server\"\nversion = \"{version}\"\n\n[[overrides]]\ngroup = \"tinox.core\"\nartifactId = \"http_server\"\npath = \"{}\"\n",
            env!("CARGO_PKG_VERSION"),
            module.display()
        ),
    )
    .unwrap();
    for (file, text) in files {
        std::fs::write(dir.join("src").join(file), text).unwrap();
    }
    let install = Command::new(env!("CARGO_BIN_EXE_tinox")).arg("install").current_dir(&dir).output().unwrap();
    assert!(install.status.success(), "{}", String::from_utf8_lossy(&install.stderr));
    dir
}

fn check(dir: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_tinox")).args(["check", "src/Main.tnx"]).current_dir(dir).output().unwrap();
    (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[test]
fn auth_without_a_validator_is_a_compile_error() {
    let dir = project("missing", &[("Main.tnx", "import Ctl\n\nclass Main\n{\n    fnc main() -> Int32 { return 0 }\n}\n"), ("Ctl.tnx", CONTROLLER)]);
    let (ok, out) = check(&dir);
    assert!(!ok, "{out}");
    assert!(out.contains("no AuthValidator") && out.contains("Ctl.secret") && out.contains("every request would be rejected"), "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auth_with_an_imported_validator_builds() {
    let dir = project(
        "present",
        &[
            ("Main.tnx", "import Ctl\nimport AuthValidator\n\nclass Main\n{\n    fnc main() -> Int32 { return 0 }\n}\n"),
            ("Ctl.tnx", CONTROLLER),
            ("AuthValidator.tnx", VALIDATOR),
        ],
    );
    let (ok, out) = check(&dir);
    assert!(ok, "{out}");
    let _ = std::fs::remove_dir_all(&dir);
}
