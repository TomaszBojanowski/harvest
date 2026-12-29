// SPDX-License-Identifier: GPL-3.0-or-later

//! The trial of a release on a real card (`build-aux/proba-karty.sh`,
//! `HARVEST_DEBUG_TOUR=card-trial`): the window goes through the scenarios
//! by itself, on the card `HARVEST_TOUR_CARD`, which the script mounts
//! read-only, clicking and pressing keys as the tour does. The app does
//! what a person does and tells what it shows, in lines `harvest: trial:`:
//! `begin` of a scenario, its `fact`s and its `result` (works, does not,
//! or skipped for what the card lacks). The script checks the facts on its
//! own, on the card and on the disk (`build-aux/proba-karty.py`). Before it
//! looks at the copies the window writes `wait-NAME` in `HARVEST_TRIAL_OUT`
//! and waits until the script takes it away. The windows to look at go
//! there as PNG, once what they show is ready.
//!
//! The app starts twice in the same home: `HARVEST_TRIAL_PHASE=1` from the
//! first scan to the large preview, `2` sees the card again, hides what is
//! imported, looks at the names offered for a session and at the views.
//! With `queue`, in a new home, a second card comes during an import: a
//! dummy the script mounts when it is asked. Then it starts a few times
//! with `start`, each in a home where copies of some shots are already, put
//! there by the script. Nothing is deleted from the card and it is not
//! ejected: in this mode the window refuses both (`deleting.rs`,
//! `ejecting.rs`); `HARVEST_TRIAL_TRY_DELETE=1` asks for both and expects
//! them refused.
//!
//! A new feature of a release gets a scenario here and its check in
//! `build-aux/proba-karty.py`.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::time::Instant;

use gtk::gdk::{Key, ModifierType};

use super::immich_trial::shots_of_the_trial;
use super::no_access::{NO_ACCESS, told};
use super::queue::{FOR_THE_IMPORT, says};
use super::*;
use crate::dates::LocalTime;
use crate::scan::{DateSource, Kind};
use crate::shots::Shot;
use crate::ui::preview::Preview;
use crate::ui::rename_page::Preset;
use crate::ui::window::clock::day_of_name;

/// The camera whose clock the script corrects.
const CAMERA: &str = "DC-S5M2";
/// How long an import of the trial may take, in milliseconds.
const IMPORT: u64 = 600_000;
/// How long what a window shows may take to be ready: a card reads slowly.
const READY: u64 = 30_000;
/// What the names given to the sessions of the trial start with.
const TRIAL_NAME: &str = "Próba";
/// The widths of the window the views are looked at.
const WIDTHS: [i32; 5] = [360, 600, 999, 1000, 1400];

/// How a scenario went.
pub(super) enum Outcome {
    Works(String),
    Fails(String),
    Skipped(String),
}

/// The dummy card the script mounts during an import.
const SECOND: &str = "HARVEST2";

/// What a scenario sees for a later one.
#[derive(Default)]
struct Seen {
    /// The summary of the import of each kind and the table of renaming: their
    /// thumbnails were there, and whether a video was among them.
    summary: Option<(Result<(), String>, bool)>,
    table: Option<(Result<(), String>, bool)>,
    /// The texts of the summary of that import and of its gate, whether
    /// the button of the gate deletes, and how many of its files were
    /// verified, of how many.
    gate: Option<(Vec<String>, bool, usize, usize)>,
}

impl Tour {
    /// The scenarios of the phase, one after another, then the app quits.
    pub(super) async fn card_trial(&self) {
        self.window_shown().await;
        let started = Instant::now();
        let card = self.card.clone().unwrap_or_default();
        let phase = var("HARVEST_TRIAL_PHASE").unwrap_or_default();
        let (second, start) = (phase == "2", phase == "start");
        let first = match phase.as_str() {
            "2" => "4",
            "start" => "14",
            "queue" => "16",
            _ => "0",
        };
        begin(first);
        let shown = until(300_000, || {
            self.page() == "files" && self.title() == card && self.window.shown_list().is_some()
        })
        .await;
        let scanned = started.elapsed().as_millis();
        until(120_000, || self.window.background_work().is_empty()).await;
        if !shown {
            let why = format!("okno nie pokazuje karty {card}: {}", self.page());
            report(first, Outcome::Fails(why));
        } else if start {
            report("14", self.known_at_the_start());
        } else if phase == "queue" {
            report("16", self.second_card().await);
        } else if second {
            report("4", self.imported_again().await);
            begin("12");
            report("12", self.hidden_in_trial().await);
            begin("15");
            report("15", self.names_in_trial().await);
            begin("9");
            report("9", self.look_at_widths().await);
            if var("HARVEST_TRIAL_TRY_DELETE").is_some() {
                begin("U");
                report("U", self.try_to_delete().await);
            }
        } else {
            let seen = RefCell::new(Seen::default());
            report("0", self.card_shown().await);
            begin("1");
            report("1", self.scan_counted(scanned));
            begin("2");
            report("2", self.first_opening().await);
            begin("3");
            report("3", self.import_of_each_kind(&seen).await);
            begin("5");
            report("5", self.clock_in_trial().await);
            begin("6");
            report("6", self.renamed_and_undone(&seen).await);
            begin("13");
            report("13", self.undone_in_part().await);
            begin("7");
            report("7", gate_closed(&seen.borrow()));
            begin("8");
            report("8", self.no_access_in_trial().await);
            begin("10");
            let seen = seen.take();
            report("10", self.thumbnails(&seen).await);
            begin("11");
            report("11", self.large_in_trial().await);
        }
        eprintln!("harvest: trial done");
        self.finish();
    }

    /// Once the window is ready, as `name`.png in `HARVEST_TRIAL_OUT`:
    /// no page in a transition, and the thumbnails on screen there. After
    /// `READY` it is taken anyway, and says what was not ready.
    async fn shoot(&self, name: &str) -> Result<(), String> {
        let ready = until(READY, || self.not_ready().is_empty()).await;
        next_frame(&self.window).await;
        let not_ready = self.not_ready();
        if let Some(out) = var("HARVEST_TRIAL_OUT") {
            let path = Path::new(&out).join(format!("{name}.png"));
            let path = path.to_string_lossy();
            crate::application::debug::save_png(self.window.upcast_ref(), &path);
        }
        if ready {
            Ok(())
        } else {
            Err(format!("zrzut {name} po 30 s: {}", not_ready.join(", ")))
        }
    }

    /// What is on screen but not ready yet: a page in a transition, a
    /// thumbnail of a tile, of a summary or of a table still to come.
    fn not_ready(&self) -> Vec<String> {
        let root = self.window.upcast_ref::<gtk::Widget>();
        let on_screen = |widget: &gtk::Widget| {
            let width = self.window.width() as f32;
            let height = self.window.height() as f32;
            widget.is_drawable()
                && widget.compute_bounds(root).is_some_and(|b| {
                    b.x() + b.width() > 0.0
                        && b.x() < width
                        && b.y() + b.height() > 0.0
                        && b.y() < height
                })
        };
        let mut why = Vec::new();
        let moving = (find_all::<gtk::Stack>(root).iter())
            .filter(|stack| stack.is_mapped() && stack.is_transition_running())
            .count();
        if moving > 0 {
            why.push(format!("przejść w toku: {moving}"));
        }
        let previews: Vec<Preview> = (find_all::<Preview>(root).into_iter())
            .filter(|p| p.wants_picture() && on_screen(p.upcast_ref()))
            .collect();
        let without = previews.iter().filter(|p| !p.has_picture()).count();
        if without > 0 {
            why.push(format!(
                "miniatur do przyjścia: {without} z {}",
                previews.len()
            ));
        }
        if self.page() == "files" && self.imp().shot_list.is_mapped() {
            let tiles: Vec<Tile> = (self.ordered_tiles().into_iter())
                .filter(|t| t.shot().is_some() && on_screen(t.upcast_ref()))
                .collect();
            let without = tiles.iter().filter(|t| !t.has_texture()).count();
            if without > 0 {
                why.push(format!(
                    "kafelków bez miniatury: {without} z {}",
                    tiles.len()
                ));
            }
        }
        why
    }

