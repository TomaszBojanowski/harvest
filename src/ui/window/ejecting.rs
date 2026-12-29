// SPDX-License-Identifier: GPL-3.0-or-later

//! Ejecting a card (PLAN.md 4.10, D58): from the summary of its import, from
//! the sidebar and with Ctrl+E. The app stops reading it first. A card that
//! another program uses stays, and the window says which one. After an
//! import, or once its files were deleted, it goes by itself when that was
//! asked for, but not while its files can be deleted and none was: then with
//! “Done”.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use super::HarvestWindow;
use super::content::{Scan, key_of};
use super::notifying::Of;
use crate::deletion::gate::Gate;
use crate::import::Outcome;
use crate::portal;
use crate::sources::Source;
use crate::ui::system_said;

mod processes;
use processes::processes_of;

/// How often a card that the app itself still uses is tried again, and how
/// long after each try.
const TRIES: u32 = 10;
const TRY_AGAIN: Duration = Duration::from_millis(300);

/// The cards ejected from a window.
#[derive(Default)]
pub(crate) struct Ejecting {
    /// The one that is being ejected.
    card: RefCell<Option<PathBuf>>,
    /// The import whose card goes by itself once its gate is known.
    after: Cell<Option<i64>>,
}

/// Why a card stays.
enum Refusal {
    /// These programs use it, as far as their names are known.
    InUse(Vec<String>),
    Failed(String),
}

impl HarvestWindow {
    /// The card that “Eject” is for: the source shown.
    fn card_to_eject(&self) -> Option<Source> {
        self.shown_source().filter(Source::is_card)
    }

    /// `card` can be ejected now: nothing is copied or deleted from it.
    fn can_eject(&self, card: &Source) -> bool {
        let Some(mount) = card.mount() else {
            return false;
        };
        let imported = self.import_is_running()
            && self.job_source().is_some_and(|(path, _)| path == card.path);
        (mount.can_eject() || mount.can_unmount())
            && !imported
            && !self.deletes_or_settles()
            && self.imp().ejecting.card.borrow().is_none()
    }

    /// The card at `path` is being ejected.
    pub(super) fn is_ejecting(&self, path: &Path) -> bool {
        self.imp().ejecting.card.borrow().as_deref() == Some(path)
    }

    /// Turns what ejects a card on or off.
    pub(super) fn update_eject(&self) {
        let shown = self.card_to_eject();
        let can = shown.as_ref().is_some_and(|card| self.can_eject(card));
        self.action_set_enabled("win.eject", can);
        // On the summary, for the card of its import.
        let job = self.job_source();
        let phone = shown.as_ref().is_some_and(Source::is_phone);
        let of_summary = shown.is_some_and(|card| job.is_some_and(|(path, _)| path == card.path));
        self.imp().summary_page.show_eject(of_summary, phone);
        let buttons: Vec<(gtk::Widget, bool)> = (self.imp().sources.borrow().iter())
            .filter_map(|e| Some((e.item.suffix()?, self.can_eject(&e.source))))
            .collect();
        for (button, can) in buttons {
            button.set_sensitive(can);
        }
    }

