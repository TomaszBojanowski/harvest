// SPDX-License-Identifier: GPL-3.0-or-later

//! Passes over a queue in a temporary folder, with the server of
//! `fake.rs` made to fail as a test asks.

use std::path::Path;

use sha1::{Digest, Sha1};

use super::*;
use crate::copy::{RealFs, hex};
use crate::db::{FileState, NewFile, NewImport, UploadTo, Verified};
use crate::immich::fake::{Asset, FakeImmich, Fault, KEY};
use crate::sidecar::{self, Template};
use crate::testutil::TestDir;

const UPLOAD: &str = "/api/assets";
const QUESTION: &str = "/api/assets/bulk-upload-check";
const ADDED: &str = "/api/albums/album-1/assets";
const STACKS: &str = "/api/stacks";
/// The versions of Immich whose API the app was checked against.
const VERSIONS: [(u32, u32); 2] = [(3, 4), (4, 0)];

struct Queue {
    dir: TestDir,
    server: FakeImmich,
    import: i64,
    names: Vec<String>,
}

/// Bytes of a file of its own for each name.
fn bytes_of(name: &str, size: usize) -> Vec<u8> {
    let seed: usize = name.bytes().map(usize::from).sum();
    (0..size).map(|i| ((i * 31 + seed) % 251) as u8).collect()
}

/// The name of a file without its extension.
fn stem(name: &str) -> &str {
    name.split('.').next().unwrap()
}

/// An import of these files in `dir`, verified, to upload to `server`.
fn import_of(dir: &TestDir, server: &FakeImmich, files: &[(&str, usize)]) -> i64 {
    let mut database = Database::open(&dir.path().join("harvest.sqlite3")).unwrap();
    let destination = dir.path().join("photos");
    let import = NewImport {
        started_at: 1,
        source_kind: "card",
        source_label: "LUMIX".to_owned(),
        source_uuid: None,
        source_path: "/card".to_owned(),
        destination: destination.to_string_lossy().into_owned(),
        pattern: "{name}{ext}".to_owned(),
        template: None,
        upload: Some(UploadTo {
            server: server.address().as_str().to_owned(),
            album: None,
            stacks: false,
        }),
    };
    let planned = |_| {
        files
            .iter()
            .map(|(name, size)| NewFile {
                // Files of the same name are of one shot.
                shot: files
                    .iter()
                    .position(|(n, _)| stem(n) == stem(name))
                    .unwrap() as u64,
                source_path: (*name).to_owned(),
                size: *size as u64,
                mtime_ns: 0,
                taken: Some("2026-10-25 09:05:12.25".to_owned()),
                // With the clock of its camera corrected by a day.
                shift: if name.starts_with("next") { 86_400 } else { 0 },
                camera: None,
                key: None,
                target_path: (*name).to_owned(),
                session: name.starts_with("walk").then(|| "Walk".to_owned()),
            })
            .collect()
    };
    let import = database.plan_import(&import, 0, planned).unwrap();
    for (record, (name, size)) in database.files(import).unwrap().iter().zip(files) {
        let bytes = bytes_of(name, *size);
        let copy = dir.write(&format!("photos/{name}"), &bytes);
        let verified = Verified {
            target_path: name,
            copy: &copy,
            mtime_ns: None,
            sha1: &hex(&Sha1::digest(&bytes)),
            duplicate: false,
            warning: None,
        };
        database.mark_verified(record.id, &verified).unwrap();
    }
    import
}

impl Queue {
    /// An import of these files, verified, to upload to a server.
    fn new(files: &[(&str, usize)]) -> Self {
        let dir = TestDir::new();
        let server = FakeImmich::start();
        let import = import_of(&dir, &server, files);
        let names = files.iter().map(|(name, _)| (*name).to_owned()).collect();
        Self {
            dir,
            server,
            import,
            names,
        }
    }

    fn database(&self) -> Database {
        Database::open(&self.dir.path().join("harvest.sqlite3")).unwrap()
    }

    /// The files go to albums with this name.
    fn to_album(&self, album: &str) {
        let to = UploadTo {
            server: self.server.address().as_str().to_owned(),
            album: Some(album.to_owned()),
            stacks: false,
        };
        self.database().queue_import(self.import, &to).unwrap();
    }

    /// “Upload Now” with the RAW+JPG pairs to be stacked, or not.
    fn with_stacks(&self, stacks: bool) {
        let to = UploadTo {
            server: self.server.address().as_str().to_owned(),
            album: None,
            stacks,
        };
        self.database().queue_import(self.import, &to).unwrap();
    }

    /// The names of these files of the server.
    fn names_of(&self, ids: &[String]) -> Vec<String> {
        let assets = self.server.assets();
        let name_of = |id: &String| {
            let asset = assets.iter().find(|a| a.id == *id).unwrap();
            let name = self.names.iter().find(|n| self.sha1(n) == asset.sha1);
            name.unwrap().clone()
        };
        ids.iter().map(name_of).collect()
    }

    /// Each album of the server, with the names of its files.
    fn albums(&self) -> Vec<(String, Vec<String>)> {
        let albums = self.server.albums().into_iter();
        albums.map(|a| (a.name, self.names_of(&a.assets))).collect()
    }

    /// The names of the files of each stack, the one on top first.
    fn stacks(&self) -> Vec<Vec<String>> {
        let stacks = self.server.stacks();
        stacks.iter().map(|ids| self.names_of(ids)).collect()
    }

    fn left(&self) -> u64 {
        let server = self.server.address();
        self.database().left_for(server.as_str()).unwrap()
    }

    fn stacks_asked(&self) -> usize {
        let requests = self.server.requests();
        requests.iter().filter(|r| r.path == STACKS).count()
    }

    fn copy(&self, name: &str) -> PathBuf {
        self.dir.path().join("photos").join(name)
    }

    fn sha1(&self, name: &str) -> String {
        hex(&Sha1::digest(std::fs::read(self.copy(name)).unwrap()))
    }

    fn pass_with(&self, stop: &AtomicBool, now: i64) -> Pass {
        self.pass_telling(stop, now, &|_| {})
    }

    fn pass_telling(&self, stop: &AtomicBool, now: i64, tell: &dyn Fn(Event)) -> Pass {
        let address = self.server.address();
        let client = Client::new(address.clone(), ApiKey::new(KEY).unwrap());
        let reporter = Reporter::new(stop, tell);
        run(&self.database(), &client, &address, &reporter, now).unwrap()
    }

    /// A pass at once, in which the upload of the file `waits` has its
    /// answer only once the file `first` is over, after `then`. The pass
    /// tells when `first` is over: the server would answer `waits` after
    /// ten seconds anyway.
    fn pass_in_order(&self, first: &str, waits: &str, then: &dyn Fn()) -> Pass {
        let files = self.database().files(self.import).unwrap();
        let id = (files.iter()).find(|f| f.target_path == first).unwrap().id;
        let over = Arc::new(AtomicBool::new(false));
        self.fail_file(waits, Fault::Waits(over.clone()));
        let pass = self.pass_telling(&AtomicBool::new(false), 0, &|event| {
            if matches!(event, Event::File(file) if file == id) {
                then();
                over.store(true, Ordering::Relaxed);
            }
        });
        assert!(over.load(Ordering::Relaxed), "{first} was not told over");
        pass
    }

