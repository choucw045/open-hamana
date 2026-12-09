//! M0 spike shell: a window, a page, and honest numbers on screen.
//!
//! Scope is deliberately small. Decoding happens on the UI thread here, which is
//! exactly what M4's worker pool exists to fix -- showing the cost in the HUD is the
//! point. Navigation is the real keymap from SPEC.md, hardcoded until M2.
//!
//!     cargo run --release -p oh-app -- "<folder>"

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use eframe::egui;
use oh_decode::{Fit, Pipeline, Timings};

/// Spike finding: the real test collection is 1280px wide, so a retina pane *enlarges*
/// it. A CPU upscale cost 4.5 ms and 2.1 MB per page for no visible gain at 1.12x, so
/// the CPU only ever shrinks and the GPU handles modest enlargement with linear
/// sampling. Past this factor the GPU's bilinear gets mushy and the CPU takes over.
const CPU_UPSCALE_ABOVE: f32 = 2.0;

struct Page {
    path: PathBuf,
    name: String,
}

struct App {
    pages: Vec<Page>,
    at: usize,
    pipeline: Pipeline,
    texture: Option<egui::TextureHandle>,
    /// Which (page, target size) the current texture is for.
    shown: Option<(usize, [u32; 2])>,
    timings: Timings,
    upload: Duration,
    frame_px: [u32; 2],
    src_px: [u32; 2],
    frame_bytes: usize,
    filter: &'static str,
    error: Option<String>,
    last_turn: Option<Duration>,
    hud: bool,
}

impl App {
    fn new(pages: Vec<Page>) -> Self {
        Self {
            pages,
            at: 0,
            pipeline: Pipeline::new(),
            texture: None,
            shown: None,
            timings: Timings::default(),
            upload: Duration::ZERO,
            frame_px: [0, 0],
            src_px: [0, 0],
            frame_bytes: 0,
            filter: "-",
            error: None,
            last_turn: None,
            hud: true,
        }
    }

    fn go(&mut self, delta: i64) {
        let n = self.pages.len() as i64;
        let next = (self.at as i64 + delta).clamp(0, n - 1);
        if next != self.at as i64 {
            self.at = next as usize;
            // End-of-folder arming is M5; for now the cursor just stops at the edge.
        }
    }

    fn ensure_texture(&mut self, ctx: &egui::Context, target: [u32; 2]) {
        if self.shown == Some((self.at, target)) {
            return;
        }
        let started = Instant::now();
        let mut fit = Fit::new(target[0], target[1]);
        fit.allow_upscale = false;

        let page = &self.pages[self.at];
        match self.pipeline.load_fit(&page.path, fit) {
            Ok(mut d) => {
                // Decide the upscale policy with the real numbers in hand.
                let natural = (target[0] as f32 / d.src_w as f32)
                    .min(target[1] as f32 / d.src_h as f32);
                if natural > CPU_UPSCALE_ABOVE {
                    fit.allow_upscale = true;
                    if let Ok(big) = self.pipeline.load_fit(&page.path, fit) {
                        d = big;
                    }
                }
                self.timings = d.timings;
                self.src_px = [d.src_w, d.src_h];
                self.frame_px = [d.frame.w, d.frame.h];
                self.frame_bytes = d.frame.bytes();
                self.filter = if d.frame.w == d.src_w {
                    "none (gpu scales)"
                } else {
                    d.filter.name()
                };
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [d.frame.w as usize, d.frame.h as usize],
                    &d.frame.rgba,
                );
                let t = Instant::now();
                self.texture = Some(ctx.load_texture(
                    "page",
                    img,
                    egui::TextureOptions {
                        magnification: egui::TextureFilter::Linear,
                        minification: egui::TextureFilter::Linear,
                        ..Default::default()
                    },
                ));
                self.upload = t.elapsed();
                self.error = None;
            }
            Err(e) => {
                self.texture = None;
                self.error = Some(format!("{}: {e:#}", page.name));
            }
        }
        self.shown = Some((self.at, target));
        self.last_turn = Some(started.elapsed());
    }
}