    /// Lets the script look at the destination now, and waits until it
    /// has; false when it does not within two minutes.
    pub(super) async fn let_script_look(&self, name: &str) -> bool {
        let Some(out) = var("HARVEST_TRIAL_OUT") else {
            return false;
        };
        let marker = Path::new(&out).join(format!("wait-{name}"));
        let destination = self.window.destination();
        if std::fs::write(&marker, destination.to_string_lossy().as_bytes()).is_err() {
            return false;
        }
        until(120_000, || !marker.exists()).await
    }

    /// `path` on the card, as the script names it: from the root of the
    /// card.
    fn card_relative(&self, path: &Path) -> String {
        let root = card_path(self.card.as_deref().unwrap_or_default());
        let inside = path.strip_prefix(&root).unwrap_or(path);
        inside.to_string_lossy().into_owned()
    }

    /// 0: the card in the sidebar, with its size and free space, which the
    /// script compares with what the system says.
    async fn card_shown(&self) -> Outcome {
        let root = card_path(self.card.as_deref().unwrap_or_default());
        let item = (self.imp().sources.borrow().iter())
            .find(|entry| entry.source.path == root)
            .map(|entry| entry.item.clone());
        let Some(item) = item else {
            return Outcome::Fails(format!("karty {} nie ma w panelu", root.display()));
        };
        let told = until(READY, || item.subtitle().is_some_and(|s| !s.is_empty())).await;
        let title = item.title().map(|s| s.to_string()).unwrap_or_default();
        let subtitle = item.subtitle().map(|s| s.to_string()).unwrap_or_default();
        fact("0", &["card", &title, &subtitle]);
        if told {
            Outcome::Works(format!("„{title}” w panelu: {subtitle}"))
        } else {
            Outcome::Fails(format!("„{title}” bez rozmiaru i wolnego miejsca"))
        }
    }

    /// 1: what the scan found, which the script counts on its own, and the
    /// times the camera wrote in some of the files.
    fn scan_counted(&self, ms: u128) -> Outcome {
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let shots = list.shots();
        let videos = shots.iter().filter(|s| s.main.kind == Kind::Video).count();
        let pairs = shots.iter().filter(|s| s.raw.is_some()).count();
        let photos = shots.len() - videos;
        let counts = [photos, videos, pairs].map(|n| n.to_string());
        let ms = ms.to_string();
        fact("1", &["counts", &counts[0], &counts[1], &counts[2], &ms]);
        for i in samples(shots) {
            let shot = &shots[i];
            let (Some(camera), Some(taken)) = (camera_time(shot), &shot.main.taken) else {
                continue;
            };
            let model = shot.main.camera.clone().unwrap_or_default();
            let path = self.card_relative(&shot.main.path);
            let shown = taken.time.iso();
            fact("1", &["sample", &path, &camera.iso(), &shown, &model]);
        }
        Outcome::Works(format!(
            "{}, w tym {}, {}; skan {ms} ms",
            counted(photos, ["zdjęcie", "zdjęcia", "zdjęć"]),
            counted(pairs, ["para RAW+JPG", "pary RAW+JPG", "par RAW+JPG"]),
            counted(videos, ["film", "filmy", "filmów"]),
        ))
    }

    /// 2: in a home with nothing imported each shot is new and selected,
    /// and the list opens at its start, at the first of them.
    async fn first_opening(&self) -> Outcome {
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let shots = list.shots().len();
        let selected = (0..shots)
            .filter(|i| list.selection().is_selected(*i))
            .count();
        let imported = list.shots().iter().filter(|s| s.imported()).count();
        fact(
            "2",
            &["selected", &selected.to_string(), &shots.to_string()],
        );
        let adjustment = self.imp().list_scroll.vadjustment();
        let at_start = adjustment.value() <= adjustment.lower();
        let shot = self.shoot("lista").await;
        if selected == shots && imported == 0 && at_start && shot.is_ok() {
            Outcome::Works(format!(
                "zaznaczone ujęcia: {selected} z {shots}, lista od początku"
            ))
        } else {
            let shot = shot.err().map(|e| format!("; {e}")).unwrap_or_default();
            Outcome::Fails(format!(
                "zaznaczone ujęcia: {selected} z {shots}, już zaimportowane: {imported}, lista od początku: {at_start}{shot}"
            ))
        }
    }

    /// Only `shots` are selected: “Select None” of the menu of the bar,
    /// then a click on the tile of each.
    pub(super) async fn select_only(&self, shots: &[usize]) -> bool {
        self.window.show_view("import");
        self.activate("win.select-none");
        for &shot in shots {
            self.window.focus_shot(shot);
            if !until(READY, || self.point_of(shot).is_some()).await {
                return false;
            }
            let Some((x, y)) = self.point_of(shot) else {
                return false;
            };
            if !self.window.drag_begin(x, y) {
                return false;
            }
            self.window.drag_end();
        }
        let Some(list) = self.window.shown_list() else {
            return false;
        };
        let selection = list.selection();
        (0..list.shots().len()).all(|i| selection.is_selected(i) == shots.contains(&i))
    }

    /// The middle of the tile of `shot`, whole on screen, in the
    /// coordinates of the list view.
    fn point_of(&self, shot: usize) -> Option<(f64, f64)> {
        let list = self.imp().shot_list.get();
        let scroll = self.imp().list_scroll.get();
        let tile = (self.ordered_tiles().into_iter()).find(|t| {
            t.shot() == Some(shot)
                && t.is_drawable()
                && t.compute_bounds(&scroll)
                    .is_some_and(|b| b.y() >= 0.0 && b.y() + b.height() <= scroll.height() as f32)
        })?;
        let middle =
            gtk::graphene::Point::new(tile.width() as f32 / 2.0, tile.height() as f32 / 2.0);
        let at = tile.compute_point(&list, &middle)?;
        Some((f64::from(at.x()), f64::from(at.y())))
    }

    /// Imports the shots selected with the preset “Date”; false when it
    /// does not end with its summary.
    pub(super) async fn import_selected(&self) -> bool {
        self.start_import("date").await;
        until(IMPORT, || self.page() == "summary").await
    }

    /// The copies of the latest import, for the script: where each file of
    /// the card went in the destination.
    fn tell_copies(&self, number: &str) -> usize {
        let records = self.latest_files();
        for record in &records {
            let source = self.card_relative(Path::new(&record.source_path));
            fact(number, &["copy", &source, &record.target_path]);
        }
        records.len()
    }

