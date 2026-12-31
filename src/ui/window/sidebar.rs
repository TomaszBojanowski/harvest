// SPDX-License-Identifier: GPL-3.0-or-later

//! The sidebar of the window (D82): the cards found by GIO and the folders
//! chosen by the user, then the destination (PLAN.md 4.1, 5.1), and the
//! settings of the Rename view in their place while that has a folder.
//!
//! On the Import view the source shown is selected, on the others none is;
//! a source clicked there goes to the Import view. The destination is an
//! item of the sidebar, but acts as a button. An `AdwSidebar` always selects
//! the item clicked, so the selection goes back, and the click runs an
//! action.
//!
//! The chosen folders are remembered in the `folders` setting; the cards
//! are not.

use std::path::{Path, PathBuf};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, gio, glib};

use super::HarvestWindow;
use super::content::Scan;
use crate::import;
use crate::portal;
use crate::sources::{self, Source};
use crate::volumes::{self, Event};

/// A source, its item in the sidebar, and what is known of its files.
pub(crate) struct Entry {
    pub(crate) source: Source,
    pub(crate) item: adw::SidebarItem,
    /// `None` until the source is first shown.
    pub(crate) scan: Option<Scan>,
}

impl HarvestWindow {
    pub(super) fn setup_sources(&self) {
        let imp = self.imp();
        imp.sidebar.connect_selected_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| window.selection_changed()
        ));
        imp.sidebar.connect_activated(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |sidebar, index| {
                let imp = window.imp();
                // Over the content, the sidebar goes once a choice is made.
                if imp.split_view.is_collapsed() {
                    imp.split_view.set_show_sidebar(false);
                }
                let Some(item) = sidebar.item(index) else {
                    return;
                };
                if item == *imp.destination_item {
                    let action = "win.choose-destination";
                    if let Err(e) = WidgetExt::activate_action(&window, action, None) {
                        glib::g_warning!("harvest", "cannot activate {action}: {e}");
                    }
                } else if !window.shows_view("import") {
                    imp.view_stack.set_visible_child_name("import");
                    window.show_item(Some(&item));
                }
            }
        ));

        imp.split_view.connect_collapsed_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| window.update_side()
        ));
        imp.view_stack
            .connect_visible_child_name_notify(glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_| window.update_content()
            ));
        imp.rename_page.set_side(&imp.rename_side);
        imp.switcher_bar.connect_reveal_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_| {
                window.imp().rename_page.set_narrow(window.is_narrow());
                window.update_side();
            }
        ));
        self.update_side();

        // The section of the cards names the phones while it has one.
        imp.cards_section
            .items()
            .connect_items_changed(glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_, _, _, _| window.name_cards()
            ));
        self.name_cards();

        // The sidebar selects its first item when built.
        imp.sidebar.set_selected(gtk::INVALID_LIST_POSITION);

        // Folders dragged from Files onto the list become sources.
        imp.sidebar
            .setup_drop_target(gdk::DragAction::COPY, &[gdk::FileList::static_type()]);
        imp.sidebar.connect_drop(glib::clone!(
            #[weak(rename_to = window)]
            self,
            #[upgrade_or]
            false,
            move |_, _, value, _| {
                let Ok(files) = value.get::<gdk::FileList>() else {
                    return false;
                };
                window.add_dropped(files.files());
                true
            }
        ));

        self.settings().connect_changed(
            Some("destination-folder"),
            glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_, _| window.update_destination()
            ),
        );
        self.update_destination();

        // "Remove from List" of the folders acts on the item clicked.
        imp.sidebar.connect_setup_menu(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_, item| {
                window.imp().menu_item.replace(item.cloned());
            }
        ));
        for folder in self.settings().strv("folders") {
            self.add_source(Source::folder(PathBuf::from(folder.as_str())));
        }

        let watcher = volumes::Watcher::start(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |event| window.volume_event(event)
        ));
        imp.watcher.replace(Some(watcher));
    }

    /// The sidebar has the settings of the Rename view or the sources, with
    /// the one shown selected on the Import view. The button that shows it is
    /// there while it is hidden, but for the details in the Log, which have
    /// “Back” there, and for the other views of a narrow window.
    pub(super) fn update_side(&self) {
        let imp = self.imp();
        let renaming = self.shows_view("rename") && imp.rename_page.has_side();
        (imp.side_stack).set_visible_child_name(if renaming { "rename" } else { "sources" });
        self.select_shown();
        let collapsed = imp.split_view.is_collapsed();
        let button = collapsed
            && !imp.journal_back.is_visible()
            && (self.shows_view("import") || !self.is_narrow());
        imp.sidebar_button.set_visible(button);
        self.action_set_enabled("win.toggle-sidebar", button);
        if collapsed && !button {
            imp.split_view.set_show_sidebar(false);
        }
    }

    /// Selects the source shown, on the Import view.
    fn select_shown(&self) {
        let imp = self.imp();
        let current = imp.current.borrow();
        let index = (current.as_ref())
            .filter(|_| self.shows_view("import"))
            .map_or(gtk::INVALID_LIST_POSITION, |item| item.index());
        drop(current);
        if imp.sidebar.selected() != index {
            imp.sidebar.set_selected(index);
        }
    }

    pub(super) fn volume_event(&self, event: Event) {
        let imp = self.imp();
        match event {
            Event::Added(source) => {
                let path = source.path.clone();
                let phone = source.phone.clone();
                let item = self.add_source(source);
                // What could not be read as the card was pulled out is read
                // again.
                if let Some(loader) = imp.thumbnails.get() {
                    loader.clear_failures();
                }
                if imp.ready.get() {
                    self.settle_deletions();
                    self.recheck_changed_files();
                }
                // A card inserted into an open window is shown at once
                // (PLAN.md 4.1), but during an import, a deletion (D74) or
                // a rename (D110) the window stays at it and the card waits
                // in the sidebar; at start, the first one found.
                if imp.ready.get() {
                    if !self.import_is_running()
                        && !self.deletion_is_running()
                        && !self.files_are_renamed()
                    {
                        imp.view_stack.set_visible_child_name("import");
                        self.show_item(Some(&item));
                    }
                    self.card_inserted(&path);
                } else {
                    self.found_at_start(&path);
                    if imp.current.borrow().is_none() {
                        self.show_item(Some(&item));
                    }
                }
                if let Some(udid) = phone {
                    self.phone_listed(&udid, &path);
                }
            }
            // It may be the disk with the copies that wait for their upload
            // (D91).
            Event::Mounted => self.upload_again(),
            Event::Removed(mount) => self.remove_card(&mount),
            Event::Phones(phones) => self.phones_seen(&phones),
            Event::Changed(mount) => self.rename_card(&mount),
            Event::Ready => {
                imp.ready.set(true);
                self.update_content();
                self.show_opened();
                self.settle_deletions();
                self.recheck_changed_files();
            }
        }
    }

    /// Files of the card at `path` were deleted: it is read again once it is
    /// shown, and its free space now.
    pub(super) fn card_changed(&self, path: &Path) {
        {
            let mut sources = self.imp().sources.borrow_mut();
            let card = sources
                .iter_mut()
                .find(|e| e.source.is_card() && e.source.path == path);
            let Some(entry) = card else {
                return;
            };
            entry.scan = None;
            show_space(&entry.item, &entry.source);
        }
        self.drag_cancel();
        self.update_content();
    }

    /// Adds `source` to the sidebar, after the other cards or after the
    /// other folders. A path already listed is not added again, except
    /// that a card takes the place of a folder at its root: the folder may
    /// have been remembered, or chosen before the card was found. It is
    /// forgotten then, as the card is found without it.
    fn add_source(&self, source: Source) -> adw::SidebarItem {
        let imp = self.imp();
        let listed = imp
            .sources
            .borrow()
            .iter()
            .position(|e| e.source.path == source.path);
        if let Some(position) = listed {
            let entry_item = imp.sources.borrow()[position].item.clone();
            let is_card = imp.sources.borrow()[position].source.is_card();
            if is_card || !source.is_card() {
                return entry_item;
            }
            let shown = imp.current.borrow().as_ref() == Some(&entry_item);
            self.remove_entry(position);
            self.forget_folder(&source.path);
            let item = self.add_source(source);
            if shown {
                self.show_item(Some(&item));
            }
            return item;
        }

        let home = glib::home_dir();
        let item = adw::SidebarItem::builder()
            .title(&source.name)
            .icon_name(icon_name(&source))
            .tooltip(glib::markup_escape_text(&sources::display_path(
                &source.path,
                &home,
            )))
            .drag_motion_activate(false)
            .build();
        if source.is_card() {
            show_space(&item, &source);
            item.set_suffix(Some(&self.eject_button(&source)));
        } else if let Some(parent) = portal::host_path(&source.path).parent() {
            // The folder it is in: a long path would lose its end, which
            // tells folders of the same name apart.
            item.set_subtitle(Some(&sources::display_path(parent, &home)));
        }

        let (position, cards) = {
            let list = imp.sources.borrow();
            let cards = list.iter().filter(|e| e.source.is_card()).count();
            let position = sources::insert_position(source.is_card(), cards, list.len() - cards);
            (position, cards)
        };
        if source.is_card() {
            imp.cards_section.insert(item.clone(), position as i32);
        } else {
            imp.folders_section
                .insert(item.clone(), (position - cards) as i32);
        }
        imp.sources.borrow_mut().insert(
            position,
            Entry {
                source,
                item: item.clone(),
                scan: None,
            },
        );
        // The index of the item shown may have moved.
        let current = imp.current.borrow().clone();
        self.show_item(current.as_ref());
        item
    }

    pub(super) fn remove_card(&self, mount: &gio::Mount) {
        let imp = self.imp();
        let Some(position) = imp
            .sources
            .borrow()
            .iter()
            .position(|e| e.source.mount() == Some(mount))
        else {
            return;
        };
        let path = imp.sources.borrow()[position].source.path.clone();
        self.note_source_removed(&path);
        self.forget_card(&path);
        self.remove_entry(position);
        // It may have been the next one to import by itself.
        self.import_next();
    }

    /// Shows the source at `path`, on the Import view.
    pub(super) fn show_source_at(&self, path: &Path) {
        let item = (self.imp().sources.borrow().iter())
            .find(|e| e.source.path == path)
            .map(|e| e.item.clone());
        if let Some(item) = item {
            self.imp().view_stack.set_visible_child_name("import");
            self.show_item(Some(&item));
        }
    }

    /// Makes the source at `path` the one of the Import view, whatever view
    /// the window is at, and reads it.
    pub(super) fn show_and_read(&self, path: &Path) {
        let imp = self.imp();
        let position = (imp.sources.borrow().iter()).position(|e| e.source.path == path);
        let Some(position) = position else {
            return;
        };
        let item = imp.sources.borrow()[position].item.clone();
        if imp.current.borrow().as_ref() != Some(&item) {
            self.show_item(Some(&item));
        }
        // Read again: what the work before took from it is imported
        // already. The Import view reads the source it shows; behind
        // another view nothing does.
        if !self.is_ejecting(path) {
            self.start_scan(position, None);
        }
    }

    /// Removes the folder whose context menu was opened, from the list and
    /// from the `folders` setting.
    pub(super) fn remove_folder_of_menu(&self) {
        let imp = self.imp();
        let Some(item) = imp.menu_item.take() else {
            return;
        };
        let Some(position) = imp
            .sources
            .borrow()
            .iter()
            .position(|e| e.item == item && !e.source.is_card())
        else {
            return;
        };
        if self.import_is_running() && self.is_import_source(position) {
            self.toast(&gettext("This folder is being imported"));
            return;
        }
        let entry = self.remove_entry(position);
        self.forget_folder(&entry.source.path);
    }

    /// The title of the section of the cards, and of the iPhones in it.
    fn name_cards(&self) {
        let section = &self.imp().cards_section;
        let phone = (0..section.items().n_items())
            .filter_map(|i| section.item(i))
            .any(|item| item.icon_name().as_deref() == Some(super::phones::PHONE_ICON));
        section.set_title(Some(&if phone {
            // Translators: the title of a section of the sidebar with the
            // memory cards and the iPhones plugged in.
            gettext("Cards and Phones")
        } else {
            gettext("Cards")
        }));
    }

    /// Removes the source at `position`; when it was shown, the next one
    /// is shown instead.
    fn remove_entry(&self, position: usize) -> Entry {
        let imp = self.imp();
        let entry = imp.sources.borrow_mut().remove(position);
        if imp.current.borrow().as_ref() == Some(&entry.item) {
            let list = imp.sources.borrow();
            let next =
                sources::next_after_removal(list.len() + 1, position).map(|i| list[i].item.clone());
            imp.current.replace(next);
        }
        if entry.source.is_card() {
            imp.cards_section.remove(&entry.item);
        } else {
            imp.folders_section.remove(&entry.item);
        }
        let current = imp.current.borrow().clone();
        self.show_item(current.as_ref());
        entry
    }

    fn rename_card(&self, mount: &gio::Mount) {
        let imp = self.imp();
        let mut list = imp.sources.borrow_mut();
        let Some(entry) = list.iter_mut().find(|e| e.source.mount() == Some(mount)) else {
            return;
        };
        entry.source.name = mount.name().to_string();
        entry.item.set_title(Some(&entry.source.name));
        drop(list);
        self.refresh_journal();
        self.update_content();
    }

    /// Shows the source of the import of the window, on the Import view.
    pub(super) fn show_job_source(&self) {
        let Some((path, card)) = self.job_source() else {
            return;
        };
        let listed = self
            .imp()
            .sources
            .borrow()
            .iter()
            .find(|e| e.source.path == path)
            .map(|e| e.item.clone());
        let item = match listed {
            Some(item) => item,
            // Not remembered: the user did not choose it.
            None if !card => self.add_source(Source::folder(path)),
            None => return,
        };
        self.imp().view_stack.set_visible_child_name("import");
        self.show_item(Some(&item));
    }

    /// Shows the Import view without a source.
    pub(super) fn show_no_source(&self) {
        // In this order: the view would show the source it had.
        self.show_item(None);
        self.imp().view_stack.set_visible_child_name("import");
    }

    /// Selects `item` and shows its source; `None` shows the empty state.
    fn show_item(&self, item: Option<&adw::SidebarItem>) {
        let imp = self.imp();
        imp.current.replace(item.cloned());
        self.select_shown();
        // The Log offers to go on where the source is there (D51), and the
        // gates wait for their cards.
        self.refresh_journal();
        self.show_gates();
        self.update_content();
    }

    fn selection_changed(&self) {
        let imp = self.imp();
        let selected = imp.sidebar.selected_item();
        let is_source = selected
            .as_ref()
            .is_some_and(|s| imp.sources.borrow().iter().any(|e| e.item == *s));
        if is_source && self.shows_view("import") {
            if *imp.current.borrow() != selected {
                imp.current.replace(selected);
                self.update_content();
            }
            return;
        }
        // Not a source, or another view: back to what is shown.
        self.select_shown();
    }

    /// “Choose Folder…”: on the Rename view the folder to rename in, on the
    /// others one to import from.
    pub(super) async fn choose_folder(&self) {
        let imp = self.imp();
        // Over the content, the sidebar goes once a choice is made.
        if imp.split_view.is_collapsed() {
            imp.split_view.set_show_sidebar(false);
        }
        if self.shows_view("rename") {
            imp.rename_page.choose_folder().await;
            return;
        }
        let dialog = gtk::FileDialog::builder().title(choose_folder_title());
        let Some(file) = self.pick_folder(dialog).await else {
            return;
        };
        match local_path(&file) {
            Some(path) => {
                self.add_folder(path.clone());
                self.remember_folder(&path);
            }
            None => self.toast(&gettext("Cannot import from this location")),
        }
    }

    /// Adds a folder to the sources and shows it.
    pub(crate) fn add_folder(&self, path: PathBuf) {
        let item = self.add_source(Source::folder(path));
        self.imp().view_stack.set_visible_child_name("import");
        self.show_item(Some(&item));
    }

    /// Adds `path` to the `folders` setting, when it is listed as a folder
    /// (and not as a card).
    fn remember_folder(&self, path: &Path) {
        let listed = self
            .imp()
            .sources
            .borrow()
            .iter()
            .any(|e| e.source.path == path && !e.source.is_card());
        if listed {
            self.change_folders(path, sources::folder_added);
        }
    }

    fn forget_folder(&self, path: &Path) {
        self.change_folders(path, sources::folder_removed);
    }

    fn change_folders(&self, path: &Path, change: fn(&[String], &str) -> Option<Vec<String>>) {
        // GSettings strings are UTF-8.
        let Some(path) = path.to_str() else {
            glib::g_warning!("harvest", "cannot remember {}", path.display());
            return;
        };
        let settings = self.settings();
        let folders: Vec<String> = settings
            .strv("folders")
            .iter()
            .map(|f| f.to_string())
            .collect();
        if let Some(folders) = change(&folders, path)
            && let Err(e) = settings.set_strv("folders", folders)
        {
            glib::g_warning!("harvest", "cannot save the folders: {e}");
        }
    }

    /// Adds the folders among `files`, dropped onto the sidebar, and shows
    /// the last one. Their types are looked up off the main thread.
    pub(super) fn add_dropped(&self, files: Vec<gio::File>) {
        #[cfg(debug_assertions)]
        let working = self.working("adding folders dropped");
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                #[cfg(debug_assertions)]
                let _working = working;
                let mut added = None;
                let mut refused = false;
                for file in files {
                    match local_path(&file) {
                        Some(path) if is_folder(&file).await => {
                            added = Some(window.add_source(Source::folder(path.clone())));
                            window.remember_folder(&path);
                        }
                        _ => refused = true,
                    }
                }
                if let Some(item) = added {
                    window.imp().view_stack.set_visible_child_name("import");
                    window.show_item(Some(&item));
                }
                if refused {
                    window.refuse_dropped();
                }
            }
        ));
    }

    fn refuse_dropped(&self) {
        self.toast(&gettext("Only folders can be imported from"));
    }

    /// The folder picked in `dialog`, `None` when it was dismissed.
    async fn pick_folder(&self, dialog: gtk::builders::FileDialogBuilder) -> Option<gio::File> {
        let picked = dialog.modal(true).build().select_folder_future(Some(self));
        match picked.await {
            Ok(file) => Some(file),
            Err(e) => {
                if !e.matches(gtk::DialogError::Dismissed) {
                    glib::g_warning!("harvest", "cannot choose a folder: {e}");
                }
                None
            }
        }
    }

    pub(super) async fn choose_destination(&self) {
        let dialog = gtk::FileDialog::builder()
            .title(choose_destination_title())
            .initial_folder(&gio::File::for_path(self.destination()));
        let Some(file) = self.pick_folder(dialog).await else {
            return;
        };
        let Some(path) = local_path(&file) else {
            self.toast(&gettext("Cannot import to this location"));
            return;
        };
        if let Err(e) = self
            .settings()
            .set_string("destination-folder", &path.to_string_lossy())
        {
            glib::g_warning!("harvest", "cannot save the destination folder: {e}");
        }
    }

    pub(super) fn destination(&self) -> PathBuf {
        sources::destination_folder(
            &self.settings().string("destination-folder"),
            &glib::home_dir(),
            glib::user_special_dir(glib::UserDirectory::Pictures),
        )
    }

    fn update_destination(&self) {
        let item = &self.imp().destination_item;
        let path = self.destination();
        item.set_title(Some(&sources::display_path(&path, &glib::home_dir())));
        item.set_tooltip(Some(&glib::markup_escape_text(&gettext(
            "Choose the destination folder",
        ))));
        item.set_subtitle(None);
        self.read_destination_space();
    }

    /// Reads the free space on the disk of the destination folder, for its
    /// item in the sidebar and for the bar under the shots.
    pub(super) fn read_destination_space(&self) {
        let destination = self.destination();
        #[cfg(debug_assertions)]
        let working = self.working("reading the free space of the destination");
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                #[cfg(debug_assertions)]
                let _working = working;
                // A folder made at the first import: what it will be made in.
                let folder = gio::spawn_blocking(move || {
                    import::existing_folder(&destination).map(Path::to_owned)
                })
                .await
                .ok()
                .flatten();
                let Some(folder) = folder else {
                    return;
                };
                let file = gio::File::for_path(folder);
                let free = match file
                    .query_filesystem_info_future(
                        gio::FILE_ATTRIBUTE_FILESYSTEM_FREE,
                        glib::Priority::DEFAULT,
                    )
                    .await
                {
                    Ok(info) => Some(info.attribute_uint64(gio::FILE_ATTRIBUTE_FILESYSTEM_FREE)),
                    Err(e) => {
                        glib::g_warning!(
                            "harvest",
                            "cannot read the free space of {}: {e}",
                            file.uri()
                        );
                        None
                    }
                };
                let imp = window.imp();
                imp.destination_free.set(free);
                let subtitle = free.map(|free| space_text(None, free));
                imp.destination_item.set_subtitle(subtitle.as_deref());
                window.update_bar();
                window.update_preferences();
            }
        ));
    }
}

