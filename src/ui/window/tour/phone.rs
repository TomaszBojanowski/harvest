// SPDX-License-Identifier: GPL-3.0-or-later

//! An iPhone in the tour (`HARVEST_DEBUG_TOUR=phone`): the test card stands
//! for the files of an iPhone (`HARVEST_DEBUG_PHONE`). It is listed with the
//! icon of a phone and an eject button for an iPhone, its import has no gate
//! but says that nothing is deleted from it, on the summary and in the Log
//! (D96), and the app started for its camera shows it (D100). With the import
//! by itself on, plugging it in only shows it (D104). A phone whose
//! files cannot be mounted has an item that cannot be clicked and says what
//! to do, tried again with a new entry of it in GIO and gone with it (D94).
//! At the end the phone is as it was: nothing is ever written to it (D101).

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::*;
use crate::application::debug::PHONE;
use crate::on_disk::OnDisk;
use crate::ui::window::shot_list::ShotList;
use crate::volumes::{Event, Phone};

/// What the app says of an iPhone, in English and in Polish.
const NO_DELETION: [&str; 2] = [
    "Nothing is deleted from an iPhone.",
    "Nic nie jest usuwane z\u{a0}iPhone’a.",
];
const EJECT: [&str; 2] = ["Eject iPhone", "Wysuń iPhone’a"];
const EJECT_ON_SUMMARY: [&str; 2] = ["_Eject iPhone", "_Wysuń iPhone’a"];
/// What its name is followed or preceded by when it cannot be ejected.
const STAYS: [&str; 2] = [" Cannot Be Ejected", "Nie można wysunąć: "];
const CARDS_AND_PHONES: [&str; 2] = ["Cards and Phones", "Karty i\u{a0}telefony"];
const NOT_MOUNTED: [&str; 2] = [
    "Unlock it, tap “Trust” and plug it in again",
    "Odblokuj, stuknij „Zaufaj”, podłącz znów",
];

/// An iPhone GIO shows, which is not the one of the test card.
fn other_phone(addresses: &[&str]) -> Phone {
    Phone {
        udid: "00008030-0011223344556677".to_owned(),
        name: "iPhone".to_owned(),
        addresses: addresses.iter().map(|a| (*a).to_owned()).collect(),
    }
}

/// The files and folders under `root`, hidden ones too, and those of them
/// changed after `since`, in nanoseconds: written to, renamed, or with a file
/// made or deleted in them, as nobody can set the time of a change back.
fn changed_since(root: &Path, since: i64) -> std::io::Result<(usize, Vec<PathBuf>)> {
    let (mut all, mut changed) = (0, Vec::new());
    let mut left = vec![root.to_owned()];
    while let Some(path) = left.pop() {
        let info = std::fs::symlink_metadata(&path)?;
        if info.is_dir() {
            for entry in std::fs::read_dir(&path)? {
                left.push(entry?.path());
            }
        }
        all += 1;
        if info.ctime() * 1_000_000_000 + info.ctime_nsec() > since {
            changed.push(path);
        }
    }
    Ok((all, changed))
}

impl Tour {
    pub(super) async fn phone(&self) {
        self.window_shown().await;
        self.sees_only_the_test_card("at the start").await;
        self.phone_listed().await;
        self.section_is_named("with an iPhone", &CARDS_AND_PHONES)
            .await;
        let root = (self.imp().sources.borrow().iter())
            .find(|e| e.source.is_phone())
            .map(|e| e.source.path.clone())
            .unwrap_or_default();
        self.not_imported_by_itself().await;
        self.phone_read_again().await;
        let settings = self.window.settings();
        let asked = settings.set_boolean("eject-after-import", true);
        self.check(asked.is_ok(), "an iPhone is to be ejected after its import");
        self.start_import("date").await;
        let row = &self.window.import_panel().imp().eject_row;
        self.check(
            EJECT.contains(&row.title().as_str())
                && !row.subtitle().unwrap_or_default().contains("card"),
            "the import panel ejects an iPhone, not a card",
        );
        self.empty_file_of_a_phone();
        self.phone_summary().await;
        self.ejected_after_the_import().await;
        settings.reset("eject-after-import");
        self.leave_summary().await;
        self.open_latest().await;
        let log = &self.imp().journal_summary;
        self.expect(
            "the details of the import from an iPhone say nothing is deleted from it",
            || (log.phone_text(), log.gate_card().is_visible()),
            |(text, gate)| NO_DELETION.contains(&text.as_deref().unwrap_or("")) && !gate,
        )
        .await;
        self.window.show_view("import");
        self.known_without_a_date().await;
        self.opened_for_its_camera().await;
        self.opened_for_a_camera().await;
        self.phone_not_mounted().await;
        self.phone_as_it_was(&root);
        self.pictures_of_a_phone().await;
        self.close().await;
    }

