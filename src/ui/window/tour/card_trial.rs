// SPDX-License-Identifier: GPL-3.0-or-later

//! The trial of a release on a real card (`build-aux/proba-karty.sh`,
//! `HARVEST_DEBUG_TOUR=card-trial`): the window goes through the scenarios
//! below by itself, on the card `HARVEST_TOUR_CARD`, which the script mounts
//! read-only, and prints a line `harvest: trial: result` for each: works,
//! does not, or skipped for what the card lacks. The windows to look at go
//! to `HARVEST_TRIAL_OUT` as PNG. Nothing is deleted from the card and it is
//! not ejected: in this mode the window refuses both
//! (`deleting.rs`, `ejecting.rs`), and `HARVEST_TRIAL_TRY_DELETE=1` adds a
//! scenario that asks for both and expects them refused.
//!
//! A new feature of a release gets a scenario of its own here.

use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

use gtk::gdk::{Key, ModifierType};

use super::*;
use crate::dates::LocalTime;
use crate::scan::Kind;
use crate::shots::Shot;
use crate::ui::rename_page::Preset;

/// The camera whose clock the script corrects, and by how much.
const CAMERA: &str = "DC-S5M2";
const SHIFT: i64 = 3_600;
/// How long an import of the trial may take, in milliseconds.
const IMPORT: u64 = 600_000;
/// The widths of the window the views are looked at.
const WIDTHS: [i32; 5] = [360, 600, 999, 1000, 1400];

/// How a scenario went.
enum Outcome {
    Works(String),
    Fails(String),
    Skipped(String),
}

impl Tour {
    /// The scenarios, one after another, then the app quits.
    pub(super) async fn card_trial(&self) {
        self.window_shown().await;
        let card = self.card.clone().unwrap_or_default();
        let shown = until(120_000, || {
            self.page() == "files" && self.title() == card && self.window.shown_list().is_some()
        })
        .await;
        until(120_000, || self.window.background_work().is_empty()).await;
        if !shown {
            let why = format!("okno nie pokazuje karty {card}: {}", self.page());
            report("0", "Karta", Outcome::Fails(why));
            self.finish();
            return;
        }
        let outcome = self.photos_and_videos().await;
        report("1", "Import i zmiana nazw z zegarem", outcome);
        let outcome = self.videos_alone().await;
        report("2", "Import samych filmów", outcome);
        let outcome = self.look_at_widths().await;
        report("3", "Wygląd przy 360–1400 px", outcome);
        let outcome = self.large_in_trial().await;
        report("4", "Duży podgląd", outcome);
        if var("HARVEST_TRIAL_TRY_DELETE").is_some() {
            let outcome = self.try_to_delete().await;
            report("5", "Usuwanie i wysuwanie odrzucone", outcome);
        }
        eprintln!("harvest: trial done");
        self.finish();
    }

    /// The window as it is now, as `name`.png in `HARVEST_TRIAL_OUT`.
    async fn shoot(&self, name: &str) {
        let Some(out) = var("HARVEST_TRIAL_OUT") else {
            return;
        };
        next_frame(&self.window).await;
        let path = Path::new(&out).join(format!("{name}.png"));
        crate::application::debug::save_png(self.window.upcast_ref(), &path.to_string_lossy());
    }

    /// Only `shots` of the source shown are selected.
    fn select_only(&self, shots: &[usize]) {
        let Some(list) = self.window.shown_list() else {
            return;
        };
        {
            let mut selection = list.selection_mut();
            selection.set_all(false);
            for shot in shots {
                selection.set(*shot, true);
            }
        }
        self.window.show_selection();
        self.window.update_bar();
    }

    /// Imports the shots selected with the preset “Date”; false when it
    /// does not end with its summary.
    async fn import_selected(&self) -> bool {
        self.start_import("date").await;
        until(IMPORT, || self.page() == "summary").await
    }