    /// The button of a card in the sidebar.
    pub(super) fn eject_button(&self, card: &Source) -> gtk::Button {
        let tooltip = if card.is_phone() {
            // Translators: the tooltip of the button of an iPhone in the
            // sidebar, which unmounts its files.
            gettext("Eject iPhone")
        } else {
            gettext("Eject Card")
        };
        let button = gtk::Button::builder()
            .icon_name("media-eject-symbolic")
            .tooltip_text(tooltip)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        // A screen reader hears which card, the tooltip being the same.
        button.update_property(&[gtk::accessible::Property::Label(&eject_label(&card.name))]);
        let path = card.path.clone();
        button.connect_clicked(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| {
                let card = (window.imp().sources.borrow().iter())
                    .find(|e| e.source.path == path)
                    .map(|e| e.source.clone());
                if let Some(card) = card {
                    window.eject(card, true);
                }
            }
        ));
        button
    }

    /// “Eject Card”, Ctrl+E.
    pub(super) fn eject_shown(&self) {
        if let Some(card) = self.card_to_eject() {
            self.eject(card, true);
        }
    }

    /// Ejects `card`; what stands in the way is asked about in a dialog when
    /// the person `asked` for it, otherwise it is only told.
    fn eject(&self, card: Source, asked: bool) {
        #[cfg(debug_assertions)]
        if crate::application::debug::card_trial() {
            eprintln!("harvest: trial: the ejection of the card is refused");
            return;
        }
        if !self.can_eject(&card) {
            return;
        }
        let Some(mount) = card.mount().cloned() else {
            return;
        };
        self.imp().ejecting.card.replace(Some(card.path.clone()));
        self.stop_reading(&card.path);
        #[cfg(debug_assertions)]
        let working = self.working("ejecting a card");
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                #[cfg(debug_assertions)]
                let _working = working;
                let mut result = window.eject_mount(&mount, &card.path).await;
                if let (Ok(()), Some(udid)) = (&result, &card.phone) {
                    window.unmount_documents(udid).await;
                } else if let Err(refusal) = &result
                    && card.is_phone()
                    && lets_go(refusal, portal::in_flatpak())
                {
                    window.remove_card(&mount);
                    result = Ok(());
                }
                window.ejected(&card, asked, result);
            }
        ));
    }

    /// Nothing more of the card at `path` is read: no scan, no thumbnails.
    fn stop_reading(&self, path: &Path) {
        {
            let mut sources = self.imp().sources.borrow_mut();
            let card = sources.iter_mut().find(|e| e.source.path == path);
            if let Some(entry) = card
                && matches!(entry.scan, Some(Scan::Running { .. }))
            {
                // Dropping the scan stops it.
                entry.scan = None;
            }
        }
        if let Some(loader) = self.imp().thumbnails.get() {
            loader.hold(Some(path));
        }
        self.update_content();
    }

    async fn eject_mount(&self, mount: &gio::Mount, path: &Path) -> Result<(), Refusal> {
        let reading =
            || (self.imp().thumbnails.get()).is_some_and(|loader| loader.is_reading(path));
        for _ in 0..TRIES {
            if !reading() {
                break;
            }
            glib::timeout_future(TRY_AGAIN).await;
        }
        let mut tries = 0;
        loop {
            let users = Rc::new(RefCell::new(Vec::new()));
            let operation = mount_operation(users.clone());
            let flags = gio::MountUnmountFlags::NONE;
            let mut result = if mount.can_eject() {
                mount
                    .eject_with_operation_future(flags, Some(&operation))
                    .await
            } else {
                Err(glib::Error::new(gio::IOErrorEnum::NotSupported, ""))
            };
            if (result.as_ref()).is_err_and(|e| e.matches(gio::IOErrorEnum::NotSupported)) {
                result = mount
                    .unmount_with_operation_future(flags, Some(&operation))
                    .await;
            }
            let Err(error) = result else {
                return Ok(());
            };
            if !is_in_use(&error) {
                return Err(Refusal::Failed(error.message().trim_end().to_owned()));
            }
            let others = others(&users.take());
            tries += 1;
            // The app itself, with a file it is about to close.
            if others.is_empty() && tries < TRIES {
                glib::timeout_future(TRY_AGAIN).await;
                continue;
            }
            return Err(Refusal::InUse(names_of(&others)));
        }
    }

    fn ejected(&self, card: &Source, asked: bool, result: Result<(), Refusal>) {
        let imp = self.imp();
        imp.ejecting.card.replace(None);
        if let Some(loader) = imp.thumbnails.get() {
            loader.hold(None);
            if let Some(list) = self.shown_list().filter(|_| result.is_err()) {
                loader.prefetch(list.shots().iter().map(|s| key_of(&s.main)).collect());
            }
        }
        match result {
            Ok(()) => {
                let text = ejected_text(&card.name, card.is_phone());
                self.tell(Of::Card, &text, None);
                self.toast(&text);
            }
            Err(refusal) => {
                let (heading, body) = refusal_texts(&refusal, &card.name, card.is_phone());
                glib::g_message!("harvest", "the card stays: {heading} {body}");
                if asked {
                    let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
                    dialog.add_response("close", &gettext("_Close"));
                    dialog.present(Some(self));
                } else {
                    self.toast(&format!("{heading}: {body}"));
                }
            }
        }
        // One that stays is read again.
        self.update_content();
    }

    /// After `import` ended with `outcome` its card goes by itself, when
    /// that was asked for and nothing went wrong: once its gate is known.
    pub(super) fn eject_after_import(&self, import: i64, outcome: &Outcome, asked: bool) {
        let after = (asked && outcome.is_clean()).then_some(import);
        self.imp().ejecting.after.set(after);
    }

    /// The same after the files of `import` were deleted from its card.
    pub(super) fn eject_after_deletion(&self, import: i64) {
        let asked = match self.job_ejects(import) {
            Some(asked) => asked,
            None => self.settings().boolean("eject-after-import"),
        };
        self.imp().ejecting.after.set(asked.then_some(import));
    }

    /// “Done” on the summary of the import of the card at `path`: the card
    /// that stayed until then, as its files could be deleted, goes.
    pub(super) fn eject_with_done(&self, path: &Path, asked: bool, clean: bool) {
        // Also with nothing deleted, when nothing went wrong (D58).
        if !(asked && clean) {
            return;
        }
        let card = (self.imp().sources.borrow().iter())
            .find(|e| e.source.is_card() && e.source.path == path)
            .map(|e| e.source.clone());
        if let Some(card) = card {
            self.eject(card, false);
        }
    }

    /// The summary is left: nothing more is waited for.
    pub(super) fn forget_ejecting(&self) {
        self.imp().ejecting.after.set(None);
    }

    /// The import whose card goes by itself once its gate is known, also
    /// when its summary made way for a card that waited (D77).
    pub(super) fn ejects_after(&self) -> Option<i64> {
        self.imp().ejecting.after.get()
    }

    /// The gate of `import` is known now, or could not be read: its card
    /// goes, unless the gate holds it back; then a card that waited for
    /// that has its turn.
    pub(super) fn eject_once_known(&self, import: i64, gate: Option<&Gate>, card: Option<Source>) {
        self.eject_after(import, gate.is_some_and(goes_by_itself), card);
    }

    /// The same for an iPhone, which has no gate to wait for (D96).
    pub(super) fn eject_without_gate(&self, import: i64, phone: Option<Source>) {
        self.eject_after(import, true, phone);
    }

    fn eject_after(&self, import: i64, goes: bool, card: Option<Source>) {
        if self.imp().ejecting.after.get() != Some(import) {
            return;
        }
        self.imp().ejecting.after.set(None);
        if let Some(card) = card.filter(|_| goes) {
            self.eject(card, false);
        }
        self.import_next();
    }
}

