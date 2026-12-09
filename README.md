# open-hamana

A keyboard-driven, cross-platform viewer for local comic and image collections.

Four arrow keys and the space bar are enough to walk a deeply nested collection of folders.
The filesystem *is* the library: no import step, no mandatory database, and no moving
your files around.

> **Status: early, but it works.** Folder browsing, reading, prefetch and resume are in.

## Run it

```sh
cargo run --release -p oh-app -- /path/to/your/comics
```

With no argument it reopens where you left off, or asks for a folder. You can also drop a
folder onto the window. `--selftest <folder> [pace-ms]` walks the whole library headlessly and
reports decode timings and cache behaviour, with no window at all.

## Why

It is inspired by [Hamana](https://alternativeto.net/software/hamana/), a Windows image viewer
whose last release (1.48) was in 2006 and which has been discontinued ever since. Nothing with
quite its navigation model survived onto macOS and Linux. This is a fresh implementation of that
*feel*, not a port.

## The navigation model

Two rules.

**`Left` means out, `Right` means in** — in both modes, which is what makes it learnable in ten
seconds.

**The selection and the page on screen are different things.** `Up`/`Down` pick a file in the
pane without disturbing the viewer; `Right` is what puts the selected file on screen — and it
leaves the arrows with the pane, so `Up`/`Down` keep picking files instead of suddenly flipping
pages under you. Entering a folder puts its earliest page on screen straight
away, with the cursor on the first entry in the listing — which, under the default
grouping, may be a subfolder rather than that page. There is no memory of where you
were last time: a folder always opens at its beginning. `Space` and the wheel are the other half: they advance the *displayed* page and
leave your selection where you put it. The pane marks both — a filled highlight for the page on
screen, a ring for the selection.

| | Pane has the arrows | Viewer has the arrows |
|---|---|---|
| `Up` / `Down` | move the selection | previous / next page |
| `Right` | open folder (first page goes up), or show the selected page | next page |
| `Left` | up to the parent, selection restored | back to the pane |
| `Space` | next page | next page |
| `/` and `.` | next / previous page | next / previous page |
| Wheel | next / previous page (scrolls the pane when the pointer is over it) | previous / next page |

The arrows start with the pane and only move to the viewer when you click the image; clicking
the pane takes them back.

At the end of a folder the default is *confirm*: one more press shows
`End of <folder> → next: <folder> (press again to continue)`, and a second press jumps in. One
key, no dialog, no accidents. The prompt expires after three seconds and is cancelled by any
other key, so a stale confirmation can never fire.

## Keys are yours

Punctuation can be written either way round — `"/" = "page.next"` and `Slash = "page.next"`
are the same binding, and the shortcuts window shows the character.

Every binding is a chord mapped to a *named action* in `keymap.toml`, seeded on first run from
one of three profiles — `hamana` (the table above), `manga` (pages turn right-to-left) and
`vim` (`hjkl`). Press `F1` for the full list, including whatever you have rebound. A typo in
the file warns and is skipped rather than locking you out.

On macOS the files live in `~/Library/Application Support/open-hamana/`:
`config.toml`, `keymap.toml` and `session.json`. Delete any of them and sane defaults come
back.

## The window

Four regions, after the layout of the original:

1. **Status**, along the bottom: full path of the page on screen, then its size, dimensions,
   position in the folder and the current fit mode.
2. **Menu bar and toolbar**, along the top: every action is reachable by mouse, and each button
   names its key binding on hover.
3. **The pane**, floating over the left of the image: a thumbnail grid *and* a file list side by
   side, translucent. The arrows bring it up; any other key is reading or looking, so it gets
   out of the way at once. The pointer resting on it holds it open, `Tab` pins it, and `V`
   hides it altogether.
4. **Viewer**, filling the whole window underneath: fit to window / width / height / 1:1, zoom,
   rotate, drag to pan.

A folder's thumbnail is the first four pages inside it in a 2×2 tile, because that says far more
about a chapter than its name does.

## Documentation

- [`docs/PLAN.md`](docs/PLAN.md) — goals, principles, full feature set and roadmap.
- [`docs/SPEC.md`](docs/SPEC.md) — technical spec: crate layout, VFS, threading, cache budgets.
- [`docs/LICENSING.md`](docs/LICENSING.md) — third-party licence policy and known hazards.

## Roadmap

| Milestone | Scope |
|---|---|
| **v0.1** ✅ | folder browsing, the navigation model above, JPEG/PNG/GIF/WebP/BMP/TIFF, natural sort, fit modes, zoom, rotation, Lanczos downscale, prefetch, resume, the floating pane with folder previews, toolbar |
| **v0.2** | two-page spreads, RTL/LTR reading direction, slideshow, on-disk thumbnail cache |
| **v0.3** | bookmarks, hotkey move-to-folder, trash + undo, batch ops, filename filter, duplicate flagging |
| **v1.0** | animated GIF/WebP, optional index for huge libraries, i18n (en/ja/zh), signed builds |

Built in Rust on [egui](https://github.com/emilk/egui). macOS is the first target; Windows and
Linux follow, and nothing in the design is macOS-specific.

## Licence

Dual-licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT licence ([LICENSE-MIT](LICENSE-MIT))

at your option — the usual convention in the Rust ecosystem. Unless you state otherwise, any
contribution you intentionally submit for inclusion shall be dual-licensed as above, with no
additional terms.

## Notice

open-hamana is an independent project. It is **not affiliated with, endorsed by, or derived
from** Hamana or its author. No Hamana code, binary, resource or plugin was examined,
decompiled or reused; the similarity is one of keyboard layout and workflow, arrived at from the
published description and from using the original as an end user. "Hamana" is used here only to
name that inspiration.
