//! The statements that create, replace, alter and drop one object, from its definition as the
//! driver reads it (`Connection::object_ddl`). `OR REPLACE` where the dialect has it, a drop
//! first where it does not; a sequence that exists is altered, never dropped, which would
//! lose its value. The limits are those of [`crate::create_object`]: no sequences on SQLite,
//! no triggers on DuckDB, no materialized views outside PostgreSQL and Oracle.

use std::fmt::Write;

use platypus_core::ObjectKind;
use platypus_sql::Dialect;

use super::ObjectDef;
use super::text::{
    Target, arguments, bare, base_name, body_mentions, first_statement, or_replace, retarget,
    routine_signature, tokenize, view_columns, without_definer,
};

/// The statements for one object: `drops` first, then `creates`, both in order.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Plan {
    pub drops: Vec<String>,
    pub creates: Vec<String>,
    pub warnings: Vec<String>,
}

/// The schema a definition is read from and the one it is made in.
#[derive(Debug, Clone, Copy)]
pub(super) struct Schemas<'a> {
    pub source: &'a str,
    pub target: &'a str,
}

/// Whether the dialect lists and compares objects of this kind.
pub(super) fn supported(dialect: Dialect, kind: ObjectKind) -> bool {
    use ObjectKind::{Function, MaterializedView, Procedure, Sequence, Trigger, View};
    match dialect {
        Dialect::Postgres | Dialect::Oracle => matches!(
            kind,
            View | MaterializedView | Sequence | Function | Procedure | Trigger
        ),
        Dialect::MySql | Dialect::SqlServer => {
            matches!(kind, View | Sequence | Function | Procedure | Trigger)
        }
        Dialect::Sqlite => matches!(kind, View | Trigger),
        Dialect::DuckDb => matches!(kind, View | Sequence | Function),
        _ => false,
    }
}

/// How the dialect replaces an object that exists.
#[derive(Clone, Copy)]
enum Replace {
    /// `CREATE OR REPLACE` or `CREATE OR ALTER`: the text says it.
    InPlace,
    /// The object is dropped first.
    DropFirst,
}

/// The statement that drops the object `def` of `schema`.
pub(super) fn drop_statement(dialect: Dialect, schema: &str, def: &ObjectDef) -> String {
    // Oracle has no IF EXISTS before 23ai.
    let ie = if dialect == Dialect::Oracle {
        ""
    } else {
        "IF EXISTS "
    };
    let qualified = dialect.qualified(Some(schema), base_name(&def.name));
    let args = if dialect == Dialect::Postgres {
        arguments(&def.name)
    } else {
        ""
    };
    match def.kind {
        ObjectKind::MaterializedView => format!("DROP MATERIALIZED VIEW {ie}{qualified}"),
        ObjectKind::Function if dialect == Dialect::DuckDb => {
            let table = tokenize(dialect, &def.ddl)
                .windows(2)
                .any(|w| w[0].text == "as" && w[1].text == "table");
            let table = if table { "TABLE " } else { "" };
            format!("DROP MACRO {table}{ie}{qualified}")
        }
        ObjectKind::Function => format!("DROP FUNCTION {ie}{qualified}{args}"),
        ObjectKind::Procedure => format!("DROP PROCEDURE {ie}{qualified}{args}"),
        ObjectKind::Trigger => match (dialect, def.parent.as_deref()) {
            (Dialect::Postgres, Some(table)) => format!(
                "DROP TRIGGER {ie}{} ON {}",
                dialect.quote_ident(&def.name),
                dialect.qualified(Some(schema), table)
            ),
            _ => format!("DROP TRIGGER {ie}{qualified}"),
        },
        ObjectKind::Sequence => format!("DROP SEQUENCE {ie}{qualified}"),
        _ => format!("DROP VIEW {ie}{qualified}"),
    }
}

/// The plan that drops `def`, which only the target has.
pub(super) fn drop_plan(dialect: Dialect, schema: &str, def: &ObjectDef) -> Plan {
    Plan {
        drops: vec![drop_statement(dialect, schema, def)],
        ..Plan::default()
    }
}

