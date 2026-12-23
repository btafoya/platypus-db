//! Tauri shell for PlatypusDB: exposes the core crates to the web UI as commands.

mod agent;
mod applog;
mod commands;
mod compare_profiles;
mod copy;
mod display;
mod error;
mod export;
mod filetype;
mod formats;
mod jobs;
mod profiles;
mod querylog;
mod saved_results;
mod scheduler;
mod window_state;
mod windows;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use platypus_store::{
    CatalogStore, ConnectionStore, HistoryStore, KeyringSecrets, SchemaHistoryStore, SettingsStore,
    VaultSecrets,
};
use tauri::Manager;

use crate::commands::AppState;

/// The argument that makes the app an MCP server for agents instead of opening its window.
pub const MCP_FLAG: &str = "--mcp";

/// History entries kept across restarts.
const HISTORY_LIMIT: usize = 50_000;

/// Builds before 0.1.0 used the identifier `dev.platypusdb.app`, which macOS bundles reject.
/// Their folders (connections, history, the web view's storage) move over once, before the
/// web view creates the new ones. Those builds only ever ran on Windows.
fn migrate_legacy_dirs() {
    if !cfg!(windows) {
        return;
    }
    for base in ["APPDATA", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(std::env::var_os)
    {
        let base = std::path::PathBuf::from(base);
        let (legacy, current) = (
            base.join("dev.platypusdb.app"),
            base.join("dev.platypusdb.desktop"),
        );
        if legacy.is_dir() && !current.exists() {
            let _ = std::fs::rename(&legacy, &current);
        }
    }
}

/// Where connections and settings (`config: true`) or history live. `PLATYPUS_DATA_DIR`
/// puts everything in that one folder instead of the OS locations; the end-to-end tests
/// use it to run against a throwaway profile. A portable copy keeps everything in its
/// `data` folder.
fn dir(app: &tauri::App, config: bool) -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("PLATYPUS_DATA_DIR") {
        return Ok(PathBuf::from(dir));
    }
    if let Some(dir) = platypus_mcp::profile::portable_dir() {
        return Ok(dir);
    }
    let path = app.path();
    if config {
        path.app_config_dir()
    } else {
        path.app_data_dir()
    }
    .map_err(|e| e.to_string())
}

/// The saved passwords file of the master password, next to the connections.
fn vault_path(app: &tauri::App) -> Result<PathBuf, String> {
    Ok(dir(app, true)?.join("secrets.vault"))
}

/// The connections, with their passwords in the keychain, or in the vault at `vault_path`
/// (locked until the master password is entered) when there is one.
fn open_store(
    app: &tauri::App,
    vault_path: Option<&Path>,
) -> (Result<ConnectionStore, String>, Option<Arc<VaultSecrets>>) {
    let vault = vault_path
        .filter(|p| p.exists())
        .map(|p| Arc::new(VaultSecrets::locked(p)));
    let secrets: Arc<dyn platypus_store::SecretStore> = match &vault {
        Some(v) => v.clone(),
        None => Arc::new(KeyringSecrets::default()),
    };
    let store = dir(app, true).and_then(|dir| {
        ConnectionStore::open(dir.join("connections.toml"), secrets).map_err(|e| e.to_string())
    });
    (store, vault)
}

fn open_settings(app: &tauri::App) -> Result<SettingsStore, String> {
    let dir = dir(app, true)?;
    SettingsStore::open(dir.join("settings.toml")).map_err(|e| e.to_string())
}

fn open_catalog(app: &tauri::App) -> Result<CatalogStore, String> {
    let dir = dir(app, false)?;
    CatalogStore::open(&dir.join("catalog.db")).map_err(|e| e.to_string())
}

fn open_schema_history(app: &tauri::App) -> Result<SchemaHistoryStore, String> {
    let dir = dir(app, false)?;
    SchemaHistoryStore::open(&dir.join("schema-history.db")).map_err(|e| e.to_string())
}

fn open_history(app: &tauri::App) -> Result<HistoryStore, String> {
    let dir = dir(app, false)?;
    let history = HistoryStore::open(&dir.join("history.db")).map_err(|e| e.to_string())?;
    history.prune(HISTORY_LIMIT).map_err(|e| e.to_string())?;
    Ok(history)
}

