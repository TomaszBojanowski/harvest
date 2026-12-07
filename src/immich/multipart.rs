// SPDX-License-Identifier: GPL-3.0-or-later

//! The body of an upload: the fields, then the file as it is read from the
//! disk, so that a film does not go through the memory. The sum of what is
//! sent is compared with that of the import before the end of the body is
//! sent: a copy that changed is never taken by the server (PLAN.md 4.9).

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sha1::{Digest, Sha1};

use crate::copy::hex;
use crate::{sidecar, source_file};

/// The most bytes a sidecar is taken to have: it is read into the memory.
const MAX_SIDECAR: u64 = 16 << 20;

/// Why the body was not sent whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Broken {
    /// The copy is not at its place.
    Missing,
    /// The copy is not the one the import verified.
    Changed,
    /// The copy cannot be read.
    Unreadable,
    /// Its sidecar cannot be read, is empty or too large to be one.
    Sidecar,
    /// The upload was told to stop.
    Stopped,
}

/// Reads as the body of a request.
pub(super) struct Body<'a> {
    head: io::Cursor<Vec<u8>>,
    file: File,
    left: u64,
    sum: Sha1,
    sha1: &'a str,
    checked: bool,
    tail: io::Cursor<Vec<u8>>,
    length: u64,
    watch: &'a dyn Watch,
    broken: Option<Broken>,
}

/// What an upload is asked and tells while it goes.
pub(crate) trait Watch {
    /// It is to stop.
    fn stops(&self) -> bool;
    /// So many bytes of the file more are on their way.
    fn sent(&self, bytes: u64);
}

impl<'a> Body<'a> {
    /// The body with `fields`, the sidecar of the file at `copy` if it has
    /// one, and the file, of `size` bytes with the sum `sha1`, as the field
    /// `assetData` named `name`.
    pub(super) fn new(
        fields: &[(&str, &str)],
        name: &str,
        copy: &Path,
        size: u64,
        sha1: &'a str,
        watch: &'a dyn Watch,
    ) -> Result<Self, Broken> {
        let file = source_file::open(copy).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Broken::Missing,
            _ => Broken::Unreadable,
        })?;
        let meta = file.metadata().map_err(|_| Broken::Unreadable)?;
        if !meta.is_file() || meta.len() != size {
            return Err(Broken::Changed);
        }
        let boundary = boundary(sha1);
        let mut head = Vec::new();
        // First: after the field `filename` the server takes that for its
        // name, and refuses it as no sidecar.
        if let Some(sidecar) = sidecar::of(copy) {
            let packet = read_sidecar(&sidecar)?;
            let name = sidecar.file_name().unwrap_or_default().to_string_lossy();
            head.extend_from_slice(&file_head(&boundary, "sidecarData", &name));
            head.extend_from_slice(&packet);
            head.extend_from_slice(b"\r\n");
        }
        for (field, value) in fields {
            head.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n\
                     {value}\r\n"
                )
                .as_bytes(),
            );
        }
        head.extend_from_slice(&file_head(&boundary, "assetData", name));
        let tail = format!("\r\n--{boundary}--\r\n").into_bytes();
        Ok(Self {
            length: head.len() as u64 + size + tail.len() as u64,
            head: io::Cursor::new(head),
            file,
            left: size,
            sum: Sha1::new(),
            sha1,
            checked: false,
            tail: io::Cursor::new(tail),
            watch,
            broken: None,
        })
    }

    /// Its length, known before it is sent.
    pub(super) fn length(&self) -> u64 {
        self.length
    }

    pub(super) fn content_type(&self) -> String {
        format!("multipart/form-data; boundary={}", boundary(self.sha1))
    }

    /// Why it was not sent whole, if that is its own doing.
    pub(super) fn broken(&self) -> Option<Broken> {
        self.broken
    }

    fn fail(&mut self, broken: Broken) -> io::Error {
        self.broken = Some(broken);
        io::Error::other("the upload was broken off")
    }

    /// The file is read to its end, and it is the one of the import: no
    /// byte more, and the same sum.
    fn check(&mut self) -> io::Result<()> {
        let more = self.file.read(&mut [0]);
        let more = more.map_err(|_| self.fail(Broken::Unreadable))?;
        let sum = std::mem::take(&mut self.sum).finalize();
        if more > 0 || hex(&sum) != self.sha1 {
            return Err(self.fail(Broken::Changed));
        }
        self.checked = true;
        Ok(())
    }
}

