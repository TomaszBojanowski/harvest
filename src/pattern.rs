// SPDX-License-Identifier: GPL-3.0-or-later

//! The pattern of a path, relative to the destination folder (PLAN.md 4.4):
//! `{YYYY}/{date}/{name}{ext}`. It knows nothing of imports or windows, so
//! that renaming files uses it as well.
//!
//! Whatever a token brings, the result stays inside the destination and is
//! a valid name on every file system (D39): the characters FAT forbids
//! become `_`, and dots and spaces at the end of a name go, as FAT drops
//! them without saying so and the path written down would differ. This
//! holds on every destination, so that a folder can be moved to a card.

#[cfg(test)]
mod import_tests;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::dates::LocalTime;

/// The default pattern.
pub const DEFAULT: &str = "{YYYY}/{date}/{name}{ext}";

/// The patterns to choose from, with the name of each for the window.
pub const PRESETS: [Preset; 3] = [
    Preset {
        id: "date",
        pattern: DEFAULT,
    },
    Preset {
        id: "session",
        pattern: "{YYYY}/{date} {session}/{name}{ext}",
    },
    Preset {
        id: "counter",
        pattern: "{YYYY}/{date}/{date}_{counter}{ext}",
    },
];

/// The longest name of a file or folder, in bytes. File systems allow 255;
/// the rest is room for `.part` and a suffix such as `-12`.
const MAX_NAME: usize = 240;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub id: &'static str,
    pub pattern: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    Year,
    ShortYear,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Date,
    Session,
    Camera,
    Name,
    Ext,
    Counter,
    Type,
}

impl Token {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "YYYY" => Self::Year,
            "YY" => Self::ShortYear,
            "MM" => Self::Month,
            "DD" => Self::Day,
            "HH" => Self::Hour,
            "mm" => Self::Minute,
            "ss" => Self::Second,
            "date" => Self::Date,
            "session" => Self::Session,
            "camera" => Self::Camera,
            "name" => Self::Name,
            "ext" => Self::Ext,
            "counter" => Self::Counter,
            "type" => Self::Type,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Text(String),
    Token(Token),
}

/// Why a pattern cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternError {
    Empty,
    /// `{what}`: no such token.
    UnknownToken(String),
    /// A `{` without its `}`.
    UnclosedBrace,
    /// A `}` without its `{`.
    StrayBrace,
    /// It starts with `/` or has a `..`: the file would land outside the
    /// destination folder.
    OutsideDestination,
    /// It ends with `/`: there is no name of a file.
    NoFileName,
    /// The name of the file has no `{ext}`: a RAW file and its JPEG would
    /// get the same name, and a file an extension that is not its own.
    NoExtension,
    /// The name of an album has a token for files only.
    NotInAlbum,
}

/// What the tokens of a pattern stand for, for one file.
#[derive(Clone, Copy, Debug)]
pub struct Fields<'a> {
    /// When it was taken. Without it, the date tokens are zeros.
    pub time: Option<&'a LocalTime>,
    pub session: &'a str,
    pub camera: &'a str,
    /// The original name, without the extension.
    pub name: &'a str,
    /// The original extension, with its dot: `.JPG`.
    pub ext: &'a str,
    pub counter: u64,
    /// The least number of digits of `{counter}`.
    pub digits: usize,
    /// The name of the kind of file: Photos or Videos.
    pub kind: &'a str,
}

/// A pattern that can be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    /// The parts of the path between the slashes.
    segments: Vec<Vec<Piece>>,
}

impl Pattern {
    pub fn parse(text: &str) -> Result<Self, PatternError> {
        if text.trim().is_empty() {
            return Err(PatternError::Empty);
        }
        if text.starts_with('/') {
            return Err(PatternError::OutsideDestination);
        }
        if text.ends_with('/') {
            return Err(PatternError::NoFileName);
        }
        let mut segments = Vec::new();
        for segment in text.split('/').filter(|s| !s.is_empty()) {
            if matches!(segment.trim_end_matches([' ', '.']), "") {
                return Err(PatternError::OutsideDestination);
            }
            segments.push(pieces(segment)?);
        }
        let has_ext = segments
            .last()
            .is_some_and(|s| s.contains(&Piece::Token(Token::Ext)));
        if !has_ext {
            return Err(PatternError::NoExtension);
        }
        Ok(Self { segments })
    }

