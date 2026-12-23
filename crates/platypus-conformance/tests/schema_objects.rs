//! The schema comparison beyond tables (group W): views (materialized ones too), routines,
//! triggers and sequences. For each database it can reach, a source and a target schema that
//! differ in every kind of object are compared, the script that makes the target like the
//! source is applied, and a second comparison finds nothing.
//!
//! The servers are those of `conformance.rs`, at the same addresses and with the same
//! `PLATYPUS_TEST_*_URL` variables; one that cannot be reached is skipped (`-- --nocapture`
//! prints which). SQLite and DuckDB run in process.

use futures::TryStreamExt;
use platypus_core::{
    Connection, ConnectionConfig, Driver, DriverKind, Error, ExecOptions, ExecResult,
};
use platypus_driver_duckdb::DuckDbDriver;
use platypus_driver_mssql::MssqlDriver;
use platypus_driver_mysql::MySqlDriver;
use platypus_driver_pg::PgDriver;
use platypus_driver_sqlite::SqliteDriver;
use platypus_schema::{ObjectChangeKind, apply, compare_changes, schema_script};
use platypus_sql::Dialect;

use ObjectChangeKind::{Changed, Gone, New};

const SRC: &str = "qa5o_src";
const DST: &str = "qa5o_dst";

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn driver(kind: DriverKind) -> &'static dyn Driver {
    match kind {
        DriverKind::Postgres => &PgDriver,
        DriverKind::MySql => &MySqlDriver,
        DriverKind::SqlServer => &MssqlDriver,
        DriverKind::DuckDb => &DuckDbDriver,
        _ => &SqliteDriver,
    }
}

/// A connection to the server of `env` (or `default`), `None` when it cannot be reached.
async fn connect(env: &str, default: &str) -> Option<Box<dyn Connection>> {
    let url = std::env::var(env).unwrap_or_else(|_| default.to_owned());
    let config = ConnectionConfig::from_url(&url).unwrap();
    match driver(config.driver).connect(&config).await {
        Ok(conn) => Some(conn),
        Err(e) => {
            eprintln!("skipping {default}: {e}");
            None
        }
    }
}

async fn run(conn: &dyn Connection, sql: &str) -> Result<(), Error> {
    match conn.execute(sql, &ExecOptions::default()).await? {
        ExecResult::Rows(stream) => stream.try_for_each(|_| async { Ok(()) }).await,
        ExecResult::Affected { .. } => Ok(()),
    }
}

async fn value(conn: &dyn Connection, sql: &str) -> String {
    use platypus_core::TextRowExt;
    platypus_core::query_text(conn, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .first()
        .map_or_else(String::new, |r| r.text(0))
}

/// Two schemas to compare, on one connection or two.
struct Pair<'a> {
    name: &'static str,
    dialect: Dialect,
    source: &'a dyn Connection,
    target: &'a dyn Connection,
    source_schema: &'a str,
    target_schema: &'a str,
    /// Whether a column that looks renamed is renamed (opt-in, as in the app).
    detect_renames: bool,
}

/// Empties the schema `name`, creating it if need be.
fn reset(dialect: Dialect, name: &str) -> Vec<String> {
    match dialect {
        Dialect::Postgres | Dialect::DuckDb => vec![
            format!("DROP SCHEMA IF EXISTS {name} CASCADE"),
            format!("CREATE SCHEMA {name}"),
        ],
        Dialect::MySql => vec![
            format!("DROP DATABASE IF EXISTS {name}"),
            format!("CREATE DATABASE {name}"),
        ],
        _ => vec![
            format!(
                "IF SCHEMA_ID('{name}') IS NOT NULL BEGIN
                 DECLARE @s nvarchar(max) = N'';
                 SELECT @s += N'DROP VIEW {name}.' + QUOTENAME(name) + N';' FROM sys.views WHERE schema_id = SCHEMA_ID('{name}');
                 SELECT @s += N'DROP FUNCTION {name}.' + QUOTENAME(name) + N';' FROM sys.objects WHERE type IN ('FN', 'IF', 'TF') AND schema_id = SCHEMA_ID('{name}');
                 SELECT @s += N'DROP PROCEDURE {name}.' + QUOTENAME(name) + N';' FROM sys.procedures WHERE schema_id = SCHEMA_ID('{name}');
                 SELECT @s += N'DROP SEQUENCE {name}.' + QUOTENAME(name) + N';' FROM sys.sequences WHERE schema_id = SCHEMA_ID('{name}');
                 SELECT @s += N'DROP TABLE {name}.' + QUOTENAME(name) + N';' FROM sys.tables WHERE schema_id = SCHEMA_ID('{name}');
                 EXEC (@s);
                 DROP SCHEMA {name};
                 END"
            ),
            format!("CREATE SCHEMA {name}"),
        ],
    }
}

