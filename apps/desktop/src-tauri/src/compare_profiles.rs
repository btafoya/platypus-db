//! Saved comparison profiles: the two sides of a schema comparison, a table comparison or a
//! schema data sync with the choices made on them (what was unticked, the key, the mapping),
//! named so that the comparison runs again with one click, or from a scheduled task. They
//! are kept in `compare-profiles.json` in the data folder, beside the transfer profiles.
//!
//! A profile holds ids of saved connections and names of schemas and tables, never a
//! password: the connections keep theirs. A connection deleted later leaves the profile in
//! the list, which the page shows as unusable.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::scheduler::plan::Schedule;

/// What a profile compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareKind {
    /// The objects of two schemas (`CompareDialog`).
    Schema,
    /// The rows of two tables (`DataCompareDialog`).
    TableData,
    /// The rows of the tables of two schemas (`SchemaDataSyncDialog`).
    SchemaData,
}

/// One side of a comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Side {
    pub connection_id: Uuid,
    #[serde(default)]
    pub database: Option<String>,
    pub schema: String,
    /// The table, for a comparison of two tables.
    #[serde(default)]
    pub table: Option<String>,
}

/// The choices of a data comparison, as `TableChoices` of the dialog keeps them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataChoices {
    #[serde(default)]
    pub filter: String,
    #[serde(default)]
    pub target_filter: String,
    #[serde(default)]
    pub delete_missing: bool,
    #[serde(default)]
    pub key: Vec<String>,
    #[serde(default)]
    pub mapping: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub exclude: Vec<String>,
}

/// A comparison as saved, with its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompareProfile {
    pub id: Uuid,
    pub name: String,
    pub kind: CompareKind,
    pub source: Side,
    pub target: Side,
    /// What a schema comparison does with its script: `editor`, `flyway` or `liquibase`.
    #[serde(default)]
    pub output: Option<String>,
    /// The ids of the differences (`Schema`) or the names of the tables (`SchemaData`) the
    /// user unticked: a run keeps them unticked.
    #[serde(default)]
    pub excluded: Vec<String>,
    /// Whether a schema comparison turns a column that looks renamed into a rename (off by
    /// default: it can keep old data under a new meaning).
    #[serde(default)]
    pub detect_renames: bool,
    /// The choices of a data comparison.
    #[serde(default)]
    pub data: Option<DataChoices>,
}

impl CompareProfile {
    /// What is wrong with the profile, if anything.
    fn problem(&self) -> Option<String> {
        if self.name.trim().is_empty() {
            return Some("the profile needs a name".to_owned());
        }
        if self.source.schema.trim().is_empty() || self.target.schema.trim().is_empty() {
            return Some("choose the schema of both sides".to_owned());
        }
        let table = |s: &Side| s.table.as_deref().is_some_and(|t| !t.trim().is_empty());
        if self.kind == CompareKind::TableData && !(table(&self.source) && table(&self.target)) {
            return Some("choose the table of both sides".to_owned());
        }
        if let Some(output) = &self.output
            && !["editor", "flyway", "liquibase"].contains(&output.as_str())
        {
            return Some(format!("{output:?} is not an output"));
        }
        None
    }

