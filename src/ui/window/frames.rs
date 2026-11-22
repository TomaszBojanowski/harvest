// SPDX-License-Identifier: GPL-3.0-or-later

//! Debug builds only: with `HARVEST_DEBUG_FRAMES=FOLDER`, each scroll of the
//! list of shots (a drag at its edge, the wheel, the scroll bar, the keys)
//! is recorded frame by frame. Each frame in which the list moved is a line
//! of `FOLDER/frames-SECONDS.txt`: the time since the frame before, then
//! the time the frame took to update, lay out and draw, in milliseconds;
//! the median, the 95th percentile and the longest of both go to stderr. A
//! scroll ends half a second after the list last moved. While the wheel
//! turns slower than the frames come, the time since the frame before
//! includes the wait for it; the time of the frame does not.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib};

use super::HarvestWindow;

/// How long the list stays put before a scroll ends.
const QUIET: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Recording {
    /// The frame clock of the window and the handlers on it, while a
    /// scroll is recorded.
    clock: Option<(gdk::FrameClock, Vec<glib::SignalHandlerId>)>,
    /// When the frame being made started.
    started: Option<Instant>,
    /// The time of the frame before, in microseconds.
    previous: Option<i64>,
    /// The list moved since the frame before.
    moved: bool,
    last_move: Option<Instant>,
    /// The frames in which the list moved: the time since the frame
    /// before and the time of the frame, in milliseconds.
    frames: Vec<(f64, f64)>,
}

impl HarvestWindow {
    pub(super) fn setup_frames(&self) {
        let Some(folder) = std::env::var_os("HARVEST_DEBUG_FRAMES") else {
            return;
        };
        let folder = PathBuf::from(folder);
        let recording: Rc<RefCell<Recording>> = Rc::default();
        let window = self.downgrade();
        self.imp()
            .list_scroll
            .vadjustment()
            .connect_value_changed(move |_| {
                if let Some(window) = window.upgrade() {
                    moved(&window, &recording, &folder);
                }
            });
    }
}

/// The list moved: a scroll starts, or goes on.
fn moved(window: &HarvestWindow, recording: &Rc<RefCell<Recording>>, folder: &Path) {
    let mut r = recording.borrow_mut();
    r.moved = true;
    r.last_move = Some(Instant::now());
    if r.clock.is_some() {
        return;
    }
    let Some(clock) = window.frame_clock() else {
        return;
    };
    let weak = Rc::downgrade(recording);
    let before = clock.connect_before_paint(move |_| {
        if let Some(r) = weak.upgrade() {
            r.borrow_mut().started = Some(Instant::now());
        }
    });
    let weak = Rc::downgrade(recording);
    let after = clock.connect_after_paint(move |clock| {
        let Some(r) = weak.upgrade() else {
            return;
        };
        let mut r = r.borrow_mut();
        let now = clock.frame_time();
        let took = r.started.take().map(|s| s.elapsed().as_secs_f64() * 1000.0);
        let since = r.previous.replace(now).map(|p| (now - p) as f64 / 1000.0);
        if std::mem::take(&mut r.moved)
            && let (Some(since), Some(took)) = (since, took)
        {
            r.frames.push((since, took));
        }
    });
    r.clock = Some((clock, vec![before, after]));
    let weak = Rc::downgrade(recording);
    let folder = folder.to_owned();
    glib::timeout_add_local(Duration::from_millis(100), move || {
        let Some(recording) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let mut r = recording.borrow_mut();
        if r.last_move.is_some_and(|t| t.elapsed() < QUIET) {
            return glib::ControlFlow::Continue;
        }
        if let Some((clock, ids)) = r.clock.take() {
            for id in ids {
                clock.disconnect(id);
            }
        }
        let frames = std::mem::take(&mut r.frames);
        *r = Recording::default();
        drop(r);
        report(&frames, &folder);
        glib::ControlFlow::Break
    });
}

fn report(frames: &[(f64, f64)], folder: &Path) {
    if frames.is_empty() {
        return;
    }
    let lines: String = frames
        .iter()
        .map(|(since, took)| format!("{since:.3} {took:.3}\n"))
        .collect();
    let seconds = glib::DateTime::now_local().map_or(0, |now| now.to_unix());
    let path = folder.join(format!("frames-{seconds}.txt"));
    if let Err(e) = std::fs::write(&path, lines) {
        eprintln!("harvest: cannot write {}: {e}", path.display());
    }
    let sorted = |pick: fn(&(f64, f64)) -> f64| {
        let mut ms: Vec<f64> = frames.iter().map(pick).collect();
        ms.sort_by(f64::total_cmp);
        let at = |q: f64| ms[((ms.len() - 1) as f64 * q).round() as usize];
        format!(
            "median {:.1} ms, p95 {:.1} ms, longest {:.1} ms",
            at(0.5),
            at(0.95),
            at(1.0)
        )
    };
    eprintln!(
        "harvest: {} frames scrolled: since the frame before {}; the frame itself {} ({})",
        frames.len(),
        sorted(|f| f.0),
        sorted(|f| f.1),
        path.display()
    );
}
