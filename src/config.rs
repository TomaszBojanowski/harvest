// SPDX-License-Identifier: GPL-3.0-or-later

//! Build-time configuration. Meson passes the install paths and the
//! application ID through environment variables; plain `cargo build` falls
//! back to defaults.

/// The settings schema, the same in both build profiles: a development
/// build uses the settings of the default one.
pub(crate) const BASE_ID: &str = "me.bojanowski.Harvest";
/// `me.bojanowski.Harvest`, or `me.bojanowski.Harvest.Devel` in the
/// development profile (`meson setup -Dprofile=development`). It also names
/// the icon and the data folder, so a development build has its own
/// database.
pub(crate) const APP_ID: &str = match option_env!("HARVEST_APP_ID") {
    Some(id) => id,
    None => BASE_ID,
};
/// Where the interface files and the icon are in the resource bundle; the
/// same in both profiles.
pub(crate) const RESOURCE_BASE_PATH: &str = "/me/bojanowski/Harvest";
pub(crate) const GETTEXT_PACKAGE: &str = "harvest";
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");
const INSTALLED_LOCALEDIR: &str = match option_env!("HARVEST_LOCALEDIR") {
    Some(dir) => dir,
    None => "/usr/local/share/locale",
};

/// Built with `-Dprofile=development`.
pub(crate) fn is_development() -> bool {
    APP_ID != BASE_ID
}

/// What a person calls the app.
pub(crate) fn app_name() -> &'static str {
    if is_development() {
        "Harvest (Devel)"
    } else {
        "Harvest"
    }
}

/// The folder with the translations. Debug builds run under `meson devenv`
/// read the ones in the build directory, which `HARVEST_LOCALEDIR` names
/// there, so that they can be checked without installing.
pub(crate) fn localedir() -> String {
    #[cfg(debug_assertions)]
    if let Ok(dir) = std::env::var("HARVEST_LOCALEDIR") {
        return dir;
    }
    INSTALLED_LOCALEDIR.to_owned()
}