    /// The pattern has `{session}`, so a session needs a name (PLAN.md 4.3).
    pub fn uses_session(&self) -> bool {
        self.uses(Token::Session)
    }

    /// The pattern has `{counter}`, so an import reserves numbers.
    pub fn uses_counter(&self) -> bool {
        self.uses(Token::Counter)
    }

    fn uses(&self, token: Token) -> bool {
        self.segments
            .iter()
            .flatten()
            .any(|p| *p == Piece::Token(token))
    }

    /// The path of a file with `fields`, relative to the destination. A
    /// folder whose tokens are all empty is left out.
    pub fn render(&self, fields: &Fields<'_>) -> PathBuf {
        let last = self.segments.len() - 1;
        let mut path = PathBuf::new();
        for (i, segment) in self.segments.iter().enumerate() {
            let text: String = segment.iter().map(|p| piece_text(p, fields)).collect();
            let name = if i == last {
                file_name(&text, fields)
            } else {
                fitted(&clean_name(&text))
            };
            if !name.is_empty() {
                path.push(name);
            }
        }
        path
    }
}

/// The name of an album with `{session}`, `{date}` and `{YYYY}` in it
/// (D52).
#[derive(Clone, Debug)]
pub struct AlbumName(Vec<Piece>);

impl AlbumName {
    /// `None` for a blank text: no album.
    pub fn parse(text: &str) -> Result<Option<Self>, PatternError> {
        let pieces = pieces(text.trim())?;
        for piece in &pieces {
            if let Piece::Token(token) = piece
                && !matches!(token, Token::Session | Token::Date | Token::Year)
            {
                return Err(PatternError::NotInAlbum);
            }
        }
        Ok((!pieces.is_empty()).then_some(Self(pieces)))
    }

    /// The name for a file taken at `time` in a session. Without the name
    /// of the session what is around it goes too, and an album whose name
    /// would be empty is none.
    pub fn name(&self, time: &LocalTime, session: &str) -> Option<String> {
        let fields = Fields {
            time: Some(time),
            session: session.trim(),
            camera: "",
            name: "",
            ext: "",
            counter: 0,
            digits: 0,
            kind: "",
        };
        let name: String = self.0.iter().map(|p| piece_text(p, &fields)).collect();
        let without = fields.session.is_empty() && self.0.contains(&Piece::Token(Token::Session));
        let name = if without {
            name.trim_matches([' ', '-', '–', '—', '_', '·', ',', '/'])
        } else {
            name.trim()
        };
        (!name.is_empty()).then(|| name.to_owned())
    }
}

/// A part of the pattern between two slashes.
fn pieces(segment: &str) -> Result<Vec<Piece>, PatternError> {
    let mut pieces = Vec::new();
    let mut rest = segment;
    while !rest.is_empty() {
        let brace = rest.find(['{', '}']).unwrap_or(rest.len());
        if brace > 0 {
            pieces.push(Piece::Text(rest[..brace].to_owned()));
            rest = &rest[brace..];
            continue;
        }
        if rest.starts_with('}') {
            return Err(PatternError::StrayBrace);
        }
        let end = rest.find('}').ok_or(PatternError::UnclosedBrace)?;
        let name = &rest[1..end];
        if name.contains('{') {
            return Err(PatternError::UnclosedBrace);
        }
        let token =
            Token::from_name(name).ok_or_else(|| PatternError::UnknownToken(name.to_owned()))?;
        pieces.push(Piece::Token(token));
        rest = &rest[end + 1..];
    }
    Ok(pieces)
}

