// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::clock_shift::Shifts;

const NOON: &str = "2026:03:05 12:00:00";

fn taken(exif: &str, subsec: Option<&str>, source: DateSource) -> Option<Taken> {
    let time = LocalTime::from_exif(exif, subsec)?;
    Some(Taken::new(time, source))
}

/// A folder of files that are nowhere.
struct Dir(Files);

impl Dir {
    fn new() -> Self {
        Self(Files {
            place: "Pictures".to_owned(),
            ..Files::default()
        })
    }

    fn push(&mut self, path: &str, media: Option<Media>) -> &mut Found {
        let path = Path::new(path);
        let n = self.0.files.len() as u64;
        self.0.files.push(Found {
            folder: path.parent().unwrap().to_owned(),
            name: path.file_name().unwrap().to_str().unwrap().to_owned(),
            size: 1000 + n,
            mtime_ns: 5,
            inode: 100 + n,
            media,
        });
        self.0.files.last_mut().unwrap()
    }

    /// A photo, RAW file or video by its extension, taken at `exif`.
    fn media(&mut self, path: &str, exif: &str) -> &mut Media {
        let ext = path.rsplit('.').next().unwrap().to_lowercase();
        let kind = match ext.as_str() {
            "rw2" | "dng" => Kind::Raw,
            "mov" | "mp4" => Kind::Video,
            _ => Kind::Photo,
        };
        let media = Media {
            kind,
            taken: taken(exif, None, DateSource::Exif),
            camera: "DC-S5M2".to_owned(),
            session: "Hel".to_owned(),
            exif: BTreeMap::new(),
            original: None,
            selected: true,
        };
        self.push(path, Some(media)).media.as_mut().unwrap()
    }

    /// Any other file.
    fn file(&mut self, path: &str) {
        self.push(path, None);
    }

    fn other(&mut self, folder: &str, name: &str) {
        let names = self.0.others.entry(PathBuf::from(folder)).or_default();
        names.push(name.to_owned());
    }

    fn plan(&self, pattern: &str) -> Plan {
        plan(&self.0, &asked(pattern))
    }

    /// `old -> new` of every file that would be renamed, by its old path.
    fn renamed(&self, pattern: &str) -> Vec<String> {
        moves(&self.plan(pattern))
    }
}

fn asked(pattern: &str) -> Asked {
    Asked {
        naming: Naming::Pattern(Pattern::of_renaming(pattern).unwrap()),
        organize: false,
        counter: Counter {
            count: Count::InFolder,
            start: 1,
            step: 1,
            digits: 4,
            grow: false,
        },
        replace: None,
        photos: "Photos".to_owned(),
        videos: "Videos".to_owned(),
    }
}

fn moves(plan: &Plan) -> Vec<String> {
    let mut moves: Vec<String> = (plan.moves.iter())
        .map(|m| format!("{} -> {}", m.folder.join(&m.old).display(), m.new))
        .collect();
    moves.sort();
    moves
}

/// The kit whose main file is at `path`.
fn kit<'a>(plan: &'a Plan, files: &Dir, path: &str) -> &'a Kit {
    let main = |k: &&Kit| {
        let file = &files.0.files[k.files[0]];
        file.folder.join(&file.name) == Path::new(path)
    };
    plan.kits.iter().find(main).unwrap()
}

fn problem(dir: &Dir, pattern: &str, path: &str) -> Option<Problem> {
    let plan = dir.plan(pattern);
    let kit = kit(&plan, dir, path);
    if kit.problem.is_some() {
        assert!(!plan.can_run());
        let files = kit.files.iter().map(|i| &dir.0.files[*i].name);
        let moved = |name: &String| plan.moves.iter().any(|m| m.old == *name);
        assert!(!files.clone().any(moved), "{:?}", plan.moves);
    }
    kit.problem.clone()
}

fn taken_by(name: &str) -> Problem {
    Problem::Taken(name.to_owned())
}

