//! open-hamana: a keyboard-driven viewer for local comic and image folders.
//!
//! The UI thread never reads a file and never decodes one: it reads the cache, and
//! asks `oh-decode`'s pool for what it is missing. Everything about *what the keys
//! do* lives in `oh-core`, where it is unit-tested; this file is the shell.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, Rect, RichText, Stroke, Vec2, pos2, vec2};
use oh_core::config::{self, Config, FitMode};
use oh_core::keymap::{Action, Chord, Keymap, Mods, Scope};
use oh_core::nav::{Mode, Nav, Outcome};
use oh_core::session::Session;
use oh_core::vfs::{NodeId, Vfs};
use oh_decode::cache::{FrameCache, Key, bucket_for};
use oh_decode::pool::{Job, Pool};
use oh_decode::{Fit, Frame, Timings};

/// Dense on purpose: the point of the list is seeing many folders at once.
const ROW_H: f32 = 17.0;
const TOAST_SECS: f32 = 3.0;
const MAX_TEXTURES: usize = 8;
/// Thumbnails are small, so a whole screenful can stay resident.
const THUMB_CAP: usize = 320;
const CELL_PAD: f32 = 5.0;
const LABEL_H: f32 = 13.0;
/// How long the pane stays up after the last time you moved around in it.
const OVERLAY_SECS: f32 = 2.6;
const FADE_SECS: f32 = 0.45;
const LIST_W: f32 = 208.0;
const MARGIN: f32 = 6.0;
const GUTTER: f32 = 9.0;
/// Scroll units that make one page turn. A trackpad flick arrives as a long tail of
/// small deltas, so without an accumulator and a cooldown one flick throws ten pages.
const WHEEL_STEP: f32 = 40.0;
const WHEEL_COOLDOWN: Duration = Duration::from_millis(90);
/// A quiet gap this long means the next notch starts a fresh gesture.
const WHEEL_GESTURE_GAP: Duration = Duration::from_millis(250);

fn key_name(key: egui::Key) -> String {
    // egui's own name() is already "Down", "Space", "Escape"...
    let n = key.name();
    n.strip_prefix("Num").unwrap_or(n).to_ascii_lowercase()
}

fn chord_of(key: egui::Key, m: egui::Modifiers) -> Chord {
    Chord::new(
        &key_name(key),
        Mods {
            // "Cmd" in a keymap means the platform's command key: Cmd on macOS,
            // Ctrl elsewhere. "Ctrl" means the literal Control key.
            cmd: m.command,
            ctrl: m.ctrl && !m.command,
            alt: m.alt,
            shift: m.shift,
        },
    )
}

/// A folder, drawn rather than glyphed: no font dependency and it reads at 24 px.
fn draw_folder_glyph(ui: &egui::Ui, b: Rect) {
    let c = Color32::from_rgb(214, 186, 116);
    let w = b.width().min(b.height()) * 0.62;
    let body = Rect::from_center_size(b.center() + vec2(0.0, w * 0.06), vec2(w, w * 0.72));
    let tab = Rect::from_min_size(
        pos2(body.left(), body.top() - w * 0.14),
        vec2(w * 0.42, w * 0.16),
    );
    ui.painter().rect_filled(tab, 2.0, c);
    ui.painter().rect_filled(body, 3.0, c);
    ui.painter().rect_filled(
        body.shrink2(vec2(w * 0.08, w * 0.1)),
        2.0,
        Color32::from_gray(26),
    );
}

#[cfg(target_os = "macos")]
fn open_externally(path: &std::path::Path) {
    let _ = std::process::Command::new("open").arg(path).spawn();
}
#[cfg(target_os = "macos")]
fn reveal(path: &std::path::Path) {
    let _ = std::process::Command::new("open")
        .arg("-R")
        .arg(path)
        .spawn();
}
#[cfg(not(target_os = "macos"))]
fn open_externally(path: &std::path::Path) {
    let cmd = if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(cmd).arg(path).spawn();
}
#[cfg(not(target_os = "macos"))]
fn reveal(path: &std::path::Path) {
    open_externally(path.parent().unwrap_or(path));
}