/// Creates the window declared in `tauri.conf.json` (with `create: false`), with the system's
/// title bar only when `system_title_bar` (the setting) or on macOS: otherwise the app draws
/// its own in the top bar.
/// `PLATYPUS_DEVTOOLS_PORT` opens the web view's developer tools protocol on that port for the
/// end-to-end tests: WebView2 does not always honour `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS`
/// when the app passes browser arguments of its own.
fn open_main_window(app: &tauri::App, system_title_bar: bool) -> tauri::Result<()> {
    let Some(mut config) = windows::window_config(app.handle(), "main") else {
        return Ok(());
    };
    config.decorations = system_title_bar || cfg!(target_os = "macos");
    // Shown once it is where it was left (`window_state`).
    config.visible = false;
    windows::build(app.handle(), &config)?;
    let state_file = dir(app, false).ok().map(|d| window_state::path(&d));
    if let Some(window) = app.get_webview_window("main") {
        match &state_file {
            Some(file) => {
                window_state::restore_and_track(&window, file, window_state::load(file));
            }
            None => window.show()?,
        }
    }
    Ok(())
}

/// Opens the stores and the window.
fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let vault_path = vault_path(app);
    let settings = open_settings(app);
    // `titleBarSetting` in theme.ts: the key and its "system" value.
    let system_title_bar = settings
        .as_ref()
        .ok()
        .and_then(|s| s.get::<String>("appearance.title_bar"))
        .is_some_and(|v| v == "system");
    let state = AppState::new(
        open_store(app, vault_path.as_deref().ok()),
        vault_path,
        open_history(app),
        open_catalog(app),
        open_schema_history(app),
        settings,
        dir(app, false).map(|d| d.join("scripts")),
    );
    state.prune_catalog();
    app.manage(state);
    app.manage(commands::dashboards::Dashboards(
        dir(app, false).map(|d| d.join("dashboards")),
    ));
    app.manage(windows::Detached::default());
    app.manage(commands::share::PendingShares::default());
    app.manage(commands::debugger::Debugs::default());
    // Downloaded drivers live with the data; removals that Windows refused are finished.
    if let Ok(data) = dir(app, false) {
        applog::init(&data);
        platypus_drivers::set_data_dir(&data);
        platypus_drivers::purge_removed(&data);
        // Plugins live in the same folder (`platypus_plugins::Plugins::shared`).
        platypus_plugins::set_log_sink(applog::write);
    }
    // After the log and the drivers' folder: a task due at the start may run at once.
    app.manage(scheduler::Scheduler::open(
        dir(app, false).ok().map(|d| d.join("schedules.json")),
    ));
    app.manage(profiles::Profiles::open(
        dir(app, false)
            .ok()
            .map(|d| d.join("transfer-profiles.json")),
    ));
    app.manage(compare_profiles::CompareProfiles::open(
        dir(app, false)
            .ok()
            .map(|d| d.join("compare-profiles.json")),
    ));
    app.manage(saved_results::SavedResults::open(
        dir(app, false).ok().map(|d| d.join("saved-results")),
    ));
    commands::schedules::start(app.handle().clone());
    agent::start(app.handle(), dir(app, false).ok());
    open_main_window(app, system_title_bar)?;
    // After the window: the page asks for what is queued when it starts.
    commands::share::offer_launch(app.handle());
    watch_open_urls(app.handle());
    Ok(())
}

/// A link or a file the OS opens in the running app (macOS delivers both as URLs, never as
/// arguments).
fn watch_open_urls(app: &tauri::AppHandle) {
    use tauri_plugin_deep_link::DeepLinkExt;
    let handle = app.clone();
    app.deep_link().on_open_url(move |event| {
        let items = event.urls().into_iter().map(|url| {
            let text = if url.scheme() == "file" {
                url.to_file_path()
                    .map_or_else(|()| url.to_string(), |p| p.to_string_lossy().into_owned())
            } else {
                url.to_string()
            };
            std::ffi::OsString::from(text)
        });
        commands::share::offer(&handle, commands::share::shared_args(items, None));
        commands::share::show_main(&handle);
    });
}

/// A second launch with a file or link hands it to the running app instead of opening
/// another one.
fn single_instance() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri_plugin_single_instance::init(|app, argv, cwd| {
        let shared = commands::share::shared_args(
            argv.into_iter().skip(1).map(std::ffi::OsString::from),
            Some(Path::new(&cwd)),
        );
        commands::share::offer(app, shared);
        commands::share::show_main(app);
    })
}

