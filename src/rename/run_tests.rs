// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

use sha1::{Digest, Sha1};

use super::super::plan::{Asked, Count, Counter, Files, Found, Media, Naming, plan as make_plan};
use super::*;
use crate::pattern::Pattern;
use crate::pattern::split;
use crate::scan::Kind;
use crate::testutil::TestDir;

const NOW: i64 = 1_800_000_000;
const PHOTOS: [&str; 4] = ["JPG", "jpg", "RW2", "HEIC"];

/// The contents, the time and the size of every file in a folder, by path.
type Sums = BTreeMap<String, (String, i64)>;

/// What a test makes of a step of the system or of the database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    CrashBefore,
    CrashAfter,
    FailBefore,
    FailAfter,
    /// Everything fails from there on.
    FailOn,
}

/// What is done before the rename to a name that ends so.
type Before = (&'static str, Box<dyn Fn() + Sync>);

/// Files, and the new names of photos by the old ones.
type Case = (
    &'static [&'static str],
    &'static [(&'static str, &'static str)],
);

/// What a crash unwinds with.
struct Crash;

/// The real system, but for one step.
struct Faulty {
    at: usize,
    /// Another step that fails.
    also: usize,
    how: How,
    next: AtomicUsize,
    /// Renames that never replace are not known.
    by_links: bool,
    /// Links are not known either.
    no_links: bool,
    /// No file can be moved at all.
    no_moves: bool,
    /// The file at a name that ends so cannot be moved.
    stuck: Option<&'static str>,
    /// How often the database can be written.
    writes: AtomicUsize,
    /// What was done: renames, syncs and what was written down.
    log: Mutex<String>,
    before: Option<Before>,
}

impl Faulty {
    fn new(at: usize, how: How) -> Self {
        Self {
            at,
            also: usize::MAX,
            how,
            next: AtomicUsize::new(0),
            by_links: false,
            no_links: false,
            no_moves: false,
            stuck: None,
            writes: AtomicUsize::new(usize::MAX),
            log: Mutex::new(String::new()),
            before: None,
        }
    }

    fn none() -> Self {
        Self::new(usize::MAX, How::FailBefore)
    }

    fn steps(&self) -> usize {
        self.next.load(Ordering::Relaxed)
    }

    fn act(&self, what: char, step: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        self.log.lock().unwrap().push(what);
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let fails = || Err(io::Error::from_raw_os_error(libc::EIO));
        if n == self.also {
            return fails();
        }
        if n != self.at {
            return if self.how == How::FailOn && n > self.at {
                fails()
            } else {
                step()
            };
        }
        match self.how {
            How::CrashBefore => resume_unwind(Box::new(Crash)),
            How::CrashAfter => {
                let _ = step();
                resume_unwind(Box::new(Crash))
            }
            How::FailAfter => {
                let _ = step();
                fails()
            }
            How::FailBefore | How::FailOn => fails(),
        }
    }
}

impl Fs for Faulty {
    fn rename_no_replace(&self, from: &Path, to: &Path) -> io::Result<()> {
        if let Some((name, act)) = &self.before
            && to.to_string_lossy().ends_with(name)
        {
            act();
        }
        if self.by_links {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        let stuck = |name: &str| from.to_string_lossy().ends_with(name);
        if self.no_moves || self.stuck.is_some_and(stuck) {
            return Err(io::Error::from_raw_os_error(libc::EACCES));
        }
        self.act('r', || RealFs.rename_no_replace(from, to))
    }

    fn hard_link(&self, from: &Path, to: &Path) -> io::Result<()> {
        if self.no_links {
            return Err(io::Error::from_raw_os_error(libc::EPERM));
        }
        self.act('l', || RealFs.hard_link(from, to))
    }

    fn sync_folder(&self, folder: &File) -> io::Result<()> {
        self.act('s', || RealFs.sync_folder(folder))
    }

    fn sync_file_system(&self, folder: &File) -> io::Result<()> {
        self.act('S', || RealFs.sync_file_system(folder))
    }
}

impl Steps for Faulty {
    fn remove_name(&self, path: &Path) -> io::Result<()> {
        self.act('d', || RealFs.remove_name(path))
    }

    fn write_down(&self) -> Result<(), DbError> {
        let left = self.writes.load(Ordering::Relaxed);
        if left == 0 {
            let full = io::Error::from_raw_os_error(libc::ENOSPC);
            return Err(DbError::Io(full));
        }
        self.writes.store(left - 1, Ordering::Relaxed);
        self.act('w', || Ok(())).map_err(DbError::Io)
    }
}

/// Photos on a disk, and a database.
struct World {
    dir: TestDir,
    photos: PathBuf,
    /// The folders the files leave empty are taken away.
    remove_empty: std::cell::Cell<bool>,
}

impl World {
    fn new(files: &[&str]) -> Self {
        let dir = TestDir::new();
        let photos = dir.path().join("photos");
        Self::at(dir, photos, files)
    }

    fn at(dir: TestDir, photos: PathBuf, files: &[&str]) -> Self {
        fs::create_dir_all(&photos).unwrap();
        let world = Self {
            dir,
            photos,
            remove_empty: std::cell::Cell::new(false),
        };
        for file in files {
            world.write(file, &format!("{file} of the person"));
        }
        world
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.photos.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn database(&self) -> Database {
        Database::open(&self.dir.path().join("harvest.sqlite3")).unwrap()
    }

    fn place(&self) -> Place {
        Place::open(&self.photos).unwrap()
    }

    fn sums(&self) -> Sums {
        fn walk(folder: &Path, root: &Path, sums: &mut Sums) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, root, sums);
                    continue;
                }
                let name = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .to_owned();
                // Left by a crash in looking for what the file system does.
                if name.contains(".harvest-probe-") {
                    continue;
                }
                let sum = copy::hex(&Sha1::digest(fs::read(&path).unwrap()));
                sums.insert(name, (sum, fs::metadata(&path).unwrap().mtime()));
            }
        }
        let mut sums = Sums::new();
        walk(&self.photos, &self.photos, &mut sums);
        sums
    }

    /// The files as a scan finds them; `names` has the new names of photos
    /// without their extensions, by their paths without theirs.
    fn files(&self, names: &[(&str, &str)]) -> Files {
        let place = self.place();
        let mut files = Files::default();
        let mut folders: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
        for path in self.sums().keys() {
            let path = Path::new(path);
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            let folder = path.parent().unwrap().to_owned();
            let stat = place.folder(&folder).unwrap().stat(&name).unwrap().unwrap();
            let (stem, ext) = split(&name);
            let of_photo = PHOTOS.contains(&ext.trim_start_matches('.'));
            let at = folder.join(stem);
            let wanted = names.iter().find(|(old, _)| Path::new(old) == at);
            // A new folder before the name: the camera of the pattern.
            let (camera, session) = match wanted.map(|(_, new)| new.rsplit_once('/')) {
                Some(Some((folder, name))) => (folder, name),
                _ => ("", wanted.map_or("", |(_, new)| *new)),
            };
            files.files.push(Found {
                media: of_photo.then(|| Media {
                    kind: Kind::Photo,
                    taken: None,
                    camera: camera.to_owned(),
                    session: session.to_owned(),
                    exif: BTreeMap::new(),
                    original: None,
                    selected: wanted.is_some(),
                }),
                size: stat.size,
                mtime_ns: stat.mtime_ns,
                inode: stat.inode,
                folder: folder.clone(),
                name: name.clone(),
            });
            folders.entry(folder).or_default().push(name);
        }
        for (folder, names) in folders {
            if place.folder(&folder).unwrap().ignores_case(&names).unwrap() {
                files.ignore_case.insert(folder);
            }
        }
        files
    }

    /// Names with a folder arrange folders too.
    fn plan(&self, names: &[(&str, &str)]) -> Plan {
        let files = self.files(names);
        if names.iter().any(|(_, new)| new.contains('/')) {
            let mut asked = asked("{camera}/{session}", 1);
            asked.organize = true;
            return make_plan(&files, &asked);
        }
        make_plan(&files, &asked("{session}", 1))
    }

    /// The folders in the photos, by their paths.
    fn folders(&self) -> BTreeSet<String> {
        fn walk(folder: &Path, root: &Path, found: &mut BTreeSet<String>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    found.insert(
                        path.strip_prefix(root)
                            .unwrap()
                            .to_string_lossy()
                            .into_owned(),
                    );
                    walk(&path, root, found);
                }
            }
        }
        let mut found = BTreeSet::new();
        walk(&self.photos, &self.photos, &mut found);
        found
    }

    fn run(&self, steps: &Faulty, plan: &Plan) -> Result<Done, Failed> {
        self.run_until(steps, plan, usize::MAX)
    }

    /// Told to stop after `moves` moves.
    fn run_until(&self, steps: &Faulty, plan: &Plan, moves: usize) -> Result<Done, Failed> {
        let stop = AtomicBool::new(moves == 0);
        let progress = |n: usize, all: usize| {
            assert!(n <= all);
            stop.store(n >= moves, Ordering::Relaxed);
        };
        let request = Request {
            place: &self.place(),
            plan,
            pattern: "{session}",
            now: NOW,
            stop: &stop,
            remove_empty: self.remove_empty.get(),
        };
        run(&mut self.database(), steps, &request, progress)
    }

    fn recover(&self) -> Vec<Recovered> {
        self.recover_by(false)
    }

    /// With the database of `dir`.
    fn recover_in(dir: &Path) -> Vec<Recovered> {
        let mut database = Database::open(&dir.join("harvest.sqlite3")).unwrap();
        recover(&mut database, &RealFs, NOW).unwrap()
    }

    /// With links alone, as it was begun.
    fn recover_by(&self, by_links: bool) -> Vec<Recovered> {
        let steps = Faulty {
            by_links,
            ..Faulty::none()
        };
        recover(&mut self.database(), &steps, NOW).unwrap()
    }

    fn undo(&self, id: i64) -> Result<TakenBack, CannotUndo> {
        undo(&mut self.database(), &RealFs, id, NOW)
    }

    fn state(&self, id: i64) -> RenameState {
        self.database().rename(id).unwrap().unwrap().state
    }

    fn file_states(&self, id: i64) -> Vec<RenamedState> {
        let files = self.database().files_of_rename(id).unwrap();
        files.iter().map(|f| f.state).collect()
    }
}

