// SPDX-License-Identifier: GPL-3.0-or-later

#![warn(unused_crate_dependencies)]

mod application;
mod at;
mod config;
mod copy;
mod dates;
mod db;
mod deletion;
mod guard;
mod immich;
mod import;
mod jpeg;
mod metadata;
mod mp4;
mod on_disk;
mod pattern;
mod portal;
// Only in the tests: nothing of the window renames files yet.
#[cfg(test)]
mod rename;
mod scan;
mod selection;
mod sessions;
mod shots;
mod sidecar;
mod source_file;
mod sources;
#[cfg(test)]
mod test_env;
#[cfg(test)]
mod testutil;
mod thumbs;
mod ui;
mod volumes;

use gettextrs::{LocaleCategory, bind_textdomain_codeset, bindtextdomain, setlocale, textdomain};
use gtk::{gio, glib};

#[allow(
    unsafe_code,
    reason = "setlocale must run before any other thread starts"
)]
fn main() -> glib::ExitCode {
    // SAFETY: called first thing in main, before any other thread exists.
    unsafe {
        setlocale(LocaleCategory::LcAll, "");
    }
    let _ = bindtextdomain(config::GETTEXT_PACKAGE, config::localedir());
    let _ = bind_textdomain_codeset(config::GETTEXT_PACKAGE, "UTF-8");
    let _ = textdomain(config::GETTEXT_PACKAGE);

    gio::resources_register_include!("harvest.gresource")
        .expect("the resource bundle is built into the program");

    // Before any scan starts a thread. Without it photos get the time they
    // were modified.
    if let Err(e) = metadata::init() {
        eprintln!("harvest: cannot read EXIF: {e}");
    }

    glib::set_application_name(config::app_name());
    let code = application::run();
    // Before the exit handlers of Mesa take down what a decoder still uses.
    thumbs::stop_all();
    code
}
