// SPDX-License-Identifier: GPL-3.0-or-later

//! The trial on a real iPhone (`build-aux/proba-iphone.sh`,
//! `HARVEST_DEBUG_TOUR=phone-trial`), as the trial on a card: the window goes
//! through the scenarios by itself and tells what it shows in lines
//! `harvest: trial:`, which `build-aux/proba-iphone.py` checks on the phone
//! and on the disk. The script mounts the documents of the apps of the phone
//! as GNOME does; the app mounts its files itself.
//!
//! `HARVEST_TRIAL_PHASE=1` imports a few shots, Live Photos first, uploads
//! them to the Immich server of the trial and ejects the phone; `2` sees the
//! phone again, finds those shots imported, the ones without a date too, and
//! ejects it.

use std::path::Path;

use super::card_trial::{Outcome, begin, counted, fact, report};
use super::*;
use crate::phone;
use crate::scan::MediaFile;
use crate::shots::Shot;
use crate::sources::Source;

/// How long the files of the phone may take to be mounted and read.
const MOUNTED: u64 = 120_000;
/// How long the upload of the trial may take.
const UPLOADED: u64 = 300_000;
/// The most shots the trial imports.
const SHOTS_AT_MOST: usize = 15;
/// The most Live Photos among them.
const LIVE_AT_MOST: usize = 3;
/// How many without a date, how many HEIC and how many PNG are among them
/// when the phone has some.
const OF_EACH: usize = 2;

impl Tour {
    pub(super) async fn phone_trial(&self) {
        self.window_shown().await;
        let second = var("HARVEST_TRIAL_PHASE").as_deref() == Some("2");
        let first = if second { "9" } else { "2" };
        begin(first);
        match (self.phone_found().await, second) {
            (None, _) => report(
                first,
                Outcome::Fails("okno nie pokazuje plików telefonu w ciągu 2 min".to_owned()),
            ),
            (Some(source), false) => self.first_phone_start(&source).await,
            (Some(source), true) => self.second_phone_start(&source).await,
        }
        eprintln!("harvest: trial done");
        self.finish();
    }

    /// The files of the phone, mounted by the app, listed, shown and read.
    async fn phone_found(&self) -> Option<Source> {
        let listed = || {
            (self.imp().sources.borrow().iter())
                .find(|e| e.source.is_phone())
                .map(|e| e.source.clone())
        };
        if !until(MOUNTED, || listed().is_some()).await {
            return None;
        }
        let source = listed()?;
        self.window.show_source_at(&source.path);
        let read = until(MOUNTED, || {
            self.page() == "files" && self.window.shown_list().is_some()
        })
        .await;
        until(MOUNTED, || self.window.background_work().is_empty()).await;
        read.then_some(source)
    }

    async fn first_phone_start(&self, source: &Source) {
        let Some(list) = self.window.shown_list() else {
            return;
        };
        let shots = list.shots();
        report(
            "2",
            Outcome::Works(format!(
                "pliki telefonu zamontowane przez Harvest, ujęć: {}",
                shots.len()
            )),
        );
        begin("3");
        report("3", only_dcim(source, shots));
        if let Some(server) = var("HARVEST_TOUR_IMMICH") {
            self.set_server(&server, "good-key").await;
            let auto = self.window.settings().set_boolean("immich-auto", true);
            self.check(auto.is_ok(), "the import uploads by itself");
        }
        let chosen = shots_of_the_trial(shots);
        for &i in &chosen {
            for file in shots[i].files() {
                fact("4", &["chosen", &relative(source, &file.path)]);
            }
        }
        begin("4");
        if !(self.select_only(&chosen).await && self.import_selected().await) {
            report(
                "4",
                Outcome::Fails("import nie kończy się podsumowaniem".to_owned()),
            );
            return;
        }
        let records = self.latest_files();
        for record in &records {
            let from = relative(source, Path::new(&record.source_path));
            fact("4", &["copy", &from, &record.target_path]);
        }
        let destination = self.window.destination();
        fact("4", &["destination", &destination.to_string_lossy()]);
        begin("12");
        report("12", self.pictures_shown(shots, &chosen).await);
        begin("5");
        report("5", live_named(source, shots, &chosen, &records));
        begin("7");
        report("7", self.no_gate());
        begin("8");
        report("8", self.uploaded().await);
        for record in &records {
            fact("8", &["sum", record.sha1.as_deref().unwrap_or_default()]);
        }
        self.leave_summary().await;
        begin("10");
        report("10", self.phone_ejected(source).await);
    }

