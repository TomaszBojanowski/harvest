// SPDX-License-Identifier: GPL-3.0-or-later

//! “Abandon the Rest” of the Log (D111): an import that stopped, with its
//! card taken out, is ended after a question; what a crash left of a file
//! under way goes, and the copies and the files of others stay. At the end
//! of the run of `rename_import.rs`.

use std::fs;

use super::*;
use crate::sources::Source;
use crate::volumes;

impl Tour {
    pub(super) async fn abandon_from_log(&self, card: &Source) {
        let folder = self.imported_into(card, "abandoned").await;
        self.stop_an_import().await;
        let stopped = self
            .window
            .with_database(|db| {
                let id = db.latest_import().ok().flatten()?;
                let files = db.files(id).ok()?;
                let left = files.iter().find(|f| f.state == FileState::Pending)?;
                let copied = files.iter().find(|f| f.state == FileState::Verified)?;
                let destination = self.window.destination();
                Some((
                    destination
                        .join(&left.target_path)
                        .with_file_name(format!(".harvest-{id}-{}.part", left.position)),
                    destination.join(&copied.target_path),
                ))
            })
            .flatten();
        let Some((own, copied)) = stopped else {
            self.check(false, "an import stopped with files left");
            return;
        };
        let other = own.with_file_name(".harvest-999999-0.part");
        let written = fs::write(&own, b"cut off").and(fs::write(&other, b"of another"));
        if let Some(mount) = card.mount().cloned() {
            self.window.volume_event(volumes::Event::Removed(mount));
        }
        self.open_latest().await;
        self.survey("the details of a stopped import without its card", || {
            let mut targets =
                self.current_targets(&[Target::JournalAbandon, Target::DeleteFromCard]);
            targets.retain(|t| {
                *t != Target::EjectInSidebar && *t != Target::Source(card.name.clone())
            });
            targets
        })
        .await;
        let button = self.imp().journal_summary.imp().abandon_button.get();
        let state = || self.import_states().first().copied();
        button.activate();
        let cancelled = self.answer("cancel").await;
        self.check(
            written.is_ok()
                && cancelled
                && state() == Some(ImportState::Interrupted)
                && own.exists(),
            "\"Cancel\" leaves a stopped import as it is",
        );
        button.activate();
        self.answer("abandon").await;
        self.expect(
            "\"Abandon the Rest\" ends the import, and takes only its own temporary file",
            || {
                let there = [&own, &other, &copied].map(|path| path.exists());
                (state(), there, button.is_visible())
            },
            |found| *found == (Some(ImportState::Finished), [false, true, true], false),
        )
        .await;
        let _ = fs::remove_dir_all(&folder);
    }
}