    /// 1: photos and a video of the camera from one day, then renamed by
    /// “Date and Time”: the video goes by the corrected clock, among the
    /// photos by their times.
    async fn photos_and_videos(&self) -> Outcome {
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let shots = list.shots();
        let Some(chosen) = day_of_the_camera(shots) else {
            return Outcome::Skipped(format!(
                "na karcie nie ma dnia z nowymi zdjęciami i nowym filmem z {CAMERA}"
            ));
        };
        self.select_only(&chosen);
        let expected: Vec<(String, String, bool)> = (chosen.iter())
            .filter_map(|i| {
                let shot = &shots[*i];
                let name = file_name(&shot.main.path);
                let new = corrected(shot)?;
                Some((name, new, shot.main.kind == Kind::Video))
            })
            .collect();
        if !self.import_selected().await {
            return Outcome::Fails("import nie kończy się podsumowaniem".to_owned());
        }
        self.leave_summary().await;
        let destination = self.window.destination();
        let page = self.rename_page();
        page.imp().subfolders_row.set_active(true);
        self.window.open_for_renaming(destination.clone(), None);
        page.imp().preset_row.set_selected(Preset::DateTime.index());
        let pattern = Preset::DateTime.pattern().unwrap_or_default();
        let planned = until(60_000, || {
            let state = page.imp().state.borrow();
            state.plan_timer.is_none()
                && state.shown == state.planned
                && page.pattern_text() == pattern
                && self.shown_rename_rows().len() == expected.len()
        })
        .await;
        if !planned {
            return Outcome::Fails(format!(
                "„Zmień nazwy” ma {} wierszy zamiast {}; katalog {}, komunikaty {:?}",
                self.shown_rename_rows().len(),
                expected.len(),
                destination.display(),
                self.toast_texts()
            ));
        }
        self.shoot("nazwy").await;
        let rows = self.shown_rename_rows();
        let mut wrong = Vec::new();
        let mut order = Vec::new();
        for (name, new, video) in &expected {
            let row = rows
                .iter()
                .find(|r| r.old == *name || r.old.ends_with(&format!("/{name}")));
            let Some(row) = row else {
                wrong.push(format!("{name}: nie ma go w tabeli"));
                continue;
            };
            let got = row.new.clone().unwrap_or_default();
            if !got.starts_with(new.as_str()) {
                wrong.push(format!("{name}: {got} zamiast {new}…"));
            }
            let told =
                (row.notes.iter()).any(|(n, _)| n.contains(CAMERA) && n.contains("+01:00:00"));
            if !told {
                wrong.push(format!("{name}: bez uwagi o poprawionym zegarze"));
            }
            order.push((got, if *video { 'F' } else { 'Z' }));
        }
        if !wrong.is_empty() {
            return Outcome::Fails(wrong.join("; "));
        }
        order.sort();
        let order: String = order.iter().map(|(_, kind)| *kind).collect();
        let renamed = self.rename_in_trial().await;
        self.imp().toast_overlay.dismiss_all();
        if !renamed {
            return Outcome::Fails("zmiana nazw się nie odbyła".to_owned());
        }
        let on_disk: Vec<String> = media_under(&destination)
            .keys()
            .map(|path| file_name(path))
            .collect();
        let missing: Vec<&String> = (expected.iter())
            .map(|(_, new, _)| new)
            .filter(|new| !on_disk.iter().any(|name| name.starts_with(new.as_str())))
            .collect();
        if !missing.is_empty() {
            return Outcome::Fails(format!("po zmianie nazw nie ma na dysku: {missing:?}"));
        }
        let video = expected.iter().find(|(_, _, video)| *video);
        let video = video.map_or_else(String::new, |(old, new, _)| format!(", {old} → {new}"));
        Outcome::Works(format!(
            "plików: {}, według poprawionego zegara, kolejność {order} (Z: zdjęcie, F: film){video}",
            expected.len()
        ))
    }

