// SPDX-License-Identifier: GPL-3.0-or-later

//! Debug builds only: `HARVEST_DEBUG_TOUR=1` walks through the window as a
//! user would (PLAN.md §8). On each screen it finds every element that can
//! be clicked and fails on one it has no expectation for, and on an
//! expected one that is missing. It clicks the sources, "Choose Folder…"
//! and the destination in the sidebar, the button that shows the sidebar
//! in a narrow window, the main menu and its items, the views and the
//! button of the empty state, and checks what each one opens; it clicks
//! and drags across tiles, cancels a drag, clicks the check box of a
//! session, selects none and all, keeps a selection over "Refresh", and
//! goes through the tiles with the keys of the list and out with Tab; it
//! opens the import panel, goes through its presets, a pattern that cannot
//! work and the list of tokens, and keeps it open across the width where
//! it moves to the bottom; each view fits in the window at every size
//! (`tour/sizes.rs`); it imports the card into a temporary folder,
//! checks the copies, asks before closing, stops an import half way and
//! finishes it, and asks about a card whose contents changed;
//! it changes the settings of the preferences (`tour/preferences.rs`) and
//! connects to an Immich server of the tests (`tour/immich.rs`); it deletes
//! the files of an import from the card (`tour/deleting.rs`) and puts the
//! card in again (`tour/inserting.rs`); it removes
//! the folder with the menu of the sidebar and closes the window last. It
//! prints a line for each check and "harvest: tour done" when all of them
//! passed.
//!
//! The tiles are clicked and dragged through the code the gesture of the
//! mouse runs (`selecting.rs`): GTK takes no pointer events from the app.
//!
//! `tests/tour.sh` runs it on an invisible X server, with the test card of
//! `tests/fixtures/karta` mounted as `HARVEST_TOUR_CARD` and the same
//! folder added by `HARVEST_DEBUG_FOLDERS`, or with neither. On a large card
//! made of copies of the test card, mounted alone, it scrolls through the
//! list and drags across it instead (`scrolling`).
//!
//! `HARVEST_DEBUG_TOUR=stress` with `HARVEST_TOUR_FOLDERS=ROOT` runs a
//! test of load instead (`build-aux/obciazenie.sh`): the folders in ROOT
//! are added one by one, and each is removed from the list 0–300 ms after
//! its shots show, while the thumbnail threads work on them. With
//! `stress-import` it imports the large card instead, stopping and resuming
//! at random moments until each import is done, and compares the copies.
//! With `stress-disk` it looks through ROOT while the files in it change at
//! random and the card is imported, then compares the photos on disk with
//! the files. With `stress-upload` it uploads the large card while it is
//! imported again and ROOT is looked through, then asks the server for
//! every copy. With `stress-delete` it imports and uploads the image of a
//! card and deletes the files from it, stopped at random moments, while ROOT
//! is looked through. With `stress-rename` it renames 2000 files made of the
//! large card in its cache, and undoes it, while they are looked through
//! (`tour/renaming.rs`). `rename-trial` renames, undoes and renames again
//! the copy of a real folder that `HARVEST_DEBUG_RENAME` opens
//! (`build-aux/proba-zmiany-nazw.sh --auto`). With `two-cards` a second
//! card comes during an import or a deletion from the first and waits for
//! its turn (D77, `tour/queue.rs`), or stays in the sidebar without the
//! import by itself (D74, `tour/inserting.rs`);
//! with `rename-close` the window is closed during a rename and the rename
//! stopped (D75, `tour/renaming.rs`).

mod abandoning;
mod card_trial;
mod clock;
mod deleting;
mod hiding;
mod immich;
mod immich_trial;
mod inserting;
mod large;
mod no_access;
mod phone;
mod phone_trial;
mod preferences;
mod queue;
mod rename_import;
mod renaming;
mod sizes;

use std::cell::Cell;
use std::sync::atomic::Ordering;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};

use super::HarvestWindow;
use super::bar::selected_files;
use super::content::tile_content;
use super::job::slow;
use super::keyboard::bound_tiles;
use super::rows::{self, ROW_MARGIN};
use super::shot_list::{self, session_header};
use super::sidebar::{choose_destination_title, choose_folder_title};
use crate::application::debug::var;
use crate::config::app_name;
use crate::dates::LocalTime;
use crate::db::{DiskFile, FileRecord, FileState, ImportState};
use crate::import::Comparison;
use crate::on_disk::{self, OnDisk};
use crate::session_names::NameUsed;
use crate::ui::import_panel::ImportPanel;
use crate::ui::import_summary::ImportSummary;
use crate::ui::preview::Preview;
use crate::ui::thumbnails::after_next_frame;
use crate::ui::tile::{self, Tile};

/// The shots of the test card: a photo, a RAW+JPG pair, a video and a
/// photo without EXIF.
const SHOTS: usize = 4;
/// Its sessions: a morning of three shots, and the photo without EXIF at
/// the time of its file, the time of the copy.
const SESSIONS: usize = 2;
const RAW_BADGE: &str = "RAW+JPG";
const VIDEO_BADGE: &str = "\u{25B6} 0:0";
/// How long a change of the window takes to show: its layout and drawing.
const SETTLE: u64 = 150;
/// The longest wait for what the tour is about to check to show, in
/// milliseconds: room for a slow computer, such as a busy runner of CI.
const WAIT: u64 = 30_000;
/// How much later than the rows the headers show in the test of the
/// header of the first session, in milliseconds.
const HEADER_DELAY: u32 = 1_000;
/// The most room above the header of the first session at the start of
/// the list: 16 px of the page and 6 of the header on the mockup.
const FIRST_GAP: f32 = 22.0;
/// The folders the test of load adds and removes.
const STRESS_REMOVALS: usize = 50;
/// The longest wait before a folder is removed, in milliseconds.
const STRESS_WAIT: u64 = 300;
/// The imports of the large card in a run of the test of load.
const STRESS_IMPORTS: usize = 4;
/// The passes over changing files in a run of the test of load.
const STRESS_PASSES: u64 = 3;
/// The longest wait between two changes of the files, in milliseconds.
const STRESS_CHANGE: u64 = 8;
/// The most stops and resumes an import of it may take.
const STRESS_STOPS: usize = 200;

/// What can be clicked in the window.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    /// The link to the list of the tokens of a pattern, wherever a pattern
    /// is shown.
    TokensLink,
    /// A card or a folder in the sidebar, by its name.
    Source(String),
    /// "Choose Folder…" in the header bar of the sidebar.
    ChooseFolder,
    /// The destination in the sidebar.
    Destination,
    /// "Choose Folder…" of the empty state.
    EmptyChooseFolder,
    /// The button of the main menu.
    MainMenu,
    /// A view of the view switcher, by its title.
    View(String),
    /// The button that shows the hidden sidebar.
    ShowSidebar,
    /// The close button of the window.
    Close,
    /// A tile: a click toggles its shot.
    Tile,
    /// The check box of a session.
    SessionCheck,
    /// The button of the bar with the menu of “Select All”, “Select Only
    /// New”, “Select None” and “Hide Already Imported”.
    SelectionMenu,
    /// “Show” of the page of a card with nothing new.
    ShowImported,
    /// The button of the bar that opens the import panel.
    Import,
    /// The close button and “Cancel” of the import panel.
    ClosePanel,
    /// “Change…” of the destination in the import panel.
    ChangeDestination,
    /// A preset of the pattern, and a saved pattern in the import panel.
    Preset,
    SavedChoice,
    /// The field of the pattern.
    PatternEntry,
    /// The metadata template in the import panel and its “Edit the
    /// Template”; the template and its fields in the preferences.
    Template,
    EditTemplate,
    TemplateFields,
    /// A session name used lately.
    RecentName,
    /// “Start Import”.
    StartImport,
    /// “Cancel” on the screen of progress.
    StopImport,
    /// “Done” on the summary.
    CloseSummary,
    /// “Finish the Import” on the summary of a stopped import.
    ResumeImport,
    /// An import in the list of the Log.
    JournalRow,
    /// “Back” in the header bar on the details of an import in the Log.
    JournalBack,
    /// “Finish” in the row of a stopped import.
    JournalFinish,
    /// “Finish” or “Try 1 File Again” on the details of an import.
    JournalGoOn,
    /// “Abandon the Rest” there, of an import whose card is not there (D111).
    JournalAbandon,
    /// “Open in Files” there.
    JournalOpen,
    /// The search of the preferences, and a page of them, by its title.
    PreferencesSearch,
    PreferencesPage(String),
    /// The break between sessions in the preferences, and “Import RAW”.
    SessionBreak,
    /// The field of the clock of a camera in the preferences (D79).
    ClockShift,
    ImportRaw,
    /// The patterns of the photos and the videos there.
    PhotoPattern,
    VideoPattern,
    /// A saved pattern, its “Remove”, and “Add Current Pattern”.
    SavedPattern,
    RemovePattern,
    SavePattern,
    /// The next number of the counter and its digits.
    NextNumber,
    CounterDigits,
    /// The address of the Immich server, its key, “Check Connection” and
    /// “Disconnect”.
    ServerAddress,
    ApiKey,
    CheckConnection,
    Disconnect,
    /// “Upload Automatically After an Import”.
    AutoUpload,
    /// The name of the album.
    AlbumName,
    /// “Try Again” of the files that are not in their album.
    AlbumAgain,
    /// “Stack RAW+JPG Pairs”, and “Try Again” of those that are not stacked.
    StackPairs,
    StackAgain,
    /// “Upload to Immich” in the import panel.
    UploadSwitch,
    /// “Upload Now” and “Open Preferences” of the uploads of an import, and
    /// “Upload 5 Files to Immich” of an older one.
    UploadNow,
    UploadPreferences,
    UploadAll,
    /// “Delete 5 Files From the Card”, and “Cancel” while they are.
    DeleteFromCard,
    StopDeleting,
    /// “Eject the Card” in the import panel and in the preferences.
    EjectSwitch,
    /// The other switches of the page “Card” of the preferences.
    AfterUpload,
    AutoImport,
    /// “Notify When the Window Is Not in Front” there, on “General”.
    Notify,
    /// The button of a card in the sidebar, and “Eject Card” on the summary.
    EjectInSidebar,
    /// On the Rename view: “Choose Folder…” of its empty state, and
    /// “Change…” of its folder.
    RenameChooseFolder,
    RenameChange,
    RenameSubfolders,
    /// A toggle of the kinds of files.
    RenameKinds,
    RenamePreset,
    RenamePattern,
    /// “Arrange Folders Too”.
    RenameArrange,
    RenameMore,
    /// The check box of a row, and the button of its notes.
    RenameCheck,
    RenameNote,
    RenameRun,
    RenameStop,
    /// The button of the bar that shows the panel in a narrow window.
    RenamePanel,
    /// “Show All” of the banner over the rows of one note.
    RenameShowAll,
    /// On “More Options”: back, the counting, a button of a number, the
    /// fields of “Find and Replace”, “Regular Expression” and “Remove Empty
    /// Folders”.
    RenameBack,
    RenameCounting,
    RenameSpin,
    RenameFind,
    RenameRegex,
    RenameRemoveEmpty,
    /// “Undo Last Rename” in the header bar.
    UndoRename,
    /// On the details of a rename in the Log: “Undo Rename” and “Open in
    /// Files”.
    RenamedUndo,
    RenamedOpen,
    /// “Undo” of the toast after a rename, and the button that closes it.
    ToastUndo,
    ToastDismiss,
    /// “Show” of the toast of an import that made way for a card (D77).
    ToastShow,
    /// “Import” of the banner of a card that was in before the start (D77).
    BannerImport,
    /// The check box of a shot shown large (D83).
    LargeCheck,
    EjectCard,
    /// “Open in Files” on the summary.
    OpenCopies,
}

impl HarvestWindow {
    /// Starts the tour when `HARVEST_DEBUG_TOUR` is set: the test of load
    /// when it is `stress`.
    pub(crate) fn start_tour(&self) {
        let Some(mode) = var("HARVEST_DEBUG_TOUR") else {
            return;
        };
        // Pages and the sidebar change at once, without animations.
        if let Some(settings) = gtk::Settings::default() {
            settings.set_gtk_enable_animations(false);
        }
        let folder = var("HARVEST_DEBUG_FOLDERS").and_then(|folders| {
            let first = folders.split(':').next()?.to_owned();
            let name = std::path::Path::new(&first).file_name()?;
            Some(name.to_string_lossy().into_owned())
        });
        let Some(app) = self.application() else {
            return;
        };
        let card = var("HARVEST_TOUR_CARD");
        let second = var("HARVEST_TOUR_SECOND_CARD").filter(|name| !name.is_empty());
        let tour = Tour {
            // The app stays while the window closes at the end of the tour.
            _hold: app.hold(),
            window: self.clone(),
            trace: FocusTrace::start(self, card.as_deref().map(card_path)),
            card,
            second,
            folder,
            failed: Cell::new(0),
            choosers: Cell::new(0),
        };
        glib::spawn_future_local(async move {
            match mode.as_str() {
                "stress" => tour.stress().await,
                "stress-import" => tour.stress_import().await,
                "stress-disk" => tour.stress_disk().await,
                "stress-upload" => tour.stress_upload().await,
                "stress-delete" => tour.stress_delete().await,
                "stress-rename" => tour.stress_rename().await,
                "rename-trial" => tour.rename_trial().await,
                "two-cards" => tour.two_cards().await,
                "rename-close" => tour.rename_close().await,
                "rename-import" => tour.rename_import().await,
                "card-trial" => tour.card_trial().await,
                "immich-trial" => tour.immich_trial().await,
                "immich-trash" => tour.immich_trash().await,
                "phone" => tour.phone().await,
                "phone-trial" => tour.phone_trial().await,
                _ => tour.run().await,
            }
        });
    }
}

struct Tour {
    _hold: gio::ApplicationHoldGuard,
    window: HarvestWindow,
    /// The name of the test card, when it is mounted.
    card: Option<String>,
    /// The name of the second test card, in the run with two cards.
    second: Option<String>,
    /// The name of the folder added at start.
    folder: Option<String>,
    failed: Cell<u32>,
    /// The folder choosers the portal was asked for.
    choosers: Cell<usize>,
    trace: FocusTrace,
}

/// Where the test card named `card` is mounted.
fn card_path(card: &str) -> std::path::PathBuf {
    std::path::Path::new("/run/media")
        .join(glib::user_name())
        .join(card)
}

/// What happened to the focus lately, written out when a check of the
/// focus fails: who had it, the mounts the volume monitor told of, and the
/// pages of the Log, each with the milliseconds since the tour began. What
/// the volume monitor tells is written out at once too, and the test card
/// taken away by the system, which no one does in the tour, is kept for a
/// check.
struct FocusTrace {
    started: std::time::Instant,
    lines: std::rc::Rc<std::cell::RefCell<std::collections::VecDeque<String>>>,
    /// The test card taken away by the system: when, and how.
    lost: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
}

impl FocusTrace {
    /// The lines kept.
    const LINES: usize = 60;

    fn start(window: &HarvestWindow, card: Option<std::path::PathBuf>) -> Self {
        let started = std::time::Instant::now();
        let lines = std::rc::Rc::new(std::cell::RefCell::new(std::collections::VecDeque::new()));
        let note = {
            let lines = lines.clone();
            move |text: String| {
                let mut lines = lines.borrow_mut();
                if lines.len() == Self::LINES {
                    lines.pop_front();
                }
                lines.push_back(format!("{:>7} ms {text}", started.elapsed().as_millis()));
            }
        };
        let told = note.clone();
        window.connect_focus_widget_notify(move |window| {
            told(format!("focus: {}", focus_place(window)));
        });
        let told = note.clone();
        window
            .imp()
            .journal_view
            .connect_visible_page_notify(move |view| {
                told(format!("Log page: {:?}", view.visible_page_tag()));
            });
        for tag in ["details", "rename"] {
            let Some(page) = window.imp().journal_view.find_page(tag) else {
                continue;
            };
            let told = note.clone();
            let weak = window.downgrade();
            page.connect_shown(move |page| {
                let buttons: Vec<String> = find_all::<gtk::Button>(page.upcast_ref())
                    .iter()
                    .filter(|b| b.is_visible())
                    .map(|b| {
                        format!(
                            "{:?} mapped={} sensitive={} focusable={}",
                            b.label().map(|l| l.to_string()).unwrap_or_default(),
                            b.is_mapped(),
                            b.is_sensitive(),
                            b.is_focusable()
                        )
                    })
                    .collect();
                let focus = weak.upgrade().map(|w| focus_place(&w)).unwrap_or_default();
                told(format!(
                    "{tag} shown: page mapped={} sensitive={}, focus {focus}, buttons {buttons:?}",
                    page.is_mapped(),
                    page.is_sensitive()
                ));
            });
            let told = note.clone();
            page.connect_hidden(move |_| told(format!("{tag} hidden")));
        }
        // What the volume monitor tells: in the trace, and at once.
        let volume = move |text: String| {
            eprintln!(
                "harvest: tour: volume: {} ms {text}",
                started.elapsed().as_millis()
            );
            note(text);
        };
        let lost = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let monitor = gio::VolumeMonitor::get();
        let mount = |mount: &gio::Mount| format!("{} {:?}", mount.name(), mount.root().path());
        let told = volume.clone();
        monitor.connect_mount_added(move |_, m| told(format!("mount added: {}", mount(m))));
        let told = volume.clone();
        let taken = lost.clone();
        monitor.connect_mount_removed(move |_, m| {
            let text = format!("mount removed: {}", mount(m));
            if card.is_some() && m.root().path() == card {
                taken
                    .borrow_mut()
                    .push(format!("{} ms {text}", started.elapsed().as_millis()));
            }
            told(text);
        });
        let told = volume.clone();
        monitor.connect_mount_changed(move |_, m| told(format!("mount changed: {}", mount(m))));
        let told = volume.clone();
        monitor.connect_volume_added(move |_, v| told(format!("volume added: {}", v.name())));
        let told = volume.clone();
        monitor.connect_volume_removed(move |_, v| told(format!("volume removed: {}", v.name())));
        let told = volume.clone();
        monitor.connect_drive_connected(move |_, d| told(format!("drive connected: {}", d.name())));
        monitor.connect_drive_disconnected(move |_, d| {
            volume(format!("drive disconnected: {}", d.name()));
        });
        Self {
            started,
            lines,
            lost,
        }
    }

    /// The last line of the trace.
    fn last(&self) -> Option<String> {
        self.lines.borrow().back().cloned()
    }

    fn print(&self) {
        eprintln!(
            "harvest: tour: the focus lately, {} ms after the start:",
            self.started.elapsed().as_millis()
        );
        for line in self.lines.borrow().iter() {
            eprintln!("harvest: tour:   {line}");
        }
    }
}

/// The widget with the focus, its label or action, and where it is: on a
/// page of the Log, or outside it.
fn focus_place(window: &HarvestWindow) -> String {
    let Some(focus) = RootExt::focus(window) else {
        return "nowhere".to_owned();
    };
    let view = &window.imp().journal_view;
    let page = ["imports", "details", "rename"]
        .into_iter()
        .find(|tag| view.find_page(tag).is_some_and(|p| focus.is_ancestor(&p)))
        .unwrap_or("outside the Log");
    let button = focus.downcast_ref::<gtk::Button>();
    format!(
        "{} {:?} {:?}, {page}",
        focus.type_().name(),
        button.and_then(|b| b.label()).map(|l| l.to_string()),
        button.and_then(|b| b.action_name()).map(|a| a.to_string()),
    )
}

impl Tour {
    async fn run(&self) {
        self.window_shown().await;
        self.sees_only_the_test_card("at the start").await;
        self.expect(
            "the window has its width",
            || self.window.width(),
            |w| *w > 0,
        )
        .await;
        let narrow = self.window.imp().split_view.is_collapsed();
        eprintln!(
            "harvest: tour: {} px wide, {}",
            self.window.width(),
            if narrow { "narrow" } else { "wide" }
        );
        // Told only where the tour looks for it.
        let quiet = self.window.settings().set_boolean("notify", false);
        self.check(quiet.is_ok(), "nothing is notified of");
        self.start().await;
        let large = self
            .window
            .shown_list()
            .is_some_and(|l| l.shots().len() > SHOTS);
        if large {
            self.scrolling().await;
        } else if self.card.is_some() || self.folder.is_some() {
            self.files().await;
            self.recognized_again().await;
            self.hiding().await;
            self.selection().await;
            self.import_panel().await;
            self.importing().await;
            self.go_on_from_log().await;
            self.clock().await;
            self.keyboard().await;
            self.large().await;
            if crate::portal::in_flatpak() {
                self.pictures_of_a_phone().await;
            }
            self.menu().await;
            self.sources().await;
            self.deleting().await;
            self.inserting().await;
            self.remove_folder().await;
            self.sessions_of_another_year().await;
        } else {
            self.menu().await;
            self.empty().await;
            self.choosers().await;
        }
        self.sizes().await;
        self.views().await;
        self.close().await;
    }

    /// Each mnemonic shown under `root`, Alt with a letter, belongs to one
    /// label.
    fn check_mnemonics(&self, place: &str, root: &gtk::Widget) {
        let clashes = mnemonic_clashes(root);
        self.check(
            clashes.is_empty(),
            &format!("each key of {place} takes one button: {clashes:?}"),
        );
    }

    fn check(&self, ok: bool, what: &str) {
        if ok {
            eprintln!("harvest: tour: ok: {what}");
        } else {
            self.failed.set(self.failed.get() + 1);
            eprintln!("harvest: tour: FAILED: {what}");
        }
    }

    /// Waits until nothing goes on in the background any more: no task on
    /// another thread, and nothing it does then on the main loop, so that
    /// `next` does not meet work half done (debug builds name that work,
    /// HarvestWindow::background_work). After WAIT a check fails, naming
    /// what still went on.
    async fn background_over(&self, next: &str) {
        if !until(WAIT, || self.window.background_work().is_empty()).await {
            self.check(
                false,
                &format!(
                    "the work in the background is over before {next}: still {:?}",
                    self.window.background_work()
                ),
            );
        }
    }

    /// Checks `what` once `done` holds for what `seen` reads off the window,
    /// which may take frames or the end of work in the background: asks every
    /// 50 ms for up to WAIT ms. When it never holds, the check fails with what
    /// was seen last.
    async fn expect<T: std::fmt::Debug>(
        &self,
        what: &str,
        seen: impl Fn() -> T,
        done: impl Fn(&T) -> bool,
    ) -> bool {
        let last = std::cell::RefCell::new(None);
        let ok = until(WAIT, || {
            let now = seen();
            let ok = done(&now);
            last.replace(Some(now));
            ok
        })
        .await;
        let last = last
            .into_inner()
            .map(|l| format!("{l:?}"))
            .unwrap_or_default();
        if ok {
            self.check(true, &format!("{what}: {last}"));
        } else {
            let seconds = WAIT / 1_000;
            self.check(
                false,
                &format!("{what}: not within {seconds} s; seen: {last}"),
            );
        }
        ok
    }

    fn imp(&self) -> &super::imp::HarvestWindow {
        self.window.imp()
    }

    fn title(&self) -> String {
        self.imp().window_title.title().to_string()
    }

    /// The window is on screen, which every mode of the tour waits for.
    async fn window_shown(&self) {
        let mapped = until(WAIT, || self.window.is_mapped()).await;
        self.check(mapped, "the window is shown");
    }

    /// The title stands in the middle of the header bar: in a narrow window,
    /// and on the details of an import or a rename in the Log. Elsewhere the
    /// view switcher does (D80).
    fn shows_title(&self) -> bool {
        let imp = self.imp();
        let page = imp.journal_view.visible_page_tag();
        let details = imp.view_stack.visible_child_name().as_deref() == Some("log")
            && matches!(page.as_deref(), Some("details" | "rename"));
        self.window.width() <= 600 || details
    }

