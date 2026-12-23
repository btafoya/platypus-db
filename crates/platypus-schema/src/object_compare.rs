//! The comparison of two schemas beyond their tables: views (materialized too), routines,
//! triggers and sequences. Each side is read with `Connection::objects` and `object_ddl`;
//! definitions are compared once normalized (see [`text::normalize`]) and shown as the
//! database wrote them. [`compare_changes`] lists what differs, table by table and object by
//! object, and [`schema_script`] writes the script for the ones picked, in an order that
//! respects what depends on what.

mod statements;
mod text;

use std::collections::{BTreeSet, HashMap, HashSet};

use platypus_core::{Connection, Error, ObjectKind, ObjectMeta, ObjectRef, Result};
use platypus_sql::Dialect;
use serde::{Deserialize, Serialize};

use crate::ddl::warn_one_by_one;
use crate::{Script, TableDesign, compare, load_designs};
use statements::{
    Plan, Schemas, changed_column_type, create_plan, drop_plan, same_sequence, supported,
};
use text::{base_name, normalize, words};

/// How an object differs between the two sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    /// Only in the source: it is created on the target.
    New,
    Changed,
    /// Only in the target: it is dropped.
    Gone,
}

/// One difference between the schemas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectChange {
    /// `<kind>:<parent>.<name>` or `<kind>:<name>`, the same between calls.
    pub id: String,
    pub kind: ObjectKind,
    pub name: String,
    /// The table of a trigger.
    pub parent: Option<String>,
    pub change: ChangeKind,
    /// The definition on the source side, as the database wrote it.
    pub source: Option<String>,
    /// The same on the target side.
    pub target: Option<String>,
    /// What makes the target like the source for this object alone, to preview.
    pub statements: Vec<String>,
    pub warnings: Vec<String>,
}

/// What [`compare_changes`] found.
#[derive(Debug, Clone, Serialize)]
pub struct SchemaChanges {
    pub changes: Vec<ObjectChange>,
    pub warnings: Vec<String>,
}

/// An object other than a table, with its definition as the driver reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ObjectDef {
    pub kind: ObjectKind,
    pub name: String,
    pub parent: Option<String>,
    pub ddl: String,
    /// The output columns of a view (name and type) as the catalog tells; `None` when it does
    /// not say or the object is not a view.
    pub columns: Option<Vec<ViewColumn>>,
}

/// An output column of a view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ViewColumn {
    pub name: String,
    pub data_type: String,
}

const fn kind_name(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Table => "table",
        ObjectKind::View => "view",
        ObjectKind::MaterializedView => "materialized_view",
        ObjectKind::ForeignTable => "foreign_table",
        ObjectKind::Sequence => "sequence",
        ObjectKind::Function => "function",
        ObjectKind::Procedure => "procedure",
        ObjectKind::Trigger => "trigger",
        ObjectKind::Type => "type",
        ObjectKind::Domain => "domain",
        ObjectKind::Extension => "extension",
        ObjectKind::Event => "event",
        ObjectKind::Dictionary => "dictionary",
        ObjectKind::Synonym => "synonym",
        ObjectKind::Package => "package",
    }
}

fn id_of(kind: ObjectKind, parent: Option<&str>, name: &str) -> String {
    match parent {
        Some(parent) => format!("{}:{parent}.{name}", kind_name(kind)),
        None => format!("{}:{name}", kind_name(kind)),
    }
}

impl ObjectDef {
    fn id(&self) -> String {
        id_of(self.kind, self.parent.as_deref(), &self.name)
    }
}

/// The objects of a side, and the ones whose definition could not be read.
struct Read {
    defs: Vec<ObjectDef>,
    unreadable: HashSet<String>,
    warnings: Vec<String>,
}

/// The sequences a table owns (`serial`, identity columns) are made with the table, not
/// compared: PostgreSQL says so as a property.
async fn without_owned(
    conn: &dyn Connection,
    schema: &str,
    metas: Vec<ObjectMeta>,
) -> Vec<ObjectMeta> {
    let mut kept = Vec::with_capacity(metas.len());
    for m in metas {
        if m.kind == ObjectKind::Sequence {
            let object = ObjectRef {
                schema,
                name: &m.name,
                kind: m.kind,
                parent: None,
            };
            let props = conn.object_properties(&object).await.unwrap_or_default();
            if props.iter().any(|p| p.name == "Owned by") {
                continue;
            }
        }
        kept.push(m);
    }
    kept
}

