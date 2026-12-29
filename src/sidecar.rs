// SPDX-License-Identifier: GPL-3.0-or-later

//! The template of metadata (PLAN.md 4.6): author, rights, keywords, place
//! and description, written only to an `.xmp` file next to a photo, named
//! as Kadr names its sidecars (`P1.JPG.xmp`). The photo stays as it is, and
//! a sidecar already there is never replaced. An empty one, which a power
//! cut can leave on FAT, is neither replaced nor taken for a written one.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::copy::{self, CopyError, Fs};

/// The token of a session in the description.
const SESSION: &str = "{session}";

/// The extensions a sidecar next to a photo may have; ours is the first.
const EXTENSIONS: [&str; 2] = ["xmp", "XMP"];

/// What goes into the sidecars of an import.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Template {
    pub(crate) author: String,
    pub(crate) rights: String,
    /// Separated by commas.
    pub(crate) keywords: String,
    pub(crate) place: String,
    /// May have `{session}`.
    pub(crate) description: String,
}

impl Template {
    /// Nothing to write.
    pub(crate) fn is_empty(&self) -> bool {
        [
            &self.author,
            &self.rights,
            &self.keywords,
            &self.place,
            &self.description,
        ]
        .iter()
        .all(|field| field.trim().is_empty())
    }

    /// The template as the database keeps it for a resumed import: a line
    /// for each field, which cannot hold a line break of its own.
    pub(crate) fn stored(&self) -> String {
        [
            &self.author,
            &self.rights,
            &self.keywords,
            &self.place,
            &self.description,
        ]
        .map(|field| field.replace(['\n', '\r'], " "))
        .join("\n")
    }

    pub(crate) fn from_stored(text: &str) -> Self {
        let mut lines = text.split('\n').map(str::to_owned);
        let mut next = || lines.next().unwrap_or_default();
        Self {
            author: next(),
            rights: next(),
            keywords: next(),
            place: next(),
            description: next(),
        }
    }
}

/// `text` as the content of an XML element.
fn escaped(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\n'))
        .fold(String::with_capacity(text.len()), |mut out, c| {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                c => out.push(c),
            }
            out
        })
}

/// The packet of a sidecar for a photo of the session `session`.
pub(crate) fn packet(template: &Template, session: &str) -> String {
    let mut fields = String::new();
    let author = template.author.trim();
    if !author.is_empty() {
        fields += &format!(
            "   <dc:creator><rdf:Seq><rdf:li>{}</rdf:li></rdf:Seq></dc:creator>\n",
            escaped(author)
        );
    }
    let alternative = |tag: &str, text: &str| {
        format!(
            "   <dc:{tag}><rdf:Alt><rdf:li xml:lang=\"x-default\">{}</rdf:li></rdf:Alt></dc:{tag}>\n",
            escaped(text)
        )
    };
    let rights = template.rights.trim();
    if !rights.is_empty() {
        fields += &alternative("rights", rights);
    }
    let keywords: Vec<&str> = template
        .keywords
        .split(',')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .collect();
    if !keywords.is_empty() {
        let items: String = keywords
            .iter()
            .map(|k| format!("<rdf:li>{}</rdf:li>", escaped(k)))
            .collect();
        fields += &format!("   <dc:subject><rdf:Bag>{items}</rdf:Bag></dc:subject>\n");
    }
    let description = template.description.replace(SESSION, session);
    let description = description.trim();
    if !description.is_empty() {
        fields += &alternative("description", description);
    }
    let place = template.place.trim();
    if !place.is_empty() {
        fields += &format!(
            "   <Iptc4xmpCore:Location>{}</Iptc4xmpCore:Location>\n",
            escaped(place)
        );
    }
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n \
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  \
         <rdf:Description rdf:about=\"\"\n    \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n    \
         xmlns:Iptc4xmpCore=\"http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/\">\n\
         {fields}  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>\n"
    )
}

/// `NAME.EXT.<ext>` next to `photo`.
fn sidecar_path(photo: &Path, ext: &str) -> PathBuf {
    let mut name = photo.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(ext);
    photo.with_file_name(name)
}