/// Builds and runs the Tauri application.
///
/// # Panics
///
/// Panics if the Tauri runtime fails to start (e.g. missing WebView2 on Windows).
pub fn run() {
    applog::install_panic_hook();
    migrate_legacy_dirs();
    let mut builder = tauri::Builder::default();
    // Not with `PLATYPUS_DATA_DIR`: a run on its own profile (the end-to-end tests, a portable
    // copy beside the installed app) is meant to be an app of its own. First among the
    // plugins, as its documentation asks: a second launch must stop early.
    if std::env::var_os("PLATYPUS_DATA_DIR").is_none() {
        builder = builder.plugin(single_instance());
    }
    builder
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(setup)
        .invoke_handler(handlers())
        // The documents of plugins' tabs and panels, with a policy of their own.
        .register_asynchronous_uri_scheme_protocol(
            platypus_plugins::FRAME_SCHEME,
            |_, request, responder| commands::plugins::frame_protocol(&request, responder),
        )
        .build(context())
        .expect("error while running PlatypusDB")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                agent::stop(app);
            }
        });
}

/// The app's context, with the update endpoint of `PLATYPUS_UPDATE_URL` when it is set (the
/// end-to-end tests serve a `latest.json` of their own).
fn context() -> tauri::Context {
    let mut context = tauri::generate_context!();
    if let Ok(url) = std::env::var("PLATYPUS_UPDATE_URL") {
        override_update_endpoint(&mut context.config_mut().plugins.0, &url);
    }
    context
}

/// Points the updater at `url`, only when that is a plain-HTTP address on this machine: the
/// published endpoint stays the only one a release can ever ask. The update signature check is
/// untouched.
fn override_update_endpoint(
    plugins: &mut std::collections::HashMap<String, serde_json::Value>,
    url: &str,
) {
    if !is_local_http(url) {
        eprintln!("PLATYPUS_UPDATE_URL ignored: not a plain-HTTP address on this machine");
        return;
    }
    let Some(updater) = plugins
        .get_mut("updater")
        .and_then(serde_json::Value::as_object_mut)
    else {
        eprintln!("PLATYPUS_UPDATE_URL ignored: the updater plugin is not configured");
        return;
    };
    updater.insert("endpoints".to_owned(), serde_json::json!([url]));
    updater.insert(
        "dangerousInsecureTransportProtocol".to_owned(),
        serde_json::json!(true),
    );
}

/// `http://` to `127.0.0.1`, `[::1]` or `localhost`, with no credentials.
pub(crate) fn is_local_http(url: &str) -> bool {
    let Ok(url) = url::Url::parse(url) else {
        return false;
    };
    let local_host = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip == std::net::Ipv4Addr::LOCALHOST,
        Some(url::Host::Ipv6(ip)) => ip == std::net::Ipv6Addr::LOCALHOST,
        Some(url::Host::Domain(name)) => name == "localhost",
        None => false,
    };
    url.scheme() == "http" && local_host && url.username().is_empty() && url.password().is_none()
}

