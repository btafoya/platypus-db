//! The rows that differ between two tables with the same key, possibly on two databases of
//! the same kind, and the statements that make the target's rows like the source's: rows
//! only in the source inserted, rows that differ updated (the changed columns only), rows
//! only in the target deleted when asked.
//!
//! Rows are matched by the source's primary key (or a unique key of non-null columns), which
//! the target must have too, and compared by their values as text: PostgreSQL writes each
//! value as its own text, the other databases as the data viewer shows it. Both sides are
//! read whole into memory, up to [`MAX_ROWS`] rows each; a filter narrows them.

use std::collections::HashMap;

use futures::StreamExt;
use platypus_core::{
    Connection, ConstraintKind, Error, ExecOptions, ExecResult, Result, TableDetails,
};
use platypus_sql::Dialect;
use platypus_sql::dml::{self, Column, Value, ValueKind};
use platypus_sql::generated::{Generated, generated_columns};
use serde::{Deserialize, Serialize};

use crate::import::rows_text;
use crate::self_ref::{self, SelfRef};

/// Most rows read from each table.
pub const MAX_ROWS: usize = 500_000;

/// Most rows listed in [`DataDiff::samples`]; the counts and the statements cover them all.
pub const MAX_SAMPLES: usize = 200;

/// A table of one side of the comparison.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TableRef {
    pub schema: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct CompareOptions {
    /// A condition both tables are read with, e.g. `created_at >= '2026-01-01'`.
    #[serde(default)]
    pub filter: Option<String>,
    /// The condition the target is read with, when it differs from `filter` (a mapping that
    /// renames columns: the target's columns are named differently); `None` reads the target
    /// with `filter`, and an empty one reads it whole.
    #[serde(default)]
    pub target_filter: Option<String>,
    /// Whether the rows only in the target are deleted.
    #[serde(default)]
    pub delete_missing: bool,
    /// The columns, of the source, the rows are matched by; `None` takes the primary key or a
    /// unique key of non-null columns. A key of the user's choosing need not be unique: the
    /// source rows that repeat one are left out, with a warning.
    #[serde(default)]
    pub key: Option<Vec<String>>,
    /// `(source column, target column)` for the columns the target names differently; the
    /// other columns are matched by name.
    #[serde(default)]
    pub column_map: Option<Vec<(String, String)>>,
    /// Source columns left out of the comparison and of the rows written.
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl CompareOptions {
    /// The condition the source is read with.
    fn source_filter(&self) -> Option<&str> {
        self.filter.as_deref()
    }

    /// The condition the target is read with: its own, else the source's.
    fn target_filter(&self) -> Option<&str> {
        self.target_filter.as_deref().or(self.filter.as_deref())
    }

    /// The target's name for the source column `name`.
    fn target_name<'a>(&'a self, name: &'a str) -> &'a str {
        self.column_map
            .iter()
            .flatten()
            .find(|(s, _)| s == name)
            .map_or(name, |(_, t)| t.as_str())
    }

    fn excludes(&self, name: &str) -> bool {
        self.exclude.iter().any(|e| e == name)
    }
}

type Row = Vec<Option<String>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    /// Only in the source: inserted.
    Added,
    /// Only in the target: deleted if asked.
    Removed,
    /// In both, with other values.
    Changed,
}

/// A column of a changed row, with its value on each side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CellChange {
    pub column: String,
    pub source: Option<String>,
    pub target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RowChange {
    pub change: Change,
    /// The values of the key columns.
    pub key: Row,
    /// The columns that differ for a changed row; empty otherwise.
    pub cells: Vec<CellChange>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DataDiff {
    /// The key the rows are matched by.
    pub key: Vec<String>,
    /// The columns compared, the key first.
    pub columns: Vec<String>,
    pub same: u64,
    pub added: u64,
    pub removed: u64,
    pub changed: u64,
    /// The first [`MAX_SAMPLES`] differences, in key order of the source then of the target.
    pub samples: Vec<RowChange>,
    /// The statements that make the target like the source, to review before running.
    pub statements: Vec<String>,
    /// What the statements leave as it is or cannot do.
    pub warnings: Vec<String>,
}

/// How the rows of both tables are read and written: the columns compared, the key first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The columns of the source, which name them in the differences shown.
    pub columns: Vec<String>,
    /// What the target calls each of `columns`: the names the statements write.
    pub target_columns: Vec<String>,
    /// How many of `columns`, from the first, are the key.
    pub key: usize,
    /// The columns that take a value only with an override (identities), by index.
    pub identity: Vec<usize>,
    /// The foreign keys of the table to itself, by index: rows are written parents first.
    pub self_refs: Vec<SelfRef>,
}

