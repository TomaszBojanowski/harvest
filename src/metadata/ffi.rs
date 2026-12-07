// SPDX-License-Identifier: GPL-3.0-or-later
// From Kadr: src/metadata/ffi.rs (e79beaa), adapted: reading only, from memory.

//! Raw declarations of the gexiv2 0.16 C API that Harvest uses, from the
//! binding of Kadr: reading only, as a file from the card is never written
//! (PLAN.md 1.1).
//!
//! In 0.16 the functions without the `_try` prefix take a `GError **` as
//! the last argument; calling them without it is undefined behaviour.
//!
//! Ownership, from the gexiv2 documentation: `gexiv2_metadata_new` and
//! `gexiv2_metadata_get_preview_image` are transfer full (`g_object_unref`),
//! `gchar *` results are transfer full (`g_free`);
//! `gexiv2_metadata_get_preview_properties`, `..._get_mime_type` and
//! `gexiv2_preview_image_get_data` are transfer none.

#![allow(unsafe_code, reason = "declarations of the C API of gexiv2")]
#![allow(non_camel_case_types, reason = "the names of the C types")]

use std::os::raw::{c_char, c_int, c_long};

use gtk::glib::ffi::{GError, gboolean};

#[repr(C)]
pub(super) struct GExiv2Metadata {
    _private: [u8; 0],
}

#[repr(C)]
pub(super) struct GExiv2PreviewProperties {
    _private: [u8; 0],
}

#[repr(C)]
pub(super) struct GExiv2PreviewImage {
    _private: [u8; 0],
}

/// `GExiv2Orientation`: 0 = unspecified, 1–8 as in EXIF.
pub(super) type GExiv2Orientation = c_int;

/// `GExiv2LogLevel`
pub(super) type GExiv2LogLevel = c_int;
pub(super) const GEXIV2_LOG_LEVEL_ERROR: GExiv2LogLevel = 3;

// Linked by build.rs through pkg-config (`gexiv2-0.16`).
unsafe extern "C" {
    pub(super) fn gexiv2_initialize() -> gboolean;
    pub(super) fn gexiv2_log_set_level(level: GExiv2LogLevel);

    pub(super) fn gexiv2_metadata_new() -> *mut GExiv2Metadata;
    pub(super) fn gexiv2_metadata_open_buf(
        this: *mut GExiv2Metadata,
        data: *const u8,
        n_data: c_long,
        error: *mut *mut GError,
    ) -> gboolean;

    pub(super) fn gexiv2_metadata_has_tag(
        this: *mut GExiv2Metadata,
        tag: *const c_char,
        error: *mut *mut GError,
    ) -> gboolean;
    pub(super) fn gexiv2_metadata_get_tag_string(
        this: *mut GExiv2Metadata,
        tag: *const c_char,
        error: *mut *mut GError,
    ) -> *mut c_char;
    pub(super) fn gexiv2_metadata_get_tag_interpreted_string(
        this: *mut GExiv2Metadata,
        tag: *const c_char,
        error: *mut *mut GError,
    ) -> *mut c_char;
    pub(super) fn gexiv2_metadata_get_orientation(
        this: *mut GExiv2Metadata,
        error: *mut *mut GError,
    ) -> GExiv2Orientation;

    pub(super) fn gexiv2_metadata_get_preview_properties(
        this: *mut GExiv2Metadata,
    ) -> *mut *mut GExiv2PreviewProperties;
    pub(super) fn gexiv2_metadata_get_preview_image(
        this: *mut GExiv2Metadata,
        props: *mut GExiv2PreviewProperties,
        error: *mut *mut GError,
    ) -> *mut GExiv2PreviewImage;
    pub(super) fn gexiv2_preview_properties_get_mime_type(
        this: *mut GExiv2PreviewProperties,
    ) -> *const c_char;
    pub(super) fn gexiv2_preview_properties_get_width(this: *mut GExiv2PreviewProperties) -> u32;
    pub(super) fn gexiv2_preview_properties_get_height(this: *mut GExiv2PreviewProperties) -> u32;
    pub(super) fn gexiv2_preview_image_get_data(
        this: *mut GExiv2PreviewImage,
        size: *mut u32,
    ) -> *const u8;
}
