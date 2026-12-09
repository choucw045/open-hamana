# open-hamana — Technical Spec (v0.1)

Decisions locked 2026-12-09. See `PLAN.md` for goals, features and roadmap.

| # | Decision | Choice |
|---|---|---|
| 1 | Stack | Pure Rust, no webview |
| 2 | Platform | macOS first; all OS-specific code behind a thin trait |
| 3 | Archives | Out of scope. Folders of images on disk, which is how the library is stored |
| 4 | Rendering | Decode + resize in Rust, upload as GPU texture |

## 0. UI toolkit: egui (via eframe + wgpu)

`egui` over `iced`, for four concrete reasons tied to this app:

1. `ScrollArea::show_rows` gives virtualised lists for free — a 20 000-entry folder is a
   solved problem, and it is the single hardest widget we need. iced has no equivalent built in.
2. We own the pixels anyway (decision 4), and egui's `TextureHandle` is a direct
   "here are RGBA bytes" upload. No widget abstraction to fight.
3. Raw keyboard events are readable before any widget consumes them
   (`ctx.input(|i| &i.events)`), which is exactly what a fully rebindable keymap needs.
4. Our state is *a cursor over a tree* — small and flat. iced's retained Elm architecture
   earns its complexity on big reactive forms; we don't have one.

Accepted costs: egui looks utilitarian (fine for v0.1), and **CJK IME input is the known weak
spot** — relevant only to the v0.3 filename filter, so it is de-risked by a spike before that
milestone, not now.

Toolkit choice is contained: `oh-core` and `oh-decode` must not depend on egui, so swapping the
shell stays possible.

## 1. Workspace layout

```
crates/
  oh-core/     # no UI, no decode: VFS, node model, sort, tree walking,
               #   nav state machine, keymap, config, session/resume
  oh-decode/   # no UI: decode, EXIF orientation, resize, frame cache, worker pool
  oh-app/      # eframe shell: panes, input dispatch, texture lifecycle
  oh-cli/      # v1.0: --scan for thumbnail/index pregeneration
```

Rust stable (2024 edition), MSRV = current stable. `oh-core` and `oh-decode` are headless and
fully unit-testable; that is where the logic lives and where the tests are.

## 2. The VFS — the one piece v0.1 must get right

v0.1 reads folders only, but the UI **never sees a `Path`**. Everything addresses nodes:

```rust
pub struct SourceId(u32);
pub struct NodeId { source: SourceId, idx: u32 }   // idx = per-source arena index

pub enum NodeKind { Dir, Image, Other }

pub struct Node {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub kind: NodeKind,
    pub name: String,         // display name, NFC-normalised
    pub size: u64,
    pub mtime: Option<SystemTime>,
}

pub trait Source: Send + Sync {
    /// Streams children in chunks; must never block the caller for long.
    fn list(&self, dir: NodeId, sink: &mut dyn FnMut(Vec<Node>)) -> Result<()>;
    /// Whole-file bytes: images are small enough to read in one go.
    fn read(&self, node: NodeId) -> Result<Vec<u8>>;
    fn display_path(&self, node: NodeId) -> String;   // for status bar / reveal-in-OS
}
```

There is one impl, `FsSource`. Addressing by node rather than by path keeps the rest of the
program — navigation, keymap, prefetch, resume and the end-of-folder machine — free of path
handling; it means another source could be mounted later, but none is planned and all
work unchanged. This is the only reason archives are cheap to defer.

Image detection: extension allow-list first, then a magic-byte sniff on mismatch (a `.txt`
that is really a JPEG stays hidden; a `.jpg` that is really a PNG still opens).

### macOS filename gotcha, handled in v0.1

APFS hands back filenames in **NFD**. A Japanese folder name compared or matched against NFC
input silently fails. Every name is normalised to NFC on ingest (`unicode-normalization`), and
the original `OsString` is kept separately for syscalls. Same trap will reappear with Shift-JIS
names inside old ZIPs in v1.0.

## 3. Sort order

Natural sort, so `2.jpg < 10.jpg`. Rules, in order: entry kind group (configurable:
dirs-first / mixed / dirs-last; default dirs-first), then the comparator — digit runs compared
numerically with arbitrary length (no `u64` overflow on a 40-digit filename), case-insensitive
via Unicode simple case folding, NFC-normalised, leading zeros as a tiebreak only
(`01.jpg` before `1.jpg`, stably). Alternatives: name / mtime / size, asc or desc.

Hand-written comparator with a table-driven test file, not a dependency — this is the #1 thing
users notice when it is wrong, and every crate gets some corner of it wrong.

## 4. Threading model

