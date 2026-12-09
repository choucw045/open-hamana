//! Headless UI tests: real key events into the real `App`, through the real keymap,
//! with the real decode pool, drawn into a real (windowless) egui frame.
//!
//! These exist because "the process started" is not evidence that a key does what it
//! is supposed to do.

use super::*;

use eframe::egui::{Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, Rect, TouchPhase};
use std::time::Instant;
use tempfile::TempDir;

fn write_png(path: &std::path::Path, w: u32, h: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut img = image::RgbaImage::new(w, h);
    for (x, y, p) in img.enumerate_pixels_mut() {
        *p = image::Rgba([(x % 255) as u8, (y % 255) as u8, 90, 255]);
    }
    img.save(path).unwrap();
}

fn press(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::default(),
    }
}

fn button(p: egui::Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos: p,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::default(),
    }
}

fn wheel(dy: f32) -> Event {
    Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0.0, dy),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Wheel,
        modifiers: Modifiers::default(),
    }
}

struct H {
    app: App,
    ctx: egui::Context,
    _lib: TempDir,
    _cfg: TempDir,
}

impl H {
    /// A library of two chapters: three pages and one page.
    fn new() -> Self {
        let lib = TempDir::new().unwrap();
        for n in ["ch1/01.png", "ch1/02.png", "ch1/03.png"] {
            write_png(&lib.path().join(n), 120, 170);
        }
        write_png(&lib.path().join("ch2/01.png"), 120, 170);
        let cfg = TempDir::new().unwrap();
        let app = App::new(lib.path().to_path_buf(), cfg.path().to_path_buf()).unwrap();
        let mut h = Self {
            app,
            ctx: egui::Context::default(),
            _lib: lib,
            _cfg: cfg,
        };
        h.frame();
        h
    }

    fn run(&mut self, events: Vec<Event>) {
        let ctx = self.ctx.clone();
        let app = &mut self.app;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 900.0))),
            max_texture_side: Some(8192),
            events,
            ..Default::default()
        };
        // run_ui hands over the root Ui, which is exactly what eframe gives App::ui.
        let mut out = ctx.run_ui(input, |ui| {
            app.handle_input(ui.ctx());
            app.draw(ui);
        });
        // There is no renderer here to upload them, and epaint refuses to let the
        // deltas be dropped silently.
        out.textures_delta.clear();
    }

    fn frame(&mut self) {
        self.run(vec![]);
    }

    fn key(&mut self, k: Key) {
        self.run(vec![press(k)]);
    }

    /// Frames until the condition holds, because decoding happens on other threads.
    fn until(&mut self, what: &str, mut ok: impl FnMut(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if ok(&self.app) {
                return;
            }
            self.frame();
            std::thread::yield_now();
        }
        panic!("timed out waiting for: {what}");
    }

    fn selected(&self) -> String {
        self.app
            .nav
            .current(&self.app.vfs)
            .map(|n| self.app.vfs.node(n).name.clone())
            .unwrap_or_default()
    }

    fn shown(&self) -> String {
        self.app
            .nav
            .shown()
            .map(|n| self.app.vfs.node(n).name.clone())
            .unwrap_or_default()
    }

    fn level(&self) -> String {
        self.app.vfs.node(self.app.nav.level).name.clone()
    }

    /// Right on the first folder, which is where the pages are.
    fn open_ch1(&mut self) {
        self.key(Key::ArrowRight);
        assert_eq!(self.level(), "ch1");
    }
}

#[test]
fn up_and_down_move_the_selection_without_touching_the_viewer() {
    let mut h = H::new();
    h.open_ch1();
    assert_eq!(h.selected(), "01.png");
    assert_eq!(h.shown(), "01.png", "entering a folder starts reading it");

    h.key(Key::ArrowDown);
    assert_eq!(h.selected(), "02.png");
    assert_eq!(
        h.shown(),
        "01.png",
        "moving the selection left the viewer alone"
    );

    h.key(Key::ArrowDown);
    assert_eq!(h.selected(), "03.png");
    assert_eq!(h.shown(), "01.png");

    // Now put one on screen, then move the selection off it again. Right does not
    // take the arrows away, so Up keeps picking files.
    h.key(Key::ArrowRight);
    assert_eq!(h.shown(), "03.png");
    h.key(Key::ArrowUp);
    h.key(Key::ArrowUp);
    assert_eq!(h.selected(), "01.png");
    assert_eq!(h.shown(), "03.png", "the viewer stayed where it was");
}

