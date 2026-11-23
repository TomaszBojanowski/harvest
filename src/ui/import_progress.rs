// SPDX-License-Identifier: GPL-3.0-or-later

//! The screen of an import under way (PLAN.md 5; docs/makiety/README.md,
//! 03): how far it is, how fast, the stages of the file being worked on and
//! the latest files with their sums.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::glib;

use super::import_summary::issue_text;
use crate::db::{FileRecord, FileState};
use crate::import::Stage;

/// The latest files on the screen.
const RECENT: usize = 4;

/// The speed is of this long a time.
const SPEED_WINDOW: Duration = Duration::from_secs(5);

/// The stages on the screen; the first two happen together.
const STAGES: usize = 4;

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
        pub title: TemplateChild<gtk::Label>,
        #[template_child]
        pub position_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub left_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub bar: TemplateChild<gtk::ProgressBar>,
        #[template_child]
        pub bytes_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub percent_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub speed_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub verified_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub verified_caption: TemplateChild<gtk::Label>,
        #[template_child]
        pub errors_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub errors_caption: TemplateChild<gtk::Label>,
        #[template_child]
        pub file_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub size_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub target_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub stages: TemplateChild<adw::WrapBox>,
        #[template_child]
        pub recent: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub stop_button: TemplateChild<gtk::Button>,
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
        /// Bytes read at recent moments.
        pub samples: RefCell<VecDeque<(Instant, u64)>>,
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
            self.obj().setup_stages();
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
            // Translators: a stage of copying a file.
            gettext("Read From Card + Sum"),
            // Translators: a stage of copying a file.
            gettext("Write .part + fsync"),
            // Translators: a stage of copying a file.
            gettext("Read Copy + Compare"),
            // Translators: a stage of copying a file.
            gettext("Rename, File Time"),
        ];
        let mut images = Vec::with_capacity(STAGES);
        for name in names {
            let image = gtk::Image::from_icon_name("media-record-symbolic");
            let label = gtk::Label::builder()
                .label(name)
                .css_classes(["caption"])
                .build();
            let stage = gtk::Box::builder().spacing(6).build();
            stage.append(&image);
            stage.append(&label);
            imp.stages.append(&stage);
            images.push(image);
        }
        imp.dots.replace(images);
    }

    /// Starts over with the files of a plan; those already done count.
    pub fn start(&self, files: Vec<FileRecord>) {
        let imp = self.imp();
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
        imp.samples.borrow_mut().clear();
        for row in imp.rows.borrow_mut().drain(..) {
            imp.recent.remove(&row);
        }
        imp.recent.set_visible(false);
        imp.stop_button
            .set_label(&gettext("Cancel After the Current File"));
        self.show_current();
        self.show_numbers();
    }

    /// Gives the keyboard focus to the button that stops the import.
    pub fn focus_stop(&self) {
        self.imp().stop_button.grab_focus();
    }

    /// The bytes read from the card so far in this run.
    pub fn set_read(&self, read: u64) {
        let imp = self.imp();
        imp.read.set(read);
        let now = Instant::now();
        let mut samples = imp.samples.borrow_mut();
        samples.push_back((now, read));
        while samples
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > SPEED_WINDOW)
        {
            samples.pop_front();
        }
        drop(samples);
        self.show_numbers();
    }

    pub fn set_stage(&self, position: u64, stage: Stage) {
        self.imp().under_way.borrow_mut().insert(position, stage);
        self.show_current();
    }

    /// File `position` has its copy, or was found at the destination.
    pub fn file_done(&self, position: u64, target: &str, sha1: &str, duplicate: bool) {
        let imp = self.imp();
        imp.under_way.borrow_mut().remove(&position);
        imp.verified.set(imp.verified.get() + 1);
        let status = if duplicate {
            // Translators: a file that was at the destination already, with
            // the same sum.
            gettext("already at {path}").replace("{path}", target)
        } else {
            // Translators: a file whose copy matches the card.
            gettext("verified")
        };
        let status = format!("{status} · sha1 {}…{}", &sha1[..4], &sha1[sha1.len() - 4..]);
        self.add_row(
            position,
            if duplicate {
                "document-open-recent-symbolic"
            } else {
                "object-select-symbolic"
            },
            if duplicate { "dimmed" } else { "success" },
            &status,
        );
        self.show_current();
        self.show_numbers();
    }

    pub fn file_failed(&self, position: u64, issue: &str) {
        let imp = self.imp();
        imp.under_way.borrow_mut().remove(&position);
        imp.errors.set(imp.errors.get() + 1);
        self.add_row(
            position,
            "dialog-warning-symbolic",
            "warning",
            &issue_text(issue),
        );
        self.show_current();
        self.show_numbers();
    }

    /// The import stops after the files under way.
    pub fn set_stopping(&self) {
        self.imp().stop_button.set_label(&gettext("Stopping…"));
    }

    fn add_row(&self, position: u64, icon: &str, class: &str, status: &str) {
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

    /// The oldest file under way, with its stages.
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
        let done = imp.verified.get() + imp.errors.get();
        let total = files.len();
        let number = (done + 1).min(total);
        imp.position_label.set_label(&position_text(number, total));
    }

    fn show_numbers(&self) {
        let imp = self.imp();
        let total = imp.bytes_total.get();
        let done = (imp.bytes_before.get() + imp.read.get()).min(total);
        let fraction = if total == 0 {
            1.0
        } else {
            done as f64 / total as f64
        };
        imp.bar.set_fraction(fraction);
        imp.bytes_label.set_label(
            &gettext("{done} of {total}")
                .replace("{done}", &glib::format_size(done))
                .replace("{total}", &glib::format_size(total)),
        );
        imp.percent_label
            .set_label(&format!("{}\u{a0}%", (fraction * 100.0).floor() as u32));
        let speed = self.speed();
        imp.speed_label.set_label(
            &speed.map_or_else(|| "–".to_owned(), |s| format!("{}/s", glib::format_size(s))),
        );
        imp.left_label.set_label(
            &speed
                .filter(|s| *s > 0)
                .map_or_else(String::new, |s| left_text((total - done) / s)),
        );
        let verified = imp.verified.get();
        imp.verified_label.set_label(&verified.to_string());
        imp.verified_caption.set_label(&ngettext(
            "verified",
            "verified",
            u32::try_from(verified).unwrap_or(u32::MAX),
        ));
        let errors = imp.errors.get();
        imp.errors_label.set_label(&errors.to_string());
        imp.errors_caption.set_label(&ngettext(
            "error",
            "errors",
            u32::try_from(errors).unwrap_or(u32::MAX),
        ));
    }

    /// Bytes a second over the last seconds.
    fn speed(&self) -> Option<u64> {
        let samples = self.imp().samples.borrow();
        let (first, last) = (samples.front()?, samples.back()?);
        let seconds = last.0.duration_since(first.0).as_secs_f64();
        (seconds >= 0.2).then(|| ((last.1 - first.1) as f64 / seconds) as u64)
    }

    /// The button that stops the import (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub fn stop_button(&self) -> gtk::Button {
        self.imp().stop_button.clone()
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

/// “file 87 of 141”.
fn position_text(number: usize, total: usize) -> String {
    // Translators: which file of an import is being copied.
    gettext("file {n} of {total}")
        .replace("{n}", &number.to_string())
        .replace("{total}", &total.to_string())
}

/// “about 1 min 10 s left”.
fn left_text(seconds: u64) -> String {
    let time = if seconds < 60 {
        // Translators: how long an import still takes.
        gettext("{seconds} s").replace("{seconds}", &seconds.max(1).to_string())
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
    fn the_time_left_reads_in_seconds_minutes_and_hours() {
        assert_eq!(left_text(0), "about 1 s left");
        assert_eq!(left_text(59), "about 59 s left");
        assert_eq!(left_text(70), "about 1 min 10 s left");
        assert_eq!(left_text(3720), "about 1 h 2 min left");
    }

    #[test]
    fn a_file_name_is_the_end_of_its_path() {
        assert_eq!(file_name("DCIM/100/P1.JPG"), "P1.JPG");
        assert_eq!(file_name("P1.JPG"), "P1.JPG");
    }
}