    /// 3: photos, a RAW+JPG pair and a video imported, each that the card
    /// has: the script compares the copies with the card.
    async fn import_of_each_kind(&self, seen: &RefCell<Seen>) -> Outcome {
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let Some((chosen, lacks)) = shots_to_import(list.shots()) else {
            return Outcome::Skipped("na karcie nie ma zdjęć ani filmów".to_owned());
        };
        for i in &chosen {
            fact(
                "3",
                &["chosen", &self.card_relative(&list.shots()[*i].main.path)],
            );
        }
        let video = (chosen.iter()).any(|i| list.shots()[*i].main.kind == Kind::Video);
        if !self.select_only(&chosen).await {
            return Outcome::Fails("wybrane ujęcia nie dają się zaznaczyć kliknięciami".to_owned());
        }
        self.name_sessions().await;
        if !self.import_selected().await {
            return Outcome::Fails("import nie kończy się podsumowaniem".to_owned());
        }
        let summary = self.imp().summary_page.get();
        let shot = self.shoot("import").await;
        seen.borrow_mut().summary = Some((shot.clone(), video));
        let headline = summary.headline();
        fact("3", &["headline", &headline]);
        let records = self.latest_files();
        let verified = (records.iter())
            .filter(|r| r.state == FileState::Verified)
            .count();
        let gate = summary.gate_card();
        let (delete, _) = gate.buttons();
        let deletes = delete.is_visible() && delete.is_sensitive();
        let mut told = texts(summary.upcast_ref());
        told.extend(gate.texts());
        seen.borrow_mut().gate = Some((told, deletes, verified, records.len()));
        let copies = self.tell_copies("3");
        let looked = self.let_script_look("po-imporcie").await;
        self.leave_summary().await;
        let lacks = if lacks.is_empty() {
            String::new()
        } else {
            format!("; na karcie brak: {}", lacks.join(", "))
        };
        match (looked, shot) {
            (false, _) => Outcome::Fails("skrypt nie obejrzał kopii".to_owned()),
            (true, Err(why)) => Outcome::Fails(why),
            (true, Ok(())) => Outcome::Works(format!(
                "{}, {}: „{headline}”{lacks}",
                counted(chosen.len(), ["ujęcie", "ujęcia", "ujęć"]),
                counted(copies, ["plik", "pliki", "plików"]),
            )),
        }
    }

    /// Names each session of the import to come, with its day as the Log
    /// writes one, for scenario 15 of the next start.
    async fn name_sessions(&self) {
        self.activate("win.import");
        until(WAIT, || self.window.import_is_open()).await;
        let panel = self.window.import_panel();
        let days: Vec<_> = (panel.imp().facts.borrow().iter())
            .flat_map(|facts| facts.sessions.iter().map(|s| s.day.clone()))
            .collect();
        let rows = panel.imp().session_rows.borrow().clone();
        for (row, day) in rows.iter().zip(days) {
            let day = day.map_or_else(String::new, |day| day_of_name(&day));
            row.entry.set_text(format!("{TRIAL_NAME} {day}").trim());
            fact("15", &["given", &row.entry.text()]);
        }
        self.activate("win.close-import");
        until(WAIT, || !self.window.import_is_open()).await;
    }

    /// 15 (phase 2): the names of the first start are one button, with the
    /// day of the first session to import now, and after a click with that
    /// of the second one; the script reads the days in the files of the
    /// card. The buttons of the names, and of the patterns saved, are under
    /// their title, each line from its edge: the script looks at the places
    /// of both.
    async fn names_in_trial(&self) -> Outcome {
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let selected = |i: &usize| list.selection().is_selected(*i);
        let firsts: Vec<String> = (0..list.session_count())
            .filter_map(|s| list.session_range(s)?.find(selected))
            .map(|i| self.card_relative(&list.shots()[i].main.path))
            .collect();
        if firsts.is_empty() {
            return Outcome::Skipped("na karcie nie zostało nic nowego do importu".to_owned());
        }
        self.activate("win.import");
        if !until(WAIT, || self.window.import_is_open()).await {
            return Outcome::Fails("panel importu się nie otwiera".to_owned());
        }
        let panel = self.window.import_panel();
        let rows = panel.imp().session_rows.borrow().clone();
        let button = || {
            let list = panel.recent_list()?;
            (find_all::<gtk::Button>(list.upcast_ref()).into_iter()).find(|button| {
                let label = button.child().and_downcast::<gtk::Label>();
                label.is_some_and(|label| label.label().starts_with(TRIAL_NAME))
            })
        };
        let mut wrong = self.saved_in_trial().await.err();
        for (n, (row, first)) in rows.iter().zip(&firsts).take(2).enumerate() {
            fact(
                "15",
                &[
                    &["offered", first][..],
                    &names_offered(panel)
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>(),
                ]
                .concat(),
            );
            let Some(button) = button() else {
                wrong = Some("panel nie proponuje nazwy z pierwszego importu".to_owned());
                break;
            };
            if n == 0 {
                // In view, for the picture.
                button.grab_focus();
                pause(SETTLE).await;
                if let Err(why) = self.shoot("nazwy-sesji").await {
                    wrong = Some(why);
                }
                if let Some(row) = panel.imp().recent_row.get() {
                    tell_lines("Ostatnie", row);
                }
            }
            button.activate();
            until(WAIT, || !row.entry.text().is_empty()).await;
            fact("15", &["taken", first, &row.entry.text()]);
        }
        let seen = format!(
            "{} w panelu",
            counted(rows.len(), ["sesja", "sesje", "sesji"])
        );
        for row in &rows {
            row.entry.set_text("");
        }
        self.activate("win.close-import");
        until(WAIT, || !self.window.import_is_open()).await;
        match wrong {
            Some(why) => Outcome::Fails(why),
            None => Outcome::Works(seen),
        }
    }

    /// Some patterns saved in the settings of the trial, in their row of the
    /// panel, which is open; then they are gone again.
    async fn saved_in_trial(&self) -> Result<(), String> {
        let row = &self.window.import_panel().imp().saved_row;
        let settings = self.window.settings();
        let patterns: Vec<(String, String)> = ["Podróże", "Rodzina", "Ptaki", "Koncerty"]
            .map(|name| {
                (
                    format!("{name}, rok i miejsce"),
                    format!("{name}/{{name}}{{ext}}"),
                )
            })
            .to_vec();
        if settings.set("patterns", &patterns).is_err() {
            return Err("wzorce nie dają się zapisać".to_owned());
        }
        let shown = until(WAIT, || {
            Lines::of(row).is_some_and(|l| l.lines.iter().all(|(_, top)| *top > 0.0))
        })
        .await;
        pause(SETTLE).await;
        let shot = self.shoot("zapisane").await;
        tell_lines("Zapisane", row);
        settings.reset("patterns");
        until(WAIT, || !row.is_visible()).await;
        if shown {
            shot
        } else {
            Err("panel nie pokazuje zapisanych wzorców".to_owned())
        }
    }