/// The plan that makes the target have `source`, replacing `existing` when the target has
/// an object of that name.
pub(super) fn create_plan(
    dialect: Dialect,
    schemas: Schemas<'_>,
    source: &ObjectDef,
    existing: Option<&ObjectDef>,
) -> Result<Plan, String> {
    if !supported(dialect, source.kind) {
        return Err("This database cannot create this kind of object.".to_owned());
    }
    if source.kind == ObjectKind::Sequence {
        return Ok(sequence_plan(dialect, schemas, source, existing));
    }
    let target = Target {
        schemas: (schemas.source, schemas.target),
        // A PostgreSQL trigger belongs to its table: its name has no schema.
        qualify_name: !(dialect == Dialect::Postgres && source.kind == ObjectKind::Trigger),
        qualify_table: dialect == Dialect::MySql && source.kind == ObjectKind::Trigger,
    };
    let (text, rewritten) = retarget(dialect, &source.ddl, &target);
    let cannot_replace =
        existing.is_some_and(|old| !replaces_in_place(dialect, schemas, source, old));
    let (replace, text) = definition(dialect, source.kind, &text, cannot_replace);
    let mut plan = Plan::default();
    if let Some((column, old, new)) = existing
        .filter(|_| dialect == Dialect::Postgres && source.kind == ObjectKind::View)
        .and_then(|old| changed_column_type(schemas, source, old))
    {
        plan.warnings.push(format!(
            "The column {column} of {} changes its type ({old} to {new}): PostgreSQL cannot \
             do that in place.",
            source.name
        ));
    }
    if cannot_replace {
        plan.warnings.push(format!(
            "{} cannot be replaced in place (its columns or signature change): it is dropped and \
             created again, so the objects that depend on it must be recreated.",
            source.name
        ));
    }
    if rewritten {
        plan.warnings.push(rewritten_warning(schemas));
    }
    if body_mentions(dialect, &source.ddl, schemas.source) && schemas.source != schemas.target {
        plan.warnings.push(format!(
            "The body of {} names the schema {}: those references are written as {}.",
            source.name, schemas.source, schemas.target
        ));
    }
    if let (Replace::DropFirst, Some(old)) = (replace, existing) {
        plan.drops
            .push(drop_statement(dialect, schemas.target, old));
    }
    plan.creates.push(text);
    Ok(plan)
}

/// A column of the view `source` (its name, the type on the target, the type on the source)
/// that `target` has with another type, when the catalog told both lists of columns.
pub(super) fn changed_column_type(
    schemas: Schemas<'_>,
    source: &ObjectDef,
    target: &ObjectDef,
) -> Option<(String, String, String)> {
    let (from, to) = (source.columns.as_ref()?, target.columns.as_ref()?);
    let key = |schema: &str, ty: &str| {
        let schema = schema.to_lowercase();
        let ty = strip_qualifier(&ty.to_lowercase(), &format!("\"{schema}\"."));
        strip_qualifier(&ty, &format!("{schema}."))
    };
    from.iter().find_map(|new| {
        let old = to.iter().find(|c| c.name == new.name)?;
        (key(schemas.source, &new.data_type) != key(schemas.target, &old.data_type)).then(|| {
            (
                new.name.clone(),
                old.data_type.clone(),
                new.data_type.clone(),
            )
        })
    })
}

/// `text` without `qualifier` (a schema and its dot) where it stands as a whole qualifier: at the
/// start or after a character that cannot be part of a name, so `meta.mood` keeps its `meta.`
/// when the schema is `a`.
fn strip_qualifier(text: &str, qualifier: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(qualifier) {
        let before = rest[..at]
            .chars()
            .next_back()
            .or_else(|| out.chars().next_back());
        let joined = before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '"'));
        out.push_str(&rest[..at]);
        if joined {
            out.push_str(qualifier);
        }
        rest = &rest[at + qualifier.len()..];
    }
    out.push_str(rest);
    out
}

fn rewritten_warning(schemas: Schemas<'_>) -> String {
    format!(
        "References to the schema {} are written as {}.",
        schemas.source, schemas.target
    )
}