    async fn second_phone_start(&self, source: &Source) {
        let Some(list) = self.window.shown_list() else {
            return;
        };
        let imported: Vec<String> = (self.latest_files().iter())
            .map(|record| relative(source, Path::new(&record.source_path)))
            .collect();
        // One without a time of its own has no key and is told by its
        // contents (D105): a scenario of its own.
        let (of_the_trial, without_time): (Vec<&Shot>, Vec<&Shot>) = (list.shots().iter())
            .filter(|shot| imported.contains(&relative(source, &shot.main.path)))
            .partition(|shot| shot.files().all(|file| file.key.is_some()));
        let known = of_the_trial.iter().filter(|shot| shot.imported()).count();
        let told = without_time.iter().filter(|shot| shot.imported()).count();
        let found = format!("{told} z {}", without_time.len());
        report(
            "13",
            if without_time.is_empty() {
                Outcome::Skipped("wszystkie ujęcia próby mają datę w pliku".to_owned())
            } else if told == without_time.len() {
                Outcome::Works(format!("rozpoznane po treści: {found}"))
            } else {
                Outcome::Fails(format!("rozpoznane po treści: {found}"))
            },
        );
        let outcome = if of_the_trial.is_empty() && !without_time.is_empty() {
            Outcome::Skipped("żadne zaimportowane ujęcie nie ma daty w pliku".to_owned())
        } else if of_the_trial.is_empty() {
            Outcome::Fails("nie ma ujęć z pierwszego uruchomienia".to_owned())
        } else if known == of_the_trial.len() {
            Outcome::Works(format!(
                "rozpoznane jako zaimportowane: {known} z {}",
                of_the_trial.len()
            ))
        } else {
            Outcome::Fails(format!(
                "rozpoznane jako zaimportowane: {known} z {}",
                of_the_trial.len()
            ))
        };
        report("9", outcome);
        let ejected = self.phone_ejected(source).await;
        fact(
            "10",
            &["again", &matches!(ejected, Outcome::Works(_)).to_string()],
        );
    }

    /// 12: each HEIC and PNG of the trial has a thumbnail and shows large,
    /// as the app makes them in its sandbox.
    async fn pictures_shown(&self, shots: &[Shot], chosen: &[usize]) -> Outcome {
        let mut shown = std::collections::BTreeMap::<&str, usize>::new();
        let mut failed = Vec::new();
        for file in chosen.iter().map(|&i| &shots[i].main) {
            let Some(kind) = ["heic", "png"].into_iter().find(|kind| is_a(file, kind)) else {
                continue;
            };
            let path = file.path.clone();
            let made = gio::spawn_blocking(move || {
                crate::thumbs::large(&path).map(|image| image.width.min(image.height) > 0)
            })
            .await;
            match made {
                Ok(Ok(true)) => *shown.entry(kind).or_default() += 1,
                Ok(Err(e)) => failed.push(format!("{}: {e}", file.name)),
                _ => failed.push(file.name.clone()),
            }
        }
        let count = |kind| shown.get(kind).copied().unwrap_or(0);
        if !failed.is_empty() {
            Outcome::Fails(format!("bez obrazu: {}", failed.join("; ")))
        } else if shown.is_empty() {
            Outcome::Skipped("wśród nowych ujęć nie ma HEIC ani PNG".to_owned())
        } else {
            Outcome::Works(format!("HEIC: {}, PNG: {}", count("heic"), count("png")))
        }
    }

    /// 7: the summary of the import has no gate and says that nothing is
    /// deleted from an iPhone.
    fn no_gate(&self) -> Outcome {
        let summary = &self.imp().summary_page;
        let text = summary.phone_text();
        let gate = summary.gate_card().is_visible();
        match (text, gate) {
            (Some(text), false) => Outcome::Works(format!("bez bramki: „{text}”")),
            (text, gate) => Outcome::Fails(format!("bramka widoczna: {gate}, zdanie: {text:?}")),
        }
    }

    /// 8: each file of the import uploaded, as the database says; the script
    /// asks the server for the sums.
    pub(super) async fn uploaded(&self) -> Outcome {
        if var("HARVEST_TOUR_IMMICH").is_none() {
            return Outcome::Skipped("brak serwera próby".to_owned());
        }
        let done = until(UPLOADED, || {
            let states = self.uploads();
            !states.is_empty() && states.iter().all(|state| state == "done")
        })
        .await;
        let states = self.uploads();
        if done {
            let files = counted(states.len(), ["plik", "pliki", "plików"]);
            Outcome::Works(format!("wysłane: {files}"))
        } else {
            Outcome::Fails(format!("stany wysyłki po 5 min: {states:?}"))
        }
    }

