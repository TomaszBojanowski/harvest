// SPDX-License-Identifier: GPL-3.0-or-later

//! The pattern of a path, relative to the destination folder (PLAN.md 4.4):
//! `{YYYY}/{date}/{name}{ext}`. It knows nothing of imports or windows:
//! renaming files uses it as well (PLAN.md 4.11, D60). Both have the tokens
//! `{num}`, `{w}`, `{subsec}` and `{folder}`, and modifiers such as
//! `{camera|lower}`; only renaming has `{exif:Key}`, and the name of an
//! album only `{session}`, `{date}` and `{YYYY}`.
//!
//! Whatever a token brings, the result stays inside the destination and is
//! a valid name on every file system (D39): the characters FAT forbids
//! become `_`, and dots and spaces at the end of a name go, as FAT drops
//! them without saying so and the path written down would differ. This
//! holds on every destination, so that a folder can be moved to a card.

#[cfg(test)]
mod import_tests;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::dates::LocalTime;

/// The default pattern.
pub(crate) const DEFAULT: &str = "{YYYY}/{date}/{name}{ext}";

/// The patterns to choose from, with the name of each for the window.
pub(crate) const PRESETS: [Preset; 3] = [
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
pub(crate) struct Preset {
    pub(crate) id: &'static str,
    pub(crate) pattern: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// The number in the original name: `1234` of `P1001234`.
    Number,
    /// The day of the week, 1 to 7 from Monday on.
    Weekday,
    /// The digits of the fraction of a second.
    Subsec,
    /// The name of the folder the file is in.
    Folder,
    /// A field of EXIF, by its key.
    Exif(String),
}

impl Token {
    /// A token of an import.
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

    /// Any token.
    fn of_renaming(name: &str) -> Option<Self> {
        if let Some(key) = name.strip_prefix("exif:") {
            return (!key.is_empty()).then(|| Self::Exif(key.to_owned()));
        }
        Some(match name {
            "num" => Self::Number,
            "w" => Self::Weekday,
            "subsec" => Self::Subsec,
            "folder" => Self::Folder,
            _ => return Self::from_name(name),
        })
    }

    /// It says nothing of a file without a date.
    fn is_of_date(&self) -> bool {
        matches!(
            self,
            Self::Year
                | Self::ShortYear
                | Self::Month
                | Self::Day
                | Self::Hour
                | Self::Minute
                | Self::Second
                | Self::Date
                | Self::Weekday
        )
    }
}

/// What is done to the value of a token, from the left.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Modifier {
    Lower,
    Upper,
    /// The characters from this one to that one, counted from 1.
    Slice(usize, usize),
    /// What stands there when the value is empty.
    Default(String),
}

impl Modifier {
    fn parse(text: &str) -> Result<Self, PatternError> {
        if let Some(default) = text.strip_prefix("default:") {
            return Ok(Self::Default(default.to_owned()));
        }
        if let Some((from, to)) = text.split_once(':') {
            let number = |s: &str| s.parse::<usize>().ok().filter(|n| *n > 0);
            return match (number(from), number(to)) {
                (Some(from), Some(to)) if from <= to => Ok(Self::Slice(from, to)),
                _ => Err(PatternError::BadSlice(text.to_owned())),
            };
        }
        match text {
            "lower" => Ok(Self::Lower),
            "upper" => Ok(Self::Upper),
            _ => Err(PatternError::UnknownModifier(text.to_owned())),
        }
    }

    fn apply(&self, value: String) -> String {
        match self {
            Self::Lower => value.to_lowercase(),
            Self::Upper => value.to_uppercase(),
            Self::Slice(from, to) => value.chars().skip(from - 1).take(to + 1 - from).collect(),
            Self::Default(default) if value.is_empty() => default.clone(),
            Self::Default(_) => value,
        }
    }
}

/// What a pattern is for: which tokens and modifiers it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Use {
    /// The tokens of a file, and no modifier.
    Album,
    Import,
    /// With fields of EXIF too.
    Renaming,
}

/// A token with what is done to its value.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Field {
    token: Token,
    modifiers: Vec<Modifier>,
}

