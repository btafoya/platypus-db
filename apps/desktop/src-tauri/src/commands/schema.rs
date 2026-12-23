//! The table editor: a table's design, the script that creates or alters it, and running
//! that script (see `platypus-schema`).

use platypus_core::DriverKind;
use platypus_schema::{ChangelogFormat, Finding, ObjectForm, SchemaTable, Script, TableDesign};
use platypus_sql::Dialect;
use platypus_transfer::compare::{CompareOptions, DataDiff, TableRef, compare_data};
use serde::Serialize;
use tauri::State;

use super::{AppState, one_off};
use crate::error::{CommandError, CommandResult};

/// The design of `schema.table` as it is in the database.
#[tauri::command]
pub async fn table_design(
    state: State<'_, AppState>,
    session_id: u64,
    schema: String,
    table: String,
) -> CommandResult<TableDesign> {
    let dialect = Dialect::from(state.session(session_id)?.config.driver);
    let conn = state.live(session_id).await?;
    Ok(platypus_schema::load(conn.as_ref(), dialect, &schema, &table).await?)
}

#[derive(Debug, Serialize)]
pub struct DesignScript {
    script: Script,
    /// The script as text, for the preview and the editor.
    sql: String,
}

impl DesignScript {
    /// `script` with its text in `dialect`.
    fn new(dialect: Dialect, script: Script) -> Self {
        Self {
            sql: script.text(dialect),
            script,
        }
    }
}

/// The dialect shared by two sessions, or `different_databases` with `message` when they are
/// databases of different kinds: schemas and tables are compared only between the same kind.
fn shared_dialect(
    state: &AppState,
    source_session: u64,
    target_session: u64,
    message: &str,
) -> CommandResult<Dialect> {
    let source = Dialect::from(state.session(source_session)?.config.driver);
    let target = Dialect::from(state.session(target_session)?.config.driver);
    if source == target {
        Ok(target)
    } else {
        Err(CommandError::new("different_databases", message))
    }
}

/// The script that turns `original` into `design` in `schema`, or creates `design` when
/// there is no `original`.
#[tauri::command]
pub fn table_script(
    driver: DriverKind,
    schema: String,
    original: Option<TableDesign>,
    design: TableDesign,
) -> CommandResult<DesignScript> {
    let dialect = Dialect::from(driver);
    let script = platypus_schema::script(dialect, &schema, original.as_ref(), &design)
        .map_err(|e| CommandError::new("invalid_design", e))?;
    Ok(DesignScript::new(dialect, script))
}

/// A script from [`compare_schemas`] as the text of a Flyway migration or a Liquibase changelog.
#[tauri::command]
#[must_use]
pub fn schema_changelog(
    driver: DriverKind,
    script: Script,
    format: ChangelogFormat,
    description: String,
    author: String,
    id: String,
) -> String {
    platypus_schema::changelog(
        format,
        Dialect::from(driver),
        &script,
        &description,
        &author,
        &id,
    )
}

/// The file name Flyway expects for a migration with this `version` and `description`.
#[tauri::command]
#[must_use]
pub fn flyway_file_name(version: &str, description: &str) -> String {
    platypus_schema::flyway_file_name(version, description)
}

/// The statements that create the view, sequence, function or trigger `form` describes, to
/// be reviewed and run one by one; the error is what the database cannot do, for the dialog.
#[tauri::command]
pub fn object_form_sql(
    driver: DriverKind,
    schema: String,
    form: ObjectForm,
) -> CommandResult<Vec<String>> {
    platypus_schema::create_object(Dialect::from(driver), &schema, &form)
        .map_err(|e| CommandError::new("invalid_form", e))
}

/// Runs a script from [`table_script`] on the session and commits it (see [`one_off`]).
#[tauri::command]
pub async fn apply_table_script(
    state: State<'_, AppState>,
    session_id: u64,
    script: Script,
) -> CommandResult<()> {
    state.writable(session_id)?;
    let conn = state.live(session_id).await?;
    one_off(&conn, async {
        platypus_schema::apply(conn.as_ref(), &script)
            .await
            .map_err(|e| {
                let first_line = e.statement.lines().next().unwrap_or_default();
                let error = CommandError::from(&e.error).context(first_line);
                if e.applied.is_empty() {
                    return error;
                }
                // What ran before cannot be undone: say what the table now has.
                let applied: Vec<&str> = e.applied.iter().map(String::as_str).collect();
                error.note(&format!(
                    "These statements ran before it and stay applied:
{};",
                    applied.join(
                        ";
"
                    )
                ))
            })
    })
    .await
}

/// The tables of `schema` with their details, those in `tables` or all, for the ER diagram.
#[tauri::command]
pub async fn schema_tables(
    state: State<'_, AppState>,
    session_id: u64,
    schema: String,
    tables: Option<Vec<String>>,
) -> CommandResult<Vec<SchemaTable>> {
    let conn = state.live(session_id).await?;
    Ok(platypus_schema::read_tables(conn.as_ref(), &schema, tables.as_deref()).await?)
}

/// What the linter finds in the tables of `schema`.
#[tauri::command]
pub async fn lint_schema(
    state: State<'_, AppState>,
    session_id: u64,
    schema: String,
) -> CommandResult<Vec<Finding>> {
    let dialect = Dialect::from(state.session(session_id)?.config.driver);
    let conn = state.live(session_id).await?;
    let tables = platypus_schema::read_tables(conn.as_ref(), &schema, None).await?;
    Ok(platypus_schema::lint(dialect, &schema, &tables))
}

