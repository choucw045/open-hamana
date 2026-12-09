//! Key bindings: chords map to *named actions*, never to hardcoded behaviour.
//!
//! Adding an action makes it bindable with no release, and a user can rebind
//! anything without touching code — "customise the keys that turn the page" was a
//! requirement from the first sketch, so it is in the foundation rather than bolted on.

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

use anyhow::{Result, bail};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Action {
    NavNext,
    NavPrev,
    NavEnter,
    NavUp,
    NavRefresh,
    PageNext,
    PagePrev,
    PageFirst,
    PageLast,
    FolderNext,
    FolderPrev,
    FitCycle,
    FitWindow,
    FitWidth,
    FitHeight,
    FitActual,
    ZoomIn,
    ZoomOut,
    RotateCw,
    RotateCcw,
    PinPane,
    TogglePane,
    ToggleHud,
    ToggleHelp,
    OpenFolder,
    ToggleFullscreen,
    Quit,
}

const ACTIONS: &[(&str, Action)] = &[
    ("nav.next", Action::NavNext),
    ("nav.prev", Action::NavPrev),
    ("nav.enter", Action::NavEnter),
    ("nav.up", Action::NavUp),
    ("nav.refresh", Action::NavRefresh),
    ("page.next", Action::PageNext),
    ("page.prev", Action::PagePrev),
    ("page.first", Action::PageFirst),
    ("page.last", Action::PageLast),
    ("folder.next", Action::FolderNext),
    ("folder.prev", Action::FolderPrev),
    ("view.fit.cycle", Action::FitCycle),
    ("view.fit.window", Action::FitWindow),
    ("view.fit.width", Action::FitWidth),
    ("view.fit.height", Action::FitHeight),
    ("view.fit.actual", Action::FitActual),
    ("view.zoom.in", Action::ZoomIn),
    ("view.zoom.out", Action::ZoomOut),
    ("view.rotate.cw", Action::RotateCw),
    ("view.rotate.ccw", Action::RotateCcw),
    ("ui.pin_pane", Action::PinPane),
    ("ui.toggle_pane", Action::TogglePane),
    ("ui.help", Action::ToggleHelp),
    ("app.open_folder", Action::OpenFolder),
    ("ui.toggle_hud", Action::ToggleHud),
    ("ui.fullscreen", Action::ToggleFullscreen),
    ("app.quit", Action::Quit),
];

/// Names this program used to answer to. A keymap.toml on someone's disk outlives a
/// rename in here, and a binding that silently stops working is worse than an ugly
/// table. `Action::name` and `--list-actions` only ever show the current name.
const ALIASES: &[(&str, Action)] = &[
    ("ui.toggle_tree", Action::PinPane),
    ("ui.toggle_thumbs", Action::TogglePane),
];

impl Action {
    pub fn name(self) -> &'static str {
        ACTIONS
            .iter()
            .find(|(_, a)| *a == self)
            .map(|(n, _)| *n)
            .unwrap_or("?")
    }
    pub fn all() -> impl Iterator<Item = (&'static str, Action)> {
        ACTIONS.iter().copied()
    }
}

impl FromStr for Action {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match ACTIONS.iter().chain(ALIASES.iter()).find(|(n, _)| *n == s) {
            Some((_, a)) => Ok(*a),
            None => bail!("unknown action `{s}`"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub cmd: bool,
}

/// A key plus modifiers. The key name is lowercase and toolkit-independent, so
/// `oh-core` never has to know what egui calls things.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Chord {
    pub key: String,
    pub mods: Mods,
}

impl Chord {
    pub fn new(key: &str, mods: Mods) -> Self {
        Self {
            key: key.to_ascii_lowercase(),
            mods,
        }
    }
    pub fn plain(key: &str) -> Self {
        Self::new(key, Mods::default())
    }
}

/// The punctuation keys, written either way round. Keys are stored under the names the
/// windowing layer reports (`slash`), but nobody writes a keymap that way, so `"/"` has
/// to mean the same thing.
const SYMBOLS: &[(&str, &str)] = &[
    ("/", "slash"),
    (".", "period"),
    (",", "comma"),
    (";", "semicolon"),
    ("'", "quote"),
    ("[", "openbracket"),
    ("]", "closebracket"),
    ("\\", "backslash"),
    ("-", "minus"),
    ("=", "equals"),
    ("`", "backtick"),
];

fn canonical_key(k: &str) -> String {
    for (sym, name) in SYMBOLS {
        if k == *sym {
            return (*name).to_string();
        }
    }
    k.to_ascii_lowercase()
}

fn key_symbol(name: &str) -> Option<&'static str> {
    SYMBOLS
        .iter()
        .find(|(_, n)| *n == name)
        .map(|(sym, _)| *sym)
}

