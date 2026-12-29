// SPDX-License-Identifier: GPL-3.0-or-later

//! What the window says of an Immich server, in the preferences, on the
//! summary of an import and in the Log.

use gettextrs::gettext;

use crate::immich::ImmichError;
use crate::immich::keyring::KeyringError;
use crate::ui::system_said;

/// What an error of the server says, and what to do about it or what the
/// server said.
pub(super) fn error_texts(error: &ImmichError) -> (String, String) {
    match error {
        ImmichError::Unreachable(_) | ImmichError::Busy { .. } => {
            (gettext("The Immich server does not answer"), String::new())
        }
        ImmichError::NoSpace => (
            gettext("There is no room on the Immich account"),
            String::new(),
        ),
        ImmichError::Certificate(_) => (
            gettext("The certificate of the server is not trusted in this system"),
            String::new(),
        ),
        ImmichError::Redirected(to) => (
            gettext("The server redirects to another address"),
            to.clone(),
        ),
        ImmichError::NotImmich(_) => (
            gettext("There is no Immich server at this address"),
            String::new(),
        ),
        ImmichError::TooOld(version) => (
            gettext("Harvest needs Immich 3.0 or newer"),
            // Translators: {version} is like “2.7”.
            gettext("The server has version {version}").replace("{version}", &version.to_string()),
        ),
        ImmichError::BadKey => (gettext("Immich did not accept the API key"), String::new()),
        ImmichError::MissingPermission(name) => (
            // Translators: {name} is like “asset.upload”.
            gettext("The API key does not have the permission “{name}”").replace("{name}", name),
            gettext("Grant it in Immich: Account Settings → API Keys"),
        ),
        ImmichError::Refused { message, .. } => {
            (gettext("Immich refused the request"), message.clone())
        }
    }
}

/// Why there is no key from the keyring, and what the keyring said, for a
/// tooltip, when that says more.
pub(super) fn keyring_texts(error: &KeyringError) -> (String, Option<String>) {
    match error {
        KeyringError::NotUnlocked => (error.to_string(), None),
        KeyringError::Failed(why) => (
            gettext("Cannot read the key from the keyring"),
            Some(system_said(why)),
        ),
    }
}

/// The cause of an error as the system or the server told it, for a
/// tooltip: never the key (D53).
pub(super) fn detail(error: &ImmichError) -> String {
    let text = system_said(error);
    text.chars().take(200).collect()
}
