// SPDX-License-Identifier: GPL-3.0-or-later

//! The Immich page of the preferences (D53; docs/makiety/README.md, 08):
//! the address of the server, its key, which is in the keyring, and whether
//! they work. The requests run on a thread of their own.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use super::Preferences;
use crate::immich::keyring::{self, KeyringError};
use crate::immich::{Address, AddressError, ApiKey, Client, Connection, ImmichError};
use crate::pattern::AlbumName;
use crate::ui::immich_text::error_texts;
use crate::ui::path_preview::error_text;

/// What the row under the key says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Status {
    /// The page of its prefix: `checking`, `connected` or `failed`.
    page: &'static str,
    title: String,
    subtitle: String,
}

impl Status {
    fn failed(title: String, subtitle: String) -> Self {
        Self {
            page: "failed",
            title,
            subtitle,
        }
    }
}

impl Preferences {
    pub(super) fn setup_immich(&self) {
        let imp = self.imp();
        imp.server_row
            .set_text(&self.settings().string("immich-server"));
        self.settings()
            .bind("immich-auto", &*imp.auto_row, "active")
            .build();
        self.settings()
            .bind("immich-stacks", &*imp.stacks_row, "active")
            .build();
        imp.album_row
            .set_text(&self.settings().string("immich-album"));
        self.save_album();
        imp.album_row.connect_changed(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| dialog.save_album()
        ));
        imp.server_row.connect_apply(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| {
                dialog.forget_check();
                glib::spawn_future_local(async move {
                    dialog.show_status(None);
                    dialog.apply_server().await;
                });
            }
        ));
        imp.key_row.connect_changed(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| dialog.imp().key_typed.set(true)
        ));
        imp.key_row.connect_apply(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            move |_| {
                dialog.forget_check();
                glib::spawn_future_local(async move {
                    dialog.show_status(None);
                    if let Some(address) = dialog.apply_server().await {
                        dialog.apply_key(&address).await;
                    }
                });
            }
        ));
        self.update_server();
        if let Some(address) = self.server() {
            glib::spawn_future_local(glib::clone!(
                #[weak(rename_to = dialog)]
                self,
                async move { dialog.load_key(&address).await }
            ));
        }
    }

    /// The server of the settings.
    fn server(&self) -> Option<Address> {
        Address::parse(&self.settings().string("immich-server")).ok()
    }

    /// Without a server there is nothing to upload to and to disconnect
    /// from.
    fn update_server(&self) {
        let imp = self.imp();
        let set = self.server().is_some();
        imp.upload_group.set_sensitive(set);
        imp.disconnect_group.set_visible(set);
    }

    /// Saves the address in the field when it can work, and shows it as it
    /// is saved; otherwise says what is wrong with it. The key of another
    /// server leaves the field for that of the new one: it is not sent
    /// there, unless the person typed it.
    async fn apply_server(&self) -> Option<Address> {
        let imp = self.imp();
        let address = match Address::parse(&imp.server_row.text()) {
            Ok(address) => address,
            Err(error) => {
                imp.server_row.add_css_class("error");
                self.show_status(Some(&Status::failed(address_text(error), String::new())));
                return None;
            }
        };
        imp.server_row.remove_css_class("error");
        if imp.server_row.text() != address.as_str() {
            imp.server_row.set_text(address.as_str());
        }
        if self.server().as_ref() != Some(&address) {
            self.save_server(address.as_str());
            if !imp.key_typed.get() {
                self.set_key("");
                self.load_key(&address).await;
            }
        }
        Some(address)
    }

    /// Saves the name of the album when it can work; otherwise the field
    /// says what is wrong with it.
    fn save_album(&self) {
        let row = &self.imp().album_row;
        let group = &self.imp().upload_group;
        let text = row.text();
        match AlbumName::parse(&text) {
            Ok(_) => {
                row.remove_css_class("error");
                group.set_description(Some(&album_description()));
                if let Err(e) = self.settings().set_string("immich-album", text.trim()) {
                    glib::g_warning!("harvest", "cannot save the album: {e}");
                }
            }
            Err(error) => {
                row.add_css_class("error");
                group.set_description(Some(&error_text(&error)));
            }
        }
    }

    fn save_server(&self, address: &str) {
        if let Err(e) = self.settings().set_string("immich-server", address) {
            glib::g_warning!("harvest", "cannot save the server: {e}");
        }
        self.update_server();
    }

    /// Fills the field with the key of `address`, unless the person typed
    /// one meanwhile.
    async fn load_key(&self, address: &Address) {
        let loaded = keyring::load(address).await;
        // Meanwhile the person typed one, or went to another server.
        if self.server().as_ref() != Some(address) || self.imp().key_typed.get() {
            return;
        }
        match loaded {
            Ok(key) => self.set_key(key.as_ref().map_or("", ApiKey::secret)),
            Err(e) => self.keyring_failed(gettext("Cannot read the key from the keyring"), &e),
        }
    }

    /// Puts into the field what the person did not type.
    fn set_key(&self, text: &str) {
        self.imp().key_row.set_text(text);
        self.imp().key_typed.set(false);
    }

    /// The key for `address`: the one the person typed is stored first, and
    /// with the field cleared by them the stored one goes.
    async fn apply_key(&self, address: &Address) -> Option<ApiKey> {
        let imp = self.imp();
        if !imp.key_typed.get() {
            if imp.key_row.text().is_empty() {
                // It was not there or could not be read.
                self.load_key(address).await;
            }
            return ApiKey::new(&imp.key_row.text());
        }
        let key = ApiKey::new(&imp.key_row.text());
        let done = match &key {
            Some(key) => keyring::store(address, key).await,
            None => keyring::forget(address).await,
        };
        match done {
            Ok(()) => {
                // From now on it is the one of the keyring.
                self.imp().key_typed.set(false);
                if let Some(saved) = self.imp().key_saved.borrow().as_ref() {
                    saved();
                }
                key
            }
            Err(e) => {
                self.keyring_failed(gettext("Cannot save the key in the keyring"), &e);
                None
            }
        }
    }

    fn keyring_failed(&self, title: String, error: &KeyringError) {
        // What the keyring says has no key in it.
        glib::g_warning!("harvest", "the keyring: {error}");
        let why = match error {
            KeyringError::NotUnlocked => error.to_string(),
            KeyringError::Failed(_) => String::new(),
        };
        self.show_status(Some(&Status::failed(title, why)));
    }

    /// Saves the address and the key, then asks the server.
    pub(super) fn check_connection(&self) {
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            async move {
                let imp = dialog.imp();
                let turn = imp.check_turn.get() + 1;
                imp.check_turn.set(turn);
                let Some(address) = dialog.apply_server().await else {
                    return;
                };
                // Another address was put in while the key was read.
                if imp.check_turn.get() != turn {
                    return;
                }
                dialog.show_status(None);
                dialog.action_set_enabled("preferences.check-connection", false);
                let key = dialog.apply_key(&address).await;
                if imp.check_turn.get() != turn {
                    return;
                }
                if let Some(key) = key {
                    dialog.show_status(Some(&checking()));
                    let album = !dialog.settings().string("immich-album").is_empty();
                    let stacks = dialog.settings().boolean("immich-stacks");
                    let status = checked(address, key, album, stacks).await;
                    if imp.check_turn.get() != turn {
                        return;
                    }
                    dialog.show_status(Some(&status));
                } else if !imp.connection_row.is_visible() {
                    // No error of the keyring is shown.
                    dialog.show_status(Some(&no_key()));
                }
                dialog.action_set_enabled("preferences.check-connection", true);
            }
        ));
    }

    /// A check under way says nothing any more, and another can begin.
    fn forget_check(&self) {
        let turn = &self.imp().check_turn;
        turn.set(turn.get() + 1);
        self.action_set_enabled("preferences.check-connection", true);
    }

    /// Forgets the server and takes its key out of the keyring.
    pub(super) fn disconnect_server(&self) {
        let Some(address) = self.server() else {
            return;
        };
        let imp = self.imp();
        self.forget_check();
        imp.server_row.set_text("");
        imp.server_row.remove_css_class("error");
        self.set_key("");
        self.save_server("");
        self.show_status(None);
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            async move {
                if let Err(e) = keyring::forget(&address).await {
                    dialog.keyring_failed(not_removed(), &e);
                }
            }
        ));
    }

    fn show_status(&self, status: Option<&Status>) {
        let imp = self.imp();
        imp.connection_row.set_visible(status.is_some());
        if let Some(status) = status {
            imp.connection_stack.set_visible_child_name(status.page);
            imp.connection_row.set_title(&status.title);
            imp.connection_row.set_subtitle(&status.subtitle);
        }
    }
}

