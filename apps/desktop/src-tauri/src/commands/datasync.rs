//! Data synchronization: the data of a schema compared with another one's, the statements
//! that make the target like the source, and running them in one transaction (see
//! `platypus_transfer::sync`).

use platypus_transfer::compare::CompareOptions;
use platypus_transfer::sync::{self, Ends, SchemaStatements, TableSyncSummary, apply_statements};
use serde::Serialize;
use tauri::State;

use super::schema::shared_dialect;
use super::{AppState, one_off};
use crate::error::{CommandError, CommandResult};

const SAME_KIND: &str = "Data can be synchronized only between databases of the same kind.";

/// What differs in each table of `source_schema` on the source session against the table of
/// the same name in `target_schema` on the target session, in foreign key order.
#[tauri::command]
pub async fn compare_schema_data(
    state: State<'_, AppState>,
    source_session: u64,
    source_schema: String,
    target_session: u64,
    target_schema: String,
    options: CompareOptions,
) -> CommandResult<Vec<TableSyncSummary>> {
    let dialect = shared_dialect(&state, source_session, target_session, SAME_KIND)?;
    let source = state.live(source_session).await?;
    let target = state.live(target_session).await?;
    let ends = Ends {
        source: source.as_ref(),
        target: target.as_ref(),
        dialect,
        source_schema: &source_schema,
        target_schema: &target_schema,
    };
    Ok(sync::compare_schema_data(&ends, &options).await?)
}

/// The statements that make the `tables` of the target schema like the source's, in the
/// order the foreign keys need.
#[tauri::command]
pub async fn schema_data_statements(
    state: State<'_, AppState>,
    source_session: u64,
    source_schema: String,
    target_session: u64,
    target_schema: String,
    tables: Vec<String>,
    options: CompareOptions,
) -> CommandResult<SchemaStatements> {
    let dialect = shared_dialect(&state, source_session, target_session, SAME_KIND)?;
    let source = state.live(source_session).await?;
    let target = state.live(target_session).await?;
    let ends = Ends {
        source: source.as_ref(),
        target: target.as_ref(),
        dialect,
        source_schema: &source_schema,
        target_schema: &target_schema,
    };
    Ok(sync::schema_data_statements(&ends, &tables, &options).await?)
}

#[derive(Debug, Serialize)]
pub struct ApplyResult {
    /// The statements that ran.
    done: usize,
    /// Something that went wrong after the commit; the changes were kept.
    warning: Option<String>,
}

/// Runs `statements` on the target session in one transaction, rolled back on the first error
/// (which names the statement). A read-only connection refuses them, and a production one
/// unless `confirmed`: the dialog says so once it showed the statements, and the refusal names
/// the `UPDATE` and `DELETE` without `WHERE` among them.
///
/// `confirmed` is a guard against a caller that forgets to show the statements first, not an
/// authentication: the webview is trusted, so it can set the flag itself.
#[tauri::command]
pub async fn apply_data_sync(
    state: State<'_, AppState>,
    target_session: u64,
    statements: Vec<String>,
    confirmed: bool,
) -> CommandResult<ApplyResult> {
    state.writable(target_session)?;
    state.confirmed_on_production(target_session, &statements, confirmed)?;
    let conn = state.live(target_session).await?;
    one_off(&conn, async {
        apply_statements(conn.as_ref(), &statements)
            .await
            .map(|a| ApplyResult {
                done: a.done,
                warning: a.warning,
            })
            .map_err(|e| {
                let first_line = e.statement.lines().next().unwrap_or_default();
                let error = CommandError::from(&e.error);
                if e.number == 0 {
                    return error.context(format!("{first_line} failed"));
                }
                error
                    .context(format!(
                        "Statement {} of {} failed ({first_line})",
                        e.number,
                        statements.len()
                    ))
                    .note("Nothing was changed: the transaction was rolled back.")
            })
    })
    .await
}