async fn seed(conn: &dyn Connection, dialect: Dialect, schema: &str, sql: &[&str]) {
    for s in reset(dialect, schema) {
        run(conn, &s)
            .await
            .unwrap_or_else(|e| panic!("{schema}: {s}: {e}"));
    }
    for s in sql {
        let s = s.replace("S.", &format!("{schema}."));
        run(conn, &s)
            .await
            .unwrap_or_else(|e| panic!("{schema}: {s}: {e}"));
    }
}

/// `kind:name` and how it differs, sorted.
fn listed(changes: &[platypus_schema::ObjectChange]) -> Vec<(String, ObjectChangeKind)> {
    let mut out: Vec<_> = changes.iter().map(|c| (c.id.clone(), c.change)).collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Compares, checks the differences are `expected`, applies the script of all of them, and
/// compares again. Returns the script text.
async fn round_trip(p: &Pair<'_>, expected: &[(&str, ObjectChangeKind)]) -> String {
    let found = compare_changes(
        p.source,
        p.target,
        p.dialect,
        p.source_schema,
        p.target_schema,
        p.detect_renames,
    )
    .await
    .unwrap_or_else(|e| panic!("{}: {e}", p.name));
    let mut want: Vec<(String, ObjectChangeKind)> = expected
        .iter()
        .map(|(id, c)| ((*id).to_owned(), *c))
        .collect();
    want.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(listed(&found.changes), want, "{}: {found:#?}", p.name);
    for c in &found.changes {
        assert!(
            c.source.is_some() || c.change == Gone,
            "{}: {} has no source text",
            p.name,
            c.id
        );
        assert!(
            c.target.is_some() || c.change == New,
            "{}: {} has no target text",
            p.name,
            c.id
        );
        assert!(!c.statements.is_empty(), "{}: {c:#?}", p.name);
    }
    let ids: Vec<String> = found.changes.iter().map(|c| c.id.clone()).collect();
    let script = schema_script(
        p.source,
        p.target,
        p.dialect,
        p.source_schema,
        p.target_schema,
        &ids,
        p.detect_renames,
    )
    .await
    .unwrap_or_else(|e| panic!("{}: {e}", p.name));
    let text = script.text(p.dialect);
    assert!(
        p.source_schema == p.target_schema || !text.contains(p.source_schema),
        "{}: the script names the source schema\n{text}",
        p.name
    );
    apply(p.target, &script)
        .await
        .unwrap_or_else(|e| panic!("{}: {e:?}\n{text}", p.name));
    let again = compare_changes(
        p.source,
        p.target,
        p.dialect,
        p.source_schema,
        p.target_schema,
        p.detect_renames,
    )
    .await
    .unwrap();
    assert!(
        again.changes.is_empty(),
        "{}: after\n{text}\n{:#?}",
        p.name,
        again.changes
    );
    text
}

/// Only the objects picked are scripted: the others stay different.
async fn picked_only(p: &Pair<'_>, id: &str, mentions: &str) {
    let script = schema_script(
        p.source,
        p.target,
        p.dialect,
        p.source_schema,
        p.target_schema,
        &[id.to_owned()],
        p.detect_renames,
    )
    .await
    .unwrap();
    assert_eq!(script.statements.len(), 1, "{}: {script:#?}", p.name);
    assert!(
        script.statements[0].contains(mentions),
        "{}: {script:#?}",
        p.name
    );
}

const PG_SOURCE: &[&str] = &[
    "CREATE TABLE S.t (id serial PRIMARY KEY, a text)",
    "CREATE TABLE S.log (id int, msg text)",
    "CREATE SEQUENCE S.counter START 10 INCREMENT 2",
    "CREATE VIEW S.v AS SELECT id, a FROM S.t",
    "CREATE VIEW S.v2 AS SELECT id FROM S.v",
    "CREATE MATERIALIZED VIEW S.m AS SELECT count(*) AS n FROM S.t",
    "CREATE MATERIALIZED VIEW S.m_changed AS SELECT 2 AS n",
    "CREATE FUNCTION S.add(a int, b int) RETURNS int LANGUAGE sql AS $$ SELECT a + b $$",
    "CREATE FUNCTION S.add(a text, b text) RETURNS text LANGUAGE sql AS $$ SELECT a || b $$",
    "CREATE PROCEDURE S.noop() LANGUAGE sql AS $$ SELECT 1 $$",
    "CREATE FUNCTION S.t_audit_fn() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
    "CREATE TRIGGER t_audit BEFORE INSERT ON S.t FOR EACH ROW EXECUTE FUNCTION S.t_audit_fn()",
    "CREATE TRIGGER t_new AFTER DELETE ON S.t FOR EACH STATEMENT EXECUTE FUNCTION S.t_audit_fn()",
];

const PG_TARGET: &[&str] = &[
    "CREATE TABLE S.t (id serial PRIMARY KEY, a text)",
    "CREATE TABLE S.extra (id int)",
    "CREATE SEQUENCE S.counter START 10 INCREMENT 1",
    "CREATE SEQUENCE S.old_seq",
    "CREATE VIEW S.v AS SELECT id FROM S.t",
    "CREATE VIEW S.old AS SELECT 1 AS x",
    "CREATE MATERIALIZED VIEW S.m_changed AS SELECT 1 AS n",
    "CREATE FUNCTION S.add(a int, b int) RETURNS int LANGUAGE sql AS $$ SELECT a + b + 1 $$",
    "CREATE FUNCTION S.gone_fn() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
    "CREATE FUNCTION S.t_audit_fn() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
    "CREATE TRIGGER t_audit AFTER INSERT ON S.t FOR EACH ROW EXECUTE FUNCTION S.t_audit_fn()",
    "CREATE TRIGGER t_old BEFORE UPDATE ON S.t FOR EACH ROW EXECUTE FUNCTION S.t_audit_fn()",
];

#[tokio::test]
async fn postgres_objects_round_trip() {
    let _serial = SERIAL.lock().await;
    let Some(conn) = connect(
        "PLATYPUS_TEST_PG_URL",
        "postgres://platypus:platypus@localhost:55432/platypus?sslmode=disable",
    )
    .await
    else {
        return;
    };
    let conn = &*conn;
    let d = Dialect::Postgres;
    seed(conn, d, SRC, PG_SOURCE).await;
    seed(conn, d, DST, PG_TARGET).await;
    // The target's sequence has been used: altering it must keep where it is.
    for _ in 0..3 {
        value(conn, &format!("SELECT nextval('{DST}.counter')")).await;
    }
    let p = Pair {
        name: "postgres",
        dialect: d,
        source: conn,
        target: conn,
        source_schema: SRC,
        target_schema: DST,
        detect_renames: false,
    };
    picked_only(&p, "view:old", "DROP VIEW IF EXISTS").await;
    let text = round_trip(
        &p,
        &[
            ("table:extra", Gone),
            ("table:log", New),
            ("sequence:counter", Changed),
            ("sequence:old_seq", Gone),
            ("view:old", Gone),
            ("view:v", Changed),
            ("view:v2", New),
            ("materialized_view:m", New),
            ("materialized_view:m_changed", Changed),
            ("function:add(a integer, b integer)", Changed),
            ("function:add(a text, b text)", New),
            ("function:gone_fn()", Gone),
            ("procedure:noop()", New),
            ("trigger:t.t_audit", Changed),
            ("trigger:t.t_new", New),
            ("trigger:t.t_old", Gone),
        ],
    )
    .await;
    assert!(text.contains("ALTER SEQUENCE"), "{text}");
    assert!(
        !text.contains("DROP SEQUENCE IF EXISTS qa5o_dst.counter"),
        "{text}"
    );
    let last = value(conn, &format!("SELECT last_value FROM {DST}.counter")).await;
    assert_eq!(last, "12", "the sequence keeps its value");
    let step = value(
        conn,
        &format!("SELECT increment_by FROM pg_sequences WHERE schemaname = '{DST}' AND sequencename = 'counter'"),
    )
    .await;
    assert_eq!(step, "2");
    for name in [SRC, DST] {
        run(conn, &format!("DROP SCHEMA {name} CASCADE"))
            .await
            .unwrap();
    }
}

/// A view whose column changes type: because its text casts differently, or because the table
/// under it changed while the text stayed the same. PostgreSQL's `CREATE OR REPLACE VIEW`
/// refuses that, so the view is dropped and created again, and the second comparison is clean.
#[tokio::test]
async fn postgres_view_column_type_change_round_trips() {
    let _serial = SERIAL.lock().await;
    let Some(conn) = connect(
        "PLATYPUS_TEST_PG_URL",
        "postgres://platypus:platypus@localhost:55432/platypus?sslmode=disable",
    )
    .await
    else {
        return;
    };
    let conn = &*conn;
    let d = Dialect::Postgres;
    seed(
        conn,
        d,
        SRC,
        &[
            "CREATE TABLE S.t (id int PRIMARY KEY, n int)",
            "CREATE TABLE S.u (id int PRIMARY KEY, n bigint)",
            "CREATE VIEW S.w AS SELECT id, n::bigint AS n FROM S.t",
            "CREATE VIEW S.v AS SELECT id, n FROM S.u",
        ],
    )
    .await;
    seed(
        conn,
        d,
        DST,
        &[
            "CREATE TABLE S.t (id int PRIMARY KEY, n int)",
            "CREATE TABLE S.u (id int PRIMARY KEY, n int)",
            "CREATE VIEW S.w AS SELECT id, n::int AS n FROM S.t",
            "CREATE VIEW S.v AS SELECT id, n FROM S.u",
        ],
    )
    .await;
    run(conn, &format!("INSERT INTO {DST}.u VALUES (1, 5)"))
        .await
        .unwrap();
    let p = Pair {
        name: "postgres",
        dialect: d,
        source: conn,
        target: conn,
        source_schema: SRC,
        target_schema: DST,
        detect_renames: false,
    };
    let found = compare_changes(conn, conn, d, SRC, DST, false)
        .await
        .unwrap();
    for id in ["view:w", "view:v"] {
        let change = found.changes.iter().find(|c| c.id == id).unwrap();
        assert_eq!(change.change, Changed, "{id}");
    }
    let w = found.changes.iter().find(|c| c.id == "view:w").unwrap();
    assert_eq!(w.statements[0], format!("DROP VIEW IF EXISTS {DST}.w"));
    assert!(
        w.warnings.iter().any(|w| w.contains("integer to bigint")),
        "{:?}",
        w.warnings
    );
    let text = round_trip(
        &p,
        &[
            ("table:u", Changed),
            ("view:v", Changed),
            ("view:w", Changed),
        ],
    )
    .await;
    assert!(text.contains("DROP VIEW IF EXISTS"), "{text}");
    assert_eq!(
        value(conn, &format!("SELECT n::text FROM {DST}.v")).await,
        "5"
    );
    for name in [SRC, DST] {
        run(conn, &format!("DROP SCHEMA {name} CASCADE"))
            .await
            .unwrap();
    }
}

/// Without the opt-in a renamed column is a dropped column and a new one: nothing is detected.
#[tokio::test]
async fn sqlite_a_renamed_column_is_a_drop_and_an_add_without_detection() {
    let dir = tempfile::tempdir().unwrap();
    let source = sqlite_file(
        dir.path(),
        "source.db",
        &["CREATE TABLE orders (id INTEGER PRIMARY KEY, amount INTEGER NOT NULL DEFAULT 0, note TEXT)"],
    )
    .await;
    let target = sqlite_file(
        dir.path(),
        "target.db",
        &[
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, qty INTEGER NOT NULL DEFAULT 0, note TEXT)",
            "INSERT INTO orders VALUES (1, 5, 'a')",
        ],
    )
    .await;
    let found = compare_changes(&*source, &*target, Dialect::Sqlite, "main", "main", false)
        .await
        .unwrap();
    let orders = found
        .changes
        .iter()
        .find(|c| c.id == "table:orders")
        .unwrap();
    let text = orders.statements.join("\n");
    assert!(!text.contains("RENAME COLUMN"), "{text}");
    // SQLite rebuilds the table: the old column is not carried over, nothing is renamed.
    assert!(text.contains("amount"), "{text}");
    assert!(
        orders
            .warnings
            .iter()
            .all(|w| !w.contains("detected as a rename")),
        "{orders:#?}"
    );
}

