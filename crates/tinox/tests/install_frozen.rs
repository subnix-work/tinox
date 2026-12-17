//! Issue #809: `tinox install --frozen`. Real local HTTP server serving real tar.gz packages, one
//! direct dependency with one transitive dependency; every packages lives in the project-local
//! `.tinox/deps/` cache (explicit `url` dependencies), so tests stay independent of the global cache.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

type Files = Arc<Mutex<HashMap<String, Vec<u8>>>>;

fn tar_gz(files: &[(&str, &str)]) -> Vec<u8> {
    use flate2::{write::GzEncoder, Compression};
    let mut builder = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::default()));
    for (name, content) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, content.as_bytes()).unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

fn serve(files: Files) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let files = files.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]);
                let path = request.split_whitespace().nth(1).unwrap_or("/").trim_start_matches('/').to_string();
                let body = files.lock().unwrap().get(&path).cloned();
                let response = match body {
                    Some(b) => [format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).into_bytes(), b].concat(),
                    None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                };
                let _ = stream.write_all(&response);
            });
        }
    });
    port
}

struct Fixture {
    dir: PathBuf,
    port: u16,
    files: Files,
}

fn dep(artifact: &str, url: &str) -> String {
    format!("\n[[dependencies]]\ngroup = \"com.example\"\nartifactId = \"{artifact}\"\nversion = \"1.0.0\"\nurl = \"{url}\"\n")
}