fn asked(pattern: &str, start: u64) -> Asked {
    Asked {
        naming: Naming::Pattern(Pattern::of_renaming(pattern).unwrap()),
        organize: false,
        counter: Counter {
            count: Count::On,
            start,
            step: 1,
            digits: 4,
            grow: false,
        },
        replace: None,
        photos: String::new(),
        videos: String::new(),
    }
}

/// The files by their new names: the same files, each only once.
fn renamed(before: &Sums, names: &[(&str, &str)]) -> Sums {
    let mut after = Sums::new();
    for (path, sum) in before {
        let path = Path::new(path);
        let name = path.file_name().unwrap().to_str().unwrap();
        let wanted = names.iter().find(|(old, _)| {
            let old = Path::new(old);
            let stem = old.file_name().unwrap().to_str().unwrap();
            old.parent() == path.parent()
                && name
                    .strip_prefix(stem)
                    .is_some_and(|rest| rest.starts_with('.'))
        });
        let path = match wanted {
            // Into a folder of the root, which is the folder where it is
            // empty.
            Some((old, new)) if new.contains('/') => {
                let stem = Path::new(old).file_name().unwrap().to_str().unwrap();
                let rest = name.strip_prefix(stem).unwrap();
                format!("{}{rest}", new.trim_start_matches('/'))
            }
            Some((old, new)) => {
                let stem = Path::new(old).file_name().unwrap().to_str().unwrap();
                let name = name.replacen(stem, new, 1);
                path.with_file_name(name).to_str().unwrap().to_owned()
            }
            None => path.to_str().unwrap().to_owned(),
        };
        assert!(after.insert(path, sum.clone()).is_none());
    }
    after
}

/// A swap with sidecars, a chain in a folder, and files that stay.
const SWAP: Case = (
    &[
        "a.JPG",
        "a.RW2",
        "a.xmp",
        "b.JPG",
        "b.JPG.xmp",
        "sub/x.JPG",
        "sub/y.JPG",
        "sub/z.JPG",
        "stays.JPG",
        "stays.txt",
    ],
    &[
        ("a", "b"),
        ("b", "a"),
        ("sub/x", "y"),
        ("sub/y", "z"),
        ("sub/z", "w"),
    ],
);

/// Names that are free.
const DIRECT: Case = (
    &["a.JPG", "a.RW2", "a.xmp", "sub/b.JPG", "stays.JPG"],
    &[("a", "p"), ("sub/b", "q")],
);

/// Files that go into other folders, two that swap folders, and a folder
/// left empty.
const ARRANGE: Case = (
    &[
        "a.JPG",
        "a.RW2",
        "sub/a.JPG",
        "sub/deep/c.JPG",
        "sub/deep/c.xmp",
        "d.JPG",
        "stays.txt",
    ],
    &[
        ("a", "sub/a"),
        ("sub/a", "/a"),
        ("sub/deep/c", "2026/c"),
        ("d", "2026/d"),
    ],
);

const CASES: [Case; 3] = [SWAP, DIRECT, ARRANGE];

fn crashes<T>(act: impl FnOnce() -> T) -> Option<T> {
    match catch_unwind(AssertUnwindSafe(act)) {
        Ok(result) => Some(result),
        Err(payload) if payload.is::<Crash>() => None,
        Err(payload) => resume_unwind(payload),
    }
}

#[test]
fn every_file_gets_its_new_name_and_its_old_one_again() {
    for by_links in [false, true] {
        for (files, names) in CASES {
            let world = World::new(files);
            let before = world.sums();
            let steps = Faulty {
                by_links,
                ..Faulty::none()
            };
            let plan = world.plan(names);
            assert_eq!(plan.two_phases, names != DIRECT.1);
            let done = world.run(&steps, &plan).unwrap();
            assert_eq!(done.files, plan.moves.len());
            assert_eq!(world.sums(), renamed(&before, names));
            assert_eq!(world.state(done.id), RenameState::Done);
            let states = world.file_states(done.id);
            assert_eq!(states, vec![RenamedState::Done; done.files]);
            // Nothing is broken off, and nothing is taken back at the start.
            assert!(world.recover().is_empty());

            let taken = world.undo(done.id).unwrap();
            let (back, of) = (taken.back, taken.of);
            assert_eq!((back, of, taken.again), (done.files, done.files, false));
            assert_eq!(world.sums(), before);
            assert_eq!(world.state(done.id), RenameState::Undone);
            let states = world.file_states(done.id);
            assert_eq!(states, vec![RenamedState::Undone; done.files]);
            assert!(matches!(world.undo(done.id), Err(CannotUndo::NotDone)));
            assert_eq!(world.sums(), before);
        }
    }
}

/// The program ends at any step: at the next start every file has its old
/// name, also when that start ends at any step.
#[test]
fn after_a_crash_at_any_step_every_file_has_its_old_name() {
    let mut crashed = 0;
    for how in [How::CrashBefore, How::CrashAfter] {
        for by_links in [false, true] {
            for (files, names) in CASES {
                for at in 0.. {
                    let world = World::new(files);
                    let before = world.sums();
                    let plan = world.plan(names);
                    let steps = Faulty {
                        by_links,
                        ..Faulty::new(at, how)
                    };
                    if let Some(result) = crashes(|| world.run(&steps, &plan)) {
                        result.unwrap();
                        assert!(steps.steps() <= at);
                        break;
                    }
                    crashed += 1;
                    let recovered = world.recover_by(by_links);
                    let what = format!("{how:?} at {at}, by links {by_links}: {recovered:?}");
                    assert_eq!(world.sums(), before, "{what}");
                    for one in &recovered {
                        let taken = one.taken.as_ref().unwrap();
                        assert_eq!((taken.back, &taken.left[..]), (taken.of, &[][..]), "{what}");
                    }
                    assert!(world.recover().is_empty(), "{what}");
                    if !recovered.is_empty() {
                        assert_eq!(world.state(1), RenameState::Failed);
                    }
                    let id = world.run(&Faulty::none(), &world.plan(names)).unwrap().id;
                    assert_eq!(world.sums(), renamed(&before, names), "{what}");
                    assert_eq!(world.state(id), RenameState::Done);
                }
            }
        }
    }
    assert!(crashed > 150, "{crashed}");
}

#[test]
fn a_crash_while_a_rename_is_taken_back_changes_nothing_of_it() {
    for how in [How::CrashBefore, How::CrashAfter] {
        for by_links in [false, true] {
            for (files, names) in CASES {
                // Broken off at every step, in an undo of it all too.
                for at in (0..).step_by(5) {
                    let mut over = false;
                    for again in 0.. {
                        let world = World::new(files);
                        let before = world.sums();
                        let plan = world.plan(names);
                        let first = Faulty {
                            by_links,
                            ..Faulty::new(at, how)
                        };
                        let second = Faulty {
                            by_links,
                            ..Faulty::new(again, how)
                        };
                        let done = crashes(|| world.run(&first, &plan));
                        over = done.is_some();
                        let finished = crashes(|| match done {
                            Some(done) => {
                                let id = done.unwrap().id;
                                undo(&mut world.database(), &second, id, NOW).unwrap();
                            }
                            None => {
                                recover(&mut world.database(), &second, NOW).unwrap();
                            }
                        });
                        world.recover_by(by_links);
                        let what = format!("{how:?} at {at} and {again}, by links {by_links}");
                        // Before the first step of an undo it is done still.
                        let expected = if over && again == 0 && finished.is_none() {
                            renamed(&before, names)
                        } else {
                            before
                        };
                        assert_eq!(world.sums(), expected, "{what}");
                        assert!(
                            world.database().running_renames().unwrap().is_empty(),
                            "{what}"
                        );
                        if finished.is_some() {
                            break;
                        }
                    }
                    if over {
                        break;
                    }
                }
            }
        }
    }
}

