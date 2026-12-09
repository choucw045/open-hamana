# open-hamana — Plan & Goals (draft)

> Status: draft for review. Technical spec deliberately left open at the bottom.

## 1. Goal

A cross-platform (macOS / Windows / Linux) **local comic & image collection inspector**, in the
spirit of Hamana (Windows, last release 1.48 in 2006, DirectX-based, discontinued): a
keyboard-driven, zero-friction browser for deeply nested folders of images and archives.

### Design principles

1. **Keyboard first.** The whole app is usable with 4 arrow keys + space. Mouse is optional.
2. **The filesystem is the library.** No import step, no mandatory database, no moving the
   user's files. Point it at a folder and read.
3. **Instant.** Page turns must feel free (<16 ms for a cached page). Aggressive prefetch,
   decode off the UI thread, thumbnail cache on disk.
4. **An archive is a folder.** `.zip/.cbz` (and later `.rar/.cbr`, `.7z`) behave exactly like
   directories in navigation — same keys, same model.
5. **Non-destructive by default.** Any file operation (move/rename/delete) is opt-in, visible,
   and undoable where possible.
6. **Everything rebindable.** Nav is a profile over named actions, not hardcoded keys.

### Non-goals (for now)

- Online sources / downloading / scraping / metadata scraping.
- Library management as the primary model (tags-first, à la Komga/LANraragi).
- Editing images.
- Mobile / phone UI.

## 2. Core navigation model

The one mental model: **a single cursor over a tree**, with two display modes.

### Browse mode (list / tree)

| Key | Action |
| --- | --- |
| `Up` / `Down` | move cursor over sibling entries at the current level (folders *and* images, interleaved per sort order) |
| `Right` | folder → enter it (cursor to first child); image → open in View mode |
| `Left` | leave current folder, cursor lands on the parent (and remembers where you were) |
| `Enter` | same as `Right` |
| `Space` | open selected / page down the list |

### View mode (single image)

| Key | Action |
| --- | --- |
| `Down` / `Up` | next / previous page |
| `Space` | next page (primary one-hand reading key) |
| `Right` | next page (profile-dependent; see reading direction) |
| `Left` | back up one layer → return to Browse mode at this image's entry |
| `Esc` / `Backspace` | back to Browse mode |
| Wheel down / up | next / previous page |

So `Left` always means *out / up a layer*, `Right` always means *in / forward*. That rule holds
in both modes, which is what makes the app learnable in ten seconds.

### End-of-folder behaviour (configurable, 4 options)

- `stop` — hard stop at the last page.
- **`confirm` (default)** — last page + next press shows an inline prompt
  *"End of `<folder>` → next: `<next folder>`  (press again to continue)"*; a second press
  advances into the next sibling folder's first page. One key, no dialog, no accidents.
- `auto` — walk straight into the next sibling folder (depth-first over the tree).
- `loop` — wrap to the first page of the same folder.

Mirrored at the start of a folder for backwards navigation.

### Key profiles (shipped presets, all rebindable)

- **Hamana** (default) — as above.
- **Manga** — `Left`/`Right` turn pages honouring right-to-left; `Esc`/`Backspace` goes up.
- **Vim** — `h j k l` mapped onto left/down/up/right, `g`/`G` first/last page.

Bindings live in a plain config file (`keymap.<fmt>`) mapping **key → named action**
(`page.next`, `page.prev`, `nav.enter`, `nav.up`, `folder.next`, `view.fit.cycle`, …), so new
actions are bindable without a release. Chords and modifiers supported; conflicts reported.

## 3. Feature set

### v0.1 — MVP ("it replaces Hamana for me")

- Folder tree pane + image pane, resizable, pane toggle (`Tab`).
- Arrow/space/wheel navigation exactly as above, incl. end-of-folder `confirm`.
- Formats: JPEG, PNG, GIF (static), WebP, BMP, TIFF, AVIF.
- `.zip` / `.cbz` read as folders (streamed, no extraction to disk).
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

- `.rar/.cbr`, `.7z/.cb7`, `.tar`, nested archives.
- PDF pages as images.
- Animated GIF / APNG / animated WebP playback.
- Password-protected archives (prompt, never stored in plaintext).
- Per-folder sidecar settings (`.openhamana.json`, opt-in) so direction/offset travel with the book.
- Optional *index* (SQLite) for instant tree open over 100k-file trees and NAS shares — a cache,
  not a source of truth; app still works with it deleted.
- i18n (en / ja / zh at minimum — Hamana's own audience), CJK filename and encoding handling
  (Shift-JIS filenames inside old ZIPs is a real-world must).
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
archive-ready VFS · native decode + Lanczos resize + GPU texture upload.

Full detail, including crate layout, threading model, cache budgets and v0.1 milestones:
[SPEC.md](./SPEC.md).
