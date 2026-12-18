//! ORM parameter binding on every driver (#790, Bugs 560-563): Float64 values, `String?` NULL
//! versus an empty string, literal LIKE arguments, grouping of several filters, and transactions
//! that commit or fail on a query error. The final rows are read with each database's own client,
//! not through the program under test.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

mod pg_common;
use pg_common::{repo_root, tool_available, PgContainer};
#[allow(dead_code)]
mod common;

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

struct Project {
    dir: PathBuf,
}

impl Project {
    fn new(tag: &str, driver: &str, url: &str) -> Project {
        let dir = std::env::temp_dir().join(format!("tinox-orm-binding-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        for f in ["Item", "Missing", "Store", "Main"] {
            std::fs::copy(repo_root().join(format!("tests/fixtures/orm_binding/{f}.tnx")), dir.join(format!("src/{f}.tnx"))).unwrap();
        }
        std::fs::write(
            dir.join("tinox.toml"),
            format!(
                "[package]\ncompiler = \"{}\"\nname = \"orm_binding\"\nversion = \"0.1.0\"\n\n\
                 [database]\ndriver = \"{driver}\"\nurl = \"{url}\"\npool = 2\n\n\
                 [analysis]\nlevel = \"off\"\n\n\
                 [[dependencies]]\ngroup = \"tinox.core\"\nartifactId = \"db\"\nversion = \"1.2.14\"\n\n\
                 [[overrides]]\ngroup = \"tinox.core\"\nartifactId = \"db\"\npath = \"{}\"\n",
                env!("CARGO_PKG_VERSION"),
                repo_root().join("crates/tinox-core-ext/db").display()
            ),
        )
        .unwrap();
        let project = Project { dir };
        for args in [&["install"][..], &["build", "src/Main.tnx", "-o", "app"][..]] {
            let out = Command::new(env!("CARGO_BIN_EXE_tinox")).args(args).current_dir(&project.dir).output().unwrap();
            assert!(out.status.success(), "tinox {args:?} failed:\n{}", text(&out));
        }
        project
    }

    fn run(&self) -> Output {
        let mut child = Command::new(self.dir.join("app"))
            .current_dir(&self.dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        common::wait_timeout(&mut child, Duration::from_secs(60)).expect("a failed transaction leaked its pool connection or hung");
        child.wait_with_output().unwrap()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The program's own report, identical on every driver.
fn assert_program(run: &Output) {
    let out = String::from_utf8_lossy(&run.stdout).to_string();
    assert!(run.status.success(), "program failed:\n{}", text(run));
    let expected_head = "plain: price=9.5 qty=3 flag=true noteNull=true\n\
        empty: price=0.25 qty=-2 noteNull=false\n\
        like %: 1\n\
        like var: 1\n\
        grouped: 1\n\
        null notes: 2\n\
        set notes: 2\n\
        note == none: 2\n\
        note == x: 1\n\
        price range: 1\n\
        negative price: 1\n\
        flag: 2\n\
        committed\n";
    assert!(out.starts_with(expected_head), "unexpected report:\n{out}");
    assert_eq!(out.matches("caught: ORM query failed for table 'no_such_table': ").count(), 6, "{out}");
    assert!(!out.contains("unreachable"), "{out}");
    assert!(out.ends_with("rows: 6\nrolled back rows: 0\n"), "{out}");
}

/// The rows as the database's own client sees them: `name|null-or-note|price|qty|flag`.
fn assert_rows(rows: &str) {
    let expected = [
        "plain|NULL|9.5|3|1",
        "empty||0.25|-2|0",
        "50%|x|100|1|0",
        "c_d|NULL|-3.125|1|1",
        "tx-a|NULL|1.5|1|1",
        "tx-b|tx|2.5|2|0",
    ];
    let got: Vec<&str> = rows.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    assert_eq!(got, expected, "rows read back:\n{rows}");
}

const ROWS_SQL: &str = "SELECT name, CASE WHEN note IS NULL THEN 'NULL' ELSE note END, price, qty, flag FROM items ORDER BY id";

#[test]
fn sqlite_orm_binding_and_transactions() {
    if !tool_available("sqlite3", &["--version"]) {
        eprintln!("SKIP sqlite orm binding (sqlite3 not installed)");
        return;
    }
    let tmp = std::env::temp_dir().join(format!("tinox-orm-binding-sqlite-db-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let db = tmp.join("data.db");
    let sqlite = |db: &Path, sql: &str| -> String {
        let out = Command::new("sqlite3").args(["-separator", "|"]).arg(db).arg(sql).output().unwrap();
        assert!(out.status.success(), "{}", text(&out));
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    sqlite(&db, "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, note TEXT, price REAL NOT NULL, qty INTEGER NOT NULL, flag INTEGER NOT NULL)");
    let p = Project::new("sqlite", "sqlite", &db.display().to_string());
    assert_program(&p.run());
    // SQLite prints a whole REAL with ".0"; the value itself is the point.
    assert_rows(&sqlite(&db, ROWS_SQL).replace("|100.0|", "|100|"));
    assert_eq!(sqlite(&db, "SELECT typeof(price) FROM items WHERE name = 'plain'").trim(), "real");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn postgres_orm_binding_and_transactions() {
    if !tool_available("docker", &["--version"]) || !tool_available("psql", &["--version"]) {
        eprintln!("SKIP postgres orm binding (docker/psql unavailable)");
        return;
    }
    let pg = PgContainer::start("postgres:16-alpine");
    pg.psql("CREATE TABLE items (id SERIAL PRIMARY KEY, name TEXT NOT NULL, note TEXT, price DOUBLE PRECISION NOT NULL, qty INTEGER NOT NULL, flag BOOLEAN NOT NULL)");
    let p = Project::new("postgres", "postgres", &pg.url());
    assert_program(&p.run());
    let rows = pg.psql(&ROWS_SQL.replace(", flag FROM", ", flag::int FROM"));
    assert_rows(&rows);
}

struct MysqlContainer {
    name: String,
    port: u16,
}

impl MysqlContainer {
    fn start() -> Self {
        let name = format!("tinox-mysql-orm-binding-{}", std::process::id());
        let _ = Command::new("docker").args(["rm", "-f", &name]).output();
        let status = Command::new("docker")
            .args(["run", "-d", "--rm", "--name", &name, "-e", "MYSQL_ROOT_PASSWORD=tinox", "-e", "MYSQL_DATABASE=tinox", "-P", "mysql:8.4"])
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "docker run mysql failed");
        let port_out = Command::new("docker").args(["port", &name, "3306/tcp"]).output().unwrap();
        let s = String::from_utf8_lossy(&port_out.stdout);
        let port: u16 = s.lines().next().and_then(|l| l.rsplit(':').next()).and_then(|p| p.trim().parse().ok()).unwrap_or_else(|| panic!("port: {s}"));
        let c = MysqlContainer { name, port };
        for _ in 0..180 {
            if c.exec("SELECT 1").is_some() {
                return c;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        panic!("mysql container never became ready");
    }

    fn exec(&self, sql: &str) -> Option<String> {
        let out = Command::new("docker")
            .args(["exec", &self.name, "mysql", "-h127.0.0.1", "-uroot", "-ptinox", "-N", "-B", "-D", "tinox", "-e", sql])
            .output()
            .ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
    }

    fn url(&self) -> String {
        format!("mysql://root:tinox@127.0.0.1:{}/tinox", self.port)
    }
}

impl Drop for MysqlContainer {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-f", &self.name]).output();
    }
}

#[test]
fn mysql_orm_binding_and_transactions() {
    if !tool_available("docker", &["--version"]) {
        eprintln!("SKIP mysql orm binding (docker not installed)");
        return;
    }
    let my = MysqlContainer::start();
    my.exec("CREATE TABLE items (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(255) NOT NULL, note TEXT, price DOUBLE NOT NULL, qty INT NOT NULL, flag BOOLEAN NOT NULL)").expect("create");
    let p = Project::new("mysql", "mysql", &my.url());
    assert_program(&p.run());
    let rows = my.exec(&ROWS_SQL.replace("SELECT name,", "SELECT CONCAT_WS('|', name,").replace(" FROM items", ") FROM items")).expect("select");
    assert_rows(&rows);
}
