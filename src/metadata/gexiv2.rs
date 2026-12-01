// SPDX-License-Identifier: GPL-3.0-or-later
// From Kadr: src/metadata/gexiv2.rs (e79beaa), adapted: reading only, from memory.

//! Safe wrapper over the gexiv2 functions declared in `ffi`, from the
//! binding of Kadr.
//!
//! Every call passes a `GError **` and turns a set error into `Err`; every
//! returned string and object is freed exactly once.

#![allow(unsafe_code, reason = "the safe wrapper over the C API of gexiv2")]

use std::ffi::{CStr, CString};
use std::fmt;
use std::os::raw::c_char;
use std::ptr::{self, NonNull};
use std::sync::OnceLock;

use gtk::glib::ffi::{GError, GFALSE, g_error_free, g_free};
use gtk::glib::gobject_ffi::g_object_unref;

use super::ffi;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

static INITIALIZED: OnceLock<bool> = OnceLock::new();

/// Initializes gexiv2 (and the XMP toolkit inside Exiv2). Call once from
/// the main thread before any other thread reads metadata; later calls do
/// nothing. Exiv2's warnings about vendor data are muted, errors stay.
///
/// Reads may overlap in several threads. Writing XMP (the sidecars of M2)
/// must not overlap any read: see `XMP_TOOLKIT` in Kadr.
pub fn init() -> Result<(), Error> {
    // SAFETY: plain calls without arguments that own anything; the
    // `OnceLock` runs them once.
    let ok = *INITIALIZED.get_or_init(|| unsafe {
        let ok = ffi::gexiv2_initialize() != GFALSE;
        ffi::gexiv2_log_set_level(ffi::GEXIV2_LOG_LEVEL_ERROR);
        ok
    });
    if ok {
        Ok(())
    } else {
        Err(Error("gexiv2_initialize failed".into()))
    }
}

/// Runs `f` with a fresh error location and converts a reported error.
fn call<T>(f: impl FnOnce(*mut *mut GError) -> T) -> Result<T, Error> {
    let mut error: *mut GError = ptr::null_mut();
    let result = f(&mut error);
    if error.is_null() {
        Ok(result)
    } else {
        // SAFETY: gexiv2 set the error; we own it and free it here.
        unsafe {
            let message = CStr::from_ptr((*error).message)
                .to_string_lossy()
                .into_owned();
            g_error_free(error);
            Err(Error(message))
        }
    }
}

fn c_string(s: &str) -> Result<CString, Error> {
    CString::new(s).map_err(|_| Error(format!("NUL byte in {s:?}")))
}

/// Takes ownership of a `gchar *` (transfer full).
unsafe fn take_string(p: *mut c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: a NUL-terminated string from gexiv2, freed once here.
    unsafe {
        let s = CStr::from_ptr(p).to_string_lossy().into_owned();
        g_free(p.cast());
        Some(s)
    }
}

/// Borrowed `const gchar *` (transfer none).
unsafe fn borrowed_string(p: *const c_char) -> Option<String> {
    // SAFETY: a NUL-terminated string from gexiv2, or NULL.
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

/// One embedded preview, in the order Exiv2 lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewInfo {
    pub index: usize,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
}

/// The metadata of one file. Owned by one thread at a time.
pub struct Metadata(NonNull<ffi::GExiv2Metadata>);

// SAFETY: gexiv2/Exiv2 keep no thread-bound state per object, so an object
// may move between threads. It is not Sync: concurrent use of one object is
// not allowed.
unsafe impl Send for Metadata {}

impl Drop for Metadata {
    fn drop(&mut self) {
        // SAFETY: we hold the only reference (transfer full from _new).
        unsafe { g_object_unref(self.0.as_ptr().cast()) }
    }
}

impl Metadata {
    fn ptr(&self) -> *mut ffi::GExiv2Metadata {
        self.0.as_ptr()
    }

    fn new() -> Result<Self, Error> {
        if INITIALIZED.get() != Some(&true) {
            return Err(Error("gexiv2 is not initialized".into()));
        }
        // SAFETY: plain constructor, transfer full.
        let p = unsafe { ffi::gexiv2_metadata_new() };
        NonNull::new(p)
            .map(Self)
            .ok_or_else(|| Error("gexiv2_metadata_new failed".into()))
    }