impl FromStr for Chord {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        let mut mods = Mods::default();
        let mut key = None;
        for part in s.split('+') {
            let p = part.trim();
            match p.to_ascii_lowercase().as_str() {
                "" => bail!("empty component in chord `{s}`"),
                "ctrl" | "control" => mods.ctrl = true,
                "alt" | "option" | "opt" => mods.alt = true,
                "shift" => mods.shift = true,
                "cmd" | "command" | "super" | "meta" => mods.cmd = true,
                k => {
                    if key.is_some() {
                        bail!("chord `{s}` names more than one key");
                    }
                    // Match on the untrimmed-but-trimmed part, not the lowercased
                    // one: `\`` and `'` are case-free anyway, and the table wants
                    // the character as written.
                    key = Some(canonical_key(if p.len() == 1 { p } else { k }));
                }
            }
        }
        match key {
            Some(k) => Ok(Chord { key: k, mods }),
            None => bail!("chord `{s}` has modifiers but no key"),
        }
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = self.mods;
        for (on, label) in [
            (m.ctrl, "Ctrl"),
            (m.alt, "Alt"),
            (m.shift, "Shift"),
            (m.cmd, "Cmd"),
        ] {
            if on {
                write!(f, "{label}+")?;
            }
        }
        match key_symbol(&self.key) {
            Some(sym) => write!(f, "{sym}"),
            None => write!(f, "{}", self.key),
        }
    }
}

/// Which binding table applies. `Global` is consulted last.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    Browse,
    View,
    Global,
}

#[derive(Clone, Default, Debug)]
pub struct Keymap {
    browse: HashMap<Chord, Action>,
    view: HashMap<Chord, Action>,
    global: HashMap<Chord, Action>,
}

pub const PROFILE_HAMANA: &str = include_str!("../keymaps/hamana.toml");
pub const PROFILE_MANGA: &str = include_str!("../keymaps/manga.toml");
pub const PROFILE_VIM: &str = include_str!("../keymaps/vim.toml");

impl Keymap {
    pub fn profile(name: &str) -> Result<Self> {
        let src = match name {
            "hamana" => PROFILE_HAMANA,
            "manga" => PROFILE_MANGA,
            "vim" => PROFILE_VIM,
            other => bail!("unknown key profile `{other}` (hamana, manga, vim)"),
        };
        let (km, _) = Self::parse(src)?;
        Ok(km)
    }

