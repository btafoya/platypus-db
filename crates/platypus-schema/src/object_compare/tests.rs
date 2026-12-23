use platypus_core::{ConnectionConfig, DriverKind, ExecOptions};
use platypus_driver_sqlite::SqliteConnection;

use super::*;

fn def(kind: ObjectKind, name: &str, parent: Option<&str>, ddl: &str) -> ObjectDef {
    ObjectDef {
        kind,
        name: name.to_owned(),
        parent: parent.map(str::to_owned),
        ddl: ddl.to_owned(),
        columns: None,
    }
}

const SCHEMAS: Schemas<'static> = Schemas {
    source: "src",
    target: "dst",
};

fn compose_all(dialect: Dialect, source: &[ObjectDef], target: &[ObjectDef]) -> Script {
    let planned = plan_objects(dialect, SCHEMAS, source, target);
    let all: Vec<&Planned> = planned.iter().collect();
    compose(
        dialect,
        Script {
            transactional: true,
            ..Script::default()
        },
        &all,
    )
}

#[test]
fn ids_name_the_kind_the_parent_and_the_object() {
    assert_eq!(id_of(ObjectKind::View, None, "v"), "view:v");
    assert_eq!(
        id_of(ObjectKind::MaterializedView, None, "m"),
        "materialized_view:m"
    );
    assert_eq!(
        id_of(ObjectKind::Trigger, Some("orders"), "audit"),
        "trigger:orders.audit"
    );
}

#[test]
fn a_reformatted_definition_is_not_a_change() {
    let source = [def(
        ObjectKind::View,
        "v",
        None,
        "CREATE OR REPLACE VIEW src.v AS\n SELECT a, b FROM src.t;",
    )];
    let target = [def(
        ObjectKind::View,
        "v",
        None,
        "create or replace view dst.v as select a,b from dst.t",
    )];
    assert!(plan_objects(Dialect::Postgres, SCHEMAS, &source, &target).is_empty());
}

#[test]
fn lists_new_changed_and_gone() {
    let source = [
        def(
            ObjectKind::View,
            "new_v",
            None,
            "CREATE VIEW new_v AS SELECT 1",
        ),
        def(
            ObjectKind::View,
            "same",
            None,
            "CREATE VIEW same AS SELECT 1",
        ),
        def(
            ObjectKind::View,
            "diff",
            None,
            "CREATE VIEW diff AS SELECT 2",
        ),
    ];
    let target = [
        def(
            ObjectKind::View,
            "same",
            None,
            "CREATE VIEW same AS SELECT 1",
        ),
        def(
            ObjectKind::View,
            "diff",
            None,
            "CREATE VIEW diff AS SELECT 1",
        ),
        def(ObjectKind::View, "old", None, "CREATE VIEW old AS SELECT 1"),
    ];
    let planned = plan_objects(Dialect::Sqlite, SCHEMAS, &source, &target);
    let got: Vec<(&str, ChangeKind)> = planned
        .iter()
        .map(|p| (p.change.id.as_str(), p.change.change))
        .collect();
    assert_eq!(
        got,
        [
            ("view:diff", ChangeKind::Changed),
            ("view:new_v", ChangeKind::New),
            ("view:old", ChangeKind::Gone),
        ]
    );
    let diff = &planned[0].change;
    assert_eq!(diff.source.as_deref(), Some("CREATE VIEW diff AS SELECT 2"));
    assert_eq!(diff.target.as_deref(), Some("CREATE VIEW diff AS SELECT 1"));
    assert_eq!(
        diff.statements,
        [
            "DROP VIEW IF EXISTS dst.diff",
            "CREATE VIEW dst.diff AS SELECT 2"
        ]
    );
    assert_eq!(
        planned[2].change.statements,
        ["DROP VIEW IF EXISTS dst.old"]
    );
}

#[test]
fn a_view_is_created_after_the_views_it_uses() {
    let source = [
        def(
            ObjectKind::View,
            "a_top",
            None,
            "CREATE VIEW a_top AS SELECT * FROM z_base",
        ),
        def(
            ObjectKind::View,
            "z_base",
            None,
            "CREATE VIEW z_base AS SELECT 1 AS x",
        ),
    ];
    let script = compose_all(Dialect::Sqlite, &source, &[]);
    assert_eq!(
        script.statements,
        [
            "CREATE VIEW dst.z_base AS SELECT 1 AS x",
            "CREATE VIEW dst.a_top AS SELECT * FROM z_base"
        ]
    );
    assert_eq!(script.warnings, Vec::<String>::new());
}