    fn pass_stopped_by(&self, stop: &AtomicBool) -> Pass {
        self.pass_with(stop, 0)
    }

    fn pass_at(&self, now: i64) -> Pass {
        self.pass_with(&AtomicBool::new(false), now)
    }

    fn pass(&self) -> Pass {
        self.pass_at(0)
    }

    /// A pass as after a start of the program.
    fn pass_afresh(&self) -> Pass {
        let address = self.server.address();
        let database = self.database();
        database.forget_upload_tries(address.as_str()).unwrap();
        self.pass()
    }

    /// The state of each upload, with its error.
    fn states(&self) -> Vec<String> {
        self.database()
            .upload_states(self.import)
            .unwrap()
            .into_iter()
            .map(|(state, error)| error.map_or(state.clone(), |e| format!("{state} {e}")))
            .collect()
    }

    fn files(&self) -> Vec<FileState> {
        let files = self.database().files(self.import).unwrap();
        files.iter().map(|f| f.state).collect()
    }

    /// The names of the files the server got, sorted: of two at once
    /// either may be there first.
    fn on_server(&self) -> Vec<String> {
        let assets = self.server.assets();
        let mut names: Vec<_> = (assets.iter())
            .filter_map(|a| a.field("filename").map(str::to_owned))
            .collect();
        names.sort();
        names
    }

    /// What the server got as the file `name`.
    fn uploaded(&self, name: &str) -> Asset {
        (self.server.assets().into_iter())
            .find(|a| a.field("filename") == Some(name))
            .unwrap()
    }

    /// The next upload of the file `name` fails.
    fn fail_file(&self, name: &str, fault: Fault) {
        self.server.fail_upload(&self.sha1(name), fault);
    }

    /// Every upload under way fails with it: two go at once.
    fn fail_both(&self, fault: &Fault) {
        for _ in 0..AT_ONCE {
            self.server.fail_at(UPLOAD, fault.clone());
        }
    }

    fn uploads_asked(&self) -> usize {
        self.server
            .requests()
            .iter()
            .filter(|r| r.path == UPLOAD)
            .count()
    }
}

fn three() -> Queue {
    Queue::new(&[("a.JPG", 70_000), ("b.RW2", 10), ("c.MP4", 300_000)])
}

/// What arrives has the sum the import verified, with the times of the
/// copy; the copy stays as it was.
#[test]
fn every_file_arrives_byte_for_byte() {
    let queue = three();
    let time = std::time::UNIX_EPOCH + Duration::from_millis(1_792_000_000_123);
    let copy = std::fs::File::options()
        .write(true)
        .open(queue.copy("a.JPG"))
        .unwrap();
    copy.set_modified(time).unwrap();
    let pass = queue.pass();
    assert_eq!(
        pass,
        Pass {
            sent: 3,
            already: 0,
            failed: 0,
            added: 0,
            album: None,
            stacked: 0,
            stacks: None,
            ended: Ended::Done,
            next: None,
            pace: pass.pace,
        }
    );
    assert_eq!((pass.pace.files, pass.pace.bytes), (3, 370_010));
    let assets = queue.server.assets();
    for name in &queue.names {
        let asset = queue.uploaded(name);
        assert_eq!(asset.sha1, queue.sha1(name));
        assert_eq!(asset.bytes, std::fs::read(queue.copy(name)).unwrap());
        // Fields of servers the app does not know.
        assert_eq!(asset.fields.len(), 3, "{:?}", asset.fields);
    }
    assert_eq!(assets.len(), 3);
    for field in ["fileCreatedAt", "fileModifiedAt"] {
        let of_a = queue.uploaded("a.JPG");
        assert_eq!(of_a.field(field), Some("2026-10-14T17:46:40.123Z"));
    }
    assert_eq!(queue.states(), ["done", "done", "done"]);
    assert_eq!(queue.files(), [FileState::Uploaded; 3]);
    // And nothing goes again.
    let uploads = queue.uploads_asked();
    assert_eq!(queue.pass().ended, Ended::Done);
    assert_eq!(queue.uploads_asked(), uploads);
}

#[test]
fn what_the_server_has_is_not_sent() {
    let queue = three();
    queue.server.has(&queue.sha1("a.JPG"), false);
    queue.server.has(&queue.sha1("b.RW2"), true);
    let pass = queue.pass();
    assert_eq!((pass.sent, pass.already), (1, 2));
    assert_eq!(queue.on_server(), ["c.MP4"]);
    // One in its trash is neither sent nor restored, and does not count as
    // uploaded (D54).
    assert_eq!(queue.states(), ["done", "done", "done"]);
    assert_eq!(
        queue.files(),
        [
            FileState::Uploaded,
            FileState::Verified,
            FileState::Uploaded
        ]
    );
}

/// The files go to the albums their names give, those the server had too
/// but for those in its trash; a file without a session to the album of the
/// rest of the name.
#[test]
fn each_file_is_added_to_its_album() {
    let queue = Queue::new(&[
        ("a.JPG", 400),
        ("walk1.JPG", 500),
        ("walk2.JPG", 600),
        ("walk3.JPG", 700),
    ]);
    queue.to_album("{date} {session}");
    queue.server.has(&queue.sha1("walk2.JPG"), false);
    queue.server.has(&queue.sha1("walk3.JPG"), true);
    let pass = queue.pass();
    assert_eq!((pass.sent, pass.already, pass.added), (2, 2, 3));
    assert_eq!((pass.album, pass.ended), (None, Ended::Done));
    let files = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
    let mut albums = queue.albums();
    for (_, names) in &mut albums {
        names.sort();
    }
    let expected: [(String, Vec<String>); 2] = [
        ("2026-10-25".to_owned(), files(&["a.JPG"])),
        (
            "2026-10-25 Walk".to_owned(),
            files(&["walk1.JPG", "walk2.JPG"]),
        ),
    ];
    assert_eq!(albums, expected);
    // Once.
    let requests = queue.server.requests().len();
    assert_eq!(queue.pass().ended, Ended::Done);
    assert_eq!(queue.server.requests().len(), requests);
    let server = queue.server.address();
    assert_eq!(queue.database().left_for(server.as_str()).unwrap(), 0);
}

/// The date in the name of an album is that of the folder of the copy: with
/// the clock of the camera corrected (D79).
#[test]
fn the_album_goes_by_the_corrected_clock() {
    let queue = Queue::new(&[("a.JPG", 400), ("next.JPG", 500)]);
    queue.to_album("{date}");
    assert_eq!(queue.pass().added, 2);
    let mut albums: Vec<_> = queue.albums();
    albums.sort();
    let expected = [
        ("2026-10-25".to_owned(), vec!["a.JPG".to_owned()]),
        ("2026-10-26".to_owned(), vec!["next.JPG".to_owned()]),
    ];
    assert_eq!(albums, expected);
}

