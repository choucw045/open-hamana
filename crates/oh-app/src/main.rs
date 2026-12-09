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

const ROW_H: f32 = 22.0;
const TOAST_SECS: f32 = 3.0;
const MAX_TEXTURES: usize = 8;
/// Scroll units that make one page turn. A trackpad flick arrives as a long tail of
/// small deltas, so without an accumulator and a cooldown one flick throws ten pages.
const WHEEL_STEP: f32 = 40.0;
const WHEEL_COOLDOWN: Duration = Duration::from_millis(90);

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

    fit: FitMode,
    zoom: f32,
    pan: Vec2,
    rot: u8,
    show_tree: bool,
    show_hud: bool,

    viewer_px: (u32, u32),
    tree_scroll_to: Option<usize>,
    toast: Option<(String, Instant)>,
    startup_notes: Vec<String>,
    last_timings: Option<(Timings, &'static str)>,
    upload_ms: f32,
    session_dirty: Option<Instant>,
    scroll_accum: f32,
    last_wheel: Option<Instant>,
    quit: bool,
}

impl App {
    fn new(root: PathBuf) -> anyhow::Result<Self> {
        let config_dir = config::config_dir();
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
        }

        let cfg = loaded.config;
        Ok(Self {
            pool: Pool::new(cfg.workers_resolved()),
            cache: FrameCache::new(cfg.cache_mb * 1024 * 1024),
            textures: Vec::new(),
            src_dims: HashMap::new(),
            failed: HashMap::new(),
            last_submitted: Vec::new(),
            fit: cfg.fit,
            zoom: 1.0,
            pan: Vec2::ZERO,
            rot: 0,
            show_tree: cfg.show_tree,
            show_hud: cfg.show_hud,
            viewer_px: (1200, 1600),
            tree_scroll_to: Some(nav.cursor),
            toast: None,
            startup_notes: loaded.warnings,
            last_timings: None,
            upload_ms: 0.0,
            session_dirty: None,
            scroll_accum: 0.0,
            last_wheel: None,
            quit: false,
            vfs,
            nav,
            cfg,
            keymap: loaded.keymap,
            session,
            config_dir,
        })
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

    /// Asks the pool for the current page and its neighbours, nearest first.
    fn request_frames(&mut self, max_side: u32) {
        let images = self.vfs.images(self.nav.level);
        if images.is_empty() {
            return;
        }
        let here = self.nav.current(&self.vfs);
        let pos = here
            .and_then(|h| images.iter().position(|i| *i == h))
            .unwrap_or(0);

        let mut jobs: Vec<Job> = Vec::new();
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
                self.resume_into_level();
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
            Action::ToggleTree => self.show_tree = !self.show_tree,
            Action::ToggleHud => self.show_hud = !self.show_hud,
            Action::ToggleFullscreen => {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
            _ => {}
        }
    }

    fn set_fit(&mut self, fit: FitMode) {
        self.fit = fit;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }

    fn on_cursor_moved(&mut self) {
        self.pan = Vec2::ZERO;
        self.tree_scroll_to = Some(self.nav.cursor);
        self.toast = None;
        self.remember_position();
    }

