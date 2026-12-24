# Test card

`karta/` is a small camera card for the tour of the window (`tests/tour.sh`, which mounts a copy
of it as the card TESTCARD and adds it as a folder) and for the tests of the code.

| File in `DCIM/100TEST/` | What it is |
|---|---|
| `P1000001.JPG` | JPEG of 240×160 with EXIF (taken at 10:00) and an MPF preview of 150×100 |
| `P1000002.JPG`, `P1000002.RW2` | a RAW+JPG pair taken at 10:05; the RW2 has only IFD0 with the JPEG in `JpgFromRaw` (0x002E), whose EXIF has the date |
| `P1000003.MP4` | a second of 160×90 H.264 (constrained baseline, which openh264 and libav decode), made at 08:10 UTC |
| `P1000004.JPG` | JPEG without EXIF: its time is that of the file (“~”) |

`build-aux/test-card.py tests/fixtures/karta/DCIM/100TEST` makes the card again: gradients of
ImageMagick and the test pattern `testsrc2` of FFmpeg, the EXIF written by ExifTool, the MPF
segment and the RW2 laid out as in `src/jpeg/testutil.rs`.

# Video that names its camera

`film/P1000005.MP4` is the video of the card with the boxes in the order a Lumix S5II writes them and
its model in `moov/udta/PANA`, made at 09:01 UTC. It is not on the test card.
`build-aux/test-video.py tests/fixtures/karta/DCIM/100TEST/P1000003.MP4 tests/fixtures/film/P1000005.MP4`
makes it again.

# Photos of a phone

`telefon/IMG_0001.HEIC` is a photo of 640×400, red on the left and blue on the right, stored on its
side (`irot`), so 400×640 once shown: red above blue. It is not on the test card.
`build-aux/test-heic.py tests/fixtures/telefon/IMG_0001.HEIC` makes it again, with an encoder of HEVC
for libheif.

`telefon/IMG_0002.PNG` is a screenshot of 320×640, red above blue, with an EXIF date and, as every
PNG, no preview of its own:
`magick -size 320x320 'xc:#c81e1e' 'xc:#1e1ec8' -append -strip PNG24:IMG_0002.PNG` and
`exiftool -DateTimeOriginal='2026:12:22 12:14:47' IMG_0002.PNG` make it again.

# Logs of gdb

`gdb/debug-register.log` and `gdb/registers.log` are the logs of two real runs of the tour, a test of
load and one on GitHub, in which gdb lost the app as it quit. `tests/gdb_lost_threads.py` reads them.