/// Compares `from` on `source` with `to` on `target`, both of `dialect`.
///
/// # Errors
///
/// When a table cannot be read, has no key the other has too, or has more than [`MAX_ROWS`]
/// rows.
pub async fn compare_data(
    source: &dyn Connection,
    target: &dyn Connection,
    dialect: Dialect,
    (from, to): (&TableRef, &TableRef),
    options: &CompareOptions,
) -> Result<DataDiff> {
    let (source_details, target_details) = futures::try_join!(
        source.table_details(&from.schema, &from.name),
        target.table_details(&to.schema, &to.name)
    )?;
    // A catalog the server does not have (an old version) leaves every column writable.
    let (source_generated, target_generated) = futures::join!(
        generated_columns(source, dialect, &from.schema, &from.name),
        generated_columns(target, dialect, &to.schema, &to.name)
    );
    let source_generated = source_generated.unwrap_or_default();
    let target_generated = target_generated.unwrap_or_default();
    let computed = |source_name: &str, target_name: &str| {
        let is = |list: &[platypus_sql::generated::GeneratedColumn], name: &str| {
            list.iter()
                .any(|g| g.name == name && g.generated == Generated::Computed)
        };
        is(&source_generated, source_name) || is(&target_generated, target_name)
    };
    let (layout, mut warnings) = layout(&source_details, &target_details, computed, options)?;
    let identity = layout
        .target_columns
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            target_generated
                .iter()
                .any(|g| &g.name == *c && g.generated == Generated::Identity)
        })
        .map(|(i, _)| i)
        .collect();
    let (self_refs, unordered) = self_references(&target_details, to, &layout.target_columns);
    let layout = Layout {
        identity,
        self_refs,
        ..layout
    };
    let ((mut source_rows, source_kinds), (target_rows, target_kinds)) = futures::try_join!(
        read(
            source,
            dialect,
            from,
            (&layout.columns, layout.key),
            options.source_filter()
        ),
        read(
            target,
            dialect,
            to,
            (&layout.target_columns, layout.key),
            options.target_filter()
        )
    )?;
    if options.key.is_some() {
        let repeated = drop_repeated_keys(&mut source_rows, layout.key);
        if repeated > 0 {
            warnings.push(format!(
                "{repeated} source rows repeat the key of an earlier row: the key does not tell \
                 rows apart, and only the first row of each is compared."
            ));
        }
    }
    if let Some(key) = duplicate_key(&target_rows, layout.key) {
        let shown: Vec<&str> = key.iter().map(|v| v.as_deref().unwrap_or("NULL")).collect();
        return Err(Error::Other(format!(
            "{} has several rows with the key ({}): the key does not tell its rows apart.",
            to.name,
            shown.join(", ")
        )));
    }
    let kinds = source_kinds.or(target_kinds).unwrap_or_default();
    let table = dialect.qualified(Some(&to.schema), &to.name);
    let mut diff = diff(
        dialect,
        &table,
        &layout,
        &kinds,
        (source_rows, target_rows),
        options.delete_missing,
    )
    .map_err(|e| Error::Other(e.to_string()))?;
    warnings.append(&mut diff.warnings);
    if unordered && !diff.statements.is_empty() {
        warnings.push(
            "The table refers to itself through a key the rows cannot be ordered by: its rows \
             are written in key order, so a row that refers to one written after it can fail; \
             fix the order by hand if it does."
                .to_owned(),
        );
    }
    diff.warnings = warnings;
    Ok(diff)
}

/// The foreign keys of `details` to the table itself, as the indexes of their columns in
/// `columns` (the target's names), and whether one cannot be used to order rows (it has
/// several columns, or a column that is not compared).
fn self_references(
    details: &TableDetails,
    table: &TableRef,
    columns: &[String],
) -> (Vec<SelfRef>, bool) {
    let index = |name: &String| columns.iter().position(|c| c == name);
    let mut refs = Vec::new();
    let mut unordered = false;
    for fk in details.foreign_keys.iter().filter(|fk| {
        fk.ref_table == table.name && (fk.ref_schema.is_empty() || fk.ref_schema == table.schema)
    }) {
        match (fk.columns.as_slice(), fk.ref_columns.as_slice()) {
            ([c], [p]) => match (index(c), index(p)) {
                (Some(c), Some(p)) => refs.push((c, p)),
                _ => unordered = true,
            },
            _ => unordered = true,
        }
    }
    (refs, unordered)
}

/// The key and the columns compared: the key `options` chooses or else the source's primary
/// key (or a unique key of non-null columns), which the target must have, and the other
/// columns of both tables that the database does not compute and `options` does not leave
/// out. The warnings name the columns left out.
///
/// # Errors
///
/// When there is no key, the key or the mapping names a column that is missing, or the key
/// is left out.
pub fn layout(
    source: &TableDetails,
    target: &TableDetails,
    computed: impl Fn(&str, &str) -> bool,
    options: &CompareOptions,
) -> Result<(Layout, Vec<String>)> {
    let key = match options.key.as_deref().filter(|k| !k.is_empty()) {
        Some(chosen) => chosen.to_vec(),
        None => key_of(source).ok_or_else(|| {
            Error::Other(
                "The source table has no primary key nor a unique key of non-null columns to \
                 match rows by."
                    .to_owned(),
            )
        })?,
    };
    let in_source = |name: &str| source.columns.iter().any(|c| c.name == name);
    let in_target = |name: &str| {
        let name = options.target_name(name);
        target.columns.iter().any(|c| c.name == name)
    };
    for k in &key {
        if !in_source(k) {
            return Err(Error::Other(format!(
                "The source table has no column {k}, of the key the rows are matched by."
            )));
        }
        if options.excludes(k) {
            return Err(Error::Other(format!(
                "The column {k} is part of the key: it cannot be left out."
            )));
        }
        if !in_target(k) {
            return Err(Error::Other(format!(
                "The target table has no column {}, of the key the rows are matched by.",
                options.target_name(k)
            )));
        }
    }
    let mut warnings = Vec::new();
    let mut columns = key.clone();
    for c in &source.columns {
        if key.contains(&c.name) {
            continue;
        }
        if options.excludes(&c.name) {
            warnings.push(format!(
                "The column {} is left out: inserted rows take the target's default for it.",
                c.name
            ));
        } else if !in_target(&c.name) {
            warnings.push(format!(
                "The column {} is only in the source: it is not compared.",
                c.name
            ));
        } else if computed(&c.name, options.target_name(&c.name)) {
            warnings.push(format!(
                "The column {} is computed by the database: it is not compared.",
                c.name
            ));
        } else {
            columns.push(c.name.clone());
        }
    }
    let target_columns: Vec<String> = columns
        .iter()
        .map(|c| options.target_name(c).to_owned())
        .collect();
    if let Some(twice) = target_columns
        .iter()
        .enumerate()
        .find(|(i, c)| target_columns[..*i].contains(c))
    {
        return Err(Error::Other(format!(
            "Two source columns are matched with the target column {}.",
            twice.1
        )));
    }
    for c in &target.columns {
        let covered = target_columns.contains(&c.name)
            || source
                .columns
                .iter()
                .any(|s| options.target_name(&s.name) == c.name);
        if !covered {
            warnings.push(format!(
                "The column {} is only in the target: it is left as it is.",
                c.name
            ));
        }
    }
    Ok((
        Layout {
            key: key.len(),
            columns,
            target_columns,
            identity: Vec::new(),
            self_refs: Vec::new(),
        },
        warnings,
    ))
}

