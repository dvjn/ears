// A Store kept as a JSON file: `settings.json` in the app's data directory,
// in the same place and shape the Tauri store plugin wrote it, so existing
// settings carry over.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::de::DeserializeOwned;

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
        let values = dir
            .as_deref()
            .and_then(|dir| read_json(dir, FILE))
            .unwrap_or_default();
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

/// Read a JSON file in the data directory; `None` when there is none. One that
/// can't be read is renamed to `<file>.bad`, so the next save doesn't replace
/// the only copy.
pub(crate) fn read_json<T: DeserializeOwned>(dir: &Path, file: &str) -> Option<T> {
    let path = dir.join(file);
    let read = match std::fs::read(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return None,
        Err(e) => Err(e.to_string()),
        Ok(data) => serde_json::from_slice(&data).map_err(|e| e.to_string()),
    };
    read.inspect_err(|e| {
        eprintln!("{file} can't be read, keeping it as {file}.bad: {e}");
        let _ = std::fs::rename(&path, dir.join(format!("{file}.bad")));
    })
    .ok()
}

/// Replace a file in the data directory in one step, so a crash or a full disk
/// leaves the old one. Best-effort.
pub(crate) fn write(dir: &Path, file: &str, data: &[u8]) {
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join(format!("{file}.tmp"));
    if std::fs::write(&tmp, data).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join(file));
    }
}

impl Store for FileStore {
    fn get(&self, key: &str) -> Option<serde_json::Value> {
        self.values.lock().unwrap().get(key).cloned()
    }

    fn save_settings(&self, settings: serde_json::Value) {
        // Held while writing: two saves at once would share the temp file.
        let mut values = self.values.lock().unwrap();
        values.clear();
        values.insert("settings".to_string(), settings);
        if let (Some(dir), Ok(data)) = (&self.dir, serde_json::to_vec_pretty(&*values)) {
            write(dir, FILE, &data);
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
    fn unreadable_files_are_kept_aside() {
        let dir = temp_dir("store-bad");
        std::fs::create_dir_all(&dir).unwrap();
        let broken = [
            r#"{"settings": {"stt_servers": [{"api_key": "one"},]}}"#,
            r#"["two"]"#,
            r#"{"settings": "three"}"#,
        ];
        for broken in broken {
            std::fs::write(dir.join(FILE), broken).unwrap();
            let store = FileStore::in_dir(Some(dir.clone()));
            assert_eq!(store.get("settings"), None);
            store.save_settings(json!({ "auto_copy": false }));
            assert!(FileStore::in_dir(Some(dir.clone()))
                .get("settings")
                .is_some());
        }
        for (name, broken) in ["bad", "bad.2", "bad.3"].iter().zip(broken) {
            let kept = std::fs::read_to_string(dir.join(format!("{FILE}.{name}")));
            assert_eq!(kept.unwrap(), broken);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_kept_aside_is_not_replaced() {
        let dir = temp_dir("store-stuck");
        // Directories in place of every copy, so nothing can be renamed there.
        for name in ["bad", "bad.2", "bad.3", "bad.4", "bad.5"] {
            std::fs::create_dir_all(dir.join(format!("{FILE}.{name}"))).unwrap();
        }
        std::fs::write(dir.join(FILE), "{broken").unwrap();
        let store = FileStore::in_dir(Some(dir.clone()));
        store.save_settings(json!({ "auto_copy": false }));
        assert_eq!(store.get("settings"), Some(json!({ "auto_copy": false })));
        let read = || std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert_eq!(read(), "{broken");
        // Once it can, saving works again.
        std::fs::remove_dir(dir.join(format!("{FILE}.bad"))).unwrap();
        store.save_settings(json!({ "auto_copy": true }));
        assert!(read().contains("auto_copy"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_the_files() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("store-private");
        std::fs::create_dir_all(&dir).unwrap();
        let open = |name: &str, data: &str| {
            std::fs::write(dir.join(name), data).unwrap();
            let everyone = std::fs::Permissions::from_mode(0o644);
            std::fs::set_permissions(dir.join(name), everyone).unwrap();
        };
        let mode = |name: &str| {
            let meta = std::fs::metadata(dir.join(name)).unwrap();
            meta.permissions().mode() & 0o777
        };
        open(FILE, "{broken");
        open("settings.json.tmp", "left by a crash");
        let store = FileStore::in_dir(Some(dir.clone()));
        store.save_settings(json!({}));
        assert_eq!(mode("settings.json.bad"), 0o600);
        assert_eq!(mode(FILE), 0o600, "a new file");
        open(FILE, "{}");
        store.save_settings(json!({}));
        assert_eq!(mode(FILE), 0o600, "over an older one");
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