/// One thumbnail, or a placeholder while it decodes.
fn draw_tile(ui: &egui::Ui, slot: Rect, tex: Option<egui::TextureHandle>) {
    match tex {
        Some(t) => {
            let ts = t.resolution_vec2();
            let k = (slot.width() / ts.x).min(slot.height() / ts.y);
            ui.painter().image(
                t.id(),
                Rect::from_center_size(slot.center(), ts * k),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => {
            ui.painter().rect_filled(slot, 2.0, Color32::from_gray(34));
            // The cell has only just scrolled into view, so its job goes out on the
            // next frame; make sure there is one.
            ui.ctx().request_repaint();
        }
    }
}

struct Shown {
    key: Key,
    frame: Arc<Frame>,
}

pub struct App {
    vfs: Vfs,
    nav: Nav,
    cfg: Config,
    keymap: Keymap,
    session: Session,
    config_dir: PathBuf,

    pool: Pool,
    cache: FrameCache,
    textures: Vec<(Key, egui::TextureHandle)>,
    /// Post-rotation source dimensions, learned from finished jobs.
    src_dims: HashMap<u32, (u32, u32)>,
    failed: HashMap<u32, String>,
    last_submitted: Vec<Key>,

    /// Keyed by page *and* thumbnail size: a folder's 2×2 preview uses smaller
    /// tiles than a page cell does.
    thumb_tex: HashMap<(u32, u32), egui::TextureHandle>,
    thumb_order: Vec<(u32, u32)>,
    /// (page, box size) pairs on screen right now: the only ones worth decoding.
    visible_thumbs: Vec<(NodeId, u32)>,
    folder_previews: HashMap<NodeId, Vec<NodeId>>,
    pending: Vec<Action>,

    overlay_until: Instant,
    overlay_pinned: bool,
    /// Where the pane is, so the wheel can scroll it instead of turning pages.
    overlay_rect: Option<Rect>,
    /// What the pane actually laid out last frame. Kept so a test can catch a pane
    /// that has collapsed to a single row or a single endless column.
    pane_rows: usize,
    thumb_cols: usize,
    /// Where the grid actually put its cells, and how tall a filename came out, so a
    /// test can check the geometry rather than trust the arithmetic above it.
    pane_cells: Vec<Rect>,
    pane_label_h: f32,
    show_toolbar: bool,
    show_help: bool,

    fit: FitMode,
    zoom: f32,
    pan: Vec2,
    rot: u8,
    show_tree: bool,
    show_hud: bool,

    viewer_px: (u32, u32),
    last_dpr: f32,
    tree_scroll_to: Option<usize>,
    toast: Option<(String, Instant)>,
    startup_notes: Vec<String>,
    last_timings: Option<(Timings, &'static str)>,
    upload_ms: f32,
    session_dirty: Option<Instant>,
    scroll_accum: f32,
    last_wheel: Option<Instant>,
    last_scroll: Option<Instant>,
    quit: bool,
}

impl App {
    pub fn new(root: PathBuf, config_dir: PathBuf) -> anyhow::Result<Self> {
        let loaded = config::load_or_init(&config_dir);
        let mut session = Session::load(&config_dir);
        session.last_root = Some(root.clone());

        let mut vfs = Vfs::new(&root)?;
        vfs.grouping = loaded.config.grouping;
        let root_id = vfs.root();
        let mut nav = Nav::new(&mut vfs, root_id, loaded.config.end_of_folder);

        // Resume: put the cursor back on the page we left, by name.
        if let Some(name) = session.recall(&root)
            && let Some(pos) = vfs
                .children(root_id)
                .iter()
                .position(|c| vfs.node(*c).name == name)
        {
            nav.cursor = pos;
            let node = vfs.children(root_id)[pos];
            if vfs.node(node).is_image() {
                nav.shown = Some(node);
            }
        }

        let cfg = loaded.config;
        Ok(Self {
            pool: Pool::new(cfg.workers_resolved()),
            cache: FrameCache::new(cfg.cache_mb * 1024 * 1024),
            textures: Vec::new(),
            src_dims: HashMap::new(),
            failed: HashMap::new(),
            last_submitted: Vec::new(),
            thumb_tex: HashMap::new(),
            thumb_order: Vec::new(),
            visible_thumbs: Vec::new(),
            folder_previews: HashMap::new(),
            pending: Vec::new(),
            overlay_until: Instant::now() + Duration::from_secs_f32(OVERLAY_SECS),
            overlay_pinned: false,
            overlay_rect: None,
            pane_rows: 0,
            thumb_cols: 0,
            pane_cells: Vec::new(),
            pane_label_h: 0.0,
            show_toolbar: cfg.show_toolbar,
            show_help: false,
            fit: cfg.fit,
            zoom: 1.0,
            pan: Vec2::ZERO,
            rot: 0,
            show_tree: cfg.show_tree,
            show_hud: cfg.show_hud,
            viewer_px: (1200, 1600),
            last_dpr: 2.0,
            tree_scroll_to: Some(nav.cursor),
            toast: None,
            startup_notes: loaded.warnings,
            last_timings: None,
            upload_ms: 0.0,
            session_dirty: None,
            scroll_accum: 0.0,
            last_wheel: None,
            last_scroll: None,
            quit: false,
            vfs,
            nav,
            cfg,
            keymap: loaded.keymap,
            session,
            config_dir,
        })
    }

    fn scope(&self) -> Scope {
        match self.nav.mode {
            Mode::Browse => Scope::Browse,
            Mode::View => Scope::View,
        }
    }

    // ---- decoding -------------------------------------------------------------

    /// The box a page is fitted into, in device pixels, for the current view state.
    fn target_box(&self, max_side: u32) -> (u32, u32) {
        let (mut w, mut h) = self.viewer_px;
        if self.rot % 2 == 1 {
            std::mem::swap(&mut w, &mut h);
        }
        let z = self.zoom;
        let big = max_side;
        let scaled = |v: u32| ((v as f32 * z) as u32).clamp(1, max_side);
        match self.fit {
            FitMode::Window => (scaled(w), scaled(h)),
            FitMode::Width => (scaled(w), big),
            FitMode::Height => (big, scaled(h)),
            // 1:1 asks for no limit; `allow_upscale = false` then pins it to native.
            FitMode::Actual => (big, big),
        }
    }

    fn fit_for(&self, max_side: u32) -> Fit {
        let (w, h) = self.target_box(max_side);
        let mut fit = Fit::new(w, h);
        fit.rot = self.rot;
        // M0: a CPU upscale costs 29% of the frame time for no visible gain at small
        // factors, so the GPU handles modest enlargement and the CPU only shrinks.
        fit.allow_upscale = false;
        fit
    }

    fn key_for(&self, node: NodeId, max_side: u32) -> Key {
        let (w, h) = self.target_box(max_side);
        Key {
            id: node.0,
            bucket: bucket_for(w, h),
            rot: self.rot,
        }
    }

    fn thumb_key(&self, node: NodeId, box_px: u32) -> Key {
        Key {
            id: node.0,
            bucket: bucket_for(box_px, box_px),
            rot: 0,
        }
    }

    fn thumb_texture(
        &mut self,
        ctx: &egui::Context,
        node: NodeId,
        box_px: u32,
    ) -> Option<egui::TextureHandle> {
        if let Some(t) = self.thumb_tex.get(&(node.0, box_px)) {
            return Some(t.clone());
        }
        let frame = self.cache.peek(&self.thumb_key(node, box_px))?;
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [frame.w as usize, frame.h as usize],
            &frame.rgba,
        );
        let tex = ctx.load_texture(
            format!("thumb{}-{}", node.0, box_px),
            image,
            egui::TextureOptions::LINEAR,
        );
        self.thumb_tex.insert((node.0, box_px), tex.clone());
        self.thumb_order.push((node.0, box_px));
        while self.thumb_order.len() > THUMB_CAP {
            let old = self.thumb_order.remove(0);
            self.thumb_tex.remove(&old);
        }
        Some(tex)
    }

    /// Asks the pool for the current page and its neighbours, nearest first.
    fn request_frames(&mut self, max_side: u32) {
        let images = self.vfs.images(self.nav.level);
        let mut jobs: Vec<Job> = Vec::new();

        // Prefetch around what is on screen, not around the selection: the reader is
        // moving through pages, and the selection may be parked elsewhere entirely.
        let here = self.nav.shown().or_else(|| self.nav.current(&self.vfs));
        let pos = here
            .and_then(|h| images.iter().position(|i| *i == h))
            .unwrap_or(0);

        for (i, node) in images.iter().enumerate() {
            let d = i as i64 - pos as i64;
            let ahead = d >= 0;
            let dist = d.unsigned_abs() as usize;
            if ahead && dist > self.cfg.prefetch_ahead {
                continue;
            }
            if !ahead && dist > self.cfg.prefetch_behind {
                continue;
            }
            let key = self.key_for(*node, max_side);
            if self.cache.contains(&key) || self.failed.contains_key(&node.0) {
                continue;
            }
            jobs.push(Job {
                key,
                path: self.vfs.path(*node),
                fit: self.fit_for(max_side),
                // Ahead beats behind at the same distance.
                priority: (dist as u32) * 2 + u32::from(!ahead),
            });
        }

        // Thumbnails come last: a visible grid must never delay the page being read.
        for (i, (node, box_px)) in self.visible_thumbs.clone().iter().enumerate() {
            if !self.vfs.node(*node).is_image() {
                continue;
            }
            let key = self.thumb_key(*node, *box_px);
            if self.cache.contains(&key) || self.failed.contains_key(&node.0) {
                continue;
            }
            let mut tfit = Fit::new(*box_px, *box_px);
            tfit.allow_upscale = false;
            jobs.push(Job {
                key,
                path: self.vfs.path(*node),
                fit: tfit,
                priority: 1000 + i as u32,
            });
        }

        let keys: Vec<Key> = jobs.iter().map(|j| j.key).collect();
        if keys != self.last_submitted {
            self.last_submitted = keys;
            self.pool.submit(jobs);
        }
    }

    fn pump_pool(&mut self, ctx: &egui::Context) {
        let done = self.pool.drain();
        if done.is_empty() {
            return;
        }
        for d in done {
            match d.result {
                Ok(frame) => {
                    self.src_dims.insert(d.key.id, d.src);
                    self.failed.remove(&d.key.id);
                    self.cache.insert(d.key, frame);
                    self.last_timings = Some((d.timings, d.filter));
                }
                Err(e) => {
                    self.failed.insert(d.key.id, e);
                }
            }
        }
        // A finished page means there is something new to draw.
        ctx.request_repaint();
    }

    fn texture_for(&mut self, ctx: &egui::Context, shown: &Shown) -> egui::TextureHandle {
        if let Some((_, t)) = self.textures.iter().find(|(k, _)| *k == shown.key) {
            return t.clone();
        }
        let t0 = Instant::now();
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [shown.frame.w as usize, shown.frame.h as usize],
            &shown.frame.rgba,
        );
        let tex = ctx.load_texture(
            format!("page{}", shown.key.id),
            image,
            egui::TextureOptions {
                magnification: egui::TextureFilter::Linear,
                minification: egui::TextureFilter::Linear,
                ..Default::default()
            },
        );
        self.upload_ms = t0.elapsed().as_secs_f32() * 1000.0;
        self.textures.push((shown.key, tex.clone()));
        if self.textures.len() > MAX_TEXTURES {
            drop(self.textures.remove(0));
        }
        tex
    }

    /// The best frame we have for this page: the exact one, or any other size of the
    /// same page, so a resize or a zoom shows something immediately instead of black.
    fn best_frame(&mut self, node: NodeId, max_side: u32) -> Option<Shown> {
        let want = self.key_for(node, max_side);
        if let Some(frame) = self.cache.get(&want) {
            return Some(Shown { key: want, frame });
        }
        self.cache
            .any_for_id(node.0)
            .map(|(key, frame)| Shown { key, frame })
    }

    // ---- actions --------------------------------------------------------------

    fn dispatch(&mut self, action: Action, ctx: &egui::Context) {
        let was = self.nav.level;
        let outcome = self.nav.apply(&mut self.vfs, action);
        match outcome {
            Outcome::Unhandled(a) => self.app_action(a, ctx),
            Outcome::Quit => self.quit = true,
            Outcome::Armed(next) => {
                let here = self.vfs.node(self.nav.level).name.clone();
                self.toast = Some((
                    format!("End of {here}  →  next: {next}   (press again to continue)"),
                    Instant::now(),
                ));
            }
            Outcome::FolderChanged => {
                self.on_folder_changed();
                let here = self.vfs.node(self.nav.level).name.clone();
                self.toast = Some((format!("▸ {here}"), Instant::now()));
            }
            Outcome::Entered => {
                // Only arriving in a new folder resumes where you left off. Right on
                // a file is Entered too, and resuming there would snatch the page you
                // just asked for straight back off the screen.
                if self.nav.level != was {
                    self.resume_into_level();
                }
                self.on_cursor_moved();
            }
            Outcome::Moved | Outcome::Left => self.on_cursor_moved(),
            Outcome::Blocked => {}
        }
    }

    fn app_action(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::FitCycle => self.set_fit(self.fit.cycle()),
            Action::FitWindow => self.set_fit(FitMode::Window),
            Action::FitWidth => self.set_fit(FitMode::Width),
            Action::FitHeight => self.set_fit(FitMode::Height),
            Action::FitActual => self.set_fit(FitMode::Actual),
            Action::ZoomIn => self.zoom = (self.zoom * 1.25).min(8.0),
            Action::ZoomOut => self.zoom = (self.zoom / 1.25).max(0.1),
            Action::RotateCw => self.rot = (self.rot + 1) % 4,
            Action::RotateCcw => self.rot = (self.rot + 3) % 4,
            // Tab keeps the pane up instead of letting it fade away.
            Action::PinPane => {
                self.overlay_pinned = !self.overlay_pinned;
                self.show_tree = true;
                self.poke_overlay();
            }
            Action::TogglePane => {
                self.show_tree = !self.show_tree;
                self.poke_overlay();
            }
            Action::ToggleHelp => self.show_help = !self.show_help,
            Action::OpenFolder => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_title("Open a comic folder")
                    .pick_folder()
                {
                    self.open_root(dir);
                }
            }
            Action::ToggleHud => self.show_hud = !self.show_hud,
            Action::ToggleFullscreen => {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
            _ => {}
        }
    }

    fn open_root(&mut self, dir: PathBuf) {
        let Ok(mut vfs) = Vfs::new(&dir) else { return };
        vfs.grouping = self.cfg.grouping;
        let root = vfs.root();
        self.nav = Nav::new(&mut vfs, root, self.cfg.end_of_folder);
        self.vfs = vfs;
        self.cache.retain_ids(&[]);
        self.textures.clear();
        self.thumb_tex.clear();
        self.thumb_order.clear();
        self.src_dims.clear();
        self.failed.clear();
        self.last_submitted.clear();
        self.visible_thumbs.clear();
        self.session.last_root = Some(dir);
        self.session_dirty = Some(Instant::now());
        self.tree_scroll_to = Some(0);
    }

    fn set_fit(&mut self, fit: FitMode) {
        self.fit = fit;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }

    fn on_cursor_moved(&mut self) {
        self.poke_overlay();
        self.pan = Vec2::ZERO;
        self.tree_scroll_to = Some(self.nav.cursor);
        self.toast = None;
        self.remember_position();
    }

    fn on_folder_changed(&mut self) {
        self.poke_overlay();
        self.folder_previews.clear();
        self.pan = Vec2::ZERO;
        self.tree_scroll_to = Some(self.nav.cursor);
        // Don't carry the previous chapter's frames around.
        let keep: Vec<u32> = self
            .vfs
            .images(self.nav.level)
            .iter()
            .map(|n| n.0)
            .collect();
        self.cache.retain_ids(&keep);
        self.textures.retain(|(k, _)| keep.contains(&k.id));
        self.thumb_tex.clear();
        self.thumb_order.clear();
        self.failed.clear();
        self.remember_position();
    }

    /// Entering a folder on purpose returns you to the page you left in it. Walking
    /// into it from the previous folder starts at page one, which is what reading on.
    fn resume_into_level(&mut self) {
        if self.nav.mode != Mode::Browse {
            return;
        }
        let dir = self.vfs.path(self.nav.level);
        let Some(name) = self.session.recall(&dir).map(str::to_owned) else {
            return;
        };
        if let Some(pos) = self
            .vfs
            .children(self.nav.level)
            .iter()
            .position(|c| self.vfs.node(*c).name == name)
        {
            self.nav.cursor = pos;
            // Put the page you left back on screen, not just under the cursor.
            let node = self.vfs.children(self.nav.level)[pos];
            if self.vfs.node(node).is_image() {
                self.nav.shown = Some(node);
            }
        }
    }

    fn remember_position(&mut self) {
        if let Some(node) = self.nav.shown().or_else(|| self.nav.current(&self.vfs)) {
            let name = self.vfs.node(node).name.clone();
            let dir = self.vfs.path(self.nav.level);
            self.session.remember(&dir, &name);
            self.session_dirty.get_or_insert_with(Instant::now);
        }
    }

    fn flush_session(&mut self, force: bool) {
        let due = self
            .session_dirty
            .map(|t| force || t.elapsed() > Duration::from_secs(1))
            .unwrap_or(false);
        if due {
            let _ = self.session.save(&self.config_dir);
            self.session_dirty = None;
        }
    }

    // ---- drawing --------------------------------------------------------------

    // ---- side pane ------------------------------------------------------------

    /// Selection ring and "this is on screen" fill are drawn separately, because
    /// they genuinely are two different things here.
    fn draw_marks(&self, ui: &egui::Ui, rect: Rect, selected: bool, shown: bool) {
        if shown {
            ui.painter()
                .rect_filled(rect, 5.0, Color32::from_rgb(38, 79, 120));
        }
        if selected {
            ui.painter().rect(
                rect,
                5.0,
                Color32::TRANSPARENT,
                Stroke::new(1.6, Color32::from_rgb(150, 192, 245)),
                egui::StrokeKind::Inside,
            );
        }
    }

    fn poke_overlay(&mut self) {
        self.overlay_until = Instant::now() + Duration::from_secs_f32(OVERLAY_SECS);
    }

    /// The pane is for finding things, not for looking at them: it shows itself while
    /// you are moving around with the arrows and gets out of the way once you stop.
    fn overlay_alpha(&self) -> f32 {
        if self.overlay_pinned {
            return 1.0;
        }
        let left = self
            .overlay_until
            .saturating_duration_since(Instant::now())
            .as_secs_f32();
        (left / FADE_SECS).clamp(0.0, 1.0)
    }

    /// Up to the first four pages inside a folder, for its 2×2 preview tile.
    fn folder_preview(&mut self, dir: NodeId) -> Vec<NodeId> {
        if let Some(v) = self.folder_previews.get(&dir) {
            return v.clone();
        }
        let _ = self.vfs.ensure_listed(dir);
        let v: Vec<NodeId> = self
            .vfs
            .children(dir)
            .iter()
            .copied()
            .filter(|c| self.vfs.node(*c).is_image())
            .take(4)
            .collect();
        self.folder_previews.insert(dir, v.clone());
        v
    }

    fn draw_overlay(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let alpha = self.overlay_alpha();
        if alpha <= 0.01 {
            self.visible_thumbs.clear();
            self.overlay_rect = None;
            return;
        }
        let ctx = ui.ctx().clone();
        let side = self.cfg.thumb_px;
        // Two columns of cells, plus room for the scrollbar.
        let thumbs_w = (side + CELL_PAD * 2.0) * 2.0 + 14.0;
        let size = vec2(
            MARGIN * 2.0 + thumbs_w + GUTTER + LIST_W,
            (rect.height() - 16.0).max(140.0),
        );
        // Both halves follow the cursor, so the request has to outlive the first one
        // to read it.
        let scroll_to = self.tree_scroll_to.take();

        // The pointer resting on the pane holds it open, which also means a faded
        // pane is never under the pointer -- so it can never swallow a click meant
        // for the image beneath it.
        let at = rect.min + vec2(8.0, 8.0);
        let area = Rect::from_min_size(at, size);
        if ctx.pointer_latest_pos().is_some_and(|p| area.contains(p)) {
            self.poke_overlay();
            ctx.request_repaint();
        }
        self.overlay_rect = Some(area);

        egui::Area::new(egui::Id::unique("pane-overlay"))
            // Middle, not Foreground: a menu opened from the toolbar has to come out
            // on top of the pane, not behind it.
            .order(egui::Order::Middle)
            .fixed_pos(at)
            .show(&ctx, |ui| {
                ui.set_opacity(alpha);
                // Pinned to an exact size. An auto-sizing Area reports an unbounded
                // height and width, and a scroll area asked to lay out rows in
                // unbounded space collapses to a single row -- which is precisely
                // what it did.
                ui.set_min_size(size);
                ui.set_max_size(size);
                egui::Frame::NONE
                    .fill(Color32::from_black_alpha(210))
                    .show(ui, |ui| {
                        let full = ui.max_rect();
                        let inner = full.shrink(MARGIN);
                        let grid = Rect::from_min_size(inner.min, vec2(thumbs_w, inner.height()));
                        let list = Rect::from_min_size(
                            pos2(grid.right() + GUTTER, inner.top()),
                            vec2(LIST_W, inner.height()),
                        );
                        let mut gu = ui.new_child(egui::UiBuilder::new().max_rect(grid));
                        self.draw_thumbs(&mut gu, scroll_to);
                        let mut lu = ui.new_child(egui::UiBuilder::new().max_rect(list));
                        self.draw_list(&mut lu, scroll_to);
                        ui.painter().vline(
                            grid.right() + GUTTER / 2.0,
                            inner.y_range(),
                            egui::Stroke::new(1.0, Color32::from_white_alpha(26)),
                        );
                        ui.advance_cursor_after_rect(full);
                    });
            });

        if alpha < 1.0 {
            ctx.request_repaint();
        }
    }

    /// One line, ellipsised, breaking anywhere -- Japanese filenames have no spaces
    /// to break at, and a name wrapped onto a second line would be clipped in half.
    fn one_line(
        ui: &egui::Ui,
        text: String,
        pt: f32,
        colour: Color32,
        width: f32,
        align: egui::Align,
    ) -> std::sync::Arc<egui::Galley> {
        let mut job =
            egui::text::LayoutJob::simple(text, egui::FontId::proportional(pt), colour, width);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        job.halign = align;
        ui.painter().layout_job(job)
    }

    fn draw_list(&mut self, ui: &mut egui::Ui, scroll_to: Option<usize>) {
        let items = self.vfs.children(self.nav.level).to_vec();
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("list")
            .auto_shrink([false, false]);
        if let Some(row) = scroll_to {
            let want = (row as f32 * ROW_H) - ui.available_height() / 2.0 + ROW_H / 2.0;
            scroll = scroll.vertical_scroll_offset(want.max(0.0));
        }
        let shown = self.nav.shown();
        let cursor = self.nav.cursor;
        let mut clicked = None;
        let mut opened = false;
        let mut rows = 0usize;

        scroll.show_rows(ui, ROW_H, items.len(), |ui, range| {
            ui.set_width(ui.available_width());
            for i in range {
                rows += 1;
                let node = items[i];
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), egui::Sense::click());
                self.draw_marks(ui, rect, i == cursor, Some(node) == shown);
                if resp.hovered() && i != cursor {
                    ui.painter()
                        .rect_filled(rect, 3.0, Color32::from_white_alpha(12));
                }
                let n = self.vfs.node(node);
                let (icon, colour) = if n.is_dir() {
                    ("▸", Color32::from_rgb(230, 206, 140))
                } else {
                    ("▪", Color32::from_gray(206))
                };
                let galley = Self::one_line(
                    ui,
                    format!("{icon} {}", n.name),
                    11.0,
                    colour,
                    rect.width() - 8.0,
                    egui::Align::LEFT,
                );
                let y = rect.center().y - galley.size().y / 2.0;
                ui.painter().with_clip_rect(rect).galley(
                    pos2(rect.left() + 5.0, y),
                    galley,
                    colour,
                );
                if resp.clicked() {
                    clicked = Some(i);
                }
                if resp.double_clicked() {
                    clicked = Some(i);
                    opened = true;
                }
            }
        });
        self.pane_rows = rows;
        self.after_pane_click(clicked, opened);
    }

    fn draw_thumbs(&mut self, ui: &mut egui::Ui, scroll_to: Option<usize>) {
        let items = self.vfs.children(self.nav.level).to_vec();
        let dpr = ui.ctx().pixels_per_point();
        self.last_dpr = dpr;
        let side = self.cfg.thumb_px;
        let box_px = ((side * dpr) as u32).max(32);
        // A folder shows four pages at a quarter of the area, so they need their own
        // (smaller, cheaper) decode.
        let tile_px = ((side * dpr / 2.0) as u32).max(16);
        let cell = vec2(side + CELL_PAD * 2.0, side + LABEL_H + CELL_PAD * 2.0);
        let cols = ((ui.available_width() / cell.x).floor() as usize).max(1);
        let rows = items.len().div_ceil(cols);
        self.thumb_cols = cols;

        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("thumbs")
            .auto_shrink([false, false]);
        if let Some(row) = scroll_to {
            let want = (row / cols) as f32 * cell.y - ui.available_height() / 2.0 + cell.y / 2.0;
            scroll = scroll.vertical_scroll_offset(want.max(0.0));
        }

        let shown = self.nav.shown();
        let cursor = self.nav.cursor;
        let mut visible: Vec<(NodeId, u32)> = Vec::new();
        let mut clicked = None;
        let mut opened = false;
        let mut cells: Vec<Rect> = Vec::new();
        let mut label_h = 0.0f32;

        scroll.show_rows(ui, cell.y, rows, |ui, range| {
            ui.set_width(ui.available_width());
            for row in range {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for c in 0..cols {
                        let i = row * cols + c;
                        let Some(node) = items.get(i).copied() else {
                            break;
                        };
                        let (rect, resp) = ui.allocate_exact_size(cell, egui::Sense::click());
                        cells.push(rect);
                        self.draw_marks(ui, rect.shrink(1.5), i == cursor, Some(node) == shown);

                        let b = Rect::from_min_size(
                            rect.min + vec2(CELL_PAD, CELL_PAD),
                            vec2(side, side),
                        );
                        if self.vfs.node(node).is_dir() {
                            let kids = self.folder_preview(node);
                            if kids.is_empty() {
                                draw_folder_glyph(ui, b);
                            } else {
                                // Four pages in a 2x2, which says far more about a
                                // folder than its name does.
                                let g = 2.0;
                                let t = (b.width() - g) / 2.0;
                                for (k, kid) in kids.iter().enumerate().take(4) {
                                    let slot = Rect::from_min_size(
                                        pos2(
                                            b.left() + (k % 2) as f32 * (t + g),
                                            b.top() + (k / 2) as f32 * (t + g),
                                        ),
                                        vec2(t, t),
                                    );
                                    visible.push((*kid, tile_px));
                                    draw_tile(
                                        ui,
                                        slot,
                                        self.thumb_texture(ui.ctx(), *kid, tile_px),
                                    );
                                }
                            }
                        } else {
                            visible.push((node, box_px));
                            draw_tile(ui, b, self.thumb_texture(ui.ctx(), node, box_px));
                        }

                        let galley = Self::one_line(
                            ui,
                            self.vfs.node(node).name.clone(),
                            9.0,
                            Color32::from_gray(200),
                            cell.x - 6.0,
                            egui::Align::Center,
                        );
                        label_h = label_h.max(galley.size().y);
                        ui.painter().galley(
                            pos2(rect.center().x, b.bottom() + 2.0),
                            galley,
                            Color32::from_gray(200),
                        );

                        if resp.clicked() {
                            clicked = Some(i);
                        }
                        if resp.double_clicked() {
                            clicked = Some(i);
                            opened = true;
                        }
                    }
                });
            }
        });

        self.visible_thumbs = visible;
        self.pane_cells = cells;
        self.pane_label_h = label_h;
        self.after_pane_click(clicked, opened);
    }

    fn after_pane_click(&mut self, clicked: Option<usize>, opened: bool) {
        if let Some(i) = clicked {
            self.nav.cursor = i;
            self.nav.focus(Mode::Browse);
            self.poke_overlay();
        }
        // A single click selects; it takes a double click (or Right) to display.
        if opened {
            self.pending.push(Action::NavEnter);
        }
    }

    // ---- menu bar and toolbar ---------------------------------------------------

    fn tool(&mut self, ui: &mut egui::Ui, label: &str, action: Action, tip: &str) {
        let scope = self.scope();
        let chords = self.keymap.chords_for(scope, action);
        let hint = if chords.is_empty() {
            tip.to_string()
        } else {
            format!("{tip}   [{}]", chords.join(" / "))
        };
        if ui
            .add(egui::Button::new(RichText::new(label).size(13.0)).min_size(vec2(26.0, 22.0)))
            .on_hover_text(hint)
            .clicked()
        {
            self.pending.push(action);
        }
    }

    fn menu_item(&mut self, ui: &mut egui::Ui, label: &str, action: Action) {
        let scope = self.scope();
        let chords = self.keymap.chords_for(scope, action);
        let text = if chords.is_empty() {
            label.to_string()
        } else {
            format!("{label}\t{}", chords[0])
        };
        if ui.button(text).clicked() {
            self.pending.push(action);
        }
    }

    fn draw_topbar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            egui::menu::MenuButton::new("File").ui(ui, |ui| {
                self.menu_item(ui, "Open folder…", Action::OpenFolder);
                self.menu_item(ui, "Refresh", Action::NavRefresh);
                ui.separator();
                if ui.button("Open config folder").clicked() {
                    open_externally(&self.config_dir);
                }
                if ui.button("Reveal current page").clicked()
                    && let Some(n) = self.nav.shown()
                {
                    reveal(&self.vfs.path(n));
                }
                ui.separator();
                self.menu_item(ui, "Quit", Action::Quit);
            });
            egui::menu::MenuButton::new("View").ui(ui, |ui| {
                self.menu_item(ui, "Fit window", Action::FitWindow);
                self.menu_item(ui, "Fit width", Action::FitWidth);
                self.menu_item(ui, "Fit height", Action::FitHeight);
                self.menu_item(ui, "Actual size", Action::FitActual);
                ui.separator();
                self.menu_item(ui, "Rotate clockwise", Action::RotateCw);
                self.menu_item(ui, "Rotate anticlockwise", Action::RotateCcw);
                ui.separator();
                self.menu_item(ui, "Keep the pane up", Action::PinPane);
                self.menu_item(ui, "Show the pane", Action::TogglePane);
                self.menu_item(ui, "Timings overlay", Action::ToggleHud);
                self.menu_item(ui, "Full screen", Action::ToggleFullscreen);
            });
            egui::menu::MenuButton::new("Go").ui(ui, |ui| {
                self.menu_item(ui, "Next page", Action::PageNext);
                self.menu_item(ui, "Previous page", Action::PagePrev);
                ui.separator();
                self.menu_item(ui, "First page", Action::PageFirst);
                self.menu_item(ui, "Last page", Action::PageLast);
                ui.separator();
                self.menu_item(ui, "Next folder", Action::FolderNext);
                self.menu_item(ui, "Previous folder", Action::FolderPrev);
                self.menu_item(ui, "Up one level", Action::NavUp);
            });
            egui::menu::MenuButton::new("Help").ui(ui, |ui| {
                self.menu_item(ui, "Keyboard shortcuts", Action::ToggleHelp);
            });
        });

        ui.separator();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            self.tool(ui, "☰", Action::TogglePane, "Show the pane");
            self.tool(ui, "📌", Action::PinPane, "Keep the pane up");
            ui.separator();
            self.tool(ui, "⏮", Action::PageFirst, "First page");
            self.tool(ui, "◀", Action::PagePrev, "Previous page");
            self.tool(ui, "▶", Action::PageNext, "Next page");
            self.tool(ui, "⏭", Action::PageLast, "Last page");
            ui.separator();
            self.tool(ui, "↰", Action::FolderPrev, "Previous folder");
            self.tool(ui, "↱", Action::FolderNext, "Next folder");
            self.tool(ui, "↑", Action::NavUp, "Up one level");
            ui.separator();
            self.tool(ui, "⛶", Action::FitWindow, "Fit window");
            self.tool(ui, "↔", Action::FitWidth, "Fit width");
            self.tool(ui, "1:1", Action::FitActual, "Actual size");
            self.tool(ui, "＋", Action::ZoomIn, "Zoom in");
            self.tool(ui, "－", Action::ZoomOut, "Zoom out");
            self.tool(ui, "↻", Action::RotateCw, "Rotate");
            ui.separator();
            self.tool(ui, "⟳", Action::NavRefresh, "Reload this folder");
            self.tool(ui, "?", Action::ToggleHelp, "Keyboard shortcuts");
        });
    }

    fn draw_help(&mut self, ctx: &egui::Context) {
        if !self.show_help {
            return;
        }
        let mut open = true;
        egui::Window::new("Keyboard shortcuts")
            .open(&mut open)
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!(
                        "Edit {} to change any of these.",
                        self.config_dir.join("keymap.toml").display()
                    ))
                    .size(11.5)
                    .color(Color32::from_gray(160)),
                );
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .max_height(460.0)
                    .show(ui, |ui| {
                        for (title, scope) in [
                            ("Side pane", Scope::Browse),
                            ("Viewer", Scope::View),
                            ("Anywhere", Scope::Global),
                        ] {
                            ui.heading(RichText::new(title).size(14.0));
                            egui::Grid::new(title)
                                .num_columns(2)
                                .striped(true)
                                .show(ui, |ui| {
                                    for (chord, action) in self.keymap.bindings(scope) {
                                        ui.label(RichText::new(chord).monospace());
                                        ui.label(action);
                                        ui.end_row();
                                    }
                                });
                            ui.add_space(8.0);
                        }
                    });
            });
        self.show_help = open;
    }

    fn draw_viewer(&mut self, ui: &mut egui::Ui, max_side: u32) {
        let rect = ui.available_rect_before_wrap();
        let dpr = ui.ctx().pixels_per_point();
        self.last_dpr = dpr;
        self.viewer_px = (
            (rect.width() * dpr).max(1.0) as u32,
            (rect.height() * dpr).max(1.0) as u32,
        );
        ui.painter().rect_filled(rect, 0.0, Color32::from_gray(16));

        let Some(node) = self.nav.shown() else {
            let hint = match self.nav.current(&self.vfs) {
                Some(n) if self.vfs.node(n).is_dir() => {
                    format!(
                        "{}\n\npress Right to open the folder",
                        self.vfs.node(n).name
                    )
                }
                Some(n) => format!("{}\n\npress Right to show it", self.vfs.node(n).name),
                None => "empty folder".into(),
            };
            self.centre_text(ui, rect, &hint);
            return;
        };
        if let Some(err) = self.failed.get(&node.0) {
            let err = err.clone();
            self.centre_text(ui, rect, &format!("cannot show this page\n{err}"));
            return;
        }

        let Some(shown) = self.best_frame(node, max_side) else {
            self.centre_text(ui, rect, "decoding…");
            ui.ctx().request_repaint_after(Duration::from_millis(50));
            return;
        };
        let tex = self.texture_for(ui.ctx(), &shown);

        // The display size comes from the fit mode and the source aspect, not from the
        // frame we happen to hold, so a stale frame still lands in the right place.
        let (sw, sh) = self
            .src_dims
            .get(&node.0)
            .copied()
            .unwrap_or((shown.frame.w, shown.frame.h));
        let aspect = sw as f32 / sh.max(1) as f32;
        let avail = rect.size();
        let base = match self.fit {
            FitMode::Window => {
                let s = (avail.x / aspect / avail.y).min(1.0);
                vec2(avail.y * aspect * s, avail.y * s).min(vec2(avail.x, avail.y))
            }
            FitMode::Width => vec2(avail.x, avail.x / aspect),
            FitMode::Height => vec2(avail.y * aspect, avail.y),
            FitMode::Actual => vec2(sw as f32 / dpr, sh as f32 / dpr),
        };
        let size = base * self.zoom;

        // Pan only has meaning where the page overflows.
        let slack = ((size - avail) / 2.0).max(Vec2::ZERO);
        self.pan = self.pan.clamp(-slack, slack);
        let image_rect = Rect::from_center_size(rect.center() + self.pan, size);

        let resp = ui.allocate_rect(rect, egui::Sense::click_and_drag());
        if resp.dragged() {
            self.pan += resp.drag_delta();
        }
        // Focus follows the click: in the viewer the arrows turn pages, in the pane
        // they pick files.
        if resp.clicked() {
            self.nav.focus(Mode::View);
        }

        ui.painter().with_clip_rect(rect).image(
            tex.id(),
            image_rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    fn centre_text(&self, ui: &egui::Ui, rect: Rect, text: &str) {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(14.0),
            Color32::from_gray(140),
        );
    }

    /// Region 1 of the reference layout: where you are on top, what you are looking
    /// at underneath.
    fn status_lines(&self) -> (String, String) {
        let here = self.nav.shown().or_else(|| self.nav.current(&self.vfs));
        let top = match here {
            Some(n) => self.vfs.path(n).display().to_string(),
            None => self.nav.breadcrumb(&self.vfs).join(" / "),
        };

        let mut parts: Vec<String> = vec![];
        if let Some((p, n)) = self.nav.page_position(&self.vfs) {
            parts.push(format!("page {p}/{n}"));
        }
        if let Some(node) = self.nav.shown() {
            let n = self.vfs.node(node);
            if let Some((w, h)) = self.src_dims.get(&node.0) {
                parts.push(format!("{w}×{h}"));
            }
            parts.push(format!("{:.0} KB", n.size as f64 / 1024.0));
        }
        parts.push(self.fit.label().into());
        if self.zoom != 1.0 {
            parts.push(format!("{:.0}%", self.zoom * 100.0));
        }
        if self.rot != 0 {
            parts.push(format!("{}°", self.rot as u32 * 90));
        }
        let sel = self
            .nav
            .current(&self.vfs)
            .map(|n| self.vfs.node(n).name.clone())
            .unwrap_or_default();
        if self.nav.shown().map(|n| self.vfs.node(n).name.clone()) != Some(sel.clone())
            && !sel.is_empty()
        {
            parts.push(format!("selected: {sel}"));
        }
        (top, parts.join("   ·   "))
    }

    fn draw_toast(&self, ui: &egui::Ui, rect: Rect) {
        let Some((text, at)) = &self.toast else {
            return;
        };
        let age = at.elapsed().as_secs_f32();
        if age > TOAST_SECS {
            return;
        }
        let alpha = ((TOAST_SECS - age) / 0.6).clamp(0.0, 1.0);
        let font = egui::FontId::proportional(14.0);
        let galley = ui.painter().layout_no_wrap(
            text.clone(),
            font,
            Color32::from_white_alpha((235.0 * alpha) as u8),
        );
        let pad = vec2(14.0, 9.0);
        let box_rect = Rect::from_center_size(
            pos2(rect.center().x, rect.bottom() - 54.0),
            galley.size() + pad * 2.0,
        );
        ui.painter().rect(
            box_rect,
            8.0,
            Color32::from_black_alpha((215.0 * alpha) as u8),
            Stroke::new(1.0, Color32::from_white_alpha((40.0 * alpha) as u8)),
            egui::StrokeKind::Inside,
        );
        ui.painter()
            .galley(box_rect.min + pad, galley, Color32::WHITE);
        ui.ctx().request_repaint_after(Duration::from_millis(80));
    }

    fn draw_hud(&self, ui: &egui::Ui, rect: Rect) {
        if !self.show_hud {
            return;
        }
        let (t, filter) = match &self.last_timings {
            Some((t, f)) => (*t, *f),
            None => (Timings::default(), "-"),
        };
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let text = format!(
            "decode {:.1}  resize {:.1}  upload {:.1}  = {:.1} ms   filter {}\n\
             cache {:.0}/{:.0} MiB in {} frames   {} workers, {} queued",
            ms(t.decode),
            ms(t.resize),
            self.upload_ms,
            ms(t.total()) + self.upload_ms as f64,
            filter,
            self.cache.bytes() as f64 / 1048576.0,
            self.cache.budget() as f64 / 1048576.0,
            self.cache.len(),
            self.pool.workers(),
            self.pool.pending(),
        );
        let galley = ui.painter().layout_no_wrap(
            text,
            egui::FontId::monospace(11.0),
            Color32::from_gray(225),
        );
        let pad = vec2(8.0, 6.0);
        let box_rect = Rect::from_min_size(
            pos2(rect.left() + 8.0, rect.top() + 8.0),
            galley.size() + pad * 2.0,
        );
        ui.painter()
            .rect_filled(box_rect, 5.0, Color32::from_black_alpha(190));
        ui.painter()
            .galley(box_rect.min + pad, galley, Color32::WHITE);
    }
}