impl Read for Body<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.watch.stops() {
            return Err(self.fail(Broken::Stopped));
        }
        let read = self.head.read(buffer)?;
        if read > 0 {
            return Ok(read);
        }
        if self.left > 0 {
            let most = usize::try_from(self.left).map_or(buffer.len(), |l| l.min(buffer.len()));
            let read = self.file.read(&mut buffer[..most]);
            return match read {
                Ok(0) => Err(self.fail(Broken::Changed)),
                Ok(read) => {
                    self.left -= read as u64;
                    self.sum.update(&buffer[..read]);
                    self.watch.sent(read as u64);
                    Ok(read)
                }
                Err(_) => Err(self.fail(Broken::Unreadable)),
            };
        }
        if !self.checked {
            self.check()?;
        }
        self.tail.read(buffer)
    }
}

/// The head of the part of a file.
fn file_head(boundary: &str, field: &str, name: &str) -> Vec<u8> {
    format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; \
         filename=\"{}\"\r\nContent-Type: application/octet-stream\r\n\r\n",
        quoted(name)
    )
    .into_bytes()
}

/// The bytes of a sidecar. Without them the file does not go: the server
/// would not take them later.
fn read_sidecar(path: &Path) -> Result<Vec<u8>, Broken> {
    let mut packet = Vec::new();
    source_file::open(path)
        .and_then(|file| file.take(MAX_SIDECAR + 1).read_to_end(&mut packet))
        .map_err(|_| Broken::Sidecar)?;
    if packet.is_empty() || packet.len() as u64 > MAX_SIDECAR {
        return Err(Broken::Sidecar);
    }
    Ok(packet)
}

/// What is between the parts: the sum of a file is not in it.
fn boundary(sha1: &str) -> String {
    format!("harvest-{sha1}")
}