impl Field {
    /// What is between the braces.
    fn parse(text: &str, used: Use) -> Result<Self, PatternError> {
        let unknown = |name: &str| PatternError::UnknownToken(name.to_owned());
        if used == Use::Album {
            return Ok(Self {
                token: Token::from_name(text).ok_or_else(|| unknown(text))?,
                modifiers: Vec::new(),
            });
        }
        let mut parts = text.split('|');
        let name = parts.next().unwrap_or_default();
        let token = Token::of_renaming(name)
            .filter(|token| used == Use::Renaming || !matches!(token, Token::Exif(_)));
        Ok(Self {
            token: token.ok_or_else(|| unknown(name))?,
            modifiers: parts.map(Modifier::parse).collect::<Result<_, _>>()?,
        })
    }

    /// It has a value of its own for a file without one.
    fn has_default(&self) -> bool {
        (self.modifiers.iter()).any(|m| matches!(m, Modifier::Default(_)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Text(String),
    Field(Field),
}

impl Piece {
    fn is(&self, token: &Token) -> bool {
        matches!(self, Self::Field(field) if field.token == *token)
    }

    /// `{ext}`, at most in other letters: nothing of the extension is lost.
    fn is_whole_extension(&self) -> bool {
        let letters = |m: &Modifier| matches!(m, Modifier::Lower | Modifier::Upper);
        matches!(self, Self::Field(field)
            if field.token == Token::Ext && field.modifiers.iter().all(letters))
    }
}

/// Why a pattern cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PatternError {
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
    /// The name of the file has no whole `{ext}`: a RAW file and its JPEG
    /// would get the same name, and a file an extension that is not its own.
    NoExtension,
    /// The name of an album has a token for files only.
    NotInAlbum,
    /// `{name|what}`: no such modifier.
    UnknownModifier(String),
    /// `{name|4:1}`: no such part of a value.
    BadSlice(String),
}

/// What the tokens of a pattern stand for, for one file.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fields<'a> {
    /// When it was taken. Without it, the date tokens are zeros.
    pub(crate) time: Option<&'a LocalTime>,
    pub(crate) session: &'a str,
    pub(crate) camera: &'a str,
    /// The original name, without the extension.
    pub(crate) name: &'a str,
    /// The original extension, with its dot: `.JPG`.
    pub(crate) ext: &'a str,
    pub(crate) counter: u64,
    /// The least number of digits of `{counter}`.
    pub(crate) digits: usize,
    /// The name of the kind of file: Photos or Videos.
    pub(crate) kind: &'a str,
    /// The name of the folder it is in.
    pub(crate) folder: &'a str,
    /// The fields of its EXIF that the pattern names, by their keys.
    pub(crate) exif: Option<&'a BTreeMap<String, String>>,
}

/// A pattern that can be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pattern {
    /// The parts of the path between the slashes.
    segments: Vec<Vec<Piece>>,
}

impl Pattern {
    /// The pattern of an import. Its name has the whole `{ext}`, in lower or
    /// upper case at most, so that the files of a pair keep two names.
    pub(crate) fn parse(text: &str) -> Result<Self, PatternError> {
        let pattern = Self::parsed(text, Use::Import)?;
        let has_ext =
            (pattern.segments.last()).is_some_and(|s| s.iter().any(Piece::is_whole_extension));
        if !has_ext {
            return Err(PatternError::NoExtension);
        }
        Ok(pattern)
    }

