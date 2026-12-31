// SPDX-License-Identifier: GPL-3.0-or-later

//! The Rename view (PLAN.md 4.11, D60–D63, docs/makiety/README.md, 05 and
//! 10): a folder is looked through on a thread, its photos and videos are
//! shown with their new names as the pattern gives them, the plan is made
//! again on a thread 150 ms after the last change, and carried out on one.
//! Nothing is renamed but by `rename::run`, nothing is overwritten.
//!
//! The panel is in the sidebar of the window (D82); in a window of up to
//! 600 sp it comes from the bottom with a button of the bar, and the table
//! is a list. The preset, “With Subfolders” and “Remove Empty Folders” are
//! those used last (D60).

mod row;
mod work;

/// Holds a rename under way before each file (debug builds, for the tour).
#[cfg(debug_assertions)]
pub(crate) use work::LEFT;
pub(crate) use work::undo;

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};

use crate::clock_shift::Shifts;
use crate::config;
use crate::db;
use crate::pattern::split;
use crate::rename::CannotOpen;
use crate::rename::look::{self, Looked};
use crate::rename::plan::{Count, Counter, Kit, Naming, Note, Plan, Problem, is_comments};
use crate::rename::replace::Replace;
use crate::rename::run::Done;
use crate::scan::DateSource;
use crate::thumbs::ThumbKey;
use crate::ui::path_preview::error_text;
use crate::ui::preview::Preview;
use crate::ui::{cannot_write_text, count, shift_text, system_said};
pub(super) use row::{Level, RenameRow, RowData};
pub(super) use work::Kinds;
use work::{Told, Wish};

/// How long after the last change the plan is made again.
const PLAN_DELAY: Duration = Duration::from_millis(150);

/// The presets of the pattern, in the order of the row (D60).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Preset {
    DateTime,
    DateSessionCounter,
    SlideShow,
    Original,
    Own,
}

impl Preset {
    /// Its place in the list of presets of the page.
    pub(super) fn index(self) -> u32 {
        Self::ALL
            .iter()
            .position(|p| *p == self)
            .map_or(0, |at| at as u32)
    }

    pub(super) const ALL: [Self; 5] = [
        Self::DateTime,
        Self::DateSessionCounter,
        Self::SlideShow,
        Self::Original,
        Self::Own,
    ];

    /// Its value in the settings.
    fn key(self) -> &'static str {
        match self {
            Self::DateTime => "date-time",
            Self::DateSessionCounter => "date-session-counter",
            Self::SlideShow => "slide-show",
            Self::Original => "original",
            Self::Own => "own",
        }
    }

    fn of_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|p| p.key() == key)
            .unwrap_or(Self::DateTime)
    }

    pub(super) fn title(self) -> String {
        match self {
            // Translators: a preset of the names of renamed files.
            Self::DateTime => gettext("Date and Time"),
            // Translators: a preset of the names of renamed files.
            Self::DateSessionCounter => gettext("Date, Session, Counter"),
            // Translators: a preset of the names of renamed files, for the
            // video editor Kdenlive; keep its name as it is.
            Self::SlideShow => gettext("For a Slide Show (Kdenlive)"),
            // Translators: a preset of the names of renamed files: the name
            // the camera gave them.
            Self::Original => gettext("Original from the Camera"),
            // Translators: a preset of the names of renamed files: a pattern
            // typed by hand, as the chip of the import panel.
            Self::Own => gettext("Custom"),
        }
    }

    /// Its pattern; that of a pattern of one's own is in the settings.
    pub(super) fn pattern(self) -> Option<&'static str> {
        match self {
            Self::DateTime => Some("{YYYY}-{MM}-{DD}_{HH}{mm}{ss}{ext|lower}"),
            Self::DateSessionCounter => Some("{date}_{session}_{counter}{ext|lower}"),
            Self::SlideShow => Some("{YYYY}-{MM}-{DD}_{HH}{mm}{ss}_{counter}{ext|lower}"),
            Self::Original | Self::Own => None,
        }
    }

    /// How it counts (D13, D60): the slide show from 1 in each folder, with
    /// four digits and a fifth above 9999.
    fn counter(self) -> Option<(Count, Counter)> {
        let counter = |count, grow| Counter {
            count,
            start: 1,
            step: 1,
            digits: 4,
            grow,
        };
        match self {
            Self::DateSessionCounter => Some((Count::On, counter(Count::On, false))),
            Self::SlideShow => Some((Count::InFolder, counter(Count::InFolder, true))),
            _ => None,
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/bojanowski/Harvest/ui/rename-page.ui")]
    pub(crate) struct RenamePage {
        #[template_child]
        pub(crate) stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(crate) sheet: TemplateChild<adw::BottomSheet>,
        #[template_child]
        pub(crate) filter_banner: TemplateChild<adw::Banner>,
        #[template_child]
        pub(crate) files_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(crate) reading_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub(crate) table: TemplateChild<gtk::ColumnView>,
        #[template_child]
        pub(crate) list: TemplateChild<gtk::ListView>,
        #[template_child]
        pub(crate) panel_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) warning_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub(crate) warning_icon: TemplateChild<gtk::Image>,
        #[template_child]
        pub(crate) warning_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) rename_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) stop_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) count_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) panel: TemplateChild<adw::NavigationView>,
        #[template_child]
        pub(crate) folder_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(crate) subfolders_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) kinds: TemplateChild<adw::ToggleGroup>,
        #[template_child]
        pub(crate) skipped_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) preset_row: TemplateChild<adw::ComboRow>,
        #[template_child]
        pub(crate) pattern_row: TemplateChild<adw::PreferencesRow>,
        #[template_child]
        pub(crate) pattern_view: TemplateChild<gtk::TextView>,
        #[template_child]
        pub(crate) folders_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) more_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(crate) example_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) tokens_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) note_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) count_group: TemplateChild<adw::ToggleGroup>,
        #[template_child]
        pub(crate) start_row: TemplateChild<adw::SpinRow>,
        #[template_child]
        pub(crate) step_row: TemplateChild<adw::SpinRow>,
        #[template_child]
        pub(crate) digits_row: TemplateChild<adw::SpinRow>,
        #[template_child]
        pub(crate) find_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(crate) replace_row: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub(crate) regex_row: TemplateChild<adw::SwitchRow>,
        #[template_child]
        pub(crate) remove_empty_row: TemplateChild<adw::SwitchRow>,
        pub(crate) settings: OnceCell<gio::Settings>,
        /// The rows of the kits, in the order of the plan.
        pub(crate) store: OnceCell<gio::ListStore>,
        pub(crate) filter: OnceCell<gtk::CustomFilter>,
        pub(crate) state: RefCell<State>,
        /// The panel is filled in by the code, not by the user.
        pub(crate) quiet: Cell<bool>,
        /// The window is up to 600 sp wide.
        pub(crate) is_narrow: Cell<bool>,
        /// Where the panel is in the sidebar of the window.
        pub(crate) side: OnceCell<adw::Bin>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for RenamePage {
        const NAME: &'static str = "RenamePage";
        type Type = super::RenamePage;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.install_action("rename.run", None, |page, _, _| page.run());
            klass.install_action("rename.stop", None, |page, _, _| page.stop());
            klass.install_action("rename.show-panel", None, |page, _, _| page.show_panel());
            klass.install_action("rename.show-all", None, |page, _, _| page.show_all());
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for RenamePage {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup();
        }

        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: std::sync::OnceLock<Vec<glib::subclass::Signal>> =
                std::sync::OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    // A rename with this number of so many files is done.
                    glib::subclass::Signal::builder("renamed")
                        .param_types([i64::static_type(), u32::static_type()])
                        .build(),
                    // Something to tell in a toast.
                    glib::subclass::Signal::builder("told")
                        .param_types([String::static_type()])
                        .build(),
                    // Another folder is shown, or none.
                    glib::subclass::Signal::builder("opened").build(),
                    // Files begin to be renamed, or are no more.
                    glib::subclass::Signal::builder("running")
                        .param_types([bool::static_type()])
                        .build(),
                ]
            })
        }
    }

    impl WidgetImpl for RenamePage {}
    impl BinImpl for RenamePage {}
}