/// A program uses the mount: told by the monitor of the volumes, with the
/// processes or without, or by the tool that unmounts when there is none.
fn is_in_use(error: &glib::Error) -> bool {
    error.matches(gio::IOErrorEnum::Busy)
        || error.matches(gio::IOErrorEnum::FailedHandled)
        || error.message().contains("DeviceBusy")
}

/// A card does not go by itself while its files can be deleted and none was
/// (D58).
fn goes_by_itself(gate: &Gate) -> bool {
    !matches!(gate, Gate::Open { deleted: 0, .. })
}

/// An iPhone that cannot be unmounted goes from the list all the same: its
/// files are in the hands of gvfs, which the sandbox of the Flatpak may not
/// ask to unmount them (D101). Nothing of it is read any more and nothing
/// was written, so it can be unplugged. One that is in use stays.
fn lets_go(refusal: &Refusal, in_flatpak: bool) -> bool {
    in_flatpak && matches!(refusal, Refusal::Failed(_))
}

/// “Card LUMIX can be removed”, “iPhone can be unplugged”.
fn ejected_text(card: &str, phone: bool) -> String {
    let text = if phone {
        // Translators: after an iPhone was ejected; {source} is its name.
        gettext("{source} can be unplugged")
    } else {
        gettext("Card {source} can be removed")
    };
    text.replace("{source}", card)
}

fn refusal_texts(refusal: &Refusal, card: &str, phone: bool) -> (String, String) {
    let heading = if phone {
        // Translators: an iPhone whose files cannot be unmounted; {source}
        // is its name.
        gettext("{source} Cannot Be Ejected")
    } else {
        gettext("Card {source} Cannot Be Ejected")
    };
    let heading = heading.replace("{source}", card);
    match refusal {
        Refusal::InUse(names) => {
            let body = if names.is_empty() {
                gettext("Another program uses it.")
            } else {
                // Translators: {names} are names of programs.
                gettext("Another program uses it: {names}.").replace("{names}", &names.join(", "))
            };
            (heading, body)
        }
        Refusal::Failed(reason) => (heading, system_said(reason)),
    }
}

/// A mount operation that notes the processes that use the mount and gives
/// up: nothing is ejected under them.
fn mount_operation(users: Rc<RefCell<Vec<i32>>>) -> gio::MountOperation {
    let operation = gio::MountOperation::new();
    let answered = Cell::new(false);
    operation.connect_local("show-processes", false, move |args| {
        if let Some(processes) = args.get(2) {
            users.replace(processes_of(processes));
        }
        // It is asked again as the processes change; once is enough. Not from
        // here: the monitor does not wait for an answer yet.
        if answered.replace(true) {
            return None;
        }
        if let Some(operation) = args
            .first()
            .and_then(|v| v.get::<gio::MountOperation>().ok())
        {
            glib::timeout_add_local_once(TRY_AGAIN, move || {
                operation.reply(gio::MountOperationResult::Aborted);
            });
        }
        None
    });
    operation
}

