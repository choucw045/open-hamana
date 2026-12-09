//! The navigation state machine: one cursor over a tree, two modes.
//!
//! Headless on purpose — every rule in here is a unit test rather than something you
//! have to re-discover by clicking around.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::keymap::Action;
use crate::vfs::{NodeId, Vfs};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Browse,
    View,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EndOfFolder {
    /// Hard stop at the last page.
    Stop,
    /// Show "next: <folder>" and only advance if the key is pressed again.
    #[default]
    Confirm,
    /// Walk straight into the next folder.
    Auto,
    /// Wrap to the first page of the same folder.
    Loop,
}

/// An armed confirmation expires, because a stale arm firing minutes later is exactly
/// the accidental jump that `Confirm` exists to prevent.
pub const ARM_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Debug)]
pub struct Armed {
    pub target: NodeId,
    pub forward: bool,
    pub name: String,
    pub at: Instant,
}

pub struct Nav {
    pub mode: Mode,
    /// The directory whose children are listed.
    pub level: NodeId,
    /// The *selection* in the side pane. Moving it does not change what the viewer
    /// shows: Up/Down pick a file, Right opens it. Space and the wheel are the other
    /// half of that — they advance the displayed page without touching the selection.
    pub cursor: usize,
    /// The page the viewer is showing, which is a different thing from the selection.
    pub shown: Option<NodeId>,
    pub eof: EndOfFolder,
    /// (level, cursor) pairs, so Left puts the cursor back where it was.
    back: Vec<(NodeId, usize)>,
    pub armed: Option<Armed>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Nothing in this module handles it; the app should.
    Unhandled(Action),
    Moved,
    Entered,
    Left,
    /// Edge of the list, nothing happened.
    Blocked,
    /// End of folder reached; the payload is the next folder's name.
    Armed(String),
    FolderChanged,
    Quit,
}

impl Nav {
    pub fn new(vfs: &mut Vfs, level: NodeId, eof: EndOfFolder) -> Self {
        let _ = vfs.ensure_listed(level);
        Self {
            mode: Mode::Browse,
            level,
            cursor: 0,
            shown: None,
            eof,
            back: vec![],
            armed: None,
        }
    }

    /// The selected entry (what Up/Down moved to), which may be a folder.
    pub fn current(&self, vfs: &Vfs) -> Option<NodeId> {
        vfs.children(self.level).get(self.cursor).copied()
    }

    /// The page on display, which only Right, Space, the wheel and folder jumps move.
    pub fn shown(&self) -> Option<NodeId> {
        self.shown
    }

