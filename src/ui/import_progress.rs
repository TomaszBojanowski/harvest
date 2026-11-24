// SPDX-License-Identifier: GPL-3.0-or-later

//! The screen of an import under way (PLAN.md 5; docs/makiety/README.md,
//! 03; D44): up front only how many files are done, how far and how long
//! still, and the file being copied. The speed, the stages of the file,
//! where it goes and the latest files are under “Details”. The numbers and
//! the name change at most a few times a second, so that nothing flickers
//! at several files a second; the bar follows every report. The sums are in
//! the tooltips, for a screen reader and in the log (D42).
//!
//! The time left does not follow the speed of the moment. For the first
//! seconds it comes from earlier imports, then from the mean speed of the
//! last seconds, and it changes at most once a second, by a small step.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};

use super::import_panel::ASSUMED_SPEED;
use super::import_summary::issue_text;
use crate::db::{FileRecord, FileState};
use crate::import::Stage;

/// The latest files on the screen.
const RECENT: usize = 4;

/// How often the numbers and the name of the file change at most.
const REFRESH: Duration = Duration::from_millis(250);

/// The key of the state of “Details”.
const DETAILS_KEY: &str = "progress-details-expanded";

/// The speed is the mean of this long a time.
const SPEED_WINDOW: Duration = Duration::from_secs(20);

/// Before this the speed is not measured yet: the first seconds of a card
/// say little about the rest.
const SPEED_SETTLE: Duration = Duration::from_secs(5);

/// The largest step of the time left at one change, as a share of it, so
/// that it does not jump when the speed measured differs from the earlier
/// one. The last seconds just count down.
const LARGEST_STEP: f64 = 0.08;

/// The time left under which it follows the estimate at once, in seconds.
const COUNTDOWN: f64 = 20.0;

/// How often the time left changes on the screen.
const LEFT_EVERY: Duration = Duration::from_secs(1);

/// The stages on the screen; the first two happen together.
const STAGES: usize = 4;

/// The pace of an import: bytes read at moments since it started.
#[derive(Debug, Default)]
pub struct Pace {
    samples: VecDeque<(Duration, u64)>,
    /// When the time left last changed, and to what, in seconds.
    shown: Option<(Duration, f64)>,
}

impl Pace {
    fn add(&mut self, at: Duration, read: u64) {
        self.samples.push_back((at, read));
        // One sample stays at or before the start of the window.
        while self.samples.len() > 2
            && self
                .samples
                .get(1)
                .is_some_and(|(second, _)| at.saturating_sub(*second) >= SPEED_WINDOW)
        {
            self.samples.pop_front();
        }
    }

    /// The mean speed of the last seconds, in bytes a second, once it has
    /// been measured for long enough.
    fn speed(&self) -> Option<f64> {
        let (first, last) = (self.samples.front()?, self.samples.back()?);
        if last.0 < SPEED_SETTLE {
            return None;
        }
        let seconds = last.0.saturating_sub(first.0).as_secs_f64();
        (seconds > 0.0 && last.1 > first.1).then(|| (last.1 - first.1) as f64 / seconds)
    }

    /// The seconds left for `remaining` bytes: at the speed of earlier
    /// imports until the speed is measured.
    fn estimate(&self, remaining: u64, earlier: u64) -> f64 {
        let speed = self.speed().unwrap_or(earlier.max(1) as f64);
        remaining as f64 / speed
    }

    /// The time left to show at `at`: it changes at most every
    /// [`LEFT_EVERY`], and by at most [`LARGEST_STEP`].
    fn left(&mut self, at: Duration, remaining: u64, earlier: u64) -> f64 {
        let target = self.estimate(remaining, earlier);
        let value = match self.shown {
            Some((when, value)) if at.saturating_sub(when) < LEFT_EVERY => return value,
            Some((_, value)) if value > COUNTDOWN => {
                target.clamp(value * (1.0 - LARGEST_STEP), value * (1.0 + LARGEST_STEP))
            }
            _ => target,
        };
        self.shown = Some((at, value));
        value
    }
}

/// A dot of a stage and what it says to a screen reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dot {
    Done,
    Current,
    Waiting,
}