    /// The import panel says nothing of a card when a file of the phone is
    /// empty.
    fn empty_file_of_a_phone(&self) {
        let panel = self.window.import_panel();
        let facts = panel.imp().facts.borrow().clone();
        if let Some(mut facts) = facts {
            facts.empty_files = vec!["IMG_1.JPG".to_owned()];
            panel.show_facts(facts);
        }
        let warning = panel.imp().warning_banner.title();
        self.check(
            warning.contains("IMG_1.JPG") && !warning.contains("card") && !warning.contains("kart"),
            &format!("an empty file of an iPhone is no sign of a damaged card: {warning}"),
        );
    }

    /// Listed, read, imported from and ejected, the phone was never written
    /// to since before the app started (`tests/tour.sh`, D101).
    fn phone_as_it_was(&self, root: &Path) {
        let since = var("HARVEST_TOUR_SINCE").and_then(|since| since.parse().ok());
        let seen = since.map(|since| changed_since(root, since));
        self.check(
            matches!(&seen, Some(Ok((all, changed))) if *all > 5 && changed.is_empty()),
            &format!("nothing was written to the iPhone, files and folders: {seen:?}"),
        );
    }

    /// The section of the sidebar with the cards has one of `titles`.
    async fn section_is_named(&self, when: &str, titles: &[&str]) {
        let section = &self.imp().cards_section;
        self.expect(
            &format!("the section of the cards {when} is named {titles:?}"),
            || section.title().map(|t| t.to_string()),
            |title| titles.contains(&title.as_deref().unwrap_or("")),
        )
        .await;
    }

    /// Plugged in again after its import, the phone has nothing new: its
    /// photo without a date is known too, by its contents (D105).
    async fn known_without_a_date(&self) {
        let phone = (self.imp().sources.borrow().iter())
            .find(|e| e.source.is_phone())
            .map(|e| e.source.clone());
        let Some(phone) = phone else {
            self.check(false, "an iPhone is there to be plugged in again");
            return;
        };
        self.insert_again(&phone).await;
        let seen = || {
            let list = self.window.shown_list()?;
            let without = list.shots().iter().filter(|s| s.main.key.is_none());
            let known = without
                .clone()
                .filter(|s| matches!(&s.main.on_disk, OnDisk::There(copy) if copy.is_file()));
            let new = list.shots().iter().filter(|s| !s.imported()).count();
            Some((without.count(), known.count(), new))
        };
        self.expect(
            "a photo without a date is known once the iPhone is plugged in again",
            seen,
            |seen| *seen == Some((1, 1, 0)),
        )
        .await;
    }

    /// A HEIC and a screenshot, a PNG, which have no preview in them, have
    /// their thumbnails, show large and take every key there
    /// (`tests/fixtures/telefon`). In the sandbox too: the decoder of HEIC
    /// comes with the runtime.
    pub(super) async fn pictures_of_a_phone(&self) {
        let Some(fixtures) = var("FIXTURES") else {
            self.check(false, "the tour has FIXTURES");
            return;
        };
        let folder = Path::new(&fixtures).join("telefon");
        let shown = self.window.shown_source().map(|source| source.path);
        self.window.add_folder(folder.clone());
        let tiles = || {
            let there = self.title() == "telefon" && self.page() == "files";
            there.then(|| {
                (self.ordered_tiles().iter())
                    .map(Tile::has_texture)
                    .collect::<Vec<_>>()
            })
        };
        self.expect("a HEIC and a PNG have their thumbnails", tiles, |tiles| {
            tiles.as_deref() == Some(&[true, true])
        })
        .await;
        let names = |list: &ShotList| -> Vec<String> {
            (list.shots().iter())
                .filter_map(|s| Some(s.main.path.file_name()?.to_string_lossy().into_owned()))
                .collect()
        };
        for (n, name) in (self.window.shown_list().iter())
            .flat_map(|list| names(list))
            .enumerate()
        {
            self.keys_of_large(n, &name).await;
        }
        let gone = self.remove_from_list("telefon").await;
        self.check(gone, "the photos of a phone are off the list again");
        if let Some(shown) = shown {
            self.window.show_source_at(&shown);
        }
    }