    /// Checks that the title of the window shows whole, once its labels are
    /// drawn with it: not cut by an ellipsis. Where the view switcher stands
    /// in its place, the name of each view shows whole, and no title.
    async fn title_is_whole(&self) -> bool {
        if !self.shows_title() {
            let imp = self.imp();
            let mut views = self.view_titles();
            views.sort();
            let seen = || {
                let mut labels: Vec<(String, bool)> =
                    find_all::<gtk::Label>(imp.view_switcher.upcast_ref())
                        .iter()
                        .filter(|l| l.is_mapped() && l.width() > 0)
                        .map(|l| (l.text().to_string(), l.layout().is_ellipsized()))
                        .collect();
                labels.sort();
                (labels, imp.window_title.is_mapped())
            };
            return self
                .expect(
                    "the names of the views are whole in the place of the title",
                    seen,
                    |(labels, title)| {
                        labels.iter().map(|(text, _)| text).eq(&views)
                            && labels.iter().all(|(_, cut)| !cut)
                            && !title
                    },
                )
                .await;
        }
        let labels = || -> Vec<(String, bool)> {
            find_all::<gtk::Label>(self.imp().window_title.upcast_ref())
                .iter()
                .filter(|l| !l.label().is_empty() && l.width() > 0)
                .map(|l| (l.label().to_string(), l.layout().is_ellipsized()))
                .collect()
        };
        let title = self.title();
        self.expect("the title of the window is whole", labels, |l| {
            l.iter().any(|(t, _)| *t == title) && l.iter().all(|(_, cut)| !cut)
        })
        .await
    }

    fn page(&self) -> String {
        self.imp()
            .source_stack
            .visible_child_name()
            .map(|n| n.to_string())
            .unwrap_or_default()
    }

    /// The source shown at start: the folder, added before the cards are
    /// found, or the card, or the empty state.
    async fn start(&self) {
        let expected = self.folder.clone().or_else(|| self.card.clone());
        let ok = until(WAIT, || match &expected {
            Some(name) => self.title() == *name && self.page() == "files",
            None => self.page() == "empty",
        })
        .await;
        self.check(
            ok,
            &format!(
                "at start the window shows {}",
                expected.as_deref().unwrap_or("the empty state")
            ),
        );
        if let Some(card) = &self.card {
            let listed = until(WAIT, || self.sidebar_titles().contains(card)).await;
            self.check(listed, &format!("the card {card} is in the sidebar"));
        }
    }

    /// The tiles of the source shown, under the headers of its sessions:
    /// one for each shot, each with its thumbnail, the RAW+JPG pair and the
    /// video with their badges, the photo without EXIF with the time of its
    /// file.
    async fn files(&self) {
        let section = self.imp().cards_section.title();
        let names = section
            .as_deref()
            .is_some_and(|t| t == "Cards" || t == "Karty");
        self.check(
            names,
            &format!("without a phone, the cards are named: {section:?}"),
        );
        let list = self.imp().shot_list.upcast_ref::<gtk::Widget>();
        let titles = || -> Vec<Vec<String>> {
            find_all::<adw::WrapBox>(list)
                .iter()
                .map(|h| texts(h.upcast_ref()))
                .collect()
        };
        self.expect(&format!("{SESSIONS} session headers"), titles, |t| {
            t.len() == SESSIONS && t.iter().all(|t| !t.is_empty())
        })
        .await;
        let tiles = || find_all::<Tile>(list);
        let shown = until(WAIT, || tiles().len() == SHOTS).await;
        self.check(shown, &format!("{SHOTS} tiles: {}", tiles().len()));
        let loaded = until(WAIT, || tiles().iter().all(Tile::has_texture)).await;
        self.check(loaded, "every tile has its thumbnail");
        // The labels of a tile count once it is drawn.
        let labels =
            || -> Vec<String> { tiles().iter().flat_map(|t| texts(t.upcast_ref())).collect() };
        self.expect(&format!("a tile says {RAW_BADGE}"), labels, |l| {
            l.iter().any(|t| t == RAW_BADGE)
        })
        .await;
        self.expect(&format!("a tile says {VIDEO_BADGE}…"), labels, |l| {
            l.iter().any(|t| t.starts_with(VIDEO_BADGE))
        })
        .await;
        self.expect("one tile has the time of its file (~)", labels, |l| {
            l.iter().filter(|t| t.starts_with('~')).count() == 1
        })
        .await;
    }

    /// The time, the badge, the mark and the check box of each tile are
    /// apart, on a video imported already too (D83).
    async fn marks_apart(&self) {
        let seen = || -> Vec<(bool, Vec<String>)> {
            (self.ordered_tiles().iter())
                .map(|tile| {
                    let over: Vec<_> = (tile.over_the_picture().iter())
                        .filter(|w| w.is_mapped())
                        .filter_map(|w| {
                            let at = w.compute_bounds(tile)?;
                            // A check box has a margin of its own around
                            // the circle that is drawn.
                            let round = if w.is::<gtk::CheckButton>() { 5.0 } else { 0.0 };
                            Some(at.inset_r(round, round))
                        })
                        .collect();
                    let mut together = Vec::new();
                    for (i, one) in over.iter().enumerate() {
                        for other in &over[i + 1..] {
                            if one.intersection(other).is_some() {
                                together.push(format!("{one:?} {other:?}"));
                            }
                        }
                    }
                    (over.len() == 4, together)
                })
                .collect()
        };
        self.expect(
            "what is over the picture of each tile is apart, and one has all four",
            seen,
            |tiles| tiles.iter().any(|(all, _)| *all) && tiles.iter().all(|(_, t)| t.is_empty()),
        )
        .await;
    }

    /// In a window of 800 px the header of a session is one line (D83).
    async fn headers_in_a_line(&self) {
        let (width, height) = self.window.default_size();
        if self.window.width() < 1000 {
            return;
        }
        self.window.set_default_size(800, height);
        let list = self.imp().shot_list.upcast_ref::<gtk::Widget>();
        self.expect(
            "the headers of the sessions are one line each at 800 px",
            || -> (bool, Vec<Vec<(String, f32)>>) {
                let headers = find_all::<adw::WrapBox>(list);
                let lines = (headers.iter())
                    .map(|header| {
                        (find_all::<gtk::Label>(header.upcast_ref()).iter())
                            .filter(|label| label.is_mapped())
                            .filter_map(|label| {
                                let at = label.compute_bounds(header)?;
                                let middle = at.y() + at.height() / 2.0;
                                Some((label.label().to_string(), middle))
                            })
                            .collect()
                    })
                    .collect();
                (self.imp().split_view.is_collapsed(), lines)
            },
            |(narrow, headers)| {
                *narrow
                    && !headers.is_empty()
                    && (headers.iter()).all(|labels| {
                        labels.len() > 1
                            && labels.iter().all(|(_, y)| (y - labels[0].1).abs() < 4.0)
                    })
            },
        )
        .await;
        self.window.set_default_size(width, height);
        until(WAIT, || !self.imp().split_view.is_collapsed()).await;
    }

    /// Photos of the source copied to the pictures folder are found when the
    /// photos on disk are looked through again, and the shots recognized
    /// again (D46): marked always; selected as at first while nothing in the
    /// selection was changed, otherwise as they were. The copies go away
    /// again, and with them the marks.
    async fn recognized_again(&self) {
        let Some(list) = self.window.shown_list() else {
            self.check(false, "the shots are shown");
            return;
        };
        let pictures = glib::home_dir().join("Pictures");
        // Photos and videos with a key and no RAW file.
        let alone: Vec<usize> = list
            .shots()
            .iter()
            .enumerate()
            .filter(|(_, s)| s.main.key.is_some() && s.raw.is_none())
            .map(|(i, _)| i)
            .collect();
        let [first, second, ..] = alone[..] else {
            self.check(false, &format!("two shots with a key alone: {alone:?}"));
            return;
        };
        let copy = |shot: usize| {
            let file = &list.shots()[shot].main.path;
            let copy = pictures.join(file.file_name().unwrap_or_default());
            std::fs::copy(file, &copy).map(|_| copy)
        };
        let imported = || -> String {
            self.window
                .shown_list()
                .map(|l| {
                    l.shots()
                        .iter()
                        .map(|s| if s.imported() { 'i' } else { '.' })
                        .collect()
                })
                .unwrap_or_default()
        };
        let with = |marks: &[usize], mark: char, other: char| -> String {
            (0..SHOTS)
                .map(|i| if marks.contains(&i) { mark } else { other })
                .collect()
        };
        let pass = || self.window.look_through_again(vec![pictures.clone()]);

        let Ok(first_copy) = copy(first) else {
            self.check(false, "a photo is copied to the pictures folder");
            return;
        };
        let _ = pass().recv().await;
        self.expect(
            "found on disk, a shot is imported and cleared",
            || (imported(), self.selected()),
            |(i, s)| *i == with(&[first], 'i', '.') && *s == with(&[first], '.', 'x'),
        )
        .await;

        // A change of the selection elsewhere: the second shot stays selected
        // once it is found on disk.
        let Some(other) = (0..SHOTS).find(|i| ![first, second].contains(i)) else {
            return;
        };
        self.click_tile(other).await;
        let changed: String = with(&[first], '.', 'x')
            .chars()
            .enumerate()
            .map(|(i, c)| match (i == other, c) {
                (true, 'x') => '.',
                (true, _) => 'x',
                (false, c) => c,
            })
            .collect();
        self.expect(
            "a click on a tile toggles it",
            || self.selected(),
            |s| *s == changed,
        )
        .await;
        let Ok(second_copy) = copy(second) else {
            self.check(false, "a second photo is copied to the pictures folder");
            return;
        };
        let _ = pass().recv().await;
        self.expect(
            "after a change of the selection a shot found on disk is only marked",
            || (imported(), self.selected()),
            |(i, s)| *i == with(&[first, second], 'i', '.') && *s == changed,
        )
        .await;

        let removed = std::fs::remove_file(&first_copy).and(std::fs::remove_file(&second_copy));
        let _ = pass().recv().await;
        self.expect(
            "copies gone from the disk take the marks with them",
            || (removed.is_ok(), imported(), self.selected()),
            |(r, i, s)| *r && *i == ".".repeat(SHOTS) && *s == changed,
        )
        .await;

        // Over while the card is still read, which looked for its shots on
        // disk before: they are recognized once it has been.
        let Ok(first_copy) = copy(first) else {
            return;
        };
        let key = list.shots()[first].main.key.clone();
        let found = self.scan_again_with_found(&first_copy, key);
        self.expect(
            "a shot found on disk while its card is read is imported",
            || (found, imported()),
            |(f, i)| *f && *i == with(&[first], 'i', '.'),
        )
        .await;
        let removed = std::fs::remove_file(&first_copy).is_ok();
        let _ = pass().recv().await;
        self.expect(
            "that copy gone takes its mark with it",
            || (removed, imported()),
            |(r, i)| *r && *i == ".".repeat(SHOTS),
        )
        .await;

        // Ended during an import, it is applied after it: here of the first
        // shot alone, with the second found on disk meanwhile.
        self.activate("win.select-none");
        self.click_tile(first).await;
        let key = list.shots()[second].main.key.clone();
        let Ok(second_copy) = copy(second) else {
            return;
        };
        hold();
        self.start_import("date").await;
        let found = self.note_on_disk(&second_copy, key);
        self.window.recognize_again();
        pause(100).await;
        let waits = self.window.import_is_running() && imported() == ".".repeat(SHOTS);
        go_on();
        until(WAIT, || self.page() == "summary").await;
        self.leave_summary().await;
        self.expect(
            "recognizing that ended during an import is applied after it",
            || (found, waits, imported(), self.selected()),
            |(f, w, i, s)| {
                *f && *w && *i == with(&[first, second], 'i', '.') && *s == ".".repeat(SHOTS)
            },
        )
        .await;
        let copied = self.latest_files();
        for file in &copied {
            let _ = std::fs::remove_file(self.window.destination().join(&file.target_path));
        }
        let _ = std::fs::remove_file(&second_copy);
        let _ = pass().recv().await;
        let gone = until(WAIT, || imported() == ".".repeat(SHOTS)).await;
        self.check(gone, "the copies of that import are gone again");
        self.activate("win.select-all");
    }

    /// Reads the card shown again, and once its thread is through, but
    /// before the window hears of that, writes `copy` down as found on disk
    /// with `key` and tells the window that the photos on disk were looked
    /// through.
    fn scan_again_with_found(&self, copy: &std::path::Path, key: Option<String>) -> bool {
        let current = self.imp().current.borrow().clone();
        let index = (self.imp().sources.borrow().iter())
            .position(|entry| Some(&entry.item) == current.as_ref());
        let (Some(index), Some(list)) = (index, self.window.shown_list()) else {
            return false;
        };
        self.window.start_scan(index, Some(list));
        // The main loop stands still meanwhile.
        std::thread::sleep(Duration::from_millis(700));
        let written = self.note_on_disk(copy, key);
        self.window.recognize_again();
        written
    }

    /// Writes `copy` down as a photo found on disk with `key`.
    fn note_on_disk(&self, copy: &std::path::Path, key: Option<String>) -> bool {
        let Ok(meta) = std::fs::metadata(copy) else {
            return false;
        };
        self.window
            .with_database(|db| {
                db.put_on_disk(&[DiskFile {
                    path: copy.display().to_string(),
                    size: meta.len(),
                    mtime_ns: on_disk::mtime_ns(&meta),
                    key,
                    sha1: None,
                }])
            })
            .is_some_and(|put| put.is_ok())
    }

    /// The tiles on screen, in the order of their shots.
    fn ordered_tiles(&self) -> Vec<Tile> {
        let mut tiles = find_all::<Tile>(self.imp().shot_list.upcast_ref());
        tiles.sort_by_key(|t| t.shot());
        tiles
    }

    /// The middle of the `n`-th tile on screen, in the coordinates of the
    /// list view.
    fn tile_point(&self, n: usize) -> Option<(f64, f64)> {
        let tile = self
            .ordered_tiles()
            .into_iter()
            .nth(n)
            .filter(|t| t.width() > 0 && t.height() > 0)?;
        let middle =
            gtk::graphene::Point::new(tile.width() as f32 / 2.0, tile.height() as f32 / 2.0);
        let point = tile.compute_point(&*self.imp().shot_list, &middle)?;
        Some((f64::from(point.x()), f64::from(point.y())))
    }

    /// A click on the `n`-th tile on screen, once it is there: a press and
    /// a release.
    async fn click_tile(&self, n: usize) {
        let what = format!("tile {n} is on screen");
        self.expect(&what, || self.tile_point(n), Option::is_some)
            .await;
        let Some((x, y)) = self.tile_point(n) else {
            return;
        };
        let pressed = self.window.drag_begin(x, y);
        self.window.drag_end();
        self.check(pressed, &format!("tile {n} takes a click"));
    }

    /// Which of the tiles on screen are selected, as `x` and `.`.
    fn selected(&self) -> String {
        self.ordered_tiles()
            .iter()
            .map(|t| if t.is_selected() { 'x' } else { '.' })
            .collect()
    }

    /// The check boxes of the sessions on screen, in order.
    fn session_checks(&self) -> Vec<gtk::CheckButton> {
        find_all::<gtk::CheckButton>(self.imp().shot_list.upcast_ref())
            .into_iter()
            .filter(|c| c.action_name().as_deref() == Some("win.toggle-session"))
            .collect()
    }

    /// The first session's check box: `x` all, `-` some, `.` none.
    fn first_session(&self) -> char {
        match self.session_checks().first() {
            Some(c) if c.is_inconsistent() => '-',
            Some(c) if c.is_active() => 'x',
            Some(_) => '.',
            None => '?',
        }
    }

    fn activate(&self, action: &str) {
        if let Err(e) = WidgetExt::activate_action(&self.window, action, None) {
            self.check(false, &format!("{action}: {e}"));
        }
    }

    /// Selecting with the mouse (D30): a click toggles a tile, a drag
    /// across three tiles gives them the state of the first, Esc cancels a
    /// drag, the check box of a session selects all its shots, Ctrl+Shift+A
    /// clears and Ctrl+A selects all. The first session of the test card
    /// has three shots, in one row.
    async fn selection(&self) {
        let all = "x".repeat(SHOTS);
        let none = ".".repeat(SHOTS);
        self.expect(
            "all shots are selected at first",
            || self.selected(),
            |s| *s == all,
        )
        .await;
        self.click_tile(0).await;
        self.expect(
            "a click clears the first tile and its session is mixed",
            || (self.selected(), self.first_session()),
            |(s, f)| s.starts_with(".xx") && *f == '-',
        )
        .await;
        self.click_tile(0).await;
        self.expect(
            "a second click selects it again",
            || self.selected(),
            |s| *s == all,
        )
        .await;

        let points = || -> Vec<(f64, f64)> { (0..3).filter_map(|n| self.tile_point(n)).collect() };
        self.expect("three tiles are on screen", points, |p| p.len() == 3)
            .await;
        if let [a, b, c] = points()[..] {
            self.window.drag_begin(a.0, a.1);
            self.window.drag_to(b.0, b.1);
            self.window.drag_to(c.0, c.1);
            self.window.drag_end();
            self.expect(
                "a drag across three tiles clears them",
                || (self.selected(), self.first_session()),
                |(s, f)| s.starts_with("...") && *f == '.',
            )
            .await;
            self.window.drag_begin(a.0, a.1);
            self.window.drag_to(c.0, c.1);
            let during = self.selected();
            let cancelled = self.window.drag_cancel();
            self.expect(
                "Esc cancels a drag",
                || (during.clone(), cancelled, self.selected()),
                |(d, c, a)| d.starts_with("xxx") && *c && a.starts_with("..."),
            )
            .await;
        }

        self.expect(
            "a session has a check box",
            || self.session_checks().len(),
            |n| *n > 0,
        )
        .await;
        if let Some(check) = self.session_checks().first() {
            check.activate();
            self.expect(
                "the check box of a session selects its shots",
                || (self.selected(), self.first_session()),
                |(s, f)| *s == all && *f == 'x',
            )
            .await;
        }
        self.activate("win.select-none");
        self.expect(
            "Ctrl+Shift+A clears all shots",
            || self.selected(),
            |s| *s == none,
        )
        .await;
        self.window.show_view("log");
        self.activate("win.select-all");
        self.window.show_view("import");
        self.expect(
            "Ctrl+A leaves the shots as they are while the Log is shown",
            || self.selected(),
            |s| *s == none,
        )
        .await;
        self.activate("win.select-all");
        self.expect(
            "Ctrl+A selects all shots",
            || self.selected(),
            |s| *s == all,
        )
        .await;
        self.drag_beyond_the_tiles().await;
        self.bar().await;
    }

    /// Where a drag reaches off the tiles (D30), in a list shorter than the
    /// window, without a frame in between: past the bottom edge the last
    /// shot, past the top edge at the start of the list the first, over
    /// the header of the second session the last shot before it. Shift and
    /// a press give the range from the shot toggled last, and a move after
    /// it is no drag. From all selected to all selected.
    async fn drag_beyond_the_tiles(&self) {
        let all = "x".repeat(SHOTS);
        self.activate("win.select-all");
        self.expect("all shots are selected", || self.selected(), |s| *s == all)
            .await;
        let list = &self.imp().shot_list;
        let header = || {
            let header = session_header(list.upcast_ref(), 1)?;
            let middle = gtk::graphene::Point::new(
                header.width() as f32 / 2.0,
                header.height() as f32 / 2.0,
            );
            let point = header.compute_point(&**list, &middle)?;
            Some((f64::from(point.x()), f64::from(point.y())))
        };
        let points = || {
            (
                self.tile_point(0),
                self.tile_point(2),
                self.tile_point(SHOTS - 1),
                header(),
            )
        };
        self.expect(
            "the tiles and the header of the second session are on screen",
            points,
            |(a, c, d, h)| a.is_some() && c.is_some() && d.is_some() && h.is_some(),
        )
        .await;
        let (Some(a), Some(c), Some(d), Some(h)) = points() else {
            return;
        };
        let height = f64::from(list.height());
        let mut seen = Vec::new();
        self.window.drag_begin(a.0, a.1);
        self.window.drag_to(a.0, height + 40.0);
        seen.push(self.selected());
        self.window.drag_end();
        self.window.drag_begin(d.0, d.1);
        self.window.drag_to(d.0, -40.0);
        seen.push(self.selected());
        self.window.drag_end();
        self.window.drag_begin(a.0, a.1);
        self.window.drag_to(h.0, h.1);
        seen.push(self.selected());
        self.window.drag_end();
        self.check(
            seen == ["....", "xxxx", "...x"],
            &format!(
                "a drag past the bottom edge reaches the last shot, past the top \
                 edge the first, over a header the last before it: {seen:?}"
            ),
        );
        self.activate("win.select-all");
        self.click_tile(0).await;
        let extended = self.window.extend_at(c.0, c.1);
        self.window.drag_to(a.0, height + 40.0);
        self.expect(
            "Shift and a press give the range from the shot toggled last, a move \
             after it nothing more",
            || (extended, self.selected()),
            |(e, s)| *e && s == "...x",
        )
        .await;
        self.window.drag_end();
        self.activate("win.select-all");
    }