/// The columns of the primary key, or else of a unique constraint or index whose columns
/// are all non-null.
fn key_of(details: &TableDetails) -> Option<Vec<String>> {
    if let Some(pk) = details
        .constraints
        .iter()
        .find(|c| c.kind == ConstraintKind::PrimaryKey && !c.columns.is_empty())
    {
        return Some(pk.columns.clone());
    }
    let pk: Vec<String> = details
        .columns
        .iter()
        .filter(|c| c.primary_key)
        .map(|c| c.name.clone())
        .collect();
    if !pk.is_empty() {
        return Some(pk);
    }
    let not_null = |names: &[String]| {
        !names.is_empty()
            && names
                .iter()
                .all(|n| details.columns.iter().any(|c| &c.name == n && !c.nullable))
    };
    details
        .constraints
        .iter()
        .filter(|c| c.kind == ConstraintKind::Unique)
        .map(|c| &c.columns)
        .chain(
            details
                .indexes
                .iter()
                .filter(|i| i.unique)
                .map(|i| &i.columns),
        )
        .find(|columns| not_null(columns))
        .cloned()
}

/// ` WHERE <filter>`, or nothing for no filter or a blank one.
fn where_clause(filter: Option<&str>) -> String {
    filter
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(|f| format!(" WHERE {f}"))
        .unwrap_or_default()
}

/// The rows of `table`, its `columns` as given, sorted by the key, and how
/// their values are written (`None` without rows).
async fn read(
    conn: &dyn Connection,
    dialect: Dialect,
    table: &TableRef,
    (columns, key): (&[String], usize),
    filter: Option<&str>,
) -> Result<(Vec<Row>, Option<Vec<ValueKind>>)> {
    let quoted: Vec<_> = columns.iter().map(|c| dialect.quote_ident(c)).collect();
    // PostgreSQL writes every value as its own text, which it reads back as the column's
    // type: arrays, ranges, money and the rest included (as the SQL dump does).
    let select: Vec<String> = if dialect == Dialect::Postgres {
        quoted.iter().map(|q| format!("{q}::text")).collect()
    } else {
        quoted.iter().map(ToString::to_string).collect()
    };
    let filter = where_clause(filter);
    let sql = format!(
        // A PostgreSQL table's rows with those of its partitions and children, as a query
        // reads them: a partitioned table holds none of its own.
        "SELECT {} FROM {}{filter} ORDER BY {}",
        select.join(", "),
        dialect.qualified(Some(&table.schema), &table.name),
        quoted[..key].join(", ")
    );
    let ExecResult::Rows(mut stream) = conn.execute(&sql, &ExecOptions::default()).await? else {
        return Ok((Vec::new(), None));
    };
    let mut rows = Vec::new();
    let mut kinds = None;
    while let Some(batch) = stream.next().await {
        let batch = batch?;
        if kinds.is_none() && batch.num_rows() > 0 {
            kinds = Some(
                batch
                    .schema()
                    .fields()
                    .iter()
                    .map(|f| {
                        if dialect == Dialect::Postgres {
                            ValueKind::Text
                        } else {
                            ValueKind::of(f.data_type())
                        }
                    })
                    .collect(),
            );
        }
        rows.extend(rows_text(&batch).map_err(|e| Error::Other(e.to_string()))?);
        if rows.len() > MAX_ROWS {
            return Err(Error::Other(format!(
                "{} has more than {MAX_ROWS} rows to compare: add a filter.",
                table.name
            )));
        }
    }
    Ok((rows, kinds))
}

/// Removes the rows that repeat the key (their `key` first columns) of an earlier row; how
/// many.
fn drop_repeated_keys(rows: &mut Vec<Row>, key: usize) -> usize {
    let before = rows.len();
    let mut seen = std::collections::HashSet::with_capacity(rows.len());
    rows.retain(|r| seen.insert(r[..key].to_vec()));
    before - rows.len()
}

