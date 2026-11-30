#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Makes the HEIC of tests/fixtures (see its README) with the libheif of the
# system, which needs an encoder of HEVC (x265 or kvazaar): red on the left,
# blue on the right, stored on its side. Another encoder gives other bytes,
# but the same picture.
#
# Usage: test-heic.py OUT.HEIC

import ctypes
import sys

WIDTH, HEIGHT = 640, 400
HEVC, RGB, INTERLEAVED_RGB, INTERLEAVED = 1, 1, 10, 10
# EXIF orientation 6: turned a quarter clockwise to be shown.
ORIENTATION = 6

heif = ctypes.CDLL("libheif.so.1")


class Error(ctypes.Structure):
    _fields_ = [("code", ctypes.c_int), ("subcode", ctypes.c_int), ("message", ctypes.c_char_p)]


class Options(ctypes.Structure):
    # The head of heif_encoding_options, up to its version 5.
    _fields_ = [
        ("version", ctypes.c_uint8),
        ("save_alpha_channel", ctypes.c_uint8),
        ("macos_workaround", ctypes.c_uint8),
        ("save_two_colr_boxes", ctypes.c_uint8),
        ("output_nclx_profile", ctypes.c_void_p),
        ("macos_no_nclx", ctypes.c_uint8),
        ("image_orientation", ctypes.c_int),
    ]


def check(error):
    if error.code:
        sys.exit(f"libheif: {error.message.decode()}")


for name in ("heif_context_get_encoder_for_format", "heif_image_create", "heif_image_add_plane",
             "heif_encoder_set_lossy_quality", "heif_context_encode_image",
             "heif_context_write_to_file"):
    getattr(heif, name).restype = Error
heif.heif_context_alloc.restype = ctypes.c_void_p
heif.heif_encoding_options_alloc.restype = ctypes.POINTER(Options)
heif.heif_image_get_plane.restype = ctypes.POINTER(ctypes.c_uint8)

context = ctypes.c_void_p(heif.heif_context_alloc())
encoder = ctypes.c_void_p()
check(heif.heif_context_get_encoder_for_format(context, HEVC, ctypes.byref(encoder)))
check(heif.heif_encoder_set_lossy_quality(encoder, 60))
image = ctypes.c_void_p()
check(heif.heif_image_create(WIDTH, HEIGHT, RGB, INTERLEAVED_RGB, ctypes.byref(image)))
check(heif.heif_image_add_plane(image, INTERLEAVED, WIDTH, HEIGHT, 8))
stride = ctypes.c_int()
plane = heif.heif_image_get_plane(image, INTERLEAVED, ctypes.byref(stride))
row = bytes((200, 30, 30)) * (WIDTH // 2) + bytes((30, 30, 200)) * (WIDTH // 2)
for y in range(HEIGHT):
    ctypes.memmove(ctypes.addressof(plane.contents) + y * stride.value, row, len(row))
options = heif.heif_encoding_options_alloc()
options.contents.image_orientation = ORIENTATION
check(heif.heif_context_encode_image(context, image, encoder, options, None))
check(heif.heif_context_write_to_file(context, sys.argv[1].encode()))
