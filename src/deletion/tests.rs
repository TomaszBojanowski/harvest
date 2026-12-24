// SPDX-License-Identifier: GPL-3.0-or-later

//! On folders of tests that stand for cards and, with `on_an_image`, on
//! images of FAT32 and exFAT (`build-aux/na-obrazach.sh`).

use std::cell::{Cell, RefCell};

use sha1::{Digest, Sha1};

use super::gate::Unmet;
use super::*;
use crate::copy::hex;
use crate::db::{FileState, ImportState, NewFile, NewImport, UploadTo, Uploaded, Verified};
use crate::testutil::{Elsewhere, TestDir};

const NOW: i64 = 1_800_000_000;

/// An import of these files from a card, each copied and verified.
struct Import {
    dir: TestDir,
    id: i64,
    names: Vec<String>,
}

fn bytes_of(name: &str) -> Vec<u8> {
    let seed: usize = name.bytes().map(usize::from).sum();
    (0..5000 + seed)
        .map(|i| ((i * 31 + seed) % 251) as u8)
        .collect()
}

fn set_time(path: &Path, seconds: i64) {
    let time =
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::try_from(seconds).unwrap());
    let file = File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

fn set_time_ns(path: &Path, ns: i64) {
    let since = std::time::Duration::from_nanos(u64::try_from(ns).unwrap());
    let file = File::options().write(true).open(path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + since).unwrap();
}

fn mtime(path: &Path) -> i64 {
    crate::on_disk::mtime_ns(&fs::symlink_metadata(path).unwrap()).unwrap()
}

impl Import {
    fn new(names: &[&str]) -> Self {
        let dir = TestDir::new();
        for name in names {
            let path = dir.write(&format!("card/DCIM/100TEST/{name}"), &bytes_of(name));
            set_time(&path, 1_790_000_000);
        }
        let card = dir.path().join("card");
        Self::of_card(dir, &card, names)
    }

    /// The same with the files on the card at `card`, which are there.
    fn of_card(dir: TestDir, card: &Path, names: &[&str]) -> Self {
        let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
        let photos = dir.path().join("photos");
        let new = NewImport {
            started_at: 1,
            source_kind: "card",
            source_label: "LUMIX".to_owned(),
            source_uuid: Some("1234-ABCD".to_owned()),
            source_path: card.to_string_lossy().into_owned(),
            destination: photos.to_string_lossy().into_owned(),
            pattern: "{name}{ext}".to_owned(),
            template: None,
            upload: None,
        };
        let plan = |_| {
            names
                .iter()
                .map(|name| {
                    let source = format!("DCIM/100TEST/{name}");
                    NewFile {
                        shot: 0,
                        size: bytes_of(name).len() as u64,
                        mtime_ns: mtime(&card.join(&source)),
                        source_path: source,
                        taken: None,
                        shift: 0,
                        camera: None,
                        key: None,
                        target_path: (*name).to_owned(),
                        session: None,
                    }
                })
                .collect()
        };
        let id = database.plan_import(&new, 0, plan).unwrap();
        for (record, name) in database.files(id).unwrap().iter().zip(names) {
            let bytes = bytes_of(name);
            let copy = dir.write(&format!("photos/{name}"), &bytes);
            let verified = Verified {
                target_path: name,
                copy: &copy,
                mtime_ns: Some(mtime(&copy)),
                sha1: &hex(&Sha1::digest(&bytes)),
                duplicate: false,
                warning: None,
            };
            database.mark_verified(record.id, &verified).unwrap();
        }
        database
            .set_import_state(id, ImportState::Finished, NOW)
            .unwrap();
        Self {
            dir,
            id,
            names: names.iter().map(|n| (*n).to_owned()).collect(),
        }
    }

    fn database(&self) -> Database {
        Database::open(&self.dir.path().join("harvest.sqlite3")).unwrap()
    }

    fn root(&self) -> Root {
        Root::open(&self.dir.path().join("card")).unwrap()
    }

    fn on_card(&self, name: &str) -> PathBuf {
        self.dir.path().join("card/DCIM/100TEST").join(name)
    }

    fn copy(&self, name: &str) -> PathBuf {
        self.dir.path().join("photos").join(name)
    }

    fn run_with(&self, steps: &impl Steps, stop: &AtomicBool) -> Result<Outcome, Refused> {
        let root = self.root();
        let request = Request {
            import: self.id,
            root: &root,
            after_upload: None,
            server: None,
        };
        run(&self.database(), steps, &request, stop, || NOW, |_, _| {})
    }

    fn run(&self, steps: &impl Steps) -> Outcome {
        self.run_with(steps, &AtomicBool::new(false)).unwrap()
    }

    /// The files of the import that are on the card, by their names.
    fn left_on_card(&self) -> Vec<&str> {
        let left = self.names.iter().filter(|n| self.on_card(n).exists());
        left.map(String::as_str).collect()
    }

    fn states(&self) -> Vec<FileState> {
        let files = self.database().files(self.id).unwrap();
        files.iter().map(|f| f.state).collect()
    }

    fn gate(&self) -> Gate {
        let root = self.root();
        let import = self.database().card_import(self.id, None).unwrap();
        gate_of(&import, Some(&root), false).unwrap()
    }

    /// Every copy is as it was made.
    fn copies_whole(&self) -> bool {
        let whole = |n: &String| fs::read(self.copy(n)).is_ok_and(|b| b == bytes_of(n));
        self.names.iter().all(whole)
    }
}

const THREE: [&str; 3] = ["P1.JPG", "P1.RW2", "P2.MP4"];
const VERIFIED: FileState = FileState::Verified;
const DELETED: FileState = FileState::DeletedFromCard;

/// The steps as they are, written down, with one made to fail.
#[derive(Default)]
struct Failing<'a> {
    said: RefCell<Vec<String>>,
    unlinks: Cell<usize>,
    /// The unlink of this number, from 0, and the sync after it.
    unlink: Option<(usize, i32)>,
    sync: Option<(usize, i32)>,
    /// The program ends after the unlink of this number.
    crash_after: Option<usize>,
    present: Option<bool>,
    /// Called with the name of a copy before it is read, and after.
    before_read: Option<&'a dyn Fn(&str)>,
    after_read: Option<&'a dyn Fn(&str)>,
    read_error: Option<i32>,
    stat_error: Option<i32>,
}

impl Failing<'_> {
    fn say(&self, what: &str, name: &OsStr) {
        let line = format!("{what} {}", name.to_string_lossy());
        self.said.borrow_mut().push(line);
    }
}

fn errno(code: i32) -> io::Error {
    io::Error::from_raw_os_error(code)
}

impl Steps for Failing<'_> {
    fn stat(&self, folder: &Folder, name: &OsStr) -> io::Result<Stat> {
        match self.stat_error {
            Some(code) => Err(errno(code)),
            None => RealSteps.stat(folder, name),
        }
    }

    fn sum_of_copy(&self, copy: &Path, buffer: &mut [u8]) -> io::Result<(String, u64)> {
        let name = copy.file_name().unwrap();
        self.say("read", name);
        if let Some(before) = self.before_read {
            before(&name.to_string_lossy());
        }
        let read = match self.read_error {
            Some(code) => Err(errno(code)),
            None => RealSteps.sum_of_copy(copy, buffer),
        };
        if let Some(after) = self.after_read {
            after(&name.to_string_lossy());
        }
        read
    }

    fn unlink(&self, root: &Root, folder: &Folder, name: &OsStr) -> io::Result<()> {
        let nth = self.unlinks.replace(self.unlinks.get() + 1);
        if let Some((_, code)) = self.unlink.filter(|(n, _)| *n == nth) {
            return Err(errno(code));
        }
        self.say("unlink", name);
        RealSteps.unlink(root, folder, name)?;
        assert!(self.crash_after != Some(nth), "a crash of the program");
        Ok(())
    }

    fn sync(&self, folder: &Folder) -> io::Result<()> {
        self.say("sync", OsStr::new(""));
        match self.sync.filter(|(n, _)| *n + 1 == self.unlinks.get()) {
            Some((_, code)) => Err(errno(code)),
            None => RealSteps.sync(folder),
        }
    }

    fn is_present(&self, root: &OpenCard) -> Option<bool> {
        self.present.or_else(|| RealSteps.is_present(root))
    }
}