    /// The bar: shown with the shots, it counts the selected files as the
    /// selection changes; its buttons select all and none.
    async fn bar(&self) {
        let imp = self.imp();
        self.expect(
            "the bar shows with the shots",
            || imp.selection_bar.is_visible(),
            |shown| *shown,
        )
        .await;
        let found = self
            .survey("the Import view with the bar", || self.import_targets(&[]))
            .await;
        let button = |target: Target| {
            found
                .iter()
                .find(|(t, _)| *t == target)
                .map(|(_, w)| w.clone())
        };
        let matches = || Some(self.window.bar_label()) == self.window.expected_bar_label();
        self.expect(
            "the bar counts the files",
            || (self.window.bar_label(), self.window.expected_bar_label()),
            |(label, expected)| Some(label) == expected.as_ref(),
        )
        .await;
        // One button with the menu, with its name beside the icon in a window
        // wider than 600 sp.
        let menu = button(Target::SelectionMenu)
            .and_then(|w| w.parent())
            .and_downcast::<gtk::MenuButton>();
        if let Some(menu) = &menu {
            let actions = menu
                .popover()
                .and_downcast::<gtk::PopoverMenu>()
                .and_then(|p| p.menu_model())
                .map(|m| menu_actions(&m))
                .unwrap_or_default();
            let name = menu.tooltip_text().unwrap_or_default();
            let shown = menu.child().map(|c| texts(&c)).unwrap_or_default();
            let wide = self.window.width() > 600;
            self.check(
                matches!(name.as_str(), "Selection" | "Zaznaczenie")
                    && if wide {
                        shown == [name.as_str()]
                    } else {
                        shown.is_empty()
                    }
                    && actions
                        == [
                            "win.select-all",
                            "win.select-new",
                            "win.select-none",
                            "win.hide-imported",
                        ],
                &format!("the menu of the bar: {shown:?}, tooltip {name:?}, actions {actions:?}"),
            );
            let keys = |action: &str| -> Vec<_> {
                self.window
                    .application()
                    .map(|app| app.accels_for_action(action))
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|accel| gtk::accelerator_parse(accel.as_str()))
                    .collect()
            };
            let control = gtk::gdk::ModifierType::CONTROL_MASK;
            let shift = gtk::gdk::ModifierType::SHIFT_MASK;
            self.check(
                keys("win.select-all") == [(gtk::gdk::Key::a, control)]
                    && keys("win.select-none") == [(gtk::gdk::Key::a, control | shift)],
                "the items of the menu of the bar show Ctrl+A and Ctrl+Shift+A",
            );
        }
        self.activate("win.select-none");
        let cleared = until(WAIT, || self.selected() == ".".repeat(SHOTS)).await;
        self.check(
            cleared && matches(),
            &format!(
                "\"Select None\" clears all and the bar says so: {}",
                self.window.bar_label()
            ),
        );
        self.activate("win.select-all");
        let selected = until(WAIT, || self.selected() == "x".repeat(SHOTS)).await;
        self.check(
            selected && matches(),
            &format!(
                "\"Select All\" selects all and the bar says so: {}",
                self.window.bar_label()
            ),
        );
    }

    /// In a name, Ctrl+A and Ctrl+Shift+A are the field's own: they select
    /// its text, not the shots.
    fn name_keeps_its_keys(&self, row: &(impl IsA<gtk::Widget> + IsA<gtk::Editable>)) {
        let field = find_all::<gtk::Text>(row.upcast_ref()).into_iter().next();
        let before = self.selected();
        let focused = field.as_ref().is_some_and(|f| f.grab_focus());
        WidgetExt::activate_action(&self.window, "win.select-all", None).ok();
        let all = self.selected();
        let whole = field.as_ref().and_then(|f| f.selection_bounds());
        WidgetExt::activate_action(&self.window, "win.select-none", None).ok();
        let none = self.selected();
        let left = field.as_ref().and_then(|f| f.selection_bounds());
        let length = i32::try_from(row.text().chars().count()).unwrap_or(0);
        self.check(
            focused
                && all == before
                && none == before
                && whole == Some((0, length))
                && left.is_none(),
            &format!(
                "Ctrl+A and Ctrl+Shift+A in a name select its text, not the shots: \
                 {before} {all} {none} {whole:?} {left:?}"
            ),
        );
        RootExt::set_focus(&self.window, None::<&gtk::Widget>);
    }

    /// The eject button of the card in the sidebar, among `found`, is named
    /// by the card; a narrow window hides the sidebar.
    fn eject_named(&self, found: &[(Target, gtk::Widget)]) {
        let Some(card) = &self.card else {
            return;
        };
        let ejects: Vec<_> = (found.iter())
            .filter(|(t, _)| *t == Target::EjectInSidebar)
            .collect();
        let labels = [format!("Eject {card}"), format!("Wysuń {card}")];
        let named = (ejects.iter()).all(|(_, w)| {
            (labels.iter()).any(|label| accessible_is(w, gtk::AccessibleProperty::Label, label))
        });
        self.check(
            named && (ejects.len() == 1 || self.window.width() < 600),
            &format!(
                "the eject button of a card is named by the card: {}",
                ejects.len()
            ),
        );
    }

    /// With a pattern that cannot work, a screen reader hears why “Start
    /// Import” cannot be clicked.
    fn start_says_why(&self, panel: &ImportPanel) {
        let start = panel.start_button();
        let why = crate::ui::import_panel::NotYet::Pattern.text();
        self.check(
            !start.is_sensitive()
                && accessible_is(&start, gtk::AccessibleProperty::Description, &why),
            "a screen reader hears why \"Start Import\" cannot be clicked",
        );
    }

    /// Escape closes the sheet of a narrow window as the sheet itself does
    /// it, not by the action of the panel; the focus goes back to a shot,
    /// and the panel opens again for what follows.
    async fn escape_from_the_sheet(&self) {
        self.imp().import_sheet.set_open(false);
        self.expect(
            "after Escape the focus goes back to a shot",
            || RootExt::focus(&self.window).map(|f| f.type_().name()),
            |f| f.as_deref() == Some("HarvestTile"),
        )
        .await;
        self.activate("win.import");
        let panel = self.window.import_panel();
        self.expect(
            "and the panel opens again with the focus",
            || RootExt::focus(&self.window).is_some_and(|f| f.is_ancestor(panel)),
            |inside| *inside,
        )
        .await;
    }

    /// The import panel: the button of the bar opens it with the selected
    /// files and the path of the first one. Each preset gives its pattern
    /// and path, a session name goes into the path, a pattern that cannot
    /// work says why and is not saved, and the link shows the tokens. Both
    /// close buttons close it; it stays open across the width where it moves
    /// from the side to the bottom.
    async fn import_panel(&self) {
        let found = self
            .survey("the Import view", || self.import_targets(&[]))
            .await;
        self.eject_named(&found);
        let Some((_, button)) = found.iter().find(|(t, _)| *t == Target::Import) else {
            return;
        };
        let label = button
            .downcast_ref::<gtk::Button>()
            .and_then(|b| b.label())
            .unwrap_or_default();
        let narrow = self.window.width() < 600;
        self.check(
            if narrow {
                matches!(label.as_str(), "Import…" | "Importuj…")
            } else {
                matches!(label.as_str(), "Import 5 Files" | "Importuj 5 plików")
            },
            &format!("the button of the bar says what it imports: {label}"),
        );
        button.activate();
        self.check(
            until(WAIT, || self.window.import_is_open()).await,
            "the button of the bar opens the import panel",
        );
        let panel = self.window.import_panel();
        if narrow {
            self.expect(
                "in a narrow window the import panel takes the focus, so Escape closes it",
                || RootExt::focus(&self.window).map(|f| (f.type_().name(), f.is_ancestor(panel))),
                |f| f.is_some_and(|(_, inside)| inside),
            )
            .await;
            self.escape_from_the_sheet().await;
        }
        let found = self
            .survey("the import panel", || self.import_targets(&[]))
            .await;
        self.check_mnemonics("the import panel", panel.upcast_ref());
        let inner = panel.imp();
        let title = inner.title.title();
        self.check(
            matches!(title.as_str(), "Import of 5 Files" | "Import 5 plików"),
            &format!("the panel names the files: {title}"),
        );
        self.check(
            inner.start_button.is_sensitive(),
            "\"Start Import\" can be clicked with a valid pattern",
        );

        let presets = inner.presets.toggles();
        let labels: Vec<String> = (0..presets.n_items())
            .filter_map(|i| presets.item(i).and_downcast::<adw::Toggle>())
            .filter_map(|t| t.label().map(|l| l.to_string()))
            .collect();
        self.check(
            labels == ["Date", "Session", "Counter", "Custom"]
                || labels == ["Data", "Sesja", "Licznik", "Własny"],
            &format!("the presets have the same names at every width: {labels:?}"),
        );
        if narrow {
            let bar = &self.imp().selection_label;
            self.check(
                !bar.wraps() && bar.label().matches(" · ").count() == 1,
                &format!("a narrow bar has one line, files and size: {}", bar.label()),
            );
        }

        let first = "P1000003.MP4";
        let previews = [
            ("session", "2026/2026-10-25/P1000003.MP4".to_owned()),
            ("counter", "2026/2026-10-25/2026-10-25_0001.MP4".to_owned()),
            ("date", format!("2026/2026-10-25/{first}")),
        ];
        for (preset, path) in &previews {
            inner.presets.set_active_name(Some(preset));
            let text = panel.preview_text();
            self.check(
                panel.pattern_is_valid() && text.contains(path.as_str()),
                &format!("the preset {preset} gives {path}: {text}"),
            );
        }
        inner.presets.set_active_name(Some("session"));
        self.check(
            !inner.start_button.is_sensitive(),
            "\"Start Import\" waits for the names a pattern needs",
        );
        let name_row = inner.session_rows.borrow().first().map(|r| r.entry.clone());
        if let Some(row) = &name_row {
            row.set_text("Hel: plaża");
            let text = panel.preview_text();
            self.check(
                text.contains("2026/2026-10-25 Hel_ plaża/P1000003.MP4"),
                &format!("the name of the session goes into the path, cleaned: {text}"),
            );
            self.name_keeps_its_keys(row);
        } else {
            self.check(false, "the panel has a row for a session");
        }

        let settings = self.window.settings();
        let saved = settings.string("path-pattern");
        inner.pattern_row.set_text("{nope}{ext}");
        let text = panel.preview_text();
        self.check(
            !panel.pattern_is_valid()
                && text.contains("{nope}")
                && inner.presets.active_name().as_deref() == Some("custom")
                && settings.string("path-pattern") == saved,
            &format!("a pattern that cannot work says why and is not saved: {text}"),
        );
        self.start_says_why(panel);
        inner.presets.set_active_name(Some("date"));
        self.check(
            panel.pattern_is_valid() && settings.string("path-pattern") == crate::pattern::DEFAULT,
            "a preset brings back a valid pattern, and it is saved",
        );

        self.tokens_of(&inner.preview_row.imp().tokens_label).await;
        self.saved_choices().await;

        self.fits_at_every_size("import with its panel").await;
        self.crosses_the_width().await;
        self.title_of_the_panel().await;

        let closers: Vec<_> = found
            .iter()
            .filter(|(t, _)| *t == Target::ClosePanel)
            .map(|(_, w)| w.clone())
            .collect();
        self.check(
            closers.len() == 2,
            "the panel has two buttons that close it",
        );
        for closer in &closers {
            closer.activate();
            self.check(
                until(WAIT, || !self.window.import_is_open()).await,
                "the button closes the panel",
            );
            self.activate("win.import");
            self.check(
                until(WAIT, || self.window.import_is_open()).await,
                "Ctrl+I opens the panel",
            );
        }
        if let Some(row) = &name_row {
            self.check(
                row.text() == "Hel: plaża",
                "the name of the session stays when the panel closes",
            );
            row.set_text("");
        }
        self.close_by_keyboard(&closers).await;
    }

    /// Closed from the keyboard by one of `closers`, the import panel gives
    /// the focus back to a shot.
    async fn close_by_keyboard(&self, closers: &[gtk::Widget]) {
        if let Some(closer) = closers.iter().find(|c| c.is_mapped()) {
            closer.grab_focus();
            closer.activate();
        }
        self.check(
            until(WAIT, || !self.window.import_is_open()).await,
            "the panel is closed again",
        );
        self.expect(
            "and the focus goes back to a shot",
            || RootExt::focus(&self.window).map(|f| f.type_().name()),
            |f| f.as_deref() == Some("HarvestTile"),
        )
        .await;
    }

    /// Opens the panel and starts an import with the preset `preset`.
    async fn start_import(&self, preset: &str) {
        self.activate("win.import");
        let panel = self.window.import_panel();
        // A button takes an activation only once it is on screen.
        let start = &panel.imp().start_button;
        self.expect(
            "the import panel opens, ready to start",
            || {
                (
                    self.window.import_is_open(),
                    start.is_mapped(),
                    start.is_sensitive(),
                )
            },
            |(open, shown, ready)| *open && *shown && *ready,
        )
        .await;
        panel.imp().presets.set_active_name(Some(preset));
        panel.imp().start_button.activate();
        // Without a delay it may be over before the next look.
        let shown = until(WAIT, || {
            matches!(self.page().as_str(), "progress" | "summary")
        })
        .await;
        self.check(shown, "\"Start Import\" shows the screen of the import");
        // A screen shown for the first time has its size at the next frame:
        // before it, what is on it cannot be clicked.
        next_frame(&self.window).await;
        self.check(
            !self.window.import_is_open(),
            "the panel closes when the import starts",
        );
    }

    /// Waits for the summary and leaves it for the shots.
    async fn leave_summary(&self) {
        let shown = until(WAIT, || self.page() == "summary").await;
        self.check(shown, "the import ends with its summary");
        let done = self.imp().summary_page.done_button();
        done.activate();
        let list = &self.imp().shot_list;
        self.expect(
            "\"Done\" goes back to the shots",
            || (self.page(), list.is_mapped()),
            |(page, shown)| page == "files" && *shown,
        )
        .await;
        self.expect(
            "and the focus to a shot",
            || RootExt::focus(&self.window).map(|f| f.type_().name()),
            |f| f.as_deref() == Some("HarvestTile"),
        )
        .await;
    }

    /// After an import its shots are imported already and cleared, at once,
    /// without a scan of the card (D46): each tile has the mark and is gray,
    /// a screen reader hears the hint of its tooltip, and the header of each
    /// session says all of it was imported. Selected, a tile has its colors
    /// again and keeps the mark.
    async fn marked_after_import(&self) {
        let list = self.imp().shot_list.upcast_ref::<gtk::Widget>();
        let tiles = || {
            find_all::<Tile>(list)
                .iter()
                .map(Tile::shown)
                .collect::<Vec<_>>()
        };
        let heard = |t: &tile::TileShown| {
            let hint = t.tooltip.as_deref().and_then(|t| t.lines().last());
            hint.is_some_and(|h| t.accessible.ends_with(&format!(", {h}")))
        };
        self.expect(
            "the tiles of the import have the mark, are gray and say the hint",
            || {
                tiles()
                    .iter()
                    .map(|t| (t.marked, t.gray, heard(t), t.accessible.clone()))
                    .collect::<Vec<_>>()
            },
            |t| {
                t.len() == SHOTS
                    && t.iter()
                        .all(|(marked, gray, heard, _)| *marked && *gray && *heard)
            },
        )
        .await;
        let said = || -> Vec<bool> {
            find_all::<adw::WrapBox>(list)
                .iter()
                .map(|h| {
                    find_all::<gtk::Label>(h.upcast_ref())
                        .iter()
                        .any(|l| l.has_css_class("success"))
                })
                .collect()
        };
        self.expect(
            "the header of each session says it was imported already",
            said,
            |s| s.len() == SESSIONS && s.iter().all(|said| *said),
        )
        .await;
        self.activate("win.select-all");
        self.expect(
            "selected, a tile imported already has its colors and the mark",
            || {
                tiles()
                    .iter()
                    .map(|t| (t.marked, t.gray))
                    .collect::<Vec<_>>()
            },
            |t| t.len() == SHOTS && t.iter().all(|(marked, gray)| *marked && !gray),
        )
        .await;
        self.activate("win.select-new");
        let only_new = until(WAIT, || {
            self.selected() == ".".repeat(SHOTS) && tiles().iter().all(|t| t.gray)
        })
        .await;
        self.check(
            only_new && Some(self.window.bar_label()) == self.window.expected_bar_label(),
            &format!(
                "\"Select Only New\" clears the shots imported already: {}",
                self.selected()
            ),
        );
        let imported: String = self
            .window
            .shown_list()
            .map(|list| {
                list.shots()
                    .iter()
                    .map(|s| if s.imported() { 'i' } else { '.' })
                    .collect()
            })
            .unwrap_or_default();
        self.check(
            imported == "i".repeat(SHOTS) && self.selected() == ".".repeat(SHOTS),
            &format!(
                "after the import its shots are imported already and cleared: {imported} {}",
                self.selected()
            ),
        );
    }

    /// The files of the latest import, as the database has them.
    fn latest_files(&self) -> Vec<FileRecord> {
        self.window
            .with_database(|db| db.files(db.latest_import().ok().flatten()?).ok())
            .flatten()
            .unwrap_or_default()
    }

    /// Every file of the latest import has a copy with its bytes and time.
    fn check_copies(&self, expected: usize) {
        let records = self.latest_files();
        let root = self.window.shown_list().and_then(|list| {
            let first = &list.shots().first()?.main;
            let relative = records
                .iter()
                .find(|r| first.path.ends_with(&r.source_path))?;
            first
                .path
                .to_str()?
                .strip_suffix(relative.source_path.as_str())
                .map(std::path::PathBuf::from)
        });
        let same =
            root.is_some_and(|root| self.all_copies_right(&root, &self.window.destination()));
        self.check(
            records.len() == expected && same,
            &format!("the {expected} copies have the bytes and times of the card"),
        );
    }

    /// The photos of the first import have sidecars, and its video none.
    fn check_sidecars(&self) {
        let Some(files) = self
            .window
            .with_database(|db| db.files(db.latest_import().ok().flatten()?).ok().map(Some))
        else {
            self.check(false, "the database is there");
            return;
        };
        let destination = self.window.destination();
        let right = files.flatten().is_some_and(|files| {
            files.iter().all(|f| {
                let mut name = destination.join(&f.target_path).into_os_string();
                name.push(".xmp");
                std::path::Path::new(&name).exists() != f.target_path.ends_with(".MP4")
            })
        });
        self.check(right, "the photos have XMP sidecars and the video none");
    }

    /// Names too long for one line: each line of them starts at the edge of
    /// their title, which is above them.
    async fn recent_names_in_lines(&self) {
        let panel = self.window.import_panel();
        let Some(mut facts) = panel.imp().facts.borrow().clone() else {
            return;
        };
        facts.recent_names = ["Hel", "Gdynia", "Sopot", "Puck", "Jurata", "Jastarnia"]
            .map(|place| NameUsed {
                name: format!("{place}, a walk by the sea"),
                days: Vec::new(),
            })
            .to_vec();
        panel.show_facts(facts);
        self.expect(
            "the recent names are in lines from one edge, under their title",
            || Lines::of(panel.imp().recent_row.get()?),
            |lines| (lines.as_ref()).is_some_and(|l| l.lines.len() > 1 && l.are_even()),
        )
        .await;
        self.window.update_import();
    }

    /// A name with the day of its session in it is offered with that of the
    /// session a click gives it to, then with that of the next one; two that
    /// differ only in their day are one.
    async fn recent_names_with_days(&self) {
        let panel = self.window.import_panel();
        let rows = panel.imp().session_rows.borrow().clone();
        let facts = panel.imp().facts.borrow().clone();
        let (Some(mut facts), [first, second]) = (facts, &rows[..]) else {
            self.check(false, "the panel has two sessions to name");
            return;
        };
        let day = |text: &str| LocalTime::from_exif(&format!("{text} 10:00:00"), None);
        facts.sessions[0].day = day("2026:10:25");
        facts.sessions[1].day = day("2027:01:03");
        let used = |name: &str, on: &str| NameUsed {
            name: name.to_owned(),
            days: day(on).into_iter().collect(),
        };
        facts.recent_names = vec![
            used("A walk, December 13, 2026", "2026:12:13"),
            used("Spacer 13 grudnia 2026", "2026:12:13"),
            used("2026-12-13 Hel", "2026:12:13"),
            used("2026-11-28 Hel", "2026:11:28"),
        ];
        for row in &rows {
            row.entry.set_text("");
        }
        panel.show_facts(facts);
        // A day in the words of another language is a part of the name.
        let offered = |english: [&str; 2], iso: &str| {
            let [walk, spacer] = english;
            let names = names_offered(panel);
            names == [walk, "Spacer 13 grudnia 2026", iso]
                || names == ["A walk, December 13, 2026", spacer, iso]
        };
        self.expect(
            "a recent name has the day of the first session",
            || names_offered(panel),
            |_| {
                let names = ["A walk, October 25, 2026", "Spacer 25 października 2026"];
                offered(names, "2026-10-25 Hel")
            },
        )
        .await;
        let buttons = (panel.recent_list())
            .map(|list| find_all::<gtk::Button>(list.upcast_ref()))
            .unwrap_or_default();
        let Some(hel) = buttons.last() else {
            return;
        };
        hel.grab_focus();
        hel.activate();
        self.expect(
            "given to it, the name has that of the second one",
            || (first.entry.text().to_string(), names_offered(panel)),
            |(name, _)| {
                let names = ["A walk, January 3, 2027", "Spacer 3 stycznia 2027"];
                name == "2026-10-25 Hel" && offered(names, "2027-01-03 Hel")
            },
        )
        .await;
        self.check(hel.has_focus(), "the button keeps the focus");
        hel.activate();
        self.expect(
            "the second session gets it with its day",
            || second.entry.text().to_string(),
            |name| name == "2027-01-03 Hel",
        )
        .await;
        for row in &rows {
            row.entry.set_text("");
        }
        self.window.update_import();
    }

    /// The name of a session comes back on a button that fills a field.
    async fn recent_names(&self) {
        self.activate("win.import");
        until(WAIT, || self.window.import_is_open()).await;
        let found = self
            .survey("the panel with recent names", || {
                self.import_targets(&[Target::RecentName])
            })
            .await;
        let panel = self.window.import_panel();
        let rows = panel.imp().session_rows.borrow().clone();
        for row in &rows {
            row.entry.set_text("");
        }
        match found.iter().find(|(t, _)| *t == Target::RecentName) {
            Some((_, button)) => {
                button.activate();
                let filled = until(WAIT, || {
                    rows.first().is_some_and(|r| r.entry.text() == "Hel")
                })
                .await;
                self.check(
                    filled,
                    "a recent name goes to the first session without a name",
                );
            }
            None => self.check(false, "a recent session name is offered"),
        }
        self.recent_names_in_lines().await;
        self.recent_names_with_days().await;
        for row in &rows {
            row.entry.set_text("");
        }
        self.activate("win.close-import");
        self.expect(
            "the panel closes",
            || self.window.import_is_open(),
            |open| !*open,
        )
        .await;
    }

    /// The title of the screen of progress keeps its words as the files go,
    /// so that it does not flicker, and a line of errors shows only with an
    /// error (D44). The next import starts the screen over.
    fn steady_title(&self) {
        let page = self.imp().progress_page.get();
        let files = (self.latest_files().into_iter())
            .map(|file| FileRecord {
                state: FileState::Pending,
                ..file
            })
            .collect();
        page.start(files, None, "LUMIX", self.window.destination());
        let words = |text: &str| text.replace(|c: char| c.is_ascii_digit(), "");
        let (first, error) = page.shown_texts();
        let mut steady = error.is_none();
        for n in 1..=5 {
            page.file_done(n, std::path::PathBuf::new());
            steady &= words(&page.shown_texts().0) == words(&first);
        }
        self.check(
            steady,
            &format!("the title keeps its words as the files go: {first}"),
        );
        page.file_failed();
        let (_, error) = page.shown_texts();
        self.check(
            error.is_some(),
            &format!("an error shows its line on the screen of progress: {error:?}"),
        );
    }

    /// No thumbnail is made before the next import: its photos come from
    /// the copies (D45).
    fn forget_thumbnails(&self) {
        if let Some(loader) = self.imp().thumbnails.get() {
            loader.prefetch(Vec::new());
        }
        let _ = std::fs::remove_dir_all(crate::ui::thumbnails::cache_root());
    }

    /// The summary shows photos of the five files, made from their copies,
    /// and they are then in the cache for the grid; the title of the
    /// window is whole, and the destination one part with its whole path.
    async fn photos_of_the_import(&self) {
        let cache = crate::ui::thumbnails::cache_root();
        let all = until(WAIT, || self.imp().summary_page.photos_and_numbers().0 == 5).await;
        let (photos, _) = self.imp().summary_page.photos_and_numbers();
        self.check(
            all,
            &format!("the summary shows photos of all five files: {photos}"),
        );
        let cached = self
            .window
            .with_database(|db| {
                let id = db.latest_import().ok().flatten()?;
                let root = self.window.shown_source_path()?;
                Some(db.files(id).ok()?.iter().all(|f| {
                    let key = crate::thumbs::ThumbKey {
                        path: root.join(&f.source_path),
                        size: f.size,
                        mtime_ns: i128::from(f.mtime_ns),
                    };
                    crate::thumbs::cache_path(&cache, &key).is_file()
                }))
            })
            .flatten()
            .unwrap_or(false);
        self.check(
            cached,
            "the thumbnails made from the copies are in the cache for the grid",
        );
        self.title_is_whole().await;
        // Its lines are counted once the line under the headline is laid out.
        let summary = self.imp().summary_page.get();
        let part = || (summary.imp().details.width(), summary.destination_part());
        let destination = self.window.destination();
        self.expect(
            "the destination is one part, the whole path in its tooltip",
            part,
            |(width, part)| {
                *width > 0
                    && part.as_ref().is_some_and(|(full, one_line)| {
                        *one_line && std::path::Path::new(full) == destination
                    })
            },
        )
        .await;
        let latest = self
            .window
            .with_database(|db| db.latest_import().ok().flatten())
            .flatten();
        if let (Some(import), Some(root)) = (latest, self.window.shown_source_path()) {
            let summary = self.imp().summary_page.get();
            self.photos_in_three_to_two(
                &summary,
                import,
                &root,
                &self.window.destination(),
                "the summary",
            )
            .await;
        } else {
            self.check(false, "the summary has an import and its source");
        }
    }

    /// Each photo of `summary` is in 3:2 with one to six files of the
    /// import `import`, of which five show at most: the centred row of
    /// photos asks for their height at the width of the column, wider than
    /// the width they then get when there are fewer than five.
    async fn photos_in_three_to_two(
        &self,
        summary: &ImportSummary,
        import: i64,
        root: &std::path::Path,
        destination: &std::path::Path,
        place: &str,
    ) {
        let files = self
            .window
            .with_database(|db| db.files(import).ok())
            .flatten()
            .unwrap_or_default();
        let copied: Vec<FileRecord> = files
            .iter()
            .filter(|f| f.state.has_copy())
            .cloned()
            .collect();
        let mut sizes = Vec::new();
        for count in 1..=6 {
            let some: Vec<FileRecord> = copied.iter().cycle().take(count).cloned().collect();
            summary.show_photos_of(&some, root, destination);
            let shown = count.min(5);
            until(WAIT, || {
                let laid = summary.photo_sizes();
                laid.len() == shown && laid.iter().all(|&(w, h)| w > 0 && h > 0)
            })
            .await;
            sizes.extend(
                summary
                    .photo_sizes()
                    .into_iter()
                    .map(|(w, h)| (count, w, h)),
            );
        }
        summary.show_photos_of(&files, root, destination);
        let wrong: Vec<_> = sizes
            .iter()
            .filter(|&&(_, w, h)| (f64::from(w) / f64::from(h) - 1.5).abs() > 0.04)
            .collect();
        let mut seen: Vec<_> = sizes.iter().map(|&(_, w, h)| (w, h)).collect();
        seen.dedup();
        self.check(
            !copied.is_empty() && sizes.len() == 1 + 2 + 3 + 4 + 5 + 5 && wrong.is_empty(),
            &format!("{place}: each photo is in 3:2 with one to six files: {seen:?} {wrong:?}"),
        );
    }

    /// The screen of progress is a column with the photo being copied, in
    /// 3:2, and “Cancel” on the screen without scrolling, at 1200 and at
    /// 360 px; only a low window puts “Cancel” in a bar, and the keyboard
    /// focus follows it there and back (D45).
    async fn check_progress_layout(&self) {
        let page = self.imp().progress_page.get();
        // Where “Cancel” goes is made with the layout of the page.
        self.expect(
            "\"Cancel\" is in the column of the screen of progress",
            || (page.is_mapped(), page.height(), page.stop_is_in_bar()),
            |(mapped, height, in_bar)| *mapped && *height > 0 && !in_bar,
        )
        .await;
        let button = page.stop_button();
        let bounds = || {
            button
                .compute_bounds(&page)
                .map(|b| (b.y(), b.y() + b.height(), page.height() as f32))
        };
        self.expect(
            "\"Cancel\" is on the screen without scrolling",
            bounds,
            |b| {
                b.is_some_and(|(top, bottom, height)| {
                    top >= 0.0 && bottom <= height && bottom > top
                })
            },
        )
        .await;
        self.title_is_whole().await;
        let preview = page.preview();
        let ratio = || {
            preview
                .compute_bounds(&page)
                .map(|b| b.width() / b.height())
                .unwrap_or(0.0)
        };
        self.expect("the photo being copied is in 3:2", ratio, |r| {
            (r - 1.5).abs() < 0.02
        })
        .await;
        // The picture of a video made in more than its time (thumbs/video.rs)
        // is its icon, as on a busy computer: one more file, a photo, is let
        // go, and its picture shows. The screen of progress takes the next
        // photo a second after the one before at the earliest.
        let settled =
            || preview.has_picture() || (preview.tooltip_text().is_some() && !preview.is_loading());
        until(WAIT, settled).await;
        if !preview.has_picture() {
            pause(1_100).await;
            let progress = self.imp().progress_page.get();
            let next = progress.verified() + 1;
            let_until(|| progress.verified() >= next).await;
        }
        self.expect(
            "the photo of a file copied shows, with no thumbnail made before",
            || (preview.has_picture(), preview.tooltip_text()),
            |(shown, _)| *shown,
        )
        .await;

        page.focus_stop();
        page.set_stop_in_bar(true);
        let moved = until(WAIT, || page.stop_button().has_focus()).await;
        self.check(
            moved && page.stop_is_in_bar(),
            "the focus follows \"Cancel\" into the bar of a low window",
        );
        page.set_stop_in_bar(false);
        let back = until(WAIT, || page.stop_button().has_focus()).await;
        self.check(back, "the focus comes back with \"Cancel\"");
    }

    /// An import from the panel: the screen of progress, the question when
    /// the window closes, the summary and the copies; the same again, which
    /// finds them all; and one stopped after the first file.
    async fn importing(&self) {
        // A destination that is not there yet: no warning on its free space.
        let settings = self.window.settings().clone();
        let chosen = settings.string("destination-folder");
        let missing = self.window.destination().join("not/there/yet");
        let set = settings.set_string("destination-folder", &missing.to_string_lossy());
        self.check(set.is_ok(), "a destination that is not there is set");
        let read = until(WAIT, || self.imp().destination_item.subtitle().is_some()).await;
        self.check(read, "the free space of a destination to be made is read");
        let back = settings.set_string("destination-folder", &chosen);
        self.check(back.is_ok(), "the destination is set back");
        let again = until(WAIT, || self.imp().destination_item.subtitle().is_some()).await;
        self.check(again, "the free space of the destination is read again");

        // The first import has a session name and a template of metadata.
        let inner = self.window.import_panel().imp();
        let first_name = inner.session_rows.borrow().first().map(|r| r.entry.clone());
        if let Some(entry) = &first_name {
            entry.set_text("Hel");
        }
        self.template_of_the_preferences().await;
        self.forget_thumbnails();
        slow::DELAY_MS.store(150, Ordering::Relaxed);
        // The import is held under way while the tour looks at it: its reads
        // go one at a time until a file is copied, then none until the tour
        // lets them go on.
        hold();
        let told_before = self.imp().announced.borrow().len();
        self.start_import("date").await;
        let progress = self.imp().progress_page.get();
        let copied = let_until(|| progress.verified() >= 1).await;
        self.check(copied, "a file is copied, and the import waits");
        self.survey("the screen of progress", || self.import_targets(&[]))
            .await;
        self.check_progress_layout().await;
        self.check(
            !self.window.open_large(0) && self.window.large_preview().is_none(),
            "no shot is shown large while its source is imported",
        );

        self.window.close();
        let asked = until(WAIT, || {
            self.window
                .visible_dialog()
                .is_some_and(|d| d.is::<adw::AlertDialog>())
        })
        .await;
        self.check(
            asked && self.window.is_visible(),
            "closing the window during an import asks first",
        );
        if let Some(dialog) = self.window.visible_dialog() {
            dialog.close();
            until(WAIT, || self.window.visible_dialog().is_none()).await;
        }
        self.check(
            self.window.import_is_running(),
            "the import goes on after \"Keep Importing\"",
        );
        go_on();

        let finished = until(WAIT, || self.page() == "summary").await;
        self.check(finished, "the import ends with the summary");
        // Once, by this import.
        let told = self.imp().announced.borrow()[told_before..].to_vec();
        self.check(
            matches!(&told[..], [one] if one.contains('5') && !one.contains('4')),
            &format!("a screen reader is told how many files the import copied: {told:?}"),
        );
        let done = self.imp().summary_page.done_button();
        self.expect(
            "the summary takes the keyboard focus",
            || {
                RootExt::focus(&self.window)
                    .map(|f| (f.type_().name(), f == done || f.is_ancestor(&done)))
            },
            |f| f.is_some_and(|(_, on)| on),
        )
        .await;
        self.survey("the summary", || self.import_targets(&[]))
            .await;
        self.photos_of_the_import().await;
        let (_, numbers) = self.imp().summary_page.photos_and_numbers();
        self.check(
            numbers.is_none(),
            &format!("a clean import says no numbers of zero: {numbers:?}"),
        );
        let headline = self.imp().summary_page.headline();
        self.check(
            headline.contains('5') && !headline.contains('4'),
            &format!("the summary counts the files: {headline}"),
        );
        self.check_copies(5);
        self.check_sidecars();
        self.leave_summary().await;
        self.marked_after_import().await;
        // Imported again: “Select All” takes the shots imported already too.
        self.activate("win.select-all");
        inner.template_row.set_active(false);
        self.recent_names().await;

        slow::DELAY_MS.store(0, Ordering::Relaxed);
        self.start_import("date").await;
        let ended = until(WAIT, || self.page() == "summary").await;
        let again = self.imp().summary_page.headline();
        let on_disk = self.latest_files().iter().filter(|f| f.duplicate).count();
        self.check(
            ended && on_disk == 5,
            &format!("the same import again finds its 5 files on disk: {on_disk}, {again}"),
        );
        let (_, numbers) = self.imp().summary_page.photos_and_numbers();
        self.check(
            numbers.is_none(),
            &format!("the numbers do not say again the files on disk: {numbers:?}"),
        );
        self.leave_summary().await;
        self.marked_after_import().await;

        self.steady_title();

        self.stopped_import().await;
        self.resume_question().await;
        self.window
            .import_panel()
            .imp()
            .presets
            .set_active_name(Some("date"));
    }

    /// “Cancel” while files are copied leaves the rest for later, and
    /// “Finish the Import” copies it.
    async fn stopped_import(&self) {
        self.activate("win.select-all");
        slow::DELAY_MS.store(150, Ordering::Relaxed);
        hold();
        self.start_import("counter").await;
        let progress = self.imp().progress_page.get();
        let first = let_until(|| progress.verified() >= 1).await;
        self.check(first, "the screen of progress counts a verified file");
        self.imp().progress_page.stop_button().activate();
        go_on();
        let stopped = until(WAIT, || self.page() == "summary").await;
        next_frame(&self.window).await;
        let text = self.imp().summary_page.headline();
        let left = self
            .window
            .with_database(|db| {
                let id = db.latest_import().ok().flatten()?;
                let files = db.files(id).ok()?;
                Some(
                    files
                        .iter()
                        .filter(|f| f.state == FileState::Pending)
                        .count(),
                )
            })
            .flatten()
            .unwrap_or(0);
        self.check(
            stopped && left > 0,
            &format!("\"Cancel\" leaves {left} files for later: {text}"),
        );
        self.check(
            text.starts_with(&self.title()),
            &format!("the window says what the summary says: {}", self.title()),
        );
        self.title_is_whole().await;
        let (_, numbers) = self.imp().summary_page.photos_and_numbers();
        self.check(
            numbers.is_none(),
            &format!("the numbers do not say again the files left: {numbers:?}"),
        );
        let note = self.imp().summary_page.note();
        self.check(
            note.as_deref().is_some_and(|n| !n.is_empty()),
            &format!("the summary of a stopped import says how it goes on: {note:?}"),
        );
        self.survey("the summary of a stopped import", || {
            self.import_targets(&[Target::ResumeImport])
        })
        .await;
        slow::DELAY_MS.store(0, Ordering::Relaxed);
        self.finish_refused().await;
        self.window.offer_resume();
        self.window.offer_resume();
        self.background_over("the question is looked at").await;
        let questions = self.window.dialogs().n_items();
        self.check(
            questions == 1,
            &format!("the import left unfinished is asked about once: {questions}"),
        );
        self.answer("finish").await;
        let resumed = until(WAIT, || {
            self.page() == "summary" && !self.imp().summary_page.resume_button().is_visible()
        })
        .await;
        self.check(resumed, "\"Finish the Import\" copies the files left");
        self.check_copies(5);
        self.leave_summary().await;
    }

    /// “Finish the Import” that is refused, as in a Flatpak without access
    /// to the destination: after the message the shots of the card are shown.
    async fn finish_refused(&self) {
        let refused = crate::import::Refused::NoAccess(self.window.destination());
        self.window
            .import_event(crate::import::Event::Refused(refused));
        self.answer("close").await;
        self.expect(
            "after \"Finish the Import\" was refused the shots are shown",
            || self.page(),
            |page| page == "files",
        )
        .await;
    }

    /// “Finish” in the rows of the Log on screen, the latest first.
    fn finish_buttons(&self) -> Vec<gtk::Button> {
        find_all::<gtk::Button>(self.imp().journal_list.upcast_ref())
    }

    /// The states of the imports, the latest first.
    fn import_states(&self) -> Vec<ImportState> {
        self.window
            .with_database(|db| db.imports())
            .and_then(Result::ok)
            .unwrap_or_default()
            .iter()
            .map(|import| import.state)
            .collect()
    }

    /// An import into new files, stopped after its first.
    async fn stop_an_import(&self) {
        self.activate("win.select-all");
        slow::DELAY_MS.store(150, Ordering::Relaxed);
        hold();
        self.start_import("counter").await;
        let progress = self.imp().progress_page.get();
        let first = let_until(|| progress.verified() >= 1).await;
        self.check(first, "a file is copied before the import is stopped");
        self.imp().progress_page.stop_button().activate();
        go_on();
        until(WAIT, || self.page() == "summary").await;
        slow::DELAY_MS.store(0, Ordering::Relaxed);
        self.leave_summary().await;
    }

    async fn back_to_the_list(&self) {
        let view = &self.imp().journal_view;
        self.activate("win.journal-back");
        let list = &self.imp().journal_list;
        self.expect(
            "the Log shows its list of imports",
            || (view.visible_page_tag(), list.is_mapped()),
            |(tag, shown)| tag.as_deref() == Some("imports") && *shown,
        )
        .await;
    }

    /// The list of the Log has what the database has.
    pub(super) async fn log_read(&self) {
        let reading = &self.imp().journal_reading;
        let read = until(WAIT, || reading.get() == super::journal::Reading::Idle).await;
        self.check(read, "the Log is read");
    }

    /// Opens the details of the latest import in the Log, and waits for
    /// them.
    async fn open_latest(&self) {
        let imp = self.imp();
        self.window.show_view("log");
        if imp.journal_view.visible_page_tag().as_deref() == Some("details") {
            self.back_to_the_list().await;
        }
        self.log_read().await;
        let _ = imp
            .journal_list
            .activate_action("list.activate-item", Some(&0u32.to_variant()));
        let details = &imp.journal_summary;
        self.expect(
            "the Log shows the details of the latest import",
            || (imp.journal_view.visible_page_tag(), details.is_mapped()),
            |(tag, shown)| tag.as_deref() == Some("details") && *shown,
        )
        .await;
    }

    /// Going on with imports from the Log (D51): “Finish” of the older of
    /// two stopped imports goes to its source and finishes that one, also
    /// when it is stopped again and finished on its summary; during an
    /// import the buttons are off. The other is finished from its details.
    async fn go_on_from_log(&self) {
        use ImportState::{Finished, Interrupted};
        let imp = self.imp();
        self.stop_an_import().await;
        self.stop_an_import().await;
        self.window.show_view("log");
        let two = until(WAIT, || self.finish_buttons().len() == 2).await;
        self.check(two, "both stopped imports can be finished in the Log");
        self.survey("the Log with stopped imports", || {
            self.current_targets(&[Target::JournalFinish])
        })
        .await;
        hold();
        if let Some(older) = self.finish_buttons().get(1) {
            older.activate();
        }
        let there = until(WAIT, || {
            self.window.import_is_running()
                && imp.view_stack.visible_child_name().as_deref() == Some("import")
                && self.page() == "progress"
        })
        .await;
        self.check(
            there,
            "\"Finish\" in the Log goes to the import on its source",
        );
        self.open_latest().await;
        let off = !imp.journal_summary.resume_button().is_sensitive()
            && imp.journal_summary.resume_button().is_visible();
        self.back_to_the_list().await;
        let buttons = self.finish_buttons();
        self.check(
            off && buttons.len() == 1 && buttons.iter().all(|b| !b.is_sensitive()),
            &format!(
                "during an import the buttons of the Log are off: {off} {}",
                buttons.len()
            ),
        );
        self.window.show_view("import");
        let stop = imp.progress_page.stop_button();
        until(WAIT, || stop.is_mapped()).await;
        slow::DELAY_MS.store(150, Ordering::Relaxed);
        stop.activate();
        go_on();
        let resume = imp.summary_page.resume_button();
        let again = until(WAIT, || self.page() == "summary" && resume.is_visible()).await;
        slow::DELAY_MS.store(0, Ordering::Relaxed);
        hold();
        resume.activate();
        until(WAIT, || self.page() == "progress").await;
        go_on();
        until(WAIT, || self.page() == "summary").await;
        let states = self.import_states();
        self.check(
            again && states.starts_with(&[Interrupted, Finished]),
            &format!(
                "\"Finish\" finishes that import only, also on its summary: {again} {:?}",
                states.first_chunk::<2>()
            ),
        );
        self.leave_summary().await;

        self.open_latest().await;
        self.survey("the details of a stopped import", || {
            self.current_targets(&[Target::JournalGoOn])
        })
        .await;
        let button = imp.journal_summary.resume_button();
        self.check(
            button.is_visible() && button.is_sensitive(),
            "a stopped import can be finished on its details",
        );
        button.activate();
        let finished = until(WAIT, || {
            self.page() == "summary" && self.import_states().first() == Some(&Finished)
        })
        .await;
        self.check(finished, "\"Finish\" on the details finishes the import");
        self.check_copies(5);
        self.leave_summary().await;
        self.try_again_from_log().await;
    }

    /// A file that cannot be read, nor when the import is finished, is
    /// tried again from the Log (D51).
    async fn try_again_from_log(&self) {
        let imp = self.imp();
        self.activate("win.select-all");
        slow::FAILING.store(1, Ordering::Relaxed);
        self.start_import("date").await;
        until(WAIT, || self.page() == "summary").await;
        slow::FAILING.store(1, Ordering::Relaxed);
        imp.summary_page.resume_button().activate();
        until(WAIT, || {
            self.page() == "summary" && !imp.summary_page.resume_button().is_visible()
        })
        .await;
        self.leave_summary().await;
        self.open_latest().await;
        self.survey("the details of an import with an error", || {
            self.current_targets(&[Target::JournalGoOn])
        })
        .await;
        let button = imp.journal_summary.resume_button();
        let label = button.label().unwrap_or_default();
        let offered = button.is_visible() && label.contains('1');
        button.activate();
        let copied = until(WAIT, || {
            self.page() == "summary"
                && self
                    .window
                    .with_database(|db| db.imports())
                    .and_then(Result::ok)
                    .is_some_and(|i| i.first().is_some_and(|i| i.failed == 0 && i.copied == 5))
        })
        .await;
        self.check(
            offered && copied,
            &format!("a file that could not be read is tried again from the Log: {label}"),
        );
        self.check(
            !button.is_visible(),
            "with nothing left to try again the details offer nothing",
        );
        self.leave_summary().await;
        self.window.show_view("log");
        self.back_to_the_list().await;
        self.window.show_view("import");
    }

    /// The question about a card with other files: what it offers, and
    /// that “Not Now” leaves everything as it is.
    async fn resume_question(&self) {
        let source = self
            .imp()
            .sources
            .borrow()
            .iter()
            .find(|e| e.scan.is_some())
            .map(|e| e.source.clone());
        let Some(source) = source else {
            self.check(false, "a source for the question");
            return;
        };
        let comparison = Comparison {
            import: -1,
            label: source.name.clone(),
            destination: self.window.destination(),
            total: 141,
            left: 118,
            changed: (0..23).collect(),
            try_again: false,
        };
        self.window.ask_about_resume(comparison, source);
        let shown = until(WAIT, || self.window.visible_dialog().is_some()).await;
        let dialog = self
            .window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>();
        let answers = dialog.as_ref().is_some_and(|d| {
            ["later", "end", "finish"].iter().all(|r| d.has_response(r))
                && d.response_label("finish").contains("118")
                && d.body().contains("23")
        });
        self.check(
            shown && answers,
            "a card with other files is asked about, with the numbers",
        );
        if let Some(dialog) = dialog {
            dialog.close();
            until(WAIT, || self.window.visible_dialog().is_none()).await;
        }
        self.check(
            !self.window.import_is_running() && self.page() == "files",
            "\"Not Now\" leaves the shots as they were",
        );
    }

    /// Nothing is drawn over the title of the import panel, in the sheet of a
    /// window up to 999 sp too, whose handle would be (D82).
    async fn title_of_the_panel(&self) {
        let panel = self.window.import_panel().upcast_ref::<gtk::Widget>();
        let sheet = self.imp().import_sheet.upcast_ref::<gtk::Widget>();
        let place = |widget: &gtk::Widget| widget.compute_bounds(&self.window);
        self.expect(
            "nothing is over the title of the import panel",
            || {
                let title = (find_all::<adw::WindowTitle>(panel).first())
                    .and_then(|title| place(title.upcast_ref()));
                let handles: Vec<_> = (named(sheet, "drag-handle").iter())
                    .filter_map(place)
                    .collect();
                (title, handles)
            },
            |(title, handles)| {
                title.is_some_and(|title| {
                    title.width() > 0.0 && handles.iter().all(|h| h.intersection(&title).is_none())
                })
            },
        )
        .await;
    }

    /// The panel stays open when the window goes across the 1000 sp where it
    /// moves from the side to the bottom, and back.
    async fn crosses_the_width(&self) {
        let imp = self.imp();
        // With its shadow on X11, as it is set back.
        let (width, height) = self.window.default_size();
        let collapsed = imp.split_view.is_collapsed();
        let other = if collapsed { 1200 } else { 800 };
        let panel = || {
            let shown = self.window.import_panel().is_mapped();
            (
                imp.split_view.is_collapsed(),
                self.window.import_is_open(),
                shown,
            )
        };
        self.window.set_default_size(other, height);
        self.expect(
            &format!("the panel stays open at {other} px"),
            panel,
            |(c, open, shown)| *c != collapsed && *open && *shown,
        )
        .await;
        self.window.set_default_size(width, height);
        self.expect(
            &format!("the panel stays open back at {width} px"),
            panel,
            |(c, open, shown)| *c == collapsed && *open && *shown,
        )
        .await;
    }

    /// The link of a preview shows the list of tokens.
    async fn tokens_of(&self, link: &gtk::Label) {
        let before = self.window.visible_dialog();
        let _: bool = link.emit_by_name("activate-link", &[&"tokens"]);
        let shown = until(WAIT, || {
            self.window
                .visible_dialog()
                .is_some_and(|d| d.is::<adw::AlertDialog>())
        })
        .await;
        self.check(shown, "the link shows the list of tokens");
        if let Some(dialog) = self.window.visible_dialog() {
            dialog.close();
            let closed = until(WAIT, || self.window.visible_dialog() == before).await;
            self.check(closed, "the list of tokens closes");
        }
    }

    /// The shot of the `n`-th tile on screen.
    fn shot_of_tile(&self, n: usize) -> Option<usize> {
        self.ordered_tiles().get(n).and_then(Tile::shot)
    }

    fn key(&self, key: gtk::gdk::Key, state: gtk::gdk::ModifierType) {
        if !self.window.list_key(key, state) {
            self.check(false, &format!("{key:?} acts on the list"));
        }
    }

    /// The keys of the list (window/keyboard.rs): the arrows move the focus
    /// from tile to tile, Space toggles, Shift+Space gives the shots from
    /// the one toggled last its state, Ctrl+Space selects the session,
    /// Home and End go to the ends, Tab leaves the list and Shift+Tab comes
    /// back to the same tile. A tile is a check box to a screen reader.
    async fn keyboard(&self) {
        use gtk::gdk::{Key, ModifierType};
        let none = ModifierType::empty();
        let roles = || -> Vec<bool> {
            self.ordered_tiles()
                .iter()
                .map(|t| t.accessible_role() == gtk::AccessibleRole::Checkbox)
                .collect()
        };
        self.expect("a tile is a check box to a screen reader", roles, |r| {
            !r.is_empty() && r.iter().all(|checkbox| *checkbox)
        })
        .await;
        let spoken = || {
            self.ordered_tiles()
                .first()
                .map(|t| spoken_inside(t.upcast_ref()))
        };
        self.expect(
            "a screen reader gets nothing from inside a tile",
            spoken,
            |s| s.as_ref().is_some_and(Vec::is_empty),
        )
        .await;
        let focus_on = |n: usize| move || (self.window.focused_shot(), self.shot_of_tile(n));
        let same = |(f, t): &(Option<usize>, Option<usize>)| f.is_some() && f == t;
        self.click_tile(0).await;
        self.expect("a click gives the tile the focus", focus_on(0), same)
            .await;
        self.key(Key::Right, none);
        self.expect("Right moves the focus to the next tile", focus_on(1), same)
            .await;
        // The click before cleared tile 0: select it again with all.
        self.activate("win.select-all");
        self.key(Key::space, none);
        self.key(Key::Right, none);
        self.expect(
            "Right moves the focus on to the third tile",
            focus_on(2),
            same,
        )
        .await;
        self.key(Key::space, ModifierType::SHIFT_MASK);
        self.expect(
            "Space clears a tile, Shift+Space the next one too",
            || (self.selected(), self.first_session()),
            |(s, f)| s.starts_with("x..") && *f == '-',
        )
        .await;
        self.key(Key::space, ModifierType::CONTROL_MASK);
        self.expect(
            "Ctrl+Space selects the session of the tile",
            || self.first_session(),
            |f| *f == 'x',
        )
        .await;
        self.key(Key::End, none);
        self.expect(
            "End moves the focus to the last tile",
            || {
                let last = self.ordered_tiles().last().and_then(Tile::shot);
                (self.window.focused_shot(), last)
            },
            same,
        )
        .await;
        self.key(Key::Home, none);
        self.expect("Home moves the focus to the first tile", focus_on(0), same)
            .await;
        let list = self.imp().shot_list.clone();
        self.key(Key::Tab, none);
        self.expect(
            "Tab leaves the list",
            || {
                RootExt::focus(&self.window).map(|f| {
                    let outside = !f.is_ancestor(&list) && f != *list.upcast_ref::<gtk::Widget>();
                    (describe(&f), outside)
                })
            },
            |f| f.as_ref().is_some_and(|(_, outside)| *outside),
        )
        .await;
        self.window.child_focus(gtk::DirectionType::TabBackward);
        self.expect(
            "Shift+Tab comes back to the tile with the focus",
            focus_on(0),
            same,
        )
        .await;
        self.activate("win.select-all");
    }

    /// The large card: rows get tiles from the pool as the list shows them
    /// and give them back (D31). Scrolled through, down, up and down again,
    /// the list moves only as it is scrolled, a row is as high with tiles as
    /// without them, a tile from the pool shows all of its new shot as a
    /// new tile would and no picture of another, and the tiles alive do not
    /// grow; the tile with the focus stays while its row is off screen. A
    /// drag from the first tile past the bottom edge scrolls to the end and
    /// gives all the shots on the way the state of the first.
    async fn scrolling(&self) {
        let Some(list) = self.window.shown_list() else {
            self.check(false, "the large card is shown");
            return;
        };
        let shown = until(WAIT, || !self.ordered_tiles().is_empty()).await;
        self.check(shown, "the large card shows tiles");
        self.first_header().await;
        self.opens_at_the_new().await;
        self.drawn_at_a_breakpoint().await;
        // Every third shot cleared: tiles from the pool change their state.
        let n = list.shots().len();
        let cleared: Vec<usize> = (0..n).step_by(3).collect();
        self.window.clear_shots(&cleared);
        self.window.focus_shot(0);
        // The list scrolls to it in the layout of the next frame.
        next_frame(&self.window).await;
        self.expect(
            "the first tile has the focus",
            || self.window.focused_shot(),
            |f| *f == Some(0),
        )
        .await;
        let mut seen = Seen::default();
        let mut live = Vec::new();
        for down in [true, false, true] {
            self.scroll_through(down, &mut seen).await;
            live.push(tile::live());
        }
        self.check(
            seen.frames > 0 && seen.jumps.is_empty(),
            &format!(
                "the list moves only as it is scrolled, {} frames: {:?}",
                seen.frames, seen.jumps
            ),
        );
        self.check(
            seen.heights.is_empty(),
            &format!("a row is as high with tiles as without: {:?}", seen.heights),
        );
        self.check(
            seen.compared > 0 && seen.tiles.is_empty(),
            &format!(
                "a tile from the pool shows all of its new shot, {} tiles: {:?}",
                seen.compared, seen.tiles
            ),
        );
        // The rows on screen and those that come in a frame before others go
        // (up, the rows above are shown before those below are hidden), one
        // more partly on screen, and the row of the tile with the focus.
        let columns = list.columns();
        let page = self.imp().list_scroll.vadjustment().page_size();
        let row = f64::from(seen.row_height.max(1));
        let rows = (page / row).ceil() + (page * 0.4 / row).ceil() + 2.0;
        let most = rows as usize * columns;
        self.check(
            live[2] <= live[1] && live.iter().all(|l| *l <= most),
            &format!("the tiles alive do not grow, at most {most}: {live:?}"),
        );
        // GTK moves the keyboard focus to the list when the row of the tile
        // with it goes off screen; the tile stays, for the focus to come
        // back to it.
        let kept = || {
            let kept = bound_tiles(self.imp().shot_list.upcast_ref())
                .iter()
                .any(|t| t.shot() == Some(0) && !t.is_mapped() && t.is_focusable());
            (list.focus(), kept)
        };
        self.expect(
            "the tile with the focus stays while its row is off screen",
            kept,
            |(focus, kept)| *focus == Some(0) && *kept,
        )
        .await;
        // The focus that comes to the list by itself, as GTK moves it now and
        // then by way of the window when the row of the tile with it leaves
        // the screen: the list stays where it is.
        let adjustment = self.imp().list_scroll.vadjustment();
        let value = adjustment.value();
        let list_view = self.imp().shot_list.upcast_ref::<gtk::Widget>().clone();
        GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
        GtkWindowExt::set_focus(&self.window, Some(&list_view));
        next_frame(&self.window).await;
        next_frame(&self.window).await;
        self.check(
            adjustment.value() == value && RootExt::focus(&self.window) == Some(list_view.clone()),
            &format!(
                "the focus that comes to the list by itself leaves it where it is: {value} then {}",
                adjustment.value()
            ),
        );
        // Tab brings it back to the tile with it, into view.
        GtkWindowExt::set_focus(&self.window, None::<&gtk::Widget>);
        self.window.tab_pressed();
        GtkWindowExt::set_focus(&self.window, Some(&list_view));
        self.expect(
            "Tab brings the focus back to its tile, at the top of the list",
            || (self.window.focused_shot(), self.tile_point(0).is_some()),
            |(focus, shown)| *focus == Some(0) && *shown,
        )
        .await;
        self.drag_through(n).await;
        let adjustment = self.imp().list_scroll.vadjustment();
        adjustment.set_value(adjustment.lower());
        self.expect(
            "the list is back at its start",
            || (adjustment.value(), self.tile_point(0).is_some()),
            |(value, first)| *value == adjustment.lower() && *first,
        )
        .await;
    }

    /// A source whose first sessions were imported already opens at the
    /// first one with a new shot (D83), for another width of the window too;
    /// one with nothing new, or with the new ones first, opens at its start.
    async fn opens_at_the_new(&self) {
        let Some(list) = self.window.shown_list() else {
            return;
        };
        // As scanned with the shots before `to` from `from` on disk.
        let open = |from: usize, to: usize| {
            let mut shots = list.shots().to_vec();
            for shot in &mut shots[from..to] {
                let there = || OnDisk::There("/a/copy.JPG".into());
                shot.main.on_disk = there();
                if let Some(raw) = &mut shot.raw {
                    raw.on_disk = there();
                }
            }
            let listing = self.window.listing();
            self.open_list(&std::rc::Rc::new(shot_list::ShotList::new(
                shots, listing, None,
            )));
        };
        let session = 60;
        let Some(first) = list.session_range(session).map(|shots| shots.start) else {
            self.check(false, "the large card has many sessions");
            return;
        };
        let imp = self.imp();
        let gap = || {
            let header = session_header(imp.shot_list.upcast_ref(), session)?;
            let at = header.first_child()?.compute_bounds(&*imp.list_scroll)?;
            // Bound but not laid out, it would seem to be at the top.
            if at.height() < 1.0 || imp.list_scroll.vadjustment().value() < 1.0 {
                return None;
            }
            // Its box has 18 px above it, but for the first session.
            Some(at.y())
        };
        // The second shot of the session is the new one.
        open(0, first + 1);
        let what = "with the sessions before imported, the list opens at the first with a new shot";
        self.expect(what, gap, |gap| {
            gap.is_some_and(|gap| (0.0..=FIRST_GAP + 18.0).contains(&gap))
        })
        .await;
        let (width, height) = self.window.default_size();
        let columns = || self.window.shown_list().map(|list| list.columns());
        let before = columns();
        for (w, again) in [(560, false), (width, true)] {
            self.window.set_default_size(w, height);
            self.expect(
                &format!("at {w} px it is there too"),
                || (gap(), columns()),
                |(gap, now)| {
                    (*now == before) == again
                        && gap.is_some_and(|gap| (0.0..=FIRST_GAP + 18.0).contains(&gap))
                },
            )
            .await;
        }
        open(0, list.shots().len());
        self.at_start("with everything imported").await;
        open(1, first);
        self.at_start("with a new shot in the first session").await;
        self.open_list(&list);
        self.at_start("with everything new").await;
    }

    /// Puts `list` in place of that of the source shown, as a scan does.
    fn open_list(&self, list: &std::rc::Rc<shot_list::ShotList>) {
        let imp = self.imp();
        let current = imp.current.borrow().clone();
        let mut sources = imp.sources.borrow_mut();
        let entry = (sources.iter_mut()).find(|entry| Some(&entry.item) == current.as_ref());
        if let Some(super::content::Scan::Done { list: shown, .. }) =
            entry.and_then(|entry| entry.scan.as_mut())
        {
            *shown = list.clone();
        }
        drop(sources);
        self.window.show_shots(list);
    }

    /// The window gets higher and goes across the 1000 sp of its breakpoint
    /// at once, which draws it right after its layout: the rows that come
    /// into view have their thumbnails in memory and show them. A tile that
    /// was not laid out with its thumbnail would not be drawn, and GTK would
    /// warn of it, which fails the run.
    async fn drawn_at_a_breakpoint(&self) {
        let Some(list) = self.window.shown_list() else {
            return;
        };
        let (width, height) = self.window.default_size();
        let size = || (self.window.width(), self.window.height());
        let shadow = (width - size().0, height - size().1);
        let columns = list.columns();
        let seen = || {
            let tiles = self.ordered_tiles();
            let pictures = tiles.iter().filter(|t| t.has_texture()).count();
            (size(), tiles.len(), pictures)
        };
        let mut shown = Vec::new();
        // High with its thumbnails, low, then high and wider.
        for asked in [(999, 900), (999, 400), (1000, 900)] {
            self.window
                .set_default_size(asked.0 + shadow.0, asked.1 + shadow.1);
            self.expect(
                &format!("at {asked:?} px the tiles show their thumbnails"),
                seen,
                |(now, tiles, pictures)| *now == asked && *tiles > 0 && tiles == pictures,
            )
            .await;
            // The sizes of the tiles settle.
            pause(2 * SETTLE).await;
            shown.push(seen().1);
        }
        self.check(
            shown[1] < shown[2],
            &format!("rows come into view as the window gets higher: {shown:?} tiles"),
        );
        self.window.set_default_size(width, height);
        self.expect(
            "the rows have their number of tiles again",
            || (size(), list.columns()),
            |now| *now == ((width - shadow.0, height - shadow.1), columns),
        )
        .await;
        self.at_start("after the window went across a breakpoint")
            .await;
    }

    /// The list is at its start, and the header of the first session is
    /// on screen whole: when the list shows, and when its rows are made
    /// again for another width of the window, and back. The same when the
    /// list shows again with its headers on screen only later than the
    /// rows, as when a frame has not drawn them yet, and when the user has
    /// scrolled it down and back up, for another width and height.
    async fn first_header(&self) {
        self.at_start("when the list shows").await;
        self.rows_again("").await;
        shot_list::delay_headers(HEADER_DELAY);
        if let Some(list) = self.window.shown_list() {
            self.imp().shot_list.set_model(None::<&gtk::SelectionModel>);
            self.window.show_shots(&list);
        }
        self.at_start("when the list shows with its headers late")
            .await;
        self.rows_again(", the headers late").await;
        shot_list::delay_headers(0);
        // Scrolled down by the user and back up.
        self.window.leave_start();
        let adjustment = self.imp().list_scroll.vadjustment();
        adjustment.set_value(adjustment.lower() + adjustment.page_size() / 2.0);
        adjustment.set_value(adjustment.lower());
        self.at_start("back at its start").await;
        self.rows_again(", back at its start").await;
        let (width, height) = self.window.default_size();
        for h in [height + 120, height] {
            self.window.set_default_size(width, h);
            next_frame(&self.window).await;
            self.at_start(&format!("back at its start, {h} px high"))
                .await;
        }
    }

    /// The rows made again for another width of the window, and back: the
    /// list stays at its start.
    async fn rows_again(&self, how: &str) {
        let Some(list) = self.window.shown_list() else {
            return;
        };
        // The size asked for, with the shadow of the window: its width
        // without the shadow would make it narrower each time.
        let (width, height) = self.window.default_size();
        // The rows are made for the width of the list in an idle after its
        // layout (update_columns): their number of tiles is read after that.
        next_frame(&self.window).await;
        let (sender, receiver) = async_channel::bounded(1);
        glib::idle_add_local_once(move || {
            let _ = sender.try_send(());
        });
        let _ = receiver.recv().await;
        let columns = list.columns();
        // Another number of tiles a row: wider in a narrow window, narrow
        // from a wide one.
        let other = if self.imp().split_view.is_collapsed() {
            500
        } else {
            600
        };
        for (w, again) in [(other, false), (width, true)] {
            self.window.set_default_size(w, height);
            let what = format!("{w} px wide, the rows have their number of tiles");
            self.expect(&what, || list.columns(), |c| (*c == columns) == again)
                .await;
            self.at_start(&format!("after the rows are made again, {w} px wide{how}"))
                .await;
        }
    }

    /// The list is at the lower end of its scrolling, and the header of the
    /// first session, once on screen, is whole on it, no lower than on the
    /// mockup.
    async fn at_start(&self, when: &str) {
        let imp = self.imp();
        let header = || session_header(imp.shot_list.upcast_ref(), 0);
        let adjustment = imp.list_scroll.vadjustment();
        let look = || {
            let page = imp.shot_list.height() as f32;
            let bounds = header()
                .and_then(|h| h.compute_bounds(&*imp.shot_list))
                .map(|b| (b.y(), b.y() + b.height()));
            (adjustment.value(), adjustment.lower(), bounds, page)
        };
        self.expect(
            &format!(
                "the list is at its start and the header of the first session whole on \
                 screen {when}"
            ),
            look,
            |(value, lower, bounds, page)| {
                value <= lower && bounds.is_some_and(|(top, bottom)| top >= 0.0 && bottom <= *page)
            },
        )
        .await;
        // The box of the header, inside its padding.
        let gap = || {
            header()
                .and_then(|h| h.first_child())
                .and_then(|b| b.compute_bounds(&*imp.shot_list))
                .map(|b| b.y())
        };
        self.expect(
            &format!("at most {FIRST_GAP} px above the header of the first session {when}"),
            gap,
            |gap| gap.is_some_and(|gap| gap <= FIRST_GAP),
        )
        .await;
    }

    /// Scrolls the list from one end to the other, 0.4 of a page a frame,
    /// as the wheel would, and looks at each frame.
    async fn scroll_through(&self, down: bool, seen: &mut Seen) {
        let adjustment = self.imp().list_scroll.vadjustment();
        let top = adjustment.upper() - adjustment.page_size();
        self.window.leave_start();
        adjustment.set_value(if down { 0.0 } else { top });
        next_frame(&self.window).await;
        // The values the list goes through after each step, with the focus
        // then, for a jump.
        let values = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let changed = adjustment.connect_value_changed(glib::clone!(
            #[strong]
            values,
            #[weak(rename_to = window)]
            self.window,
            move |a| {
                values.borrow_mut().push(format!(
                    "{:.1} of {:.0}, page {:.0}, focus {}",
                    a.value(),
                    a.upper(),
                    a.page_size(),
                    focus_place(&window)
                ));
            }
        ));
        loop {
            let before = adjustment.value();
            let target = (before + adjustment.page_size() * if down { 0.4 } else { -0.4 })
                .round()
                .clamp(0.0, adjustment.upper() - adjustment.page_size());
            if (target - before).abs() < 1.0 {
                break;
            }
            let middle = self.middle_row((before - target) as f32);
            values.borrow_mut().clear();
            self.window.leave_start();
            adjustment.set_value(target);
            next_frame(&self.window).await;
            // A frame drawn before the list is laid out for the value has no
            // row where it was: up to three more for that layout.
            for _ in 0..3 {
                let missing = middle
                    .as_ref()
                    .is_some_and(|(shots, _)| self.row_top(shots).is_none());
                if !missing || adjustment.value() != target {
                    break;
                }
                next_frame(&self.window).await;
            }
            seen.frames += 1;
            if let Some((shots, y)) = middle {
                let moved = self.row_top(&shots).map(|after| after - y);
                let expected = (before - target) as f32;
                if moved.is_none_or(|m| (m - expected).abs() > 0.5) && seen.jumps.len() < 5 {
                    let jump = format!(
                        "at {before:.0} to {target:.0}: row {shots:?} moved {moved:?}, not \
                         {expected:.0}; now {:.1} of {:.0}, page {:.0}; values since the step \
                         {:?}; focus {} on shot {:?}; before it in the trace {:?}",
                        adjustment.value(),
                        adjustment.upper(),
                        adjustment.page_size(),
                        values.borrow(),
                        focus_place(&self.window),
                        self.window.focused_shot(),
                        self.trace.last()
                    );
                    eprintln!("harvest: tour: scroll jump: {jump}");
                    self.trace.print();
                    seen.jumps.push(jump);
                }
            }
            self.look_at_rows(seen);
        }
        adjustment.disconnect(changed);
    }

    /// A row on screen that stays on it when the list moves by `shift`, the
    /// nearest its middle: its shots and the top of it.
    fn middle_row(&self, shift: f32) -> Option<(std::ops::Range<usize>, f32)> {
        let page = self.imp().list_scroll.height() as f32;
        let middle = page / 2.0;
        rows::bound_rows(&self.imp().shot_list)
            .iter()
            .filter(|r| r.is_mapped())
            .filter_map(|r| {
                let top = self.top_of(r.upcast_ref())?;
                let after = top + shift;
                (after >= 0.0 && after + r.height() as f32 <= page).then_some((r.shots()?, top))
            })
            .min_by(|a, b| (a.1 - middle).abs().total_cmp(&(b.1 - middle).abs()))
    }

    fn row_top(&self, shots: &std::ops::Range<usize>) -> Option<f32> {
        rows::bound_rows(&self.imp().shot_list)
            .iter()
            .filter(|r| r.is_mapped() && r.shots().as_ref() == Some(shots))
            .find_map(|r| self.top_of(r.upcast_ref()))
    }

    fn top_of(&self, widget: &gtk::Widget) -> Option<f32> {
        widget
            .compute_bounds(&*self.imp().list_scroll)
            .map(|b| b.y())
    }

    /// The heights of the rows and what their tiles show.
    fn look_at_rows(&self, seen: &mut Seen) {
        let Some(list) = self.window.shown_list() else {
            return;
        };
        let selection = list.selection();
        let rows = rows::bound_rows(&self.imp().shot_list);
        // A row is measured at the width of one shown, its margins in it.
        let Some(width) = rows
            .iter()
            .find(|r| r.is_mapped() && r.shots().is_some())
            .map(|r| r.width() + 2 * ROW_MARGIN)
        else {
            return;
        };
        for row in rows.iter().filter(|r| r.shots().is_some()) {
            let tiles = row.tiles();
            let (_, measured, _, _) = row.measure(gtk::Orientation::Vertical, width);
            let held: Option<i32> = tiles
                .iter()
                .map(|t| {
                    t.measure(gtk::Orientation::Vertical, t.width() + 2 * tile::MARGIN)
                        .1
                })
                .max();
            if row.is_mapped() {
                seen.row_height = row.height();
            }
            let wrong = match held {
                Some(held) => row.is_mapped() && (held != row.height() || measured != held),
                None => seen.row_height > 0 && measured != seen.row_height,
            };
            if wrong && seen.heights.len() < 5 {
                seen.heights.push(format!(
                    "row {:?}: {} tiles {held:?}, measured {measured}, allocated {}",
                    row.shots(),
                    tiles.len(),
                    row.height()
                ));
            }
            for tile in tiles.iter().filter(|t| t.is_mapped()) {
                let Some(shot) = tile.shot() else {
                    continue;
                };
                seen.compared += 1;
                let new = Tile::default();
                if let Some(content) = list.shots().get(shot).map(|s| tile_content(shot, s)) {
                    new.set_content(content);
                }
                new.set_selected(selection.is_selected(shot));
                let focusable = tile.is_focusable() == (list.focus() == Some(shot));
                if (tile.shown() != new.shown() || !tile.picture_fits() || !focusable)
                    && seen.tiles.len() < 5
                {
                    seen.tiles.push(format!(
                        "{:?} not {:?}, its picture fits: {}, focusable: {}",
                        tile.shown(),
                        new.shown(),
                        tile.picture_fits(),
                        tile.is_focusable()
                    ));
                }
            }
        }
    }

    /// A drag from the first tile past the bottom edge: the list scrolls to
    /// its end, and all the shots get the state of the first, the last too,
    /// without a move of the pointer once it is past the edge.
    async fn drag_through(&self, n: usize) {
        let adjustment = self.imp().list_scroll.vadjustment();
        adjustment.set_value(0.0);
        self.expect(
            "the first tile is on screen",
            || (adjustment.value(), self.tile_point(0)),
            |(value, point)| *value == 0.0 && point.is_some(),
        )
        .await;
        let Some((x, y)) = self.tile_point(0) else {
            return;
        };
        let below = f64::from(self.imp().shot_list.height()) + 60.0;
        self.window.drag_begin(x, y);
        self.window.drag_to(x, below);
        let end = until(60_000, || {
            adjustment.value() >= adjustment.upper() - adjustment.page_size() - 1.0
        })
        .await;
        // The first was cleared: the range is selected.
        let reached = || {
            self.window.shown_list().map(|list| {
                let selection = list.selection();
                (0..n).take_while(|s| selection.is_selected(*s)).count()
            })
        };
        self.expect(
            "a drag past the bottom edge scrolls to the end and selects all on the way",
            || (end, reached()),
            |(end, r)| *end && *r == Some(n),
        )
        .await;
        self.window.drag_end();
        self.wheel_during_a_drag().await;
        // A press gives its tile the focus: back to the first.
        self.window.focus_shot(0);
    }

    /// The wheel during a drag, the list at its end, all selected: up by a
    /// row, then, a page from the end, down by two, so that the row of the
    /// tile pressed leaves the screen.
    async fn wheel_during_a_drag(&self) {
        self.wheel_turn(false).await;
        let adjustment = self.imp().list_scroll.vadjustment();
        let page = adjustment.upper() - adjustment.page_size() * 2.0;
        adjustment.set_value(page.max(0.0));
        next_frame(&self.window).await;
        next_frame(&self.window).await;
        self.wheel_turn(true).await;
    }

    /// One turn of the wheel during a drag: the list moves under the
    /// pointer, which stays, by as much as from the tile pressed to one in
    /// its column, the next one up or the second one down; the range
    /// follows to that tile once the rows are laid out, and the shot past
    /// it keeps its state. The drag is cancelled after it.
    async fn wheel_turn(&self, down: bool) {
        let list = &self.imp().shot_list;
        let adjustment = self.imp().list_scroll.vadjustment();
        let middle = |t: &Tile| {
            let bounds = t.compute_bounds(&**list)?;
            Some((t.shot()?, bounds.center()))
        };
        let tiles: Vec<_> = self.ordered_tiles().iter().filter_map(middle).collect();
        let height = list.height() as f32;
        let column = |c: &gtk::graphene::Point| {
            tiles
                .iter()
                .filter(|(_, a)| (a.x() - c.x()).abs() < 1.0)
                .copied()
                .collect::<Vec<_>>()
        };
        let pair = if down {
            // The first tile whose middle is on screen, and the second one
            // under it.
            tiles
                .iter()
                .find(|(_, c)| c.y() > 0.0)
                .and_then(|(shot, c)| {
                    let under = column(c)
                        .into_iter()
                        .filter(|(_, u)| u.y() > c.y())
                        .nth(1)?;
                    Some((*shot, *c, under))
                })
        } else {
            // A tile in the lower half, and the nearest one above it.
            let lower = tiles
                .iter()
                .rfind(|(_, c)| c.y() > height / 2.0 && c.y() < height * 0.8);
            lower.and_then(|(shot, c)| {
                let above = column(c)
                    .into_iter()
                    .rfind(|(_, a)| a.y() < c.y() && a.y() > 0.0)?;
                Some((*shot, *c, above))
            })
        };
        let Some((shot, point, (to, at))) = pair else {
            self.check(
                false,
                &format!("a tile and another in its column on screen: {tiles:?}"),
            );
            return;
        };
        self.window
            .drag_begin(f64::from(point.x()), f64::from(point.y()));
        adjustment.set_value(adjustment.value() + f64::from(at.y() - point.y()));
        let (first, last) = (shot.min(to), shot.max(to));
        let past = if down {
            to.checked_add(1)
        } else {
            to.checked_sub(1)
        };
        let reached = || {
            self.window.shown_list().map(|l| {
                let selection = l.selection();
                let state = selection.is_selected(shot);
                let range = (first..=last).all(|s| selection.is_selected(s) == state);
                let n = l.shots().len();
                (
                    range,
                    past.filter(|s| *s < n)
                        .map(|s| selection.is_selected(s) != state),
                )
            })
        };
        self.expect(
            &format!("the wheel during a drag: the range follows from {shot} to {to}"),
            reached,
            |r| matches!(r, Some((true, None | Some(true)))),
        )
        .await;
        self.window.drag_cancel();
    }

    /// The clickable elements of the window, each with what it is; fails
    /// on one without an expectation and on a missing expected one.
    /// `expected` comes from what the tour knows: the view and page shown,
    /// the size of the window, its sources, and the buttons that only some
    /// states show, which the scenario names where it surveys. None is read
    /// from whether the widget it names is shown, or a missing button would
    /// be missing from what is expected too.
    async fn survey(
        &self,
        place: &str,
        expected: impl Fn() -> Vec<Target>,
    ) -> Vec<(Target, gtk::Widget)> {
        self.survey_in(self.window.upcast_ref(), place, expected)
            .await
    }

    /// The same for what can be clicked in `root`. What can be clicked
    /// changes with the frames after a change of the window, and what is
    /// expected with the state of the window: both are read again each time,
    /// for up to WAIT ms until they agree, and a failure says when they never
    /// did.
    async fn survey_in(
        &self,
        root: &gtk::Widget,
        place: &str,
        expected: impl Fn() -> Vec<Target>,
    ) -> Vec<(Target, gtk::Widget)> {
        let as_expected = || {
            let expected = expected();
            let targets: Option<Vec<Target>> = clickables(root)
                .iter()
                .map(|widget| self.clickable_target(widget))
                .collect();
            targets.is_some_and(|targets| {
                expected.iter().all(|t| targets.contains(t))
                    && targets.iter().all(|t| expected.contains(t))
            })
        };
        let late = if until(WAIT, as_expected).await {
            String::new()
        } else {
            format!(", not within {} s", WAIT / 1_000)
        };
        // What is expected then, from the state of the window.
        let expected = expected();
        let mut found = Vec::new();
        for widget in clickables(root) {
            match self.clickable_target(&widget) {
                Some(target) => found.push((target, widget)),
                None => self.check(
                    false,
                    &format!("{place}: no expectation for {}{late}", describe(&widget)),
                ),
            }
        }
        let targets: Vec<&Target> = found.iter().map(|(t, _)| t).collect();
        for target in &expected {
            let shown = targets.contains(&target);
            let when = if shown { "" } else { late.as_str() };
            self.check(shown, &format!("{place}: {target:?} can be clicked{when}"));
        }
        for target in &targets {
            if !expected.contains(target) {
                self.check(
                    false,
                    &format!("{place}: {target:?} is not expected here{late}"),
                );
            }
        }
        // Alt and a letter takes one button of what is shown.
        let clashes = mnemonic_clashes(root);
        if !clashes.is_empty() {
            self.check(
                false,
                &format!("{place}: each key takes one button: {clashes:?}"),
            );
        }
        found
    }

    /// What the clickable `widget` is: the only link is the one to the
    /// tokens, wherever it is.
    fn clickable_target(&self, widget: &gtk::Widget) -> Option<Target> {
        if is_link(widget) {
            Some(Target::TokensLink)
        } else if widget == self.imp().auto_banner.upcast_ref::<gtk::Widget>()
            || widget.is_ancestor(&*self.imp().auto_banner)
        {
            Some(Target::BannerImport)
        } else if (widget.dynamic_cast_ref::<gtk::Actionable>())
            .and_then(|a| a.action_name())
            .is_some_and(|action| action == "win.toggle-large")
        {
            Some(Target::LargeCheck)
        } else {
            self.target(widget)
        }
    }

    fn target(&self, widget: &gtk::Widget) -> Option<Target> {
        let imp = self.imp();
        if self.is_toast_or_renaming(widget) {
            return self.toast_or_rename_target(widget);
        }
        if let Some(dialog) = self.window.open_preferences()
            && widget.is_ancestor(&dialog)
        {
            return preferences::target(widget, &dialog);
        }
        let panel = self.window.import_panel();
        let template = panel.imp().template_row.upcast_ref::<gtk::Widget>();
        if widget == template || widget.is_ancestor(template) {
            let button = widget
                .dynamic_cast_ref::<gtk::Actionable>()
                .is_some_and(|a| a.action_name().as_deref() == Some("win.preferences"));
            return Some(if button {
                Target::EditTemplate
            } else {
                Target::Template
            });
        }
        if panel
            .recent_list()
            .is_some_and(|list| widget.is_ancestor(&list))
        {
            return Some(Target::RecentName);
        }
        if widget.is_ancestor(&*panel.imp().saved_box) {
            return Some(Target::SavedChoice);
        }
        if let Some(row) = widget.downcast_ref::<adw::EntryRow>() {
            return row.is_ancestor(panel).then_some(Target::PatternEntry);
        }
        if widget.is_ancestor(&*panel.imp().presets) {
            return Some(Target::Preset);
        }
        if widget == panel.imp().start_button.upcast_ref::<gtk::Widget>() {
            return Some(Target::StartImport);
        }
        let upload = panel.imp().upload_row.upcast_ref::<gtk::Widget>();
        if widget == upload || widget.is_ancestor(upload) {
            return Some(Target::UploadSwitch);
        }
        let eject = panel.imp().eject_row.upcast_ref::<gtk::Widget>();
        if widget == eject || widget.is_ancestor(eject) {
            return Some(Target::EjectSwitch);
        }
        for summary in [&imp.summary_page, &imp.journal_summary] {
            for (button, target) in upload_buttons(summary) {
                if *widget == button || widget.is_ancestor(&button) {
                    return Some(target);
                }
            }
        }
        if let Some(row) = widget.downcast_ref::<gtk::ListBoxRow>() {
            if !row.is_ancestor(&*imp.sidebar) {
                return None;
            }
            let title = texts(widget).into_iter().next()?;
            return Some(
                if Some(title.as_str()) == imp.destination_item.title().as_deref() {
                    Target::Destination
                } else {
                    Target::Source(title)
                },
            );
        }
        if widget == imp.sidebar_button.upcast_ref::<gtk::Widget>() {
            return Some(Target::ShowSidebar);
        }
        if widget.is::<Tile>() {
            return Some(Target::Tile);
        }
        if widget.widget_name() == super::journal::ROW_NAME {
            return Some(Target::JournalRow);
        }
        if widget == imp.journal_back.upcast_ref::<gtk::Widget>() {
            return Some(Target::JournalBack);
        }
        if let Some(menu) = widget.parent().and_downcast::<gtk::MenuButton>() {
            return if menu.is_primary() {
                Some(Target::MainMenu)
            } else {
                menu.is_ancestor(&*imp.selection_bar)
                    .then_some(Target::SelectionMenu)
            };
        }
        let switcher = widget
            .ancestor(adw::ViewSwitcher::static_type())
            .or_else(|| widget.ancestor(adw::ViewSwitcherBar::static_type()));
        if switcher.is_some() {
            return texts(widget).into_iter().next().map(Target::View);
        }
        if widget.is_ancestor(&*imp.sidebar)
            && (widget.downcast_ref::<gtk::Button>())
                .is_some_and(|b| b.icon_name().as_deref() == Some("media-eject-symbolic"))
        {
            return Some(Target::EjectInSidebar);
        }
        let action = widget
            .dynamic_cast_ref::<gtk::Actionable>()
            .and_then(|a| a.action_name())?;
        match action.as_str() {
            "win.open-renamed" => Some(Target::RenamedOpen),
            "win.undo-rename-id" => Some(Target::RenamedUndo),
            "window.close" | "sheet.close" => Some(Target::Close),
            "win.toggle-session" => Some(Target::SessionCheck),
            "win.import" => Some(Target::Import),
            "win.hide-imported" => Some(Target::ShowImported),
            "win.close-import" => Some(Target::ClosePanel),
            "win.stop-import" => Some(Target::StopImport),
            "win.close-summary" => Some(Target::CloseSummary),
            "win.resume-import" => Some(Target::ResumeImport),
            "win.finish-import" | "win.try-import-again" => {
                Some(if widget.is_ancestor(&*imp.journal_list) {
                    Target::JournalFinish
                } else {
                    Target::JournalGoOn
                })
            }
            "win.abandon-import" => Some(Target::JournalAbandon),
            "win.open-destination" if widget.is_ancestor(&*imp.summary_page) => {
                Some(Target::OpenCopies)
            }
            "win.open-destination" => Some(Target::JournalOpen),
            "win.eject" => Some(Target::EjectCard),
            "win.delete-from-card" => Some(Target::DeleteFromCard),
            "win.stop-deleting" => Some(Target::StopDeleting),
            "win.choose-destination" => Some(Target::ChangeDestination),
            "win.choose-folder" if widget.is_ancestor(&*imp.source_stack) => {
                Some(Target::EmptyChooseFolder)
            }
            "win.choose-folder"
                if widget == imp.choose_folder_button.upcast_ref::<gtk::Widget>() =>
            {
                Some(Target::ChooseFolder)
            }
            _ => None,
        }
    }

    /// The sidebar, when it shows, with the sources: on each view but that
    /// of the renaming with a folder (D82).
    fn sources_targets(&self) -> Vec<Target> {
        let imp = self.imp();
        if !imp.split_view.shows_sidebar() {
            return Vec::new();
        }
        let mut targets = vec![Target::ChooseFolder, Target::Destination];
        targets.extend(self.card.clone().map(Target::Source));
        targets.extend(self.card.iter().map(|_| Target::EjectInSidebar));
        let titles = self.sidebar_titles();
        let second = self.second.clone().filter(|name| titles.contains(name));
        targets.extend(second.iter().map(|_| Target::EjectInSidebar));
        targets.extend(second.map(Target::Source));
        targets.extend(self.listed_folder().map(Target::Source));
        targets
    }

    /// What can be clicked on the Import view, with `shown`.
    fn import_targets(&self, shown: &[Target]) -> Vec<Target> {
        let mut targets = self.header_targets();
        targets.extend_from_slice(shown);
        if self.window.width() < 1000 {
            targets.push(Target::ShowSidebar);
        }
        targets.extend(self.sources_targets());
        if self.page() == "empty" {
            targets.push(Target::EmptyChooseFolder);
        }
        if self.page() == "files" {
            targets.push(Target::Tile);
            targets.push(Target::SessionCheck);
            targets.push(Target::SelectionMenu);
            targets.push(Target::Import);
        }
        match self.page().as_str() {
            "progress" => targets.push(Target::StopImport),
            "summary" => {
                targets.push(Target::CloseSummary);
                targets.push(Target::OpenCopies);
            }
            _ => {}
        }
        if self.window.import_is_open() {
            targets.extend([
                Target::ClosePanel,
                Target::ChangeDestination,
                Target::Preset,
                Target::PatternEntry,
                Target::TokensLink,
                Target::Template,
                Target::EditTemplate,
                Target::StartImport,
            ]);
        }
        targets
    }

    fn header_targets(&self) -> Vec<Target> {
        let mut targets = vec![Target::MainMenu, Target::Close];
        // The views are at the bottom of a narrow window; in a wide one the
        // title of the details in the Log takes their place.
        if self.window.width() <= 600 || !self.shows_title() {
            targets.extend(self.view_titles().into_iter().map(Target::View));
        }
        targets
    }

    /// The header bar is laid out as in the apps of GNOME (D80): the view
    /// switcher, or the title, in its middle, and the main menu after it,
    /// right before the button that closes the window.
    async fn header_bar(&self) {
        let imp = self.imp();
        let bar = imp.title_stack.ancestor(adw::HeaderBar::static_type());
        let Some(bar) = bar else {
            self.check(false, "the window has a header bar");
            return;
        };
        let place = |widget: &gtk::Widget| {
            let bounds = widget.compute_bounds(&bar)?;
            Some((bounds.x(), bounds.x() + bounds.width()))
        };
        let icon = |name: &str| {
            find_all::<gtk::Image>(&bar)
                .into_iter()
                .find(|image| image.is_mapped() && image.icon_name().as_deref() == Some(name))
                .and_then(|image| place(image.upcast_ref()))
        };
        let seen = || {
            let middle: &gtk::Widget = if self.window.width() <= 600 {
                imp.window_title.upcast_ref()
            } else {
                imp.view_switcher.upcast_ref()
            };
            (
                middle.is_mapped(),
                place(middle),
                icon("open-menu-symbolic"),
                icon("window-close-symbolic"),
                bar.width() as f32,
            )
        };
        self.expect(
            "the views or the title are in the middle of the header bar, the menu before the buttons of the window",
            seen,
            |(mapped, middle, menu, close, width)| {
                let (Some(middle), Some(menu), Some(close)) = (middle, menu, close) else {
                    return false;
                };
                // Moved from the middle only where the buttons need it.
                let off = ((middle.0 + middle.1) / 2.0 - width / 2.0).abs();
                let off_at_most = if *width > 600.0 { 1.0 } else { 40.0 };
                *mapped && off <= off_at_most && middle.1 <= menu.0 && menu.1 <= close.0
                    && close.0 - menu.1 < 48.0
            },
        )
        .await;
    }

    fn view_titles(&self) -> Vec<String> {
        let pages = self.imp().view_stack.pages();
        (0..pages.n_items())
            .filter_map(|i| pages.item(i).and_downcast::<adw::ViewStackPage>())
            .filter_map(|page| page.title().map(|t| t.to_string()))
            .collect()
    }

    fn sidebar_titles(&self) -> Vec<String> {
        let imp = self.imp();
        let items = imp.sidebar.items();
        (0..items.n_items())
            .filter_map(|i| items.item(i).and_downcast::<adw::SidebarItem>())
            .filter_map(|item| item.title().map(|t| t.to_string()))
            .collect()
    }

    /// The folder, while it is in the sidebar.
    fn listed_folder(&self) -> Option<String> {
        self.folder
            .clone()
            .filter(|f| self.sidebar_titles().contains(f))
    }

    /// Shows the sidebar of a narrow window with its button, then finds
    /// `target` in it.
    async fn in_sidebar(&self, target: &Target) -> Option<gtk::Widget> {
        let imp = self.imp();
        if imp.split_view.is_collapsed() && !imp.split_view.shows_sidebar() {
            let place = "the Import view, sidebar hidden";
            let found = self.survey(place, || self.import_targets(&[])).await;
            let button = found
                .into_iter()
                .find(|(t, _)| *t == Target::ShowSidebar)?
                .1;
            button.activate();
            let shown = until(WAIT, || imp.split_view.shows_sidebar()).await;
            self.check(shown, "the sidebar button shows the sidebar");
        }
        let place = "the Import view";
        let found = self.survey(place, || self.import_targets(&[])).await;
        let widget = found.into_iter().find(|(t, _)| t == target).map(|(_, w)| w);
        if widget.is_none() {
            self.check(false, &format!("{target:?} is in the sidebar"));
        }
        widget
    }

    /// The sources in the sidebar: each shows its files.
    async fn sources(&self) {
        let names: Vec<String> = self.card.iter().chain(&self.folder).cloned().collect();
        for name in names {
            let Some(row) = self.in_sidebar(&Target::Source(name.clone())).await else {
                continue;
            };
            row.activate();
            let shown = until(WAIT, || self.title() == name && self.page() == "files").await;
            self.check(shown, &format!("{name} in the sidebar shows its files"));
            if shown {
                self.files().await;
            }
            self.hides_over_content();
        }
        self.choosers().await;
    }

    /// In a narrow window the sidebar goes once a choice is made.
    fn hides_over_content(&self) {
        let split = &self.imp().split_view;
        if split.is_collapsed() {
            self.check(
                !split.shows_sidebar(),
                "the sidebar over the content hides after a click",
            );
        }
    }

    /// "Choose Folder…" and the destination open a folder chooser and the
    /// source shown stays.
    async fn choosers(&self) {
        let cases = [
            (Target::ChooseFolder, choose_folder_title()),
            (Target::Destination, choose_destination_title()),
        ];
        for (target, title) in cases {
            let Some(row) = self.in_sidebar(&target).await else {
                continue;
            };
            let before = self.title();
            row.activate();
            self.chooser(&format!("{target:?}"), &title).await;
            self.check(
                self.title() == before,
                &format!("after {target:?} the window still shows {before}"),
            );
            self.hides_over_content();
        }
    }

    /// A folder chooser titled `title` opens; the tour closes it. In a
    /// sandbox the portal opens it and the app has no window of it:
    /// `HARVEST_TOUR_PORTAL` is what the portal was asked.
    async fn chooser(&self, what: &str, title: &str) {
        if let Some(portal) = var("HARVEST_TOUR_PORTAL") {
            let nth = self.choosers.get();
            self.choosers.set(nth + 1);
            let asked = || {
                let said = std::fs::read_to_string(&portal).unwrap_or_default();
                let mut asked = said.lines().filter_map(|l| l.strip_prefix("OpenFile: "));
                asked.nth(nth).map(str::to_owned)
            };
            until(WAIT, || asked().is_some()).await;
            self.check(
                asked().as_deref() == Some(title),
                &format!(
                    "{what} asks the portal for a chooser titled {title:?}: {asked:?}",
                    asked = asked()
                ),
            );
            // The portal says that it was dismissed.
            pause(SETTLE).await;
            return;
        }
        let main: &gtk::Window = self.window.upcast_ref();
        let other = || {
            let toplevels = gtk::Window::toplevels();
            (0..toplevels.n_items())
                .filter_map(|i| toplevels.item(i).and_downcast::<gtk::Window>())
                .find(|w| w != main && w.is_visible())
        };
        let opened = until(WAIT, || other().is_some()).await;
        let dialog = other();
        let seen = dialog
            .as_ref()
            .and_then(|d| d.title())
            .map(|t| t.to_string())
            .unwrap_or_default();
        self.check(
            opened && seen == title,
            &format!("{what} opens a folder chooser titled {title:?}: {seen:?}"),
        );
        if let Some(dialog) = dialog {
            // GTK 4.24 crashes when a chooser closes while the bar of the
            // path of its folder is still being made (GTK#8534): it is
            // closed once made.
            let made = until(WAIT, || path_made(&dialog)).await;
            self.check(
                made,
                &format!("the chooser of {what} shows the path of its folder"),
            );
            dialog.close();
            let closed = until(WAIT, || other().is_none()).await;
            self.check(closed, &format!("the chooser of {what} closes"));
        }
    }

    /// The folder goes with "Remove from List" in the menu of its section;
    /// the card is shown then.
    async fn remove_folder(&self) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let imp = self.imp();
        let actions = imp
            .folders_section
            .menu_model()
            .map(|m| menu_actions(&m))
            .unwrap_or_default();
        self.check(
            actions == ["win.remove-folder"],
            &format!("the menu of the folders has \"Remove from List\": {actions:?}"),
        );
        let gone = self.remove_from_list(&folder).await;
        self.check(gone, &format!("\"Remove from List\" removes {folder}"));
        if let Some(card) = &self.card {
            let shown = until(WAIT, || self.title() == *card && self.page() == "files").await;
            self.check(shown, &format!("{card} is shown after {folder} is removed"));
            if shown {
                self.files().await;
            }
        }
    }

    /// "Remove from List" in the menu of the folder `folder` of the
    /// sidebar; true once it is gone from the sidebar.
    async fn remove_from_list(&self, folder: &str) -> bool {
        let imp = self.imp();
        let items = imp.sidebar.items();
        let item = (0..items.n_items())
            .filter_map(|i| items.item(i).and_downcast::<adw::SidebarItem>())
            .find(|item| item.title().as_deref() == Some(folder));
        let Some(item) = item else {
            self.check(false, &format!("{folder} is in the sidebar"));
            return false;
        };
        // What a right click on the item does before the menu opens.
        imp.sidebar
            .emit_by_name::<()>("setup-menu", &[&Some(item.clone())]);
        if let Err(e) = WidgetExt::activate_action(&self.window, "win.remove-folder", None) {
            self.check(false, &format!("\"Remove from List\" can be clicked: {e}"));
            return false;
        }
        until(WAIT, || !self.sidebar_titles().iter().any(|t| t == folder)).await
    }

    /// The test of load: `STRESS_REMOVALS` folders of
    /// `HARVEST_TOUR_FOLDERS`, in the order of their names, each added and
    /// shown, then removed from the list after 0 to `STRESS_WAIT` ms,
    /// while the thumbnail threads make the thumbnails of its files. The
    /// card is shown after each removal, as when a folder is removed.
    async fn stress(&self) {
        self.window_shown().await;
        let mut folders: Vec<std::path::PathBuf> = var("HARVEST_TOUR_FOLDERS")
            .and_then(|root| std::fs::read_dir(root).ok())
            .into_iter()
            .flatten()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.is_dir())
            .collect();
        folders.sort();
        self.check(
            folders.len() >= STRESS_REMOVALS,
            &format!("{STRESS_REMOVALS} folders to remove: {}", folders.len()),
        );
        let mut random = Random::new();
        for (n, path) in folders.iter().take(STRESS_REMOVALS).enumerate() {
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            self.window.add_folder(path.clone());
            let shown = until(WAIT, || self.title() == name && self.page() == "files").await;
            if !shown {
                self.check(false, &format!("{name} is shown"));
                break;
            }
            pause(random.below(STRESS_WAIT + 1)).await;
            if !self.remove_from_list(&name).await {
                self.check(false, &format!("{name} is removed"));
                break;
            }
            if (n + 1) % 10 == 0 {
                eprintln!("harvest: tour: stress: {} folders removed", n + 1);
            }
        }
        pause(SETTLE).await;
        self.finish();
    }

    /// The state of the latest import.
    fn latest_state(&self) -> Option<ImportState> {
        self.window
            .with_database(|db| db.import_state(db.latest_import().ok().flatten()?).ok()?)
            .flatten()
    }

    /// Stops the import at random moments and resumes it until it is done.
    /// `false` when it does not get there.
    async fn stop_and_resume(&self, random: &mut Random) -> bool {
        for _ in 0..STRESS_STOPS {
            pause(random.below(STRESS_WAIT + 1)).await;
            if self.window.import_is_running() {
                self.activate("win.stop-import");
            }
            if !until(60_000, || !self.window.import_is_running()).await {
                return false;
            }
            pause(20).await;
            match self.latest_state() {
                Some(ImportState::Finished) => return true,
                Some(ImportState::Interrupted) => {}
                other => {
                    eprintln!("harvest: tour: stress: an import is {other:?}");
                    return false;
                }
            }
            self.activate("win.resume-import");
            let going = until(WAIT, || {
                self.window.import_is_running()
                    || self.latest_state() == Some(ImportState::Finished)
            })
            .await;
            if !going {
                return false;
            }
        }
        false
    }

    /// Every file of the latest import is verified, with the bytes and time
    /// of the card, and nothing temporary is left.
    fn all_copies_right(&self, root: &std::path::Path, destination: &std::path::Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let records = self.latest_files();
        let time = |p: &std::path::Path| {
            std::fs::metadata(p)
                .map(|m| (m.mtime(), m.mtime_nsec()))
                .ok()
        };
        let right = !records.is_empty()
            && records.iter().all(|r| {
                let (from, to) = (root.join(&r.source_path), destination.join(&r.target_path));
                r.state.has_copy()
                    && time(&from).is_some()
                    && time(&from) == time(&to)
                    && std::fs::read(&from).ok() == std::fs::read(&to).ok()
            });
        let mut left = vec![destination.to_owned()];
        let mut temporary = 0;
        while let Some(folder) = left.pop() {
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    left.push(path);
                } else if path.to_string_lossy().ends_with(".part") {
                    temporary += 1;
                }
            }
        }
        right && temporary == 0
    }

    /// The test of load of an import (`build-aux/obciazenie.sh`, e).
    async fn stress_import(&self) {
        self.window_shown().await;
        let shown = until(60_000, || self.page() == "files").await;
        self.check(shown, "the large card is shown");
        let root = self.window.shown_source_path();
        let Some(root) = root else {
            self.check(false, "the card has a folder");
            self.finish();
            return;
        };
        let settings = self.window.settings().clone();
        let base = self.window.destination();
        let mut random = Random::new();
        for n in 0..STRESS_IMPORTS {
            let destination = base.join(format!("stress-{n}"));
            let set = settings.set_string("destination-folder", &destination.to_string_lossy());
            self.check(set.is_ok(), "the destination of the import is set");
            slow::DELAY_MS.store(random.below(6), Ordering::Relaxed);
            // The import before cleared the shots.
            self.activate("win.select-all");
            self.activate("win.start-import");
            let started = until(WAIT, || self.window.import_is_running()).await;
            self.check(started, &format!("import {n} starts"));
            let done = self.stop_and_resume(&mut random).await;
            self.check(done, &format!("import {n} gets to its end"));
            let summary = until(WAIT, || self.page() == "summary").await;
            self.check(summary, &format!("import {n} ends with its summary"));
            self.check(
                self.all_copies_right(&root, &destination),
                &format!("import {n}: every copy is right and nothing is left"),
            );
            self.activate("win.close-summary");
            let back = until(WAIT, || self.page() == "files").await;
            self.check(back, &format!("import {n}: back to the shots"));
            eprintln!("harvest: tour: stress: {} imports done", n + 1);
        }
        slow::DELAY_MS.store(0, Ordering::Relaxed);
        pause(SETTLE).await;
        self.finish();
    }

    /// The photos on disk under load: in each round a pass over
    /// `HARVEST_TOUR_FOLDERS` while its files are removed, copied, renamed
    /// and made longer at random, and the card is imported; the pass waits
    /// for the import (D49). A quiet pass then leaves the photos on disk as
    /// the files are, the copies of the imports with their sums, and every
    /// shot of the card recognized (D46).
    async fn stress_disk(&self) {
        self.window_shown().await;
        let shown = until(60_000, || self.page() == "files").await;
        self.check(shown, "the large card is shown");
        let (Some(root), Some(folder)) = (
            self.window.shown_source_path(),
            var("HARVEST_TOUR_FOLDERS").map(std::path::PathBuf::from),
        ) else {
            self.check(false, "the card and the folder are there");
            self.finish();
            return;
        };
        let settings = self.window.settings().clone();
        // Not in the folder: ramfs tells no free space.
        let base = self.window.destination();
        let mut random = Random::new();
        for n in 0..STRESS_PASSES {
            let destination = base.join(format!("import-{n}"));
            let set = settings.set_string("destination-folder", &destination.to_string_lossy());
            self.check(set.is_ok(), "the destination of the import is set");
            self.activate("win.select-all");
            slow::DELAY_MS.store(5, Ordering::Relaxed);
            let mut files: Vec<std::path::PathBuf> = media_under(&folder).into_keys().collect();
            // All are to be read again.
            let longer = files.iter().all(|file| make_longer(file).is_ok());
            self.check(
                longer,
                &format!("{} files changed before pass {n}", files.len()),
            );
            let told = self.window.look_through_again(vec![folder.clone()]);
            let progress = || self.window.imp().browsing_progress.get();
            let reading = until(WAIT, || progress().is_some_and(|(done, _)| done > 0)).await;
            self.check(reading, &format!("pass {n} reads the files"));
            self.activate("win.start-import");
            let started = until(WAIT, || self.window.import_is_running()).await;
            self.check(
                started && progress().is_some(),
                &format!("import {n} starts during the pass"),
            );
            pause(100).await;
            let before = progress();

            let (mut changes, mut over, mut waited) = (0, false, true);
            let deadline = std::time::Instant::now() + Duration::from_secs(120);
            while (!over || self.window.import_is_running()) && std::time::Instant::now() < deadline
            {
                if change_a_file(&mut files, &mut random, changes) {
                    changes += 1;
                }
                if self.window.import_is_running() {
                    waited &= progress() == before && !over;
                }
                pause(random.below(STRESS_CHANGE)).await;
                over |= told.try_recv().is_ok();
            }
            slow::DELAY_MS.store(0, Ordering::Relaxed);
            self.check(
                over && changes > 100,
                &format!("pass {n} ends, {changes} changes of the files under way"),
            );
            self.check(waited, &format!("pass {n} waits while the import runs"));
            let summary = until(60_000, || self.page() == "summary").await;
            self.check(
                summary && self.all_copies_right(&root, &destination),
                &format!("import {n}: every copy is right and nothing is left"),
            );
            self.activate("win.close-summary");
            let back = until(WAIT, || self.page() == "files").await;
            self.check(back, &format!("import {n}: back to the shots"));

            let quiet = self.window.look_through_again(vec![folder.clone()]);
            let _ = quiet.recv().await;
            self.check(
                self.disk_is_as_the_files_are(&[&folder, &base]),
                &format!("after a quiet pass {n} the photos on disk are the files"),
            );
            let recognized = until(WAIT, || {
                self.window
                    .shown_list()
                    .is_some_and(|l| l.shots().iter().all(crate::shots::Shot::imported))
            })
            .await;
            self.check(
                recognized,
                &format!("after pass {n} every shot of the card is imported already"),
            );
            eprintln!("harvest: tour: stress: {} passes done", n + 1);
        }
        pause(SETTLE).await;
        self.finish();
    }

    /// The photos on disk are the files under `folders`, with their sizes
    /// and times; the copies of the imports have their sums.
    fn disk_is_as_the_files_are(&self, folders: &[&std::path::Path]) -> bool {
        let rows = self
            .window
            .with_database(|db| db.photos_on_disk())
            .and_then(Result::ok)
            .unwrap_or_default();
        let files: std::collections::BTreeMap<_, _> =
            folders.iter().flat_map(|f| media_under(f)).collect();
        let listed: std::collections::BTreeMap<_, _> = rows
            .iter()
            .map(|r| (std::path::PathBuf::from(&r.path), (r.size, r.mtime_ns)))
            .collect();
        for (path, what) in &listed {
            if files.get(path) != Some(what) {
                eprintln!(
                    "harvest: tour: stress: {} is {what:?} in the table",
                    path.display()
                );
            }
        }
        for path in files.keys().filter(|p| !listed.contains_key(*p)) {
            eprintln!(
                "harvest: tour: stress: {} is not in the table",
                path.display()
            );
        }
        let copies = rows.iter().filter(|r| r.path.contains("/import-"));
        let without: Vec<&str> = copies
            .filter(|r| r.sha1.is_none())
            .map(|r| r.path.as_str())
            .collect();
        for path in &without {
            eprintln!("harvest: tour: stress: {path} has no sum");
        }
        listed == files && without.is_empty()
    }

    /// The main menu opens with its items; "Refresh" reads the folder
    /// shown again, the others open their dialogs.
    async fn menu(&self) {
        let place = "the Import view";
        let found = self.survey(place, || self.import_targets(&[])).await;
        let Some(button) = found
            .into_iter()
            .find(|(t, _)| *t == Target::MainMenu)
            .and_then(|(_, w)| w.parent().and_downcast::<gtk::MenuButton>())
        else {
            return;
        };
        let actions = button
            .menu_model()
            .map(|m| menu_actions(&m))
            .unwrap_or_default();
        let expected = [
            "win.refresh",
            "win.preferences",
            "app.shortcuts",
            "app.about",
        ];
        self.check(
            actions == expected,
            &format!("the main menu has {expected:?}: {actions:?}"),
        );
        // The popover itself is not opened: on the invisible X server it
        // warns of its frames. Its items run their actions.
        for action in actions {
            match action.as_str() {
                "win.refresh" => self.refresh().await,
                "win.preferences" => {
                    self.preferences().await;
                    if self.page() == "files" {
                        self.uploading().await;
                    }
                }
                _ => self.dialog(&action).await,
            }
        }
    }

    /// "Refresh" reads a folder again; with no folder shown it does nothing.
    async fn refresh(&self) {
        let before = self.page();
        if self.folder.is_some() {
            // Cleared before, it stays cleared after.
            self.click_tile(0).await;
        }
        if let Err(e) = WidgetExt::activate_action(&self.window, "win.refresh", None) {
            self.check(false, &format!("win.refresh: {e}"));
            return;
        }
        if self.folder.is_some() {
            let read = self.page() == "scanning";
            let done = until(WAIT, || self.page() == "files").await;
            self.check(read && done, "\"Refresh\" reads the folder again");
            self.files().await;
            self.expect(
                "the first shot stays cleared after \"Refresh\"",
                || self.ordered_tiles().first().map(|t| t.is_selected()),
                |selected| *selected == Some(false),
            )
            .await;
            self.activate("win.select-all");
        } else {
            pause(200).await;
            self.check(
                self.page() == before,
                "\"Refresh\" does nothing without a folder shown",
            );
        }
    }

    async fn dialog(&self, action: &str) {
        if let Err(e) = WidgetExt::activate_action(&self.window, action, None) {
            self.check(false, &format!("{action}: {e}"));
            return;
        }
        let opened = until(WAIT, || self.window.visible_dialog().is_some()).await;
        let dialog = self.window.visible_dialog();
        let right = match action {
            "app.about" => dialog.as_ref().is_some_and(|d| d.is::<adw::AboutDialog>()),
            "app.shortcuts" => dialog
                .as_ref()
                .is_some_and(|d| d.is::<adw::ShortcutsDialog>()),
            _ => false,
        };
        self.check(opened && right, &format!("{action} opens its dialog"));
        if action == "app.shortcuts" {
            // Ctrl+Z of the Rename view is listed too, once the dialog has
            // made its rows.
            let titles = || -> Vec<String> {
                dialog
                    .as_ref()
                    .map(|d| find_all::<gtk::Label>(d.upcast_ref()))
                    .unwrap_or_default()
                    .iter()
                    .map(|l| l.label().to_string())
                    .collect()
            };
            let listed = until(WAIT, || {
                titles()
                    .iter()
                    .any(|t| t == "Undo the Last Rename" || t == "Cofnięcie ostatniej zmiany nazw")
            })
            .await;
            self.check(
                listed,
                &format!(
                    "the keyboard shortcuts list Ctrl+Z, which undoes the last rename: {} labels",
                    titles().len()
                ),
            );
        }
        if let Some(dialog) = dialog {
            dialog.close();
            self.expect(
                &format!("the dialog of {action} closes"),
                || (self.window.visible_dialog().is_some(), dialog.is_mapped()),
                |(open, shown)| !open && !shown,
            )
            .await;
        }
    }

    /// The button of the empty state opens a folder chooser.
    async fn empty(&self) {
        let found = self
            .survey("the empty state", || self.import_targets(&[]))
            .await;
        let Some(button) = found
            .into_iter()
            .find(|(t, _)| *t == Target::EmptyChooseFolder)
            .map(|(_, w)| w)
        else {
            return;
        };
        button.activate();
        self.chooser("the button of the empty state", &choose_folder_title())
            .await;
        // Before the first rename of the tour.
        self.window.show_view("log");
        self.log_read().await;
        let page = self.imp().journal_stack.visible_child_name();
        self.check(
            page.as_deref() == Some("empty"),
            &format!("the Log says that it is empty: {page:?}"),
        );
        self.window.show_view("import");
    }

    /// The sidebar goes from the top of a wide window to its bottom, 320 px
    /// wide on each view, and the view switcher is in the middle of the
    /// content beside it, in one place on all of them (D82).
    async fn one_layout(&self, view: &str) {
        if self.window.width() < 1000 {
            return;
        }
        let imp = self.imp();
        let place = |widget: &gtk::Widget| {
            (widget.compute_bounds(&self.window))
                .map(|at| [at.x(), at.y(), at.x() + at.width(), at.y() + at.height()])
        };
        self.expect(
            &format!("the {view} view has the sidebar beside it from top to bottom, and the views in the middle of the rest"),
            || {
                let side = (imp.choose_folder_button).ancestor(adw::ToolbarView::static_type());
                (
                    side.and_then(|side| place(&side)),
                    place(imp.view_switcher.upcast_ref()),
                    [self.window.width() as f32, self.window.height() as f32],
                )
            },
            |(side, views, [width, height])| {
                let (Some(side), Some(views)) = (side, views) else {
                    return false;
                };
                let middle = (views[0] + views[2]) / 2.0;
                let near = |a: f32, b: f32| (a - b).abs() <= 1.0;
                near(side[0], 0.0) && near(side[1], 0.0)
                    && near(side[2], 320.0) && near(side[3], *height)
                    && near(middle, f32::midpoint(320.0, *width))
            },
        )
        .await;
    }

    /// The sidebar hides behind its button in a window up to 999 px wide,
    /// and is beside the content from 1000 px on (D82); then the window has
    /// its size again.
    async fn sidebar_at_its_width(&self) {
        let (width, height) = self.window.default_size();
        let shadow = width - self.window.width();
        let split = &self.imp().split_view;
        for (w, hidden) in [
            (901, true),
            (950, true),
            (999, true),
            (1000, false),
            (1001, false),
        ] {
            self.window.set_default_size(w + shadow, height);
            let what = if hidden {
                "hides"
            } else {
                "is beside the content"
            };
            self.expect(
                &format!("at {w} px the sidebar {what}"),
                || (self.window.width(), split.is_collapsed()),
                |(now, collapsed)| *now == w && *collapsed == hidden,
            )
            .await;
        }
        self.window.set_default_size(width, height);
        self.expect(
            "the window has its width again",
            || self.window.width(),
            |now| *now == width - shadow,
        )
        .await;
        next_frame(&self.window).await;
    }

    /// Each view of the switcher shows itself, in one layout. The Import
    /// view comes last.
    async fn views(&self) {
        self.header_bar().await;
        self.sidebar_at_its_width().await;
        let titles = self.view_titles();
        let mut order: Vec<&String> = titles.iter().skip(1).collect();
        order.extend(titles.first());
        for title in order {
            let import = Some(title) == titles.first();
            let place = "before the views";
            let found = self.survey(place, || self.current_targets(&[])).await;
            let Some(button) = found
                .into_iter()
                .find(|(t, _)| *t == Target::View(title.clone()))
                .map(|(_, w)| w)
            else {
                continue;
            };
            button.activate();
            let stack = &self.imp().view_stack;
            let shown = until(WAIT, || {
                stack
                    .visible_child()
                    .map(|c| stack.page(&c).title().as_deref() == Some(title.as_str()))
                    .unwrap_or(false)
            })
            .await;
            self.check(shown, &format!("the view switcher shows {title}"));
            self.one_layout(title).await;
            let bar = || {
                let with_shots = import && self.page() == "files";
                (self.imp().selection_bar.is_visible(), with_shots)
            };
            self.expect(
                &format!("the bar shows on {title} only with shots"),
                bar,
                |(bar, with_shots)| bar == with_shots,
            )
            .await;
            if import {
                let expected = self.card.clone().or_else(|| self.listed_folder());
                if let Some(name) = expected {
                    self.check(
                        self.title() == name,
                        &format!("the Import view names {name}"),
                    );
                }
            } else {
                self.check(
                    self.title() == app_name(),
                    &format!("{title} has the title of the application"),
                );
            }
            self.survey(&format!("the {title} view"), || self.current_targets(&[]))
                .await;
            if stack.visible_child_name().as_deref() == Some("log") {
                self.journal().await;
                self.sources_from_the_log().await;
            }
            if stack.visible_child_name().as_deref() == Some("rename") {
                self.renaming().await;
            }
        }
    }

    /// On the Log no source is selected, and one clicked there is shown on
    /// the Import view (D82), the one shown before too, or a folder dropped;
    /// then the Log is back.
    async fn sources_from_the_log(&self) {
        let imp = self.imp();
        if self.window.width() < 1000 {
            return;
        }
        if let Some(folder) = self.window.shown_source_path() {
            self.window.add_dropped(vec![gio::File::for_path(&folder)]);
            self.background_over("the folder dropped is looked at")
                .await;
            self.check(
                self.window.shows_view("import"),
                "a folder dropped on the sidebar while the Log is shown is shown",
            );
            self.window.show_view("log");
        }
        let names: Vec<String> = (self.listed_folder().into_iter())
            .chain(self.card.clone())
            .collect();
        for name in names {
            let found = self
                .survey("the Log with the sources", || self.current_targets(&[]))
                .await;
            let row = found
                .into_iter()
                .find(|(t, _)| *t == Target::Source(name.clone()))
                .map(|(_, w)| w);
            self.check(
                imp.sidebar.selected() == gtk::INVALID_LIST_POSITION && row.is_some(),
                "no source is selected on the Log",
            );
            if let Some(row) = row {
                row.activate();
            }
            self.expect(
                &format!("{name} clicked on the Log is shown on the Import view, selected"),
                || {
                    let selected = imp.sidebar.selected_item().and_then(|i| i.title());
                    (self.window.shows_view("import"), self.title(), selected)
                },
                |(import, title, selected)| {
                    *import && *title == name && selected.as_deref() == Some(name.as_str())
                },
            )
            .await;
            self.window.show_view("log");
            self.expect(
                "the Log is back, with no source selected",
                || imp.sidebar.selected(),
                |at| *at == gtk::INVALID_LIST_POSITION,
            )
            .await;
        }
    }

    /// What can be clicked in the view shown, with `shown`, which only some
    /// states show.
    fn current_targets(&self, shown: &[Target]) -> Vec<Target> {
        let imp = self.imp();
        match imp.view_stack.visible_child_name().as_deref() {
            Some("import") => self.import_targets(shown),
            Some("log") => {
                let mut targets = self.header_targets();
                targets.extend_from_slice(shown);
                targets.extend(self.sources_targets());
                let (rows, details) = self.window.journal_rows();
                if imp.journal_view.visible_page_tag().as_deref() == Some("rename") {
                    targets.push(Target::JournalBack);
                    targets.push(Target::RenamedOpen);
                } else if details.is_some() {
                    targets.push(Target::JournalBack);
                    targets.push(Target::JournalOpen);
                } else if !rows.is_empty() {
                    targets.push(Target::JournalRow);
                }
                targets
            }
            Some("rename") => self.rename_targets(shown),
            _ => self.header_targets(),
        }
    }

    /// The Log (D50): the imports of the tour, the latest first, under the
    /// header of their month; a row opens the details of its import in the
    /// layout of the summary, with its title and “Back” in the header bar;
    /// Escape goes back, as “Back” does. Without imports, the empty state.
    async fn journal(&self) {
        self.unreadable_log().await;
        let imp = self.imp();
        if self
            .window
            .with_database(|db| db.latest_import().ok().flatten())
            != Some(None)
        {
            self.log_read_apart().await;
        }
        let imports = self
            .window
            .with_database(|db| db.imports().map(|i| i.len()).unwrap_or(0))
            .unwrap_or(0);
        // A row used for a rename has the icon of a photo again after it.
        let preview = Preview::default();
        let size = || preview.imp().icon.pixel_size();
        let fresh = size();
        preview.show_icon("document-edit-symbolic");
        let of_rename = size();
        preview.clear();
        self.check(
            of_rename < fresh && size() == fresh,
            &format!("the icon of an import without a photo has its size: {fresh}"),
        );
        let (rows, _) = self.window.journal_rows();
        // The renames of the tour are listed with the imports.
        let renamed: Vec<String> = self
            .window
            .with_database(|db| db.renames().unwrap_or_default())
            .unwrap_or_default()
            .iter()
            .map(super::journal::rename_title)
            .collect();
        let first_import = rows
            .iter()
            .position(|row| !renamed.contains(row))
            .unwrap_or(0);
        let rows: Vec<String> = rows
            .into_iter()
            .filter(|row| !renamed.contains(row))
            .collect();
        let page = imp.journal_stack.visible_child_name();
        if imports == 0 {
            let empty = if renamed.is_empty() {
                "empty"
            } else {
                "imports"
            };
            self.check(
                page.as_deref() == Some(empty) && rows.is_empty(),
                "the Log without imports shows its empty state, or only renames",
            );
            return;
        }
        self.check(
            page.as_deref() == Some("imports") && rows.len() == imports,
            &format!("the Log lists the {imports} imports: {rows:?}"),
        );
        let list = imp.journal_list.upcast_ref::<gtk::Widget>();
        let months = until(WAIT, || {
            find_all::<gtk::Label>(list)
                .iter()
                .any(|l| l.has_css_class("heading") && !l.label().is_empty())
        })
        .await;
        self.check(months, "the imports are under the header of their month");
        self.log_read().await;
        let first_import = u32::try_from(first_import).unwrap_or(0);
        let _ = imp
            .journal_list
            .activate_action("list.activate-item", Some(&first_import.to_variant()));
        let details = &imp.journal_summary;
        let opened = self
            .expect(
                "the Log shows the details of the import",
                || (imp.journal_view.visible_page_tag(), details.is_mapped()),
                |(tag, shown)| tag.as_deref() == Some("details") && *shown,
            )
            .await;
        self.background_over("the details are looked at").await;
        let (row, shown) = self.window.journal_row_and_shown(first_import);
        let headline = imp.journal_summary.headline();
        let whole = self.title_is_whole().await;
        self.check(
            opened
                && row.is_some()
                && shown == row
                && imp.journal_back.is_visible()
                && whole
                && !headline.is_empty(),
            &format!(
                "a row opens the details of its import: {} — {headline}",
                self.title()
            ),
        );
        self.survey("the details of an import", || self.current_targets(&[]))
            .await;
        let focused = self
            .expect(
                "the details have the focus, so Escape and Alt+\u{2190} go back",
                || {
                    let focus = RootExt::focus(&self.window).map(|f| f.type_().name());
                    let on = self.focus_on_log_page("details");
                    (imp.journal_view.is_pop_on_escape(), on, focus)
                },
                |(escape, on, _)| *escape && *on,
            )
            .await;
        if !focused {
            self.trace.print();
        }
        let listing = imp.journal_shown.borrow().clone();
        if let Some(listing) = listing {
            let summary = imp.journal_summary.get();
            self.photos_in_three_to_two(
                &summary,
                listing.id,
                std::path::Path::new(&listing.source_path),
                std::path::Path::new(&listing.destination),
                "the details in the Log",
            )
            .await;
        }
        self.activate("win.journal-back");
        let back = until(WAIT, || {
            imp.journal_view.visible_page_tag().as_deref() == Some("imports")
        })
        .await;
        self.check(
            back && self.title() == app_name() && !imp.journal_back.is_visible(),
            "\"Back\" goes back to the list of imports",
        );
        self.log_page_takes_focus(first_import, "details", "the details of an import")
            .await;
    }

    /// The app sees no volume, drive or mount of the computer: only the test
    /// card, when the run has one (`tests/tour.sh` hides the others).
    async fn sees_only_the_test_card(&self, when: &str) {
        let monitor = gio::VolumeMonitor::get();
        let card = self.card.as_deref().map(card_path);
        // What the monitor lists counts once it lists the test card.
        if card.is_some() {
            let mounts = || -> Vec<Option<std::path::PathBuf>> {
                monitor.mounts().iter().map(|m| m.root().path()).collect()
            };
            self.expect(&format!("{when} the app sees the test card"), mounts, |m| {
                m.contains(&card)
            })
            .await;
        }
        let others: Vec<String> = monitor
            .mounts()
            .iter()
            .filter(|mount| mount.root().path() != card)
            .map(|mount| format!("{} {:?}", mount.name(), mount.root().path()))
            .chain(
                monitor
                    .volumes()
                    .iter()
                    .map(|v| format!("volume {}", v.name())),
            )
            .chain(
                monitor
                    .connected_drives()
                    .iter()
                    .map(|d| format!("drive {}", d.name())),
            )
            .collect();
        self.check(
            others.is_empty(),
            &format!("{when} the app sees no volume of the computer: {others:?}"),
        );
        let lost = self.trace.lost.borrow().clone();
        if !lost.is_empty() {
            self.trace.print();
        }
        self.check(
            lost.is_empty(),
            &format!("{when} the system has not taken the test card away: {lost:?}"),
        );
    }

    /// Whether the focus is on the page `tag` of the Log, and that page is
    /// shown: Escape and Alt+\u{2190} go back only from there.
    pub(super) fn focus_on_log_page(&self, tag: &str) -> bool {
        let view = &self.imp().journal_view;
        view.visible_page_tag().as_deref() == Some(tag)
            && RootExt::focus(&self.window).is_some_and(|focus| {
                view.find_page(tag)
                    .is_some_and(|page| focus.is_ancestor(&page))
            })
    }

    /// The Log goes through the files of every import, so it is read on
    /// another thread: asked to show what changed in the database, the list
    /// is as it was until the main loop runs again, then has it.
    async fn log_read_apart(&self) {
        self.background_over("the Log is read").await;
        let name = |name: &str| {
            self.window.with_database(|db| {
                let import = db.latest_import()?.unwrap_or_default();
                let listing = db.import_listing(import)?;
                db.rename_source(import, name)?;
                Ok::<_, crate::db::DbError>(listing.map(|listing| listing.source_label))
            })
        };
        let listed = |name: &str| {
            self.window
                .journal_rows()
                .0
                .iter()
                .any(|r| r.contains(name))
        };
        let before = name("CHANGED");
        let Some(Ok(Some(before))) = before else {
            self.check(false, &format!("the latest import has a name: {before:?}"));
            return;
        };
        self.window.show_journal();
        let at_once = listed("CHANGED");
        let then = until(WAIT, || listed("CHANGED")).await;
        self.check(
            !at_once && then,
            &format!("the Log is read while the window goes on: {at_once} {then}"),
        );
        let put_back = name(&before).is_some_and(|put| put.is_ok());
        self.window.show_journal();
        let gone = until(WAIT, || !listed("CHANGED")).await;
        self.check(put_back && gone, "the name of the import is as it was");
    }

    /// A Log whose database cannot be read says why over the list and is
    /// not taken for an empty one: the database held by another program
    /// when the Log is read, then a file that is no database, then one
    /// of a newer version of the app; once it is back, the Log is read as
    /// before.
    async fn unreadable_log(&self) {
        let imp = self.imp();
        self.background_over("the database is used by nothing else")
            .await;
        let path = crate::db::default_path();
        let said = async |what: &[&str]| {
            self.window.show_journal();
            until(WAIT, || {
                let title = imp.journal_banner.title();
                imp.journal_banner.is_revealed()
                    && what.iter().any(|what| title.contains(what))
                    && imp.journal_stack.visible_child_name().as_deref() != Some("empty")
            })
            .await
        };
        self.window.forget_database();
        let lock = rusqlite::Connection::open(&path).and_then(|other| {
            other.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
            other.execute_batch("BEGIN EXCLUSIVE")?;
            Ok(other)
        });
        let locked = said(&["in use by another program", "korzysta inny program"]).await;
        drop(lock);
        let aside = path.with_extension("aside");
        let damaged_file = std::fs::rename(&path, &aside).is_ok()
            && std::fs::write(&path, b"not a database, but text").is_ok();
        let damaged = said(&["database file is damaged", "plik bazy jest uszkodzony"]).await;
        // As after a Flatpak older than the one before was installed.
        let newer = std::fs::remove_file(&path).is_ok()
            && rusqlite::Connection::open(&path)
                .and_then(|other| other.pragma_update(None, "user_version", 99))
                .is_ok();
        let newer = newer && said(&["made by a newer version", "z\u{a0}nowszej wersji"]).await;
        let back = std::fs::rename(&aside, &path).is_ok();
        self.window.show_journal();
        let read = until(WAIT, || !imp.journal_banner.is_revealed()).await;
        self.check(
            locked && damaged_file && damaged && newer && back && read,
            &format!(
                "a Log that cannot be read says why, and is not empty: {locked} {damaged_file} {damaged} {newer} {back} {read}: {}",
                imp.journal_banner.title()
            ),
        );
    }

    /// Opens the row at `position` of the Log again, first with the focus
    /// nowhere, then on a button outside the Log, as when the row that had
    /// it was drawn again or the Log came from the view switcher, and last
    /// so while the Log still counts another of its pages, hidden, as the
    /// one with the focus, as when that page went with the focus still in
    /// it; the page `tag` it opens takes the focus each time. Ends on the
    /// list.
    pub(super) async fn log_page_takes_focus(&self, position: u32, tag: &str, place: &str) {
        let imp = self.imp();
        let other = if tag == "details" {
            "rename"
        } else {
            "details"
        };
        for from in [
            "nowhere",
            "a button outside the Log",
            "a button outside the Log, another page hidden with it",
        ] {
            if from == "nowhere" {
                RootExt::set_focus(&self.window, None::<&gtk::Widget>);
            } else {
                let outside = find_all::<gtk::Button>(self.window.upcast_ref())
                    .into_iter()
                    .find(|b| {
                        b.is_mapped() && b.is_focusable() && !b.is_ancestor(&*imp.journal_view)
                    });
                let moved = outside.is_some_and(|b| b.grab_focus());
                self.check(
                    moved,
                    &format!("{place}: a button outside the Log takes the focus"),
                );
                if from.ends_with("hidden with it") {
                    let hidden = imp.journal_view.find_page(other);
                    imp.journal_view.set_focus_child(hidden.as_ref());
                }
            }
            self.log_read().await;
            let _ = imp
                .journal_list
                .activate_action("list.activate-item", Some(&position.to_variant()));
            let focused = self
                .expect(
                    &format!("{place} take the focus from {from}"),
                    || {
                        let focus = RootExt::focus(&self.window).map(|f| f.type_().name());
                        let shown = imp.journal_view.visible_page_tag();
                        (shown, self.focus_on_log_page(tag), focus)
                    },
                    |(shown, on, _)| shown.as_deref() == Some(tag) && *on,
                )
                .await;
            if !focused {
                self.trace.print();
            }
            self.window.journal_back();
            let list = &imp.journal_list;
            self.expect(
                "the Log shows its list of imports",
                || (imp.journal_view.visible_page_tag(), list.is_mapped()),
                |(shown, mapped)| shown.as_deref() == Some("imports") && *mapped,
            )
            .await;
        }
    }

    /// The close button closes the window, which ends the tour.
    async fn close(&self) {
        self.sees_only_the_test_card("at the end").await;
        let found = self
            .survey("the last view", || self.current_targets(&[]))
            .await;
        let Some(button) = found
            .into_iter()
            .find(|(t, _)| *t == Target::Close)
            .map(|(_, w)| w)
        else {
            self.finish();
            return;
        };
        button.activate();
        let closed = until(WAIT, || !self.window.is_visible()).await;
        self.check(closed, "the close button closes the window");
        self.finish();
    }

    fn finish(&self) {
        match self.failed.get() {
            0 => eprintln!("harvest: tour done"),
            failed => eprintln!("harvest: tour failed: {failed} checks"),
        }
        if let Some(app) = gio::Application::default() {
            app.quit();
        }
    }
}

