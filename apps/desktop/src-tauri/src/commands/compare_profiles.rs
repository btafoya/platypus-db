//! The commands of the saved comparison profiles (`crate::compare_profiles`).

use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;

use super::AppState;
use crate::compare_profiles::{CompareProfile, CompareProfiles};
use crate::error::{CommandError, CommandResult};
use crate::scheduler::Scheduler;

/// The event the list of tasks listens to: a task changed.
const SCHEDULES_CHANGED: &str = "schedules-changed";

#[tauri::command]
pub fn list_compare_profiles(profiles: State<'_, CompareProfiles>) -> Vec<CompareProfile> {
    profiles.list()
}

/// Saves a profile, new or changed; returns it as kept. The tasks that run it follow its
/// source connection.
#[tauri::command]
pub fn save_compare_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    profiles: State<'_, CompareProfiles>,
    scheduler: State<'_, Scheduler>,
    profile: CompareProfile,
) -> CommandResult<CompareProfile> {
    let known = |id| {
        state
            .with_store(|s| Ok(s.get(id).is_some()))
            .unwrap_or(false)
    };
    let saved = profiles
        .put(profile, known)
        .map_err(|e| CommandError::new("invalid", e))?;
    scheduler.follow_compare(
        saved.id,
        (saved.source.connection_id, saved.source.database.clone()),
    );
    let _ = app.emit(SCHEDULES_CHANGED, ());
    Ok(saved)
}

/// Deletes a profile, unless a scheduled task runs it.
#[tauri::command]
pub fn delete_compare_profile(
    profiles: State<'_, CompareProfiles>,
    scheduler: State<'_, Scheduler>,
    id: Uuid,
) -> CommandResult<Vec<CompareProfile>> {
    if let Some(task) = scheduler.using_compare(id) {
        return Err(CommandError::new(
            "in_use",
            format!(
                "the scheduled task {task} runs this comparison: delete or change the task first"
            ),
        ));
    }
    profiles
        .delete(id)
        .map_err(|e| CommandError::new("io", e))?;
    Ok(profiles.list())
}
