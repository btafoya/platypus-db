//! Data synchronization: the data of a schema compared with another one's, the statements
//! that make the target like the source, and running them in one transaction (see
//! `platypus_transfer::sync`).

use platypus_sql::Dialect;
use platypus_transfer::compare::CompareOptions;
use platypus_transfer::sync::{self, Ends, SchemaStatements, TableSyncSummary, apply_statements};
use serde::Serialize;
use tauri::State;

use super::{AppState, one_off};
use crate::error::{CommandError, CommandResult};

/// The dialect two sessions share: schemas are synchronized only between the same kind.
fn shared_dialect(
    state: &AppState,
    source_session: u64,
    target_session: u64,
) -> CommandResult<Dialect> {
    let source = Dialect::from(state.session(source_session)?.config.driver);
    let target = Dialect::from(state.session(target_session)?.config.driver);
    if source == target {
        Ok(target)
    } else {
        Err(CommandError::new(
            "different_databases",
            "Data can be synchronized only between databases of the same kind.",
        ))
    }
}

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
    let dialect = shared_dialect(&state, source_session, target_session)?;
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
    let dialect = shared_dialect(&state, source_session, target_session)?;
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
}

/// Runs `statements` on the target session in one transaction, rolled back on the first error
/// (which names the statement). A read-only connection refuses them; the confirmations for a
/// production connection are asked by the dialog, as for [`super::schema::apply_table_script`].
#[tauri::command]
pub async fn apply_data_sync(
    state: State<'_, AppState>,
    target_session: u64,
    statements: Vec<String>,
) -> CommandResult<ApplyResult> {
    state.writable(target_session)?;
    let conn = state.live(target_session).await?;
    one_off(&conn, async {
        apply_statements(conn.as_ref(), &statements)
            .await
            .map(|done| ApplyResult { done })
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