/// Writes the sidecar of the copy at `photo`, unless it has one. The packet
/// goes to a hidden file named `temporary`, synced, and takes its name
/// without replacing anything.
///
/// `temporary` belongs to this file of this import: one left by a crash is
/// removed first.
pub(crate) fn write<F: Fs>(
    fs: &F,
    photo: &Path,
    template: &Template,
    session: &str,
    temporary: &str,
) -> Result<(), CopyError> {
    for ext in EXTENSIONS {
        if let Ok(existing) = fs::symlink_metadata(sidecar_path(photo, ext)) {
            if existing.is_file() && existing.len() == 0 {
                return Err(CopyError::TargetExists);
            }
            return Ok(());
        }
    }
    let target = sidecar_path(photo, "xmp");
    let part = photo.with_file_name(temporary);
    let _ = fs::remove_file(&part);
    let written = (|| -> Result<(), CopyError> {
        let mut file = File::create_new(&part).map_err(copy::target_error)?;
        file.write_all(packet(template, session).as_bytes())
            .map_err(copy::target_error)?;
        file.sync_all().map_err(copy::target_error)?;
        copy::take_name(fs, &file, &part, &target)?;
        file.sync_all().map_err(copy::target_error)
    })();
    let _ = fs::remove_file(&part);
    match written {
        Ok(()) => {
            if let Some(folder) = target.parent() {
                copy::sync_folder(fs, folder).map_err(copy::target_error)?;
            }
            Ok(())
        }
        // Someone else was first: theirs stays.
        Err(CopyError::TargetExists) => Ok(()),
        Err(e) => Err(e),
    }
}

/// The sidecar of the copy at `photo`, if it has one.
pub(crate) fn of(photo: &Path) -> Option<PathBuf> {
    EXTENSIONS
        .iter()
        .map(|ext| sidecar_path(photo, ext))
        .find(|path| fs::symlink_metadata(path).is_ok_and(|m| m.is_file()))
}

/// The empty sidecar next to the copy at `photo`, which a power cut can
/// leave on FAT and which is not ours to remove.
pub(crate) fn empty_one(photo: &Path) -> Option<PathBuf> {
    EXTENSIONS
        .iter()
        .map(|ext| sidecar_path(photo, ext))
        .find(|path| fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == 0))
}