/// Exactly the files of the plan go; what else is on the card stays, the
/// folders too, and each copy is read before its file goes.
#[test]
fn the_files_of_the_plan_are_deleted_and_nothing_else() {
    let import = Import::new(&THREE);
    let others = ["P1.JPG.xmp", "P2.RW2", "P9.JPG"].map(|name| {
        let path = format!("card/DCIM/100TEST/{name}");
        import.dir.write(&path, b"not of the import")
    });
    let more = import
        .dir
        .write("card/DCIM/101TEST/P1.JPG", &bytes_of("P1.JPG"));
    let empty = import.dir.path().join("card/DCIM/102TEST");
    fs::create_dir(&empty).unwrap();
    assert!(matches!(import.gate(), Gate::Open { files: 3, .. }));

    let steps = Failing::default();
    let seen = RefCell::new(Vec::new());
    let root = import.root();
    let request = Request {
        import: import.id,
        root: &root,
        after_upload: None,
        server: None,
    };
    let stop = AtomicBool::new(false);
    let tell = |done, of| seen.borrow_mut().push((done, of));
    let outcome = run(&import.database(), &steps, &request, &stop, || NOW, tell).unwrap();
    assert_eq!((outcome.deleted, outcome.gone), (3, 0));
    assert!(outcome.left.is_empty() && outcome.stopped.is_none());
    assert_eq!(*seen.borrow(), [(1, 3), (2, 3), (3, 3)]);
    let expected: Vec<String> = THREE
        .iter()
        .flat_map(|n| {
            [
                format!("read {n}"),
                format!("unlink {n}"),
                "sync ".to_owned(),
            ]
        })
        .collect();
    assert_eq!(*steps.said.borrow(), expected);

    assert!(import.left_on_card().is_empty());
    assert!(others.iter().all(|path| path.exists()));
    assert!(more.exists() && empty.is_dir());
    assert!(import.copies_whole());
    assert_eq!(import.states(), [DELETED; 3]);
    let done = Gate::Done {
        deleted: 3,
        stay: 0,
    };
    assert_eq!(import.gate(), done);
    let database = import.database();
    assert_eq!(database.deleted_at(import.id).unwrap(), Some(NOW));
    assert!(database.deletions_broken_off().unwrap().is_empty());
}

const SERVER: &str = "https://photos.example.org";

impl Import {
    /// Every file of it was uploaded to `SERVER`.
    fn upload(&self) {
        let database = self.database();
        let to = UploadTo {
            server: SERVER.to_owned(),
            album: None,
            stacks: false,
        };
        database.queue_import(self.id, &to).unwrap();
        for file in database.files(self.id).unwrap() {
            let uploaded = Uploaded {
                asset: "asset",
                already: false,
                trashed: false,
            };
            database.upload_done(SERVER, file.id, &uploaded).unwrap();
        }
    }

    /// Deletes its files only after their upload, with `ask` as the server.
    fn run_asking(
        &self,
        steps: &impl Steps,
        stop: &AtomicBool,
        ask: &Ask<'_>,
    ) -> Result<Outcome, Refused> {
        let root = self.root();
        let request = Request {
            import: self.id,
            root: &root,
            after_upload: Some(ask),
            server: Some(SERVER),
        };
        run(&self.database(), steps, &request, stop, || NOW, |_, _| {})
    }

    /// Why its files were not uploaded, by their names.
    fn not_uploaded(&self) -> Vec<(String, String)> {
        let uploads = self.database().uploads_of(self.id).unwrap();
        assert_eq!(uploads.waiting, 0, "nothing is uploaded again by itself");
        (uploads.failed.into_iter())
            .map(|failed| (failed.target_path, failed.error))
            .collect()
    }
}

fn sum_of(name: &str) -> String {
    hex(&Sha1::digest(bytes_of(name)))
}

fn there(trashed: bool) -> Known {
    Known::There {
        asset: "asset".to_owned(),
        trashed,
    }
}

/// The server is asked about every file by its sum before the first copy
/// is read, and has them all: they go (D87).
#[test]
fn the_server_is_asked_about_every_file_before_the_first_goes() {
    let import = Import::new(&THREE);
    import.upload();
    let steps = Failing::default();
    let asked = RefCell::new(Vec::new());
    let ask = |sums: &[&str]| {
        assert!(steps.said.borrow().is_empty(), "asked after a file");
        asked
            .borrow_mut()
            .extend(sums.iter().map(|s| s.to_string()));
        Ok(vec![there(false); sums.len()])
    };
    let outcome = import
        .run_asking(&steps, &AtomicBool::new(false), &ask)
        .unwrap();
    assert_eq!((outcome.deleted, outcome.stopped.is_none()), (3, true));
    assert_eq!(*asked.borrow(), THREE.map(sum_of));
    assert!(import.left_on_card().is_empty());
}

/// One file gone from the server, or in its trash, keeps all of them on the
/// card: it is told as not uploaded, and once it is there again they go.
#[test]
fn a_file_gone_from_the_server_keeps_all_on_the_card() {
    for (answer, why) in [(Known::New, queue::GONE), (there(true), queue::IN_TRASH)] {
        let import = Import::new(&THREE);
        import.upload();
        let missing = sum_of("P1.RW2");
        let ask = |sums: &[&str]| {
            let of = |sum: &&str| match **sum == missing {
                true => answer.clone(),
                false => there(false),
            };
            Ok(sums.iter().map(of).collect())
        };
        let steps = Failing::default();
        let go = AtomicBool::new(false);
        let refused = import.run_asking(&steps, &go, &ask);
        // It does not wait: it is not uploaded by itself (D87).
        let closed = Gate::Closed(vec![Unmet::UploadFailed(1)]);
        assert!(
            matches!(&refused, Err(Refused::Gate(gate)) if *gate == closed),
            "{refused:?}"
        );
        assert_eq!(import.left_on_card(), THREE);
        assert!(steps.said.borrow().is_empty());
        let expected = [("P1.RW2".to_owned(), why.to_owned())];
        assert_eq!(import.not_uploaded(), expected);
        let database = import.database();
        assert!(database.deletions_broken_off().unwrap().is_empty());
        // The gate is closed before the server is asked again.
        let again = |_: &[&str]| -> Result<Vec<Known>, ImmichError> { panic!("asked again") };
        assert!(matches!(
            import.run_asking(&steps, &go, &again),
            Err(Refused::Gate(_))
        ));
        // Uploaded again.
        import.upload();
        let all = |sums: &[&str]| Ok(vec![there(false); sums.len()]);
        assert_eq!(import.run_asking(&steps, &go, &all).unwrap().deleted, 3);
    }
}

/// An answer with fewer files than were asked about keeps them all on the
/// card: of the file it says nothing of, the server may not have it.
#[test]
fn a_file_the_server_says_nothing_of_keeps_all_on_the_card() {
    let import = Import::new(&THREE);
    import.upload();
    let steps = Failing::default();
    let short = |sums: &[&str]| Ok(vec![there(false); sums.len() - 1]);
    let refused = import.run_asking(&steps, &AtomicBool::new(false), &short);
    assert!(matches!(refused, Err(Refused::Gate(_))), "{refused:?}");
    assert_eq!(import.left_on_card(), THREE);
    assert!(steps.said.borrow().is_empty());
    let expected = [("P2.MP4".to_owned(), queue::GONE.to_owned())];
    assert_eq!(import.not_uploaded(), expected);
}

