//! Pictures a reader attaches, and the small previews of pictures a reply names.
//!
//! An attachment is checked, scaled and re-encoded before `image.attach_bytes`, the same bounds the
//! Java client uses: at most 12 MB in, a side of 1600, and 2 MB of JPEG out. A preview is decoded
//! only down to a short side, and only a few are kept, so a long conversation does not hold every
//! picture.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Cursor;
use std::sync::Arc;

use image::ImageEncoder;

/// Bytes read from a file or a document before it is refused.
pub const MAX_UPLOAD_INPUT: usize = 12_000_000;
/// The same for a file sent as it is (`file.attach`).
pub const MAX_FILE: usize = 20_000_000;
/// The longest side sent to the Gateway.
pub const MAX_UPLOAD_EDGE: u32 = 1600;
/// JPEG bytes sent to the Gateway.
pub const MAX_UPLOAD_ENCODED: usize = 2_000_000;
/// The longest side of the chip beside the composer.
pub const THUMB_EDGE: u32 = 160;
/// The longest side of a preview inside a reply.
pub const PREVIEW_EDGE: u32 = 480;
/// A picture wider or taller than this is refused rather than decoded.
const MAX_SIDE: u32 = 24_000;
/// Pixels decoded at once, so a huge picture is refused before it is expanded.
const MAX_PIXELS: u64 = 24_000_000;
const JPEG_QUALITY: u8 = 86;

/// A decoded picture, its pixels in RGBA.
#[derive(Clone)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<Vec<u8>>,
}

impl std::fmt::Debug for Raster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Raster").field("width", &self.width).field("height", &self.height).field("bytes", &self.pixels.len()).finish()
    }
}

/// What `image.attach_bytes` is given, and the chip drawn while it is attached.
#[derive(Clone)]
pub struct Encoded {
    /// Standard base64, with no line breaks.
    pub base64: String,
    pub thumb: Raster,
}

impl std::fmt::Debug for Encoded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Encoded").field("base64_len", &self.base64.len()).field("thumb", &self.thumb).finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Jpeg,
    Png,
    Gif,
    Webp,
    /// What a screenshot is on the Windows clipboard.
    Bmp,
}

/// The picture kind of these bytes, from the header. Anything else is not attached or previewed.
pub fn sniff(bytes: &[u8]) -> bool {
    kind_of(bytes).is_some()
}

fn kind_of(bytes: &[u8]) -> Option<Kind> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(Kind::Jpeg)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(Kind::Png)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(Kind::Gif)
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some(Kind::Webp)
    } else if bytes.starts_with(b"BM") && bytes.len() > 26 {
        Some(Kind::Bmp)
    } else {
        None
    }
}

/// A file name safe to send and to show: the last segment, with control characters taken out.
pub fn attachment_name(name: &str) -> String {
    let base = name.trim().rsplit(['/', '\\']).next().unwrap_or("").trim();
    let clean: String = base.chars().filter(|c| !c.is_control()).take(80).collect();
    let clean = clean.trim().trim_matches('.').to_string();
    if clean.is_empty() { "photo.jpg".into() } else { clean }
}

/// Scales and re-encodes a picture for `image.attach_bytes`. `Err` is the notice to show.
pub fn encode_for_upload(raw: &[u8]) -> Result<Encoded, &'static str> {
    if raw.is_empty() || raw.len() > MAX_UPLOAD_INPUT || !sniff(raw) {
        return Err("画像を添付できませんでした");
    }
    let rgba = decode_rgba(raw)?;
    let (width, height) = (rgba.width(), rgba.height());
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err("画像を添付できませんでした");
    }
    let (nw, nh) = fit(width, height, MAX_UPLOAD_EDGE);
    let scaled = if (nw, nh) == (width, height) { rgba } else { image::imageops::resize(&rgba, nw, nh, image::imageops::FilterType::Triangle) };
    let (tw, th) = fit(nw, nh, THUMB_EDGE);
    let thumb = if (tw, th) == (nw, nh) { scaled.clone() } else { image::imageops::resize(&scaled, tw, th, image::imageops::FilterType::Triangle) };
    let rgb = image::DynamicImage::ImageRgba8(scaled).into_rgb8();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY)
        .write_image(rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
        .map_err(|_| "画像を添付できませんでした")?;
    if jpeg.is_empty() || jpeg.len() > MAX_UPLOAD_ENCODED {
        return Err("画像を添付できませんでした");
    }
    Ok(Encoded { base64: base64_encode(&jpeg), thumb: raster(thumb) })
}

