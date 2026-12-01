// SPDX-License-Identifier: GPL-3.0-or-later

//! Build-time configuration. Meson passes the install paths and the
//! application ID through environment variables; plain `cargo build` falls
//! back to defaults.

/// The settings schema, the same in both build profiles: a development
/// build uses the settings of the default one.
pub const BASE_ID: &str = "me.bojanowski.Harvest";
/// `me.bojanowski.Harvest`, or `me.bojanowski.Harvest.Devel` in the
/// development profile (`meson setup -Dprofile=development`). It also names
/// the icon and, later, the data folder, so a development build has its own
/// database.
pub const APP_ID: &str = match option_env!("HARVEST_APP_ID") {
    Some(id) => id,
    None => BASE_ID,
};
/// Where the interface files and the icon are in the resource bundle; the
/// same in both profiles.
pub const RESOURCE_BASE_PATH: &str = "/me/bojanowski/Harvest";
pub const GETTEXT_PACKAGE: &str = "harvest";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const INSTALLED_LOCALEDIR: &str = match option_env!("HARVEST_LOCALEDIR") {
    Some(dir) => dir,
    None => "/usr/local/share/locale",
};

/// Built with `-Dprofile=development`.
pub fn is_development() -> bool {
    APP_ID != BASE_ID
}

/// What a person calls the app.
pub fn app_name() -> &'static str {
    if is_development() {
        "Harvest (Devel)"
    } else {
        "Harvest"
    }
}

/// The folder with the translations. Debug builds run under `meson devenv`
/// read the ones in the build directory, which `HARVEST_LOCALEDIR` names
/// there, so that they can be checked without installing.
pub fn localedir() -> String {
    #[cfg(debug_assertions)]
    if let Ok(dir) = std::env::var("HARVEST_LOCALEDIR") {
        return dir;
    }
    INSTALLED_LOCALEDIR.to_owned()
}