    /// Focus follows the mouse clicking into one half of the window or the other:
    /// in the pane the arrows pick files, in the viewer they turn pages.
    pub fn focus(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// Call once a frame: lets an armed confirmation expire.
    pub fn tick(&mut self) {
        if let Some(a) = &self.armed
            && a.at.elapsed() > ARM_TIMEOUT
        {
            self.armed = None;
        }
    }

    pub fn apply(&mut self, vfs: &mut Vfs, action: Action) -> Outcome {
        // Only a page step in the *same* direction as the arm keeps it alive. Turning
        // back, or anything else at all, cancels: a confirmation must answer the
        // question that was actually asked.
        let keeps_arm = match (&self.armed, action) {
            (Some(a), Action::PageNext) => a.forward,
            (Some(a), Action::PagePrev) => !a.forward,
            _ => false,
        };
        if !keeps_arm {
            self.armed = None;
        }

        match action {
            Action::NavNext => self.step_entry(vfs, 1),
            Action::NavPrev => self.step_entry(vfs, -1),
            Action::NavEnter => self.enter(vfs),
            Action::NavUp => self.up(vfs),
            Action::NavRefresh => self.refresh(vfs),
            Action::PageNext => self.page(vfs, true),
            Action::PagePrev => self.page(vfs, false),
            Action::PageFirst => self.edge(vfs, false),
            Action::PageLast => self.edge(vfs, true),
            Action::FolderNext => self.jump_folder(vfs, true),
            Action::FolderPrev => self.jump_folder(vfs, false),
            Action::Quit => Outcome::Quit,
            other => Outcome::Unhandled(other),
        }
    }

    fn step_entry(&mut self, vfs: &mut Vfs, delta: i64) -> Outcome {
        if self.mode == Mode::View {
            return self.page(vfs, delta > 0);
        }
        let n = vfs.children(self.level).len();
        if n == 0 {
            return Outcome::Blocked;
        }
        let next = (self.cursor as i64 + delta).clamp(0, n as i64 - 1) as usize;
        if next == self.cursor {
            return Outcome::Blocked;
        }
        self.cursor = next;
        Outcome::Moved
    }

    fn enter(&mut self, vfs: &mut Vfs) -> Outcome {
        let Some(node) = self.current(vfs) else {
            return Outcome::Blocked;
        };
        if vfs.node(node).is_dir() {
            let _ = vfs.ensure_listed(node);
            self.back.push((self.level, self.cursor));
            self.level = node;
            self.cursor = 0;
            // You came here to read it: the first page goes straight on screen. The
            // cursor still starts at the top of the listing, which under the default
            // grouping may be a subfolder rather than that page.
            self.shown = vfs.images(node).first().copied();
            self.mode = Mode::Browse;
            Outcome::Entered
        } else {
            // Right is the only key that puts the selected file on screen -- and it
            // leaves the keys with the pane, so Up/Down keep picking files instead of
            // suddenly flipping pages under you.
            self.shown = Some(node);
            Outcome::Entered
        }
    }

    fn up(&mut self, vfs: &mut Vfs) -> Outcome {
        if self.mode == Mode::View {
            self.mode = Mode::Browse;
            return Outcome::Left;
        }
        if let Some((level, cursor)) = self.back.pop() {
            self.level = level;
            self.cursor = cursor;
            return Outcome::Left;
        }
        // No history (we arrived here by a folder jump): fall back to the real parent.
        let Some(parent) = vfs.parent(self.level) else {
            return Outcome::Blocked;
        };
        let _ = vfs.ensure_listed(parent);
        self.cursor = vfs.index_of(self.level).unwrap_or(0);
        self.level = parent;
        Outcome::Left
    }

    /// Re-reads the current folder, keeping the cursor on the same *name* — a page
    /// added or deleted behind our back must not silently shift where you are.
    fn refresh(&mut self, vfs: &mut Vfs) -> Outcome {
        let was = self.current(vfs).map(|n| vfs.node(n).name.clone());
        let was_shown = self.shown.map(|n| vfs.node(n).name.clone());
        vfs.invalidate(self.level);
        let _ = vfs.ensure_listed(self.level);
        let n = vfs.children(self.level).len();
        self.cursor = was
            .and_then(|name| {
                vfs.children(self.level)
                    .iter()
                    .position(|c| vfs.node(*c).name == name)
            })
            .unwrap_or_else(|| self.cursor.min(n.saturating_sub(1)));
        self.shown = was_shown.and_then(|name| {
            vfs.children(self.level)
                .iter()
                .copied()
                .find(|c| vfs.node(*c).name == name)
        });
        Outcome::FolderChanged
    }

    /// Turn the page: moves what is *displayed*, never the selection, and never
    /// changes which pane has the keys. Only images count, so a folder sitting
    /// between two images in the listing is skipped rather than opened.
    fn page(&mut self, vfs: &mut Vfs, forward: bool) -> Outcome {
        let images = vfs.images(self.level);
        if images.is_empty() {
            return self.end_of_folder(vfs, forward);
        }
        // Nothing on screen yet: start from the selection if it is a page.
        let from = self
            .shown
            .or_else(|| self.current(vfs).filter(|n| vfs.node(*n).is_image()));
        let pos = from.and_then(|h| images.iter().position(|i| *i == h));

        let next = match (pos, forward) {
            (Some(p), true) => images.get(p + 1).copied(),
            (Some(p), false) => p.checked_sub(1).and_then(|q| images.get(q).copied()),
            (None, true) => images.first().copied(),
            (None, false) => images.last().copied(),
        };

        match next {
            Some(node) => {
                self.show(vfs, node);
                Outcome::Moved
            }
            None => self.end_of_folder(vfs, forward),
        }
    }

    /// Puts a page on screen. While the viewer has the keys the selection follows
    /// along, so the side pane scrolls with your reading; while the pane has them the
    /// selection belongs to the user and is left where they put it.
    fn show(&mut self, vfs: &Vfs, node: NodeId) {
        self.shown = Some(node);
        if self.mode == Mode::View {
            self.cursor = self.index_in_level(vfs, node);
        }
    }

    fn end_of_folder(&mut self, vfs: &mut Vfs, forward: bool) -> Outcome {
        match self.eof {
            EndOfFolder::Stop => Outcome::Blocked,
            EndOfFolder::Loop => {
                let images = vfs.images(self.level);
                let target = if forward {
                    images.first().copied()
                } else {
                    images.last().copied()
                };
                match target {
                    Some(node) => {
                        self.show(vfs, node);
                        Outcome::Moved
                    }
                    None => Outcome::Blocked,
                }
            }
            EndOfFolder::Auto => self.jump_folder(vfs, forward),
            EndOfFolder::Confirm => {
                // Second press in the same direction: go.
                if let Some(a) = self.armed.clone()
                    && a.at.elapsed() <= ARM_TIMEOUT
                {
                    self.armed = None;
                    return self.goto_folder(vfs, a.target, forward);
                }
                match vfs.adjacent_folder_with_images(self.level, forward) {
                    Some(target) => {
                        let name = vfs.node(target).name.clone();
                        self.armed = Some(Armed {
                            target,
                            forward,
                            name: name.clone(),
                            at: Instant::now(),
                        });
                        Outcome::Armed(name)
                    }
                    None => Outcome::Blocked,
                }
            }
        }
    }

    fn jump_folder(&mut self, vfs: &mut Vfs, forward: bool) -> Outcome {
        match vfs.adjacent_folder_with_images(self.level, forward) {
            Some(target) => self.goto_folder(vfs, target, forward),
            None => Outcome::Blocked,
        }
    }

    fn goto_folder(&mut self, vfs: &mut Vfs, target: NodeId, forward: bool) -> Outcome {
        let _ = vfs.ensure_listed(target);
        self.level = target;
        // A jump is not a descent, so the back stack no longer describes where we are;
        // Left then falls back to the real parent, which is what a reader expects.
        self.back.clear();
        let images = vfs.images(target);
        let landing = if forward {
            images.first().copied()
        } else {
            images.last().copied()
        };
        // A folder jump is a reading move, so display and selection land together.
        self.shown = landing;
        self.cursor = landing.map(|n| self.index_in_level(vfs, n)).unwrap_or(0);
        Outcome::FolderChanged
    }

    fn edge(&mut self, vfs: &mut Vfs, last: bool) -> Outcome {
        let items: Vec<NodeId> = if self.mode == Mode::View {
            vfs.images(self.level)
        } else {
            vfs.children(self.level).to_vec()
        };
        let target = if last {
            items.last().copied()
        } else {
            items.first().copied()
        };
        match target {
            Some(node) => {
                if self.mode == Mode::View {
                    self.show(vfs, node);
                } else {
                    self.cursor = self.index_in_level(vfs, node);
                }
                Outcome::Moved
            }
            None => Outcome::Blocked,
        }
    }

    fn index_in_level(&self, vfs: &Vfs, node: NodeId) -> usize {
        vfs.children(self.level)
            .iter()
            .position(|c| *c == node)
            .unwrap_or(self.cursor)
    }

    /// Where the cursor is, as a path of names — for the status bar and for resume.
    pub fn breadcrumb(&self, vfs: &Vfs) -> Vec<String> {
        let mut parts = vec![];
        let mut cur = Some(self.level);
        while let Some(n) = cur {
            parts.push(vfs.node(n).name.clone());
            cur = vfs.parent(n);
        }
        parts.reverse();
        parts
    }

    /// 1-based position of the *displayed* page, for the status bar.
    pub fn page_position(&self, vfs: &Vfs) -> Option<(usize, usize)> {
        let images = vfs.images(self.level);
        let here = self.shown?;
        let pos = images.iter().position(|i| *i == here)?;
        Some((pos + 1, images.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfs::testing::tree;
    use tempfile::{TempDir, tempdir};

    fn fixture(specs: &[&str]) -> (TempDir, Vfs) {
        let td = tempdir().unwrap();
        tree(td.path(), specs);
        let v = Vfs::new(td.path()).unwrap();
        (td, v)
    }

    /// The selection.
    fn name_at(nav: &Nav, vfs: &Vfs) -> String {
        nav.current(vfs)
            .map(|n| vfs.node(n).name.clone())
            .unwrap_or_default()
    }

    /// What the viewer is showing, which is a different thing.
    fn shown_name(nav: &Nav, vfs: &Vfs) -> String {
        nav.shown()
            .map(|n| vfs.node(n).name.clone())
            .unwrap_or_default()
    }

    #[test]
    fn entering_a_folder_puts_its_first_page_on_screen() {
        let (_td, mut v) = fixture(&["ch1/01.png", "ch1/02.png", "ch2/cover.png"]);
        let root = v.root();
        let mut nav = Nav::new(&mut v, root, EndOfFolder::Confirm);
        assert_eq!(nav.shown(), None, "the root holds no pages of its own");

        nav.apply(&mut v, Action::NavEnter);
        assert_eq!(v.node(nav.level).name, "ch1");
        assert_eq!(shown_name(&nav, &v), "01.png", "reading starts immediately");
        assert_eq!(name_at(&nav, &v), "01.png", "and the cursor is at the top");

        // Out and into the next one: the new folder's first page, not the old one.
        nav.apply(&mut v, Action::NavUp);
        nav.apply(&mut v, Action::NavNext);
        nav.apply(&mut v, Action::NavEnter);
        assert_eq!(v.node(nav.level).name, "ch2");
        assert_eq!(shown_name(&nav, &v), "cover.png");
    }

    #[test]
    fn selection_and_display_are_independent() {
        let (_td, mut v) = fixture(&["01.png", "02.png", "03.png", "04.png"]);
        let root = v.root();
        let mut nav = Nav::new(&mut v, root, EndOfFolder::Stop);

        // Up/Down pick a file. The viewer is not touched.
        assert_eq!(nav.shown(), None);
        nav.apply(&mut v, Action::NavNext);
        nav.apply(&mut v, Action::NavNext);
        assert_eq!(name_at(&nav, &v), "03.png");
        assert_eq!(
            nav.shown(),
            None,
            "moving the selection must not display anything"
        );

        // Right is what puts it on screen, and it leaves the arrows with the pane.
        nav.apply(&mut v, Action::NavEnter);
        assert_eq!(shown_name(&nav, &v), "03.png");
        assert_eq!(nav.mode, Mode::Browse, "Right must not steal the arrows");

        nav.apply(&mut v, Action::NavPrev);
        nav.apply(&mut v, Action::NavPrev);
        assert_eq!(name_at(&nav, &v), "01.png");
        assert_eq!(
            shown_name(&nav, &v),
            "03.png",
            "still showing what Right opened"
        );

        // Space advances the displayed page and leaves the selection alone.
        nav.apply(&mut v, Action::PageNext);
        assert_eq!(shown_name(&nav, &v), "04.png");
        assert_eq!(name_at(&nav, &v), "01.png", "selection untouched by Space");
        assert_eq!(nav.mode, Mode::Browse, "Space does not steal the keys");

        // Right always opens the *selection*, wherever the display had wandered to.
        nav.apply(&mut v, Action::NavEnter);
        assert_eq!(shown_name(&nav, &v), "01.png");

        // And once the viewer has the keys, the selection follows the reading.
        nav.focus(Mode::View);
        nav.apply(&mut v, Action::PageNext);
        assert_eq!(shown_name(&nav, &v), "02.png");
        assert_eq!(
            name_at(&nav, &v),
            "02.png",
            "pane tracks what you are reading"
        );
    }

    #[test]
    fn arrows_walk_entries_and_enter_and_leave_folders() {
        let (_td, mut v) = fixture(&["ch1/01.png", "ch1/02.png", "ch2/01.png", "cover.png"]);
        let root = v.root();
        let mut nav = Nav::new(&mut v, root, EndOfFolder::Confirm);

        assert_eq!(name_at(&nav, &v), "ch1");
        assert_eq!(nav.apply(&mut v, Action::NavNext), Outcome::Moved);
        assert_eq!(name_at(&nav, &v), "ch2");
        assert_eq!(nav.apply(&mut v, Action::NavNext), Outcome::Moved);
        assert_eq!(name_at(&nav, &v), "cover.png");
        assert_eq!(
            nav.apply(&mut v, Action::NavNext),
            Outcome::Blocked,
            "stops at the end"
        );

        // Right on an image shows it without taking the arrows away.
        assert_eq!(nav.apply(&mut v, Action::NavEnter), Outcome::Entered);
        assert_eq!(nav.mode, Mode::Browse);
        assert_eq!(name_at(&nav, &v), "cover.png", "cursor stays where it was");

        // Right on a folder descends; Left restores the cursor we left behind.
        nav.apply(&mut v, Action::NavPrev);
        nav.apply(&mut v, Action::NavPrev);
        assert_eq!(name_at(&nav, &v), "ch1");
        assert_eq!(nav.apply(&mut v, Action::NavEnter), Outcome::Entered);
        assert_eq!(name_at(&nav, &v), "01.png");
        assert_eq!(nav.apply(&mut v, Action::NavUp), Outcome::Left);
        assert_eq!(name_at(&nav, &v), "ch1");
    }

    #[test]
    fn paging_skips_folders_and_reports_position() {
        let (_td, mut v) = fixture(&["01.png", "02.png", "sub/x.png", "03.png"]);
        let root = v.root();
        let mut nav = Nav::new(&mut v, root, EndOfFolder::Stop);
        // Cursor starts on the folder "sub"; the first page.next lands on an image.
        assert_eq!(name_at(&nav, &v), "sub");
        nav.apply(&mut v, Action::PageNext);
        assert_eq!(shown_name(&nav, &v), "01.png");
        assert_eq!(nav.page_position(&v), Some((1, 3)));
        nav.apply(&mut v, Action::PageNext);
        nav.apply(&mut v, Action::PageNext);
        assert_eq!(
            shown_name(&nav, &v),
            "03.png",
            "the folder between pages is skipped"
        );
        assert_eq!(nav.page_position(&v), Some((3, 3)));
        assert_eq!(nav.apply(&mut v, Action::PageNext), Outcome::Blocked);
    }

    #[test]
    fn end_of_folder_confirm_needs_two_presses() {
        let (_td, mut v) = fixture(&["ch1/01.png", "ch1/02.png", "ch2/01.png"]);
        let root = v.root();
        v.ensure_listed(root).unwrap();
        let ch1 = v.children(root)[0];
        let mut nav = Nav::new(&mut v, ch1, EndOfFolder::Confirm);
        assert_eq!(name_at(&nav, &v), "01.png");
        assert_eq!(nav.apply(&mut v, Action::PageNext), Outcome::Moved);
        assert_eq!(shown_name(&nav, &v), "02.png");

        // First press arms and does not move.
        assert_eq!(
            nav.apply(&mut v, Action::PageNext),
            Outcome::Armed("ch2".into())
        );
        assert_eq!(shown_name(&nav, &v), "02.png", "still on the last page");
        // Second press goes.
        assert_eq!(nav.apply(&mut v, Action::PageNext), Outcome::FolderChanged);
        assert_eq!(v.node(nav.level).name, "ch2");
        assert_eq!(shown_name(&nav, &v), "01.png");
        assert!(nav.armed.is_none());
    }

    #[test]
    fn an_arm_is_cancelled_by_any_other_action() {
        let (_td, mut v) = fixture(&["ch1/01.png", "ch2/01.png"]);
        let root = v.root();
        v.ensure_listed(root).unwrap();
        let ch1 = v.children(root)[0];
        let mut nav = Nav::new(&mut v, ch1, EndOfFolder::Confirm);
        // ch1 holds a single page, so the first press is already at the end.
        assert!(matches!(
            nav.apply(&mut v, Action::PageNext),
            Outcome::Armed(_)
        ));
        assert!(nav.armed.is_some());

        nav.apply(&mut v, Action::FitCycle);
        assert!(nav.armed.is_none(), "an unrelated action disarms");

        // And turning back cancels a forward arm instead of leaving it primed.
        assert!(matches!(
            nav.apply(&mut v, Action::PageNext),
            Outcome::Armed(_)
        ));
        nav.apply(&mut v, Action::PagePrev);
        assert!(nav.armed.is_none());
        assert_eq!(v.node(nav.level).name, "ch1", "did not jump");
        assert!(
            matches!(nav.apply(&mut v, Action::PageNext), Outcome::Armed(_)),
            "the next forward press must ask again, not jump"
        );
    }

    #[test]
    fn an_arm_expires() {
        let (_td, mut v) = fixture(&["ch1/01.png", "ch1/02.png", "ch2/01.png"]);
        let root = v.root();
        v.ensure_listed(root).unwrap();
        let ch1 = v.children(root)[0];
        let mut nav = Nav::new(&mut v, ch1, EndOfFolder::Confirm);
        nav.apply(&mut v, Action::PageNext);
        nav.apply(&mut v, Action::PageNext);
        assert!(nav.armed.is_some());
        // Backdate the arm past the timeout.
        if let Some(a) = &mut nav.armed {
            a.at = Instant::now() - ARM_TIMEOUT - Duration::from_millis(1);
        }
        nav.tick();
        assert!(nav.armed.is_none());
        assert!(
            matches!(nav.apply(&mut v, Action::PageNext), Outcome::Armed(_)),
            "re-arms instead of jumping on a stale confirmation"
        );
        assert_eq!(v.node(nav.level).name, "ch1");
    }

    #[test]
    fn the_other_three_end_of_folder_policies() {
        let specs = &["ch1/01.png", "ch1/02.png", "ch2/01.png"];

        let (_td, mut v) = fixture(specs);
        let root = v.root();
        v.ensure_listed(root).unwrap();
        let ch1 = v.children(root)[0];

        let mut stop = Nav::new(&mut v, ch1, EndOfFolder::Stop);
        stop.apply(&mut v, Action::PageNext); // -> 02.png, the last page
        assert_eq!(stop.apply(&mut v, Action::PageNext), Outcome::Blocked);

        let mut auto = Nav::new(&mut v, ch1, EndOfFolder::Auto);
        auto.apply(&mut v, Action::PageNext);
        assert_eq!(auto.apply(&mut v, Action::PageNext), Outcome::FolderChanged);
        assert_eq!(v.node(auto.level).name, "ch2");

        let mut wrap = Nav::new(&mut v, ch1, EndOfFolder::Loop);
        wrap.apply(&mut v, Action::PageNext);
        assert_eq!(wrap.apply(&mut v, Action::PageNext), Outcome::Moved);
        assert_eq!(shown_name(&wrap, &v), "01.png");
    }

    #[test]
    fn folder_jump_works_from_mid_folder_and_left_then_goes_to_the_real_parent() {
        let (_td, mut v) = fixture(&["ch1/01.png", "ch1/02.png", "ch2/01.png"]);
        let root = v.root();
        v.ensure_listed(root).unwrap();
        let ch1 = v.children(root)[0];
        let mut nav = Nav::new(&mut v, ch1, EndOfFolder::Confirm);
        nav.apply(&mut v, Action::PageNext);
        assert_eq!(
            nav.apply(&mut v, Action::FolderNext),
            Outcome::FolderChanged
        );
        assert_eq!(v.node(nav.level).name, "ch2");

        // Nothing took the keys, so we are still in the pane and one Left leaves
        // the folder. The jump cleared the back stack, so it falls back to the parent.
        assert_eq!(nav.mode, Mode::Browse);
        assert_eq!(nav.apply(&mut v, Action::NavUp), Outcome::Left);
        assert_eq!(v.node(nav.level).name, v.node(root).name);
        assert_eq!(
            name_at(&nav, &v),
            "ch2",
            "cursor lands on the folder we came out of"
        );
    }

    #[test]
    fn refresh_keeps_the_cursor_on_the_same_page() {
        let td = tempdir().unwrap();
        crate::vfs::testing::tree(td.path(), &["01.png", "02.png", "03.png"]);
        let mut v = Vfs::new(td.path()).unwrap();
        let root = v.root();
        let mut nav = Nav::new(&mut v, root, EndOfFolder::Stop);
        nav.apply(&mut v, Action::NavNext);
        assert_eq!(name_at(&nav, &v), "02.png");

        // A page is inserted before the cursor while we are reading.
        crate::vfs::testing::tree(td.path(), &["015.png"]);
        assert_eq!(
            nav.apply(&mut v, Action::NavRefresh),
            Outcome::FolderChanged
        );
        assert_eq!(
            name_at(&nav, &v),
            "02.png",
            "followed the name, not the index"
        );
        assert_eq!(v.children(nav.level).len(), 4);

        // And if that page disappears, the cursor stays in range.
        std::fs::remove_file(td.path().join("02.png")).unwrap();
        nav.apply(&mut v, Action::NavRefresh);
        assert!(nav.cursor < v.children(nav.level).len());
    }

    #[test]
    fn breadcrumb_and_empty_folders_do_not_panic() {
        let (_td, mut v) = fixture(&["ch1/sub/01.png", "empty/"]);
        let root = v.root();
        let mut nav = Nav::new(&mut v, root, EndOfFolder::Confirm);
        nav.apply(&mut v, Action::NavNext); // "empty"
        assert_eq!(name_at(&nav, &v), "empty");
        assert_eq!(nav.apply(&mut v, Action::NavEnter), Outcome::Entered);
        assert_eq!(nav.current(&v), None);
        // Nothing follows "empty" in document order, so forward has nowhere to go...
        assert_eq!(nav.apply(&mut v, Action::PageNext), Outcome::Blocked);
        // ...but backwards finds ch1/sub, the deepest previous folder holding images.
        assert_eq!(
            nav.apply(&mut v, Action::PagePrev),
            Outcome::Armed("sub".into())
        );
        assert_eq!(nav.apply(&mut v, Action::NavNext), Outcome::Blocked);
        assert_eq!(nav.apply(&mut v, Action::NavUp), Outcome::Left);
        assert_eq!(nav.breadcrumb(&v).len(), 1);
    }
}