/// The first key of the `key` first columns that two of `rows` share: the target is matched
/// by the source's key, which it may not have as a key of its own.
fn duplicate_key(rows: &[Row], key: usize) -> Option<Row> {
    let mut seen = std::collections::HashSet::with_capacity(rows.len());
    rows.iter()
        .map(|r| &r[..key])
        .find(|k| !seen.insert(*k))
        .map(<[Option<String>]>::to_vec)
}

/// The differences between the `source` and `target` rows of `layout` and the statements
/// that make `table` (quoted, the target) like the source; `kinds` says how the values are
/// written.
///
/// # Errors
///
/// When a value is not one of its column's kind.
pub fn diff(
    dialect: Dialect,
    table: &str,
    layout: &Layout,
    kinds: &[ValueKind],
    (source, target): (Vec<Row>, Vec<Row>),
    delete_missing: bool,
) -> std::result::Result<DataDiff, dml::InvalidValue> {
    let columns: Vec<Column<'_>> = layout
        .target_columns
        .iter()
        .enumerate()
        .map(|(i, name)| Column {
            name,
            kind: kinds.get(i).copied().unwrap_or(ValueKind::Text),
            default: None,
        })
        .collect();
    let key_of = |row: &Row| row[..layout.key].to_vec();
    let mut targets: HashMap<Row, Row> = target.into_iter().map(|r| (key_of(&r), r)).collect();
    let mut out = DataDiff {
        key: layout.columns[..layout.key].to_vec(),
        columns: layout.columns.clone(),
        ..DataDiff::default()
    };
    let mut added: Vec<Row> = Vec::new();
    let mut updates = Vec::new();
    let mut identity_changed = false;
    for row in source {
        let key = key_of(&row);
        let Some(old) = targets.remove(&key) else {
            out.added += 1;
            sample(&mut out, Change::Added, key, Vec::new());
            added.push(row);
            continue;
        };
        let differ: Vec<usize> = (layout.key..row.len())
            .filter(|&i| row[i] != old[i])
            .collect();
        if differ.is_empty() {
            out.same += 1;
            continue;
        }
        out.changed += 1;
        let cells = differ
            .iter()
            .map(|&i| CellChange {
                column: layout.columns[i].clone(),
                source: row[i].clone(),
                target: old[i].clone(),
            })
            .collect();
        sample(&mut out, Change::Changed, key.clone(), cells);
        // An identity column cannot be changed.
        let set: Vec<usize> = differ
            .into_iter()
            .filter(|i| !layout.identity.contains(i))
            .collect();
        identity_changed |= set.is_empty();
        if !set.is_empty() {
            updates.push((row, set));
        }
    }
    // The rows only in the target, in key order as read.
    let mut removed: Vec<Row> = targets.into_values().collect();
    removed.sort();
    // The order and the cycle check only matter when the rows are deleted.
    let (delete_order, mut cycle) = if delete_missing {
        deletion_order(&removed, &layout.self_refs)
    } else {
        (Vec::new(), false)
    };
    let keys = |rows: &[Row]| -> Vec<Row> { rows.iter().map(key_of).collect() };
    let delete_sql = remove(
        &mut out,
        dialect,
        table,
        &columns,
        (&keys(&removed), &keys(&delete_order)),
        delete_missing,
    )?;
    if !layout.self_refs.is_empty() {
        let (ordered, c) = self_ref::sorted(added, &layout.self_refs);
        added = ordered;
        cycle |= c;
    }
    let repoints = repoints_to_added(&updates, &added, &layout.self_refs);
    let update_sql = update_statements(dialect, table, &columns, layout.key, &updates)?;
    out.warnings.extend(write_warnings(cycle, identity_changed));
    let insert_sql = insert_statements(dialect, table, &columns, layout, &added)?;
    if repoints {
        out.statements.extend(insert_sql);
        out.statements.extend(update_sql);
    } else {
        out.statements.extend(update_sql);
        out.statements.extend(insert_sql);
    }
    // The deletes go last: a surviving child may still point at a deleted row until an update
    // repoints it.
    out.statements.extend(delete_sql);
    Ok(out)
}

fn write_warnings(cycle: bool, identity_changed: bool) -> Vec<String> {
    let mut warnings = Vec::new();
    if cycle {
        warnings.push(
            "Rows of the table refer to each other in a cycle: they are written in key order, \
             so the foreign key can fail unless the constraint is deferred."
                .to_owned(),
        );
    }
    if identity_changed {
        warnings.push(
            "Rows whose only difference is in an identity column are not updated: the \
             database does not change those."
                .to_owned(),
        );
    }
    warnings
}