    /// The test card is listed as an iPhone.
    async fn phone_listed(&self) {
        let imp = self.imp();
        let listed = || {
            let sources = imp.sources.borrow();
            let entry = sources.iter().find(|e| e.source.is_phone())?;
            let eject = entry.item.suffix().and_then(|s| s.tooltip_text());
            Some((
                entry.source.phone.clone(),
                entry.item.icon_name(),
                eject.map(|t| t.to_string()),
            ))
        };
        self.expect(
            "the test card is listed as an iPhone, with the icon of a phone",
            listed,
            |seen| {
                seen.as_ref().is_some_and(|(udid, icon, eject)| {
                    udid.as_deref() == Some(PHONE)
                        && icon.as_deref() == Some("phone-symbolic")
                        && EJECT.contains(&eject.as_deref().unwrap_or(""))
                })
            },
        )
        .await;
    }

    /// "Refresh" reads an iPhone again: it takes photos while it is plugged
    /// in.
    async fn phone_read_again(&self) {
        self.activate("win.refresh");
        let read = self.page() == "scanning";
        let title = self.imp().scanning_page.title();
        let done = until(WAIT, || self.page() == "files").await;
        self.check(
            read && done && title.contains("iPhone"),
            &format!("\"Refresh\" reads the iPhone again: {title}"),
        );
    }

    /// With the import by itself on, an iPhone in before the start has no
    /// banner that offers its new shots, and one plugged in, or for whose
    /// camera the system starts the app, is shown and read with its new shots
    /// selected, and nothing is imported (D104).
    async fn not_imported_by_itself(&self) {
        let settings = self.window.settings();
        let phone = (self.imp().sources.borrow().iter())
            .find(|e| e.source.is_phone())
            .map(|e| e.source.clone());
        let Some(phone) = phone else {
            self.check(false, "an iPhone is there to be plugged in");
            return;
        };
        let imports = self.imports();
        let on = settings.set_boolean("auto-import", true);
        self.check(on.is_ok(), "new shots are to be imported by themselves");
        self.stays_without_an_import("in before the start", imports)
            .await;
        self.insert_again(&phone).await;
        self.stays_without_an_import("plugged in", imports).await;
        self.window.open_phone(PHONE);
        self.stays_without_an_import("the app is started for", imports)
            .await;
        settings.reset("auto-import");
    }

    /// The iPhone, `how` it came, is shown with new shots to import, and no
    /// import of them starts or is offered.
    async fn stays_without_an_import(&self, how: &str, imports: usize) {
        let read = until(WAIT, || self.page() == "files").await;
        self.background_over("an import by itself would have started")
            .await;
        pause(500).await;
        let phone = self.window.shown_source().filter(|s| s.is_phone());
        let new = phone.map_or(0, |s| self.window.new_shots_of(&s.path));
        let seen = (self.page(), self.imports(), self.banner());
        self.check(
            read && new > 0 && seen == ("files".to_owned(), imports, None),
            &format!("an iPhone {how} is shown, and its {new} new shots wait: {seen:?}"),
        );
    }

    /// The summary of its import says nothing is deleted from it, where the
    /// gate would be, and ejects an iPhone.
    async fn phone_summary(&self) {
        let summary = &self.imp().summary_page;
        let shown = until(WAIT, || self.page() == "summary").await;
        self.check(shown, "the import from an iPhone ends with its summary");
        self.background_over("the gate is looked at").await;
        self.expect(
            "the summary of an import from an iPhone has no gate and says nothing is deleted",
            || {
                (
                    summary.phone_text(),
                    summary.gate_card().is_visible(),
                    summary.eject_text(),
                )
            },
            |(text, gate, eject)| {
                NO_DELETION.contains(&text.as_deref().unwrap_or(""))
                    && !gate
                    && EJECT_ON_SUMMARY.contains(&eject.as_str())
            },
        )
        .await;
    }

    /// Without a gate to wait for, an iPhone is ejected by itself with its
    /// summary shown, and nothing waits any more; no one may unmount in the
    /// tour, so a toast says that it stays.
    async fn ejected_after_the_import(&self) {
        let card = self.card.clone().unwrap_or_default();
        self.expect(
            "an iPhone is ejected by itself after its import, before \"Done\"",
            || (self.window.ejects_after(), self.toast_texts(), self.page()),
            |(waits, toasts, page)| {
                waits.is_none()
                    && toasts
                        .iter()
                        .any(|t| t.contains(&card) && STAYS.iter().any(|stays| t.contains(stays)))
                    && page == "summary"
            },
        )
        .await;
        self.imp().toast_overlay.dismiss_all();
    }