    /// 5: the clock of the camera corrected: the times of the scan by it,
    /// and a video imported alone tells of it in its summary and in the
    /// Log.
    async fn clock_in_trial(&self) -> Outcome {
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let shots = list.shots();
        if !shots.iter().any(of_the_camera) {
            return Outcome::Skipped(format!("na karcie nie ma ujęć z {CAMERA}"));
        }
        for i in samples(shots) {
            let shot = &shots[i];
            if let (true, Some(camera), Some(taken)) =
                (of_the_camera(shot), camera_time(shot), &shot.main.taken)
            {
                let path = self.card_relative(&shot.main.path);
                fact("5", &["sample", &path, &camera.iso(), &taken.time.iso()]);
            }
        }
        let video = (shots.iter().enumerate())
            .filter(|(_, s)| of_the_camera(s) && s.main.kind == Kind::Video && !s.imported())
            .min_by_key(|(_, s)| s.main.size)
            .map(|(i, _)| i);
        let Some(video) = video else {
            return Outcome::Skipped(format!(
                "nie został nowy film z {CAMERA} do importu samych filmów"
            ));
        };
        if !self.select_only(&[video]).await {
            return Outcome::Fails("film nie daje się zaznaczyć kliknięciem".to_owned());
        }
        if !self.import_selected().await {
            return Outcome::Fails("import filmu nie kończy się podsumowaniem".to_owned());
        }
        let told = [
            format!("Clock of {CAMERA} shifted by +01:00:00"),
            format!("Zegar {CAMERA} przesunięty o\u{a0}+01:00:00"),
        ];
        let says = |label: &gtk::Label| {
            let text = label.text();
            label.is_mapped() && told.iter().any(|t| text.contains(t.as_str()))
        };
        let summary = self.imp().summary_page.imp().clocks_label.get();
        let in_summary = until(WAIT, || says(&summary)).await;
        let shot = self.shoot("zegar").await;
        self.tell_copies("5");
        let looked = self.let_script_look("po-filmie").await;
        self.leave_summary().await;
        self.open_latest().await;
        let details = self.imp().journal_summary.imp().clocks_label.get();
        let in_log = until(WAIT, || says(&details)).await;
        self.back_to_the_list().await;
        self.window.show_view("import");
        if !(in_summary && in_log) {
            return Outcome::Fails(format!(
                "podsumowanie: „{}”, Dziennik: „{}”",
                summary.text(),
                details.text()
            ));
        }
        match (looked, shot) {
            (false, _) => Outcome::Fails("skrypt nie obejrzał kopii filmu".to_owned()),
            (true, Err(why)) => Outcome::Fails(why),
            (true, Ok(())) => Outcome::Works(format!(
                "film zaimportowany sam; „{}” w podsumowaniu i w Dzienniku",
                told[1]
            )),
        }
    }

    /// 6: the destination renamed by “Date and Time” with its subfolders,
    /// then undone with the button of the header bar; the script reads the
    /// names on the disk before, after and once undone.
    async fn renamed_and_undone(&self, seen: &RefCell<Seen>) -> Outcome {
        let destination = self.window.destination();
        let page = self.rename_page();
        self.window.open_for_renaming(destination.clone(), None);
        page.imp().subfolders_row.set_active(true);
        page.imp().preset_row.set_selected(Preset::DateTime.index());
        let pattern = Preset::DateTime.pattern().unwrap_or_default();
        let planned = until(60_000, || {
            let state = page.imp().state.borrow();
            state.plan_timer.is_none()
                && state.shown == state.planned
                && page.pattern_text() == pattern
                && !self.shown_rename_rows().is_empty()
                && page.imp().rename_button.is_sensitive()
        })
        .await;
        if !planned {
            return Outcome::Fails(format!(
                "„Zmień nazwy” nie ma planu w {}; komunikaty {:?}",
                destination.display(),
                self.toast_texts()
            ));
        }
        let rows = self.shown_rename_rows();
        let video = rows.iter().any(|r| r.kind == Some(Kind::Video));
        let shot = self.shoot("nazwy").await;
        seen.borrow_mut().table = Some((shot.clone(), video));
        for row in &rows {
            let kind = if row.kind == Some(Kind::Video) {
                "film"
            } else {
                "zdjęcie"
            };
            let clock = row.notes.iter().any(|(n, _)| n.contains(CAMERA));
            let new = row.new.clone().unwrap_or_default();
            let clock = if clock { "zegar" } else { "" };
            fact("6", &["row", &row.old, &new, kind, clock]);
        }
        if !self.let_script_look("przed-zmiana").await {
            return Outcome::Fails("skrypt nie obejrzał plików przed zmianą".to_owned());
        }
        let renamed = self.rename_in_trial().await;
        self.imp().toast_overlay.dismiss_all();
        if !renamed {
            return Outcome::Fails("zmiana nazw się nie odbyła".to_owned());
        }
        if !self.let_script_look("po-zmianie").await {
            return Outcome::Fails("skrypt nie obejrzał plików po zmianie".to_owned());
        }
        let undone = self.undo_in_trial().await;
        self.imp().toast_overlay.dismiss_all();
        if !undone {
            return Outcome::Fails("cofnięcie się nie odbyło".to_owned());
        }
        if !self.let_script_look("po-cofnieciu").await {
            return Outcome::Fails("skrypt nie obejrzał plików po cofnięciu".to_owned());
        }
        self.window.show_view("log");
        let folder = crate::sources::display_path(&destination, &glib::home_dir());
        let titles = [
            format!("Rename in {folder}"),
            format!("Zmiana nazw w {folder}"),
        ];
        let in_log = until(WAIT, || {
            let (rows, _) = self.window.journal_rows();
            rows.iter()
                .any(|row| titles.contains(&row.replace('\u{a0}', " ")))
        })
        .await;
        let (journal, _) = self.window.journal_rows();
        self.window.show_view("import");
        if !in_log {
            return Outcome::Fails(format!("w Dzienniku nie ma „{}”: {journal:?}", titles[1]));
        }
        match shot {
            Err(why) => Outcome::Fails(why),
            Ok(()) => Outcome::Works(format!(
                "{}; zmiana, cofnięcie i „{}” w Dzienniku",
                counted(rows.len(), ["wiersz", "wiersze", "wierszy"]),
                titles[1]
            )),
        }
    }

    /// 13: the destination renamed once more, one of its copies changed by
    /// the script, then undone: the toast leads to the details, which list
    /// the files that kept their new names and say why.
    async fn undone_in_part(&self) -> Outcome {
        let page = self.rename_page();
        self.window.show_view("rename");
        let ready = until(60_000, || {
            let state = page.imp().state.borrow();
            state.plan_timer.is_none()
                && state.shown == state.planned
                && page.imp().rename_button.is_sensitive()
        })
        .await;
        if !ready || !self.rename_in_trial().await {
            return Outcome::Fails("druga zmiana nazw się nie odbyła".to_owned());
        }
        self.imp().toast_overlay.dismiss_all();
        if !self.let_script_look("zmien-kopie").await {
            return Outcome::Fails("skrypt nie zmienił żadnej kopii".to_owned());
        }
        if !self.undo_in_trial().await {
            return Outcome::Fails("cofnięcie się nie odbyło".to_owned());
        }
        let show = || {
            find_all::<gtk::Button>(self.imp().toast_overlay.upcast_ref())
                .into_iter()
                .find(|b| b.action_name().as_deref() == Some("win.show-rename"))
        };
        until(WAIT, || show().is_some()).await;
        let toast = self.toast_texts().join(" ");
        let Some(button) = show() else {
            return Outcome::Fails(format!("komunikat bez „Wyświetl”: „{toast}”"));
        };
        button.activate();
        let imp = self.imp();
        let left = imp.renamed_left.get();
        let shown = until(WAIT, || left.is_mapped()).await;
        for row in find_all::<adw::ActionRow>(imp.renamed_list.upcast_ref()) {
            let old = row.subtitle().unwrap_or_default();
            fact("13", &["left", &row.title(), &old]);
        }
        let why = left.label().replace('\u{a0}', " ");
        imp.toast_overlay.dismiss_all();
        let shot = self.shoot("cofniete").await;
        let looked = self.let_script_look("po-czesciowym").await;
        self.window.journal_back();
        self.window.show_view("import");
        match (shown, looked, shot) {
            (false, ..) => Outcome::Fails("szczegóły nie mówią, które pliki zostały".to_owned()),
            (_, false, _) => Outcome::Fails("skrypt nie obejrzał plików".to_owned()),
            (.., Err(why)) => Outcome::Fails(why),
            (true, true, Ok(())) => Outcome::Works(format!("„{why}”")),
        }
    }