/// The output columns of a view from the catalog. `None` when the driver cannot tell (the
/// comparison then goes by the definition's text alone).
async fn catalog_view_columns(
    conn: &dyn Connection,
    schema: &str,
    name: &str,
) -> Option<Vec<ViewColumn>> {
    let details = conn.table_details(schema, name).await.ok()?;
    (!details.columns.is_empty()).then(|| {
        details
            .columns
            .into_iter()
            .map(|c| ViewColumn {
                name: c.name,
                data_type: c.data_type,
            })
            .collect()
    })
}

async fn read_defs(conn: &dyn Connection, dialect: Dialect, schema: &str) -> Result<Read> {
    let metas: Vec<ObjectMeta> = conn
        .objects(schema)
        .await?
        .into_iter()
        .filter(|m| supported(dialect, m.kind))
        .collect();
    let metas = if dialect == Dialect::Postgres {
        without_owned(conn, schema, metas).await
    } else {
        metas
    };
    let refs: Vec<ObjectRef<'_>> = metas
        .iter()
        .map(|m| ObjectRef {
            schema,
            name: &m.name,
            kind: m.kind,
            parent: m.parent.as_deref(),
        })
        .collect();
    let ddls = conn.objects_ddl(&refs).await;
    let mut read = Read {
        defs: Vec::new(),
        unreadable: HashSet::new(),
        warnings: Vec::new(),
    };
    for (m, ddl) in metas.iter().zip(ddls) {
        let def = ObjectDef {
            kind: m.kind,
            name: m.name.clone(),
            parent: m.parent.clone(),
            ddl: String::new(),
            columns: None,
        };
        match ddl {
            Ok(ddl) if !ddl.trim().is_empty() => {
                let columns = if m.kind == ObjectKind::View {
                    catalog_view_columns(conn, schema, &m.name).await
                } else {
                    None
                };
                read.defs.push(ObjectDef {
                    ddl: ddl.trim().to_owned(),
                    columns,
                    ..def
                });
            }
            other => {
                let why = other
                    .err()
                    .map_or_else(|| "the definition is empty".to_owned(), |e| e.to_string());
                read.warnings.push(format!(
                    "{} {} in {schema} was left out: {why}.",
                    kind_name(m.kind),
                    m.name
                ));
                read.unreadable.insert(def.id());
            }
        }
    }
    Ok(read)
}

/// An object with what makes the target like the source for it.
struct Planned {
    change: ObjectChange,
    plan: Plan,
}

fn rank(kind: ObjectKind) -> u8 {
    match kind {
        ObjectKind::Table => 0,
        ObjectKind::Sequence => 1,
        ObjectKind::View => 2,
        ObjectKind::MaterializedView => 3,
        ObjectKind::Function => 4,
        ObjectKind::Procedure => 5,
        _ => 6,
    }
}

fn differs(dialect: Dialect, schemas: Schemas<'_>, source: &ObjectDef, target: &ObjectDef) -> bool {
    if source.kind == ObjectKind::Sequence {
        return !same_sequence(dialect, &source.ddl, &target.ddl);
    }
    normalize(dialect, schemas.source, &source.ddl)
        != normalize(dialect, schemas.target, &target.ddl)
        || changed_column_type(schemas, source, target).is_some()
}

fn planned(
    dialect: Dialect,
    schemas: Schemas<'_>,
    change: ChangeKind,
    source: Option<&ObjectDef>,
    target: Option<&ObjectDef>,
) -> Planned {
    let def = source.or(target).expect("a change has a side");
    let made = match (source, change) {
        (Some(s), ChangeKind::New | ChangeKind::Changed) => {
            create_plan(dialect, schemas, s, target)
        }
        _ => Ok(drop_plan(dialect, schemas.target, def)),
    };
    let mut plan = made.unwrap_or_else(|e| Plan {
        warnings: vec![e],
        ..Plan::default()
    });
    let change = ObjectChange {
        id: def.id(),
        kind: def.kind,
        name: def.name.clone(),
        parent: def.parent.clone(),
        change,
        source: source.map(|d| d.ddl.clone()),
        target: target.map(|d| d.ddl.clone()),
        statements: plan.drops.iter().chain(&plan.creates).cloned().collect(),
        warnings: std::mem::take(&mut plan.warnings),
    };
    Planned { change, plan }
}