    /// 2: a video alone: the summary and its details in the Log tell of
    /// the corrected clock.
    async fn videos_alone(&self) -> Outcome {
        self.window.show_view("import");
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let video = (list.shots().iter().enumerate())
            .filter(|(_, s)| of_the_camera(s) && s.main.kind == Kind::Video && !s.imported())
            .min_by_key(|(_, s)| s.main.size)
            .map(|(i, _)| i);
        let Some(video) = video else {
            return Outcome::Skipped(format!("na karcie nie został żaden nowy film z {CAMERA}"));
        };
        self.select_only(&[video]);
        if !self.import_selected().await {
            return Outcome::Fails("import nie kończy się podsumowaniem".to_owned());
        }
        let told = [
            format!("Zegar {CAMERA} przesunięty o\u{a0}+01:00:00"),
            format!("Clock of {CAMERA} shifted by +01:00:00"),
        ];
        let says = |label: &gtk::Label| {
            let text = label.text();
            label.is_mapped() && told.iter().any(|t| text.contains(t.as_str()))
        };
        let summary = self.imp().summary_page.imp().clocks_label.get();
        let in_summary = until(WAIT, || says(&summary)).await;
        self.shoot("zegar").await;
        self.leave_summary().await;
        self.open_latest().await;
        let details = self.imp().journal_summary.imp().clocks_label.get();
        let in_log = until(WAIT, || says(&details)).await;
        self.back_to_the_list().await;
        self.window.show_view("import");
        match (in_summary, in_log) {
            (true, true) => Outcome::Works(format!("„{}” w podsumowaniu i w Dzienniku", told[0])),
            _ => Outcome::Fails(format!(
                "podsumowanie: „{}”, Dziennik: „{}”",
                summary.text(),
                details.text()
            )),
        }
    }

    /// 3: each view fits at each width, the sidebar hides below 1000 px,
    /// and the card opens at the first session with a new shot. The
    /// warnings of GTK are counted by the script.
    async fn look_at_widths(&self) -> Outcome {
        let (width, height) = self.window.default_size();
        let shadow = width - self.window.width();
        let mut wrong = Vec::new();
        for view in ["import", "rename", "log"] {
            self.window.show_view(view);
            for w in WIDTHS {
                self.window.set_default_size(w + shadow, height);
                let sized = until(WAIT, || self.window.width() == w).await;
                next_frame(&self.window).await;
                let fit = self.fit();
                let hidden = self.imp().split_view.is_collapsed();
                if !sized || !fit.holds() {
                    wrong.push(format!("{view} przy {w} px się nie mieści: {fit:?}"));
                }
                if hidden != (w < 1000) {
                    wrong.push(format!(
                        "{view} przy {w} px: panel boczny schowany: {hidden}"
                    ));
                }
                if view == "import" && (w == 999 || w == 1000) {
                    self.shoot(&format!("import-{w}")).await;
                }
            }
        }
        self.window.set_default_size(width, height);
        until(WAIT, || self.window.width() == width - shadow).await;
        self.window.show_view("import");
        let opens = self.opens_at_new().await;
        match (wrong.is_empty(), opens) {
            (true, Ok(at)) => Outcome::Works(format!(
                "3 widoki mieszczą się w {} szerokościach, panel boczny schowany do 999 px; {at}",
                WIDTHS.len()
            )),
            (_, opens) => {
                wrong.extend(opens.err());
                Outcome::Fails(wrong.join("; "))
            }
        }
    }

    /// The list of the card, shown anew, opens at the first session that
    /// has a new shot: at its start when that is the first.
    async fn opens_at_new(&self) -> Result<String, String> {
        let Some(list) = self.window.shown_list() else {
            return Err("karta nie jest odczytana".to_owned());
        };
        let sessions: Vec<std::ops::Range<usize>> = (0..list.session_count())
            .filter_map(|s| list.session_range(s))
            .collect();
        let first = sessions
            .iter()
            .position(|range| list.shots()[range.clone()].iter().any(|s| !s.imported()));
        let again = Rc::new(shot_list::ShotList::new(
            list.shots().to_vec(),
            self.window.session_break(),
            None,
        ));
        self.open_list(&again);
        let imp = self.imp();
        let adjustment = imp.list_scroll.vadjustment();
        let opened = match first {
            Some(session) if session > 0 => {
                let gap = || {
                    let header = session_header(imp.shot_list.upcast_ref(), session)?;
                    let at = header.first_child()?.compute_bounds(&*imp.list_scroll)?;
                    (at.height() >= 1.0 && adjustment.value() >= 1.0).then_some(at.y())
                };
                let there = until(WAIT, || {
                    gap().is_some_and(|gap| (0.0..=FIRST_GAP + 18.0).contains(&gap))
                })
                .await;
                there.then(|| {
                    format!(
                        "karta otwiera się na sesji {} z {}, pierwszej z nowymi ujęciami",
                        session + 1,
                        sessions.len()
                    )
                })
            }
            _ => {
                let start = until(WAIT, || adjustment.value() <= adjustment.lower()).await;
                start.then(|| {
                    "karta otwiera się od początku, bo pierwsza sesja ma nowe ujęcia".to_owned()
                })
            }
        };
        self.open_list(&list);
        opened.ok_or_else(|| {
            format!("karta nie otwiera się na pierwszej sesji z nowymi ujęciami ({first:?})")
        })
    }

