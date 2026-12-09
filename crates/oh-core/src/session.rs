//! Session state: the window, and which library you had open. Not which page you
//! were on -- entering a folder always starts at its earliest page.
//!
//! Machine-written, so JSON rather than TOML.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Session {
    pub window: Option<[f32; 2]>,
    pub last_root: Option<PathBuf>,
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn the_window_and_the_library_survive_a_round_trip() {
        let td = tempdir().unwrap();
        let s = Session {
            last_root: Some(PathBuf::from("/books")),
            window: Some([900.0, 1100.0]),
        };
        s.save(td.path()).unwrap();

        let back = Session::load(td.path());
        assert_eq!(back.last_root, Some(PathBuf::from("/books")));
        assert_eq!(back.window, Some([900.0, 1100.0]));
    }

    #[test]
    fn a_corrupt_session_file_is_ignored_not_fatal() {
        let td = tempdir().unwrap();
        std::fs::write(Session::path(td.path()), "{ not json").unwrap();
        assert_eq!(Session::load(td.path()).last_root, None);
    }
}
