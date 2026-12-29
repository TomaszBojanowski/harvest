// SPDX-License-Identifier: GPL-3.0-or-later
// From Kadr: src/thumbs/mod.rs (e79beaa), adapted: previews of RW2 files and videos, HEIC through GdkPixbuf, cover instead of fit, a thumbnail taken from the cache marked as used for its cleaning, no marker after an error of reading, which a card taken out gives.

//! Thumbnails, from Kadr: generation, a disk cache and a pool of threads.
//! Returns pixels; turning them into textures is the job of the window.
//!
//! A photo's thumbnail is the preview its camera embedded: the MPF preview
//! of a JPEG (1620×1080 from the S5II), the JPEG inside an RW2, the largest
//! preview Exiv2 finds in another RAW; a JPEG without one is decoded at a
//! reduced DCT scale, a HEIC or a PNG whole. A video's is its first frame, through
//! GStreamer (PLAN.md 4.2). They are cached in `~/.cache` by path, size and
//! mtime, so a card inserted again shows at once; those unused for 30 days
//! go (`age`).

mod age;
mod lru;
mod pool;
mod system;
mod video;

pub(crate) use age::remove_unused_in_background;
pub(crate) use lru::ByteLru;
pub(crate) use pool::{ThumbJob, ThumbPool, stop_all};

use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageFormat, RgbImage};
use sha2::{Digest, Sha256};
use turbojpeg::{Decompressor, PixelFormat, ScalingFactor};

use crate::jpeg;
use crate::metadata::{self, InMemory};
use crate::scan::{self, Kind};

/// Longer side of a stored thumbnail, in pixels.
pub(crate) const THUMB_SIZE: u32 = 512;
/// The longer side of a photo shown large, at most.
const LARGE_SIZE: u32 = 1920;
const JPEG_QUALITY: u8 = 85;
/// Part of the cache folder's name: another version makes every thumbnail
/// again, lazily, as the tiles show.
const CACHE_VERSION: u32 = 1;
/// The header segments of a JPEG at once (see `metadata::head`).
const HEAD_BUFFER: usize = 72 * 1024;

/// Identifies one version of one file. A changed file gets a new key, so the
/// cache never needs invalidating.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ThumbKey {
    pub(crate) path: PathBuf,
    pub(crate) size: u64,
    pub(crate) mtime_ns: i128,
}

impl ThumbKey {
    /// SHA-256 of path, size and mtime, as 64 hex digits.
    pub(crate) fn digest(&self) -> String {
        let mut h = Sha256::new();
        h.update(self.path.as_os_str().as_encoded_bytes());
        h.update([0]);
        h.update(self.size.to_le_bytes());
        h.update(self.mtime_ns.to_le_bytes());
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// `<cache_root>/512-v1/<first two hex digits>/<digest>.jpg`
pub(crate) fn cache_path(cache_root: &Path, key: &ThumbKey) -> PathBuf {
    let digest = key.digest();
    cache_root
        .join(format!("{THUMB_SIZE}-v{CACHE_VERSION}"))
        .join(&digest[..2])
        .join(format!("{digest}.jpg"))
}

/// RGB pixels, 3 bytes each, rows without padding.
#[derive(Debug)]
pub(crate) struct Thumbnail {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgb: Vec<u8>,
}

#[derive(Debug)]
pub(crate) enum ThumbError {
    Io(io::Error),
    Jpeg(jpeg::JpegError),
    Decode(image::ImageError),
    Turbo(turbojpeg::Error),
    Meta(metadata::Error),
    System(gtk::glib::Error),
    Video(String),
    /// An earlier attempt for this version of the file failed (marker in
    /// the cache); not tried again until the file changes.
    FailedBefore,
    /// The file has no usable embedded preview.
    NoPreview,
}

impl fmt::Display for ThumbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Jpeg(e) => write!(f, "{e}"),
            Self::Decode(e) => write!(f, "{e}"),
            Self::Turbo(e) => write!(f, "{e}"),
            Self::Meta(e) => write!(f, "{e}"),
            Self::System(e) => write!(f, "{e}"),
            Self::Video(e) => write!(f, "{e}"),
            Self::FailedBefore => write!(f, "failed before"),
            Self::NoPreview => write!(f, "no embedded preview"),
        }
    }
}

impl std::error::Error for ThumbError {}