fn piece_text(piece: &Piece, fields: &Fields<'_>) -> String {
    let token = match piece {
        Piece::Text(text) => return text.clone(),
        Piece::Token(token) => *token,
    };
    let time = fields.time;
    let of = |part: fn(&LocalTime) -> u8| format!("{:02}", time.map_or(0, part));
    let year = time.map_or(0, |t| t.year);
    match token {
        Token::Year => format!("{year:04}"),
        Token::ShortYear => format!("{:02}", year.rem_euclid(100)),
        Token::Month => of(|t| t.month),
        Token::Day => of(|t| t.day),
        Token::Hour => of(|t| t.hour),
        Token::Minute => of(|t| t.minute),
        Token::Second => of(|t| t.second),
        Token::Date => format!("{year:04}-{}-{}", of(|t| t.month), of(|t| t.day)),
        Token::Session => fields.session.to_owned(),
        Token::Camera => fields.camera.to_owned(),
        Token::Name => fields.name.to_owned(),
        Token::Ext => fields.ext.to_owned(),
        Token::Counter => format!("{:0width$}", fields.counter, width = fields.digits),
        Token::Type => fields.kind.to_owned(),
    }
}

/// The name of the file. When its tokens leave nothing before the
/// extension, the original name takes their place: `.JPG` would be a hidden
/// file with no name.
fn file_name(text: &str, fields: &Fields<'_>) -> String {
    let cleaned = clean_name(text);
    let ext = clean_name(fields.ext);
    let named = if cleaned.is_empty() || cleaned == ext {
        clean_name(&format!("{}{}", fields.name, fields.ext))
    } else {
        cleaned
    };
    fitted(&named)
}

/// `text` as a name valid on every file system.
pub fn clean_name(text: &str) -> String {
    let replaced: String = text
        .chars()
        .map(|c| if forbidden_on_fat(c) { '_' } else { c })
        .collect();
    replaced.trim_end_matches(['.', ' ']).to_owned()
}

fn forbidden_on_fat(c: char) -> bool {
    c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
}

/// `name` cut to the longest name allowed, keeping its extension.
fn fitted(name: &str) -> String {
    if name.len() <= MAX_NAME {
        return name.to_owned();
    }
    let (stem, ext) = split_ext(name);
    let room = MAX_NAME.saturating_sub(ext.len());
    let mut end = room.min(stem.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    let cut = stem[..end].trim_end_matches(['.', ' ']);
    format!("{cut}{ext}")
}

/// `P1.JPG` as `P1` and `.JPG`. A dot at the start does not begin an
/// extension.
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    }
}

/// `path` with `-n` before its extension: `a/P1.JPG` becomes `a/P1-2.JPG`.
fn with_suffix(path: &Path, n: usize) -> PathBuf {
    if n == 0 {
        return path.to_owned();
    }
    let name = path.file_name().map(|f| f.to_string_lossy().into_owned());
    let name = name.unwrap_or_default();
    let (stem, ext) = split_ext(&name);
    path.with_file_name(format!("{stem}-{n}{ext}"))
}

/// The paths given out so far, so that no two files of an import get the
/// same one. Paths differing only by the case of letters count as the same:
/// FAT and exFAT cannot hold both.
#[derive(Debug, Default)]
pub struct Reserved {
    paths: HashSet<String>,
}

impl Reserved {
    /// Counts `path` as given out.
    pub fn add(&mut self, path: &Path) {
        self.paths.insert(path.to_string_lossy().to_lowercase());
    }

    /// The paths for the files of one shot: `paths`, or all of them with
    /// the first suffix free for all (`-1`, `-2`…), so that a RAW file and
    /// its JPEG keep one name. `blocked` says a path cannot be used for
    /// another reason: a different file is there.
    pub fn reserve(&mut self, paths: &[PathBuf], blocked: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
        let key = |path: &Path| path.to_string_lossy().to_lowercase();
        for n in 0.. {
            let candidates: Vec<PathBuf> = paths.iter().map(|p| with_suffix(p, n)).collect();
            let keys: HashSet<String> = candidates.iter().map(|p| key(p)).collect();
            if keys.len() == candidates.len()
                && keys.is_disjoint(&self.paths)
                && !candidates.iter().any(|p| blocked(p))
            {
                self.paths.extend(keys);
                return candidates;
            }
        }
        unreachable!("a suffix that is free is found")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn time() -> LocalTime {
        LocalTime::from_exif("2026:03:05 07:08:09", None).unwrap()
    }

    fn fields(time: &LocalTime) -> Fields<'_> {
        Fields {
            time: Some(time),
            session: "Hel",
            camera: "DC-S5M2",
            name: "P1021394",
            ext: ".JPG",
            counter: 42,
            digits: 4,
            kind: "Photos",
        }
    }

