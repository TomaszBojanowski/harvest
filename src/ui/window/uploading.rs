// SPDX-License-Identifier: GPL-3.0-or-later

//! The files that wait for the Immich server uploaded in the background
//! (D52): at the start, after an import, and when something that stood in
//! the way is gone. It waits during an import and a rename, while the system
//! saves power and on a metered network. How it goes is on the summary of an
//! import and in the Log (D55).

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use super::HarvestWindow;
use crate::db::{self, DbError, UploadTo};
use crate::immich::queue::{self, Ended, Event, Pass, UnderWay};
use crate::immich::{Address, ImmichError, keyring};
use crate::pattern::AlbumName;
use crate::sources::display_path;
use crate::ui::cannot_write_text;
use crate::ui::upload_group::{Status, UploadFacts, Wait, line_text, notification};

/// The name of the notification of the uploads: another one replaces it.
const NOTIFICATION: &str = "immich";
/// How often what the window shows of the uploads is read again at most.
const REFRESH: Duration = Duration::from_millis(200);

/// The uploads of a window.
#[derive(Default)]
pub(crate) struct Uploading {
    /// Set, it stops the pass under way.
    stop: RefCell<Option<Arc<AtomicBool>>>,
    /// Set, the pass under way ends after its files under way (D78).
    ends: RefCell<Option<Arc<AtomicBool>>>,
    /// The address of the server in the settings, as it was last.
    server: RefCell<Option<String>>,
    /// The files that wait for the first address go to the second once the
    /// pass under way has ended: its files under way go to the first.
    moving: RefCell<Option<(String, String)>>,
    /// A pass was asked for while one was under way: it may not know of all
    /// the files, nor of another server.
    again: Cell<bool>,
    /// The passes in a row that the server or the network broke off.
    tries: Cell<usize>,
    /// When the next one starts by itself.
    retry: RefCell<Option<glib::SourceId>>,
    pub(super) status: RefCell<Status>,
    /// The files under way, and how much of each went.
    under_way: RefCell<Vec<UnderWay>>,
    /// The files of the pass that went so far, and all of them.
    files: Cell<(usize, usize)>,
    /// The imports the pass under way has files of, once it told them.
    pub(super) imports: RefCell<Option<BTreeSet<i64>>>,
    /// Why files on the server are not in their albums.
    album: RefCell<Option<ImmichError>>,
    /// Why RAW+JPG pairs there are not stacked.
    stacks: RefCell<Option<ImmichError>>,
    /// What the window shows is about to be read again.
    refresh: Cell<bool>,
    /// The error the last notification told.
    pub(super) notified: RefCell<Option<Status>>,
    /// As if the system saved power or the network were metered, in the
    /// tour.
    #[cfg(debug_assertions)]
    pub(super) pretended: Cell<Option<Wait>>,
}

impl Uploading {
    fn cancel_retry(&self) {
        if let Some(retry) = self.retry.take() {
            retry.remove();
        }
    }
}

impl Drop for Uploading {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.store(true, Ordering::Relaxed);
        }
        self.cancel_retry();
    }
}

