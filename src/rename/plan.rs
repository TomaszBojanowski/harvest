// SPDX-License-Identifier: GPL-3.0-or-later

//! What renaming would do, without touching anything (PLAN.md 4.11, D60,
//! D61): the files in kits, the new names of each kit, and what stands in
//! the way. A function of what was found and what was asked for.
//!
//! A kit is a photo or video with the files of the same name in its folder:
//! its RAW file, a film next to it, any other file of its base name
//! (`IMG.xmp`), and any of its whole name with one more extension
//! (`IMG.JPG.xmp`, `IMG.JPG.pp3`; D60). All of it is renamed or nothing,
//! with the comment of gThumb of each of its files, which is in `.comments`
//! next to it.

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use super::replace::Replace;
use crate::clock_shift::Shifts;
use crate::dates::LocalTime;
use crate::pattern::{Fields, Pattern, clean_name, split};
use crate::scan::{DateSource, Kind, Taken};
use crate::shots::is_jpeg_name;

/// The longest name of a file, in bytes.
const LONGEST: usize = 255;

/// The folder where gThumb keeps the comment of each file of the folder
/// above, as `NAME.xml` of the file `NAME`.
pub(crate) const COMMENTS: &str = ".comments";

/// `folder` is that of the comments of gThumb of the folder above it.
pub(crate) fn is_comments(folder: &Path) -> bool {
    folder.file_name() == Some(OsStr::new(COMMENTS))
}

/// A photo or video, as it is known.
#[derive(Clone, Debug)]
pub(crate) struct Media {
    pub(crate) kind: Kind,
    pub(crate) taken: Option<Taken>,
    pub(crate) camera: String,
    /// The session of its import.
    pub(crate) session: String,
    /// The fields of EXIF that the pattern asks for.
    pub(crate) exif: BTreeMap<String, String>,
    /// Its name on the card, when the log of the imports has it.
    pub(crate) original: Option<String>,
    pub(crate) selected: bool,
}

/// A file found.
#[derive(Clone, Debug)]
pub(crate) struct Found {
    /// The folder, relative to the place.
    pub(crate) folder: PathBuf,
    pub(crate) name: String,
    pub(crate) size: u64,
    pub(crate) mtime_ns: i64,
    pub(crate) inode: u64,
    /// Not a photo nor a video: it goes with one, or stays.
    pub(crate) media: Option<Media>,
}

/// The files looked through.
#[derive(Clone, Debug, Default)]
pub(crate) struct Files {
    pub(crate) files: Vec<Found>,
    /// What else has a name in a folder: folders, links, hidden files.
    pub(crate) others: BTreeMap<PathBuf, Vec<String>>,
    /// The folders whose file system takes `a` and `A` for one name.
    pub(crate) ignore_case: BTreeSet<PathBuf>,
    /// The name of the place itself, for `{folder}`.
    pub(crate) place: String,
}

impl Files {
    /// Corrects the times of the photos and videos by the clocks of their
    /// cameras, as `shifts` says now and not as at their import, so that an
    /// import with a wrong shift can be put right (D79). A video that names
    /// no camera stays: a folder may have those of several (D81).
    pub(crate) fn correct_clocks(&mut self, shifts: &Shifts) {
        for media in self.files.iter_mut().filter_map(|f| f.media.as_mut()) {
            if let Some(taken) = &mut media.taken {
                shifts.correct(taken, Some(&media.camera));
            }
        }
    }
}

