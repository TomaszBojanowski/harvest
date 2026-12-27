// SPDX-License-Identifier: GPL-3.0-or-later

//! The trial of the upload to a real Immich server
//! (`build-aux/proba-immich.sh`, `HARVEST_DEBUG_TOUR=immich-trial`), as the
//! trial on a card: the window imports a few of the smallest shots of the
//! card `HARVEST_TOUR_CARD`, a RAW+JPG pair among them, with the metadata
//! template and the stacks as the settings of the trial have them, and
//! uploads them to `HARVEST_TOUR_IMMICH`. It tells what it did in lines
//! `harvest: trial:`; what the server has of it the script asks the server
//! itself (`build-aux/proba-immich.py`).
//!
//! In a start of its own, `immich-trash`, the card is a dummy in memory with
//! three pictures of the script, and the files are deleted from it only once
//! the server has them: with one in the trash of the server nothing may go,
//! and after it is restored all three. The script moves that one and looks
//! at the card on its own, each time the window asks for it.
//!
//! The key comes once through the pipe `HARVEST_TRIAL_KEY` and stays in
//! memory (`HARVEST_DEBUG_KEYRING`): it is in no file and in no line.

use super::card_trial::{Outcome, begin, report};
use super::*;
use crate::immich::{Address, ApiKey, Client};
use crate::scan::Kind;
use crate::shots::Shot;

/// How long the import and the upload of the trial may take.
const TAKES: u64 = 300_000;
/// How many photos without a RAW file go with the pair.
const ALONE: usize = 2;

impl Tour {
    pub(super) async fn immich_trial(&self) {
        self.window_shown().await;
        begin("1");
        let connected = self.connected_in_trial().await;
        let goes_on = matches!(connected, Outcome::Works(_));
        report("1", connected);
        if goes_on {
            begin("2");
            let imported = self.imported_in_trial().await;
            let goes_on = matches!(imported, Outcome::Works(_));
            report("2", imported);
            if goes_on {
                begin("3");
                report("3", self.uploaded().await);
                // The stack is made after the files went.
                until(WAIT, || {
                    let status = self.imp().uploading.status.borrow();
                    *status == crate::ui::upload_group::Status::Idle
                })
                .await;
            }
        }
        eprintln!("harvest: trial done");
        self.finish();
    }

    /// 8 to 10, with the dummy card.
    pub(super) async fn immich_trash(&self) {
        self.window_shown().await;
        begin("8");
        let uploaded = match self.connected_in_trial().await {
            Outcome::Works(_) => self.pictures_uploaded().await,
            other => other,
        };
        let goes_on = matches!(uploaded, Outcome::Works(_));
        report("8", uploaded);
        if goes_on {
            begin("9");
            report("9", self.kept_with_one_in_the_trash().await);
            begin("10");
            report("10", self.deleted_once_restored().await);
        }
        eprintln!("harvest: trial done");
        self.finish();
    }

    /// 8: the pictures of the dummy card imported and uploaded.
    async fn pictures_uploaded(&self) -> Outcome {
        let shown = until(WAIT, || {
            self.page() == "files" && self.window.shown_list().is_some()
        })
        .await;
        self.activate("win.select-all");
        if !(shown && self.import_selected().await) {
            return Outcome::Fails("import nie kończy się podsumowaniem".to_owned());
        }
        self.uploaded().await
    }

    /// The button that deletes from the card, once it can be clicked or not,
    /// as `ready`.
    async fn deletion_ready(&self, ready: bool) -> bool {
        until(2 * WAIT, || {
            let (delete, _) = self.imp().summary_page.gate_card().buttons();
            !self.window.deletion_is_running() && delete.is_sensitive() == ready
        })
        .await
    }

    /// 9: one of the files is in the trash of the server.
    async fn kept_with_one_in_the_trash(&self) -> Outcome {
        let asked = self.let_script_look("kosz").await
            && self.deletion_ready(true).await
            && self.delete("delete").await;
        let refused = self.deletion_ready(false).await;
        let looked = self.let_script_look("po-probie").await;
        let gate = self.imp().summary_page.gate_card().texts().join("; ");
        if asked && refused && looked {
            Outcome::Works(gate)
        } else {
            Outcome::Fails(format!(
                "próba usunięcia: {asked}, odmowa: {refused}, „{gate}”"
            ))
        }
    }

