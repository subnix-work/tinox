//! Typed service configuration shared by the package manager and compiler (#766).
use std::fs;
use std::process::Command;
use tinox::pm::parse_manifest;

#[test]
fn service_defaults_and_toml_literals() {
    let absent = parse_manifest("").unwrap();
    assert!(absent.database.is_none());
    assert!(!absent.metrics.enabled);
    assert_eq!(absent.metrics.path, "/metrics");
    assert!(absent.startup.banner);
    assert!(!absent.dev.enabled);
    assert_eq!(absent.dev.port, 9090);
    assert!(absent.dev.devui_image.is_none());

    let db = parse_manifest("[database]\ndriver='sqlite'")
        .unwrap()
        .database
        .unwrap();
    assert_eq!(db.pool, 5);
    assert!(db.url.is_empty() && db.changelog.is_none());
    assert!(!db.migrate_on_startup && !db.migrate_on_test);

    let config = parse_manifest(
        r#"
        [database] # project
        driver = 'postgres' # dialect
        url = "postgres://localhost/db#test"
        pool = 3 # connections
        changelog = 'db/changes.yaml'
        migrate_on_startup = true # apply
        migrate_on_test = true
        [startup]
        banner = false # quiet
        [metrics]
        enabled = true # export
        path = '/observations'
        [dev] # local
        enabled = true
        port = 9091 # UI
        devui_image = 'custom:1'
    "#,
    )
    .unwrap();
    let db = config.database.unwrap();
    assert_eq!(db.driver, "postgres");
    assert_eq!(db.url, "postgres://localhost/db#test");
    assert_eq!(db.pool, 3);
    assert_eq!(db.changelog.as_deref(), Some("db/changes.yaml"));
    assert!(db.migrate_on_startup && db.migrate_on_test);
    assert!(config.metrics.enabled && config.dev.enabled && !config.startup.banner);
    assert_eq!(config.metrics.path, "/observations");
    assert_eq!(config.dev.port, 9091);
    assert_eq!(config.dev.devui_image.as_deref(), Some("custom:1"));
}

fn project(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tinox-service-settings-{name}-{}",
        std::process::id()
    ));
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("src/Main.tnx"),
        "class Main { fnc main() -> Int32 { return 0 } }\n",
    )
    .unwrap();
    root
}

#[test]
fn invalid_settings_report_keys_without_values() {
    let root = project("invalid");
    for (field, key) in [
        ("database.driver='CONFIG_SECRET'", "driver"),
        ("database.pool=0", "pool"),
        ("database.pool='CONFIG_SECRET'", "pool"),
        ("database.url=['CONFIG_SECRET']", "url"),
        (
            "database.migrate_on_test='CONFIG_SECRET'",
            "migrate_on_test",
        ),
        ("metrics.enabled='CONFIG_SECRET'", "enabled"),
        ("metrics.path='CONFIG_SECRET'", "path"),
        ("startup.banner='CONFIG_SECRET'", "banner"),
        ("dev.port=65536", "port"),
        ("dev.enabled='CONFIG_SECRET'", "enabled"),
        ("dev.enabled=false\ndev.enabled=true", "enabled"),
    ] {
        let config = format!("{field} # CONFIG_SECRET\n");
        fs::write(root.join("tinox.toml"), config).unwrap();
        for args in [
            &["check", "src/Main.tnx"][..],
            &["build", "src/Main.tnx", "--force"],
            &["install"],
        ] {
            let result = Command::new(env!("CARGO_BIN_EXE_tinox"))
                .current_dir(&root)
                .args(args)
                .output()
                .unwrap();
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(!result.status.success(), "{field} {args:?}: {text}");
            assert!(
                text.contains("tinox.toml:") && text.contains(key),
                "{field} {args:?}: {text}"
            );
            assert!(!text.contains("CONFIG_SECRET"), "{field} {args:?}: {text}");
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn service_plan_and_native_link_follow_the_input_project() {
    let root = project("scope");
    let src = root.join("src");
    let app = root.join("app");
    fs::write(
        root.join("tinox.toml"),
        r#"
        [database] # test
        driver = 'sqlite' # local
        url = ':memory:'
        pool = 2 # local
        [dev]
        enabled = true # release warning
        port = 9091
    "#,
    )
    .unwrap();
    let entry = src.join("Main.tnx");
    let outside = root.join("other");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("tinox.toml"), "[dev]\nenabled=false\n").unwrap();
    for dir in [&root, &src, &outside] {
        let explicit = (dir == &outside).then_some(&entry);
        let query = Command::new(env!("CARGO_BIN_EXE_tinox"))
            .current_dir(dir)
            .args(["explain", "--bootstrap", "--json"])
            .args(explicit)
            .output()
            .unwrap();
        assert!(query.status.success(), "{query:?}");
        let report: serde_json::Value = serde_json::from_slice(&query.stdout).unwrap();
        assert_eq!(report["plan"]["initializers"][0]["name"], "database_pool");
        let build = Command::new(env!("CARGO_BIN_EXE_tinox"))
            .current_dir(dir)
            .arg("build")
            .args(explicit)
            .args(["--force", "--release", "-o"])
            .arg(&app)
            .output()
            .unwrap();
        assert!(build.status.success(), "{build:?}");
        assert!(
            String::from_utf8_lossy(&build.stderr).contains("127.0.0.1:9091"),
            "{build:?}"
        );
        #[cfg(target_os = "linux")]
        {
            let libs = Command::new("ldd").arg(&app).output().unwrap();
            assert!(
                libs.status.success()
                    && String::from_utf8_lossy(&libs.stdout).contains("libsqlite3"),
                "{libs:?}"
            );
        }
    }
    fs::remove_dir_all(root).unwrap();
}