/// What differs among the objects other than tables, sorted by kind and name.
fn plan_objects(
    dialect: Dialect,
    schemas: Schemas<'_>,
    source: &[ObjectDef],
    target: &[ObjectDef],
) -> Vec<Planned> {
    let there: HashMap<String, &ObjectDef> = target.iter().map(|d| (d.id(), d)).collect();
    let here: HashSet<String> = source.iter().map(ObjectDef::id).collect();
    let mut out = Vec::new();
    for s in source {
        match there.get(&s.id()) {
            None => out.push(planned(dialect, schemas, ChangeKind::New, Some(s), None)),
            Some(t) if differs(dialect, schemas, s, t) => out.push(planned(
                dialect,
                schemas,
                ChangeKind::Changed,
                Some(s),
                Some(t),
            )),
            Some(_) => {}
        }
    }
    for t in target.iter().filter(|t| !here.contains(&t.id())) {
        out.push(planned(dialect, schemas, ChangeKind::Gone, None, Some(t)));
    }
    out.sort_by(|a, b| {
        let key = |p: &Planned| {
            (
                rank(p.change.kind),
                p.change.parent.clone(),
                p.change.name.clone(),
            )
        };
        key(a).cmp(&key(b))
    });
    out
}

fn find<'a>(tables: &'a [TableDesign], name: &str) -> Option<&'a TableDesign> {
    tables.iter().find(|t| t.name == name)
}

/// The tables that differ, each as the script `compare` writes for that table alone.
fn plan_tables(
    dialect: Dialect,
    schemas: Schemas<'_>,
    source: &[TableDesign],
    target: &[TableDesign],
    detect_renames: bool,
) -> Vec<ObjectChange> {
    let names: BTreeSet<&str> = source
        .iter()
        .chain(target)
        .map(|t| t.name.as_str())
        .collect();
    let mut out = Vec::new();
    for name in names {
        let (s, t) = (find(source, name), find(target, name));
        let wanted: Vec<TableDesign> = s.cloned().into_iter().collect();
        let current: Vec<TableDesign> = t.cloned().into_iter().collect();
        let script = compare(
            dialect,
            schemas.target,
            schemas.source,
            &wanted,
            &current,
            detect_renames,
        );
        let (statements, mut warnings) = match script {
            Ok(script) => (script.statements, script.warnings),
            Err(e) => (Vec::new(), vec![e]),
        };
        let change = match (s, t) {
            (Some(_), None) => ChangeKind::New,
            (None, Some(_)) => ChangeKind::Gone,
            _ if statements.is_empty() && warnings.is_empty() => continue,
            _ => ChangeKind::Changed,
        };
        warnings.dedup();
        out.push(ObjectChange {
            id: id_of(ObjectKind::Table, None, name),
            kind: ObjectKind::Table,
            name: name.to_owned(),
            parent: None,
            change,
            source: None,
            target: None,
            statements,
            warnings,
        });
    }
    out
}

/// The definitions of the tables in `changes`, to show beside each other.
async fn table_definitions(
    source: &dyn Connection,
    target: &dyn Connection,
    schemas: Schemas<'_>,
    changes: &mut [ObjectChange],
) {
    for (conn, schema, from_source) in [
        (source, schemas.source, true),
        (target, schemas.target, false),
    ] {
        let wanted: Vec<usize> = (0..changes.len())
            .filter(|&i| {
                changes[i].kind == ObjectKind::Table
                    && match changes[i].change {
                        ChangeKind::New => from_source,
                        ChangeKind::Gone => !from_source,
                        ChangeKind::Changed => true,
                    }
            })
            .collect();
        let refs: Vec<ObjectRef<'_>> = wanted
            .iter()
            .map(|&i| ObjectRef {
                schema,
                name: &changes[i].name,
                kind: ObjectKind::Table,
                parent: None,
            })
            .collect();
        let ddls: Vec<Option<String>> = conn
            .objects_ddl(&refs)
            .await
            .into_iter()
            .map(|d| d.ok().map(|d| d.trim().to_owned()))
            .collect();
        for (i, ddl) in wanted.into_iter().zip(ddls) {
            if from_source {
                changes[i].source = ddl;
            } else {
                changes[i].target = ddl;
            }
        }
    }
}

/// Both sides, as read.
struct Sides {
    tables: (Vec<TableDesign>, Vec<TableDesign>),
    objects: (Vec<ObjectDef>, Vec<ObjectDef>),
    warnings: Vec<String>,
}

