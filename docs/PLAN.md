# open-hamana — Plan & Goals (draft)

> Status: draft for review. Technical spec deliberately left open at the bottom.

## 1. Goal

A cross-platform (macOS / Windows / Linux) **local comic & image collection inspector**, in the
spirit of Hamana (Windows, last release 1.48 in 2006, DirectX-based, discontinued): a
keyboard-driven, zero-friction browser for deeply nested folders of images.

### Design principles

1. **Keyboard first.** The whole app is usable with 4 arrow keys + space. Mouse is optional.
2. **The filesystem is the library.** No import step, no mandatory database, no moving the
   user's files. Point it at a folder and read.
3. **Instant.** Page turns must feel free (<16 ms for a cached page). Aggressive prefetch,
   decode off the UI thread, thumbnail cache on disk.
5. **Non-destructive by default.** Any file operation (move/rename/delete) is opt-in, visible,
   and undoable where possible.
6. **Everything rebindable.** Nav is a profile over named actions, not hardcoded keys.

### Non-goals (for now)

- Online sources / downloading / scraping / metadata scraping.
- Library management as the primary model (tags-first, à la Komga/LANraragi).
- Archive formats. `.zip`, `.cbz`, `.cbr`, `.7z` and PDF are out of scope: this reads what is
  on disk as folders of images, which is how the library it was built for is stored.
- Editing images.
- Mobile / phone UI.

## 2. Core navigation model

The one mental model: **a single cursor over a tree, and a page on screen**, which are two
different things. There are no modes: a key means one thing, always.

| Key | What it does |
|---|---|
| `Up` / `Down` | move the cursor in the listing. Never changes the picture. |
| `Right` | folder → enter it (cursor to the first entry, earliest page on screen); file → put it on screen |
| `Left` | up one layer, cursor on the folder we came out of |
| `Space` / `.` / `/` | turn the page that is showing. Never moves the cursor. |
| wheel | the same, unless the pointer is over the pane |
| `Shift`+`Up` / `Down` | previous / next folder |
| `Home` / `End` | first / last page of the folder |

`Left` means out and `Right` means in, with no exceptions, which is what makes the app
learnable in ten seconds.

An earlier design had a Browse mode and a View mode, with the arrows meaning different things
in each and a click on the picture switching between them. It was removed: nothing on screen
said which mode you were in, so reading was unpredictable. Every "sometimes it does X" bug in
the first weeks came from that one hidden piece of state.

## 3. Feature set

### v0.1 — MVP ("it replaces Hamana for me")

- Folder tree pane + image pane, resizable, pane toggle (`Tab`).
- Arrow/space/wheel navigation exactly as above, incl. end-of-folder `confirm`.
- Formats: JPEG, PNG, GIF (static), WebP, BMP, TIFF, AVIF.
- **Natural sort** (`2.jpg` < `10.jpg`), with sort-by name/date/size, asc/desc.
- Fit modes: fit window / fit width / fit height / 1:1 / free zoom, cycled with one key;
  remembered per session.
- Prefetch N pages ahead/behind, decode in background, LRU memory cache.
- Resume: reopens where you left off, per folder.
- Window state + config persisted.

### v0.2 — reading comfort

- **Spread / 2-page facing view**, with auto-detection of wide pages (wide = standalone spread)
  and an odd/even offset nudge key.
- Reading direction RTL / LTR, per-folder override.
- Rotation (90°/180°) and flip, per page and per folder.
- High-quality downscale (Lanczos/Catmull-Rom) instead of browser-default blur.
- Thumbnail strip (current folder) + thumbnail grid view with on-disk thumb cache.
- Slideshow with interval; fullscreen / presentation mode.
- Status bar: `folder 12/240 · page 7/36 · 1600×2300 · 842 KB`.

### v0.3 — collection workflow (the real Hamana power-user loop)

- Bookmarks / favourites, and "recent folders" jump list.
- **Quick file ops from the viewer**: move-to-folder on a hotkey (configurable slots,
  e.g. `1`–`9` → preset destinations), rename, trash (OS trash, never `unlink`), undo stack.
- Multi-select in browse mode; batch move/trash.
- Recursive "treat subfolders as one book" toggle.
- Search / filter by filename within the tree, incremental.
- Duplicate detection (size + perceptual hash) — flag, never auto-delete.
- Open in Finder/Explorer, copy path, drag-out.

### v1.0 — polish & formats

- PDF pages as images.
- Animated GIF / APNG / animated WebP playback.
- Per-folder sidecar settings (`.openhamana.json`, opt-in) so direction/offset travel with the book.
- Optional *index* (SQLite) for instant tree open over 100k-file trees and NAS shares — a cache,
  not a source of truth; app still works with it deleted.
- i18n (en / ja / zh at minimum — Hamana's own audience), CJK filename and encoding handling
- Theming (dark default), per-OS packaging/signing, auto-update opt-in.

### Backlog / ideas (explicitly future)

- Webtoon / continuous vertical scroll mode.
- Two-window / dual-monitor compare.
- Upscaling filters (xBRZ, or ONNX super-resolution) for low-res scans.
- "Susie plugin"-style extension point for exotic formats (Hamana's trick; modern equivalent =
  WASM decoder plugins).
- Colour management (ICC), EXIF/metadata panel.
- Session export / reading history stats.
- Headless CLI (`open-hamana --scan`) for thumbnail/index pregeneration.
- Network sources (SMB/WebDAV) read-only.

## 4. Quality bar / acceptance criteria

- Cold start to first image rendered: **< 500 ms** on a warm FS.
- Cached page turn: **< 16 ms**; uncached 4000×6000 JPEG: **< 120 ms**.
- Folder with 20 000 files opens without blocking the UI (virtualised list).
- Memory ceiling configurable (default ~512 MB of decoded cache), no unbounded growth.
- Zero writes inside the user's collection unless a file op was explicitly invoked.
- Keyboard-only run-through of every v0.1 feature, verified in CI where feasible.

## 5. Technical spec — DECIDED (2026-12-09)

Pure Rust (egui/eframe + wgpu, no webview) · macOS first · folders only in v0.1 with an
node-addressed VFS · native decode + Lanczos resize + GPU texture upload.

Full detail, including crate layout, threading model, cache budgets and v0.1 milestones:
[SPEC.md](./SPEC.md).