#[test]
fn a_kit_is_a_photo_with_the_files_of_its_name() {
    let mut dir = Dir::new();
    dir.media("a/P1.RW2", NOON);
    dir.media("a/P1.JPG", NOON);
    dir.file("a/P1.xmp");
    dir.file("a/P1.JPG.xmp");
    dir.file("a/p1.rw2.XMP");
    dir.file("a/P1.JPG.pp3");
    dir.file("a/P1.JPG.out.pp3");
    dir.file("a/P1.pp3");
    dir.media("a/IMG_1.MOV", NOON);
    dir.media("a/IMG_1.HEIC", NOON);
    dir.media("b/P1.JPG", NOON);
    dir.file("b/P2.xmp");
    dir.file("P1.xmp");
    let plan = dir.plan("{folder}_{camera|lower}_{num}{ext|lower}");
    assert_eq!(
        moves(&plan),
        [
            "a/IMG_1.HEIC -> a_dc-s5m2_1.heic",
            "a/IMG_1.MOV -> a_dc-s5m2_1.mov",
            "a/P1.JPG -> a_dc-s5m2_1-1.jpg",
            "a/P1.JPG.pp3 -> a_dc-s5m2_1-1.jpg.pp3",
            "a/P1.JPG.xmp -> a_dc-s5m2_1-1.jpg.xmp",
            "a/P1.RW2 -> a_dc-s5m2_1-1.rw2",
            "a/P1.pp3 -> a_dc-s5m2_1-1.pp3",
            "a/P1.xmp -> a_dc-s5m2_1-1.xmp",
            "a/p1.rw2.XMP -> a_dc-s5m2_1-1.rw2.xmp",
            "b/P1.JPG -> b_dc-s5m2_1.jpg",
        ]
    );
    // With two more extensions, and of no photo: P1.JPG.out.pp3, b/P2.xmp
    // and P1.xmp go with nothing.
    assert_eq!(plan.left_out, 3);
    assert_eq!(plan.kits.len(), 3);
    let names = |path: &str| {
        let files = &kit(&plan, &dir, path).files;
        (files.iter())
            .map(|i| dir.0.files[*i].name.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(names("a/IMG_1.HEIC"), ["IMG_1.HEIC", "IMG_1.MOV"]);
    assert_eq!(names("a/P1.JPG")[..2], ["P1.JPG", "P1.RW2"]);
    assert_eq!(
        plan.moves
            .iter()
            .filter(|m| m.old.starts_with("IMG"))
            .count(),
        2
    );
    let m = plan.moves.iter().find(|m| m.old == "P1.RW2").unwrap();
    assert_eq!((m.size, m.mtime_ns, m.inode), (1000, 5, 100));
}

/// Any file of the whole name of a photo with one more extension goes with
/// it (D60), and one that is in the way of it keeps the kit where it is.
#[test]
fn a_file_of_the_whole_name_of_a_photo_goes_with_it() {
    let mut dir = Dir::new();
    dir.media("P1.JPG", NOON);
    dir.media("P1.RW2", NOON);
    dir.file("P1.RW2.dop");
    dir.file("P1.JPG.pp3");
    dir.file("p1.jpg.ON1");
    assert_eq!(
        dir.renamed("x"),
        [
            "P1.JPG -> x.JPG",
            "P1.JPG.pp3 -> x.JPG.pp3",
            "P1.RW2 -> x.RW2",
            "P1.RW2.dop -> x.RW2.dop",
            "p1.jpg.ON1 -> x.JPG.ON1",
        ]
    );
    // Its new name is that of a file that stays.
    dir.other("", "x.RW2.dop");
    let plan = dir.plan("x");
    assert_eq!(
        kit(&plan, &dir, "P1.JPG").problem,
        Some(taken_by("x.RW2.dop"))
    );
    assert!(plan.moves.is_empty() && !plan.can_run());
    // Even where the kit has no such file: it would be one of it.
    let mut dir = Dir::new();
    dir.media("P2.JPG", NOON);
    dir.file("x.JPG.pp3");
    assert_eq!(problem(&dir, "x", "P2.JPG"), Some(taken_by("x.JPG.pp3")));
    assert_eq!(problem(&dir, "y", "P2.JPG"), None);
}

#[test]
fn the_main_file_gives_the_date_and_the_rest_follows() {
    let mut dir = Dir::new();
    dir.media("P1.RW2", "2020:01:01 00:00:00");
    dir.media("P1.JPG", NOON);
    dir.media("P1.MP4", "2021:01:01 00:00:00");
    assert_eq!(
        dir.renamed("{date}_{type}{ext}"),
        [
            "P1.JPG -> 2026-03-05_Photos.JPG",
            "P1.MP4 -> 2026-03-05_Photos.MP4",
            "P1.RW2 -> 2026-03-05_Photos.RW2",
        ]
    );
    let mut dir = Dir::new();
    dir.media("P2.MP4", "2021:01:01 00:00:00");
    dir.media("P2.RW2", NOON);
    assert_eq!(dir.renamed("{date}").len(), 2);
    assert_eq!(dir.plan("{date}").moves[0].new, "2026-03-05.RW2");
    let mut dir = Dir::new();
    dir.media("P3.MP4", NOON);
    assert_eq!(
        dir.renamed("{type}_{folder}"),
        ["P3.MP4 -> Videos_Pictures.MP4"]
    );
}

#[test]
fn files_of_one_name_in_other_letters_are_one_kit_unless_they_are_of_one_kind() {
    let mut dir = Dir::new();
    dir.media("img.jpg", NOON);
    dir.media("IMG.RW2", NOON);
    dir.file("Img.xmp");
    assert_eq!(
        dir.renamed("x"),
        ["IMG.RW2 -> x.RW2", "Img.xmp -> x.xmp", "img.jpg -> x.jpg"]
    );
    let mut dir = Dir::new();
    dir.media("IMG.JPG", NOON);
    dir.media("img.jpg", NOON);
    dir.media("img.RW2", NOON);
    dir.file("img.xmp");
    dir.file("IMG.xmp");
    dir.file("IMG.JPG.xmp");
    assert_eq!(
        dir.renamed("x"),
        [
            "IMG.JPG -> x.JPG",
            "IMG.JPG.xmp -> x.JPG.xmp",
            "IMG.xmp -> x.xmp",
            "img.RW2 -> x-1.RW2",
            "img.jpg -> x-1.jpg",
            "img.xmp -> x-1.xmp",
        ]
    );
}

#[test]
fn the_numbers_go_by_date_then_the_fraction_then_the_old_name() {
    let mut dir = Dir::new();
    let late = taken(NOON, Some("900"), DateSource::Exif);
    let early = taken(NOON, Some("05"), DateSource::Exif);
    dir.media("a.JPG", NOON).taken = late;
    dir.media("b.JPG", "").taken = None;
    dir.media("c.JPG", NOON).taken = early;
    dir.media("e.JPG", "2026:03:05 11:59:59");
    dir.media("d.JPG", "2026:03:05 11:59:59");
    assert_eq!(
        dir.renamed("{counter}"),
        [
            "a.JPG -> 0004.JPG",
            "b.JPG -> 0005.JPG",
            "c.JPG -> 0003.JPG",
            "d.JPG -> 0001.JPG",
            "e.JPG -> 0002.JPG",
        ]
    );
}

#[test]
fn the_counter_starts_where_it_is_asked_to() {
    let mut dir = Dir::new();
    dir.media("a/1.JPG", "2026:03:05 10:00:00");
    dir.media("b/2.JPG", "2026:03:05 11:00:00");
    dir.media("a/3.JPG", "2026:03:06 10:00:00").selected = false;
    dir.media("a/4.JPG", "2026:03:06 11:00:00");
    dir.media("b/5.JPG", "2026:03:06 12:00:00");
    let numbers = |count, start, step, digits| {
        let mut asked = asked("{counter} {date}");
        asked.counter = Counter {
            count,
            start,
            step,
            digits,
            grow: false,
        };
        let plan = plan(&dir.0, &asked);
        let names: Vec<&str> = ["a/1.JPG", "b/2.JPG", "a/4.JPG", "b/5.JPG"]
            .iter()
            .map(|path| kit(&plan, &dir, path).names[0].split(' ').next().unwrap())
            .collect();
        (names.join(" "), plan.numbers)
    };
    assert_eq!(
        numbers(Count::On, 42, 1, 4),
        ("0042 0043 0044 0045".into(), Some((42, 46)))
    );
    assert_eq!(
        numbers(Count::On, 7, 10, 1),
        ("7 17 27 37".into(), Some((7, 38)))
    );
    assert_eq!(
        numbers(Count::InFolder, 1, 1, 2),
        ("01 01 02 02".into(), None)
    );
    assert_eq!(
        numbers(Count::InDay, 5, 5, 3),
        ("005 010 005 010".into(), None)
    );
    // Without {counter} no number of the imports is used up.
    let mut without = asked("{name}");
    without.counter.count = Count::On;
    assert_eq!(plan(&dir.0, &without).numbers, None);
}

#[test]
fn the_digits_grow_where_the_numbers_of_a_folder_need_them() {
    let mut dir = Dir::new();
    for n in 0..12 {
        dir.media(&format!("a/P{n:02}.JPG"), NOON);
    }
    dir.media("b/P00.JPG", NOON);
    let mut asked = asked("n{counter}");
    asked.counter.digits = 1;
    let plain = plan(&dir.0, &asked);
    assert_eq!(kit(&plain, &dir, "a/P00.JPG").names, ["n1.JPG"]);
    asked.counter.grow = true;
    let grown = plan(&dir.0, &asked);
    assert_eq!(kit(&grown, &dir, "a/P00.JPG").names, ["n01.JPG"]);
    assert_eq!(kit(&grown, &dir, "a/P11.JPG").names, ["n12.JPG"]);
    assert_eq!(kit(&grown, &dir, "b/P00.JPG").names, ["n1.JPG"]);
}

/// As MLT sorts the pictures of a slide show: by the bytes of their names.
#[test]
fn the_names_of_a_slide_show_sort_as_the_photos_were_taken() {
    let mut dir = Dir::new();
    let mut taken_at: Vec<(String, String)> = Vec::new();
    for n in 0..40u32 {
        // Two cameras, four photos in every second of them.
        let time = format!("2026:03:05 12:00:{:02}", n / 8);
        let path = if n % 2 == 0 {
            format!("P10{:05}.JPG", 99_980 + n)
        } else {
            format!("IMG_{:04}.jpg", 9999 - n)
        };
        dir.media(&path, &time);
        taken_at.push((time, path));
    }
    taken_at.sort();
    let mut asked = asked("{YYYY}-{MM}-{DD}_{HH}{mm}{ss}_{counter}{ext|lower}");
    asked.counter.digits = 1;
    asked.counter.grow = true;
    let plan = plan(&dir.0, &asked);
    let by_name: Vec<&str> = {
        let mut moves: Vec<&Move> = plan.moves.iter().collect();
        moves.sort_by(|a, b| a.new.as_bytes().cmp(b.new.as_bytes()));
        moves.iter().map(|m| m.old.as_str()).collect()
    };
    let by_date: Vec<&str> = taken_at.iter().map(|(_, path)| path.as_str()).collect();
    assert_eq!(by_name, by_date);
    assert!(plan.moves.iter().all(|m| m.new.ends_with(".jpg")));
}

/// The clock of one camera is corrected (D79): its photos go among those
/// and videos of the other as they were taken, and say so. A video that
/// names no camera stays (D81), and so does the date of a file.
#[test]
fn the_photos_of_a_corrected_clock_go_among_the_others() {
    let mut dir = Dir::new();
    dir.media("L1.JPG", "2026:03:05 23:58:00");
    dir.media("L1.RW2", "2026:03:05 23:58:00");
    dir.media("L2.JPG", "2026:03:05 23:59:30");
    dir.media("I1.HEIC", "2026:03:05 23:59:00").camera = "iPhone 15".to_owned();
    let video = dir.media("V1.MP4", "2026:03:05 23:59:00");
    video.taken.as_mut().unwrap().source = DateSource::Video;
    video.camera = String::new();
    let video = dir.media("V2.MP4", "2026:03:05 23:58:10");
    video.taken.as_mut().unwrap().source = DateSource::Video;
    let copied = dir.media("M1.JPG", "2026:03:05 23:59:00");
    copied.taken.as_mut().unwrap().source = DateSource::Modified;
    let pattern = "{date}_{counter}{ext|lower}";
    let by = |dir: &Dir, seconds| {
        let shifts = Shifts::new([("DC-S5M2".to_owned(), seconds)]);
        let mut files = dir.0.clone();
        files.correct_clocks(&shifts);
        let mut asked = asked(pattern);
        asked.counter.count = Count::InDay;
        plan(&files, &asked)
    };
    assert_eq!(
        moves(&by(&dir, 90)),
        [
            "I1.HEIC -> 2026-03-05_0001.heic",
            "L1.JPG -> 2026-03-05_0004.jpg",
            "L1.RW2 -> 2026-03-05_0004.rw2",
            "L2.JPG -> 2026-03-06_0001.jpg",
            "M1.JPG -> 2026-03-05_0002.jpg",
            "V1.MP4 -> 2026-03-05_0003.mp4",
            "V2.MP4 -> 2026-03-05_0005.mp4",
        ]
    );
    let shifted = |plan: &Plan| -> Vec<String> {
        let kits = plan
            .kits
            .iter()
            .filter(|k| k.notes.contains(&Note::Shifted));
        let mut names: Vec<String> = kits.map(|k| dir.0.files[k.files[0]].name.clone()).collect();
        names.sort();
        names
    };
    assert_eq!(shifted(&by(&dir, 90)), ["L1.JPG", "L2.JPG", "V2.MP4"]);
    assert!(shifted(&by(&dir, 0)).is_empty());
    assert_eq!(moves(&by(&dir, 0))[0], "I1.HEIC -> 2026-03-05_0003.heic");
}

#[test]
fn only_those_selected_with_one_name_get_a_suffix() {
    let mut dir = Dir::new();
    dir.media("b.JPG", NOON);
    dir.media("a.JPG", NOON);
    dir.media("a.RW2", NOON);
    dir.media("c.JPG", NOON);
    dir.media("sub/d.JPG", NOON);
    let plan = dir.plan("{date}");
    assert_eq!(
        moves(&plan),
        [
            "a.JPG -> 2026-03-05.JPG",
            "a.RW2 -> 2026-03-05.RW2",
            "b.JPG -> 2026-03-05-1.JPG",
            "c.JPG -> 2026-03-05-2.JPG",
            "sub/d.JPG -> 2026-03-05.JPG",
        ]
    );
    assert_eq!(kit(&plan, &dir, "a.JPG").notes, []);
    assert_eq!(kit(&plan, &dir, "c.JPG").notes, [Note::Suffix(2)]);
    assert!(plan.can_run() && !plan.two_phases);

    // One that stays has the name: it is said, not avoided.
    dir.media("2026-03-05.JPG", NOON).selected = false;
    assert_eq!(
        problem(&dir, "{date}", "a.JPG"),
        Some(taken_by("2026-03-05.JPG"))
    );
}

/// Two kits of one name would be one kit from then on.
#[test]
fn kits_with_other_extensions_do_not_become_one() {
    let mut dir = Dir::new();
    dir.media("a.JPG", NOON);
    dir.media("b.RW2", NOON);
    dir.media("c.MP4", NOON);
    assert_eq!(
        dir.renamed("{date}"),
        [
            "a.JPG -> 2026-03-05.JPG",
            "b.RW2 -> 2026-03-05-1.RW2",
            "c.MP4 -> 2026-03-05-2.MP4",
        ]
    );
    for stays in [
        "2026-03-05.mp4",
        "2026-03-05.xmp",
        "2026-03-05.JPG.xmp",
        "2026-03-05.txt",
    ] {
        let mut dir = Dir::new();
        dir.media("a.JPG", NOON);
        if stays.ends_with("mp4") {
            dir.media(stays, NOON).selected = false;
        } else {
            dir.file(stays);
        }
        assert_eq!(
            problem(&dir, "{date}", "a.JPG"),
            Some(taken_by(stays)),
            "{stays}"
        );
    }
    // Only as whole names: a folder goes with no photo.
    let mut dir = Dir::new();
    dir.media("a.JPG", NOON);
    dir.other("", "2026-03-05");
    dir.other("sub", "2026-03-05.JPG");
    assert_eq!(dir.renamed("{date}"), ["a.JPG -> 2026-03-05.JPG"]);
    dir.other("", "2026-03-05.JPG");
    assert_eq!(
        problem(&dir, "{date}", "a.JPG"),
        Some(taken_by("2026-03-05.JPG"))
    );
}

#[test]
fn what_has_its_name_already_keeps_it() {
    let mut dir = Dir::new();
    dir.media("2026-03-05.JPG", "2026:03:05 18:00:00");
    dir.media("a.JPG", "2026:03:05 10:00:00");
    for n in 1..=12 {
        dir.media(&format!("2026-03-05-{n}.JPG"), NOON);
    }
    let plan = dir.plan("{date}");
    assert_eq!(moves(&plan), ["a.JPG -> 2026-03-05-13.JPG"]);
    for path in ["2026-03-05.JPG", "2026-03-05-12.JPG"] {
        assert_eq!(kit(&plan, &dir, path).notes, [Note::Unchanged], "{path}");
    }
    // A suffix that nothing calls for goes.
    let mut dir = Dir::new();
    dir.media("2026-03-05-7.JPG", NOON);
    assert_eq!(
        dir.renamed("{date}"),
        ["2026-03-05-7.JPG -> 2026-03-05.JPG"]
    );
    let mut dir = Dir::new();
    dir.media("a.JPG", NOON);
    let plan = dir.plan("{name}{ext}");
    assert!(plan.moves.is_empty() && plan.problems() == 0 && !plan.can_run());
}

#[test]
fn a_kit_with_a_problem_keeps_all_of_its_names() {
    let mut dir = Dir::new();
    dir.media("a.JPG", NOON);
    dir.media("a.RW2", NOON);
    dir.file("a.xmp");
    dir.media("b.JPG", "2026:03:06 12:00:00");
    dir.other("", "2026-03-05.RW2");
    assert_eq!(
        problem(&dir, "{date}", "a.JPG"),
        Some(taken_by("2026-03-05.RW2"))
    );
    assert_eq!(dir.renamed("{date}"), ["b.JPG -> 2026-03-06.JPG"]);

    // Two of its own files with one name.
    let mut dir = Dir::new();
    dir.media("a.JPG", NOON);
    dir.file("a.xmp");
    dir.file("a.XMP");
    assert_eq!(
        problem(&dir, "x{ext|lower}", "a.JPG"),
        Some(taken_by("x.xmp"))
    );
    assert_eq!(problem(&dir, "x{ext}", "a.JPG"), None);
    dir.0.ignore_case.insert(PathBuf::new());
    assert!(problem(&dir, "x{ext}", "a.JPG").is_some());
}

#[test]
fn letters_count_where_the_file_system_tells_them_apart() {
    let mut dir = Dir::new();
    dir.media("a.JPG", NOON);
    dir.other("", "X.JPG");
    assert_eq!(dir.renamed("x"), ["a.JPG -> x.JPG"]);
    dir.0.ignore_case.insert(PathBuf::new());
    assert_eq!(problem(&dir, "x", "a.JPG"), Some(taken_by("x.JPG")));
    // In the folder it is of.
    dir.0.ignore_case = BTreeSet::from([PathBuf::from("sub")]);
    assert_eq!(dir.renamed("x"), ["a.JPG -> x.JPG"]);

    // Only the letters of one file.
    let mut dir = Dir::new();
    dir.media("IMG.JPG", NOON);
    let plan = dir.plan("{name|lower}{ext|lower}");
    assert_eq!(moves(&plan), ["IMG.JPG -> img.jpg"]);
    assert!(!plan.two_phases);
    dir.0.ignore_case.insert(PathBuf::new());
    let plan = dir.plan("{name|lower}{ext|lower}");
    assert_eq!(moves(&plan), ["IMG.JPG -> img.jpg"]);
    assert!(plan.two_phases && plan.can_run());
}

#[test]
fn names_that_others_leave_take_two_phases() {
    let mut dir = Dir::new();
    dir.media("a.JPG", "2026:03:05 10:00:00").session = "b".to_owned();
    dir.media("b.JPG", "2026:03:05 11:00:00").session = "a".to_owned();
    let plan = dir.plan("{session}");
    assert_eq!(moves(&plan), ["a.JPG -> b.JPG", "b.JPG -> a.JPG"]);
    assert!(plan.two_phases && plan.can_run());
    // A chain, and the same names in another folder are no chain.
    let mut dir = Dir::new();
    dir.media("a.JPG", NOON).session = "b".to_owned();
    dir.media("b.JPG", NOON).session = "c".to_owned();
    assert!(dir.plan("{session}").two_phases);
    let mut dir = Dir::new();
    dir.media("a.JPG", NOON).session = "b".to_owned();
    dir.media("sub/b.JPG", NOON).session = "c".to_owned();
    assert!(!dir.plan("{session}").two_phases);
    // Only those that leave theirs.
    let mut dir = Dir::new();
    dir.media("a.JPG", NOON).session = "b".to_owned();
    dir.media("b.JPG", NOON).session = "c".to_owned();
    dir.0.files[1].media.as_mut().unwrap().selected = false;
    assert_eq!(problem(&dir, "{session}", "a.JPG"), Some(taken_by("b.JPG")));
}

#[test]
fn a_photo_without_a_date_is_told_where_the_pattern_needs_one() {
    let mut dir = Dir::new();
    dir.media("a.JPG", "").taken = None;
    assert_eq!(problem(&dir, "{date}", "a.JPG"), Some(Problem::NoDate));
    assert_eq!(problem(&dir, "{date|default:x}", "a.JPG"), None);
    assert_eq!(problem(&dir, "{camera}", "a.JPG"), None);
    dir.0.files[0].media.as_mut().unwrap().selected = false;
    assert_eq!(problem(&dir, "{date}", "a.JPG"), None);

    let mut dir = Dir::new();
    dir.media("a.JPG", "").taken = taken(NOON, None, DateSource::Modified);
    let plan = dir.plan("{date}");
    assert_eq!(kit(&plan, &dir, "a.JPG").notes, [Note::DateOfFile]);
    assert!(plan.can_run());
}

#[test]
fn a_name_that_cannot_be_is_told() {
    let mut dir = Dir::new();
    dir.media("a.JPG", NOON).session = String::new();
    dir.file("a.JPG.xmp");
    let bad = Some(Problem::BadName);
    for pattern in ["{session}", "...{ext}", ".a", "{session}{ext}"] {
        assert_eq!(problem(&dir, pattern, "a.JPG"), bad, "{pattern}");
    }
    // Spaces alone are no name either.
    dir.0.files[0].media.as_mut().unwrap().session = "  ".to_owned();
    assert_eq!(problem(&dir, "{session}", "a.JPG"), bad);
    dir.0.files[0].media.as_mut().unwrap().session = String::new();
    // 255 bytes with those of the sidecar.
    let long = |n: usize| format!("{}{{ext}}", "x".repeat(n));
    assert_eq!(problem(&dir, &long(247), "a.JPG"), None);
    assert_eq!(problem(&dir, &long(248), "a.JPG"), bad);
    assert_eq!(problem(&dir, &"ż".repeat(124), "a.JPG"), bad);
    // What no file system takes is replaced, as in an import.
    assert_eq!(
        dir.renamed("a:b/c?<{session}>"),
        ["a.JPG -> c__.JPG", "a.JPG.xmp -> c__.JPG.xmp",].map(|s| s.replace("c__", "c___"))
    );
    // A suffix can make it too long.
    dir.media("b.JPG", NOON);
    assert_eq!(problem(&dir, &long(250), "b.JPG"), None);
    let mut dir = Dir::new();
    dir.media("a.JPG", NOON);
    dir.media("b.JPG", NOON);
    assert_eq!(problem(&dir, &long(250), "a.JPG"), None);
    assert_eq!(problem(&dir, &long(250), "b.JPG"), bad);
}

#[test]
fn the_name_on_the_card_comes_back_from_the_log() {
    let mut dir = Dir::new();
    dir.media("2026-03-05.jpg", NOON).original = Some("P1021394.JPG".to_owned());
    dir.media("2026-03-05.RW2", NOON).original = Some("P1021394.RW2".to_owned());
    dir.file("2026-03-05.jpg.xmp");
    dir.media("new.JPG", NOON);
    let mut asked = asked("{date}");
    asked.naming = Naming::Original;
    let given = plan(&dir.0, &asked);
    assert_eq!(
        moves(&given),
        [
            "2026-03-05.RW2 -> P1021394.RW2",
            "2026-03-05.jpg -> P1021394.JPG",
            "2026-03-05.jpg.xmp -> P1021394.JPG.xmp",
        ]
    );
    assert_eq!(kit(&given, &dir, "new.JPG").notes, [Note::NotInLog]);
    assert!(given.can_run());
    // Its name stays its own.
    dir.0.files[0].media.as_mut().unwrap().original = Some("new.JPG".to_owned());
    let given = plan(&dir.0, &asked);
    let problem = kit(&given, &dir, "2026-03-05.jpg").problem.clone();
    assert_eq!(problem, Some(taken_by("new.JPG")));
    // Of another file of the kit; not another extension than the file has.
    let mut dir = Dir::new();
    dir.media("a.heic", NOON);
    dir.media("a.RW2", NOON).original = Some("P1.rw2".to_owned());
    assert_eq!(
        moves(&plan(&dir.0, &asked)),
        ["a.RW2 -> P1.rw2", "a.heic -> P1.heic"]
    );
    dir.0.files[1].media.as_mut().unwrap().original = Some("P1.CR3".to_owned());
    assert_eq!(
        moves(&plan(&dir.0, &asked)),
        ["a.RW2 -> P1.RW2", "a.heic -> P1.heic"]
    );
}

#[test]
fn find_and_replace_comes_last_and_leaves_the_extension() {
    let mut dir = Dir::new();
    dir.media("IMG_JPG.JPG", NOON);
    let mut asked = asked("{name}_{date}{ext|lower}");
    asked.replace = Replace::new("JPG", "x", false).unwrap();
    assert_eq!(
        moves(&plan(&dir.0, &asked)),
        ["IMG_JPG.JPG -> IMG_x_2026-03-05.jpg"]
    );
    asked.replace = Replace::new(r"^.*_(\d+)-(\d+)-(\d+)$", "$3/$2", true).unwrap();
    assert_eq!(moves(&plan(&dir.0, &asked)), ["IMG_JPG.JPG -> 05_03.jpg"]);
    asked.replace = Replace::new(".*", "", true).unwrap();
    assert_eq!(plan(&dir.0, &asked).kits[0].problem, Some(Problem::BadName));
}

/// Where folders are arranged too, a kit goes to the folders of the
/// pattern, which may hold a name already, and two of one name there.
#[test]
fn files_go_to_the_folders_of_the_pattern_where_they_are_arranged() {
    let mut dir = Dir::new();
    dir.media("P1.JPG", NOON);
    dir.media("P1.RW2", NOON);
    dir.file("P1.xmp");
    dir.media("a/P2.JPG", NOON);
    dir.media("b/P3.JPG", "2025:01:01 12:00:00");
    let organized = |dir: &Dir, pattern: &str| {
        let mut asked = asked(pattern);
        asked.organize = true;
        plan(&dir.0, &asked)
    };
    let plan = organized(&dir, "{YYYY}/x");
    let moved: Vec<String> = (plan.moves.iter())
        .map(|m| {
            format!(
                "{} -> {}",
                m.folder.join(&m.old).display(),
                m.new_folder.join(&m.new).display()
            )
        })
        .collect();
    let mut moved = moved;
    moved.sort();
    assert_eq!(
        moved,
        [
            "P1.JPG -> 2026/x.JPG",
            "P1.RW2 -> 2026/x.RW2",
            "P1.xmp -> 2026/x.xmp",
            "a/P2.JPG -> 2026/x-1.JPG",
            "b/P3.JPG -> 2025/x.JPG",
        ]
    );
    assert!(plan.can_run() && !plan.two_phases);
    // Its name, but in another folder.
    let plan = organized(&dir, "{YYYY}/{name}");
    assert_eq!(kit(&plan, &dir, "a/P2.JPG").notes, []);
    assert_eq!(kit(&plan, &dir, "a/P2.JPG").new_folder, Path::new("2026"));
    // Without arranging, the folders of the pattern are left out.
    let plain = dir.plan("{YYYY}/x");
    assert!(plain.moves.iter().all(|m| m.new_folder == m.folder));
    // A name that is there in a folder that stays as it is.
    dir.other("2026", "x.JPG");
    let plan = organized(&dir, "{YYYY}/x");
    assert_eq!(kit(&plan, &dir, "P1.JPG").problem, Some(taken_by("x.JPG")));
    // No hidden folder, and the name of a file that stays where it is.
    let mut dir = Dir::new();
    dir.media("P1.JPG", NOON).session = ".hidden".to_owned();
    let plan = organized(&dir, "{session}/x");
    assert_eq!(kit(&plan, &dir, "P1.JPG").problem, Some(Problem::BadName));
    dir.0.files[0].media.as_mut().unwrap().session = "..".to_owned();
    let plan = organized(&dir, "{session}/x");
    assert_eq!(moves(&plan), ["P1.JPG -> x.JPG"]);
    assert_eq!(plan.kits[0].new_folder, Path::new(""));
}

/// Files that swap their folders take two phases; a kit that is already in
/// its folder with its name stays.
#[test]
fn files_that_swap_folders_take_two_phases() {
    let mut dir = Dir::new();
    dir.media("a/x.JPG", NOON).session = "b".to_owned();
    dir.media("b/x.JPG", NOON).session = "a".to_owned();
    dir.media("c/x.JPG", NOON).session = "c".to_owned();
    let organized = |dir: &Dir, pattern: &str| {
        let mut asked = asked(pattern);
        asked.organize = true;
        plan(&dir.0, &asked)
    };
    let swapped = organized(&dir, "{session}/x");
    assert!(swapped.two_phases && swapped.can_run());
    assert_eq!(swapped.moves.len(), 2);
    assert_eq!(kit(&swapped, &dir, "c/x.JPG").notes, [Note::Unchanged]);
    // The name of a file that leaves, in the folder it leaves.
    let mut dir = Dir::new();
    dir.media("a/x.JPG", NOON).session = "b".to_owned();
    dir.media("a/y.JPG", NOON).session = "c".to_owned();
    let apart = organized(&dir, "{session}/y");
    assert_eq!(apart.moves.len(), 2);
    assert!(!apart.two_phases);
}

/// Whatever is asked of whatever files: no name is given twice, none that
/// stays is taken, a kit is renamed whole or not at all, and asking again
/// for the same changes nothing.
#[test]
fn any_plan_keeps_every_file() {
    let mut seed = 20_261_201_u64;
    let mut next = |below: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) as usize) % below
    };
    let patterns = [
        "{session}",
        "{date}_{session}",
        "{session|lower}{ext|lower}",
        "{name}",
        "{ss}",
    ];
    let stems = ["a", "A", "b", "b-1", "2026-03-05", "a-1", "a-2", "b.c", "x"];
    let exts = ["JPG", "jpg", "RW2", "MOV", "xmp", "JPG.xmp", "pp3"];
    let mut ran = 0;
    for _ in 0..4000 {
        let mut dir = Dir::new();
        let ignores = next(2) == 0;
        if ignores {
            dir.0.ignore_case.insert(PathBuf::new());
        }
        let mut seen = HashSet::new();
        for _ in 0..1 + next(12) {
            let name = format!("{}.{}", stems[next(stems.len())], exts[next(exts.len())]);
            if !seen.insert(key(&name, ignores)) {
                continue;
            }
            if name.ends_with("xmp") || name.ends_with("pp3") {
                dir.file(&name);
            } else {
                let media = dir.media(&name, &format!("2026:03:05 12:00:0{}", next(3)));
                media.session = stems[next(stems.len())].to_owned();
                media.selected = next(5) > 0;
            }
        }
        let pattern = patterns[next(patterns.len())];
        let plan = dir.plan(pattern);
        let what = || format!("{pattern} {ignores} {:#?}", plan.kits);
        // A kit is renamed whole or not at all, and every file is in one.
        let mut of_kits: Vec<usize> = plan.kits.iter().flat_map(|k| k.files.clone()).collect();
        of_kits.sort_unstable();
        assert_eq!(
            of_kits.len() + plan.left_out,
            dir.0.files.len(),
            "{}",
            what()
        );
        of_kits.dedup();
        assert_eq!(
            of_kits.len() + plan.left_out,
            dir.0.files.len(),
            "{}",
            what()
        );
        for (k, kit) in plan.kits.iter().enumerate() {
            let changed = (kit.files.iter().zip(&kit.names))
                .filter(|(i, name)| dir.0.files[**i].name != **name)
                .count();
            let moved = plan.moves.iter().filter(|m| m.kit == k).count();
            assert_eq!(
                moved,
                if kit.problem.is_some() { 0 } else { changed },
                "{}",
                what()
            );
            assert!(kit.selected || moved == 0, "{}", what());
        }
        if plan.problems() > 0 {
            continue;
        }
        ran += 1;
        let old_names: HashSet<String> =
            dir.0.files.iter().map(|f| key(&f.name, ignores)).collect();
        for m in &plan.moves {
            let file = dir.0.files.iter_mut().find(|f| f.inode == m.inode).unwrap();
            assert_eq!(file.name, m.old);
            file.name = m.new.clone();
            // A name in between only where it has to be.
            let was_free = !old_names.contains(&key(&m.new, ignores));
            assert!(plan.two_phases || was_free, "{}", what());
        }
        let names: HashSet<String> = dir.0.files.iter().map(|f| key(&f.name, ignores)).collect();
        assert_eq!(names.len(), dir.0.files.len(), "{}", what());
        // The kits are those they were.
        let again = dir.plan(pattern);
        let members = |plan: &Plan| {
            let sorted = |k: &Kit| {
                let mut files = k.files.clone();
                files.sort_unstable();
                files
            };
            let mut kits: Vec<_> = plan.kits.iter().map(sorted).collect();
            kits.sort();
            kits
        };
        assert_eq!(members(&again), members(&plan), "{}", what());
        if again.problems() == 0 {
            assert!(again.moves.is_empty(), "{:?} after {}", again.moves, what());
        }
    }
    assert!(ran > 1000, "{ran}");
}

