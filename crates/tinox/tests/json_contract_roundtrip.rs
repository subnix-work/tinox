//! The JSON field contract of @JsonSerializable classes (#789, Bugs 564-567), checked with an
//! independent JSON reader (serde_json), in Debug and Release: wire names (@JsonField), exclusion
//! (@DoNotSerialize: not written, still read), nullable references versus empty values, nested
//! DTOs, lists and numeric JsonValue fields. A REST round also checks request validation, response
//! bodies and `tinox contract` against the same wire names.

use serde_json::{json, Value};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

struct Workspace(PathBuf);
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_dir(source: &Path, target: &Path) {
    std::fs::create_dir_all(target).unwrap();
    for e in std::fs::read_dir(source).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), target.join(e.file_name())).unwrap();
        }
    }
}

/// A project consuming the in-tree `json` (and `http_server`) sources.
fn workspace(tag: &str, modules: &[&str]) -> Workspace {
    let dir = std::env::temp_dir().join(format!("tinox-json-contract-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for module in modules {
        copy_dir(
            &repo_root().join("crates/tinox-core-ext").join(module).join("tinox"),
            &dir.join(".tinox/deps/tinox.core").join(module).join("checkout/tinox"),
        );
    }
    std::fs::write(
        dir.join("tinox.toml"),
        format!("[package]\ncompiler = \"{}\"\nname = \"json_contract\"\nversion = \"0.0.0\"\n\n[analysis]\nlevel = \"off\"\n", env!("CARGO_PKG_VERSION")),
    )
    .unwrap();
    Workspace(dir)
}

fn build(dir: &Path, exe: &str, debug: bool, envs: &[(&str, String)]) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tinox"));
    cmd.args(["build", "Main.tnx", "-o", exe]).current_dir(dir);
    if debug {
        cmd.arg("--debug");
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "build failed:\n{}", text(&out));
}

fn parse(line: &str) -> Value {
    serde_json::from_str(line).unwrap_or_else(|e| panic!("not valid JSON ({e}): {line}"))
}

#[test]
fn dto_round_trip_through_an_independent_reader_in_debug_and_release() {
    let work = workspace("roundtrip", &["json"]);
    for f in ["Entity", "Inner", "Outer", "Main"] {
        std::fs::copy(repo_root().join(format!("tests/fixtures/json_contract/{f}.tnx")), work.0.join(format!("{f}.tnx"))).unwrap();
    }
    for debug in [false, true] {
        let exe = if debug { "app-debug" } else { "app-release" };
        build(&work.0, exe, debug, &[]);
        let run = Command::new(work.0.join(exe)).current_dir(&work.0).output().unwrap();
        assert!(run.status.success(), "{exe} failed:\n{}", text(&run));
        let out = String::from_utf8(run.stdout).unwrap();
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 8, "{exe}:\n{out}");

        let full = parse(lines[0]);
        assert_eq!(parse(lines[1]), full, "{exe}: round trip changed the document");
        // serde_json sorts keys, so the order is checked on the text.
        let order = ["id", "display_name", "inner", "maybeInner", "items", "tags", "nums", "meta", "extra", "note", "count"];
        let mut keys: Vec<&str> = full.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        let mut expected = order.to_vec();
        expected.sort_unstable();
        assert_eq!(keys, expected, "{exe}: wire names only, excluded field absent");
        let positions: Vec<usize> = order.iter().map(|k| lines[0].find(&format!("\"{k}\":")).unwrap()).collect();
        assert!(positions.windows(2).all(|w| w[0] < w[1]), "{exe}: inherited field first, then declaration order: {}", lines[0]);
        assert_eq!(full["display_name"], "Ada");
        assert_eq!(full["inner"]["label"], "a \"q\" é");
        assert_eq!(full["items"][1], json!({"label": "b", "score": -2.5}));
        assert_eq!(full["nums"], json!([1, -2, 9007199254740993_u64]));
        assert_eq!(full["meta"]["big"], json!(12345678901234567_u64));
        assert_eq!(full["meta"]["neg"], json!(-9007199254740993_i64));
        assert_eq!(full["meta"]["f"].as_f64(), Some(1.5e300));
        assert_eq!(full["meta"]["tiny"].as_f64(), Some(5e-324));
        assert_eq!(full["meta"]["huge"].as_f64(), Some(9223372036854775808.0), "{exe}: beyond Int64 stays a number");
        assert_eq!(full["meta"]["arr"], json!([1, 2.25, true]));
        assert_eq!(full["extra"], json!([0]));
        assert_eq!(full["note"], "", "{exe}: an empty string is not null");
        assert_eq!(full["count"], 42);
        assert_eq!(lines[2], "secret-after-roundtrip=", "{exe}: an excluded field is not written");

        let empty = parse(lines[3]);
        assert_eq!(parse(lines[4]), empty, "{exe}: nulls survive the round trip");
        for key in ["maybeInner", "extra", "note", "count"] {
            assert_eq!(empty[key], Value::Null, "{exe}: {key}");
        }
        assert_eq!(empty["meta"], 0);
        assert_eq!(lines[5], "nulls=true,true");

        let input = parse(lines[6]);
        assert_eq!(input["display_name"], "Bob", "{exe}: input is read under the wire name only");
        assert_eq!(input["meta"], 7);
        assert_eq!(input["note"], Value::Null);
        assert_eq!(lines[7], "secret-from-input=in note-missing-null=true");
    }
}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn post(url: &str, body: &str) -> (u16, Value) {
    let out = Command::new("curl")
        .args(["-sS", "--max-time", "3", "-w", "\n%{http_code}", "-H", "Content-Type: application/json", "--data-binary", body, url])
        .output()
        .unwrap();
    assert!(out.status.success(), "curl: {}", String::from_utf8_lossy(&out.stderr));
    let t = String::from_utf8(out.stdout).unwrap();
    let (body, status) = t.rsplit_once('\n').unwrap();
    (status.parse().unwrap(), parse(body))
}

