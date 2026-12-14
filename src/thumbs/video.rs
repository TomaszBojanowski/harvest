// SPDX-License-Identifier: GPL-3.0-or-later

//! The first frame of a video, through GStreamer: a `playbin` without
//! sound, paused on its first frame, which `convert-sample` hands over as
//! RGBA at the width of a thumbnail (as Totem's thumbnailer does). It reads
//! a descriptor of ours through `fd://`, as a `file://` would open the file
//! in a way that updates its time of access (`crate::source_file`).

use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::OnceLock;

use gstreamer as gst;
use gstreamer::prelude::*;
use image::{DynamicImage, RgbImage};

use super::ThumbError;

/// A video whose first frame takes longer is given up.
const TIMEOUT_SECONDS: u64 = 10;

fn init() -> Result<(), ThumbError> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| gst::init().map_err(|e| e.to_string()))
        .clone()
        .map_err(ThumbError::Video)
}

fn video_error(e: impl std::fmt::Display) -> ThumbError {
    ThumbError::Video(e.to_string())
}

pub(super) fn first_frame(path: &Path, width: u32) -> Result<DynamicImage, ThumbError> {
    init()?;
    // Stays open until the pipeline has stopped, below.
    let file = crate::source_file::open(path)?;
    let uri = format!("fd://{}", file.as_raw_fd());
    let playbin = gst::ElementFactory::make("playbin")
        .property("uri", uri.as_str())
        .property(
            "video-sink",
            gst::ElementFactory::make("fakesink")
                .build()
                .map_err(video_error)?,
        )
        .build()
        .map_err(video_error)?;
    // The picture only: no sound, no subtitles to decode.
    playbin.set_property_from_str("flags", "video");
    let frame = paused_frame(&playbin, width);
    let _ = playbin.set_state(gst::State::Null);
    drop(file);
    frame
}

fn paused_frame(playbin: &gst::Element, width: u32) -> Result<DynamicImage, ThumbError> {
    playbin.set_state(gst::State::Paused).map_err(video_error)?;
    let bus = playbin.bus().ok_or_else(|| video_error("no bus"))?;
    let message = bus.timed_pop_filtered(
        gst::ClockTime::from_seconds(TIMEOUT_SECONDS),
        &[gst::MessageType::AsyncDone, gst::MessageType::Error],
    );
    match message.as_ref().map(|m| m.view()) {
        Some(gst::MessageView::AsyncDone(_)) => {}
        Some(gst::MessageView::Error(e)) => return Err(video_error(e.error())),
        _ => return Err(video_error("no frame in time")),
    }

    let caps = gst::Caps::builder("video/x-raw")
        .field("format", "RGBA")
        .field("width", width as i32)
        .field("pixel-aspect-ratio", gst::Fraction::new(1, 1))
        .build();
    let sample = playbin
        .emit_by_name::<Option<gst::Sample>>("convert-sample", &[&caps])
        .ok_or_else(|| video_error("cannot convert the frame"))?;
    let structure = sample
        .caps()
        .and_then(|c| c.structure(0).map(|s| s.to_owned()))
        .ok_or_else(|| video_error("a frame without caps"))?;
    let width = structure.get::<i32>("width").map_err(video_error)?;
    let height = structure.get::<i32>("height").map_err(video_error)?;
    let (width, height) = (
        u32::try_from(width).map_err(video_error)?,
        u32::try_from(height).map_err(video_error)?,
    );
    let buffer = sample
        .buffer()
        .ok_or_else(|| video_error("a frame without data"))?;
    let map = buffer.map_readable().map_err(video_error)?;
    // RGBA rows have no padding.
    let pixels = width as usize * height as usize;
    if map.len() < pixels * 4 {
        return Err(video_error("a frame too short"));
    }
    let rgb: Vec<u8> = map[..pixels * 4]
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    RgbImage::from_raw(width, height, rgb)
        .map(DynamicImage::ImageRgb8)
        .ok_or_else(|| video_error("a frame of a wrong size"))
}

#[cfg(test)]
mod tests {
    use super::super::THUMB_SIZE;
    use super::*;
    use crate::test_env;

    /// GStreamer has a decoder of H.264, the codec of the video on the
    /// test card.
    fn decodes_h264() -> bool {
        let h264 = gst::Caps::new_empty_simple("video/x-h264");
        gst::ElementFactory::factories_with_type(
            gst::ElementFactoryType::DECODER | gst::ElementFactoryType::MEDIA_VIDEO,
            gst::Rank::MARGINAL,
        )
        .iter()
        .any(|factory| factory.can_sink_any_caps(&h264))
    }

    #[test]
    fn the_first_frame_of_the_video_on_the_test_card() {
        let test = "the_first_frame_of_the_video_on_the_test_card";
        if let Err(e) = init() {
            test_env::skip(test, &e.to_string());
            return;
        }
        if !decodes_h264() {
            test_env::skip(test, "GStreamer has no decoder of H.264");
            return;
        }
        let video = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/karta/DCIM/100TEST/P1000003.MP4");
        let frame = first_frame(&video, THUMB_SIZE).unwrap();
        // The video is 160×90; the frame comes at the width of a thumbnail.
        assert_eq!(
            (frame.width(), frame.height()),
            (THUMB_SIZE, THUMB_SIZE * 9 / 16)
        );
    }
}