glib::wrapper! {
    pub(crate) struct RenamePage(ObjectSubclass<imp::RenamePage>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// What the view works with.
#[derive(Default)]
pub(crate) struct State {
    /// The folder, and the files in it when they were opened from Files.
    pub(crate) asked: Option<look::Asked>,
    /// What was found there.
    pub(crate) looked: Option<Arc<Mutex<Looked>>>,
    /// Stops the look through the folder when set, or when dropped.
    pub(crate) looking: Option<Arc<AtomicBool>>,
    /// The selection that the user changed, by the places of the files.
    pub(crate) selected: HashMap<usize, bool>,
    /// The plan of what is shown, and of which wish.
    pub(crate) plan: Option<Arc<Plan>>,
    /// Counts the plans asked for: the answer to an older one is late.
    pub(crate) planned: u64,
    /// The count of the plan shown: until it is the last one asked for, the
    /// plan shown is not that of the panel, and cannot be carried out.
    pub(crate) shown: u64,
    pub(crate) plan_timer: Option<glib::SourceId>,
    /// The rows by the place of their main file.
    pub(crate) rows: HashMap<usize, RenameRow>,
    /// Set to stop the rename under way.
    pub(crate) running: Option<Arc<AtomicBool>>,
    /// How far it is: done of all.
    pub(crate) progress: (usize, usize),
    /// An import goes into this folder.
    pub(crate) importing: Option<PathBuf>,
    /// The cameras of the photos and videos found, whatever is shown of them.
    pub(crate) cameras: BTreeSet<String>,
    /// Only the rows with notes of this level are shown.
    pub(crate) only: Option<Level>,
}

impl RenamePage {
    fn settings(&self) -> &gio::Settings {
        self.imp()
            .settings
            .get_or_init(|| gio::Settings::new(config::BASE_ID))
    }

    fn database_path() -> PathBuf {
        db::default_path()
    }

    fn setup(&self) {
        let imp = self.imp();
        imp.quiet.set(true);
        let presets: Vec<String> = Preset::ALL.iter().map(|p| p.title()).collect();
        let presets: Vec<&str> = presets.iter().map(String::as_str).collect();
        imp.preset_row
            .set_model(Some(&gtk::StringList::new(&presets)));
        let settings = self.settings();
        let preset = Preset::of_key(&settings.string("rename-preset"));
        imp.preset_row.set_selected(preset.index());
        self.show_preset(preset);
        settings
            .bind("rename-subfolders", &*imp.subfolders_row, "active")
            .build();
        settings
            .bind("rename-remove-empty", &*imp.remove_empty_row, "active")
            .build();
        imp.tokens_label.set_markup(&format!(
            "<a href=\"tokens\">{}</a>",
            glib::markup_escape_text(&gettext("list of tokens"))
        ));
        imp.tokens_label.connect_activate_link(glib::clone!(
            #[weak(rename_to = page)]
            self,
            #[upgrade_or]
            glib::Propagation::Stop,
            move |_, _| {
                page.show_tokens();
                glib::Propagation::Stop
            }
        ));
        imp.quiet.set(false);

        imp.preset_row.connect_selected_notify(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |row| {
                if page.imp().quiet.get() {
                    return;
                }
                let preset = Preset::ALL[row.selected() as usize % Preset::ALL.len()];
                page.choose_preset(preset);
            }
        ));
        // The text view counts its lines while it is laid out, when it cannot
        // ask for a new height; the count is in its adjustment, and the height
        // is asked for right after, when it is not the one needed.
        if let Some(adjustment) = imp.pattern_view.vadjustment() {
            adjustment.connect_changed(glib::clone!(
                #[weak(rename_to = view)]
                imp.pattern_view,
                move |_| {
                    glib::idle_add_local_once(glib::clone!(
                        #[weak]
                        view,
                        move || {
                            let (needed, ..) =
                                view.measure(gtk::Orientation::Vertical, view.width());
                            if needed != view.height() {
                                view.queue_resize();
                            }
                        }
                    ));
                }
            ));
        }
        imp.pattern_view.buffer().connect_changed(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |buffer| {
                // A pattern is one line, however it wraps.
                let text = page.pattern_text();
                if text.contains('\n') {
                    buffer.set_text(&text.replace('\n', ""));
                    return;
                }
                if !page.imp().quiet.get() {
                    page.pattern_typed(&text);
                }
            }
        ));
        imp.subfolders_row.connect_active_notify(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| page.look_again()
        ));
        for row in [&*imp.find_row, &*imp.replace_row] {
            row.connect_changed(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.plan_later()
            ));
        }
        imp.folders_row.connect_active_notify(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| page.plan_later()
        ));
        imp.regex_row.connect_active_notify(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| page.plan_later()
        ));
        for row in [&*imp.start_row, &*imp.step_row, &*imp.digits_row] {
            row.connect_notify_local(
                Some("value"),
                glib::clone!(
                    #[weak(rename_to = page)]
                    self,
                    move |_, _| page.counter_changed()
                ),
            );
        }
        imp.count_group.connect_active_name_notify(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |groups| {
                // “On” goes on from the numbers of the imports.
                let has_start = groups.active_name().as_deref() != Some("on");
                page.imp().start_row.set_sensitive(has_start);
                page.counter_changed();
            }
        ));
        imp.kinds.connect_active_name_notify(glib::clone!(
            #[weak(rename_to = page)]
            self,
            move |_| page.plan_later()
        ));

        settings.connect_changed(
            Some("clock-shifts"),
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_, _| page.plan_later()
            ),
        );

        self.setup_rows();
        self.setup_drop(self.upcast_ref());
        self.setup_drop(imp.panel.upcast_ref());
        self.update_bar();
    }

    /// Folders and files dropped from Files on `place` are opened.
    fn setup_drop(&self, place: &gtk::Widget) {
        let drop = gtk::DropTarget::new(
            gtk::gdk::FileList::static_type(),
            gtk::gdk::DragAction::COPY,
        );
        drop.connect_drop(glib::clone!(
            #[weak(rename_to = page)]
            self,
            #[upgrade_or]
            false,
            move |_, value, _, _| {
                let Ok(files) = value.get::<gtk::gdk::FileList>() else {
                    return false;
                };
                if page.is_renaming() {
                    return false;
                }
                // The files of an iPhone have paths too (D96).
                let files = files.files();
                let paths: Vec<PathBuf> = (files.iter())
                    .filter(|file| file.is_native())
                    .filter_map(FileExt::path)
                    .collect();
                if paths.is_empty() {
                    page.tell_no_files_there();
                    return false;
                }
                page.open_paths(&paths);
                true
            }
        ));
        place.add_controller(drop);
    }

    /// The pattern as it is typed.
    pub(crate) fn pattern_text(&self) -> String {
        let buffer = self.imp().pattern_view.buffer();
        buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), false)
            .to_string()
    }

    pub(crate) fn set_pattern_text(&self, text: &str) {
        self.imp().pattern_view.buffer().set_text(text);
    }

    /// The window is up to 600 sp wide.
    fn is_narrow(&self) -> bool {
        self.imp().is_narrow.get()
    }

    /// `side` is the place of the panel in the sidebar of the window.
    pub(crate) fn set_side(&self, side: &adw::Bin) {
        let _ = self.imp().side.set(side.clone());
        self.set_narrow(self.is_narrow());
    }

    /// The window is up to 600 sp wide, or wider: puts the panel where the
    /// width wants it, in the sheet or in the sidebar; the table is a list in
    /// a narrow window.
    pub(crate) fn set_narrow(&self, narrow: bool) {
        let imp = self.imp();
        imp.is_narrow.set(narrow);
        imp.panel_button.set_visible(narrow);
        imp.sheet.set_open(false);
        if let Some(side) = imp.side.get() {
            if narrow {
                side.set_child(gtk::Widget::NONE);
                imp.sheet.set_sheet(Some(&*imp.panel));
            } else {
                imp.sheet.set_sheet(gtk::Widget::NONE);
                side.set_child(Some(&*imp.panel));
            }
        }
        self.show_files();
        self.update_bar();
    }

    /// The panel is in the sidebar, and there is a folder it is for.
    pub(crate) fn has_side(&self) -> bool {
        !self.is_narrow() && self.imp().state.borrow().asked.is_some()
    }

    /// Opens the sheet of a narrow window.
    fn show_panel(&self) {
        let imp = self.imp();
        imp.sheet.set_open(true);
        crate::ui::focus_sheet_panel(imp.panel.upcast_ref());
    }

    /// Opens `root` for renaming, with only `only` of its files when they
    /// were dropped or opened from Files.
    pub(crate) fn open(&self, root: PathBuf, only: Option<HashSet<PathBuf>>) {
        let deep = match &only {
            // Files in folders of the one they share.
            Some(files) => files.iter().any(|file| file.parent() != Some(&root)),
            None => self.imp().subfolders_row.is_active(),
        };
        self.imp().state.borrow_mut().asked = Some(look::Asked { root, deep, only });
        self.look();
    }

    /// Opens what was dropped or opened from Files: a folder, or files with
    /// the folder they share.
    pub(crate) fn open_paths(&self, paths: &[PathBuf]) {
        // The folder of a rename under way stays; what is opened meanwhile
        // waits for another time, as what is dropped does.
        if self.is_renaming() {
            return;
        }
        if let Some(folder) = paths.iter().find(|path| path.is_dir()) {
            self.open(folder.clone(), None);
            return;
        }
        let files: HashSet<PathBuf> = paths.iter().filter(|p| p.is_file()).cloned().collect();
        let Some(root) = shared_folder(&files) else {
            return;
        };
        self.open(root, Some(files));
    }

    /// The name of the folder shown, for the title of the window.
    pub(crate) fn title(&self) -> Option<String> {
        let root = self.root()?;
        Some(root.file_name()?.to_string_lossy().into_owned())
    }

    /// The cameras of the photos and videos in the folder shown.
    pub(crate) fn cameras(&self) -> BTreeSet<String> {
        self.imp().state.borrow().cameras.clone()
    }

    /// The folder shown, when one is.
    pub(crate) fn root(&self) -> Option<PathBuf> {
        let state = self.imp().state.borrow();
        state.asked.as_ref().map(|asked| asked.root.clone())
    }

    /// Looks through the folder again: “With Subfolders” changed, or files
    /// were renamed.
    pub(crate) fn look_again(&self) {
        let deep = self.imp().subfolders_row.is_active();
        let mut state = self.imp().state.borrow_mut();
        let Some(asked) = state.asked.as_mut() else {
            return;
        };
        if asked.only.is_none() {
            asked.deep = deep;
        }
        drop(state);
        self.look();
    }

    fn look(&self) {
        let imp = self.imp();
        let Some(asked) = imp.state.borrow().asked.clone() else {
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut state = imp.state.borrow_mut();
            if let Some(before) = state.looking.replace(stop.clone()) {
                before.store(true, Ordering::Relaxed);
            }
            state.looked = None;
            state.plan = None;
            // A plan on its way is of the folder before.
            state.planned += 1;
            state.selected.clear();
            state.cameras.clear();
            state.rows.clear();
        }
        if let Some(store) = imp.store.get() {
            store.remove_all();
        }
        self.show_all();
        imp.stack.set_visible_child_name("work");
        self.emit_by_name::<()>("opened", &[]);
        imp.folder_row
            .set_title(&glib::markup_escape_text(&crate::sources::display_path(
                &asked.root,
                &glib::home_dir(),
            )));
        imp.folder_row.set_subtitle("");
        imp.skipped_label.set_visible(false);
        imp.reading_page.set_description(None);
        imp.files_stack.set_visible_child_name("reading");
        self.update_bar();
        let replies = work::look(asked, Self::database_path(), stop.clone());
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = page)]
            self,
            async move {
                while let Ok(told) = replies.recv().await {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    match told {
                        Told::Progress(done, all) => {
                            page.imp()
                                .reading_page
                                .set_description(Some(&reading_text(done, all)));
                        }
                        Told::Done(looked) => page.looked(looked),
                    }
                }
            }
        ));
    }

    fn looked(&self, looked: Result<Looked, CannotOpen>) {
        let imp = self.imp();
        imp.state.borrow_mut().looking = None;
        let looked = match looked {
            Ok(looked) => looked,
            Err(e) => {
                let text = cannot_open_text(&e);
                imp.state.borrow_mut().asked = None;
                imp.stack.set_visible_child_name("empty");
                self.emit_by_name::<()>("opened", &[]);
                self.emit_by_name::<()>("told", &[&text]);
                return;
            }
        };
        imp.folder_row.set_subtitle(&files_text(&looked));
        let skipped = skipped_text(&looked);
        imp.skipped_label.set_label(&skipped);
        imp.skipped_label.set_visible(!skipped.is_empty());
        let none = looked.shown.is_empty();
        imp.state.borrow_mut().cameras = (looked.files.files.iter())
            .filter_map(|file| file.media.as_ref())
            .map(|media| media.camera.clone())
            .filter(|camera| !camera.is_empty())
            .collect();
        imp.state.borrow_mut().looked = Some(Arc::new(Mutex::new(looked)));
        if none {
            imp.files_stack.set_visible_child_name("none");
        }
        self.plan_now();
    }

    fn choose_preset(&self, preset: Preset) {
        if let Err(e) = self.settings().set_string("rename-preset", preset.key()) {
            glib::g_warning!("harvest", "cannot save the preset: {e}");
        }
        self.show_preset(preset);
        self.plan_later();
    }

    /// Fills in the panel with a preset.
    fn show_preset(&self, preset: Preset) {
        let imp = self.imp();
        imp.quiet.set(true);
        let pattern = match preset.pattern() {
            Some(pattern) => pattern.to_owned(),
            None => self.settings().string("rename-pattern").to_string(),
        };
        self.set_pattern_text(&pattern);
        let has_pattern = preset != Preset::Original;
        imp.pattern_row.set_visible(has_pattern);
        imp.tokens_label.set_visible(has_pattern);
        imp.folders_row.set_visible(has_pattern);
        imp.more_row.set_visible(has_pattern);
        if let Some((count, counter)) = preset.counter() {
            imp.count_group.set_active_name(Some(count_name(count)));
            imp.start_row.set_value(counter.start as f64);
            imp.step_row.set_value(counter.step as f64);
            imp.digits_row.set_value(counter.digits as f64);
        }
        let note = match preset {
            // Translators: the note under the preset for Kdenlive.
            Preset::SlideShow => gettext(
                "The names sort as the photos were taken, also from several cameras. Their clocks must agree or be corrected in Preferences; HEIC photos are to be exported to JPEG first. Above 9999 files in a folder the counter has five digits.",
            ),
            // Translators: the note under the preset of the names on the card.
            Preset::Original => {
                gettext("The names the files had on the card, according to the Log.")
            }
            _ => String::new(),
        };
        imp.note_label.set_label(&note);
        imp.note_label.set_visible(!note.is_empty());
        imp.quiet.set(false);
    }

    fn preset(&self) -> Preset {
        let selected = self.imp().preset_row.selected() as usize;
        Preset::ALL
            .get(selected)
            .copied()
            .unwrap_or(Preset::DateTime)
    }

    /// A pattern typed over that of a preset makes it one's own.
    fn pattern_typed(&self, text: &str) {
        let imp = self.imp();
        if let Err(e) = self.settings().set_string("rename-pattern", text) {
            glib::g_warning!("harvest", "cannot save the pattern: {e}");
        }
        if self.preset().pattern().is_some_and(|p| p != text) {
            imp.quiet.set(true);
            imp.preset_row.set_selected(Preset::Own.index());
            if let Err(e) = self
                .settings()
                .set_string("rename-preset", Preset::Own.key())
            {
                glib::g_warning!("harvest", "cannot save the preset: {e}");
            }
            imp.note_label.set_visible(false);
            imp.quiet.set(false);
        }
        self.plan_later();
    }

    fn counter_changed(&self) {
        if !self.imp().quiet.get() {
            self.plan_later();
        }
    }

    /// The wish of the panel, or why the pattern cannot be read.
    fn wish(&self) -> Result<Wish, String> {
        let imp = self.imp();
        let (naming, replace) = if self.preset() == Preset::Original {
            (Naming::Original, None)
        } else {
            let text = self.pattern_text();
            let pattern = work::parsed(&text).map_err(|e| error_text(&e))?;
            let replace = Replace::new(
                &imp.find_row.text(),
                &imp.replace_row.text(),
                imp.regex_row.is_active(),
            )?;
            (Naming::Pattern(pattern), replace)
        };
        let count = match imp.count_group.active_name().as_deref() {
            Some("folder") => Count::InFolder,
            Some("day") => Count::InDay,
            _ => Count::On,
        };
        let number = |row: &adw::SpinRow| row.value().max(1.0) as u64;
        let counter = Counter {
            count,
            start: number(&imp.start_row),
            step: number(&imp.step_row),
            digits: number(&imp.digits_row) as usize,
            grow: self.preset() == Preset::SlideShow,
        };
        let kinds = self.kinds();
        Ok(Wish {
            naming,
            organize: imp.folders_row.is_active(),
            counter,
            continuous: count == Count::On,
            replace,
            selected: imp.state.borrow().selected.clone(),
            kinds,
            photos: gettext("Photos"),
            videos: gettext("Videos"),
            shifts: Shifts::of_settings(self.settings()),
        })
    }

    /// Makes the plan again a moment after the last change.
    fn plan_later(&self) {
        let imp = self.imp();
        let mut state = imp.state.borrow_mut();
        if let Some(timer) = state.plan_timer.take() {
            timer.remove();
        }
        state.plan_timer = Some(glib::timeout_add_local_once(
            PLAN_DELAY,
            glib::clone!(
                #[weak(rename_to = page)]
                self,
                move || {
                    page.imp().state.borrow_mut().plan_timer = None;
                    page.plan_now();
                }
            ),
        ));
        // A plan on its way is late already.
        state.planned += 1;
        drop(state);
        self.update_bar();
    }

    fn plan_now(&self) {
        let imp = self.imp();
        let wish = self.wish();
        let looked = imp.state.borrow().looked.clone();
        let example = match &wish {
            Ok(_) => String::new(),
            Err(e) => e.clone(),
        };
        self.show_example(None, &example);
        let (Ok(wish), Some(looked)) = (wish, looked) else {
            imp.state.borrow_mut().plan = None;
            self.update_bar();
            return;
        };
        let planned = {
            let mut state = imp.state.borrow_mut();
            state.planned += 1;
            state.planned
        };
        let database = Self::database_path();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = page)]
            self,
            async move {
                let made = {
                    let looked = looked.clone();
                    gio::spawn_blocking(move || work::plan(&looked, &wish, &database)).await
                };
                let Ok(plan) = made else {
                    return;
                };
                {
                    let mut state = page.imp().state.borrow_mut();
                    if state.planned != planned {
                        return;
                    }
                    state.shown = planned;
                }
                page.show_plan(Arc::new(plan), &looked);
            }
        ));
    }

    /// The rows, the example and the bar of a plan.
    fn show_plan(&self, plan: Arc<Plan>, looked: &Mutex<Looked>) {
        let imp = self.imp();
        let looked = looked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let shown: HashSet<usize> = looked.shown.iter().copied().collect();
        let store = imp.store.get().expect("made at the start");
        let mut state = imp.state.borrow_mut();
        let fresh = state.rows.is_empty();
        let mut added = Vec::new();
        let mut example = None;
        for kit in &plan.kits {
            let main = kit.files[0];
            if !shown.contains(&main) {
                continue;
            }
            let data = row_data(&looked, kit);
            if example.is_none() && kit.selected && kit.problem.is_none() {
                example = data.new.clone();
            }
            match state.rows.get(&main) {
                Some(row) => row.set_data(data),
                None => {
                    let row = RenameRow::new(data);
                    state.rows.insert(main, row.clone());
                    added.push(row);
                }
            }
        }
        drop(looked);
        state.plan = Some(plan);
        drop(state);
        if fresh || !added.is_empty() {
            store.extend_from_slice(&added);
        } else {
            store.items_changed(0, store.n_items(), store.n_items());
        }
        if let Some(filter) = imp.filter.get() {
            filter.changed(gtk::FilterChange::Different);
        }
        if store.n_items() > 0 {
            imp.files_stack.set_visible_child_name(self.files_page());
        }
        self.show_example(example.as_deref(), "");
        self.update_bar();
    }

    fn files_page(&self) -> &'static str {
        if self.is_narrow() { "list" } else { "table" }
    }

    /// The table, or the list in a narrow window, once there are rows.
    fn show_files(&self) {
        let imp = self.imp();
        let page = imp.files_stack.visible_child_name();
        if matches!(page.as_deref(), Some("table" | "list")) {
            imp.files_stack.set_visible_child_name(self.files_page());
        }
    }

    fn show_example(&self, name: Option<&str>, error: &str) {
        let imp = self.imp();
        let text = match name {
            // Translators: under the pattern of renaming, as
            // “Example: 2024-08-17_073012.jpg”.
            Some(name) => gettext("Example: {name}").replace("{name}", name),
            None => error.to_owned(),
        };
        imp.example_label.set_label(&text);
        imp.example_label.set_visible(!text.is_empty());
    }

    fn show_tokens(&self) {
        crate::ui::path_preview::show_tokens(self, true);
    }

    /// The text and buttons of the bar.
    fn update_bar(&self) {
        let imp = self.imp();
        let state = imp.state.borrow();
        let running = state.running.is_some();
        imp.rename_button.set_visible(!running);
        imp.stop_button.set_visible(running);
        imp.panel.set_sensitive(!running);
        imp.table.set_sensitive(!running);
        imp.list.set_sensitive(!running);
        if running {
            let (done, all) = state.progress;
            imp.count_label.set_label(&renaming_text(done, all));
            imp.count_label.set_visible(true);
            imp.warning_box.set_visible(false);
            return;
        }
        let plan = state.plan.clone();
        let (files, moves, problems, of_file) = plan.as_ref().map_or((0, 0, 0, 0), |plan| {
            let selected = plan.kits.iter().filter(|k| k.selected);
            let files = selected.clone().map(|k| k.files.len()).sum::<usize>();
            let of_file = (selected.clone())
                .filter(|k| {
                    k.notes.contains(&Note::DateOfFile) && !k.notes.contains(&Note::Unchanged)
                })
                .count();
            (files, plan.files(), plan.problems(), of_file)
        });
        imp.count_label.set_label(&count_text(files));
        // The button has the same number, unless some files stay as they are.
        imp.count_label
            .set_visible(!self.is_narrow() && files != moves);
        let busy = state.importing.is_some();
        let (warning, level) = if problems > 0 && self.is_narrow() {
            (conflicts_text(problems), Level::Error)
        } else if problems > 0 {
            (problems_text(problems), Level::Error)
        } else if busy {
            (
                gettext("An import into this folder is in progress"),
                Level::Warning,
            )
        } else if of_file > 0 {
            (date_of_file_text(of_file), Level::Warning)
        } else {
            (String::new(), Level::Quiet)
        };
        imp.warning_label.set_label(&warning);
        imp.warning_label
            .set_tooltip_text((!warning.is_empty()).then_some(warning.as_str()));
        imp.warning_box.set_visible(!warning.is_empty());
        for class in ["warning", "error"] {
            imp.warning_icon.remove_css_class(class);
        }
        imp.warning_icon.add_css_class(level.class());
        let label = if self.is_narrow() && moves > 0 {
            gettext("_Rename…")
        } else {
            rename_label(moves)
        };
        imp.rename_button.set_label(&label);
        let fresh = state.plan_timer.is_none() && state.shown == state.planned;
        let can = plan.as_ref().is_some_and(|p| p.can_run()) && !busy && fresh;
        drop(state);
        self.action_set_enabled("rename.run", can);
    }

    /// Carries out the plan shown.
    fn run(&self) {
        let imp = self.imp();
        let (plan, root) = {
            let state = imp.state.borrow();
            let (Some(plan), Some(asked)) = (state.plan.clone(), state.asked.as_ref()) else {
                return;
            };
            (plan, asked.root.clone())
        };
        if !plan.can_run() || imp.state.borrow().running.is_some() {
            return;
        }
        let pattern = match self.preset() {
            Preset::Original => self.preset().title(),
            _ => self.pattern_text(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut state = imp.state.borrow_mut();
            state.running = Some(stop.clone());
            state.progress = (0, plan.moves.len());
        }
        self.emit_by_name::<()>("running", &[&true]);
        self.update_bar();
        let remove_empty = imp.folders_row.is_active() && imp.remove_empty_row.is_active();
        let replies = work::rename(
            root,
            plan.clone(),
            pattern,
            Self::database_path(),
            stop,
            remove_empty,
        );
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = page)]
            self,
            async move {
                while let Ok(told) = replies.recv().await {
                    match told {
                        Told::Progress(done, all) => {
                            page.imp().state.borrow_mut().progress = (done, all);
                            page.update_bar();
                        }
                        Told::Done(done) => page.renamed(done, &plan),
                    }
                }
            }
        ));
    }

    fn renamed(&self, done: Result<Done, work::NotRenamed>, plan: &Plan) {
        let imp = self.imp();
        imp.state.borrow_mut().running = None;
        self.emit_by_name::<()>("running", &[&false]);
        match done {
            Ok(done) => {
                self.keep_opened(plan);
                let files = count(done.files);
                self.emit_by_name::<()>("renamed", &[&done.id, &files]);
            }
            Err(e) => {
                let text = not_renamed_text(&e);
                self.emit_by_name::<()>("told", &[&text]);
            }
        }
        self.look_again();
    }

    /// The files opened alone are shown by the names that `plan` gave them
    /// too. The old names stay, for an undo.
    fn keep_opened(&self, plan: &Plan) {
        let mut state = self.imp().state.borrow_mut();
        let Some(asked) = state.asked.as_mut() else {
            return;
        };
        let Some(only) = asked.only.as_mut() else {
            return;
        };
        for renamed in plan.moves.iter().filter(|m| !is_comments(&m.folder)) {
            only.insert(asked.root.join(&renamed.new_folder).join(&renamed.new));
        }
    }

    fn stop(&self) {
        if let Some(stop) = self.imp().state.borrow().running.as_ref() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    /// A rename is under way.
    pub(crate) fn is_renaming(&self) -> bool {
        self.imp().state.borrow().running.is_some()
    }

    /// An import goes into `destination`, or none.
    pub(crate) fn set_importing(&self, destination: Option<PathBuf>) {
        let root = self.root();
        let into = destination.filter(|destination| {
            root.as_ref()
                .is_some_and(|root| shares_files(root, destination))
        });
        self.imp().state.borrow_mut().importing = into;
        self.update_bar();
    }

    pub(crate) async fn choose_folder(&self) {
        // The folder of a rename under way stays.
        if self.is_renaming() {
            return;
        }
        let Some(window) = self.root_window() else {
            return;
        };
        let dialog = gtk::FileDialog::builder()
            .title(choose_folder_title())
            .modal(true)
            .build();
        match dialog.select_folder_future(Some(&window)).await {
            Ok(file) => match file.path().filter(|_| file.is_native()) {
                Some(path) => self.open(path, None),
                None => self.tell_no_files_there(),
            },
            Err(e) if e.matches(gtk::DialogError::Dismissed) => {}
            Err(e) => glib::g_warning!("harvest", "cannot choose a folder: {e}"),
        }
    }

    fn tell_no_files_there(&self) {
        let text = gettext("Files in this location cannot be renamed");
        self.emit_by_name::<()>("told", &[&text]);
    }

    fn root_window(&self) -> Option<gtk::Window> {
        gtk::Widget::root(self.upcast_ref()).and_downcast()
    }

    /// Selects every row shown, or none; those the filter hides stay.
    pub(crate) fn select_all(&self, selected: bool) {
        let imp = self.imp();
        let rows: Vec<RenameRow> = (imp.list.model().iter())
            .flat_map(|model| model.iter::<glib::Object>().flatten())
            .filter_map(|row| row.downcast().ok())
            .collect();
        let mut state = imp.state.borrow_mut();
        for row in rows {
            row.update(|data| data.selected = selected);
            state.selected.insert(row.data().file, selected);
        }
        drop(state);
        if let Some(store) = imp.store.get() {
            store.items_changed(0, store.n_items(), store.n_items());
        }
        self.plan_later();
    }

    fn toggle(&self, file: usize, selected: bool) {
        let imp = self.imp();
        let mut state = imp.state.borrow_mut();
        if let Some(row) = state.rows.get(&file) {
            if row.data().selected == selected {
                return;
            }
            row.update(|data| data.selected = selected);
        }
        state.selected.insert(file, selected);
        drop(state);
        self.plan_later();
    }

    /// Only the rows with notes of `level` are shown.
    pub(crate) fn show_only(&self, level: Level) {
        let imp = self.imp();
        imp.state.borrow_mut().only = Some(level);
        let title = match level {
            Level::Error => gettext("Only the files that cannot get their new names"),
            Level::Warning => gettext("Only the files with a note"),
            Level::Quiet => gettext("Only the files that stay as they are"),
        };
        imp.filter_banner.set_title(&title);
        imp.filter_banner.set_revealed(true);
        if let Some(filter) = imp.filter.get() {
            filter.changed(gtk::FilterChange::Different);
        }
    }

    fn show_all(&self) {
        let imp = self.imp();
        imp.state.borrow_mut().only = None;
        imp.filter_banner.set_revealed(false);
        if let Some(filter) = imp.filter.get() {
            filter.changed(gtk::FilterChange::Different);
        }
    }

    /// The model of the table and the list, and the widgets of their rows.
    fn setup_rows(&self) {
        let imp = self.imp();
        let store = gio::ListStore::new::<RenameRow>();
        let page = self.downgrade();
        let filter = gtk::CustomFilter::new(move |item| {
            let Some(row) = item.downcast_ref::<RenameRow>() else {
                return false;
            };
            let Some(page) = page.upgrade() else {
                return true;
            };
            let data = row.data();
            let kinds_ok = data.kind.is_none_or(|kind| page.kinds().takes(kind));
            let only = page.imp().state.borrow().only;
            kinds_ok && only.is_none_or(|level| data.level() == level && !data.notes.is_empty())
        });
        let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
        let sorted = gtk::SortListModel::new(Some(filtered), imp.table.sorter());
        let selection = gtk::NoSelection::new(Some(sorted.clone()));
        imp.table.set_model(Some(&selection));
        imp.list
            .set_model(Some(&gtk::NoSelection::new(Some(sorted))));
        imp.list.set_factory(Some(&self.list_factory()));
        self.add_columns();
        let _ = imp.store.set(store);
        let _ = imp.filter.set(filter);
    }

    fn kinds(&self) -> Kinds {
        match self.imp().kinds.active_name().as_deref() {
            Some("photos") => Kinds::Photos,
            Some("videos") => Kinds::Videos,
            _ => Kinds::All,
        }
    }

    fn add_columns(&self) {
        let imp = self.imp();
        let by = |key: fn(&RowData) -> String| {
            gtk::CustomSorter::new(move |a, b| {
                let (Some(a), Some(b)) =
                    (a.downcast_ref::<RenameRow>(), b.downcast_ref::<RenameRow>())
                else {
                    return gtk::Ordering::Equal;
                };
                key(&a.data()).cmp(&key(&b.data())).into()
            })
        };
        let columns: [(
            String,
            gtk::SignalListItemFactory,
            Option<gtk::CustomSorter>,
            bool,
        ); 6] = [
            (String::new(), self.check_factory(), None, false),
            (String::new(), preview_factory(), None, false),
            // Translators: the title of a column of the table of renaming.
            (
                gettext("Current Name"),
                label_factory(|d| d.old.clone(), false, false),
                Some(by(|d| d.old.clone())),
                true,
            ),
            // Translators: the title of a column of the table of renaming.
            (
                gettext("New Name"),
                label_factory(
                    |d| d.new.clone().unwrap_or_else(|| "—".to_owned()),
                    true,
                    false,
                ),
                Some(by(|d| d.new.clone().unwrap_or_default())),
                true,
            ),
            // Translators: the title of a column of the table of renaming.
            (
                gettext("Taken"),
                label_factory(|d| d.date.clone(), false, true),
                Some(by(|d| d.sort_date.clone())),
                false,
            ),
            // Translators: the title of a column of the table of renaming.
            (gettext("Notes"), self.notes_factory(), None, true),
        ];
        for (title, factory, sorter, expand) in columns {
            let column = gtk::ColumnViewColumn::new(Some(&title), Some(factory));
            column.set_expand(expand);
            if let Some(sorter) = sorter {
                column.set_sorter(Some(&sorter));
            }
            imp.table.append_column(&column);
        }
    }

    fn check_factory(&self) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();
        let page = self.downgrade();
        factory.connect_setup(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let check = gtk::CheckButton::new();
            let page = page.clone();
            let bound = item.downgrade();
            check.connect_toggled(move |check| {
                let (Some(page), Some(item)) = (page.upgrade(), bound.upgrade()) else {
                    return;
                };
                if let Some(row) = item.item().and_downcast::<RenameRow>() {
                    let file = row.data().file;
                    page.toggle(file, check.is_active());
                }
            });
            item.set_child(Some(&check));
        });
        factory.connect_bind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let (Some(row), Some(check)) = (
                item.item().and_downcast::<RenameRow>(),
                item.child().and_downcast::<gtk::CheckButton>(),
            ) else {
                return;
            };
            let data = row.data();
            check.set_active(data.selected);
            check_named(&check, &data.old);
        });
        factory
    }

    fn notes_factory(&self) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();
        let page = self.downgrade();
        factory.connect_setup(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let button = gtk::Button::new();
            button.add_css_class("flat");
            button.set_halign(gtk::Align::Start);
            button.set_child(Some(&notes_box()));
            let page = page.clone();
            let bound = item.downgrade();
            button.connect_clicked(move |_| {
                let (Some(page), Some(item)) = (page.upgrade(), bound.upgrade()) else {
                    return;
                };
                if let Some(row) = item.item().and_downcast::<RenameRow>() {
                    let level = row.data().level();
                    page.show_only(level);
                }
            });
            item.set_child(Some(&button));
        });
        factory.connect_bind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let (Some(row), Some(button)) = (
                item.item().and_downcast::<RenameRow>(),
                item.child().and_downcast::<gtk::Button>(),
            ) else {
                return;
            };
            let data = row.data();
            let Some(notes) = button.child().and_downcast::<adw::WrapBox>() else {
                return;
            };
            show_notes(&notes, &data);
            button.set_visible(!data.notes.is_empty());
            button.set_tooltip_text(Some(&gettext("Show only these")));
        });
        factory
    }

    /// The rows of a narrow window: thumbnail, the old name over the new
    /// one and the note, and the check box at the end.
    fn list_factory(&self) -> gtk::SignalListItemFactory {
        let factory = gtk::SignalListItemFactory::new();
        let page = self.downgrade();
        factory.connect_setup(move |_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            item.set_activatable(false);
            let grid = gtk::Grid::builder()
                .column_spacing(12)
                .row_spacing(2)
                .build();
            let preview = glib::Object::new::<Preview>();
            preview.set_size_request(48, 32);
            preview.set_natural_width(48);
            preview.set_valign(gtk::Align::Center);
            grid.attach(&preview, 0, 0, 1, 3);
            let old = gtk::Label::builder()
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build();
            old.add_css_class("caption");
            old.add_css_class("dimmed");
            let new = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .build();
            grid.attach(&old, 1, 0, 1, 1);
            grid.attach(&new, 1, 1, 1, 1);
            grid.attach(&notes_box(), 1, 2, 1, 1);
            let check = gtk::CheckButton::new();
            check.set_valign(gtk::Align::Center);
            let page = page.clone();
            let bound = item.downgrade();
            check.connect_toggled(move |check| {
                let (Some(page), Some(item)) = (page.upgrade(), bound.upgrade()) else {
                    return;
                };
                if let Some(row) = item.item().and_downcast::<RenameRow>() {
                    let file = row.data().file;
                    page.toggle(file, check.is_active());
                }
            });
            grid.attach(&check, 2, 0, 1, 3);
            item.set_child(Some(&grid));
        });
        factory.connect_bind(|_, item| {
            let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                return;
            };
            let (Some(row), Some(grid)) = (
                item.item().and_downcast::<RenameRow>(),
                item.child().and_downcast::<gtk::Grid>(),
            ) else {
                return;
            };
            let data = row.data();
            let at = |column, row| grid.child_at(column, row);
            if let Some(preview) = at(0, 0).and_downcast::<Preview>() {
                show_thumbnail(&preview, &data);
            }
            if let Some(label) = at(1, 0).and_downcast::<gtk::Label>() {
                label.set_label(&data.old);
            }
            if let Some(label) = at(1, 1).and_downcast::<gtk::Label>() {
                label.set_label(data.new.as_deref().unwrap_or("—"));
            }
            if let Some(notes) = at(1, 2).and_downcast::<adw::WrapBox>() {
                show_notes(&notes, &data);
                notes.set_visible(!data.notes.is_empty());
            }
            if let Some(check) = at(2, 0).and_downcast::<gtk::CheckButton>() {
                check.set_active(data.selected);
                check_named(&check, &data.old);
            }
        });
        factory
    }
}