// Outside of `glib::clone!`: xgettext does not look into macros called by
// a path.
fn no_key() -> Status {
    Status::failed(gettext("Enter the API key"), String::new())
}

fn album_description() -> String {
    // Translators: {session}, {date} and {YYYY} are tokens, and album.read,
    // album.create and albumAsset.create names of permissions: keep them.
    gettext(
        "The name of the album may have {session}, {date} and {YYYY}. For an album the API key \
         needs the permissions album.read, album.create and albumAsset.create.",
    )
}

fn not_removed() -> String {
    gettext("Cannot remove the key from the keyring")
}

fn checking() -> Status {
    Status {
        page: "checking",
        title: gettext("Checking the connection…"),
        subtitle: String::new(),
    }
}

/// Asks the server at `address` with `key`, on a thread.
async fn checked(address: Address, key: ApiKey, album: bool, stacks: bool) -> Status {
    let found = gio::spawn_blocking(move || Client::new(address, key).check(album, stacks)).await;
    match found {
        Ok(Ok(connection)) => connected(&connection),
        Ok(Err(error)) => {
            glib::g_message!("harvest", "Immich: {error}");
            error_status(&error)
        }
        Err(_) => Status::failed(gettext("The connection was not checked"), String::new()),
    }
}

fn connected(connection: &Connection) -> Status {
    let mut subtitle = format!("Immich {}", connection.version);
    if let Some(account) = &connection.account {
        // Translators: {name} is the name of the account on the server.
        let account = gettext("account {name}").replace("{name}", account);
        subtitle.push_str(&format!(" · {account}"));
    }
    Status {
        page: "connected",
        // Translators: the app can upload to the Immich server.
        title: gettext("Connected"),
        subtitle,
    }
}