    fn rendered(pattern: &str, fields: &Fields<'_>) -> String {
        let path = Pattern::parse(pattern).unwrap().render(fields);
        path.to_str().unwrap().to_owned()
    }

    #[test]
    fn every_token_gives_its_value() {
        let time = time();
        let f = fields(&time);
        assert_eq!(
            rendered("{YYYY} {YY} {MM} {DD} {HH} {mm} {ss}/{name}{ext}", &f),
            "2026 26 03 05 07 08 09/P1021394.JPG"
        );
        assert_eq!(
            rendered("{date}/{session}/{camera}/{type}/{counter}{ext}", &f),
            "2026-03-05/Hel/DC-S5M2/Photos/0042.JPG"
        );
        assert_eq!(rendered(DEFAULT, &f), "2026/2026-03-05/P1021394.JPG");
    }

    #[test]
    fn the_counter_has_leading_zeros_and_grows_past_them() {
        let time = time();
        let mut f = fields(&time);
        f.digits = 6;
        assert_eq!(rendered("{counter}{ext}", &f), "000042.JPG");
        f.digits = 2;
        f.counter = 12345;
        assert_eq!(rendered("{counter}{ext}", &f), "12345.JPG");
    }

    #[test]
    fn empty_fields_leave_no_empty_names() {
        let time = time();
        let mut f = fields(&time);
        f.camera = "";
        f.session = "";
        // A folder of an empty token goes; a space left at its end too.
        assert_eq!(
            rendered("{YYYY}/{camera}/{date} {session}/{name}{ext}", &f),
            "2026/2026-03-05/P1021394.JPG"
        );
        // Nothing before the extension: the original name.
        assert_eq!(rendered("{session}{ext}", &f), "P1021394.JPG");
        // No date at all.
        f.time = None;
        assert_eq!(
            rendered("{YYYY}/{date}/{name}{ext}", &f),
            "0000/0000-00-00/P1021394.JPG"
        );
    }

    #[test]
    fn names_are_valid_on_fat_whatever_the_tokens_bring() {
        let time = time();
        let mut f = fields(&time);
        f.session = "Hel: <plaża>?*|\"\\/\tkoniec. . ";
        assert_eq!(
            rendered("{session}/{name}{ext}", &f),
            "Hel_ _plaża________koniec/P1021394.JPG"
        );
        assert_eq!(clean_name("a.b. "), "a.b");
        assert_eq!(clean_name("09∶05"), "09∶05");
    }

    #[test]
    fn no_token_leads_outside_the_destination() {
        let time = time();
        let mut f = fields(&time);
        for session in ["..", "../..", "/etc", " .. "] {
            f.session = session;
            let path = Pattern::parse("{session}/{name}{ext}").unwrap().render(&f);
            assert!(path.is_relative(), "{session}: {path:?}");
            assert!(
                path.components()
                    .all(|c| matches!(c, std::path::Component::Normal(_))),
                "{session}: {path:?}"
            );
        }
    }

    #[test]
    fn a_long_name_is_cut_and_keeps_its_extension() {
        let time = time();
        let mut f = fields(&time);
        let long = "ż".repeat(300);
        f.session = &long;
        let path = Pattern::parse("{session}/{session}{ext}")
            .unwrap()
            .render(&f);
        let parts: Vec<_> = path.iter().map(|p| p.to_str().unwrap()).collect();
        assert!(parts[0].len() <= MAX_NAME);
        assert!(parts[1].len() <= MAX_NAME);
        assert!(parts[1].ends_with("ż.JPG"), "{}", parts[1]);
    }

    #[test]
    fn a_pattern_that_cannot_work_says_why() {
        for (text, error) in [
            ("", PatternError::Empty),
            ("  ", PatternError::Empty),
            ("{nope}{ext}", PatternError::UnknownToken("nope".to_owned())),
            ("{name{ext}", PatternError::UnclosedBrace),
            ("{name", PatternError::UnclosedBrace),
            ("name}{ext}", PatternError::StrayBrace),
            ("/{name}{ext}", PatternError::OutsideDestination),
            ("../{name}{ext}", PatternError::OutsideDestination),
            ("a/./{name}{ext}", PatternError::OutsideDestination),
            ("{date}/", PatternError::NoFileName),
            ("{date}/{name}", PatternError::NoExtension),
            ("{ext}/{name}", PatternError::NoExtension),
        ] {
            assert_eq!(Pattern::parse(text), Err(error), "{text:?}");
        }
    }