/// The photos and videos under `folder`, with their sizes and times, as
/// the photos on disk have them.
fn media_under(
    folder: &std::path::Path,
) -> std::collections::BTreeMap<std::path::PathBuf, (u64, Option<i64>)> {
    let mut found = std::collections::BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.metadata() {
                Ok(meta) if meta.is_dir() => folders.push(path),
                Ok(meta)
                    if crate::scan::kind_of(&path).is_some()
                        && !entry.file_name().to_string_lossy().starts_with('.') =>
                {
                    found.insert(path, (meta.len(), on_disk::mtime_ns(&meta)));
                }
                _ => {}
            }
        }
    }
    found
}

/// Changes one of `files` at random: removes it, copies it to a new name,
/// renames it or makes it longer. False when that failed.
fn change_a_file(files: &mut Vec<std::path::PathBuf>, random: &mut Random, n: u32) -> bool {
    if files.is_empty() {
        return false;
    }
    let index = usize::try_from(random.below(files.len() as u64)).unwrap_or(0);
    let file = files[index].clone();
    let other = file
        .with_file_name(format!("changed-{n}"))
        .with_extension(file.extension().unwrap_or_default());
    let changed = match random.below(4) {
        0 => {
            files.swap_remove(index);
            std::fs::remove_file(&file)
        }
        1 => {
            files.push(other.clone());
            std::fs::copy(&file, &other).map(|_| ())
        }
        2 => {
            files[index].clone_from(&other);
            std::fs::rename(&file, &other)
        }
        _ => make_longer(&file),
    };
    changed.is_ok()
}

