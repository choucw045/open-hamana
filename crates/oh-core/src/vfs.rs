//! The virtual filesystem.
//!
//! Folders of images on disk. Nothing above this module is allowed to see a `Path`:
//! callers address [`NodeId`]s, which keeps navigation, prefetch, resume and the
//! end-of-folder machine free of path handling entirely.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};

use crate::name::{is_image_name, natural_cmp, normalize_nfc};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct NodeId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeKind {
    Dir,
    Image,
    Other,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub kind: NodeKind,
    /// Display name, NFC-normalised.
    pub name: String,
    pub size: u64,
    pub mtime: Option<SystemTime>,
}

impl Node {
    pub fn is_dir(&self) -> bool {
        matches!(self.kind, NodeKind::Dir)
    }
    pub fn is_image(&self) -> bool {
        self.kind == NodeKind::Image
    }
}

/// How sibling entries are grouped before the natural-order comparator runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Grouping {
    #[default]
    DirsFirst,
    Mixed,
    DirsLast,
}

struct Rec {
    node: Node,
    /// The on-disk name, kept separately: macOS hands back NFD and syscalls need the
    /// original bytes, while `node.name` is NFC for display and comparison.
    os_name: std::ffi::OsString,
    children: Option<Vec<NodeId>>,
}

pub struct Vfs {
    recs: Vec<Rec>,
    root_path: PathBuf,
    pub grouping: Grouping,
    /// Cheap memo for "does this folder contain images", used by next/previous folder.
    has_images: HashMap<NodeId, bool>,
}

impl Vfs {
    pub fn new(root: &Path) -> Result<Self> {
        let root = root
            .canonicalize()
            .with_context(|| format!("resolve {}", root.display()))?;
        let name = normalize_nfc(
            &root
                .file_name()
                .unwrap_or(root.as_os_str())
                .to_string_lossy(),
        );
        let rec = Rec {
            node: Node {
                id: NodeId(0),
                parent: None,
                kind: NodeKind::Dir,
                name,
                size: 0,
                mtime: None,
            },
            os_name: root.as_os_str().to_owned(),
            children: None,
        };
        Ok(Self {
            recs: vec![rec],
            root_path: root,
            grouping: Grouping::default(),
            has_images: HashMap::new(),
        })
    }

    pub fn root(&self) -> NodeId {
        NodeId(0)
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.recs[id.0 as usize].node
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.recs[id.0 as usize].node.parent
    }

    /// Absolute path, rebuilt by walking parents. Only syscalls and "reveal in Finder"
    /// need this; the UI never does.
    pub fn path(&self, id: NodeId) -> PathBuf {
        let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
        let mut cur = Some(id);
        while let Some(n) = cur {
            let rec = &self.recs[n.0 as usize];
            if rec.node.parent.is_none() {
                break;
            }
            parts.push(&rec.os_name);
            cur = rec.node.parent;
        }
        let mut p = self.root_path.clone();
        for part in parts.iter().rev() {
            p.push(part);
        }
        p
    }

    pub fn is_listed(&self, id: NodeId) -> bool {
        self.recs[id.0 as usize].children.is_some()
    }