fn manifest(name: &str, deps: &str) -> String {
    format!("[package]\ncompiler = \"{}\"\nname = \"{name}\"\nversion = \"1.0.0\"\n{deps}", env!("CARGO_PKG_VERSION"))
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let dir = std::env::temp_dir().join(format!("tinox-frozen-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let files: Files = Arc::new(Mutex::new(HashMap::new()));
        let port = serve(files.clone());
        let fx = Fixture { dir, port, files };
        let leaf = tar_gz(&[("tinox.toml", &manifest("Leaf", "")), ("Leaf.tnx", "class Leaf {}\n")]);
        let lib = tar_gz(&[("tinox.toml", &manifest("Lib", &dep("Leaf", &fx.url("Leaf.tar.gz")))), ("Lib.tnx", "class Lib {}\n")]);
        fx.publish("Leaf.tar.gz", leaf);
        fx.publish("Lib.tar.gz", lib);
        fx.write_manifest(&fx.url("Lib.tar.gz"));
        fx
    }

    fn url(&self, file: &str) -> String {
        format!("http://127.0.0.1:{}/{file}", self.port)
    }

    fn publish(&self, file: &str, bytes: Vec<u8>) {
        self.files.lock().unwrap().insert(file.to_string(), bytes);
    }

    fn write_manifest(&self, lib_url: &str) {
        std::fs::write(self.dir.join("tinox.toml"), manifest("app", &dep("Lib", lib_url))).unwrap();
    }

    fn install(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tinox")).arg("install").args(args).current_dir(&self.dir).output().unwrap()
    }

    fn lock(&self) -> String {
        std::fs::read_to_string(self.dir.join("tinox.lock")).unwrap()
    }

    fn clear_cache(&self) {
        let _ = std::fs::remove_dir_all(self.dir.join(".tinox"));
    }

    fn expect_failure(&self, args: &[&str], needle: &str) {
        let before = std::fs::read(self.dir.join("tinox.lock")).ok();
        let out = self.install(args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "expected failure containing {needle:?}, got success:\n{}", String::from_utf8_lossy(&out.stdout));
        assert!(stderr.contains(needle), "expected {needle:?} in:\n{stderr}");
        assert_eq!(std::fs::read(self.dir.join("tinox.lock")).ok(), before, "a failing install must not change tinox.lock");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn ok(out: &Output) {
    assert!(out.status.success(), "stdout:\n{}\nstderr:\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}

#[test]
fn clean_and_warm_cache_install_the_same_graph_and_keep_the_lock_identical() {
    let fx = Fixture::new("same");
    ok(&fx.install(&[]));
    let lock = fx.lock();
    assert!(lock.contains("artifactId: Lib") && lock.contains("artifactId: Leaf"), "{lock}");

    // Warm cache, frozen.
    ok(&fx.install(&["--frozen"]));
    assert_eq!(fx.lock(), lock);

    // Clean cache, frozen: everything is downloaded again and verified against the pins.
    fx.clear_cache();
    let out = fx.install(&["--frozen"]);
    ok(&out);
    assert!(String::from_utf8_lossy(&out.stdout).contains("2 installed, 0 failed"));
    assert_eq!(fx.lock(), lock);
    assert!(fx.dir.join(".tinox/deps/com.example/Leaf/1.0.0/Leaf.tnx").exists(), "transitive dependency installed");

    // Clean cache without --frozen must not reorder or rewrite an unchanged lock either.
    fx.clear_cache();
    ok(&fx.install(&[]));
    assert_eq!(fx.lock(), lock);
}

#[test]
fn frozen_reports_missing_and_stale_pins() {
    let fx = Fixture::new("pins");
    fx.expect_failure(&["--frozen"], "no tinox.lock to install from");
    ok(&fx.install(&[]));
    let lock = fx.lock();

    // Transitive pin removed: missing.
    let without_leaf: String = {
        let doc: serde_yaml::Value = serde_yaml::from_str(&lock).unwrap();
        let mut doc = doc;
        let deps = doc["dependencies"].as_sequence_mut().unwrap();
        deps.retain(|d| d["artifactId"] != "Leaf");
        serde_yaml::to_string(&doc).unwrap()
    };
    std::fs::write(fx.dir.join("tinox.lock"), &without_leaf).unwrap();
    fx.expect_failure(&["--frozen"], "com.example:Leaf:1.0.0 is not pinned in tinox.lock (missing pin)");

    // An extra pin nothing requires: stale.
    let extra = format!("{lock}- group: com.example\n  artifactId: Gone\n  version: 0.9.0\n  url: {}\n  sha256: {}\n", fx.url("Gone.tar.gz"), "0".repeat(64));
    std::fs::write(fx.dir.join("tinox.lock"), extra).unwrap();
    fx.expect_failure(&["--frozen"], "pins com.example:Gone:0.9.0 that no dependency requires (stale pin)");

    // Recovery by an intentional refresh.
    std::fs::write(fx.dir.join("tinox.lock"), &without_leaf).unwrap();
    ok(&fx.install(&[]));
    ok(&fx.install(&["--frozen"]));
}

#[test]
fn frozen_rejects_url_changes_and_checksum_mismatches() {
    let fx = Fixture::new("integrity");
    ok(&fx.install(&[]));
    let lock = fx.lock();

    // Same version, different URL.
    let moved = fx.files.lock().unwrap()["Lib.tar.gz"].clone();
    fx.publish("mirror/Lib.tar.gz", moved);
    fx.write_manifest(&fx.url("mirror/Lib.tar.gz"));
    fx.expect_failure(&["--frozen"], "the download URL of com.example:Lib:1.0.0 changed");
    fx.write_manifest(&fx.url("Lib.tar.gz"));

    // The archive behind a pinned URL changed: a clean-cache frozen install rejects it.
    fx.publish("Leaf.tar.gz", tar_gz(&[("tinox.toml", &manifest("Leaf", "")), ("Leaf.tnx", "class Leaf { }\n")]));
    fx.clear_cache();
    fx.expect_failure(&["--frozen"], "checksum mismatch for com.example:Leaf");

    // A cached copy recorded with another archive hash is not trusted either.
    ok(&fx.install(&["--update"]));
    let repinned = fx.lock();
    assert_ne!(repinned, lock, "--update re-pins the changed archive");
    std::fs::write(fx.dir.join(".tinox/deps/com.example/Leaf/1.0.0/.archive.sha256"), "f".repeat(64)).unwrap();
    fx.expect_failure(&["--frozen"], "checksum mismatch");

    // A manifest checksum that contradicts the pin.
    std::fs::write(fx.dir.join(".tinox/deps/com.example/Leaf/1.0.0/.archive.sha256"), "").unwrap();
    let pinned_lib = fx.lock();
    let declared = format!("{}sha256 = \"{}\"\n", manifest("app", &dep("Lib", &fx.url("Lib.tar.gz"))), "a".repeat(64));
    std::fs::write(fx.dir.join("tinox.toml"), declared).unwrap();
    fx.expect_failure(&["--frozen"], "(stale pin)");
    assert_eq!(fx.lock(), pinned_lib);
}

#[test]
fn frozen_refuses_mutable_sources_and_contradicting_flags() {
    let fx = Fixture::new("mutable");
    ok(&fx.install(&[]));
    fx.expect_failure(&["--frozen", "--update"], "--frozen and --update contradict each other");
    fx.expect_failure(&["--froze"], "unknown option --froze");

    let local = fx.dir.join("local-lib");
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(local.join("tinox.toml"), manifest("Lib", "").replace("[package]\n", "[package]\ngroup = \"com.example\"\n")).unwrap();
    std::fs::create_dir_all(local.join("com/example")).unwrap();
    std::fs::write(local.join("com/example/Lib.tnx"), "class Lib {}\n").unwrap();
    std::fs::write(fx.dir.join("tinox.overrides.yaml"), format!("overrides:\n  com.example:Lib:1.0.0: {}\n", local.display())).unwrap();
    fx.expect_failure(&["--frozen"], "tinox.overrides.yaml overrides com.example:Lib:1.0.0");
    std::fs::remove_file(fx.dir.join("tinox.overrides.yaml")).unwrap();

    let with_override = format!("{}\n[[overrides]]\ngroup = \"com.example\"\nartifactId = \"Lib\"\npath = \"local-lib\"\n", manifest("app", &dep("Lib", &fx.url("Lib.tar.gz"))));
    std::fs::write(fx.dir.join("tinox.toml"), with_override).unwrap();
    fx.expect_failure(&["--frozen"], "declares [[overrides]]");
}