#[test]
fn views_are_dropped_before_the_views_they_use() {
    let target = [
        def(
            ObjectKind::View,
            "a_top",
            None,
            "CREATE VIEW a_top AS SELECT * FROM z_base",
        ),
        def(
            ObjectKind::View,
            "z_base",
            None,
            "CREATE VIEW z_base AS SELECT 1 AS x",
        ),
    ];
    let script = compose_all(Dialect::Sqlite, &[], &target);
    assert_eq!(
        script.statements,
        [
            "DROP VIEW IF EXISTS dst.a_top",
            "DROP VIEW IF EXISTS dst.z_base"
        ]
    );
}

#[test]
fn a_circular_dependency_is_a_warning() {
    let source = [
        def(
            ObjectKind::View,
            "a",
            None,
            "CREATE VIEW a AS SELECT * FROM b",
        ),
        def(
            ObjectKind::View,
            "b",
            None,
            "CREATE VIEW b AS SELECT * FROM a",
        ),
    ];
    let script = compose_all(Dialect::Sqlite, &source, &[]);
    assert_eq!(script.statements.len(), 2);
    assert!(
        script
            .warnings
            .iter()
            .any(|w| w.contains("depend on each other: a, b")),
        "{:?}",
        script.warnings
    );
}

#[test]
fn the_script_follows_the_order_of_the_kinds() {
    let source = [
        def(
            ObjectKind::Trigger,
            "audit",
            Some("t"),
            "CREATE TRIGGER audit AFTER INSERT ON src.t FOR EACH ROW EXECUTE FUNCTION src.audit_fn()",
        ),
        def(
            ObjectKind::Function,
            "audit_fn()",
            None,
            "CREATE OR REPLACE FUNCTION src.audit_fn() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN RETURN NEW; END $f$",
        ),
        def(
            ObjectKind::View,
            "v",
            None,
            "CREATE OR REPLACE VIEW src.v AS SELECT 1",
        ),
        def(
            ObjectKind::Sequence,
            "s",
            None,
            "CREATE SEQUENCE src.s AS bigint INCREMENT BY 3 MINVALUE 1 MAXVALUE 9 START WITH 1 CACHE 1 NO CYCLE",
        ),
    ];
    let target = [
        def(
            ObjectKind::Sequence,
            "s",
            None,
            "CREATE SEQUENCE dst.s AS bigint INCREMENT BY 1 MINVALUE 1 MAXVALUE 9 START WITH 1 CACHE 1 NO CYCLE",
        ),
        def(
            ObjectKind::Trigger,
            "gone_trg",
            Some("t"),
            "CREATE TRIGGER gone_trg AFTER DELETE ON dst.t FOR EACH ROW EXECUTE FUNCTION dst.gone_fn()",
        ),
        def(
            ObjectKind::Sequence,
            "gone_seq",
            None,
            "CREATE SEQUENCE dst.gone_seq AS bigint INCREMENT BY 1 MINVALUE 1 MAXVALUE 9 START WITH 1 CACHE 1 NO CYCLE",
        ),
    ];
    let planned = plan_objects(Dialect::Postgres, SCHEMAS, &source, &target);
    let all: Vec<&Planned> = planned.iter().collect();
    let tables = Script {
        statements: vec!["TABLES".to_owned()],
        transactional: true,
        ..Script::default()
    };
    let script = compose(Dialect::Postgres, tables, &all);
    assert!(script.transactional);
    let heads: Vec<&str> = script
        .statements
        .iter()
        .map(|s| {
            s.split(" (")
                .next()
                .unwrap_or(s)
                .split(" AS ")
                .next()
                .unwrap_or(s)
        })
        .map(|s| s.split(" RETURNS").next().unwrap_or(s))
        .collect();
    assert_eq!(
        heads,
        [
            "DROP TRIGGER IF EXISTS gone_trg ON dst.t",
            "ALTER SEQUENCE dst.s",
            "TABLES",
            "DROP SEQUENCE IF EXISTS dst.gone_seq",
            "CREATE OR REPLACE VIEW dst.v",
            "CREATE OR REPLACE FUNCTION dst.audit_fn()",
            "CREATE TRIGGER audit AFTER INSERT ON dst.t FOR EACH ROW EXECUTE FUNCTION dst.audit_fn()",
        ],
        "{:#?}",
        script.statements
    );
    // The qualifier of the source schema was rewritten: said once per object, not twice.
    assert!(script.warnings.iter().any(|w| w.contains("src")));
}