impl App {
    /// Everything the frame does before drawing. Separate from the `eframe::App`
    /// method so a test can drive it with a plain `egui::Context` and no window.
    pub fn handle_input(&mut self, ctx: &egui::Context) {
        self.nav.tick();
        let max_side = ctx.input(|i| i.max_texture_side).max(2048) as u32;

        let scope = match self.nav.mode {
            Mode::Browse => Scope::Browse,
            Mode::View => Scope::View,
        };

        let (events, dropped) = ctx.input(|i| (i.events.clone(), i.raw.dropped_files.clone()));

        let scroll: f32 = events
            .iter()
            .filter_map(|e| match e {
                egui::Event::MouseWheel { unit, delta, .. } => Some(match unit {
                    egui::MouseWheelUnit::Point => delta.y,
                    egui::MouseWheelUnit::Line => delta.y * 24.0,
                    egui::MouseWheelUnit::Page => delta.y * 240.0,
                }),
                _ => None,
            })
            .sum();

        for ev in &events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = ev
                && let Some(action) = self.keymap.lookup(scope, &chord_of(*key, *modifiers))
            {
                self.dispatch(action, ctx);
            }
        }

        let over_pane = ctx
            .pointer_latest_pos()
            .zip(self.overlay_rect)
            .map(|(p, r)| r.contains(p))
            .unwrap_or(false);
        if !over_pane {
            if scroll != 0.0 {
                // Reversing direction, or coming back after a pause, starts a new
                // gesture rather than cancelling out or banking on the old one.
                let stale = self
                    .last_scroll
                    .map(|t| t.elapsed() > WHEEL_GESTURE_GAP)
                    .unwrap_or(true);
                if stale || scroll.signum() != self.scroll_accum.signum() {
                    self.scroll_accum = 0.0;
                }
                self.scroll_accum += scroll;
                self.last_scroll = Some(Instant::now());
            }
            let ready = self
                .last_wheel
                .map(|t| t.elapsed() >= WHEEL_COOLDOWN)
                .unwrap_or(true);
            if ready && self.scroll_accum.abs() >= WHEEL_STEP {
                let action = if self.scroll_accum < 0.0 {
                    Action::PageNext
                } else {
                    Action::PagePrev
                };
                self.scroll_accum = 0.0;
                self.last_wheel = Some(Instant::now());
                self.dispatch(action, ctx);
            }
        } else {
            self.scroll_accum = 0.0;
        }