#[test]
fn a_comment_of_gthumb_goes_with_its_file_after_it() {
    let mut dir = Dir::new();
    dir.media("a/P1.JPG", NOON);
    dir.media("a/P1.RW2", NOON);
    dir.file("a/.comments/P1.JPG.xml");
    dir.file("a/.comments/P1.RW2.xml");
    // Of no file, and no comment: they stay.
    dir.file("a/.comments/P9.JPG.xml");
    dir.file("a/.comments/notes.txt");
    let plan = dir.plan("{folder}_{num}{ext|lower}");
    assert_eq!(
        moves(&plan),
        [
            "a/.comments/P1.JPG.xml -> a_1.jpg.xml",
            "a/.comments/P1.RW2.xml -> a_1.rw2.xml",
            "a/P1.JPG -> a_1.jpg",
            "a/P1.RW2 -> a_1.rw2",
        ]
    );
    // Each after its file, as gThumb takes a comment changed before its
    // file for an old one.
    let at = |name: &str| plan.moves.iter().position(|m| m.old == name).unwrap();
    assert!(at("P1.JPG.xml") > at("P1.JPG") && at("P1.RW2.xml") > at("P1.RW2"));
    let comment = &plan.moves[at("P1.JPG.xml")];
    assert_eq!(comment.folder, Path::new("a/.comments"));
    assert_eq!(comment.new_folder, Path::new("a/.comments"));
    assert_eq!(kit(&plan, &dir, "a/P1.JPG").comments.len(), 2);
}