fn make_longer(file: &std::path::Path) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(file)?
        .write_all(b"longer")
}

/// Numbers that look random enough for the waits of the test of load
/// (xorshift), from the clock.
struct Random(u64);

impl Random {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_nanos() as u64);
        Self(nanos | 1)
    }

    /// A number from 0 to `n` - 1.
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n.max(1)
    }
}

/// What `scrolling` saw.
#[derive(Default)]
struct Seen {
    frames: usize,
    compared: usize,
    /// The height of a row on screen.
    row_height: i32,
    jumps: Vec<String>,
    heights: Vec<String>,
    tiles: Vec<String>,
}

/// Waits for the next frame of `window` to be laid out and drawn.
async fn next_frame(window: &HarvestWindow) {
    let (sender, receiver) = async_channel::bounded(1);
    after_next_frame(window, move || {
        let _ = sender.try_send(());
    });
    let _ = receiver.recv().await;
}

/// The names on the buttons of `panel`, in their order.
fn names_offered(panel: &ImportPanel) -> Vec<String> {
    let Some(list) = panel.recent_list() else {
        return Vec::new();
    };
    (find_all::<gtk::Button>(list.upcast_ref()).iter())
        .filter_map(|button| button.child().and_downcast::<gtk::Label>())
        .map(|label| label.label().to_string())
        .collect()
}

