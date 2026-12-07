// SPDX-License-Identifier: GPL-3.0-or-later

//! HEIC and the other photos in boxes of ISO media (HEIF, AVIF), decoded
//! whole by GdkPixbuf, with the decoders of the system (glycin): neither
//! Exiv2 nor the `image` crate read them. It gets the bytes, not the path,
//! which it would open in a way that updates the time of access of the
//! file (`crate::source_file`).

use std::io::Read;
use std::os::unix::fs::FileExt;
use std::path::Path;

use gtk::gdk_pixbuf::Pixbuf;
use gtk::{gio, glib};
use image::{DynamicImage, RgbImage};

use super::ThumbError;

/// The photo in `path`, turned the way its file says: its EXIF orientation
/// says the same once more. `None` when it is not in boxes of ISO media.
pub(super) fn picture(path: &Path) -> Result<Option<DynamicImage>, ThumbError> {
    let mut file = crate::source_file::open(path)?;
    let mut kind = [0; 4];
    if file.read_exact_at(&mut kind, 4).is_err() || &kind != b"ftyp" {
        return Ok(None);
    }
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(data));
    let pixbuf = Pixbuf::from_stream(&stream, gio::Cancellable::NONE).map_err(ThumbError::Heif)?;
    Ok(Some(pixels(&pixbuf)?))
}

fn pixels(pixbuf: &Pixbuf) -> Result<DynamicImage, ThumbError> {
    let (width, height) = (pixbuf.width() as usize, pixbuf.height() as usize);
    let channels = pixbuf.n_channels() as usize;
    let mut rgb = Vec::with_capacity(3 * width * height);
    for row in pixbuf
        .read_pixel_bytes()
        .chunks(pixbuf.rowstride() as usize)
    {
        for pixel in row[..width * channels].chunks_exact(channels) {
            rgb.extend_from_slice(&pixel[..3]);
        }
    }
    let image = RgbImage::from_raw(width as u32, height as u32, rgb)
        .ok_or_else(|| ThumbError::Io(std::io::Error::other("decoded image has a wrong size")))?;
    Ok(DynamicImage::ImageRgb8(image))
}
