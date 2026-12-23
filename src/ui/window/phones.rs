// SPDX-License-Identifier: GPL-3.0-or-later

//! iPhones on a USB cable (PLAN.md 4.1, D93, D94): when GIO shows one, by its
//! camera or the documents of its apps, its files are mounted, and come
//! back as a card with their `DCIM`. A phone whose files cannot be mounted,
//! locked or not trusting the computer, has an item in the sidebar that
//! says what to do, and is tried again with the next entry of it in GIO.
//! The app started for the camera of an iPhone shows its files (D100).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use super::HarvestWindow;
use crate::phone;
use crate::volumes::Phone;

/// The iPhones GIO shows, by UDID.
#[derive(Default)]
pub(crate) struct Phones {
    seen: RefCell<HashMap<String, Seen>>,
    /// The iPhone the system started the app for, until its files are found.
    opened: RefCell<Option<String>>,
}

/// The icon of an iPhone in the sidebar, also of one that cannot be read.
pub(super) const PHONE_ICON: &str = "phone-symbolic";

/// What is known of an iPhone GIO shows.
#[derive(Default)]
struct Seen {
    /// The gvfs addresses it was shown with.
    addresses: HashSet<String>,
    mounting: bool,
    /// The item that says its files could not be mounted.
    failed: Option<adw::SidebarItem>,
}

impl HarvestWindow {
    /// GIO shows `phones` now: the files of each new one are mounted, and
    /// those of one that failed again with a new entry of it.
    pub(super) fn phones_seen(&self, phones: &[Phone]) {
        let state = &self.imp().phones;
        let mut to_mount = Vec::new();
        let mut gone = Vec::new();
        {
            let mut seen = state.seen.borrow_mut();
            for phone in phones {
                let entry = seen.entry(phone.udid.clone()).or_default();
                let first = entry.addresses.is_empty();
                let new = phone.addresses.iter().any(|a| !entry.addresses.contains(a));
                entry.addresses.extend(phone.addresses.iter().cloned());
                if !entry.mounting
                    && !self.lists_phone(&phone.udid)
                    && (first || (new && entry.failed.is_some()))
                {
                    entry.mounting = true;
                    to_mount.push(phone.clone());
                }
            }
            seen.retain(|udid, entry| {
                let there = phones.iter().any(|p| &p.udid == udid);
                if !there {
                    gone.extend(entry.failed.take());
                }
                there
            });
        }
        for item in gone {
            self.imp().cards_section.remove(&item);
        }
        for phone in to_mount {
            self.mount_phone(phone);
        }
    }

    /// The files of an iPhone are listed: whatever said they could not be
    /// mounted goes, and the window shows them when the system started it
    /// for that phone.
    pub(super) fn phone_listed(&self, udid: &str, path: &Path) {
        let state = &self.imp().phones;
        let failed = (state.seen.borrow_mut().get_mut(udid)).and_then(|entry| entry.failed.take());
        if let Some(item) = failed {
            self.imp().cards_section.remove(&item);
        }
        let opened =
            (state.opened.borrow().as_deref()).is_some_and(|o| o.eq_ignore_ascii_case(udid));
        if opened {
            state.opened.replace(None);
            self.open_card(path);
        }
    }

    /// The system started the app for the camera of the iPhone `udid`: its
    /// files are shown, now or once they are mounted (D100).
    pub(crate) fn open_phone(&self, udid: &str) {
        let listed = (self.imp().sources.borrow().iter())
            .find(|e| (e.source.phone.as_deref()).is_some_and(|p| p.eq_ignore_ascii_case(udid)))
            .map(|e| e.source.path.clone());
        match listed {
            Some(path) => self.open_card(&path),
            None => drop(self.imp().phones.opened.replace(Some(udid.to_owned()))),
        }
    }

    fn lists_phone(&self, udid: &str) -> bool {
        (self.imp().sources.borrow().iter())
            .any(|e| (e.source.phone.as_deref()).is_some_and(|p| p.eq_ignore_ascii_case(udid)))
    }

    /// Mounts the files of `phone`, without asking anything: the phone asks
    /// itself whether to trust the computer (D94).
    fn mount_phone(&self, phone: Phone) {
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                let result = mount_files(&phone.udid).await;
                window.phone_mounted(&phone, result);
            }
        ));
    }

    fn phone_mounted(&self, phone: &Phone, result: Result<(), glib::Error>) {
        let seen = &self.imp().phones.seen;
        {
            let mut seen = seen.borrow_mut();
            // Unplugged meanwhile.
            let Some(entry) = seen.get_mut(&phone.udid) else {
                return;
            };
            entry.mounting = false;
            if result.is_ok() || entry.failed.is_some() {
                return;
            }
        }
        if let Err(error) = result {
            glib::g_message!("harvest", "cannot mount the files of an iPhone: {error}");
        }
        if self.lists_phone(&phone.udid) {
            return;
        }
        let item = adw::SidebarItem::builder()
            .title(&phone.name)
            .subtitle(not_mounted_text())
            .icon_name(PHONE_ICON)
            .enabled(false)
            .build();
        // After the cards, before the folders.
        self.imp().cards_section.append(item.clone());
        if let Some(entry) = seen.borrow_mut().get_mut(&phone.udid) {
            entry.failed = Some(item);
        }
    }

    /// Unmounts the documents of the apps of the iPhone `udid`, after its
    /// files were (D99); its camera stays for GNOME.
    pub(super) async fn unmount_documents(&self, udid: &str) {
        let documents = (gio::VolumeMonitor::get().mounts().into_iter())
            .filter(|mount| phone::is_documents_of(&mount.root().uri(), udid));
        for mount in documents {
            let unmounted = mount
                .unmount_with_operation_future(
                    gio::MountUnmountFlags::NONE,
                    gio::MountOperation::NONE,
                )
                .await;
            if let Err(e) = unmounted {
                glib::g_message!("harvest", "the documents of an iPhone stay mounted: {e}");
            }
        }
    }
}

/// Mounts the files of the iPhone `udid`; mounted already is as good. The
/// iPhone of the tour is never mounted (debug builds).
async fn mount_files(udid: &str) -> Result<(), glib::Error> {
    #[cfg(debug_assertions)]
    if udid == crate::application::debug::PHONE {
        return Err(glib::Error::new(
            gio::IOErrorEnum::NotSupported,
            "the iPhone of the tour",
        ));
    }
    let files = gio::File::for_uri(&phone::files_address(udid));
    match files
        .mount_enclosing_volume_future(gio::MountMountFlags::NONE, gio::MountOperation::NONE)
        .await
    {
        Err(e) if e.matches(gio::IOErrorEnum::AlreadyMounted) => Ok(()),
        other => other,
    }
}

/// What to do with an iPhone whose files could not be mounted.
pub(super) fn not_mounted_text() -> String {
    // Translators: under the name of an iPhone in the sidebar, when its
    // photos cannot be read; "Trust" is the button of the question of the
    // phone whether to trust the computer.
    gettext("Unlock it, tap “Trust” and plug it in again")
}