/// Whether `CREATE OR REPLACE` can turn `old` into `source`. PostgreSQL refuses it for a view
/// that drops, renames or reorders columns (it only appends) and for a routine whose
/// parameter names or return type change; the other dialects replace without such limits.
fn replaces_in_place(
    dialect: Dialect,
    schemas: Schemas<'_>,
    source: &ObjectDef,
    old: &ObjectDef,
) -> bool {
    if dialect != Dialect::Postgres {
        return true;
    }
    match source.kind {
        ObjectKind::View => {
            let names = match (
                view_columns(dialect, &old.ddl),
                view_columns(dialect, &source.ddl),
            ) {
                (Some(old), Some(new)) => new.starts_with(&old),
                _ => false,
            };
            // A column that changes type cannot be replaced either.
            names && changed_column_type(schemas, source, old).is_none()
        }
        ObjectKind::Function | ObjectKind::Procedure => {
            routine_signature(dialect, schemas.target, &old.ddl)
                == routine_signature(dialect, schemas.source, &source.ddl)
        }
        _ => true,
    }
}

/// The `CREATE` statement of a view, routine or trigger as the dialect replaces it, and how;
/// `drop_first` when the dialect's `OR REPLACE` cannot do this change.
fn definition(
    dialect: Dialect,
    kind: ObjectKind,
    text: &str,
    drop_first: bool,
) -> (Replace, String) {
    let plsql = matches!(
        kind,
        ObjectKind::Function | ObjectKind::Procedure | ObjectKind::Trigger
    );
    match dialect {
        Dialect::Postgres => {
            let text = bare(text, false);
            if drop_first || matches!(kind, ObjectKind::MaterializedView | ObjectKind::Trigger) {
                (Replace::DropFirst, text)
            } else {
                (Replace::InPlace, or_replace(dialect, &text, "REPLACE"))
            }
        }
        Dialect::MySql => {
            let text = without_definer(dialect, &bare(text, false));
            if kind == ObjectKind::View {
                (Replace::InPlace, or_replace(dialect, &text, "REPLACE"))
            } else {
                (Replace::DropFirst, text)
            }
        }
        Dialect::SqlServer => (
            Replace::InPlace,
            or_replace(dialect, &bare(text, false), "ALTER"),
        ),
        Dialect::Oracle if kind == ObjectKind::MaterializedView => {
            (Replace::DropFirst, bare(text, false))
        }
        Dialect::Oracle => {
            let text = if kind == ObjectKind::Trigger {
                first_statement(dialect, text)
            } else {
                text.to_owned()
            };
            (
                Replace::InPlace,
                or_replace(dialect, &bare(&text, plsql), "REPLACE"),
            )
        }
        Dialect::DuckDb => (
            Replace::InPlace,
            or_replace(dialect, &bare(text, false), "REPLACE"),
        ),
        _ => (Replace::DropFirst, bare(text, false)),
    }
}

/// The options of a sequence, read from its definition. Numbers stay text: they may not fit
/// in an `i64` (Oracle's largest maximum has 28 digits).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct SequenceOptions {
    data_type: Option<String>,
    start: Option<String>,
    increment: Option<String>,
    min: Option<String>,
    max: Option<String>,
    cache: Option<String>,
    cycle: bool,
}

/// The number that follows a keyword (after `BY`, `WITH` or `=`), signed, and where the
/// next keyword is.
fn number(words: &[&str], mut i: usize) -> (Option<String>, usize) {
    while words
        .get(i)
        .is_some_and(|w| matches!(*w, "by" | "with" | "="))
    {
        i += 1;
    }
    let sign = if words.get(i) == Some(&"-") {
        i += 1;
        "-"
    } else {
        ""
    };
    match words.get(i) {
        Some(w) if !w.is_empty() && w.chars().all(|c| c.is_ascii_digit()) => {
            (Some(format!("{sign}{w}")), i + 1)
        }
        _ => (None, i),
    }
}

