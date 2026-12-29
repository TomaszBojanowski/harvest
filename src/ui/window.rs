// SPDX-License-Identifier: GPL-3.0-or-later

mod auto_import;
mod bar;
mod browsing;
#[cfg(debug_assertions)]
mod busy;
pub(super) mod clock;
mod content;
mod deleting;
mod ejecting;
#[cfg(debug_assertions)]
mod frames;
mod import;
mod job;
mod journal;
mod keyboard;
mod large;
mod notifying;
mod phones;
mod preferences;
mod renaming;
mod rows;
mod selecting;
mod shot_list;
mod sidebar;
#[cfg(debug_assertions)]
mod tour;
mod uploading;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};

pub(super) use journal::day_and_time;

use crate::config;

mod imp {
    use std::cell::{Cell, OnceCell, RefCell};

    use super::*;
    use crate::session_names::NameUsed;
    use crate::ui::import_panel::ImportPanel;
    use crate::ui::import_progress::ImportProgress;
    use crate::ui::import_summary::ImportSummary;
    use crate::ui::thumbnails::ThumbnailLoader;
    use crate::volumes;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/bojanowski/Harvest/ui/window.ui")]
    pub(crate) struct HarvestWindow {
        #[template_child]
        pub(crate) toast_overlay: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub(crate) title_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(crate) view_switcher: TemplateChild<adw::ViewSwitcher>,
        #[template_child]
        pub(crate) window_title: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub(crate) sidebar_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub(crate) view_stack: TemplateChild<adw::ViewStack>,
        #[template_child]
        pub(crate) split_view: TemplateChild<adw::OverlaySplitView>,
        #[template_child]
        pub(crate) choose_folder_button: TemplateChild<gtk::Button>,
        /// The sources, or the settings of the Rename view (D82).
        #[template_child]
        pub(crate) side_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(crate) rename_side: TemplateChild<adw::Bin>,
        #[template_child]
        pub(crate) sidebar: TemplateChild<adw::Sidebar>,
        #[template_child]
        pub(crate) cards_section: TemplateChild<adw::SidebarSection>,
        #[template_child]
        pub(crate) folders_section: TemplateChild<adw::SidebarSection>,
        #[template_child]
        pub(crate) destination_item: TemplateChild<adw::SidebarItem>,
        #[template_child]
        pub(crate) source_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(crate) scanning_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub(crate) auto_banner: TemplateChild<adw::Banner>,
        #[template_child]
        pub(crate) journal_banner: TemplateChild<adw::Banner>,
        #[template_child]
        pub(crate) list_scroll: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub(crate) shot_list: TemplateChild<gtk::ListView>,
        #[template_child]
        pub(crate) scan_note: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) nothing_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub(crate) all_imported_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub(crate) show_imported_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) selection_bar: TemplateChild<gtk::ActionBar>,
        #[template_child]
        pub(crate) selection_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) failed_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub(crate) import_sheet: TemplateChild<adw::BottomSheet>,
        #[template_child]
        pub(crate) import_split: TemplateChild<adw::OverlaySplitView>,
        #[template_child]
        pub(crate) import_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) selection_menu_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub(crate) switcher_bar: TemplateChild<adw::ViewSwitcherBar>,
        #[template_child]
        pub(crate) progress_page: TemplateChild<ImportProgress>,
        #[template_child]
        pub(crate) summary_page: TemplateChild<ImportSummary>,
        #[template_child]
        pub(crate) journal_view: TemplateChild<adw::NavigationView>,
        #[template_child]
        pub(crate) browsing_line: TemplateChild<gtk::Box>,
        #[template_child]
        pub(crate) browsing_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) upload_line: TemplateChild<gtk::Box>,
        #[template_child]
        pub(crate) upload_spinner: TemplateChild<adw::Spinner>,
        #[template_child]
        pub(crate) upload_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) journal_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(crate) journal_list: TemplateChild<gtk::ListView>,
        #[template_child]
        pub(crate) journal_summary: TemplateChild<ImportSummary>,
        #[template_child]
        pub(crate) journal_back: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) rename_page: TemplateChild<crate::ui::rename_page::RenamePage>,
        #[template_child]
        pub(crate) undo_rename_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(crate) renamed_title: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) renamed_subtitle: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) renamed_left: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) renamed_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub(crate) renamed_more: TemplateChild<gtk::Label>,
        #[template_child]
        pub(crate) renamed_undo: TemplateChild<gtk::Button>,
        /// The rename whose details the Log shows.
        pub(crate) journal_rename: RefCell<Option<crate::db::RenameListing>>,
        /// The renames, and undos of one, under way.
        pub(crate) renaming: Cell<usize>,
        /// The window closes once the rename it stopped is over (D75).
        pub(crate) close_after_rename: Cell<bool>,
        /// What a screen reader was told at the end of each import (debug
        /// builds, for the tour).
        #[cfg(debug_assertions)]
        pub(crate) announced: RefCell<Vec<String>>,
        /// The renames the Log lists.
        pub(crate) journal_renames: RefCell<Vec<crate::db::RenameListing>>,
        pub(crate) import_panel: OnceCell<ImportPanel>,
        /// The import shown in the window.
        pub(crate) job: RefCell<Option<job::Job>>,
        /// Unfinished imports answered with “Not Now” in this session.
        pub(crate) resume_later: RefCell<std::collections::HashSet<i64>>,
        /// The database, for what the window reads: open at first use.
        pub(crate) database: RefCell<Option<crate::db::Database>>,
        pub(crate) settings: OnceCell<gio::Settings>,
        /// The sources in the order of the sidebar: cards, then folders.
        pub(crate) sources: RefCell<Vec<sidebar::Entry>>,
        /// The item of the source shown.
        pub(crate) current: RefCell<Option<adw::SidebarItem>>,
        /// The item whose context menu is open.
        pub(crate) menu_item: RefCell<Option<adw::SidebarItem>>,
        /// The cards mounted at start have been found.
        pub(crate) ready: Cell<bool>,
        /// The list of shots stays at its start, until the user scrolls it
        /// or a shot is brought into view, and again once it is back there.
        pub(crate) at_start: Cell<bool>,
        /// The dialog with a shot large, while it is open.
        pub(crate) large_preview: glib::WeakRef<crate::ui::large_preview::LargePreview>,
        /// The first new shot, which the list opens at (D83), until the list
        /// is there or the user scrolls it.
        pub(crate) opens_at: Cell<Option<usize>>,
        /// Which of the moves of the list to a shot is the last one.
        pub(crate) settling: Cell<u64>,
        /// A button or a finger is down on the list of shots.
        pub(crate) list_held: Cell<bool>,
        /// Tab or Shift+Tab is being handled: the focus it brings to the
        /// list of shots goes on to the tile that takes it, into view.
        pub(crate) tabbing: Cell<bool>,
        /// The number of the next scan, to tell their events apart.
        pub(crate) next_scan: Cell<u64>,
        pub(crate) thumbnails: OnceCell<ThumbnailLoader>,
        /// The free space on the disk of the destination folder, once read.
        pub(crate) destination_free: Cell<Option<u64>>,
        /// The names of the latest sessions for the import panel, once read
        /// since it opened or an import ended.
        pub(crate) recent_names: RefCell<Option<Vec<NameUsed>>>,
        /// A drag of the mouse across the tiles.
        pub(crate) dragging: RefCell<Option<selecting::Dragging>>,
        pub(crate) watcher: RefCell<Option<volumes::Watcher>>,
        /// The photos on disk being looked through (D49).
        pub(crate) browsing: RefCell<Option<browsing::Browsing>>,
        /// The photos on disk were looked through during an import: the
        /// sources are recognized again after it.
        pub(crate) recognize_later: Cell<bool>,
        /// How many photos on disk of about how many were looked through,
        /// while they are.
        pub(crate) browsing_progress: Cell<Option<(usize, usize)>>,
        /// The files uploaded to the Immich server.
        pub(crate) uploading: uploading::Uploading,
        /// The gates and the deletions from the cards.
        pub(crate) deleting: deleting::Deleting,
        /// The cards inserted, and what is imported from them by itself.
        pub(crate) auto_import: auto_import::AutoImport,
        /// The cards being ejected.
        pub(crate) ejecting: ejecting::Ejecting,
        /// The iPhones GIO shows, whose files are mounted (D94).
        pub(crate) phones: phones::Phones,
        /// The rows the Log lists.
        pub(crate) journal_rows: RefCell<Vec<journal::JournalRow>>,
        pub(crate) journal_reading: Cell<journal::Reading>,
        /// The import whose details the Log shows.
        pub(crate) journal_shown: RefCell<Option<crate::db::ImportListing>>,
        /// The work under way in the background (debug builds).
        #[cfg(debug_assertions)]
        pub(crate) busy: busy::Busy,
    }

    /// What an action does with the number of a rename or of an import.
    type OfId = fn(&super::HarvestWindow, i64);

    #[glib::object_subclass]
    impl ObjectSubclass for HarvestWindow {
        const NAME: &'static str = "HarvestWindow";
        type Type = super::HarvestWindow;
        type ParentType = adw::ApplicationWindow;

        fn class_init(klass: &mut Self::Class) {
            ImportProgress::ensure_type();
            ImportSummary::ensure_type();
            crate::ui::rename_page::RenamePage::ensure_type();
            klass.bind_template();
            klass.install_action("win.open-renamed", None, |window, _, _| {
                window.open_renamed();
            });
            // Ctrl+Z, Ctrl+A and Ctrl+Shift+A in a text field are its own:
            // they undo the typing and select its text, not the files.
            klass.install_action("win.undo-rename", None, |window, _, _| {
                if let Some(text) = window.focused_text() {
                    let _ = text.activate_action("text.undo", None);
                    return;
                }
                window.undo_last_rename();
            });
            // With the number of a rename or of an import of the Log.
            let of_id: [(&str, OfId); 5] = [
                ("win.undo-rename-id", |window, rename| {
                    window.undo_rename(rename)
                }),
                ("win.show-rename", |window, rename| {
                    window.show_rename(rename)
                }),
                ("win.upload-now", |window, import| window.upload_now(import)),
                ("win.delete-from-card", |window, import| {
                    window.ask_to_delete(import)
                }),
                ("win.abandon-import", |window, import| {
                    window.ask_to_abandon(import)
                }),
            ];
            for (action, act) in of_id {
                klass.install_action(
                    action,
                    Some(glib::VariantTy::INT64),
                    move |window, _, id| {
                        if let Some(id) = id.and_then(|id| id.get::<i64>()) {
                            act(window, id);
                        }
                    },
                );
            }
            klass.install_action_async("win.choose-folder", None, |window, _, _| async move {
                window.choose_folder().await;
            });
            klass.install_action_async("win.choose-destination", None, |window, _, _| async move {
                window.choose_destination().await;
            });
            klass.install_action("win.refresh", None, |window, _, _| {
                window.refresh();
            });
            // With the name of the page to show.
            klass.install_action(
                "win.preferences",
                Some(glib::VariantTy::STRING),
                |window, _, page| {
                    if let Some(page) = page.and_then(|p| p.str()) {
                        window.show_preferences(page);
                    }
                },
            );
            klass.install_action("win.remove-folder", None, |window, _, _| {
                window.remove_folder_of_menu();
            });
            klass.install_action("win.select-all", None, |window, _, _| {
                if let Some(text) = window.focused_text() {
                    let _ = text.activate_action("selection.select-all", None);
                    return;
                }
                window.select_all(true);
            });
            klass.install_action("win.select-none", None, |window, _, _| {
                if let Some(text) = window.focused_text() {
                    selecting::unselect_text(&text);
                    return;
                }
                window.select_all(false);
            });
            klass.install_action("win.select-new", None, |window, _, _| {
                window.select_new();
            });
            klass.install_action("win.toggle-large", None, |window, _, _| {
                window.toggle_large();
            });
            klass.install_action("win.import", None, |window, _, _| {
                window.open_import();
            });
            klass.install_action("win.import-new", None, |window, _, _| {
                window.import_new_of_shown();
            });
            klass.install_action("win.close-import", None, |window, _, _| {
                window.close_import();
            });
            klass.install_action("win.pattern-tokens", None, |window, _, _| {
                window.show_pattern_tokens();
            });
            klass.install_action("win.start-import", None, |window, _, _| {
                window.start_import();
            });
            klass.install_action("win.stop-import", None, |window, _, _| {
                window.stop_import();
            });
            klass.install_action("win.close-summary", None, |window, _, _| {
                window.close_summary();
            });
            klass.install_action("win.resume-import", None, |window, _, _| {
                window.resume_shown();
            });
            klass.install_action("win.journal-back", None, |window, _, _| {
                window.journal_back();
            });
            klass.install_action("win.open-destination", None, |window, _, _| {
                window.open_destination();
            });
            klass.install_action("win.eject", None, |window, _, _| {
                window.eject_shown();
            });
            klass.install_action("win.stop-deleting", None, |window, _, _| {
                window.stop_deleting();
            });
            // Going on with an import of the Log, with its number.
            for (action, try_again) in
                [("win.finish-import", false), ("win.try-import-again", true)]
            {
                klass.install_action(
                    action,
                    Some(glib::VariantTy::INT64),
                    move |window, _, import| {
                        if let Some(import) = import.and_then(|i| i.get::<i64>()) {
                            window.go_on_from_log(import, try_again);
                        }
                    },
                );
            }
            // The check box of a session, with the number of the session.
            klass.install_action(
                "win.toggle-session",
                Some(glib::VariantTy::UINT32),
                |window, _, session| {
                    if let Some(session) = session
                        .and_then(|s| s.get::<u32>())
                        .and_then(|s| usize::try_from(s).ok())
                    {
                        window.toggle_session(session);
                    }
                },
            );
            // Enabled while the button is shown.
            klass.install_action("win.toggle-sidebar", None, |window, _, _| {
                let button = &window.imp().sidebar_button;
                button.set_active(!button.is_active());
            });
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for HarvestWindow {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            // The striped header bar of libadwaita marks a development build.
            if config::is_development() {
                obj.add_css_class("devel");
            }
            obj.load_window_state();
            obj.setup_content();
            obj.setup_selecting();
            obj.setup_keyboard();
            obj.setup_import();
            obj.setup_bar();
            obj.setup_preferences();
            obj.setup_sources();
            obj.setup_journal();
            obj.setup_uploading();
            obj.setup_deleting();
            obj.setup_notifying();
            obj.setup_renaming();
            #[cfg(debug_assertions)]
            obj.setup_frames();
        }
    }

    impl WidgetImpl for HarvestWindow {}

    impl WindowImpl for HarvestWindow {
        fn close_request(&self) -> glib::Propagation {
            if self.obj().asks_before_closing() {
                return glib::Propagation::Stop;
            }
            self.obj().save_window_state();
            self.parent_close_request()
        }
    }

    impl ApplicationWindowImpl for HarvestWindow {}
    impl AdwApplicationWindowImpl for HarvestWindow {}
}