impl From<io::Error> for ThumbError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<jpeg::JpegError> for ThumbError {
    fn from(e: jpeg::JpegError) -> Self {
        Self::Jpeg(e)
    }
}

impl From<image::ImageError> for ThumbError {
    fn from(e: image::ImageError) -> Self {
        Self::Decode(e)
    }
}

impl From<turbojpeg::Error> for ThumbError {
    fn from(e: turbojpeg::Error) -> Self {
        Self::Turbo(e)
    }
}

impl From<metadata::Error> for ThumbError {
    fn from(e: metadata::Error) -> Self {
        Self::Meta(e)
    }
}

/// Marker of a failed attempt, next to where the thumbnail would be. The
/// extension changes when more kinds of files can be decoded: a marker
/// of another one, as `fail` of PNG files, does not count, and goes with
/// the thumbnails nobody uses.
fn failure_marker(cached: &Path) -> PathBuf {
    cached.with_extension("failed")
}

/// The thumbnail in the file `cached`, which is marked as used.
fn from_cache(cached: &Path) -> Option<Thumbnail> {
    let data = fs::read(cached).ok()?;
    match image::load_from_memory_with_format(&data, ImageFormat::Jpeg) {
        Ok(img) => {
            if let Err(e) = age::mark_used(cached, std::time::SystemTime::now()) {
                eprintln!("harvest: cannot mark {} as used: {e}", cached.display());
            }
            Some(into_thumbnail(img))
        }
        Err(e) => {
            eprintln!("harvest: damaged thumbnail {}: {e}", cached.display());
            None
        }
    }
}

/// Returns the cached thumbnail, or generates and caches it. A failure
/// leaves a marker, so that the next request (e.g. at the next start) does
/// not try again; a changed file has another key and is tried again. A
/// video, a HEIC or a PNG leaves none: a decoder installed later may read
/// it. Nor does an error of reading: a card taken out gives one, and the
/// same file reads well once the card is back.
pub(crate) fn load_or_generate(cache_root: &Path, key: &ThumbKey) -> Result<Thumbnail, ThumbError> {
    let cached = cache_path(cache_root, key);
    if let Some(thumbnail) = from_cache(&cached) {
        return Ok(thumbnail);
    }
    let marker = failure_marker(&cached);
    if marker.exists() {
        return Err(ThumbError::FailedBefore);
    }
    let img = match generate(&key.path, THUMB_SIZE) {
        Ok(img) => img,
        Err(e) => {
            let read = matches!(
                &e,
                ThumbError::Io(_) | ThumbError::Jpeg(jpeg::JpegError::Io(_))
            );
            let decoder = matches!(&e, ThumbError::System(_))
                || scan::kind_of(&key.path) == Some(Kind::Video);
            if !read && !decoder {
                let _ = fs::create_dir_all(marker.parent().expect("cache path has a parent"));
                let _ = File::create(&marker);
            }
            return Err(e);
        }
    };
    if let Err(e) = store(&cached, &img) {
        eprintln!("harvest: cannot store thumbnail {}: {e}", cached.display());
    }
    Ok(into_thumbnail(img))
}

/// The thumbnail of `key` from the cache, or made from `copy`, a verified
/// copy of the same file on the disk, and cached under `key`: the file of
/// `key` (on a card) is not read (D45). A failure leaves no marker, as the
/// file itself may still give one.
pub(crate) fn from_copy(
    cache_root: &Path,
    key: &ThumbKey,
    copy: &Path,
) -> Result<Thumbnail, ThumbError> {
    let cached = cache_path(cache_root, key);
    if let Some(thumbnail) = from_cache(&cached) {
        return Ok(thumbnail);
    }
    let img = generate(copy, THUMB_SIZE)?;
    if let Err(e) = store(&cached, &img) {
        eprintln!("harvest: cannot store thumbnail {}: {e}", cached.display());
    }
    Ok(into_thumbnail(img))
}

/// The photo at `path` large: the preview its camera embedded as it is, up
/// to `LARGE_SIZE`, or else the photo scaled down to that; of a video its
/// first frame. Nothing is kept.
pub(crate) fn large(path: &Path) -> Result<Thumbnail, ThumbError> {
    generate(path, LARGE_SIZE).map(into_thumbnail)
}