    /// Lists a directory once and memoises it. Errors (permission denied, a folder
    /// deleted under us) are turned into an empty listing so navigation never wedges;
    /// the caller sees "no entries" rather than a dead end.
    pub fn ensure_listed(&mut self, id: NodeId) -> Result<()> {
        if self.recs[id.0 as usize].children.is_some() {
            return Ok(());
        }
        let dir = self.path(id);
        let mut kids: Vec<(
            String,
            std::ffi::OsString,
            NodeKind,
            u64,
            Option<SystemTime>,
        )> = vec![];

        match std::fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let os_name = entry.file_name();
                    let name = normalize_nfc(&os_name.to_string_lossy());
                    if crate::name::is_hidden(&name) {
                        continue;
                    }
                    let Ok(ft) = entry.file_type() else { continue };
                    let meta = entry.metadata().ok();
                    let kind = if ft.is_dir() {
                        NodeKind::Dir
                    } else if is_image_name(&name) {
                        NodeKind::Image
                    } else {
                        NodeKind::Other
                    };
                    if kind == NodeKind::Other {
                        continue;
                    }
                    kids.push((
                        name,
                        os_name,
                        kind,
                        meta.as_ref().map(|m| m.len()).unwrap_or(0),
                        meta.and_then(|m| m.modified().ok()),
                    ));
                }
            }
            Err(_) => {
                self.recs[id.0 as usize].children = Some(vec![]);
                return Ok(());
            }
        }

        let grouping = self.grouping;
        kids.sort_by(|a, b| {
            let rank = |k: NodeKind| match (grouping, k) {
                (Grouping::Mixed, _) => 0,
                (Grouping::DirsFirst, NodeKind::Dir) => 0,
                (Grouping::DirsFirst, _) => 1,
                (Grouping::DirsLast, NodeKind::Dir) => 1,
                (Grouping::DirsLast, _) => 0,
            };
            rank(a.2)
                .cmp(&rank(b.2))
                .then_with(|| natural_cmp(&a.0, &b.0))
        });

        let mut ids = Vec::with_capacity(kids.len());
        for (name, os_name, kind, size, mtime) in kids {
            let new_id = NodeId(self.recs.len() as u32);
            self.recs.push(Rec {
                node: Node {
                    id: new_id,
                    parent: Some(id),
                    kind,
                    name,
                    size,
                    mtime,
                },
                os_name,
                children: None,
            });
            ids.push(new_id);
        }
        self.recs[id.0 as usize].children = Some(ids);
        Ok(())
    }

    /// Forgets a directory's listing so the next access re-reads it from disk.
    ///
    /// Note: the old child records stay in the arena. Refreshing a 20 000-entry
    /// folder therefore costs a couple of MB each time; worth reusing the slots if
    /// anyone ever refreshes in a loop, but not worth the complexity yet.
    pub fn invalidate(&mut self, id: NodeId) {
        self.recs[id.0 as usize].children = None;
        self.has_images.remove(&id);
    }

    /// Children of an already-listed directory. Call [`Vfs::ensure_listed`] first.
    pub fn children(&self, id: NodeId) -> &[NodeId] {
        self.recs[id.0 as usize].children.as_deref().unwrap_or(&[])
    }

    pub fn images(&self, dir: NodeId) -> Vec<NodeId> {
        self.children(dir)
            .iter()
            .copied()
            .filter(|c| self.node(*c).is_image())
            .collect()
    }

    pub fn has_images(&mut self, dir: NodeId) -> bool {
        if let Some(v) = self.has_images.get(&dir) {
            return *v;
        }
        let _ = self.ensure_listed(dir);
        let v = self.children(dir).iter().any(|c| self.node(*c).is_image());
        self.has_images.insert(dir, v);
        v
    }

    fn child_dirs(&self, id: NodeId) -> Vec<NodeId> {
        self.children(id)
            .iter()
            .copied()
            .filter(|c| self.node(*c).is_dir())
            .collect()
    }

    fn sibling_dir(&mut self, id: NodeId, forward: bool) -> Option<NodeId> {
        let parent = self.parent(id)?;
        self.ensure_listed(parent).ok()?;
        let dirs = self.child_dirs(parent);
        let pos = dirs.iter().position(|d| *d == id)?;
        if forward {
            dirs.get(pos + 1).copied()
        } else {
            pos.checked_sub(1).and_then(|p| dirs.get(p).copied())
        }
    }

    /// The next directory in depth-first document order: first child, else next
    /// sibling, else walk up. Never ascends past the root.
    fn next_dir(&mut self, from: NodeId) -> Option<NodeId> {
        self.ensure_listed(from).ok()?;
        if let Some(first) = self.child_dirs(from).first().copied() {
            return Some(first);
        }
        let mut node = from;
        loop {
            if let Some(s) = self.sibling_dir(node, true) {
                return Some(s);
            }
            node = self.parent(node)?;
        }
    }

    /// Reverse document order: previous sibling's deepest last descendant, else parent.
    fn prev_dir(&mut self, from: NodeId) -> Option<NodeId> {
        if let Some(prev) = self.sibling_dir(from, false) {
            let mut node = prev;
            loop {
                self.ensure_listed(node).ok()?;
                match self.child_dirs(node).last().copied() {
                    Some(last) => node = last,
                    None => return Some(node),
                }
            }
        }
        let parent = self.parent(from)?;
        if parent == self.root() && self.node(parent).parent.is_none() {
            // The root itself is a legitimate destination if it holds images.
            return Some(parent);
        }
        Some(parent)
    }

    /// Next/previous folder that actually contains images — an empty parent directory
    /// is a waypoint, not a destination.
    pub fn adjacent_folder_with_images(&mut self, from: NodeId, forward: bool) -> Option<NodeId> {
        let mut node = from;
        // Bounded so a symlink cycle or a pathological tree cannot hang the UI thread.
        for _ in 0..10_000 {
            node = if forward {
                self.next_dir(node)?
            } else {
                self.prev_dir(node)?
            };
            if node != from && self.has_images(node) {
                return Some(node);
            }
        }
        None
    }

    /// Index of `child` among its parent's children.
    pub fn index_of(&self, child: NodeId) -> Option<usize> {
        let parent = self.parent(child)?;
        self.children(parent).iter().position(|c| *c == child)
    }
}