#[test]
fn after_an_error_at_any_step_every_file_has_its_old_name() {
    let (mut failed, mut happened) = (0, 0);
    for how in [How::FailBefore, How::FailAfter] {
        for by_links in [false, true] {
            for (files, names) in CASES {
                for at in 0.. {
                    let world = World::new(files);
                    let before = world.sums();
                    let plan = world.plan(names);
                    let steps = Faulty {
                        by_links,
                        ..Faulty::new(at, how)
                    };
                    let result = world.run(&steps, &plan);
                    let what = format!("{how:?} at {at}, by links {by_links}: {result:?}");
                    if steps.steps() <= at {
                        result.unwrap();
                        break;
                    }
                    match result {
                        // It had happened all the same.
                        Ok(_) => {
                            happened += 1;
                            assert_eq!(how, How::FailAfter, "{what}");
                            assert_eq!(world.sums(), renamed(&before, names), "{what}");
                        }
                        Err(error) => {
                            failed += 1;
                            assert!(error.left.is_empty(), "{what}");
                            assert!(!error.again, "{what}");
                            assert_eq!(world.sums(), before, "{what}");
                        }
                    }
                    assert!(world.recover().is_empty(), "{what}");
                }
            }
        }
    }
    assert!(failed > 100 && happened > 20, "{failed} {happened}");
}

/// The disk goes wrong for good, or the database does: what could not be
/// taken back is at the next start.
#[test]
fn what_cannot_be_taken_back_is_at_the_next_start() {
    for by_links in [false, true] {
        for (files, names) in CASES {
            for at in 0.. {
                let world = World::new(files);
                let before = world.sums();
                let plan = world.plan(names);
                let steps = Faulty {
                    by_links,
                    ..Faulty::new(at, How::FailOn)
                };
                let result = world.run(&steps, &plan);
                if steps.steps() <= at {
                    result.unwrap();
                    break;
                }
                let Failed { left, again, .. } = result.unwrap_err();
                let sums = world.sums();
                let of = |sums: &Sums| sums.values().cloned().collect::<BTreeSet<_>>();
                assert_eq!(of(&sums), of(&before), "{at}: nothing is lost");
                for path in &left {
                    assert!(path.exists(), "{at}: {}", path.display());
                }
                let waits = !world.database().running_renames().unwrap().is_empty();
                assert_eq!(waits, again, "{at}");
                world.recover_by(by_links);
                assert_eq!(world.sums(), before, "{at}");
                assert!(world.database().running_renames().unwrap().is_empty());
            }
        }
    }
}

/// A program may have 1024 files open.
#[test]
fn not_every_folder_is_open_at_once() {
    let paths: Vec<String> = (0..700).map(|n| format!("{n}/a.JPG")).collect();
    let files: Vec<&str> = paths.iter().map(String::as_str).collect();
    let world = World::new(&files);
    let before = world.sums();
    let old: Vec<String> = (0..700).map(|n| format!("{n}/a")).collect();
    let names: Vec<(&str, &str)> = old.iter().map(|old| (old.as_str(), "b")).collect();
    let plan = world.plan(&names);
    let open = AtomicUsize::new(0);
    let request = Request {
        place: &world.place(),
        plan: &plan,
        pattern: "",
        now: NOW,
        stop: &AtomicBool::new(false),
        remove_empty: false,
    };
    let done = run(&mut world.database(), &RealFs, &request, |_, _| {
        let now = fs::read_dir("/proc/self/fd").unwrap().count();
        open.fetch_max(now, Ordering::Relaxed);
    });
    assert_eq!(world.sums(), renamed(&before, &names));
    assert_eq!(world.undo(done.unwrap().id).unwrap().back, 700);
    assert_eq!(world.sums(), before);
    // Those of the other tests are open too.
    let open = open.load(Ordering::Relaxed);
    assert!(open < 400, "{open}");
}

#[test]
fn told_to_stop_it_takes_back_what_it_did() {
    for (files, names) in CASES {
        let world = World::new(files);
        let before = world.sums();
        let plan = world.plan(names);
        let all = plan.moves.len() * if plan.two_phases { 2 } else { 1 };
        for moves in 0..all {
            let stopped = world.run_until(&Faulty::none(), &plan, moves).unwrap_err();
            assert!(matches!(stopped.why, Why::Stopped), "{moves}: {stopped:?}");
            assert_eq!(world.sums(), before, "{moves}");
        }
        world.run_until(&Faulty::none(), &plan, all).unwrap();
        assert_eq!(world.sums(), renamed(&before, names));
    }
}

/// Told to stop, as when the window is closed during it (D75), a rename
/// gives the comments of gThumb their old names with their photos,
/// whatever file it stops at (D71).
#[test]
fn told_to_stop_it_takes_the_comments_of_gthumb_back_too() {
    let world = World::new(&[
        "a.JPG",
        "a.RW2",
        ".comments/a.JPG.xml",
        "b.JPG",
        ".comments/b.JPG.xml",
        ".comments/gone.JPG.xml",
    ]);
    let before = (world.sums(), world.folders());
    let plan = world.plan(&[("a", "p"), ("b", "q")]);
    let all = plan.moves.len() * if plan.two_phases { 2 } else { 1 };
    assert!(all > 3, "{all}");
    for moves in 0..all {
        let stopped = world.run_until(&Faulty::none(), &plan, moves).unwrap_err();
        assert!(matches!(stopped.why, Why::Stopped), "{moves}: {stopped:?}");
        assert_eq!((world.sums(), world.folders()), before, "{moves}");
    }
}

/// A folder that cannot be written to is told as that, with what the
/// system said, not as an error of copying; nothing is renamed.
#[test]
fn a_folder_that_cannot_be_written_to_is_said_so() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new(&["a.JPG", "b.JPG"]);
    let before = world.sums();
    let plan = world.plan(&[("a", "p"), ("b", "q")]);
    let mode = |m| fs::set_permissions(&world.photos, fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    let ran = world.run(&Faulty::none(), &plan);
    mode(0o755);
    let failed = ran.unwrap_err();
    assert!(
        matches!(&failed.why, Why::CannotWrite(_, e) if e.raw_os_error() == Some(libc::EACCES)),
        "{failed:?}"
    );
    assert_eq!(world.sums(), before);
}

#[test]
fn a_plan_that_is_old_by_now_changes_nothing() {
    type Change = fn(&Path);
    let changes: [(&str, Change); 6] = [
        ("a.JPG", |p| {
            fs::write(p.join("a.JPG"), "longer than it was before").unwrap()
        }),
        ("sub/b.JPG", |p| {
            // The same time, another size.
            let time = fs::metadata(p.join("sub/b.JPG"))
                .unwrap()
                .modified()
                .unwrap();
            fs::write(p.join("sub/b.JPG"), "longer than it was before").unwrap();
            let file = File::options()
                .write(true)
                .open(p.join("sub/b.JPG"))
                .unwrap();
            file.set_modified(time).unwrap();
        }),
        ("a.JPG", |p| fs::remove_file(p.join("a.JPG")).unwrap()),
        ("a.RW2", |p| {
            // The same size, another time.
            let text = fs::read(p.join("a.RW2")).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
            fs::write(p.join("a.RW2"), text).unwrap();
        }),
        ("a.xmp", |p| {
            // The same size and time, another file.
            let time = fs::metadata(p.join("a.xmp")).unwrap().modified().unwrap();
            fs::copy(p.join("a.xmp"), p.join("other")).unwrap();
            let file = File::options().write(true).open(p.join("other")).unwrap();
            file.set_modified(time).unwrap();
            fs::rename(p.join("other"), p.join("a.xmp")).unwrap();
        }),
        ("p.RW2", |p| fs::write(p.join("p.RW2"), "new").unwrap()),
    ];
    for (n, (path, change)) in changes.into_iter().enumerate() {
        let world = World::new(DIRECT.0);
        let plan = world.plan(DIRECT.1);
        change(&world.photos);
        let before = world.sums();
        let failed = world.run(&Faulty::none(), &plan).unwrap_err();
        assert!(
            matches!(&failed.why, Why::Changed(at) if at == Path::new(path)),
            "{n}: {failed:?}"
        );
        assert_eq!(world.sums(), before);
        assert!(
            world.database().rename(1).unwrap().is_none(),
            "{n}: nothing was written down"
        );
    }
    // A link in the place of a file, and of a folder.
    let world = World::new(DIRECT.0);
    let plan = world.plan(DIRECT.1);
    fs::rename(world.photos.join("sub"), world.dir.path().join("elsewhere")).unwrap();
    std::os::unix::fs::symlink(world.dir.path().join("elsewhere"), world.photos.join("sub"))
        .unwrap();
    let before = world.sums();
    assert!(before.contains_key("sub/b.JPG"), "by the link");
    let failed = world.run(&Faulty::none(), &plan).unwrap_err();
    assert!(matches!(failed.why, Why::File(..)), "{failed:?}");
    assert_eq!(world.sums(), before);
    // Nothing to do, and a plan with a problem.
    let world = World::new(&["a.JPG", "b.JPG", "c.JPG"]);
    let before = world.sums();
    for names in [&[("a", "a")][..], &[("a", "b"), ("c", "d")]] {
        let failed = world.run(&Faulty::none(), &world.plan(names)).unwrap_err();
        assert!(matches!(failed.why, Why::NotReady), "{failed:?}");
        assert_eq!(world.sums(), before);
    }
}

