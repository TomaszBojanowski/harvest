// SPDX-License-Identifier: GPL-3.0-or-later

//! What the patterns of imports give, for every case of
//! `tests/fixtures/import-patterns.tsv`: a pattern, the file it is for and
//! its path, or why the pattern cannot be used. The tokens and modifiers
//! that imports have from renaming on change nothing of it but what was an
//! error for them: that is as renaming has it.

use super::*;

const TABLE: &str = include_str!("../../tests/fixtures/import-patterns.tsv");

/// The files of the table, by the name of their case.
fn cases() -> Vec<(&'static str, Option<LocalTime>, Fields<'static>)> {
    let time = LocalTime::from_exif("2026:03:05 07:08:09", Some("05"));
    let night = LocalTime::from_exif("1999:12:31 23:59:60", None);
    let normal = Fields {
        time: None,
        session: "Hel",
        camera: "DC-S5M2",
        name: "P1021394",
        ext: ".JPG",
        counter: 42,
        digits: 4,
        kind: "Photos",
        folder: "100_PANA",
        exif: None,
    };
    let long = "Wakacje nad morzem i w górach, dzień pierwszy, rano i po południu, \
                z przystankami w Krakowie, Łodzi, Gdańsku i na Helu, gdzie wiał wiatr, \
                a potem padał deszcz i znów świeciło słońce, aż do samego wieczora, \
                kiedy wróciliśmy do domu zmęczeni i szczęśliwi";
    vec![
        ("normal", time.clone(), normal),
        (
            "bare",
            time.clone(),
            Fields {
                session: "",
                camera: "",
                kind: "",
                ..normal
            },
        ),
        ("undated", None, normal),
        (
            "odd",
            time.clone(),
            Fields {
                session: "Hel: <plaża>?*|\"\\/\tkoniec. . ",
                camera: "../..",
                ..normal
            },
        ),
        (
            "long",
            time.clone(),
            Fields {
                session: long,
                name: long,
                ..normal
            },
        ),
        (
            "many",
            night,
            Fields {
                counter: 1_234_567,
                digits: 2,
                ..normal
            },
        ),
        (
            "digits",
            time.clone(),
            Fields {
                counter: 7,
                digits: 8,
                ..normal
            },
        ),
        (
            "dots",
            time.clone(),
            Fields {
                name: "a.b.c. ",
                ext: ".tar.GZ",
                session: " .. ",
                ..normal
            },
        ),
        (
            "no extension",
            time.clone(),
            Fields {
                ext: "",
                session: "",
                ..normal
            },
        ),
        (
            "unicode",
            time,
            Fields {
                name: "żółw 🐢",
                ext: ".Jpeg",
                session: "Zażółć",
                ..normal
            },
        ),
    ]
}

const PATTERNS: &[&str] = &[
    "{YYYY}/{date}/{name}{ext}",
    "{YYYY}/{date} {session}/{name}{ext}",
    "{YYYY}/{date}/{date}_{counter}{ext}",
    "{YYYY} {YY} {MM} {DD} {HH} {mm} {ss}/{name}{ext}",
    "{date}/{session}/{camera}/{type}/{counter}{ext}",
    "{YYYY}/{camera}/{date} {session}/{name}{ext}",
    "{session}{ext}",
    "{session}/{name}{ext}",
    "{session}/{session}{ext}",
    "{counter}{ext}",
    "{name}{ext}",
    "{ext}",
    "{ext}{name}",
    "{name}{ext}.bak",
    "{name}{ext}{ext}",
    "{date}_{HH}{mm}{ss}_{name}{ext}",
    "{type}//{name}{ext}",
    " {name} {ext}",
    "{name}. {ext}",
    "a:b/{name}{ext}",
    "{date}/{session}-{counter}-{camera}{ext}",
    "{YYYY}-{MM}-{DD}_{HH}{mm}{ss}_{counter}{ext}",
    "ż/{name}{ext}",
    "",
    "  ",
    "/",
    "/{name}{ext}",
    "../{name}{ext}",
    "a/./{name}{ext}",
    "a/ . /{name}{ext}",
    "{date}/",
    "{date}/{name}",
    "{ext}/{name}",
    "{nope}{ext}",
    "{name{ext}",
    "{name",
    "name}{ext}",
    "{}{ext}",
    "{Name}{ext}",
    "{ name }{ext}",
    "{num}{ext}",
    "{w}{ext}",
    "{subsec}{ext}",
    "{folder}/{name}{ext}",
    "{exif:Model}{ext}",
    "{exif:}{ext}",
    "{name}{ext|lower}",
    "{name|upper}{ext}",
    "{name|1:4}{ext}",
    "{session|default:none}{ext}",
    "{name|}{ext}",
    "{|lower}{ext}",
    "{name|lower|upper}{ext}",
    "{name|what}{ext}",
];

const ALBUMS: &[&str] = &[
    "Photos",
    " {session} ",
    "{YYYY}/{date} – {session}",
    "{session}, {YYYY}",
    "{date}",
    "",
    "{name}",
    "{num}",
    "{session|lower}",
    "{where}",
    "{date",
    "}",
];

/// The lines of the table as the engine gives them, with patterns of paths
/// as `parse` reads them.
fn lines(parse: fn(&str) -> Result<Pattern, PatternError>) -> Vec<String> {
    let mut lines = Vec::new();
    for (case, time, fields) in cases() {
        let fields = Fields {
            time: time.as_ref(),
            ..fields
        };
        for pattern in PATTERNS {
            let given = match parse(pattern) {
                Ok(p) => format!(
                    "{:?} session {} counter {}",
                    p.render(&fields),
                    p.uses_session(),
                    p.uses_counter()
                ),
                Err(e) => format!("{e:?}"),
            };
            lines.push(format!("path\t{case}\t{pattern}\t{given}"));
        }
        for album in ALBUMS {
            let given = match (AlbumName::parse(album), &time) {
                (Ok(Some(name)), Some(time)) => format!("{:?}", name.name(time, fields.session)),
                (Ok(name), _) => format!("is one: {}", name.is_some()),
                (Err(e), _) => format!("{e:?}"),
            };
            lines.push(format!("album\t{case}\t{album}\t{given}"));
        }
    }
    lines
}

#[test]
fn the_patterns_of_imports_give_what_they_did() {
    let expected: Vec<&str> = TABLE.lines().filter(|l| !l.starts_with('#')).collect();
    let given = lines(Pattern::parse);
    let of_renaming = lines(Pattern::of_renaming);
    // The tokens and modifiers that only renaming had.
    let new = |line: &str| {
        let Some(name) = line.split("UnknownToken(\"").nth(1) else {
            return false;
        };
        let name = name.trim_end_matches("\")");
        line.starts_with("path\t")
            && (["num", "w", "subsec", "folder"].contains(&name) || name.contains('|'))
    };
    let mut changed = 0;
    for ((given, expected), renamed) in given.iter().zip(&expected).zip(&of_renaming) {
        if new(expected) {
            changed += 1;
            assert_eq!(given, renamed);
        } else {
            assert_eq!(given, expected);
        }
    }
    assert_eq!(given.len(), expected.len());
    assert!(expected.len() > 600, "{}", expected.len());
    // 12 patterns, for each of 10 files.
    assert_eq!(changed, 120);
}