    fn on_folder_changed(&mut self) {
        self.pan = Vec2::ZERO;
        self.tree_scroll_to = Some(self.nav.cursor);
        // Don't carry the previous chapter's frames around.
        let keep: Vec<u32> = self.vfs.images(self.nav.level).iter().map(|n| n.0).collect();
        self.cache.retain_ids(&keep);
        self.textures.retain(|(k, _)| keep.contains(&k.id));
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
        }
    }

    fn remember_position(&mut self) {
        if let Some(node) = self.nav.current(&self.vfs) {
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

    fn draw_tree(&mut self, ui: &mut egui::Ui) {
        let children = self.vfs.children(self.nav.level).to_vec();
        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);

        // Keep the cursor visible without rendering 20 000 rows to find it.
        if let Some(row) = self.tree_scroll_to.take() {
            let viewport = ui.available_height();
            let want = (row as f32 * ROW_H) - viewport / 2.0 + ROW_H / 2.0;
            scroll = scroll.vertical_scroll_offset(want.max(0.0));
        }

        scroll.show_rows(ui, ROW_H, children.len(), |ui, range| {
            ui.set_width(ui.available_width());
            for i in range {
                let node = children[i];
                let n = self.vfs.node(node);
                let selected = i == self.nav.cursor;
                let (rect, resp) = ui.allocate_exact_size(
                    vec2(ui.available_width(), ROW_H),
                    egui::Sense::click(),
                );
                if selected {
                    ui.painter()
                        .rect_filled(rect, 3.0, Color32::from_rgb(38, 79, 120));
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, 3.0, Color32::from_gray(44));
                }
                let icon = if n.is_dir() { "▸" } else { "▪" };
                let colour = if n.is_dir() {
                    Color32::from_rgb(220, 196, 130)
                } else {
                    Color32::from_gray(205)
                };
                ui.painter().text(
                    rect.left_center() + vec2(8.0, 0.0),
                    Align2::LEFT_CENTER,
                    format!("{icon}  {}", n.name),
                    egui::FontId::proportional(13.0),
                    colour,
                );
                if resp.clicked() {
                    self.nav.cursor = i;
                    self.remember_position();
                }
                if resp.double_clicked() {
                    self.nav.cursor = i;
                    self.dispatch(Action::NavEnter, ui.ctx());
                }
            }
        });
    }

    fn draw_viewer(&mut self, ui: &mut egui::Ui, max_side: u32) {
        let rect = ui.available_rect_before_wrap();
        let dpr = ui.ctx().pixels_per_point();
        self.viewer_px = (
            (rect.width() * dpr).max(1.0) as u32,
            (rect.height() * dpr).max(1.0) as u32,
        );
        ui.painter().rect_filled(rect, 0.0, Color32::from_gray(16));

        let Some(node) = self.nav.current(&self.vfs) else {
            self.centre_text(ui, rect, "empty folder");
            return;
        };
        if self.vfs.node(node).is_dir() {
            let name = self.vfs.node(node).name.clone();
            self.centre_text(ui, rect, &format!("{name}\n\npress Right to open"));
            return;
        }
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

        let resp = ui.allocate_rect(rect, egui::Sense::drag());
        if resp.dragged() {
            self.pan += resp.drag_delta();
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

    fn status_line(&self) -> String {
        let crumbs = self.nav.breadcrumb(&self.vfs).join(" / ");
        let mut parts = vec![crumbs];
        if let Some((p, n)) = self.nav.page_position(&self.vfs) {
            parts.push(format!("page {p}/{n}"));
        }
        if let Some(node) = self.nav.current(&self.vfs) {
            let n = self.vfs.node(node);
            if n.is_image() {
                if let Some((w, h)) = self.src_dims.get(&node.0) {
                    parts.push(format!("{w}×{h}"));
                }
                parts.push(format!("{:.0} KB", n.size as f64 / 1024.0));
            }
        }
        parts.push(self.fit.label().into());
        if self.zoom != 1.0 {
            parts.push(format!("{:.0}%", self.zoom * 100.0));
        }
        if self.rot != 0 {
            parts.push(format!("{}°", self.rot as u32 * 90));
        }
        parts.join("   ·   ")
    }

    fn draw_toast(&self, ui: &egui::Ui, rect: Rect) {
        let Some((text, at)) = &self.toast else { return };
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

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.nav.tick();
        let max_side = ctx.input(|i| i.max_texture_side).max(2048) as u32;

        let scope = match self.nav.mode {
            Mode::Browse => Scope::Browse,
            Mode::View => Scope::View,
        };

        let (events, scroll, dropped) = ctx.input(|i| {
            (
                i.events.clone(),
                i.smooth_scroll_delta.y,
                i.raw.dropped_files.clone(),
            )
        });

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

        if self.nav.mode == Mode::View {
            // Reversing direction starts a new gesture rather than cancelling out.
            if scroll != 0.0 && scroll.signum() != self.scroll_accum.signum() {
                self.scroll_accum = 0.0;
            }
            self.scroll_accum += scroll;
            if scroll == 0.0 {
                self.scroll_accum *= 0.75; // a stalled gesture decays instead of banking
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
                path.parent().map(PathBuf::from).unwrap_or_else(|| path.to_path_buf())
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
        self.flush_session(false);

        if self.quit {
            self.flush_session(true);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let max_side = ui.ctx().input(|i| i.max_texture_side).max(2048) as u32;

        // egui 0.38 merged SidePanel and TopBottomPanel into one `Panel`.
        egui::Panel::bottom("status")
            .exact_size(26.0)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(self.status_line())
                            .size(11.5)
                            .color(Color32::from_gray(185)),
                    );
                });
            });

        if !self.startup_notes.is_empty() {
            egui::Panel::top("notes").show(ui, |ui| {
                for n in &self.startup_notes {
                    ui.label(RichText::new(n).size(11.5).color(Color32::from_rgb(230, 180, 110)));
                }
                if ui.small_button("dismiss").clicked() {
                    self.startup_notes.clear();
                }
            });
        }

        if self.show_tree {
            egui::Panel::left("tree")
                .resizable(true)
                .default_size(260.0)
                .size_range(140.0..=560.0)
                .show(ui, |ui| self.draw_tree(ui));
        }

        let rect = ui.available_rect_before_wrap();
        self.draw_viewer(ui, max_side);
        self.draw_hud(ui, rect);
        self.draw_toast(ui, rect);
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        self.flush_session(true);
    }
}

/// Drives the real VFS, navigation and decode pool with no window, so the whole
/// chain can be checked from a terminal instead of by eye.
fn selftest(root: PathBuf, pace: Duration) -> anyhow::Result<()> {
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
    println!("cache hits       {hits} ({:.0}%)", 100.0 * hits as f64 / shown.max(1) as f64);
    println!("waited for       {} pages: p50 {:.1} ms, p95 {:.1} ms", waits.len(), p(0.5), p(0.95));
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

fn main() -> anyhow::Result<()> {
    let arg = std::env::args().nth(1);
    if arg.as_deref() == Some("--list-actions") {
        for (name, _) in Action::all() {
            println!("{name}");
        }
        return Ok(());
    }
    if arg.as_deref() == Some("--selftest") {
        let root = std::env::args()
            .nth(2)
            .map(PathBuf::from)
            .ok_or_else(|| anyhow::anyhow!("usage: oh-app --selftest <folder> [pace-ms]"))?;
        let pace = std::env::args()
            .nth(3)
            .and_then(|p| p.parse::<u64>().ok())
            .map(Duration::from_millis)
            .unwrap_or_default();
        return selftest(root, pace);
    }

    let root = match arg {
        Some(a) => PathBuf::from(a),
        None => {
            let last = Session::load(&config::config_dir()).last_root;
            match last.filter(|p| p.is_dir()) {
                Some(p) => p,
                None => match rfd::FileDialog::new().set_title("Open a comic folder").pick_folder() {
                    Some(p) => p,
                    None => return Ok(()),
                },
            }
        }
    };

    let session = Session::load(&config::config_dir());
    let size = session.window.unwrap_or([1100.0, 1200.0]);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("open-hamana")
            .with_inner_size(size)
            .with_min_inner_size([480.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native(
        "open-hamana",
        options,
        Box::new(move |_cc| Ok(Box::new(App::new(root)?))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