    fn parsed(text: &str, used: Use) -> Result<Self, PatternError> {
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
            segments.push(pieces(segment, used)?);
        }
        Ok(Self { segments })
    }

    /// The pattern has `{session}`, so a session needs a name (PLAN.md 4.3).
    pub(crate) fn uses_session(&self) -> bool {
        self.uses(&Token::Session)
    }

    /// The pattern has `{counter}`, so an import reserves numbers.
    pub(crate) fn uses_counter(&self) -> bool {
        self.uses(&Token::Counter)
    }

    fn uses(&self, token: &Token) -> bool {
        self.segments.iter().flatten().any(|p| p.is(token))
    }

    /// The path of a file with `fields`, relative to the destination. A
    /// folder whose tokens are all empty is left out.
    pub(crate) fn render(&self, fields: &Fields<'_>) -> PathBuf {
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

/// What renaming asks of a pattern: the name of a file, and the folders of
/// it where they are arranged too.
impl Pattern {
    /// The folders of a file in the folder renamed in, as all but the last
    /// part of the pattern give them; empty for a pattern of a name alone.
    pub(crate) fn folders(&self, fields: &Fields<'_>) -> PathBuf {
        let (_, folders) = self.segments.split_last().unwrap_or((&Vec::new(), &[]));
        let mut path = PathBuf::new();
        for segment in folders {
            let text: String = segment.iter().map(|p| piece_text(p, fields)).collect();
            let name = fitted(&clean_name(&text));
            if !name.is_empty() {
                path.push(name);
            }
        }
        path
    }

    /// A pattern with any token and modifier. Without `{ext}` at its end it
    /// gets one, so that no extension is lost (D60).
    pub(crate) fn of_renaming(text: &str) -> Result<Self, PatternError> {
        let mut pattern = Self::parsed(text, Use::Renaming)?;
        if let Some(name) = pattern.segments.last_mut()
            && !name.last().is_some_and(Piece::is_whole_extension)
        {
            name.push(Piece::Field(Field {
                token: Token::Ext,
                modifiers: Vec::new(),
            }));
        }
        Ok(pattern)
    }

    /// The fields of the name of a file, and of its folders too
    /// `with_folders`.
    fn fields(&self, with_folders: bool) -> impl Iterator<Item = &Field> {
        let from = if with_folders {
            0
        } else {
            self.segments.len().saturating_sub(1)
        };
        (self.segments[from..].iter().flatten()).filter_map(|piece| match piece {
            Piece::Field(field) => Some(field),
            Piece::Text(_) => None,
        })
    }

    /// A file without a date can have no name of this pattern.
    pub(crate) fn needs_date(&self) -> bool {
        self.fields(false)
            .any(|field| field.token.is_of_date() && !field.has_default())
    }

    /// The name of a file has `{counter}`, or its folders `with_folders`.
    pub(crate) fn counts(&self, with_folders: bool) -> bool {
        self.fields(with_folders)
            .any(|field| field.token == Token::Counter)
    }

    /// The keys of EXIF that the name asks for, and the folders too
    /// `with_folders`.
    pub(crate) fn exif_keys(&self, with_folders: bool) -> Vec<&str> {
        self.fields(with_folders)
            .filter_map(|field| match &field.token {
                Token::Exif(key) => Some(key.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The name of a file without its extension, as it is before it is made
    /// valid.
    pub(crate) fn stem(&self, fields: &Fields<'_>) -> String {
        let name = self.segments.last().map_or(&[][..], Vec::as_slice);
        let (_, stem) = name
            .split_last()
            .unwrap_or((&Piece::Text(String::new()), &[]));
        stem.iter().map(|p| piece_text(p, fields)).collect()
    }

    /// The extension of a file with `ext`, as the end of the pattern has it.
    pub(crate) fn extension(&self, ext: &str, fields: &Fields<'_>) -> String {
        let last = self.segments.last().and_then(|name| name.last());
        last.map_or_else(String::new, |piece| {
            piece_text(piece, &Fields { ext, ..*fields })
        })
    }
}

/// The name of an album with `{session}`, `{date}` and `{YYYY}` in it
/// (D52).
#[derive(Clone, Debug)]
pub(crate) struct AlbumName(Vec<Piece>);

impl AlbumName {
    /// `None` for a blank text: no album.
    pub(crate) fn parse(text: &str) -> Result<Option<Self>, PatternError> {
        let pieces = pieces(text.trim(), Use::Album)?;
        for piece in &pieces {
            if let Piece::Field(field) = piece
                && !matches!(field.token, Token::Session | Token::Date | Token::Year)
            {
                return Err(PatternError::NotInAlbum);
            }
        }
        Ok((!pieces.is_empty()).then_some(Self(pieces)))
    }

    /// The name for a file taken at `time` in a session. Without the name
    /// of the session what is around it goes too, and an album whose name
    /// would be empty is none.
    pub(crate) fn name(&self, time: &LocalTime, session: &str) -> Option<String> {
        let fields = Fields {
            time: Some(time),
            session: session.trim(),
            camera: "",
            name: "",
            ext: "",
            counter: 0,
            digits: 0,
            kind: "",
            folder: "",
            exif: None,
        };
        let name: String = self.0.iter().map(|p| piece_text(p, &fields)).collect();
        let without = fields.session.is_empty() && self.0.iter().any(|p| p.is(&Token::Session));
        let name = if without {
            name.trim_matches([' ', '-', '–', '—', '_', '·', ',', '/'])
        } else {
            name.trim()
        };
        (!name.is_empty()).then(|| name.to_owned())
    }

    /// The name is empty for the files of a session without one, whenever
    /// they were taken.
    pub(crate) fn needs_session(&self) -> bool {
        LocalTime::from_exif("2026:01:01 00:00:00", None)
            .is_some_and(|time| self.name(&time, "").is_none())
    }
}

/// A part of the pattern between two slashes.
fn pieces(segment: &str, used: Use) -> Result<Vec<Piece>, PatternError> {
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
        pieces.push(Piece::Field(Field::parse(name, used)?));
        rest = &rest[end + 1..];
    }
    Ok(pieces)
}

fn piece_text(piece: &Piece, fields: &Fields<'_>) -> String {
    let field = match piece {
        Piece::Text(text) => return text.clone(),
        Piece::Field(field) => field,
    };
    // Zeros, but where something else is to stand there.
    let value = if fields.time.is_none() && field.token.is_of_date() && field.has_default() {
        String::new()
    } else {
        token_text(&field.token, fields)
    };
    (field.modifiers.iter()).fold(value, |value, modifier| modifier.apply(value))
}

fn token_text(token: &Token, fields: &Fields<'_>) -> String {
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
        Token::Number => number_of(fields.name).to_owned(),
        Token::Weekday => time.map_or(0, LocalTime::weekday).to_string(),
        Token::Subsec => time.and_then(|t| t.subsec.clone()).unwrap_or_default(),
        Token::Folder => fields.folder.to_owned(),
        Token::Exif(key) => {
            (fields.exif.and_then(|exif| exif.get(key)).cloned()).unwrap_or_default()
        }
    }
}

/// The number in a name: the last four digits of a name as cameras give
/// them (`P1001234`, `IMG_1234`: four characters and four digits), otherwise
/// the last digits there are, but for a suffix such as `-1`.
fn number_of(name: &str) -> &str {
    let digits = |s: &str| s.len() - s.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let without = match name.rsplit_once('-') {
        Some((rest, suffix))
            if digits(rest) > 2
                && digits(suffix) == suffix.len()
                && (1..=3).contains(&suffix.len()) =>
        {
            rest
        }
        _ => name,
    };
    if without.len() == 8 && without.is_ascii() && digits(without) >= 4 {
        return &without[4..];
    }
    let end = without.trim_end_matches(|c: char| !c.is_ascii_digit());
    &end[end.len() - digits(end)..]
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
pub(crate) fn clean_name(text: &str) -> String {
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
    let (stem, ext) = split(name);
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
pub(crate) fn split(name: &str) -> (&str, &str) {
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
    let (stem, ext) = split(&name);
    path.with_file_name(format!("{stem}-{n}{ext}"))
}

/// The paths given out so far, so that no two files of an import get the
/// same one. Paths differing only by the case of letters count as the same:
/// FAT and exFAT cannot hold both.
#[derive(Debug, Default)]
pub(crate) struct Reserved {
    paths: HashSet<String>,
}

impl Reserved {
    /// Counts `path` as given out.
    pub(crate) fn add(&mut self, path: &Path) {
        self.paths.insert(path.to_string_lossy().to_lowercase());
    }

    /// The paths for the files of one shot: `paths`, or all of them with
    /// the first suffix free for all (`-1`, `-2`…), so that a RAW file and
    /// its JPEG keep one name. `blocked` says a path cannot be used for
    /// another reason: a different file is there.
    pub(crate) fn reserve(
        &mut self,
        paths: &[PathBuf],
        blocked: impl Fn(&Path) -> bool,
    ) -> Vec<PathBuf> {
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
            folder: "100_PANA",
            exif: None,
        }
    }

    fn rendered(pattern: &str, fields: &Fields<'_>) -> String {
        let path = Pattern::parse(pattern).unwrap().render(fields);
        path.to_str().unwrap().to_owned()
    }

    /// The time in a name is not the time a person is shown: an hour after
    /// noon is that of a clock of 24 hours, whatever clock GNOME has (D68).
    #[test]
    fn a_name_has_the_hours_of_a_clock_of_24_hours() {
        let time = LocalTime::from_exif("2026:06:13 17:43:45", None).unwrap();
        let f = fields(&time);
        assert_eq!(rendered("{HH}{mm}{ss}{ext}", &f), "174345.JPG");
        assert_eq!(
            rendered("{YYYY}-{MM}-{DD}_{HH}{mm}{ss}{ext|lower}", &f),
            "2026-06-13_174345.jpg"
        );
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

    /// The name of a renamed file.
    fn renamed(pattern: &str, fields: &Fields<'_>) -> String {
        let pattern = Pattern::of_renaming(pattern).unwrap();
        pattern.stem(fields) + &pattern.extension(fields.ext, fields)
    }

    #[test]
    fn every_token_of_renaming_gives_its_value() {
        let time = LocalTime::from_exif("2026:03:05 07:08:09", Some("05")).unwrap();
        let exif = BTreeMap::from([("LensModel".to_owned(), "LUMIX S 20-60/F3.5".to_owned())]);
        let f = Fields {
            exif: Some(&exif),
            ..fields(&time)
        };
        // Those of an import, and the folder of the pattern left out.
        assert_eq!(
            renamed(
                "{YYYY}/{date}_{HH}{mm}{ss}_{session}_{camera}_{counter}{ext}",
                &f
            ),
            "2026-03-05_070809_Hel_DC-S5M2_0042.JPG"
        );
        assert_eq!(
            renamed("{YY} {MM} {DD} {type} {name}", &f),
            "26 03 05 Photos P1021394.JPG"
        );
        assert_eq!(renamed("{num}", &f), "1394.JPG");
        assert_eq!(renamed("{w}{subsec}", &f), "405.JPG");
        assert_eq!(renamed("{folder}-{num}{ext}", &f), "100_PANA-1394.JPG");
        assert_eq!(renamed("{exif:LensModel}", &f), "LUMIX S 20-60/F3.5.JPG");
        // Without it there, nothing.
        assert_eq!(renamed("a{exif:ISOSpeedRatings}b", &f), "ab.JPG");
        let bare = Fields {
            exif: None,
            time: None,
            ..f
        };
        assert_eq!(renamed("a{exif:LensModel}{subsec}b", &bare), "ab.JPG");
    }

    #[test]
    fn every_modifier_does_what_it_says_from_the_left() {
        let time = time();
        let f = Fields {
            session: "Żółw na Helu",
            ..fields(&time)
        };
        assert_eq!(renamed("{camera|lower}{ext|lower}", &f), "dc-s5m2.jpg");
        assert_eq!(renamed("{session|upper}", &f), "ŻÓŁW NA HELU.JPG");
        // Characters, from 1 and both of them in.
        assert_eq!(renamed("{session|1:4}", &f), "Żółw.JPG");
        assert_eq!(renamed("{session|3:3}", &f), "ł.JPG");
        assert_eq!(renamed("{session|10:99}", &f), "elu.JPG");
        assert_eq!(renamed("{session|50:60}x", &f), "x.JPG");
        assert_eq!(renamed("{session|1:4|upper|2:3}", &f), "ÓŁ.JPG");
        assert_eq!(renamed("{session|default:none}", &f), "Żółw na Helu.JPG");
        let bare = Fields { session: "", ..f };
        assert_eq!(
            renamed("{session|default:bez-nazwy}", &bare),
            "bez-nazwy.JPG"
        );
        assert_eq!(renamed("{session|default:a b|upper}", &bare), "A B.JPG");
        assert_eq!(renamed("{session|upper|default:a b}", &bare), "a b.JPG");
        assert_eq!(renamed("{session|default:}x", &bare), "x.JPG");
        // An empty part of a value is one.
        assert_eq!(renamed("{name|50:60|default:none}", &f), "none.JPG");
    }

    #[test]
    fn the_number_in_a_name_is_the_one_of_the_camera() {
        for (name, number) in [
            ("P1001234", "1234"),
            ("IMG_1234", "1234"),
            ("DSC01234", "1234"),
            ("P1001234-1", "1234"),
            // A suffix has at most three digits.
            ("P1001234-999", "1234"),
            ("P1001234-1000", "1000"),
            ("IMG_12345", "12345"),
            ("IMG_20240817_073012", "073012"),
            ("2024-08-17", "17"),
            ("scan 7 of the album", "7"),
            ("12345678", "5678"),
            ("photo", ""),
            ("", ""),
        ] {
            assert_eq!(number_of(name), number, "{name}");
        }
    }

    #[test]
    fn a_name_without_an_extension_gets_one_at_its_end() {
        let time = time();
        let f = fields(&time);
        assert_eq!(renamed("{name}", &f), "P1021394.JPG");
        assert_eq!(renamed("{name}{ext}x", &f), "P1021394.JPGx.JPG");
        assert_eq!(renamed("{ext}{name}", &f), ".JPGP1021394.JPG");
        assert_eq!(renamed("{name}{ext|lower}", &f), "P1021394.jpg");
        assert_eq!(renamed("{name}{ext|lower|upper}", &f), "P1021394.JPG");
        assert_eq!(renamed("{ext}/{name}", &f), "P1021394.JPG");
        // A part of it, or another in its place, is none.
        assert_eq!(renamed("{name}{ext|2:4}", &f), "P1021394JPG.JPG");
        assert_eq!(renamed("{name}{ext|default:.x}", &f), "P1021394.JPG.JPG");
        // The extension is that of each file of a kit.
        let pattern = Pattern::of_renaming("{date}{ext|lower}").unwrap();
        assert_eq!(pattern.extension(".RW2", &f), ".rw2");
        assert_eq!(pattern.extension("", &f), "");
    }

    #[test]
    fn a_pattern_says_what_it_needs_of_a_file() {
        let of = |text: &str| Pattern::of_renaming(text).unwrap();
        for text in [
            "{YYYY}", "{YY}", "{MM}", "{DD}", "{HH}", "{mm}", "{ss}", "{date}", "{w}",
        ] {
            assert!(of(text).needs_date(), "{text}");
        }
        assert!(!of("{name}_{subsec}_{counter}").needs_date());
        // With something to stand there, and in the folder of an import.
        assert!(!of("{date|default:bez daty}_{name}").needs_date());
        assert!(of("{date|default:x}_{HH}").needs_date());
        assert!(!of("{YYYY}/{name}").needs_date());
        let time = time();
        let f = Fields {
            time: None,
            ..fields(&time)
        };
        assert_eq!(
            renamed("{date|default:bez daty} {w|default:x}", &f),
            "bez daty x.JPG"
        );
        // The folders count only where the files are put into them.
        for (text, name, with_folders) in [
            ("{counter|1:2}", true, true),
            ("{counter}/{name}", false, true),
            ("{date}/{name}", false, false),
        ] {
            let pattern = of(text);
            assert_eq!(
                [pattern.counts(false), pattern.counts(true)],
                [name, with_folders],
                "{text}"
            );
        }
        let pattern = of("{exif:C}/{exif:A}{exif:B|lower}");
        assert_eq!(pattern.exif_keys(false), ["A", "B"]);
        assert_eq!(pattern.exif_keys(true), ["C", "A", "B"]);
    }

    #[test]
    fn a_pattern_of_renaming_that_cannot_work_says_why() {
        let unknown = |text: &str| PatternError::UnknownToken(text.to_owned());
        let modifier = |text: &str| PatternError::UnknownModifier(text.to_owned());
        let slice = |text: &str| PatternError::BadSlice(text.to_owned());
        for (text, error) in [
            ("{nope}", unknown("nope")),
            ("{nope|lower}", unknown("nope")),
            ("{}", unknown("")),
            ("{|lower}", unknown("")),
            ("{exif:}", unknown("exif:")),
            ("{exif}", unknown("exif")),
            ("{name|what}", modifier("what")),
            ("{name|}", modifier("")),
            ("{name|Lower}", modifier("Lower")),
            ("{name|default}", modifier("default")),
            ("{name|lower|what}", modifier("what")),
            ("{name|0:4}", slice("0:4")),
            ("{name|4:1}", slice("4:1")),
            ("{name|a:b}", slice("a:b")),
            ("{name|1:}", slice("1:")),
            ("{name|:4}", slice(":4")),
            ("{name|1:2:3}", slice("1:2:3")),
            ("{name", PatternError::UnclosedBrace),
            ("name}", PatternError::StrayBrace),
            ("", PatternError::Empty),
            ("../{name}", PatternError::OutsideDestination),
            ("{name}/", PatternError::NoFileName),
        ] {
            assert_eq!(Pattern::of_renaming(text), Err(error), "{text:?}");
        }
        // A field of EXIF is not for an import, and nothing new for the
        // name of an album.
        let error = Pattern::parse("{exif:A}{ext}").unwrap_err();
        assert_eq!(error, unknown("exif:A"));
        assert_eq!(Pattern::parse("{name|what}{ext}"), Err(modifier("what")));
        for text in ["{num}", "{session|lower}", "{w}", "{subsec}", "{folder}"] {
            let error = AlbumName::parse(text).unwrap_err();
            assert_eq!(error, unknown(&text[1..text.len() - 1]), "{text}");
        }
    }

    /// An import has the tokens and modifiers of renaming but `{exif:}`,
    /// and they give the same there.
    #[test]
    fn the_new_tokens_give_the_same_in_an_import_and_in_renaming() {
        let time = LocalTime::from_exif("2026:03:05 07:08:09", Some("05")).unwrap();
        let f = fields(&time);
        let bare = Fields {
            time: None,
            session: "",
            ..f
        };
        for pattern in [
            "{w}/{num}_{subsec}{ext}",
            "{YYYY}/{folder}/{name|lower}{ext|lower}",
            "{session|upper|1:2}-{camera|lower}{ext}",
            "{date|default:no date}/{session|default:none}_{counter|3:4}{ext}",
            "{name|2:3}{ext|upper}",
        ] {
            let import = Pattern::parse(pattern).unwrap();
            let renaming = Pattern::of_renaming(pattern).unwrap();
            for fields in [&f, &bare] {
                let given = import.render(fields);
                assert_eq!(given, renaming.render(fields), "{pattern}");
                let name = given.file_name().unwrap().to_str().unwrap();
                let renamed = renaming.stem(fields) + &renaming.extension(fields.ext, fields);
                assert_eq!(name, renamed, "{pattern}");
            }
        }
        let import = Pattern::parse("{w}/{num}_{subsec}{ext|lower}").unwrap();
        assert_eq!(import.render(&f), Path::new("4/1394_05.jpg"));
        let folders = Pattern::parse("{folder}/{date|default:no date}{ext}").unwrap();
        assert_eq!(folders.render(&bare), Path::new("100_PANA/no date.JPG"));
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

    #[test]
    fn a_pair_keeps_two_names_with_the_extension_whole() {
        // A part of the extension would give a RAW file and its JPEG one
        // path, and no suffix could tell them apart.
        assert_eq!(
            Pattern::parse("{name}{ext|1:1}"),
            Err(PatternError::NoExtension)
        );
        assert!(Pattern::parse("{name}{ext|upper}").is_ok());
    }
}