Three lanes. **The UI thread does no filesystem and no decode work, ever.**

- **UI thread** — egui only. Repaints on input or on a worker's "frame ready" wakeup
  (`ctx.request_repaint()`); idles at 0% CPU otherwise.
- **IO lane** (1 thread) — directory listing. Streams children to the UI in ~500-entry chunks
  so a 20 000-file folder paints its first rows in milliseconds.
- **Decode lane** (`cores - 1` workers) — a priority queue, not FIFO:

```
priority = |page - cursor|  with ahead weighted over behind
every job carries a generation token; a cursor move bumps the generation,
stale jobs are dropped before decode and checked between decode rows
```

Communication: `crossbeam-channel` both ways. No `Arc<Mutex<AppState>>` shared with workers —
workers receive self-contained job structs and send back finished frames.

## 5. Decode and cache — the memory shape that makes the perf bar reachable

The naive design dies here: one 4000×6000 page as RGBA is **96 MB**, so a 30-page prefetch
window would want 2.8 GB. So we never cache full-resolution frames.

Three tiers:

| Tier | Holds | Budget (default) | Why |
|---|---|---|---|
| Source bytes | compressed file bytes | 64 MB | re-decode for 1:1 zoom without touching disk |
| Fit frames | RGBA scaled to the current viewport | 512 MB | 1600×2400 ≈ 15 MB → ~34 pages cached |
| GPU textures | egui `TextureHandle` | 8 entries | VRAM bound; dropping the handle frees it |

All three are byte- or count-budgeted LRU. Zoom to 1:1 re-decodes on demand from tier 1 and
stays inside the 120 ms bar; it is a deliberate, rare cost.

Pipeline per page: `read bytes → decode → apply EXIF orientation → apply rotation/flip →
resize to viewport bucket → RGBA8 frame`.

- Decode: `image` 0.25. v0.1 formats JPEG/PNG/GIF(static)/WebP/BMP/TIFF. **AVIF is
  feature-flagged and off by default** — the decoders mean a C dependency, which fights the
  single-binary goal; revisit with `rav1d` when it settles.
- **EXIF orientation must be applied** (`kamadak-exif`). Phone-camera and some scanner output
  is sideways otherwise, and this is the most common "the app is broken" bug report for viewers.
- Resize: `fast_image_resize`, Lanczos3, SIMD. This is the whole point of decision 4 — sharp
  manga linework instead of bilinear mush. **The CPU only ever shrinks**: M0 measured a CPU
  upscale at +29% frame time and +23% cache for no visible gain at 1.12×, so enlargement up to
  2× is left to the GPU's linear sampling. See [M0-FINDINGS.md](./M0-FINDINGS.md).
- Viewport **size buckets** (1.25× steps): a window drag must not trigger a re-resize storm.
  Resize to the next bucket up, let the GPU do the last ≤25% with linear sampling.

Thumbnails (v0.2) reuse the same pipeline with a `max(w,h) = 256` target and an on-disk cache
keyed by `(path, size, mtime)`; scaled JPEG decode (⅛ DCT) if the spike shows the win.

## 6. Navigation state machine (`oh-core`, headless, unit-tested)

```rust
struct Nav {
    cursor: usize,                      // the selection, moved only by the arrows
    shown: Option<NodeId>,              // the page on screen, moved only by the page keys
    level: NodeId,                      // the dir whose children are listed
    back_stack: Vec<(NodeId, usize)>,   // (level, cursor) — Left restores the cursor you left
    end_state: EndOfFolder,
}

enum EndOfFolder {
    Idle,
    Armed { next: Option<NodeId>, at: Instant },   // disarms after 3 s or any other action
}
```

**There is no mode.** The first draft of this file had `enum Mode { Browse, View }`, with the
arrows meaning different things in each and a click on the picture switching between them. It
shipped, and it was the single worst decision here: nothing on screen told you which mode you
were in, so the arrows were unpredictable in real use. `cursor` and `shown` being independent
is what the mode was reaching for, and it does the job without hidden state.

Three pieces worth naming because they are where the bugs will be:

- `tree::next_sibling_folder(node)` — depth-first successor over lazily-listed children.
  Must not recurse eagerly (a NAS share would hang) and must not loop on symlink cycles
  (visited-set on device+inode).
- End-of-folder **arming**: a stale arm firing minutes later is exactly the accidental jump the
  `confirm` default exists to prevent, hence the 3 s timeout and disarm-on-any-other-action.

## 7. Input and keymap

```toml
# keymap.toml — chord → named action. One table: there are no modes.
profile = "hamana"

[keys]
Down = "nav.next"
Up = "nav.prev"
Right = "nav.enter"
Left = "nav.up"
Space = "page.next"
"/" = "page.next"
"." = "page.prev"
"Cmd+0" = "view.fit.window"
Tab = "ui.pin_pane"
```

