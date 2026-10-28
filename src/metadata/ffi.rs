//! Raw declarations of the gexiv2 0.16 C API that Harvest uses, from the
//! binding of Kadr: reading only, as a file from the card is never written
//! (PLAN.md 1.1).
//!
//! In 0.16 the functions without the `_try` prefix take a `GError **` as
//! the last argument; calling them without it is undefined behaviour.
//!
//! Ownership, from the gexiv2 documentation: `gexiv2_metadata_new` is
//! transfer full (`g_object_unref`), `gchar *` results are transfer full
//! (`g_free`).

#![allow(non_camel_case_types)]

use std::os::raw::{c_char, c_int, c_long};

use gtk::glib::ffi::{GError, gboolean};

#[repr(C)]
pub struct GExiv2Metadata {
    _private: [u8; 0],
}

/// `GExiv2LogLevel`
pub type GExiv2LogLevel = c_int;
pub const GEXIV2_LOG_LEVEL_ERROR: GExiv2LogLevel = 3;

// Linked by build.rs through pkg-config (`gexiv2-0.16`).
unsafe extern "C" {
    pub fn gexiv2_initialize() -> gboolean;
    pub fn gexiv2_log_set_level(level: GExiv2LogLevel);

    pub fn gexiv2_metadata_new() -> *mut GExiv2Metadata;
    pub fn gexiv2_metadata_open_path(
        this: *mut GExiv2Metadata,
        path: *const c_char,
        error: *mut *mut GError,
    ) -> gboolean;
    pub fn gexiv2_metadata_open_buf(
        this: *mut GExiv2Metadata,
        data: *const u8,
        n_data: c_long,
        error: *mut *mut GError,
    ) -> gboolean;

    pub fn gexiv2_metadata_has_tag(
        this: *mut GExiv2Metadata,
        tag: *const c_char,
        error: *mut *mut GError,
    ) -> gboolean;
    pub fn gexiv2_metadata_get_tag_string(
        this: *mut GExiv2Metadata,
        tag: *const c_char,
        error: *mut *mut GError,
    ) -> *mut c_char;
}