    /// 10: restored, it is found by “Upload Now”, and the files can go.
    async fn deleted_once_restored(&self) -> Outcome {
        let restored = self.let_script_look("przywroc").await;
        let group = self.imp().summary_page.imp().upload_group.get();
        group.imp().upload_button.activate();
        let deleted = self.deletion_ready(true).await && self.delete("delete").await;
        let gone = until(2 * WAIT, || {
            !self.window.deletion_is_running() && self.window.background_work().is_empty()
        })
        .await;
        let looked = self.let_script_look("po-usunieciu").await;
        let gate = self.imp().summary_page.gate_card().texts().join("; ");
        if restored && deleted && gone && looked {
            Outcome::Works(gate)
        } else {
            Outcome::Fails(format!(
                "przywrócone: {restored}, usunięte: {deleted}, „{gate}”"
            ))
        }
    }

    /// 1: the server takes the key, which may upload and make a stack, as
    /// “Check Connection” asks.
    async fn connected_in_trial(&self) -> Outcome {
        let server = var("HARVEST_TOUR_IMMICH").unwrap_or_default();
        let pipe = var("HARVEST_TRIAL_KEY").unwrap_or_default();
        let read = gio::spawn_blocking(move || std::fs::read_to_string(pipe)).await;
        let text = match read {
            Ok(Ok(text)) => text,
            _ => return Outcome::Fails("nie ma klucza od skryptu".to_owned()),
        };
        let (Ok(address), Some(key)) = (Address::parse(&server), ApiKey::new(&text)) else {
            return Outcome::Fails(
                "Harvest nie przyjmuje tego adresu (http tylko w sieci lokalnej) albo klucza"
                    .to_owned(),
            );
        };
        self.set_server(&server, &text).await;
        let checked = gio::spawn_blocking(move || Client::new(address, key).check(false, true));
        match checked.await {
            Ok(Ok(found)) => Outcome::Works(format!("Immich {}", found.version)),
            Ok(Err(error)) => Outcome::Fails(error.to_string()),
            Err(_) => Outcome::Fails("sprawdzenie połączenia przerwane".to_owned()),
        }
    }

    /// 2: the shots imported with their sidecars, every copy verified.
    async fn imported_in_trial(&self) -> Outcome {
        let card = self.card.clone().unwrap_or_default();
        let shown = until(TAKES, || {
            self.page() == "files" && self.title() == card && self.window.shown_list().is_some()
        })
        .await;
        let Some(list) = self.window.shown_list().filter(|_| shown) else {
            return Outcome::Fails("okno nie pokazuje karty".to_owned());
        };
        until(TAKES, || self.window.background_work().is_empty()).await;
        let chosen = shots_of_the_trial(list.shots());
        if chosen.is_empty() {
            return Outcome::Fails("na karcie nie ma zdjęć".to_owned());
        }
        if !(self.select_only(&chosen).await && self.import_selected().await) {
            return Outcome::Fails("import nie kończy się podsumowaniem".to_owned());
        }
        let records = self.latest_files();
        let verified = (records.iter())
            .filter(|r| matches!(r.state, FileState::Verified | FileState::Uploaded))
            .count();
        let text = format!("zweryfikowane kopie: {verified} z {}", records.len());
        if verified == records.len() {
            Outcome::Works(text)
        } else {
            Outcome::Fails(text)
        }
    }
}

/// The smallest RAW+JPG pair and the smallest photos alone.
pub(super) fn shots_of_the_trial(shots: &[Shot]) -> Vec<usize> {
    let mut photos: Vec<usize> = (0..shots.len())
        .filter(|&i| shots[i].main.kind == Kind::Photo && shots[i].live.is_none())
        .collect();
    photos.sort_by_key(|&i| shots[i].files().map(|file| file.size).sum::<u64>());
    let (pairs, alone): (Vec<usize>, Vec<usize>) =
        photos.into_iter().partition(|&i| shots[i].raw.is_some());
    let mut chosen: Vec<usize> = pairs.into_iter().take(1).collect();
    chosen.extend(alone.into_iter().take(ALONE));
    chosen.sort_unstable();
    chosen
}
