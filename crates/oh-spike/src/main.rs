//! M0 spike: does the premise in docs/SPEC.md hold?
//!
//! Measures the real pipeline (read -> decode -> orient -> resize) over a real folder,
//! compares resize filters, and checks the synthetic worst case from the spec.
//!
//!     cargo run --release -p oh-spike -- "<folder>" [WIDTHxHEIGHT]

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use oh_decode::{Filter, Fit, Pipeline};

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn pct(sorted: &[Duration], p: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let i = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[i]
}

struct Stat {
    p50: Duration,
    p95: Duration,
    max: Duration,
    mean: Duration,
}

fn stat(mut v: Vec<Duration>) -> Stat {
    v.sort();
    let sum: Duration = v.iter().sum();
    Stat {
        p50: pct(&v, 0.50),
        p95: pct(&v, 0.95),
        max: *v.last().unwrap_or(&Duration::ZERO),
        mean: sum / v.len().max(1) as u32,
    }
}

fn row(label: &str, s: &Stat) {
    println!(
        "  {label:<10} p50 {:>7.1}  p95 {:>7.1}  max {:>7.1}  mean {:>7.1}",
        ms(s.p50),
        ms(s.p95),
        ms(s.max),
        ms(s.mean)
    );
}

fn list_pages(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut names: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("open {}", dir.display()))? {
        let entry = entry?;
        let name = oh_core::normalize_nfc(&entry.file_name().to_string_lossy());
        if entry.file_type()?.is_dir() {
            continue;
        }
        if oh_core::is_image_name(&name) {
            names.push(name);
        } else {
            skipped.push(name);
        }
    }
    oh_core::sort_names(&mut names);
    if !skipped.is_empty() {
        skipped.sort();
        println!("  filtered out: {}", skipped.join(", "));
    }
    Ok(names.iter().map(|n| dir.join(n)).collect())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(dir) = args.first() else {
        bail!("usage: oh-spike <folder> [WIDTHxHEIGHT]");
    };
    let dir = PathBuf::from(dir);

    // A 760x1000 logical pane on a retina display is 1520x2000 device pixels. That is
    // the real target: resizing to logical pixels and letting the OS double it is what
    // makes other viewers look soft.
    let (tw, th) = match args.get(1) {
        Some(s) => {
            let (w, h) = s
                .split_once('x')
                .context("target must look like 1520x2000")?;
            (w.parse()?, h.parse()?)
        }
        None => (1520u32, 2000u32),
    };

    println!("\n=== folder ===");
    println!("  {}", dir.display());
    let pages = list_pages(&dir)?;
    if pages.is_empty() {
        bail!("no images found");
    }
    let total_bytes: u64 = pages
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum();
    println!(
        "  {} pages, {:.0} MB on disk, first: {}",
        pages.len(),
        total_bytes as f64 / 1e6,
        pages[0].file_name().unwrap().to_string_lossy()
    );

    let mut pipe = Pipeline::new();
    let fit = Fit::new(tw, th);

    // Pass 1 warms the OS page cache so pass 2 measures CPU, not the SSD.
    for p in &pages {
        pipe.load_fit(p, fit)?;
    }

    println!("\n=== full pipeline -> {tw}x{th} (page cache warm) ===");
    let (mut reads, mut decodes, mut orients, mut resizes, mut totals) =
        (vec![], vec![], vec![], vec![], vec![]);
    let mut frame_bytes = 0usize;
    let mut sample = None;
    for p in &pages {
        let d = pipe.load_fit(p, fit)?;
        reads.push(d.timings.read);
        decodes.push(d.timings.decode);
        orients.push(d.timings.orient);
        resizes.push(d.timings.resize);
        totals.push(d.timings.total());
        frame_bytes = frame_bytes.max(d.frame.bytes());
        if sample.is_none() {
            sample = Some((d.src_w, d.src_h, d.frame.w, d.frame.h, d.scale, d.filter));
        }
    }
    let (sw, sh, fw, fh, scale, filter) = sample.unwrap();
    println!(
        "  {sw}x{sh} -> {fw}x{fh}  (scale {scale:.2}, {}, {})",
        filter.name(),
        if scale >= 1.0 {
            "UPSCALING"
        } else {
            "downscaling"
        }
    );
    row("read", &stat(reads));
    row("decode", &stat(decodes));
    row("orient", &stat(orients));
    row("resize", &stat(resizes));
    let t = stat(totals);
    row("TOTAL", &t);

    println!("\n=== resize filters (same page, resize stage only) ===");
    let bytes = std::fs::read(&pages[pages.len() / 2])?;
    for (label, w, h) in [("upscale  ", tw, th), ("downscale", 900, 1200)] {
        for f in [
            Filter::Nearest,
            Filter::Bilinear,
            Filter::CatmullRom,
            Filter::Mitchell,
            Filter::Lanczos3,
        ] {
            let mut fit = Fit::new(w, h);
            fit.down = f;
            fit.up = f;
            // best of 3: this stage is short enough that scheduler noise dominates
            let mut best = Duration::MAX;
            for _ in 0..3 {
                let d = pipe.decode_fit(&bytes, fit, Duration::ZERO)?;
                best = best.min(d.timings.resize);
            }
            println!("  {label} {:<12} {:>6.1} ms", f.name(), ms(best));
        }
    }

    println!("\n=== synthetic worst case from SPEC.md: 4000x6000 JPEG ===");
    let big = {
        let mut img = image::RgbImage::new(4000, 6000);
        for (x, y, p) in img.enumerate_pixels_mut() {
            // noisy gradient: a flat image would compress unrealistically well
            let n = ((x * 2654435761).wrapping_add(y * 40503) >> 8) as u8;
            *p = image::Rgb([(x / 16) as u8, (y / 24) as u8, n]);
        }
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Jpeg)?;
        out.into_inner()
    };
    println!("  encoded {:.1} MB", big.len() as f64 / 1e6);
    let (mut wd, mut wo, mut wr, mut worst) = (vec![], vec![], vec![], vec![]);
    for _ in 0..3 {
        let d = pipe.decode_fit(&big, fit, Duration::ZERO)?;
        wd.push(d.timings.decode);
        wo.push(d.timings.orient);
        wr.push(d.timings.resize);
        worst.push(d.timings.total());
    }
    row("decode", &stat(wd));
    row("orient", &stat(wo));
    row("resize", &stat(wr));
    let w = stat(worst);
    row("TOTAL", &w);

    // The real folder turned out to be UPSCALED into a retina pane, which the spec did
    // not anticipate. Is paying for a CPU upscale worth it, or should the GPU do it?
    println!("\n=== policy: CPU upscale vs hand the native frame to the GPU ===");
    let mut gpu_fit = fit;
    gpu_fit.allow_upscale = false;
    let (mut cpu_t, mut gpu_t) = (vec![], vec![]);
    let (mut cpu_b, mut gpu_b) = (0usize, 0usize);
    for p in &pages {
        let d = pipe.load_fit(p, fit)?;
        cpu_t.push(d.timings.total());
        cpu_b = cpu_b.max(d.frame.bytes());
        let d = pipe.load_fit(p, gpu_fit)?;
        gpu_t.push(d.timings.total());
        gpu_b = gpu_b.max(d.frame.bytes());
    }
    let (c, g) = (stat(cpu_t), stat(gpu_t));
    row("cpu up", &c);
    row("gpu up", &g);
    println!(
        "  frame bytes: cpu {:.1} MB vs gpu {:.1} MB  ->  {} vs {} pages in 512 MB",
        cpu_b as f64 / 1e6,
        gpu_b as f64 / 1e6,
        512 * 1024 * 1024 / cpu_b.max(1),
        512 * 1024 * 1024 / gpu_b.max(1)
    );

    println!("\n=== verdict ===");
    let bar = |name: &str, got: Duration, limit_ms: f64| {
        let ok = ms(got) <= limit_ms;
        println!(
            "  [{}] {name}: {:.1} ms (bar {:.0} ms)",
            if ok { "PASS" } else { "FAIL" },
            ms(got),
            limit_ms
        );
    };
    bar("real folder, p95 uncached page", t.p95, 120.0);
    bar("synthetic 4000x6000 JPEG", w.p50, 120.0);
    println!(
        "  frame {:.1} MB -> {} pages fit the 512 MB fit-frame budget",
        frame_bytes as f64 / 1e6,
        512 * 1024 * 1024 / frame_bytes.max(1)
    );
    let start = Instant::now();
    let mut p2 = Pipeline::new();
    p2.load_fit(&pages[0], fit)?;
    bar("first page from a cold Pipeline", start.elapsed(), 500.0);
    println!();
    Ok(())
}