/// The script that makes `target_schema` on the target session like `source_schema` on the
/// source session, in the target's dialect.
#[tauri::command]
pub async fn compare_schemas(
    state: State<'_, AppState>,
    source_session: u64,
    source_schema: String,
    target_session: u64,
    target_schema: String,
) -> CommandResult<DesignScript> {
    let dialect = shared_dialect(
        &state,
        source_session,
        target_session,
        "Schemas can be compared only between databases of the same kind.",
    )?;
    let source = state.live(source_session).await?;
    let target = state.live(target_session).await?;
    let wanted = platypus_schema::load_designs(source.as_ref(), dialect, &source_schema).await?;
    let current = platypus_schema::load_designs(target.as_ref(), dialect, &target_schema).await?;
    let script =
        platypus_schema::compare(dialect, &target_schema, &source_schema, &wanted, &current)
            .map_err(|e| CommandError::new("invalid_design", e))?;
    Ok(DesignScript::new(dialect, script))
}

/// What differs between `source_schema` on the source session and `target_schema` on the
/// target session: tables, views, routines, triggers and sequences, with their definitions.
#[tauri::command]
pub async fn compare_schema_changes(
    state: State<'_, AppState>,
    source_session: u64,
    source_schema: String,
    target_session: u64,
    target_schema: String,
) -> CommandResult<platypus_schema::SchemaChanges> {
    let dialect = shared_dialect(
        &state,
        source_session,
        target_session,
        "Schemas can be compared only between databases of the same kind.",
    )?;
    let source = state.live(source_session).await?;
    let target = state.live(target_session).await?;
    Ok(platypus_schema::compare_changes(
        source.as_ref(),
        target.as_ref(),
        dialect,
        &source_schema,
        &target_schema,
    )
    .await?)
}

/// The script that makes only the differences in `selected` (ids from
/// [`compare_schema_changes`]) on the target like the source.
#[tauri::command]
pub async fn schema_script(
    state: State<'_, AppState>,
    source_session: u64,
    source_schema: String,
    target_session: u64,
    target_schema: String,
    selected: Vec<String>,
) -> CommandResult<DesignScript> {
    let dialect = shared_dialect(
        &state,
        source_session,
        target_session,
        "Schemas can be compared only between databases of the same kind.",
    )?;
    let source = state.live(source_session).await?;
    let target = state.live(target_session).await?;
    let script = platypus_schema::schema_script(
        source.as_ref(),
        target.as_ref(),
        dialect,
        &source_schema,
        &target_schema,
        &selected,
    )
    .await?;
    Ok(DesignScript::new(dialect, script))
}

/// The script for the edits made on an ER diagram of `schema`: the wanted design of each
/// table created or changed, and the tables dropped, against the tables as they are now.
#[tauri::command]
pub async fn erd_script(
    state: State<'_, AppState>,
    session_id: u64,
    schema: String,
    designs: Vec<TableDesign>,
    dropped: Vec<String>,
) -> CommandResult<DesignScript> {
    let dialect = Dialect::from(state.session(session_id)?.config.driver);
    let live = state.live(session_id).await?;
    let current = platypus_schema::load_designs(live.as_ref(), dialect, &schema).await?;
    let script = platypus_schema::edited_script(dialect, &schema, &current, &designs, &dropped)
        .map_err(|e| CommandError::new("invalid_design", e))?;
    Ok(DesignScript::new(dialect, script))
}

/// Which migrations of the project in `folder` (Flyway, Liquibase, Prisma, Alembic, Rails) are
/// applied to the database, which are pending, and which differ from what was applied.
#[tauri::command]
pub async fn migration_status(
    state: State<'_, AppState>,
    session_id: u64,
    schema: String,
    folder: String,
) -> CommandResult<Vec<platypus_schema::ToolStatus>> {
    let path = std::path::PathBuf::from(&folder);
    if !path.is_dir() {
        return Err(CommandError::new(
            "folder_not_found",
            format!("The folder {folder} does not exist."),
        ));
    }
    let dialect = Dialect::from(state.session(session_id)?.config.driver);
    let conn = state.live(session_id).await?;
    // A large project folder takes a while to walk: not on the async threads.
    let found = tokio::task::spawn_blocking(move || platypus_schema::detect(&path))
        .await
        .map_err(|e| CommandError::new("migrations", e.to_string()))?;
    Ok(platypus_schema::migration_status(conn.as_ref(), dialect, &schema, found).await?)
}

/// The rows that differ between `source` on the source session and `target` on the target
/// session, and the statements that make the target's rows like the source's.
#[tauri::command]
pub async fn compare_table_data(
    state: State<'_, AppState>,
    source_session: u64,
    source: TableRef,
    target_session: u64,
    target: TableRef,
    options: CompareOptions,
) -> CommandResult<DataDiff> {
    let dialect = shared_dialect(
        &state,
        source_session,
        target_session,
        "Tables can be compared only between databases of the same kind.",
    )?;
    let from = state.live(source_session).await?;
    let to = state.live(target_session).await?;
    Ok(compare_data(
        from.as_ref(),
        to.as_ref(),
        dialect,
        (&source, &target),
        &options,
    )
    .await?)
}