/// Where the notes of a row are: a screen reader reads them as one text.
/// A note goes on to a second line rather than being cut short.
fn notes_box() -> adw::WrapBox {
    adw::WrapBox::builder()
        .child_spacing(4)
        .valign(gtk::Align::Center)
        .accessible_role(gtk::AccessibleRole::Label)
        .build()
}

/// Shows the notes of `data` in `notes`, each in the color of its level.
fn show_notes(notes: &adw::WrapBox, data: &RowData) {
    notes.remove_all();
    for (at, (text, level)) in data.notes.iter().enumerate() {
        let last = at + 1 == data.notes.len();
        let label = gtk::Label::builder()
            .label(if last {
                text.clone()
            } else {
                format!("{text} ·")
            })
            .wrap(true)
            .xalign(0.0)
            .css_classes(["caption", level.class()])
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        notes.append(&label);
    }
    let read: &gtk::Widget = notes.upcast_ref();
    read.update_property(&[gtk::accessible::Property::Label(&data.notes_text())]);
}

/// The check box of a row is named for a screen reader by the file it
/// renames.
fn check_named(check: &gtk::CheckButton, name: &str) {
    check.update_property(&[gtk::accessible::Property::Label(&rename_check_label(name))]);
}

/// The name of the check box of the row of `name`.
pub(crate) fn rename_check_label(name: &str) -> String {
    // Translators: read by a screen reader at the check box of a file.
    gettext("Rename {name}").replace("{name}", name)
}

