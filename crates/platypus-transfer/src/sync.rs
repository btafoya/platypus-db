//! Data synchronization of a whole schema: the tables of two schemas matched by name, what
//! differs in each, the statements that make the target's rows like the source's in the order
//! the foreign keys need, and running them in one transaction.

use futures::StreamExt;
use platypus_core::{Connection, Error, ExecOptions, ExecResult, ObjectKind, Result};
use platypus_sql::Dialect;
use serde::Serialize;

use crate::compare::{CompareOptions, DataDiff, MAX_ROWS, TableRef, compare_data};
use crate::import::rows_text;

/// Which side of the comparison a table is only on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Source,
    Target,
}

/// What comparing one table of the source with its namesake of the target found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TableSyncSummary {
    /// The table's name on the source (on the target, for a table only there).
    pub source: String,
    /// The table's name on the target; `None` when it is only on the source.
    pub target: Option<String>,
    pub same: u64,
    pub added: u64,
    pub removed: u64,
    pub changed: u64,
    /// Why the table is not compared: more than [`MAX_ROWS`] rows on a side, no key to match
    /// rows by, a table on one side only.
    pub skipped: Option<String>,
    /// The side the table is on alone.
    pub only_in: Option<Side>,
}

impl TableSyncSummary {
    fn skipped(name: &str, target: Option<&str>, reason: String, only_in: Option<Side>) -> Self {
        Self {
            source: name.to_owned(),
            target: target.map(str::to_owned),
            same: 0,
            added: 0,
            removed: 0,
            changed: 0,
            skipped: Some(reason),
            only_in,
        }
    }

    fn of(name: &str, diff: &DataDiff) -> Self {
        Self {
            source: name.to_owned(),
            target: Some(name.to_owned()),
            same: diff.same,
            added: diff.added,
            removed: diff.removed,
            changed: diff.changed,
            skipped: None,
            only_in: None,
        }
    }
}

/// The statements for one table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TableStatements {
    pub table: String,
    /// In the order they run for this table: deletes, updates, inserts.
    pub statements: Vec<String>,
    /// How many of `statements`, from the first, are deletes.
    pub deletes: usize,
    pub warnings: Vec<String>,
}

/// The statements of a set of tables, ready to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SchemaStatements {
    /// The tables, referenced ones first.
    pub tables: Vec<TableStatements>,
    /// Every statement in the order that keeps the foreign keys satisfied: the updates and
    /// inserts, referenced tables first, then the deletes, the tables that refer to others
    /// first.
    pub statements: Vec<String>,
    /// For each of `statements`, the index in `tables` of the table it belongs to.
    pub owners: Vec<usize>,
}

/// The two schemas of a synchronization, each with its connection.
#[derive(Debug, Clone, Copy)]
pub struct Ends<'a> {
    pub source: &'a dyn Connection,
    pub target: &'a dyn Connection,
    pub dialect: Dialect,
    pub source_schema: &'a str,
    pub target_schema: &'a str,
}

/// The names of the tables of `schema` (not the partitions of another table), sorted.
async fn tables_of(conn: &dyn Connection, schema: &str) -> Result<Vec<String>> {
    let mut names: Vec<String> = conn
        .objects(schema)
        .await?
        .into_iter()
        .filter(|o| o.kind == ObjectKind::Table && o.parent.is_none())
        .map(|o| o.name)
        .collect();
    names.sort();
    Ok(names)
}

/// How many rows the table has.
async fn count(conn: &dyn Connection, dialect: Dialect, schema: &str, name: &str) -> Result<u64> {
    let sql = format!(
        "SELECT COUNT(*) FROM {}",
        dialect.qualified(Some(schema), name)
    );
    let ExecResult::Rows(mut stream) = conn.execute(&sql, &ExecOptions::default()).await? else {
        return Ok(0);
    };
    let mut rows = Vec::new();
    while let Some(batch) = stream.next().await {
        rows.extend(rows_text(&batch?).map_err(|e| Error::Other(e.to_string()))?);
    }
    Ok(rows
        .first()
        .and_then(|r| r.first())
        .and_then(Option::as_deref)
        .and_then(|n| n.parse().ok())
        .unwrap_or(0))
}

