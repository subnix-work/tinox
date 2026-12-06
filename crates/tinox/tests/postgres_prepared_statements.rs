//! Prepared statements on the PostgreSQL pool (issue #756), verified against a REAL Postgres (docker): a repeated
//! statement is prepared per pooled connection, one-off and unbounded raw SQL keeps working, a rejected statement
//! reports its own error, a column type change under a running program is survived, and `TINOX_DB_PREPARE=0` turns
//! the feature off.

use std::process::Command;

mod pg_common;
use pg_common::{repo_root, tool_available, PgContainer};

fn build_app(pg: &PgContainer, workdir: &std::path::Path) -> std::path::PathBuf {
    let tinox = env!("CARGO_BIN_EXE_tinox");
    let fixture = repo_root().join("tests/fixtures/postgres_prepared");
    let _ = std::fs::remove_dir_all(workdir);
    std::fs::create_dir_all(workdir.join("src")).expect("mkdir workdir/src");
    for f in ["Flag.tnx", "Main.tnx"] {
        std::fs::copy(fixture.join(f), workdir.join("src").join(f)).unwrap_or_else(|e| panic!("copy {f}: {e}"));
    }
    std::fs::write(
        workdir.join("tinox.toml"),
        format!(
            r#"[package]
compiler = "2.9.11"
name = "postgres_prepared"
version = "0.1.0"
description = "prepared statement fixture"

[database]
driver = "postgres"
url = "{}"
pool = 1

[[dependencies]]
group = "tinox.core"
artifactId = "db"
version = "1.2.14"

[[overrides]]
group = "tinox.core"
artifactId = "db"
path = "{db_dir}"
"#,
            pg.url(),
            db_dir = repo_root().join("crates/tinox-core-ext/db").display()
        ),
    )
    .expect("write tinox.toml");
    let install = Command::new(tinox).arg("install").current_dir(workdir).output().expect("spawn install");
    assert!(install.status.success(), "tinox install failed:\n{}", String::from_utf8_lossy(&install.stderr));
    let exe = workdir.join("app");
    let build = Command::new(tinox)
        .arg("build")
        .arg(workdir.join("src/Main.tnx"))
        .arg("-o")
        .arg(&exe)
        .current_dir(workdir)
        .output()
        .expect("spawn build");
    assert!(
        build.status.success(),
        "build failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    exe
}

fn run(exe: &std::path::Path, workdir: &std::path::Path, prepare: Option<&str>) -> String {
    let mut cmd = Command::new(exe);
    cmd.current_dir(workdir);
    if let Some(v) = prepare {
        cmd.env("TINOX_DB_PREPARE", v);
    }
    let out = cmd.output().expect("spawn compiled program");
    assert!(
        out.status.success(),
        "program failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn repeated_statements_are_prepared_and_every_edge_case_still_works() {
    if !tool_available("docker", &["--version"]) {
        eprintln!("SKIP repeated_statements_are_prepared_and_every_edge_case_still_works (docker not installed)");
        return;
    }
    if !tool_available("psql", &["--version"]) {
        eprintln!("SKIP repeated_statements_are_prepared_and_every_edge_case_still_works (psql not installed)");
        return;
    }
    let pg = PgContainer::start("postgres:16-alpine");
    let setup = "DROP TABLE IF EXISTS flags; CREATE TABLE flags (id SERIAL PRIMARY KEY, name TEXT NOT NULL, level BIGINT NOT NULL); \
                 INSERT INTO flags (name, level) VALUES ('a', 1), ('b', 2);";
    pg.psql(setup);
    let workdir = std::env::temp_dir().join(format!("tinox-pg-prepared-{}", std::process::id()));
    let exe = build_app(&pg, &workdir);

    let on = run(&exe, &workdir, None);
    assert!(on.contains("repeat=80"), "40 counts of 2 rows:\n{on}");
    assert!(on.contains("prepared>0=true"), "a repeated statement must be prepared on its connection:\n{on}");
    assert!(on.contains("distinct=300"), "300 one-off raw statements:\n{on}");
    assert!(on.contains("hot=hot"), "the hot statement stays correct while the table churns:\n{on}");
    assert!(on.contains("syntax=3"), "a rejected statement reports its own error every time:\n{on}");
    assert!(on.contains("warm=8"), "{on}");
    assert!(on.contains("after_alter=12"), "statements prepared before a column type change keep working:\n{on}");

    // The ALTER in the program changed the column type; put the table back and run with preparation switched off.
    pg.psql(setup);
    let off = run(&exe, &workdir, Some("0"));
    assert!(off.contains("prepared>0=false"), "TINOX_DB_PREPARE=0 must not prepare anything:\n{off}");
    assert!(off.contains("distinct=300") && off.contains("syntax=3") && off.contains("after_alter=12"), "{off}");

    let _ = std::fs::remove_dir_all(&workdir);
}
