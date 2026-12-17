//! Production configuration profile (#815, docs/production-profile.md):
//! - a release build of a project writes a redacted `<output>.config.json`;
//! - an @OIDCRolesAllowed service without its identity settings refuses to start (it used to
//!   look ready and exit on the first protected request);
//! - disabling outgoing TLS verification is visible on stderr, once.
//!
//! Invalid limits and enabled dev endpoints are covered by concurrency_budgets.rs and the
//! summary test below; bounded load with recovery by concurrency_budgets.rs as well.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repo root")
}

fn module_version(module: &str) -> String {
    let manifest = repo_root().join("crates/tinox-core-ext").join(module).join("tinox.toml");
    std::fs::read_to_string(manifest)
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|l| l.trim().strip_prefix("version"))
                .and_then(|rest| rest.trim_start().strip_prefix('='))
                .map(|rest| rest.trim().trim_matches('"').to_string())
        })
        .expect("module version")
}

/// A project consuming the in-tree `modules` through overrides, with `extra` appended to its
/// tinox.toml, built in release mode.
fn project(name: &str, modules: &[&str], extra: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tinox-production-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut toml = format!(
        "[package]\ncompiler = \"2.9.11\"\nname = \"{name}\"\nversion = \"1.2.3\"\ndescription = \"\"\n"
    );
    let mut overrides = String::from("overrides:\n");
    for m in modules {
        let v = module_version(m);
        toml.push_str(&format!("\n[[dependencies]]\ngroup = \"tinox.core\"\nartifactId = \"{m}\"\nversion = \"{v}\"\n"));
        overrides.push_str(&format!(
            "  \"tinox.core:{m}:{v}\": {}\n",
            serde_json::to_string(&repo_root().join("crates/tinox-core-ext").join(m).to_string_lossy()).unwrap()
        ));
    }
    toml.push_str(extra);
    std::fs::write(dir.join("tinox.toml"), toml).unwrap();
    std::fs::write(dir.join("tinox.overrides.yaml"), overrides).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let tinox = env!("CARGO_BIN_EXE_tinox");
    let install = Command::new(tinox).arg("install").current_dir(&dir).output().unwrap();
    assert!(install.status.success(), "install: {}", String::from_utf8_lossy(&install.stderr));
    dir
}

/// An unused port for the compiled default HTTP listener, so a started service never joins the
/// SO_REUSEPORT group of another test's server on 8080.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn build(dir: &Path) -> std::process::Output {
    let out = Command::new(env!("CARGO_BIN_EXE_tinox"))
        .args(["build", "--release", "Main.tnx", "-o", "app"])
        .env("TINOX_PORT", free_port().to_string())
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "build: {}", String::from_utf8_lossy(&out.stderr));
    out
}

const MAIN: &str = "import Ctrl\n\nclass Main\n{\n    fnc main() -> Int32\n    {\n        return 0\n    }\n}\n";

