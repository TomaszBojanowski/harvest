//! Safe wrapper over the gexiv2 functions declared in `ffi`, from the
//! binding of Kadr.
//!
//! Every call passes a `GError **` and turns a set error into `Err`; every
//! returned string and object is freed exactly once.

use std::ffi::{CStr, CString};
use std::fmt;
use std::os::raw::c_char;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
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

    /// Reads the metadata of the file at `path`. The file is opened for
    /// reading only.
    pub fn open_path(path: &Path) -> Result<Self, Error> {
        let m = Self::new()?;
        let c = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| Error(format!("NUL byte in {}", path.display())))?;
        let ok = call(|e| unsafe { ffi::gexiv2_metadata_open_path(m.ptr(), c.as_ptr(), e) })?;
        if ok == GFALSE {
            return Err(Error(format!("cannot open {}", path.display())));
        }
        Ok(m)
    }

    /// Reads the metadata of an image in memory.
    pub fn open_buf(data: &[u8]) -> Result<Self, Error> {
        let m = Self::new()?;
        let len = std::os::raw::c_long::try_from(data.len())
            .map_err(|_| Error("buffer too large".into()))?;
        let ok =
            call(|e| unsafe { ffi::gexiv2_metadata_open_buf(m.ptr(), data.as_ptr(), len, e) })?;
        if ok == GFALSE {
            return Err(Error("cannot open a buffer".into()));
        }
        Ok(m)
    }

    fn has_tag(&self, tag: &str) -> Result<bool, Error> {
        let c = c_string(tag)?;
        Ok(call(|e| unsafe { ffi::gexiv2_metadata_has_tag(self.ptr(), c.as_ptr(), e) })? != GFALSE)
    }

    /// The value of `tag` as a string, `None` when the file has no such tag.
    pub fn tag_string(&self, tag: &str) -> Result<Option<String>, Error> {
        if !self.has_tag(tag)? {
            return Ok(None);
        }
        let c = c_string(tag)?;
        let p =
            call(|e| unsafe { ffi::gexiv2_metadata_get_tag_string(self.ptr(), c.as_ptr(), e) })?;
        // SAFETY: transfer full.
        Ok(unsafe { take_string(p) })
    }
}