impl HarvestWindow {
    pub(super) fn setup_uploading(&self) {
        gio::NetworkMonitor::default().connect_network_changed(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_, available| {
                if available {
                    window.upload_afresh();
                } else {
                    window.upload_again();
                }
            }
        ));
        gio::NetworkMonitor::default().connect_network_metered_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| window.upload_again()
        ));
        gio::PowerProfileMonitor::get_default().connect_power_saver_enabled_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| window.upload_again()
        ));
    }

    /// The server of the settings.
    pub(super) fn immich_server(&self) -> Option<Address> {
        Address::parse(&self.settings().string("immich-server")).ok()
    }

    /// Where the files of the import of the panel go, when they are to be
    /// uploaded after it.
    pub(super) fn upload_target(&self) -> Option<UploadTo> {
        self.import_panel()
            .uploads()
            .then(|| self.immich_server())
            .flatten()
            .map(|server| self.upload_to(&server))
    }

    /// The same of an import that starts by itself, as the preferences say.
    pub(super) fn upload_target_of_settings(&self) -> Option<UploadTo> {
        let server = self.immich_server()?;
        self.settings()
            .boolean("immich-auto")
            .then(|| self.upload_to(&server))
    }

    /// `server`, with the album and the stacks of the settings.
    fn upload_to(&self, server: &Address) -> UploadTo {
        let album = self.settings().string("immich-album");
        let named = AlbumName::parse(&album).is_ok_and(|name| name.is_some());
        UploadTo {
            server: server.as_str().to_owned(),
            album: named.then(|| album.trim().to_owned()),
            stacks: self.settings().boolean("immich-stacks"),
        }
    }

    /// “Upload Now”: the files of `import` that wait or failed go to the
    /// server of the settings (D55); those uploaded stay as they are.
    pub(super) fn upload_now(&self, import: i64) {
        let Some(server) = self.immich_server() else {
            return;
        };
        let to = self.upload_to(&server);
        let queued = self.try_database(|db| db.queue_import(import, &to));
        if let Err(e) = queued.and_then(|queued| queued) {
            glib::g_warning!("harvest", "cannot change the uploads: {e}");
            self.toast(&cannot_write_text(&e));
        }
        self.upload_afresh();
        self.show_uploads();
    }

    /// The files that could not go are tried again as if they never had
    /// been: at the start, when the network is back and on a click.
    pub(crate) fn upload_afresh(&self) {
        if let Some(server) = self.immich_server() {
            let forgotten = self.with_database(|db| db.forget_upload_tries(server.as_str()));
            if let Some(Err(e)) = forgotten {
                glib::g_warning!("harvest", "cannot change the uploads: {e}");
            }
        }
        self.upload_again();
    }

    /// Something that stood in the way of the uploads changed: they go on
    /// now, or stop.
    pub(crate) fn upload_again(&self) {
        let uploading = &self.imp().uploading;
        uploading.tries.set(0);
        uploading.cancel_retry();
        if self.uploads_wait().is_some()
            && let Some(stop) = uploading.stop.borrow().as_ref()
        {
            stop.store(true, Ordering::Relaxed);
        }
        self.upload();
    }

    /// A volume was mounted: it may be the disk with the files that wait
    /// (D91). A key or a setting that is missing does not come with it, and
    /// the keyring is not to ask again at each card.
    pub(super) fn upload_from_mounted(&self) {
        let missing = matches!(
            *self.imp().uploading.status.borrow(),
            Status::NoKey | Status::Keyring(_) | Status::Blocked(_)
        );
        if !missing {
            self.upload_again();
        }
    }

    /// A pass is under way (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn uploads_run(&self) -> bool {
        self.imp().uploading.stop.borrow().is_some()
    }

    /// The address of the server in the settings now.
    pub(super) fn remember_server(&self) {
        let server = self.immich_server().map(|s| s.as_str().to_owned());
        self.imp().uploading.server.replace(server);
    }

    /// The address of the server changed in the settings (D78): what
    /// waited for the old one waits for the new one, and the pass under way
    /// ends after its files under way. Without an address nothing is moved, and an
    /// address set later takes over nothing.
    pub(super) fn server_changed(&self) {
        let new = self.immich_server().map(|s| s.as_str().to_owned());
        let old = self.imp().uploading.server.replace(new.clone());
        if old == new {
            return;
        }
        if let (Some(old), Some(new)) = (old, new) {
            let uploading = &self.imp().uploading;
            // Changed again before the pass ended: from the first address.
            let from = (uploading.moving.take()).map_or(old, |(from, _)| from);
            uploading
                .moving
                .replace((from != new).then_some((from, new)));
            if uploading.stop.borrow().is_none() {
                self.move_waiting();
            }
        }
        self.end_pass_after_files();
    }

    /// The files that waited for the address before wait for the new one.
    fn move_waiting(&self) {
        let Some((old, new)) = self.imp().uploading.moving.take() else {
            return;
        };
        let moved = self.with_database(|db| db.move_waiting(&old, &new));
        if let Some(Err(e)) = moved {
            glib::g_warning!("harvest", "cannot change the uploads: {e}");
        }
    }

    /// The server or its key changed: the pass under way ends after its
    /// files under way, and the next one goes with the new settings (D78).
    pub(super) fn end_pass_after_files(&self) {
        let uploading = &self.imp().uploading;
        if let Some(ends) = uploading.ends.borrow().as_ref() {
            ends.store(true, Ordering::Relaxed);
        }
        self.upload_again();
    }

    /// The uploads wait for the end of an import or of a rename, for power
    /// or for another network.
    fn uploads_wait(&self) -> Option<Wait> {
        #[cfg(debug_assertions)]
        if let Some(wait) = self.imp().uploading.pretended.get() {
            return Some(wait);
        }
        if self.import_is_running() {
            Some(Wait::Import)
        } else if self.files_are_renamed() {
            Some(Wait::Rename)
        } else if gio::PowerProfileMonitor::get_default().is_power_saver_enabled() {
            Some(Wait::Power)
        } else if gio::NetworkMonitor::default().is_network_metered() {
            Some(Wait::Metered)
        } else {
            None
        }
    }

    fn set_upload_status(&self, status: Status) {
        self.notify_of(&status);
        let uploading = &self.imp().uploading;
        if !matches!(status, Status::Running { .. }) {
            uploading.files.set((0, 0));
        }
        uploading.status.replace(status);
        self.show_uploads_soon();
    }

    /// An error that stays is told once when nobody looks at the window.
    fn notify_of(&self, status: &Status) {
        let uploading = &self.imp().uploading;
        let text = notification(
            status,
            !self.is_unseen(),
            uploading.notified.borrow().as_ref(),
        );
        let (Some(text), Some(app)) = (text, self.application()) else {
            return;
        };
        let notification = gio::Notification::new(&gettext("The upload to Immich stopped"));
        notification.set_body(Some(&text));
        app.send_notification(Some(NOTIFICATION), &notification);
        uploading.notified.replace(Some(status.clone()));
    }

    /// The uploads go: what was told of them is over.
    fn withdraw_notification(&self) {
        if self.imp().uploading.notified.take().is_some()
            && let Some(app) = self.application()
        {
            app.withdraw_notification(NOTIFICATION);
        }
    }

    /// Starts a pass over the files that wait, after the one under way if
    /// there is one.
    fn upload(&self) {
        let imp = self.imp();
        if imp.uploading.stop.borrow().is_some() {
            imp.uploading.again.set(true);
            return;
        }
        let waiting = self.immich_server().and_then(|server| {
            let left = match self.with_database(|db| db.left_for(server.as_str()))? {
                Ok(left) => left,
                Err(e) => {
                    self.database_failed(&e);
                    return None;
                }
            };
            (left > 0).then_some(server)
        });
        let Some(server) = waiting else {
            self.set_upload_status(Status::Idle);
            return;
        };
        if let Some(wait) = self.uploads_wait() {
            self.set_upload_status(Status::Waiting(wait));
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let ends = Arc::new(AtomicBool::new(false));
        imp.uploading.stop.replace(Some(stop.clone()));
        imp.uploading.ends.replace(Some(ends.clone()));
        // Not the numbers of the pass before, until this one tells its own.
        imp.uploading.files.set((0, 0));
        self.set_upload_status(Status::Running { speed: None });
        // Weak, so that an upload does not keep the window.
        let window = self.downgrade();
        #[cfg(debug_assertions)]
        let working = self.working("uploading");
        glib::spawn_future_local(async move {
            #[cfg(debug_assertions)]
            let _working = working;
            let key = keyring::load(&server).await;
            let events = match key {
                Ok(Some(key)) => queue::start(db::default_path(), server, key, stop, ends),
                failed => {
                    if let Some(window) = window.upgrade() {
                        window.upload_without_key(match failed {
                            Err(e) => Status::Keyring(e),
                            Ok(_) => Status::NoKey,
                        });
                    }
                    return;
                }
            };
            while let Ok(event) = events.recv().await {
                let Some(window) = window.upgrade() else {
                    break;
                };
                match event {
                    Event::Started { files, imports } => {
                        let uploading = &window.imp().uploading;
                        uploading.files.set((0, files));
                        uploading.imports.replace(Some(imports));
                        window.show_uploads_soon();
                    }
                    Event::Sorted => window.show_uploads_soon(),
                    Event::File(file) => {
                        let uploading = &window.imp().uploading;
                        (uploading.under_way.borrow_mut()).retain(|other| other.file != file);
                        let (done, files) = uploading.files.get();
                        uploading.files.set((done + 1, files));
                        window.show_uploads_soon();
                    }
                    Event::Sent { bytes, time, files } => {
                        window.imp().uploading.under_way.replace(files);
                        let speed = (bytes as f64 / time.as_secs_f64().max(0.001)) as u64;
                        window.set_upload_status(Status::Running { speed: Some(speed) });
                    }
                    Event::Over(pass) => window.uploaded(pass),
                }
            }
        });
    }

    fn upload_without_key(&self, status: Status) {
        glib::g_message!("harvest", "Immich: no key: {status:?}");
        self.imp().uploading.stop.replace(None);
        self.imp().uploading.ends.replace(None);
        self.move_waiting();
        self.set_upload_status(status);
        if self.imp().uploading.again.replace(false) {
            self.upload();
        }
    }

    /// A pass is over.
    fn uploaded(&self, pass: Result<Pass, DbError>) {
        let uploading = &self.imp().uploading;
        uploading.stop.replace(None);
        uploading.ends.replace(None);
        self.move_waiting();
        uploading.under_way.take();
        uploading.imports.replace(None);
        let pass = match pass {
            Ok(pass) => pass,
            Err(e) => {
                self.database_failed(&e);
                self.set_upload_status(Status::Idle);
                return;
            }
        };
        glib::g_message!(
            "harvest",
            "Immich: {} files uploaded, {} there already, {} failed, {} added to albums, \
             {} pairs stacked",
            pass.sent,
            pass.already,
            pass.failed,
            pass.added,
            pass.stacked
        );
        if pass.pace.files > 0 {
            glib::g_message!("harvest", "Immich: {}", pass.pace);
        }
        if let Some(error) = &pass.album {
            glib::g_message!("harvest", "Immich: not in their albums: {error}");
        }
        if let Some(error) = &pass.stacks {
            glib::g_message!("harvest", "Immich: pairs not stacked: {error}");
        }
        uploading.album.replace(pass.album);
        uploading.stacks.replace(pass.stacks);
        if uploading.again.replace(false) {
            self.upload();
            return;
        }
        match pass.ended {
            Ended::Done => {
                uploading.tries.set(0);
                self.withdraw_notification();
                self.set_upload_status(Status::Idle);
                self.retry_upload(pass.next);
            }
            // What it was told to stop for may be gone by now.
            Ended::Stopped => self.upload(),
            Ended::Blocked(error) => {
                glib::g_message!("harvest", "Immich: {error}");
                self.set_upload_status(Status::Blocked(error));
            }
            Ended::Later(error) => {
                glib::g_message!("harvest", "Immich: {error}");
                let tries = uploading.tries.get();
                uploading.tries.set(tries + 1);
                self.retry_upload(Some(queue::retry_in(tries, &error)));
                self.set_upload_status(Status::Later(error));
            }
        }
    }

    /// The database cannot be read or written, as on a full disk: another
    /// pass is tried later.
    fn database_failed(&self, error: &DbError) {
        glib::g_warning!("harvest", "cannot read or write the uploads: {error}");
        self.retry_upload(Some(queue::LAST_RETRY));
    }

    /// Starts another pass after `delay`, if any.
    fn retry_upload(&self, delay: Option<Duration>) {
        let Some(delay) = delay else {
            return;
        };
        let retry = glib::timeout_add_local_once(
            delay,
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move || {
                    // It is over: there is nothing to cancel.
                    window.imp().uploading.retry.replace(None);
                    window.upload();
                }
            ),
        );
        self.imp().uploading.cancel_retry();
        self.imp().uploading.retry.replace(Some(retry));
    }

    /// Reads what the window shows of the uploads again, in a moment.
    fn show_uploads_soon(&self) {
        if self.imp().uploading.refresh.replace(true) {
            return;
        }
        glib::timeout_add_local_once(
            REFRESH,
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move || window.show_uploads()
            ),
        );
    }

    /// Shows the uploads of the import on the summary, of the one whose
    /// details the Log shows, and over the list of the Log.
    pub(super) fn show_uploads(&self) {
        let imp = self.imp();
        imp.uploading.refresh.set(false);
        let status = imp.uploading.status.borrow();
        let line = line_text(&status, imp.uploading.files.get());
        imp.upload_spinner
            .set_visible(matches!(*status, Status::Running { .. }));
        drop(status);
        imp.upload_line.set_visible(line.is_some());
        imp.upload_label.set_label(&line.unwrap_or_default());
        self.show_waiting();
        if let Some(facts) = self
            .summary_import()
            .and_then(|i| self.upload_facts(i, false))
        {
            imp.summary_page.show_uploads(&facts);
        }
        // What goes may be what the gates wait for.
        if self.deletes_after_upload() {
            self.show_gates_in_turn();
        }
        let shown = imp.journal_shown.borrow().as_ref().map(|import| import.id);
        if let Some(facts) = shown.and_then(|import| self.upload_facts(import, true)) {
            imp.journal_summary.show_uploads(&facts);
        }
    }

    fn upload_facts(&self, import: i64, in_log: bool) -> Option<UploadFacts> {
        let mut uploads = self
            .with_database(|db| db.uploads_of(import))?
            .inspect_err(|e| glib::g_warning!("harvest", "cannot read the uploads: {e}"))
            .ok()?;
        for file in self.imp().uploading.under_way.borrow().iter() {
            if file.import == import {
                uploads.bytes_done += file.sent;
            }
        }
        let folder = Path::new(&uploads.destination);
        let away = (uploads.waiting > 0 && !folder.is_dir())
            .then(|| display_path(folder, &glib::home_dir()));
        let imports = self.imp().uploading.imports.borrow();
        Some(UploadFacts {
            import,
            uploads,
            status: self.imp().uploading.status.borrow().clone(),
            outside_pass: imports.as_ref().is_some_and(|i| !i.contains(&import)),
            away,
            album: self.imp().uploading.album.borrow().clone(),
            stacks: self.imp().uploading.stacks.borrow().clone(),
            server: self.immich_server().map(|s| s.as_str().to_owned()),
            in_log,
            after_upload: self.deletes_after_upload(),
        })
    }
}
