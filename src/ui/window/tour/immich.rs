// SPDX-License-Identifier: GPL-3.0-or-later

//! The Immich page of the preferences in the tour (D53), with the server
//! of `tests/fake_immich.py` and the keyring of `tests/fake_secrets.py`.

use super::*;
use crate::immich::{Address, ApiKey, keyring};
use crate::ui::import_summary::ImportSummary;
use crate::ui::preferences::Preferences;

impl Tour {
    /// The address, the key and the connection: what is wrong with each is
    /// said, the key is in the keyring and goes to no other server.
    pub(super) async fn immich(&self, dialog: &Preferences) {
        let Some(server) = var("HARVEST_TOUR_IMMICH") else {
            self.check(false, "there is an Immich server for the tour");
            return;
        };
        let page = [
            Target::ServerAddress,
            Target::ApiKey,
            Target::CheckConnection,
            Target::AutoUpload,
        ];
        self.page_of(dialog, "immich", &page).await;
        let inner = dialog.imp();
        self.check(
            !inner.upload_group.is_sensitive(),
            "without a server nothing can be uploaded",
        );
        let settings = self.window.settings();

        self.connection(dialog, "failed", "nothing to connect to")
            .await;
        inner.server_row.set_text("http://photos.example.org");
        self.connection(dialog, "failed", "plain http on the Internet")
            .await;
        self.check(
            inner.server_row.has_css_class("error") && settings.string("immich-server").is_empty(),
            "an address that cannot work is marked and not saved",
        );
        inner.server_row.set_text(&format!("{server}/api/"));
        self.connection(dialog, "failed", "no key").await;
        self.check(
            settings.string("immich-server") == server && inner.server_row.text() == server,
            &format!(
                "the address is saved as it is asked: {}",
                settings.string("immich-server")
            ),
        );
        // The tour says no key: tests/tour.sh looks for it in the log.
        for (key, shown, what) in [
            ("wrong-key", "failed", "a key that is not accepted"),
            ("weak-key", "failed", "a key without a permission"),
            ("good-key", "connected", "a key that may upload"),
        ] {
            inner.key_row.set_text(key);
            self.connection(dialog, shown, what).await;
        }
        let account = inner.connection_row.subtitle().unwrap_or_default();
        self.check(
            account.contains("Immich 3.4.2") && account.contains("Anna"),
            &format!("the connection tells the version and the account: {account}"),
        );
        let connected = [&page[..], &[Target::Disconnect]].concat();
        self.page_of(dialog, "immich", &connected).await;
        self.check(
            inner.upload_group.is_sensitive(),
            "with a server the files can be uploaded",
        );

        // The key of another server stays away from a new one.
        inner.server_row.set_text("http://127.0.0.1:1");
        self.connection(dialog, "failed", "a server without a key")
            .await;
        self.check(
            inner.key_row.text().is_empty(),
            "the key of a server does not go to another one",
        );
        inner.server_row.set_text(&server);
        self.connection(dialog, "connected", "back to the first server")
            .await;
        self.check(
            inner.key_row.text() == "good-key",
            "the key of a server comes back from the keyring",
        );

        self.press(&inner.disconnect_row);
        let gone = until(2_000, || !inner.disconnect_group.is_visible()).await;
        pause(SETTLE).await;
        self.check(
            gone && settings.string("immich-server").is_empty()
                && inner.server_row.text().is_empty()
                && inner.key_row.text().is_empty()
                && !inner.connection_row.is_visible(),
            "\"Disconnect\" forgets the server",
        );
        inner.server_row.set_text(&server);
        self.connection(dialog, "failed", "the server without its key")
            .await;
        self.check(
            inner.key_row.text().is_empty(),
            "\"Disconnect\" takes the key out of the keyring",
        );
        self.press(&inner.disconnect_row);
        pause(SETTLE).await;
    }

    /// A click on a row that is a button.
    fn press(&self, row: &adw::ButtonRow) {
        let pressed = row.activate();
        self.check(pressed, &format!("{} can be pressed", row.title()));
    }