    #[test]
    fn the_presets_work_and_say_what_they_need() {
        for preset in PRESETS {
            Pattern::parse(preset.pattern).unwrap();
        }
        let of = |id: &str| {
            let preset = PRESETS.iter().find(|p| p.id == id).unwrap();
            Pattern::parse(preset.pattern).unwrap()
        };
        assert_eq!(PRESETS[0].pattern, DEFAULT);
        assert!(of("session").uses_session() && !of("session").uses_counter());
        assert!(of("counter").uses_counter() && !of("counter").uses_session());
        assert!(!of("date").uses_session() && !of("date").uses_counter());
    }

    fn free(_: &Path) -> bool {
        false
    }

    #[test]
    fn a_path_with_another_file_gets_a_suffix_too() {
        let mut reserved = Reserved::default();
        let pair = [PathBuf::from("a/P1.JPG"), PathBuf::from("a/P1.RW2")];
        let got = reserved.reserve(&pair, |p| p == Path::new("a/P1.RW2"));
        assert_eq!(
            got,
            [PathBuf::from("a/P1-1.JPG"), PathBuf::from("a/P1-1.RW2")]
        );
    }

    #[test]
    fn a_taken_path_gets_the_first_free_suffix() {
        let mut reserved = Reserved::default();
        let one = |name: &str| vec![PathBuf::from(name)];
        assert_eq!(reserved.reserve(&one("a/P1.JPG"), free), one("a/P1.JPG"));
        assert_eq!(reserved.reserve(&one("a/P1.JPG"), free), one("a/P1-1.JPG"));
        assert_eq!(reserved.reserve(&one("a/P1.JPG"), free), one("a/P1-2.JPG"));
        // The same name in another case is the same file on FAT.
        assert_eq!(reserved.reserve(&one("A/p1.jpg"), free), one("A/p1-3.jpg"));
        // Another folder is free.
        assert_eq!(reserved.reserve(&one("b/P1.JPG"), free), one("b/P1.JPG"));
    }

    #[test]
    fn the_name_of_an_album_has_the_day_and_the_session() {
        let time = LocalTime::from_exif("2026:10:25 09:05:12", None).unwrap();
        let name = |text: &str, session: &str| {
            let name = AlbumName::parse(text).unwrap();
            name.and_then(|n| n.name(&time, session))
        };
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(name(" Photos ", ""), some("Photos"));
        assert_eq!(
            name("{YYYY}/{date} – {session}", "Plener"),
            some("2026/2026-10-25 – Plener")
        );
        // Without a session nothing is left hanging around it.
        assert_eq!(name("{date} – {session}", " "), some("2026-10-25"));
        assert_eq!(name("{session}, {YYYY}", ""), some("2026"));
        assert_eq!(name("{session}", ""), None);
        assert_eq!(name("-mine-", ""), some("-mine-"));
        assert_eq!(name("  ", "Plener"), None);
        let wrong = |text: &str| AlbumName::parse(text).unwrap_err();
        assert_eq!(wrong("{counter}"), PatternError::NotInAlbum);
        assert_eq!(
            wrong("{where}"),
            PatternError::UnknownToken("where".to_owned())
        );
        assert_eq!(wrong("{date"), PatternError::UnclosedBrace);
    }

    #[test]
    fn a_pair_keeps_one_name_when_either_file_is_taken() {
        let mut reserved = Reserved::default();
        let pair = [PathBuf::from("a/P1.JPG"), PathBuf::from("a/P1.RW2")];
        // Only the RAW name is taken: the JPEG moves with it.
        reserved.reserve(&[PathBuf::from("a/P1.RW2")], free);
        assert_eq!(
            reserved.reserve(&pair, free),
            [PathBuf::from("a/P1-1.JPG"), PathBuf::from("a/P1-1.RW2")]
        );
    }
}