/// A name as a browser writes it in the head of a part.
fn quoted(name: &str) -> String {
    name.replace('"', "%22")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::testutil::TestDir;

    /// Stops after so many reads, and counts the bytes.
    struct Watched {
        reads: Cell<usize>,
        bytes: Cell<u64>,
    }

    impl Watched {
        fn stopping_after(reads: usize) -> Self {
            Self {
                reads: Cell::new(reads),
                bytes: Cell::new(0),
            }
        }

        fn going_on() -> Self {
            Self::stopping_after(usize::MAX)
        }
    }

    impl Watch for Watched {
        fn stops(&self) -> bool {
            let left = self.reads.get();
            self.reads.set(left.saturating_sub(1));
            left == 0
        }

        fn sent(&self, bytes: u64) {
            self.bytes.set(self.bytes.get() + bytes);
        }
    }

    const BYTES: &[u8] = b"the bytes of a photo";
    const SHA1: &str = "0000000000000000000000000000000000000000";

    fn sum(bytes: &[u8]) -> String {
        hex(&Sha1::digest(bytes))
    }

    fn whole(body: &mut Body<'_>) -> Result<Vec<u8>, Option<Broken>> {
        let mut read = Vec::new();
        match body.read_to_end(&mut read) {
            Ok(_) => Ok(read),
            Err(_) => Err(body.broken()),
        }
    }

    #[test]
    fn a_sidecar_goes_before_the_fields() {
        let dir = TestDir::new();
        let copy = dir.write("a.JPG", BYTES);
        let sidecar = dir.write("a.JPG.xmp", b"<x:xmpmeta/>");
        let sha1 = sum(BYTES);
        let fields = [("filename", "a.JPG")];
        let go_on = Watched::going_on();
        let size = BYTES.len() as u64;
        let body = || Body::new(&fields, "a.JPG", &copy, size, &sha1, &go_on);
        let mut first = body().unwrap();
        let length = first.length();
        let sent = whole(&mut first).unwrap();
        assert_eq!(sent.len() as u64, length);
        let text = String::from_utf8(sent).unwrap();
        let start = format!(
            "--harvest-{sha1}\r\nContent-Disposition: form-data; name=\"sidecarData\"; \
             filename=\"a.JPG.xmp\"\r\nContent-Type: application/octet-stream\r\n\r\n\
             <x:xmpmeta/>\r\n--harvest-{sha1}\r\nContent-Disposition: form-data; \
             name=\"filename\"\r\n"
        );
        assert!(text.starts_with(&start), "{text}");
        assert_eq!(go_on.bytes.get(), size);
        // Not without it, when it is there and cannot go.
        std::fs::write(&sidecar, b"").unwrap();
        assert!(matches!(body(), Err(Broken::Sidecar)));
        let large = File::create(&sidecar).unwrap();
        large.set_len(MAX_SIDECAR + 1).unwrap();
        assert!(matches!(body(), Err(Broken::Sidecar)));
        std::fs::remove_file(&sidecar).unwrap();
        std::fs::create_dir(&sidecar).unwrap();
        assert!(body().is_ok());
    }

    #[test]
    fn the_body_has_the_fields_and_the_file_byte_for_byte() {
        let dir = TestDir::new();
        let copy = dir.write("a.JPG", BYTES);
        let sha1 = sum(BYTES);
        let fields = [("filename", "zdjęcie.JPG")];
        let go_on = Watched::going_on();
        let size = BYTES.len() as u64;
        let mut body = Body::new(&fields, "a \"b\".JPG", &copy, size, &sha1, &go_on).unwrap();
        let length = body.length();
        assert_eq!(
            body.content_type(),
            format!("multipart/form-data; boundary=harvest-{sha1}")
        );
        let sent = whole(&mut body).unwrap();
        assert_eq!(sent.len() as u64, length);
        assert_eq!(go_on.bytes.get(), size);
        let text = String::from_utf8(sent).unwrap();
        assert_eq!(
            text,
            format!(
                "--harvest-{sha1}\r\nContent-Disposition: form-data; name=\"filename\"\r\n\r\n\
                 zdjęcie.JPG\r\n--harvest-{sha1}\r\nContent-Disposition: form-data; \
                 name=\"assetData\"; filename=\"a %22b%22.JPG\"\r\n\
                 Content-Type: application/octet-stream\r\n\r\nthe bytes of a photo\r\n\
                 --harvest-{sha1}--\r\n"
            )
        );
    }

    /// Whatever happened to the copy, the end of the body is not sent.
    #[test]
    fn a_copy_that_changed_is_not_sent_whole() {
        let dir = TestDir::new();
        let copy = dir.write("a.JPG", BYTES);
        let size = BYTES.len() as u64;
        let go_on = Watched::going_on();
        // Another sum, as after a change of a byte.
        let mut body = Body::new(&[], "a", &copy, size, SHA1, &go_on).unwrap();
        assert_eq!(whole(&mut body), Err(Some(Broken::Changed)));
        // Another size.
        let sha1 = sum(BYTES);
        for size in [size - 1, size + 1] {
            let broken = Body::new(&[], "a", &copy, size, &sha1, &go_on).err();
            assert_eq!(broken, Some(Broken::Changed));
        }
        // Cut or longer while it is read.
        let mut body = Body::new(&[], "a", &copy, size, &sha1, &go_on).unwrap();
        std::fs::write(&copy, &BYTES[..5]).unwrap();
        assert_eq!(whole(&mut body), Err(Some(Broken::Changed)));
        std::fs::write(&copy, BYTES).unwrap();
        let mut body = Body::new(&[], "a", &copy, size, &sha1, &go_on).unwrap();
        std::fs::write(&copy, [BYTES, b"!"].concat()).unwrap();
        assert_eq!(whole(&mut body), Err(Some(Broken::Changed)));
        // Not there, or not a file.
        let gone = dir.path().join("gone.JPG");
        let broken = Body::new(&[], "a", &gone, size, &sha1, &go_on).err();
        assert_eq!(broken, Some(Broken::Missing));
        let broken = Body::new(&[], "a", dir.path(), size, &sha1, &go_on).err();
        assert_eq!(broken, Some(Broken::Changed));
    }

    #[test]
    fn an_upload_told_to_stop_is_broken_off() {
        let dir = TestDir::new();
        let copy = dir.write("a.JPG", BYTES);
        let sha1 = sum(BYTES);
        let stop = Watched::stopping_after(2);
        let size = BYTES.len() as u64;
        let mut body = Body::new(&[], "a", &copy, size, &sha1, &stop).unwrap();
        assert_eq!(whole(&mut body), Err(Some(Broken::Stopped)));
    }
}