    /// The connections the profile names, the source first.
    #[must_use]
    pub fn connections(&self) -> [Uuid; 2] {
        [self.source.connection_id, self.target.connection_id]
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    profiles: Vec<CompareProfile>,
}

/// The saved profiles.
#[derive(Debug)]
pub struct CompareProfiles {
    /// `None` without a data folder: the profiles then live until the app closes.
    path: Option<PathBuf>,
    saved: Mutex<Saved>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl CompareProfiles {
    /// The profiles saved at `path`; none when it does not exist. A file that cannot be
    /// read is moved aside to `compare-profiles.json.unreadable` rather than written over.
    pub fn open(path: Option<PathBuf>) -> Self {
        let saved = path
            .as_ref()
            .and_then(|p| Some((p, std::fs::read_to_string(p).ok()?)))
            .and_then(|(p, text)| match serde_json::from_str(&text) {
                Ok(saved) => Some(saved),
                Err(e) => {
                    let aside = p.with_extension("json.unreadable");
                    let _ = std::fs::rename(p, &aside);
                    crate::applog::write(
                        "WARN",
                        &format!(
                            "compare-profiles.json cannot be read ({e}): moved to {}",
                            aside.display()
                        ),
                    );
                    None
                }
            })
            .unwrap_or_default();
        Self {
            path,
            saved: Mutex::new(saved),
        }
    }

    fn write(&self, saved: &Saved) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let text = serde_json::to_string_pretty(saved).map_err(|e| e.to_string())?;
        // Written aside, then moved: a crash halfway leaves the old file whole.
        let aside = path.with_extension("json.tmp");
        std::fs::write(&aside, text)
            .and_then(|()| std::fs::rename(&aside, path))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The profiles, in the order they were saved.
    pub fn list(&self) -> Vec<CompareProfile> {
        lock(&self.saved).profiles.clone()
    }

    /// The profile `id`.
    pub fn get(&self, id: Uuid) -> Option<CompareProfile> {
        lock(&self.saved)
            .profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
    }

    /// Saves `profile`, new or changed, and returns it as kept. `known` says whether a
    /// connection is saved.
    pub fn put(
        &self,
        mut profile: CompareProfile,
        known: impl Fn(Uuid) -> bool,
    ) -> Result<CompareProfile, String> {
        profile.name = profile.name.trim().into();
        if let Some(problem) = profile.problem() {
            return Err(problem);
        }
        if profile.connections().into_iter().any(|c| !known(c)) {
            return Err("a connection of the profile is gone".to_owned());
        }
        // The same entry twice means nothing.
        profile.excluded.sort();
        profile.excluded.dedup();
        let mut saved = lock(&self.saved);
        let lower = profile.name.to_lowercase();
        if let Some(other) = saved
            .profiles
            .iter()
            .find(|p| p.id != profile.id && p.name.to_lowercase() == lower)
        {
            return Err(format!(
                "{} is a profile already: choose another name",
                other.name
            ));
        }
        let mut profiles = saved.profiles.clone();
        match profiles.iter_mut().find(|p| p.id == profile.id) {
            Some(old) => *old = profile.clone(),
            None => profiles.push(profile.clone()),
        }
        let updated = Saved { profiles };
        self.write(&updated)?;
        *saved = updated;
        Ok(profile)
    }

    /// Checks that a scheduled task of the comparison `compare_id` can run (a profile of
    /// two schemas), and gives it the profile's source connection and database as its own,
    /// so that what reads a task's connection (its list, its runs) keeps working.
    pub fn follow(&self, schedule: &mut Schedule, compare_id: Uuid) -> Result<(), String> {
        let profile = self
            .get(compare_id)
            .ok_or("the comparison of the task is gone: choose another")?;
        if profile.kind != CompareKind::Schema {
            return Err(format!(
                "{} compares data: only a comparison of schemas can be scheduled",
                profile.name
            ));
        }
        (schedule.connection_id, schedule.database) =
            (profile.source.connection_id, profile.source.database);
        Ok(())
    }

    /// Takes in a profile that came through the sync: replaces the one with its id, or adds
    /// it. A name another profile has (ignoring case) gets a ` (2)`, ` (3)`… suffix. No
    /// connection is checked: a profile whose connection is missing stays listed as unusable.
    pub fn apply_synced(&self, mut profile: CompareProfile) -> Result<CompareProfile, String> {
        profile.name = profile.name.trim().into();
        let mut saved = lock(&self.saved);
        let taken = |name: &str| {
            let lower = name.to_lowercase();
            saved
                .profiles
                .iter()
                .any(|p| p.id != profile.id && p.name.to_lowercase() == lower)
        };
        if taken(&profile.name) {
            let base = profile.name.clone();
            profile.name = (2..10_000)
                .map(|n| format!("{base} ({n})"))
                .find(|name| !taken(name))
                .unwrap_or(base);
        }
        let mut profiles = saved.profiles.clone();
        match profiles.iter_mut().find(|p| p.id == profile.id) {
            Some(old) => *old = profile.clone(),
            None => profiles.push(profile.clone()),
        }
        let updated = Saved { profiles };
        self.write(&updated)?;
        *saved = updated;
        Ok(profile)
    }

    /// Deletes a profile the sync removed elsewhere, unless `in_use` says a scheduled task
    /// runs it here: then it stays. Returns whether it was deleted.
    pub fn remove_synced(&self, id: Uuid, in_use: impl Fn(Uuid) -> bool) -> Result<bool, String> {
        if in_use(id) {
            return Ok(false);
        }
        self.delete(id)?;
        Ok(true)
    }

    /// Deletes the profile `id`.
    pub fn delete(&self, id: Uuid) -> Result<(), String> {
        let mut saved = lock(&self.saved);
        let mut updated = Saved {
            profiles: saved.profiles.clone(),
        };
        updated.profiles.retain(|p| p.id != id);
        self.write(&updated)?;
        *saved = updated;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(schema: &str) -> Side {
        Side {
            connection_id: Uuid::new_v4(),
            database: None,
            schema: schema.to_owned(),
            table: None,
        }
    }

    fn profile(name: &str) -> CompareProfile {
        CompareProfile {
            id: Uuid::new_v4(),
            name: name.to_owned(),
            kind: CompareKind::Schema,
            source: side("public"),
            target: side("staging"),
            output: Some("editor".to_owned()),
            excluded: vec![
                "view:b".to_owned(),
                "table:a".to_owned(),
                "view:b".to_owned(),
            ],
            detect_renames: false,
            data: None,
        }
    }

    #[test]
    fn a_profile_saved_before_rename_detection_loads_with_it_off() {
        let json = format!(
            r#"{{"id":"{}","name":"old","kind":"schema","source":{{"connection_id":"{}","schema":"a"}},"target":{{"connection_id":"{}","schema":"b"}}}}"#,
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4()
        );
        let profile: CompareProfile = serde_json::from_str(&json).unwrap();
        assert!(!profile.detect_renames);
    }

    #[test]
    fn synced_profiles_replace_by_id_and_rename_on_a_name_clash() {
        let list = CompareProfiles::open(None);
        let mine = list.put(profile("Nightly"), |_| true).unwrap();
        let mut incoming = profile("nightly ");
        let kept = list.apply_synced(incoming.clone()).unwrap();
        assert_eq!(kept.name, "nightly (2)");
        incoming.id = Uuid::new_v4();
        assert_eq!(
            list.apply_synced(incoming).unwrap().name,
            "nightly (2)".replace("(2)", "(3)")
        );
        // The same id replaces, keeping its own name.
        let mut edited = kept.clone();
        edited.detect_renames = true;
        assert_eq!(list.apply_synced(edited).unwrap().name, "nightly (2)");
        assert_eq!(list.list().len(), 3);
        assert!(list.get(kept.id).unwrap().detect_renames);
        // A missing connection does not stop it.
        assert!(list.get(mine.id).is_some());
    }

    #[test]
    fn a_synced_removal_keeps_a_profile_a_task_runs() {
        let list = CompareProfiles::open(None);
        let p = list.put(profile("A"), |_| true).unwrap();
        assert!(!list.remove_synced(p.id, |_| true).unwrap());
        assert!(list.get(p.id).is_some());
        assert!(list.remove_synced(p.id, |_| false).unwrap());
        assert!(list.get(p.id).is_none());
        assert!(
            list.remove_synced(p.id, |_| false).unwrap(),
            "already gone is fine"
        );
    }

    fn everything(_: Uuid) -> bool {
        true
    }

    #[test]
    fn a_profile_is_trimmed_checked_and_kept_once() {
        let profiles = CompareProfiles::open(None);
        let kept = profiles.put(profile("  nightly  "), everything).unwrap();
        assert_eq!(kept.name, "nightly");
        assert_eq!(kept.excluded, ["table:a", "view:b"]);
        assert_eq!(profiles.list().len(), 1);
        // Saved again under its id: changed, not added.
        let mut again = kept.clone();
        again.output = Some("flyway".to_owned());
        profiles.put(again, everything).unwrap();
        assert_eq!(profiles.list().len(), 1);
        assert_eq!(
            profiles.get(kept.id).unwrap().output.as_deref(),
            Some("flyway")
        );
    }

    #[test]
    fn a_profile_needs_a_name_schemas_and_known_connections() {
        let profiles = CompareProfiles::open(None);
        assert!(profiles.put(profile("  "), everything).is_err());
        let mut blank = profile("x");
        blank.target.schema = " ".to_owned();
        assert!(profiles.put(blank, everything).is_err());
        assert!(
            profiles
                .put(profile("x"), |_| false)
                .unwrap_err()
                .contains("gone")
        );
        let mut bad = profile("x");
        bad.output = Some("word".to_owned());
        assert!(profiles.put(bad, everything).is_err());
        assert_eq!(profiles.list().len(), 0);
    }

    #[test]
    fn a_task_follows_the_source_of_a_schema_comparison_only() {
        use crate::scheduler::plan::{Repeat, Task};
        let profiles = CompareProfiles::open(None);
        let schema = profiles.put(profile("s"), everything).unwrap();
        let mut data = profile("d");
        data.kind = CompareKind::SchemaData;
        let data = profiles.put(data, everything).unwrap();
        let mut task = Schedule {
            id: Uuid::new_v4(),
            name: "t".to_owned(),
            enabled: true,
            connection_id: Uuid::new_v4(),
            database: Some("x".to_owned()),
            task: Task::Compare {
                compare_id: schema.id,
            },
            repeat: Repeat::Day,
            time: "07:00".to_owned(),
            timezone: String::new(),
            folder: None,
            keep: 7,
            retries: 0,
            retry_minutes: 5,
        };
        profiles.follow(&mut task, schema.id).unwrap();
        assert_eq!(task.connection_id, schema.source.connection_id);
        assert_eq!(task.database, None);
        assert!(
            profiles
                .follow(&mut task, data.id)
                .unwrap_err()
                .contains("data")
        );
        assert!(
            profiles
                .follow(&mut task, Uuid::new_v4())
                .unwrap_err()
                .contains("gone")
        );
    }

    #[test]
    fn two_tables_need_a_table_each() {
        let profiles = CompareProfiles::open(None);
        let mut tables = profile("t");
        tables.kind = CompareKind::TableData;
        assert!(profiles.put(tables.clone(), everything).is_err());
        tables.source.table = Some("a".to_owned());
        tables.target.table = Some("b".to_owned());
        assert!(profiles.put(tables, everything).is_ok());
    }

    #[test]
    fn names_are_unique_whatever_the_case() {
        let profiles = CompareProfiles::open(None);
        profiles.put(profile("Nightly"), everything).unwrap();
        assert!(profiles.put(profile("nightly"), everything).is_err());
    }

    #[test]
    fn profiles_survive_a_restart_and_an_unreadable_file_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("platypus-compare-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("compare-profiles.json");
        let kept = CompareProfiles::open(Some(path.clone()))
            .put(profile("one"), everything)
            .unwrap();
        let reopened = CompareProfiles::open(Some(path.clone()));
        assert_eq!(reopened.get(kept.id), Some(kept.clone()));
        reopened.delete(kept.id).unwrap();
        assert_eq!(CompareProfiles::open(Some(path.clone())).list().len(), 0);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(CompareProfiles::open(Some(path.clone())).list().len(), 0);
        assert!(path.with_extension("json.unreadable").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