#[test]
fn space_advances_the_displayed_page_and_leaves_the_selection_alone() {
    let mut h = H::new();
    h.open_ch1();
    h.key(Key::ArrowRight); // show 01.png
    h.key(Key::ArrowDown);
    h.key(Key::ArrowDown);
    assert_eq!(h.selected(), "03.png");
    assert_eq!(h.shown(), "01.png");

    h.key(Key::Space);
    assert_eq!(h.shown(), "02.png", "Space moved the page on screen");
    assert_eq!(h.selected(), "03.png", "and left the selection alone");
}

#[test]
fn one_wheel_flick_turns_exactly_one_page() {
    let mut h = H::new();
    h.open_ch1();
    h.key(Key::ArrowRight);
    assert_eq!(h.shown(), "01.png");

    h.run(vec![wheel(-60.0)]);
    h.until("the page to turn", |a| {
        a.nav.shown().map(|n| a.vfs.node(n).name.clone()) == Some("02.png".into())
    });
    // egui smooths one wheel event over several frames; the accumulator and the
    // cooldown have to absorb that tail instead of throwing three pages.
    for _ in 0..20 {
        h.frame();
    }
    assert_eq!(h.shown(), "02.png", "a single flick is a single page");

    h.run(vec![wheel(60.0)]);
    h.until("the page to turn back", |a| {
        a.nav.shown().map(|n| a.vfs.node(n).name.clone()) == Some("01.png".into())
    });
}

#[test]
fn the_end_of_a_folder_asks_before_moving_on() {
    let mut h = H::new();
    h.open_ch1();
    h.key(Key::ArrowRight);
    h.key(Key::Space);
    h.key(Key::Space);
    assert_eq!(h.shown(), "03.png", "last page of ch1");

    h.key(Key::Space);
    assert_eq!(h.level(), "ch1", "it did not move on its own");
    let toast = h
        .app
        .toast
        .as_ref()
        .map(|(t, _)| t.clone())
        .unwrap_or_default();
    assert!(
        toast.contains("ch2"),
        "the prompt names the next folder: {toast:?}"
    );
    assert!(toast.contains("press again"), "{toast:?}");

    h.key(Key::Space);
    assert_eq!(h.level(), "ch2", "the second press went");
    assert_eq!(h.shown(), "01.png");
}

#[test]
fn the_viewer_puts_the_page_on_screen() {
    let mut h = H::new();
    h.open_ch1();
    h.key(Key::ArrowRight);
    h.until("the page to be decoded and uploaded", |a| {
        !a.textures.is_empty()
    });
    let (key, _) = &h.app.textures[0];
    assert_eq!(
        key.id,
        h.app.nav.shown().unwrap().0,
        "the uploaded texture is the page being shown"
    );
    assert!(h.app.failed.is_empty(), "{:?}", h.app.failed);
}

#[test]
fn thumbnails_are_requested_for_the_cells_on_screen_and_uploaded() {
    let mut h = H::new();
    h.open_ch1();
    h.key(Key::Tab); // pin the pane so it cannot fade out mid-test
    h.until("thumbnails for all three pages", |a| a.thumb_tex.len() == 3);
    assert_eq!(h.app.visible_thumbs.len(), 3);
    // They are thumbnails, not full pages: a few KB each, not a few MB.
    assert!(
        h.app.cache.bytes() < 4 * 1024 * 1024,
        "cache holds {} bytes",
        h.app.cache.bytes()
    );
}

#[test]
fn left_climbs_back_out_and_restores_the_selection() {
    let mut h = H::new();
    assert_eq!(h.shown(), "", "a folder-only root has nothing to show");
    h.key(Key::ArrowDown); // select ch2
    assert_eq!(h.selected(), "ch2");
    h.key(Key::ArrowRight);
    assert_eq!(h.level(), "ch2");
    assert_eq!(h.shown(), "01.png", "and its first page is up");
    h.key(Key::ArrowLeft);
    assert_eq!(h.level(), h.app.vfs.node(h.app.vfs.root()).name);
    assert_eq!(h.selected(), "ch2", "back on the folder we came out of");
    assert_eq!(
        h.shown(),
        "",
        "and the viewer shows this level, which holds no pages of its own"
    );
}