    /// 8: a destination the sandbox has only in its memory, as one chosen
    /// before Harvest lost its access to it: the import is refused, and
    /// says why; nothing is imported.
    async fn no_access_in_trial(&self) -> Outcome {
        if !crate::portal::in_flatpak() {
            return Outcome::Skipped("program nie działa w piaskownicy Flatpak".to_owned());
        }
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let photo = (list.shots().iter().enumerate())
            .filter(|(_, s)| s.main.kind != Kind::Video && !s.imported())
            .min_by_key(|(_, s)| s.main.size)
            .map(|(i, _)| i);
        let Some(photo) = photo else {
            return Outcome::Skipped("nie zostało nowe zdjęcie".to_owned());
        };
        if !self.select_only(&[photo]).await {
            return Outcome::Fails("zdjęcie nie daje się zaznaczyć kliknięciem".to_owned());
        }
        let settings = self.window.settings().clone();
        if settings
            .set_string("destination-folder", NO_ACCESS)
            .is_err()
        {
            return Outcome::Fails("nie da się ustawić miejsca docelowego".to_owned());
        }
        let imports = self.imports();
        self.activate("win.import");
        let panel = self.window.import_panel();
        let start = panel.imp().start_button.get();
        until(WAIT, || start.is_mapped() && start.is_sensitive()).await;
        panel.imp().presets.set_active_name(Some("date"));
        start.activate();
        let alert = || {
            let dialog = self.window.visible_dialog();
            dialog.and_downcast::<adw::AlertDialog>()
        };
        let asked = until(WAIT, || alert().is_some()).await;
        let body = alert().map(|a| a.body().to_string()).unwrap_or_default();
        fact("8", &["alert", &body]);
        // Shown, with the focus, as a person sees it; then Escape.
        let focused = || {
            let focus = RootExt::focus(&self.window);
            alert().is_some_and(|a| focus.is_some_and(|f| f.is_ancestor(&a)))
        };
        let shown = until(WAIT, focused).await;
        let shot = self.shoot("niedostepne").await;
        if shown {
            press_escape(&self.window);
        }
        let closed = until(WAIT, || alert().is_none()).await;
        let panel = panel.clone().upcast::<gtk::Widget>();
        let in_panel = || RootExt::focus(&self.window).is_some_and(|f| f.is_ancestor(&panel));
        if until(WAIT, in_panel).await {
            press_escape(&self.window);
        }
        let panel_closed = until(WAIT, || !self.window.import_is_open()).await;
        let back = settings.set_string("destination-folder", "");
        let nothing = self.imports() == imports && !Path::new(NO_ACCESS).exists();
        let right = told().contains(&body);
        if asked && right && closed && panel_closed && back.is_ok() && nothing && shot.is_ok() {
            Outcome::Works(format!("import odmówiony: „{body}”; nic nie zaimportowane"))
        } else {
            let shot = shot.err().map(|e| format!("; {e}")).unwrap_or_default();
            Outcome::Fails(format!(
                "komunikat: {asked}, „{body}”, właściwy: {right}; Escape zamyka: {closed}, panel: {panel_closed}; nic nie zaimportowane: {nothing}{shot}"
            ))
        }
    }

    /// 10: a photo and a video have thumbnails in the list, the video with
    /// ▶ and its length; the summary and the table of renaming had theirs.
    async fn thumbnails(&self, seen: &Seen) -> Outcome {
        self.window.show_view("import");
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let mut wrong = Vec::new();
        let mut told = Vec::new();
        let photo = list.shots().iter().position(|s| s.main.kind != Kind::Video);
        let video = list.shots().iter().position(|s| s.main.kind == Kind::Video);
        let tile_of = |shot: usize| {
            (self.ordered_tiles().into_iter()).find(|t| t.shot() == Some(shot) && t.is_drawable())
        };
        // The smallest video of H.265 on the card, when it has one, which the
        // script has looked for.
        let h265 = var("HARVEST_TRIAL_OUT")
            .and_then(|out| std::fs::read_to_string(Path::new(&out).join("h265")).ok())
            .and_then(|path| {
                (list.shots().iter()).position(|s| self.card_relative(&s.main.path) == path.trim())
            });
        for (what, shot) in [("zdjęcie", photo), ("film", video), ("film H.265", h265)] {
            let Some(shot) = shot else {
                told.push(format!("na karcie nie ma: {what}"));
                continue;
            };
            self.window.focus_shot(shot);
            if !until(READY, || tile_of(shot).is_some_and(|t| t.has_texture())).await {
                wrong.push(format!("{what}: kafelek bez miniatury po 30 s"));
                continue;
            }
            if what == "film H.265" {
                fact(
                    "10",
                    &["h265", &self.card_relative(&list.shots()[shot].main.path)],
                );
                told.push(what.to_owned());
            }
            if what == "film" {
                let badge = tile_of(shot).and_then(|t| t.shown().badge);
                let badge = badge.unwrap_or_default();
                let length = (badge.strip_prefix("\u{25B6} ")).is_some_and(|l| l.contains(':'));
                if length {
                    told.push(format!("film „{badge}”"));
                } else {
                    wrong.push(format!("film: na kafelku „{badge}” zamiast ▶ i długości"));
                }
            }
        }
        let shown = [
            ("podsumowanie", &seen.summary),
            ("tabela nazw", &seen.table),
        ];
        for (what, pictured) in shown {
            match pictured {
                Some((Ok(()), true)) => told.push(format!("{what} z filmem")),
                Some((Ok(()), false)) => told.push(format!("{what} bez filmu")),
                Some((Err(why), _)) => wrong.push(format!("{what}: {why}")),
                None => wrong.push(format!("{what}: nie było go")),
            }
        }
        if wrong.is_empty() {
            Outcome::Works(format!("miniatury: {}", told.join(", ")))
        } else {
            Outcome::Fails(wrong.join("; "))
        }
    }

    /// 11: a photo and a video large: Enter and a double click open, the
    /// arrows go on and back, Space toggles, Escape closes; how long until
    /// the picture shows.
    async fn large_in_trial(&self) -> Outcome {
        self.window.show_view("import");
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let photo = list.shots().iter().position(|s| s.main.kind != Kind::Video);
        let video = list.shots().iter().position(|s| s.main.kind == Kind::Video);
        if photo.is_none() && video.is_none() {
            return Outcome::Skipped("na karcie nie ma zdjęć ani filmów".to_owned());
        }
        let mut told = Vec::new();
        let mut wrong = Vec::new();
        for (what, shot, name) in [("zdjęcie", photo, "duzy"), ("film", video, "duzy-film")] {
            let Some(shot) = shot else {
                told.push(format!("na karcie nie ma: {what}"));
                continue;
            };
            match self.one_large(shot, name).await {
                Ok((enter, double)) => {
                    told.push(format!("{what}: Enter {enter} ms, dwuklik {double} ms"));
                }
                Err(why) => {
                    wrong.push(format!("{what}: {why}"));
                    // The next one from the list, not from this dialog.
                    if let Some(dialog) = self.window.large_preview() {
                        dialog.close();
                    }
                    until(WAIT, || self.window.large_preview().is_none()).await;
                }
            }
        }
        if wrong.is_empty() {
            Outcome::Works(format!(
                "{}; strzałki, Spacja i Escape działają",
                told.join(", ")
            ))
        } else {
            Outcome::Fails(wrong.join("; "))
        }
    }

