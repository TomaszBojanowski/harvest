// SPDX-License-Identifier: GPL-3.0-or-later

//! The window at every size it can have, in the tour: from the narrowest to
//! a wide one and back, and from the lowest up. At each the view shown fits:
//! nothing in it asks for more than the window has, nothing is drawn past
//! its edge, and the text of the bar under the photos takes two lines at
//! most. The window has the three buttons it may have on a desktop. What
//! GTK and libadwaita say of a window too small for what it holds fails
//! the run (`tests/tour.sh`).

use super::*;

/// From one width of the window to the next.
const STEP: usize = 25;
/// The widest it gets here: the sidebar is beside the photos.
const WIDEST: i32 = 1_200;
/// The heights, from the lowest, and the widths they are tried at: the
/// narrowest and the widest of each layout.
const HEIGHTS: [i32; 5] = [0, 320, 360, 420, 500];
const WIDTHS: [i32; 6] = [0, 600, 601, 999, 1000, WIDEST];
/// How long the window may take to have a size, in milliseconds.
const RESIZED: u64 = 5_000;
/// After as many sizes at which it does not fit the others are left out.
const ENOUGH: usize = 10;
/// The buttons of the window on a desktop that shows all three.
const THREE_BUTTONS: &str = ":minimize,maximize,close";

/// What is seen at one size.
#[derive(Debug)]
pub(super) struct Fit {
    /// The width and the height of the window.
    has: (i32, i32),
    /// What is in it asks for at least that.
    needs: (i32, i32),
    /// What is drawn past its edge.
    outside: Vec<String>,
    /// The lines of the text of the bar, none when it does not show.
    lines: i32,
}

impl Fit {
    pub(super) fn holds(&self) -> bool {
        self.needs.0 <= self.has.0
            && self.needs.1 <= self.has.1
            && self.outside.is_empty()
            && self.lines <= 2
    }
}

impl Tour {
    /// Each view of the window at every size.
    pub(super) async fn sizes(&self) {
        let settings = gtk::Settings::default();
        let buttons = settings.as_ref().and_then(|s| s.gtk_decoration_layout());
        if let Some(settings) = &settings {
            settings.set_gtk_decoration_layout(Some(THREE_BUTTONS));
        }
        let stack = &self.imp().view_stack;
        for view in ["rename", "log", "import"] {
            stack.set_visible_child_name(view);
            self.fits_at_every_size(view).await;
        }
        if let Some(settings) = &settings {
            settings.set_gtk_decoration_layout(buttons.as_deref());
        }
    }

    /// The view shown, `what`, at every size; then the window has its size
    /// again.
    pub(super) async fn fits_at_every_size(&self, what: &str) {
        // With the shadow on X11, as it is set back.
        let (width, height) = self.window.default_size();
        let shadow = (width - self.window.width(), height - self.window.height());
        let least = self.window.size_request();
        let wider: Vec<i32> = (least.0..=WIDEST).step_by(STEP).collect();
        let usual = height - shadow.1;
        let widths = wider.iter().chain(wider.iter().rev());
        let mut sizes: Vec<(i32, i32)> = widths.map(|w| (*w, usual)).collect();
        for w in WIDTHS {
            sizes.extend(HEIGHTS.map(|h| (w.max(least.0), h.max(least.1))));
        }
        let mut wrong = Vec::new();
        for (w, h) in &sizes {
            self.window.set_default_size(w + shadow.0, h + shadow.1);
            next_frame(&self.window).await;
            let last = std::cell::RefCell::new(None);
            let holds = until(RESIZED, || {
                let fit = self.fit();
                let holds = fit.has == (*w, *h) && fit.holds();
                last.replace(Some(fit));
                holds
            })
            .await;
            if !holds {
                wrong.push(format!("{w}×{h}: {:?}", last.into_inner()));
                if wrong.len() == ENOUGH {
                    break;
                }
            }
        }
        self.check(
            wrong.is_empty(),
            &format!(
                "the view {what} fits in the window at each of {} sizes: {wrong:#?}",
                sizes.len()
            ),
        );
        self.window.set_default_size(width, height);
        self.expect(
            "the window has its size again",
            || (self.window.width(), self.window.height()),
            |now| *now == (width - shadow.0, height - shadow.1),
        )
        .await;
        next_frame(&self.window).await;
    }

    pub(super) fn fit(&self) -> Fit {
        let imp = self.imp();
        let content = imp.toast_overlay.upcast_ref::<gtk::Widget>();
        let least = |orientation| content.measure(orientation, -1).0;
        let has = (self.window.width(), self.window.height());
        let mut outside = Vec::new();
        past_the_edge(content, &self.window, (true, true), &mut outside);
        outside.truncate(4);
        let label = &imp.selection_label;
        Fit {
            has,
            needs: (
                least(gtk::Orientation::Horizontal),
                least(gtk::Orientation::Vertical),
            ),
            outside,
            lines: if label.is_mapped() {
                label.layout().line_count()
            } else {
                0
            },
        }
    }
}

/// The texts, pictures and buttons under `root` past the edge of `window`:
/// to its side, below it and above it, but for what scrolls that way.
fn past_the_edge(
    root: &gtk::Widget,
    window: &HarvestWindow,
    (width, height): (bool, bool),
    outside: &mut Vec<String>,
) {
    let mut child = root.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if !widget.is_mapped() {
            continue;
        }
        let seen = widget.is::<gtk::Label>()
            || widget.is::<gtk::Image>()
            || widget.is::<gtk::Button>()
            || widget.is::<gtk::CheckButton>()
            || widget.is::<Tile>();
        if let Some(at) = widget
            .compute_bounds(window)
            .filter(|at| seen && at.width() > 0.0 && at.height() > 0.0)
        {
            let (right, bottom) = (at.x() + at.width(), at.y() + at.height());
            let beside = at.x() < -0.5 || right > window.width() as f32 + 0.5;
            let below = at.y() < -0.5 || bottom > window.height() as f32 + 0.5;
            if (width && beside) || (height && below) {
                outside.push(format!(
                    "{} {:.0}…{right:.0} × {:.0}…{bottom:.0}",
                    widget.type_().name(),
                    at.x(),
                    at.y()
                ));
                // What is in it is past the edge with it.
                continue;
            }
        }
        let stays = match widget.downcast_ref::<gtk::ScrolledWindow>() {
            Some(scrolled) => {
                let (across, down) = scrolled.policy();
                (
                    width && across == gtk::PolicyType::Never,
                    height && down == gtk::PolicyType::Never,
                )
            }
            None => (width, height),
        };
        past_the_edge(&widget, window, stays, outside);
    }
}
