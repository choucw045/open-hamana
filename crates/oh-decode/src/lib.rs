//! Decode pipeline: bytes -> decode -> EXIF orientation -> resize -> RGBA frame.
//!
//! No UI types here. A worker owns one [`Pipeline`] and sends [`Frame`]s back.

pub mod cache;
pub mod pool;

use std::io::Cursor;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use fast_image_resize::images::Image as FirImage;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::DynamicImage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Nearest,
    Bilinear,
    CatmullRom,
    Mitchell,
    Lanczos3,
}

impl Filter {
    fn alg(self) -> ResizeAlg {
        match self {
            Filter::Nearest => ResizeAlg::Nearest,
            Filter::Bilinear => ResizeAlg::Convolution(FilterType::Bilinear),
            Filter::CatmullRom => ResizeAlg::Convolution(FilterType::CatmullRom),
            Filter::Mitchell => ResizeAlg::Convolution(FilterType::Mitchell),
            Filter::Lanczos3 => ResizeAlg::Convolution(FilterType::Lanczos3),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Filter::Nearest => "nearest",
            Filter::Bilinear => "bilinear",
            Filter::CatmullRom => "catmull-rom",
            Filter::Mitchell => "mitchell",
            Filter::Lanczos3 => "lanczos3",
        }
    }
}