/// The options a whole-schema comparison gives each table: the key and the column names are
/// those of the tables, and a filter would name the columns of one of them.
fn table_options(options: &CompareOptions) -> CompareOptions {
    CompareOptions {
        delete_missing: options.delete_missing,
        ..CompareOptions::default()
    }
}

/// `names`, each after the tables its foreign keys point at (`refs`: the tables each refers
/// to), where a cycle allows it.
#[must_use]
pub fn fk_order(names: Vec<String>, refs: &dyn Fn(&str) -> Vec<String>) -> Vec<String> {
    let mut pending = names;
    let mut done: Vec<String> = Vec::with_capacity(pending.len());
    while !pending.is_empty() {
        let ready = |t: &String| {
            refs(t)
                .iter()
                .all(|r| r == t || done.contains(r) || !pending.contains(r))
        };
        // In a cycle, the first table goes anyway.
        let next = pending.iter().position(ready).unwrap_or(0);
        done.push(pending.remove(next));
    }
    done
}

/// The tables of the target in `names`, referenced ones first, the tables that refer to
/// themselves, and the tables whose definition could not be read (with the reason): those are
/// taken as referring to nothing.
struct FkPlan {
    order: Vec<String>,
    self_referencing: Vec<String>,
    unreadable: Vec<(String, String)>,
}

async fn in_fk_order(ends: &Ends<'_>, names: Vec<String>) -> FkPlan {
    let mut references = std::collections::HashMap::new();
    let mut self_referencing = Vec::new();
    let mut unreadable = Vec::new();
    for name in &names {
        let refs: Vec<String> = match ends.target.table_details(ends.target_schema, name).await {
            Ok(details) => details
                .foreign_keys
                .into_iter()
                .filter(|fk| fk.ref_schema.is_empty() || fk.ref_schema == ends.target_schema)
                .map(|fk| fk.ref_table)
                .collect(),
            Err(e) => {
                unreadable.push((name.clone(), e.to_string()));
                Vec::new()
            }
        };
        if refs.contains(name) {
            self_referencing.push(name.clone());
        }
        references.insert(name.clone(), refs);
    }
    let order = fk_order(names, &|t| references.get(t).cloned().unwrap_or_default());
    FkPlan {
        order,
        self_referencing,
        unreadable,
    }
}

/// Compares every table of the source schema with the one of the target of the same name,
/// those in both in foreign key order. A table that cannot be compared is listed with the
/// reason; one that fails to compare does not stop the others.
///
/// Only `options.delete_missing` applies: the other options name the columns of one table.
///
/// # Errors
///
/// When the tables of a schema cannot be listed.
pub async fn compare_schema_data(
    ends: &Ends<'_>,
    options: &CompareOptions,
) -> Result<Vec<TableSyncSummary>> {
    let (source_tables, target_tables) = futures::try_join!(
        tables_of(ends.source, ends.source_schema),
        tables_of(ends.target, ends.target_schema)
    )?;
    let both: Vec<String> = source_tables
        .iter()
        .filter(|t| target_tables.contains(t))
        .cloned()
        .collect();
    let options = table_options(options);
    let mut out = Vec::new();
    let plan = in_fk_order(ends, both).await;
    for name in &plan.order {
        if let Some((_, why)) = plan.unreadable.iter().find(|(n, _)| n == name) {
            out.push(TableSyncSummary::skipped(
                name,
                Some(name),
                format!("The table's definition cannot be read: {why}"),
                None,
            ));
            continue;
        }
        out.push(match one_table(ends, name, &options).await {
            Ok(summary) => summary,
            Err(e) => TableSyncSummary::skipped(name, Some(name), e.to_string(), None),
        });
    }
    for name in source_tables.iter().filter(|t| !target_tables.contains(t)) {
        out.push(TableSyncSummary::skipped(
            name,
            None,
            "The table is only in the source: the data sync does not create tables.".to_owned(),
            Some(Side::Source),
        ));
    }
    for name in target_tables.iter().filter(|t| !source_tables.contains(t)) {
        out.push(TableSyncSummary::skipped(
            name,
            Some(name),
            "The table is only in the target: it is left as it is.".to_owned(),
            Some(Side::Target),
        ));
    }
    Ok(out)
}