fn preview_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let preview = glib::Object::new::<Preview>();
        preview.set_size_request(48, 32);
        preview.set_natural_width(48);
        item.set_child(Some(&preview));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(row), Some(preview)) = (
            item.item().and_downcast::<RenameRow>(),
            item.child().and_downcast::<Preview>(),
        ) else {
            return;
        };
        show_thumbnail(&preview, &row.data());
    });
    factory
}

fn show_thumbnail(preview: &Preview, data: &RowData) {
    match &data.thumb {
        Some(key) => preview.show_file(key, &data.old),
        None => preview.clear(),
    }
}

/// A cell of text: a name is shortened in its middle where it has no room;
/// when it was taken (`wraps`) goes on to a second line instead, so that
/// its seconds are always seen (D68).
fn label_factory(
    text: fn(&RowData) -> String,
    bold: bool,
    wraps: bool,
) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let label = gtk::Label::builder().xalign(0.0).build();
        if wraps {
            label.set_wrap(true);
        } else {
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        }
        if bold {
            label.add_css_class("heading");
        }
        item.set_child(Some(&label));
    });
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(row), Some(label)) = (
            item.item().and_downcast::<RenameRow>(),
            item.child().and_downcast::<gtk::Label>(),
        ) else {
            return;
        };
        let text = text(&row.data());
        label.set_label(&text);
        label.set_tooltip_text(Some(&text));
    });
    factory
}

