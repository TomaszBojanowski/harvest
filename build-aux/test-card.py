#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Makes the test card of tests/fixtures (see its README): four shots in
# DCIM/100TEST, small enough to keep in the repository. Needs ImageMagick,
# ExifTool and FFmpeg with libx264; other versions of them give other
# bytes, but the same card.
#
# Usage: test-card.py OUT_DIR, as
#   build-aux/test-card.py tests/fixtures/karta/DCIM/100TEST

import pathlib
import struct
import subprocess
import sys
import tempfile

out = pathlib.Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)
work = pathlib.Path(tempfile.mkdtemp())


def run(*args):
    subprocess.run(args, check=True, capture_output=True)


def picture(name, size, colours):
    path = work / name
    run("magick", "-size", size, f"gradient:{colours}", "-quality", "80",
        "-sampling-factor", "2x2", "-strip", str(path))
    return path


def exif(path, when):
    run("exiftool", "-q", "-overwrite_original", f"-DateTimeOriginal={when}",
        f"-CreateDate={when}", "-Make=Panasonic", "-Model=DC-S5M2", str(path))


def segments_end(data):
    """The offset after the last APPn segment that follows SOI."""
    pos = 2
    while data[pos] == 0xFF and 0xE0 <= data[pos + 1] <= 0xEF:
        pos += 2 + struct.unpack(">H", data[pos + 2:pos + 4])[0]
    return pos


def with_mpf(main, preview):
    """MAIN with an APP2 MPF segment after its APPn segments, pointing to
    PREVIEW appended after it (attribute 0x010002: a large thumbnail)."""
    def build(main_size, preview_offset):
        entries = struct.pack("<IIIHH", 0x20030000, main_size, 0, 0, 0)
        entries += struct.pack("<IIIHH", 0x00010002, len(preview), preview_offset, 0, 0)
        ifd = struct.pack("<H", 3)
        ifd += struct.pack("<HHI4s", 0xB000, 7, 4, b"0100")
        ifd += struct.pack("<HHII", 0xB001, 4, 1, 2)
        ifd += struct.pack("<HHII", 0xB002, 7, len(entries), 8 + len(ifd) + 12 + 4)
        ifd += struct.pack("<I", 0)
        payload = b"MPF\0" + b"II*\0" + struct.pack("<I", 8) + ifd + entries
        segment = b"\xFF\xE2" + struct.pack(">H", len(payload) + 2) + payload
        at = segments_end(main)
        return main[:at] + segment + main[at:], at + 4 + 4
    draft, base = build(0, 0)
    final, base = build(len(draft), len(draft) - base)
    return final + preview


def rw2(jpeg):
    """A Panasonic RAW with only IFD0 and its JpgFromRaw (0x002E)."""
    header = b"IIU\0" + struct.pack("<I", 8)
    ifd = struct.pack("<H", 1) + struct.pack("<HHII", 0x002E, 7, len(jpeg), 8 + 2 + 12 + 4)
    ifd += struct.pack("<I", 0)
    return header + ifd + jpeg


# 1: a camera JPEG with EXIF and an MPF preview.
main = picture("1.jpg", "240x160", "#3584e4-#99c1f1")
exif(main, "2026:10:25 10:00:00")
preview = picture("1p.jpg", "150x100", "#3584e4-#99c1f1").read_bytes()
(out / "P1000001.JPG").write_bytes(with_mpf(main.read_bytes(), preview))

# 2: a RAW+JPG pair; the RAW has the date in the EXIF of its JPEG.
pair = picture("2.jpg", "240x160", "#33d17a-#f6d32d")
exif(pair, "2026:10:25 10:05:00")
(out / "P1000002.JPG").write_bytes(pair.read_bytes())
(out / "P1000002.RW2").write_bytes(rw2(pair.read_bytes()))

# 3: a video of a second, H.264 baseline (openh264 and libav decode it).
run("ffmpeg", "-y", "-loglevel", "error", "-f", "lavfi", "-i",
    "testsrc2=size=160x90:rate=10:duration=1", "-c:v", "libx264", "-profile:v", "baseline",
    "-pix_fmt", "yuv420p", "-metadata", "creation_time=2026-10-25T08:10:00Z",
    "-movflags", "+faststart", str(out / "P1000003.MP4"))

# 4: a JPEG without EXIF: its time is that of the file ("~").
plain = picture("4.jpg", "240x160", "#e66100-#f9f06b")
(out / "P1000004.JPG").write_bytes(plain.read_bytes())

for f in work.iterdir():
    f.unlink()
work.rmdir()
