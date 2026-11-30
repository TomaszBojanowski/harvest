// SPDX-License-Identifier: GPL-3.0-or-later

//! The Immich page of the preferences in the tour (D53), with the server
//! of `tests/fake_immich.py` and the keyring of `tests/fake_secrets.py`.

use super::*;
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
        ];
        self.page_of(dialog, "immich", &page).await;
        let inner = dialog.imp();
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
        for (key, shown) in [
            ("wrong-key", "failed"),
            ("weak-key", "failed"),
            ("good-key", "connected"),
        ] {
            inner.key_row.set_text(key);
            self.connection(dialog, shown, key).await;
        }
        let account = inner.connection_row.subtitle().unwrap_or_default();
        self.check(
            account.contains("Immich 3.4.2") && account.contains("Anna"),
            &format!("the connection tells the version and the account: {account}"),
        );
        let connected = [&page[..], &[Target::Disconnect]].concat();
        self.page_of(dialog, "immich", &connected).await;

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