/// The processes that are not this one.
fn others(processes: &[i32]) -> Vec<i32> {
    let own = i32::try_from(std::process::id()).unwrap_or(0);
    (processes.iter().copied())
        .filter(|process| *process != own)
        .collect()
}

/// The names of the processes, each once; a sandbox does not tell them.
fn names_of(processes: &[i32]) -> Vec<String> {
    let mut names = Vec::new();
    for process in processes {
        let name = std::fs::read_to_string(format!("/proc/{process}/comm"));
        let name = name.map(|n| n.trim().to_owned()).unwrap_or_default();
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The name of the button that ejects `card`, for a screen reader.
pub(crate) fn eject_label(card: &str) -> String {
    gettext("Eject {card}").replace("{card}", card)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_stays_while_its_files_can_be_deleted_and_none_was() {
        let open = |deleted| Gate::Open {
            files: 10,
            bytes: 10,
            deleted,
            stay: 0,
        };
        assert!(!goes_by_itself(&open(0)));
        assert!(goes_by_itself(&open(1)));
        assert!(goes_by_itself(&Gate::Closed(Vec::new())));
        let done = Gate::Done {
            deleted: 10,
            stay: 1,
        };
        assert!(goes_by_itself(&done));
    }

    #[test]
    fn the_programs_that_use_a_card_are_named_once_and_this_one_is_not() {
        let own = i32::try_from(std::process::id()).unwrap();
        assert_eq!(others(&[own, 7, own, 9]), [7, 9]);
        assert!(others(&[own]).is_empty());
        let comm = std::fs::read_to_string("/proc/self/comm").unwrap();
        assert_eq!(names_of(&[own, own]), [comm.trim()]);
        // One that ended, or that a sandbox does not show.
        assert!(names_of(&[i32::MAX]).is_empty());
    }

    #[test]
    fn the_sandbox_lets_go_of_an_iphone_it_may_not_unmount() {
        let failed = Refusal::Failed("NameHasNoOwner".to_owned());
        assert!(lets_go(&failed, true));
        // Outside it the phone could have been unmounted, and stays.
        assert!(!lets_go(&failed, false));
        assert!(!lets_go(&Refusal::InUse(Vec::new()), true));
    }

    #[test]
    fn an_iphone_is_not_called_a_card() {
        assert_eq!(ejected_text("LUMIX", false), "Card LUMIX can be removed");
        assert_eq!(ejected_text("iPhone", true), "iPhone can be unplugged");
        let failed = refusal_texts(&Refusal::Failed("busy".to_owned()), "iPhone", true);
        assert_eq!(failed.0, "iPhone Cannot Be Ejected");
    }

    #[test]
    fn a_card_in_use_says_by_what() {
        let in_use = |names: &[&str]| {
            let names = names.iter().map(|n| (*n).to_owned()).collect();
            refusal_texts(&Refusal::InUse(names), "LUMIX", false)
        };
        let heading = "Card LUMIX Cannot Be Ejected".to_owned();
        assert_eq!(
            in_use(&["nautilus", "gthumb"]),
            (
                heading.clone(),
                "Another program uses it: nautilus, gthumb.".to_owned()
            )
        );
        assert_eq!(
            in_use(&[]),
            (heading.clone(), "Another program uses it.".to_owned())
        );
        let failed = refusal_texts(&Refusal::Failed("no medium".to_owned()), "LUMIX", false);
        assert_eq!(failed, (heading, "no medium".to_owned()));
    }

    #[test]
    fn a_mount_in_use_is_told_from_other_errors() {
        let error = |code, text: &str| glib::Error::new(code, text);
        assert!(is_in_use(&error(gio::IOErrorEnum::Busy, "")));
        assert!(is_in_use(&error(gio::IOErrorEnum::FailedHandled, "")));
        let udisks = "GDBus.Error:org.freedesktop.UDisks2.Error.DeviceBusy: target is busy";
        assert!(is_in_use(&error(gio::IOErrorEnum::Failed, udisks)));
        let refused = "GDBus.Error:org.freedesktop.UDisks2.Error.NotAuthorized";
        assert!(!is_in_use(&error(gio::IOErrorEnum::Failed, refused)));
    }
}
