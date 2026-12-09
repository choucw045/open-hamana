//! Session state: where you were, so reopening puts you back.
//!
//! Machine-written, so JSON rather than TOML. Capped, so it cannot grow forever.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const MAX_RESUME: usize = 2000;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Session {
    pub window: Option<[f32; 2]>,
    pub last_root: Option<PathBuf>,
    /// folder path -> page file name. A name, not an index: a page added to the folder
    /// must not silently shift where you resume.
    pub resume: HashMap<PathBuf, String>,
    /// Least-recently-used first, for trimming.
    order: Vec<PathBuf>,
}

impl Session {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join("session.json")
    }

    pub fn load(dir: &Path) -> Self {
        std::fs::read_to_string(Self::path(dir))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> anyhow::Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        crate::config::write_atomic(&Self::path(dir), &json)
    }

    pub fn remember(&mut self, folder: &Path, page: &str) {
        self.order.retain(|p| p != folder);
        self.order.push(folder.to_path_buf());
        self.resume.insert(folder.to_path_buf(), page.to_string());
        while self.order.len() > MAX_RESUME {
            let old = self.order.remove(0);
            self.resume.remove(&old);
        }
    }

    pub fn recall(&self, folder: &Path) -> Option<&str> {
        self.resume.get(folder).map(|s| s.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn remembers_by_name_and_survives_a_round_trip() {
        let td = tempdir().unwrap();
        let mut s = Session::default();
        s.remember(Path::new("/books/ch1"), "07.png");
        s.window = Some([900.0, 1100.0]);
        s.save(td.path()).unwrap();

        let back = Session::load(td.path());
        assert_eq!(back.recall(Path::new("/books/ch1")), Some("07.png"));
        assert_eq!(back.window, Some([900.0, 1100.0]));
        assert_eq!(back.recall(Path::new("/books/ch2")), None);
    }

    #[test]
    fn a_corrupt_session_file_is_ignored_not_fatal() {
        let td = tempdir().unwrap();
        std::fs::write(Session::path(td.path()), "{ not json").unwrap();
        assert!(Session::load(td.path()).resume.is_empty());
    }

    #[test]
    fn resume_history_is_capped() {
        let mut s = Session::default();
        for i in 0..(MAX_RESUME + 50) {
            s.remember(Path::new(&format!("/b/{i}")), "01.png");
        }
        assert_eq!(s.resume.len(), MAX_RESUME);
        assert_eq!(s.recall(Path::new("/b/0")), None, "oldest evicted");
        assert!(s.recall(Path::new("/b/2049")).is_some());
    }
}