/// Where the title of a row of buttons starts and ends, and the left edge
/// and the top of each line of them.
#[derive(Debug, PartialEq)]
struct Lines {
    title: (f32, f32),
    lines: Vec<(f32, f32)>,
}

impl Lines {
    /// Those of `row`, once it is laid out.
    fn of(row: &adw::PreferencesRow) -> Option<Self> {
        let title = (find_all::<gtk::Label>(row.upcast_ref()).into_iter())
            .find(|label| label.has_css_class("dimmed"))?
            .compute_bounds(row)?;
        let mut lines: Vec<(f32, f32)> = Vec::new();
        for button in find_all::<gtk::Button>(row.upcast_ref()) {
            let at = button.compute_bounds(row).filter(|_| button.is_mapped())?;
            let line = (lines.iter_mut()).find(|(_, top)| (*top - at.y()).abs() < 1.0);
            match line {
                Some((left, _)) => *left = left.min(at.x()),
                None => lines.push((at.x(), at.y())),
            }
        }
        Some(Self {
            title: (title.x(), title.y() + title.height()),
            lines,
        })
    }

    /// The buttons are under the title, each line from its edge.
    fn are_even(&self) -> bool {
        let (edge, bottom) = self.title;
        !self.lines.is_empty()
            && (self.lines.iter()).all(|(left, top)| (left - edge).abs() < 1.0 && *top >= bottom)
    }
}

