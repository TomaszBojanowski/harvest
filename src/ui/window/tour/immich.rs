// SPDX-License-Identifier: GPL-3.0-or-later

//! The Immich page of the preferences in the tour (D53), with the server
//! of `tests/fake_immich.py` and the keyring of `tests/fake_secrets.py`.

use super::*;
use crate::immich::{Address, ApiKey, keyring};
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

    /// An import whose files are to be uploaded: they wait while it runs
    /// and go once it is over (D52).
    pub(super) async fn uploading(&self) {
        let Some(server) = var("HARVEST_TOUR_IMMICH").and_then(|s| Address::parse(&s).ok()) else {
            return;
        };
        let settings = self.window.settings();
        let Some(key) = ApiKey::new("good-key") else {
            return;
        };
        let stored = keyring::store(&server, &key).await;
        let set = settings
            .set_string("immich-server", server.as_str())
            .and(settings.set_boolean("immich-auto", true));
        self.check(
            stored.is_ok() && set.is_ok(),
            "a server to upload to is set",
        );
        let uploads = || -> Vec<String> {
            self.window
                .with_database(|db| db.upload_states(db.latest_import().ok().flatten()?).ok())
                .flatten()
                .unwrap_or_default()
                .into_iter()
                .map(|(state, _)| state)
                .collect()
        };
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
        self.leave_summary().await;
        settings.reset("immich-auto");
        settings.reset("immich-server");
        let forgotten = keyring::forget(&server).await;
        self.check(forgotten.is_ok(), "the server is set back");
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