#[test]
fn a_rebound_key_takes_effect() {
    let lib = TempDir::new().unwrap();
    write_png(&lib.path().join("ch1/01.png"), 60, 80);
    write_png(&lib.path().join("ch1/02.png"), 60, 80);
    let cfg = TempDir::new().unwrap();
    std::fs::write(
        cfg.path().join("keymap.toml"),
        "[browse]\nRight = \"nav.enter\"\nN = \"page.next\"\n",
    )
    .unwrap();

    let app = App::new(lib.path().to_path_buf(), cfg.path().to_path_buf()).unwrap();
    let mut h = H {
        app,
        ctx: egui::Context::default(),
        _lib: lib,
        _cfg: cfg,
    };
    h.frame();
    h.open_ch1();
    h.key(Key::ArrowRight);
    assert_eq!(h.shown(), "01.png");
    h.key(Key::Space);
    assert_eq!(h.shown(), "01.png", "Space is not bound in this keymap");
    h.key(Key::N);
    assert_eq!(h.shown(), "02.png", "the rebound key is");
}

#[test]
fn the_pane_shows_itself_while_you_browse_and_then_gets_out_of_the_way() {
    let mut h = H::new();
    assert!(h.app.overlay_alpha() > 0.0, "an arrow key brought it up");

    h.app.overlay_until = Instant::now();
    h.frame();
    assert_eq!(h.app.overlay_alpha(), 0.0, "it fades once you stop");
    assert!(h.app.overlay_rect.is_none());
    assert!(
        h.app.visible_thumbs.is_empty(),
        "a hidden pane decodes nothing"
    );

    h.key(Key::ArrowDown);
    assert!(
        h.app.overlay_alpha() > 0.0,
        "moving brings it straight back"
    );

    h.key(Key::Tab);
    assert!(h.app.overlay_pinned);
    h.app.overlay_until = Instant::now();
    assert_eq!(h.app.overlay_alpha(), 1.0, "pinned, so it stays");
}

#[test]
fn a_folder_cell_previews_the_first_four_pages_inside_it() {
    let lib = TempDir::new().unwrap();
    for n in [
        "ch1/01.png",
        "ch1/02.png",
        "ch1/03.png",
        "ch1/04.png",
        "ch1/05.png",
    ] {
        write_png(&lib.path().join(n), 60, 84);
    }
    let cfg = TempDir::new().unwrap();
    let app = App::new(lib.path().to_path_buf(), cfg.path().to_path_buf()).unwrap();
    let mut h = H {
        app,
        ctx: egui::Context::default(),
        _lib: lib,
        _cfg: cfg,
    };
    h.frame();
    h.key(Key::Tab); // keep the pane up

    // The root holds one folder, and its cell asks for four tiles, not five.
    h.until("the folder cell to ask for its preview tiles", |a| {
        a.visible_thumbs.len() == 4
    });
    let boxes: Vec<u32> = h.app.visible_thumbs.iter().map(|(_, b)| *b).collect();
    assert!(
        boxes.iter().all(|b| *b == boxes[0]),
        "all four tiles are the same size"
    );
    h.until("the preview tiles to be decoded", |a| {
        a.thumb_tex.len() == 4
    });

    // A preview tile is a quarter of a page cell, so it must not reuse a page key.
    let page_box = (h.app.cfg.thumb_px * h.app.last_dpr) as u32;
    assert!(
        boxes[0] < page_box,
        "{} is not smaller than {page_box}",
        boxes[0]
    );
}