/// A column dropped on one side and added on the other with the same shape and position is
/// renamed, not dropped: the rows of the target keep their values, and the second comparison is
/// clean. An index on the column follows it.
#[tokio::test]
async fn postgres_a_renamed_column_keeps_its_data() {
    let _serial = SERIAL.lock().await;
    let Some(conn) = connect(
        "PLATYPUS_TEST_PG_URL",
        "postgres://platypus:platypus@localhost:55432/platypus?sslmode=disable",
    )
    .await
    else {
        return;
    };
    let conn = &*conn;
    let d = Dialect::Postgres;
    seed(
        conn,
        d,
        SRC,
        &[
            "CREATE TABLE S.orders (id int PRIMARY KEY, amount numeric(10,2) NOT NULL DEFAULT 0, note text)",
            "CREATE INDEX orders_amount ON S.orders (amount)",
        ],
    )
    .await;
    seed(
        conn,
        d,
        DST,
        &[
            "CREATE TABLE S.orders (id int PRIMARY KEY, qty numeric(10,2) NOT NULL DEFAULT 0, note text)",
            "CREATE INDEX orders_amount ON S.orders (qty)",
            "INSERT INTO S.orders VALUES (1, 12.50, 'a'), (2, 7, 'b')",
        ],
    )
    .await;
    let p = Pair {
        name: "postgres",
        dialect: d,
        source: conn,
        target: conn,
        source_schema: SRC,
        target_schema: DST,
        detect_renames: true,
    };
    let found = compare_changes(conn, conn, d, SRC, DST, true)
        .await
        .unwrap();
    let orders = found
        .changes
        .iter()
        .find(|c| c.id == "table:orders")
        .unwrap();
    assert!(
        orders
            .warnings
            .iter()
            .any(|w| w.contains("detected as a rename of qty")),
        "{orders:#?}"
    );
    assert!(
        orders
            .statements
            .iter()
            .any(|s| s.contains("RENAME COLUMN")),
        "{orders:#?}"
    );
    let text = round_trip(&p, &[("table:orders", Changed)]).await;
    assert!(!text.contains("DROP COLUMN"), "{text}");
    assert_eq!(
        value(
            conn,
            &format!("SELECT string_agg(amount::text, ',' ORDER BY id) FROM {DST}.orders")
        )
        .await,
        "12.50,7.00"
    );
    for name in [SRC, DST] {
        run(conn, &format!("DROP SCHEMA {name} CASCADE"))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn sqlite_a_renamed_column_keeps_its_data() {
    let dir = tempfile::tempdir().unwrap();
    let source = sqlite_file(
        dir.path(),
        "source.db",
        &["CREATE TABLE orders (id INTEGER PRIMARY KEY, amount INTEGER NOT NULL DEFAULT 0, note TEXT)"],
    )
    .await;
    let target = sqlite_file(
        dir.path(),
        "target.db",
        &[
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, qty INTEGER NOT NULL DEFAULT 0, note TEXT)",
            "INSERT INTO orders VALUES (1, 5, 'a'), (2, 9, 'b')",
        ],
    )
    .await;
    let p = Pair {
        name: "sqlite",
        dialect: Dialect::Sqlite,
        source: &*source,
        target: &*target,
        source_schema: "main",
        target_schema: "main",
        detect_renames: true,
    };
    let text = round_trip(&p, &[("table:orders", Changed)]).await;
    assert!(text.contains("RENAME COLUMN"), "{text}");
    assert!(!text.contains("DROP COLUMN"), "{text}");
    assert_eq!(
        value(&*target, "SELECT group_concat(amount, ',') FROM orders").await,
        "5,9"
    );
}

const PG_REPLACE_SOURCE: &[&str] = &[
    "CREATE TABLE S.t (id int PRIMARY KEY, a text, \"Total\" int)",
    "CREATE VIEW S.loses AS SELECT id FROM S.t",
    "CREATE VIEW S.grows AS SELECT id, a FROM S.t",
    "CREATE VIEW S.renames AS SELECT id AS key, a FROM S.t",
    "CREATE FUNCTION S.ret(x int) RETURNS text LANGUAGE sql AS $$ SELECT x::text $$",
    "CREATE FUNCTION S.count_t() RETURNS bigint LANGUAGE sql AS $$ SELECT count(*) FROM S.t $$",
];

const PG_REPLACE_TARGET: &[&str] = &[
    "CREATE TABLE S.t (id int PRIMARY KEY, a text, \"Total\" int)",
    "CREATE VIEW S.loses AS SELECT id, a FROM S.t",
    "CREATE VIEW S.grows AS SELECT id FROM S.t",
    "CREATE VIEW S.renames AS SELECT id, a FROM S.t",
    "CREATE FUNCTION S.ret(x int) RETURNS int LANGUAGE sql AS $$ SELECT x $$",
    "CREATE FUNCTION S.count_t() RETURNS bigint LANGUAGE sql AS $$ SELECT 0::bigint $$",
];

/// `CREATE OR REPLACE` cannot drop or rename the columns of a view nor change what a
/// function returns or its parameter names: those are dropped and created again, the others
/// replaced in place, and a function body that names the source schema is rewritten.
#[tokio::test]
async fn postgres_replacements_that_need_a_drop_round_trip() {
    let _serial = SERIAL.lock().await;
    let Some(conn) = connect(
        "PLATYPUS_TEST_PG_URL",
        "postgres://platypus:platypus@localhost:55432/platypus?sslmode=disable",
    )
    .await
    else {
        return;
    };
    let conn = &*conn;
    let d = Dialect::Postgres;
    seed(conn, d, SRC, PG_REPLACE_SOURCE).await;
    seed(conn, d, DST, PG_REPLACE_TARGET).await;
    let p = Pair {
        name: "postgres",
        dialect: d,
        source: conn,
        target: conn,
        source_schema: SRC,
        target_schema: DST,
        detect_renames: false,
    };
    let text = round_trip(
        &p,
        &[
            ("view:loses", Changed),
            ("view:grows", Changed),
            ("view:renames", Changed),
            ("function:ret(x integer)", Changed),
            ("function:count_t()", Changed),
        ],
    )
    .await;
    for dropped in [
        "VIEW IF EXISTS qa5o_dst.loses",
        "VIEW IF EXISTS qa5o_dst.renames",
        "FUNCTION IF EXISTS qa5o_dst.ret(x integer)",
    ] {
        assert!(text.contains(&format!("DROP {dropped}")), "{text}");
    }
    assert!(
        !text.contains("DROP VIEW IF EXISTS qa5o_dst.grows"),
        "{text}"
    );
    let counted = value(conn, &format!("SELECT {DST}.count_t()")).await;
    assert_eq!(counted, "0");
    for name in [SRC, DST] {
        run(conn, &format!("DROP SCHEMA {name} CASCADE"))
            .await
            .unwrap();
    }
}

const MYSQL_SOURCE: &[&str] = &[
    "CREATE TABLE S.t (id INT PRIMARY KEY AUTO_INCREMENT, a VARCHAR(20))",
    "CREATE TABLE S.log (msg VARCHAR(20))",
    "CREATE TABLE S.orders (id INT PRIMARY KEY, amount INT NOT NULL DEFAULT 0, note VARCHAR(20))",
    "CREATE VIEW S.v AS SELECT id, a FROM S.t",
    "CREATE VIEW S.v2 AS SELECT id FROM S.v",
    "CREATE FUNCTION S.add(a INT, b INT) RETURNS INT DETERMINISTIC RETURN a + b",
    "CREATE PROCEDURE S.noop() BEGIN SELECT 1; END",
    "CREATE TRIGGER S.trg BEFORE INSERT ON S.t FOR EACH ROW SET NEW.a = 'x'",
    "CREATE TRIGGER S.trg_new AFTER DELETE ON S.t FOR EACH ROW BEGIN INSERT INTO S.log VALUES ('d'); END",
];

const MYSQL_TARGET: &[&str] = &[
    "CREATE TABLE S.t (id INT PRIMARY KEY AUTO_INCREMENT, a VARCHAR(20))",
    "CREATE TABLE S.extra (id INT)",
    "CREATE TABLE S.orders (id INT PRIMARY KEY, qty INT NOT NULL DEFAULT 0, note VARCHAR(20))",
    "INSERT INTO S.orders VALUES (1, 5, 'a'), (2, 9, 'b')",
    "CREATE VIEW S.v AS SELECT id FROM S.t",
    "CREATE VIEW S.old AS SELECT 1 AS x",
    "CREATE FUNCTION S.add(a INT, b INT) RETURNS INT DETERMINISTIC RETURN a + b + 1",
    "CREATE PROCEDURE S.gone_p() BEGIN SELECT 2; END",
    "CREATE TRIGGER S.trg BEFORE INSERT ON S.t FOR EACH ROW SET NEW.a = 'y'",
    "CREATE TRIGGER S.trg_old BEFORE UPDATE ON S.t FOR EACH ROW SET NEW.a = 'z'",
];

/// MySQL and MariaDB, the servers at their usual ports (the user must be able to create
/// databases: `root`, as in `conformance.rs`).
#[tokio::test]
async fn mysql_objects_round_trip() {
    let _serial = SERIAL.lock().await;
    for (env, default) in [
        (
            "PLATYPUS_TEST_MYSQL_ADMIN_URL",
            "mysql://root:platypus@localhost:53306/platypus",
        ),
        (
            "PLATYPUS_TEST_MARIADB_ADMIN_URL",
            "mysql://root:platypus@localhost:53307/platypus",
        ),
    ] {
        let Some(conn) = connect(env, default).await else {
            continue;
        };
        eprintln!("running on {default}");
        let conn = &*conn;
        let d = Dialect::MySql;
        seed(conn, d, SRC, MYSQL_SOURCE).await;
        seed(conn, d, DST, MYSQL_TARGET).await;
        let p = Pair {
            name: "mysql",
            dialect: d,
            source: conn,
            target: conn,
            source_schema: SRC,
            target_schema: DST,
            detect_renames: true,
        };
        picked_only(&p, "view:old", "DROP VIEW IF EXISTS").await;
        round_trip(
            &p,
            &[
                ("table:extra", Gone),
                ("table:log", New),
                ("table:orders", Changed),
                ("view:old", Gone),
                ("view:v", Changed),
                ("view:v2", New),
                ("function:add", Changed),
                ("procedure:gone_p", Gone),
                ("procedure:noop", New),
                ("trigger:t.trg", Changed),
                ("trigger:t.trg_new", New),
                ("trigger:t.trg_old", Gone),
            ],
        )
        .await;
        // The renamed column kept its rows.
        let amounts = value(
            conn,
            &format!("SELECT GROUP_CONCAT(amount ORDER BY id) FROM {DST}.orders"),
        )
        .await;
        assert_eq!(amounts, "5,9");
        for name in [SRC, DST] {
            run(conn, &format!("DROP DATABASE {name}")).await.unwrap();
        }
    }
}

/// MariaDB has sequences, which MySQL has not.
#[tokio::test]
async fn mariadb_sequences_round_trip() {
    let _serial = SERIAL.lock().await;
    let Some(conn) = connect(
        "PLATYPUS_TEST_MARIADB_ADMIN_URL",
        "mysql://root:platypus@localhost:53307/platypus",
    )
    .await
    else {
        return;
    };
    let conn = &*conn;
    let d = Dialect::MySql;
    seed(
        conn,
        d,
        SRC,
        &[
            "CREATE SEQUENCE S.counter START WITH 10 INCREMENT BY 2",
            "CREATE SEQUENCE S.fresh",
        ],
    )
    .await;
    seed(
        conn,
        d,
        DST,
        &[
            "CREATE SEQUENCE S.counter START WITH 10 INCREMENT BY 1",
            "CREATE SEQUENCE S.old_seq",
        ],
    )
    .await;
    let p = Pair {
        name: "mariadb",
        dialect: d,
        source: conn,
        target: conn,
        source_schema: SRC,
        target_schema: DST,
        detect_renames: false,
    };
    round_trip(
        &p,
        &[
            ("sequence:counter", Changed),
            ("sequence:fresh", New),
            ("sequence:old_seq", Gone),
        ],
    )
    .await;
    for name in [SRC, DST] {
        run(conn, &format!("DROP DATABASE {name}")).await.unwrap();
    }
}

const MSSQL_SOURCE: &[&str] = &[
    "CREATE TABLE S.t (id INT IDENTITY PRIMARY KEY, a NVARCHAR(20))",
    "CREATE TABLE S.log (msg NVARCHAR(20))",
    "CREATE SEQUENCE S.counter START WITH 10 INCREMENT BY 2",
    "CREATE VIEW S.v AS SELECT id, a FROM S.t",
    "CREATE VIEW S.v2 AS SELECT id FROM S.v",
    "CREATE FUNCTION S.add(@a INT, @b INT) RETURNS INT AS BEGIN RETURN @a + @b; END",
    "CREATE PROCEDURE S.noop AS BEGIN SELECT 1; END",
    "CREATE TRIGGER S.trg ON S.t AFTER INSERT AS BEGIN SET NOCOUNT ON; END",
    "CREATE TRIGGER S.trg_new ON S.t AFTER DELETE AS BEGIN SET NOCOUNT ON; END",
];

const MSSQL_TARGET: &[&str] = &[
    "CREATE TABLE S.t (id INT IDENTITY PRIMARY KEY, a NVARCHAR(20))",
    "CREATE TABLE S.extra (id INT)",
    "CREATE SEQUENCE S.counter START WITH 10 INCREMENT BY 1",
    "CREATE SEQUENCE S.old_seq",
    "CREATE VIEW S.v AS SELECT id FROM S.t",
    "CREATE VIEW S.old AS SELECT 1 AS x",
    "CREATE FUNCTION S.add(@a INT, @b INT) RETURNS INT AS BEGIN RETURN @a + @b + 1; END",
    "CREATE PROCEDURE S.gone_p AS BEGIN SELECT 2; END",
    "CREATE TRIGGER S.trg ON S.t AFTER UPDATE AS BEGIN SET NOCOUNT ON; END",
];

/// Not run where no SQL Server answers; unverified in the environment this was written in.
#[tokio::test]
async fn sqlserver_objects_round_trip() {
    let _serial = SERIAL.lock().await;
    let Some(conn) = connect(
        "PLATYPUS_TEST_MSSQL_URL",
        "sqlserver://sa:Platypus-2026@localhost:51433/platypus?sslmode=require",
    )
    .await
    else {
        return;
    };
    let conn = &*conn;
    let d = Dialect::SqlServer;
    seed(conn, d, SRC, MSSQL_SOURCE).await;
    seed(conn, d, DST, MSSQL_TARGET).await;
    let p = Pair {
        name: "sqlserver",
        dialect: d,
        source: conn,
        target: conn,
        source_schema: SRC,
        target_schema: DST,
        detect_renames: false,
    };
    round_trip(
        &p,
        &[
            ("table:extra", Gone),
            ("table:log", New),
            ("sequence:counter", Changed),
            ("sequence:old_seq", Gone),
            ("view:old", Gone),
            ("view:v", Changed),
            ("view:v2", New),
            ("function:add", Changed),
            ("procedure:gone_p", Gone),
            ("procedure:noop", New),
            ("trigger:t.trg", Changed),
            ("trigger:t.trg_new", New),
        ],
    )
    .await;
    for name in [SRC, DST] {
        for s in reset(d, name).into_iter().take(1) {
            run(conn, &s).await.unwrap();
        }
    }
}

async fn sqlite_file(dir: &std::path::Path, name: &str, sql: &[&str]) -> Box<dyn Connection> {
    let mut config = ConnectionConfig::new(DriverKind::Sqlite);
    config.database = dir.join(name).to_string_lossy().into_owned();
    let conn = SqliteDriver.connect(&config).await.unwrap();
    for s in sql {
        run(&*conn, s).await.unwrap_or_else(|e| panic!("{s}: {e}"));
    }
    conn
}

#[tokio::test]
async fn sqlite_objects_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let source = sqlite_file(
        dir.path(),
        "source.db",
        &[
            "CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT)",
            "CREATE TABLE log (msg TEXT)",
            "CREATE VIEW v AS SELECT id, a FROM t",
            "CREATE VIEW v2 AS SELECT id FROM v",
            "CREATE TRIGGER trg AFTER INSERT ON t BEGIN INSERT INTO log VALUES ('i'); END",
            "CREATE TRIGGER trg_new AFTER DELETE ON t BEGIN INSERT INTO log VALUES ('d'); END",
        ],
    )
    .await;
    let target = sqlite_file(
        dir.path(),
        "target.db",
        &[
            "CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT)",
            "CREATE TABLE extra (id INTEGER)",
            "CREATE VIEW v AS SELECT id FROM t",
            "CREATE VIEW old AS SELECT 1 AS x",
            "CREATE TABLE log (msg TEXT)",
            "CREATE TRIGGER trg AFTER INSERT ON t BEGIN INSERT INTO log VALUES ('x'); END",
            "CREATE TRIGGER trg_old AFTER UPDATE ON t BEGIN INSERT INTO log VALUES ('u'); END",
        ],
    )
    .await;
    let p = Pair {
        name: "sqlite",
        dialect: Dialect::Sqlite,
        source: &*source,
        target: &*target,
        source_schema: "main",
        target_schema: "main",
        detect_renames: false,
    };
    picked_only(&p, "view:old", "DROP VIEW IF EXISTS").await;
    let text = round_trip(
        &p,
        &[
            ("table:extra", Gone),
            ("view:old", Gone),
            ("view:v", Changed),
            ("view:v2", New),
            ("trigger:t.trg", Changed),
            ("trigger:t.trg_new", New),
            ("trigger:t.trg_old", Gone),
        ],
    )
    .await;
    assert!(text.contains("DROP TABLE"), "{text}");
}

