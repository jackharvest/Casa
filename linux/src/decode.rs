//! Turning files into upright RGBA pixels.
//!
//! The pure-Rust `image` crate covers the common formats; HEIC/HEIF/AVIF go
//! through the system libheif (the same library Dolphin's thumbnailer uses),
//! and SVG through resvg. EXIF orientation is applied here, once, so
//! everything downstream sees the photograph the right way up.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::Duration;

use fast_image_resize as fir;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageReader, RgbaImage};

/// Larger than any texture a GPU will take; past this we downscale even the
/// "full resolution" copy.
pub const MAX_TEXTURE: u32 = 16384;

/// The most memory one animation may occupy before we give up and show its
/// first frame.
const ANIMATION_BUDGET: u64 = 512 * 1024 * 1024;

pub struct Frame {
    pub rgba: RgbaImage,
    pub delay: Duration,
}

pub struct Decoded {
    pub frames: Vec<Frame>,
    /// The photograph's real pixel size, upright.
    pub native: (u32, u32),
    pub has_alpha: bool,
}

fn ext(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Decodes `path`. With a `budget`, the pixels are scaled down to fit inside
/// it (never up); without one they are full size.
pub fn decode(path: &Path, budget: Option<(u32, u32)>) -> Result<Decoded, String> {
    let budget = budget.unwrap_or((MAX_TEXTURE, MAX_TEXTURE));
    let budget = (budget.0.clamp(1, MAX_TEXTURE), budget.1.clamp(1, MAX_TEXTURE));
    match ext(path).as_str() {
        "svg" | "svgz" => decode_svg(path, budget),
        "heic" | "heif" | "hif" | "avif" => decode_heif(path, budget),
        "jpg" | "jpeg" | "jpe" | "jfif" => decode_jpeg(path, budget).or_else(|_| decode_still(path, budget)),
        "gif" | "webp" | "png" | "apng" => match decode_animation(path)? {
            Some(d) => Ok(d),
            None => decode_still(path, budget),
        },
        _ => decode_still(path, budget),
    }
}

fn open_reader(path: &Path) -> Result<ImageReader<BufReader<File>>, String> {
    let mut reader = ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    reader.no_limits();
    Ok(reader)
}

/// JPEG through libjpeg-turbo, which can decode straight to ½, ¼ or ⅛ size
/// in the DCT domain: a 24 MP photo for a 1440p screen decodes at a quarter
/// of the pixels, and a thumbnail at an eighth, several times faster than a
/// full decode followed by a resize.
fn decode_jpeg(path: &Path, budget: (u32, u32)) -> Result<Decoded, String> {
    use image::metadata::Orientation;
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    // Headers only, for the EXIF orientation.
    let orientation = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(&data))
        .and_then(|mut d| d.orientation())
        .unwrap_or(Orientation::NoTransforms);
    let mut tj = turbojpeg::Decompressor::new().map_err(|e| e.to_string())?;
    let header = tj.read_header(&data).map_err(|e| e.to_string())?;
    let (w, h) = (header.width as u32, header.height as u32);
    let sideways = matches!(
        orientation,
        Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH
    );
    let native = if sideways { (h, w) } else { (w, h) };
    // The smallest DCT scale that still covers the budget, so the final
    // resize only ever shrinks.
    let need = (budget.0 as f64 / native.0 as f64).min(budget.1 as f64 / native.1 as f64).min(1.0);
    let mut factor = turbojpeg::ScalingFactor::new(1, 1);
    for denom in [8usize, 4, 2] {
        if 1.0 / denom as f64 >= need {
            factor = turbojpeg::ScalingFactor::new(1, denom);
            break;
        }
    }
    tj.set_scaling_factor(factor).map_err(|e| e.to_string())?;
    let scaled = header.scaled(factor);
    let mut image = turbojpeg::Image {
        pixels: vec![0u8; scaled.width * scaled.height * 4],
        width: scaled.width,
        pitch: scaled.width * 4,
        height: scaled.height,
        format: turbojpeg::PixelFormat::RGBA,
    };
    tj.decompress(&data, image.as_deref_mut()).map_err(|e| e.to_string())?;
    let rgba = RgbaImage::from_raw(scaled.width as u32, scaled.height as u32, image.pixels).ok_or("bad buffer")?;
    let mut img = DynamicImage::ImageRgba8(rgba);
    img.apply_orientation(orientation);
    let rgba = fit_within(img, budget);
    Ok(Decoded { frames: vec![Frame { rgba, delay: Duration::ZERO }], native, has_alpha: false })
}