#[test]
fn a_comment_goes_only_where_its_kit_goes() {
    let mut dir = Dir::new();
    dir.media("a/P1.JPG", NOON);
    dir.file("a/.comments/P1.JPG.xml");
    dir.media("a/P2.JPG", NOON).selected = false;
    dir.file("a/.comments/P2.JPG.xml");
    dir.media("a/P3.JPG", NOON);
    dir.file("a/.comments/P3.JPG.xml");
    // What stays has the name P3 would get.
    dir.file("2026/P3.JPG");
    let mut asked = asked("{YYYY}/{name}");
    asked.organize = true;
    let plan = plan(&dir.0, &asked);
    // P3 cannot go: the plan cannot run, and nothing of it moves.
    assert_eq!(
        kit(&plan, &dir, "a/P3.JPG").problem,
        Some(taken_by("P3.JPG"))
    );
    let moved: Vec<String> = (plan.moves.iter())
        .map(|m| {
            format!(
                "{} -> {}",
                m.folder.join(&m.old).display(),
                m.new_folder.join(&m.new).display()
            )
        })
        .collect();
    assert_eq!(
        moved,
        [
            "a/P1.JPG -> 2026/P1.JPG",
            "a/.comments/P1.JPG.xml -> 2026/.comments/P1.JPG.xml",
        ]
    );
}