/// The album of the account with just this name, the oldest of several.
#[test]
fn an_album_that_is_there_is_taken() {
    let queue = three();
    queue.to_album("Plener & spacer");
    let server = &queue.server;
    server.has_album("Plener & spacer", "2025-01-01T00:00:00.000Z", false);
    server.has_album("Plener & spacer", "2026-05-01T00:00:00.000Z", true);
    server.has_album("Plener & spacer", "2026-02-01T00:00:00.000Z", true);
    server.has_album("plener & spacer", "2024-01-01T00:00:00.000Z", true);
    assert_eq!(queue.pass().added, 3);
    let counts: Vec<usize> = server.albums().iter().map(|a| a.assets.len()).collect();
    assert_eq!(counts, [0, 0, 3, 0]);
}

/// Without the permission the files go all the same; with it they are only
/// added, and one taken out of the server meanwhile is left out.
#[test]
fn an_album_that_cannot_be_filled_holds_no_upload_back() {
    let queue = three();
    queue.to_album("{YYYY}");
    let server = queue.server.address();
    let (album, file) = ("album.read", "albumAsset.create");
    for (permissions, missing) in [
        (&["asset.upload"][..], album),
        (&["asset.upload", "album.read"], "album.create"),
        (&["asset.upload", "album.read", "album.create"], file),
    ] {
        queue.server.set_permissions(permissions);
        let pass = queue.pass();
        assert_eq!(pass.ended, Ended::Done);
        let expected = ImmichError::MissingPermission(missing.to_owned());
        assert_eq!(pass.album, Some(expected));
        assert_eq!(queue.states(), ["done"; 3]);
        assert_eq!(queue.database().left_for(server.as_str()).unwrap(), 3);
        let uploads = queue.database().uploads_of(queue.import).unwrap();
        assert_eq!(uploads.to_album, 3);
    }
    queue.server.set_permissions(&["all"]);
    let uploads = queue.uploads_asked();
    let gone = queue.server.assets()[0].id.clone();
    queue.server.loses(&gone);
    let pass = queue.pass();
    assert_eq!((pass.album, pass.ended), (None, Ended::Done));
    assert_eq!(queue.uploads_asked(), uploads);
    let counts: Vec<usize> = queue
        .server
        .albums()
        .iter()
        .map(|a| a.assets.len())
        .collect();
    assert_eq!(counts, [2]);
    assert_eq!(queue.database().left_for(server.as_str()).unwrap(), 0);
}

/// A pass broken off between the upload and the album goes on with the
/// album, and adds nothing twice.
#[test]
fn an_album_is_filled_by_the_next_pass() {
    let queue = three();
    queue.to_album("{YYYY}");
    queue.server.fail_at("/api/albums", Fault::Status(503, ""));
    let pass = queue.pass();
    assert!(matches!(
        pass.ended,
        Ended::Later(ImmichError::Busy { status: 503, .. })
    ));
    assert_eq!(queue.states(), ["done"; 3]);
    let uploads = queue.uploads_asked();
    // Added, with no answer.
    queue.server.fail_at(ADDED, Fault::TakeThenCut);
    assert!(matches!(queue.pass().ended, Ended::Later(_)));
    let pass = queue.pass();
    assert_eq!((pass.album, pass.ended), (None, Ended::Done));
    let server = queue.server.address();
    assert_eq!(queue.database().left_for(server.as_str()).unwrap(), 0);
    assert_eq!(queue.uploads_asked(), uploads);
    assert_eq!(queue.albums()[0].1.len(), 3);
}

/// A pair, the RAW file first as a card may list it, a photo and a RAW file
/// alone, a Live Photo and a video.
fn with_pair() -> Queue {
    Queue::new(&[
        ("pair.RW2", 90_000),
        ("pair.JPG", 30_000),
        ("alone.JPG", 20_000),
        ("raw.RW2", 10_000),
        ("live.HEIC", 15_000),
        ("live.MOV", 25_000),
        ("video.MP4", 40_000),
    ])
}

/// Of the files just uploaded only a RAW+JPG pair becomes a stack, with the
/// JPG on top, once, and only when asked for (D109).
#[test]
fn a_pair_uploaded_as_new_becomes_a_stack() {
    for (major, minor) in VERSIONS {
        let queue = with_pair();
        queue.server.set_version(major, minor);
        assert_eq!(queue.pass().stacked, 0);
        assert_eq!(queue.stacks_asked(), 0);

        let queue = with_pair();
        queue.server.set_version(major, minor);
        queue.with_stacks(true);
        let pass = queue.pass();
        assert_eq!((pass.sent, pass.stacked, pass.stacks), (7, 1, None));
        assert_eq!(queue.stacks(), [["pair.JPG", "pair.RW2"]]);
        assert_eq!(queue.left(), 0);
        // Taken apart by the person, it stays so.
        queue.server.unstack();
        queue.with_stacks(true);
        assert_eq!(queue.pass().stacked, 0);
        assert_eq!(queue.stacks_asked(), 1);
    }
}

/// A pair the server had a file of, in its trash too, and one uploaded
/// before the stacks were turned on stay as they are (D109).
#[test]
fn a_pair_the_server_knew_is_not_stacked() {
    for (known, trashed) in [("pair.JPG", false), ("pair.RW2", false), ("pair.RW2", true)] {
        let queue = with_pair();
        queue.with_stacks(true);
        queue.server.has(&queue.sha1(known), trashed);
        assert_eq!((queue.pass().stacked, queue.stacks_asked()), (0, 0));
        assert_eq!(queue.left(), 0);
    }
    let queue = with_pair();
    queue.pass();
    queue.with_stacks(true);
    assert_eq!((queue.pass().stacked, queue.stacks_asked()), (0, 0));
}

/// Without the permission the files go all the same; with it the pair is
/// stacked, and with the stacks turned off it waits for nothing.
#[test]
fn a_pair_that_cannot_be_stacked_holds_no_upload_back() {
    let missing = ImmichError::MissingPermission("stack.create".to_owned());
    for on in [true, false] {
        let queue = with_pair();
        queue.with_stacks(true);
        queue.server.set_permissions(&["asset.upload"]);
        let pass = queue.pass();
        assert_eq!((pass.sent, pass.ended), (7, Ended::Done));
        assert_eq!(pass.stacks, Some(missing.clone()));
        let uploads = queue.database().uploads_of(queue.import).unwrap();
        assert_eq!((uploads.done, uploads.to_stack, queue.left()), (7, 1, 1));
        queue.server.set_permissions(&["all"]);
        queue.with_stacks(on);
        let pass = queue.pass();
        assert_eq!((pass.stacked, pass.stacks), (u64::from(on), None));
        assert_eq!((queue.left(), queue.uploads_asked()), (0, 7));
    }
}