/// The folder chooser of GTK `dialog` has made the bar of the path of its
/// folder. GTK makes it one folder up at a time and puts it in, the button
/// of the folder pressed, once it is done; it makes one first for the
/// folder the app runs in. Out of a folder on disk (Recent), the bar has
/// one place, made at once.
#[expect(deprecated, reason = "the dialog of GtkFileDialog is a GtkFileChooser")]
fn path_made(dialog: &gtk::Window) -> bool {
    let folder = dialog
        .dynamic_cast_ref::<gtk::FileChooser>()
        .and_then(FileChooserExt::current_folder)
        .filter(FileExt::is_native);
    folder.is_none_or(|folder| path_shown(dialog.upcast_ref(), &folder))
}

/// The bar of the path under `root` shows `folder`: the pressed button is
/// named as it is, or is the root, which has an icon alone.
fn path_shown(root: &gtk::Widget, folder: &gio::File) -> bool {
    let mut child = root.first_child();
    while let Some(widget) = child {
        if widget.type_().name() == "GtkPathBar" {
            let name = folder.basename().map(|n| n.to_string_lossy().into_owned());
            return find_all::<gtk::ToggleButton>(&widget)
                .iter()
                .filter(|button| button.is_active())
                .any(|button| {
                    folder.parent().is_none()
                        || find_all::<gtk::Label>(button.upcast_ref())
                            .iter()
                            .any(|label| Some(label.text().to_string()) == name)
                });
        }
        if path_shown(&widget, folder) {
            return true;
        }
        child = widget.next_sibling();
    }
    false
}