    /// Reads the metadata of an image in memory, which must stay alive and
    /// unchanged as long as previews are read from the result.
    pub fn open_buf(data: &[u8]) -> Result<Self, Error> {
        let m = Self::new()?;
        let len = std::os::raw::c_long::try_from(data.len())
            .map_err(|_| Error("buffer too large".into()))?;
        // SAFETY: `data` is alive and `len` bytes long for the call. Exiv2
        // keeps a pointer to it for previews, as this function says.
        let ok =
            call(|e| unsafe { ffi::gexiv2_metadata_open_buf(m.ptr(), data.as_ptr(), len, e) })?;
        if ok == GFALSE {
            return Err(Error("cannot open a buffer".into()));
        }
        Ok(m)
    }

    fn has_tag(&self, tag: &str) -> Result<bool, Error> {
        let c = c_string(tag)?;
        // SAFETY: `self` and `c` are alive for the call.
        Ok(call(|e| unsafe { ffi::gexiv2_metadata_has_tag(self.ptr(), c.as_ptr(), e) })? != GFALSE)
    }

    /// EXIF orientation, 1–8; `None` when not set.
    pub fn orientation(&self) -> Result<Option<u8>, Error> {
        // SAFETY: `self` is alive for the call.
        let o = call(|e| unsafe { ffi::gexiv2_metadata_get_orientation(self.ptr(), e) })?;
        Ok(u8::try_from(o).ok().filter(|o| (1..=8).contains(o)))
    }

    /// The previews embedded in the file.
    pub fn previews(&self) -> Vec<PreviewInfo> {
        // SAFETY: transfer none; the array lives as long as `self`.
        unsafe {
            let list = ffi::gexiv2_metadata_get_preview_properties(self.ptr());
            if list.is_null() {
                return Vec::new();
            }
            let mut out = Vec::new();
            let mut i = 0;
            while !(*list.add(i)).is_null() {
                let p = *list.add(i);
                out.push(PreviewInfo {
                    index: i,
                    mime_type: borrowed_string(ffi::gexiv2_preview_properties_get_mime_type(p))
                        .unwrap_or_default(),
                    width: ffi::gexiv2_preview_properties_get_width(p),
                    height: ffi::gexiv2_preview_properties_get_height(p),
                });
                i += 1;
            }
            out
        }
    }

    /// The bytes of preview `index` of [`Metadata::previews`].
    pub fn preview_data(&self, index: usize) -> Result<Vec<u8>, Error> {
        // SAFETY: the property array is borrowed from `self` and checked for
        // length; the image is transfer full and released before returning.
        unsafe {
            let list = ffi::gexiv2_metadata_get_preview_properties(self.ptr());
            if list.is_null() {
                return Err(Error("no previews".into()));
            }
            for i in 0..=index {
                if (*list.add(i)).is_null() {
                    return Err(Error(format!("no preview {index}")));
                }
            }
            let props = *list.add(index);
            let image = call(|e| ffi::gexiv2_metadata_get_preview_image(self.ptr(), props, e))?;
            if image.is_null() {
                return Err(Error(format!("cannot load preview {index}")));
            }
            let mut size = 0u32;
            let data = ffi::gexiv2_preview_image_get_data(image, &mut size);
            let bytes = if data.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(data, size as usize).to_vec()
            };
            g_object_unref(image.cast());
            Ok(bytes)
        }
    }

    /// The value of `tag` as a string, `None` when the file has no such tag.
    pub fn tag_string(&self, tag: &str) -> Result<Option<String>, Error> {
        if !self.has_tag(tag)? {
            return Ok(None);
        }
        let c = c_string(tag)?;
        // SAFETY: `self` and `c` are alive for the call; the string it
        // returns is taken below.
        let p =
            call(|e| unsafe { ffi::gexiv2_metadata_get_tag_string(self.ptr(), c.as_ptr(), e) })?;
        // SAFETY: transfer full.
        Ok(unsafe { take_string(p) })
    }

    /// The value of `tag` for people, such as `F2.8` or `1/250 s`; `None`
    /// when the file has no such tag.
    // Only in the tests, as `rename` is.
    #[cfg(test)]
    pub fn tag_for_people(&self, tag: &str) -> Result<Option<String>, Error> {
        if !self.has_tag(tag)? {
            return Ok(None);
        }
        let c = c_string(tag)?;
        // SAFETY: `self` and `c` are alive for the call; the string it
        // returns is taken below.
        let p = call(|e| unsafe {
            ffi::gexiv2_metadata_get_tag_interpreted_string(self.ptr(), c.as_ptr(), e)
        })?;
        // SAFETY: transfer full.
        Ok(unsafe { take_string(p) })
    }
}