/// The bug the pane shipped with: an auto-sizing Area reports unbounded space, so the
/// grid put every cell on one endless row and the list showed exactly one entry.
#[test]
fn the_pane_lays_out_a_grid_and_a_full_list_not_a_single_row() {
    let lib = TempDir::new().unwrap();
    for i in 1..=20 {
        write_png(&lib.path().join(format!("ch{i:02}/01.png")), 60, 84);
    }
    let cfg = TempDir::new().unwrap();
    let app = App::new(lib.path().to_path_buf(), cfg.path().to_path_buf()).unwrap();
    let mut h = H {
        app,
        ctx: egui::Context::default(),
        _lib: lib,
        _cfg: cfg,
    };
    h.frame();
    h.key(Key::Tab); // pin it open
    h.frame();

    assert_eq!(h.app.vfs.children(h.app.nav.level).len(), 20);
    assert_eq!(h.app.thumb_cols, 2, "the grid is two cells wide");
    assert!(
        h.app.pane_rows >= 18,
        "the list laid out only {} of 20 rows",
        h.app.pane_rows
    );
    let r = h.app.overlay_rect.expect("the pane is on screen");
    assert!(r.height() > 600.0, "the pane is {} tall", r.height());
    assert!(
        r.width() < 500.0,
        "the pane is {} wide, it should not swallow the image",
        r.width()
    );
}

/// Both halves of the pane scroll to the cursor; whichever draws first must not eat
/// the request.
#[test]
fn moving_the_cursor_scrolls_both_halves_of_the_pane() {
    let lib = TempDir::new().unwrap();
    for i in 1..=60 {
        write_png(&lib.path().join(format!("p{i:02}.png")), 40, 56);
    }
    let cfg = TempDir::new().unwrap();
    let app = App::new(lib.path().to_path_buf(), cfg.path().to_path_buf()).unwrap();
    let mut h = H {
        app,
        ctx: egui::Context::default(),
        _lib: lib,
        _cfg: cfg,
    };
    h.frame();
    h.key(Key::Tab);
    for _ in 0..59 {
        h.key(Key::ArrowDown);
    }
    assert_eq!(h.selected(), "p60.png");
    h.frame();

    // The last page is in view in both halves, which only happens if both of them
    // got the scroll request.
    let ids: Vec<u32> = h.app.visible_thumbs.iter().map(|(n, _)| n.0).collect();
    let last = h.app.nav.current(&h.app.vfs).unwrap().0;
    assert!(ids.contains(&last), "the grid did not scroll to the cursor");
    assert!(h.app.pane_rows > 10, "the list is still collapsed");
}

/// The other half of the report: every cell landed on one horizontal row, and the
/// filenames were a mess. Check the geometry the grid actually produced.
#[test]
fn the_grid_is_a_grid_and_a_long_name_stays_on_one_line() {
    let lib = TempDir::new().unwrap();
    // Real names from the library this was built for: long, Japanese, no spaces to
    // wrap at, and all sharing a prefix.
    for i in 1..=6 {
        write_png(
            &lib.path().join(format!(
                "[MM] エッチなお店に行ったら、昔の同級生がいた話 {i}/01.png"
            )),
            60,
            84,
        );
    }
    let cfg = TempDir::new().unwrap();
    let app = App::new(lib.path().to_path_buf(), cfg.path().to_path_buf()).unwrap();
    let mut h = H {
        app,
        ctx: egui::Context::default(),
        _lib: lib,
        _cfg: cfg,
    };
    h.frame();
    h.key(Key::Tab);
    h.frame();

    let c = h.app.pane_cells.clone();
    assert_eq!(c.len(), 6, "all six cells were laid out");
    assert!(c[1].left() > c[0].left(), "the second cell is to the right");
    assert_eq!(c[0].top(), c[1].top(), "the first two share a row");
    assert!(
        c[2].top() > c[0].bottom() - 1.0,
        "the third cell wrapped onto the next row, not off to the right"
    );
    assert_eq!(c[2].left(), c[0].left(), "and back to the first column");
    assert!(
        c[4].top() > c[2].top(),
        "six cells in two columns make three rows"
    );

    assert!(
        h.app.pane_label_h <= LABEL_H,
        "a {}px name does not fit the {LABEL_H}px label strip, so it was clipped",
        h.app.pane_label_h
    );
}