    pub fn profile_source(name: &str) -> &'static str {
        match name {
            "manga" => PROFILE_MANGA,
            "vim" => PROFILE_VIM,
            _ => PROFILE_HAMANA,
        }
    }

    /// Parses a keymap file. Returns warnings rather than failing on a duplicate or
    /// an unknown action: a typo in one line must not lock the user out of the app.
    pub fn parse(src: &str) -> Result<(Self, Vec<String>)> {
        let doc: toml::Value = toml::from_str(src)?;
        let mut km = Keymap::default();
        let mut warnings = vec![];

        for (section, scope) in [
            ("browse", Scope::Browse),
            ("view", Scope::View),
            ("global", Scope::Global),
        ] {
            let Some(table) = doc.get(section).and_then(|v| v.as_table()) else {
                continue;
            };
            for (chord_str, action_val) in table {
                let Some(action_str) = action_val.as_str() else {
                    warnings.push(format!("[{section}] {chord_str}: value must be a string"));
                    continue;
                };
                let chord = match chord_str.parse::<Chord>() {
                    Ok(c) => c,
                    Err(e) => {
                        warnings.push(format!("[{section}] {e}"));
                        continue;
                    }
                };
                let action = match action_str.parse::<Action>() {
                    Ok(a) => a,
                    Err(e) => {
                        warnings.push(format!("[{section}] {chord_str}: {e}"));
                        continue;
                    }
                };
                let map = km.map_mut(scope);
                if let Some(prev) = map.insert(chord.clone(), action) {
                    warnings.push(format!(
                        "[{section}] {chord} bound twice: {} then {}",
                        prev.name(),
                        action.name()
                    ));
                }
            }
        }
        Ok((km, warnings))
    }

    fn map_mut(&mut self, scope: Scope) -> &mut HashMap<Chord, Action> {
        match scope {
            Scope::Browse => &mut self.browse,
            Scope::View => &mut self.view,
            Scope::Global => &mut self.global,
        }
    }

    fn map(&self, scope: Scope) -> &HashMap<Chord, Action> {
        match scope {
            Scope::Browse => &self.browse,
            Scope::View => &self.view,
            Scope::Global => &self.global,
        }
    }

    /// Mode-specific binding wins; `global` is the fallback.
    pub fn lookup(&self, scope: Scope, chord: &Chord) -> Option<Action> {
        self.map(scope)
            .get(chord)
            .copied()
            .or_else(|| self.global.get(chord).copied())
    }

    /// Every binding in a scope, as (chord, action name), for the shortcuts window.
    pub fn bindings(&self, scope: Scope) -> Vec<(String, &'static str)> {
        let mut v: Vec<(String, &'static str)> = self
            .map(scope)
            .iter()
            .map(|(c, a)| (c.to_string(), a.name()))
            .collect();
        v.sort_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(&b.0)));
        v
    }

    /// Chords bound to an action in a scope, for the on-screen help.
    pub fn chords_for(&self, scope: Scope, action: Action) -> Vec<String> {
        let mut v: Vec<String> = self
            .map(scope)
            .iter()
            .chain(self.global.iter())
            .filter(|(_, a)| **a == action)
            .map(|(c, _)| c.to_string())
            .collect();
        v.sort();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keymap_written_against_the_old_action_names_still_works() {
        // These two were renamed after the first release of the pane. Anyone who had
        // run the app already has them on disk.
        assert_eq!("ui.toggle_tree".parse::<Action>().unwrap(), Action::PinPane);
        assert_eq!(
            "ui.toggle_thumbs".parse::<Action>().unwrap(),
            Action::TogglePane
        );
        // The alias is accepted, never advertised.
        assert_eq!(Action::PinPane.name(), "ui.pin_pane");
        assert!(!Action::all().any(|(n, _)| n == "ui.toggle_tree"));

        let (km, warnings) = Keymap::parse("[global]\nTab = \"ui.toggle_tree\"\n").unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            km.lookup(Scope::Browse, &Chord::plain("tab")),
            Some(Action::PinPane)
        );
    }

    #[test]
    fn punctuation_keys_can_be_written_as_the_character_or_the_name() {
        for (written, stored) in [("/", "slash"), ("Slash", "slash"), (".", "period")] {
            assert_eq!(written.parse::<Chord>().unwrap(), Chord::plain(stored));
        }
        assert_eq!(
            "Cmd+/".parse::<Chord>().unwrap(),
            Chord::new(
                "slash",
                Mods {
                    cmd: true,
                    ..Default::default()
                }
            )
        );
        // And the shortcuts window shows the character, not the name.
        assert_eq!(Chord::plain("slash").to_string(), "/");
        assert_eq!(Chord::plain("period").to_string(), ".");
        assert_eq!(Chord::plain("f5").to_string(), "f5");
    }

    #[test]
    fn every_profile_turns_pages_in_both_halves_of_the_window() {
        for p in ["hamana", "manga", "vim"] {
            let km = Keymap::profile(p).unwrap();
            // Fit and rotation act on the page on screen, and the arrows normally sit
            // with the file list, so those keys have to reach it from there too.
            for scope in [Scope::Browse, Scope::View] {
                assert_eq!(
                    km.lookup(scope, &Chord::plain("f")),
                    Some(Action::FitCycle),
                    "{p} F in {scope:?}"
                );
                assert_eq!(
                    km.lookup(scope, &Chord::plain("r")),
                    Some(Action::RotateCw),
                    "{p} R in {scope:?}"
                );
                assert_eq!(
                    km.lookup(scope, &Chord::plain("slash")),
                    Some(Action::PageNext),
                    "{p} / in {scope:?}"
                );
                assert_eq!(
                    km.lookup(scope, &Chord::plain("period")),
                    Some(Action::PagePrev),
                    "{p} . in {scope:?}"
                );
            }
        }
    }

    #[test]
    fn default_profile_covers_the_four_arrows_and_space() {
        let km = Keymap::profile("hamana").unwrap();
        // Browse: the model from the original sketch.
        assert_eq!(
            km.lookup(Scope::Browse, &Chord::plain("down")),
            Some(Action::NavNext)
        );
        assert_eq!(
            km.lookup(Scope::Browse, &Chord::plain("up")),
            Some(Action::NavPrev)
        );
        assert_eq!(
            km.lookup(Scope::Browse, &Chord::plain("right")),
            Some(Action::NavEnter)
        );
        assert_eq!(
            km.lookup(Scope::Browse, &Chord::plain("left")),
            Some(Action::NavUp)
        );
        // Space is a reading key everywhere: it advances the page on screen, while
        // Enter is what opens whatever the selection is sitting on.
        assert_eq!(
            km.lookup(Scope::Browse, &Chord::plain("space")),
            Some(Action::PageNext)
        );
        assert_eq!(
            km.lookup(Scope::Browse, &Chord::plain("enter")),
            Some(Action::NavEnter)
        );
        // View: down/space turn the page, left goes back out a layer.
        assert_eq!(
            km.lookup(Scope::View, &Chord::plain("down")),
            Some(Action::PageNext)
        );
        assert_eq!(
            km.lookup(Scope::View, &Chord::plain("space")),
            Some(Action::PageNext)
        );
        assert_eq!(
            km.lookup(Scope::View, &Chord::plain("left")),
            Some(Action::NavUp)
        );
    }

    #[test]
    fn manga_profile_turns_pages_right_to_left() {
        let km = Keymap::profile("manga").unwrap();
        assert_eq!(
            km.lookup(Scope::View, &Chord::plain("left")),
            Some(Action::PageNext)
        );
        assert_eq!(
            km.lookup(Scope::View, &Chord::plain("right")),
            Some(Action::PagePrev)
        );
        assert_eq!(
            km.lookup(Scope::View, &Chord::plain("escape")),
            Some(Action::NavUp)
        );
    }

    #[test]
    fn all_profiles_parse_without_warnings() {
        for p in ["hamana", "manga", "vim"] {
            let (_, w) = Keymap::parse(Keymap::profile_source(p)).unwrap();
            assert!(w.is_empty(), "{p}: {w:?}");
        }
    }

    #[test]
    fn chords_round_trip_and_reject_nonsense() {
        let c: Chord = "Cmd+Shift+Right".parse().unwrap();
        assert_eq!(c.key, "right");
        assert!(c.mods.cmd && c.mods.shift && !c.mods.alt);
        assert_eq!(c.to_string(), "Shift+Cmd+right");
        assert!("Cmd+".parse::<Chord>().is_err());
        assert!("Cmd+a+b".parse::<Chord>().is_err());
        assert!("Cmd".parse::<Chord>().is_err());
    }

    #[test]
    fn a_typo_warns_and_keeps_the_rest_working() {
        let (km, w) = Keymap::parse(
            r#"
            [view]
            Down = "page.next"
            Up = "page.prevv"
            "Cmd+" = "page.next"
            Space = "page.next"
            "#,
        )
        .unwrap();
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!(
            km.lookup(Scope::View, &Chord::plain("down")),
            Some(Action::PageNext)
        );
        assert_eq!(km.lookup(Scope::View, &Chord::plain("up")), None);
    }

    #[test]
    fn global_is_the_fallback_but_mode_wins() {
        let (km, _) = Keymap::parse(
            r#"
            [global]
            Tab = "ui.pin_pane"
            Down = "nav.next"
            [view]
            Down = "page.next"
            "#,
        )
        .unwrap();
        assert_eq!(
            km.lookup(Scope::View, &Chord::plain("tab")),
            Some(Action::PinPane)
        );
        assert_eq!(
            km.lookup(Scope::View, &Chord::plain("down")),
            Some(Action::PageNext)
        );
        assert_eq!(
            km.lookup(Scope::Browse, &Chord::plain("down")),
            Some(Action::NavNext)
        );
    }
}