async fn read_sides(
    source: &dyn Connection,
    target: &dyn Connection,
    dialect: Dialect,
    schemas: Schemas<'_>,
) -> Result<Sides> {
    let wanted = load_designs(source, dialect, schemas.source).await?;
    let current = load_designs(target, dialect, schemas.target).await?;
    let (a, b) = (
        read_defs(source, dialect, schemas.source).await?,
        read_defs(target, dialect, schemas.target).await?,
    );
    // An object whose definition is missing on one side would show as new or gone.
    let skipped: HashSet<&String> = a.unreadable.union(&b.unreadable).collect();
    let keep = |defs: Vec<ObjectDef>| -> Vec<ObjectDef> {
        defs.into_iter()
            .filter(|d| !skipped.contains(&d.id()))
            .collect()
    };
    let objects = (keep(a.defs.clone()), keep(b.defs.clone()));
    let warnings = a.warnings.into_iter().chain(b.warnings).collect();
    Ok(Sides {
        tables: (wanted, current),
        objects,
        warnings,
    })
}

/// What differs between `source_schema` of `source` and `target_schema` of `target` (two
/// connections of the same dialect): the tables, then views, sequences, routines and
/// triggers, each with its definitions and the statements that make the target like the
/// source for it alone. With `detect_renames`, a column that looks renamed is renamed, which
/// keeps its data; without it, it is a dropped column and a new one.
///
/// # Errors
/// The error of a connection that cannot list or read the schemas.
pub async fn compare_changes(
    source: &dyn Connection,
    target: &dyn Connection,
    dialect: Dialect,
    source_schema: &str,
    target_schema: &str,
    detect_renames: bool,
) -> Result<SchemaChanges> {
    let schemas = Schemas {
        source: source_schema,
        target: target_schema,
    };
    let sides = read_sides(source, target, dialect, schemas).await?;
    let mut changes = plan_tables(
        dialect,
        schemas,
        &sides.tables.0,
        &sides.tables.1,
        detect_renames,
    );
    table_definitions(source, target, schemas, &mut changes).await;
    changes.extend(
        plan_objects(dialect, schemas, &sides.objects.0, &sides.objects.1)
            .into_iter()
            .map(|p| p.change),
    );
    Ok(SchemaChanges {
        changes,
        warnings: sides.warnings,
    })
}

/// An object to create or drop, as the script orders it: by what its text names.
struct Node<'a> {
    base: String,
    words: HashSet<String>,
    rank: u8,
    planned: &'a Planned,
}

impl<'a> Node<'a> {
    fn new(planned: &'a Planned, text: &str) -> Self {
        Self {
            base: base_name(&planned.change.name)
                .trim_matches(['"', '`', '[', ']'])
                .to_lowercase(),
            words: words(text),
            rank: rank(planned.change.kind),
            planned,
        }
    }
}

/// The nodes with what they use before what uses them; a cycle is a warning and its members
/// keep their kind order, which is not a guess about which comes first.
fn dependency_order(mut nodes: Vec<Node<'_>>) -> (Vec<&Planned>, Option<String>) {
    nodes.sort_by(|a, b| (a.rank, &a.base).cmp(&(b.rank, &b.base)));
    let uses = |a: &Node<'_>, b: &Node<'_>| a.base != b.base && a.words.contains(&b.base);
    let mut placed = vec![false; nodes.len()];
    let mut order = Vec::with_capacity(nodes.len());
    while order.len() < nodes.len() {
        let next = (0..nodes.len()).find(|&i| {
            !placed[i]
                && (0..nodes.len()).all(|j| j == i || placed[j] || !uses(&nodes[i], &nodes[j]))
        });
        let Some(i) = next else { break };
        placed[i] = true;
        order.push(nodes[i].planned);
    }
    if order.len() == nodes.len() {
        return (order, None);
    }
    let stuck: Vec<&str> = (0..nodes.len())
        .filter(|&i| !placed[i])
        .map(|i| nodes[i].planned.change.name.as_str())
        .collect();
    let warning = format!(
        "These objects depend on each other: {}. They are created in the order listed here: \
         check the script before it runs.",
        stuck.join(", ")
    );
    order.extend(
        (0..nodes.len())
            .filter(|&i| !placed[i])
            .map(|i| nodes[i].planned),
    );
    (order, Some(warning))
}

fn is_programmable(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::View
            | ObjectKind::MaterializedView
            | ObjectKind::Function
            | ObjectKind::Procedure
    )
}