/// Scaled to fit `size` with Lanczos3 (never enlarged, not sharpened) and
/// rotated according to EXIF.
fn generate(path: &Path, size: u32) -> Result<DynamicImage, ThumbError> {
    let (decoded, orientation) = match scan::kind_of(path) {
        Some(Kind::Video) => (video::first_frame(path, size)?, 1),
        Some(Kind::Raw) => raw_source(path, size)?,
        _ => match jpeg_source(path, size) {
            Err(ThumbError::Jpeg(jpeg::JpegError::NotJpeg)) => other_source(path, size)?,
            other => other?,
        },
    };
    let mut img = if decoded.width().max(decoded.height()) > size {
        decoded.resize(size, size, FilterType::Lanczos3)
    } else {
        decoded
    };
    if let Some(o) = Orientation::from_exif(orientation) {
        img.apply_orientation(o);
    }
    Ok(img)
}

/// A JPEG as decoded pixels (not yet rotated) and its EXIF orientation:
/// the camera's MPF preview when it passes validation, otherwise the whole
/// photo decoded at a reduced DCT scale.
fn jpeg_source(path: &Path, size: u32) -> Result<(DynamicImage, u8), ThumbError> {
    let file = metadata::head::open(path)?;
    let file_len = file.metadata()?.len();
    let mut reader = BufReader::with_capacity(HEAD_BUFFER, file);
    let info = jpeg::read_info(&mut reader)?;
    let orientation = info
        .exif
        .as_deref()
        .and_then(jpeg::orientation)
        .unwrap_or(1);
    let decoded = match jpeg::find_preview(&mut reader, file_len, &info, THUMB_SIZE) {
        Some(preview) => decode_scaled(&preview.data, size)?,
        None => {
            reader.seek(SeekFrom::Start(0))?;
            let mut data = Vec::with_capacity(usize::try_from(file_len).unwrap_or(0));
            reader.read_to_end(&mut data)?;
            decode_scaled(&data, size)?
        }
    };
    Ok((decoded, orientation))
}

/// A RAW file's embedded JPEG: read directly from an RW2 (as for its EXIF,
/// see `metadata::head`), through Exiv2 from anything else.
fn raw_source(path: &Path, size: u32) -> Result<(DynamicImage, u8), ThumbError> {
    let file = metadata::head::open(path)?;
    let Some((start, end)) = metadata::head::rw2_jpeg(&file)? else {
        return exiv2_preview(path, size);
    };
    let len = usize::try_from(end.saturating_sub(start)).map_err(io::Error::other)?;
    let mut data = vec![0; len];
    std::os::unix::fs::FileExt::read_exact_at(&file, &mut data, start)?;
    let info = jpeg::read_info(&mut Cursor::new(&data))?;
    let orientation = info
        .exif
        .as_deref()
        .and_then(jpeg::orientation)
        .unwrap_or(1);
    Ok((decode_scaled(&data, size)?, orientation))
}

/// A photo that is no JPEG: a HEIC whole, of anything else the preview in
/// it, or it whole when it has none, as a PNG.
fn other_source(path: &Path, size: u32) -> Result<(DynamicImage, u8), ThumbError> {
    if !system::is_boxed(path)? {
        match exiv2_preview(path, size) {
            Err(ThumbError::NoPreview | ThumbError::Meta(_)) => {}
            found => return found,
        }
    }
    Ok((system::picture(path)?, 1))
}

/// The largest JPEG preview Exiv2 finds, and the orientation of the photo:
/// embedded previews are stored unrotated, like the raw data.
fn exiv2_preview(path: &Path, size: u32) -> Result<(DynamicImage, u8), ThumbError> {
    let m = InMemory::new(metadata::read_whole(path)?)?;
    let best = m
        .previews()
        .into_iter()
        .filter(|p| p.mime_type == "image/jpeg")
        .max_by_key(|p| u64::from(p.width) * u64::from(p.height))
        .ok_or(ThumbError::NoPreview)?;
    let data = m.preview_data(best.index)?;
    let orientation = m.orientation().ok().flatten().unwrap_or(1);
    Ok((decode_scaled(&data, size)?, orientation))
}

