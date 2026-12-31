// SPDX-License-Identifier: GPL-3.0-or-later

//! The Immich page of the preferences in the tour (D53), with the server
//! of `tests/fake_immich.py` and the keyring of `tests/fake_secrets.py`.

use super::*;
use crate::db::UploadTo;
use crate::immich::{Address, ApiKey, Client, Known, keyring};
use crate::ui::import_summary::ImportSummary;
use crate::ui::preferences::Preferences;
use crate::ui::upload_group::{Wait, wait_text};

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
            Target::AlbumName,
            Target::StackPairs,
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

        self.album(dialog).await;
        self.stacks(dialog).await;

        self.address_corrected_during_a_check(dialog, &server).await;
        self.address_corrected_before_a_check(dialog, &server).await;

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
        self.expect(
            "\"Disconnect\" forgets the server",
            || {
                (
                    inner.disconnect_group.is_visible(),
                    settings.string("immich-server").to_string(),
                    inner.server_row.text().to_string(),
                    inner.key_row.text().to_string(),
                    inner.connection_row.is_visible(),
                )
            },
            |(group, setting, server, key, connection)| {
                !group && setting.is_empty() && server.is_empty() && key.is_empty() && !connection
            },
        )
        .await;
        // The key goes out of the keyring in the background.
        let address = Address::parse(&server).ok();
        if let Some(address) = &address {
            let gone = out_of_keyring(address).await;
            self.check(gone, "the key of the server is out of the keyring");
        }
        inner.server_row.set_text(&server);
        self.connection(dialog, "failed", "the server without its key")
            .await;
        self.check(
            inner.key_row.text().is_empty(),
            "\"Disconnect\" takes the key out of the keyring",
        );
        // Without a key a second Disconnect takes nothing out of the keyring
        // that shows: a key put there first shows when it is done, so that it
        // does not take a key stored later.
        let mark = ApiKey::new("mark-key");
        if let (Some(address), Some(mark)) = (&address, &mark) {
            let stored = keyring::store(address, mark).await;
            self.check(stored.is_ok(), "a key is put in the keyring");
        }
        self.press(&inner.disconnect_row);
        self.expect(
            "\"Disconnect\" forgets the server again",
            || settings.string("immich-server").to_string(),
            String::is_empty,
        )
        .await;
        if let Some(address) = &address {
            let gone = out_of_keyring(address).await;
            self.check(
                gone,
                "\"Disconnect\" takes the key out of the keyring again",
            );
        }
    }

    /// What a server that does not answer comes to says nothing of the
    /// address typed meanwhile, which can be checked at once.
    async fn address_corrected_during_a_check(&self, dialog: &Preferences, server: &str) {
        let inner = dialog.imp();
        let silent = std::net::TcpListener::bind("127.0.0.1:0");
        let Some(address) = silent.as_ref().ok().and_then(|s| s.local_addr().ok()) else {
            self.check(false, "there is a server that does not answer");
            return;
        };
        inner.server_row.set_text(&format!("http://{address}"));
        inner.key_row.set_text("good-key");
        self.press(&inner.check_row);
        let checking = until(WAIT, || {
            inner.connection_stack.visible_child_name().as_deref() == Some("checking")
        })
        .await;
        let focused = inner.server_row.grab_focus();
        inner.server_row.set_text(server);
        let applied = focused && enter(&inner.server_row);
        let again = until(WAIT, || {
            self.window.settings().string("immich-server") == server
                && inner.check_row.is_sensitive()
        })
        .await;
        drop(silent);
        pause(500).await;
        self.check(
            checking && applied && again && !inner.connection_row.is_visible(),
            &format!(
                "a check of the address before says nothing of the new one: {checking} {applied} {again} {}",
                inner.connection_row.title()
            ),
        );
    }

    /// The address is corrected while the check still waits for the key of
    /// the one before: that one is not asked any more, nor sent the key of
    /// the new one.
    async fn address_corrected_before_a_check(&self, dialog: &Preferences, server: &str) {
        let inner = dialog.imp();
        let keyring_held = glib::user_runtime_dir().join("keyring-held");
        let held = std::fs::write(&keyring_held, "").is_ok();
        inner.server_row.set_text("http://127.0.0.1:1");
        self.press(&inner.check_row);
        let saved = || self.window.settings().string("immich-server");
        let first = until(WAIT, || saved() == "http://127.0.0.1:1").await;
        let focused = inner.server_row.grab_focus();
        inner.server_row.set_text(server);
        let applied = focused && enter(&inner.server_row);
        let second = until(WAIT, || saved() == server).await;
        let answers = std::fs::remove_file(&keyring_held).is_ok();
        self.expect(
            "the key of the address corrected is there",
            || inner.key_row.text() == "good-key",
            |there| *there,
        )
        .await;
        pause(500).await;
        self.check(
            held && first && applied && second && answers && !inner.connection_row.is_visible(),
            &format!(
                "a check that waited for its key asks no address before: {held} {first} {applied} \
                 {second} {answers} {}",
                inner.connection_row.title()
            ),
        );
    }

    /// The switch of the stacks, off until it is clicked: only with it on
    /// the key needs its permission (D109).
    async fn stacks(&self, dialog: &Preferences) {
        let inner = dialog.imp();
        let settings = self.window.settings();
        let off = !inner.stacks_row.is_active() && !settings.boolean("immich-stacks");
        inner.key_row.set_text("plain-key");
        self.connection(
            dialog,
            "connected",
            "a key without the permission of a stack",
        )
        .await;
        inner.stacks_row.set_active(true);
        let on = until(WAIT, || settings.boolean("immich-stacks")).await;
        self.check(
            off && on,
            &format!("the pairs are stacked once that is turned on: {off} {on}"),
        );
        self.connection(dialog, "failed", "the same key with the stacks on")
            .await;
        let said = inner.connection_row.title();
        self.check(
            said.contains("stack.create"),
            &format!("the permission a stack needs is named: {said}"),
        );
        inner.key_row.set_text("good-key");
        self.connection(dialog, "connected", "a key that may make a stack")
            .await;
        inner.stacks_row.set_active(false);
        let off = until(WAIT, || !settings.boolean("immich-stacks")).await;
        self.check(off, "the stacks are turned off again");
        settings.reset("immich-stacks");
    }

    /// The name of the album: one that cannot work is told and not saved,
    /// and with one the key needs its permissions.
    async fn album(&self, dialog: &Preferences) {
        let inner = dialog.imp();
        let settings = self.window.settings();
        let normal = inner.upload_group.description();
        inner.album_row.set_text("{date} {session}");
        let saved = settings.string("immich-album") == "{date} {session}";
        inner.album_row.set_text("{counter}");
        let told = inner.upload_group.description() != normal;
        self.check(
            saved
                && told
                && inner.album_row.has_css_class("error")
                && settings.string("immich-album") != "{counter}",
            &format!(
                "an album that cannot work is told: {:?}",
                inner.upload_group.description()
            ),
        );
        inner.album_row.set_text("{date} {session}");
        inner.key_row.set_text("plain-key");
        self.connection(
            dialog,
            "failed",
            "a key without the permissions of an album",
        )
        .await;
        inner.key_row.set_text("good-key");
        self.connection(dialog, "connected", "a key that may fill an album")
            .await;
        inner.album_row.set_text("");
        self.check(
            settings.string("immich-album").is_empty()
                && inner.upload_group.description() == normal
                && !inner.album_row.has_css_class("error"),
            "without a name there is no album",
        );
    }

    /// A click on a row that is a button.
    fn press(&self, row: &adw::ButtonRow) {
        let pressed = row.activate();
        self.check(pressed, &format!("{} can be pressed", row.title()));
    }

    /// The states of the uploads of the latest import.
    pub(super) fn uploads(&self) -> Vec<String> {
        self.window
            .with_database(|db| db.upload_states(db.latest_import().ok().flatten()?).ok())
            .flatten()
            .unwrap_or_default()
            .into_iter()
            .map(|(state, _)| state)
            .collect()
    }

    /// The server of the settings is `server`, with `key` in the keyring.
    pub(super) async fn set_server(&self, server: &str, key: &str) {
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
        until(WAIT, || self.window.import_is_open()).await;
        let without = inner.upload_row.get_visible();
        self.survey("the panel without a server", || {
            self.import_targets(&[Target::RecentName])
        })
        .await;
        self.set_server(server, "good-key").await;
        self.survey("the panel with a server", || {
            self.import_targets(&[Target::UploadSwitch, Target::RecentName])
        })
        .await;
        let host = inner.upload_row.subtitle().unwrap_or_default();
        self.check(
            !without
                && inner.upload_row.get_visible()
                && !host.is_empty()
                && server.ends_with(host.as_str()),
            &format!("the panel offers to upload to the server that is set: {host}"),
        );
        let off = !panel.uploads();
        let auto = settings.set_boolean("immich-auto", true).is_ok();
        let on = panel.uploads();
        inner.upload_row.set_active(false);
        let changed = !panel.uploads() && settings.boolean("immich-auto");
        self.window.close_import();
        until(WAIT, || !self.window.import_is_open()).await;
        self.activate("win.import");
        let open = until(WAIT, || self.window.import_is_open()).await;
        self.check(
            open && off && auto && on && changed && panel.uploads(),
            &format!("the switch is as the preferences say at first: {off} {on} {changed}"),
        );
        self.window.close_import();
        let closed = until(WAIT, || !self.window.import_is_open()).await;
        self.check(closed, "the panel closes");
    }

    /// An import whose files are to be uploaded: they wait while it runs
    /// and go once it is over (D52), and the summary tells it (D55).
    pub(super) async fn uploading(&self) {
        let Some(server) = var("HARVEST_TOUR_IMMICH") else {
            self.check(false, "there is an Immich server for the tour");
            return;
        };
        let settings = self.window.settings();
        self.upload_switch(&server).await;
        let uploads = || self.uploads();
        self.activate("win.select-all");
        slow::DELAY_MS.store(150, Ordering::Relaxed);
        hold();
        self.start_import("date").await;
        let queued = let_until(|| !uploads().is_empty()).await;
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
        go_on();
        slow::DELAY_MS.store(0, Ordering::Relaxed);
        until(WAIT, || self.page() == "summary").await;
        let done = until(WAIT, || uploads() == ["done"; 5]).await;
        self.check(
            done,
            &format!("after the import its files are uploaded: {:?}", uploads()),
        );
        let uploaded = self.latest_files();
        self.check(
            uploaded.iter().all(|f| f.state == FileState::Uploaded),
            "the files of the import say so",
        );
        let summary = self.imp().summary_page.get();
        // The five files went now, or some were on the server already from
        // an upload before that a slower computer had not finished.
        let told = until(WAIT, || {
            summary.imp().upload_group.imp().state_row.is_mapped()
                && numbers_in(&upload_texts(&summary)) == 5
        })
        .await;
        self.survey("the summary of an uploaded import", || {
            self.import_targets(&[])
        })
        .await;
        self.check(
            told && upload_targets(&summary).is_empty(),
            &format!("the summary tells the upload: {:?}", upload_texts(&summary)),
        );
        self.leave_summary().await;
        self.upload_that_waits(&server).await;
        self.uploads_in_log(&server).await;
        self.upload_paused(&server).await;
        self.upload_asked_meanwhile(&server).await;
        self.address_changed_while_uploading(&server).await;
        self.server_removed_while_uploading(&server).await;
        self.key_changed_while_uploading(&server).await;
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
        until(WAIT, || self.page() == "summary").await;
        let waits = until(WAIT, || {
            upload_targets(&summary) == [Target::UploadNow] && !upload_texts(&summary).1.is_empty()
        })
        .await;
        self.survey("the summary with a silent server", || {
            self.import_targets(&[Target::UploadNow])
        })
        .await;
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
        let refused = until(WAIT, || {
            upload_targets(&summary) == [Target::UploadPreferences]
        })
        .await;
        self.survey("the summary with a wrong key", || {
            self.import_targets(&[Target::UploadPreferences])
        })
        .await;
        self.check(
            refused,
            &format!("a key that is not accepted: {:?}", upload_texts(&summary)),
        );
        let preferences = &summary.imp().upload_group.imp().preferences_button;
        preferences.activate();
        let opened = until(WAIT, || self.window.open_preferences().is_some()).await;
        let dialog = self.window.open_preferences();
        let page = dialog.as_ref().and_then(|d| d.visible_page_name());
        self.check(
            opened && page.as_deref() == Some("immich"),
            &format!("\"Open Preferences\" opens the page of the server: {page:?}"),
        );
        self.set_server(server, "good-key").await;
        if let Some(dialog) = dialog {
            dialog.close();
            until(WAIT, || self.window.visible_dialog().is_none()).await;
        }
        // The preferences closed: the key may be another one now.
        let done = until(WAIT, || self.uploads() == ["done"; 5]).await;
        self.check(
            done,
            &format!("with the right key the files go: {:?}", self.uploads()),
        );
        let quiet = until(WAIT, || {
            self.imp().uploading.notified.borrow().is_none() && !self.imp().upload_line.is_visible()
        })
        .await;
        self.check(quiet, "once the files went, nothing is told any more");
        self.leave_summary().await;
    }

    /// The uploads of imports in the Log (D55): how many files wait under
    /// the row and why over the list, “Upload Now” and the files that were
    /// not uploaded on the details, and an import made before there was
    /// a server.
    async fn uploads_in_log(&self, server: &str) {
        let imp = self.imp();
        let details = imp.journal_summary.get();
        self.activate("win.select-all");
        self.set_server("http://127.0.0.1:1", "good-key").await;
        self.start_import("date").await;
        until(WAIT, || self.page() == "summary").await;
        self.leave_summary().await;
        self.window.show_view("log");
        let list = imp.journal_list.upcast_ref::<gtk::Widget>();
        let wait = crate::ui::upload_group::waiting_text(5);
        let row = until(WAIT, || {
            find_all::<gtk::Label>(list)
                .iter()
                .any(|l| l.label() == wait.as_str() && l.is_mapped())
        })
        .await;
        let line = until(WAIT, || imp.upload_line.is_mapped()).await;
        // Counted again while the list is shown, and scrolled to.
        let (one, kept) = self.one_goes(list, "http://127.0.0.1:1").await;
        self.check(
            one && kept,
            &format!("a file that goes is counted in its row, in its place: {one} {kept}"),
        );
        self.survey("the Log with files that wait", || self.current_targets(&[]))
            .await;
        // The server is tried again meanwhile; once it does not answer, the
        // line says why the files wait.
        let told = until(WAIT, || !imp.upload_spinner.is_visible()).await;
        self.check(
            row && line && told,
            &format!(
                "the Log tells that they wait and why: {}",
                imp.upload_label.label()
            ),
        );

        // A copy changed since: it is not uploaded.
        let copy = self
            .window
            .with_database(|db| {
                let import = db.latest_import().ok().flatten()?;
                let file = db.files(import).ok()?.into_iter().next_back()?;
                Some(self.window.destination().join(file.target_path))
            })
            .flatten()
            .unwrap_or_default();
        let whole = std::fs::read(&copy).unwrap_or_default();
        let changed = std::fs::write(&copy, b"changed").is_ok();
        self.open_latest().await;
        self.background_over("the details of an import that waits are looked at")
            .await;
        self.survey("the details of an import that waits", || {
            self.current_targets(&[Target::UploadNow])
        })
        .await;
        let offers = upload_targets(&details) == [Target::UploadNow];
        // A server that has none of the files.
        let empty = format!("{server}/{}", std::process::id());
        let button = details.imp().upload_group.imp().upload_button.get();
        self.upload_stops_unseen(&empty, &button).await;
        self.set_server(&empty, "good-key").await;
        button.activate();
        let failed = until(WAIT, || {
            self.uploads().iter().filter(|s| *s == "failed").count() == 1
                && self.uploads().iter().filter(|s| *s == "done").count() == 4
                && upload_targets(&details) == [Target::UploadNow]
        })
        .await;
        let group = details.imp().upload_group.imp();
        self.expect(
            "a copy that changed is listed as not uploaded",
            || {
                let rows = group.failed_list.observe_children().n_items();
                (
                    changed,
                    offers,
                    failed,
                    rows,
                    group.failed_group.is_mapped(),
                )
            },
            |(changed, offers, failed, rows, shown)| {
                *changed && *offers && *failed && *rows == 1 && *shown
            },
        )
        .await;
        self.survey("the details with a file not uploaded", || {
            self.current_targets(&[Target::UploadNow])
        })
        .await;
        let again = std::fs::write(&copy, &whole).is_ok();
        group.upload_button.activate();
        let done = until(WAIT, || self.uploads() == ["done"; 5]).await;
        let gone = until(WAIT, || !group.failed_group.is_mapped()).await;
        self.check(
            again && done && gone,
            &format!("put back, it goes on \"Try Again\": {:?}", self.uploads()),
        );
        self.check(
            gtk::test_accessible_has_relation(
                &*group.progress_bar,
                gtk::AccessibleRelation::LabelledBy,
            ),
            "the bar of the uploads is named by their title",
        );
        self.background_over("the key is set again").await;
        self.set_server(server, "good-key").await;

        // An import that is not to be uploaded.
        self.window.show_view("import");
        self.activate("win.select-all");
        self.activate("win.import");
        until(WAIT, || self.window.import_is_open()).await;
        self.window
            .import_panel()
            .imp()
            .upload_row
            .set_active(false);
        self.start_import("date").await;
        until(WAIT, || self.page() == "summary").await;
        let silent = !self.imp().summary_page.imp().upload_group.get_visible();
        self.leave_summary().await;
        self.open_latest().await;
        self.survey("the details of an older import", || {
            self.current_targets(&[Target::UploadAll])
        })
        .await;
        let offered = upload_targets(&details) == [Target::UploadAll] && self.uploads().is_empty();
        let pressed = group.upload_all_row.activate();
        let sent = until(WAIT, || self.uploads() == ["done"; 5]).await;
        self.check(
            silent && offered && pressed && sent,
            &format!(
                "an older import is uploaded from its details: {silent} {offered} {:?}",
                self.uploads()
            ),
        );
        self.background_over("the album in the Log").await;
        self.album_in_log(server).await;
        self.stacks_in_log(server).await;
        self.back_to_the_list().await;
        // Once the rows are there to say it.
        let said = || -> Vec<String> {
            find_all::<gtk::Label>(list)
                .iter()
                .filter(|l| l.is_mapped())
                .map(|l| l.label().to_string())
                .collect()
        };
        self.expect("under the row nothing waits any more", said, |said| {
            !said.is_empty() && !said.contains(&wait)
        })
        .await;
        self.window.show_view("import");
    }

    /// While the files of an import go, an older one whose files wait for
    /// another server says so on its details in the Log; queued there with
    /// “Upload Now”, it waits in the queue and is uploaded after the other
    /// (D78).
    async fn upload_asked_meanwhile(&self, server: &str) {
        let details = self.imp().journal_summary.get();
        let group = details.imp().upload_group.imp();
        self.set_server(server, "good-key").await;
        let older = self.latest();
        let slow = format!("{server}/slow-{}", std::process::id());
        self.set_server(&slow, "good-key").await;
        // Its files are on another server; here they wait for one where
        // nothing listens.
        let elsewhere = UploadTo {
            server: "http://127.0.0.1:1".to_owned(),
            album: None,
            stacks: false,
        };
        let queued = self.window.with_database(|db| {
            db.forget_uploads(older)?;
            db.queue_import(older, &elsewhere)
        });
        self.open_latest().await;
        self.window.show_view("import");
        self.activate("win.select-all");
        self.start_import("date").await;
        until(WAIT, || self.page() == "summary").await;
        let import = self.latest();
        self.window.show_view("log");
        let some = until(WAIT, || self.went(import).0 > 0).await;
        let (went, all) = self.went(import);
        // Without a pause from here to the click: the pass is under way.
        let shown = self.window.journal_row_and_shown(0).1;
        let (title, waits) = upload_texts(&details);
        self.check(
            matches!(queued, Some(Ok(())))
                && shown == Some(older)
                && waits.contains(&elsewhere.server)
                && upload_targets(&details) == [Target::UploadNow]
                && !group.progress_row.is_mapped(),
            &format!(
                "while other files go, files that wait for another server say so: \
                 {title:?} {waits:?}"
            ),
        );
        // The pass after this one waits for its key until its line is read.
        let keyring_held = glib::user_runtime_dir().join("keyring-held");
        let held = std::fs::write(&keyring_held, "").is_ok();
        group.upload_button.emit_clicked();
        // The pass under way has none of them; the import it has tells on
        // its summary how far it got.
        let in_queue = |text: &str| matches!(text, "Waiting in queue" | "Czeka w\u{a0}kolejce");
        let (title, waits) = upload_texts(&details);
        let going = self.imp().summary_page.imp().upload_group.imp();
        let goes = going.progress_row.get_visible() && !going.state_row.get_visible();
        self.check(
            title == crate::ui::upload_group::waiting_text(5)
                && in_queue(&waits)
                && upload_targets(&details).is_empty()
                && !group.progress_row.is_mapped()
                && goes,
            &format!(
                "queued while other files go, they wait in the queue, without a bar: \
                 {title:?} {waits:?} {goes}"
            ),
        );
        self.survey("the details of an import in the queue", || {
            self.current_targets(&[])
        })
        .await;
        let lines = self.lines_before_told(older, &keyring_held).await;
        self.check(
            held && !lines.is_empty() && lines.iter().all(String::is_empty),
            &format!("a pass that has not told its files shows no numbers over the Log: {lines:?}"),
        );
        let done = until(WAIT, || {
            [import, older].iter().all(|i| self.upload_is_whole(*i))
        })
        .await;
        self.check(
            some && went < all && done,
            &format!(
                "an import queued at {went} of {all} goes after it: {:?}",
                self.went(older)
            ),
        );
        self.expect(
            "once they went, the details tell so",
            || {
                let bar = group.progress_row.is_mapped();
                (upload_texts(&details), upload_targets(&details), bar)
            },
            |(texts, targets, bar)| {
                numbers_in(texts) == 5 && !in_queue(&texts.1) && targets.is_empty() && !bar
            },
        )
        .await;
        self.window.show_view("import");
        self.leave_summary().await;
    }

    /// What the line over the Log says from the end of the pass under way
    /// until the next one, which has the files of `import`, tells how many
    /// files it has: each thing it says, once. The keyring answers once
    /// `keyring_held` is gone, which it is as soon as the line is read.
    async fn lines_before_told(&self, import: i64, keyring_held: &std::path::Path) -> Vec<String> {
        let uploading = &self.imp().uploading;
        let mut lines: Vec<String> = Vec::new();
        let start = std::time::Instant::now();
        while start.elapsed().as_millis() < u128::from(WAIT) {
            if uploading.imports.borrow().is_some() {
                let has = |imports: &std::collections::BTreeSet<i64>| imports.contains(&import);
                if uploading.imports.borrow().as_ref().is_some_and(has) {
                    break;
                }
            } else if self.window.uploads_run() {
                // As it is now, not at the next refresh.
                self.window.show_uploads();
                let line = self.imp().upload_label.label().to_string();
                if !lines.contains(&line) {
                    lines.push(line);
                }
                std::fs::remove_file(keyring_held).ok();
            }
            // The next turn of the loop: the key is read meanwhile.
            pause(0).await;
        }
        // Gone already, unless nothing was read.
        std::fs::remove_file(keyring_held).ok();
        lines
    }

    /// While the system saves power and on a metered network the uploads
    /// wait, one under way breaks off, and the reason is told (D52).
    async fn upload_paused(&self, server: &str) {
        let uploading = &self.imp().uploading;
        let summary = self.imp().summary_page.get();
        // A server that has none of the files.
        let empty = format!("{server}/paused-{}", std::process::id());
        self.set_server(&empty, "good-key").await;
        for wait in [Wait::Power, Wait::Metered] {
            uploading.pretended.set(Some(wait));
            self.activate("win.select-all");
            self.start_import("date").await;
            until(WAIT, || self.page() == "summary").await;
            let told = until(WAIT, || upload_texts(&summary).1 == wait_text(wait)).await;
            self.survey("the summary of a paused upload", || {
                self.import_targets(&[])
            })
            .await;
            self.check(
                told && self.uploads() == ["waiting"; 5] && upload_targets(&summary).is_empty(),
                &format!("the upload waits: {:?}", upload_texts(&summary)),
            );
            uploading.pretended.set(None);
            self.window.upload_again();
            let done = until(WAIT, || self.uploads() == ["done"; 5]).await;
            self.check(done, &format!("then it goes on: {:?}", self.uploads()));
            self.background_over("the summary is left").await;
            self.leave_summary().await;
        }
    }

    /// An import whose files cannot be added to their album, for the key
    /// has no permission, and then are; and one whose album has no name.
    async fn album_in_log(&self, server: &str) {
        let details = self.imp().journal_summary.get();
        let group = details.imp().upload_group.imp();
        self.window.show_view("import");
        let settings = self.window.settings();
        let set = settings.set_string("immich-album", "{date} {session}");
        self.check(set.is_ok(), "an album is set");
        self.set_server(server, "plain-key").await;
        self.activate("win.select-all");
        self.start_import("date").await;
        until(WAIT, || self.page() == "summary").await;
        let summary = self.imp().summary_page.get();
        let refused = until(WAIT, || upload_targets(&summary) == [Target::AlbumAgain]).await;
        self.survey("the summary without its album", || {
            self.import_targets(&[Target::AlbumAgain])
        })
        .await;
        let left = || {
            self.window
                .with_database(|db| db.uploads_of(db.latest_import().ok().flatten()?).ok())
                .flatten()
                .map(|uploads| (uploads.done, uploads.to_album))
        };
        let album = &summary.imp().upload_group.imp().album_row;
        self.expect(
            "a key that cannot fill an album uploads all the same",
            || (refused, left(), album.subtitle()),
            |(refused, left, _)| *refused && *left == Some((5, 5)),
        )
        .await;
        self.leave_summary().await;
        // Before a key that can fill the album, which takes up what was not
        // added by itself.
        self.open_latest().await;
        self.survey("the details without their album", || {
            self.current_targets(&[Target::AlbumAgain])
        })
        .await;
        self.set_server(server, "good-key").await;
        group.album_button.activate();
        let added = until(WAIT, || {
            left() == Some((5, 0)) && !group.album_row.is_visible()
        })
        .await;
        self.check(
            added,
            &format!("with the permission they are added: {:?}", left()),
        );
        // Named after the sessions, which have no names here.
        let import = self.latest();
        let nameless = UploadTo {
            server: server.to_owned(),
            album: Some("{session}".to_owned()),
            stacks: false,
        };
        let queued = self.window.with_database(|db| {
            db.forget_uploads(import)?;
            db.queue_import(import, &nameless)
        });
        self.check(
            matches!(queued, Some(Ok(()))),
            "the files go to an album without a name",
        );
        self.window.show_view("import");
        self.open_latest().await;
        let row = &group.no_album_row;
        self.expect(
            "the files that go to no album are told",
            || (row.is_mapped(), row.title().to_string()),
            |(shown, title)| *shown && title.starts_with("5 "),
        )
        .await;
        self.window.upload_now(import);
        self.expect(
            "uploaded again, they go to the album of the settings, which has a name",
            || (left(), row.is_mapped()),
            |(left, shown)| *left == Some((5, 0)) && !*shown,
        )
        .await;
        self.background_over("the album is set back").await;
        settings.reset("immich-album");
    }

    /// An import with a RAW+JPG pair whose key may make no stack, and then
    /// may: the server has it with the JPG on top (D109).
    async fn stacks_in_log(&self, server: &str) {
        let details = self.imp().journal_summary.get();
        let group = details.imp().upload_group.imp();
        self.window.show_view("import");
        let settings = self.window.settings();
        let set = settings.set_boolean("immich-stacks", true);
        self.check(set.is_ok(), "the pairs are to be stacked");
        // Its files are new there.
        let account = format!("{server}/v4-stacks-{}", std::process::id());
        self.set_server(&account, "plain-key").await;
        self.activate("win.select-all");
        self.start_import("date").await;
        until(WAIT, || self.page() == "summary").await;
        let summary = self.imp().summary_page.get();
        let refused = until(WAIT, || upload_targets(&summary) == [Target::StackAgain]).await;
        self.survey("the summary with a pair that is not stacked", || {
            self.import_targets(&[Target::StackAgain])
        })
        .await;
        let left = || {
            self.window
                .with_database(|db| db.uploads_of(db.latest_import().ok().flatten()?).ok())
                .flatten()
                .map(|uploads| (uploads.done, uploads.to_stack))
        };
        let row = &summary.imp().upload_group.imp().stack_row;
        self.expect(
            "a key that cannot make a stack uploads all the same",
            || (refused, left(), row.title(), row.subtitle()),
            |(refused, left, title, why)| {
                *refused
                    && *left == Some((5, 1))
                    && title.starts_with("1 ")
                    && why.as_ref().is_some_and(|why| why.contains("stack.create"))
            },
        )
        .await;
        let none = stacks_on(&account).await;
        self.leave_summary().await;
        self.open_latest().await;
        self.survey("the details with a pair that is not stacked", || {
            self.current_targets(&[Target::StackAgain])
        })
        .await;
        self.set_server(&account, "good-key").await;
        group.stack_button.activate();
        let stacked = until(WAIT, || {
            left() == Some((5, 0)) && !group.stack_row.is_visible()
        })
        .await;
        let there = stacks_on(&account).await;
        let right = there.len() == 1
            && matches!(&there[0][..], [top, raw]
                if top.ends_with(".JPG") && raw.ends_with(".RW2")
                    && top.trim_end_matches(".JPG") == raw.trim_end_matches(".RW2"));
        self.check(
            none.is_empty() && stacked && right,
            &format!("with the permission the pair is a stack: {none:?} {there:?}"),
        );
        self.background_over("the stacks are turned off").await;
        settings.reset("immich-stacks");
    }

    /// Marks a file of the latest import as uploaded: its row in the Log
    /// counts four that wait, and the model of the list is the same.
    pub(super) async fn one_goes(&self, list: &gtk::Widget, server: &str) -> (bool, bool) {
        let model = self.imp().journal_list.model();
        let sent = self.window.with_database(|db| {
            let import = db.latest_import().ok().flatten()?;
            let file = db.files(import).ok()?.first()?.id;
            let there = crate::db::Uploaded {
                asset: "asset-1",
                already: false,
                trashed: false,
            };
            db.upload_done(server, file, &there).ok()
        });
        self.window.show_uploads();
        let four = crate::ui::upload_group::waiting_text(4);
        let counted = until(WAIT, || {
            find_all::<gtk::Label>(list)
                .iter()
                .any(|l| l.label() == four.as_str() && l.is_mapped())
        })
        .await;
        (
            counted && sent.flatten().is_some(),
            model == self.imp().journal_list.model(),
        )
    }

    /// An error that stays is told by a notification when another window is
    /// the active one, and once.
    async fn upload_stops_unseen(&self, server: &str, button: &gtk::Button) {
        let uploading = &self.imp().uploading;
        self.set_server(server, "wrong-key").await;
        let notify = |on| self.window.settings().set_boolean("notify", on).is_ok();
        self.check(notify(true), "what ends unseen is told");
        let other = gtk::Window::new();
        other.present();
        let away = until(WAIT, || !self.window.is_active()).await;
        button.activate();
        let told = until(WAIT, || uploading.notified.borrow().is_some()).await;
        self.check(
            away && told,
            &format!("an error that stays is told when another window is active: {away} {told}"),
        );
        other.destroy();
        self.window.present();
        let back = until(WAIT, || self.window.is_active()).await;
        self.check(back && notify(false), "the window is active again");
    }

    /// Uploads under load: in each round the card is imported and uploaded,
    /// and while that goes it is imported again and `HARVEST_TOUR_FOLDERS`
    /// is looked through, with the upload paused, its server changed and
    /// “Upload Now” pressed at random. No file goes during the import; in
    /// the end the server has every copy, in its album, and none failed.
    pub(super) async fn stress_upload(&self) {
        let mapped = until(WAIT, || self.window.is_mapped()).await;
        let shown = until(60_000, || self.page() == "files").await;
        self.check(mapped && shown, "the large card is shown");
        let (Some(server), Some(root), Some(folder)) = (
            var("HARVEST_TOUR_IMMICH"),
            self.window.shown_source_path(),
            var("HARVEST_TOUR_FOLDERS").map(std::path::PathBuf::from),
        ) else {
            self.check(false, "the server, the card and the folder are there");
            self.finish();
            return;
        };
        let settings = self.window.settings().clone();
        let set = settings
            .set_boolean("immich-auto", true)
            .and(settings.set_string("immich-album", "{YYYY}"));
        self.check(set.is_ok(), "the files are to be uploaded into an album");
        // Not in the folder: ramfs tells no free space.
        let base = self.window.destination();
        let mut random = Random::new();
        for n in 0..STRESS_PASSES {
            let account = format!("{server}/stress-{}-{n}", std::process::id());
            self.set_server(&account, "good-key").await;
            let first = self
                .stress_import_to(&base.join(format!("first-{n}")))
                .await;
            let shown = until(60_000, || self.page() == "summary").await;
            let some = until(WAIT, || self.went(first).0 > 0).await;
            let (went, all) = self.went(first);
            self.check(
                shown && some && went < all,
                &format!("the upload {n} is under way: {went} of {all}"),
            );
            self.activate("win.close-summary");
            until(WAIT, || self.page() == "files").await;

            let longer = media_under(&folder).into_keys();
            let longer = longer
                .map(|file| make_longer(&file).is_ok())
                .filter(|ok| *ok);
            self.check(
                longer.count() > 100,
                "the photos on disk are to be read again",
            );
            let told = self.window.look_through_again(vec![folder.clone()]);
            let destination = base.join(format!("second-{n}"));
            let second = self.stress_import_to(&destination).await;
            self.change_the_upload(&mut random, &account, first).await;
            let summary = until(60_000, || self.page() == "summary").await;
            self.check(
                summary && self.all_copies_right(&root, &destination),
                &format!("import {n}: every copy is right and nothing is left"),
            );
            self.imp().uploading.pretended.set(None);
            self.set_server(&account, "good-key").await;
            self.window.upload_now(first);
            let done = until(120_000, || {
                [first, second].iter().all(|i| self.upload_is_whole(*i))
            })
            .await;
            self.check(
                done,
                &format!(
                    "upload {n} is whole: {}",
                    self.upload_left(&[first, second])
                ),
            );
            let on_server = self.all_on_server(&account, &[first, second]).await;
            self.check(
                on_server,
                &format!("the server has every copy of round {n}"),
            );
            let _ = told.recv().await;
            self.activate("win.close-summary");
            let back = until(WAIT, || self.page() == "files").await;
            self.check(back, &format!("round {n}: back to the shots"));
            eprintln!("harvest: tour: stress: {} uploads done", n + 1);
        }
        pause(SETTLE).await;
        self.finish();
    }

    /// Starts an import of the card to `destination`; its number.
    pub(super) async fn stress_import_to(&self, destination: &std::path::Path) -> i64 {
        let before = self.latest();
        let settings = self.window.settings();
        let set = settings.set_string("destination-folder", &destination.to_string_lossy());
        slow::DELAY_MS.store(5, Ordering::Relaxed);
        self.activate("win.select-all");
        self.activate("win.start-import");
        let started = until(WAIT, || self.latest() > before).await;
        self.check(set.is_ok() && started, "an import starts");
        self.latest()
    }

    fn latest(&self) -> i64 {
        let latest = self.window.with_database(|db| db.latest_import());
        latest.and_then(Result::ok).flatten().unwrap_or(0)
    }

    /// Which of the copies of `import` the account at `account` has.
    async fn on_account(&self, account: &str, import: i64) -> Vec<bool> {
        let files = self.window.with_database(|db| db.files(import));
        let sums: Vec<String> = (files.and_then(Result::ok).unwrap_or_default().into_iter())
            .filter_map(|file| file.sha1)
            .collect();
        let (Ok(address), Some(key)) = (Address::parse(account), ApiKey::new("plain-key")) else {
            return Vec::new();
        };
        let known = gio::spawn_blocking(move || {
            let sums: Vec<&str> = sums.iter().map(String::as_str).collect();
            Client::new(address, key).known(&sums)
        });
        match known.await {
            Ok(Ok(known)) => (known.iter())
                .map(|k| matches!(k, Known::There { .. }))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The address changes while the files of an import go (D78). Typed in
    /// the preferences it is saved only once it is applied, with Enter, and
    /// the pass goes on meanwhile; then the pass ends after the files under
    /// way, and the rest goes to the new address, none to both. Typed and
    /// left without applying it, it is not saved.
    async fn address_changed_while_uploading(&self, server: &str) {
        let Some(second) = var("HARVEST_TOUR_IMMICH_SECOND") else {
            self.check(false, "there is a second Immich server for the tour");
            return;
        };
        let account = format!("slower-moved-{}", std::process::id());
        let old = format!("{server}/{account}");
        let new = format!("{second}/{account}");
        let stored = match (Address::parse(&new), ApiKey::new("good-key")) {
            (Ok(address), Some(key)) => keyring::store(&address, &key).await.is_ok(),
            _ => false,
        };
        self.set_server(&old, "good-key").await;
        let import = self.latest();
        // Its files went to another server before: they go again.
        let forgotten = self.window.with_database(|db| db.forget_uploads(import));
        self.check(
            matches!(forgotten, Some(Ok(()))),
            "the uploads of the import are forgotten",
        );
        self.window.upload_now(import);
        let some = until(WAIT, || self.went(import).0 >= 1).await;
        let Some(dialog) = self.open_immich().await else {
            return;
        };
        let row = &dialog.imp().server_row;
        // Typed letter by letter, the address is saved only once it is
        // applied: the pass goes on meanwhile.
        let mut kept = true;
        // Typed in by a person: the field has the focus.
        let focused = row.grab_focus();
        row.delete_text(0, -1);
        // Each letter in a turn of the loop of its own, quickly enough for
        // files to be left once it is typed, also on a slow computer.
        for letter in new.chars() {
            let mut end = row.text().chars().count() as i32;
            row.insert_text(&letter.to_string(), &mut end);
            pause(0).await;
            kept &= self.window.settings().string("immich-server") == old;
        }
        let ran = self.window.uploads_run();
        self.check(
            focused && kept && ran,
            "an address typed in is not saved before it is applied, and the files go on",
        );
        let (before, all) = self.went(import);
        let applied = enter(row);
        let set = until(WAIT, || {
            self.window.settings().string("immich-server") == new
        })
        .await;
        dialog.close();
        until(WAIT, || self.window.visible_dialog().is_none()).await;
        let over = until(WAIT, || self.went(import).0 == all).await;
        let on_old = self.on_account(&old, import).await;
        let on_new = self.on_account(&new, import).await;
        let old_has = on_old.iter().filter(|there| **there).count() as u64;
        let both = on_old
            .iter()
            .zip(&on_new)
            .filter(|(a, b)| **a && **b)
            .count();
        let either = on_old
            .iter()
            .zip(&on_new)
            .filter(|(a, b)| **a || **b)
            .count() as u64;
        self.check(
            stored && some && applied && set && over && all == 5,
            &format!("the files of an import go while the address changes: {before} of {all}"),
        );
        self.check(
            (before..=before + 2).contains(&old_has) && old_has < all && both == 0 && either == all,
            &format!(
                "the old address got the files up to the two under way, the new one the rest, none both: {on_old:?} {on_new:?} ({before} went before)"
            ),
        );
        // Typed and left without applying it, it is not saved.
        let Some(dialog) = self.open_immich().await else {
            return;
        };
        let row = &dialog.imp().server_row;
        row.set_text(&old);
        dialog.close();
        until(WAIT, || self.window.visible_dialog().is_none()).await;
        // What closing would save is saved in the next turns of the loop.
        pause(500).await;
        self.check(
            self.window.settings().string("immich-server") == new,
            "an address typed in and not applied is not saved when the preferences close",
        );
    }

    /// The server is disconnected while the files of an import go (D78):
    /// the files under way end, the pass stops, and the files say that no
    /// server is set. An address set later takes over none of them.
    async fn server_removed_while_uploading(&self, server: &str) {
        let Some(second) = var("HARVEST_TOUR_IMMICH_SECOND") else {
            self.check(false, "there is a second Immich server for the tour");
            return;
        };
        let account = format!("slower-removed-{}", std::process::id());
        let old = format!("{server}/{account}");
        let later = format!("{second}/{account}");
        self.set_server(&old, "good-key").await;
        let import = self.latest();
        let forgotten = self.window.with_database(|db| db.forget_uploads(import));
        self.check(
            matches!(forgotten, Some(Ok(()))),
            "the uploads of the import are forgotten",
        );
        self.window.upload_now(import);
        let some = until(WAIT, || self.went(import).0 >= 1).await;
        let Some(dialog) = self.open_immich().await else {
            return;
        };
        let (before, all) = self.went(import);
        self.press(&dialog.imp().disconnect_row);
        let stopped = until(WAIT, || !self.window.uploads_run()).await;
        pause(500).await;
        let (after, _) = self.went(import);
        let on_old = self.on_account(&old, import).await;
        let old_has = on_old.iter().filter(|there| **there).count() as u64;
        self.check(
            some && stopped && (before..=before + 2).contains(&after) && after < all && old_has == after,
            &format!(
                "disconnected while files go, the server gets the two files under way and the pass stops: {before} then {after} of {all}, {on_old:?}"
            ),
        );
        dialog.close();
        until(WAIT, || self.window.visible_dialog().is_none()).await;
        let details = self.imp().journal_summary.get();
        self.open_latest().await;
        let texts = ["No Immich server is set", "Nie ustawiono serwera Immich"];
        let told = until(WAIT, || texts.contains(&upload_texts(&details).1.as_str())).await;
        self.check(
            told,
            &format!(
                "the files that wait say that no server is set: {:?}",
                upload_texts(&details)
            ),
        );
        // Typed in and applied later, the address of another server.
        let Some(dialog) = self.open_immich().await else {
            return;
        };
        let row = &dialog.imp().server_row;
        let focused = row.grab_focus();
        row.set_text(&later);
        let applied = enter(row)
            && until(WAIT, || {
                self.window.settings().string("immich-server") == later
            })
            .await;
        dialog.close();
        until(WAIT, || self.window.visible_dialog().is_none()).await;
        pause(500).await;
        let on_later = self.on_account(&later, import).await;
        let texts = [
            format!("They wait for {old}"),
            format!("Czekają na serwer {old}"),
        ];
        let still = until(WAIT, || texts.contains(&upload_texts(&details).1)).await;
        self.check(
            focused
                && applied
                && still
                && self.went(import).0 == after
                && on_later == [false; 5]
                && !self.window.uploads_run(),
            &format!(
                "a server set later takes over none of the files: {:?} {on_later:?} {:?}",
                self.went(import),
                upload_texts(&details)
            ),
        );
        self.window.show_view("import");
    }

    /// Opens the Immich page of the preferences.
    async fn open_immich(&self) -> Option<Preferences> {
        self.window.show_preferences("immich");
        until(WAIT, || self.window.visible_dialog().is_some()).await;
        let dialog = self.window.visible_dialog().and_downcast::<Preferences>();
        self.check(dialog.is_some(), "the preferences are open");
        dialog
    }

    /// The key of the server stops working while files go; a new key typed
    /// in the preferences is stored only once it is applied, and then, with
    /// them open, lets the rest go (D78).
    async fn key_changed_while_uploading(&self, server: &str) {
        let revoked = format!("{server}/revoked-{}/slow", std::process::id());
        self.set_server(&revoked, "good-key").await;
        let import = self.latest();
        // Its files went to another server before: they go again.
        let forgotten = self.window.with_database(|db| db.forget_uploads(import));
        self.check(
            matches!(forgotten, Some(Ok(()))),
            "the uploads of the import are forgotten",
        );
        self.window.upload_now(import);
        let two = until(WAIT, || self.went(import).0 == 2).await;
        // The third is refused with the key.
        let stuck = until(WAIT, || {
            self.uploads().iter().any(|state| state == "waiting") && !self.window.uploads_run()
        })
        .await;
        let Some(dialog) = self.open_immich().await else {
            return;
        };
        // Typed letter by letter, the key is stored only once it is
        // applied: until then the keyring has the old one, and nothing goes.
        let row = &dialog.imp().key_row;
        let focused = row.grab_focus();
        row.delete_text(0, -1);
        let mut kept = true;
        for letter in "plain-key".chars() {
            let mut end = row.text().chars().count() as i32;
            row.insert_text(&letter.to_string(), &mut end);
            pause(5).await;
            kept &= self.went(import).0 == 2;
        }
        // What a change would store is stored in the next turns of the loop.
        pause(500).await;
        let stored = match Address::parse(&revoked) {
            Ok(address) => keyring::load(&address).await,
            Err(_) => Ok(None),
        };
        let old = matches!(&stored, Ok(Some(key)) if key.secret() == "good-key");
        self.check(
            focused && kept && old && self.went(import).0 == 2,
            "a key typed in is not stored before it is applied, and nothing goes meanwhile",
        );
        self.press(&dialog.imp().check_row);
        let rest = until(WAIT, || self.went(import).0 == 5).await;
        let on = self.on_account(&revoked, import).await;
        self.check(
            two && stuck && rest && on == [true; 5],
            &format!(
                "with the key refused the rest waits, and a new key saved with the preferences open lets it go: {:?}",
                self.uploads()
            ),
        );
        dialog.close();
        until(WAIT, || self.window.visible_dialog().is_none()).await;
    }

    /// The files of `import` that went, and all that are to go.
    fn went(&self, import: i64) -> (u64, u64) {
        let uploads = self.window.with_database(|db| db.uploads_of(import));
        let uploads = uploads.and_then(Result::ok);
        uploads.map_or((0, 0), |uploads| (uploads.done, uploads.total))
    }

    /// How far the uploads of `imports` got, when not to their end.
    pub(super) fn upload_left(&self, imports: &[i64]) -> String {
        let of = |import: &i64| {
            let uploads = self.window.with_database(|db| db.uploads_of(*import));
            uploads.and_then(Result::ok).unwrap_or_default()
        };
        let left: Vec<_> = imports.iter().map(of).collect();
        let status = self.imp().uploading.status.borrow();
        format!("{left:?} {status:?}")
    }

    /// Every file of `import` went, and is in its album.
    pub(super) fn upload_is_whole(&self, import: i64) -> bool {
        let uploads = self.window.with_database(|db| db.uploads_of(import));
        uploads.and_then(Result::ok).is_some_and(|uploads| {
            uploads.total > 0
                && uploads.done == uploads.total
                && uploads.others + uploads.to_album == 0
                && uploads.failed.is_empty()
        })
    }

    /// Until the import under way ends: pauses and goes on with the upload,
    /// changes its server and presses “Upload Now”, at random. Nothing goes
    /// meanwhile, but the file that was under way.
    async fn change_the_upload(&self, random: &mut Random, account: &str, import: i64) {
        let uploading = &self.imp().uploading;
        pause(500).await;
        let before = self.went(import).0;
        let (mut changes, mut after) = (0, before);
        while self.window.import_is_running() {
            match random.below(5) {
                0 => uploading.pretended.set(Some(Wait::Power)),
                1 => uploading.pretended.set(None),
                2 => self.set_server("http://127.0.0.1:1", "good-key").await,
                3 => self.set_server(account, "good-key").await,
                _ => self.window.upload_now(import),
            }
            self.window.upload_again();
            changes += 1;
            if self.window.import_is_running() {
                after = self.went(import).0;
            }
            pause(random.below(60)).await;
        }
        slow::DELAY_MS.store(0, Ordering::Relaxed);
        self.check(
            changes > 10 && before == after,
            &format!("{changes} changes; during the import nothing goes: {before} {after}"),
        );
    }

    /// The server at `account` has the copies of these imports.
    pub(super) async fn all_on_server(&self, account: &str, imports: &[i64]) -> bool {
        let files = |import: &i64| self.window.with_database(|db| db.files(*import));
        let sums: Vec<String> = imports
            .iter()
            .filter_map(|import| files(import)?.ok())
            .flatten()
            .filter_map(|file| file.sha1)
            .collect();
        let (Ok(address), Some(key)) = (Address::parse(account), ApiKey::new("good-key")) else {
            return false;
        };
        let known = gio::spawn_blocking(move || {
            let sums: Vec<&str> = sums.iter().map(String::as_str).collect();
            Client::new(address, key).known(&sums)
        });
        matches!(known.await, Ok(Ok(known)) if !known.is_empty()
            && known.iter().all(|k| matches!(k, Known::There { .. })))
    }

    /// “Check Connection” ends with the page `shown` of the status.
    async fn connection(&self, dialog: &Preferences, shown: &str, what: &str) {
        let inner = dialog.imp();
        inner.connection_row.set_visible(false);
        self.press(&inner.check_row);
        let told = until(WAIT, || {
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

/// The sum of the numbers in the title and subtitle of an upload, as
/// "2 files uploaded" and "3 were on the server already".
fn numbers_in((title, subtitle): &(String, String)) -> u32 {
    (title.split(|c: char| !c.is_ascii_digit()))
        .chain(subtitle.split(|c: char| !c.is_ascii_digit()))
        .filter_map(|n| n.parse::<u32>().ok())
        .sum()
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

/// Enter in the field of `row`, which applies what is typed in it.
fn enter(row: &adw::EntryRow) -> bool {
    let text = row.delegate().and_downcast::<gtk::Text>();
    text.inspect(|text| text.emit_by_name::<()>("activate", &[]))
        .is_some()
}

/// Waits up to WAIT ms for the keyring to have no key for `address`.
async fn out_of_keyring(address: &Address) -> bool {
    for _ in 0..WAIT / 50 {
        if matches!(keyring::load(address).await, Ok(None)) {
            return true;
        }
        pause(50).await;
    }
    false
}

/// The names of the files of each stack the fake server has at `account`,
/// the one on top first, as the server itself says.
async fn stacks_on(account: &str) -> Vec<Vec<String>> {
    let account = account.trim_start_matches("http://").to_owned();
    let asked = gio::spawn_blocking(move || -> Option<Vec<Vec<String>>> {
        use std::io::{Read, Write};
        let (host, path) = account.split_once('/')?;
        let mut stream = std::net::TcpStream::connect(host).ok()?;
        let question = format!("GET /{path}/api/stacks HTTP/1.0\r\nx-api-key: good-key\r\n\r\n");
        stream.write_all(question.as_bytes()).ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).ok()?;
        let (_, body) = answer.split_once("\r\n\r\n")?;
        let stacks: serde_json::Value = serde_json::from_str(body).ok()?;
        let names = |stack: &serde_json::Value| {
            let assets = stack["assets"].as_array().into_iter().flatten();
            let name =
                |asset: &serde_json::Value| asset["originalFileName"].as_str().map(str::to_owned);
            assets.filter_map(name).collect()
        };
        Some(stacks.as_array()?.iter().map(names).collect())
    });
    asked.await.ok().flatten().unwrap_or_default()
}