pub(super) fn choose_folder_title() -> String {
    gettext("Choose Folder")
}

pub(super) fn choose_destination_title() -> String {
    gettext("Choose Destination Folder")
}

pub(super) fn icon_name(source: &Source) -> &'static str {
    if source.is_phone() {
        super::phones::PHONE_ICON
    } else if source.is_card() {
        "media-flash-symbolic"
    } else {
        "folder-symbolic"
    }
}

/// The path of `file` when it is on this computer.
fn local_path(file: &gio::File) -> Option<PathBuf> {
    file.is_native().then(|| file.path()).flatten()
}

async fn is_folder(file: &gio::File) -> bool {
    file.query_info_future(
        gio::FILE_ATTRIBUTE_STANDARD_TYPE,
        gio::FileQueryInfoFlags::NONE,
        glib::Priority::DEFAULT,
    )
    .await
    .is_ok_and(|info| info.file_type() == gio::FileType::Directory)
}

/// The size of the card `source` and its free space, as the subtitle of its
/// item: “63.9 GB · 42.1 GB free”. The file system is asked, never GIO, which
/// would ask the daemon of gvfs of a phone (D101); a phone that does not
/// tell has none.
fn show_space(item: &adw::SidebarItem, source: &Source) {
    let (path, phone) = (source.path.clone(), source.is_phone());
    glib::spawn_future_local(glib::clone!(
        #[weak]
        item,
        async move {
            let asked = gio::spawn_blocking(move || {
                std::fs::File::open(path).and_then(|folder| crate::copy::statvfs(&folder))
            });
            match asked.await {
                Ok(Ok(stat)) => {
                    let size = stat.f_blocks.saturating_mul(stat.f_frsize);
                    let free = stat.f_bavail.saturating_mul(stat.f_frsize);
                    if size > 0 || !phone {
                        item.set_subtitle(Some(&space_text(Some(size), free)));
                    }
                }
                Ok(Err(e)) => {
                    glib::g_warning!("harvest", "cannot read the free space of a card: {e}");
                }
                Err(_) => glib::g_warning!("harvest", "reading the free space of a card panicked"),
            }
        }
    ));
}

/// “63.9 GB · 42.1 GB free”, or without the size “42.1 GB free”. Outside
/// the `glib::clone!` above: xgettext does not look into macros called by
/// a path.
pub(super) fn space_text(size: Option<u64>, free: u64) -> String {
    let free = glib::format_size(free);
    match size {
        Some(size) => {
            // Translators: the size of a card and its free space.
            gettext("{size} · {free} free")
                .replace("{size}", &glib::format_size(size))
                .replace("{free}", &free)
        }
        // Translators: the free space on the disk of the destination folder.
        None => gettext("{free} free").replace("{free}", &free),
    }
}