/// Decodes a JPEG at the smallest scale n/8 that still gives at least
/// `size` pixels on the longer side (like digiKam's `loadJPEGScaled`): the
/// 1620×1080 preview of the S5II at 4/8 for a thumbnail, which leaves
/// Lanczos3 a quarter of the pixels to scale.
fn decode_scaled(data: &[u8], size: u32) -> Result<DynamicImage, ThumbError> {
    let mut decompressor = Decompressor::new()?;
    let header = decompressor.read_header(data)?;
    let long_edge = header.width.max(header.height);
    let factor = (1..=8)
        .map(|n| ScalingFactor::new(n, 8))
        .find(|f| f.scale(long_edge) >= size as usize)
        .unwrap_or(ScalingFactor::ONE);
    decompressor.set_scaling_factor(factor)?;
    let scaled = header.scaled(factor);
    let mut image = turbojpeg::Image {
        pixels: vec![0u8; 3 * scaled.width * scaled.height],
        width: scaled.width,
        pitch: 3 * scaled.width,
        height: scaled.height,
        format: PixelFormat::RGB,
    };
    decompressor.decompress(data, image.as_deref_mut())?;
    let rgb = RgbImage::from_raw(scaled.width as u32, scaled.height as u32, image.pixels)
        .ok_or_else(|| ThumbError::Io(io::Error::other("decoded image has a wrong size")))?;
    Ok(DynamicImage::ImageRgb8(rgb))
}