/// The dots of the four stages when a file is at `stage`.
fn dots(stage: Stage) -> [Dot; STAGES] {
    use Dot::{Current, Done, Waiting};
    match stage {
        Stage::Copy => [Current, Current, Waiting, Waiting],
        Stage::Compare => [Done, Done, Current, Waiting],
        Stage::Name => [Done, Done, Done, Current],
    }
}

mod imp {
    use super::*;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/bojanowski/Harvest/ui/import-progress.ui")]
    pub struct ImportProgress {
        #[template_child]
        pub source_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub title: TemplateChild<gtk::Label>,
        #[template_child]
        pub bar: TemplateChild<gtk::ProgressBar>,
        #[template_child]
        pub bytes_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub left_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub file_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub error_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub error_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub details: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub speed_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub target_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub size_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub stages_start: TemplateChild<gtk::Box>,
        #[template_child]
        pub stages_end: TemplateChild<gtk::Box>,
        #[template_child]
        pub stage_column: TemplateChild<gtk::SizeGroup>,
        #[template_child]
        pub recent: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub footer: TemplateChild<gtk::Box>,
        #[template_child]
        pub details_expander: TemplateChild<gtk::Expander>,
        #[template_child]
        pub stop_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub stop_bar: TemplateChild<gtk::ActionBar>,
        #[template_child]
        pub details_bar_expander: TemplateChild<gtk::Expander>,
        #[template_child]
        pub stop_bar_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub narrow: TemplateChild<adw::Breakpoint>,
        /// Where the state of “Details” is kept.
        pub settings: RefCell<Option<gio::Settings>>,
        /// The change of the numbers waiting for its moment.
        pub refresh: RefCell<Option<glib::SourceId>>,
        /// The quarters of the import told to a screen reader.
        pub told: Cell<u32>,
        /// The dots of the stages.
        pub dots: RefCell<Vec<gtk::Image>>,
        /// The files of the plan.
        pub files: RefCell<Vec<FileRecord>>,
        /// The bytes of the files done before this run.
        pub bytes_before: Cell<u64>,
        pub bytes_total: Cell<u64>,
        pub read: Cell<u64>,
        pub verified: Cell<usize>,
        pub errors: Cell<usize>,
        /// The files being worked on, by position, with their stages.
        pub under_way: RefCell<BTreeMap<u64, Stage>>,
        /// The latest rows, newest first.
        pub rows: RefCell<VecDeque<adw::ActionRow>>,
        /// When this run started.
        pub started: Cell<Option<Instant>>,
        pub pace: RefCell<Pace>,
        /// Bytes a second of earlier imports, or the cautious assumption.
        pub earlier_speed: Cell<u64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ImportProgress {
        const NAME: &'static str = "ImportProgress";
        type Type = super::ImportProgress;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ImportProgress {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.setup_stages();
            obj.setup_footer();
            let page = obj.downgrade();
            self.narrow.connect_apply(move |_| {
                if let Some(page) = page.upgrade() {
                    page.set_footer_in_bar(true);
                }
            });
            let page = obj.downgrade();
            self.narrow.connect_unapply(move |_| {
                if let Some(page) = page.upgrade() {
                    page.set_footer_in_bar(false);
                }
            });
        }
    }

