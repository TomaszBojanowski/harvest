// SPDX-License-Identifier: GPL-3.0-or-later

//! A progress bar that moves to its value in 250 ms instead of jumping
//! there: the bars of the import, of the upload and of the
//! deletion from the card. It moves forward from where it is shown; a value
//! below that waits, so that the bar never goes back, but where a run
//! starts it shows its value at once. With the animations
//! of the system off it shows each value at once, as an animation of
//! libadwaita then ends at once. The numbers beside a bar are not moved:
//! they say the values.

use std::cell::RefCell;

use adw::prelude::*;
use gtk::glib;

/// How long a bar takes to its new value.
const DURATION_MS: u32 = 250;

/// How a bar goes to a value.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Move {
    /// It stays where it is.
    Stay,
    /// It shows the value at once.
    At(f64),
    /// It moves from the first value to the second.
    From(f64, f64),
}

/// How a bar that shows `shown` goes to `wanted`, a fraction: at once
/// when `now`, forward from where it is, and never back.
fn move_for(shown: f64, wanted: f64, now: bool) -> Move {
    let wanted = if wanted.is_finite() {
        wanted.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if now {
        Move::At(wanted)
    } else if wanted > shown {
        Move::From(shown, wanted)
    } else {
        Move::Stay
    }
}

/// The animation of a progress bar, kept by the page of the bar.
#[derive(Debug, Default)]
pub(crate) struct SmoothBar {
    animation: RefCell<Option<adw::TimedAnimation>>,
}

impl SmoothBar {
    /// `bar` moves to `fraction` from where it is shown, never back.
    pub(crate) fn set(&self, bar: &gtk::ProgressBar, fraction: f64) {
        self.go(bar, fraction, false);
    }

    /// `bar` shows `fraction` at once: where a run starts.
    pub(crate) fn set_now(&self, bar: &gtk::ProgressBar, fraction: f64) {
        self.go(bar, fraction, true);
    }

    fn go(&self, bar: &gtk::ProgressBar, fraction: f64, now: bool) {
        let mut animation = self.animation.borrow_mut();
        match move_for(bar.fraction(), fraction, now) {
            Move::Stay => {}
            Move::At(value) => {
                if let Some(animation) = animation.as_ref() {
                    animation.pause();
                }
                bar.set_fraction(value);
            }
            Move::From(from, to) => {
                let animation = animation.get_or_insert_with(|| {
                    let target = adw::CallbackAnimationTarget::new(glib::clone!(
                        #[weak]
                        bar,
                        move |value| bar.set_fraction(value)
                    ));
                    adw::TimedAnimation::new(bar, from, to, DURATION_MS, target)
                });
                animation.set_value_from(from);
                animation.set_value_to(to);
                animation.play();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Move, move_for};

    #[test]
    fn a_bar_moves_forward_and_shows_a_start_at_once() {
        assert_eq!(move_for(0.2, 0.5, false), Move::From(0.2, 0.5));
        assert_eq!(move_for(0.5, 0.5, false), Move::Stay);
        // Never back while it runs, but where a run starts.
        assert_eq!(move_for(0.5, 0.3, false), Move::Stay);
        assert_eq!(move_for(0.5, 0.3, true), Move::At(0.3));
        assert_eq!(move_for(0.0, 0.6, true), Move::At(0.6));
        // To the whole bar and no further.
        assert_eq!(move_for(0.9, 1.0, false), Move::From(0.9, 1.0));
        assert_eq!(move_for(0.9, 1.7, false), Move::From(0.9, 1.0));
        assert_eq!(move_for(0.4, f64::NAN, true), Move::At(0.0));
    }

    #[test]
    fn a_bar_never_goes_back_and_ends_whole() {
        // Each move ends where it goes, as with the animations off.
        let mut shown: f64 = 0.0;
        let mut lowest_step: f64 = 0.0;
        for wanted in [0.1, 0.35, 0.3, 0.6, 0.55, 0.9, 1.0] {
            let before = shown;
            match move_for(shown, wanted, false) {
                Move::Stay => {}
                Move::At(value) => shown = value,
                Move::From(from, to) => {
                    assert_eq!(from, shown);
                    shown = to;
                }
            }
            lowest_step = lowest_step.min(shown - before);
        }
        assert_eq!(lowest_step, 0.0);
        assert_eq!(shown, 1.0);
    }
}