/// A file appears at a new name after everything was looked at.
#[test]
fn a_file_that_is_in_the_way_is_never_replaced() {
    for by_links in [false, true] {
        for (files, names, taken) in [(DIRECT.0, DIRECT.1, "q.JPG"), (SWAP.0, SWAP.1, "w.JPG")] {
            let world = World::new(files);
            let before = world.sums();
            let plan = world.plan(names);
            let path = world.photos.join("sub").join(taken);
            let theirs = path.clone();
            let steps = Faulty {
                by_links,
                before: Some((
                    taken,
                    Box::new(move || fs::write(&theirs, "theirs").unwrap()),
                )),
                ..Faulty::none()
            };
            let failed = world.run(&steps, &plan).unwrap_err();
            let exists = |e: &io::Error| e.raw_os_error() == Some(libc::EEXIST);
            assert!(
                matches!(&failed.why, Why::File(_, e) if exists(e)),
                "{failed:?}"
            );
            assert!(failed.left.is_empty());
            assert_eq!(fs::read(&path).unwrap(), b"theirs");
            fs::remove_file(&path).unwrap();
            assert_eq!(world.sums(), before);
        }
    }
}

#[test]
fn without_a_way_to_keep_files_nothing_begins() {
    let world = World::new(DIRECT.0);
    let before = world.sums();
    let steps = Faulty {
        by_links: true,
        no_links: true,
        ..Faulty::none()
    };
    let failed = world.run(&steps, &world.plan(DIRECT.1)).unwrap_err();
    assert!(matches!(failed.why, Why::CannotKeepFiles), "{failed:?}");
    assert_eq!(world.sums(), before);
    assert_eq!(world.state(1), RenameState::Failed);
}

/// Each name is on the disk before what comes next is written down.
#[test]
fn a_phase_is_on_the_disk_before_the_next_one() {
    for (files, names, of_run, of_undo) in [
        (
            &["a.JPG", "b.JPG"][..],
            &[("a", "b"), ("b", "a")][..],
            "w r rwrw s w rwrw s w",
            "w rr s w rr s w",
        ),
        (
            &["a.JPG", "sub/b.JPG"],
            &[("a", "x"), ("sub/b", "y")],
            "w r rwrw ss w",
            "w rr ss w",
        ),
    ] {
        let world = World::new(files);
        let before = world.sums();
        let steps = Faulty::none();
        let id = world.run(&steps, &world.plan(names)).unwrap().id;
        assert_eq!(*steps.log.lock().unwrap(), of_run.replace(' ', ""));
        let steps = Faulty::none();
        undo(&mut world.database(), &steps, id, NOW).unwrap();
        assert_eq!(*steps.log.lock().unwrap(), of_undo.replace(' ', ""));
        assert_eq!(world.sums(), before);
    }
}

/// The folder cannot be written in for now: nothing is given up.
#[test]
fn what_cannot_be_moved_now_is_not_given_up() {
    let stuck = || Faulty {
        no_moves: true,
        ..Faulty::none()
    };
    for (files, names) in CASES {
        for at in (2..).step_by(4) {
            let world = World::new(files);
            let before = world.sums();
            let steps = Faulty::new(at, How::CrashAfter);
            let over = crashes(|| world.run(&steps, &world.plan(names)));
            let sums = world.sums();
            match over {
                None => {
                    let recovered = recover(&mut world.database(), &stuck(), NOW).unwrap();
                    let taken = recovered[0].taken.as_ref().unwrap();
                    assert_eq!(taken.again, sums != before, "{at}");
                }
                // All of them have their new names, and are to be undone.
                Some(done) => {
                    let id = done.unwrap().id;
                    let taken = undo(&mut world.database(), &stuck(), id, NOW).unwrap();
                    assert!(taken.again && taken.back == 0, "{taken:?}");
                    assert_eq!(world.state(id), RenameState::Running);
                }
            }
            assert_eq!(world.sums(), sums);
            world.recover();
            assert_eq!(world.sums(), before, "{at}");
            assert!(world.database().running_renames().unwrap().is_empty());
            if steps.steps() <= at {
                break;
            }
        }
    }
}

/// The disk was put back from a copy since: its files have other numbers,
/// and those with hidden names are known by their names, sizes and times.
#[test]
fn a_hidden_file_comes_out_of_a_copy_of_the_disk_too() {
    let world = World::new(&["a.JPG", "b.JPG"]);
    let before = world.sums();
    let plan = world.plan(&[("a", "b"), ("b", "c")]);
    let steps = Faulty {
        before: Some(("/b.JPG", Box::new(|| resume_unwind(Box::new(Crash))))),
        ..Faulty::none()
    };
    assert!(crashes(|| world.run(&steps, &plan)).is_none());
    for name in [".harvest-1-0", ".harvest-1-1"] {
        let (path, copy) = (world.photos.join(name), world.photos.join("copy"));
        let time = fs::metadata(&path).unwrap().modified().unwrap();
        fs::copy(&path, &copy).unwrap();
        let file = File::options().write(true).open(&copy).unwrap();
        file.set_modified(time).unwrap();
        fs::rename(&copy, &path).unwrap();
    }
    world.recover();
    assert_eq!(world.sums(), before);
}

/// One that cannot be moved keeps the others off its old name: until it can
/// they have their new ones, and none is hidden.
#[test]
fn files_that_wait_for_another_one_can_be_seen() {
    let world = World::new(SWAP.0);
    let before = world.sums();
    let id = world.run(&Faulty::none(), &world.plan(SWAP.1)).unwrap().id;
    let after = world.sums();
    let steps = Faulty {
        stuck: Some("/b.JPG"),
        ..Faulty::none()
    };
    let taken = undo(&mut world.database(), &steps, id, NOW).unwrap();
    assert_eq!((taken.back, taken.of, taken.again), (0, 8, true));
    assert_eq!(world.sums(), after);
    assert!(taken.left.iter().all(|path| path.exists()), "{taken:?}");
    world.recover();
    assert_eq!(world.sums(), before);
    assert_eq!(world.state(id), RenameState::Undone);
}

/// The database cannot be written any more: the files go back all the same,
/// and the next start writes it down.
#[test]
fn without_the_database_the_files_go_back_all_the_same() {
    for (files, names) in CASES {
        for writes in 0.. {
            let world = World::new(files);
            let before = world.sums();
            let steps = Faulty::none();
            steps.writes.store(writes, Ordering::Relaxed);
            let Err(failed) = world.run(&steps, &world.plan(names)) else {
                break;
            };
            assert!(matches!(failed.why, Why::Database(_)), "{failed:?}");
            assert_eq!(world.sums(), before, "{writes}");
            assert_eq!(
                (failed.again, failed.left.len()),
                (writes > 0, 0),
                "{writes}"
            );
            let waits = world.database().running_renames().unwrap().len();
            assert_eq!(waits, usize::from(writes > 0));
            world.recover();
            assert_eq!(world.sums(), before, "{writes}");
            assert!(world.database().running_renames().unwrap().is_empty());
        }
    }
}

/// Where the program that is killed renames, and what.
const KILLED: &str = "HARVEST_TEST_KILLED";

/// How many times at least the program is killed.
const KILLS: usize = 40;

/// A folder of `~/.cache/harvest`, where a program that is not a test
/// renames too.
struct Cached(PathBuf);

