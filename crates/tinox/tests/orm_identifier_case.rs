//! #735: a changelog column with a mixed-case name (`startPrice`, also the default column name of an entity field)
//! used to be created quoted and case-sensitive while the ORM writes identifiers unquoted, so the first query failed
//! with `column "startprice" does not exist`. Against a real PostgreSQL: schema from the changelog by
//! `migrate_on_startup`, then ORM save/list/filter through the same names, and an independent `psql` look at the catalog.

use std::process::Command;

mod pg_common;
use pg_common::{tool_available, PgContainer};

const CHANGELOG: &str = r#"databaseChangeLog:
  - changeSet:
      id: 1
      author: test
      changes:
        - createTable:
            tableName: Lot
            columns:
              - column: { name: id, type: bigint, autoIncrement: true, constraints: { primaryKey: true } }
              - column: { name: startPrice, type: bigint, constraints: { nullable: false } }
              - column: { name: highBidder, type: varchar(50), constraints: { nullable: false } }
        - createIndex: { tableName: Lot, indexName: idxLotStartPrice, columns: [startPrice] }
"#;

const LOT: &str = r#"import tinox.core.db

@Entity
@Table("Lot")
class Lot
{
    @Id @GeneratedValue var id: Int64
    @Column("startPrice") var startPrice: Int64
    @Column("highBidder") var highBidder: String
}
"#;

const MAIN: &str = r#"import tinox.core.db
import Lot

class Main
{
    fnc main() -> Int32
    {
        const lot = new Lot()
        lot.startPrice = 100
        lot.highBidder = "ben"
        DB::of(Lot).save(lot)
        const cheap: List<Lot> = DB::of(Lot).filter(l => l.startPrice >= 50).orderBy(l => l.startPrice).list()
        println("rows: " + cheap.len().toString() + " " + cheap[0].startPrice.toString() + " " + cheap[0].highBidder)
        return 0
    }
}
"#;

#[test]
fn mixed_case_names_in_a_changelog_match_what_the_orm_queries() {
    if !tool_available("docker", &["--version"]) || !tool_available("psql", &["--version"]) {
        eprintln!("SKIP orm identifier case (docker/psql not installed)");
        return;
    }
    let pg = PgContainer::start("postgres:16-alpine");
    let dir = std::env::temp_dir().join(format!("tinox-ident-case-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("migrations")).unwrap();
    std::fs::write(dir.join("migrations/changelog.yaml"), CHANGELOG).unwrap();
    std::fs::write(dir.join("src/Lot.tnx"), LOT).unwrap();
    std::fs::write(dir.join("src/Main.tnx"), MAIN).unwrap();
    let root = pg_common::repo_root();
    let db = root.join("crates/tinox-core-ext/db");
    let version = std::fs::read_to_string(db.join("tinox.toml"))
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("version = ").map(|v| v.trim_matches('"').to_string()))
        .unwrap();
    std::fs::write(
        dir.join("tinox.toml"),
        format!(
            "[package]\ncompiler = \"{}\"\nname = \"identcase\"\nversion = \"0.0.0\"\ndescription = \"\"\n\n[database]\ndriver = \"postgres\"\nurl = \"{}\"\npool = 2\nmigrate_on_startup = true\n\n[[dependencies]]\ngroup = \"tinox.core\"\nartifactId = \"db\"\nversion = \"{version}\"\n\n[[overrides]]\ngroup = \"tinox.core\"\nartifactId = \"db\"\npath = \"{}\"\n",
            env!("CARGO_PKG_VERSION"),
            pg.url(),
            db.display()
        ),
    )
    .unwrap();
    let tinox = env!("CARGO_BIN_EXE_tinox");
    let install = Command::new(tinox).arg("install").current_dir(&dir).output().unwrap();
    assert!(install.status.success(), "{}", String::from_utf8_lossy(&install.stderr));
    let build = Command::new(tinox).args(["build", "src/Main.tnx", "-o", "app"]).current_dir(&dir).output().unwrap();
    assert!(build.status.success(), "build failed:\n{}", String::from_utf8_lossy(&build.stderr));
    let run = Command::new(dir.join("app")).current_dir(&dir).output().unwrap();
    let out = format!("{}{}", String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
    assert!(run.status.success() && out.contains("rows: 1 100 ben"), "{out}");

    // The catalog, seen by an independent client: lower-case names, as an unquoted CREATE TABLE would have made them.
    assert_eq!(
        pg.psql("SELECT string_agg(column_name, ',' ORDER BY ordinal_position) FROM information_schema.columns WHERE table_name = 'lot'"),
        "id,startprice,highbidder"
    );
    assert_eq!(pg.psql("SELECT count(*) FROM pg_indexes WHERE indexname = 'idxlotstartprice'"), "1");
    let _ = std::fs::remove_dir_all(&dir);
}
