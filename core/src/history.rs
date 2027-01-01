// Past dictations, newest first, as a JSON array in `history.json` in the
// app's data directory.

use std::path::Path;

use crate::file_store;

const FILE: &str = "history.json";

/// The saved history, or `None` when there is none or it can't be read.
pub fn load(dir: &Path) -> Option<Vec<String>> {
    file_store::read_json(dir, FILE, |_| true)
}

/// Best-effort: a failed write keeps the history in memory only.
pub fn save(dir: &Path, history: &[String]) {
    if let Ok(data) = serde_json::to_vec(history) {
        file_store::write(dir, FILE, &data);
    }
}

/// Empty the saved history, along with any copies of unreadable ones.
pub fn clear(dir: &Path) {
    file_store::remove(dir, FILE);
    save(dir, &[]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_the_file() {
        let dir = std::env::temp_dir().join(format!("ears-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load(&dir), None);
        save(&dir, &["b".to_string(), "a".to_string()]);
        assert_eq!(
            std::fs::read_to_string(dir.join(FILE)).unwrap(),
            r#"["b","a"]"#
        );
        assert_eq!(load(&dir), Some(vec!["b".to_string(), "a".to_string()]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_history_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("ears-history-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), r#"["a","b"#).unwrap();
        assert_eq!(load(&dir), None);
        save(&dir, &["new".to_string()]);
        let kept = std::fs::read_to_string(dir.join("history.json.bad"));
        assert_eq!(kept.unwrap(), r#"["a","b"#);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_never_leaves_half_a_file() {
        let dir = std::env::temp_dir().join(format!("ears-history-half-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let history = vec!["x".repeat(10_000); 50];
        save(&dir, &history);
        std::thread::scope(|s| {
            let writer = s.spawn(|| (0..200).for_each(|_| save(&dir, &history)));
            // What a crash at any moment would leave behind.
            while !writer.is_finished() {
                if let Ok(data) = std::fs::read(dir.join(FILE)) {
                    let parsed = serde_json::from_slice::<Vec<String>>(&data);
                    assert!(parsed.is_ok(), "{} broken bytes", data.len());
                }
            }
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