impl Drop for Cached {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The files of the program that is killed: a chain of new names, every
/// tenth file with a sidecar, and in the second half names that are free.
fn killed_names(n: usize) -> (Vec<String>, Vec<(String, String)>) {
    let mut files = Vec::new();
    let mut names = Vec::new();
    for i in 0..n {
        files.push(format!("P{i:04}.JPG"));
        if i % 10 == 0 {
            files.push(format!("P{i:04}.xmp"));
        }
        let new = if i < n / 2 {
            format!("P{:04}", (i + 1) % (n / 2))
        } else {
            format!("free-{i:04}")
        };
        names.push((format!("P{i:04}"), new));
    }
    (files, names)
}

/// Run by the test below in a program of its own, which it kills.
#[test]
#[ignore = "run and killed by after_a_kill_at_any_moment_every_file_has_its_old_name"]
fn killed_while_it_renames() {
    let Some(dir) = std::env::var_os(KILLED) else {
        return;
    };
    let dir = PathBuf::from(dir);
    let world = World {
        dir: TestDir::new(),
        photos: dir.join("photos"),
        remove_empty: std::cell::Cell::new(false),
    };
    let (_, names) = killed_names(KILLED_FILES);
    let names: Vec<(&str, &str)> = names
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let plan = world.plan(&names);
    let mut database = Database::open(&dir.join("harvest.sqlite3")).unwrap();
    let request = Request {
        place: &world.place(),
        plan: &plan,
        pattern: "{session}",
        now: NOW,
        stop: &AtomicBool::new(false),
        remove_empty: false,
    };
    println!("renaming");
    run(&mut database, &RealFs, &request, |_, _| {}).unwrap();
    println!("renamed");
}

/// The files the program renames.
const KILLED_FILES: usize = 160;

/// The program is killed by SIGKILL at a moment of a rename it chose at
/// random: at its next start every file has its old name and contents,
/// none is lost, and none is left with a hidden name.
#[test]
fn after_a_kill_at_any_moment_every_file_has_its_old_name() {
    let base = gtk::glib::user_cache_dir().join("harvest");
    let dir = Cached(base.join(format!("test-killed-{}", std::process::id())));
    let mut seed = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos() as u64;
    let mut next = |below: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % below.max(1)
    };
    let (files, names) = killed_names(KILLED_FILES);
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let names: Vec<(&str, &str)> = names
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let (mut whole, mut halfway) = (None, 0);
    // The first time may be slower than the others, or faster, as other
    // tests run meanwhile: one that ends before its kill makes the next
    // kills sooner, and it goes on until most of KILLS were in the middle
    // of it, up to four times as many.
    for round in 0..=4 * KILLS {
        if round > KILLS && halfway * 2 > KILLS {
            break;
        }
        let _ = fs::remove_dir_all(&dir.0);
        let world = World::at(TestDir::new(), dir.0.join("photos"), &files);
        let before = world.sums();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "rename::run::tests::killed_while_it_renames"])
            .args(["--ignored", "--nocapture", "--test-threads=1"])
            .env(KILLED, &dir.0)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut out = io::BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        // After the name of the test, on its line.
        while !line.contains("renaming") {
            line.clear();
            assert!(
                io::BufRead::read_line(&mut out, &mut line).unwrap() > 0,
                "{round}"
            );
        }
        let started = std::time::Instant::now();
        // The first time it is not killed: how long it takes.
        let Some(takes) = whole else {
            assert!(child.wait().unwrap().success());
            assert_eq!(world.sums(), renamed(&before, &names));
            whole = Some(started.elapsed());
            continue;
        };
        let at = takes.mul_f64(next(1000) as f64 / 1000.0);
        std::thread::sleep(at.saturating_sub(started.elapsed()));
        if child.try_wait().unwrap().is_some() {
            whole = Some(started.elapsed());
        } else {
            child.kill().unwrap();
        }
        let status = child.wait().unwrap();
        let killed = std::os::unix::process::ExitStatusExt::signal(&status) == Some(libc::SIGKILL);
        let sums = world.sums();
        if killed && sums != before {
            halfway += 1;
        }
        // The next start.
        let recovered = World::recover_in(&dir.0);
        let what = format!("{round}: killed after {at:?} of {takes:?}: {recovered:?}");
        let database = Database::open(&dir.0.join("harvest.sqlite3")).unwrap();
        assert!(database.running_renames().unwrap().is_empty(), "{what}");
        // Killed after the end of it, but for its last word.
        let done = database.rename(1).unwrap().map(|r| r.state);
        let expected = if done == Some(RenameState::Done) {
            renamed(&before, &names)
        } else {
            before
        };
        assert_eq!(world.sums(), expected, "{what}");
    }
    // Most of KILLS were in the middle of it.
    assert!(halfway * 2 > KILLS, "{halfway} of {}", 4 * KILLS);
}

/// Folders that are made for the files, inside each other, go when the
/// rename is taken back; those it left empty go only when asked, and come
/// back with an undo.
#[test]
fn the_folders_of_a_rename_come_and_go_with_it() {
    let (files, names) = ARRANGE;
    // Into a folder in a folder.
    let nested = |world: &World| {
        let mut plan = world.plan(names);
        for m in plan
            .moves
            .iter_mut()
            .filter(|m| m.new_folder == Path::new("2026"))
        {
            m.new_folder = PathBuf::from("2026/03");
        }
        plan
    };
    let world = World::new(files);
    let (before, folders) = (world.sums(), world.folders());
    assert!(folders.contains("sub/deep"));
    let id = world.run(&Faulty::none(), &nested(&world)).unwrap().id;
    assert!(world.photos.join("2026/03/c.JPG").exists() && world.photos.join("sub/deep").is_dir());
    world.undo(id).unwrap();
    assert_eq!(
        (world.sums(), world.folders()),
        (before.clone(), folders.clone())
    );
    // Emptied folders go when asked to, and come back with the undo.
    world.remove_empty.set(true);
    let id = world.run(&Faulty::none(), &nested(&world)).unwrap().id;
    let after = world.folders();
    assert!(
        !after.contains("sub/deep") && after.contains("sub") && after.contains("2026/03"),
        "{after:?}"
    );
    // Only that one was removed; the folders it made are told too.
    let folders_of = world.database().folders_of_rename(id).unwrap();
    let removed: Vec<&String> = (folders_of.iter())
        .filter(|(_, made)| !made)
        .map(|(path, _)| path)
        .collect();
    assert!(
        removed.len() == 1 && removed[0].ends_with("sub/deep"),
        "{folders_of:?}"
    );
    let made: Vec<&String> = (folders_of.iter())
        .filter(|(_, made)| *made)
        .map(|(path, _)| path)
        .collect();
    assert!(
        made.len() == 2 && made[1].ends_with("2026/03"),
        "{folders_of:?}"
    );
    world.undo(id).unwrap();
    assert_eq!(
        (world.sums(), world.folders()),
        (before.clone(), folders.clone())
    );
    // Broken off at any step.
    for how in [How::CrashBefore, How::CrashAfter, How::FailBefore] {
        for at in 0.. {
            let world = World::new(files);
            let before = world.sums();
            world.remove_empty.set(true);
            let steps = Faulty::new(at, how);
            let plan = nested(&world);
            let done = crashes(|| world.run(&steps, &plan));
            let over = steps.steps() <= at;
            world.recover();
            let what = format!("{how:?} at {at}");
            // Done, but for what was left empty.
            let _ = done;
            if world.database().rename(1).unwrap().map(|r| r.state) == Some(RenameState::Done) {
                world.undo(1).unwrap();
            }
            assert_eq!(world.sums(), before, "{what}");
            assert_eq!(world.folders(), folders, "{what}");
            if over {
                break;
            }
        }
    }
}

/// A folder is in the way of one that is to be made, or a file of the
/// same name: nothing is renamed and nothing is lost.
#[test]
fn a_file_where_a_folder_is_to_be_made_stops_the_rename() {
    let (files, names) = ARRANGE;
    let world = World::new(files);
    let before = world.sums();
    let plan = world.plan(names);
    world.write("2026", "a file, not a folder");
    let failed = world.run(&Faulty::none(), &plan).unwrap_err();
    assert!(matches!(failed.why, Why::File(..)), "{failed:?}");
    let mut expected = before.clone();
    let file = &world.sums()["2026"];
    expected.insert("2026".to_owned(), file.clone());
    assert_eq!(world.sums(), expected);
    assert!(world.database().running_renames().unwrap().is_empty());
}

/// Two errors: one that takes the rename back, and one in taking it back;
/// or one in taking it back at the start after a crash.
#[test]
fn an_error_while_a_rename_is_taken_back_loses_nothing() {
    let mut twice = 0;
    for how in [How::FailBefore, How::CrashAfter] {
        for by_links in [false, true] {
            for (files, names) in CASES {
                for at in (1..).step_by(3) {
                    let mut over = false;
                    for also in 0.. {
                        let world = World::new(files);
                        let before = world.sums();
                        let plan = world.plan(names);
                        let mut first = Faulty {
                            by_links,
                            ..Faulty::new(at, how)
                        };
                        if how == How::FailBefore {
                            first.also = at + 1 + also;
                        }
                        let done = crashes(|| world.run(&first, &plan));
                        over = matches!(done, Some(Ok(_)));
                        let last = match done {
                            Some(Ok(_)) => true,
                            Some(Err(_)) => first.steps() <= first.also,
                            None => {
                                let second = Faulty {
                                    by_links,
                                    ..Faulty::new(also, How::FailBefore)
                                };
                                let _ = recover(&mut world.database(), &second, NOW);
                                second.steps() <= also
                            }
                        };
                        let what = format!("{how:?} at {at} and {also}, by links {by_links}");
                        // But for the empty files of a probe that the next
                        // start takes away.
                        let sums = |sums: &Sums| {
                            (sums.iter())
                                .filter(|(path, _)| !path.contains("-probe-"))
                                .map(|(_, sum)| sum.clone())
                                .collect::<BTreeSet<_>>()
                        };
                        assert_eq!(sums(&world.sums()), sums(&before), "{what}");
                        world.recover_by(by_links);
                        let expected = if over {
                            renamed(&before, names)
                        } else {
                            before
                        };
                        assert_eq!(world.sums(), expected, "{what}");
                        assert!(
                            world.database().running_renames().unwrap().is_empty(),
                            "{what}"
                        );
                        if last {
                            break;
                        }
                        twice += 1;
                    }
                    if over {
                        break;
                    }
                }
            }
        }
    }
    assert!(twice > 400, "{twice}");
}