#[test]
fn slash_and_period_turn_pages_and_leave_the_selection_alone() {
    let mut h = H::new();
    h.open_ch1();
    assert_eq!(h.shown(), "01.png");

    h.key(Key::Slash);
    assert_eq!(h.shown(), "02.png");
    assert_eq!(h.selected(), "01.png", "and the selection did not move");
    h.key(Key::Slash);
    assert_eq!(h.shown(), "03.png");
    h.key(Key::Period);
    h.key(Key::Period);
    assert_eq!(h.shown(), "01.png");
    assert_eq!(h.selected(), "01.png");
}

#[test]
fn entering_a_folder_always_starts_at_its_earliest_page() {
    let lib = TempDir::new().unwrap();
    // ch1's first entry by name is a subfolder, not a page.
    write_png(&lib.path().join("ch1/aaa-extras/note.png"), 40, 40);
    for n in ["ch1/01.png", "ch1/02.png", "ch1/03.png"] {
        write_png(&lib.path().join(n), 60, 84);
    }
    let cfg = TempDir::new().unwrap();
    let app = App::new(lib.path().to_path_buf(), cfg.path().to_path_buf()).unwrap();
    let mut h = H {
        app,
        ctx: egui::Context::default(),
        _lib: lib,
        _cfg: cfg,
    };
    h.frame();
    h.key(Key::ArrowRight);
    assert_eq!(h.level(), "ch1");
    assert_eq!(
        h.selected(),
        "aaa-extras",
        "the cursor is on the first entry, page or not"
    );
    assert_eq!(h.shown(), "01.png", "and the earliest page is on screen");

    // Read a way in, leave, come back: page one again, not where we left off.
    h.key(Key::Slash);
    h.key(Key::Slash);
    assert_eq!(h.shown(), "03.png");
    h.key(Key::ArrowLeft);
    assert_eq!(h.level(), h.app.vfs.node(h.app.vfs.root()).name);
    h.key(Key::ArrowRight);
    assert_eq!(h.shown(), "01.png", "no memory of where we were");
    assert_eq!(h.selected(), "aaa-extras");
}

#[test]
fn only_the_arrows_bring_the_pane_up() {
    let mut h = H::new();
    h.open_ch1();
    assert!(h.app.overlay_alpha() > 0.0, "Right is browsing");

    h.key(Key::Slash);
    assert_eq!(h.app.overlay_alpha(), 0.0, "turning a page is reading");

    h.key(Key::ArrowDown);
    assert!(h.app.overlay_alpha() > 0.0, "the arrows bring it back");

    h.key(Key::Space);
    assert_eq!(h.app.overlay_alpha(), 0.0);
    h.key(Key::ArrowUp);
    assert!(h.app.overlay_alpha() > 0.0);
    h.key(Key::F);
    assert_eq!(h.app.overlay_alpha(), 0.0, "a fit change is looking");

    // Pinned beats all of it.
    h.key(Key::Tab);
    assert_eq!(h.app.overlay_alpha(), 1.0);
    h.key(Key::Space);
    assert_eq!(h.app.overlay_alpha(), 1.0, "pinned stays up");
}

/// Coming out of a folder, the cursor belongs on the folder you came out of --
/// however you got into it, and however you left it.
#[test]
fn climbing_back_out_lands_on_the_folder_you_came_from() {
    let lib = TempDir::new().unwrap();
    for i in 1..=12 {
        for p in ["01.png", "02.png"] {
            write_png(&lib.path().join(format!("ch{i:02}/{p}")), 60, 84);
        }
    }
    let cfg = TempDir::new().unwrap();
    let app = App::new(lib.path().to_path_buf(), cfg.path().to_path_buf()).unwrap();
    let mut h = H {
        app,
        ctx: egui::Context::default(),
        _lib: lib,
        _cfg: cfg,
    };
    h.frame();

    // Walk down to the sixth chapter and in.
    for _ in 0..5 {
        h.key(Key::ArrowDown);
    }
    assert_eq!(h.selected(), "ch06");
    h.key(Key::ArrowRight);
    assert_eq!(h.level(), "ch06");

    h.key(Key::ArrowLeft);
    assert_eq!(h.selected(), "ch06", "straight back out");

    // Now the way that has no history to pop: read to the end of ch06 and let the
    // end-of-folder prompt carry us into ch07.
    h.key(Key::ArrowRight);
    h.key(Key::Space);
    h.key(Key::Space); // arms
    h.key(Key::Space); // jumps
    assert_eq!(h.level(), "ch07");
    h.key(Key::ArrowLeft);
    assert_eq!(
        h.selected(),
        "ch07",
        "out of the folder we were actually in"
    );

    // And a second time, to make sure one trip does not poison the next.
    h.key(Key::ArrowRight);
    assert_eq!(h.level(), "ch07");
    h.key(Key::ArrowLeft);
    assert_eq!(h.selected(), "ch07");
}