/// What a row of `kit` shows.
fn row_data(looked: &Looked, kit: &Kit) -> RowData {
    let files = &looked.files.files;
    let main = &files[kit.files[0]];
    let media = main.media.as_ref();
    let old = main.folder.join(&main.name).to_string_lossy().into_owned();
    let mut others: Vec<String> = (kit.files[1..].iter())
        .map(|i| split(&files[*i].name).1.trim_start_matches('.').to_owned())
        .collect();
    if !kit.comments.is_empty() {
        others.push(comment_note());
    }
    let mut notes = Vec::new();
    match &kit.problem {
        // Translators: a note of the table of renaming.
        Some(Problem::Taken(_)) => {
            notes.push((gettext("A file with this name exists"), Level::Error))
        }
        // Translators: a note of the table of renaming.
        Some(Problem::NoDate) => notes.push((gettext("No date"), Level::Error)),
        // Translators: a note of the table of renaming.
        Some(Problem::BadName) => notes.push((gettext("Name not allowed"), Level::Error)),
        None => {}
    }
    for note in &kit.notes {
        notes.push(match note {
            // Translators: a note of the table of renaming.
            Note::Unchanged => (gettext("Unchanged"), Level::Quiet),
            // Translators: a note of the table of renaming: the date is that
            // of the file.
            Note::DateOfFile => (gettext("date of the file"), Level::Warning),
            Note::Shifted => match kit.taken.as_ref().and_then(|t| t.shift.as_ref()) {
                Some(shift) => (shift_text(&shift.camera, shift.by), Level::Quiet),
                None => continue,
            },
            Note::Suffix(n) => (format!("-{n}"), Level::Quiet),
            // Translators: a note of the table of renaming: the name on the
            // card is not known.
            Note::NotInLog => (gettext("Not in the Log"), Level::Warning),
        });
    }
    if !others.is_empty() {
        notes.push((format!("+ {}", others.join(", ")), Level::Quiet));
    }
    notes.sort_by_key(|(_, level)| std::cmp::Reverse(*level));
    let taken = kit.taken.as_ref();
    let date = taken.map_or_else(
        || gettext("no date"),
        |taken| {
            let text = super::window::clock::taken_text(&taken.time);
            if taken.source == DateSource::Modified {
                format!("~{text}")
            } else {
                text
            }
        },
    );
    let path = looked.root.join(&main.folder).join(&main.name);
    RowData {
        file: kit.files[0],
        kind: media.map(|m| m.kind),
        thumb: Some(ThumbKey {
            path,
            size: main.size,
            mtime_ns: i128::from(main.mtime_ns),
        }),
        old,
        // With its folder where it goes to another one.
        new: (kit.problem.is_none() && kit.selected).then(|| {
            if kit.new_folder == kit.folder {
                kit.names[0].clone()
            } else {
                kit.new_folder
                    .join(&kit.names[0])
                    .to_string_lossy()
                    .into_owned()
            }
        }),
        sort_date: taken.map(|t| t.time.iso()).unwrap_or_default(),
        date,
        notes,
        // As the user wished: a kit shown was selected when looked at.
        selected: kit.selected,
    }
}

