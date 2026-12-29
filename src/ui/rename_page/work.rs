// SPDX-License-Identifier: GPL-3.0-or-later

//! What the Rename view asks of threads of its own: looking through a
//! folder, the plan of new names, and carrying it out. The window waits for
//! none of them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};

use gtk::glib;

use crate::clock_shift::Shifts;
use crate::copy::RealFs;
use crate::db::{Database, DbError};
use crate::import::unix_now;
use crate::pattern::Pattern;
use crate::rename::look::{self, Looked};
use crate::rename::plan::{self, Asked, Counter, Naming, Plan};
use crate::rename::replace::Replace;
use crate::rename::run::{self, Done, Failed, Request};
use crate::rename::{CannotOpen, Place};

/// What a thread tells while it works, and when it is done.
pub(super) enum Told<T> {
    Progress(usize, usize),
    Done(T),
}

/// Runs `work` on a thread of its own; its progress and result come in on
/// the receiver. Nothing comes when it cannot start.
pub(super) fn spawn<T: Send + 'static>(
    name: &str,
    work: impl FnOnce(&dyn Fn(usize, usize)) -> T + Send + 'static,
) -> async_channel::Receiver<Told<T>> {
    let (tx, rx) = async_channel::unbounded();
    let spawned = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let progress = |done, all| {
                let _ = tx.send_blocking(Told::Progress(done, all));
            };
            let result = work(&progress);
            let _ = tx.send_blocking(Told::Done(result));
        });
    if let Err(e) = spawned {
        glib::g_warning!("harvest", "cannot start renaming: {e}");
    }
    rx
}

/// Looks through a folder.
pub(super) fn look(
    asked: look::Asked,
    database: PathBuf,
    stop: Arc<AtomicBool>,
) -> async_channel::Receiver<Told<Result<Looked, CannotOpen>>> {
    spawn("rename-look", move |progress| {
        look::look(&asked, Some(&database), &stop, progress)
    })
}

/// What is asked of the names, apart from the files.
#[derive(Clone, Debug)]
pub(super) struct Wish {
    pub(crate) naming: Naming,
    /// The folders of the pattern too.
    pub(crate) organize: bool,
    pub(crate) counter: Counter,
    /// The counter goes on from the numbers of the imports.
    pub(crate) continuous: bool,
    pub(crate) replace: Option<Replace>,
    /// The files whose selection was changed, by their places.
    pub(crate) selected: HashMap<usize, bool>,
    /// Only these kinds are renamed.
    pub(crate) kinds: Kinds,
    pub(crate) photos: String,
    pub(crate) videos: String,
    /// The clocks of the cameras, as they are corrected now (D79).
    pub(crate) shifts: Shifts,
}

/// The kinds of files that are renamed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kinds {
    Photos,
    Videos,
    All,
}

impl Kinds {
    pub(crate) fn takes(self, kind: crate::scan::Kind) -> bool {
        match self {
            Self::Photos => kind != crate::scan::Kind::Video,
            Self::Videos => kind == crate::scan::Kind::Video,
            Self::All => true,
        }
    }
}

/// The plan for what was found and what is wished, and the files as they
/// were planned with.
pub(super) fn plan(looked: &Mutex<Looked>, wish: &Wish, database: &Path) -> Plan {
    let mut looked = looked.lock().unwrap_or_else(PoisonError::into_inner);
    if let Naming::Pattern(pattern) = &wish.naming {
        let keys = pattern.exif_keys(wish.organize);
        let keys: Vec<String> = keys.into_iter().map(str::to_owned).collect();
        if !keys.is_empty() {
            look::read_exif(&mut looked, &keys, &AtomicBool::new(false));
        }
    }
    let mut files = looked.files.clone();
    drop(looked);
    selected_as_wished(&mut files, wish);
    files.correct_clocks(&wish.shifts);
    let mut counter = wish.counter;
    if wish.continuous {
        counter.start = Database::open(database)
            .and_then(|database| database.next_number())
            .inspect_err(|e| glib::g_warning!("harvest", "cannot read the counter: {e}"))
            .unwrap_or(1);
    }
    let asked = Asked {
        naming: wish.naming.clone(),
        organize: wish.organize,
        counter,
        replace: wish.replace.clone(),
        photos: wish.photos.clone(),
        videos: wish.videos.clone(),
    };
    plan::plan(&files, &asked)
}