/// A second name of the file itself is at the new one, or something else
/// comes of a link: the old name stays.
#[test]
fn only_a_link_of_the_file_takes_its_old_name() {
    let world = World::new(&["a.JPG", "c.JPG"]);
    let plan = world.plan(&[("a", "x")]);
    // The second name is a file of the folder from now on.
    let mut before = world.sums();
    before.insert("x.JPG".to_owned(), before["a.JPG"].clone());
    let (from, to) = (world.photos.join("a.JPG"), world.photos.join("x.JPG"));
    let (old, new) = (from.clone(), to);
    let steps = Faulty {
        before: Some((
            "x.JPG",
            Box::new(move || fs::hard_link(&old, &new).unwrap()),
        )),
        ..Faulty::none()
    };
    assert!(world.run(&steps, &plan).is_err());
    assert_eq!(world.sums(), before);
    let folder = world.place().folder(Path::new("")).unwrap();
    let steps = Faulty {
        by_links: true,
        ..Faulty::none()
    };
    assert!(change_name(&steps, (&folder, "a.JPG"), (&folder, "x.JPG")).is_err());
    assert_eq!(world.sums(), before);
    assert_eq!(fs::metadata(&from).unwrap().nlink(), 2);

    struct Astray;
    impl Fs for Astray {
        fn hard_link(&self, from: &Path, to: &Path) -> io::Result<()> {
            fs::hard_link(from, to.with_file_name("third.JPG"))?;
            fs::write(to, "theirs")?;
            Err(io::Error::from_raw_os_error(libc::EIO))
        }
        fn rename_no_replace(&self, _: &Path, _: &Path) -> io::Result<()> {
            Err(io::Error::from_raw_os_error(libc::EINVAL))
        }
    }
    impl Steps for Astray {}
    let world = World::new(&["a.JPG"]);
    let mut before = world.sums();
    before.insert("third.JPG".to_owned(), before["a.JPG"].clone());
    let folder = world.place().folder(Path::new("")).unwrap();
    assert!(change_name(&Astray, (&folder, "a.JPG"), (&folder, "x.JPG")).is_err());
    let mut after = world.sums();
    assert!(after.remove("x.JPG").is_some());
    assert_eq!(after, before);
    assert_eq!(fs::read(world.photos.join("x.JPG")).unwrap(), b"theirs");
}

/// The photo is deleted after a crash, and a hidden file of another program
/// has the name that it would have had in between.
#[test]
fn a_file_that_is_not_the_one_of_the_plan_gets_no_name_of_it() {
    let world = World::new(&["a.JPG", "b.JPG"]);
    let plan = world.plan(&[("a", "b"), ("b", "a")]);
    let steps = Faulty {
        before: Some((".harvest-1-0", Box::new(|| resume_unwind(Box::new(Crash))))),
        ..Faulty::none()
    };
    assert!(crashes(|| world.run(&steps, &plan)).is_none());
    fs::remove_file(world.photos.join("a.JPG")).unwrap();
    world.write(".harvest-1-0", "theirs");
    let before = world.sums();
    let recovered = world.recover();
    let taken = recovered[0].taken.as_ref().unwrap();
    assert_eq!((taken.back, taken.of, taken.again), (1, 2, false));
    assert_eq!(taken.left, [world.photos.join("a.JPG")]);
    assert_eq!(world.sums(), before);
}

/// Names of one file, as of a copy that takes no room: each goes its own
/// way, also by links.
#[test]
fn a_file_with_several_names_keeps_them_all() {
    for by_links in [false, true] {
        for crash in [None, Some(4), Some(9), Some(12), Some(15), Some(20)] {
            let world = World::new(&["a.JPG", "c.JPG"]);
            fs::hard_link(world.photos.join("a.JPG"), world.photos.join("b.JPG")).unwrap();
            fs::hard_link(world.photos.join("a.JPG"), world.photos.join("d.JPG")).unwrap();
            let before = world.sums();
            let names = [("a", "b"), ("b", "a"), ("c", "e")];
            let plan = world.plan(&names);
            let steps = match crash {
                None => Faulty {
                    by_links,
                    ..Faulty::none()
                },
                Some(at) => Faulty {
                    by_links,
                    ..Faulty::new(at, How::CrashAfter)
                },
            };
            match crashes(|| world.run(&steps, &plan)) {
                None => {
                    world.recover_by(by_links);
                    assert_eq!(world.sums(), before, "{by_links} {crash:?}");
                }
                Some(result) => {
                    let id = result.unwrap().id;
                    assert_eq!(world.sums(), renamed(&before, &names));
                    assert_eq!(world.undo(id).unwrap().back, 3);
                    assert_eq!(world.sums(), before);
                }
            }
            assert_eq!(fs::metadata(world.photos.join("d.JPG")).unwrap().nlink(), 3);
        }
    }
}

#[test]
fn a_kit_that_cannot_go_back_whole_stays_and_the_rest_goes() {
    type Change = fn(&Path);
    let changes: [Change; 5] = [
        |p| fs::write(p.join("p.RW2"), "edited since").unwrap(),
        |p| fs::rename(p.join("p.RW2"), p.join("elsewhere.RW2")).unwrap(),
        |p| fs::write(p.join("a.xmp"), "in its way").unwrap(),
        |p| {
            // Another file of the same size and time.
            let time = fs::metadata(p.join("p.JPG")).unwrap().modified().unwrap();
            fs::copy(p.join("p.JPG"), p.join("other")).unwrap();
            let file = File::options().write(true).open(p.join("other")).unwrap();
            file.set_modified(time).unwrap();
            fs::rename(p.join("other"), p.join("p.JPG")).unwrap();
        },
        |p| {
            // The same size, another time.
            let file = File::options().write(true).open(p.join("p.JPG")).unwrap();
            file.set_modified(std::time::SystemTime::UNIX_EPOCH)
                .unwrap();
        },
    ];
    for (n, change) in changes.into_iter().enumerate() {
        let world = World::new(DIRECT.0);
        let id = world
            .run(&Faulty::none(), &world.plan(DIRECT.1))
            .unwrap()
            .id;
        change(&world.photos);
        let mut expected = world.sums();
        let photo = expected.remove("sub/q.JPG").unwrap();
        expected.insert("sub/b.JPG".to_owned(), photo);
        let taken = world.undo(id).unwrap();
        assert_eq!((taken.back, taken.of, taken.again), (1, 4, false), "{n}");
        let mut left = taken.left;
        left.sort();
        let names = ["p.JPG", "p.RW2", "p.xmp"].map(|name| world.photos.join(name));
        assert_eq!(left, names, "{n}");
        assert_eq!(world.sums(), expected, "{n}");
        assert_eq!(world.state(id), RenameState::Undone);
        let mut states = world.file_states(id);
        states.sort_by_key(|s| *s == RenamedState::Failed);
        let failed = RenamedState::Failed;
        assert_eq!(
            states,
            [RenamedState::Undone, failed, failed, failed],
            "{n}"
        );
        assert!(world.recover().is_empty());
    }
}

/// The one that stays holds the old name of another, and so on.
#[test]
fn a_kit_that_stays_keeps_those_whose_names_it_has() {
    let names = [("a", "b"), ("b", "c"), ("c", "a"), ("d", "e")];
    let world = World::new(&["a.JPG", "b.JPG", "c.JPG", "c.RW2", "d.JPG"]);
    let id = world.run(&Faulty::none(), &world.plan(&names)).unwrap().id;
    fs::write(world.photos.join("b.JPG"), "edited since").unwrap();
    let mut expected = world.sums();
    let photo = expected.remove("e.JPG").unwrap();
    expected.insert("d.JPG".to_owned(), photo);
    // The RW2 of a kit stays with its JPG.
    let taken = world.undo(id).unwrap();
    assert_eq!((taken.back, taken.of, taken.left.len()), (1, 5, 4));
    assert_eq!(world.sums(), expected);
    // Nothing at all can go back: it is done still.
    let world = World::new(&["a.JPG", "b.JPG"]);
    let id = world
        .run(&Faulty::none(), &world.plan(&[("a", "b"), ("b", "a")]))
        .unwrap()
        .id;
    fs::write(world.photos.join("b.JPG"), "edited since").unwrap();
    let before = world.sums();
    let taken = world.undo(id).unwrap();
    assert_eq!((taken.back, taken.of, taken.left.len()), (0, 2, 2));
    assert_eq!((world.sums(), world.state(id)), (before, RenameState::Done));
}

#[test]
fn a_later_rename_is_undone_first() {
    let world = World::new(&["a.JPG", "b.JPG", "c.JPG"]);
    let before = world.sums();
    let first = world
        .run(&Faulty::none(), &world.plan(&[("a", "x"), ("b", "y")]))
        .unwrap()
        .id;
    let between = world.sums();
    let second = world
        .run(&Faulty::none(), &world.plan(&[("x", "z")]))
        .unwrap()
        .id;
    let other = world
        .run(&Faulty::none(), &world.plan(&[("c", "d")]))
        .unwrap()
        .id;
    assert!(matches!(world.undo(first), Err(CannotUndo::Newer)));
    assert_eq!(world.undo(other).unwrap().back, 1);
    assert_eq!(world.undo(second).unwrap().back, 1);
    assert_eq!(world.sums(), between);
    assert_eq!(world.undo(first).unwrap().back, 2);
    assert_eq!(world.sums(), before);
    assert!(matches!(world.undo(99), Err(CannotUndo::NotDone)));
}