/// Writes through a temporary file in the same folder, then renames, so a
/// reader never sees a half-written thumbnail.
fn store(path: &Path, img: &DynamicImage) -> io::Result<()> {
    let dir = path.parent().expect("cache path has a parent");
    fs::create_dir_all(dir)?;
    let rgb = img.to_rgb8();
    let mut data = Vec::new();
    JpegEncoder::new_with_quality(&mut data, JPEG_QUALITY)
        .encode_image(&rgb)
        .map_err(io::Error::other)?;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = File::create(&tmp)
        .and_then(|mut f| f.write_all(&data))
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// The size `width`×`height` scaled to cover `bounds`: the smallest with
/// its proportions that is at least as wide and as high, at least 1×1.
pub(crate) fn cover(width: u32, height: u32, bounds: (u32, u32)) -> (u32, u32) {
    let (w, h) = (u64::from(width.max(1)), u64::from(height.max(1)));
    let (bw, bh) = (u64::from(bounds.0.max(1)), u64::from(bounds.1.max(1)));
    // The side that touches the bounds, the other one rounded up.
    let (cw, ch) = if w * bh >= h * bw {
        ((w * bh).div_ceil(h), bh)
    } else {
        (bw, (h * bw).div_ceil(w))
    };
    (cw.max(1) as u32, ch.max(1) as u32)
}

/// `thumb` scaled down with Lanczos3 to cover `bounds`, then cut to them
/// around its middle, so that a tile draws it pixel for pixel. Never
/// enlarged: in larger bounds the GPU scales it up.
pub(crate) fn covered(thumb: Thumbnail, bounds: (u32, u32)) -> Thumbnail {
    let (width, height) = cover(thumb.width, thumb.height, bounds);
    if width >= thumb.width || height >= thumb.height {
        return thumb;
    }
    let rgb = RgbImage::from_raw(thumb.width, thumb.height, thumb.rgb)
        .expect("a thumbnail holds width × height RGB pixels");
    let scaled = image::imageops::resize(&rgb, width, height, FilterType::Lanczos3);
    let (cut_w, cut_h) = (bounds.0.min(width), bounds.1.min(height));
    let cut = image::imageops::crop_imm(
        &scaled,
        (width - cut_w) / 2,
        (height - cut_h) / 2,
        cut_w,
        cut_h,
    )
    .to_image();
    Thumbnail {
        width: cut_w,
        height: cut_h,
        rgb: cut.into_raw(),
    }
}

fn into_thumbnail(img: DynamicImage) -> Thumbnail {
    let rgb = img.into_rgb8();
    Thumbnail {
        width: rgb.width(),
        height: rgb.height(),
        rgb: rgb.into_raw(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jpeg::testutil::*;
    use crate::testutil::TestDir;

    fn key_for(path: &Path) -> ThumbKey {
        let meta = fs::metadata(path).unwrap();
        ThumbKey {
            path: path.to_path_buf(),
            size: meta.len(),
            mtime_ns: 1,
        }
    }

    fn camera_jpeg(orientation: u16) -> Vec<u8> {
        let main = insert_segments(
            &encode_jpeg(1200, 800),
            &[(
                0xE1,
                exif_payload(&tiff_with_orientation(Order::Little, orientation)),
            )],
        );
        with_mpf_preview(&main, &encode_jpeg(810, 540), Order::Little)
    }

    #[test]
    fn a_thumbnail_made_from_a_copy_is_cached_for_the_original() {
        let dir = TestDir::new();
        let copy = dir.write("out/P1.JPG", &camera_jpeg(1));
        // The original is on a card that is not read: it is not even there.
        let original = ThumbKey {
            path: dir.path().join("card/DCIM/P1.JPG"),
            size: fs::metadata(&copy).unwrap().len(),
            mtime_ns: 7,
        };
        let cache = dir.path().join("cache");
        let thumb = from_copy(&cache, &original, &copy).unwrap();
        assert_eq!((thumb.width, thumb.height), (512, 341));
        assert!(cache_path(&cache, &original).is_file());
        // Once cached, the copy is not needed.
        fs::remove_file(&copy).unwrap();
        assert!(from_copy(&cache, &original, &copy).is_ok());
    }

    #[test]
    fn digest_depends_on_every_field() {
        let k = ThumbKey {
            path: PathBuf::from("/a/b.jpg"),
            size: 10,
            mtime_ns: 5,
        };
        let d = k.digest();
        assert_eq!(d.len(), 64);
        assert!(d.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(
            d,
            ThumbKey {
                size: 11,
                ..k.clone()
            }
            .digest()
        );
        assert_ne!(
            d,
            ThumbKey {
                mtime_ns: 6,
                ..k.clone()
            }
            .digest()
        );
        assert_ne!(
            d,
            ThumbKey {
                path: PathBuf::from("/a/c.jpg"),
                ..k
            }
            .digest()
        );
    }

    #[test]
    fn cover_fills_the_bounds_and_keeps_the_proportions() {
        // A 3:2 thumbnail in a 3:2 tile at scale 1.25 (150×100 → 188×125).
        assert_eq!(cover(512, 341, (188, 125)), (188, 126));
        // Portrait: as wide as the tile, taller than it.
        assert_eq!(cover(341, 512, (188, 125)), (188, 283));
        // 16:9 video: as high as the tile, wider than it.
        assert_eq!(cover(512, 288, (188, 125)), (223, 125));
        assert_eq!(cover(0, 0, (0, 0)), (1, 1));
    }

    #[test]
    fn covered_is_cut_to_the_bounds_and_never_enlarged() {
        let thumb = Thumbnail {
            width: 512,
            height: 288,
            rgb: vec![128; 512 * 288 * 3],
        };
        let tile = covered(thumb, (188, 125));
        assert_eq!((tile.width, tile.height), (188, 125));
        assert_eq!(tile.rgb.len(), 188 * 125 * 3);
        // A flat grey stays flat: no ringing from Lanczos3 on a plain area.
        assert!(tile.rgb.iter().all(|&v| v == 128));
        let large = covered(tile, (800, 600));
        assert_eq!((large.width, large.height), (188, 125));
    }

    #[test]
    fn a_camera_jpeg_gets_its_mpf_preview_rotated() {
        let dir = TestDir::new();
        let path = dir.write("P1034126.JPG", &camera_jpeg(6));
        let cache = dir.path().join("cache");
        let key = key_for(&path);
        let thumb = load_or_generate(&cache, &key).unwrap();
        // The 810×540 preview, scaled to 512×341 and turned to portrait.
        assert_eq!((thumb.width, thumb.height), (341, 512));
        assert!(cache_path(&cache, &key).exists());
        // From the cache the second time, even with the photo gone.
        fs::remove_file(&path).unwrap();
        assert!(load_or_generate(&cache, &key).is_ok());
    }

    #[test]
    fn a_photo_large_is_the_preview_of_its_camera_as_it_is() {
        let dir = TestDir::new();
        // The 810×540 preview, not enlarged, turned to portrait.
        let photo = large(&dir.write("P1.JPG", &camera_jpeg(6))).unwrap();
        assert_eq!((photo.width, photo.height), (540, 810));
        // Without one the photo itself, no larger than that.
        let mut data = Vec::new();
        JpegEncoder::new(&mut data)
            .encode_image(&RgbImage::new(2400, 1600))
            .unwrap();
        let photo = large(&dir.write("whole.jpg", &data)).unwrap();
        assert_eq!((photo.width, photo.height), (1920, 1280));
        // A broken one is tried again each time: nothing is written down.
        let broken = dir.write("broken.jpg", b"\xFF\xD8\xFF\xD9");
        for _ in 0..2 {
            assert!(!matches!(
                large(&broken),
                Ok(_) | Err(ThumbError::FailedBefore)
            ));
        }
    }

    #[test]
    fn a_broken_photo_fails_once() {
        let dir = TestDir::new();
        let path = dir.write("broken.jpg", b"\xFF\xD8\xFF\xD9");
        let cache = dir.path().join("cache");
        assert!(load_or_generate(&cache, &key_for(&path)).is_err());
        assert!(matches!(
            load_or_generate(&cache, &key_for(&path)),
            Err(ThumbError::FailedBefore)
        ));
    }

    #[test]
    fn a_heic_is_shown_turned_once() {
        let test = "a_heic_is_shown_turned_once";
        let decodes = gtk::gdk_pixbuf::Pixbuf::formats()
            .iter()
            .any(|f| f.mime_types().iter().any(|t| t == "image/heic"));
        if !decodes {
            crate::test_env::skip(test, "GdkPixbuf has no decoder of HEIC");
            return;
        }
        // 640×400 on its side, red on the left: red above blue once turned.
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/telefon/IMG_0001.HEIC");
        let dir = TestDir::new();
        let thumb = load_or_generate(&dir.path().join("cache"), &key_for(&path)).unwrap();
        assert_eq!((thumb.width, thumb.height), (320, 512));
        let at = |y: usize| &thumb.rgb[3 * (y * 320 + 160)..][..3];
        assert!(at(100)[0] > 150 && at(100)[2] < 80, "{:?}", at(100));
        assert!(at(400)[0] < 80 && at(400)[2] > 150, "{:?}", at(400));
    }

    /// A screenshot has no preview of its own (JPEG in a PNG): it is decoded
    /// whole, also when an earlier version had marked it as failed.
    #[test]
    fn a_png_is_decoded_whole() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/telefon/IMG_0002.PNG");
        let dir = TestDir::new();
        let cache = dir.path().join("cache");
        let key = key_for(&path);
        let old_marker = cache_path(&cache, &key).with_extension("fail");
        fs::create_dir_all(old_marker.parent().unwrap()).unwrap();
        fs::write(&old_marker, b"").unwrap();
        let thumb = load_or_generate(&cache, &key).unwrap();
        assert_eq!((thumb.width, thumb.height), (256, 512));
        let at = |y: usize| &thumb.rgb[3 * (y * 256 + 128)..][..3];
        assert!(at(100)[0] > 150 && at(100)[2] < 80, "{:?}", at(100));
        assert!(at(400)[0] < 80 && at(400)[2] > 150, "{:?}", at(400));
    }

    #[test]
    fn a_heic_that_cannot_be_decoded_is_tried_again() {
        let dir = TestDir::new();
        let path = dir.write("broken.heic", b"\0\0\0\x18ftypheic\0\0\0\0mif1heic");
        let cache = dir.path().join("cache");
        for _ in 0..2 {
            assert!(matches!(
                load_or_generate(&cache, &key_for(&path)),
                Err(ThumbError::System(_))
            ));
        }
    }

    #[test]
    fn a_thumbnail_taken_from_the_cache_counts_as_used() {
        let dir = TestDir::new();
        let path = dir.write("P1.JPG", &camera_jpeg(1));
        let cache = dir.path().join("cache");
        let key = key_for(&path);
        load_or_generate(&cache, &key).unwrap();
        let cached = cache_path(&cache, &key);
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86_400);
        File::open(&cached).unwrap().set_modified(long_ago).unwrap();
        load_or_generate(&cache, &key).unwrap();
        let modified = fs::metadata(&cached).unwrap().modified().unwrap();
        assert!(modified > long_ago, "the use is not written");
    }

    #[test]
    fn a_read_error_that_passes_is_tried_again() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new();
        let path = dir.write("card/P1.JPG", &camera_jpeg(1));
        let cache = dir.path().join("cache");
        let key = key_for(&path);
        // The card does not answer for a moment: an error but "not found".
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        let first = load_or_generate(&cache, &key);
        assert!(matches!(first, Err(ThumbError::Io(_))), "{first:?}");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let second = load_or_generate(&cache, &key);
        assert!(second.is_ok(), "{:?}", second.err());
    }
}