/// A pass broken off before the stack goes on with it; a pair whose file is
/// gone from the server is left alone, and the next one is stacked.
#[test]
fn a_stack_is_made_by_the_next_pass() {
    let queue = Queue::new(&[("a.JPG", 10), ("a.RW2", 20), ("b.JPG", 30), ("b.RW2", 40)]);
    queue.with_stacks(true);
    queue.server.fail_at(STACKS, Fault::Status(503, ""));
    let pass = queue.pass();
    assert!(matches!(
        pass.ended,
        Ended::Later(ImmichError::Busy { status: 503, .. })
    ));
    assert_eq!((pass.sent, queue.left()), (4, 2));
    queue.server.loses(&queue.uploaded("a.RW2").id);
    let pass = queue.pass();
    assert_eq!(
        (pass.stacked, pass.stacks, pass.ended),
        (1, None, Ended::Done)
    );
    assert_eq!(queue.stacks(), [["b.JPG", "b.RW2"]]);
    assert_eq!((queue.left(), queue.uploads_asked()), (0, 4));
}

/// A photo goes with its sidecar, whatever its case; one that cannot be
/// read keeps its photo back, and no other.
#[test]
fn a_sidecar_goes_with_its_photo() {
    let queue = three();
    let packet = "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>";
    queue.dir.write("photos/a.JPG.xmp", packet.as_bytes());
    queue.dir.write("photos/b.RW2.XMP", packet.as_bytes());
    let empty = queue.dir.write("photos/c.MP4.xmp", b"");
    let pass = queue.pass();
    assert_eq!((pass.sent, pass.failed), (2, 1));
    assert_eq!(queue.states(), ["done", "done", "failed sidecar"]);
    for name in &queue.names[..2] {
        let asset = queue.uploaded(name);
        assert_eq!(asset.field("sidecarData"), Some(packet));
        assert_eq!(asset.sha1, queue.sha1(name));
        assert_eq!(asset.bytes, std::fs::read(queue.copy(name)).unwrap());
    }
    std::fs::write(empty, packet).unwrap();
    let to = UploadTo {
        server: queue.server.address().as_str().to_owned(),
        album: None,
        stacks: false,
    };
    queue.database().queue_import(queue.import, &to).unwrap();
    assert_eq!(queue.pass().sent, 1);
}

/// The sidecar the import wrote from the template goes as it is, with the
/// description and the keywords that Immich shows as a description and tags
/// (D108), to 3.4 and 4.0 alike; a photo the server has gets none.
#[test]
fn the_description_and_the_keywords_go_with_a_new_photo() {
    let template = Template {
        keywords: "wydra, Łazienki & park".to_owned(),
        description: "Spacer: {session}".to_owned(),
        ..Template::default()
    };
    for (major, minor) in VERSIONS {
        let queue = three();
        queue.server.set_version(major, minor);
        queue.server.has(&queue.sha1("b.RW2"), false);
        for name in ["a.JPG", "b.RW2"] {
            let photo = queue.copy(name);
            sidecar::write(&RealFs, &photo, &template, "Wieczór", ".part").unwrap();
        }
        let pass = queue.pass();
        assert_eq!((pass.sent, pass.already), (2, 1));
        let sent = queue.uploaded("a.JPG");
        let sidecar = sent.field("sidecarData").unwrap();
        for part in [
            "<dc:subject><rdf:Bag><rdf:li>wydra</rdf:li>\
             <rdf:li>Łazienki &amp; park</rdf:li></rdf:Bag></dc:subject>",
            "<dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">Spacer: Wieczór</rdf:li>",
        ] {
            assert!(sidecar.contains(part), "{sidecar}");
        }
        assert_eq!(queue.uploads_asked(), 2);
        assert_eq!(queue.uploaded("c.MP4").field("sidecarData"), None);
    }
}

/// Taken by the server, with no answer or with none written down, a file
/// is asked about first and does not go again.
#[test]
fn nothing_goes_twice_after_a_pass_broken_off() {
    let queue = three();
    queue.fail_both(&Fault::TakeThenCut);
    let pass = queue.pass();
    assert!(
        matches!(pass.ended, Ended::Later(ImmichError::Unreachable(_))),
        "{pass:?}"
    );
    assert_eq!(queue.states(), ["waiting", "waiting", "waiting"]);
    assert_eq!(queue.on_server(), ["a.JPG", "b.RW2"]);
    let pass = queue.pass_at(10);
    assert_eq!((pass.sent, pass.already), (1, 2));
    assert_eq!(pass.ended, Ended::Done);
    assert_eq!(queue.on_server(), ["a.JPG", "b.RW2", "c.MP4"]);
    // Not sent only to be refused: each went once.
    assert_eq!(queue.uploads_asked(), 3);

    // As after a crash between the answer and the database.
    let queue = three();
    let address = queue.server.address();
    let client = Client::new(address.clone(), ApiKey::new(KEY).unwrap());
    let waiting = queue.database().waiting_uploads(address.as_str());
    let stop = AtomicBool::new(false);
    let sent = AtomicU64::new(0);
    let of_file = OfFile {
        stop: &stop,
        sent: &sent,
        last: Cell::new(Instant::now()),
    };
    client.upload(&waiting.unwrap()[0], &of_file).unwrap();
    let pass = queue.pass();
    assert_eq!((pass.sent, pass.already), (2, 1));
    assert_eq!(queue.server.assets().len(), 3);
    assert_eq!(queue.uploads_asked(), 3);
}

/// A copy that is not the one of the import never becomes a file of the
/// server; the others go.
#[test]
fn a_copy_changed_since_the_import_is_not_taken() {
    let queue = Queue::new(&[
        ("same-size.JPG", 200_000),
        ("longer.JPG", 10),
        ("gone.JPG", 10),
        ("good.JPG", 10),
    ]);
    let mut bytes = std::fs::read(queue.copy("same-size.JPG")).unwrap();
    // The last byte: all the others are sent before it is known.
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(queue.copy("same-size.JPG"), &bytes).unwrap();
    std::fs::write(queue.copy("longer.JPG"), b"more than ten bytes").unwrap();
    std::fs::remove_file(queue.copy("gone.JPG")).unwrap();
    let pass = queue.pass();
    assert_eq!((pass.sent, pass.failed), (1, 3));
    assert_eq!(pass.ended, Ended::Done);
    assert_eq!(queue.on_server(), ["good.JPG"]);
    assert_eq!(
        queue.states(),
        ["failed changed", "failed changed", "failed missing", "done"]
    );
    assert_eq!(queue.files()[..3], [FileState::Verified; 3]);
}