/// The folder that `files` are all in, nearest to them.
fn shared_folder(files: &HashSet<PathBuf>) -> Option<PathBuf> {
    let mut folders = files.iter().filter_map(|file| file.parent());
    let mut shared = folders.next()?.to_owned();
    for folder in folders {
        while !folder.starts_with(&shared) {
            shared = shared.parent()?.to_owned();
        }
    }
    Some(shared)
}

fn cannot_open_text(e: &CannotOpen) -> String {
    match e {
        // Translators: the folder chosen for renaming is on a card.
        CannotOpen::Card => {
            gettext("This is the card of a camera. Files on a card are not renamed.")
        }
        // Translators: {reason} says why a folder cannot be opened.
        CannotOpen::Io(e) => {
            gettext("The folder cannot be opened: {reason}").replace("{reason}", &system_said(e))
        }
    }
}

/// Why files were not renamed, and what became of them.
fn not_renamed_text(e: &work::NotRenamed) -> String {
    use crate::rename::run::Why;
    let failed = match e {
        work::NotRenamed::Open(e) => return cannot_open_text(e),
        work::NotRenamed::Database(e) => return cannot_write_text(e),
        work::NotRenamed::Run(failed) => failed,
    };
    let name = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let why = match &failed.why {
        // Translators: renaming stopped when asked to.
        Why::Stopped => gettext("Renaming stopped"),
        // Translators: {name} is a file.
        Why::Changed(path) => {
            gettext("{name} has changed: the preview is made again").replace("{name}", &name(path))
        }
        Why::Busy => gettext("Another rename is in progress in this folder"),
        Why::NumbersGone => {
            gettext("An import used the numbers of the counter: the preview is made again")
        }
        Why::CannotKeepFiles => {
            gettext("This file system could replace files: nothing is renamed on it")
        }
        // Translators: {name} is a file, {reason} what the system said.
        Why::File(path, e) => gettext("{name} cannot be renamed: {reason}")
            .replace("{name}", &name(path))
            .replace("{reason}", &system_said(e)),
        // Translators: {name} is a file, {error} what the system said.
        Why::CannotWrite(path, e) => {
            gettext("{name} cannot be renamed: the folder cannot be written to ({error})")
                .replace("{name}", &name(path))
                .replace("{error}", &system_said(e))
        }
        Why::Database(e) => cannot_write_text(e),
        Why::NotReady => gettext("Nothing to rename"),
    };
    let left = count(failed.left.len());
    let rest = if failed.again {
        // Translators: after renaming failed.
        gettext("What was renamed is undone at the next start.")
    } else if left > 0 {
        // Translators: after renaming failed: {n} files keep other names.
        ngettext(
            "All files but {n} have their old names.",
            "All files but {n} have their old names.",
            left,
        )
        .replace("{n}", &left.to_string())
    } else {
        // Translators: after renaming failed.
        gettext("Every file has its old name.")
    };
    format!("{why}. {rest}")
}