async fn one_table(
    ends: &Ends<'_>,
    name: &str,
    options: &CompareOptions,
) -> Result<TableSyncSummary> {
    let (in_source, in_target) = futures::try_join!(
        count(ends.source, ends.dialect, ends.source_schema, name),
        count(ends.target, ends.dialect, ends.target_schema, name)
    )?;
    if in_source.max(in_target) > MAX_ROWS as u64 {
        return Ok(TableSyncSummary::skipped(
            name,
            Some(name),
            format!(
                "The table has more than {MAX_ROWS} rows on a side: compare it alone, with a filter."
            ),
            None,
        ));
    }
    let diff = diff_of(ends, name, options).await?;
    Ok(TableSyncSummary::of(name, &diff))
}

async fn diff_of(ends: &Ends<'_>, name: &str, options: &CompareOptions) -> Result<DataDiff> {
    let table = |schema: &str| TableRef {
        schema: schema.to_owned(),
        name: name.to_owned(),
    };
    compare_data(
        ends.source,
        ends.target,
        ends.dialect,
        (&table(ends.source_schema), &table(ends.target_schema)),
        options,
    )
    .await
}

/// The statements that make each of `tables` on the target like the source, in the order they
/// can run.
///
/// # Errors
///
/// When a table cannot be compared (its message names the table).
pub async fn schema_data_statements(
    ends: &Ends<'_>,
    tables: &[String],
    options: &CompareOptions,
) -> Result<SchemaStatements> {
    let options = table_options(options);
    let mut out = Vec::new();
    let plan = in_fk_order(ends, tables.to_vec()).await;
    for name in plan.order {
        let mut diff = diff_of(ends, &name, &options)
            .await
            .map_err(|e| Error::Other(format!("{name}: {e}")))?;
        if plan.self_referencing.contains(&name) && !diff.statements.is_empty() {
            diff.warnings.push(
                "The table refers to itself: its rows are written in key order, so a row that \
                 refers to one written after it can fail; fix the order by hand if it does."
                    .to_owned(),
            );
        }
        let deletes = diff
            .statements
            .iter()
            .take_while(|s| s.starts_with("DELETE"))
            .count();
        out.push(TableStatements {
            table: name,
            statements: diff.statements,
            deletes,
            warnings: diff.warnings,
        });
    }
    let (owners, statements) = ordered(&out).into_iter().unzip();
    Ok(SchemaStatements {
        statements,
        owners,
        tables: out,
    })
}

/// The statements of `tables` (referenced ones first), each with the index of its table, in
/// the order the foreign keys need: the updates and inserts from the first table to the last,
/// then the deletes from the last table to the first, so a row is deleted only after the rows
/// that referred to it were repointed or deleted.
#[must_use]
pub fn ordered(tables: &[TableStatements]) -> Vec<(usize, String)> {
    let indexed = |t: usize, s: &String| (t, s.clone());
    let rest = tables
        .iter()
        .enumerate()
        .flat_map(|(i, t)| t.statements[t.deletes..].iter().map(move |s| indexed(i, s)));
    let deletes = tables
        .iter()
        .enumerate()
        .rev()
        .flat_map(|(i, t)| t.statements[..t.deletes].iter().map(move |s| indexed(i, s)));
    rest.chain(deletes).collect()
}

/// Why [`apply_statements`] stopped.
#[derive(Debug)]
pub struct SyncError {
    /// The number of the statement that failed, from 1.
    pub number: usize,
    pub statement: String,
    pub error: Error,
}

/// What [`apply_statements`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    /// The statements that ran and were committed.
    pub done: usize,
    /// Something that went wrong after the commit, which does not undo it.
    pub warning: Option<String>,
}

/// The outcome of a run once the transaction is over: a failure to restore autocommit after a
/// successful commit is a warning, since the changes are kept.
fn finished(
    result: std::result::Result<(), Box<SyncError>>,
    restored: Result<()>,
    done: usize,
) -> std::result::Result<Applied, Box<SyncError>> {
    result?;
    Ok(Applied {
        done,
        warning: restored.err().map(|e| {
            format!("The changes were committed, but the connection could not return to autocommit mode: {e}")
        }),
    })
}