#[tokio::test]
async fn duckdb_objects_round_trip() {
    let _serial = SERIAL.lock().await;
    platypus_driver_duckdb::testing::load();
    let dir = tempfile::tempdir().unwrap();
    let mut config = ConnectionConfig::new(DriverKind::DuckDb);
    config.database = dir
        .path()
        .join("objects.duckdb")
        .to_string_lossy()
        .into_owned();
    let conn = DuckDbDriver.connect(&config).await.unwrap();
    let conn = &*conn;
    let d = Dialect::DuckDb;
    seed(
        conn,
        d,
        SRC,
        &[
            "CREATE TABLE S.t (id INTEGER, a VARCHAR)",
            "CREATE SEQUENCE S.counter START 10 INCREMENT 2",
            "CREATE SEQUENCE S.fresh",
            "CREATE VIEW S.v AS SELECT id, a FROM S.t",
            "CREATE VIEW S.v2 AS SELECT id FROM S.v",
            "CREATE MACRO S.add(a, b) AS a + b",
            "CREATE MACRO S.tm(x) AS TABLE SELECT x AS y",
        ],
    )
    .await;
    seed(
        conn,
        d,
        DST,
        &[
            "CREATE TABLE S.t (id INTEGER, a VARCHAR)",
            "CREATE SEQUENCE S.counter START 10 INCREMENT 1",
            "CREATE SEQUENCE S.old_seq",
            "CREATE VIEW S.v AS SELECT id FROM S.t",
            "CREATE VIEW S.old AS SELECT 1 AS x",
            "CREATE MACRO S.add(a, b) AS a + b + 1",
            "CREATE MACRO S.gone_m(x) AS x",
            "CREATE MACRO S.gone_tm(x) AS TABLE SELECT x AS y",
        ],
    )
    .await;
    let p = Pair {
        name: "duckdb",
        dialect: d,
        source: conn,
        target: conn,
        source_schema: SRC,
        target_schema: DST,
        detect_renames: false,
    };
    let text = round_trip(
        &p,
        &[
            ("sequence:counter", Changed),
            ("sequence:fresh", New),
            ("sequence:old_seq", Gone),
            ("view:old", Gone),
            ("view:v", Changed),
            ("view:v2", New),
            ("function:add", Changed),
            ("function:tm", New),
            ("function:gone_m", Gone),
            ("function:gone_tm", Gone),
        ],
    )
    .await;
    assert!(text.contains("DROP SEQUENCE"), "{text}");
}