    /// The states of the uploads of the latest import.
    fn uploads(&self) -> Vec<String> {
        self.window
            .with_database(|db| db.upload_states(db.latest_import().ok().flatten()?).ok())
            .flatten()
            .unwrap_or_default()
            .into_iter()
            .map(|(state, _)| state)
            .collect()
    }

    /// The server of the settings is `server`, with `key` in the keyring.
    async fn set_server(&self, server: &str, key: &str) {
        let (Ok(address), Some(key)) = (Address::parse(server), ApiKey::new(key)) else {
            self.check(false, "there is a server to set");
            return;
        };
        let stored = keyring::store(&address, &key).await;
        let set = self
            .window
            .settings()
            .set_string("immich-server", address.as_str());
        self.check(stored.is_ok() && set.is_ok(), "a server is set");
    }

    /// “Upload to Immich” of the import panel: there with a server, as the
    /// preferences say until it is changed for an import.
    async fn upload_switch(&self, server: &str) {
        let panel = self.window.import_panel();
        let settings = self.window.settings();
        let inner = panel.imp();
        self.activate("win.import");
        until(2_000, || self.window.import_is_open()).await;
        pause(SETTLE).await;
        let without = inner.upload_group.get_visible();
        self.survey("the panel without a server", &self.import_targets());
        self.set_server(server, "good-key").await;
        pause(SETTLE).await;
        self.survey("the panel with a server", &self.import_targets());
        let host = inner.upload_row.subtitle().unwrap_or_default();
        self.check(
            !without && inner.upload_group.get_visible() && server.ends_with(host.as_str()),
            &format!("the panel offers to upload to the server that is set: {host}"),
        );
        let off = !panel.uploads();
        let auto = settings.set_boolean("immich-auto", true).is_ok();
        let on = panel.uploads();
        inner.upload_row.set_active(false);
        let changed = !panel.uploads() && settings.boolean("immich-auto");
        self.window.close_import();
        pause(SETTLE).await;
        self.activate("win.import");
        until(2_000, || self.window.import_is_open()).await;
        self.check(
            off && auto && on && changed && panel.uploads(),
            &format!("the switch is as the preferences say at first: {off} {on} {changed}"),
        );
        self.window.close_import();
        pause(SETTLE).await;
    }

    /// An import whose files are to be uploaded: they wait while it runs
    /// and go once it is over (D52), and the summary tells it (D55).
    pub(super) async fn uploading(&self) {
        let Some(server) = var("HARVEST_TOUR_IMMICH") else {
            return;
        };
        let settings = self.window.settings();
        self.upload_switch(&server).await;
        let uploads = || self.uploads();
        self.activate("win.select-all");
        slow::DELAY_MS.store(150, Ordering::Relaxed);
        self.start_import("date").await;
        let queued = until(10_000, || !uploads().is_empty()).await;
        // As when the network comes back meanwhile.
        self.window.upload_again();
        pause(300).await;
        let during = uploads();
        self.check(
            queued
                && self.window.import_is_running()
                && during.iter().all(|state| state == "waiting"),
            &format!("during an import its files wait for their upload: {during:?}"),
        );
        slow::DELAY_MS.store(0, Ordering::Relaxed);
        until(15_000, || self.page() == "summary").await;
        let done = until(15_000, || uploads() == ["done"; 5]).await;
        self.check(
            done,
            &format!("after the import its files are uploaded: {:?}", uploads()),
        );
        let uploaded = self
            .window
            .with_database(|db| db.files(db.latest_import().ok().flatten()?).ok())
            .flatten()
            .unwrap_or_default();
        self.check(
            uploaded.iter().all(|f| f.state == FileState::Uploaded),
            "the files of the import say so",
        );
        let summary = self.imp().summary_page.get();
        let told = until(2_000, || {
            summary.imp().upload_group.imp().state_row.is_mapped()
                && upload_texts(&summary).0.contains('5')
        })
        .await;
        pause(SETTLE).await;
        self.survey("the summary of an uploaded import", &self.import_targets());
        self.check(
            told && upload_targets(&summary).is_empty(),
            &format!("the summary tells the upload: {:?}", upload_texts(&summary)),
        );
        self.leave_summary().await;
        self.upload_that_waits(&server).await;
        settings.reset("immich-auto");
        settings.reset("immich-server");
        let forgotten = match Address::parse(&server) {
            Ok(server) => keyring::forget(&server).await.is_ok(),
            Err(_) => false,
        };
        self.check(forgotten, "the server is set back");
    }

