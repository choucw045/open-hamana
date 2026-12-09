# open-hamana

A keyboard-driven, cross-platform viewer for local comic and image collections.

Four arrow keys and the space bar are enough to walk a deeply nested collection of folders and
archives. The filesystem *is* the library: no import step, no mandatory database, and no moving
your files around.

> **Status: pre-alpha.** There is no runnable application yet — the repository currently holds
> the plan and the technical spec. See the roadmap below.

## Why

It is inspired by [Hamana](https://alternativeto.net/software/hamana/), a Windows image viewer
whose last release (1.48) was in 2006 and which has been discontinued ever since. Nothing with
quite its navigation model survived onto macOS and Linux. This is a fresh implementation of that
*feel*, not a port.

## The navigation model

One rule: `Left` means out / up a layer, `Right` means in / forward — in both modes.

| | Browse mode | View mode |
|---|---|---|
| `Up` / `Down` | previous / next entry at this level | previous / next page |
| `Right` | enter folder / open image | next page |
| `Left` | up to parent, cursor restored | back to browse |
| `Space` | open selected | next page |
| Wheel | scroll the list | previous / next page |

At the end of a folder the default is *confirm*: one more press shows
`End of <folder> → next: <folder> (press again to continue)`, and a second press jumps in. One
key, no dialog, no accidents. Every binding is remappable, with Hamana / Manga / Vim presets.

## Documentation

- [`docs/PLAN.md`](docs/PLAN.md) — goals, principles, full feature set and roadmap.
- [`docs/SPEC.md`](docs/SPEC.md) — technical spec: crate layout, VFS, threading, cache budgets.
- [`docs/LICENSING.md`](docs/LICENSING.md) — third-party licence policy and known hazards.

## Roadmap

| Milestone | Scope |
|---|---|
| **v0.1** | folder browsing, the navigation model above, JPEG/PNG/GIF/WebP/BMP/TIFF, natural sort, fit modes, prefetch, resume |
| **v0.2** | two-page spreads, RTL/LTR, rotation, Lanczos downscale, thumbnails, slideshow, `.zip`/`.cbz` |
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