/// A preview of a picture the Gateway returned, no side longer than `edge`.
pub fn decode_preview(raw: &[u8], edge: u32) -> Result<Raster, &'static str> {
    if raw.is_empty() || raw.len() > 8_000_000 || !sniff(raw) {
        return Err("画像を読み込めませんでした");
    }
    let rgba = decode_rgba(raw)?;
    let (width, height) = (rgba.width(), rgba.height());
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err("画像を読み込めませんでした");
    }
    let (nw, nh) = fit(width, height, edge.max(1));
    let scaled = if (nw, nh) == (width, height) { rgba } else { image::imageops::resize(&rgba, nw, nh, image::imageops::FilterType::Triangle) };
    Ok(raster(scaled))
}

fn decode_rgba(raw: &[u8]) -> Result<image::RgbaImage, &'static str> {
    let (width, height) = dimensions(raw).ok_or("画像を読み込めませんでした")?;
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err("画像を読み込めませんでした");
    }
    let reader = image::ImageReader::new(Cursor::new(raw)).with_guessed_format().map_err(|_| "画像を読み込めませんでした")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_PIXELS.saturating_mul(4));
    let mut reader = reader;
    reader.limits(limits);
    reader.decode().map(|img| img.into_rgba8()).map_err(|_| "画像を読み込めませんでした")
}

/// Width and height from the header, when the kind is one that is accepted.
fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    match kind_of(bytes)? {
        Kind::Png => png_size(bytes),
        Kind::Gif => gif_size(bytes),
        Kind::Jpeg => jpeg_size(bytes),
        Kind::Webp => webp_size(bytes),
        Kind::Bmp => bmp_size(bytes),
    }
}

/// The height is negative for rows from the top down. The oldest header, of 12 bytes, has shorter
/// sides.
fn bmp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(14..18)? == 12u32.to_le_bytes() {
        let side = |at: usize| Some(u32::from(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?)));
        return Some((side(18)?, side(20)?));
    }
    let side = |at: usize| Some(i32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?).unsigned_abs());
    Some((side(18)?, side(22)?))
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let ihdr = bytes.get(16..24)?;
    Some((u32::from_be_bytes(ihdr[0..4].try_into().ok()?), u32::from_be_bytes(ihdr[4..8].try_into().ok()?)))
}

fn gif_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let wh = bytes.get(6..10)?;
    Some((u32::from(u16::from_le_bytes(wh[0..2].try_into().ok()?)), u32::from(u16::from_le_bytes(wh[2..4].try_into().ok()?))))
}

fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 8 < bytes.len() {
        if bytes[i] != 0xFF {
            return None;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        let marker = *bytes.get(i)?;
        i += 1;
        if marker == 0xD8 || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        let len = u16::from_be_bytes(bytes.get(i..i + 2)?.try_into().ok()?) as usize;
        if len < 2 || i + len > bytes.len() {
            return None;
        }
        // Start of frame, other than the differential and lossless ones.
        let frame = matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF);
        if frame {
            let h = u16::from_be_bytes(bytes.get(i + 3..i + 5)?.try_into().ok()?);
            let w = u16::from_be_bytes(bytes.get(i + 5..i + 7)?.try_into().ok()?);
            return Some((u32::from(w), u32::from(h)));
        }
        i += len;
    }
    None
}

fn webp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let chunk = bytes.get(12..16)?;
    if chunk == b"VP8X" {
        let canvas = bytes.get(24..30)?;
        let w = 1 + u32::from(canvas[0]) + (u32::from(canvas[1]) << 8) + (u32::from(canvas[2]) << 16);
        let h = 1 + u32::from(canvas[3]) + (u32::from(canvas[4]) << 8) + (u32::from(canvas[5]) << 16);
        return Some((w, h));
    }
    if chunk == b"VP8 " {
        let frame = bytes.get(23..30)?;
        if &frame[0..3] != b"\x9d\x01\x2a" {
            return None;
        }
        let w = u32::from(u16::from_le_bytes(frame[3..5].try_into().ok()?)) & 0x3FFF;
        let h = u32::from(u16::from_le_bytes(frame[5..7].try_into().ok()?)) & 0x3FFF;
        return Some((w, h));
    }
    if chunk == b"VP8L" {
        // The chunk payload starts at offset 20. Its first byte is the signature; the size follows.
        if bytes.get(20) != Some(&0x2F) {
            return None;
        }
        let b = bytes.get(21..25)?;
        let bits = u32::from_le_bytes(b[0..4].try_into().ok()?);
        let w = (bits & 0x3FFF) + 1;
        let h = ((bits >> 14) & 0x3FFF) + 1;
        return Some((w, h));
    }
    None
}