/// Every command the web UI can call.
#[expect(clippy::too_many_lines, reason = "one line per command")]
fn handlers() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        commands::app_info,
        commands::agents::agent_setup,
        agent::agent_bridge,
        agent::restart_agent_bridge,
        agent::regenerate_agent_token,
        agent::answer_agent_write,
        agent::agent_writes_waiting,
        agent::agent_answer_context,
        agent::agent_answer_diagram,
        agent::agent_contexts_waiting,
        agent::connected_agents,
        commands::agents::agent_blockers,
        commands::agents::stale_agent_registrations,
        commands::agents::agent_calls,
        commands::agents::agent_sessions,
        commands::agents::agent_report,
        commands::agents::agent_calls_export,
        commands::agents::clear_agent_calls,
        commands::agents::agent_clients,
        commands::agents::install_agent_client,
        commands::agents::take_agent_proposals,
        commands::agents::proposed_viewer,
        commands::diagnostics::diagnostics_info,
        commands::external::open_external_url,
        commands::diagnostics::dismiss_crash,
        commands::diagnostics::log_error,
        commands::diagnostics::save_diagnostics,
        commands::connections::list_connections,
        commands::sample::open_sample_database,
        commands::connections::default_connection,
        commands::connections::parse_connection_url,
        commands::connections::connection_url,
        commands::connections::form_connection_url,
        commands::connections::kerberos_available,
        commands::connections::connection_has_password,
        commands::connections::remember_password,
        commands::connections::duplicate_connection,
        commands::connections::save_connection,
        commands::connections::delete_connection,
        commands::connections::set_virtual_key,
        commands::projects::list_projects,
        commands::projects::save_project,
        commands::projects::delete_project,
        commands::projects::set_project_membership,
        commands::drivers::driver_status,
        commands::drivers::install_driver,
        commands::drivers::cancel_driver_install,
        commands::drivers::list_drivers,
        commands::drivers::remove_driver,
        commands::drivers::driver_versions,
        commands::drivers::install_driver_version,
        commands::drivers::activate_driver_version,
        commands::drivers::remove_driver_version,
        commands::drivers::check_driver_updates,
        commands::drivers::probe_connection,
        commands::vendor::vendor_driver_status,
        commands::vendor::install_vendor_driver,
        commands::vendor::cancel_vendor_install,
        commands::vendor::remove_vendor_driver,
        commands::vendor::odbc_system,
        commands::projects::create_connection_folder,
        commands::projects::rename_connection_folder,
        commands::projects::move_connection_folder,
        commands::projects::delete_connection_folder,
        commands::projects::place_connection,
        commands::projects::arrange_connection,
        commands::projects::arrange_connection_folder,
        commands::projects::group_connections,
        commands::projects::reorder_connection,
        commands::projects::list_project_folders,
        commands::projects::group_projects,
        commands::projects::save_project_folder,
        commands::projects::set_project_folder,
        commands::projects::ungroup_projects,
        commands::projects::reorder_projects,
        commands::projects::project_initials,
        commands::connections::detect_imports,
        commands::connections::read_import,
        commands::connections::save_imported,
        commands::connections::export_connections,
        commands::connections::forget_import,
        commands::connections::test_connection,
        commands::connections::open_session,
        commands::connections::close_session,
        commands::connections::list_network_profiles,
        commands::connections::save_network_profile,
        commands::connections::delete_network_profile,
        commands::health::ping_session,
        commands::vault::vault_status,
        commands::vault::unlock_vault,
        commands::vault::lock_vault,
        commands::vault::enable_vault,
        commands::vault::disable_vault,
        commands::vault::change_vault_password,
        commands::query::run_query,
        commands::query::fetch_rows,
        commands::query::fetch_all,
        commands::query::cancel_query,
        commands::query::close_query,
        commands::plugins::plugins_list,
        commands::plugins::plugin_inspect,
        commands::plugins::plugin_install,
        commands::plugins::plugin_set_enabled,
        commands::plugins::plugin_remove,
        commands::plugins::plugin_run_action,
        commands::plugins::plugin_settings,
        commands::plugins::plugin_frame_url,
        commands::plugins::plugin_frame_request,
        commands::plugins::plugin_grid_column,
        commands::plugins::plugin_grid_render,
        commands::plugins::plugin_grid_action,
        commands::plugins::plugin_set_setting,
        commands::plugins::plugin_theme_font,
        commands::plugin_catalog::plugin_catalog_fetch,
        commands::plugin_catalog::plugin_catalog_url,
        commands::plugin_catalog::plugin_catalog_set_url,
        commands::plugin_catalog::plugin_catalog_keys,
        commands::plugin_catalog::plugin_catalog_trust,
        commands::plugin_catalog::plugin_catalog_untrust,
        commands::plugin_catalog::plugin_catalog_prepare,
        commands::plugin_catalog::plugin_catalog_install,
        commands::plugin_catalog::plugin_catalog_discard,
        commands::analysis::sql::fetch_whole,
        commands::analysis::sql::stop_fetch,
        commands::analysis::sql::open_result_db,
        commands::analysis::sql::reload_result_db,
        commands::analysis::sql::close_result_db,
        commands::sync::sync_status,
        commands::sync::sync_configure,
        commands::sync::sync_disconnect,
        commands::sync::sync_clear_conflicts,
        commands::sync::sync_now,
        commands::shared_projects::share_project,
        commands::shared_projects::open_shared_project,
        commands::shared_projects::refresh_shared_projects,
        commands::agent_policy::agent_policy_changes,
        commands::agent_policy::answer_agent_policy,
        commands::analysis::across::open_across_db,
        commands::analysis::across::reload_across_db,
        commands::saved_results::save_result,
        commands::saved_results::list_saved_results,
        commands::saved_results::rename_saved_result,
        commands::saved_results::delete_saved_result,
        commands::saved_results::open_saved_result,
        commands::meta::completion_catalog,
        commands::meta::query_value,
        commands::meta::estimate_rows,
        commands::meta::list_schemas,
        commands::meta::list_objects,
        commands::meta::table_details,
        commands::meta::generated_columns,
        commands::meta::referencing_keys,
        commands::meta::lookup_values,
        commands::search::search_metadata,
        commands::search::search_table_data,
        commands::data::preview_changes,
        commands::data::save_changes,
        commands::data::row_values,
        commands::data::split_literal,
        commands::data::join_literal,
        commands::grid::copy_rows,
        commands::grid::sql_literals,
        commands::grid::cell_bytes,
        commands::grid::save_cell,
        commands::cell_files::cell_file,
        commands::cell_files::column_files,
        commands::cell_files::save_cell_files,
        commands::grid::file_size,
        commands::grid::read_cell_file,
        commands::grid::search_rows,
        commands::summary::selection_stats,
        commands::summary::column_stats,
        commands::analysis::stats::column_profile,
        commands::analysis::table_profile::table_profile,
        commands::summary::group_counts,
        commands::geometry::geometries,
        commands::share::take_pending_shares,
        commands::analysis::chart::chart_data,
        commands::export::export_query,
        commands::export::export_rows,
        commands::export::cancel_export,
        commands::analysis::diff::keep_previous_run,
        commands::analysis::diff::forget_previous_run,
        commands::analysis::diff::diff_previous,
        commands::export::export_tables,
        commands::transfer::preview_import,
        commands::transfer::import_file,
        commands::transfer::preview_transfer,
        commands::transfer::transfer_table,
        commands::transfer::migrate_tables,
        commands::transfer::run_sql_file,
        commands::transfer::dump_sql,
        windows::open_tab_window,
        windows::take_window_tab,
        windows::open_quick_window,
        windows::set_tray,
        commands::snapshots::take_snapshot,
        commands::snapshots::list_snapshots,
        commands::snapshots::snapshot_restore,
        commands::snapshots::delete_snapshot,
        commands::transfer::fake_rows,
        commands::transactions::transaction_state,
        commands::transactions::set_autocommit,
        commands::transactions::end_transaction,
        commands::sql::analyze_sql,
        commands::sql::format_sql,
        commands::sql::query_source,
        commands::sql::lint_sql,
        commands::sql::sql_order_by,
        commands::sql::sql_count_query,
        commands::sql::sql_add_limit,
        commands::sql::sql_sortable,
        commands::sql::sql_add_condition,
        commands::sql::sql_order_clause,
        commands::sql::sql_filter_columns,
        commands::dashboards::list_dashboards,
        commands::dashboards::read_dashboard,
        commands::dashboards::save_dashboard,
        commands::dashboards::rename_dashboard,
        commands::dashboards::delete_dashboard,
        commands::scripts::list_scripts,
        commands::git::git_status,
        commands::git::git_init,
        commands::git::git_diff,
        commands::git::git_commit,
        commands::git::git_fetch,
        commands::git::git_pull,
        commands::git::git_pull_merge,
        commands::git::git_merge_abort,
        commands::git::git_push,
        commands::scripts::create_script,
        commands::scripts::create_script_folder,
        commands::scripts::rename_script,
        commands::scripts::delete_script,
        commands::scripts::link_script,
        commands::cli::run_cli,
        commands::cli::cancel_cli,
        commands::catalog::catalog_entries,
        commands::catalog::save_catalog_entry,
        commands::catalog::catalog_tags,
        commands::catalog::rename_catalog_key,
        commands::catalog::comment_sql,
        commands::catalog::catalog_display_columns,
        commands::catalog::set_catalog_display_column,
        commands::catalog::catalog_sensitive_columns,
        commands::catalog::set_catalog_sensitive,
        commands::catalog::column_usage,
        commands::catalog::export_docs,
        commands::catalog::cancel_docs,
        commands::history::search_history,
        commands::history::delete_history,
        commands::files::read_text_file,
        commands::files::write_text_file,
        commands::files::write_binary_file,
        commands::files::read_clipboard,
        commands::files::clipboard_to_file,
        commands::files::discard_pasted_file,
        commands::settings::get_settings,
        commands::settings::set_setting,
        commands::explain::explain,
        commands::explain::read_plan,
        commands::admin::server_sessions,
        commands::admin::server_locks,
        commands::admin::end_server_session,
        commands::admin::top_queries,
        commands::admin::object_statistics,
        commands::admin::server_parameters,
        commands::admin::server_metrics,
        commands::admin::maintain_table,
        commands::databases::list_database_details,
        commands::databases::database_options,
        commands::databases::database_preview,
        commands::databases::apply_database,
        commands::security::list_principals,
        commands::security::principal_privileges,
        commands::security::security_options,
        commands::security::security_preview,
        commands::security::apply_security,
        commands::debugger::debug_routine,
        commands::debugger::debug_install,
        commands::debugger::debug_start,
        commands::debugger::debug_step,
        commands::debugger::debug_continue,
        commands::debugger::debug_set_breakpoint,
        commands::debugger::debug_stack,
        commands::debugger::debug_variables,
        commands::debugger::debug_set_variable,
        commands::debugger::debug_source,
        commands::debugger::debug_stop,
        commands::backup::backup_database,
        commands::backup::restore_database,
        commands::schedules::list_schedules,
        commands::schedules::save_schedule,
        commands::schedules::delete_schedule,
        commands::schedules::run_schedule_now,
        commands::schedules::time_zones,
        commands::profiles::list_transfer_profiles,
        commands::profiles::save_transfer_profile,
        commands::profiles::delete_transfer_profile,
        commands::profiles::run_transfer_profile,
        commands::compare_profiles::list_compare_profiles,
        commands::compare_profiles::save_compare_profile,
        commands::compare_profiles::delete_compare_profile,
        commands::querylog::query_log,
        commands::querylog::clear_query_log,
        commands::objects::object_ddl,
        commands::objects::objects_ddl,
        commands::objects::object_properties,
        commands::objects::list_databases,
        commands::objects::execute_statement,
        commands::objects::generate_sql,
        commands::objects::dialect_support,
        commands::schema::table_design,
        commands::schema::table_script,
        commands::schema::object_form_sql,
        commands::schema::apply_table_script,
        commands::schema::schema_tables,
        commands::schema::lint_schema,
        commands::schema::compare_schema_changes,
        commands::schema::schema_script,
        commands::schema::erd_script,
        commands::schema::compare_table_data,
        commands::datasync::compare_schema_data,
        commands::datasync::schema_data_statements,
        commands::datasync::apply_data_sync,
        commands::schema::schema_changelog,
        commands::schema::flyway_file_name,
        commands::schema::migration_status,
        commands::schema_history::take_schema_snapshot,
        commands::schema_history::note_schema_change,
        commands::schema_history::list_schema_snapshots,
        commands::schema_history::delete_schema_snapshot,
        commands::schema_history::diff_schema_snapshots,
    ]
}

