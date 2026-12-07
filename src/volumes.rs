// SPDX-License-Identifier: GPL-3.0-or-later

//! Finds camera cards: mounted volumes with a `DCIM` folder at their root
//! (PLAN.md 4.1), those mounted at start and those mounted later. Only
//! volumes with a local path count: a camera or phone over USB (PTP, MTP)
//! is not read.

use std::path::PathBuf;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::sources::Source;

pub(crate) enum Event {
    /// A card that was mounted already, or has just been.
    Added(Source),
    /// A volume was unmounted; it may not have been a card.
    Removed(gio::Mount),
    /// The name of a volume changed; it may not be a card.
    Changed(gio::Mount),
    /// The cards mounted at start have all been reported.
    Ready,
}

/// Watches the volumes while it exists.
pub(crate) struct Watcher {
    monitor: gio::VolumeMonitor,
    handlers: Vec<glib::SignalHandlerId>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        for handler in self.handlers.drain(..) {
            self.monitor.disconnect(handler);
        }
    }
}

impl Watcher {
    /// Reports the cards mounted now, then [`Event::Ready`], then every
    /// change, to `on_event` on the main thread.
    pub(crate) fn start(on_event: impl Fn(Event) + 'static) -> Self {
        let on_event: Rc<dyn Fn(Event)> = Rc::new(on_event);
        let monitor = gio::VolumeMonitor::get();

        let handlers = vec![
            monitor.connect_mount_added(glib::clone!(
                #[strong]
                on_event,
                move |monitor, mount| {
                    let (monitor, mount, on_event) =
                        (monitor.clone(), mount.clone(), on_event.clone());
                    glib::spawn_future_local(async move {
                        let Some(path) = card_path(&mount).await else {
                            return;
                        };
                        // Unmounted again while its folders were looked at.
                        if monitor.mounts().contains(&mount) {
                            on_event(Event::Added(Source::card(mount, path)));
                        }
                    });
                }
            )),
            monitor.connect_mount_removed(glib::clone!(
                #[strong]
                on_event,
                move |_, mount| on_event(Event::Removed(mount.clone()))
            )),
            monitor.connect_mount_changed(glib::clone!(
                #[strong]
                on_event,
                move |_, mount| on_event(Event::Changed(mount.clone()))
            )),
        ];

        let mounts = monitor.mounts();
        glib::spawn_future_local(async move {
            for mount in mounts {
                if let Some(path) = card_path(&mount).await {
                    on_event(Event::Added(Source::card(mount, path)));
                }
            }
            on_event(Event::Ready);
        });

        Self { monitor, handlers }
    }
}

/// The local path of `mount` when it has a `DCIM` folder at its root. The
/// folder is looked up on a GIO worker thread: a slow card must not stop
/// the window.
async fn card_path(mount: &gio::Mount) -> Option<PathBuf> {
    if mount.is_shadowed() {
        return None;
    }
    let root = mount.root();
    if !root.is_native() {
        return None;
    }
    let path = root.path()?;
    let info = root
        .child("DCIM")
        .query_info_future(
            gio::FILE_ATTRIBUTE_STANDARD_TYPE,
            gio::FileQueryInfoFlags::NONE,
            glib::Priority::DEFAULT,
        )
        .await
        .ok()?;
    (info.file_type() == gio::FileType::Directory).then_some(path)
}