/// An RGBA8 frame ready for texture upload.
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn bytes(&self) -> usize {
        self.rgba.len()
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Timings {
    pub read: Duration,
    pub decode: Duration,
    pub orient: Duration,
    pub resize: Duration,
}

impl Timings {
    pub fn total(&self) -> Duration {
        self.read + self.decode + self.orient + self.resize
    }
}

pub struct Decoded {
    pub frame: Frame,
    pub src_w: u32,
    pub src_h: u32,
    pub filter: Filter,
    pub scale: f32,
    pub timings: Timings,
}

/// How to fit a page into the viewport.
#[derive(Clone, Copy, Debug)]
pub struct Fit {
    pub max_w: u32,
    pub max_h: u32,
    /// Filter used when shrinking. Lanczos3 keeps line art crisp.
    pub down: Filter,
    /// Filter used when enlarging. Lanczos3 rings badly on inked edges, so this is
    /// deliberately a separate choice; Mitchell is the gentler default.
    pub up: Filter,
    pub allow_upscale: bool,
    /// Quarter turns clockwise applied by the user, on top of the EXIF orientation.
    pub rot: u8,
}

impl Fit {
    pub fn new(max_w: u32, max_h: u32) -> Self {
        Self {
            max_w,
            max_h,
            down: Filter::Lanczos3,
            up: Filter::Mitchell,
            allow_upscale: true,
            rot: 0,
        }
    }
}

pub struct Pipeline {
    resizer: Resizer,
}

impl Default for Pipeline {
    fn default() -> Self {
        Self::new()
    }
}

impl Pipeline {
    /// One per worker thread: `Resizer` carries internal scratch buffers that are
    /// expensive to reallocate per page.
    pub fn new() -> Self {
        Self {
            resizer: Resizer::new(),
        }
    }

    pub fn load_fit(&mut self, path: &Path, fit: Fit) -> Result<Decoded> {
        let t = Instant::now();
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let read = t.elapsed();
        self.decode_fit(&bytes, fit, read)
    }

    pub fn decode_fit(&mut self, bytes: &[u8], fit: Fit, read: Duration) -> Result<Decoded> {
        let mut timings = Timings {
            read,
            ..Default::default()
        };

        let t = Instant::now();
        // Format comes from magic bytes, not the extension: a mislabelled .jpg still opens.
        let img = image::load_from_memory(bytes).context("decode")?;
        timings.decode = t.elapsed();

        let t = Instant::now();
        let img = apply_orientation(img, exif_orientation(bytes));
        let img = match fit.rot % 4 {
            1 => img.rotate90(),
            2 => img.rotate180(),
            3 => img.rotate270(),
            _ => img,
        };
        let rgba = img.into_rgba8();
        timings.orient = t.elapsed();

        let (sw, sh) = (rgba.width(), rgba.height());
        let mut scale = (fit.max_w as f32 / sw as f32).min(fit.max_h as f32 / sh as f32);
        if !fit.allow_upscale {
            scale = scale.min(1.0);
        }
        let tw = ((sw as f32 * scale).round() as u32).max(1);
        let th = ((sh as f32 * scale).round() as u32).max(1);
        let filter = if scale < 1.0 { fit.down } else { fit.up };

        let t = Instant::now();
        let frame = if (tw, th) == (sw, sh) {
            Frame {
                w: sw,
                h: sh,
                rgba: rgba.into_raw(),
            }
        } else {
            let src = FirImage::from_vec_u8(sw, sh, rgba.into_raw(), PixelType::U8x4)
                .context("wrap source")?;
            let mut dst = FirImage::new(tw, th, PixelType::U8x4);
            // use_alpha(false) skips premultiply/unpremultiply. Comic pages are opaque;
            // a page with real transparency needs this flipped back on, so it stays a knob.
            let opts = ResizeOptions::new()
                .resize_alg(filter.alg())
                .use_alpha(false);
            self.resizer
                .resize(&src, &mut dst, &opts)
                .context("resize")?;
            Frame {
                w: tw,
                h: th,
                rgba: dst.into_vec(),
            }
        };
        timings.resize = t.elapsed();

        Ok(Decoded {
            frame,
            src_w: sw,
            src_h: sh,
            filter,
            scale,
            timings,
        })
    }
}

/// Phone and scanner output is frequently sideways. Ignoring this tag is the most
/// common "the viewer is broken" report, so it is applied unconditionally.
pub fn exif_orientation(bytes: &[u8]) -> u16 {
    let mut cursor = Cursor::new(bytes);
    match exif::Reader::new().read_from_container(&mut cursor) {
        Ok(e) => e
            .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
            .and_then(|f| f.value.get_uint(0))
            .unwrap_or(1) as u16,
        Err(_) => 1,
    }
}

fn apply_orientation(img: DynamicImage, orientation: u16) -> DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};

    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let mut img = RgbaImage::new(w, h);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255]);
        }
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(img)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn fits_within_the_viewport_preserving_aspect() {
        let mut p = Pipeline::new();
        let bytes = png_bytes(1280, 1791);
        let d = p
            .decode_fit(&bytes, Fit::new(800, 800), Duration::ZERO)
            .unwrap();
        assert_eq!((d.src_w, d.src_h), (1280, 1791));
        assert!(d.frame.h <= 800 && d.frame.w <= 800);
        // aspect ratio preserved within a rounding pixel
        let want = 1280.0 / 1791.0;
        let got = d.frame.w as f32 / d.frame.h as f32;
        assert!((want - got).abs() < 0.01, "{want} vs {got}");
        assert_eq!(d.frame.bytes(), (d.frame.w * d.frame.h * 4) as usize);
    }

    #[test]
    fn upscale_uses_the_upscale_filter() {
        let mut p = Pipeline::new();
        let bytes = png_bytes(100, 100);
        let d = p
            .decode_fit(&bytes, Fit::new(400, 400), Duration::ZERO)
            .unwrap();
        assert_eq!((d.frame.w, d.frame.h), (400, 400));
        assert_eq!(d.filter, Filter::Mitchell);

        let mut no_up = Fit::new(400, 400);
        no_up.allow_upscale = false;
        let d = p.decode_fit(&bytes, no_up, Duration::ZERO).unwrap();
        assert_eq!((d.frame.w, d.frame.h), (100, 100));
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        let mut p = Pipeline::new();
        assert!(
            p.decode_fit(b"not an image at all", Fit::new(100, 100), Duration::ZERO)
                .is_err()
        );
        // truncated PNG: header is valid, body is not
        let mut truncated = png_bytes(64, 64);
        truncated.truncate(40);
        assert!(
            p.decode_fit(&truncated, Fit::new(100, 100), Duration::ZERO)
                .is_err()
        );
    }

    #[test]
    fn user_rotation_swaps_the_axes() {
        let mut p = Pipeline::new();
        let bytes = png_bytes(100, 200);
        let mut fit = Fit::new(1000, 1000);
        fit.allow_upscale = false;
        fit.rot = 1;
        let d = p.decode_fit(&bytes, fit, Duration::ZERO).unwrap();
        assert_eq!((d.frame.w, d.frame.h), (200, 100));
        assert_eq!(
            (d.src_w, d.src_h),
            (200, 100),
            "src is reported post-rotation"
        );
    }

    #[test]
    fn missing_exif_is_orientation_one() {
        assert_eq!(exif_orientation(&png_bytes(8, 8)), 1);
        assert_eq!(exif_orientation(b"junk"), 1);
    }
}
