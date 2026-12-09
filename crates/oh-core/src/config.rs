//! Config and keymap on disk. Every file is optional: delete them all and the app
//! starts with defaults and writes them back.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::keymap::Keymap;
use crate::nav::EndOfFolder;
use crate::vfs::Grouping;

/// What the side pane shows. The thumbnail grid is the default because seeing the
/// pages is how you find the one you want.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PaneView {
    List,
    #[default]
    Thumbs,
}

impl PaneView {
    pub fn toggled(self) -> Self {
        match self {
            PaneView::List => PaneView::Thumbs,
            PaneView::Thumbs => PaneView::List,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FitMode {
    #[default]
    Window,
    Width,
    Height,
    Actual,
}

impl FitMode {
    pub fn cycle(self) -> Self {
        match self {
            FitMode::Window => FitMode::Width,
            FitMode::Width => FitMode::Height,
            FitMode::Height => FitMode::Actual,
            FitMode::Actual => FitMode::Window,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            FitMode::Window => "fit window",
            FitMode::Width => "fit width",
            FitMode::Height => "fit height",
            FitMode::Actual => "1:1",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Config {
    /// Which bundled key profile the keymap file was seeded from: hamana, manga, vim.
    pub profile: String,
    pub grouping: Grouping,
    pub end_of_folder: EndOfFolder,
    pub fit: FitMode,
    pub prefetch_ahead: usize,
    pub prefetch_behind: usize,
    /// Byte budget for decoded frames, in MB.
    pub cache_mb: usize,
    /// Decode workers. 0 means "available parallelism minus one".
    pub workers: usize,
    pub show_tree: bool,
    pub pane_view: PaneView,
    /// Thumbnail edge length in logical pixels.
    pub thumb_px: f32,
    pub show_toolbar: bool,
    pub show_hud: bool,
    /// Below this enlargement the GPU's linear sampling is used instead of a CPU
    /// resize — M0 measured the CPU upscale as 29% slower for no visible gain.
    pub cpu_upscale_above: f32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            profile: "hamana".into(),
            grouping: Grouping::default(),
            end_of_folder: EndOfFolder::default(),
            fit: FitMode::default(),
            prefetch_ahead: 3,
            prefetch_behind: 1,
            cache_mb: 512,
            workers: 0,
            show_tree: true,
            pane_view: PaneView::default(),
            thumb_px: 104.0,
            show_toolbar: true,
            show_hud: false,
            cpu_upscale_above: 2.0,
        }
    }
}

impl Config {
    pub fn workers_resolved(&self) -> usize {
        if self.workers > 0 {
            return self.workers;
        }
        std::thread::available_parallelism()
            .map(|n| (n.get().saturating_sub(1)).max(1))
            .unwrap_or(2)
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("open-hamana")
}

/// Write-temp + atomic rename, so a crash never leaves a truncated config behind.
pub fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("mkdir {}", parent.display()))?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, contents).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename into {}", path.display()))?;
    Ok(())
}

pub struct Loaded {
    pub config: Config,
    pub keymap: Keymap,
    /// Non-fatal problems to show the user: a bad binding, an unreadable file.
    pub warnings: Vec<String>,
}

/// Loads `config.toml` and `keymap.toml` from `dir`, creating them on first run.
/// A malformed file is reported and replaced by defaults in memory — never silently
/// overwritten, so a typo cannot destroy the user's bindings.
pub fn load_or_init(dir: &Path) -> Loaded {
    let mut warnings = vec![];

    let config_path = dir.join("config.toml");
    let config = match std::fs::read_to_string(&config_path) {
        Ok(s) => match toml::from_str::<Config>(&s) {
            Ok(c) => c,
            Err(e) => {
                warnings.push(format!("config.toml: {e}; using defaults"));
                Config::default()
            }
        },
        Err(_) => {
            let c = Config::default();
            if let Ok(s) = toml::to_string_pretty(&c)
                && let Err(e) = write_atomic(&config_path, &s)
            {
                warnings.push(format!("could not write config.toml: {e}"));
            }
            c
        }
    };

    let keymap_path = dir.join("keymap.toml");
    let keymap_src = match std::fs::read_to_string(&keymap_path) {
        Ok(s) => s,
        Err(_) => {
            let src = Keymap::profile_source(&config.profile).to_string();
            if let Err(e) = write_atomic(&keymap_path, &src) {
                warnings.push(format!("could not write keymap.toml: {e}"));
            }
            src
        }
    };
    let keymap = match Keymap::parse(&keymap_src) {
        Ok((km, w)) => {
            warnings.extend(w.into_iter().map(|w| format!("keymap.toml: {w}")));
            km
        }
        Err(e) => {
            warnings.push(format!("keymap.toml: {e}; using the {} profile", config.profile));
            Keymap::profile(&config.profile).unwrap_or_default()
        }
    };

    Loaded {
        config,
        keymap,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{Action, Chord, Scope};
    use tempfile::tempdir;

    #[test]
    fn first_run_writes_both_files_and_they_round_trip() {
        let td = tempdir().unwrap();
        let l = load_or_init(td.path());
        assert!(l.warnings.is_empty(), "{:?}", l.warnings);
        assert!(td.path().join("config.toml").exists());
        assert!(td.path().join("keymap.toml").exists());

        let again = load_or_init(td.path());
        assert_eq!(again.config.cache_mb, l.config.cache_mb);
        assert_eq!(
            again.keymap.lookup(Scope::View, &Chord::plain("space")),
            Some(Action::PageNext)
        );
    }

    #[test]
    fn a_user_rebinding_takes_effect() {
        let td = tempdir().unwrap();
        load_or_init(td.path());
        std::fs::write(
            td.path().join("keymap.toml"),
            "[view]\nN = \"page.next\"\nP = \"page.prev\"\n",
        )
        .unwrap();
        let l = load_or_init(td.path());
        assert_eq!(
            l.keymap.lookup(Scope::View, &Chord::plain("n")),
            Some(Action::PageNext)
        );
        assert_eq!(l.keymap.lookup(Scope::View, &Chord::plain("space")), None);
    }

    #[test]
    fn a_broken_config_warns_and_keeps_the_file() {
        let td = tempdir().unwrap();
        std::fs::create_dir_all(td.path()).unwrap();
        std::fs::write(td.path().join("config.toml"), "cache-mb = \"lots\"\n").unwrap();
        let l = load_or_init(td.path());
        assert_eq!(l.warnings.len(), 1, "{:?}", l.warnings);
        assert_eq!(l.config.cache_mb, Config::default().cache_mb);
        assert_eq!(
            std::fs::read_to_string(td.path().join("config.toml")).unwrap(),
            "cache-mb = \"lots\"\n",
            "the user's file must not be clobbered"
        );
    }

    #[test]
    fn atomic_write_leaves_no_temp_behind() {
        let td = tempdir().unwrap();
        let p = td.path().join("deep").join("x.toml");
        write_atomic(&p, "a = 1").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a = 1");
        assert!(!p.with_extension("tmp").exists());
    }
}
