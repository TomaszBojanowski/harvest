// SPDX-License-Identifier: GPL-3.0-or-later

//! The photos on disk looked through in the background while the window
//! is open (D49), waiting during an import and while the system saves
//! power; once they are, the sources scanned are recognized again (D46).

use std::sync::Arc;

use adw::subclass::prelude::*;
use gtk::gio::prelude::*;
use gtk::{gio, glib};

use super::HarvestWindow;
use crate::db;
use crate::on_disk::{self, Event, Pause, Reason};

/// Looking through the photos on disk; dropped, it stops.
pub(crate) struct Browsing {
    pause: Arc<Pause>,
    power: gio::PowerProfileMonitor,
    power_changed: Option<glib::SignalHandlerId>,
}

impl Drop for Browsing {
    fn drop(&mut self) {
        self.pause.stop();
        if let Some(handler) = self.power_changed.take() {
            self.power.disconnect(handler);
        }
    }
}

impl HarvestWindow {
    /// Starts looking through the photos on disk, once.
    pub(crate) fn look_through_photos_on_disk(&self) {
        if self.imp().browsing.borrow().is_some() {
            return;
        }
        let pictures = glib::user_special_dir(glib::UserDirectory::Pictures);
        self.browse(pictures.into_iter().collect());
    }

    /// Looks through `folders` and the destinations of the imports; the
    /// channel tells when the pass is over.
    fn browse(&self, folders: Vec<std::path::PathBuf>) -> async_channel::Receiver<()> {
        let pause = Arc::new(Pause::default());
        let power = gio::PowerProfileMonitor::get_default();
        pause.set(Reason::PowerSaver, power.is_power_saver_enabled());
        pause.set(Reason::Import, self.import_is_running());
        pause.set(Reason::Rename, self.files_are_renamed());
        let power_changed = power.connect_power_saver_enabled_notify({
            let pause = pause.clone();
            move |power| pause.set(Reason::PowerSaver, power.is_power_saver_enabled())
        });
        let events = on_disk::start(db::default_path(), folders, pause.clone());
        // One before has ended, or stops here.
        self.imp().browsing.replace(Some(Browsing {
            pause,
            power,
            power_changed: Some(power_changed),
        }));
        self.recognize_after(events)
    }

    /// The Log shows how far looking through the photos on disk got; once
    /// it is over, the sources scanned are recognized again, and the channel
    /// tells it on.
    fn recognize_after(
        &self,
        events: async_channel::Receiver<Event>,
    ) -> async_channel::Receiver<()> {
        let (done, told) = async_channel::bounded(1);
        let window = self.downgrade();
        #[cfg(debug_assertions)]
        let working = self.working("looking through the photos on disk");
        glib::spawn_future_local(async move {
            #[cfg(debug_assertions)]
            let _working = working;
            while let Ok(event) = events.recv().await {
                let Some(window) = window.upgrade() else {
                    break;
                };
                match event {
                    Event::Progress { done, estimate } => {
                        window.imp().browsing_progress.set(Some((done, estimate)));
                        window.show_browsing();
                    }
                    Event::Over => {
                        window.imp().browsing_progress.set(None);
                        window.show_browsing();
                        window.recognize_again();
                        break;
                    }
                }
            }
            let _ = done.send(()).await;
        });
        told
    }

    /// Looks through `folders` and the destinations of the imports again,
    /// then recognizes the sources again; the channel tells when the pass
    /// is over (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn look_through_again(
        &self,
        folders: Vec<std::path::PathBuf>,
    ) -> async_channel::Receiver<()> {
        self.browse(folders)
    }

    /// A rename or an undo of one is under way.
    pub(super) fn files_are_renamed(&self) -> bool {
        self.imp().renaming.get() > 0
    }

    /// Looking through the photos on disk waits while an import runs.
    pub(super) fn pause_browsing_for_import(&self, running: bool) {
        if let Some(browsing) = self.imp().browsing.borrow().as_ref() {
            browsing.pause.set(Reason::Import, running);
        }
    }

    /// Files are being renamed, or a rename is taken back: looking through
    /// the photos on disk waits, and so do every import, the uploads and the
    /// deletion from a card (D110). The database has the new paths only at the
    /// end, so until then the copies moved look deleted, and a source read
    /// meanwhile is recognized again. A rename and an undo in another folder
    /// may be under way at once: the wait ends with the last of them.
    pub(super) fn set_renaming(&self, begins: bool) {
        let under_way = self.imp().renaming.get();
        self.imp()
            .renaming
            .set(if begins { under_way + 1 } else { under_way - 1 });
        let running = self.files_are_renamed();
        if let Some(browsing) = self.imp().browsing.borrow().as_ref() {
            browsing.pause.set(Reason::Rename, running);
        }
        self.upload_again();
        if running {
            self.show_known_gates();
            return;
        }
        // Also when the window is to close now: it may stay, for an import.
        self.settle_if_asked();
        self.show_gates();
        if !self.imp().close_after_rename.get() {
            self.recognize_again();
            self.import_next();
            self.update_content();
        }
    }
}