    /// A server that does not answer, a key that is not accepted, and
    /// “Upload Now” on the summary once they are put right (D55).
    async fn upload_that_waits(&self, server: &str) {
        let summary = self.imp().summary_page.get();
        self.activate("win.select-all");
        // Nothing listens there.
        self.set_server("http://127.0.0.1:1", "good-key").await;
        self.start_import("date").await;
        until(15_000, || self.page() == "summary").await;
        let waits = until(5_000, || {
            upload_targets(&summary) == [Target::UploadNow] && !upload_texts(&summary).1.is_empty()
        })
        .await;
        pause(SETTLE).await;
        self.survey("the summary with a silent server", &self.import_targets());
        self.check(
            waits && self.uploads() == ["waiting"; 5],
            &format!(
                "a server that does not answer: {:?}",
                upload_texts(&summary)
            ),
        );
        self.set_server(server, "wrong-key").await;
        let button = &summary.imp().upload_group.imp().upload_button;
        button.activate();
        let refused = until(5_000, || {
            upload_targets(&summary) == [Target::UploadPreferences]
        })
        .await;
        pause(SETTLE).await;
        self.survey("the summary with a wrong key", &self.import_targets());
        self.check(
            refused,
            &format!("a key that is not accepted: {:?}", upload_texts(&summary)),
        );
        let preferences = &summary.imp().upload_group.imp().preferences_button;
        preferences.activate();
        let opened = until(2_000, || self.window.open_preferences().is_some()).await;
        let dialog = self.window.open_preferences();
        let page = dialog.as_ref().and_then(|d| d.visible_page_name());
        self.check(
            opened && page.as_deref() == Some("immich"),
            &format!("\"Open Preferences\" opens the page of the server: {page:?}"),
        );
        self.set_server(server, "good-key").await;
        if let Some(dialog) = dialog {
            dialog.close();
            until(2_000, || self.window.visible_dialog().is_none()).await;
        }
        // The preferences closed: the key may be another one now.
        let done = until(10_000, || self.uploads() == ["done"; 5]).await;
        self.check(
            done,
            &format!("with the right key the files go: {:?}", self.uploads()),
        );
        self.leave_summary().await;
    }

    /// “Check Connection” ends with the page `shown` of the status.
    async fn connection(&self, dialog: &Preferences, shown: &str, what: &str) {
        let inner = dialog.imp();
        inner.connection_row.set_visible(false);
        self.press(&inner.check_row);
        let told = until(10_000, || {
            let page = inner.connection_stack.visible_child_name();
            inner.connection_row.is_visible()
                && inner.check_row.is_sensitive()
                && page.as_deref() != Some("checking")
        })
        .await;
        let page = inner.connection_stack.visible_child_name();
        self.check(
            told && page.as_deref() == Some(shown),
            &format!(
                "{what}: {page:?} {} {:?}",
                inner.connection_row.title(),
                inner.connection_row.subtitle()
            ),
        );
    }
}

/// What the group of the uploads on `summary` says.
fn upload_texts(summary: &ImportSummary) -> (String, String) {
    let group = summary.imp().upload_group.imp();
    let row = &group.state_row;
    if !row.is_mapped() {
        return (group.progress_title.label().to_string(), String::new());
    }
    let subtitle = row.subtitle().unwrap_or_default();
    (row.title().to_string(), subtitle.to_string())
}