    impl WidgetImpl for ImportProgress {}
    impl BinImpl for ImportProgress {}
}

glib::wrapper! {
    pub struct ImportProgress(ObjectSubclass<imp::ImportProgress>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ImportProgress {
    fn setup_stages(&self) {
        let imp = self.imp();
        let names = [
            // Translators: a stage of copying a file, in one short word.
            gettext("Read"),
            // Translators: a stage of copying a file, in one short word.
            gettext("Write"),
            // Translators: a stage of copying a file, in one short word: the
            // copy is compared with the card.
            gettext("Check"),
            // Translators: a stage of copying a file, in one short word: the
            // file has its name and is safe.
            gettext("Finish"),
        ];
        let mut images = Vec::with_capacity(STAGES);
        for (index, name) in names.into_iter().enumerate() {
            let image = gtk::Image::from_icon_name("media-record-symbolic");
            let label = gtk::Label::builder()
                .label(name)
                .css_classes(["caption"])
                .build();
            let stage = gtk::Box::builder().spacing(6).build();
            stage.append(&image);
            stage.append(&label);
            if index % 2 == 0 {
                imp.stage_column.add_widget(&stage);
            }
            if index < STAGES / 2 {
                imp.stages_start.append(&stage);
            } else {
                imp.stages_end.append(&stage);
            }
            images.push(image);
        }
        imp.dots.replace(images);
    }

    /// “Details” keep their state, and “Cancel” says that the current file
    /// is finished first.
    fn setup_footer(&self) {
        let imp = self.imp();
        let settings = gio::Settings::new(crate::config::BASE_ID);
        for expander in [&*imp.details_expander, &*imp.details_bar_expander] {
            settings.bind(DETAILS_KEY, expander, "expanded").build();
            expander.update_relation(&[gtk::accessible::Relation::Controls(&[imp
                .details
                .upcast_ref()])]);
        }
        settings
            .bind(DETAILS_KEY, &*imp.details, "reveal-child")
            .get_only()
            .build();
        imp.settings.replace(Some(settings));
        // Translators: the tooltip of “Cancel” while files are copied.
        let finished = gettext("The current file will be finished first");
        for button in [&*imp.stop_button, &*imp.stop_bar_button] {
            button.set_tooltip_text(Some(&finished));
            button.update_property(&[gtk::accessible::Property::Description(&finished)]);
        }
    }

    /// Starts over with the files of a plan from `source`, those already
    /// done counted, and the speed of earlier imports if there were any.
    pub fn start(&self, files: Vec<FileRecord>, earlier_speed: Option<u64>, source: &str) {
        let imp = self.imp();
        imp.source_label
            .set_label(&gettext("Importing From {source}").replace("{source}", source));
        imp.told.set(0);
        let done = |f: &&FileRecord| !matches!(f.state, FileState::Pending | FileState::Copied);
        imp.bytes_before
            .set(files.iter().filter(done).map(|f| f.size).sum());
        imp.bytes_total.set(files.iter().map(|f| f.size).sum());
        imp.verified.set(
            files
                .iter()
                .filter(|f| f.state == FileState::Verified)
                .count(),
        );
        imp.errors
            .set(files.iter().filter(|f| f.state == FileState::Error).count());
        imp.read.set(0);
        imp.files.replace(files);
        imp.under_way.borrow_mut().clear();
        imp.started.set(Some(Instant::now()));
        imp.pace.replace(Pace::default());
        imp.pace.borrow_mut().add(Duration::ZERO, 0);
        imp.earlier_speed
            .set(earlier_speed.filter(|s| *s > 0).unwrap_or(ASSUMED_SPEED));
        for row in imp.rows.borrow_mut().drain(..) {
            imp.recent.remove(&row);
        }
        imp.recent.set_visible(false);
        imp.stop_button.set_label(&gettext("_Cancel"));
        self.refresh();
    }

    /// Gives the keyboard focus to the button that stops the import.
    pub fn focus_stop(&self) {
        self.shown_stop_button().grab_focus();
    }

    /// The button that stops the import, of the two for the width.
    fn shown_stop_button(&self) -> gtk::Button {
        let imp = self.imp();
        if imp.stop_bar.is_visible() {
            imp.stop_bar_button.get()
        } else {
            imp.stop_button.get()
        }
    }

    /// “Details”, of the two for the width.
    fn shown_expander(&self) -> gtk::Expander {
        let imp = self.imp();
        if imp.stop_bar.is_visible() {
            imp.details_bar_expander.get()
        } else {
            imp.details_expander.get()
        }
    }

    /// Moves “Details” and “Cancel” to the bar of a narrow window or back,
    /// with the keyboard focus if one of them had it.
    pub(super) fn set_footer_in_bar(&self, in_bar: bool) {
        let imp = self.imp();
        let stop = self.shown_stop_button().has_focus();
        let shown = self.shown_expander();
        let expander = shown.has_focus() || shown.focus_child().is_some();
        imp.stop_bar.set_visible(in_bar);
        imp.footer.set_visible(!in_bar);
        if stop || expander {
            let page = self.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(page) = page.upgrade() {
                    if stop {
                        page.focus_stop();
                    } else {
                        page.shown_expander().grab_focus();
                    }
                }
            });
        }
    }

    /// The bytes read from the card so far in this run.
    pub fn set_read(&self, read: u64) {
        let imp = self.imp();
        imp.read.set(read);
        imp.pace.borrow_mut().add(self.elapsed(), read);
        imp.bar.set_fraction(self.fraction());
        self.refresh_soon();
    }

    pub fn set_stage(&self, position: u64, stage: Stage) {
        self.imp().under_way.borrow_mut().insert(position, stage);
        self.refresh_soon();
    }

    /// File `position` has its copy, or was found at the destination.
    pub fn file_done(&self, position: u64, target: &str, sha1: &str, duplicate: bool) {
        let imp = self.imp();
        imp.under_way.borrow_mut().remove(&position);
        imp.verified.set(imp.verified.get() + 1);
        let status = if duplicate {
            // Translators: a file that was at the destination already, with
            // the same content.
            gettext("already on disk")
        } else {
            // Translators: a file whose copy matches the card.
            gettext("verified")
        };
        let details = details_text(target, sha1);
        self.add_row(
            position,
            if duplicate {
                "document-open-recent-symbolic"
            } else {
                "object-select-symbolic"
            },
            if duplicate { "dimmed" } else { "success" },
            &status,
            Some(&details),
        );
        self.refresh_soon();
    }

    pub fn file_failed(&self, position: u64, issue: &str) {
        let imp = self.imp();
        imp.under_way.borrow_mut().remove(&position);
        imp.errors.set(imp.errors.get() + 1);
        let (text, detail) = issue_text(issue);
        self.add_row(
            position,
            "dialog-warning-symbolic",
            "warning",
            &text,
            detail.as_deref(),
        );
        if imp.errors.get() == 1 {
            self.announce(&errors_text(1), gtk::AccessibleAnnouncementPriority::Medium);
        }
        self.refresh_soon();
    }

    /// The import stops after the files under way.
    pub fn set_stopping(&self) {
        self.imp().stop_button.set_label(&gettext("Stopping…"));
    }

    fn add_row(&self, position: u64, icon: &str, class: &str, status: &str, details: Option<&str>) {
        let imp = self.imp();
        let name = imp
            .files
            .borrow()
            .iter()
            .find(|f| f.position == position)
            .map(|f| file_name(&f.source_path).to_owned())
            .unwrap_or_default();
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&name).as_str())
            .subtitle(glib::markup_escape_text(status).as_str())
            .title_lines(1)
            .subtitle_lines(1)
            .build();
        if let Some(details) = details {
            row.set_tooltip_text(Some(details));
            row.upcast_ref::<gtk::Widget>()
                .update_property(&[gtk::accessible::Property::Description(details)]);
        }
        let image = gtk::Image::from_icon_name(icon);
        image.add_css_class(class);
        image.set_accessible_role(gtk::AccessibleRole::Presentation);
        row.add_prefix(&image);
        imp.recent.prepend(&row);
        imp.recent.set_visible(true);
        let mut rows = imp.rows.borrow_mut();
        rows.push_front(row);
        if rows.len() > RECENT
            && let Some(last) = rows.pop_back()
        {
            imp.recent.remove(&last);
        }
    }

    /// Changes the numbers and the name of the file in a moment, at most
    /// every [`REFRESH`].
    fn refresh_soon(&self) {
        let imp = self.imp();
        if imp.refresh.borrow().is_some() {
            return;
        }
        let page = self.downgrade();
        let source = glib::timeout_add_local_once(REFRESH, move || {
            if let Some(page) = page.upgrade() {
                page.imp().refresh.take();
                page.refresh();
            }
        });
        imp.refresh.replace(Some(source));
    }

    /// The numbers and the file as they are now.
    fn refresh(&self) {
        if let Some(source) = self.imp().refresh.take() {
            source.remove();
        }
        self.show_current();
        self.show_numbers();
    }

    /// How far the import is, from 0 to 1.
    fn fraction(&self) -> f64 {
        let imp = self.imp();
        let total = imp.bytes_total.get();
        let done = (imp.bytes_before.get() + imp.read.get()).min(total);
        if total == 0 {
            1.0
        } else {
            done as f64 / total as f64
        }
    }

    /// The oldest file under way, with its stages, and how many files are
    /// done.
    fn show_current(&self) {
        let imp = self.imp();
        let under_way = imp.under_way.borrow();
        let current = under_way.iter().next().map(|(p, s)| (*p, *s));
        let files = imp.files.borrow();
        let file = current.and_then(|(p, _)| files.iter().find(|f| f.position == p));
        imp.file_label
            .set_label(file.map_or("", |f| file_name(&f.source_path)));
        imp.target_label
            .set_label(&file.map_or_else(String::new, |f| format!("→ {}", f.target_path)));
        imp.size_label
            .set_label(&file.map_or_else(String::new, |f| glib::format_size(f.size).to_string()));
        let states = current.map_or([Dot::Waiting; STAGES], |(_, stage)| dots(stage));
        for (image, state) in imp.dots.borrow().iter().zip(states) {
            for class in ["success", "accent", "dimmed"] {
                image.remove_css_class(class);
            }
            let (class, spoken) = match state {
                Dot::Done => ("success", gettext("done")),
                Dot::Current => ("accent", gettext("in progress")),
                Dot::Waiting => ("dimmed", gettext("waiting")),
            };
            image.add_css_class(class);
            image.update_property(&[gtk::accessible::Property::Label(&spoken)]);
        }
        imp.title
            .set_label(&title_text(imp.verified.get(), files.len()));
    }

    fn show_numbers(&self) {
        let imp = self.imp();
        let total = imp.bytes_total.get();
        let done = (imp.bytes_before.get() + imp.read.get()).min(total);
        let fraction = self.fraction();
        imp.bar.set_fraction(fraction);
        let bytes = gettext("{done} of {total}")
            .replace("{done}", &glib::format_size(done))
            .replace("{total}", &glib::format_size(total));
        imp.bytes_label.set_label(&bytes);
        imp.bar
            .update_property(&[gtk::accessible::Property::ValueText(&bytes)]);
        let at = self.elapsed();
        let mut pace = imp.pace.borrow_mut();
        let speed = pace.speed().map_or_else(
            || "–".to_owned(),
            |s| format!("{}/s", glib::format_size(s as u64)),
        );
        // Translators: {speed} is like “92.5 MB/s”.
        imp.speed_label
            .set_label(&gettext("Speed: {speed}").replace("{speed}", &speed));
        let left = pace.left(at, total - done, imp.earlier_speed.get());
        drop(pace);
        imp.left_label.set_label(&left_text(left.round() as u64));
        let errors = imp.errors.get();
        imp.error_box.set_visible(errors > 0);
        imp.error_label.set_label(&errors_text(errors));
        // A screen reader hears of the import at each quarter, not at each
        // file.
        let quarter = ((fraction * 4.0).floor() as u32).min(3);
        if quarter > imp.told.get() {
            imp.told.set(quarter);
            // Translators: told to a screen reader at 25, 50 and 75 %.
            let text =
                gettext("{percent} % imported").replace("{percent}", &(quarter * 25).to_string());
            self.announce(&text, gtk::AccessibleAnnouncementPriority::Low);
        }
    }

    /// How long this run has been going.
    fn elapsed(&self) -> Duration {
        self.imp()
            .started
            .get()
            .map_or(Duration::ZERO, |started| started.elapsed())
    }

    /// The button that stops the import (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub fn stop_button(&self) -> gtk::Button {
        self.shown_stop_button()
    }

    /// The button is in the bar of a narrow window (debug builds, for the
    /// tour).
    #[cfg(debug_assertions)]
    pub fn stop_is_in_bar(&self) -> bool {
        self.imp().stop_bar.is_visible()
    }

    /// “Details” of the width now (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub fn details_expander(&self) -> gtk::Expander {
        self.shown_expander()
    }

    /// The title and the line of errors, when it is shown (debug builds,
    /// for the tour).
    #[cfg(debug_assertions)]
    pub fn shown_texts(&self) -> (String, Option<String>) {
        self.refresh();
        let imp = self.imp();
        (
            imp.title.label().into(),
            imp.error_box
                .is_visible()
                .then(|| imp.error_label.label().into()),
        )
    }

    /// The four stages, in order (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub fn stage_widgets(&self) -> Vec<gtk::Widget> {
        let imp = self.imp();
        [&*imp.stages_start, &*imp.stages_end]
            .into_iter()
            .flat_map(|pair| std::iter::successors(pair.first_child(), gtk::Widget::next_sibling))
            .collect()
    }

    /// The files verified so far (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub fn verified(&self) -> usize {
        self.imp().verified.get()
    }
}