#[cfg(test)]
mod update_endpoint_tests {
    use super::override_update_endpoint;
    use serde_json::json;
    use std::collections::HashMap;

    fn plugins() -> HashMap<String, serde_json::Value> {
        HashMap::from([(
            "updater".to_owned(),
            json!({"endpoints": ["https://example.com/latest.json"]}),
        )])
    }

    #[test]
    fn a_local_address_replaces_the_endpoint() {
        let mut p = plugins();
        override_update_endpoint(&mut p, "http://127.0.0.1:9000/latest.json");
        assert_eq!(
            p["updater"]["endpoints"],
            json!(["http://127.0.0.1:9000/latest.json"])
        );
        assert_eq!(
            p["updater"]["dangerousInsecureTransportProtocol"],
            json!(true)
        );
    }

    #[test]
    fn ipv6_and_localhost_are_local() {
        for url in ["http://[::1]:9000/x", "http://localhost:9000/x"] {
            let mut p = plugins();
            override_update_endpoint(&mut p, url);
            assert_eq!(p["updater"]["endpoints"], json!([url]));
        }
    }

    #[test]
    fn a_missing_updater_entry_is_left_alone() {
        let mut p = HashMap::new();
        override_update_endpoint(&mut p, "http://127.0.0.1:9000/x");
        assert!(p.is_empty());
    }

    #[test]
    fn any_other_address_is_ignored() {
        for url in [
            "https://evil.example/latest.json",
            "http://example.com:80/x",
            "http://127.0.0.1:80@evil.com/x",
            "http://127.0.0.1.evil.com/x",
            "",
        ] {
            let mut p = plugins();
            override_update_endpoint(&mut p, url);
            assert_eq!(p, plugins(), "{url}");
        }
    }
}