#[test]
fn only_the_picked_objects_are_scripted() {
    let source = [
        def(ObjectKind::View, "a", None, "CREATE VIEW a AS SELECT 1"),
        def(ObjectKind::View, "b", None, "CREATE VIEW b AS SELECT 2"),
    ];
    let planned = plan_objects(Dialect::Sqlite, SCHEMAS, &source, &[]);
    let picked: Vec<&Planned> = planned.iter().filter(|p| p.change.id == "view:b").collect();
    let script = compose(Dialect::Sqlite, Script::default(), &picked);
    assert_eq!(script.statements, ["CREATE VIEW dst.b AS SELECT 2"]);
}

#[test]
fn an_object_a_dialect_cannot_have_says_so() {
    let source = [def(ObjectKind::Trigger, "t", Some("x"), "CREATE TRIGGER t")];
    let planned = plan_objects(Dialect::DuckDb, SCHEMAS, &source, &[]);
    assert_eq!(planned[0].change.statements, Vec::<String>::new());
    assert_eq!(planned[0].change.warnings.len(), 1);
}

async fn sqlite(dir: &std::path::Path, name: &str, sql: &str) -> SqliteConnection {
    let mut config = ConnectionConfig::new(DriverKind::Sqlite);
    config.database = dir.join(name).to_string_lossy().into_owned();
    let conn = SqliteConnection::connect(&config).await.unwrap();
    for statement in sql.split(";\n").filter(|s| !s.trim().is_empty()) {
        conn.execute(statement, &ExecOptions::default())
            .await
            .unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
    conn
}

const BASE: &str = "CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT);\n";

#[tokio::test]
async fn sqlite_round_trip_shows_no_difference_after_the_script() {
    let dir = tempfile::tempdir().unwrap();
    let source = sqlite(
        dir.path(),
        "source.db",
        &format!(
            "{BASE}CREATE TABLE only_src (id INTEGER);\n\
             CREATE VIEW v AS SELECT id, a FROM t;\n\
             CREATE VIEW v2 AS SELECT id FROM v;\n\
             CREATE VIEW same AS SELECT 1 AS one;\n\
             CREATE TRIGGER trg AFTER INSERT ON t BEGIN SELECT 1; END;\n\
             CREATE TRIGGER trg2 AFTER DELETE ON t BEGIN SELECT 2; END"
        ),
    )
    .await;
    let target = sqlite(
        dir.path(),
        "target.db",
        &format!(
            "{BASE}CREATE TABLE only_dst (id INTEGER);\n\
             CREATE VIEW v AS SELECT id FROM t;\n\
             CREATE VIEW same AS select  1  as one;\n\
             CREATE VIEW old AS SELECT 1;\n\
             CREATE TRIGGER trg AFTER INSERT ON t BEGIN SELECT 9; END"
        ),
    )
    .await;
    let found = compare_changes(&source, &target, Dialect::Sqlite, "main", "main", false)
        .await
        .unwrap();
    let ids: Vec<(&str, ChangeKind)> = found
        .changes
        .iter()
        .map(|c| (c.id.as_str(), c.change))
        .collect();
    assert_eq!(
        ids,
        [
            ("table:only_dst", ChangeKind::Gone),
            ("table:only_src", ChangeKind::New),
            ("view:old", ChangeKind::Gone),
            ("view:v", ChangeKind::Changed),
            ("view:v2", ChangeKind::New),
            ("trigger:t.trg", ChangeKind::Changed),
            ("trigger:t.trg2", ChangeKind::New),
        ],
        "{found:#?}"
    );
    let table = &found.changes[1];
    assert!(table.statements[0].contains("CREATE TABLE"), "{table:?}");
    assert!(
        table
            .source
            .as_deref()
            .is_some_and(|s| s.contains("only_src"))
    );
    let gone = &found.changes[0];
    assert!(
        gone.statements.iter().any(|s| s.contains("DROP TABLE")),
        "{gone:?}"
    );

    // One object picked: only it is scripted.
    let one = schema_script(
        &source,
        &target,
        Dialect::Sqlite,
        "main",
        "main",
        &["view:old".to_owned()],
        false,
    )
    .await
    .unwrap();
    assert_eq!(one.statements, ["DROP VIEW IF EXISTS main.old"]);

    let ids: Vec<String> = found.changes.iter().map(|c| c.id.clone()).collect();
    let script = schema_script(
        &source,
        &target,
        Dialect::Sqlite,
        "main",
        "main",
        &ids,
        false,
    )
    .await
    .unwrap();
    crate::apply(&target, &script)
        .await
        .unwrap_or_else(|e| panic!("{e:?}\n{script:#?}"));
    let again = compare_changes(&source, &target, Dialect::Sqlite, "main", "main", false)
        .await
        .unwrap();
    assert!(again.changes.is_empty(), "{again:#?}");
}

fn changed_statements(dialect: Dialect, source: ObjectDef, target: ObjectDef) -> ObjectChange {
    let planned = plan_objects(dialect, SCHEMAS, &[source], &[target]);
    assert_eq!(planned.len(), 1);
    planned.into_iter().next().unwrap().change
}

#[test]
fn a_postgres_view_that_only_adds_columns_is_replaced_in_place() {
    let change = changed_statements(
        Dialect::Postgres,
        def(
            ObjectKind::View,
            "v",
            None,
            "CREATE OR REPLACE VIEW src.v AS\n SELECT t.a, t.b\n FROM src.t",
        ),
        def(
            ObjectKind::View,
            "v",
            None,
            "CREATE OR REPLACE VIEW dst.v AS\n SELECT t.a\n FROM dst.t",
        ),
    );
    assert_eq!(change.statements.len(), 1, "{:?}", change.statements);
    assert!(change.statements[0].starts_with("CREATE OR REPLACE VIEW dst.v"));
}

#[test]
fn a_postgres_view_that_loses_or_reorders_a_column_is_dropped_first() {
    for (new, old) in [
        ("SELECT t.a FROM src.t", "SELECT t.a, t.b FROM dst.t"),
        ("SELECT t.b, t.a FROM src.t", "SELECT t.a, t.b FROM dst.t"),
        ("SELECT t.a AS x FROM src.t", "SELECT t.a FROM dst.t"),
    ] {
        let change = changed_statements(
            Dialect::Postgres,
            def(
                ObjectKind::View,
                "v",
                None,
                &format!("CREATE OR REPLACE VIEW src.v AS\n {new}"),
            ),
            def(
                ObjectKind::View,
                "v",
                None,
                &format!("CREATE OR REPLACE VIEW dst.v AS\n {old}"),
            ),
        );
        assert_eq!(change.statements[0], "DROP VIEW IF EXISTS dst.v", "{new}");
        assert!(change.statements[1].starts_with("CREATE OR REPLACE VIEW dst.v"));
        assert!(
            change.warnings.iter().any(|w| w.contains("recreated")),
            "{:?}",
            change.warnings
        );
    }
}

fn with_columns(mut def: ObjectDef, columns: &[(&str, &str)]) -> ObjectDef {
    def.columns = Some(
        columns
            .iter()
            .map(|(name, ty)| ViewColumn {
                name: (*name).to_owned(),
                data_type: (*ty).to_owned(),
            })
            .collect(),
    );
    def
}

#[test]
fn a_view_whose_column_changes_type_is_a_change_even_when_its_text_is_the_same() {
    let text =
        |schema: &str| format!("CREATE OR REPLACE VIEW {schema}.v AS\n SELECT t.a FROM {schema}.t");
    let view = |schema: &str, ty: &str| {
        with_columns(
            def(ObjectKind::View, "v", None, &text(schema)),
            &[("a", ty)],
        )
    };
    for dialect in [Dialect::Postgres, Dialect::MySql, Dialect::Sqlite] {
        let planned = plan_objects(
            dialect,
            SCHEMAS,
            &[view("src", "bigint")],
            &[view("dst", "integer")],
        );
        assert_eq!(planned.len(), 1, "{dialect:?}");
    }
    // The same types, or a type that only names its own schema, are no change.
    let same = plan_objects(
        Dialect::Postgres,
        SCHEMAS,
        &[view("src", "src.mood")],
        &[view("dst", "dst.mood")],
    );
    assert!(same.is_empty());
    // Without the columns the text decides, as before.
    let unknown = plan_objects(
        Dialect::Postgres,
        SCHEMAS,
        &[def(ObjectKind::View, "v", None, &text("src"))],
        &[view("dst", "integer")],
    );
    assert!(unknown.is_empty());
}

#[test]
fn a_postgres_view_that_changes_a_column_type_is_dropped_first_with_a_warning() {
    let source = with_columns(
        def(
            ObjectKind::View,
            "v",
            None,
            "CREATE OR REPLACE VIEW src.v AS\n SELECT t.a FROM src.t",
        ),
        &[("a", "bigint")],
    );
    let target = with_columns(
        def(
            ObjectKind::View,
            "v",
            None,
            "CREATE OR REPLACE VIEW dst.v AS\n SELECT t.a FROM dst.t",
        ),
        &[("a", "integer")],
    );
    let change = changed_statements(Dialect::Postgres, source.clone(), target.clone());
    assert_eq!(change.statements[0], "DROP VIEW IF EXISTS dst.v");
    assert!(change.statements[1].starts_with("CREATE OR REPLACE VIEW dst.v"));
    assert!(
        change
            .warnings
            .iter()
            .any(|w| w.contains("integer to bigint")),
        "{:?}",
        change.warnings
    );
    assert!(change.warnings.iter().any(|w| w.contains("recreated")));
    // MySQL replaces a view whatever its column types.
    let change = changed_statements(Dialect::MySql, source, target);
    assert_eq!(change.statements.len(), 1);
}

#[test]
fn a_postgres_function_that_changes_its_result_or_parameter_names_is_dropped_first() {
    let function = |schema: &str, params: &str, returns: &str, body: &str| {
        def(
            ObjectKind::Function,
            "f(integer)",
            None,
            &format!(
                "CREATE OR REPLACE FUNCTION {schema}.f({params})\n RETURNS {returns}\n LANGUAGE sql\nAS $function$ {body} $function$"
            ),
        )
    };
    // The body alone: replaced in place.
    let same = changed_statements(
        Dialect::Postgres,
        function("src", "x integer", "integer", "SELECT 2"),
        function("dst", "x integer", "integer", "SELECT 1"),
    );
    assert_eq!(same.statements.len(), 1);
    for (params, returns) in [("x integer", "bigint"), ("y integer", "integer")] {
        let change = changed_statements(
            Dialect::Postgres,
            function("src", params, returns, "SELECT 2"),
            function("dst", "x integer", "integer", "SELECT 1"),
        );
        assert_eq!(
            change.statements[0],
            "DROP FUNCTION IF EXISTS dst.f(integer)"
        );
        assert!(change.statements[1].starts_with("CREATE OR REPLACE FUNCTION dst.f("));
        assert!(
            change.warnings.iter().any(|w| w.contains("recreated")),
            "{:?}",
            change.warnings
        );
    }
}

#[test]
fn other_dialects_replace_a_view_whatever_its_columns() {
    let change = changed_statements(
        Dialect::MySql,
        def(
            ObjectKind::View,
            "v",
            None,
            "CREATE VIEW `v` AS select 1 AS `a`",
        ),
        def(
            ObjectKind::View,
            "v",
            None,
            "CREATE VIEW `v` AS select 1 AS `a`, 2 AS `b`",
        ),
    );
    assert_eq!(change.statements.len(), 1);
    assert!(change.statements[0].starts_with("CREATE OR REPLACE VIEW"));
}

#[test]
fn a_function_body_that_names_the_source_schema_is_rewritten_with_a_warning() {
    let change = changed_statements(
        Dialect::Postgres,
        def(
            ObjectKind::Function,
            "f()",
            None,
            "CREATE OR REPLACE FUNCTION src.f()\n RETURNS integer\n LANGUAGE sql\nAS $function$ SELECT count(*)::int FROM src.orders $function$",
        ),
        def(
            ObjectKind::Function,
            "f()",
            None,
            "CREATE OR REPLACE FUNCTION dst.f()\n RETURNS integer\n LANGUAGE sql\nAS $function$ SELECT 0 $function$",
        ),
    );
    let create = change.statements.last().unwrap();
    assert!(create.contains("FROM dst.orders"), "{create}");
    assert!(
        change.warnings.iter().any(|w| w.contains("body of f()")),
        "{:?}",
        change.warnings
    );
}