fn fit(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let side = width.max(height);
    if side <= edge || side == 0 {
        return (width.max(1), height.max(1));
    }
    let ratio = f64::from(edge) / f64::from(side);
    let w = (f64::from(width) * ratio).round().max(1.0) as u32;
    let h = (f64::from(height) * ratio).round().max(1.0) as u32;
    (w, h)
}

fn raster(image: image::RgbaImage) -> Raster {
    Raster { width: image.width(), height: image.height(), pixels: Arc::new(image.into_raw()) }
}

/// Standard base64 with padding and no line breaks.
pub fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    let mut chunks = data.chunks_exact(3);
    for chunk in chunks.by_ref() {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        for shift in [18, 12, 6, 0] {
            out.push(TABLE[((n >> shift) & 63) as usize] as char);
        }
    }
    let rest = chunks.remainder();
    if rest.len() == 1 {
        let n = u32::from(rest[0]) << 16;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rest.len() == 2 {
        let n = (u32::from(rest[0]) << 16) | (u32::from(rest[1]) << 8);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push('=');
    }
    out
}

/// Where a reply's picture is in being shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaState {
    Absent,
    Loading,
    Ready,
    Failed,
}

/// The previews kept for the pictures on screen. At most `cap` are decoded; the oldest ready one
/// is dropped to make room.
#[derive(Debug)]
pub struct MediaCache {
    cap: usize,
    order: VecDeque<String>,
    ready: HashMap<String, Raster>,
    pending: HashSet<String>,
    failed: HashSet<String>,
}

impl MediaCache {
    pub fn new(cap: usize) -> Self {
        Self { cap: cap.max(1), order: VecDeque::new(), ready: HashMap::new(), pending: HashSet::new(), failed: HashSet::new() }
    }

    pub fn state(&self, path: &str) -> MediaState {
        if self.ready.contains_key(path) {
            MediaState::Ready
        } else if self.pending.contains(path) {
            MediaState::Loading
        } else if self.failed.contains(path) {
            MediaState::Failed
        } else {
            MediaState::Absent
        }
    }

    pub fn get(&self, path: &str) -> Option<&Raster> {
        self.ready.get(path)
    }

    pub fn loading(&self) -> usize {
        self.pending.len()
    }

    /// Starts a read of `path`. `false` when one is already kept, on its way, or has failed.
    pub fn begin(&mut self, path: &str) -> bool {
        if self.state(path) != MediaState::Absent {
            return false;
        }
        self.pending.insert(path.to_string());
        true
    }

    /// Tries a picture that failed again.
    pub fn retry(&mut self, path: &str) -> bool {
        if !self.failed.remove(path) {
            return false;
        }
        self.pending.insert(path.to_string());
        true
    }

    /// Keeps a preview. Paths no longer kept are returned, oldest first.
    pub fn store(&mut self, path: &str, image: Raster) -> Vec<String> {
        self.pending.remove(path);
        self.failed.remove(path);
        if self.ready.contains_key(path) {
            self.ready.insert(path.to_string(), image);
            return Vec::new();
        }
        let mut dropped = Vec::new();
        while self.ready.len() >= self.cap {
            let Some(old) = self.order.pop_front() else { break };
            if self.ready.remove(&old).is_some() {
                dropped.push(old);
            }
        }
        self.order.push_back(path.to_string());
        self.ready.insert(path.to_string(), image);
        dropped
    }

    pub fn fail(&mut self, path: &str) {
        self.pending.remove(path);
        if !self.ready.contains_key(path) {
            self.failed.insert(path.to_string());
        }
    }

