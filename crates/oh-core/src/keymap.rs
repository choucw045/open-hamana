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

/// One table. There are no modes, so there is nothing for a key to mean twice.
#[derive(Clone, Default, Debug)]
pub struct Keymap {
    keys: HashMap<Chord, Action>,
}

pub const PROFILE_HAMANA: &str = include_str!("../keymaps/hamana.toml");
pub const PROFILE_MANGA: &str = include_str!("../keymaps/manga.toml");
pub const PROFILE_VIM: &str = include_str!("../keymaps/vim.toml");

/// Sections that are all one table. `browse` and `global` are what the file used to
/// be split into, back when the arrows meant different things depending on which half
/// of the window had the focus.
const SECTIONS: &[&str] = &["keys", "browse", "global"];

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

        for section in SECTIONS {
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
                if let Some(prev) = km.keys.insert(chord.clone(), action) {
                    warnings.push(format!(
                        "[{section}] {chord} bound twice: {} then {}",
                        prev.name(),
                        action.name()
                    ));
                }
            }
        }

        // The viewer used to be able to take the arrows, which made Up and Down mean
        // something different without saying so. That is gone; say what happened to
        // the bindings rather than applying them where they would surprise.
        if let Some(view) = doc.get("view").and_then(|v| v.as_table())
            && !view.is_empty()
        {
            warnings.push(format!(
                "[view] is ignored: there is one set of keys now, and the arrows always \
                 pick files. Move any of these {} bindings you still want into [keys].",
                view.len()
            ));
        }
        Ok((km, warnings))
    }

    pub fn lookup(&self, chord: &Chord) -> Option<Action> {
        self.keys.get(chord).copied()
    }

    /// Every binding, as (chord, action name), for the shortcuts window.
    pub fn bindings(&self) -> Vec<(String, &'static str)> {
        let mut v: Vec<(String, &'static str)> = self
            .keys
            .iter()
            .map(|(c, a)| (c.to_string(), a.name()))
            .collect();
        v.sort_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(&b.0)));
        v
    }

    /// Chords bound to an action, for the on-screen help.
    pub fn chords_for(&self, action: Action) -> Vec<String> {
        let mut v: Vec<String> = self
            .keys
            .iter()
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
        assert_eq!(km.lookup(&Chord::plain("tab")), Some(Action::PinPane));
    }

    #[test]
    fn the_old_browse_and_global_sections_are_one_table_and_view_is_called_out() {
        let (km, warnings) = Keymap::parse(
            r#"
            [browse]
            Down = "nav.next"
            [global]
            Tab = "ui.pin_pane"
            [view]
            Down = "page.next"
            Space = "page.next"
            "#,
        )
        .unwrap();
        // The file still works: nothing is lost but the section that would surprise.
        assert_eq!(km.lookup(&Chord::plain("down")), Some(Action::NavNext));
        assert_eq!(km.lookup(&Chord::plain("tab")), Some(Action::PinPane));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("[view] is ignored"), "{warnings:?}");
        assert!(warnings[0].contains('2'), "it says how many: {warnings:?}");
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
    fn the_arrows_pick_files_in_every_profile_and_never_turn_pages() {
        // This is the whole model: there is no state in which Up and Down move the
        // picture. A profile that bound them to pages would be reintroducing the
        // hidden mode that made reading unpredictable.
        for p in ["hamana", "manga", "vim"] {
            let km = Keymap::profile(p).unwrap();
            assert_eq!(
                km.lookup(&Chord::plain("down")),
                Some(Action::NavNext),
                "{p} Down"
            );
            assert_eq!(
                km.lookup(&Chord::plain("up")),
                Some(Action::NavPrev),
                "{p} Up"
            );
            assert_eq!(
                km.lookup(&Chord::plain("right")),
                Some(Action::NavEnter),
                "{p} Right"
            );
            assert_eq!(
                km.lookup(&Chord::plain("left")),
                Some(Action::NavUp),
                "{p} Left"
            );
            assert_eq!(
                km.lookup(&Chord::plain("space")),
                Some(Action::PageNext),
                "{p} Space"
            );
            assert_eq!(km.lookup(&Chord::plain("f")), Some(Action::FitCycle));
            assert_eq!(km.lookup(&Chord::plain("r")), Some(Action::RotateCw));
        }
    }

    #[test]
    fn manga_turns_pages_right_to_left_on_the_two_page_keys() {
        let km = Keymap::profile("manga").unwrap();
        // The left-hand key of the pair advances, the right-hand one goes back.
        assert_eq!(km.lookup(&Chord::plain("period")), Some(Action::PageNext));
        assert_eq!(km.lookup(&Chord::plain("slash")), Some(Action::PagePrev));
        // And the other way round in the default profile.
        let h = Keymap::profile("hamana").unwrap();
        assert_eq!(h.lookup(&Chord::plain("slash")), Some(Action::PageNext));
        assert_eq!(h.lookup(&Chord::plain("period")), Some(Action::PagePrev));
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
    fn a_bad_line_warns_and_is_skipped_instead_of_locking_you_out() {
        let (km, w) = Keymap::parse(
            r#"
            [keys]
            Down = "nav.next"
            Up = "nav.prevv"
            "Cmd+" = "nav.prev"
            Space = "page.next"
            "#,
        )
        .unwrap();
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!(km.lookup(&Chord::plain("down")), Some(Action::NavNext));
        assert_eq!(km.lookup(&Chord::plain("up")), None, "the typo was skipped");
        assert_eq!(
            km.lookup(&Chord::plain("space")),
            Some(Action::PageNext),
            "and the lines after it still loaded"
        );
    }

    #[test]
    fn the_same_chord_twice_warns_and_the_last_one_wins() {
        let (km, w) = Keymap::parse(
            r#"
            [keys]
            Down = "nav.next"
            [global]
            Down = "page.next"
            "#,
        )
        .unwrap();
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("bound twice"), "{w:?}");
        assert_eq!(km.lookup(&Chord::plain("down")), Some(Action::PageNext));
    }
}