fn update_statements(
    dialect: Dialect,
    table: &str,
    columns: &[Column<'_>],
    key_len: usize,
    updates: &[(Row, Vec<usize>)],
) -> std::result::Result<Vec<String>, dml::InvalidValue> {
    updates
        .iter()
        .map(|(row, set)| {
            let values: Vec<(usize, Value<'_>)> =
                set.iter().map(|&i| (i, value(row[i].as_ref()))).collect();
            let key: Vec<(usize, Option<&str>)> =
                (0..key_len).map(|i| (i, row[i].as_deref())).collect();
            dml::update(dialect, table, columns, &values, &key)
        })
        .collect()
}

fn insert_statements(
    dialect: Dialect,
    table: &str,
    columns: &[Column<'_>],
    layout: &Layout,
    added: &[Row],
) -> std::result::Result<Vec<String>, dml::InvalidValue> {
    let inserts: Vec<Vec<(usize, Value<'_>)>> = added
        .iter()
        .map(|row| {
            row.iter()
                .enumerate()
                .map(|(i, v)| (i, value(v.as_ref())))
                .collect()
        })
        .collect();
    dml::restore_inserts(dialect, table, columns, &inserts, &layout.identity)
}

/// `removed` in the order they can be deleted (children first), and whether they refer to each
/// other in a cycle.
fn deletion_order(removed: &[Row], refs: &[SelfRef]) -> (Vec<Row>, bool) {
    if refs.is_empty() {
        return (removed.to_vec(), false);
    }
    let (mut ordered, cycle) = self_ref::sorted(removed.to_vec(), refs);
    ordered.reverse();
    (ordered, cycle)
}

/// Whether an update points a row, through one of `refs`, at a row that is inserted.
fn repoints_to_added(updates: &[(Row, Vec<usize>)], added: &[Row], refs: &[SelfRef]) -> bool {
    updates.iter().any(|(row, set)| {
        refs.iter().any(|&(child, parent)| {
            set.contains(&child)
                && row[child]
                    .as_deref()
                    .is_some_and(|v| added.iter().any(|a| a[parent].as_deref() == Some(v)))
        })
    })
}

/// Counts the rows only in the target (their `keys`) and returns the statements that delete them
/// if asked.
fn remove(
    out: &mut DataDiff,
    dialect: Dialect,
    table: &str,
    columns: &[Column<'_>],
    (keys, delete_order): (&[Row], &[Row]),
    delete_missing: bool,
) -> std::result::Result<Vec<String>, dml::InvalidValue> {
    out.removed = keys.len() as u64;
    let mut statements = Vec::new();
    for key in keys {
        sample(out, Change::Removed, key.clone(), Vec::new());
    }
    if delete_missing {
        let keys: Vec<Vec<(usize, Option<&str>)>> = delete_order
            .iter()
            .map(|k| {
                k.iter()
                    .enumerate()
                    .map(|(i, v)| (i, v.as_deref()))
                    .collect()
            })
            .collect();
        for s in dml::deletes(dialect, table, columns, &keys)? {
            statements.push(s.sql);
        }
    } else if !keys.is_empty() {
        out.warnings
            .push(format!("{} rows only in the target are kept.", keys.len()));
    }
    Ok(statements)
}

fn value(v: Option<&String>) -> Value<'_> {
    v.map_or(Value::Null, |s| Value::Text(s))
}

fn sample(out: &mut DataDiff, change: Change, key: Row, cells: Vec<CellChange>) {
    if out.samples.len() < MAX_SAMPLES {
        out.samples.push(RowChange { change, key, cells });
    }
}

#[cfg(test)]
mod tests {
    use platypus_core::{ColumnMeta, ConstraintMeta};

    use super::*;

    fn row(values: &[Option<&str>]) -> Row {
        values.iter().map(|v| v.map(str::to_owned)).collect()
    }

    fn layout(columns: &[&str], key: usize) -> Layout {
        let columns: Vec<String> = columns.iter().map(|c| (*c).to_owned()).collect();
        Layout {
            target_columns: columns.clone(),
            columns,
            key,
            identity: Vec::new(),
            self_refs: Vec::new(),
        }
    }

    fn column(name: &str, nullable: bool, primary_key: bool) -> ColumnMeta {
        ColumnMeta {
            name: name.to_owned(),
            data_type: "integer".to_owned(),
            nullable,
            default: None,
            primary_key,
            comment: None,
            enum_values: Vec::new(),
            fields: Vec::new(),
            hidden: false,
        }
    }

    const KINDS: [ValueKind; 3] = [ValueKind::Integer, ValueKind::Text, ValueKind::Integer];

    #[test]
    fn the_target_has_its_own_filter_when_given() {
        let both = CompareOptions {
            filter: Some("a > 1".to_owned()),
            ..CompareOptions::default()
        };
        assert_eq!(both.source_filter(), Some("a > 1"));
        assert_eq!(both.target_filter(), Some("a > 1"));
        let own = CompareOptions {
            target_filter: Some("b > 1".to_owned()),
            ..both.clone()
        };
        assert_eq!(own.source_filter(), Some("a > 1"));
        assert_eq!(own.target_filter(), Some("b > 1"));
        // An empty one reads the target whole.
        let none = CompareOptions {
            target_filter: Some(String::new()),
            ..both
        };
        assert_eq!(where_clause(none.target_filter()), "");
        assert_eq!(where_clause(Some(" x = 1 ")), " WHERE x = 1");
    }

    #[test]
    fn inserts_updates_and_deletes_to_make_the_target_like_the_source() {
        let source = vec![
            row(&[Some("1"), Some("a"), Some("10")]),
            row(&[Some("2"), Some("b"), Some("20")]),
            row(&[Some("3"), Some("c"), None]),
        ];
        let target = vec![
            row(&[Some("1"), Some("a"), Some("10")]),
            row(&[Some("2"), Some("B"), Some("20")]),
            row(&[Some("4"), Some("d"), Some("40")]),
        ];
        let d = diff(
            Dialect::Sqlite,
            "\"t\"",
            &layout(&["id", "name", "n"], 1),
            &KINDS,
            (source, target),
            true,
        )
        .unwrap();
        assert_eq!((d.same, d.added, d.changed, d.removed), (1, 1, 1, 1));
        assert_eq!(
            d.statements,
            [
                "UPDATE \"t\" SET name = 'b' WHERE id = 2",
                "INSERT INTO \"t\" (id, name, n) VALUES (3, 'c', NULL)",
                "DELETE FROM \"t\" WHERE id = 4",
            ]
        );
        assert_eq!(
            d.samples
                .iter()
                .map(|s| (s.change, s.key[0].as_deref().unwrap()))
                .collect::<Vec<_>>(),
            [
                (Change::Changed, "2"),
                (Change::Added, "3"),
                (Change::Removed, "4")
            ]
        );
        assert_eq!(
            d.samples[0].cells,
            [CellChange {
                column: "name".to_owned(),
                source: Some("b".to_owned()),
                target: Some("B".to_owned()),
            }]
        );
        assert_eq!(d.warnings, Vec::<String>::new());
    }

    fn tree(self_refs: Vec<SelfRef>) -> Layout {
        Layout {
            self_refs,
            ..layout(&["id", "parent"], 1)
        }
    }

    const TREE_KINDS: [ValueKind; 2] = [ValueKind::Integer, ValueKind::Integer];

    #[test]
    fn rows_of_a_table_referring_to_itself_are_inserted_parents_first() {
        let source = vec![
            row(&[Some("5"), Some("9")]),
            row(&[Some("9"), None]),
            row(&[Some("12"), Some("5")]),
        ];
        let d = diff(
            Dialect::Postgres,
            "t",
            &tree(vec![(1, 0)]),
            &TREE_KINDS,
            (source.clone(), Vec::new()),
            false,
        )
        .unwrap();
        assert_eq!(
            d.statements,
            ["INSERT INTO t (id, parent) VALUES (9, NULL), (5, 9), (12, 5)"]
        );
        assert_eq!(d.warnings, Vec::<String>::new());
        // Without the foreign key the rows stay in key order.
        let d = diff(
            Dialect::Postgres,
            "t",
            &tree(Vec::new()),
            &TREE_KINDS,
            (source, Vec::new()),
            false,
        )
        .unwrap();
        assert_eq!(
            d.statements,
            ["INSERT INTO t (id, parent) VALUES (5, 9), (9, NULL), (12, 5)"]
        );
    }

    #[test]
    fn rows_of_a_subtree_are_deleted_children_first() {
        let target = vec![
            row(&[Some("1"), None]),
            row(&[Some("2"), Some("1")]),
            row(&[Some("3"), Some("2")]),
            row(&[Some("4"), None]),
        ];
        let d = diff(
            Dialect::Sqlite,
            "t",
            &tree(vec![(1, 0)]),
            &TREE_KINDS,
            (vec![row(&[Some("4"), None])], target),
            true,
        )
        .unwrap();
        assert_eq!(d.removed, 3);
        assert_eq!(d.statements, ["DELETE FROM t WHERE id IN (3, 2, 1)"]);
    }

    #[test]
    fn deletes_run_after_the_update_that_repoints_a_surviving_child() {
        // Target: 3 is a root and 7 is its child. Source drops 3 and makes 7 a root.
        let d = diff(
            Dialect::Postgres,
            "t",
            &tree(vec![(1, 0)]),
            &TREE_KINDS,
            (
                vec![row(&[Some("7"), None])],
                vec![row(&[Some("3"), None]), row(&[Some("7"), Some("3")])],
            ),
            true,
        )
        .unwrap();
        assert_eq!(
            d.statements,
            [
                "UPDATE t SET parent = NULL WHERE id = 7",
                "DELETE FROM t WHERE id = 3"
            ]
        );
        assert_eq!(d.warnings, Vec::<String>::new());
    }

    #[test]
    fn no_cycle_warning_for_target_rows_that_are_kept() {
        // The rows only in the target refer to each other, but they are not deleted.
        let d = diff(
            Dialect::Postgres,
            "t",
            &tree(vec![(1, 0)]),
            &TREE_KINDS,
            (
                Vec::new(),
                vec![row(&[Some("1"), Some("2")]), row(&[Some("2"), Some("1")])],
            ),
            false,
        )
        .unwrap();
        assert!(
            d.warnings.iter().all(|w| !w.contains("cycle")),
            "{:?}",
            d.warnings
        );
        // Asked to delete, the cycle is reported.
        let d = diff(
            Dialect::Postgres,
            "t",
            &tree(vec![(1, 0)]),
            &TREE_KINDS,
            (
                Vec::new(),
                vec![row(&[Some("1"), Some("2")]), row(&[Some("2"), Some("1")])],
            ),
            true,
        )
        .unwrap();
        assert!(
            d.warnings.iter().any(|w| w.contains("cycle")),
            "{:?}",
            d.warnings
        );
    }

    #[test]
    fn an_update_pointing_at_an_inserted_row_runs_after_the_insert() {
        let d = diff(
            Dialect::Sqlite,
            "t",
            &tree(vec![(1, 0)]),
            &TREE_KINDS,
            (
                vec![row(&[Some("1"), Some("8")]), row(&[Some("8"), None])],
                vec![row(&[Some("1"), None])],
            ),
            false,
        )
        .unwrap();
        assert_eq!(
            d.statements,
            [
                "INSERT INTO t (id, parent) VALUES (8, NULL)",
                "UPDATE t SET parent = 8 WHERE id = 1"
            ]
        );
    }

    #[test]
    fn rows_referring_to_each_other_in_a_cycle_are_warned_about() {
        let d = diff(
            Dialect::Sqlite,
            "t",
            &tree(vec![(1, 0)]),
            &TREE_KINDS,
            (
                vec![row(&[Some("1"), Some("2")]), row(&[Some("2"), Some("1")])],
                Vec::new(),
            ),
            false,
        )
        .unwrap();
        assert_eq!(d.statements.len(), 1);
        assert!(d.warnings[0].contains("cycle"), "{:?}", d.warnings);
    }

    #[test]
    fn rows_only_in_the_target_are_kept_unless_asked() {
        let d = diff(
            Dialect::Postgres,
            "t",
            &layout(&["id", "name", "n"], 1),
            &KINDS,
            (Vec::new(), vec![row(&[Some("4"), Some("d"), None])]),
            false,
        )
        .unwrap();
        assert_eq!(d.removed, 1);
        assert_eq!(d.statements, Vec::<String>::new());
        assert_eq!(d.warnings, ["1 rows only in the target are kept."]);
    }

    #[test]
    fn composite_keys_and_null_values_match() {
        let rows = || {
            vec![
                row(&[Some("1"), Some("x"), None]),
                row(&[Some("1"), Some("y"), Some("5")]),
            ]
        };
        let d = diff(
            Dialect::MySql,
            "t",
            &layout(&["a", "b", "n"], 2),
            &[ValueKind::Integer, ValueKind::Text, ValueKind::Integer],
            (rows(), rows()),
            true,
        )
        .unwrap();
        assert_eq!((d.same, d.added, d.changed, d.removed), (2, 0, 0, 0));
        assert_eq!(d.statements, Vec::<String>::new());
    }

    #[test]
    fn identity_columns_are_inserted_with_an_override_and_never_updated() {
        let mut l = layout(&["id", "code", "seq"], 1);
        l.identity = vec![2];
        let d = diff(
            Dialect::SqlServer,
            "[t]",
            &l,
            &KINDS,
            (
                vec![
                    row(&[Some("1"), Some("a"), Some("7")]),
                    row(&[Some("2"), Some("b"), Some("8")]),
                ],
                vec![row(&[Some("1"), Some("a"), Some("9")])],
            ),
            false,
        )
        .unwrap();
        assert_eq!(d.changed, 1);
        assert_eq!(
            d.statements,
            [
                "SET IDENTITY_INSERT [t] ON",
                "INSERT INTO [t] (id, code, seq) VALUES (2, N'b', 8)",
                "SET IDENTITY_INSERT [t] OFF",
            ]
        );
        assert_eq!(d.warnings.len(), 1, "{:?}", d.warnings);
    }

    #[test]
    fn samples_stop_at_the_limit_but_counts_and_statements_do_not() {
        let source: Vec<Row> = (0..MAX_SAMPLES + 5)
            .map(|i| row(&[Some(&i.to_string()), Some("a"), None]))
            .collect();
        let d = diff(
            Dialect::Sqlite,
            "t",
            &layout(&["id", "name", "n"], 1),
            &KINDS,
            (source, Vec::new()),
            true,
        )
        .unwrap();
        assert_eq!(d.added, (MAX_SAMPLES + 5) as u64);
        assert_eq!(d.samples.len(), MAX_SAMPLES);
        assert_eq!(d.statements.len(), 1, "one batched INSERT");
    }

    #[test]
    fn a_key_shared_by_two_target_rows_is_found() {
        let rows = vec![
            row(&[Some("A"), Some("1")]),
            row(&[Some("B"), Some("1")]),
            row(&[Some("A"), Some("2")]),
        ];
        assert_eq!(duplicate_key(&rows, 1), Some(row(&[Some("A")])));
        assert_eq!(duplicate_key(&rows, 2), None);
    }

    #[test]
    fn a_value_not_of_its_kind_is_an_error() {
        let err = diff(
            Dialect::Sqlite,
            "t",
            &layout(&["id", "name", "n"], 1),
            &KINDS,
            (vec![row(&[Some("x"), Some("a"), None])], Vec::new()),
            true,
        )
        .unwrap_err();
        assert_eq!(err.column, "id");
    }

    #[test]
    fn the_key_is_the_primary_key_or_a_unique_key_of_non_null_columns() {
        let pk = TableDetails {
            columns: vec![column("id", false, true), column("code", false, false)],
            ..TableDetails::default()
        };
        assert_eq!(key_of(&pk).unwrap(), ["id"]);
        let unique = |nullable| TableDetails {
            columns: vec![column("code", nullable, false), column("n", true, false)],
            constraints: vec![ConstraintMeta {
                name: "u".to_owned(),
                kind: ConstraintKind::Unique,
                columns: vec!["code".to_owned()],
                definition: String::new(),
            }],
            ..TableDetails::default()
        };
        assert_eq!(key_of(&unique(false)).unwrap(), ["code"]);
        assert_eq!(key_of(&unique(true)), None);
    }

    #[test]
    fn the_layout_leaves_out_and_names_the_columns_not_on_both_sides() {
        let source = TableDetails {
            columns: vec![
                column("id", false, true),
                column("name", true, false),
                column("only_here", true, false),
                column("total", true, false),
            ],
            ..TableDetails::default()
        };
        let target = TableDetails {
            columns: vec![
                column("id", false, true),
                column("total", true, false),
                column("name", true, false),
                column("extra", true, false),
            ],
            ..TableDetails::default()
        };
        let (l, warnings) = super::layout(
            &source,
            &target,
            |c, _| c == "total",
            &CompareOptions::default(),
        )
        .unwrap();
        assert_eq!(l.columns, ["id", "name"]);
        assert_eq!(l.key, 1);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        let keyless = TableDetails {
            columns: vec![column("code", false, false)],
            ..TableDetails::default()
        };
        let plain = CompareOptions::default();
        assert!(super::layout(&keyless, &target, |_, _| false, &plain).is_err());
        // The target lacks the source's key.
        assert!(super::layout(&source, &keyless, |_, _| false, &plain).is_err());
    }

    fn table(columns: &[(&str, bool)]) -> TableDetails {
        TableDetails {
            columns: columns.iter().map(|(n, pk)| column(n, !pk, *pk)).collect(),
            ..TableDetails::default()
        }
    }

    fn map(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
            .collect()
    }

    #[test]
    fn a_chosen_key_and_a_mapping_name_the_target_columns() {
        let source = table(&[
            ("id", true),
            ("code", false),
            ("name", false),
            ("note", false),
        ]);
        let target = table(&[
            ("id", true),
            ("code", false),
            ("title", false),
            ("extra", false),
        ]);
        let options = CompareOptions {
            key: Some(vec!["code".to_owned()]),
            column_map: Some(map(&[("name", "title")])),
            exclude: vec!["note".to_owned()],
            ..CompareOptions::default()
        };
        let (l, warnings) = super::layout(&source, &target, |_, _| false, &options).unwrap();
        assert_eq!(l.columns, ["code", "id", "name"]);
        assert_eq!(l.target_columns, ["code", "id", "title"]);
        assert_eq!(l.key, 1);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("note"), "{warnings:?}");
        assert!(warnings[1].contains("extra"), "{warnings:?}");
    }

    #[test]
    fn a_mapped_key_is_looked_up_by_its_target_name() {
        let source = table(&[("id", true), ("name", false)]);
        let target = table(&[("ident", true), ("name", false)]);
        let options = CompareOptions {
            column_map: Some(map(&[("id", "ident")])),
            ..CompareOptions::default()
        };
        let (l, _) = super::layout(&source, &target, |_, _| false, &options).unwrap();
        assert_eq!(
            (l.columns, l.target_columns),
            (
                vec!["id".to_owned(), "name".to_owned()],
                vec!["ident".to_owned(), "name".to_owned()]
            )
        );
        // Without the mapping the target lacks the key.
        assert!(super::layout(&source, &target, |_, _| false, &CompareOptions::default()).is_err());
    }

    #[test]
    fn a_bad_key_or_mapping_is_an_error() {
        let source = table(&[("id", true), ("a", false), ("b", false)]);
        let target = table(&[("id", true), ("a", false), ("b", false)]);
        let with =
            |options: CompareOptions| super::layout(&source, &target, |_, _| false, &options);
        let key = |k: &str| Some(vec![k.to_owned()]);
        let missing = with(CompareOptions {
            key: key("nope"),
            ..CompareOptions::default()
        });
        assert!(missing.unwrap_err().to_string().contains("nope"));
        let left_out = with(CompareOptions {
            exclude: vec!["id".to_owned()],
            ..CompareOptions::default()
        });
        assert!(
            left_out
                .unwrap_err()
                .to_string()
                .contains("cannot be left out")
        );
        let twice = with(CompareOptions {
            column_map: Some(map(&[("a", "b")])),
            ..CompareOptions::default()
        });
        assert!(
            twice
                .unwrap_err()
                .to_string()
                .contains("Two source columns")
        );
        // A key the target does not have.
        let lacking = super::layout(
            &source,
            &table(&[("id", true)]),
            |_, _| false,
            &CompareOptions {
                key: key("a"),
                ..CompareOptions::default()
            },
        );
        assert!(lacking.unwrap_err().to_string().contains("target"));
    }

    #[test]
    fn statements_use_the_target_names() {
        let mut l = layout(&["code", "name"], 1);
        l.target_columns = vec!["cod".to_owned(), "title".to_owned()];
        let d = diff(
            Dialect::Sqlite,
            "\"t\"",
            &l,
            &[ValueKind::Text, ValueKind::Text],
            (
                vec![row(&[Some("a"), Some("x")]), row(&[Some("b"), Some("y")])],
                vec![row(&[Some("a"), Some("old")]), row(&[Some("c"), Some("z")])],
            ),
            true,
        )
        .unwrap();
        assert_eq!(
            d.statements,
            [
                "UPDATE \"t\" SET title = 'x' WHERE cod = 'a'",
                "INSERT INTO \"t\" (cod, title) VALUES ('b', 'y')",
                "DELETE FROM \"t\" WHERE cod = 'c'",
            ]
        );
        // The differences are shown with the source's names.
        assert_eq!(d.key, ["code"]);
        assert_eq!(d.samples[0].cells[0].column, "name");
    }

    #[test]
    fn rows_repeating_a_key_are_dropped_and_counted() {
        let mut rows = vec![
            row(&[Some("A"), Some("1")]),
            row(&[Some("B"), Some("1")]),
            row(&[Some("A"), Some("2")]),
        ];
        assert_eq!(drop_repeated_keys(&mut rows, 1), 1);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], row(&[Some("A"), Some("1")]));
    }
}