/// The last part of a path.
fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// “244 of 310 files”: the form follows the total, which does not change,
/// so that the title does not flicker.
fn title_text(done: usize, total: usize) -> String {
    // Translators: the files of an import copied and verified so far, as
    // the title of the screen; the form follows {total}.
    ngettext(
        "{done} of {total} File",
        "{done} of {total} Files",
        u32::try_from(total).unwrap_or(u32::MAX),
    )
    .replace("{done}", &done.to_string())
    .replace("{total}", &total.to_string())
}

/// “3 files were not copied”.
fn errors_text(errors: usize) -> String {
    ngettext(
        "{n} file was not copied",
        "{n} files were not copied",
        u32::try_from(errors).unwrap_or(u32::MAX),
    )
    .replace("{n}", &errors.to_string())
}

/// The seconds of the time left as they are shown: each second under a
/// minute, every 5 s under 10 min, and whole minutes above.
fn rounded_left(seconds: u64) -> u64 {
    let step = match seconds {
        0..60 => 1,
        60..600 => 5,
        _ => 60,
    };
    (seconds + step / 2) / step * step
}

/// Where a file went and its full sum, for its tooltip and a screen reader.
fn details_text(target: &str, sha1: &str) -> String {
    format!("{target}\nSHA-1: {sha1}")
}