#[test]
fn rest_bodies_validation_and_contract_use_wire_names() {
    if Command::new("curl").arg("--version").stdout(Stdio::null()).status().is_err() {
        eprintln!("SKIP json contract REST round (curl not installed)");
        return;
    }
    let work = workspace("rest", &["http_server", "json"]);
    for (name, source) in [
        ("Main.tnx", "import Ctrl\nclass Main { fnc main() -> Int32 { return 0 } }\n"),
        (
            "Profile.tnx",
            "import tinox.core.json\n@JsonSerializable\nclass Profile {\n    var id: Int64\n    @JsonField(\"display_name\")\n    @Length(1, 5)\n    var displayName: String\n    @DoNotSerialize\n    var password: String\n}\n",
        ),
        (
            "Ctrl.tnx",
            "import tinox.core.http_server\nimport Profile\n@ApplicationComponent\nclass Ctrl {\n    @POST\n    @Path(\"/profile\")\n    fn save(@PostParam p: Profile) -> Profile {\n        if (p.password != \"pw\") { throw \"password was not read\" }\n        return p\n    }\n}\n",
        ),
    ] {
        std::fs::write(work.0.join(name), source).unwrap();
    }
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    build(&work.0, "server", false, &[("TINOX_PORT", port.to_string())]);

    let contract = Command::new(env!("CARGO_BIN_EXE_tinox")).args(["contract", "Main.tnx"]).current_dir(&work.0).output().unwrap();
    assert!(contract.status.success(), "{}", text(&contract));
    let contract: serde_yaml::Value = serde_yaml::from_slice(&contract.stdout).unwrap();
    let response = &contract["components"]["schemas"]["Profile"]["properties"];
    assert!(response.get("display_name").is_some() && response.get("displayName").is_none(), "{response:?}");
    assert!(response.get("password").is_none(), "an excluded field is not part of the response: {response:?}");
    let request = &contract["components"]["schemas"]["tinox.request.Profile"]["properties"];
    assert!(request.get("display_name").is_some() && request.get("password").is_some(), "{request:?}");

    let child = Command::new(work.0.join("server")).current_dir(&work.0).stdout(Stdio::null()).stderr(Stdio::inherit()).spawn().unwrap();
    let mut server = Server(child);
    let url = format!("http://127.0.0.1:{port}/profile");
    let deadline = Instant::now() + Duration::from_secs(10);
    while Command::new("curl").args(["-s", "--max-time", "1", "-o", "/dev/null"]).arg(&url).status().map(|s| !s.success()).unwrap_or(true) {
        assert!(server.0.try_wait().unwrap().is_none(), "server exited");
        assert!(Instant::now() < deadline, "server never answered");
        std::thread::sleep(Duration::from_millis(20));
    }
    let (status, body) = post(&url, r#"{"id":3,"display_name":"Ada","password":"pw"}"#);
    assert_eq!((status, body), (200, json!({"id": 3, "display_name": "Ada"})));
    // The renamed field is validated under its wire name.
    let (status, body) = post(&url, r#"{"id":3,"display_name":"toolong","password":"pw"}"#);
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["details"][0]["path"], "$.display_name", "{body}");
}