#[test]
fn climbing_out_works_after_reading_a_way_into_a_folder() {
    let lib = TempDir::new().unwrap();
    for i in 1..=12 {
        for p in ["01.png", "02.png", "03.png"] {
            write_png(&lib.path().join(format!("ch{i:02}/{p}")), 60, 84);
        }
    }
    let cfg = TempDir::new().unwrap();
    let app = App::new(lib.path().to_path_buf(), cfg.path().to_path_buf()).unwrap();
    let mut h = H {
        app,
        ctx: egui::Context::default(),
        _lib: lib,
        _cfg: cfg,
    };
    h.frame();
    for _ in 0..5 {
        h.key(Key::ArrowDown);
    }
    h.key(Key::ArrowRight);
    assert_eq!(h.level(), "ch06");

    // Read a few pages, then climb out in one press -- there is no focus to hand
    // back first.
    h.key(Key::Slash);
    h.key(Key::Slash);
    assert_eq!(h.shown(), "03.png");
    h.key(Key::ArrowLeft);
    assert_eq!(h.level(), h.app.vfs.node(h.app.vfs.root()).name);
    assert_eq!(
        h.selected(),
        "ch06",
        "and we are back on the folder we read"
    );

    // Several jumps forward, then out: the folder we were actually in. Space is
    // pressed until the folder changes rather than a counted number of times, so the
    // test does not depend on how many pages each folder holds.
    h.key(Key::ArrowRight);
    for want in ["ch07", "ch08", "ch09"] {
        for _ in 0..20 {
            h.key(Key::Space);
            if h.level() == want {
                break;
            }
        }
        assert_eq!(h.level(), want, "Space did not carry us into {want}");
    }
    h.key(Key::ArrowLeft);
    assert_eq!(
        h.selected(),
        "ch09",
        "out of the folder we were actually in"
    );
}

/// Reported from real use: "sometimes, while reading, Up and Down change the image".
/// One stray click on the picture handed the arrows to the viewer, and nothing on
/// screen said so -- which is why it looked intermittent. There is no focus to hand
/// over now, so this holds whatever the mouse does.
#[test]
fn clicking_the_picture_never_turns_the_arrows_into_page_keys() {
    let mut h = H::new();
    h.open_ch1();
    assert_eq!(h.shown(), "01.png");
    assert_eq!(h.selected(), "01.png");

    // A real mouse presses in one frame and releases in a later one; both in the same
    // frame is not a click at all, which is how this hid from the first attempt.
    let p = pos2(900.0, 500.0); // well clear of the pane at the left edge
    h.run(vec![Event::PointerMoved(p)]);
    h.run(vec![button(p, true)]);
    h.run(vec![button(p, false)]);

    h.key(Key::ArrowDown);
    assert_eq!(
        h.shown(),
        "01.png",
        "a click on the picture must not make Down turn the page"
    );
    assert_eq!(h.selected(), "02.png", "Down still picks the next file");

    h.key(Key::ArrowDown);
    assert_eq!(h.selected(), "03.png");
    assert_eq!(h.shown(), "01.png");

    // And dragging the picture around does not change it either.
    h.run(vec![button(p, true)]);
    h.run(vec![Event::PointerMoved(pos2(820.0, 430.0))]);
    h.run(vec![button(pos2(820.0, 430.0), false)]);
    h.key(Key::ArrowUp);
    assert_eq!(h.selected(), "02.png");
    assert_eq!(h.shown(), "01.png");

    // One Left still leaves the folder: there is no focus to give back first.
    h.key(Key::ArrowLeft);
    assert_eq!(h.level(), h.app.vfs.node(h.app.vfs.root()).name);
}
