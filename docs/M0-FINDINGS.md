# M0 spike results

Run: `cargo run --release -p oh-spike -- "<folder>"` · Apple Silicon, macOS 27.2,
rustc 1.100, release build, single-threaded, OS page cache warm.

Test data: 76 PNG pages, 1280×1791 (2.3 MP) each, ~2 MB each, 151 MB total, plus a
`.DS_Store` and a `metadata.json` that the entry filter correctly skips.

## Headline: the premise holds, with two corrections

| Bar (SPEC.md §10) | Measured | |
|---|---|---|
| < 500 ms cold start to first image | 17.2 ms | **pass**, 29× under |
| < 120 ms uncached page, real folder | 17.3 ms p95 | **pass**, 7× under |
| < 120 ms uncached 4000×6000 JPEG | 143 ms p50 | **fail** — see below |
| ≤ 512 MB decoded cache | 9.3 MB/frame → 58 pages | **pass** |

### Real folder, full pipeline → 1520×2000 device px

| stage | p50 | p95 | max |
|---|---|---|---|
| read | 0.2 | 0.2 | 0.2 |
| decode | 11.3 | 13.0 | 14.9 |
| orient | 0.2 | 0.2 | 0.2 |
| resize | 4.6 | 4.6 | 5.8 |
| **total** | **16.2** | **18.0** | **20.6** |

Decode is ~70% of the cost and everything else is noise. Two consequences: the worker
pool (M4) is the only optimisation that matters, and PNG is the expensive format here —
inflate, not DCT. A collection of JPEGs this size would be faster.

## Correction 1 — the spec assumed downscaling; real pages are *upscaled*

1280 px wide is *narrower* than a retina pane, so the pipeline enlarges (1280×1791 →
1429×2000, scale 1.12). The spec was written around Lanczos3 downscaling and never
considered this.

| policy | p50 total | frame | pages in 512 MB |
|---|---|---|---|
| CPU upscale (Mitchell) | 15.6 ms | 11.4 MB | 46 |
| hand native frame to GPU | **11.1 ms** | **9.3 MB** | **58** |

A CPU upscale costs 29% of the frame time and 23% of the cache budget, and at 1.12× it
is not visually distinguishable from the GPU's linear sampling.

**Decision: the CPU only ever shrinks. Enlargement is the GPU's job**, up to
`CPU_UPSCALE_ABOVE = 2.0×`, past which bilinear gets mushy and the CPU takes over.
Implemented in `oh-app`.

## Correction 2 — the 120 ms bar is wrong for very large pages

4000×6000 (24 MP) JPEG, synthetic:

| stage | p50 |
|---|---|
| decode | 98.0 |
| orient | 10.6 |
| resize | 34.7 |
| **total** | **143.2** |

98 ms of single-threaded decode is the floor; no amount of resize tuning reaches 120 ms.
Two real optimisations exist and are worth roughly 20%:

- **stay in RGB8 through the resize.** `orient` is 10.6 ms purely because `into_rgba8()`
  allocates and fills 96 MB for a 24 MP page. Resizing 3 channels and expanding to RGBA
  on the *small* output frame removes that and ~⅓ of the resize cost.
- **DCT-scaled JPEG decode** (⅛, ¼, ½) where the decoder offers it — a 4× win on
  decode, and exactly what thumbnails want too.

Neither gets 24 MP under 120 ms single-threaded, so the **bar is restated**:

> ≤ 120 ms uncached for pages up to 12 MP; above that, ≤ 6.5 ms/MP.

12 MP covers every realistic comic page, including a 300 dpi A4 scan (8.7 MP). The
measured numbers are 7.4 ms/MP for the real folder and 6.0 ms/MP for the synthetic page.
And an uncached page only matters on a *random jump*: sequential reading is served by
prefetch, which is what M4 builds.

## Resize filter costs (one 2.3 MP page, resize stage only)

| filter | upscale → 1520×2000 | downscale → 900×1200 |
|---|---|---|
| nearest | 0.5 | 0.2 |
| bilinear | 3.1 | 1.9 |
| catmull-rom | 4.6 | 3.0 |
| mitchell | 4.6 | 3.1 |
| lanczos3 | 6.5 | 4.3 |

Quality is nearly free next to an 11 ms decode: Lanczos3 costs 2.4 ms more than bilinear.
**Keep Lanczos3 for downscaling** — the whole reason for decoding natively.

## Smaller notes

- eframe 0.38 split the old `App::update` into `App::logic` (state) and `App::ui`
  (painting, handed a `&mut Ui`). Already reflected in `oh-app`.
- Resizing to **device** pixels (`avail × pixels_per_point`) rather than logical pixels
  is what keeps pages sharp on retina; getting this wrong is why some viewers look soft.
- `use_alpha(false)` skips premultiply/unpremultiply. Correct for opaque comic pages,
  wrong for a page with real transparency — it stays a knob in `Fit`.
- Texture upload is not separately significant at this size, but it is in the HUD.