    /// `shot` large by Enter and by a double click: the milliseconds until
    /// its picture shows, each time.
    async fn one_large(&self, shot: usize, name: &str) -> Result<(u128, u128), String> {
        let Some(list) = self.window.shown_list() else {
            return Err("karta nie jest odczytana".to_owned());
        };
        let file = |i: usize| file_name(&list.shots()[i].main.path);
        let shown = |i: usize| {
            self.seen_large().is_some_and(|(title, page, picture)| {
                title == file(i) && page.as_deref() == Some("picture") && picture
            })
        };
        self.window.focus_shot(shot);
        if !until(WAIT, || self.window.focused_shot() == Some(shot)).await {
            return Err("kafelek nie dostaje fokusu".to_owned());
        }
        let started = Instant::now();
        self.key(Key::Return, ModifierType::empty());
        if !until(60_000, || shown(shot)).await {
            return Err(format!("Enter go nie pokazuje: {:?}", self.seen_large()));
        }
        let enter = started.elapsed().as_millis();
        self.shoot(name).await?;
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
        self.escape_large().await?;
        if !until(WAIT, || self.window.focused_shot() == Some(shot)).await {
            return Err("po Escape kafelek nie ma fokusu".to_owned());
        }
        // A double click: the two clicks it is made of, then itself.
        let Some((x, y)) = self.point_of(shot) else {
            return Err("kafelka nie ma na ekranie".to_owned());
        };
        let started = Instant::now();
        for _ in 0..2 {
            self.window.drag_begin(x, y);
            self.window.drag_end();
        }
        self.window.double_click(x, y);
        if !until(60_000, || shown(shot)).await {
            return Err("dwuklik go nie pokazuje".to_owned());
        }
        let double = started.elapsed().as_millis();
        if list.selection().is_selected(shot) != before {
            return Err("dwuklik zmienia zaznaczenie".to_owned());
        }
        self.escape_large().await?;
        Ok((enter, double))
    }

    /// Escape on the dialog of a shot large, which has the focus.
    async fn escape_large(&self) -> Result<(), String> {
        if self.window.large_preview().is_none() {
            return Err("nie ma okna dużego podglądu".to_owned());
        }
        if !self.focus_in_large() {
            return Err("okno dużego podglądu nie ma fokusu".to_owned());
        }
        if !self.window.large_key(Key::Escape) {
            return Err("okno dużego podglądu nie ma klawisza Escape".to_owned());
        }
        if until(WAIT, || self.window.large_preview().is_none()).await {
            Ok(())
        } else {
            Err("Escape nie zamyka".to_owned())
        }
    }

    /// 4 (phase 2): the card seen again in the same home: what each shot
    /// is, for the script, and the list opens at the first session with a
    /// new shot.
    async fn imported_again(&self) -> Outcome {
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let first = (0..list.session_count())
            .filter_map(|s| list.session_range(s))
            .position(|range| list.shots()[range].iter().any(|s| !s.imported()));
        let imp = self.imp();
        let adjustment = imp.list_scroll.vadjustment();
        let opened = match first {
            Some(session) if session > 0 => {
                // At the top of the list, or as near as it scrolls.
                let gap = || {
                    let header = session_header(imp.shot_list.upcast_ref(), session)?;
                    let at = header.first_child()?.compute_bounds(&*imp.list_scroll)?;
                    (at.height() >= 1.0).then_some(at.y())
                };
                let end =
                    || adjustment.value() >= adjustment.upper() - adjustment.page_size() - 1.0;
                let height = imp.list_scroll.height() as f32;
                let there = until(WAIT, || {
                    gap().is_some_and(|gap| {
                        (0.0..=FIRST_GAP + 18.0).contains(&gap)
                            || (end() && gap > 0.0 && gap < height)
                    })
                })
                .await;
                there.then(|| {
                    format!(
                        "lista otwiera się na sesji {}, pierwszej z nowymi",
                        session + 1
                    )
                })
            }
            _ => {
                let start = until(WAIT, || adjustment.value() <= adjustment.lower()).await;
                start.then(|| "lista otwiera się od początku, na sesji z nowymi".to_owned())
            }
        };
        self.tell_shots("4", "shot");
        let shot = self.shoot("znowu").await;
        let marked = list.shots().iter().filter(|s| s.imported()).count();
        match (opened, shot) {
            (Some(at), Ok(())) => Outcome::Works(format!(
                "{}; {at}",
                counted(
                    marked,
                    ["ujęcie oznaczone", "ujęcia oznaczone", "ujęć oznaczonych"]
                )
            )),
            (None, _) => Outcome::Fails(format!(
                "lista nie otwiera się na pierwszej sesji z nowymi ({first:?})"
            )),
            (_, Err(why)) => Outcome::Fails(why),
        }
    }

    /// Every shot listed, for the script, with whether it counts as imported
    /// and is selected.
    fn tell_shots(&self, number: &str, what: &str) {
        let Some(list) = self.window.shown_list() else {
            return;
        };
        for (i, shot) in list.shots().iter().enumerate() {
            let marked = if shot.imported() { "oznaczone" } else { "nowe" };
            let selected = if list.selection().is_selected(i) {
                "zaznaczone"
            } else {
                "niezaznaczone"
            };
            let path = self.card_relative(&shot.main.path);
            fact(number, &[what, &path, marked, selected]);
        }
    }

    /// 12 (phase 2): “Hide Already Imported” leaves the new shots alone in
    /// the list and says how many are hidden; off, all of them are back.
    async fn hidden_in_trial(&self) -> Outcome {
        let before = self.window.shown_list().map_or(0, |l| l.shots().len());
        self.activate("win.hide-imported");
        let hidden = || self.window.shown_list().map_or(0, |list| list.hidden());
        if !until(WAIT, || hidden() > 0).await {
            self.activate("win.hide-imported");
            return Outcome::Fails("nic nie jest ukryte".to_owned());
        }
        let count = hidden();
        self.tell_shots("12", "shown");
        let imp = self.imp();
        let all = self.page() == "all-imported";
        let note = if all {
            imp.all_imported_page.description().unwrap_or_default()
        } else {
            imp.scan_note.label()
        };
        let note = note.replace('\u{a0}', " ");
        fact("12", &["note", &note, if all { "strona" } else { "linia" }]);
        // The tiles come with the next layout of the list.
        pause(SETTLE).await;
        let shot = self.shoot("ukryte").await;
        self.activate("win.hide-imported");
        let back = until(WAIT, || {
            hidden() == 0
                && self
                    .window
                    .shown_list()
                    .is_some_and(|l| l.shots().len() == before)
        })
        .await;
        self.tell_shots("12", "back");
        match shot {
            _ if !back => Outcome::Fails("po wyłączeniu nie wszystkie ujęcia wracają".to_owned()),
            Err(why) => Outcome::Fails(why),
            Ok(()) => Outcome::Works(format!(
                "{}: „{note}”; po wyłączeniu wszystkie wracają",
                counted(count, ["ujęcie ukryte", "ujęcia ukryte", "ujęć ukrytych"])
            )),
        }
    }

    /// 14 (`start`): the card was in the reader when the app started, and
    /// copies of some of its shots on the disk: each shot, for the script.
    fn known_at_the_start(&self) -> Outcome {
        fact("14", &["run"]);
        self.tell_shots("14", "shot");
        let marked = self.window.shown_list().map_or(0, |list| {
            list.shots().iter().filter(|shot| shot.imported()).count()
        });
        Outcome::Works(format!(
            "przy każdym starcie {}",
            counted(
                marked,
                ["ujęcie oznaczone", "ujęcia oznaczone", "ujęć oznaczonych"]
            )
        ))
    }