    /// 4: a photo and a video large: Enter, the arrows, Space and the
    /// closing; how long until the picture shows.
    async fn large_in_trial(&self) -> Outcome {
        self.window.show_view("import");
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let shots = list.shots();
        let photo = shots.iter().position(|s| s.main.kind != Kind::Video);
        let video = shots.iter().position(|s| s.main.kind == Kind::Video);
        let mut told = Vec::new();
        let mut wrong = Vec::new();
        for (what, shot) in [("zdjęcie", photo), ("film", video)] {
            let Some(shot) = shot else {
                told.push(format!("na karcie nie ma: {what}"));
                continue;
            };
            match self.one_large(&list, shot, what == "zdjęcie").await {
                Ok(ms) => told.push(format!("{what}: {ms} ms")),
                Err(why) => wrong.push(format!("{what}: {why}")),
            }
        }
        if photo.is_none() && video.is_none() {
            return Outcome::Skipped("na karcie nie ma zdjęć ani filmów".to_owned());
        }
        if wrong.is_empty() {
            Outcome::Works(format!(
                "{}; strzałki, Spacja i zamknięcie działają",
                told.join(", ")
            ))
        } else {
            Outcome::Fails(wrong.join("; "))
        }
    }

    /// Shows `shot` large with Enter: the milliseconds until its picture.
    async fn one_large(
        &self,
        list: &Rc<shot_list::ShotList>,
        shot: usize,
        shoot: bool,
    ) -> Result<u128, String> {
        let name = |i: usize| file_name(&list.shots()[i].main.path);
        self.window.focus_shot(shot);
        if !until(WAIT, || self.window.focused_shot() == Some(shot)).await {
            return Err("kafelek nie dostaje fokusu".to_owned());
        }
        let started = Instant::now();
        self.window.list_key(Key::Return, ModifierType::empty());
        let shown = |i: usize| {
            self.seen_large().is_some_and(|(title, page, picture)| {
                title == name(i) && page.as_deref() == Some("picture") && picture
            })
        };
        if !until(60_000, || shown(shot)).await {
            return Err(format!("Enter go nie pokazuje: {:?}", self.seen_large()));
        }
        let ms = started.elapsed().as_millis();
        if shoot {
            self.shoot("duzy").await;
        }
        if let Some(next) = list.moved(shot, crate::sessions::Move::Forward) {
            self.window.large_key(Key::Right);
            if !until(60_000, || shown(next)).await {
                return Err("→ nie pokazuje następnego".to_owned());
            }
            self.window.large_key(Key::Left);
            if !until(60_000, || shown(shot)).await {
                return Err("← nie wraca".to_owned());
            }
        }
        let before = list.selection().is_selected(shot);
        self.window.large_key(Key::space);
        let toggled = list.selection().is_selected(shot) != before;
        self.window.large_key(Key::space);
        if !toggled || list.selection().is_selected(shot) != before {
            return Err("Spacja nie przełącza zaznaczenia".to_owned());
        }
        if let Some(dialog) = self.window.large_preview() {
            dialog.close();
        }
        let back = until(WAIT, || {
            self.window.large_preview().is_none() && self.window.focused_shot() == Some(shot)
        })
        .await;
        if !back {
            return Err("po zamknięciu kafelek nie ma fokusu".to_owned());
        }
        Ok(ms)
    }