fn count_name(count: Count) -> &'static str {
    match count {
        Count::On => "on",
        Count::InFolder => "folder",
        Count::InDay => "day",
    }
}

pub(super) fn choose_folder_title() -> String {
    gettext("Rename Files in a Folder")
}

/// What the note of a kit says of its comments of gThumb, after the
/// extensions of the files that go with its photo.
pub(crate) fn comment_note() -> String {
    // Translators: a note of the table of renaming: after the extensions of
    // the files that go with a photo, its comment in gThumb goes with it too.
    gettext("gThumb comment")
}

fn reading_text(done: usize, all: usize) -> String {
    let all_ = count(all);
    // Translators: while a folder is read for renaming.
    ngettext("{done} of {n} file", "{done} of {n} files", all_)
        .replace("{done}", &done.to_string())
        .replace("{n}", &all.to_string())
}

/// “7 photos and videos”.
fn files_text(looked: &Looked) -> String {
    let files = looked.shown.len();
    // Translators: the photos and videos of a folder to rename in.
    ngettext("{n} photo or video", "{n} photos and videos", count(files))
        .replace("{n}", &files.to_string())
}

fn skipped_text(looked: &Looked) -> String {
    let others = looked
        .files
        .files
        .iter()
        .filter(|f| f.media.is_none())
        .count();
    if others == 0 {
        return String::new();
    }
    let n = count(others);
    // Translators: under the folder to rename in: files that are no photos
    // or videos, which go with one or stay.
    ngettext("Skipped {n} other file.", "Skipped {n} other files.", n)
        .replace("{n}", &others.to_string())
}