fn decode_still(path: &Path, budget: (u32, u32)) -> Result<Decoded, String> {
    let reader = open_reader(path)?;
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    img.apply_orientation(orientation);
    let native = (img.width(), img.height());
    let has_alpha = img.color().has_alpha();
    let rgba = fit_within(img, budget);
    let has_alpha = has_alpha && rgba.pixels().any(|p| p.0[3] < 255);
    Ok(Decoded { frames: vec![Frame { rgba, delay: Duration::ZERO }], native, has_alpha })
}

/// GIF, animated WebP and APNG. `None` means "a still; decode it normally".
fn decode_animation(path: &Path) -> Result<Option<Decoded>, String> {
    let open = || File::open(path).map(BufReader::new).map_err(|e| e.to_string());
    let frames = match ext(path).as_str() {
        "gif" => {
            let d = image::codecs::gif::GifDecoder::new(open()?).map_err(|e| e.to_string())?;
            d.into_frames()
        }
        "webp" => {
            let d = image::codecs::webp::WebPDecoder::new(open()?).map_err(|e| e.to_string())?;
            if !d.has_animation() {
                return Ok(None);
            }
            d.into_frames()
        }
        _ => {
            let d = image::codecs::png::PngDecoder::new(open()?).map_err(|e| e.to_string())?;
            if !d.is_apng().unwrap_or(false) {
                return Ok(None);
            }
            d.apng().map_err(|e| e.to_string())?.into_frames()
        }
    };
    let mut out = Vec::new();
    let mut bytes = 0u64;
    for frame in frames {
        let frame = frame.map_err(|e| e.to_string())?;
        let (n, d) = frame.delay().numer_denom_ms();
        let ms = if d == 0 { 100.0 } else { n as f64 / d as f64 };
        // Browsers treat 0–10 ms frames as 100 ms; so do we, or a lot of old
        // GIFs play at warp speed.
        let ms = if ms <= 10.0 { 100.0 } else { ms };
        let rgba = frame.into_buffer();
        bytes += rgba.as_raw().len() as u64;
        out.push(Frame { rgba, delay: Duration::from_secs_f64(ms / 1000.0) });
        if bytes > ANIMATION_BUDGET {
            out.truncate(1);
            break;
        }
    }
    if out.len() <= 1 {
        return Ok(None);
    }
    let native = (out[0].rgba.width(), out[0].rgba.height());
    let has_alpha = out.iter().any(|f| f.rgba.pixels().any(|p| p.0[3] < 255));
    Ok(Some(Decoded { frames: out, native, has_alpha }))
}

fn decode_heif(path: &Path, budget: (u32, u32)) -> Result<Decoded, String> {
    use libheif_rs::{ColorSpace, HeifContext, LibHeif, RgbChroma};
    let lib = LibHeif::new();
    let ctx = HeifContext::read_from_file(path.to_str().ok_or("bad path")?).map_err(|e| e.to_string())?;
    let handle = ctx.primary_image_handle().map_err(|e| e.to_string())?;
    // libheif applies the container's rotation and mirroring by default,
    // which for HEIF is authoritative over any EXIF orientation.
    let image = lib
        .decode(&handle, ColorSpace::Rgb(RgbChroma::Rgba), None)
        .map_err(|e| e.to_string())?;
    let planes = image.planes();
    let plane = planes.interleaved.ok_or("no interleaved plane")?;
    let (w, h) = (plane.width, plane.height);
    let mut buf = Vec::with_capacity((w * h * 4) as usize);
    for row in 0..h as usize {
        let start = row * plane.stride;
        buf.extend_from_slice(&plane.data[start..start + w as usize * 4]);
    }
    let rgba = RgbaImage::from_raw(w, h, buf).ok_or("bad buffer")?;
    let has_alpha = handle.has_alpha_channel() && rgba.pixels().any(|p| p.0[3] < 255);
    let rgba = fit_within(DynamicImage::ImageRgba8(rgba), budget);
    Ok(Decoded { frames: vec![Frame { rgba, delay: Duration::ZERO }], native: (w, h), has_alpha })
}

fn decode_svg(path: &Path, budget: (u32, u32)) -> Result<Decoded, String> {
    use resvg::{tiny_skia, usvg};
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut opt = usvg::Options::default();
    opt.resources_dir = path.parent().map(Path::to_path_buf);
    let tree = usvg::Tree::from_data(&data, &opt, &usvg::Resolvers::default()).map_err(|e| e.to_string())?;
    let size = tree.size();
    let (iw, ih) = (size.width().max(1.0), size.height().max(1.0));
    // A vector has no pixel size of its own. Treat a little 24 px icon as a
    // drawing worth looking at rather than a speck in the middle of the screen.
    let grow = (1024.0 / iw.max(ih)).max(1.0);
    let native = ((iw * grow).round() as u32, (ih * grow).round() as u32);
    let k = (budget.0 as f32 / native.0 as f32).min(budget.1 as f32 / native.1 as f32).min(1.0);
    let (w, h) = (((native.0 as f32 * k).round() as u32).max(1), ((native.1 as f32 * k).round() as u32).max(1));
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or("svg too large")?;
    let transform = tiny_skia::Transform::from_scale(w as f32 / iw, h as f32 / ih);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    // tiny-skia is premultiplied; the GPU path expects straight alpha.
    let mut buf = pixmap.take();
    for px in buf.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let rgba = RgbaImage::from_raw(w, h, buf).ok_or("bad buffer")?;
    let has_alpha = rgba.pixels().any(|p| p.0[3] < 255);
    Ok(Decoded { frames: vec![Frame { rgba, delay: Duration::ZERO }], native, has_alpha })
}