    /// 5 (`HARVEST_TRIAL_TRY_DELETE`): the deletion of the files of the
    /// latest import and the ejection of the card are asked for; both are
    /// refused, and the card stays.
    async fn try_to_delete(&self) -> Outcome {
        self.window.show_view("import");
        let import = self
            .window
            .with_database(|db| db.latest_import().ok().flatten())
            .flatten();
        let Some(import) = import else {
            return Outcome::Skipped("nic nie zostało zaimportowane".to_owned());
        };
        let asked = [
            WidgetExt::activate_action(
                &self.window,
                "win.delete-from-card",
                Some(&import.to_variant()),
            ),
            WidgetExt::activate_action(&self.window, "win.eject", None),
        ];
        pause(2 * SETTLE).await;
        // Answered as by a person, if it asked.
        let asked_first = self.window.visible_dialog().is_some();
        let card = self.card.clone().unwrap_or_default();
        let deleting = self.window.deletion_is_running();
        let listed = self.sidebar_titles().contains(&card);
        let gone = self.window.with_database(|db| {
            db.files(import)
                .map(|files| {
                    (files.iter())
                        .filter(|f| f.state == FileState::DeletedFromCard)
                        .count()
                })
                .unwrap_or(0)
        });
        if !deleting && !asked_first && listed && gone == Some(0) {
            Outcome::Works(format!(
                "usunięcie i wysunięcie odrzucone, nic nie usunięte, karta na miejscu ({asked:?})"
            ))
        } else {
            Outcome::Fails(format!(
                "usuwanie trwa: {deleting}, pytanie: {asked_first}, karta na liście: {listed}, usuniętych: {gone:?}"
            ))
        }
    }
}

/// One line of the results, which the script reads.
fn report(number: &str, title: &str, outcome: Outcome) {
    let (state, why) = match outcome {
        Outcome::Works(why) => ("DZIAŁA", why),
        Outcome::Fails(why) => ("NIE DZIAŁA", why),
        Outcome::Skipped(why) => ("POMINIĘTY", why),
    };
    eprintln!("harvest: trial: result\t{number}\t{state}\t{title}\t{why}");
}

/// Of the camera of the trial, with a time of its own.
fn of_the_camera(shot: &Shot) -> bool {
    shot.main.camera.as_deref() == Some(CAMERA) && camera_time(shot).is_some()
}

/// The time the camera wrote; none when there is only that of the file.
fn camera_time(shot: &Shot) -> Option<LocalTime> {
    let taken = shot.main.taken.as_ref()?;
    if taken.source == crate::scan::DateSource::Modified {
        return None;
    }
    Some(
        taken
            .shift
            .as_ref()
            .map_or_else(|| taken.time.clone(), |s| s.camera_time.clone()),
    )
}

/// How the name “Date and Time” gives the shot by the corrected clock
/// starts, before a suffix of the same second and its extension:
/// `2026-10-25_110100`.
fn corrected(shot: &Shot) -> Option<String> {
    let t = camera_time(shot)?.shifted(SHIFT)?;
    Some(format!(
        "{:04}-{:02}-{:02}_{:02}{:02}{:02}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    ))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The shots of one day of the camera, none imported yet: its smallest
/// video that has photos of the same day, and up to two photos before it
/// and two after it.
fn day_of_the_camera(shots: &[Shot]) -> Option<Vec<usize>> {
    let new: Vec<usize> = (0..shots.len())
        .filter(|i| of_the_camera(&shots[*i]) && !shots[*i].imported())
        .collect();
    let mut videos: Vec<usize> = (new.iter().copied())
        .filter(|i| shots[*i].main.kind == Kind::Video)
        .collect();
    videos.sort_by_key(|i| shots[*i].main.size);
    let day = |i: usize| camera_time(&shots[i]).map(|t| (t.year, t.month, t.day));
    for video in videos {
        let mut photos: Vec<usize> = (new.iter().copied())
            .filter(|i| shots[*i].main.kind != Kind::Video && day(*i) == day(video))
            .collect();
        if photos.is_empty() {
            continue;
        }
        photos.sort_by_key(|i| camera_time(&shots[*i]).map(|t| t.iso()));
        let at = camera_time(&shots[video]).map(|t| t.iso());
        let split = photos.partition_point(|i| camera_time(&shots[*i]).map(|t| t.iso()) <= at);
        let mut chosen: Vec<usize> = photos[split.saturating_sub(2)..split].to_vec();
        chosen.extend(photos[split..].iter().take(2));
        chosen.push(video);
        return Some(chosen);
    }
    None
}