/// Another program has made a file with the old name since the crash: the
/// file with the hidden name can be seen again, and replaces nothing.
#[test]
fn a_file_whose_old_name_is_taken_after_a_crash_comes_out_under_another() {
    for (theirs, name) in [
        (&["a.JPG"][..], "x.JPG"),
        (&["a.JPG", "x.JPG"], "a-1.JPG"),
        (&["a.JPG", "x.JPG", "a-1.JPG", "a-2.JPG"], "a-3.JPG"),
    ] {
        let world = World::new(&["a.JPG", "b.JPG", "c.JPG"]);
        let before = world.sums();
        let plan = world.plan(&[("a", "x"), ("b", "c"), ("c", "b")]);
        // All of them have the names in between.
        let steps = Faulty {
            before: Some(("x.JPG", Box::new(|| resume_unwind(Box::new(Crash))))),
            ..Faulty::none()
        };
        assert!(crashes(|| world.run(&steps, &plan)).is_none());
        for file in theirs {
            world.write(file, &format!("theirs: {file}"));
        }
        // Those of the other program as they are, two photos under their
        // old names, and the third one under another; nothing hidden.
        let mut expected = world.sums();
        expected.retain(|path, _| !path.contains(".harvest-"));
        assert_eq!(expected.len(), theirs.len());
        for (path, old) in [(name, "a.JPG"), ("b.JPG", "b.JPG"), ("c.JPG", "c.JPG")] {
            let there = expected.insert(path.to_owned(), before[old].clone());
            assert!(there.is_none(), "{path}");
        }
        let recovered = world.recover();
        let taken = recovered[0].taken.as_ref().unwrap();
        assert!(!taken.again);
        assert_eq!(world.sums(), expected, "{theirs:?}");
        assert!(
            taken.left.iter().all(|path| path.exists()),
            "{:?}",
            taken.left
        );
        assert!(world.database().running_renames().unwrap().is_empty());
        let moved = world.database().files_of_rename(1).unwrap();
        let paths: Vec<PathBuf> = (moved.iter())
            .filter(|f| f.state == RenamedState::Failed)
            .map(|f| PathBuf::from(&f.new_path))
            .collect();
        let mut left = taken.left.clone();
        left.sort();
        assert_eq!(paths, left);
    }
}

#[test]
fn a_rename_whose_folder_is_not_there_waits_for_it() {
    let world = World::new(SWAP.0);
    let before = world.sums();
    let plan = world.plan(SWAP.1);
    let steps = Faulty::new(20, How::CrashAfter);
    assert!(crashes(|| world.run(&steps, &plan)).is_none());
    let away = world.dir.path().join("unplugged");
    fs::rename(&world.photos, &away).unwrap();
    let recovered = world.recover();
    assert!(recovered.len() == 1 && recovered[0].taken.is_none());
    assert_eq!(recovered[0].root, world.photos);
    // Nothing is renamed there meanwhile, above or below it.
    fs::create_dir_all(&world.photos).unwrap();
    let files = World::at(TestDir::new(), world.photos.join("sub"), &["n.JPG"]);
    let plan = files.plan(&[("n", "m")]);
    let request = Request {
        place: &files.place(),
        plan: &plan,
        pattern: "",
        now: NOW,
        stop: &AtomicBool::new(false),
        remove_empty: false,
    };
    let busy = run(&mut world.database(), &RealFs, &request, |_, _| {}).unwrap_err();
    assert!(matches!(busy.why, Why::Busy), "{busy:?}");
    fs::remove_dir_all(&world.photos).unwrap();
    fs::rename(&away, &world.photos).unwrap();
    assert!(!world.recover()[0].taken.as_ref().unwrap().again);
    assert_eq!(world.sums(), before);
    assert!(world.recover().is_empty());
}

#[test]
fn two_renames_of_one_place_do_not_run_at_once() {
    let world = World::new(&["a.JPG", "sub/b.JPG"]);
    let before = world.sums();
    let done = world
        .run(&Faulty::none(), &world.plan(&[("a", "x")]))
        .unwrap()
        .id;
    let plan = world.plan(&[("sub/b", "y")]);
    let steps = Faulty::new(3, How::CrashAfter);
    assert!(crashes(|| world.run(&steps, &plan)).is_none());
    let sums = world.sums();
    let busy = world
        .run(&Faulty::none(), &world.plan(&[("x", "z")]))
        .unwrap_err();
    assert!(matches!(busy.why, Why::Busy), "{busy:?}");
    assert!(matches!(world.undo(done), Err(CannotUndo::Busy)));
    assert_eq!(world.sums(), sums);
    world.recover();
    assert_eq!(world.undo(done).unwrap().back, 1);
    assert_eq!(world.sums(), before);
}

/// The numbers are used up as the plan is written down, and only then (D35).
#[test]
fn the_numbers_of_the_counter_are_taken_with_the_plan() {
    let world = World::new(&["a.JPG", "b.JPG", "c.JPG"]);
    let before = world.sums();
    world.database().set_next_number(41).unwrap();
    let files = world.files(&[("a", ""), ("b", "")]);
    let plan = make_plan(&files, &asked("n{counter}", 41));
    assert_eq!(world.database().next_number().unwrap(), 41);
    let id = world.run(&Faulty::none(), &plan).unwrap().id;
    assert!(world.photos.join("n0041.JPG").exists() && world.photos.join("n0042.JPG").exists());
    let numbers = |world: &World| {
        let database = world.database();
        (
            database.next_number().unwrap(),
            database.given_numbers().unwrap(),
        )
    };
    assert_eq!(numbers(&world), (43, 43));
    assert_eq!(
        world.sums(),
        renamed(&before, &[("a", "n0041"), ("b", "n0042")])
    );
    // Undone, they stay given.
    world.undo(id).unwrap();
    assert_eq!(numbers(&world), (43, 43));
    // An import has taken some since the plan was made.
    let plan = make_plan(&world.files(&[("a", "")]), &asked("n{counter}", 41));
    let gone = world.run(&Faulty::none(), &plan).unwrap_err();
    assert!(matches!(gone.why, Why::NumbersGone), "{gone:?}");
    assert_eq!((numbers(&world), world.sums()), ((43, 43), before));
    assert!(world.database().running_renames().unwrap().is_empty());
}

/// A hidden file of a crash whose database was lost has the name in between:
/// the rename is taken back and the next one has others.
#[test]
fn a_name_in_between_that_is_taken_is_left_alone() {
    for (files, names) in [SWAP] {
        for taken in [".harvest-1-0", ".harvest-1-3"] {
            let world = World::new(files);
            world.write(taken, "left");
            let before = world.sums();
            let plan = world.plan(names);
            let failed = world.run(&Faulty::none(), &plan).unwrap_err();
            assert!(matches!(failed.why, Why::File(..)), "{failed:?}");
            assert!(failed.left.is_empty());
            assert_eq!(world.sums(), before);
            world.run(&Faulty::none(), &world.plan(names)).unwrap();
            assert_eq!(world.sums(), renamed(&before, names));
        }
    }
}

#[test]
fn a_folder_of_a_place_is_in_it() {
    let world = World::new(&["sub/b.JPG"]);
    fs::create_dir_all(world.dir.path().join("elsewhere")).unwrap();
    std::os::unix::fs::symlink("../elsewhere", world.photos.join("link")).unwrap();
    let place = world.place();
    assert!(place.folder(Path::new("sub")).is_ok() && place.folder(Path::new("")).is_ok());
    for folder in ["link", "..", "sub/..", "/", "missing", "sub/b.JPG"] {
        assert!(place.folder(Path::new(folder)).is_err(), "{folder}");
    }
}

/// `udisksctl` for the device of the image, which belongs to the test.
fn udisks(command: &str) -> bool {
    let device = std::env::var("HARVEST_TEST_CARD_DEVICE").unwrap();
    std::process::Command::new("udisksctl")
        .args([command, "--no-user-interaction", "-b", &device])
        .output()
        .is_ok_and(|out| out.status.success())
}

/// Photos on the image. They are of one size and time, so that on FAT and
/// exFAT nothing but the plan tells one from another.
fn on_image(files: &[&str]) -> World {
    let image = PathBuf::from(std::env::var("HARVEST_TEST_CARD").unwrap());
    let photos = image.join("photos");
    let _ = fs::remove_dir_all(&photos);
    let world = World::at(TestDir::new(), photos, &[]);
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_790_000_000);
    for file in files {
        let path = world.photos.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("{file:20}")).unwrap();
        File::open(&path).unwrap().set_modified(time).unwrap();
    }
    world
}