/// The network or the server broke off: the rest waits, and goes the next
/// time.
#[test]
fn what_can_go_later_waits() {
    let faults = [
        (UPLOAD, Fault::Cut),
        (UPLOAD, Fault::CutAfter(1000)),
        (UPLOAD, Fault::Status(502, "")),
        (UPLOAD, Fault::RetryAfter(429, 7)),
        (QUESTION, Fault::Status(503, "")),
        (QUESTION, Fault::Cut),
        ("/api/server/version", Fault::Status(500, "")),
    ];
    for (path, fault) in faults {
        let queue = three();
        if path == UPLOAD {
            queue.fail_both(&fault);
        } else {
            queue.server.fail_at(path, fault.clone());
        }
        let pass = queue.pass();
        assert!(matches!(pass.ended, Ended::Later(_)), "{fault:?}: {pass:?}");
        assert_eq!(queue.states(), ["waiting"; 3], "{fault:?}");
        assert_eq!(queue.pass_at(10).ended, Ended::Done, "{fault:?}");
        assert_eq!(queue.server.assets().len(), 3, "{fault:?}");
    }
    let queue = three();
    queue.fail_both(&Fault::RetryAfter(429, 7));
    let Ended::Later(error) = queue.pass().ended else {
        panic!("not later");
    };
    assert_eq!(
        error,
        ImmichError::Busy {
            status: 429,
            retry_after: Some(Duration::from_secs(7))
        }
    );
}

/// A file the server always stumbles over does not hold back the others,
/// and is tried four times at most: at once, after 10 s, a minute and five
/// more, then only after a start, the return of the network or a click.
#[test]
fn a_file_the_server_stumbles_over_is_tried_a_few_times() {
    let queue = three();
    queue.server.stumble_over("a.JPG");
    let tried = || queue.server.stumbled();
    let pass = queue.pass_at(1000);
    assert_eq!((pass.sent, &pass.ended), (2, &Ended::Done));
    assert_eq!(pass.next, Some(Duration::from_secs(10)));
    assert_eq!(queue.states(), ["waiting", "done", "done"]);
    assert_eq!(tried(), 1);
    for (now, times, next) in [
        (1009, 1, Some(1)),
        (1010, 2, Some(60)),
        (1069, 2, Some(1)),
        (1070, 3, Some(300)),
        (1369, 3, Some(1)),
        (1370, 4, None),
        (1_000_000, 4, None),
    ] {
        let pass = queue.pass_at(now);
        assert_eq!(pass.ended, Ended::Done, "{now}");
        assert_eq!(pass.next, next.map(Duration::from_secs), "{now}");
        assert_eq!(tried(), times, "{now}");
    }
    // Nothing was even asked when none was due.
    let asked = queue.server.requests().len();
    queue.pass_at(2_000_000);
    assert_eq!(queue.server.requests().len(), asked);
    assert_eq!(queue.states(), ["waiting", "done", "done"]);
    queue.pass_afresh();
    assert_eq!(tried(), 5);
}

/// A file that breaks off the connection goes behind the others, so that
/// they go the next time; it is tried a few times too.
#[test]
fn a_file_that_breaks_the_connection_goes_behind_the_others() {
    let queue = three();
    queue.fail_file("a.JPG", Fault::Cut);
    let pass = queue.pass_at(0);
    assert!(matches!(pass.ended, Ended::Later(_)), "{pass:?}");
    assert_eq!(pass.next, Some(Duration::from_secs(10)));
    assert_eq!(queue.pass_at(5).ended, Ended::Done);
    assert_eq!(queue.on_server(), ["b.RW2", "c.MP4"]);
    assert_eq!(queue.pass_at(10).ended, Ended::Done);
    assert_eq!(queue.on_server(), ["a.JPG", "b.RW2", "c.MP4"]);
}

/// What every file would fail with stops the queue, and no file is lost to
/// it.
#[test]
fn what_stops_every_file_blocks_the_queue() {
    let no_permission = r#"{"message":"Missing required permission: asset.upload"}"#;
    let quota = r#"{"message":"Quota has been exceeded!","statusCode":400}"#;
    let elsewhere = "https://evil.example.org/api/assets".to_owned();
    let faults = [
        (UPLOAD, Fault::Status(401, ""), ImmichError::BadKey),
        (
            UPLOAD,
            Fault::Status(403, no_permission),
            ImmichError::MissingPermission("asset.upload".to_owned()),
        ),
        (
            UPLOAD,
            Fault::Status(404, ""),
            ImmichError::NotImmich("404".to_owned()),
        ),
        (
            UPLOAD,
            Fault::Redirect(307, elsewhere.clone()),
            ImmichError::Redirected(elsewhere),
        ),
        (UPLOAD, Fault::Status(400, quota), ImmichError::NoSpace),
        (UPLOAD, Fault::Status(507, ""), ImmichError::NoSpace),
        (QUESTION, Fault::Status(401, ""), ImmichError::BadKey),
    ];
    for (path, fault, error) in faults {
        let queue = three();
        if path == UPLOAD {
            queue.fail_both(&fault);
        } else {
            queue.server.fail_at(path, fault.clone());
        }
        assert_eq!(queue.pass().ended, Ended::Blocked(error), "{fault:?}");
        assert_eq!(queue.states(), ["waiting"; 3], "{fault:?}");
        // It was no fault of the files: they go at once.
        assert_eq!(queue.pass().ended, Ended::Done, "{fault:?}");
        assert_eq!(queue.server.assets().len(), 3, "{fault:?}");
    }
    // An answer that is not one of Immich, to a question and to an upload.
    for path in [QUESTION, UPLOAD] {
        for body in ["<html>a page</html>", r#"{"results":[]}"#] {
            let queue = three();
            queue.server.fail_at(path, Fault::Status(200, body));
            if path == UPLOAD {
                queue.server.fail_at(path, Fault::Status(200, body));
            }
            let ended = queue.pass().ended;
            assert!(
                matches!(ended, Ended::Blocked(ImmichError::NotImmich(_))),
                "{path} {body}: {ended:?}"
            );
            assert_eq!(queue.states(), ["waiting"; 3]);
        }
    }
    let queue = three();
    queue.server.set_version(2, 7);
    assert!(matches!(
        queue.pass().ended,
        Ended::Blocked(ImmichError::TooOld(_))
    ));
    // Nothing was asked of it but its version.
    assert_eq!(queue.server.requests().len(), 1);
}