/// An error of the sidecar of the copy at `photo` for the log: an empty
/// sidecar in the way is named, so that it can be removed.
pub(crate) fn issue(error: &CopyError, photo: &Path) -> String {
    match (error, empty_one(photo)) {
        (CopyError::TargetExists, Some(empty)) => format!("sidecar_empty: {}", empty.display()),
        _ => format!("sidecar: {}", error.system_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy::RealFs;
    use crate::metadata::Metadata;
    use crate::testutil::TestDir;
    use std::io;

    /// The issue of an XMP file that cannot be written keeps what the
    /// system said, not the words of the copying of the app.
    #[test]
    fn an_xmp_file_that_cannot_be_written_says_what_the_system_said() {
        let dir = TestDir::new();
        let error = CopyError::Target(io::Error::from_raw_os_error(libc::EACCES));
        let issue = issue(&error, &dir.path().join("P1.JPG"));
        let said = io::Error::from_raw_os_error(libc::EACCES).to_string();
        assert_eq!(issue, format!("sidecar: {said}"));
    }

    fn template() -> Template {
        Template {
            author: "Anna <Kowalska> & syn".to_owned(),
            rights: "© 2026".to_owned(),
            keywords: " Hel, plaża ,, morze ".to_owned(),
            place: "Hel".to_owned(),
            description: "Sesja: {session}".to_owned(),
        }
    }

    #[test]
    fn exiv2_reads_what_the_packet_says() {
        if let Err(e) = crate::metadata::init() {
            crate::test_env::skip("exiv2_reads_what_the_packet_says", &e.to_string());
            return;
        }
        let text = packet(&template(), "Spacer");
        let xmp = Metadata::open_buf(text.as_bytes()).unwrap();
        let tag = |name: &str| xmp.tag_string(name).unwrap().unwrap_or_default();
        assert_eq!(tag("Xmp.dc.creator"), "Anna <Kowalska> & syn");
        assert!(tag("Xmp.dc.rights").contains("© 2026"));
        assert_eq!(tag("Xmp.dc.subject"), "Hel, plaża, morze");
        assert!(tag("Xmp.dc.description").contains("Sesja: Spacer"));
        assert_eq!(tag("Xmp.iptc.Location"), "Hel");
    }

    #[test]
    fn an_empty_field_leaves_no_element() {
        let only = Template {
            author: "A".to_owned(),
            ..Template::default()
        };
        let text = packet(&only, "x");
        assert!(text.contains("dc:creator"));
        for absent in ["dc:rights", "dc:subject", "dc:description", "Location"] {
            assert!(!text.contains(&format!("<{absent}")), "{absent}");
        }
        assert!(Template::default().is_empty());
        assert!(!only.is_empty());
    }

    #[test]
    fn the_template_survives_the_database() {
        let original = template();
        assert_eq!(Template::from_stored(&original.stored()), original);
        let broken = Template {
            author: "a\nb".to_owned(),
            ..Template::default()
        };
        assert_eq!(Template::from_stored(&broken.stored()).author, "a b");
    }

    #[test]
    fn a_sidecar_is_named_as_in_kadr_and_the_photo_stays() {
        let dir = TestDir::new();
        let photo = dir.write("P1.JPG", b"the photo");
        write(&RealFs, &photo, &template(), "Spacer", ".tmp.xmp").unwrap();
        assert_eq!(fs::read(&photo).unwrap(), b"the photo");
        let text = fs::read_to_string(dir.path().join("P1.JPG.xmp")).unwrap();
        assert!(text.contains("Sesja: Spacer"));
        assert!(!dir.path().join(".tmp.xmp").exists());
    }

    #[test]
    fn a_sidecar_already_there_is_never_replaced() {
        let dir = TestDir::new();
        let photo = dir.write("P1.JPG", b"x");
        for name in ["P1.JPG.xmp", "P1.JPG.XMP"] {
            let existing = dir.write(name, b"from Kadr");
            write(&RealFs, &photo, &template(), "", ".tmp.xmp").unwrap();
            assert_eq!(fs::read(&existing).unwrap(), b"from Kadr");
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2, "{name}");
            fs::remove_file(existing).unwrap();
        }
    }

    #[test]
    fn an_empty_sidecar_is_kept_and_does_not_count() {
        let dir = TestDir::new();
        let photo = dir.write("P1.JPG", b"x");
        let existing = dir.write("P1.JPG.xmp", b"");
        assert!(write(&RealFs, &photo, &template(), "", ".tmp.xmp").is_err());
        assert_eq!(fs::read(&existing).unwrap(), b"");
        assert!(!dir.path().join(".tmp.xmp").exists());
    }

    #[test]
    fn a_temporary_file_left_by_a_crash_does_not_stop_the_sidecar() {
        let dir = TestDir::new();
        let photo = dir.write("P1.JPG", b"x");
        dir.write(".tmp.xmp", b"cut");
        write(&RealFs, &photo, &template(), "Spacer", ".tmp.xmp").unwrap();
        let text = fs::read_to_string(dir.path().join("P1.JPG.xmp")).unwrap();
        assert!(text.contains("Sesja: Spacer"));
        assert!(!dir.path().join(".tmp.xmp").exists());
    }

    /// Another program writes the sidecar just before the rename.
    struct WritesFirst;

    impl Fs for WritesFirst {
        fn rename_no_replace(&self, from: &Path, to: &Path) -> io::Result<()> {
            fs::write(to, b"theirs")?;
            RealFs.rename_no_replace(from, to)
        }
    }

    #[test]
    fn a_sidecar_that_appears_meanwhile_stays() {
        let dir = TestDir::new();
        let photo = dir.write("P1.JPG", b"x");
        write(&WritesFirst, &photo, &template(), "", ".tmp.xmp").unwrap();
        assert_eq!(fs::read(dir.path().join("P1.JPG.xmp")).unwrap(), b"theirs");
        assert!(!dir.path().join(".tmp.xmp").exists());
    }
}