/// The options in the `CREATE SEQUENCE` text `ddl`.
pub(super) fn sequence_options(dialect: Dialect, ddl: &str) -> SequenceOptions {
    let toks = tokenize(dialect, ddl);
    let words: Vec<&str> = toks.iter().map(|t| t.text.as_str()).collect();
    let mut options = SequenceOptions::default();
    let mut i = 0;
    while i < words.len() {
        let negated = i > 0 && words[i - 1] == "no";
        let (slot, value_at) = match words[i] {
            "as" if options.data_type.is_none() => {
                options.data_type = words.get(i + 1).map(|w| (*w).to_owned());
                i += 2;
                continue;
            }
            "increment" => (&mut options.increment, i + 1),
            "minvalue" if !negated => (&mut options.min, i + 1),
            "maxvalue" if !negated => (&mut options.max, i + 1),
            "start" => (&mut options.start, i + 1),
            "cache" if !negated => (&mut options.cache, i + 1),
            "cycle" => {
                options.cycle = !negated;
                i += 1;
                continue;
            }
            _ => {
                i += 1;
                continue;
            }
        };
        let (value, next) = number(&words, value_at);
        *slot = value;
        i = next.max(i + 1);
    }
    options
}

/// Whether two sequences are the same. Oracle's definition says where the sequence is now
/// as its start, which moves with use.
pub(super) fn same_sequence(dialect: Dialect, a: &str, b: &str) -> bool {
    let (mut a, mut b) = (sequence_options(dialect, a), sequence_options(dialect, b));
    if dialect == Dialect::Oracle {
        a.start = None;
        b.start = None;
    }
    a == b
}

fn sequence_plan(
    dialect: Dialect,
    schemas: Schemas<'_>,
    source: &ObjectDef,
    existing: Option<&ObjectDef>,
) -> Plan {
    let target = Target {
        schemas: (schemas.source, schemas.target),
        qualify_name: true,
        qualify_table: false,
    };
    let (text, rewritten) = retarget(dialect, &source.ddl, &target);
    let mut plan = Plan::default();
    if rewritten {
        plan.warnings.push(rewritten_warning(schemas));
    }
    let Some(old) = existing else {
        plan.creates.push(bare(&text, false));
        return plan;
    };
    if dialect == Dialect::DuckDb {
        // DuckDB has no ALTER SEQUENCE.
        plan.drops
            .push(drop_statement(dialect, schemas.target, old));
        plan.creates.push(bare(&text, false));
        plan.warnings.push(format!(
            "DuckDB cannot alter a sequence: {} is dropped and created again, which restarts it.",
            source.name
        ));
        return plan;
    }
    let options = sequence_options(dialect, &source.ddl);
    let qualified = dialect.qualified(Some(schemas.target), &source.name);
    plan.creates
        .push(alter_sequence(dialect, &qualified, &options));
    if dialect == Dialect::SqlServer && options.start != sequence_options(dialect, &old.ddl).start {
        plan.warnings.push(format!(
            "SQL Server cannot change the start value of {}: it stays as the target has it.",
            source.name
        ));
    }
    plan
}

