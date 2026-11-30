// SPDX-License-Identifier: GPL-3.0-or-later

//! The files that wait for the Immich server uploaded in the background
//! (D52): at the start, after an import, and when something that stood in
//! the way is gone. It waits during an import, while the system saves power
//! and on a metered network.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};

use super::HarvestWindow;
use crate::db::{self, DbError};
use crate::immich::queue::{self, Ended, Pass};
use crate::immich::{Address, keyring};

/// The uploads of a window.
#[derive(Default)]
pub struct Uploading {
    /// Set, it stops the pass under way.
    stop: RefCell<Option<Arc<AtomicBool>>>,
    /// The passes in a row that the server or the network broke off.
    tries: Cell<usize>,
    /// When the next one starts by itself.
    retry: RefCell<Option<glib::SourceId>>,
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

    /// The address the files of an import go to, when they are to be
    /// uploaded after it.
    pub(super) fn upload_target(&self) -> Option<String> {
        self.settings()
            .boolean("immich-auto")
            .then(|| self.immich_server())
            .flatten()
            .map(|server| server.as_str().to_owned())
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
        if self.uploads_wait() {
            if let Some(stop) = uploading.stop.borrow().as_ref() {
                stop.store(true, Ordering::Relaxed);
            }
        } else {
            self.upload();
        }
    }

    /// The uploads wait for the end of an import, for power or for another
    /// network.
    fn uploads_wait(&self) -> bool {
        self.import_is_running()
            || gio::PowerProfileMonitor::get_default().is_power_saver_enabled()
            || gio::NetworkMonitor::default().is_network_metered()
    }

    /// Starts a pass over the files that wait, unless one is under way.
    fn upload(&self) {
        let imp = self.imp();
        let Some(server) = self.immich_server() else {
            return;
        };
        if imp.uploading.stop.borrow().is_some() || self.uploads_wait() {
            return;
        }
        let waiting = self.with_database(|db| db.waiting_for(server.as_str()));
        match waiting {
            Some(Ok(0)) | None => return,
            Some(Ok(_)) => {}
            Some(Err(e)) => {
                glib::g_warning!("harvest", "cannot read the uploads: {e}");
                return;
            }
        }
        let stop = Arc::new(AtomicBool::new(false));
        imp.uploading.stop.replace(Some(stop.clone()));
        // Weak, so that an upload does not keep the window.
        let window = self.downgrade();
        glib::spawn_future_local(async move {
            let pass = match keyring::load(&server).await {
                Ok(Some(key)) => queue::start(db::default_path(), server, key, stop)
                    .recv()
                    .await
                    .ok(),
                Ok(None) => {
                    glib::g_message!("harvest", "Immich: there is no key in the keyring");
                    None
                }
                Err(e) => {
                    glib::g_message!("harvest", "Immich: the keyring: {e}");
                    None
                }
            };
            if let Some(window) = window.upgrade() {
                window.uploaded(pass);
            }
        });
    }

    /// A pass is over, or did not start.
    fn uploaded(&self, pass: Option<Result<Pass, DbError>>) {
        let uploading = &self.imp().uploading;
        uploading.stop.replace(None);
        let pass = match pass {
            Some(Ok(pass)) => pass,
            Some(Err(e)) => {
                glib::g_warning!("harvest", "cannot read the uploads: {e}");
                return;
            }
            None => return,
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
                self.retry_upload(pass.next);
            }
            // What it was told to stop for may be gone by now.
            Ended::Stopped => self.upload(),
            Ended::Blocked(error) => glib::g_message!("harvest", "Immich: {error}"),
            Ended::Later(error) => {
                glib::g_message!("harvest", "Immich: {error}");
                let tries = uploading.tries.get();
                uploading.tries.set(tries + 1);
                self.retry_upload(queue::retry_in(tries, &error));
            }
        }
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
}