/// Where the counter starts again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Count {
    /// Nowhere: the numbers go on from those of the imports (D35).
    On,
    InFolder,
    InDay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Counter {
    pub(crate) count: Count,
    /// The first number; of [`Count::On`] the next one of the database.
    pub(crate) start: u64,
    pub(crate) step: u64,
    pub(crate) digits: usize,
    /// More digits where the last number needs them, so that the names still
    /// sort byte by byte (D60).
    pub(crate) grow: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum Naming {
    Pattern(Pattern),
    /// The name on the card.
    Original,
}

#[derive(Clone, Debug)]
pub(crate) struct Asked {
    pub(crate) naming: Naming,
    /// The folders of the pattern too: files move into them (PLAN.md 4.11).
    pub(crate) organize: bool,
    pub(crate) counter: Counter,
    pub(crate) replace: Option<Replace>,
    /// The names of `{type}`.
    pub(crate) photos: String,
    pub(crate) videos: String,
}

/// What is told of a kit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Note {
    Unchanged,
    /// Its date is that of the file.
    DateOfFile,
    /// The clock of its camera is corrected (D79).
    Shifted,
    /// `-1`: another one selected has the name.
    Suffix(usize),
    /// Its name on the card is not known.
    NotInLog,
}

/// Why a kit cannot be renamed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Problem {
    /// A file that is not renamed has this name.
    Taken(String),
    NoDate,
    /// Nothing is left of it, it is hidden, or too long.
    BadName,
}

#[derive(Clone, Debug)]
pub(crate) struct Kit {
    pub(crate) folder: PathBuf,
    /// The folder it goes to, which is its own but where folders are
    /// arranged too.
    pub(crate) new_folder: PathBuf,
    /// Its files, the main one first, by their places in [`Files::files`].
    pub(crate) files: Vec<usize>,
    /// When the main one was taken.
    pub(crate) taken: Option<Taken>,
    /// Their new names, as they are where nothing changes.
    pub(crate) names: Vec<String>,
    pub(crate) selected: bool,
    pub(crate) notes: Vec<Note>,
    pub(crate) problem: Option<Problem>,
    /// The comments of gThumb of its files, which go with them.
    pub(crate) comments: Vec<Comment>,
}

/// A comment of gThumb, `.comments/NAME.xml`, of the file `NAME` of a kit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Comment {
    /// Its place in [`Files::files`].
    pub(crate) file: usize,
    /// The file it is of, by its place in the kit.
    pub(crate) of: usize,
    /// The new name of that file and `.xml`.
    pub(crate) name: String,
}

/// A file that gets another name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Move {
    pub(crate) kit: usize,
    pub(crate) folder: PathBuf,
    pub(crate) old: String,
    pub(crate) new_folder: PathBuf,
    pub(crate) new: String,
    pub(crate) size: u64,
    pub(crate) mtime_ns: i64,
    pub(crate) inode: u64,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Plan {
    /// In the order of their numbers: by date, then by name.
    pub(crate) kits: Vec<Kit>,
    /// The files that go with no photo or video (for the tests, which count
    /// every file once).
    #[cfg(test)]
    pub(crate) left_out: usize,
    /// Some name is free only once another file has left it, also by the
    /// case of its letters: everything goes by a name in between.
    pub(crate) two_phases: bool,
    /// The first number given and the one after the last, of [`Count::On`].
    pub(crate) numbers: Option<(u64, u64)>,
    pub(crate) moves: Vec<Move>,
}

impl Plan {
    /// The photos and videos it renames, with their other files; the
    /// comments of gThumb that go with them are not counted.
    pub(crate) fn files(&self) -> usize {
        (self.moves.iter())
            .filter(|m| !is_comments(&m.folder))
            .count()
    }

    /// Nothing stands in the way, and there is something to do.
    pub(crate) fn can_run(&self) -> bool {
        self.problems() == 0 && !self.moves.is_empty()
    }

    pub(crate) fn problems(&self) -> usize {
        self.kits.iter().filter(|k| k.problem.is_some()).count()
    }
}

/// `name` as the names of its folder are compared.
fn key(name: &str, ignores_case: bool) -> String {
    if ignores_case {
        name.to_lowercase()
    } else {
        name.to_owned()
    }
}

/// How a file of a kit gets its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// The shared name with its own extension.
    Own,
    /// `IMG.JPG.xmp`: the whole new name of this file of the kit, and one
    /// more extension.
    Of(usize),
}

