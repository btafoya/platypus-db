//! What is synchronised: a flat set of items, each with a key, a value, the time of its last
//! change and the machine that made it. A deleted item stays as a tombstone, so the deletion
//! reaches the other machines instead of the item coming back.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The newest document format this build reads.
pub const DOCUMENT_FORMAT: u32 = 1;

/// Key prefixes, one per kind of item.
pub const SETTING: &str = "setting/";
pub const CONNECTION: &str = "connection/";
pub const PROFILE: &str = "profile/";
pub const PROJECT: &str = "project/";
pub const RAIL_FOLDER: &str = "railfolder/";
pub const SCRIPT: &str = "script/";
/// A saved comparison profile, `compare/<uuid>`. The value is the profile as the app keeps
/// it; this crate only needs it to be an object whose `id` is the key's uuid.
pub const COMPARE: &str = "compare/";

/// One synchronised thing: a setting, a connection, a project, a script…
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Milliseconds since the Unix epoch of the last change.
    pub modified: i64,
    /// The machine that made the last change.
    #[serde(default)]
    pub by: String,
    /// A deletion: the value is gone but the item is remembered.
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub value: Value,
}

impl Item {
    #[must_use]
    pub fn live(value: Value, modified: i64, by: &str) -> Self {
        Self {
            modified,
            by: by.to_owned(),
            deleted: false,
            value,
        }
    }

    #[must_use]
    pub fn tombstone(modified: i64, by: &str) -> Self {
        Self {
            modified,
            by: by.to_owned(),
            deleted: true,
            value: Value::Null,
        }
    }

    /// A hash of what the item says, not of when or by whom: two machines holding the same
    /// content agree, whatever their clocks.
    #[must_use]
    pub fn fingerprint(&self) -> String {
        fingerprint(self.deleted, &self.value)
    }
}

/// See [`Item::fingerprint`]. Object keys are sorted whatever order the values were built in
/// (another crate may switch `serde_json` to insertion order), so equal values hash equal.
#[must_use]
pub fn fingerprint(deleted: bool, value: &Value) -> String {
    let text = if deleted {
        "deleted".to_owned()
    } else {
        let mut canonical = String::from("live:");
        write_canonical(value, &mut canonical);
        canonical
    };
    let hash = digest(&SHA256, text.as_bytes());
    hash.as_ref().iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// `value` as JSON text with the keys of every object in order.
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{}:", Value::String(key.clone()));
                write_canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        other => {
            let _ = write!(out, "{other}");
        }
    }
}

/// What the encrypted file holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    pub format: u32,
    /// The machine that wrote the file.
    pub machine: String,
    /// When, in milliseconds since the epoch.
    pub written: i64,
    pub items: BTreeMap<String, Item>,
}

/// One version of an item: what it said, when and by whom.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub fingerprint: String,
    pub modified: i64,
    #[serde(default)]
    pub by: String,
}

impl Version {
    /// Whether `item` is exactly this version, stamp included: the same content saved again
    /// later is another version.
    #[must_use]
    pub fn is(&self, item: &Item) -> bool {
        self.modified == item.modified
            && self.by == item.by
            && self.fingerprint == item.fingerprint()
    }
}

/// What a machine remembers of the last sync of one item: its content and when it changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseEntry {
    pub fingerprint: String,
    pub modified: i64,
    #[serde(default)]
    pub deleted: bool,
    /// The machine that made that change.
    #[serde(default)]
    pub by: String,
    /// The version the item had in the file before this one. A file that shows it again was
    /// overwritten by a machine that had not seen the change (two writes at once through a
    /// cloud drive): it is stale, not a new change, and must not revert this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Version>,
}

impl BaseEntry {
    #[must_use]
    pub fn of(item: &Item) -> Self {
        Self {
            fingerprint: item.fingerprint(),
            modified: item.modified,
            deleted: item.deleted,
            by: item.by.clone(),
            previous: None,
        }
    }

    /// This entry as a [`Version`].
    #[must_use]
    pub fn version(&self) -> Version {
        Version {
            fingerprint: self.fingerprint.clone(),
            modified: self.modified,
            by: self.by.clone(),
        }
    }

    /// The entry for `item` after a sync that knew `old`: `old`'s version becomes the
    /// previous one when the item changed, and stays as it was otherwise.
    #[must_use]
    pub fn after(old: Option<&Self>, item: &Item) -> Self {
        let mut entry = Self::of(item);
        entry.previous = match old {
            Some(old) if old.version().is(item) => old.previous.clone(),
            Some(old) => Some(old.version()),
            None => None,
        };
        entry
    }
}

/// Kept on each machine, never synchronised: the state at the last sync, the basis on which
/// a change on both sides is told from a change on one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncState {
    #[serde(default)]
    pub base: BTreeMap<String, BaseEntry>,
    /// When the last sync finished, in milliseconds since the epoch.
    #[serde(default)]
    pub last_sync: Option<i64>,
}

impl SyncState {
    /// The state saved at `path`; a missing or unreadable file reads as a machine that never
    /// synchronised.
    #[must_use]
    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Writes the state atomically.
    pub fn save(&self, path: &std::path::Path) -> crate::Result<()> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| crate::SyncError::Invalid(e.to_string()))?;
        crate::file::write_atomic(path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_fingerprint_ignores_time_and_machine_and_key_order() {
        let a = Item::live(json!({"a": 1, "b": [1, 2]}), 5, "x");
        let b = Item::live(json!({"b": [1, 2], "a": 1}), 99, "y");
        assert_eq!(a.fingerprint(), b.fingerprint());
        let nested = Item::live(json!({"x": {"b": 1, "a": 2}}), 1, "x");
        let swapped = Item::live(json!({"x": {"a": 2, "b": 1}}), 1, "x");
        assert_eq!(nested.fingerprint(), swapped.fingerprint());
        assert_ne!(
            a.fingerprint(),
            Item::live(json!({"a": 2}), 5, "x").fingerprint()
        );
        assert_ne!(a.fingerprint(), Item::tombstone(5, "x").fingerprint());
        assert_eq!(
            Item::tombstone(1, "x").fingerprint(),
            Item::tombstone(2, "y").fingerprint()
        );
    }
}
