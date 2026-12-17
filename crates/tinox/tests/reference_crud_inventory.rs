//! #825: authenticated CRUD reference service (examples/reference_crud_inventory) against a REAL
//! Keycloak (independent identity provider, realm from examples/keycloak_oidc_api) and a REAL
//! PostgreSQL. An independent HTTP client (curl) exercises login (password grant at Keycloak),
//! authorization denial, valid CRUD, invalid input and transactional rollback; persisted state is
//! verified through psql, never through the service's own answers. Then: graceful shutdown, an
//! upgrade to the workspace sources with a schema migration on the same database, a documented
//! schema rollback (`tinox db rollback`) and a redeploy of the previous build.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

mod pg_common;
use pg_common::{repo_root, tool_available, PgContainer};

struct Keycloak {
    name: String,
    port: u16,
}

impl Keycloak {
    fn start() -> Keycloak {
        let name = format!("tinox-keycloak-ref-{}", std::process::id());
        let _ = Command::new("docker").args(["rm", "-f", &name]).output();
        let realm = repo_root().join("examples/keycloak_oidc_api/keycloak/realm-export.json");
        let status = Command::new("docker")
            .args(["run", "-d", "--rm", "--name", &name, "-p", "127.0.0.1::8080", "-e", "KEYCLOAK_ADMIN=admin", "-e", "KEYCLOAK_ADMIN_PASSWORD=admin"])
            .arg("-v")
            .arg(format!("{}:/opt/keycloak/data/import/realm-export.json:ro", realm.display()))
            .args(["quay.io/keycloak/keycloak:25.0", "start-dev", "--import-realm"])
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "docker run keycloak");
        let out = Command::new("docker").args(["port", &name, "8080/tcp"]).output().unwrap();
        let port = String::from_utf8_lossy(&out.stdout).lines().next().and_then(|l| l.rsplit(':').next()).and_then(|p| p.trim().parse().ok()).expect("keycloak port");
        let kc = Keycloak { name, port };
        let deadline = Instant::now() + Duration::from_secs(180);
        while curl(&["-o", "/dev/null", "-w", "%{http_code}", &kc.realm()]) != "200" {
            assert!(Instant::now() < deadline, "keycloak never served the realm");
            std::thread::sleep(Duration::from_secs(1));
        }
        kc
    }
    fn realm(&self) -> String {
        format!("http://127.0.0.1:{}/realms/tinox-demo", self.port)
    }
    /// "Login": the resource-owner password grant at the identity provider.
    fn token(&self, user: &str, password: &str) -> String {
        let body = curl(&["-X", "POST", &format!("{}/protocol/openid-connect/token", self.realm()), "-d", "grant_type=password", "-d", "client_id=tinox-api", "-d", &format!("username={user}"), "-d", &format!("password={password}")]);
        let start = body.find("\"access_token\":\"").unwrap_or_else(|| panic!("no token for {user}: {body}")) + 16;
        body[start..start + body[start..].find('"').unwrap()].to_string()
    }
}

impl Drop for Keycloak {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-f", &self.name]).output();
    }
}

