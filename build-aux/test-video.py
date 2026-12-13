#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Makes a video that names its camera, laid out as a Lumix S5II writes it:
# ftyp, moov with mvhd, the tracks and udta/PANA, then meta, free, skip and
# mdat. The picture is that of the video of the test card; nothing in it
# comes from a camera but the order of the boxes and where the model is.
# The PANA of a camera has a preview of 2 MB after it, here there are zeros.
#
# Usage: test-video.py VIDEO_OF_THE_CARD OUT, as
#   build-aux/test-video.py tests/fixtures/karta/DCIM/100TEST/P1000003.MP4 \
#       tests/fixtures/film/P1000005.MP4

import calendar
import pathlib
import struct
import sys

MODEL = b"DC-S5M2"
MADE = calendar.timegm((2026, 10, 25, 9, 1, 0)) + 2_082_844_800  # since 1904


def boxes(data):
    """The boxes in DATA: each its type and its contents."""
    pos, found = 0, []
    while pos < len(data):
        size, kind = struct.unpack(">I4s", data[pos:pos + 8])
        found.append((kind, data[pos + 8:pos + size]))
        pos += size
    return found


def box(kind, contents):
    return struct.pack(">I4s", len(contents) + 8, kind) + contents


def moved(data, by):
    """The contents of a box with its chunk offsets (stco) moved by BY."""
    out = b""
    for kind, contents in boxes(data):
        if kind in (b"trak", b"mdia", b"minf", b"stbl"):
            contents = moved(contents, by)
        elif kind == b"stco":
            count = struct.unpack(">I", contents[4:8])[0]
            offsets = struct.unpack(f">{count}I", contents[8:])
            contents = contents[:8] + struct.pack(f">{count}I", *(o + by for o in offsets))
        out += box(kind, contents)
    return out


source = pathlib.Path(sys.argv[1]).read_bytes()
parts = boxes(source)
inside = dict(parts)
was = source.index(box(b"mdat", inside[b"mdat"]))
times = struct.pack(">II", MADE, MADE)
pana = b"\xa0\x07\x10\0" + bytes(8) + MODEL.ljust(16, b"\0") + bytes(4096 - 28)
after = box(b"meta", bytes(4) + box(b"hdlr", bytes(8) + b"psmd" + bytes(12)))
after += box(b"free", bytes(64)) + box(b"skip", bytes(64))


def movie(by):
    made = b""
    for kind, contents in boxes(moved(inside[b"moov"], by)):
        if kind == b"mvhd":
            contents = contents[:4] + times + contents[12:]
        if kind != b"udta":
            made += box(kind, contents)
    return box(b"ftyp", inside[b"ftyp"]) + box(b"moov", made + box(b"udta", box(b"PANA", pana))) + after


start = movie(len(movie(0)) - was)
pathlib.Path(sys.argv[2]).write_bytes(start + box(b"mdat", inside[b"mdat"]))
