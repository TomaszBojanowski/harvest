// SPDX-License-Identifier: GPL-3.0-or-later

//! The window at every size it can have, in the tour: from the narrowest to
//! a wide one and back, and from the lowest up. At each the view shown fits:
//! nothing in it asks for more than the window has, nothing is drawn past
//! its edge, and the text of the bar under the photos takes two lines at
//! most. The window has the three buttons it may have on a desktop. What
//! GTK and libadwaita say of a window too small for what it holds fails
//! the run (`tests/tour.sh`).

use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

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
/// Days of years that are over, so the headers of their sessions have the
/// year on any day the tour runs (D26): the widest date in English, a
/// Wednesday, and the widest in Polish, a Monday.
const WIDEST_DAYS: [(i32, i32, i32); 2] = [(2020, 9, 30), (2023, 10, 30)];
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
        self.size_again((width, height), shadow).await;
    }

    /// The window has the default size `size` again, `shadow` of it around
    /// what it shows.
    async fn size_again(&self, size: (i32, i32), shadow: (i32, i32)) {
        self.window.set_default_size(size.0, size.1);
        self.expect(
            "the window has its size again",
            || (self.window.width(), self.window.height()),
            |now| *now == (size.0 - shadow.0, size.1 - shadow.1),
        )
        .await;
        next_frame(&self.window).await;
    }

    /// Sessions with the widest dates fit at every size, also with a part of
    /// their shots or all of them imported already. In a narrow window a date
    /// takes a second line and is whole, in a wide one it has one line. So is
    /// the day of an import in the title of its details in a narrow one.
    pub(super) async fn sessions_of_another_year(&self) {
        let shown = self.window.shown_source().map(|source| source.path);
        let name = "years";
        let folder = glib::user_cache_dir().join(name);
        let made = var("FIXTURES").is_some_and(|fixtures| {
            let photo = Path::new(&fixtures).join("karta/DCIM/100TEST/P1000004.JPG");
            make_sessions(&photo, &folder).is_some()
        });
        self.check(made, "there are photos of other years");
        self.window.add_folder(folder.clone());
        let marks = || -> String {
            let list = self.window.shown_list();
            let there = list.filter(|_| self.title() == name && self.page() == "files");
            (there.iter().flat_map(|list| list.shots()))
                .map(|shot| if shot.imported() { 'i' } else { '.' })
                .collect()
        };
        self.expect("they are shown", marks, |marks| marks == "........")
            .await;
        // All but one of the first session of each day.
        if let Some(list) = self.window.shown_list() {
            list.selection_mut().toggle(1);
            list.selection_mut().toggle(5);
            self.window.show_selection();
        }
        self.years_in_the_import_panel().await;
        self.start_import("date").await;
        self.leave_summary().await;
        self.expect(
            "a part of one session of each day and all of the other are imported",
            marks,
            |marks| marks == "i.iii.ii",
        )
        .await;
        self.fits_at_every_size("import with the widest dates")
            .await;

        let (width, height) = self.window.default_size();
        let shadow = (width - self.window.width(), height - self.window.height());
        let narrowest = self.window.size_request().0;
        let dates = || -> Vec<(String, bool, i32)> {
            (find_all::<gtk::Label>(self.imp().shot_list.upcast_ref()).iter())
                .filter(|label| label.has_css_class("title-3"))
                .map(|label| {
                    let layout = label.layout();
                    (
                        label.text().into(),
                        layout.is_ellipsized(),
                        layout.line_count(),
                    )
                })
                .collect()
        };
        for (w, most) in [(WIDEST, 1), (narrowest, 2)] {
            self.window.set_default_size(w + shadow.0, height);
            self.expect(
                &format!("at {w} px each date is whole, with its year, in {most} lines at most"),
                || (self.window.width(), dates()),
                |(now, dates)| {
                    *now == w
                        && dates.len() > 1
                        && dates.iter().all(|(date, cut, lines)| {
                            !cut && *lines <= most
                                && (date.contains("2020") || date.contains("2023"))
                        })
                },
            )
            .await;
        }
        self.open_latest().await;
        for (year, month, day) in WIDEST_DAYS {
            let noon = glib::DateTime::from_local(year, month, day, 12, 0, 0.0);
            if let (Some(import), Ok(noon)) = (self.imp().journal_shown.borrow_mut().as_mut(), noon)
            {
                import.started_at = noon.to_unix();
            }
            self.window.update_content();
            let whole = self.title_is_whole().await;
            let title = self.title();
            self.check(
                whole && title.contains(&year.to_string()),
                &format!("at {narrowest} px the title has the day of an import: {title}"),
            );
        }
        self.back_to_the_list().await;
        self.window.show_view("import");
        self.size_again((width, height), shadow).await;
        let gone = self.remove_from_list(name).await && fs::remove_dir_all(&folder).is_ok();
        self.check(gone, "the photos of other years are gone again");
        if let Some(shown) = shown {
            self.window.show_source_at(&shown);
        }
    }

    /// The import panel names a session of another year with its year, on
    /// one line, in the narrowest window and in a wide one.
    async fn years_in_the_import_panel(&self) {
        let (width, height) = self.window.default_size();
        let shadow = (width - self.window.width(), height - self.window.height());
        self.activate("win.import");
        let rows = &self.window.import_panel().imp().session_rows;
        let titles = || -> Vec<(String, bool)> {
            (rows.borrow().iter())
                .filter_map(|row| find_all(row.row.upcast_ref()).into_iter().next())
                .map(|label: gtk::Label| {
                    let layout = label.layout();
                    let whole = !layout.is_ellipsized() && layout.line_count() == 1;
                    (label.text().into(), whole)
                })
                .collect()
        };
        for w in [WIDEST, self.window.size_request().0] {
            self.window.set_default_size(w + shadow.0, height);
            self.expect(
                &format!("at {w} px the import panel has the year of each session"),
                || (self.fit(), titles()),
                |(fit, titles)| {
                    let years = ["2020", "2020", "2023", "2023"];
                    fit.has.0 == w
                        && fit.holds()
                        && titles.len() == years.len()
                        && (titles.iter().zip(years))
                            .all(|((title, whole), year)| *whole && title.contains(year))
                },
            )
            .await;
        }
        self.activate("win.close-import");
        self.size_again((width, height), shadow).await;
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

/// Copies of `photo`, which has no EXIF, in `folder`: on each of
/// [`WIDEST_DAYS`] two in the morning and two in the evening. Each is longer
/// than the one before, as such a file is known by its content (D105).
fn make_sessions(photo: &Path, folder: &Path) -> Option<()> {
    fs::create_dir_all(folder).ok()?;
    let mut bytes = fs::read(photo).ok()?;
    for (year, month, day) in WIDEST_DAYS {
        for (hour, minute) in [(9, 10), (9, 50), (18, 10), (18, 50)] {
            let copy = folder.join(format!("{year}-{hour}-{minute}.JPG"));
            bytes.push(0);
            fs::write(&copy, &bytes).ok()?;
            let taken = glib::DateTime::from_local(year, month, day, hour, minute, 0.0).ok()?;
            let since = Duration::from_secs(taken.to_unix().try_into().ok()?);
            let file = fs::File::options().write(true).open(&copy).ok()?;
            file.set_modified(UNIX_EPOCH + since).ok()?;
        }
    }
    Some(())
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