    /// 9 (phase 2): each view fits at each width, light and dark, and the
    /// sidebar hides below 1000 px; the windows to look at are shot once
    /// their thumbnails are there.
    async fn look_at_widths(&self) -> Outcome {
        let (width, height) = self.window.default_size();
        let shadow = width - self.window.width();
        let styles = adw::StyleManager::default();
        let mut wrong = Vec::new();
        for dark in [false, true] {
            styles.set_color_scheme(if dark {
                adw::ColorScheme::ForceDark
            } else {
                adw::ColorScheme::ForceLight
            });
            let style = if dark { "ciemny" } else { "jasny" };
            for view in ["import", "rename", "log"] {
                self.window.show_view(view);
                for w in WIDTHS {
                    self.window.set_default_size(w + shadow, height);
                    let sized = until(WAIT, || self.window.width() == w).await;
                    next_frame(&self.window).await;
                    let fit = self.fit();
                    let hidden = self.imp().split_view.is_collapsed();
                    if !sized || !fit.holds() {
                        wrong.push(format!("{view} {w} px {style}: nie mieści się: {fit:?}"));
                    }
                    if hidden != (w < 1000) {
                        wrong.push(format!("{view} {w} px: panel boczny schowany: {hidden}"));
                    }
                    let name = match (view, w, dark) {
                        ("import", 360 | 999 | 1000, false) => Some(format!("import-{w}")),
                        (_, 1400, true) => Some(format!("{view}-ciemny")),
                        _ => None,
                    };
                    if let Some(name) = name
                        && let Err(why) = self.shoot(&name).await
                    {
                        wrong.push(why);
                    }
                }
            }
        }
        styles.set_color_scheme(adw::ColorScheme::Default);
        self.window.set_default_size(width, height);
        until(WAIT, || self.window.width() == width - shadow).await;
        self.window.show_view("import");
        if wrong.is_empty() {
            Outcome::Works(format!(
                "3 widoki w {} szerokościach, jasny i ciemny; panel boczny schowany do 999 px",
                WIDTHS.len()
            ))
        } else {
            Outcome::Fails(wrong.join("; "))
        }
    }

    /// 16: with the import by itself on, a second card comes during an import
    /// from this one, held at its first read: it says what it waits for, and
    /// is imported once the first import is over. The script compares the
    /// copies of both.
    async fn second_card(&self) -> Outcome {
        let Some(list) = self.window.shown_list() else {
            return Outcome::Fails("karta nie jest odczytana".to_owned());
        };
        let chosen = shots_of_the_trial(list.shots());
        if chosen.is_empty() {
            return Outcome::Skipped("na karcie nie ma zdjęć".to_owned());
        }
        let on = self.window.settings().set_boolean("auto-import", true);
        if on.is_err() || !self.select_only(&chosen).await {
            return Outcome::Fails("wybrane ujęcia nie dają się zaznaczyć kliknięciami".to_owned());
        }
        let named = |name: &str| {
            (self.imp().sources.borrow().iter())
                .find(|entry| entry.source.name == name)
                .map(|entry| entry.source.clone())
        };
        hold();
        self.start_import("date").await;
        self.tell_copies("16");
        let mounted = self.let_script_look("druga-karta").await;
        let listed = until(READY, || named(SECOND).is_some()).await;
        let first = named(self.card.as_deref().unwrap_or_default());
        let (Some(first), Some(second)) = (first, named(SECOND)) else {
            go_on();
            return Outcome::Fails(format!(
                "drugiej karty nie ma na liście (zamontowana: {mounted}, widoczna: {listed})"
            ));
        };
        let waits = says(self.banner_of(&second).await.as_ref(), FOR_THE_IMPORT);
        let alone = self.imports_from(&first) && self.imports() == 1;
        go_on();
        let both = until(IMPORT, || {
            self.import_states() == [ImportState::Finished; 2] && !self.window.import_is_running()
        })
        .await;
        let looked = self.let_script_look("po-drugiej").await;
        if waits && alone && both && looked {
            Outcome::Works("druga czekała z banerem, oba importy skończone".to_owned())
        } else {
            Outcome::Fails(format!(
                "baner kolejki: {waits}, pierwszy import trwał sam: {alone}, stany importów: {:?}",
                self.import_states()
            ))
        }
    }

    /// U (`HARVEST_TRIAL_TRY_DELETE`): the deletion of the files of the
    /// latest import and the ejection of the card are asked for; both are
    /// refused, and the card stays.
    async fn try_to_delete(&self) -> Outcome {
        self.window.show_view("import");
        let import = (self.window)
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
        let asked_first = self.window.visible_dialog().is_some();
        let card = self.card.clone().unwrap_or_default();
        let deleting = self.window.deletion_is_running();
        let listed = self.sidebar_titles().contains(&card);
        if !deleting && !asked_first && listed {
            Outcome::Works(format!(
                "usunięcie i wysunięcie odrzucone, karta na miejscu ({asked:?})"
            ))
        } else {
            Outcome::Fails(format!(
                "usuwanie trwa: {deleting}, pytanie: {asked_first}, karta na liście: {listed}"
            ))
        }
    }
}

/// A scenario starts: the lines of the log after it are its own.
pub(super) fn begin(number: &str) {
    eprintln!("harvest: trial: begin\t{number}");
}

/// Where the title and each line of the buttons of `row` are, for the
/// script: the edge of the title and where it ends, then the left edge and
/// the top of each line.
fn tell_lines(name: &str, row: &adw::PreferencesRow) {
    let lines = Lines::of(row).map_or_else(Vec::new, |lines| {
        (std::iter::once(&lines.title).chain(&lines.lines))
            .map(|(x, y)| format!("{x} {y}"))
            .collect()
    });
    let parts: Vec<&str> = ["lines", name]
        .into_iter()
        .chain(lines.iter().map(String::as_str))
        .collect();
    fact("15", &parts);
}

/// What the script checks on its own.
pub(super) fn fact(number: &str, parts: &[&str]) {
    let parts: Vec<String> = parts.iter().map(|p| p.replace(['\t', '\n'], " ")).collect();
    eprintln!("harvest: trial: fact\t{number}\t{}", parts.join("\t"));
}

/// How the scenario went, as the app sees it.
pub(super) fn report(number: &str, outcome: Outcome) {
    let (state, why) = match outcome {
        Outcome::Works(why) => ("DZIAŁA", why),
        Outcome::Fails(why) => ("NIE DZIAŁA", why),
        Outcome::Skipped(why) => ("POMINIĘTY", why),
    };
    let why = why.replace(['\t', '\n'], " ");
    eprintln!("harvest: trial: result\t{number}\t{state}\t{why}");
}

/// 7: after the import of each kind, all its copies verified, its summary says
/// so, and the gate that nothing can be deleted from a card that is
/// read-only: a gate that is closed tells only why.
fn gate_closed(seen: &Seen) -> Outcome {
    let Some((texts, deletes, verified, of)) = &seen.gate else {
        return Outcome::Skipped("nie było importu".to_owned());
    };
    let says = |words: [&str; 2]| {
        let texts = texts.iter().map(|t| t.replace('\u{a0}', " "));
        texts.clone().any(|t| words.iter().any(|w| t.contains(w)))
    };
    let checked = says(["Copied and verified", "Skopiowane i sprawdzone"]);
    let read_only = says(["The card is read-only", "Karta jest tylko do odczytu"]);
    if verified == of && *of > 0 && checked && read_only && !deletes {
        Outcome::Works(format!(
            "„Skopiowane i sprawdzone” ({verified} z {of}), usunięcie zablokowane: „Karta jest tylko do odczytu”"
        ))
    } else {
        Outcome::Fails(format!(
            "sprawdzone kopie: {verified} z {of}, bramka {texts:?}, przycisk usuwa: {deletes}"
        ))
    }
}