/// The stdout of a silent curl call.
fn curl(args: &[&str]) -> String {
    let out = Command::new("curl").arg("-s").args(args).output().unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

struct Service {
    child: Child,
    port: u16,
    dir: PathBuf,
}

impl Service {
    fn start(dir: &Path, kc: &Keycloak) -> Service {
        let out = fs::File::create(dir.join("out.log")).unwrap();
        let err = fs::File::create(dir.join("err.log")).unwrap();
        let child = Command::new(dir.join("service"))
            .current_dir(dir)
            .env("OIDC_ISSUER", kc.realm())
            .env("OIDC_JWKS_URI", format!("{}/protocol/openid-connect/certs", kc.realm()))
            .env("OIDC_AUDIENCE", "tinox-api")
            .stdout(out)
            .stderr(err)
            .spawn()
            .unwrap();
        let mut service = Service { child, port: 0, dir: dir.to_path_buf() };
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(line) = fs::read_to_string(dir.join("out.log")).unwrap_or_default().lines().find(|l| l.starts_with("listening ")) {
                service.port = line[10..].trim().parse().unwrap();
                break;
            }
            assert!(service.child.try_wait().unwrap().is_none(), "service exited\n{}", service.report());
            assert!(Instant::now() < deadline, "service never listened\n{}", service.report());
            std::thread::sleep(Duration::from_millis(100));
        }
        service
    }
    fn report(&self) -> String {
        format!(
            "--- stdout\n{}\n--- stderr\n{}",
            fs::read_to_string(self.dir.join("out.log")).unwrap_or_default(),
            fs::read_to_string(self.dir.join("err.log")).unwrap_or_default()
        )
    }
    /// (HTTP status, body) for a request with an optional bearer token and JSON body.
    fn call(&self, method: &str, path: &str, token: Option<&str>, body: Option<&str>) -> (u16, String) {
        let url = format!("http://127.0.0.1:{}{path}", self.port);
        let auth = token.map(|t| format!("Authorization: Bearer {t}"));
        let mut args = vec!["-X", method, "-w", "\n%{http_code}", &url];
        if let Some(a) = &auth {
            args.extend(["-H", a.as_str()]);
        }
        if let Some(b) = body {
            args.extend(["-H", "Content-Type: application/json", "--data-binary", b]);
        }
        let text = curl(&args);
        let (body, status) = text.rsplit_once('\n').unwrap_or(("", &text));
        (status.trim().parse().unwrap_or(0), body.to_string())
    }
    fn expect(&self, method: &str, path: &str, token: Option<&str>, body: Option<&str>, status: u16) -> String {
        let (got, text) = self.call(method, path, token, body);
        assert_eq!(got, status, "{method} {path} {body:?} -> {got} {text}\n{}", self.report());
        text
    }
    fn stop(mut self) {
        unsafe { kill(self.child.id() as i32, 15) };
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < deadline, "shutdown did not finish\n{}", self.report());
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(status.success(), "{status:?}\n{}", self.report());
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

fn stage(dir: &Path, pg: &PgContainer, upgrade: bool) {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir.join("migrations")).unwrap();
    let root = repo_root();
    let example = root.join("examples/reference_crud_inventory");
    for entry in fs::read_dir(&example).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "tnx") {
            fs::copy(&path, dir.join(path.file_name().unwrap())).unwrap();
        }
    }
    let mut changelog = fs::read_to_string(example.join("migrations/changelog.yaml")).unwrap();
    let mut manifest = fs::read_to_string(example.join("tinox.toml")).unwrap();
    manifest = manifest.replace("postgres://tinox:tinox@127.0.0.1:5432/inventory", &pg.url());
    manifest.push_str("\n[startup]\nbanner = false\n");
    if upgrade {
        // The next version: workspace package sources and one more changeSet.
        changelog.push_str("  - changeSet:\n      id: 2\n      author: reference\n      changes:\n        - addColumn:\n            tableName: items\n            columns:\n              - column: { name: note, type: varchar(200) }\n");
        for module in ["http_server", "json", "rest", "db"] {
            manifest.push_str(&format!(
                "\n[[overrides]]\ngroup = \"tinox.core\"\nartifactId = \"{module}\"\npath = \"{}\"\n",
                root.join("crates/tinox-core-ext").join(module).display()
            ));
        }
    }
    fs::write(dir.join("migrations/changelog.yaml"), changelog).unwrap();
    fs::write(dir.join("tinox.toml"), manifest).unwrap();
    let tinox = env!("CARGO_BIN_EXE_tinox");
    for args in [vec!["install"], vec!["build", "Main.tnx", "-o", "service"]] {
        let out = Command::new(tinox).args(&args).current_dir(dir).env("TINOX_PORT", "0").stdout(Stdio::null()).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

fn id_of(json: &str) -> i64 {
    let start = json.find("\"id\":").unwrap_or_else(|| panic!("no id in {json}")) + 5;
    json[start..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap()
}

/// The CRUD/authorization/rollback contract, checked against the database through psql.
fn exercise(s: &Service, pg: &PgContainer, kc: &Keycloak, round: &str) {
    let alice = kc.token("alice", "alice-pw");
    let bob = kc.token("bob", "bob-pw");
    let items = |sql: &str| pg.psql(&format!("SELECT {sql} FROM items"));
    s.expect("GET", "/health", None, None, 200);

    // Authentication and authorization denial.
    s.expect("GET", "/api/items", None, None, 401);
    // Tamper with a character in the middle of the signature: the last base64url character of a
    // 256-byte signature carries padding bits a decoder ignores, so changing it may not change the
    // signature at all.
    let signature_start = alice.rfind('.').unwrap() + 1;
    let middle = signature_start + (alice.len() - signature_start) / 2;
    let mut forged = alice.clone().into_bytes();
    forged[middle] = if forged[middle] == b'A' { b'B' } else { b'A' };
    let forged = String::from_utf8(forged).unwrap();
    s.expect("GET", "/api/items", Some(&forged), None, 401);
    let expired_shape = format!("{}.e30.{}", &alice[..alice.find('.').unwrap()], &alice[signature_start..]);
    s.expect("GET", "/api/items", Some(&expired_shape), None, 401);
    s.expect("GET", "/api/items", Some(&bob), None, 403);
    let before = items("count(*)");
    s.expect("POST", "/api/items", Some(&bob), Some(&format!("{{\"sku\":\"{round}-bob\",\"name\":\"x\",\"stock\":1}}")), 403);
    assert_eq!(items("count(*)"), before, "a denied write must not persist");

    // Valid CRUD.
    let created = s.expect("POST", "/api/items", Some(&alice), Some(&format!("{{\"sku\":\"{round}-a\",\"name\":\"Anvil\",\"stock\":10}}")), 201);
    let id = id_of(&created);
    assert_eq!(pg.psql(&format!("SELECT sku || '/' || name || '/' || stock FROM items WHERE id = {id}")), format!("{round}-a/Anvil/10"));
    let got = s.expect("GET", &format!("/api/items/{id}"), Some(&alice), None, 200);
    assert!(got.contains(&format!("\"sku\":\"{round}-a\"")), "{got}");
    assert!(s.expect("GET", "/api/items", Some(&alice), None, 200).contains(&format!("{round}-a")));
    s.expect("PUT", &format!("/api/items/{id}/stock"), Some(&alice), Some("{\"delta\":5}"), 200);
    assert_eq!(pg.psql(&format!("SELECT stock FROM items WHERE id = {id}")), "15");

    // Invalid input is rejected before the handler: nothing persisted.
    let before = items("count(*)");
    for bad in ["{\"sku\":\"\",\"name\":\"n\",\"stock\":1}", "{\"sku\":\"s\",\"name\":\"n\",\"stock\":-1}", "{\"name\":\"n\",\"stock\":1}", "not json"] {
        s.expect("POST", "/api/items", Some(&alice), Some(bad), 400);
    }
    s.expect("PUT", &format!("/api/items/{id}/stock"), Some(&alice), Some("{\"delta\":\"many\"}"), 400);
    s.expect("GET", "/api/items/not-a-number", Some(&alice), None, 400);
    assert_eq!(items("count(*)"), before, "rejected input must not persist");

    // Conflicts roll back.
    s.expect("POST", "/api/items", Some(&alice), Some(&format!("{{\"sku\":\"{round}-a\",\"name\":\"again\",\"stock\":1}}")), 409);
    s.expect("PUT", &format!("/api/items/{id}/stock"), Some(&alice), Some("{\"delta\":-1000}"), 409);
    assert_eq!(pg.psql(&format!("SELECT stock FROM items WHERE id = {id}")), "15", "the over-shipment was written, then rolled back");
    let batch = format!("{{\"items\":[{{\"sku\":\"{round}-b1\",\"name\":\"b\",\"stock\":1}},{{\"sku\":\"{round}-a\",\"name\":\"dup\",\"stock\":1}},{{\"sku\":\"{round}-b3\",\"name\":\"b\",\"stock\":1}}]}}");
    s.expect("POST", "/api/items/batch", Some(&alice), Some(&batch), 409);
    assert_eq!(pg.psql(&format!("SELECT count(*) FROM items WHERE sku IN ('{round}-b1', '{round}-b3')")), "0", "all-or-nothing batch");
    let batch = format!("{{\"items\":[{{\"sku\":\"{round}-b1\",\"name\":\"b\",\"stock\":1}},{{\"sku\":\"{round}-b2\",\"name\":\"b\",\"stock\":2}}]}}");
    assert!(s.expect("POST", "/api/items/batch", Some(&alice), Some(&batch), 201).contains("\"created\":2"));
    assert_eq!(pg.psql(&format!("SELECT count(*) FROM items WHERE sku LIKE '{round}-b%'")), "2");

    // Delete, then not found.
    let b2 = pg.psql(&format!("SELECT id FROM items WHERE sku = '{round}-b2'"));
    s.expect("DELETE", &format!("/api/items/{b2}"), Some(&alice), None, 204);
    assert_eq!(pg.psql(&format!("SELECT count(*) FROM items WHERE id = {b2}")), "0");
    s.expect("DELETE", &format!("/api/items/{b2}"), Some(&alice), None, 404);
    s.expect("GET", "/api/items/999999", Some(&alice), None, 404);
}

/// Client connections of the service still open in PostgreSQL (excluding this psql session).
fn service_connections(pg: &PgContainer) -> String {
    pg.psql("SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend' AND pid <> pg_backend_pid()")
}

#[test]
fn reference_crud_service_with_real_identity_provider_database_upgrade_and_rollback() {
    if !tool_available("docker", &["--version"]) || !tool_available("psql", &["--version"]) {
        assert!(std::env::var("GITHUB_ACTIONS").as_deref() != Ok("true"), "docker and psql are required in CI");
        eprintln!("SKIP reference crud: docker and psql required");
        return;
    }
    let kc = Keycloak::start();
    let pg = PgContainer::start("postgres:16-alpine");
    let dir = std::env::temp_dir().join(format!("tinox-crud-ref-{}", std::process::id()));
    let tinox = env!("CARGO_BIN_EXE_tinox");

    // 1. The pinned published package set: migrations from an empty database, then the contract.
    stage(&dir, &pg, false);
    let s = Service::start(&dir, &kc);
    exercise(&s, &pg, &kc, "v1");
    s.stop();
    assert_eq!(service_connections(&pg), "0", "the pool is closed at shutdown");

    // 2. Upgrade: workspace sources plus changeSet 2, same database; data written before survives.
    stage(&dir, &pg, true);
    let s = Service::start(&dir, &kc);
    assert_eq!(pg.psql("SELECT count(*) FROM information_schema.columns WHERE table_name = 'items' AND column_name = 'note'"), "1");
    let alice = kc.token("alice", "alice-pw");
    assert!(s.expect("GET", "/api/items", Some(&alice), None, 200).contains("\"sku\":\"v1-a\""), "pre-upgrade data");
    exercise(&s, &pg, &kc, "v2");
    s.stop();

    // 3. Rollback: undo changeSet 2 with the CLI, then redeploy the previous build.
    let out = Command::new(tinox).args(["db", "rollback", "--count", "1"]).current_dir(&dir).output().unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(pg.psql("SELECT count(*) FROM information_schema.columns WHERE table_name = 'items' AND column_name = 'note'"), "0");
    stage(&dir, &pg, false);
    let s = Service::start(&dir, &kc);
    let listed = s.expect("GET", "/api/items", Some(&alice), None, 200);
    assert!(listed.contains("\"sku\":\"v1-a\"") && listed.contains("\"sku\":\"v2-a\""), "data survives upgrade and rollback: {listed}");
    exercise(&s, &pg, &kc, "v3");
    s.stop();
    assert_eq!(service_connections(&pg), "0");
    let _ = fs::remove_dir_all(&dir);
}