/// “about 1 min 10 s left”.
fn left_text(seconds: u64) -> String {
    let seconds = rounded_left(seconds);
    let time = if seconds < 60 {
        // Translators: how long an import still takes.
        gettext("{seconds} s").replace("{seconds}", &seconds.max(1).to_string())
    } else if seconds < 3600 && seconds.is_multiple_of(60) {
        gettext("{minutes} min").replace("{minutes}", &(seconds / 60).to_string())
    } else if seconds < 3600 {
        // Translators: how long an import still takes.
        gettext("{minutes} min {seconds} s")
            .replace("{minutes}", &(seconds / 60).to_string())
            .replace("{seconds}", &(seconds % 60).to_string())
    } else {
        // Translators: how long an import takes, in hours and minutes.
        gettext("{hours} h {minutes} min")
            .replace("{hours}", &(seconds / 3600).to_string())
            .replace("{minutes}", &(seconds % 3600 / 60).to_string())
    };
    // Translators: how long an import still takes.
    gettext("about {time} left").replace("{time}", &time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stages_go_from_the_card_to_the_name() {
        use Dot::{Current, Done, Waiting};
        assert_eq!(dots(Stage::Copy), [Current, Current, Waiting, Waiting]);
        assert_eq!(dots(Stage::Compare), [Done, Done, Current, Waiting]);
        assert_eq!(dots(Stage::Name), [Done, Done, Done, Current]);
    }

    #[test]
    fn the_title_keeps_its_words_as_the_files_go() {
        let words = |done| title_text(done, 310).replace(|c: char| c.is_ascii_digit(), "");
        assert!((0..=310).all(|done| words(done) == words(0)));
        assert_eq!(title_text(244, 310), "244 of 310 Files");
    }

    #[test]
    fn the_time_left_reads_in_seconds_minutes_and_hours() {
        assert_eq!(left_text(0), "about 1 s left");
        assert_eq!(left_text(59), "about 59 s left");
        assert_eq!(left_text(70), "about 1 min 10 s left");
        assert_eq!(left_text(67), "about 1 min 5 s left");
        assert_eq!(left_text(120), "about 2 min left");
        assert_eq!(left_text(745), "about 12 min left");
        assert_eq!(left_text(3720), "about 1 h 2 min left");
    }

    /// What a card of `speed` MB/s gives on the screen: the times left at
    /// each change, as shown, for 8 GB in files of 25 MB read in pieces of
    /// 4 MiB, with a short break between files. Reports come every 100 ms.
    fn shown_times(speed: u64, earlier: u64) -> Vec<(f64, u64)> {
        const TOTAL: u64 = 8_000_000_000;
        const PIECE: u64 = 4 * 1024 * 1024;
        const FILE: u64 = 25_000_000;
        let speed = speed * 1_000_000;
        let mut pace = Pace::default();
        pace.add(Duration::ZERO, 0);
        let (mut at, mut read, mut reported) = (0.0, 0, 0.0);
        let mut shown = Vec::new();
        while read < TOTAL {
            at += PIECE as f64 / speed as f64;
            if read / FILE != (read + PIECE) / FILE {
                at += 0.008;
            }
            read = (read + PIECE).min(TOTAL);
            if at - reported < 0.1 {
                continue;
            }
            reported = at;
            let time = Duration::from_secs_f64(at);
            pace.add(time, read);
            let left = pace.left(time, TOTAL - read, earlier).round() as u64;
            let value = rounded_left(left);
            if shown.last().is_none_or(|(_, last)| *last != value) {
                shown.push((at, value));
            }
        }
        shown
    }

    /// The largest change from one value shown to the next, in percent,
    /// while more than 20 s are left: the last seconds count down.
    fn largest_step(shown: &[(f64, u64)]) -> f64 {
        shown
            .windows(2)
            .filter(|w| w[0].1 > 20)
            .map(|w| w[0].1.abs_diff(w[1].1) as f64 * 100.0 / w[0].1 as f64)
            .fold(0.0, f64::max)
    }

    #[test]
    fn a_steady_card_gives_a_steady_estimate() {
        const MB: u64 = 1_000_000;
        // Earlier imports right, far too slow and far too fast.
        for (speed, earlier) in [(40, 40 * MB), (95, 40 * MB), (250, 40 * MB), (20, 250 * MB)] {
            let shown = shown_times(speed, earlier);
            let step = largest_step(&shown);
            println!(
                "{speed} MB/s after {} MB/s: largest step {step:.1}%",
                earlier / MB
            );
            assert!(
                step <= 15.0,
                "{speed} MB/s after {} MB/s: a step of {step:.1}%",
                earlier / MB
            );
        }
    }

    #[test]
    fn the_first_seconds_use_the_earlier_speed() {
        let mut pace = Pace::default();
        pace.add(Duration::ZERO, 0);
        // A burst from the page cache in the first second.
        pace.add(Duration::from_secs(1), 2_000_000_000);
        assert_eq!(pace.speed(), None);
        let left = pace.estimate(400_000_000, 40_000_000);
        assert!((left - 10.0).abs() < 0.001, "{left}");
    }

    #[test]
    fn a_wrong_earlier_speed_gives_way_to_the_measured_one() {
        let shown = shown_times(95, 40_000_000);
        // 8 GB at 95 MB/s is 84 s: after 30 s, about 54 s are left.
        let (_, left) = shown.iter().find(|(at, _)| *at >= 30.0).unwrap();
        assert!((48..=62).contains(left), "{left}");
    }

    #[test]
    fn the_time_left_changes_at_most_once_a_second() {
        let mut pace = Pace::default();
        pace.add(Duration::ZERO, 0);
        let first = pace.left(Duration::from_millis(100), 400_000_000, 40_000_000);
        let same = pace.left(Duration::from_millis(900), 100_000_000, 40_000_000);
        assert_eq!(first, same);
        let later = pace.left(Duration::from_millis(1100), 100_000_000, 40_000_000);
        assert!(later < first);
    }

    #[test]
    fn a_rows_details_have_the_whole_sum() {
        let sha1 = "434c0123456789abcdef0123456789abcdef2509";
        let text = details_text("2026/P1.JPG", sha1);
        assert!(text.contains(sha1) && text.contains("2026/P1.JPG"));
    }

    #[test]
    fn a_file_name_is_the_end_of_its_path() {
        assert_eq!(file_name("DCIM/100/P1.JPG"), "P1.JPG");
        assert_eq!(file_name("P1.JPG"), "P1.JPG");
    }
}
