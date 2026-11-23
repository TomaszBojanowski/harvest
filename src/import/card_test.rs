// SPDX-License-Identifier: GPL-3.0-or-later

//! A whole pass over a card, for `build-aux/karta-nietknieta.sh`: the scan,
//! a thumbnail of every file, the video and a RAW through Exiv2 among them,
//! and the import. The script compares the image of the card before and
//! after.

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

    let events = scan::start(root.join("DCIM"), Arc::new(AtomicBool::new(false)));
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
        shots: shots::shots(&contents.files)
            .into_iter()
            .map(|shot| ShotRequest {
                files: std::iter::once(shot.main).chain(shot.raw).collect(),
                session: String::new(),
            })
            .collect(),
        digits: 4,
        photos: "Photos".to_owned(),
        videos: "Videos".to_owned(),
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