/// Escape pressed in `window`: the first binding of the key from the
/// widget with the focus up, activated as GTK does it for a key that one
/// shortcut takes; false when none takes it.
fn press_escape(window: &HarvestWindow) -> bool {
    let mut widget = RootExt::focus(window).or_else(|| Some(window.clone().upcast()));
    while let Some(at) = widget {
        let controllers = at.observe_controllers();
        for i in 0..controllers.n_items() {
            let Some(controller) = controllers
                .item(i)
                .and_downcast::<gtk::ShortcutController>()
            else {
                continue;
            };
            for j in 0..controller.n_items() {
                let Some(shortcut) = controller.item(j).and_downcast::<gtk::Shortcut>() else {
                    continue;
                };
                let escape = (shortcut.trigger().and_downcast::<gtk::KeyvalTrigger>())
                    .is_some_and(|t| t.keyval() == Key::Escape && t.modifiers().is_empty());
                // A dialog of libadwaita has the binding in its sheet, for
                // itself: a real Escape acts on the dialog, and with the
                // sheet libadwaita gives a critical warning.
                let dialog = at.ancestor(adw::Dialog::static_type());
                if escape
                    && let Some(action) = shortcut.action()
                    && action.activate(
                        gtk::ShortcutActionFlags::EXCLUSIVE,
                        &dialog.clone().unwrap_or_else(|| at.clone()),
                        shortcut.arguments().as_ref(),
                    )
                {
                    return true;
                }
            }
        }
        widget = at.parent();
    }
    false
}

/// Of the camera whose clock is corrected, with a time of its own.
fn of_the_camera(shot: &Shot) -> bool {
    shot.main.camera.as_deref() == Some(CAMERA) && camera_time(shot).is_some()
}

/// The time the camera wrote; none when there is only that of the file.
fn camera_time(shot: &Shot) -> Option<LocalTime> {
    let taken = shot.main.taken.as_ref()?;
    if taken.source == DateSource::Modified {
        return None;
    }
    let camera = taken.shift.as_ref().map(|s| s.camera_time.clone());
    Some(camera.unwrap_or_else(|| taken.time.clone()))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The shots whose times the script compares with their files: the three
/// smallest photos, the two smallest videos and the smallest pair, each
/// with a time of the camera.
fn samples(shots: &[Shot]) -> Vec<usize> {
    let mut by_size: Vec<usize> = (0..shots.len())
        .filter(|i| camera_time(&shots[*i]).is_some())
        .collect();
    by_size.sort_by_key(|i| shots[*i].main.size);
    let video = |i: &&usize| shots[**i].main.kind == Kind::Video;
    let pair = |i: &&usize| shots[**i].raw.is_some();
    let mut chosen: Vec<usize> = (by_size.iter())
        .filter(|i| !video(i) && !pair(i))
        .take(3)
        .copied()
        .collect();
    chosen.extend(by_size.iter().filter(video).take(2));
    chosen.extend(by_size.iter().find(pair));
    chosen
}

/// The shots to import, none imported yet, with what the card lacks of
/// photos, a pair and a video. The smallest pair, of a day that has a video
/// and a photo too when there is one; the smallest video, of the day of
/// the pair when it has one; a photo before that video and one after it on
/// its day, or else the two smallest photos. Those of the camera whose
/// clock is corrected come before the others.
fn shots_to_import(shots: &[Shot]) -> Option<(Vec<usize>, Vec<&'static str>)> {
    let day = |i: usize| camera_time(&shots[i]).map(|t| (t.year, t.month, t.day));
    let size = |i: usize| shots[i].main.size + shots[i].raw.as_ref().map_or(0, |raw| raw.size);
    let mut new: Vec<usize> = (0..shots.len()).filter(|i| !shots[*i].imported()).collect();
    new.sort_by_key(|i| (!of_the_camera(&shots[*i]), size(*i)));
    let is_video = |i: &usize| shots[*i].main.kind == Kind::Video;
    let is_pair = |i: &usize| shots[*i].raw.is_some();
    let videos: Vec<usize> = new.iter().copied().filter(is_video).collect();
    let pairs: Vec<usize> = new.iter().copied().filter(is_pair).collect();
    let photos: Vec<usize> = (new.iter().copied())
        .filter(|i| !is_video(i) && !is_pair(i))
        .collect();

    let days = |of: &[usize]| -> HashSet<_> { of.iter().filter_map(|i| day(*i)).collect() };
    let (video_days, photo_days) = (days(&videos), days(&photos));
    let without = |i: usize, days: &HashSet<_>| day(i).is_none_or(|d| !days.contains(&d));
    // The first of the least: the smallest.
    let pair = (pairs.iter().copied()).min_by_key(|i| {
        let other = !of_the_camera(&shots[*i]);
        (other, without(*i, &video_days), without(*i, &photo_days))
    });
    let pair_day = pair.and_then(day);
    let on_pair_day = |i: &usize| pair_day.is_some() && day(*i) == pair_day;
    let video = (videos.iter().copied().find(on_pair_day)).or(videos.first().copied());

    let time = |i: usize| camera_time(&shots[i]).map(|t| t.iso());
    let mut chosen = Vec::new();
    if let Some((video, at)) = video.and_then(|v| Some((v, time(v)?))) {
        let mut of_day = photos.iter().copied().filter(|i| day(*i) == day(video));
        chosen.extend(of_day.clone().find(|i| time(*i).is_some_and(|t| t < at)));
        chosen.extend(of_day.find(|i| time(*i).is_some_and(|t| t > at)));
    }
    let more: Vec<usize> = (photos.iter().copied())
        .filter(|i| !chosen.contains(i))
        .take(2 - chosen.len())
        .collect();
    chosen.extend(more);
    chosen.extend(pair);
    chosen.extend(video);
    let lacks = [
        (photos.is_empty(), "zdjęć"),
        (pairs.is_empty(), "pary RAW+JPG"),
        (videos.is_empty(), "filmu"),
    ];
    let lacks = (lacks.into_iter())
        .filter_map(|(none, what)| none.then_some(what))
        .collect();
    (!chosen.is_empty()).then_some((chosen, lacks))
}

/// `number` with the form of the words that Polish has for it: 1 plik,
/// 2 pliki, 5 plików, 12 plików, 22 pliki.
pub(super) fn counted(number: usize, [one, few, many]: [&str; 3]) -> String {
    let form = match (number, number % 10, number % 100) {
        (1, ..) => one,
        (_, _, 12..=14) => many,
        (_, 2..=4, _) => few,
        _ => many,
    };
    format!("{number} {form}")
}

#[cfg(test)]
mod tests {
    use super::counted;

    #[test]
    fn the_words_follow_their_number() {
        let files = |n| counted(n, ["plik", "pliki", "plików"]);
        let expected = [
            (0, "0 plików"),
            (1, "1 plik"),
            (2, "2 pliki"),
            (4, "4 pliki"),
            (5, "5 plików"),
            (11, "11 plików"),
            (12, "12 plików"),
            (14, "14 plików"),
            (21, "21 plików"),
            (22, "22 pliki"),
            (24, "24 pliki"),
            (25, "25 plików"),
            (112, "112 plików"),
            (122, "122 pliki"),
        ];
        for (n, words) in expected {
            assert_eq!(files(n), words);
        }
    }
}