    pub fn clear(&mut self) {
        self.order.clear();
        self.ready.clear();
        self.pending.clear();
        self.failed.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut image = image::RgbaImage::new(width, height);
        image.put_pixel(0, 0, image::Rgba([10, 20, 30, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(image).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn the_sides_of_a_bitmap_are_read_from_either_header() {
        // 2 by 1, 24 bits: the oldest header, and the one in use since.
        let row = [0u8, 0, 255, 0, 255, 0, 0, 0];
        let bitmap = |header: &[u8]| {
            let start = 14 + header.len() as u32;
            let mut file = b"BM".to_vec();
            file.extend((start + 8).to_le_bytes());
            file.extend([0; 4]);
            file.extend(start.to_le_bytes());
            file.extend(header);
            file.extend(row);
            file
        };
        let core = bitmap(&[12, 0, 0, 0, 2, 0, 1, 0, 1, 0, 24, 0]);
        let mut info = vec![40, 0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 1, 0, 24, 0];
        info.resize(40, 0);
        for file in [core, bitmap(&info)] {
            assert_eq!(dimensions(&file), Some((2, 1)));
            assert_eq!(decode_rgba(&file).map(|image| image.dimensions()), Ok((2, 1)));
        }
    }

    #[test]
    fn a_png_is_reencoded_as_jpeg_within_the_bounds() {
        let encoded = encode_for_upload(&png(32, 8)).unwrap();
        assert!(encoded.base64.len() > 16);
        assert!(!encoded.base64.contains('\n'));
        assert!(encoded.thumb.width <= THUMB_EDGE && encoded.thumb.height <= THUMB_EDGE);
        assert_eq!(encoded.thumb.pixels.len(), encoded.thumb.width as usize * encoded.thumb.height as usize * 4);
        let jpeg = crate::net::base64(&encoded.base64).unwrap();
        assert!(sniff(&jpeg));
        assert!(jpeg.len() <= MAX_UPLOAD_ENCODED);
        let preview = decode_preview(&jpeg, PREVIEW_EDGE).unwrap();
        assert!(preview.width <= PREVIEW_EDGE && preview.height <= PREVIEW_EDGE);
    }

    #[test]
    fn a_wide_picture_is_scaled_down_before_it_is_sent() {
        let encoded = encode_for_upload(&png(1800, 20)).unwrap();
        let jpeg = crate::net::base64(&encoded.base64).unwrap();
        let (w, h) = dimensions(&jpeg).unwrap();
        assert!(w <= MAX_UPLOAD_EDGE && h <= MAX_UPLOAD_EDGE);
        assert!(w > h);
    }

    #[test]
    fn what_is_not_a_picture_or_is_too_big_is_refused() {
        assert!(encode_for_upload(b"hello").is_err());
        assert!(encode_for_upload(&[]).is_err());
        assert!(encode_for_upload(&[0x89, b'P', b'N', b'G']).is_err());
        let mut big = png(8, 8);
        big.resize(MAX_UPLOAD_INPUT + 1, 0);
        assert!(encode_for_upload(&big).is_err());
        assert_eq!(attachment_name(" ../a/b.png "), "b.png");
        assert_eq!(attachment_name("   "), "photo.jpg");
        assert_eq!(attachment_name("C:\\img\\写真.jpg"), "写真.jpg");
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
        assert_eq!(base64_encode(b"a"), "YQ==");
    }

    #[test]
    fn a_lossless_webp_signature_is_the_first_payload_byte() {
        let mut bytes = vec![0u8; 25];
        bytes[0..4].copy_from_slice(b"RIFF");
        bytes[8..12].copy_from_slice(b"WEBP");
        bytes[12..16].copy_from_slice(b"VP8L");
        bytes[20] = 0x2F;
        bytes[21] = 1; // width - 1
        assert_eq!(dimensions(&bytes), Some((2, 1)));
        bytes[20] = 0x00;
        assert_eq!(dimensions(&bytes), None);
    }

    #[test]
    fn a_preview_is_fetched_once_and_the_oldest_is_dropped() {
        let mut cache = MediaCache::new(2);
        assert_eq!(cache.state("/a.png"), MediaState::Absent);
        assert!(cache.begin("/a.png"));
        assert!(!cache.begin("/a.png"));
        assert_eq!(cache.state("/a.png"), MediaState::Loading);
        cache.fail("/a.png");
        assert_eq!(cache.state("/a.png"), MediaState::Failed);
        assert!(!cache.begin("/a.png"));
        assert!(cache.retry("/a.png"));
        let pixel = || Raster { width: 1, height: 1, pixels: Arc::new(vec![0, 0, 0, 255]) };
        assert!(cache.store("/a.png", pixel()).is_empty());
        assert_eq!(cache.state("/a.png"), MediaState::Ready);
        cache.store("/b.png", pixel());
        let dropped = cache.store("/c.png", pixel());
        assert_eq!(dropped, vec!["/a.png".to_string()]);
        assert_eq!(cache.state("/a.png"), MediaState::Absent);
        assert!(cache.get("/c.png").is_some());
        cache.clear();
        assert_eq!(cache.loading(), 0);
        assert_eq!(cache.state("/c.png"), MediaState::Absent);
    }
}