/// The script from the `tables` script and the `objects` picked: drops of triggers, routines
/// and views (what depends on others first), sequences created and altered, the tables, the
/// sequences gone (once no table takes its values from them), views and routines (what they
/// use first), and last the triggers. A dependency that goes round is a warning.
fn compose(dialect: Dialect, tables: Script, objects: &[&Planned]) -> Script {
    let mut out = Script {
        before: tables.before,
        after: tables.after,
        transactional: tables.transactional,
        warnings: tables.warnings,
        statements: Vec::new(),
    };
    let of = |pick: fn(ObjectKind) -> bool| -> Vec<&Planned> {
        objects
            .iter()
            .copied()
            .filter(|p| pick(p.change.kind))
            .collect()
    };
    let mut cycles = Vec::new();
    // Triggers first, then the rest as the target's texts use each other, last use first.
    for p in of(|k| k == ObjectKind::Trigger)
        .iter()
        .filter(|p| !p.plan.drops.is_empty())
    {
        out.statements.extend(p.plan.drops.clone());
    }
    let nodes: Vec<Node<'_>> = of(is_programmable)
        .into_iter()
        .filter(|p| !p.plan.drops.is_empty())
        .map(|p| Node::new(p, p.change.target.as_deref().unwrap_or_default()))
        .collect();
    let (order, cycle) = dependency_order(nodes);
    cycles.extend(cycle);
    for p in order.into_iter().rev() {
        out.statements.extend(p.plan.drops.clone());
    }
    let sequences = of(|k| k == ObjectKind::Sequence);
    for p in sequences
        .iter()
        .filter(|p| p.change.change != ChangeKind::Gone)
    {
        out.statements.extend(p.plan.drops.clone());
        out.statements.extend(p.plan.creates.clone());
    }
    out.statements.extend(tables.statements);
    for p in sequences
        .iter()
        .filter(|p| p.change.change == ChangeKind::Gone)
    {
        out.statements.extend(p.plan.drops.clone());
    }
    let nodes: Vec<Node<'_>> = of(is_programmable)
        .into_iter()
        .filter(|p| p.change.change != ChangeKind::Gone)
        .map(|p| Node::new(p, p.change.source.as_deref().unwrap_or_default()))
        .collect();
    let (order, cycle) = dependency_order(nodes);
    cycles.extend(cycle);
    for p in order {
        out.statements.extend(p.plan.creates.clone());
    }
    for p in of(|k| k == ObjectKind::Trigger)
        .iter()
        .filter(|p| p.change.change != ChangeKind::Gone)
    {
        out.statements.extend(p.plan.creates.clone());
    }
    for p in objects {
        for w in &p.change.warnings {
            if !out.warnings.contains(w) {
                out.warnings.push(w.clone());
            }
        }
    }
    out.warnings.extend(cycles);
    warn_one_by_one(dialect, &mut out);
    out
}

/// The script that makes the objects of `selected` (ids of [`compare_changes`]) on the
/// target like the source, and nothing else: a table not picked is left out of both sides
/// before they are compared.
///
/// # Errors
/// The error of a connection that cannot read the schemas, or of a table design that cannot
/// be scripted.
pub async fn schema_script(
    source: &dyn Connection,
    target: &dyn Connection,
    dialect: Dialect,
    source_schema: &str,
    target_schema: &str,
    selected: &[String],
    detect_renames: bool,
) -> Result<Script> {
    let schemas = Schemas {
        source: source_schema,
        target: target_schema,
    };
    let sides = read_sides(source, target, dialect, schemas).await?;
    let picked = |name: &str| selected.contains(&id_of(ObjectKind::Table, None, name));
    let wanted: Vec<TableDesign> = sides
        .tables
        .0
        .into_iter()
        .filter(|t| picked(&t.name))
        .collect();
    let current: Vec<TableDesign> = sides
        .tables
        .1
        .into_iter()
        .filter(|t| picked(&t.name))
        .collect();
    let tables = compare(
        dialect,
        target_schema,
        source_schema,
        &wanted,
        &current,
        detect_renames,
    )
    .map_err(Error::Other)?;
    let planned = plan_objects(dialect, schemas, &sides.objects.0, &sides.objects.1);
    let chosen: Vec<&Planned> = planned
        .iter()
        .filter(|p| selected.contains(&p.change.id))
        .collect();
    Ok(compose(dialect, tables, &chosen))
}

#[cfg(test)]
mod tests;
