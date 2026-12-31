// SPDX-License-Identifier: GPL-3.0-or-later

//! Finds camera cards: mounted volumes with a `DCIM` folder at their root
//! (PLAN.md 4.1), those mounted at start and those mounted later. A card has
//! a local path; of the mounts of gvfs only the files of an iPhone count,
//! read through gvfs-fuse (D93). It tells as well of the iPhones GIO shows,
//! by their camera or the documents of their apps, so that the window mounts
//! their files (D94). A camera or a phone over USB (PTP, MTP) is not read.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::phone;
use crate::sources::Source;

pub(crate) enum Event {
    /// A card that was mounted already, or has just been.
    Added(Source),
    /// A volume was mounted; it may not be a card.
    Mounted,
    /// A volume was unmounted; it may not have been a card.
    Removed(gio::Mount),
    /// The name of a volume changed; it may not be a card.
    Changed(gio::Mount),
    /// The iPhones GIO shows, after each change of its volumes and mounts.
    Phones(Vec<Phone>),
    /// The cards mounted at start have all been reported.
    Ready,
}

/// An iPhone that GIO shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Phone {
    pub(crate) udid: String,
    /// The name of the first volume or mount of it.
    pub(crate) name: String,
    /// The gvfs addresses it is shown with.
    pub(crate) addresses: Vec<String>,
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
    /// Reports the cards mounted now, the iPhones, then [`Event::Ready`],
    /// then every change, to `on_event` on the main thread.
    pub(crate) fn start(on_event: impl Fn(Event) + 'static) -> Self {
        let on_event: Rc<dyn Fn(Event)> = Rc::new(on_event);
        let monitor = gio::VolumeMonitor::get();
        let seen = Rc::new(RefCell::new(None::<Vec<Phone>>));
        let phones_changed = {
            let on_event = on_event.clone();
            let seen = seen.clone();
            move |monitor: &gio::VolumeMonitor| {
                let phones = phones(monitor);
                if seen.borrow().as_ref() != Some(&phones) {
                    seen.replace(Some(phones.clone()));
                    on_event(Event::Phones(phones));
                }
            }
        };
        let phones_changed = Rc::new(phones_changed);

        let mut handlers = vec![
            monitor.connect_mount_added(glib::clone!(
                #[strong]
                on_event,
                #[strong]
                phones_changed,
                move |monitor, mount| {
                    phones_changed(monitor);
                    on_event(Event::Mounted);
                    report(monitor, mount, &on_event);
                }
            )),
            monitor.connect_mount_removed(glib::clone!(
                #[strong]
                on_event,
                #[strong]
                phones_changed,
                move |monitor, mount| {
                    on_event(Event::Removed(mount.clone()));
                    phones_changed(monitor);
                }
            )),
            monitor.connect_mount_changed(glib::clone!(
                #[strong]
                on_event,
                #[strong]
                phones_changed,
                move |monitor, mount| {
                    on_event(Event::Changed(mount.clone()));
                    phones_changed(monitor);
                }
            )),
        ];
        let changed = phones_changed.clone();
        handlers.push(monitor.connect_volume_added(move |monitor, _| changed(monitor)));
        let changed = phones_changed.clone();
        handlers.push(monitor.connect_volume_removed(move |monitor, _| changed(monitor)));
        let changed = phones_changed.clone();
        handlers.push(monitor.connect_volume_changed(move |monitor, _| changed(monitor)));

        let mounts = monitor.mounts();
        let at_start = monitor.clone();
        glib::spawn_future_local(async move {
            for mount in mounts {
                if let Some(source) = card_of(&mount, 0).await {
                    on_event(Event::Added(source));
                } else if phone::udid_of_files(&mount.root().uri()).is_some() {
                    // Mounted a moment ago: the start does not wait for it.
                    report(&at_start, &mount, &on_event);
                }
            }
            phones_changed(&at_start);
            on_event(Event::Ready);
        });

        Self { monitor, handlers }
    }
}

/// How often the folder of a phone just mounted is looked for, and how many
/// times: for 15 s. gvfs-fuse has the files of a phone unplugged shortly
/// before only once it forgets that they were gone, a second or two later.
const LOOK_AGAIN: Duration = Duration::from_millis(250);
const LOOKS: usize = 60;

