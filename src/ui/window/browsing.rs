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
pub struct Browsing {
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
    pub fn look_through_photos_on_disk(&self) {
        let imp = self.imp();
        if imp.browsing.borrow().is_some() {
            return;
        }
        let pause = Arc::new(Pause::default());
        let power = gio::PowerProfileMonitor::get_default();
        pause.set(Reason::PowerSaver, power.is_power_saver_enabled());
        pause.set(Reason::Import, self.import_is_running());
        let power_changed = power.connect_power_saver_enabled_notify({
            let pause = pause.clone();
            move |power| pause.set(Reason::PowerSaver, power.is_power_saver_enabled())
        });
        let pictures = glib::user_special_dir(glib::UserDirectory::Pictures);
        self.recognize_after(on_disk::start(
            db::default_path(),
            pictures.into_iter().collect(),
            pause.clone(),
        ));
        imp.browsing.replace(Some(Browsing {
            pause,
            power,
            power_changed: Some(power_changed),
        }));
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
        glib::spawn_future_local(async move {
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
        let pause = Arc::new(Pause::default());
        pause.set(Reason::Import, self.import_is_running());
        self.recognize_after(on_disk::start(db::default_path(), folders, pause))
    }

    /// Looking through the photos on disk waits while an import runs.
    pub(super) fn pause_browsing_for_import(&self, running: bool) {
        if let Some(browsing) = self.imp().browsing.borrow().as_ref() {
            browsing.pause.set(Reason::Import, running);
        }
    }
}