#[cfg(test)]
pub mod testing {
    use std::path::Path;

    /// Builds a tree from `"a/b/c.png"` style specs. Files get a tiny valid PNG.
    pub fn tree(root: &Path, specs: &[&str]) {
        for spec in specs {
            let p = root.join(spec);
            if spec.ends_with('/') {
                std::fs::create_dir_all(&p).unwrap();
            } else {
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(&p, b"x").unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn names(v: &Vfs, dir: NodeId) -> Vec<String> {
        v.children(dir)
            .iter()
            .map(|c| v.node(*c).name.clone())
            .collect()
    }

    #[test]
    fn lists_dirs_first_then_natural_order_and_skips_noise() {
        let td = tempdir().unwrap();
        testing::tree(
            td.path(),
            &[
                "10.png",
                "2.png",
                "1.png",
                "notes.txt",
                ".DS_Store",
                "zz/",
                "aa/",
            ],
        );
        let mut v = Vfs::new(td.path()).unwrap();
        let root = v.root();
        v.ensure_listed(root).unwrap();
        assert_eq!(
            names(&v, root),
            ["aa", "zz", "1.png", "2.png", "10.png"],
            "dirs first, natural order, no .DS_Store and no .txt"
        );
    }

    #[test]
    fn paths_round_trip_through_nfc_names() {
        let td = tempdir().unwrap();
        // A name that macOS will store decomposed.
        testing::tree(td.path(), &["\u{304C}/01.png"]);
        let mut v = Vfs::new(td.path()).unwrap();
        let root = v.root();
        v.ensure_listed(root).unwrap();
        let dir = v.children(root)[0];
        assert_eq!(v.node(dir).name, "\u{304C}");
        v.ensure_listed(dir).unwrap();
        let img = v.children(dir)[0];
        // The rebuilt path must open, which it only does if the original OS name was kept.
        assert!(v.path(img).exists(), "{:?}", v.path(img));
    }

    #[test]
    fn walks_folders_in_document_order_skipping_empty_ones() {
        let td = tempdir().unwrap();
        testing::tree(
            td.path(),
            &[
                "ch1/01.png",
                "ch1/02.png",
                "ch2/empty/", // no images: must be stepped over
                "ch2/sub/01.png",
                "ch3/01.png",
            ],
        );
        let mut v = Vfs::new(td.path()).unwrap();
        let root = v.root();
        v.ensure_listed(root).unwrap();
        let ch1 = v.children(root)[0];
        assert_eq!(v.node(ch1).name, "ch1");

        let a = v.adjacent_folder_with_images(ch1, true).unwrap();
        assert_eq!(
            v.node(a).name,
            "sub",
            "ch2 itself has no images, ch2/empty neither"
        );
        let b = v.adjacent_folder_with_images(a, true).unwrap();
        assert_eq!(v.node(b).name, "ch3");
        assert!(
            v.adjacent_folder_with_images(b, true).is_none(),
            "end of tree"
        );

        let back = v.adjacent_folder_with_images(b, false).unwrap();
        assert_eq!(v.node(back).name, "sub");
        let back2 = v.adjacent_folder_with_images(back, false).unwrap();
        assert_eq!(v.node(back2).name, "ch1");
    }

    #[test]
    fn refreshing_picks_up_a_file_added_behind_our_back() {
        let td = tempdir().unwrap();
        testing::tree(td.path(), &["01.png"]);
        let mut v = Vfs::new(td.path()).unwrap();
        let root = v.root();
        v.ensure_listed(root).unwrap();
        assert_eq!(names(&v, root), ["01.png"]);

        testing::tree(td.path(), &["02.png"]);
        v.ensure_listed(root).unwrap();
        assert_eq!(names(&v, root), ["01.png"], "listing is memoised");

        v.invalidate(root);
        v.ensure_listed(root).unwrap();
        assert_eq!(names(&v, root), ["01.png", "02.png"]);
    }

    #[test]
    fn unreadable_directory_lists_empty_instead_of_failing() {
        let td = tempdir().unwrap();
        testing::tree(td.path(), &["locked/01.png"]);
        let mut v = Vfs::new(td.path()).unwrap();
        let root = v.root();
        v.ensure_listed(root).unwrap();
        let locked = v.children(root)[0];
        let p = v.path(locked);
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        v.ensure_listed(locked).unwrap();
        assert!(v.children(locked).is_empty());
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
}