/// The folders of the plan, each ignoring case, as on a card of FAT.
fn on_fat() -> BTreeSet<PathBuf> {
    ["", "a", "a/.comments"]
        .into_iter()
        .map(PathBuf::from)
        .collect()
}

#[test]
fn a_folder_that_ignores_case_finds_the_comment_of_a_file_and_its_name_in_use() {
    // The comment of P1.JPG in other letters, as a folder that ignores case
    // finds it.
    let mut dir = Dir::new();
    dir.0.ignore_case = on_fat();
    dir.media("a/P1.JPG", NOON);
    dir.file("a/.comments/P1.jpg.xml");
    let pattern = "{folder}_{num}{ext}";
    assert_eq!(
        moves(&dir.plan(pattern)),
        [
            "a/.comments/P1.jpg.xml -> a_1.JPG.xml",
            "a/P1.JPG -> a_1.JPG"
        ]
    );
    // A comment that stays, at the new name of a comment in other letters.
    let mut dir = Dir::new();
    dir.0.ignore_case = on_fat();
    dir.media("a/P1.JPG", NOON);
    dir.file("a/.comments/P1.JPG.xml");
    dir.file("a/.comments/A_1.jpg.xml");
    assert_eq!(
        problem(&dir, pattern, "a/P1.JPG"),
        Some(taken_by("a_1.JPG.xml"))
    );
}