/// Scales down (never up) to fit inside `budget`, with a proper filter.
pub fn fit_within(img: DynamicImage, budget: (u32, u32)) -> RgbaImage {
    let (w, h) = (img.width(), img.height());
    let k = (budget.0 as f64 / w as f64).min(budget.1 as f64 / h as f64);
    if k >= 1.0 {
        return img.into_rgba8();
    }
    let nw = ((w as f64 * k).round() as u32).max(1);
    let nh = ((h as f64 * k).round() as u32).max(1);
    resize(img.into_rgba8(), nw, nh)
}

pub fn resize(src: RgbaImage, nw: u32, nh: u32) -> RgbaImage {
    let src = DynamicImage::ImageRgba8(src);
    let mut dst = DynamicImage::ImageRgba8(RgbaImage::new(nw, nh));
    let options = fir::ResizeOptions::new()
        .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::CatmullRom));
    let mut resizer = fir::Resizer::new();
    match resizer.resize(&src, &mut dst, &options) {
        Ok(()) => dst.into_rgba8(),
        Err(_) => src.resize_exact(nw, nh, image::imageops::FilterType::Triangle).into_rgba8(),
    }
}

// ---------------------------------------------------------------------------
// Thumbnails, shared with Dolphin through the freedesktop.org thumbnail cache:
// what Dolphin has already made opens instantly, and what we make, Dolphin
// gets for free.

pub const THUMB_SIZE: u32 = 256;

pub fn thumbnail(path: &Path) -> Result<RgbaImage, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let uri = crate::platform::file_uri(path);
    let key = format!("{:x}.png", md5::compute(uri.as_bytes()));
    let root = crate::platform::cache_home().join("thumbnails");

    for dir in ["large", "x-large", "xx-large"] {
        let candidate = root.join(dir).join(&key);
        if let Some(img) = read_cached_thumb(&candidate, mtime) {
            return Ok(fit_within(DynamicImage::ImageRgba8(img), (THUMB_SIZE, THUMB_SIZE)));
        }
    }

    let decoded = decode(path, Some((THUMB_SIZE, THUMB_SIZE)))?;
    let first = decoded.frames.into_iter().next().ok_or("no frames")?.rgba;
    let thumb = fit_within(DynamicImage::ImageRgba8(first), (THUMB_SIZE, THUMB_SIZE));
    // Thumbnails of the thumbnail cache itself would be silly.
    if !path.starts_with(&root) {
        let _ = write_cached_thumb(&root.join("large"), &key, &thumb, &uri, mtime, meta.len());
    }
    Ok(thumb)
}

fn read_cached_thumb(path: &Path, mtime: u64) -> Option<RgbaImage> {
    let file = File::open(path).ok()?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let fresh = reader
        .info()
        .uncompressed_latin1_text
        .iter()
        .any(|t| t.keyword == "Thumb::MTime" && t.text.trim() == mtime.to_string());
    if !fresh {
        return None;
    }
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    let (w, h) = (info.width, info.height);
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        _ => return None,
    };
    RgbaImage::from_raw(w, h, rgba)
}

fn write_cached_thumb(dir: &Path, key: &str, img: &RgbaImage, uri: &str, mtime: u64, size: u64) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let tmp = dir.join(format!(".{key}.casa-{}", std::process::id()));
    {
        let file = File::create(&tmp)?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), img.width(), img.height());
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let text = |e: &mut png::Encoder<_>, k: &str, v: String| e.add_text_chunk(k.to_string(), v);
        text(&mut enc, "Thumb::URI", uri.to_string()).map_err(std::io::Error::other)?;
        text(&mut enc, "Thumb::MTime", mtime.to_string()).map_err(std::io::Error::other)?;
        text(&mut enc, "Thumb::Size", size.to_string()).map_err(std::io::Error::other)?;
        text(&mut enc, "Software", "Casa".to_string()).map_err(std::io::Error::other)?;
        let mut writer = enc.write_header().map_err(std::io::Error::other)?;
        writer.write_image_data(img.as_raw()).map_err(std::io::Error::other)?;
    }
    std::fs::rename(&tmp, dir.join(key))
}