/// The files of `files` that are renamed: those of the kinds wished for, as
/// they were selected.
pub(super) fn selected_as_wished(files: &mut plan::Files, wish: &Wish) {
    for (i, file) in files.files.iter_mut().enumerate() {
        let Some(media) = file.media.as_mut() else {
            continue;
        };
        if let Some(selected) = wish.selected.get(&i) {
            media.selected = *selected;
        }
        media.selected &= wish.kinds.takes(media.kind);
    }
}

/// Why files were not renamed.
#[derive(Debug)]
pub(super) enum NotRenamed {
    Open(CannotOpen),
    Database(DbError),
    Run(Failed),
}

/// Carries out `plan` in `root`.
pub(super) fn rename(
    root: PathBuf,
    plan: Arc<Plan>,
    pattern: String,
    database: PathBuf,
    stop: Arc<AtomicBool>,
    remove_empty: bool,
) -> async_channel::Receiver<Told<Result<Done, NotRenamed>>> {
    spawn("rename", move |progress| {
        let place = Place::open(&root).map_err(NotRenamed::Open)?;
        let mut database = Database::open(&database).map_err(NotRenamed::Database)?;
        let request = Request {
            place: &place,
            plan: &plan,
            pattern: &pattern,
            now: unix_now(),
            stop: &stop,
            remove_empty,
        };
        let progress = |done, all| progress(done, all);
        #[cfg(debug_assertions)]
        if let Some(ms) = std::env::var("HARVEST_DEBUG_RENAME_DELAY")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .or_else(|| (LEFT.load(std::sync::atomic::Ordering::Relaxed) != u64::MAX).then_some(0))
        {
            return run::run(&mut database, &Slow(ms), &request, progress).map_err(NotRenamed::Run);
        }
        run::run(&mut database, &RealFs, &request, progress).map_err(NotRenamed::Run)
    })
}

/// Undoes rename `id`; in a debug build held by `LEFT`, as a rename is.
pub(crate) fn undo(database: &mut Database, id: i64) -> Result<run::TakenBack, run::CannotUndo> {
    #[cfg(debug_assertions)]
    if LEFT.load(std::sync::atomic::Ordering::Relaxed) != u64::MAX {
        return run::undo(database, &Slow(0), id, unix_now());
    }
    run::undo(database, &RealFs, id, unix_now())
}

/// `HARVEST_DEBUG_RENAME_DELAY=200`: debug builds wait as many milliseconds
/// before each rename, so that one under way can be seen.
#[cfg(debug_assertions)]
struct Slow(u64);

/// The files a rename of a debug build may rename before the next waits
/// for a test to let it, so that the test can act while one is under way,
/// as an import is held; any number at `u64::MAX`.
#[cfg(debug_assertions)]
pub(crate) static LEFT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

#[cfg(debug_assertions)]
impl crate::copy::Fs for Slow {
    fn rename_no_replace(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        use std::sync::atomic::Ordering::Relaxed;
        loop {
            match LEFT.load(Relaxed) {
                u64::MAX => break,
                0 => std::thread::sleep(std::time::Duration::from_millis(10)),
                left => {
                    if LEFT
                        .compare_exchange(left, left - 1, Relaxed, Relaxed)
                        .is_ok()
                    {
                        break;
                    }
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(self.0));
        RealFs.rename_no_replace(from, to)
    }
}

#[cfg(debug_assertions)]
impl run::Steps for Slow {}

/// A pattern as the user typed it, for renaming.
pub(super) fn parsed(text: &str) -> Result<Pattern, crate::pattern::PatternError> {
    Pattern::of_renaming(text)
}
