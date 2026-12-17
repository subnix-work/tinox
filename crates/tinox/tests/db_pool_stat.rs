//! #822: dbPoolStat reports real PostgreSQL pool contention, and fails visibly for a driver without a pool.
use std::{collections::HashMap, fs, path::{Path, PathBuf}, process::Command};

mod pg_common;
use pg_common::{repo_root, tool_available, PgContainer};

struct Project(PathBuf);
impl Drop for Project {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn stage(name: &str, database: &str, main: Option<&str>) -> Project {
    let dir = std::env::temp_dir().join(format!("tinox-pool-stat-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).unwrap();
    for file in ["Main", "Holder", "Slot"] {
        fs::copy(repo_root().join(format!("tests/fixtures/db_pool_stat/{file}.tnx")),
            dir.join(format!("src/{file}.tnx"))).unwrap();
    }
    if let Some(main) = main {
        fs::write(dir.join("src/Main.tnx"), main).unwrap();
    }
    fs::write(dir.join("tinox.toml"), format!(
        "[package]\ncompiler = \"2.9.11\"\nname=\"pool_stat\"\nversion=\"0.0.0\"\n{database}\n\
        [analysis]\nlevel=\"off\"\n\
        [[dependencies]]\ngroup=\"tinox.core\"\nartifactId=\"db\"\nversion=\"1.2.14\"\n\
        [[overrides]]\ngroup=\"tinox.core\"\nartifactId=\"db\"\npath=\"{}\"\n",
        repo_root().join("crates/tinox-core-ext/db").display())).unwrap();
    for args in [&["install"][..], &["build", "src/Main.tnx", "-o", "app"][..]] {
        let out = Command::new(env!("CARGO_BIN_EXE_tinox")).current_dir(&dir).args(args).output().unwrap();
        assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }
    Project(dir)
}

fn run(dir: &Path) -> std::process::Output {
    Command::new(dir.join("app")).current_dir(dir).output().unwrap()
}

#[test]
fn postgres_pool_counters_show_waits() {
    if !tool_available("docker", &["--version"]) || !tool_available("psql", &["--version"]) {
        eprintln!("SKIP dbPoolStat (docker/psql unavailable)");
        return;
    }
    let pg = PgContainer::start("postgres:16-alpine");
    pg.psql("CREATE TABLE slots (id SERIAL PRIMARY KEY, job BIGINT NOT NULL)");
    let project = stage("pg", &format!("[database]\ndriver=\"postgres\"\nurl=\"{}\"\npool=2", pg.url()), None);
    let out = run(&project.0);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    let v: HashMap<&str, i64> = stdout.split_whitespace().filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k, v.parse().unwrap())).collect();
    assert_eq!(v["sum"], 15, "{stdout}");
    assert_eq!(v["size"], 2, "{stdout}");
    assert_eq!(v["in_use"], 0, "{stdout}");
    assert_eq!(v["peak"], 2, "{stdout}");
    assert!(v["acquired"] >= 6, "every transaction acquires a connection: {stdout}");
    // Six 100 ms holds on two connections: at least four acquisitions wait, the last about 200 ms.
    assert!(v["waited"] >= 4, "{stdout}");
    assert!(v["wait_max_us"] >= 150_000 && v["wait_max_us"] < 5_000_000, "{stdout}");
    assert!(v["wait_us"] >= v["wait_max_us"], "{stdout}");
    assert_eq!(pg.psql("SELECT count(*) || ':' || sum(job) FROM slots"), "6:15");
}

#[test]
fn pool_counters_fail_visibly_without_a_pool() {
    let main = "class Main\n{\n    fnc main() -> Int32\n    {\n        println(dbPoolStat(0).toString())\n        return 0\n    }\n}\n";
    let project = stage("sqlite", "[database]\ndriver=\"sqlite\"\nurl=\"pool_stat.db\"", Some(main));
    let out = run(&project.0);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("only the postgres driver has a connection pool"),
        "{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.stdout.is_empty());
}
