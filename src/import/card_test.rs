// SPDX-License-Identifier: GPL-3.0-or-later

//! A whole pass over a card, for `build-aux/karta-nietknieta.sh`: the scan,
//! a thumbnail of every file, the video and a RAW through Exiv2 among them,
//! and the import. The script compares the image of the card before and
//! after.

use std::fs::File;
use std::io::Read;
use std::process::Command;
use std::sync::Arc;

use super::*;
use crate::copy::{CHUNK, RealFs};
use crate::scan::{self, Event};
use crate::shots;
use crate::thumbs::{self, ThumbKey};

#[test]
#[ignore = "needs a mounted card: build-aux/karta-nietknieta.sh"]
fn a_whole_pass_over_a_card() {
    let root = PathBuf::from(std::env::var("HARVEST_CARD").unwrap());
    let work = PathBuf::from(std::env::var("HARVEST_CARD_WORK").unwrap());
    crate::metadata::init().unwrap();

    let events = scan::start(root.join("DCIM"), None, Arc::new(AtomicBool::new(false)));
    let contents = loop {
        match events.recv_blocking().unwrap() {
            Event::Finished(result) => break result.unwrap(),
            Event::Progress { .. } => {}
        }
    };
    assert!(contents.unreadable.is_empty(), "{:?}", contents.unreadable);
    let has = |kind: Kind| contents.files.iter().any(|f| f.kind == kind);
    assert!(has(Kind::Photo) && has(Kind::Raw) && has(Kind::Video));
    assert!(
        contents.files.iter().any(|f| f.name.ends_with(".DNG")),
        "a RAW that goes through Exiv2"
    );

    let cache = work.join("thumbnails");
    for file in &contents.files {
        let key = ThumbKey {
            path: file.path.clone(),
            size: file.size,
            mtime_ns: file.mtime_ns,
        };
        thumbs::load_or_generate(&cache, &key).unwrap_or_else(|e| panic!("{}: {e}", file.name));
    }

    let request = Request {
        source: SourceFacts {
            kind: "card",
            label: "LUMIX".to_owned(),
            uuid: None,
            path: root.clone(),
        },
        destination: work.join("imported"),
        pattern: "{YYYY}/{date}/{name}{ext}".to_owned(),
        video_pattern: None,
        shots: shots::shots(&contents.files, true)
            .iter()
            .map(|shot| ShotRequest {
                files: shot.files().cloned().collect(),
                session: String::new(),
            })
            .collect(),
        digits: 4,
        photos: "Photos".to_owned(),
        videos: "Videos".to_owned(),
        template: None,
        upload: None,
    };
    let mut database = Database::open(&work.join("db/harvest.sqlite3")).unwrap();
    let checked = check(&RealFs, &request).unwrap();
    let id = plan(&mut database, &request, &checked, 1).unwrap();
    let outcome = run(
        &RealFs,
        &database,
        id,
        &root,
        &request.destination,
        CHUNK,
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    assert!(outcome.is_clean(), "{outcome:?}");
    assert_eq!(outcome.verified, contents.files.len());
}

/// Unmounts the card as it is being copied, once the first file has its
/// name: what pulling it out leaves, a path that is gone.
struct PullsTheCard {
    device: String,
    pulled: AtomicBool,
}

impl Fs for PullsTheCard {
    fn read_source(&self, source: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
        thread::sleep(Duration::from_millis(40));
        RealFs.read_source(source, buffer)
    }

    fn sync_named(&self, file: &File) -> io::Result<()> {
        if !self.pulled.swap(true, Ordering::Relaxed) {
            let status = Command::new("udisksctl")
                .args(["unmount", "--force", "--no-user-interaction", "-b"])
                .arg(&self.device)
                .output()?
                .status;
            assert!(status.success(), "the card was not unmounted");
        }
        file.sync_all()
    }
}

/// Mounts the card again and says where.
fn mounted_again(device: &str) -> PathBuf {
    let output = Command::new("udisksctl")
        .args(["mount", "--no-user-interaction", "-b", device])
        .output()
        .unwrap();
    assert!(output.status.success(), "the card was not mounted");
    let text = String::from_utf8_lossy(&output.stdout);
    let at = text.split(" at ").nth(1).unwrap();
    PathBuf::from(at.trim().trim_end_matches('.'))
}

#[test]
#[ignore = "needs a mounted card: build-aux/karta-nietknieta.sh"]
fn a_card_pulled_out_and_put_back() {
    let root = PathBuf::from(std::env::var("HARVEST_CARD").unwrap());
    let work = PathBuf::from(std::env::var("HARVEST_CARD_WORK").unwrap());
    let device = std::env::var("HARVEST_CARD_DEVICE").unwrap();
    crate::metadata::init().unwrap();
    let events = scan::start(root.join("DCIM"), None, Arc::new(AtomicBool::new(false)));
    let contents = loop {
        if let Event::Finished(result) = events.recv_blocking().unwrap() {
            break result.unwrap();
        }
    };
    let originals: Vec<(String, Vec<u8>)> = contents
        .files
        .iter()
        .map(|f| {
            let relative = f.path.strip_prefix(&root).unwrap();
            let mut bytes = Vec::new();
            RealFs
                .open_source(&f.path)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            (relative.to_string_lossy().into_owned(), bytes)
        })
        .collect();
    let destination = work.join("imported");
    let request = Request {
        source: SourceFacts {
            kind: "card",
            label: "LUMIX".to_owned(),
            uuid: Some("TEST".to_owned()),
            path: root.clone(),
        },
        destination: destination.clone(),
        pattern: "{name}{ext}".to_owned(),
        video_pattern: None,
        shots: shots::shots(&contents.files, true)
            .iter()
            .map(|shot| ShotRequest {
                files: shot.files().cloned().collect(),
                session: String::new(),
            })
            .collect(),
        digits: 4,
        photos: "Photos".to_owned(),
        videos: "Videos".to_owned(),
        template: None,
        upload: None,
    };
    let mut database = Database::open(&work.join("db/harvest.sqlite3")).unwrap();
    let pulls = PullsTheCard {
        device: device.clone(),
        pulled: AtomicBool::new(false),
    };
    let checked = check(&pulls, &request).unwrap();
    let id = plan(&mut database, &request, &checked, 1).unwrap();
    let first = run(
        &pulls,
        &database,
        id,
        &root,
        &destination,
        CHUNK,
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    assert!(first.interrupted, "{first:?}");
    assert!(first.pending > 0 && first.errors == 0, "{first:?}");
    assert!(!root.join("DCIM").exists(), "the card is gone");

    let back = mounted_again(&device);
    let unfinished = database
        .unfinished_import("card", Some("TEST"), "LUMIX", "")
        .unwrap()
        .unwrap();
    let comparison = compare_with_source(&RealFs, &database, &unfinished, &back).unwrap();
    assert!(comparison.changed.is_empty(), "{comparison:?}");
    apply_comparison(&database, &comparison).unwrap();
    let second = run(
        &RealFs,
        &database,
        id,
        &back,
        &destination,
        CHUNK,
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    assert!(second.is_clean(), "{second:?}");
    for record in database.files(id).unwrap() {
        let original = originals
            .iter()
            .find(|(path, _)| *path == record.source_path)
            .unwrap();
        assert_eq!(
            fs::read(destination.join(&record.target_path)).unwrap(),
            original.1,
            "{}",
            record.source_path
        );
    }
    let names: Vec<_> = fs::read_dir(&destination)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(names.iter().all(|n| !n.to_string_lossy().contains(".part")));
    println!(
        "PULLED after {} of {} files, finished after the card came back",
        first.verified,
        first.verified + first.pending
    );
}
