// A Store kept as a JSON file: `settings.json` in the app's data directory,
// in the same place and shape the Tauri store plugin wrote it, so existing
// settings carry over.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::Store;

/// The app's identifier, which names its data directory.
pub const APP_ID: &str = "dev.dvjn.ears";

const FILE: &str = "settings.json";

/// The app's data directory: `$XDG_DATA_HOME/dev.dvjn.ears` on Linux,
/// `~/Library/Application Support/dev.dvjn.ears` on macOS and
/// `%APPDATA%\dev.dvjn.ears` on Windows.
pub fn default_data_dir() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join(APP_ID))
}

/// Settings as a JSON object of keys, read once and rewritten on every save.
pub struct FileStore {
    dir: Option<PathBuf>,
    values: Mutex<serde_json::Map<String, serde_json::Value>>,
}

impl FileStore {
    /// The store in the app's usual data directory.
    pub fn new() -> FileStore {
        FileStore::in_dir(default_data_dir())
    }

    /// The store in `dir`; `None` keeps settings in memory only.
    pub fn in_dir(dir: Option<PathBuf>) -> FileStore {
        let values = dir.as_deref().and_then(read).unwrap_or_default();
        FileStore {
            dir,
            values: Mutex::new(values),
        }
    }
}

impl Default for FileStore {
    fn default() -> Self {
        FileStore::new()
    }
}

fn read(dir: &Path) -> Option<serde_json::Map<String, serde_json::Value>> {
    let data = std::fs::read(dir.join(FILE)).ok()?;
    serde_json::from_slice(&data).ok()
}

impl Store for FileStore {
    fn get(&self, key: &str) -> Option<serde_json::Value> {
        self.values.lock().unwrap().get(key).cloned()
    }

    fn save_settings(&self, settings: serde_json::Value) {
        let data = {
            let mut values = self.values.lock().unwrap();
            values.clear();
            values.insert("settings".to_string(), settings);
            serde_json::to_vec_pretty(&*values)
        };
        let (Some(dir), Ok(data)) = (&self.dir, data) else {
            return;
        };
        let _ = std::fs::create_dir_all(dir);
        let tmp = dir.join(format!("{FILE}.tmp"));
        if std::fs::write(&tmp, data).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join(FILE));
        }
    }

    fn data_dir(&self) -> Option<PathBuf> {
        self.dir.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ears-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn reads_what_the_tauri_store_wrote() {
        let dir = temp_dir("store-read");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(FILE),
            "{\n  \"settings\": {\n    \"auto_type\": true\n  }\n}",
        )
        .unwrap();
        let store = FileStore::in_dir(Some(dir.clone()));
        assert_eq!(store.get("settings"), Some(json!({ "auto_type": true })));
        assert_eq!(store.get("base_url"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_replaces_every_key() {
        let dir = temp_dir("store-save");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), r#"{"base_url":"http://x/v1"}"#).unwrap();
        let store = FileStore::in_dir(Some(dir.clone()));
        store.save_settings(json!({ "auto_copy": false }));
        assert_eq!(store.get("base_url"), None);
        let written = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert_eq!(
            written,
            "{\n  \"settings\": {\n    \"auto_copy\": false\n  }\n}"
        );
        assert_eq!(
            FileStore::in_dir(Some(dir.clone())).get("settings"),
            Some(json!({ "auto_copy": false }))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_file_is_kept_aside() {
        let dir = temp_dir("store-bad");
        std::fs::create_dir_all(&dir).unwrap();
        let broken = r#"{"settings": {"stt_servers": [{"api_key": "secret"},]}}"#;
        std::fs::write(dir.join(FILE), broken).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let private = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(dir.join(FILE), private).unwrap();
        }
        let store = FileStore::in_dir(Some(dir.clone()));
        assert_eq!(store.get("settings"), None);
        store.save_settings(json!({ "auto_copy": false }));
        let kept = dir.join("settings.json.bad");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), broken);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&kept).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "it holds API keys");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_at_the_same_time_keep_the_file_whole() {
        let dir = temp_dir("store-race");
        let store = FileStore::in_dir(Some(dir.clone()));
        // A short and a long file, or one could end in the other's tail.
        let sizes = [10, 300_000];
        for round in 0..1000 {
            let start = std::sync::Barrier::new(sizes.len());
            std::thread::scope(|s| {
                for size in sizes {
                    let (store, start) = (&store, &start);
                    s.spawn(move || {
                        let settings = json!("x".repeat(size));
                        start.wait();
                        store.save_settings(settings);
                    });
                }
            });
            let data = std::fs::read(dir.join(FILE)).unwrap();
            let parsed = serde_json::from_slice::<serde_json::Value>(&data);
            assert!(parsed.is_ok(), "broken after round {round}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