`[browse]` and `[global]` are still read, and merged into the same table, because files written
against the older layout are already on disk. `[view]` is read, reported, and ignored: applying
it would put the arrows back on pages, which is the behaviour that was removed.

- Actions are a serde-named enum; adding one makes it bindable with no release.
- Chords parsed from strings (`"Shift+Space"`, `"Cmd+Right"`, `"/"`); a chord bound twice is
  reported at load, and a typo warns and is skipped rather than locking the user out.
- egui's own arrow-key widget navigation and tab-focus are **disabled** in both panes, or they
  will steal our keys.
- Wheel: accumulate `scroll_delta` against a threshold so one trackpad flick is one page, not
  forty. Precise-scroll devices get a separate, larger threshold.

## 8. Config, state, persistence

macOS paths via `dirs` (`~/Library/Application Support/open-hamana/`), equivalents elsewhere:

```
config.toml    # fit mode, prefetch depth, cache budgets, sort, end-of-folder behaviour
keymap.toml    # section 7
session.json   # window geometry, last location, per-folder resume positions
```

TOML for anything a human edits, JSON for machine state. Writes are debounced 1 s and done as
write-temp + atomic rename, so a crash or a `kill -9` never leaves a truncated config. Every
file is optional: delete them all and the app starts with defaults.

Resume is capped (LRU, ~2000 folders) so `session.json` cannot grow forever.

## 9. Platform layer (thin, for the later port)

```rust
trait Platform {
    fn trash(&self, path: &Path) -> Result<()>;      // `trash` crate — never unlink
    fn reveal(&self, path: &Path) -> Result<()>;     // macOS: `open -R`
    fn config_dir(&self) -> PathBuf;
}
```

macOS specifics to handle in v0.1: first-run folder pick via `rfd` (macOS 13+ gates
Desktop/Documents/Downloads behind user consent — without the picker we get silent empty
listings), and `NSApplication` menu basics. Codesigning + notarisation is a v1.0 task, but
nothing in the design blocks it.

## 10. Acceptance tests for the perf bar

Measured with `criterion` plus a scripted run over a fixture tree, in CI on macOS:

| Target | Method |
|---|---|
| < 500 ms cold start to first image | instrumented span, `tracing` |
| < 16 ms cached page turn | frame-time histogram; the frame must not do IO |
| ≤ 120 ms uncached up to 12 MP, ≤ 6.5 ms/MP above | criterion bench on the full pipeline — revised by M0: 24 MP costs 98 ms of single-threaded decode alone |
| 20 000-file folder, no UI stall | fixture tree; assert no frame > 32 ms during listing |
| ≤ 512 MB decoded cache | cache accounting assertion + a long walk under a memory probe |
| zero writes in the collection | run the fixture tree read-only; any write errors out |

Fixture tree is generated by a script (not committed as binary blobs): nested dirs, 20k-file
dir, CJK/NFD names, EXIF-rotated JPEGs, a corrupt JPEG, a 0-byte file, a symlink cycle.

## 11. v0.1 milestones

- **M0 — spike. Done.** eframe window, decode, Lanczos resize, texture upload, measured against
  the bar. Premise holds; two corrections in [M0-FINDINGS.md](./M0-FINDINGS.md).
- **M1 — VFS + tree pane.** `FsSource`, NFC, natural sort, virtualised list, chunked listing.
- **M2 — input + nav.** Keymap loading, action dispatch, the navigation state machine, back stack.
- **M3 — the page.** Fit modes, zoom/pan, rotation, the transform math.
- **M4 — decode pool + cache + prefetch.** Where the perf bar is actually hit or missed.
- **M5 — end-of-folder machine, resume, config persistence.**
- **M6 — edges.** Status bar, pane toggle, first-run picker, and the unglamorous states:
  corrupt image, permission denied, empty folder, file deleted under the cursor.

## 12. Known risks

| Risk | Mitigation |
|---|---|
| egui CJK IME for the v0.3 filter | spike before M-filter; fall back to a winit-level text field |
| Lanczos on CPU too slow for 4-ahead prefetch | prefetch resizes at viewport size only; drop to Catmull-Rom under load |
| `fast_image_resize`/`image` API shifts | pinned versions, thin wrapper module, both confined to `oh-decode` |
| Scope creep from the v0.3 file-ops loop | v0.1 is strictly read-only; no write code paths exist yet |
| egui polish ceiling | accepted for v0.1; `oh-core`/`oh-decode` stay toolkit-agnostic |