/// What is wrong with one file fails that file only.
#[test]
fn what_is_about_one_file_fails_it_alone() {
    let queue = three();
    queue.fail_file("a.JPG", Fault::Status(413, "too large"));
    let refused = r#"{"message":["bad name"],"statusCode":400}"#;
    queue.fail_file("b.RW2", Fault::Status(400, refused));
    let pass = queue.pass();
    assert_eq!((pass.sent, pass.failed), (1, 2));
    assert_eq!(pass.ended, Ended::Done);
    assert_eq!(
        queue.states(),
        [
            "failed too_large",
            r#"failed refused: 400 ["bad name"]"#,
            "done"
        ]
    );
    // Refused before the body: nothing of the film was sent.
    let requests = queue.server.requests();
    let of_film = format!("harvest-{}", queue.sha1("a.JPG"));
    let refused = (requests.iter())
        .find(|r| (r.header("content-type")).is_some_and(|t| t.ends_with(&of_film)))
        .unwrap();
    assert_eq!((refused.path.as_str(), refused.length()), (UPLOAD, 0));

    let queue = three();
    let unsupported = r#"{"results":[
        {"id":"0","action":"reject","reason":"unsupported-format"},
        {"id":"1","action":"accept"},{"id":"2","action":"accept"}]}"#;
    queue
        .server
        .fail_at(QUESTION, Fault::Status(200, unsupported));
    assert_eq!(queue.pass().ended, Ended::Done);
    assert_eq!(queue.states(), ["failed unsupported", "done", "done"]);
}

/// Two files go at once, never more (D88): the server waits until both of a
/// pair came before it takes the first byte of either.
#[test]
fn two_files_go_at_once_and_no_more() {
    let names = ["a.JPG", "b.JPG", "c.JPG", "d.JPG", "e.JPG", "f.JPG"];
    let queue = Queue::new(&names.map(|name| (name, 1000)));
    queue.server.pair_uploads();
    let pass = queue.pass();
    assert_eq!((pass.sent, pass.ended), (6, Ended::Done));
    assert_eq!(queue.server.most_at_once(), 2);
    assert_eq!(queue.states(), ["done"; 6]);
    let mut there = queue.on_server();
    there.sort();
    assert_eq!(there, names);
}

/// What is wrong with one of two files under way is about it alone: the
/// other one arrives, and the rest goes.
#[test]
fn a_file_refused_beside_another_fails_alone() {
    let queue = Queue::new(&[("a.JPG", 400), ("b.JPG", 500), ("c.JPG", 600)]);
    queue.server.pair_uploads();
    queue.fail_file("a.JPG", Fault::Status(413, "too large"));
    let pass = queue.pass_in_order("a.JPG", "b.JPG", &|| {});
    assert_eq!((pass.sent, pass.failed), (2, 1));
    assert_eq!(pass.ended, Ended::Done);
    assert_eq!(queue.server.most_at_once(), 2);
    assert_eq!(queue.states(), ["failed too_large", "done", "done"]);
}

/// The connection of one of two files breaks: the other one arrives and
/// counts as uploaded, no third one starts, and only the first one was
/// tried.
#[test]
fn a_pass_broken_off_by_one_file_finishes_the_other() {
    let queue = Queue::new(&[("a.JPG", 400), ("b.JPG", 500), ("c.JPG", 600)]);
    queue.server.pair_uploads();
    queue.fail_file("a.JPG", Fault::Cut);
    let pass = queue.pass_in_order("a.JPG", "b.JPG", &|| {});
    assert!(
        matches!(pass.ended, Ended::Later(ImmichError::Unreachable(_))),
        "{pass:?}"
    );
    assert_eq!(queue.states(), ["waiting", "done", "waiting"]);
    assert_eq!(queue.uploads_asked(), 2);
    let server = queue.server.address();
    let waiting = queue.database().waiting_uploads(server.as_str()).unwrap();
    // Behind the one that was not tried.
    let tries: Vec<_> = (waiting.iter())
        .map(|u| (u.copy == queue.copy("a.JPG"), u.tries))
        .collect();
    assert_eq!(tries, [(false, 0), (true, 1)]);
    // Then the rest, and nothing twice.
    assert_eq!(queue.pass_at(10).ended, Ended::Done);
    assert_eq!(queue.states(), ["done"; 3]);
    assert_eq!(queue.uploads_asked(), 4);
    assert_eq!(queue.server.assets().len(), 3);
}

/// Told to stop, as when an import starts, a pass breaks off both files
/// under way, which the server does not take, and the rest waits.
#[test]
fn a_pass_told_to_stop_breaks_off_both_files() {
    let queue = Queue::new(&[("a.MP4", 40_000_000), ("b.MP4", 40_000_000), ("c.JPG", 10)]);
    queue.server.pair_uploads();
    let stop = Arc::new(AtomicBool::new(false));
    let told = Fault::Stops(stop.clone(), 1000);
    queue.fail_file("a.MP4", told);
    let pass = queue.pass_stopped_by(&stop);
    assert_eq!(pass.ended, Ended::Stopped, "{pass:?}");
    assert_eq!(queue.server.most_at_once(), 2);
    assert_eq!(queue.states(), ["waiting"; 3]);
    assert!(queue.server.assets().is_empty());
    assert_eq!(queue.pass().ended, Ended::Done);
    assert_eq!(queue.server.assets().len(), 3);
}

/// The server or its key changes (D78) while two files are under way: both
/// are finished, and no third one starts.
#[test]
fn a_pass_told_to_end_finishes_both_files() {
    let queue = Queue::new(&[("a.MP4", 40_000_000), ("b.MP4", 4_000_000), ("c.JPG", 10)]);
    queue.server.pair_uploads();
    let ends = Arc::new(AtomicBool::new(false));
    let told = Fault::Stops(ends.clone(), 1000);
    queue.fail_file("a.MP4", told);
    // Taken only then, or the third one starts before the pass is told.
    queue.fail_file("b.MP4", Fault::Waits(ends.clone()));
    let address = queue.server.address();
    let client = Client::new(address.clone(), ApiKey::new(KEY).unwrap());
    let stop = AtomicBool::new(false);
    let reporter = Reporter::new(&stop, &|_| {}).ending(&ends);
    let pass = run(&queue.database(), &client, &address, &reporter, 0).unwrap();
    assert_eq!(pass.ended, Ended::Stopped, "{pass:?}");
    assert_eq!(queue.states(), ["done", "done", "waiting"]);
    assert_eq!(queue.server.assets().len(), 2);
}

/// How long the server took with each file once it had the last byte, the
/// average and the longest, for the log (D88).
#[test]
fn a_pass_tells_how_long_it_waited_for_the_server() {
    let queue = Queue::new(&[("a.JPG", 400), ("b.JPG", 500)]);
    let slow = Fault::Slow(Duration::from_millis(400));
    queue.fail_file("b.JPG", slow);
    let pace = queue.pass().pace;
    assert_eq!((pace.files, pace.bytes), (2, 900));
    let wait = Duration::from_millis(400);
    assert!(
        pace.longest >= wait && pace.waited >= pace.longest,
        "{pace:?}"
    );
    assert!(pace.time >= wait && pace.waited < 2 * wait, "{pace:?}");
    let pace = Pace {
        files: 223,
        bytes: 2_940_494_888,
        time: Duration::from_millis(75_400),
        waited: Duration::from_millis(223 * 560),
        longest: Duration::from_millis(1203),
    };
    assert_eq!(
        pace.to_string(),
        "2940.5 MB in 75.4 s, 39.0 MB/s, 2 files at once; waited for the server 560 ms a file \
         on average, 1203 ms at most"
    );
}