        if let Some(f) = dropped.first() {
            let path = f.path();
            let dir = if path.is_dir() {
                path.to_path_buf()
            } else {
                path.parent()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| path.to_path_buf())
            };
            if let Ok(mut vfs) = Vfs::new(&dir) {
                vfs.grouping = self.cfg.grouping;
                let root = vfs.root();
                self.nav = Nav::new(&mut vfs, root, self.cfg.end_of_folder);
                self.vfs = vfs;
                self.cache.retain_ids(&[]);
                self.textures.clear();
                self.src_dims.clear();
                self.failed.clear();
                self.last_submitted.clear();
                self.session.last_root = Some(dir);
                self.session_dirty = Some(Instant::now());
                self.tree_scroll_to = Some(0);
            }
        }

        // Remember the window size (tolerance avoids marking dirty on float jitter).
        if let Some(r) = ctx.input(|i| i.viewport().inner_rect) {
            let size = [r.width(), r.height()];
            let changed = self
                .session
                .window
                .map(|w| (w[0] - size[0]).abs() > 1.0 || (w[1] - size[1]).abs() > 1.0)
                .unwrap_or(true);
            if changed {
                self.session.window = Some(size);
                self.session_dirty.get_or_insert_with(Instant::now);
            }
        }

        self.request_frames(max_side);
        self.pump_pool(ctx);
        // egui only draws when something asks it to. Work in flight is such a
        // reason: without this the pane sits blank until the mouse is moved.
        if self.pool.pending() > 0 {
            ctx.request_repaint();
        }
        self.flush_session(false);

        if self.quit {
            self.flush_session(true);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// The whole window, drawn into the given `Ui`.
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let max_side = ui.ctx().input(|i| i.max_texture_side).max(2048) as u32;

        // egui 0.38 merged SidePanel and TopBottomPanel into one `Panel`.
        if self.show_toolbar {
            egui::Panel::top("topbar").show(ui, |ui| self.draw_topbar(ui));
        }

        egui::Panel::bottom("status")
            .exact_size(42.0)
            .show(ui, |ui| {
                let (top, detail) = self.status_lines();
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(top).size(11.0).color(Color32::from_gray(140)),
                        )
                        .truncate(),
                    );
                });
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(detail)
                                .size(11.5)
                                .color(Color32::from_gray(200)),
                        )
                        .truncate(),
                    );
                });
            });

        if !self.startup_notes.is_empty() {
            egui::Panel::top("notes").show(ui, |ui| {
                for n in &self.startup_notes {
                    ui.label(
                        RichText::new(n)
                            .size(11.5)
                            .color(Color32::from_rgb(230, 180, 110)),
                    );
                }
                if ui.small_button("dismiss").clicked() {
                    self.startup_notes.clear();
                }
            });
        }

        let rect = ui.available_rect_before_wrap();
        self.draw_viewer(ui, max_side);
        if self.show_tree {
            self.draw_overlay(ui, rect);
        } else {
            self.visible_thumbs.clear();
        }
        self.draw_hud(ui, rect);
        self.draw_toast(ui, rect);

        let ctx = ui.ctx().clone();
        self.draw_help(&ctx);
        for action in std::mem::take(&mut self.pending) {
            self.dispatch(action, &ctx);
        }
    }

    pub fn wants_quit(&self) -> bool {
        self.quit
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.handle_input(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        self.flush_session(true);
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

/// Drives the real VFS, navigation and decode pool with no window, so the whole
/// chain can be checked from a terminal instead of by eye.
pub fn selftest(root: PathBuf, pace: Duration) -> anyhow::Result<()> {
    use oh_core::nav::Mode as NavMode;

    let cfg = Config::default();
    let mut vfs = Vfs::new(&root)?;
    vfs.grouping = cfg.grouping;
    let root_id = vfs.root();
    let mut nav = Nav::new(&mut vfs, root_id, cfg.end_of_folder);
    let pool = Pool::new(cfg.workers_resolved());
    let mut cache = FrameCache::new(cfg.cache_mb * 1024 * 1024);

    let fit = {
        let mut f = Fit::new(1520, 2000);
        f.allow_upscale = false;
        f
    };
    let key_of = |n: NodeId| Key {
        id: n.0,
        bucket: bucket_for(1520, 2000),
        rot: 0,
    };

    println!(
        "pace: {} ms between pages{}",
        pace.as_millis(),
        if pace.is_zero() {
            "  (worst case: a reader as fast as the decoder)"
        } else {
            ""
        }
    );
    let dirs = vfs
        .children(root_id)
        .iter()
        .filter(|c| vfs.node(**c).is_dir())
        .count();
    let imgs = vfs.images(root_id).len();
    println!("root: {} folders, {imgs} images", dirs);

    // Walk into the first folder that has pages, exactly as Right would.
    while nav.mode == NavMode::Browse {
        let Some(node) = nav.current(&vfs) else { break };
        if vfs.node(node).is_dir() && !vfs.has_images(node) {
            if nav.apply(&mut vfs, Action::NavNext) == Outcome::Blocked {
                break;
            }
            continue;
        }
        nav.apply(&mut vfs, Action::NavEnter);
        if vfs.node(nav.level).is_dir() && nav.mode == NavMode::Browse {
            break;
        }
    }
    println!("entered: {}", nav.breadcrumb(&vfs).join(" / "));

    let mut shown = 0usize;
    let mut hits = 0usize;
    let mut jumps = 0usize;
    let mut armed = 0usize;
    let mut waits: Vec<Duration> = vec![];
    let mut failures: Vec<String> = vec![];

    for _ in 0..240 {
        // Collect finished work before asking what is cached, or every prefetched
        // page looks like a miss and the hit rate is a lie.
        for d in pool.drain() {
            match d.result {
                Ok(f) => cache.insert(d.key, f),
                Err(e) => failures.push(e),
            }
        }
        let Some(node) = nav.current(&vfs) else { break };
        if !vfs.node(node).is_image() {
            if nav.apply(&mut vfs, Action::PageNext) == Outcome::Blocked {
                break;
            }
            continue;
        }

        // Keep the prefetch window full every iteration, which is what the app does
        // every frame. Submitting only on a miss never gets ahead of the reader.
        let key = key_of(node);
        let images = vfs.images(nav.level);
        let pos = images.iter().position(|i| *i == node).unwrap_or(0);
        let jobs: Vec<Job> = images
            .iter()
            .enumerate()
            .filter(|(i, _)| {
                if *i >= pos {
                    i - pos <= cfg.prefetch_ahead
                } else {
                    pos - i <= cfg.prefetch_behind
                }
            })
            .filter(|(_, n)| !cache.contains(&key_of(**n)))
            .map(|(i, n)| Job {
                key: key_of(*n),
                path: vfs.path(*n),
                fit,
                priority: i.abs_diff(pos) as u32 * 2 + u32::from(i < pos),
            })
            .collect();
        if !jobs.is_empty() {
            pool.submit(jobs);
        }

        if cache.contains(&key) {
            hits += 1;
        } else {
            let start = Instant::now();
            while !cache.contains(&key) && start.elapsed() < Duration::from_secs(20) {
                for d in pool.drain() {
                    match d.result {
                        Ok(f) => cache.insert(d.key, f),
                        Err(e) => failures.push(format!("{}: {e}", vfs.node(node).name)),
                    }
                }
                if !cache.contains(&key) {
                    std::thread::yield_now();
                }
            }
            if !cache.contains(&key) {
                failures.push(format!("{}: never decoded", vfs.node(node).name));
                break;
            }
            waits.push(start.elapsed());
        }
        shown += 1;
        if !pace.is_zero() {
            // A human turning pages gives the prefetcher room; this is the steady
            // state that actually matters.
            std::thread::sleep(pace);
        }

        match nav.apply(&mut vfs, Action::PageNext) {
            Outcome::Armed(next) => {
                armed += 1;
                println!("  end of {} -> next: {next}", vfs.node(nav.level).name);
                if nav.apply(&mut vfs, Action::PageNext) == Outcome::FolderChanged {
                    jumps += 1;
                    let keep: Vec<u32> = vfs.images(nav.level).iter().map(|n| n.0).collect();
                    cache.retain_ids(&keep);
                    println!("  -> {}", nav.breadcrumb(&vfs).join(" / "));
                }
            }
            Outcome::Blocked => break,
            _ => {}
        }
    }

    waits.sort();
    let p = |q: f64| {
        waits
            .get(((waits.len().max(1) - 1) as f64 * q) as usize)
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(0.0)
    };
    println!("\npages shown      {shown}");
    println!(
        "cache hits       {hits} ({:.0}%)",
        100.0 * hits as f64 / shown.max(1) as f64
    );
    println!(
        "waited for       {} pages: p50 {:.1} ms, p95 {:.1} ms",
        waits.len(),
        p(0.5),
        p(0.95)
    );
    println!("folder prompts   {armed}");
    println!("folder jumps     {jumps}");
    println!(
        "cache            {:.0}/{:.0} MiB in {} frames",
        cache.bytes() as f64 / 1048576.0,
        cache.budget() as f64 / 1048576.0,
        cache.len()
    );
    if failures.is_empty() {
        println!("\n[PASS] {shown} pages, {jumps} folder jumps, no failures");
        Ok(())
    } else {
        for f in &failures {
            println!("  FAIL {f}");
        }
        anyhow::bail!("{} page(s) failed", failures.len())
    }
}