#[test]
fn a_file_does_not_take_the_comment_left_of_another() {
    // The comment of a photo that is gone, at the new name of one that has
    // none: gThumb would show it as the comment of that photo.
    let mut dir = Dir::new();
    dir.media("a/P1.JPG", NOON);
    dir.file("a/.comments/a_1.jpg.xml");
    let pattern = "{folder}_{num}{ext|lower}";
    assert_eq!(
        problem(&dir, pattern, "a/P1.JPG"),
        Some(taken_by("a_1.jpg.xml"))
    );
    // A photo that keeps its name keeps its comment.
    let mut dir = Dir::new();
    dir.media("a/P1.JPG", NOON);
    dir.file("a/.comments/P1.JPG.xml");
    assert_eq!(problem(&dir, "{name}{ext}", "a/P1.JPG"), None);
}

#[test]
fn a_name_in_use_in_the_comments_stops_the_kit() {
    let mut dir = Dir::new();
    dir.media("a/P1.JPG", NOON);
    dir.file("a/.comments/P1.JPG.xml");
    // The comment of a photo that is gone, at the new name.
    dir.file("a/.comments/a_1.jpg.xml");
    let pattern = "{folder}_{num}{ext|lower}";
    assert_eq!(
        problem(&dir, pattern, "a/P1.JPG"),
        Some(taken_by("a_1.jpg.xml"))
    );
    // Nor is a folder of comments named otherwise one.
    let mut dir = Dir::new();
    dir.media("a/P1.JPG", NOON);
    dir.file("a/.Comments/P1.JPG.xml");
    dir.file("a/comments/P1.JPG.xml");
    assert_eq!(moves(&dir.plan(pattern)), ["a/P1.JPG -> a_1.jpg"]);
}