/// Two copies of the same bytes never go at the same time: the second one
/// waits for the first, and the server has the file once.
#[test]
fn the_same_file_never_goes_twice_at_once() {
    // Their bytes come from the letters of their names.
    let queue = Queue::new(&[("ab.JPG", 900), ("ba.JPG", 900), ("c.JPG", 700)]);
    let first = queue.sha1("ab.JPG");
    assert_eq!(first, queue.sha1("ba.JPG"));
    let slow = Fault::Slow(Duration::from_millis(300));
    queue.fail_file("ab.JPG", slow);
    let pass = queue.pass();
    assert_eq!((pass.sent, pass.already), (2, 1));
    assert_eq!(pass.ended, Ended::Done);
    assert!(!queue.server.had_the_same_twice());
    assert_eq!(queue.states(), ["done"; 3]);
    assert_eq!(queue.server.assets().len(), 2);
}

/// A copy renamed on disk while a pass goes on is uploaded under its new
/// name, once the pass gets to it (D63).
#[test]
fn a_copy_renamed_during_a_pass_goes_by_its_new_name() {
    let queue = three();
    queue.pass_in_order("a.JPG", "b.RW2", &|| {
        std::fs::rename(queue.copy("c.MP4"), queue.copy("d.MP4")).unwrap();
        // What a rename writes down of an imported copy it moves.
        let database = rusqlite::Connection::open(queue.dir.path().join("harvest.sqlite3"));
        (database.unwrap())
            .execute(
                "UPDATE files SET target_path = 'd.MP4' WHERE target_path = 'c.MP4'",
                [],
            )
            .unwrap();
    });
    assert_eq!(queue.states(), ["done"; 3]);
    assert_eq!(queue.server.assets().len(), 3);
}

/// “Upload Now” takes files uploaded through another address and those
/// found in the trash of the server: the server of the settings is asked
/// about them again, and has them as soon as they are restored (D90).
#[test]
fn upload_now_asks_again_about_files_elsewhere_or_in_the_trash() {
    let queue = three();
    queue.server.has(&queue.sha1("a.JPG"), true);
    queue.pass();
    assert_eq!(queue.states(), ["done", "done", "done"]);
    let here = queue.server.address().as_str().to_owned();
    let elsewhere = "https://other.example.org";
    let to = |server: &str| UploadTo {
        server: server.to_owned(),
        album: None,
        stacks: false,
    };
    let database = queue.database();
    database.queue_import(queue.import, &to(elsewhere)).unwrap();
    assert_eq!(database.waiting_for(elsewhere).unwrap(), 3);
    assert_eq!(queue.files(), [FileState::Verified; 3]);
    database.queue_import(queue.import, &to(&here)).unwrap();
    queue.server.restore(&queue.sha1("a.JPG"));
    let pass = queue.pass();
    assert_eq!((pass.sent, pass.already), (0, 3));
    assert_eq!(queue.files(), [FileState::Uploaded; 3]);
}

/// The folder of the import is away, as on a disk unplugged: its files
/// wait for it and are not taken for gone, and go once it is back (D91).
#[test]
fn the_files_of_a_folder_away_wait_for_it() {
    let queue = three();
    let photos = queue.dir.path().join("photos");
    let away = queue.dir.path().join("away");
    std::fs::rename(&photos, &away).unwrap();
    let pass = queue.pass();
    assert_eq!((pass.sent, pass.failed), (0, 0));
    assert_eq!(queue.states(), ["waiting"; 3]);
    std::fs::rename(&away, &photos).unwrap();
    assert_eq!(queue.pass().sent, 3);
    assert_eq!(queue.states(), ["done"; 3]);
}