/// `ALTER SEQUENCE` with every option the dialect can change. The value the sequence has
/// reached is not touched.
fn alter_sequence(dialect: Dialect, qualified: &str, o: &SequenceOptions) -> String {
    let mut sql = format!("ALTER SEQUENCE {qualified}");
    let mut add = |text: String| {
        let _ = write!(sql, " {text}");
    };
    // The keyword of a limit that is not there: `NO MINVALUE`, or `NOMINVALUE` on Oracle.
    let none = |word: &str| {
        if dialect == Dialect::Oracle {
            format!("NO{word}")
        } else {
            format!("NO {word}")
        }
    };
    if dialect == Dialect::Postgres
        && let Some(t) = &o.data_type
    {
        add(format!("AS {t}"));
    }
    if let Some(n) = &o.increment {
        add(format!("INCREMENT BY {n}"));
    }
    add(o
        .min
        .as_ref()
        .map_or_else(|| none("MINVALUE"), |n| format!("MINVALUE {n}")));
    add(o
        .max
        .as_ref()
        .map_or_else(|| none("MAXVALUE"), |n| format!("MAXVALUE {n}")));
    if let Some(n) = o
        .start
        .as_ref()
        .filter(|_| matches!(dialect, Dialect::Postgres | Dialect::MySql))
    {
        add(format!("START WITH {n}"));
    }
    match (&o.cache, dialect) {
        (Some(n), _) => add(format!("CACHE {n}")),
        (None, Dialect::Oracle) => add("NOCACHE".to_owned()),
        (None, Dialect::SqlServer) => add("NO CACHE".to_owned()),
        (None, _) => {}
    }
    add(match (o.cycle, dialect) {
        (true, _) => "CYCLE".to_owned(),
        (false, Dialect::Oracle | Dialect::MySql) => "NOCYCLE".to_owned(),
        (false, _) => "NO CYCLE".to_owned(),
    });
    sql
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object_compare::ViewColumn;

    fn view_with(ty: &str) -> ObjectDef {
        ObjectDef {
            columns: Some(vec![ViewColumn {
                name: "m".to_owned(),
                data_type: ty.to_owned(),
            }]),
            ..def(ObjectKind::View, "v", None, "")
        }
    }

    #[test]
    fn a_schema_is_stripped_from_a_type_only_as_a_whole_qualifier() {
        let schemas = Schemas {
            source: "a",
            target: "b",
        };
        // `a.mood` is `mood` in the schema `a`; `meta.mood` is another type that merely ends
        // in the letter of the schema.
        assert!(changed_column_type(schemas, &view_with("a.mood"), &view_with("b.mood")).is_none());
        assert!(
            changed_column_type(schemas, &view_with("\"a\".mood"), &view_with("mood")).is_none()
        );
        assert!(
            changed_column_type(schemas, &view_with("meta.mood"), &view_with("mood")).is_some()
        );
        assert_eq!(strip_qualifier("meta.mood", "a."), "meta.mood");
    }

    fn def(kind: ObjectKind, name: &str, parent: Option<&str>, ddl: &str) -> ObjectDef {
        ObjectDef {
            kind,
            name: name.to_owned(),
            parent: parent.map(str::to_owned),
            ddl: ddl.to_owned(),
            columns: None,
        }
    }

    fn schemas() -> Schemas<'static> {
        Schemas {
            source: "src",
            target: "dst",
        }
    }

    fn plan(dialect: Dialect, source: &ObjectDef, existing: Option<&ObjectDef>) -> Plan {
        create_plan(dialect, schemas(), source, existing).unwrap()
    }

    #[test]
    fn postgres_view_function_and_materialized_view() {
        let view = def(
            ObjectKind::View,
            "v",
            None,
            "CREATE OR REPLACE VIEW src.v AS\nSELECT 1 AS a;",
        );
        let p = plan(Dialect::Postgres, &view, Some(&view));
        assert_eq!(p.drops, Vec::<String>::new());
        assert_eq!(
            p.creates,
            ["CREATE OR REPLACE VIEW dst.v AS\nSELECT 1 AS a"]
        );
        assert_eq!(p.warnings.len(), 1);

        let function = def(
            ObjectKind::Function,
            "add(integer, integer)",
            None,
            "CREATE OR REPLACE FUNCTION src.add(a integer, b integer)\n RETURNS integer\n LANGUAGE sql\nAS $function$select a + b$function$\n;",
        );
        let p = plan(Dialect::Postgres, &function, None);
        assert_eq!(
            p.creates,
            [
                "CREATE OR REPLACE FUNCTION dst.add(a integer, b integer)\n RETURNS integer\n LANGUAGE sql\nAS $function$select a + b$function$"
            ]
        );
        assert_eq!(
            drop_statement(Dialect::Postgres, "dst", &function),
            "DROP FUNCTION IF EXISTS dst.add(integer, integer)"
        );

        let matview = def(
            ObjectKind::MaterializedView,
            "m",
            None,
            "CREATE MATERIALIZED VIEW src.m AS\nSELECT 1 AS a;",
        );
        assert_eq!(
            plan(Dialect::Postgres, &matview, None).drops,
            Vec::<String>::new()
        );
        let p = plan(Dialect::Postgres, &matview, Some(&matview));
        assert_eq!(p.drops, ["DROP MATERIALIZED VIEW IF EXISTS dst.m"]);
        assert_eq!(
            p.creates,
            ["CREATE MATERIALIZED VIEW dst.m AS\nSELECT 1 AS a"]
        );
    }

    #[test]
    fn postgres_trigger_is_dropped_and_created() {
        let trigger = def(
            ObjectKind::Trigger,
            "audit",
            Some("orders"),
            "CREATE TRIGGER audit AFTER INSERT ON src.orders FOR EACH ROW EXECUTE FUNCTION src.audit_fn();",
        );
        let p = plan(Dialect::Postgres, &trigger, Some(&trigger));
        assert_eq!(p.drops, ["DROP TRIGGER IF EXISTS audit ON dst.orders"]);
        assert_eq!(
            p.creates,
            [
                "CREATE TRIGGER audit AFTER INSERT ON dst.orders FOR EACH ROW EXECUTE FUNCTION dst.audit_fn()"
            ]
        );
    }

    #[test]
    fn mysql_drops_the_definer_and_replaces() {
        let view = def(
            ObjectKind::View,
            "v",
            None,
            "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v` AS select `src`.`t`.`a` AS `a` from `src`.`t`;",
        );
        let p = plan(Dialect::MySql, &view, Some(&view));
        assert_eq!(p.drops, Vec::<String>::new());
        assert_eq!(
            p.creates,
            [
                "CREATE OR REPLACE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW dst.`v` AS select dst.`t`.`a` AS `a` from dst.`t`"
            ]
        );
        let function = def(
            ObjectKind::Function,
            "f",
            None,
            "CREATE DEFINER=`root`@`%` FUNCTION `f`(a int) RETURNS int DETERMINISTIC\nBEGIN RETURN a; END;",
        );
        let p = plan(Dialect::MySql, &function, Some(&function));
        assert_eq!(p.drops, ["DROP FUNCTION IF EXISTS dst.f"]);
        assert_eq!(
            p.creates,
            ["CREATE FUNCTION dst.`f`(a int) RETURNS int DETERMINISTIC\nBEGIN RETURN a; END"]
        );
        let trigger = def(
            ObjectKind::Trigger,
            "trg",
            Some("t"),
            "CREATE DEFINER=`root`@`%` TRIGGER `trg` BEFORE INSERT ON `t` FOR EACH ROW SET NEW.a = 1;",
        );
        let p = plan(Dialect::MySql, &trigger, None);
        assert_eq!(
            p.creates,
            ["CREATE TRIGGER dst.`trg` BEFORE INSERT ON dst.`t` FOR EACH ROW SET NEW.a = 1"]
        );
    }

    #[test]
    fn sqlite_drops_first() {
        let view = def(
            ObjectKind::View,
            "v",
            None,
            "CREATE VIEW v AS SELECT 1 AS a;",
        );
        let p = plan(Dialect::Sqlite, &view, Some(&view));
        assert_eq!(p.drops, ["DROP VIEW IF EXISTS dst.v"]);
        assert_eq!(p.creates, ["CREATE VIEW dst.v AS SELECT 1 AS a"]);
        let trigger = def(
            ObjectKind::Trigger,
            "trg",
            Some("t"),
            "CREATE TRIGGER trg AFTER INSERT ON t BEGIN SELECT 1; END;",
        );
        let p = plan(Dialect::Sqlite, &trigger, Some(&trigger));
        assert_eq!(p.drops, ["DROP TRIGGER IF EXISTS dst.trg"]);
        assert_eq!(
            p.creates,
            ["CREATE TRIGGER dst.trg AFTER INSERT ON t BEGIN SELECT 1; END"]
        );
        let sequence = def(ObjectKind::Sequence, "s", None, "CREATE SEQUENCE s;");
        assert!(create_plan(Dialect::Sqlite, schemas(), &sequence, None).is_err());
    }

    #[test]
    fn sql_server_alters_in_place() {
        let procedure = def(
            ObjectKind::Procedure,
            "p",
            None,
            "CREATE PROCEDURE src.p AS\nBEGIN\n  SELECT 1;\nEND",
        );
        let p = plan(Dialect::SqlServer, &procedure, Some(&procedure));
        assert_eq!(p.drops, Vec::<String>::new());
        assert_eq!(
            p.creates,
            ["CREATE OR ALTER PROCEDURE dst.p AS\nBEGIN\n  SELECT 1;\nEND"]
        );
        let trigger = def(
            ObjectKind::Trigger,
            "trg",
            Some("t"),
            "create trigger trg on dbo.t after insert as select 1",
        );
        let p = plan(Dialect::SqlServer, &trigger, None);
        assert_eq!(
            p.creates,
            ["create OR ALTER trigger dst.trg on dbo.t after insert as select 1"]
        );
        assert_eq!(
            drop_statement(Dialect::SqlServer, "dst", &trigger),
            "DROP TRIGGER IF EXISTS dst.trg"
        );
    }

    #[test]
    fn oracle_keeps_the_block_terminator() {
        let function = def(
            ObjectKind::Function,
            "F",
            None,
            "  CREATE OR REPLACE EDITIONABLE FUNCTION \"SRC\".\"F\" RETURN NUMBER AS\nBEGIN RETURN 1; END;\n/",
        );
        let p = plan(Dialect::Oracle, &function, Some(&function));
        assert_eq!(
            p.creates,
            [
                "CREATE OR REPLACE EDITIONABLE FUNCTION \"dst\".\"F\" RETURN NUMBER AS\nBEGIN RETURN 1; END;"
            ]
        );
        let trigger = def(
            ObjectKind::Trigger,
            "T",
            Some("E"),
            "CREATE OR REPLACE TRIGGER \"SRC\".\"T\" BEFORE INSERT ON \"SRC\".\"E\"\nBEGIN NULL; END;\n\nALTER TRIGGER \"SRC\".\"T\" ENABLE;",
        );
        let p = plan(Dialect::Oracle, &trigger, None);
        assert_eq!(
            p.creates,
            [
                "CREATE OR REPLACE TRIGGER \"dst\".\"T\" BEFORE INSERT ON \"dst\".\"E\"\nBEGIN NULL; END;"
            ]
        );
        let view = def(
            ObjectKind::View,
            "V",
            None,
            "CREATE VIEW \"SRC\".\"V\" AS SELECT 1 FROM DUAL;",
        );
        assert_eq!(
            plan(Dialect::Oracle, &view, None).creates,
            ["CREATE OR REPLACE VIEW \"dst\".\"V\" AS SELECT 1 FROM DUAL"]
        );
        assert_eq!(
            drop_statement(Dialect::Oracle, "DST", &view),
            "DROP VIEW DST.V"
        );
    }

    #[test]
    fn duckdb_macros_and_views() {
        let view = def(
            ObjectKind::View,
            "v",
            None,
            "CREATE VIEW v AS SELECT 1 AS a;",
        );
        assert_eq!(
            plan(Dialect::DuckDb, &view, None).creates,
            ["CREATE OR REPLACE VIEW dst.v AS SELECT 1 AS a"]
        );
        let table_macro = def(
            ObjectKind::Function,
            "m",
            None,
            "CREATE MACRO m(a) AS TABLE SELECT a;",
        );
        assert_eq!(
            drop_statement(Dialect::DuckDb, "dst", &table_macro),
            "DROP MACRO TABLE IF EXISTS dst.m"
        );
        let trigger = def(ObjectKind::Trigger, "t", Some("x"), "CREATE TRIGGER t");
        assert!(create_plan(Dialect::DuckDb, schemas(), &trigger, None).is_err());
    }

    #[test]
    fn reads_the_options_of_a_sequence() {
        let pg = sequence_options(
            Dialect::Postgres,
            "CREATE SEQUENCE public.s\n    AS bigint\n    INCREMENT BY 5\n    MINVALUE 1\n    MAXVALUE 9223372036854775807\n    START WITH 10\n    CACHE 3\n    CYCLE;",
        );
        assert_eq!(pg.data_type.as_deref(), Some("bigint"));
        assert_eq!(pg.increment.as_deref(), Some("5"));
        assert_eq!(pg.start.as_deref(), Some("10"));
        assert_eq!(pg.cache.as_deref(), Some("3"));
        assert!(pg.cycle);
        let negative = sequence_options(
            Dialect::Postgres,
            "CREATE SEQUENCE s INCREMENT BY -1 MINVALUE -100 MAXVALUE -1 START WITH -1 CACHE 1 NO CYCLE;",
        );
        assert_eq!(negative.increment.as_deref(), Some("-1"));
        assert_eq!(negative.min.as_deref(), Some("-100"));
        assert!(!negative.cycle);
        let oracle = sequence_options(
            Dialect::Oracle,
            "CREATE SEQUENCE \"HR\".\"S\" MINVALUE 1 MAXVALUE 99999999999999999999999999 INCREMENT BY 1 START WITH 21 CACHE 20 NOORDER NOCYCLE NOKEEP NOSCALE GLOBAL",
        );
        assert_eq!(oracle.max.as_deref(), Some("99999999999999999999999999"));
        assert!(!oracle.cycle);
        // Where an Oracle sequence is now moves with use: not a difference.
        assert!(same_sequence(
            Dialect::Oracle,
            "CREATE SEQUENCE s MINVALUE 1 START WITH 21 CACHE 20 NOCYCLE",
            "CREATE SEQUENCE s MINVALUE 1 START WITH 41 CACHE 20 NOCYCLE"
        ));
        assert!(!same_sequence(
            Dialect::Postgres,
            "CREATE SEQUENCE s START WITH 1",
            "CREATE SEQUENCE s START WITH 2"
        ));
    }

    #[test]
    fn a_sequence_is_altered_not_dropped() {
        let source = def(
            ObjectKind::Sequence,
            "s",
            None,
            "CREATE SEQUENCE src.s\n    AS bigint\n    INCREMENT BY 2\n    MINVALUE 1\n    MAXVALUE 100\n    START WITH 5\n    CACHE 1\n    CYCLE;",
        );
        let old = def(
            ObjectKind::Sequence,
            "s",
            None,
            "CREATE SEQUENCE dst.s AS bigint INCREMENT BY 1 MINVALUE 1 MAXVALUE 100 START WITH 5 CACHE 1 NO CYCLE;",
        );
        let p = plan(Dialect::Postgres, &source, Some(&old));
        assert_eq!(p.drops, Vec::<String>::new());
        assert_eq!(
            p.creates,
            [
                "ALTER SEQUENCE dst.s AS bigint INCREMENT BY 2 MINVALUE 1 MAXVALUE 100 START WITH 5 CACHE 1 CYCLE"
            ]
        );
        let p = plan(Dialect::Postgres, &source, None);
        assert_eq!(
            p.creates,
            [
                "CREATE SEQUENCE dst.s\n    AS bigint\n    INCREMENT BY 2\n    MINVALUE 1\n    MAXVALUE 100\n    START WITH 5\n    CACHE 1\n    CYCLE"
            ]
        );
        let p = plan(Dialect::Oracle, &source, Some(&old));
        assert_eq!(
            p.creates,
            ["ALTER SEQUENCE \"dst\".\"s\" INCREMENT BY 2 MINVALUE 1 MAXVALUE 100 CACHE 1 CYCLE"]
        );
        let ms = def(
            ObjectKind::Sequence,
            "s",
            None,
            "CREATE SEQUENCE [src].[s] AS bigint START WITH 1 INCREMENT BY 1 MINVALUE 1 MAXVALUE 10 NO CYCLE;",
        );
        let p = plan(Dialect::SqlServer, &ms, Some(&source));
        assert_eq!(
            p.creates,
            ["ALTER SEQUENCE dst.s INCREMENT BY 1 MINVALUE 1 MAXVALUE 10 NO CACHE NO CYCLE"]
        );
        let p = plan(Dialect::DuckDb, &source, Some(&old));
        assert_eq!(p.drops, ["DROP SEQUENCE IF EXISTS dst.s"]);
        assert_eq!(p.creates.len(), 1);
        assert!(p.warnings.iter().any(|w| w.contains("restarts")));
    }
}