#[test]
fn release_build_writes_a_redacted_configuration_summary() {
    let ctrl = r#"import tinox.core.http_server

class Ctrl
{
    @Config("shop.api.key")
    var apiKey: String

    @GET("/ok")
    fnc ok() -> String
    {
        return "ok"
    }
}
"#;
    let dir = project(
        "summary",
        &["http_server"],
        "\n[database]\ndriver = \"sqlite\"\nurl = \"sqlite://admin:Hunter2Secret@localhost/app.db?key=Hunter2Secret\"\n\n[dev]\nenabled = true\n\n[metrics]\nenabled = true\n",
        &[("Main.tnx", MAIN), ("Ctrl.tnx", ctrl)],
    );
    let out = build(&dir);
    assert!(String::from_utf8_lossy(&out.stderr).contains("Configuration summary: app.config.json (2 warning(s))"));
    let text = std::fs::read_to_string(dir.join("app.config.json")).unwrap();
    assert!(!text.contains("Hunter2Secret"), "secret leaked into the summary:\n{text}");
    let s: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(s["package"], "summary");
    assert_eq!(s["version"], "1.2.3");
    assert_eq!(s["database"]["url"], "sqlite://***@localhost/app.db");
    assert_eq!(s["dev_ui"]["enabled"], true);
    assert_eq!(s["config_keys"], serde_json::json!([{"key": "shop.api.key", "required": true}]));
    assert!(s["endpoints"].as_array().unwrap().iter().any(|e| e["protocol"] == "HTTP"));
    let warnings = s["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w.as_str().unwrap().starts_with("[dev] is enabled")));
    assert!(warnings.iter().any(|w| w.as_str().unwrap().starts_with("[metrics] is enabled")));
    assert!(s["runtime_defaults"].as_array().unwrap().iter().any(|d| d["override"] == "TINOX_BIND_ADDRESS"));

    // A debug build is not a production artifact and writes no summary.
    std::fs::remove_file(dir.join("app.config.json")).unwrap();
    let debug = Command::new(env!("CARGO_BIN_EXE_tinox"))
        .args(["build", "--debug", "Main.tnx", "-o", "app"])
        .env("TINOX_PORT", free_port().to_string())
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(debug.status.success());
    assert!(!dir.join("app.config.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn oidc_guarded_service_without_identity_settings_refuses_to_start() {
    let ctrl = r#"import tinox.core.http_server
import tinox.core.rest.server

class Ctrl
{
    @GET("/admin")
    @OIDCRolesAllowed(["admin"])
    fnc admin() -> String
    {
        return "secret"
    }
}
"#;
    let dir = project("oidc", &["http_server", "rest"], "", &[("Main.tnx", MAIN), ("Ctrl.tnx", ctrl)]);
    build(&dir);
    let summary: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("app.config.json")).unwrap()).unwrap();
    assert_eq!(summary["required_environment"], serde_json::json!(["OIDC_ISSUER", "OIDC_JWKS_URI", "OIDC_AUDIENCE"]));

    let mut cmd = Command::new(dir.join("app"));
    cmd.current_dir(&dir).env_remove("OIDC_ISSUER").env_remove("OIDC_JWKS_URI").env("OIDC_AUDIENCE", "api");
    let out = cmd.stdin(Stdio::null()).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "stderr: {stderr}");
    assert!(stderr.contains("@OIDCRolesAllowed requires environment variable OIDC_ISSUER"), "{stderr}");
    assert!(stderr.contains("@OIDCRolesAllowed requires environment variable OIDC_JWKS_URI"), "{stderr}");
    assert!(!stderr.contains("OIDC_AUDIENCE"), "a set variable is not reported: {stderr}");
    assert!(stderr.contains("2 configuration problem(s); refusing to start"), "{stderr}");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("Started in"), "it must stop before starting");

    // With every setting present it starts (and is stopped by us).
    let mut child = Command::new(dir.join("app"))
        .current_dir(&dir)
        .env("OIDC_ISSUER", "https://idp.invalid/realms/x")
        .env("OIDC_JWKS_URI", "https://idp.invalid/jwks")
        .env("OIDC_AUDIENCE", "api")
        .env("TINOX_BIND_ADDRESS", "127.0.0.1")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(700));
    assert!(child.try_wait().unwrap().is_none(), "a fully configured service must keep running");
    let _ = child.kill();
    let out = child.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("Started in"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn disabling_tls_verification_is_reported_once() {
    let main = r#"import tinox.core.http

class Main
{
    fnc main() -> Int32
    {
        Http::setTlsInsecureSkipVerify(true)
        Http::setTlsInsecureSkipVerify(false)
        Http::setTlsInsecureSkipVerify(true)
        println("configured")
        return 0
    }
}
"#;
    let dir = project("tls", &["http"], "", &[("Main.tnx", main)]);
    build(&dir);
    let out = Command::new(dir.join("app")).current_dir(&dir).output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "configured\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(stderr.matches("TLS certificate verification disabled").count(), 1, "{stderr}");
    assert!(stderr.contains("Http::setTlsInsecureSkipVerify"), "{stderr}");
    let _ = std::fs::remove_dir_all(&dir);
}