/// The disk of the copies is unplugged while a pass goes on: the files it
/// had not got to wait for the folder as well (D91).
#[test]
fn the_files_left_wait_when_the_folder_goes_during_a_pass() {
    let queue = Queue::new(&[("a.JPG", 10), ("b.RW2", 10), ("c.MP4", 10), ("d.JPG", 10)]);
    let photos = queue.dir.path().join("photos");
    let away = queue.dir.path().join("away");
    let pass = queue.pass_in_order("a.JPG", "b.RW2", &|| {
        // The server has read the second one too, and only its answer waits.
        for _ in 0..2_000 {
            if queue.server.assets().len() == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::rename(&photos, &away).unwrap();
    });
    assert_eq!((pass.sent, pass.failed), (2, 0));
    assert_eq!(queue.states(), ["done", "done", "waiting", "waiting"]);
    std::fs::rename(&away, &photos).unwrap();
    assert_eq!(queue.pass().sent, 2);
    assert_eq!(queue.states(), ["done"; 4]);
}

/// A file that could not go before does not start pass after pass while
/// its folder is away.
#[test]
fn a_folder_away_is_not_asked_about_every_second() {
    let queue = Queue::new(&[("a.JPG", 10)]);
    let server = queue.server.address();
    let file = queue.database().files(queue.import).unwrap()[0].id;
    queue
        .database()
        .upload_tried(server.as_str(), file, 0)
        .unwrap();
    let photos = queue.dir.path().join("photos");
    let away = queue.dir.path().join("away");
    std::fs::rename(&photos, &away).unwrap();
    assert_eq!(queue.pass_at(1000).next, None);
    std::fs::rename(&away, &photos).unwrap();
    assert_eq!(queue.pass_at(1000).sent, 1);
}

/// A rename tells the pass to stop and moves the copies before the database
/// knows (D110): a file the pass got to just then is not missing, and waits.
#[test]
fn a_copy_moved_as_the_pass_is_told_to_stop_waits() {
    let queue = three();
    let stop = AtomicBool::new(true);
    let mut pass = queue.pass_stopped_by(&stop);
    let (database, server) = (queue.database(), queue.server.address());
    let files = Files {
        database: &database,
        server: &server,
        reporter: &Reporter::new(&stop, &|_| {}),
        now: 0,
    };
    let upload = &database.waiting_uploads(server.as_str()).unwrap()[0];
    let missing = (Err(NotSent::Copy(Broken::Missing)), Duration::ZERO);
    let ended = files.answered(upload, missing, &mut pass).unwrap();
    assert_eq!((ended, pass.failed), (Some(Ended::Stopped), 0));
    assert_eq!(queue.states(), ["waiting"; 3]);
}

/// More files than are asked about at once.
#[test]
fn a_long_queue_goes_in_portions() {
    let names: Vec<String> = (0..ASKED + 3).map(|i| format!("{i}.JPG")).collect();
    let files: Vec<(&str, usize)> = names.iter().map(|name| (name.as_str(), 3)).collect();
    let queue = Queue::new(&files);
    // All of them there already but the last.
    for name in &names[..names.len() - 1] {
        queue.server.has(&queue.sha1(name), false);
    }
    let last = queue.sha1(names.last().unwrap());
    let same = names.iter().filter(|name| queue.sha1(name) == last).count();
    let pass = queue.pass();
    assert_eq!(pass.ended, Ended::Done);
    assert_eq!(pass.sent + pass.already, names.len() as u64);
    assert!(pass.sent <= same as u64);
    let questions = queue.server.requests();
    let questions = questions.iter().filter(|r| r.path == QUESTION).count();
    assert_eq!(questions, 2);
}

/// Nothing waits for another server: with another address nothing goes.
#[test]
fn a_file_goes_to_the_server_it_waits_for_only() {
    let queue = three();
    let other = FakeImmich::start();
    let address = other.address();
    let client = Client::new(address.clone(), ApiKey::new(KEY).unwrap());
    let stop = AtomicBool::new(false);
    let reporter = Reporter::new(&stop, &|_| {});
    let pass = run(&queue.database(), &client, &address, &reporter, 0).unwrap();
    assert_eq!(pass.ended, Ended::Done);
    assert!(other.assets().is_empty());
    assert_eq!(queue.states(), ["waiting"; 3]);
}

/// Queued for another server while a pass is under way, the files wait for
/// that one: what this pass does with them counts for nothing, and the one
/// it uploaded is asked about there too (D90).
#[test]
fn a_file_queued_for_another_server_meanwhile_waits_for_it() {
    let queue = three();
    let other = "https://other.example.org";
    // The answer for one comes after that, and a refusal for the last.
    queue.fail_file("c.MP4", Fault::Status(413, ""));
    queue.pass_in_order("a.JPG", "b.RW2", &|| {
        let to = UploadTo {
            server: other.to_owned(),
            album: None,
            stacks: false,
        };
        queue.database().queue_import(queue.import, &to).unwrap();
    });
    assert_eq!(queue.states(), ["waiting"; 3]);
    assert_eq!(queue.files(), [FileState::Verified; 3]);
    assert_eq!(queue.database().waiting_for(other).unwrap(), 3);
}

/// A pass tells the imports its files are of: not one whose file is not
/// due, which a later pass has.
#[test]
fn a_pass_tells_the_imports_of_its_files() {
    let queue = Queue::new(&[("a.JPG", 10)]);
    let later = import_of(&queue.dir, &queue.server, &[("b.JPG", 10)]);
    let address = queue.server.address();
    let database = queue.database();
    let file = database.files(later).unwrap()[0].id;
    database.upload_tried(address.as_str(), file, 1000).unwrap();
    let client = Client::new(address.clone(), ApiKey::new(KEY).unwrap());
    let stop = AtomicBool::new(false);
    let started_at = |now| {
        let told = Cell::new(None);
        let tell = |event| {
            if let Event::Started { files, imports } = event {
                told.set(Some((files, imports)));
            }
        };
        let reporter = Reporter::new(&stop, &tell);
        run(&database, &client, &address, &reporter, now).unwrap();
        told.take()
    };
    assert_eq!(started_at(1000), Some((1, BTreeSet::from([queue.import]))));
    assert_eq!(started_at(1010), Some((1, BTreeSet::from([later]))));
}

/// While the server does not answer, it is asked again and again, at
/// last every five minutes (D89).
#[test]
fn a_pass_is_tried_again_later_each_time_and_then_every_five_minutes() {
    let broken = ImmichError::Unreachable(String::new());
    let tries: Vec<_> = (0..6).map(|n| retry_in(n, &broken)).collect();
    let seconds = Duration::from_secs;
    let five = seconds(300);
    assert_eq!(tries, [seconds(10), seconds(60), five, five, five, five]);
    let busy = |after| ImmichError::Busy {
        status: 429,
        retry_after: Some(Duration::from_secs(after)),
    };
    assert_eq!(retry_in(0, &busy(45)), seconds(45));
    assert_eq!(retry_in(1, &busy(45)), seconds(60));
    assert_eq!(retry_in(9, &busy(900)), seconds(900));
}

/// Whatever goes wrong, the key is in no error, in no state of the queue
/// and nowhere in the database (D53).
#[test]
fn the_key_is_nowhere_but_in_the_requests() {
    let secret = "key-that-must-not-show";
    let echo = r#"{"message":"bad request"}"#;
    let faults = [
        (UPLOAD, Fault::Status(400, echo)),
        (UPLOAD, Fault::Status(401, "")),
        (UPLOAD, Fault::Status(403, echo)),
        (UPLOAD, Fault::Status(404, "")),
        (UPLOAD, Fault::Status(413, "")),
        (UPLOAD, Fault::RetryAfter(429, 1)),
        (UPLOAD, Fault::Status(500, "")),
        (UPLOAD, Fault::Status(200, "nonsense")),
        (
            UPLOAD,
            Fault::Redirect(302, "https://evil.example.org/".to_owned()),
        ),
        (UPLOAD, Fault::CutAfter(10)),
        (QUESTION, Fault::Cut),
        ("/api/server/version", Fault::Status(200, "nonsense")),
        ("/api/albums", Fault::Status(400, echo)),
        ("/api/albums", Fault::Status(401, "")),
        ("/api/albums", Fault::Status(403, echo)),
        ("/api/albums", Fault::Status(200, "nonsense")),
        (ADDED, Fault::Status(400, echo)),
        (ADDED, Fault::Cut),
    ];
    let mut said = Vec::new();
    for (path, fault) in faults {
        let queue = three();
        queue.to_album("{YYYY}");
        queue.server.set_key(secret);
        queue.server.fail_at(path, fault);
        let address = queue.server.address();
        let client = Client::new(address.clone(), ApiKey::new(secret).unwrap());
        let stop = AtomicBool::new(false);
        let reporter = Reporter::new(&stop, &|_| {});
        let pass = run(&queue.database(), &client, &address, &reporter, 0).unwrap();
        said.push(format!("{pass:?}"));
        let ended = match pass.ended {
            Ended::Later(error) | Ended::Blocked(error) => Some(error),
            _ => None,
        };
        // Each of these faults is told.
        assert!(ended.is_some() || pass.album.is_some() || pass.failed > 0 || pass.next.is_some());
        said.extend(
            [ended, pass.album]
                .into_iter()
                .flatten()
                .map(|e| e.to_string()),
        );
        said.extend(queue.states());
        assert!(
            !holds(queue.dir.path(), secret),
            "in a file of the database"
        );
        // It was sent, so it was there to leak.
        let sent = queue.server.requests();
        assert!(sent.iter().any(|r| r.header("x-api-key") == Some(secret)) || sent.len() == 1);
    }
    assert!(!said.iter().any(|s| s.contains(secret)), "{said:?}");
}

/// A file under `folder` has `text` in it.
fn holds(folder: &Path, text: &str) -> bool {
    std::fs::read_dir(folder).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        if path.is_dir() {
            return holds(&path, text);
        }
        let bytes = std::fs::read(&path).unwrap();
        bytes
            .windows(text.len())
            .any(|window| window == text.as_bytes())
    })
}