#[test]
#[ignore = "needs the image of a card: build-aux/na-obrazach.sh"]
fn files_keep_their_contents_whatever_breaks_off_on_an_image() {
    let pair: Case = (&["a.JPG", "b.JPG"], &[("a", "b"), ("b", "a")]);
    for (files, names) in CASES.into_iter().chain([pair]) {
        let world = on_image(files);
        assert!(
            !world
                .place()
                .folder(Path::new(""))
                .unwrap()
                .has_lasting_numbers()
        );
        let before = world.sums();
        let id = world.run(&Faulty::none(), &world.plan(names)).unwrap().id;
        assert_eq!(world.sums(), renamed(&before, names));
        assert_eq!(world.undo(id).unwrap().left, Vec::<PathBuf>::new());
        assert_eq!(world.sums(), before);
        // Not at every step: these file systems are slow to sync.
        for (how, each) in [
            (How::CrashBefore, 2),
            (How::CrashAfter, 4),
            (How::FailBefore, 5),
            (How::FailOn, 5),
        ] {
            for at in (1..).step_by(each) {
                let steps = Faulty::new(at, how);
                let ended = crashes(|| world.run(&steps, &world.plan(names)));
                if steps.steps() <= at {
                    world.undo(ended.unwrap().unwrap().id).unwrap();
                    break;
                }
                // Some of them after the medium was out, as after a restart.
                if at % 8 == 1 && how == How::CrashAfter {
                    assert!(udisks("unmount") && udisks("mount"));
                    assert!(world.photos.exists());
                }
                world.recover();
                assert_eq!(world.sums(), before, "{how:?} at {at}");
                assert!(world.database().running_renames().unwrap().is_empty());
            }
        }
        // An undo of it all that breaks off.
        for at in (1..).step_by(4) {
            let id = world.run(&Faulty::none(), &world.plan(names)).unwrap().id;
            let steps = Faulty::new(at, How::CrashAfter);
            let database = &mut world.database();
            let over = crashes(|| undo(database, &steps, id, NOW).unwrap()).is_some();
            world.recover();
            assert_eq!(world.sums(), before, "undo at {at}");
            if over {
                break;
            }
        }
        fs::remove_dir_all(&world.photos).unwrap();
    }
}

#[test]
#[ignore = "needs the image of a card: build-aux/na-obrazach.sh"]
fn names_that_differ_in_letters_only_are_one_on_an_image() {
    let world = on_image(&["IMG.JPG", "IMG.RW2", "b.JPG", "Stays.JPG", "sub/x.JPG"]);
    let before = world.sums();
    assert_eq!(world.files(&[]).ignore_case.len(), 2);
    // The letters of a name alone.
    let names = [("IMG", "img"), ("b", "B")];
    let plan = world.plan(&names);
    assert!(plan.two_phases && plan.can_run());
    let id = world.run(&Faulty::none(), &plan).unwrap().id;
    assert_eq!(world.sums(), renamed(&before, &names));
    assert_eq!(world.undo(id).unwrap().back, 3);
    assert_eq!(world.sums(), before);
    // The name of another one in other letters.
    let names = [("IMG", "B"), ("b", "Img")];
    let plan = world.plan(&names);
    assert!(plan.two_phases);
    let id = world.run(&Faulty::none(), &plan).unwrap().id;
    assert_eq!(world.sums(), renamed(&before, &names));
    assert_eq!(world.undo(id).unwrap().back, 3);
    assert_eq!(world.sums(), before);
    // One that stays.
    let plan = world.plan(&[("b", "stays")]);
    assert_eq!(plan.problems(), 1);
    let failed = world.run(&Faulty::none(), &plan).unwrap_err();
    assert!(matches!(failed.why, Why::NotReady));
    // Even a plan that does not know refuses, and replaces nothing.
    let mut plan = world.plan(&[("b", "free")]);
    plan.moves[0].new = "stays.JPG".to_owned();
    let failed = world.run(&Faulty::none(), &plan).unwrap_err();
    assert!(matches!(failed.why, Why::Changed(_)), "{failed:?}");
    assert_eq!(world.sums(), before);
    for how in [How::CrashBefore, How::CrashAfter] {
        for at in 0.. {
            let plan = world.plan(&names);
            let crashed = crashes(|| world.run(&Faulty::new(at, how), &plan));
            if let Some(done) = crashed {
                world.undo(done.unwrap().id).unwrap();
                break;
            }
            world.recover();
            assert_eq!(world.sums(), before, "{how:?} at {at}");
        }
    }
    assert_eq!(world.sums(), before);
    fs::remove_dir_all(&world.photos).unwrap();
}

#[test]
#[ignore = "needs the image of a card: build-aux/na-obrazach.sh"]
fn nothing_is_renamed_on_a_card_on_an_image() {
    let image = PathBuf::from(std::env::var("HARVEST_TEST_CARD").unwrap());
    fs::create_dir_all(image.join("DCIM/100TEST")).unwrap();
    fs::write(image.join("DCIM/100TEST/P1.JPG"), "photo").unwrap();
    fs::create_dir_all(image.join("photos")).unwrap();
    for folder in ["", "DCIM", "DCIM/100TEST", "photos"] {
        let opened = Place::open(&image.join(folder));
        assert!(
            matches!(opened, Err(CannotOpen::Card)),
            "{folder}: {opened:?}"
        );
    }
    fs::remove_dir_all(image.join("DCIM")).unwrap();
    assert!(Place::open(&image.join("photos")).is_ok());
    fs::remove_dir(image.join("photos")).unwrap();
}

#[test]
fn a_file_written_to_since_its_rename_is_not_taken_back() {
    let world = World::new(DIRECT.0);
    let plan = world.plan(DIRECT.1);
    let id = world.run(&Faulty::none(), &plan).unwrap().id;
    // The same file, which an editor wrote to since and gave back its time:
    // the same number and time, another size.
    let renamed = world.photos.join("p.JPG");
    let time = fs::metadata(&renamed).unwrap().modified().unwrap();
    let mut file = fs::OpenOptions::new().append(true).open(&renamed).unwrap();
    io::Write::write_all(&mut file, b"edited").unwrap();
    file.set_modified(time).unwrap();
    drop(file);
    let undone = world.undo(id);
    assert!(renamed.exists(), "{undone:?}");
    assert!(!world.photos.join("a.JPG").exists(), "{undone:?}");
}

/// A rename counts its photos and videos, as the Log lists it too, and
/// its undo; the comments of gThumb go with them uncounted.
#[test]
fn the_files_of_a_rename_are_counted_without_their_comments() {
    let world = World::new(&[
        "a.JPG",
        "a.RW2",
        ".comments/a.JPG.xml",
        ".comments/a.RW2.xml",
        "b.JPG",
        ".comments/b.JPG.xml",
    ]);
    let plan = world.plan(&[("a", "p"), ("b", "q")]);
    let done = world.run(&Faulty::none(), &plan).unwrap();
    assert_eq!(done.files, 3);
    let listed = |state| {
        let renames = world.database().renames().unwrap();
        (renames.iter())
            .find(|r| r.id == done.id && r.state == state)
            .map(|r| (r.files, r.back))
    };
    assert_eq!(listed(RenameState::Done), Some((3, 0)));
    world.undo(done.id).unwrap();
    assert_eq!(listed(RenameState::Undone), Some((3, 3)));
}

#[test]
fn a_comment_of_gthumb_goes_with_its_photo_and_back() {
    let world = World::new(&[
        "a.JPG",
        "a.RW2",
        ".comments/a.JPG.xml",
        ".comments/a.RW2.xml",
        ".comments/gone.JPG.xml",
        "sub/b.JPG",
        "sub/.comments/b.JPG.xml",
    ]);
    let before = (world.sums(), world.folders());
    // Into a new folder, which gets a folder of comments; the folders the
    // files leave empty go.
    world.remove_empty.set(true);
    let plan = world.plan(&[("a", "2026/p"), ("sub/b", "2026/q")]);
    let id = world.run(&Faulty::none(), &plan).unwrap().id;
    let sums = world.sums();
    let moved = |old: &str, new: &str| sums.get(new).map(|s| &s.0) == Some(&before.0[old].0);
    assert!(
        moved(".comments/a.JPG.xml", "2026/.comments/p.JPG.xml"),
        "{sums:?}"
    );
    assert!(
        moved(".comments/a.RW2.xml", "2026/.comments/p.RW2.xml"),
        "{sums:?}"
    );
    assert!(
        moved("sub/.comments/b.JPG.xml", "2026/.comments/q.JPG.xml"),
        "{sums:?}"
    );
    // The comment of no photo stays, and with it its folder; that of sub
    // is left empty and goes with sub.
    assert!(sums.contains_key(".comments/gone.JPG.xml"), "{sums:?}");
    let folders = world.folders();
    assert!(
        !folders.contains("sub") && folders.contains(".comments"),
        "{folders:?}"
    );
    // Each comment after its photo: gThumb takes one older than its photo
    // for a comment that is out of date.
    let changed = |path: &str| {
        let meta = fs::metadata(world.photos.join(path)).unwrap();
        (meta.ctime(), meta.ctime_nsec())
    };
    assert!(changed("2026/.comments/p.JPG.xml") >= changed("2026/p.JPG"));
    assert!(changed("2026/.comments/q.JPG.xml") >= changed("2026/q.JPG"));
    world.undo(id).unwrap();
    assert_eq!((world.sums(), world.folders()), before);
}