/// The files of a kit with how each gets its name, the main one first.
#[derive(Debug)]
struct Group {
    folder: PathBuf,
    files: Vec<(usize, Part)>,
}

/// The order of the files of a kit: the main one is a JPEG, another photo,
/// a RAW file, a video.
fn rank(file: &Found) -> u8 {
    match file.media.as_ref().map(|m| m.kind) {
        Some(Kind::Photo) if is_jpeg_name(Path::new(&file.name)) => 0,
        Some(Kind::Photo) => 1,
        Some(Kind::Raw) => 2,
        Some(Kind::Video) => 3,
        None => 4,
    }
}

/// The files in kits, and how many go with no photo or video.
fn groups(files: &[Found]) -> (Vec<Group>, usize) {
    // By folder and name, without the case of its letters; by the very name
    // where that would put two files of one kind together.
    let mut media: BTreeMap<(&Path, String), Vec<usize>> = BTreeMap::new();
    for (i, file) in files.iter().enumerate().filter(|(_, f)| f.media.is_some()) {
        let stem = split(&file.name).0.to_lowercase();
        media.entry((&file.folder, stem)).or_default().push(i);
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut of_stem: HashMap<(&Path, String), usize> = HashMap::new();
    for ((folder, _), members) in media {
        let extensions: HashSet<String> = members
            .iter()
            .map(|i| split(&files[*i].name).1.to_lowercase())
            .collect();
        let mut kits: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for i in &members {
            let stem = split(&files[*i].name).0;
            let name = if extensions.len() == members.len() {
                stem.to_lowercase()
            } else {
                stem.to_owned()
            };
            kits.entry(name).or_default().push(*i);
        }
        let alone = kits.len() == 1;
        for (name, mut members) in kits {
            members.sort_by_key(|i| (rank(&files[*i]), files[*i].name.clone()));
            // A file that is no photo finds its kit by the very name first.
            for i in &members {
                let stem = split(&files[*i].name).0.to_owned();
                of_stem.insert((folder, stem), groups.len());
            }
            if alone {
                of_stem
                    .entry((folder, name.to_lowercase()))
                    .or_insert(groups.len());
            }
            groups.push(Group {
                folder: folder.to_owned(),
                files: members.into_iter().map(|i| (i, Part::Own)).collect(),
            });
        }
    }
    // Each photo and video by its whole name: by the very one first.
    let mut of_name: HashMap<(&Path, String), (usize, usize)> = HashMap::new();
    for lowered in [false, true] {
        for (g, group) in groups.iter().enumerate() {
            for (at, (i, _)) in group.files.iter().enumerate() {
                let file = &files[*i];
                let name = key(&file.name, lowered);
                of_name.entry((&file.folder, name)).or_insert((g, at));
            }
        }
    }
    let mut left_out = 0;
    for (i, file) in files.iter().enumerate().filter(|(_, f)| f.media.is_none()) {
        let stem = split(&file.name).0;
        let at = [false, true].map(|lowered| (file.folder.as_path(), key(stem, lowered)));
        let whole = at.iter().find_map(|at| of_name.get(at));
        let shared = at.iter().find_map(|at| of_stem.get(at));
        if let Some((group, at)) = whole {
            groups[*group].files.push((i, Part::Of(*at)));
        } else if let Some(group) = shared {
            groups[*group].files.push((i, Part::Own));
        } else {
            left_out += 1;
        }
    }
    (groups, left_out)
}

/// The files of each kit, by their places among `files`, the photo or video
/// that stands for it first.
pub(crate) fn kits(files: &[Found]) -> Vec<Vec<usize>> {
    let (groups, _) = groups(files);
    (groups.iter())
        .map(|group| group.files.iter().map(|(i, _)| *i).collect())
        .collect()
}

/// By date, the fraction of a second, then the old name; those without a
/// date last.
fn by_date(a: &Found, b: &Found) -> Ordering {
    let time = |f: &Found| time_of(f).cloned();
    match (time(a), time(b)) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
    .then_with(|| a.name.cmp(&b.name))
    .then_with(|| a.folder.cmp(&b.folder))
}

fn time_of(file: &Found) -> Option<&LocalTime> {
    let taken = file.media.as_ref()?.taken.as_ref()?;
    Some(&taken.time)
}

/// The numbers of the kits that are selected, with the digits of each, by
/// their places among `groups`, and the number after the last.
fn numbers(groups: &[Group], files: &[Found], asked: &Counter) -> (Vec<(u64, usize)>, u64) {
    let mut next: HashMap<String, u64> = HashMap::new();
    let mut last: HashMap<String, u64> = HashMap::new();
    let mut given = Vec::with_capacity(groups.len());
    let mut after = asked.start;
    for group in groups {
        let main = &files[group.files[0].0];
        let selected = main.media.as_ref().is_some_and(|m| m.selected);
        let sort = match asked.count {
            Count::On => String::new(),
            Count::InFolder => group.folder.to_string_lossy().into_owned(),
            Count::InDay => time_of(main)
                .map(|t| format!("{:04}-{:02}-{:02}", t.year, t.month, t.day))
                .unwrap_or_default(),
        };
        let number = *next.entry(sort.clone()).or_insert(asked.start);
        if selected {
            let following = number.saturating_add(asked.step);
            next.insert(sort.clone(), following);
            last.insert(sort.clone(), number);
            after = after.max(number.saturating_add(1));
        }
        given.push((number, sort));
    }
    let digits = |sort: &str| {
        let needed = last.get(sort).map_or(0, |n| n.to_string().len());
        if asked.grow {
            asked.digits.max(needed)
        } else {
            asked.digits
        }
    };
    let given = given
        .into_iter()
        .map(|(n, sort)| (n, digits(&sort)))
        .collect();
    (given, after)
}

/// What a kit wants to be called: the shared name and the extensions of its
/// files, or why it cannot be.
struct Wanted {
    /// Before it is made valid.
    stem: String,
    extensions: Vec<String>,
    /// Where it goes; none when the pattern gives a folder that cannot be.
    folder: Option<PathBuf>,
}

fn wanted(group: &Group, found: &Files, asked: &Asked, number: (u64, usize)) -> Option<Wanted> {
    let files = &found.files;
    let main = &files[group.files[0].0];
    let media = main.media.as_ref()?;
    let own = |i: usize| split(&files[i].name).1.to_owned();
    match &asked.naming {
        Naming::Original => {
            let of_file = |i: &usize| files[*i].media.as_ref()?.original.as_deref();
            let original = group.files.iter().find_map(|(i, _)| of_file(i))?;
            // The extension of the card, where it is the same kind of file.
            let extension = |i: usize| {
                let own = own(i);
                match of_file(&i).map(|name| split(name).1) {
                    Some(ext) if ext.eq_ignore_ascii_case(&own) => ext.to_owned(),
                    _ => own,
                }
            };
            Some(Wanted {
                stem: split(original).0.to_owned(),
                extensions: group.files.iter().map(|(i, _)| extension(*i)).collect(),
                folder: Some(group.folder.clone()),
            })
        }
        Naming::Pattern(pattern) => {
            let (name, ext) = split(&main.name);
            let folder = group.folder.file_name().map(|f| f.to_string_lossy());
            let fields = Fields {
                time: time_of(main),
                session: &media.session,
                camera: &media.camera,
                name,
                ext,
                counter: number.0,
                digits: number.1,
                kind: if media.kind == Kind::Video {
                    &asked.videos
                } else {
                    &asked.photos
                },
                folder: folder.as_deref().unwrap_or(&found.place),
                exif: Some(&media.exif),
            };
            let stem = pattern.stem(&fields);
            let folder = if asked.organize {
                let folders = pattern.folders(&fields);
                // Hidden folders, and none out of the one renamed in.
                let fine = folders.components().all(|part| match part {
                    std::path::Component::Normal(name) => !name.to_string_lossy().starts_with('.'),
                    _ => false,
                });
                fine.then_some(folders)
            } else {
                Some(group.folder.clone())
            };
            Some(Wanted {
                stem: match &asked.replace {
                    Some(replace) => replace.apply(&stem),
                    None => stem,
                },
                extensions: (group.files.iter())
                    .map(|(i, _)| pattern.extension(&own(*i), &fields))
                    .collect(),
                folder,
            })
        }
    }
}

impl Wanted {
    /// The names of the files of `group` with `suffix` behind the shared
    /// one; none when one of them cannot be.
    fn names(&self, group: &Group, suffix: usize) -> Option<Vec<String>> {
        let stem = if suffix == 0 {
            self.stem.clone()
        } else {
            format!("{}-{suffix}", self.stem)
        };
        // What is left of it alone: an extension makes no name.
        if clean_name(&stem).is_empty() {
            return None;
        }
        let mut names: Vec<String> = Vec::with_capacity(group.files.len());
        for ((_, part), ext) in group.files.iter().zip(&self.extensions) {
            let name = match part {
                Part::Own => clean_name(&format!("{stem}{ext}")),
                Part::Of(file) => clean_name(&format!("{}{ext}", names[*file])),
            };
            if name.starts_with('.') || name.len() > LONGEST {
                return None;
            }
            names.push(name);
        }
        Some(names)
    }

    /// The suffix that the names of `group` have already: 0 without one,
    /// none when they are not those wanted at all, or not in their folder.
    fn suffix_of(&self, group: &Group, present: &[String]) -> Option<usize> {
        if self.folder.as_ref() != Some(&group.folder) {
            return None;
        }
        let has = |suffix| (self.names(group, suffix)).is_some_and(|names| names == present);
        if has(0) {
            return Some(0);
        }
        let (_, number) = split(present.first()?).0.rsplit_once('-')?;
        number.parse().ok().filter(|n| *n > 0 && has(*n))
    }
}

/// What the files of a kit share in a folder, whatever the letters: two kits
/// with one would be one kit.
fn shared_key(names: &[String]) -> String {
    let main = names.first().map_or("", String::as_str);
    split(main).0.to_lowercase()
}

/// The plan for what was found and asked for.
pub(crate) fn plan(found: &Files, asked: &Asked) -> Plan {
    let files = &found.files;
    let (mut groups, _left_out) = groups(files);
    groups.sort_by(|a, b| by_date(&files[a.files[0].0], &files[b.files[0].0]));
    let (given, after) = numbers(&groups, files, &asked.counter);
    let counts = matches!(&asked.naming, Naming::Pattern(p) if p.counts(asked.organize));

    let mut kits: Vec<Kit> = Vec::with_capacity(groups.len());
    let mut wants: Vec<Option<Wanted>> = Vec::with_capacity(groups.len());
    for (group, number) in groups.iter().zip(&given) {
        let main = &files[group.files[0].0];
        let media = main.media.as_ref();
        let mut kit = Kit {
            folder: group.folder.clone(),
            new_folder: group.folder.clone(),
            files: group.files.iter().map(|(i, _)| *i).collect(),
            taken: media.and_then(|m| m.taken.clone()),
            names: group
                .files
                .iter()
                .map(|(i, _)| files[*i].name.clone())
                .collect(),
            selected: media.is_some_and(|m| m.selected),
            notes: Vec::new(),
            problem: None,
            comments: Vec::new(),
        };
        let taken = media.and_then(|m| m.taken.as_ref());
        let of_pattern = matches!(asked.naming, Naming::Pattern(_));
        if of_pattern && taken.is_some_and(|t| t.source == DateSource::Modified) {
            kit.notes.push(Note::DateOfFile);
        }
        if of_pattern && taken.is_some_and(|t| t.shift.is_some()) {
            kit.notes.push(Note::Shifted);
        }
        let mut want = None;
        if kit.selected {
            let needs_date = matches!(&asked.naming, Naming::Pattern(p) if p.needs_date());
            if needs_date && taken.is_none() {
                kit.problem = Some(Problem::NoDate);
            } else {
                want = wanted(group, found, asked, *number);
                if want.is_none() {
                    kit.notes.push(Note::NotInLog);
                }
            }
        }
        kits.push(kit);
        wants.push(want);
    }
    give_names(&mut kits, &groups, &wants, found);
    give_comments(&mut kits, found);

    let mut plan = Plan {
        numbers: (counts && asked.counter.count == Count::On)
            .then_some((asked.counter.start, after)),
        #[cfg(test)]
        left_out: _left_out,
        ..Plan::default()
    };
    for (k, kit) in kits
        .iter()
        .enumerate()
        .filter(|(_, kit)| kit.problem.is_none())
    {
        for (i, new) in kit.files.iter().zip(&kit.names) {
            let file = &files[*i];
            if file.name != *new || kit.new_folder != kit.folder {
                plan.moves.push(Move {
                    kit: k,
                    folder: kit.folder.clone(),
                    old: file.name.clone(),
                    new_folder: kit.new_folder.clone(),
                    new: new.clone(),
                    size: file.size,
                    mtime_ns: file.mtime_ns,
                    inode: file.inode,
                });
            }
        }
        // After their files: gThumb takes a comment changed before its file
        // for an old one.
        for comment in kit.comments.iter().filter(|c| moves(kit, c, files)) {
            let file = &files[comment.file];
            plan.moves.push(Move {
                kit: k,
                folder: file.folder.clone(),
                old: file.name.clone(),
                new_folder: kit.new_folder.join(COMMENTS),
                new: comment.name.clone(),
                size: file.size,
                mtime_ns: file.mtime_ns,
                inode: file.inode,
            });
        }
    }
    plan.two_phases = needs_two_phases(&plan.moves, found);
    plan.kits = kits;
    plan
}

/// The names in a folder that are in use.
#[derive(Default)]
struct InUse {
    /// As the folder compares them.
    names: HashSet<String>,
    /// What each shares with the files of its kit, with the name itself.
    shared: HashMap<String, String>,
}

impl InUse {
    fn add(&mut self, name: &str, ignores_case: bool) {
        self.names.insert(key(name, ignores_case));
        let shared = split(name).0.to_lowercase();
        self.shared.entry(shared).or_insert_with(|| name.to_owned());
    }

    /// The name of `names` that is in use, or the one in use that would be
    /// of the same kit: a photo next to a sidecar of another one.
    fn clash(&self, names: &[String], ignores_case: bool) -> Option<String> {
        let taken = |name: &&String| self.names.contains(&key(name, ignores_case));
        if let Some(name) = names.iter().find(taken) {
            return Some(name.clone());
        }
        let sidecar = names.iter().map(|name| name.to_lowercase());
        std::iter::once(shared_key(names))
            .chain(sidecar)
            .find_map(|shared| self.shared.get(&shared).cloned())
    }
}

/// Gives the kits their names in their folders: first those that have
/// theirs already, then those with a suffix of theirs, then by date. What has
/// a suffix comes after what it was given for, whose name is shorter. One
/// selected whose name another one selected has gets a suffix; the name of a
/// file that stays is a problem.
fn give_names(kits: &mut [Kit], groups: &[Group], wants: &[Option<Wanted>], found: &Files) {
    // A folder that is made has the letters of the one renamed in.
    let ignores_in = |folder: &Path| {
        found.ignore_case.contains(folder) || found.ignore_case.contains(Path::new(""))
    };
    let mut moved: HashSet<usize> = HashSet::new();
    for (kit, _) in kits.iter().zip(wants).filter(|(_, w)| w.is_some()) {
        moved.extend(&kit.files);
    }
    // What stays as it is in each folder: what is no file to be renamed at
    // all shares its name with none.
    let mut stay: HashMap<&Path, InUse> = HashMap::new();
    for (folder, names) in &found.others {
        let ignores = found.ignore_case.contains(folder);
        let in_use = stay.entry(folder).or_default();
        in_use
            .names
            .extend(names.iter().map(|name| key(name, ignores)));
    }
    for (_, file) in (found.files.iter().enumerate()).filter(|(i, _)| !moved.contains(i)) {
        let ignores = found.ignore_case.contains(&file.folder);
        stay.entry(&file.folder)
            .or_default()
            .add(&file.name, ignores);
    }

    let mut order: Vec<_> = (0..kits.len())
        .filter_map(|k| {
            let names = &kits[k].names;
            let turn = match wants[k].as_ref()?.suffix_of(&groups[k], names) {
                Some(0) => (0, 0, String::new()),
                Some(_) => {
                    let shared = shared_key(names);
                    (1, shared.len(), shared)
                }
                None => (2, 0, String::new()),
            };
            Some((turn, k))
        })
        .collect();
    order.sort();

    let mut given: HashMap<PathBuf, InUse> = HashMap::new();
    // The suffixes below this one are in use, by what they follow.
    let mut next: HashMap<(PathBuf, String), usize> = HashMap::new();
    for ((turn, ..), k) in order {
        let Some(want) = &wants[k] else { continue };
        let kit = &mut kits[k];
        let Some(target) = want.folder.clone() else {
            kit.problem = Some(Problem::BadName);
            continue;
        };
        kit.new_folder = target.clone();
        let ignores = ignores_in(&target);
        let given = given.entry(target.clone()).or_default();
        if turn == 0 {
            kit.notes.push(Note::Unchanged);
            kit.names.iter().for_each(|name| given.add(name, ignores));
            continue;
        }
        let Some(plain) = want.names(&groups[k], 0) else {
            kit.problem = Some(Problem::BadName);
            continue;
        };
        let first = next
            .entry((target.clone(), shared_key(&plain)))
            .or_default();
        let free = (*first..).find_map(|n| match want.names(&groups[k], n) {
            Some(names) if given.clash(&names, ignores).is_some() => None,
            names => Some((n, names)),
        });
        let Some((suffix, Some(names))) = free else {
            kit.problem = Some(Problem::BadName);
            continue;
        };
        *first = suffix;
        // Two files of the kit itself, or one that stays.
        let mut own = HashSet::new();
        let twice = names.iter().find(|name| !own.insert(key(name, ignores)));
        let in_use = stay.get(target.as_path());
        let clash = in_use.and_then(|in_use| in_use.clash(&names, ignores));
        if let Some(name) = twice.cloned().or(clash) {
            kit.problem = Some(Problem::Taken(name));
            continue;
        }
        names.iter().for_each(|name| given.add(name, ignores));
        if names == kit.names && target == kit.folder {
            kit.notes.push(Note::Unchanged);
        } else if suffix > 0 {
            kit.notes.push(Note::Suffix(suffix));
        }
        kit.names = names;
    }
}

/// The comment `comment` of `kit` gets another name or folder.
fn moves(kit: &Kit, comment: &Comment, files: &[Found]) -> bool {
    kit.problem.is_none()
        && (comment.name != files[comment.file].name || kit.new_folder != kit.folder)
}

/// Gives each kit the comments of gThumb of its files, with the new name of
/// the file and `.xml`, in `.comments` of the folder the kit goes to. A name
/// in use there by what stays, or by the comment of another kit, is a
/// problem of the kit. A comment of no file of a kit stays.
fn give_comments(kits: &mut [Kit], found: &Files) {
    let files = &found.files;
    let ignores = |folder: &Path| found.ignore_case.contains(folder);
    // Each file of a kit by its folder and name, by the very name first.
    let mut of_name: HashMap<(&Path, String), (usize, usize)> = HashMap::new();
    for lowered in [false, true] {
        for (k, kit) in kits.iter().enumerate() {
            for (at, i) in kit.files.iter().enumerate() {
                let file = &files[*i];
                let name = key(&file.name, lowered);
                of_name.entry((&file.folder, name)).or_insert((k, at));
            }
        }
    }
    for (i, file) in files.iter().enumerate() {
        let of = file
            .name
            .strip_suffix(".xml")
            .filter(|_| is_comments(&file.folder));
        let (Some(of), Some(folder)) = (of, file.folder.parent()) else {
            continue;
        };
        // As gThumb names it, or as a folder that ignores case finds it.
        let lowered: &[bool] = if ignores(&file.folder) {
            &[false, true]
        } else {
            &[false]
        };
        let at = lowered
            .iter()
            .find_map(|l| of_name.get(&(folder, key(of, *l))));
        if let Some((k, at)) = at {
            kits[*k].comments.push(Comment {
                file: i,
                of: *at,
                name: String::new(),
            });
        }
    }
    for kit in kits.iter_mut() {
        for comment in &mut kit.comments {
            comment.name = format!("{}.xml", kit.names[comment.of]);
        }
    }

    // What stays in each folder of comments, as it compares names.
    let moving: HashSet<usize> = (kits.iter())
        .flat_map(|kit| kit.comments.iter().filter(|c| moves(kit, c, files)))
        .map(|c| c.file)
        .collect();
    let mut in_use: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    for (i, file) in files.iter().enumerate() {
        if is_comments(&file.folder) && !moving.contains(&i) {
            let name = key(&file.name, ignores(&file.folder));
            in_use.entry(file.folder.clone()).or_default().insert(name);
        }
    }
    for (folder, names) in found.others.iter().filter(|(f, _)| is_comments(f)) {
        let names = names.iter().map(|name| key(name, ignores(folder)));
        in_use.entry(folder.clone()).or_default().extend(names);
    }
    for kit in kits.iter_mut() {
        let target = kit.new_folder.join(COMMENTS);
        // A folder that is made has the letters of the one renamed in.
        let lowered = ignores(&target) || ignores(Path::new(""));
        let names: Vec<String> = (kit.comments.iter())
            .filter(|c| moves(kit, c, files))
            .map(|c| c.name.clone())
            .collect();
        // A file without a comment of its own that gets a new name would
        // take one that stays there under that name: gThumb shows it as
        // its comment.
        let commented: HashSet<usize> = kit.comments.iter().map(|c| c.of).collect();
        let bare: Vec<String> = (0..kit.files.len())
            .filter(|at| !commented.contains(at))
            .filter(|at| {
                kit.names[*at] != files[kit.files[*at]].name || kit.new_folder != kit.folder
            })
            .map(|at| format!("{}.xml", kit.names[at]))
            .collect();
        let used = in_use.entry(target).or_default();
        if let Some(name) = (names.iter().chain(&bare)).find(|n| used.contains(&key(n, lowered))) {
            kit.problem = Some(Problem::Taken(name.clone()));
            continue;
        }
        used.extend(names.iter().map(|n| key(n, lowered)));
    }
}

/// Some new name is, as its folder compares names, an old one: that of
/// another file, or of the same one in other letters.
fn needs_two_phases(moves: &[Move], found: &Files) -> bool {
    let key_of = |folder: &Path, name: &str| {
        let ignores =
            found.ignore_case.contains(folder) || found.ignore_case.contains(Path::new(""));
        (folder.to_owned(), key(name, ignores))
    };
    let old: HashSet<_> = moves.iter().map(|m| key_of(&m.folder, &m.old)).collect();
    moves
        .iter()
        .any(|m| old.contains(&key_of(&m.new_folder, &m.new)))
}