/// Holds an import or a deletion under way at its next read of a file
/// (`slow::LEFT`), so that it is still there while the tour looks at it.
fn hold() {
    slow::LEFT.store(0, Ordering::Relaxed);
}

/// Lets an import or a deletion held go on.
fn go_on() {
    slow::LEFT.store(u64::MAX, Ordering::Relaxed);
}

/// Lets the reads held go one at a time until `done`, and holds again.
async fn let_until(done: impl Fn() -> bool) -> bool {
    let reached = until(WAIT, || {
        let _ = slow::LEFT.compare_exchange(0, 1, Ordering::Relaxed, Ordering::Relaxed);
        done()
    })
    .await;
    hold();
    reached
}

/// Asks `done` every 50 ms for up to `milliseconds`.
async fn until(milliseconds: u64, done: impl Fn() -> bool) -> bool {
    for _ in 0..milliseconds / 50 {
        if done() {
            return true;
        }
        pause(50).await;
    }
    done()
}

/// Writes `bytes` to `path` with the time of modification `time`.
fn write_at(
    path: &std::path::Path,
    bytes: &[u8],
    time: std::time::SystemTime,
) -> std::io::Result<()> {
    std::fs::write(path, bytes)?;
    std::fs::File::options()
        .write(true)
        .open(path)?
        .set_modified(time)
}

async fn pause(milliseconds: u64) {
    glib::timeout_future(Duration::from_millis(milliseconds)).await;
}

/// The accessible property `property` of `widget` is `value`, as GTK keeps
/// it for a screen reader (`GTK_A11Y=test` in `tests/tour.sh`).
#[allow(
    unsafe_code,
    reason = "GTK has no safe binding of its test of an accessible property"
)]
fn accessible_is(
    widget: &impl IsA<gtk::Accessible>,
    property: gtk::AccessibleProperty,
    value: &str,
) -> bool {
    use glib::translate::{IntoGlib, ToGlibPtr};
    let Ok(value) = std::ffi::CString::new(value) else {
        return false;
    };
    let accessible: *mut gtk::ffi::GtkAccessible = widget.as_ref().to_glib_none().0;
    // SAFETY: an accessible kept alive by `widget`, a property whose value
    // is a string, and that string, alive through the call; GTK gives back
    // a message it allocated, or null when the value is the one given.
    let message = unsafe {
        gtk::ffi::gtk_test_accessible_check_property(
            accessible,
            property.into_glib(),
            value.as_ptr(),
        )
    };
    if message.is_null() {
        return true;
    }
    // SAFETY: the message GTK allocated, freed once and not used after.
    unsafe { glib::ffi::g_free(message.cast()) };
    false
}

/// The labels shown under `root` whose mnemonic, Alt with a letter, another
/// one shown there has too.
fn mnemonic_clashes(root: &gtk::Widget) -> Vec<String> {
    let mut seen: std::collections::HashMap<char, String> = std::collections::HashMap::new();
    let mut clashes = Vec::new();
    let native = root.native();
    for label in find_all::<gtk::Label>(root) {
        // A menu of its own surface has keys of its own.
        if !label.is_mapped() || !label.uses_underline() || label.native() != native {
            continue;
        }
        let Some(key) = label.mnemonic_keyval().to_lower().to_unicode() else {
            continue;
        };
        let text = label.label().to_string();
        // The same button in each row of a list goes in turn.
        if let Some(other) = seen.insert(key, text.clone())
            && other != text
        {
            clashes.push(format!("{other} / {text}"));
        }
    }
    clashes
}

/// A label with a link in it, which a click follows.
fn is_link(widget: &gtk::Widget) -> bool {
    widget
        .downcast_ref::<gtk::Label>()
        .is_some_and(|label| label.uses_markup() && label.label().contains("<a "))
}

/// The widgets on screen under `root` that can be clicked: buttons, rows
/// that can be activated, links, tiles, and anything else with an action.
/// A widget that takes no clicks (the check box of a tile, which only shows
/// its state) is left out.
fn clickables(root: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut found = Vec::new();
    let mut child = root.first_child();
    while let Some(widget) = child {
        if widget.is_mapped() && widget.width() > 0 && widget.height() > 0 && widget.can_target() {
            let button = widget.is::<gtk::Button>()
                || widget.is::<gtk::CheckButton>()
                || widget.is::<gtk::Switch>()
                || widget.is::<gtk::TextView>()
                || is_link(&widget)
                || widget.is::<Tile>()
                || widget.widget_name() == super::journal::ROW_NAME;
            let row = widget
                .downcast_ref::<gtk::ListBoxRow>()
                .is_some_and(|row| row.is_activatable());
            let action = widget
                .dynamic_cast_ref::<gtk::Actionable>()
                .and_then(|a| a.action_name())
                .is_some();
            if button || row || action {
                found.push(widget.clone());
            }
            found.extend(clickables(&widget));
        }
        child = widget.next_sibling();
    }
    found
}

/// What there is to click of the uploads on `summary`.
fn upload_buttons(summary: &ImportSummary) -> [(gtk::Widget, Target); 5] {
    let group = summary.imp().upload_group.imp();
    [
        (group.upload_button.get().upcast(), Target::UploadNow),
        (
            group.preferences_button.get().upcast(),
            Target::UploadPreferences,
        ),
        (group.upload_all_row.get().upcast(), Target::UploadAll),
        (group.album_button.get().upcast(), Target::AlbumAgain),
        (group.stack_button.get().upcast(), Target::StackAgain),
    ]
}

/// What can be clicked of them now.
fn upload_targets(summary: &ImportSummary) -> Vec<Target> {
    let buttons = upload_buttons(summary).into_iter();
    buttons
        .filter(|(button, _)| button.is_mapped())
        .map(|(_, target)| target)
        .collect()
}

fn describe(widget: &gtk::Widget) -> String {
    let action = widget
        .dynamic_cast_ref::<gtk::Actionable>()
        .and_then(|a| a.action_name());
    format!(
        "{} {:?} action {:?} tooltip {:?}",
        widget.type_().name(),
        texts(widget),
        action,
        widget.tooltip_text()
    )
}

/// The texts of the labels shown in `widget`, in order.
fn texts(widget: &gtk::Widget) -> Vec<String> {
    let mut found = Vec::new();
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.is_mapped()
        && !label.label().is_empty()
    {
        found.push(label.label().to_string());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        found.extend(texts(&current));
        child = current.next_sibling();
    }
    found
}

fn find_all<W: IsA<gtk::Widget>>(root: &gtk::Widget) -> Vec<W> {
    let mut found = Vec::new();
    let mut child = root.first_child();
    while let Some(widget) = child {
        if widget.is_mapped() {
            match widget.clone().downcast::<W>() {
                Ok(w) => found.push(w),
                Err(widget) => found.extend(find_all::<W>(&widget)),
            }
        }
        child = widget.next_sibling();
    }
    found
}

/// The widgets shown under `root` with `name` in the style sheets.
fn named(root: &gtk::Widget, name: &str) -> Vec<gtk::Widget> {
    let mut found = Vec::new();
    let mut child = root.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if widget.is_mapped() {
            found.extend(named(&widget, name));
            if widget.css_name() == name {
                found.push(widget);
            }
        }
    }
    found
}

/// The widgets under `root` a screen reader gets: as with AT-SPI, a widget
/// with no role of its own (presentation) keeps all under it out.
fn spoken_inside(root: &gtk::Widget) -> Vec<String> {
    let mut found = Vec::new();
    let mut child = root.first_child();
    while let Some(widget) = child {
        if !matches!(
            widget.accessible_role(),
            gtk::AccessibleRole::Presentation | gtk::AccessibleRole::None
        ) {
            found.push(widget.type_().name().to_owned());
            found.extend(spoken_inside(&widget));
        }
        child = widget.next_sibling();
    }
    found
}

/// The actions of the items of `menu` and of its sections, in order.
fn menu_actions(menu: &gio::MenuModel) -> Vec<String> {
    let mut actions = Vec::new();
    for item in 0..menu.n_items() {
        let action = menu.item_attribute_value(item, "action", Some(glib::VariantTy::STRING));
        actions.extend(action.and_then(|a| a.get::<String>()));
        for link in [gio::MENU_LINK_SECTION, gio::MENU_LINK_SUBMENU] {
            if let Some(inner) = menu.item_link(item, link) {
                actions.extend(menu_actions(&inner));
            }
        }
    }
    actions
}