/// A server that does not answer keeps the files on the card, and what is
/// known of them stays.
#[test]
fn a_server_that_does_not_answer_keeps_all_on_the_card() {
    let import = Import::new(&THREE);
    import.upload();
    let steps = Failing::default();
    let ask = |_: &[&str]| Err(ImmichError::Unreachable("no route".to_owned()));
    let refused = import.run_asking(&steps, &AtomicBool::new(false), &ask);
    assert!(matches!(
        refused,
        Err(Refused::Server(ImmichError::Unreachable(_)))
    ));
    assert_eq!(import.left_on_card(), THREE);
    assert!(steps.said.borrow().is_empty() && import.not_uploaded().is_empty());
    assert_eq!(import.states(), [FileState::Uploaded; 3]);
    assert!(import.database().deletions_broken_off().unwrap().is_empty());
}

/// More files than the server is asked about at once: cancelled after the
/// first portion, or with a file of the last one missing, all stay.
#[test]
fn every_portion_is_asked_about_before_the_first_file_goes() {
    let names: Vec<String> = (0..queue::ASKED + 2).map(|i| format!("P{i}.JPG")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let import = Import::new(&names);
    import.upload();
    let steps = Failing::default();
    let portions = RefCell::new(Vec::new());
    let stop = AtomicBool::new(false);
    let cancelled = |sums: &[&str]| {
        portions.borrow_mut().push(sums.len());
        stop.store(true, Ordering::Relaxed);
        Ok(vec![there(false); sums.len()])
    };
    let outcome = import.run_asking(&steps, &stop, &cancelled).unwrap();
    assert!(matches!(outcome.stopped, Some(Why::Cancelled)));
    assert_eq!(*portions.borrow(), [queue::ASKED]);
    assert_eq!(import.left_on_card().len(), names.len());
    // Missing in the second portion alone.
    let gone = |sums: &[&str]| {
        let answer = if sums.len() == 2 {
            Known::New
        } else {
            there(false)
        };
        Ok(vec![answer; sums.len()])
    };
    let refused = import.run_asking(&steps, &AtomicBool::new(false), &gone);
    assert!(matches!(refused, Err(Refused::Gate(_))));
    assert_eq!(import.left_on_card().len(), names.len());
    assert!(steps.said.borrow().is_empty());
}

/// A closed gate is asked again before the first file.
#[test]
fn nothing_is_deleted_with_the_gate_closed() {
    let import = Import::new(&THREE);
    fs::remove_file(import.copy("P2.MP4")).unwrap();
    let steps = Failing::default();
    let refused = import.run_with(&steps, &AtomicBool::new(false));
    let closed = Gate::Closed(vec![Unmet::CopiesMissing(1)]);
    assert!(matches!(refused, Err(Refused::Gate(gate)) if gate == closed));
    assert_eq!(import.left_on_card(), THREE);
    assert!(steps.said.borrow().is_empty());
    assert_eq!(import.states(), [VERIFIED; 3]);
    assert!(import.database().deletions_broken_off().unwrap().is_empty());
}

#[test]
fn nothing_is_deleted_from_a_folder() {
    let import = Import::new(&THREE);
    import
        .database()
        .execute_for_test("UPDATE imports SET source_kind = 'folder'");
    let refused = import.run_with(&RealSteps, &AtomicBool::new(false));
    assert!(matches!(refused, Err(Refused::NotACard)));
    assert_eq!(import.left_on_card(), THREE);
}

/// A file on the card that is not the one of the plan stays, whatever it
/// is, and the others go.
#[test]
fn a_file_that_is_not_the_one_of_the_plan_stays() {
    type Change = fn(&Path);
    let changes: [(&str, Change); 5] = [
        ("another size", |path| {
            fs::write(path, b"another photo").unwrap();
            set_time(path, 1_790_000_000);
        }),
        ("another time", |path| set_time(path, 1_790_000_001)),
        ("a link to a file", |path| {
            let away = path.with_extension("away");
            fs::rename(path, &away).unwrap();
            std::os::unix::fs::symlink(&away, path).unwrap();
        }),
        ("a folder", |path| {
            fs::remove_file(path).unwrap();
            fs::create_dir(path).unwrap();
        }),
        ("another size and time", |path| {
            fs::write(path, b"new").unwrap()
        }),
    ];
    for (what, change) in changes {
        let import = Import::new(&THREE);
        change(&import.on_card("P1.RW2"));
        let outcome = import.run(&RealSteps);
        assert_eq!((outcome.deleted, outcome.left.len()), (2, 1), "{what}");
        assert!(outcome.stopped.is_none(), "{what}");
        assert!(
            fs::symlink_metadata(import.on_card("P1.RW2")).is_ok(),
            "{what}"
        );
        assert_eq!(import.states(), [DELETED, VERIFIED, DELETED], "{what}");
        // It is none of those left to delete, with the card away too.
        let done = Gate::Done {
            deleted: 2,
            stay: 1,
        };
        assert_eq!(import.gate(), done, "{what}");
        let known = import.database().card_import(import.id, None).unwrap();
        assert_eq!(gate_of(&known, None, false), Some(done), "{what}");
        let deleted = import.database().deleted_at(import.id).unwrap();
        assert_eq!(deleted, Some(NOW), "{what}");
    }
}

/// What changed on the card is told before anything is deleted, and is not
/// counted; what is missing there is.
#[test]
fn the_gate_knows_what_changed_on_the_card() {
    let import = Import::new(&THREE);
    let size = |names: &[&str]| names.iter().map(|n| bytes_of(n).len() as u64).sum();
    set_time(&import.on_card("P1.RW2"), 1_790_000_001);
    let open = |files, bytes, stay| Gate::Open {
        files,
        bytes,
        deleted: 0,
        stay,
    };
    let two = size(&["P1.JPG", "P2.MP4"]);
    assert_eq!(import.gate(), open(2, two, 1));
    fs::remove_file(import.on_card("P2.MP4")).unwrap();
    assert_eq!(import.gate(), open(2, two, 1));
    // As it was planned again, it is one to delete, whatever was found
    // at an earlier deletion.
    let database = import.database();
    let file = database.files(import.id).unwrap()[1].id;
    database.stays_on_card(file).unwrap();
    set_time(&import.on_card("P1.RW2"), 1_790_000_000);
    assert_eq!(import.gate(), open(3, size(&THREE), 0));
    // A way there that leaves the card is another file.
    let folder = import.dir.path().join("card/DCIM/100TEST");
    let away = import.dir.path().join("away");
    fs::rename(&folder, &away).unwrap();
    std::os::unix::fs::symlink(&away, &folder).unwrap();
    let none = Gate::Done {
        deleted: 0,
        stay: 3,
    };
    assert_eq!(import.gate(), none);
}

/// A time moved by a time zone is the one of the plan (D40).
#[test]
fn a_time_moved_by_a_zone_is_the_one_of_the_plan() {
    let import = Import::new(&THREE);
    set_time(&import.on_card("P1.JPG"), 1_790_000_000 + 2 * 3600);
    assert_eq!(import.run(&RealSteps).deleted, 3);
}

/// No link is followed on the way to a file, and no path leaves the card.
#[test]
fn the_way_to_a_file_stays_on_the_card() {
    let import = Import::new(&THREE);
    let folder = import.dir.path().join("card/DCIM/100TEST");
    let away = import.dir.path().join("away");
    // While the copy of the first is read, which was found before.
    let link = |name: &str| {
        if name == "P1.JPG" {
            fs::rename(&folder, &away).unwrap();
            std::os::unix::fs::symlink(&away, &folder).unwrap();
        }
    };
    let steps = Failing {
        before_read: Some(&link),
        ..Failing::default()
    };
    let outcome = import.run(&steps);
    assert_eq!((outcome.deleted, outcome.left.len()), (1, 2));
    assert!(THREE[1..].iter().all(|name| away.join(name).exists()));

    for path in [
        "../photos/P1.JPG",
        "/etc/hostname",
        "DCIM/../../photos/P1.JPG",
        "",
        ".",
    ] {
        let import = Import::new(&THREE);
        let set = format!("UPDATE files SET source_path = '{path}' WHERE position = 0");
        import.database().execute_for_test(&set);
        let outcome = import.run(&RealSteps);
        assert_eq!((outcome.deleted, outcome.left.len()), (2, 1), "{path}");
        assert!(import.copies_whole(), "{path}");
    }
}

/// A copy with another sum than that of the import stops the whole deletion
/// and closes the gate for good, with one bit apart too.
#[test]
fn a_copy_that_changed_stops_the_deletion_for_good() {
    type Change = fn(&Path);
    let changes: [(&str, Change); 3] = [
        ("one bit", |path| {
            let time = mtime(path);
            let mut bytes = fs::read(path).unwrap();
            bytes[4000] ^= 1;
            fs::write(path, bytes).unwrap();
            set_time_ns(path, time);
        }),
        ("its size", |path| fs::write(path, b"short").unwrap()),
        ("its bytes and time", |path| {
            let mut bytes = fs::read(path).unwrap();
            bytes[0] ^= 1;
            fs::write(path, bytes).unwrap();
        }),
    ];
    for (what, change) in changes {
        let import = Import::new(&THREE);
        // After the gate was asked: while the first copy is read.
        let copy = import.copy("P1.RW2");
        let before = |name: &str| {
            if name == "P1.JPG" {
                change(&copy);
            }
        };
        let steps = Failing {
            before_read: Some(&before),
            ..Failing::default()
        };
        let outcome = import.run(&steps);
        assert_eq!(outcome.deleted, 1, "{what}");
        assert!(
            matches!(&outcome.stopped, Some(Why::CopyChanged(path)) if *path == copy),
            "{what}: {:?}",
            outcome.stopped
        );
        assert_eq!(import.left_on_card(), ["P1.RW2", "P2.MP4"], "{what}");
        assert_eq!(import.states(), [DELETED, VERIFIED, VERIFIED], "{what}");
        assert!(import.database().deletions_broken_off().unwrap().is_empty());
        // Put back, the copy opens it no more.
        let _ = fs::remove_file(&copy);
        fs::write(&copy, bytes_of("P1.RW2")).unwrap();
        let Gate::Closed(unmet) = import.gate() else {
            panic!("{what}: the gate is open again");
        };
        assert!(unmet.contains(&Unmet::Unconfirmed(1)), "{what}: {unmet:?}");
        let refused = import.run_with(&RealSteps, &AtomicBool::new(false));
        assert!(matches!(refused, Err(Refused::Gate(_))), "{what}");
    }
}

/// A copy that is not in its place stops the deletion, and the rest can be
/// deleted once it is back: a disk of the network that was away.
#[test]
fn a_copy_that_is_away_stops_the_deletion_until_it_is_back() {
    type Change = fn(&Path);
    let changes: [(&str, Change); 4] = [
        ("it is gone", |path| fs::remove_file(path).unwrap()),
        ("a link", |path| {
            let away = path.with_extension("away");
            fs::rename(path, &away).unwrap();
            std::os::unix::fs::symlink(&away, path).unwrap();
        }),
        ("a folder", |path| {
            fs::remove_file(path).unwrap();
            fs::create_dir(path).unwrap();
        }),
        ("its time, not its bytes", |path| {
            set_time(path, 1_790_000_007)
        }),
    ];
    for (what, change) in changes {
        let import = Import::new(&THREE);
        let copy = import.copy("P1.RW2");
        let time = mtime(&copy);
        let before = |name: &str| {
            if name == "P1.JPG" {
                change(&copy);
            }
        };
        let steps = Failing {
            before_read: Some(&before),
            ..Failing::default()
        };
        let outcome = import.run(&steps);
        assert_eq!(outcome.deleted, 1, "{what}");
        assert!(
            matches!(&outcome.stopped, Some(Why::CopyAway(path)) if *path == copy),
            "{what}: {:?}",
            outcome.stopped
        );
        assert_eq!(import.left_on_card(), ["P1.RW2", "P2.MP4"], "{what}");
        let closed = Gate::Closed(vec![Unmet::CopiesMissing(1)]);
        assert_eq!(import.gate(), closed, "{what}");
        // Put back as it was, the rest can be deleted.
        let _ = fs::remove_file(&copy);
        let _ = fs::remove_dir(&copy);
        fs::write(&copy, bytes_of("P1.RW2")).unwrap();
        set_time_ns(&copy, time);
        assert!(
            matches!(import.gate(), Gate::Open { files: 2, .. }),
            "{what}"
        );
        assert_eq!(import.run(&RealSteps).deleted, 2, "{what}");
    }
    // The whole disk of the copies.
    let import = Import::new(&THREE);
    let photos = import.dir.path().join("photos");
    let away = import.dir.path().join("away");
    let unmount = |_: &str| drop(fs::rename(&photos, &away));
    let steps = Failing {
        before_read: Some(&unmount),
        ..Failing::default()
    };
    let outcome = import.run(&steps);
    assert!(matches!(outcome.stopped, Some(Why::CopyAway(_))));
    assert_eq!(import.left_on_card(), THREE);
    fs::rename(&away, &photos).unwrap();
    assert_eq!(import.run(&RealSteps).deleted, 3);
}

/// The gate, which reads no copy, takes one of another size at its time for
/// another file.
#[test]
fn a_copy_of_another_size_at_its_time_is_missing() {
    let import = Import::new(&THREE);
    let copy = import.copy("P1.RW2");
    let time = mtime(&copy);
    fs::write(&copy, b"short").unwrap();
    set_time_ns(&copy, time);
    assert_eq!(import.gate(), Gate::Closed(vec![Unmet::CopiesMissing(1)]));
}

/// The copy that was read is the one that stays: another in its place, with
/// the same bytes too, is not it, nor is one written to since.
#[test]
fn a_copy_put_in_its_place_after_it_was_read_is_not_the_copy() {
    let import = Import::new(&THREE);
    let copy = import.copy("P1.JPG");
    let swap = |name: &str| {
        if name == "P1.JPG" {
            let time = mtime(&copy);
            let new = copy.with_extension("new");
            fs::write(&new, bytes_of("P1.JPG")).unwrap();
            set_time_ns(&new, time);
            fs::rename(&new, &copy).unwrap();
        }
    };
    let steps = Failing {
        after_read: Some(&swap),
        ..Failing::default()
    };
    let outcome = import.run(&steps);
    assert!(matches!(outcome.stopped, Some(Why::CopyAway(_))));
    assert_eq!(import.left_on_card(), THREE);
    assert!(matches!(import.gate(), Gate::Open { files: 3, .. }));

    let import = Import::new(&THREE);
    set_time(&import.copy("P1.JPG"), 1_790_000_007);
    let closed = Gate::Closed(vec![Unmet::CopiesMissing(1)]);
    assert_eq!(import.gate(), closed);
}

/// A copy with the very bytes but not read yet is not enough: it is read,
/// and one that cannot be stops the deletion, but not for good.
#[test]
fn a_copy_that_cannot_be_read_stops_the_deletion() {
    let import = Import::new(&THREE);
    let steps = Failing {
        read_error: Some(libc::EIO),
        ..Failing::default()
    };
    let outcome = import.run(&steps);
    assert_eq!(outcome.deleted, 0);
    let Some(Why::CopyUnreadable(copy, error)) = outcome.stopped else {
        panic!("{:?}", outcome.stopped);
    };
    assert_eq!(copy, import.copy("P1.JPG"));
    assert_eq!(error.raw_os_error(), Some(libc::EIO));
    assert_eq!(import.left_on_card(), THREE);
    assert!(matches!(import.gate(), Gate::Open { files: 3, .. }));
}

/// A copy on the card itself is none: the file on the card, by another
/// path, or in a folder of the card.
#[test]
fn a_copy_on_the_card_is_not_a_copy() {
    let import = Import::new(&THREE);
    let database = import.database();
    let inside = import.dir.path().join("card/photos");
    fs::create_dir(&inside).unwrap();
    for name in THREE {
        fs::rename(import.copy(name), inside.join(name)).unwrap();
        database.execute_for_test(&format!(
            "UPDATE on_disk SET path = '{}' WHERE path = '{}'",
            inside.join(name).display(),
            import.copy(name).display()
        ));
    }
    database.execute_for_test(&format!(
        "UPDATE imports SET destination = '{}'",
        inside.display()
    ));
    let closed = Gate::Closed(vec![Unmet::CopiesMissing(3)]);
    assert_eq!(import.gate(), closed);

    // The file on the card by another path to it.
    let import = Import::new(&THREE);
    let copy = import.copy("P1.JPG");
    let card = import.on_card("P1.JPG");
    let time = mtime(&card);
    fs::remove_file(&copy).unwrap();
    fs::hard_link(&card, &copy).unwrap();
    let set = format!(
        "UPDATE on_disk SET mtime_ns = {time} WHERE path = '{}'",
        copy.display()
    );
    import.database().execute_for_test(&set);
    let outcome = import.run(&RealSteps);
    assert!(matches!(outcome.stopped, Some(Why::CopyAway(_))));
    assert_eq!(import.left_on_card(), THREE);
}

/// The file was swapped while its copy was read: what is there now was not
/// compared, and stays.
#[test]
fn a_file_swapped_while_its_copy_is_read_stays() {
    let import = Import::new(&THREE);
    let card = import.on_card("P1.JPG");
    let swap = |name: &str| {
        if name == "P1.JPG" {
            let bytes = fs::read(&card).unwrap();
            let new = card.with_extension("new");
            fs::write(&new, bytes).unwrap();
            set_time(&new, 1_790_000_000);
            fs::rename(&new, &card).unwrap();
        }
    };
    let steps = Failing {
        before_read: Some(&swap),
        ..Failing::default()
    };
    let outcome = import.run(&steps);
    assert_eq!((outcome.deleted, outcome.left.len()), (2, 1));
    assert_eq!(import.left_on_card(), ["P1.JPG"]);
}

/// A card that does not let a file go stops the deletion; an error of one
/// that is away says so, and the rest can be deleted once it is back.
#[test]
fn an_error_of_the_card_stops_the_deletion() {
    for code in [libc::EROFS, libc::EACCES, libc::EPERM, libc::EIO] {
        let import = Import::new(&THREE);
        let steps = Failing {
            unlink: Some((1, code)),
            present: Some(true),
            ..Failing::default()
        };
        let outcome = import.run(&steps);
        assert_eq!(outcome.deleted, 1);
        let same = |e: &io::Error| e.raw_os_error() == Some(code);
        assert!(matches!(&outcome.stopped, Some(Why::Card(e)) if same(e)));
        assert_eq!(import.left_on_card(), ["P1.RW2", "P2.MP4"]);
        assert_eq!(import.states(), [DELETED, VERIFIED, VERIFIED]);
    }
    let import = Import::new(&THREE);
    let steps = Failing {
        unlink: Some((2, libc::EIO)),
        present: Some(false),
        ..Failing::default()
    };
    let outcome = import.run(&steps);
    assert_eq!(outcome.deleted, 2);
    assert!(matches!(outcome.stopped, Some(Why::CardRemoved)));
    // Its file may be gone without a word: the deletion stays begun, for
    // the start to settle.
    let broken_off = import.database().deletions_broken_off().unwrap();
    assert_eq!(broken_off, [import.id]);
    let expected = Gate::Open {
        files: 1,
        bytes: bytes_of("P2.MP4").len() as u64,
        deleted: 2,
        stay: 0,
    };
    assert_eq!(import.gate(), expected);
    assert_eq!(import.run(&RealSteps).deleted, 1);
    assert!(import.left_on_card().is_empty());

    // Not even looked at.
    let import = Import::new(&THREE);
    let steps = Failing {
        stat_error: Some(libc::EIO),
        present: Some(true),
        ..Failing::default()
    };
    assert!(matches!(import.run(&steps).stopped, Some(Why::Card(_))));
    assert_eq!(import.left_on_card(), THREE);
}

/// A file that is gone but may not be so on the disk is not written down:
/// that is settled later.
#[test]
fn a_file_whose_folder_was_not_synced_is_not_written_down() {
    let import = Import::new(&THREE);
    let steps = Failing {
        sync: Some((0, libc::EIO)),
        present: Some(true),
        ..Failing::default()
    };
    let outcome = import.run(&steps);
    assert_eq!(outcome.deleted, 0);
    assert!(matches!(outcome.stopped, Some(Why::Card(_))));
    assert_eq!(import.states(), [VERIFIED; 3]);
    let database = import.database();
    assert_eq!(database.deletions_broken_off().unwrap(), [import.id]);
    let settled = settle(&database, &RealSteps, import.id, &import.root(), || NOW);
    assert_eq!(settled.unwrap(), 1);
    assert_eq!(import.states(), [DELETED, VERIFIED, VERIFIED]);
}

/// The card went away, or another one took its place, in the middle.
#[test]
fn a_card_taken_away_stops_the_deletion() {
    for put_another in [false, true] {
        let import = Import::new(&THREE);
        let card = import.dir.path().join("card");
        let away = import.dir.path().join("away");
        let take = |name: &str| {
            if name == "P1.RW2" {
                fs::rename(&card, &away).unwrap();
                if put_another {
                    for name in THREE {
                        let path = format!("card/DCIM/100TEST/{name}");
                        let path = import.dir.write(&path, &bytes_of(name));
                        set_time(&path, 1_790_000_000);
                    }
                }
            }
        };
        let steps = Failing {
            before_read: Some(&take),
            ..Failing::default()
        };
        let outcome = import.run(&steps);
        assert!(
            matches!(outcome.stopped, Some(Why::CardRemoved)),
            "{put_another}"
        );
        assert_eq!(outcome.deleted, 1);
        if put_another {
            assert_eq!(import.left_on_card(), THREE);
        }
        // Not the one under way either, though it was open.
        assert!(away.join("DCIM/100TEST/P1.RW2").exists());
        assert!(away.join("DCIM/100TEST/P2.MP4").exists());
        assert_eq!(import.states(), [DELETED, VERIFIED, VERIFIED]);
        // It comes back, and the rest can be deleted.
        let _ = fs::remove_dir_all(&card);
        fs::rename(&away, &card).unwrap();
        assert!(matches!(import.gate(), Gate::Open { files: 2, .. }));
    }
}

#[test]
fn a_file_that_is_not_on_the_card_any_more_is_written_down_with_its_copy() {
    let import = Import::new(&THREE);
    fs::remove_file(import.on_card("P1.RW2")).unwrap();
    let outcome = import.run(&RealSteps);
    assert_eq!((outcome.deleted, outcome.gone), (2, 1));
    assert_eq!(import.states(), [DELETED; 3]);
    // Not without its copy.
    let import = Import::new(&THREE);
    fs::remove_file(import.on_card("P1.JPG")).unwrap();
    let copy = import.copy("P1.JPG");
    let remove = |_: &str| drop(fs::remove_file(&copy));
    let steps = Failing {
        before_read: Some(&remove),
        ..Failing::default()
    };
    let outcome = import.run(&steps);
    assert!(matches!(outcome.stopped, Some(Why::CopyAway(_))));
    assert_eq!(import.states(), [VERIFIED; 3]);
}

#[test]
fn a_cancelled_deletion_ends_with_the_file_under_way() {
    let import = Import::new(&THREE);
    let stop = AtomicBool::new(false);
    let cancel = |name: &str| {
        if name == "P1.RW2" {
            stop.store(true, Ordering::Relaxed);
        }
    };
    let steps = Failing {
        before_read: Some(&cancel),
        ..Failing::default()
    };
    let outcome = import.run_with(&steps, &stop).unwrap();
    assert_eq!(outcome.deleted, 2);
    assert!(matches!(outcome.stopped, Some(Why::Cancelled)));
    assert_eq!(import.left_on_card(), ["P2.MP4"]);
    assert!(import.database().deletions_broken_off().unwrap().is_empty());
    assert_eq!(import.run(&RealSteps).deleted, 1);
}

/// What cannot be written down is not deleted on: the deletion stops, and
/// stays begun.
#[test]
fn a_database_that_does_not_write_stops_the_deletion() {
    let import = Import::new(&THREE);
    import.database().execute_for_test(
        "CREATE TRIGGER full BEFORE UPDATE OF deleted_at ON files
         BEGIN SELECT RAISE(ABORT, 'full'); END;",
    );
    let full = |e: &DbError| e.to_string().contains("full");
    let outcome = import.run(&RealSteps);
    assert_eq!(outcome.deleted, 0);
    assert!(matches!(&outcome.stopped, Some(Why::Database(e)) if full(e)));
    assert_eq!(import.left_on_card(), ["P1.RW2", "P2.MP4"]);
    let database = import.database();
    assert_eq!(database.deletions_broken_off().unwrap(), [import.id]);

    // Nor is anything deleted when the start cannot be written down.
    let import = Import::new(&THREE);
    import.database().execute_for_test(
        "CREATE TRIGGER full BEFORE UPDATE OF deleting_at ON imports
         BEGIN SELECT RAISE(ABORT, 'full'); END;",
    );
    let refused = import.run_with(&RealSteps, &AtomicBool::new(false));
    assert!(matches!(&refused, Err(Refused::Database(e)) if full(e)));
    assert_eq!(import.left_on_card(), THREE);
}

/// The program ended after a file was deleted and before that was written
/// down: at the next start the file is written down, and no other touched.
#[test]
fn a_crash_after_the_deletion_of_a_file_is_settled() {
    let import = Import::new(&THREE);
    let steps = Failing {
        crash_after: Some(1),
        ..Failing::default()
    };
    let run = std::panic::AssertUnwindSafe(|| import.run(&steps));
    assert!(std::panic::catch_unwind(run).is_err());
    let database = import.database();
    assert_eq!(import.left_on_card(), ["P2.MP4"]);
    assert_eq!(import.states(), [DELETED, VERIFIED, VERIFIED]);
    assert_eq!(database.deletions_broken_off().unwrap(), [import.id]);

    let steps = Failing::default();
    let settled = settle(&database, &steps, import.id, &import.root(), || NOW);
    assert_eq!(settled.unwrap(), 1);
    assert_eq!(import.states(), [DELETED, DELETED, VERIFIED]);
    assert_eq!(import.left_on_card(), ["P2.MP4"]);
    let unlinked = steps.said.borrow().iter().any(|s| s.starts_with("unlink"));
    assert!(!unlinked, "nothing is deleted at the start");
    assert!(database.deletions_broken_off().unwrap().is_empty());
    // The rest can be, on demand.
    assert_eq!(import.run(&RealSteps).deleted, 1);
    assert_eq!(database.deleted_at(import.id).unwrap(), Some(NOW));
}

/// What is missing on the card without a good copy is not written down as
/// deleted, and with a card that does not answer nothing is settled.
#[test]
fn only_what_has_its_copy_is_settled() {
    let import = Import::new(&THREE);
    let database = import.database();
    database.deletion_starts(import.id, NOW).unwrap();
    for name in THREE {
        fs::remove_file(import.on_card(name)).unwrap();
    }
    fs::write(import.copy("P1.JPG"), b"another").unwrap();
    fs::remove_file(import.copy("P1.RW2")).unwrap();
    let settled = settle(&database, &RealSteps, import.id, &import.root(), || NOW);
    assert_eq!(settled.unwrap(), 1);
    assert_eq!(import.states(), [VERIFIED, VERIFIED, DELETED]);

    let import = Import::new(&THREE);
    let database = import.database();
    database.deletion_starts(import.id, NOW).unwrap();
    let silent = Failing {
        stat_error: Some(libc::EIO),
        ..Failing::default()
    };
    let settled = settle(&database, &silent, import.id, &import.root(), || NOW);
    assert_eq!(settled.unwrap(), 0);
    assert_eq!(database.deletions_broken_off().unwrap(), [import.id]);
    // With the card taken away while a copy is read: what is missing may
    // be so for that.
    let gone = Import::new(&THREE);
    let gone_database = gone.database();
    gone_database.deletion_starts(gone.id, NOW).unwrap();
    fs::remove_file(gone.on_card("P1.JPG")).unwrap();
    let path = gone.dir.path().join("card");
    let take = |_: &str| drop(fs::rename(&path, gone.dir.path().join("away")));
    let steps = Failing {
        before_read: Some(&take),
        ..Failing::default()
    };
    let gone_root = gone.root();
    let settled = settle(&gone_database, &steps, gone.id, &gone_root, || NOW);
    assert_eq!(settled.unwrap(), 0);
    assert_eq!(gone.states(), [VERIFIED; 3]);
    // With the card away, as at a start without it.
    let root = import.root();
    let card = import.dir.path().join("card");
    fs::rename(&card, import.dir.path().join("away")).unwrap();
    let settled = settle(&database, &RealSteps, import.id, &root, || NOW);
    assert_eq!(settled.unwrap(), 0);
    assert_eq!(import.states(), [VERIFIED; 3]);
    assert_eq!(database.deletions_broken_off().unwrap(), [import.id]);
}

fn look_at(import: &Import, server: Option<&str>) -> look::Look {
    let card = import.dir.path().join("card");
    let database = import.database();
    look::look(&database, import.id, Some(&card), false, server)
        .unwrap()
        .unwrap()
}

/// The RAW files next to the JPEGs of the import that are not of it stay,
/// and are counted: not those of the import, of other files or folders.
#[test]
fn the_raw_files_that_stay_are_counted() {
    let names = ["P1.JPG", "P1.RW2", "P2.JPG", "P3.jpeg", "P4.JPG", "P5.MP4"];
    let import = Import::new(&names);
    assert_eq!(look_at(&import, None).raw_left, 0);
    for raw in ["P2.RW2", "P3.rw2", "P5.RW2", "P9.RW2"] {
        let path = format!("card/DCIM/100TEST/{raw}");
        import.dir.write(&path, b"raw");
    }
    import.dir.write("card/DCIM/101TEST/P4.RW2", b"raw");
    import.dir.write("card/DCIM/100TEST/P4.XMP", b"sidecar");
    assert_eq!(look_at(&import, None).raw_left, 2);
    // Once the JPEG is deleted its RAW file is none of this import.
    assert_eq!(import.run(&RealSteps).deleted, names.len());
    assert_eq!(look_at(&import, None).raw_left, 0);
}

#[test]
fn a_look_tells_what_the_card_of_the_gate_says() {
    let import = Import::new(&THREE);
    let found = look_at(&import, None);
    assert_eq!((found.files, found.deleted, found.deleted_at), (3, 0, None));
    assert_eq!((found.not_uploaded, found.changed), (0, None));
    assert!(matches!(found.gate, Gate::Open { files: 3, .. }));
    // With a server those that are not on it are told, but not one that
    // stays on the card.
    let server = Some("https://photos.example.org");
    assert_eq!(look_at(&import, server).not_uploaded, 3);
    let database = import.database();
    let to = UploadTo {
        server: "https://photos.example.org".to_owned(),
        album: None,
        stacks: false,
    };
    database.queue_import(import.id, &to).unwrap();
    let last = database.files(import.id).unwrap()[2].id;
    let there = Uploaded {
        asset: "asset-1",
        already: false,
        trashed: false,
    };
    database.upload_done(&to.server, last, &there).unwrap();
    assert_eq!(look_at(&import, server).not_uploaded, 2);
    set_time(&import.on_card("P1.RW2"), 1_790_000_001);
    assert_eq!(look_at(&import, server).not_uploaded, 1);
    // Deleted, with the time.
    let copy = import.copy("P2.MP4");
    let break_it = |name: &str| {
        if name == "P1.JPG" {
            fs::write(&copy, b"another").unwrap();
        }
    };
    let steps = Failing {
        before_read: Some(&break_it),
        ..Failing::default()
    };
    let stopped = import.run(&steps).stopped;
    assert!(matches!(stopped, Some(Why::CopyChanged(_))));
    let found = look_at(&import, server);
    assert_eq!(found.changed.as_deref(), Some("P2.MP4"));
    assert_eq!((found.files, found.deleted), (3, 1));

    let import = Import::new(&THREE);
    import.run(&RealSteps);
    assert_eq!(look_at(&import, server).deleted_at, Some(NOW));
    // A folder has no gate, nor has an import of nothing.
    let database = import.database();
    let path = import.dir.path().join("card");
    let look = || look::look(&database, import.id, Some(&path), false, None).unwrap();
    assert!(look().is_some());
    database.execute_for_test("UPDATE imports SET source_kind = 'folder'");
    assert_eq!(look(), None);
    database.execute_for_test("UPDATE imports SET source_kind = 'card'");
    database.execute_for_test("DELETE FROM files");
    assert_eq!(look(), None);
}

/// A card that cannot be deleted from can be looked at.
#[test]
fn a_card_out_of_reach_can_be_looked_at() {
    let elsewhere = Elsewhere::new();
    let card = OpenCard::open(&elsewhere.0).unwrap();
    assert!(card.is_there());
    assert!(Root::open(&elsewhere.0).is_err());
    assert!(elsewhere.0.join("DCIM/P1.JPG").exists());
}

/// A deletion on its thread tells how far it got and how it ended, and why
/// it did not begin.
#[test]
fn a_deletion_on_a_thread_tells_how_far_it_got() {
    let import = Import::new(&THREE);
    let task = |card: PathBuf| Task {
        import: import.id,
        card,
        after_upload: None,
        server: None,
    };
    let run = |card: PathBuf| {
        let database = import.dir.path().join("harvest.sqlite3");
        let stop = Arc::new(AtomicBool::new(false));
        let events = start(RealSteps, task(card), database, stop);
        let mut seen = Vec::new();
        while let Ok(event) = events.recv_blocking() {
            seen.push(event);
        }
        seen
    };
    let elsewhere = Elsewhere::new();
    let events = run(elsewhere.0.clone());
    assert!(
        matches!(&events[..], [Event::Over(Err(Refused::Card(e)))]
            if e.kind() == io::ErrorKind::PermissionDenied),
        "{events:?}"
    );
    let events = run(import.dir.path().join("card"));
    let [
        Event::Progress(1, 3),
        Event::Progress(2, 3),
        Event::Progress(3, 3),
        Event::Over(Ok(outcome)),
    ] = &events[..]
    else {
        panic!("{events:?}");
    };
    assert_eq!(outcome.deleted, 3);
    assert!(import.left_on_card().is_empty());
}

/// An image of a card with the files of an import, and others.
struct Image {
    import: Import,
    card: PathBuf,
}

impl Image {
    fn new() -> Self {
        let card = PathBuf::from(std::env::var("HARVEST_TEST_CARD").unwrap());
        let folder = card.join("DCIM/100TEST");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(card.join("DCIM/101TEST")).unwrap();
        for name in THREE.iter().chain(&["P9.JPG", "P1.JPG.xmp"]) {
            let path = folder.join(name);
            fs::write(&path, bytes_of(name)).unwrap();
            set_time(&path, 1_790_000_000);
        }
        let import = Import::of_card(TestDir::new(), &card, &THREE);
        Self { import, card }
    }

    fn run(&self, steps: &impl Steps) -> Result<Outcome, Refused> {
        let root = Root::open(&self.card).unwrap();
        let request = Request {
            import: self.import.id,
            root: &root,
            after_upload: None,
            server: None,
        };
        let stop = AtomicBool::new(false);
        run(
            &self.import.database(),
            steps,
            &request,
            &stop,
            || NOW,
            |_, _| {},
        )
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.card.join("DCIM/100TEST"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

/// `udisksctl` for the device of the image, which belongs to the test.
fn udisks(command: &[&str]) -> bool {
    let device = std::env::var("HARVEST_TEST_CARD_DEVICE").unwrap();
    std::process::Command::new("udisksctl")
        .args(command)
        .args(["--no-user-interaction", "-b", &device])
        .output()
        .is_ok_and(|out| out.status.success())
}

#[test]
#[ignore = "needs the image of a card: build-aux/na-obrazach.sh"]
fn the_files_of_the_plan_are_deleted_on_an_image() {
    let image = Image::new();
    let outcome = image.run(&RealSteps).unwrap();
    assert_eq!(outcome.deleted, 3, "{:?}", outcome.stopped);
    assert_eq!(image.names(), ["P1.JPG.xmp", "P9.JPG"]);
    assert!(image.card.join("DCIM/101TEST").is_dir());
    let rest = fs::read(image.card.join("DCIM/100TEST/P9.JPG")).unwrap();
    assert_eq!(rest, bytes_of("P9.JPG"));
    assert!(image.import.copies_whole());
    assert_eq!(image.import.states(), [DELETED; 3]);
}

/// The image is unmounted in the middle, as when a card is pulled out; put
/// back, it is settled and the rest deleted.
#[test]
#[ignore = "needs the image of a card: build-aux/na-obrazach.sh"]
fn an_image_unmounted_in_the_middle_stops_the_deletion_on_an_image() {
    let image = Image::new();
    let unmounted = Cell::new(false);
    let unmount = |name: &str| {
        if name == "P1.RW2" {
            // Lazily, as the deletion has it open.
            unmounted.set(udisks(&["unmount", "--force"]));
        }
    };
    let steps = Failing {
        before_read: Some(&unmount),
        ..Failing::default()
    };
    let outcome = image.run(&steps).unwrap();
    assert!(unmounted.get(), "the image was unmounted");
    assert!(
        matches!(outcome.stopped, Some(Why::CardRemoved)),
        "{:?}",
        outcome.stopped
    );
    assert_eq!(outcome.deleted, 1);
    // Until the kernel lets go of it.
    let mounted = (0..50).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        image.card.join("DCIM").exists() || udisks(&["mount"])
    });
    assert!(mounted && image.card.join("DCIM").exists(), "it is back");
    let root = Root::open(&image.card).unwrap();
    let database = image.import.database();
    settle(&database, &RealSteps, image.import.id, &root, || NOW).unwrap();
    let left = THREE.len() - outcome.deleted;
    drop(root);
    let rest = image.run(&RealSteps).unwrap();
    assert!(rest.deleted <= left);
    assert_eq!(image.names(), ["P1.JPG.xmp", "P9.JPG"]);
    assert_eq!(image.import.states(), [DELETED; 3]);
    assert!(image.import.copies_whole());
}

/// Mounted read-only, the gate is closed, and the card lets nothing go.
#[test]
#[ignore = "needs the image of a card: build-aux/na-obrazach.sh"]
fn nothing_is_deleted_from_a_read_only_card_on_an_image() {
    let image = Image::new();
    assert!(udisks(&["unmount"]));
    assert!(udisks(&["mount", "-o", "ro"]));
    let refused = image.run(&RealSteps);
    let closed = Gate::Closed(vec![Unmet::CardReadOnly]);
    assert!(matches!(refused, Err(Refused::Gate(gate)) if gate == closed));
    let root = Root::open(&image.card).unwrap();
    let (folder, name) = root.folder_of(Path::new("DCIM/100TEST/P1.JPG")).unwrap();
    let refused = RealSteps.unlink(&root, &folder, name).unwrap_err();
    assert_eq!(refused.raw_os_error(), Some(libc::EROFS));
    drop((folder, root));
    assert_eq!(image.names().len(), 5);
    assert_eq!(image.import.states(), [VERIFIED; 3]);
}

/// A real card is out of reach of a test and of a debug build, by any
/// path to it.
#[test]
fn nothing_is_deleted_outside_of_the_cache_and_of_the_tests() {
    let elsewhere = Elsewhere::new();
    let dir = TestDir::new();
    let link = dir.path().join("card");
    std::os::unix::fs::symlink(&elsewhere.0, &link).unwrap();
    let inside = dir.path().join("card/DCIM");
    let back = dir.path().join("..").join(elsewhere.0.file_name().unwrap());
    let mut roots = vec![
        elsewhere.0.clone(),
        elsewhere.0.join("DCIM"),
        inside,
        back,
        PathBuf::from("/"),
        PathBuf::from("/run"),
        std::env::temp_dir(),
        gtk::glib::home_dir(),
    ];
    roots.push(gtk::glib::home_dir().join(".cache"));
    for root in roots {
        let refused = Root::open(&root).err().map(|e| e.kind());
        // A folder that this computer does not have is refused too.
        let kinds = [io::ErrorKind::PermissionDenied, io::ErrorKind::NotFound];
        assert!(
            refused.is_some_and(|kind| kinds.contains(&kind)),
            "{} can be deleted from: {refused:?}",
            root.display()
        );
    }
    // Not even the link itself.
    assert!(Root::open(&link).is_err());
    assert!(elsewhere.0.join("DCIM/P1.JPG").exists());
}

/// What is mounted in a card is not of the card.
#[test]
fn a_file_system_mounted_in_a_card_is_not_the_card() {
    let root = OpenCard::open(Path::new("/")).unwrap();
    let astray = root.folder_of(Path::new("proc/sys/kernel")).err().unwrap();
    assert_eq!(astray.raw_os_error(), Some(libc::ENOTDIR));
    assert!(root.folder_of(Path::new("proc")).is_ok());
}

#[test]
fn a_card_of_a_test_can_be_deleted_from() {
    let dir = TestDir::new();
    dir.write("card/DCIM/P1.JPG", b"photo");
    assert!(Root::open(&dir.path().join("card")).is_ok());
    // Not by a link to it.
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(dir.path().join("card"), &link).unwrap();
    assert!(Root::open(&link).is_err());
    let root = Root::open(dir.path()).unwrap();
    assert_eq!(root.path, dir.path());
    assert!(root.folder.metadata().unwrap().is_dir());
}

/// An image of `~/.cache/harvest/` is one, wherever it is mounted.
#[test]
#[ignore = "needs the image of a card: build-aux/na-obrazach.sh"]
fn the_image_of_a_card_can_be_deleted_from_on_an_image() {
    let card = PathBuf::from(std::env::var("HARVEST_TEST_CARD").unwrap());
    assert!(!card.starts_with(gtk::glib::user_cache_dir()));
    assert!(Root::open(&card).is_ok());
}

#[test]
fn files_deleted_from_the_card_can_still_be_uploaded() {
    let import = Import::new(&THREE);
    assert_eq!(import.run(&RealSteps).deleted, 3);
    let database = import.database();
    let to = UploadTo {
        server: "https://photos.example.org".to_owned(),
        album: None,
        stacks: false,
    };
    let before = database.uploads_of(import.id).unwrap();
    assert_eq!(before.others, 3, "the copies on disk can be uploaded");
    database.queue_import(import.id, &to).unwrap();
    let uploads = database.uploads_of(import.id).unwrap();
    assert_eq!((uploads.waiting, uploads.others), (3, 0));
}

/// Copies that would be gone with the sandbox are no copies: whole and of
/// the time of their verification, they open no gate.
#[test]
#[ignore = "needs a root in memory: tests/sandbox-memory.sh"]
fn copies_in_the_memory_of_a_sandbox_close_the_gate() {
    let import = Import::new(&THREE);
    assert!(import.copies_whole());
    let closed = Gate::Closed(vec![Unmet::CopiesMissing(3)]);
    assert_eq!(import.gate(), closed);
    let refused = import.run_with(&RealSteps, &AtomicBool::new(false));
    assert!(
        matches!(&refused, Err(Refused::Gate(gate)) if *gate == closed),
        "{refused:?}"
    );
    assert_eq!(import.left_on_card(), THREE);
}

/// A copy that a rename took out of the folder of its import (D63, with
/// `..` in its path in the log) is in its place for the gate.
#[test]
fn a_copy_renamed_out_of_the_folder_of_its_import_keeps_the_gate_open() {
    use crate::db::{FileOfRename, NewRename, PlannedRename, RenameState, RenamedState};
    let import = Import::new(&THREE);
    let mut database = import.database();
    let old = import.copy("P1.JPG");
    let new = import.dir.path().join("elsewhere/P1.JPG");
    fs::create_dir_all(new.parent().unwrap()).unwrap();
    fs::rename(&old, &new).unwrap();
    let file = FileOfRename {
        position: 0,
        kit: 0,
        old_path: old.to_string_lossy().into_owned(),
        temp_path: String::new(),
        new_path: new.to_string_lossy().into_owned(),
        size: bytes_of("P1.JPG").len() as u64,
        mtime_ns: mtime(&new),
        inode: 0,
        state: RenamedState::Planned,
    };
    let root = import.dir.path().to_string_lossy().into_owned();
    let rename = NewRename {
        started_at: 1,
        root: &root,
        pattern: "{name}",
        two_phases: false,
        numbers: None,
    };
    let PlannedRename::Written(id) = database.plan_rename(&rename, &[file]).unwrap() else {
        panic!("the rename is not written down");
    };
    (database.finish_rename(id, RenameState::Done, NOW, &[])).unwrap();
    let target = database.files(import.id).unwrap()[0].target_path.clone();
    assert_eq!(target, "../elsewhere/P1.JPG");
    let gate = import.gate();
    assert!(matches!(gate, Gate::Open { files: 3, .. }), "{gate:?}");
}

/// The folder of an import was chosen through a link, and “Rename” renames
/// its copy by the real path of the folder: the log of the import and the
/// photos on disk follow the file (D63), and the gate stays open.
#[test]
fn a_rename_by_the_real_path_of_a_linked_folder_follows_the_copies() {
    use std::os::unix::fs::MetadataExt;

    use crate::rename::Place;
    use crate::rename::plan::{Move, Plan};
    let import = Import::new(&THREE);
    let link = import.dir.path().join("link");
    std::os::unix::fs::symlink(import.dir.path(), &link).unwrap();
    let chosen = link.join("photos");
    let database = import.database();
    database.execute_for_test(&format!(
        "UPDATE imports SET destination = '{}';
         UPDATE on_disk SET path = replace(path, '{}', '{}');",
        chosen.display(),
        import.dir.path().join("photos").display(),
        chosen.display()
    ));
    drop(database);
    assert!(matches!(import.gate(), Gate::Open { files: 3, .. }));
    let copy = import.copy("P1.JPG");
    let meta = fs::metadata(&copy).unwrap();
    let plan = Plan {
        moves: vec![Move {
            kit: 0,
            folder: PathBuf::new(),
            old: "P1.JPG".to_owned(),
            new_folder: PathBuf::new(),
            new: "Q1.JPG".to_owned(),
            size: meta.len(),
            mtime_ns: mtime(&copy),
            inode: meta.ino(),
        }],
        ..Plan::default()
    };
    // As the view opens the folder chosen in it, through the link.
    let place = Place::open(&chosen).unwrap();
    let stop = AtomicBool::new(false);
    let request = crate::rename::run::Request {
        place: &place,
        plan: &plan,
        pattern: "Q1",
        now: NOW,
        stop: &stop,
        remove_empty: false,
    };
    let mut database = import.database();
    crate::rename::run::run(&mut database, &RealFs, &request, |_, _| {}).unwrap();
    assert!(import.dir.path().join("photos/Q1.JPG").exists());
    let target = database.files(import.id).unwrap()[0].target_path.clone();
    assert_eq!(target, "Q1.JPG");
    let gate = import.gate();
    assert!(matches!(gate, Gate::Open { files: 3, .. }), "{gate:?}");
}