fn count_text(files: usize) -> String {
    let n = count(files);
    ngettext("{n} file", "{n} files", n).replace("{n}", &files.to_string())
}

fn renaming_text(done: usize, all: usize) -> String {
    let n = count(all);
    // Translators: in the bar while files are renamed.
    ngettext("Renaming: {done} of {n}", "Renaming: {done} of {n}", n)
        .replace("{done}", &done.to_string())
        .replace("{n}", &all.to_string())
}

fn problems_text(problems: usize) -> String {
    let n = count(problems);
    // Translators: in the bar of renaming, on one line.
    ngettext(
        "{n} file cannot get its new name. Deselect it or change the pattern.",
        "{n} files cannot get their new names. Deselect them or change the pattern.",
        n,
    )
    .replace("{n}", &problems.to_string())
}

/// The same in a narrow window.
fn conflicts_text(problems: usize) -> String {
    let n = count(problems);
    // Translators: in the bar of renaming in a narrow window.
    ngettext("{n} conflict", "{n} conflicts", n).replace("{n}", &problems.to_string())
}

fn date_of_file_text(files: usize) -> String {
    let n = count(files);
    // Translators: in the bar of renaming: the photo has no date of its own.
    ngettext(
        "{n} file has the date of the file",
        "{n} files have the date of the file",
        n,
    )
    .replace("{n}", &files.to_string())
}

fn rename_label(moves: usize) -> String {
    if moves == 0 {
        // Translators: the button that renames files, with nothing to rename.
        return gettext("_Rename");
    }
    let n = count(moves);
    // Translators: the button that renames files.
    ngettext("_Rename {n} File", "_Rename {n} Files", n).replace("{n}", &moves.to_string())
}

/// The folders `root` and `destination` are one in the other, by their real
/// paths: either may have been chosen through a link.
pub(crate) fn shares_files(root: &Path, destination: &Path) -> bool {
    let (root, destination) = (db::real_path(root), db::real_path(destination));
    root.starts_with(&destination) || destination.starts_with(&root)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An import goes into the folder of “Rename” also when one of them
    /// was chosen through a link.
    #[test]
    fn an_import_into_a_folder_through_a_link_goes_into_it() {
        let dir = crate::testutil::TestDir::new();
        let real = dir.path().join("disk/Obrazy");
        std::fs::create_dir_all(real.join("2026")).unwrap();
        let link = dir.path().join("Obrazy");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(shares_files(&real.join("2026"), &link));
        assert!(shares_files(&link, &real.join("2026")));
        assert!(!shares_files(
            &real.join("2026"),
            &dir.path().join("disk/Inne")
        ));
    }

    /// A folder that cannot be written to is told with what the system
    /// said, without the number of its error, and that nothing changed.
    #[test]
    fn a_folder_that_cannot_be_written_to_is_told_so() {
        let failed = crate::rename::run::Failed {
            why: crate::rename::run::Why::CannotWrite(
                PathBuf::from("/p/a.JPG"),
                std::io::Error::from_raw_os_error(libc::EACCES),
            ),
            left: Vec::new(),
            again: false,
        };
        let said = std::io::Error::from_raw_os_error(libc::EACCES).to_string();
        let words = said.split(" (os error").next().unwrap_or_default();
        assert_eq!(
            not_renamed_text(&work::NotRenamed::Run(failed)),
            format!(
                "a.JPG cannot be renamed: the folder cannot be written to ({words}). Every file has its old name."
            )
        );
    }

    #[test]
    fn files_share_the_folder_nearest_to_them() {
        let set = |paths: &[&str]| paths.iter().map(PathBuf::from).collect::<HashSet<_>>();
        assert_eq!(
            shared_folder(&set(&["/p/a/1.JPG", "/p/a/2.JPG"])),
            Some(PathBuf::from("/p/a"))
        );
        assert_eq!(
            shared_folder(&set(&["/p/a/1.JPG", "/p/b/c/2.JPG"])),
            Some(PathBuf::from("/p"))
        );
        assert_eq!(
            shared_folder(&set(&["/p/a/1.JPG", "/q/2.JPG"])),
            Some(PathBuf::from("/"))
        );
        assert_eq!(shared_folder(&set(&[])), None);
    }
}