/// Tells `on_event` of the card of `mount`, once its folder is there, unless
/// it was unmounted meanwhile.
fn report(monitor: &gio::VolumeMonitor, mount: &gio::Mount, on_event: &Rc<dyn Fn(Event)>) {
    let (monitor, mount, on_event) = (monitor.clone(), mount.clone(), on_event.clone());
    glib::spawn_future_local(async move {
        let phone = phone::udid_of_files(&mount.root().uri()).is_some();
        let Some(source) = card_of(&mount, if phone { LOOKS } else { 0 }).await else {
            return;
        };
        if monitor.mounts().contains(&mount) {
            on_event(Event::Added(source));
        }
    });
}

/// The iPhones of the volumes and mounts of `monitor`, each once, by its
/// camera, its files or the documents of its apps. The UDID of an afc
/// address is the one gvfs mounts by, which that of a camera only guesses.
fn phones(monitor: &gio::VolumeMonitor) -> Vec<Phone> {
    let volumes = (monitor.volumes().into_iter())
        .filter_map(|volume| Some((volume.activation_root()?, volume.name())));
    let mounts = (monitor.mounts().into_iter()).map(|mount| (mount.root(), mount.name()));
    let mut found: Vec<Phone> = Vec::new();
    for (root, name) in volumes.chain(mounts) {
        let address = root.uri().to_string();
        let Some(udid) = phone::udid_of_address(&address) else {
            continue;
        };
        let afc = address.starts_with("afc://");
        match found
            .iter_mut()
            .find(|p| p.udid.eq_ignore_ascii_case(&udid))
        {
            Some(phone) => {
                if afc {
                    phone.udid = udid;
                }
                if !phone.addresses.contains(&address) {
                    phone.addresses.push(address);
                }
            }
            None => found.push(Phone {
                udid,
                name: name.to_string(),
                addresses: vec![address],
            }),
        }
    }
    found
}

/// The card of `mount`, when it has a `DCIM` folder at its root: a volume
/// with a local path, or the files of an iPhone where gvfs-fuse keeps them.
/// The folder is looked up on another thread: a slow card must not stop the
/// window. It is asked of the file system and never of GIO, which would turn
/// the path of a phone back into its address and ask the daemon of gvfs, as
/// the sandbox may not (D101). It is looked for `again` times more.
async fn card_of(mount: &gio::Mount, again: usize) -> Option<Source> {
    if mount.is_shadowed() {
        return None;
    }
    let root = mount.root();
    let udid = phone::udid_of_files(&root.uri());
    if !root.is_native() && udid.is_none() {
        return None;
    }
    let path = root.path()?;
    if !is_there(&path.join("DCIM"), again).await {
        return None;
    }
    #[cfg(debug_assertions)]
    let udid = udid.or_else(|| crate::application::debug::phone_card(&mount.name()));
    Some(match udid {
        Some(udid) => Source::phone(mount.clone(), path, udid),
        None => Source::card(mount.clone(), path),
    })
}

/// The folder at `path` is there and can be listed, now or at one of
/// `again` more looks.
async fn is_there(path: &Path, again: usize) -> bool {
    let listed = |path: PathBuf| {
        // Just mounted, gvfs-fuse may have the folder and fail to list it.
        let first = std::fs::read_dir(path).map(|mut entries| entries.next());
        matches!(first, Ok(None | Some(Ok(_))))
    };
    for look in 0..=again {
        if look > 0 {
            glib::timeout_future(LOOK_AGAIN).await;
        }
        let path = path.to_owned();
        if matches!(gio::spawn_blocking(move || listed(path)).await, Ok(true)) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn the_folder_of_a_phone_that_shows_up_late_is_found() {
        let dir = TestDir::new();
        let dcim = dir.path().join("DCIM");
        let context = glib::MainContext::new();
        let found = |again| {
            context
                .with_thread_default(|| context.block_on(is_there(&dcim, again)))
                .unwrap()
        };
        assert!(!found(0), "it is not there yet");
        let later = {
            let dcim = dcim.clone();
            std::thread::spawn(move || {
                std::thread::sleep(LOOK_AGAIN * 2);
                std::fs::create_dir(dcim).unwrap();
            })
        };
        assert!(found(LOOKS), "it is looked for again");
        later.join().unwrap();
        assert!(found(0));
        // A file of that name is no folder.
        std::fs::remove_dir(&dcim).unwrap();
        std::fs::write(&dcim, b"").unwrap();
        assert!(!found(0));
    }
}
