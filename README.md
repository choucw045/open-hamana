# open-hamana

A keyboard-driven, cross-platform viewer for local comic and image collections.

Four arrow keys and the space bar are enough to walk a deeply nested collection of folders and
archives. The filesystem *is* the library: no import step, no mandatory database, and no moving
your files around.

> **Status: early, but it works.** Folder browsing, reading, prefetch and resume are in. No
> archive support yet — see the roadmap.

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
side pane without disturbing the viewer; `Right` is what puts the selected file on screen.
`Space` and the wheel are the other half: they advance the *displayed* page and leave your
selection where you put it. The pane marks both — a filled highlight for the page on screen, a
ring for the selection.

| | Side pane has the keys | Viewer has the keys |
|---|---|---|
| `Up` / `Down` | move the selection | previous / next page |
| `Right` | open folder, or show the selected page | next page |
| `Left` | up to the parent, selection restored | back to the pane |
| `Space` | next page | next page |
| Wheel | scroll the pane | previous / next page |

At the end of a folder the default is *confirm*: one more press shows
`End of <folder> → next: <folder> (press again to continue)`, and a second press jumps in. One
key, no dialog, no accidents. The prompt expires after three seconds and is cancelled by any
other key, so a stale confirmation can never fire.

## Keys are yours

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
3. **Side pane**, on the left: a thumbnail grid or a plain list, toggled with `V`.
4. **Viewer**, filling the rest: fit to window / width / height / 1:1, zoom, rotate, drag to
   pan.

## Documentation

- [`docs/PLAN.md`](docs/PLAN.md) — goals, principles, full feature set and roadmap.
- [`docs/SPEC.md`](docs/SPEC.md) — technical spec: crate layout, VFS, threading, cache budgets.
- [`docs/LICENSING.md`](docs/LICENSING.md) — third-party licence policy and known hazards.

## Roadmap

| Milestone | Scope |
|---|---|
| **v0.1** ✅ | folder browsing, the navigation model above, JPEG/PNG/GIF/WebP/BMP/TIFF, natural sort, fit modes, zoom, rotation, Lanczos downscale, prefetch, resume, thumbnails, toolbar |
| **v0.2** | two-page spreads, RTL/LTR reading direction, slideshow, on-disk thumbnail cache, `.zip`/`.cbz` |
| **v0.3** | bookmarks, hotkey move-to-folder, trash + undo, batch ops, filename filter, duplicate flagging |
| **v1.0** | `.rar`/`.7z`/PDF, animation, encrypted archives, optional index, i18n (en/ja/zh), signed builds |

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