/// Runs `statements` in one transaction and commits it; on the first error nothing is kept.
/// The connection must be in autocommit mode with no transaction open, and is left so (if it
/// cannot be, and the commit went through, the result carries a warning).
///
/// # Errors
///
/// With the statement that failed, or number 0 when the transaction could not be started or
/// committed.
pub async fn apply_statements(
    conn: &dyn Connection,
    statements: &[String],
) -> std::result::Result<Applied, Box<SyncError>> {
    let fail = |number: usize, statement: &str, error: Error| {
        Box::new(SyncError {
            number,
            statement: statement.to_owned(),
            error,
        })
    };
    if statements.is_empty() {
        return Ok(Applied {
            done: 0,
            warning: None,
        });
    }
    conn.set_autocommit(false)
        .await
        .map_err(|e| fail(0, "BEGIN", e))?;
    let result = run_all(conn, statements).await;
    let result = match result {
        Ok(()) => conn.commit().await.map_err(|e| fail(0, "COMMIT", e)),
        Err(e) => Err(e),
    };
    if result.is_err() {
        let _ = conn.rollback().await;
    }
    let restored = conn.set_autocommit(true).await;
    finished(result, restored, statements.len())
}

async fn run_all(
    conn: &dyn Connection,
    statements: &[String],
) -> std::result::Result<(), Box<SyncError>> {
    for (i, sql) in statements.iter().enumerate() {
        // Dropping a result stream ends the statement.
        if let Err(error) = conn.execute(sql, &ExecOptions::default()).await {
            return Err(Box::new(SyncError {
                number: i + 1,
                statement: sql.clone(),
                error,
            }));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn referenced_tables_come_first() {
        let refs = |t: &str| match t {
            "lines" => names(&["orders", "items"]),
            "orders" => names(&["customers", "orders"]),
            _ => Vec::new(),
        };
        let order = fk_order(names(&["lines", "orders", "items", "customers"]), &refs);
        let pos = |n: &str| order.iter().position(|o| o == n).unwrap();
        assert!(pos("customers") < pos("orders"));
        assert!(pos("orders") < pos("lines"));
        assert!(pos("items") < pos("lines"));
    }

    #[test]
    fn a_cycle_does_not_loop() {
        let refs = |t: &str| match t {
            "a" => names(&["b"]),
            "b" => names(&["a"]),
            _ => Vec::new(),
        };
        assert_eq!(fk_order(names(&["a", "b"]), &refs).len(), 2);
    }

    #[test]
    fn failing_to_restore_autocommit_after_a_commit_is_a_warning() {
        let ok = finished(Ok(()), Err(Error::Other("gone".to_owned())), 3).unwrap();
        assert_eq!(ok.done, 3);
        assert!(ok.warning.unwrap().contains("committed"));
        let clean = finished(Ok(()), Ok(()), 3).unwrap();
        assert_eq!(clean.warning, None);
        let failed = Box::new(SyncError {
            number: 2,
            statement: "X".to_owned(),
            error: Error::Other("bad".to_owned()),
        });
        let err = finished(Err(failed), Err(Error::Other("gone".to_owned())), 3).unwrap_err();
        assert_eq!(err.number, 2);
    }

    fn table(name: &str, statements: &[&str], deletes: usize) -> TableStatements {
        TableStatements {
            table: name.to_owned(),
            statements: names(statements),
            deletes,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn the_rest_runs_parents_first_then_the_deletes_children_first() {
        let tables = [
            table("parent", &["DEL p", "UPD p", "INS p"], 1),
            table("child", &["DEL c", "INS c"], 1),
        ];
        let (owners, statements): (Vec<usize>, Vec<String>) = ordered(&tables).into_iter().unzip();
        assert_eq!(statements, ["UPD p", "INS p", "INS c", "DEL c", "DEL p"]);
        assert_eq!(owners, [0, 0, 1, 1, 0]);
    }
}