/// What is wrong with an address.
fn address_text(error: AddressError) -> String {
    match error {
        AddressError::Empty => gettext("Enter the address of the server"),
        AddressError::NotAnAddress => gettext("This is not an address of a server"),
        AddressError::NotEncrypted => gettext(
            "Use https://, or the IP address of the server on your network: otherwise the key could be seen by others",
        ),
    }
}

fn error_status(error: &ImmichError) -> Status {
    let (title, subtitle) = error_texts(error);
    Status::failed(title, subtitle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::immich::Version;

    #[test]
    fn a_connection_says_the_version_and_the_account() {
        let mut connection = Connection {
            version: "3.4.2".to_owned(),
            account: Some("Anna".to_owned()),
        };
        assert_eq!(
            connected(&connection).subtitle,
            "Immich 3.4.2 · account Anna"
        );
        connection.account = None;
        assert_eq!(connected(&connection).subtitle, "Immich 3.4.2");
    }

    /// A name without a dot is not told from one on the Internet: the IP
    /// address or https:// is said to help.
    #[test]
    fn a_name_of_the_network_is_answered_with_what_works() {
        let error = Address::parse("http://nas:2283").unwrap_err();
        assert_eq!(error, AddressError::NotEncrypted);
        let text = address_text(error);
        assert!(text.contains("https://") && text.contains("IP"), "{text}");
        assert!(Address::parse("http://192.168.1.10:2283").is_ok());
        assert!(Address::parse("https://nas:2283").is_ok());
    }

    #[test]
    fn each_error_says_what_to_do() {
        let said = |error: ImmichError| {
            let status = error_status(&error);
            assert_eq!(status.page, "failed");
            (status.title, status.subtitle)
        };
        assert_eq!(
            said(ImmichError::MissingPermission("asset.upload".to_owned())),
            (
                "The API key does not have the permission “asset.upload”".to_owned(),
                "Grant it in Immich: Account Settings → API Keys".to_owned()
            )
        );
        let old = Version { major: 2, minor: 7 };
        assert_eq!(
            said(ImmichError::TooOld(old)).1,
            "The server has version 2.7"
        );
        let elsewhere = ImmichError::Redirected("https://other.example.org/".to_owned());
        assert_eq!(said(elsewhere).1, "https://other.example.org/");
        let silent = said(ImmichError::Unreachable("x".to_owned()));
        let busy = ImmichError::Busy {
            status: 503,
            retry_after: None,
        };
        assert_eq!(silent, said(busy));
        assert_ne!(silent.0, said(ImmichError::BadKey).0);
    }
}
