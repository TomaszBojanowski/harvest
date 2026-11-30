// SPDX-License-Identifier: GPL-3.0-or-later

//! The files that wait for the Immich server uploaded in the background
//! (D52): at the start, after an import, and when something that stood in
//! the way is gone. It waits during an import, while the system saves power
//! and on a metered network. How it goes is on the summary of an import and
//! in the Log (D55).

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};

use super::HarvestWindow;
use crate::db::{self, DbError};
use crate::immich::queue::{self, Ended, Event, Pass};
use crate::immich::{Address, keyring};
use crate::ui::upload_group::{Status, UploadFacts, Wait};

/// How often what the window shows of the uploads is read again at most.
const REFRESH: Duration = Duration::from_millis(200);

/// The uploads of a window.
#[derive(Default)]
pub struct Uploading {
    /// Set, it stops the pass under way.
    stop: RefCell<Option<Arc<AtomicBool>>>,
    /// The passes in a row that the server or the network broke off.
    tries: Cell<usize>,
    /// When the next one starts by itself.
    retry: RefCell<Option<glib::SourceId>>,
    status: RefCell<Status>,
    /// The file under way, and how much of it went.
    under_way: Cell<(i64, u64)>,
    /// What the window shows is about to be read again.
    refresh: Cell<bool>,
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

    /// The address the files of the import of the panel go to, when they
    /// are to be uploaded after it.
    pub(super) fn upload_target(&self) -> Option<String> {
        self.import_panel()
            .uploads()
            .then(|| self.immich_server())
            .flatten()
            .map(|server| server.as_str().to_owned())
    }

    /// “Upload Now”: the files of `import` wait for the server of the
    /// settings, whatever became of them so far, and go (D55).
    pub(super) fn upload_now(&self, import: i64) {
        let Some(server) = self.immich_server() else {
            return;
        };
        let queued = self.with_database(|db| db.queue_import(import, server.as_str()));
        if let Some(Err(e)) = queued {
            glib::g_warning!("harvest", "cannot change the uploads: {e}");
        }
        self.upload_afresh();
        self.show_uploads();
    }

    /// The files that could not go are tried again as if they never had
    /// been: at the start, when the network is back and on a click.
    pub fn upload_afresh(&self) {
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
    pub fn upload_again(&self) {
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

    /// The uploads wait for the end of an import, for power or for another
    /// network.
    fn uploads_wait(&self) -> Option<Wait> {
        if self.import_is_running() {
            Some(Wait::Import)
        } else if gio::PowerProfileMonitor::get_default().is_power_saver_enabled() {
            Some(Wait::Power)
        } else if gio::NetworkMonitor::default().is_network_metered() {
            Some(Wait::Metered)
        } else {
            None
        }
    }

    fn set_upload_status(&self, status: Status) {
        self.imp().uploading.status.replace(status);
        self.show_uploads_soon();
    }

    /// Starts a pass over the files that wait, unless one is under way.
    fn upload(&self) {
        let imp = self.imp();
        if imp.uploading.stop.borrow().is_some() {
            return;
        }
        let waiting = self.immich_server().and_then(|server| {
            let waiting = self.with_database(|db| db.waiting_for(server.as_str()))?;
            let waiting = waiting
                .inspect_err(|e| glib::g_warning!("harvest", "cannot read the uploads: {e}"))
                .ok()?;
            (waiting > 0).then_some(server)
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
        imp.uploading.stop.replace(Some(stop.clone()));
        self.set_upload_status(Status::Running { speed: None });
        // Weak, so that an upload does not keep the window.
        let window = self.downgrade();
        glib::spawn_future_local(async move {
            let key = keyring::load(&server).await;
            let events = match key {
                Ok(Some(key)) => queue::start(db::default_path(), server, key, stop),
                failed => {
                    if let Some(window) = window.upgrade() {
                        window.upload_without_key(match failed {
                            Err(e) => Status::Keyring(e.to_string()),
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
                    Event::File => {
                        window.imp().uploading.under_way.set((0, 0));
                        window.show_uploads_soon();
                    }
                    Event::Sent {
                        bytes,
                        time,
                        file,
                        of_file,
                    } => {
                        window.imp().uploading.under_way.set((file, of_file));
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
        self.set_upload_status(status);
    }

    /// A pass is over.
    fn uploaded(&self, pass: Result<Pass, DbError>) {
        let uploading = &self.imp().uploading;
        uploading.stop.replace(None);
        uploading.under_way.set((0, 0));
        let pass = match pass {
            Ok(pass) => pass,
            Err(e) => {
                glib::g_warning!("harvest", "cannot read the uploads: {e}");
                self.set_upload_status(Status::Idle);
                return;
            }
        };
        glib::g_message!(
            "harvest",
            "Immich: {} files uploaded, {} there already, {} failed",
            pass.sent,
            pass.already,
            pass.failed
        );
        match pass.ended {
            Ended::Done => {
                uploading.tries.set(0);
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
                self.retry_upload(queue::retry_in(tries, &error));
                self.set_upload_status(Status::Later(error));
            }
        }
        self.show_journal();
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

    /// Shows the uploads of the import on the summary, and of the one whose
    /// details the Log shows.
    pub(super) fn show_uploads(&self) {
        let imp = self.imp();
        imp.uploading.refresh.set(false);
        if let Some(facts) = self
            .summary_import()
            .and_then(|i| self.upload_facts(i, false))
        {
            imp.summary_page.show_uploads(&facts);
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
        let (file, of_file) = self.imp().uploading.under_way.get();
        if of_file > 0
            && self.with_database(|db| db.has_file(import, file).unwrap_or(false)) == Some(true)
        {
            uploads.bytes_done += of_file;
        }
        Some(UploadFacts {
            import,
            uploads,
            status: self.imp().uploading.status.borrow().clone(),
            server: self.immich_server().map(|s| s.as_str().to_owned()),
            in_log,
        })
    }
}