    /// Started for the camera of the iPhone, the app shows its files (D100).
    async fn opened_for_its_camera(&self) {
        self.window.show_view("log");
        self.window.open_phone(&PHONE.to_lowercase());
        self.expect(
            "the app started for the camera of an iPhone shows its files",
            || {
                let phone = self.window.shown_source().map(|s| s.is_phone());
                (phone, self.window.shows_view("import"))
            },
            |(phone, import)| *phone == Some(true) && *import,
        )
        .await;
    }

    /// Started for a camera that is no USB drive, or with a folder of it, the
    /// app says what to do and reads nothing, until a source is shown.
    async fn opened_for_a_camera(&self) {
        let Some(app) = self.window.application() else {
            self.check(false, "the window has its app");
            return;
        };
        let camera = "gphoto2:host=Canon_Inc._Canon_EOS_R6_0123";
        let folder = glib::user_cache_dir().join(camera).join("DCIM");
        self.check(
            std::fs::create_dir_all(&folder).is_ok(),
            "a folder stands for that of a camera",
        );
        let paths = || -> Vec<PathBuf> {
            (self.imp().sources.borrow().iter())
                .map(|e| e.source.path.clone())
                .collect()
        };
        let (before, shown) = (paths(), self.window.shown_source_path());
        for file in [
            gio::File::for_uri("gphoto2://Canon_Inc._Canon_EOS_R6_0123/"),
            gio::File::for_path(&folder),
        ] {
            self.window.show_view("log");
            app.open(&[file], "");
            self.expect(
                "the app started for a camera says to switch it to USB storage, and reads nothing",
                || (self.page(), self.window.shows_view("import"), paths()),
                |(page, import, paths)| page == "camera" && *import && *paths == before,
            )
            .await;
            if let Some(path) = &shown {
                self.window.show_source_at(path);
            }
            self.expect(
                "a source shown takes the place of what to do with the camera",
                || (self.page(), self.window.shown_source_path()),
                |(page, path)| page == "files" && *path == shown,
            )
            .await;
        }
    }

    /// What to do with the iPhone fits in the sidebar, which a narrow window
    /// shows first: cut, it would lose its end.
    async fn what_to_do_is_whole(&self) {
        let imp = self.imp();
        let over = imp.split_view.is_collapsed();
        if over {
            imp.split_view.set_show_sidebar(true);
        }
        self.expect(
            "what to do with the iPhone is whole in the sidebar",
            || {
                find_all::<gtk::Label>(imp.sidebar.upcast_ref())
                    .into_iter()
                    .filter(|label| label.is_mapped() && NOT_MOUNTED.contains(&&*label.label()))
                    .map(|label| label.layout().is_ellipsized())
                    .collect::<Vec<_>>()
            },
            |cut| *cut == [false],
        )
        .await;
        if over {
            imp.split_view.set_show_sidebar(false);
        }
    }

    /// A phone whose files cannot be mounted (D94).
    async fn phone_not_mounted(&self) {
        let section = &self.imp().cards_section;
        let failed = || -> Vec<(String, Option<String>, bool)> {
            (0..section.items().n_items())
                .filter_map(|i| section.item(i))
                .filter(|item| item.icon_name().as_deref() == Some("phone-symbolic"))
                .filter(|item| !item.is_enabled())
                .map(|item| {
                    (
                        item.title().map(|t| t.to_string()).unwrap_or_default(),
                        item.subtitle().map(|t| t.to_string()),
                        item.is_enabled(),
                    )
                })
                .collect()
        };
        let camera = "gphoto2://Apple_Inc._iPhone_000080300011223344556677/";
        self.window
            .volume_event(Event::Phones(vec![other_phone(&[camera])]));
        self.expect(
            "an iPhone whose files cannot be mounted has an item that says what to do",
            failed,
            |items| {
                items.len() == 1
                    && items[0].0 == "iPhone"
                    && NOT_MOUNTED.contains(&items[0].1.as_deref().unwrap_or(""))
            },
        )
        .await;
        self.what_to_do_is_whole().await;
        // Another entry of it: tried again, still one item.
        let documents = "afc://00008030-0011223344556677:3/";
        self.window
            .volume_event(Event::Phones(vec![other_phone(&[camera, documents])]));
        self.background_over("the files of the iPhone are tried again")
            .await;
        self.check(
            failed().len() == 1,
            "an iPhone tried again still has one item",
        );
        self.window.volume_event(Event::Phones(Vec::new()));
        self.expect("the item goes with the iPhone", failed, Vec::is_empty)
            .await;
    }
}