    /// 10: “Eject” takes the phone off the list and unmounts both its entries
    /// in afc, its files and the documents of its apps (D99); the sandbox
    /// may not unmount them, and only lets go of the phone (D101).
    async fn phone_ejected(&self, source: &Source) -> Outcome {
        let Some(udid) = source.phone.clone() else {
            return Outcome::Fails("źródło nie jest telefonem".to_owned());
        };
        self.window.show_source_at(&source.path);
        self.activate("win.eject");
        let afc_left = || -> Vec<String> {
            (gio::VolumeMonitor::get().mounts().iter())
                .map(|mount| mount.root().uri().to_string())
                .filter(|address| address.starts_with("afc://"))
                .filter(|address| {
                    phone::udid_of_address(address).is_some_and(|u| u.eq_ignore_ascii_case(&udid))
                })
                .collect()
        };
        let unlisted = until(WAIT, || {
            !(self.imp().sources.borrow().iter()).any(|e| e.source.is_phone())
        })
        .await;
        // The documents are unmounted after the files.
        until(5_000, || afc_left().is_empty()).await;
        let left: Vec<&str> = (afc_left().iter())
            .map(|address| {
                if phone::udid_of_files(address).is_some() {
                    "pliki"
                } else {
                    "dokumenty aplikacji"
                }
            })
            .collect();
        let left = left.join(", ");
        if !unlisted {
            Outcome::Fails(format!(
                "telefon został na liście: {}",
                self.toast_texts().join("; ")
            ))
        } else if left.is_empty() {
            Outcome::Works("pliki i dokumenty aplikacji odmontowane".to_owned())
        } else if crate::portal::in_flatpak() {
            Outcome::Works(format!(
                "telefon zdjęty z listy, można go odłączyć; zamontowane zostają: {left} \
                 (piaskownica nie może odmontować, D101)"
            ))
        } else {
            Outcome::Fails(format!("zostały zamontowane: {left}"))
        }
    }
}

/// `path` of the phone as the script names it: from the root of its files.
fn relative(source: &Source, path: &Path) -> String {
    let inside = path.strip_prefix(&source.path).unwrap_or(path);
    inside.to_string_lossy().into_owned()
}

/// 3: every file read is in `DCIM`, none in a hidden folder (D95).
fn only_dcim(source: &Source, shots: &[Shot]) -> Outcome {
    let dcim = source.path.join("DCIM");
    let files: Vec<&Path> = (shots.iter())
        .flat_map(|shot| {
            std::iter::once(&shot.main)
                .chain(&shot.raw)
                .chain(&shot.live)
        })
        .map(|file| file.path.as_path())
        .collect();
    let outside = files.iter().find(|path| {
        path.strip_prefix(&dcim).map_or(true, |inside| {
            inside
                .iter()
                .any(|part| part.as_encoded_bytes().starts_with(b"."))
        })
    });
    match outside {
        None => Outcome::Works(format!(
            "{} plików, wszystkie w DCIM, bez ukrytych",
            files.len()
        )),
        Some(path) => Outcome::Fails(format!("plik spoza DCIM: {}", relative(source, path))),
    }
}

/// `file` has the extension `kind`, in any case.
fn is_a(file: &MediaFile, kind: &str) -> bool {
    (file.path.extension()).is_some_and(|ext| ext.eq_ignore_ascii_case(kind))
}

/// The shots the trial imports: Live Photos first, a few without a date, of
/// HEIC and of PNG, then the others in their order, up to [`SHOTS_AT_MOST`] new ones.
fn shots_of_the_trial(shots: &[Shot]) -> Vec<usize> {
    let new: Vec<usize> = (0..shots.len()).filter(|&i| !shots[i].imported()).collect();
    let live = (new.iter().copied()).filter(|&i| shots[i].live.is_some());
    let mut chosen: Vec<usize> = live.take(LIVE_AT_MOST).collect();
    let wanted: [&dyn Fn(&MediaFile) -> bool; 3] = [
        &|file| file.key.is_none(),
        &|file| is_a(file, "heic"),
        &|file| is_a(file, "png"),
    ];
    for wanted in wanted {
        let some = (new.iter().copied()).filter(|&i| wanted(&shots[i].main));
        for i in some.take(OF_EACH) {
            if !chosen.contains(&i) {
                chosen.push(i);
            }
        }
    }
    for i in new {
        if chosen.len() == SHOTS_AT_MOST {
            break;
        }
        if !chosen.contains(&i) {
            chosen.push(i);
        }
    }
    chosen.sort_unstable();
    chosen
}

/// 5: the video of each Live Photo imported has the name of its photo with
/// its own extension (D97).
fn live_named(
    source: &Source,
    shots: &[Shot],
    chosen: &[usize],
    records: &[FileRecord],
) -> Outcome {
    let target = |path: &Path| {
        let from = relative(source, path);
        (records.iter())
            .find(|record| relative(source, Path::new(&record.source_path)) == from)
            .map(|record| std::path::PathBuf::from(&record.target_path))
    };
    let pairs: Vec<(&Path, &Path)> = (chosen.iter())
        .filter_map(|&i| {
            Some((
                shots[i].main.path.as_path(),
                shots[i].live.as_ref()?.path.as_path(),
            ))
        })
        .collect();
    if pairs.is_empty() {
        return Outcome::Skipped("wśród zaimportowanych nie ma Live Photo".to_owned());
    }
    let apart: Vec<String> = (pairs.iter())
        .filter(|(photo, video)| match (target(photo), target(video)) {
            (Some(photo), Some(video)) => photo.with_extension("") != video.with_extension(""),
            _ => true,
        })
        .map(|(photo, _)| relative(source, photo))
        .collect();
    if apart.is_empty() {
        Outcome::Works(format!("{} par: film ma nazwę zdjęcia", pairs.len()))
    } else {
        Outcome::Fails(format!(
            "film z inną nazwą niż zdjęcie: {}",
            apart.join(", ")
        ))
    }
}