glib::wrapper! {
    pub(crate) struct HarvestWindow(ObjectSubclass<imp::HarvestWindow>)
        @extends adw::ApplicationWindow, gtk::ApplicationWindow, gtk::Window, gtk::Widget,
        @implements gio::ActionGroup, gio::ActionMap, gtk::Accessible, gtk::Buildable,
            gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager;
}

impl HarvestWindow {
    pub(crate) fn new(app: &adw::Application) -> Self {
        glib::Object::builder().property("application", app).build()
    }

    /// Opens a view: `import`, `rename` or `log`, or `log-details` for the
    /// details of the latest import (debug builds).
    #[cfg(debug_assertions)]
    pub(crate) fn show_view(&self, name: &str) {
        let stack = &self.imp().view_stack;
        if name == "log-details" {
            stack.set_visible_child_name("log");
            self.open_import_at(0);
        } else if stack.child_by_name(name).is_some() {
            stack.set_visible_child_name(name);
        } else {
            glib::g_warning!("harvest", "no view named {name}");
        }
    }

    /// A toast with `title` as it is: names of cards and folders may have
    /// the marks of markup in them.
    fn toast(&self, title: &str) {
        let toast = adw::Toast::builder().title(title).use_markup(false).build();
        self.imp().toast_overlay.add_toast(toast);
    }

    fn settings(&self) -> &gio::Settings {
        self.imp()
            .settings
            .get_or_init(|| gio::Settings::new(config::BASE_ID))
    }

    fn load_window_state(&self) {
        let settings = self.settings();
        self.set_default_size(settings.int("window-width"), settings.int("window-height"));
        if settings.boolean("window-maximized") {
            self.maximize();
        }
    }

    fn save_window_state(&self) {
        let settings = self.settings();
        let mut results = Vec::new();
        // The size before maximizing, so that the window comes back to it.
        if !self.is_maximized() {
            let (width, height) = self.default_size();
            results.push(settings.set_int("window-width", width));
            results.push(settings.set_int("window-height", height));
        }
        results.push(settings.set_boolean("window-maximized", self.is_maximized()));
        for e in results.into_iter().filter_map(Result::err) {
            glib::g_warning!("harvest", "cannot save the window size: {e}");
        }
    }
}