impl eframe::App for App {
    // eframe 0.38 splits the old `update` in two: `logic` for state, `ui` for painting.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // SPEC.md section 7: Left is always "out", Right is always "forward".
        // Browse mode does not exist yet, so Left/Esc have nowhere to go.
        let mut delta = 0i64;
        ctx.input(|i| {
            for ev in &i.events {
                if let egui::Event::Key {
                    key, pressed: true, ..
                } = ev
                {
                    match key {
                        egui::Key::ArrowDown | egui::Key::Space | egui::Key::ArrowRight => {
                            delta += 1
                        }
                        egui::Key::ArrowUp => delta -= 1,
                        egui::Key::Home => delta = -(self.at as i64),
                        egui::Key::End => delta = self.pages.len() as i64,
                        egui::Key::H => self.hud = !self.hud,
                        _ => {}
                    }
                }
            }
            // One trackpad flick must be one page, not forty.
            let scroll = i.smooth_scroll_delta.y;
            if scroll.abs() > 8.0 {
                delta += if scroll < 0.0 { 1 } else { -1 };
            }
        });
        if delta != 0 {
            self.go(delta);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, egui::Color32::from_gray(16));

        let avail = ui.available_size();
        let dpr = ctx.pixels_per_point();
        // Resize to *device* pixels: targeting logical pixels and letting the
        // compositor double them is what makes other viewers look soft.
        let target = [
            (avail.x * dpr).max(1.0) as u32,
            (avail.y * dpr).max(1.0) as u32,
        ];
        self.ensure_texture(&ctx, target);

        if let Some(err) = self.error.clone() {
            ui.centered_and_justified(|ui| {
                ui.colored_label(egui::Color32::from_rgb(220, 120, 120), err);
            });
        } else if let Some(tex) = self.texture.clone() {
            let size = egui::vec2(self.frame_px[0] as f32, self.frame_px[1] as f32) / dpr;
            let scale = (avail.x / size.x).min(avail.y / size.y);
            ui.centered_and_justified(|ui| {
                ui.add(egui::Image::new(&tex).fit_to_exact_size(size * scale));
            });
        }

        if self.hud {
            let t = self.timings;
            let hud = format!(
                "{}  ({}/{})\n\
                 {}x{} -> {}x{}   resize: {}\n\
                 read {:.1}  decode {:.1}  orient {:.1}  resize {:.1}  upload {:.1}  = {:.1} ms\n\
                 frame {:.1} MB   page turn {:.1} ms   [h] toggles this",
                self.pages[self.at].name,
                self.at + 1,
                self.pages.len(),
                self.src_px[0],
                self.src_px[1],
                self.frame_px[0],
                self.frame_px[1],
                self.filter,
                t.read.as_secs_f64() * 1000.0,
                t.decode.as_secs_f64() * 1000.0,
                t.orient.as_secs_f64() * 1000.0,
                t.resize.as_secs_f64() * 1000.0,
                self.upload.as_secs_f64() * 1000.0,
                (t.total() + self.upload).as_secs_f64() * 1000.0,
                self.frame_bytes as f64 / 1e6,
                self.last_turn.unwrap_or_default().as_secs_f64() * 1000.0,
            );
            egui::Area::new(egui::Id::unique("hud"))
                .anchor(egui::Align2::LEFT_BOTTOM, egui::vec2(8.0, -8.0))
                .show(&ctx, |ui| {
                    egui::Frame::NONE
                        .fill(egui::Color32::from_black_alpha(190))
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(hud)
                                    .monospace()
                                    .size(11.0)
                                    .color(egui::Color32::from_gray(230)),
                            );
                        });
                });
        }
    }
}

fn main() -> Result<()> {
    let Some(dir) = std::env::args().nth(1) else {
        bail!("usage: oh-app <folder>");
    };
    let dir = PathBuf::from(dir);

    let mut names: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(&dir).with_context(|| format!("open {}", dir.display()))? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            continue;
        }
        let name = oh_core::normalize_nfc(&entry.file_name().to_string_lossy());
        if oh_core::is_image_name(&name) {
            names.push(name);
        }
    }
    oh_core::sort_names(&mut names);
    if names.is_empty() {
        bail!("no images in {}", dir.display());
    }
    let pages: Vec<Page> = names
        .into_iter()
        .map(|name| Page {
            path: dir.join(&name),
            name,
        })
        .collect();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("open-hamana (M0 spike)")
            .with_inner_size([900.0, 1100.0]),
        ..Default::default()
    };
    eframe::run_native(
        "open-hamana",
        options,
        Box::new(|_cc| Ok(Box::new(App::new(pages)))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
