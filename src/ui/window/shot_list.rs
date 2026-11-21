// SPDX-License-Identifier: GPL-3.0-or-later

//! The shots of the source shown, in sessions (PLAN.md 4.2, D17): a list of
//! rows of tiles, with a header for each session. A row has as many tiles
//! as fit in the width of the list, one to six; when that number changes,
//! the rows are made again and the shot at the top of the list stays
//! there.
//!
//! The list is flattened from one list of rows a session, which makes each
//! session a section of the list view, with its header: the check box of
//! the session, its date, its hours, its shots and their size. Before them
//! comes an empty section, of one empty row with no header: a list view
//! keeps a row at its top when it is laid out again, and a header above
//! that row would go out of sight, so the row there is the empty one.

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};

use super::HarvestWindow;
use super::content::{Scan, key_of, shots_text, tile_content};
use super::selecting::show_mixed;
use crate::dates::LocalTime;
use crate::scan::DateSource;
use crate::selection::Selection;
use crate::sessions::{self, Move, Row, Session};
use crate::shots::Shot;
use crate::ui::thumbnails::{ThumbnailLoader, after_next_frame};
use crate::ui::tile::{self, Tile};

/// The margin of a row at each side: with the margins of its tiles, the
/// tiles are 12 px from the edge of the list.
const ROW_MARGIN: i32 = 6;

/// The shots of a source as the list shows them.
pub struct ShotList {
    shots: Rc<[Shot]>,
    sessions: Rc<[Session]>,
    selection: Rc<RefCell<Selection>>,
    /// The shot whose tile takes the keyboard focus.
    focus: Rc<Cell<Option<usize>>>,
    rows: RefCell<Vec<Row>>,
    /// A list of rows for each session.
    sections: gio::ListStore,
    model: gtk::NoSelection,
    columns: Cell<usize>,
}

/// An item of the list: a row of shots, with what its header needs.
struct RowItem {
    /// The empty row at the top of the list.
    spacer: bool,
    shots: Rc<[Shot]>,
    sessions: Rc<[Session]>,
    selection: Rc<RefCell<Selection>>,
    focus: Rc<Cell<Option<usize>>>,
    row: Row,
    columns: usize,
}

impl ShotList {
    /// The shots of a source, all selected; after a refresh, as they were
    /// in `previous` (by their paths).
    pub fn new(shots: Vec<Shot>, previous: Option<&Self>) -> Self {
        let shots: Rc<[Shot]> = shots.into();
        let sessions: Rc<[Session]> = sessions::sessions(&shots).into();
        let selection = match previous {
            Some(old) => Selection::carried(
                shots.iter().map(|s| s.main.path.as_path()),
                old.shots.iter().map(|s| s.main.path.as_path()),
                &old.selection.borrow(),
            ),
            None => Selection::all(shots.len()),
        };
        let selection = Rc::new(RefCell::new(selection));
        let focus: Rc<Cell<Option<usize>>> = Rc::default();
        // It stays when the rows are made again, so that the list view
        // keeps it at its top.
        let spacer = gio::ListStore::new::<glib::BoxedAnyObject>();
        spacer.append(&glib::BoxedAnyObject::new(RowItem {
            spacer: true,
            shots: shots.clone(),
            sessions: sessions.clone(),
            selection: selection.clone(),
            focus: focus.clone(),
            row: Row {
                session: 0,
                shots: 0..0,
            },
            columns: 0,
        }));
        let sections = gio::ListStore::new::<gio::ListStore>();
        sections.append(&spacer);
        let flat = gtk::FlattenListModel::new(Some(sections.clone()));
        Self {
            shots,
            sessions,
            selection,
            focus,
            rows: RefCell::default(),
            sections,
            model: gtk::NoSelection::new(Some(flat)),
            columns: Cell::new(0),
        }
    }

    pub fn model(&self) -> &gtk::NoSelection {
        &self.model
    }

    pub fn shots(&self) -> &[Shot] {
        &self.shots
    }

    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// The shots of session `session`.
    pub fn session_range(&self, session: usize) -> Option<Range<usize>> {
        self.sessions.get(session).map(|s| s.shots.clone())
    }

    /// The shots of the session of shot `shot`.
    pub fn session_of(&self, shot: usize) -> Option<Range<usize>> {
        self.sessions
            .iter()
            .find(|s| s.shots.contains(&shot))
            .map(|s| s.shots.clone())
    }

    pub fn focus(&self) -> Option<usize> {
        self.focus.get()
    }

    pub fn set_focus(&self, shot: Option<usize>) {
        self.focus.set(shot);
    }

    /// The shot a key moves the focus to from `shot`.
    pub fn moved(&self, shot: usize, step: Move) -> Option<usize> {
        sessions::moved(&self.rows.borrow(), shot, step)
    }

    pub fn selection(&self) -> Ref<'_, Selection> {
        self.selection.borrow()
    }

    pub fn selection_mut(&self) -> RefMut<'_, Selection> {
        self.selection.borrow_mut()
    }

    /// Makes the rows for `columns`, unless they are made for it already.
    fn set_columns(&self, columns: usize) -> bool {
        if self.columns.replace(columns) == columns {
            return false;
        }
        let started = Instant::now();
        let rows = sessions::rows(&self.sessions, columns);
        let mut items: Vec<Vec<glib::BoxedAnyObject>> = vec![Vec::new(); self.sessions.len()];
        for row in &rows {
            items[row.session].push(glib::BoxedAnyObject::new(RowItem {
                spacer: false,
                shots: self.shots.clone(),
                sessions: self.sessions.clone(),
                selection: self.selection.clone(),
                focus: self.focus.clone(),
                row: row.clone(),
                columns,
            }));
        }
        let stores: Vec<gio::ListStore> = items
            .iter()
            .map(|items| {
                let store = gio::ListStore::new::<glib::BoxedAnyObject>();
                store.extend_from_slice(items);
                store
            })
            .collect();
        // The empty section stays first.
        self.sections
            .splice(1, self.sections.n_items() - 1, &stores);
        glib::g_debug!(
            "harvest",
            "{} shots in {} rows of {columns} in {:.2} ms",
            self.shots.len(),
            rows.len(),
            started.elapsed().as_secs_f64() * 1000.0
        );
        self.rows.replace(rows);
        true
    }

    /// The position in the list of the row of the shot `shot`, after the
    /// empty one.
    pub fn position_of(&self, shot: usize) -> Option<u32> {
        sessions::row_of(&self.rows.borrow(), shot).and_then(|row| u32::try_from(row + 1).ok())
    }

    /// The shot whose tile shows `file`.
    fn shot_of(&self, file: &std::path::Path) -> Option<usize> {
        self.shots.iter().position(|shot| shot.main.path == file)
    }
}

impl HarvestWindow {
    pub(super) fn setup_shot_list(&self, loader: &ThumbnailLoader) {
        let imp = self.imp();
        let list = &imp.shot_list;
        list.set_factory(Some(&row_factory(loader)));
        list.set_header_factory(Some(&header_factory()));
        // The width of the list is the page of its horizontal adjustment.
        list.hadjustment()
            .expect("the scrolled window gives the list its adjustments")
            .connect_page_size_notify(glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_| {
                    // Not while the list is being allocated.
                    glib::idle_add_local_once(glib::clone!(
                        #[weak]
                        window,
                        move || window.update_columns()
                    ));
                }
            ));
    }

    /// The list of the source shown, when it has been scanned.
    pub(super) fn shown_list(&self) -> Option<Rc<ShotList>> {
        let imp = self.imp();
        let current = imp.current.borrow();
        imp.sources
            .borrow()
            .iter()
            .find(|e| Some(&e.item) == current.as_ref())
            .and_then(|e| match &e.scan {
                Some(Scan::Done { list, .. }) => Some(list.clone()),
                _ => None,
            })
    }

    /// Puts `list` into the list view, unless it is there already: setting
    /// it again would scroll back to the top. The thumbnails of the shots
    /// not on screen are made meanwhile, in their order.
    pub(super) fn show_shots(&self, list: &Rc<ShotList>) {
        let imp = self.imp();
        let view = &imp.shot_list;
        list.set_columns(self.fitting_columns());
        if view.model().as_ref() == Some(list.model().upcast_ref()) {
            return;
        }
        view.set_model(Some(list.model()));
        if let Some(loader) = imp.thumbnails.get() {
            loader.prefetch(list.shots().iter().map(|s| key_of(&s.main)).collect());
        }
    }

    /// How many tiles fit in a row of the list as wide as it is now.
    fn fitting_columns(&self) -> usize {
        let width = self.imp().shot_list.width();
        if width <= 0 {
            // Not allocated yet: as many as on the mockup, until it is.
            return sessions::MAX_COLUMNS;
        }
        sessions::columns(width - 2 * ROW_MARGIN, tile::MIN_SLOT)
    }

    /// Makes the rows again when another number of tiles fits in them; the
    /// shot at the top of the list stays at the top.
    fn update_columns(&self) {
        let Some(list) = self.shown_list() else {
            return;
        };
        let imp = self.imp();
        if imp.shot_list.model().as_ref() != Some(list.model().upcast_ref()) {
            return;
        }
        let top = self.top_shot(&list);
        let focused = self.focused_shot();
        if !list.set_columns(self.fitting_columns()) {
            return;
        }
        if let Some(shot) = top {
            self.keep_at_top(&list, shot);
        }
        // Its tile was bound to another row.
        if let Some(shot) = focused {
            self.focus_shot(shot);
        }
    }

    /// The first shot of the highest row on screen.
    pub(super) fn top_visible_shot(&self) -> Option<usize> {
        let (_, file) = self.highest_tile()?;
        self.shown_list()?.shot_of(&file)
    }

    /// The first shot of the highest row on screen, unless the list is at
    /// its top.
    fn top_shot(&self, list: &ShotList) -> Option<usize> {
        let imp = self.imp();
        if imp.list_scroll.vadjustment().value() <= 0.0 {
            return None;
        }
        let (_, file) = self.highest_tile()?;
        list.shot_of(&file)
    }

    /// The tile on screen nearest the top left of the list: its top and the
    /// file it shows.
    fn highest_tile(&self) -> Option<(f32, std::path::PathBuf)> {
        let imp = self.imp();
        let scroll: &gtk::Widget = imp.list_scroll.upcast_ref();
        tiles(imp.shot_list.upcast_ref())
            .into_iter()
            .filter_map(|tile| {
                let bounds = tile.compute_bounds(scroll)?;
                let path = tile.key()?.path;
                (bounds.y() + bounds.height() > 0.0).then_some((bounds.y(), bounds.x(), path))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)))
            .map(|(y, _, path)| (y, path))
    }

    /// Scrolls the row of `shot` to the top of the list: into view first,
    /// then, once it is laid out, to the top. The first row of a session
    /// goes there with the header of the session above it.
    fn keep_at_top(&self, list: &ShotList, shot: usize) {
        let Some(position) = list.position_of(shot) else {
            return;
        };
        let imp = self.imp();
        imp.shot_list
            .scroll_to(position, gtk::ListScrollFlags::NONE, None);
        let Some(file) = list.shots().get(shot).map(|s| s.main.path.clone()) else {
            return;
        };
        let first_row = list
            .session_of(shot)
            .zip(list.position_of(shot))
            .is_some_and(|(session, row)| list.position_of(session.start) == Some(row));
        let session = list
            .session_of(shot)
            .and_then(|range| list.sessions.iter().position(|s| s.shots == range));
        let window = self.downgrade();
        after_shown(imp.shot_list.upcast_ref(), move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let imp = window.imp();
            let scroll: &gtk::Widget = imp.list_scroll.upcast_ref();
            let header = session
                .filter(|_| first_row)
                .and_then(|session| session_header(imp.shot_list.upcast_ref(), session))
                .and_then(|h| h.compute_bounds(scroll))
                .map(|b| b.y());
            let tile = || {
                tiles(imp.shot_list.upcast_ref())
                    .into_iter()
                    .find(|t| t.key().is_some_and(|k| k.path == file))
                    .and_then(|t| t.compute_bounds(scroll))
                    .map(|b| b.y() - tile::MARGIN as f32)
            };
            if let Some(top) = header.or_else(tile) {
                let adjustment = imp.list_scroll.vadjustment();
                adjustment.set_value(adjustment.value() + f64::from(top));
            }
        });
    }
}

/// The header of session `session` under `root`, while it is bound: the
/// header that holds its check box.
fn session_header(root: &gtk::Widget, session: usize) -> Option<gtk::Widget> {
    let target = u32::try_from(session).ok()?;
    let mut child = root.first_child();
    while let Some(widget) = child {
        // A hidden header (the empty one) may keep an old target.
        if let Some(check) = widget.downcast_ref::<gtk::CheckButton>()
            && check.is_mapped()
            && check.action_target_value().and_then(|v| v.get::<u32>()) == Some(target)
        {
            // The check box is in the box of the header, in the header.
            return check.parent()?.parent();
        }
        if let Some(found) = session_header(&widget, session) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

/// Runs `f` after the next frame in which `widget` is shown: at once when
/// it is, or once it is mapped.
fn after_shown(widget: &gtk::Widget, f: impl FnOnce() + 'static) {
    if widget.is_mapped() {
        after_next_frame(widget, f);
        return;
    }
    let f = RefCell::new(Some(f));
    let handler: Rc<Cell<Option<glib::SignalHandlerId>>> = Rc::default();
    let handler_in = handler.clone();
    let id = widget.connect_map(move |widget| {
        if let Some(id) = handler_in.take() {
            widget.disconnect(id);
        }
        if let Some(f) = f.borrow_mut().take() {
            after_next_frame(widget, f);
        }
    });
    handler.set(Some(id));
}

/// The tiles shown under `root`.
fn tiles(root: &gtk::Widget) -> Vec<Tile> {
    let mut found = Vec::new();
    let mut child = root.first_child();
    while let Some(widget) = child {
        if widget.is_mapped() {
            match widget.clone().downcast::<Tile>() {
                Ok(tile) => found.push(tile),
                Err(widget) => found.extend(tiles(&widget)),
            }
        }
        child = widget.next_sibling();
    }
    found
}

/// A row: tiles in equal parts of its width. A row of a session that has
/// fewer shots than columns keeps the places of the missing tiles empty.
fn row_factory(loader: &ThumbnailLoader) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        // The tiles are what the user acts on, not the rows.
        item.set_activatable(false);
        item.set_selectable(false);
        item.set_focusable(false);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.set_homogeneous(true);
        row.set_margin_start(ROW_MARGIN);
        row.set_margin_end(ROW_MARGIN);
        item.set_child(Some(&row));
    });
    let bind_loader = loader.clone();
    factory.connect_bind(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(object), Some(row)) = (
            item.item().and_downcast::<glib::BoxedAnyObject>(),
            item.child().and_downcast::<gtk::Box>(),
        ) else {
            return;
        };
        let data = object.borrow::<RowItem>();
        let selection = data.selection.borrow();
        for (i, tile) in fit_tiles(&row, data.columns, &bind_loader)
            .iter()
            .enumerate()
        {
            let index = data.row.shots.start + i;
            match data.shots.get(index) {
                Some(shot) if i < data.row.shots.len() => {
                    tile.set_child_visible(true);
                    let content = tile_content(index, shot);
                    let key = content.key.clone();
                    tile.set_content(content);
                    tile.set_selected(selection.is_selected(index));
                    tile.set_focusable(data.focus.get() == Some(index));
                    bind_loader.request(&key, tile);
                }
                _ => {
                    // Its place stays, empty.
                    tile.set_child_visible(false);
                }
            }
        }
    });
    let unbind_loader = loader.clone();
    factory.connect_unbind(move |_, item| {
        let Some(row) = item
            .downcast_ref::<gtk::ListItem>()
            .and_then(|i| i.child())
            .and_downcast::<gtk::Box>()
        else {
            return;
        };
        for tile in row_tiles(&row) {
            unbind_loader.release(&tile);
            tile.clear();
        }
    });
    factory
}

fn row_tiles(row: &gtk::Box) -> Vec<Tile> {
    let mut found = Vec::new();
    let mut child = row.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        if let Ok(tile) = widget.downcast::<Tile>() {
            found.push(tile);
        }
    }
    found
}

/// Gives `row` exactly `columns` tiles, new ones asking `loader` again
/// when their size changes.
fn fit_tiles(row: &gtk::Box, columns: usize, loader: &ThumbnailLoader) -> Vec<Tile> {
    let mut tiles = row_tiles(row);
    while tiles.len() > columns {
        if let Some(tile) = tiles.pop() {
            loader.release(&tile);
            row.remove(&tile);
        }
    }
    while tiles.len() < columns {
        let tile = Tile::default();
        let loader = loader.clone();
        tile.connect_bounds_changed(move |tile| loader.refresh(tile));
        row.append(&tile);
        tiles.push(tile);
    }
    tiles
}

/// The header of a session: the check box of its shots, its date, then
/// its hours, its shots and their size, which go under the date when they
/// do not fit beside it.
fn header_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(header) = item.downcast_ref::<gtk::ListHeader>() else {
            return;
        };
        // Its target, the number of the session, comes with each session;
        // the empty header keeps the first one, never shown.
        let check = gtk::CheckButton::new();
        check.set_action_target_value(Some(&0u32.to_variant()));
        check.set_action_name(Some("win.toggle-session"));
        check.set_valign(gtk::Align::Center);
        // The keyboard has Ctrl+Space on a tile for its session: Tab goes
        // from the list on, not through every header.
        check.set_focusable(false);
        let title = gtk::Label::new(None);
        title.add_css_class("title-3");
        title.set_xalign(0.0);
        let detail = gtk::Label::new(None);
        detail.add_css_class("dimmed");
        detail.set_xalign(0.0);
        detail.set_wrap(true);
        let line = adw::WrapBox::new();
        line.set_child_spacing(12);
        line.set_line_spacing(2);
        line.set_align(0.0);
        line.set_hexpand(true);
        line.set_valign(gtk::Align::Center);
        line.append(&title);
        line.append(&detail);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.set_margin_top(18);
        row.set_margin_bottom(6);
        row.set_margin_start(8);
        row.set_margin_end(12);
        row.append(&check);
        row.append(&line);
        header.set_child(Some(&row));
    });
    factory.connect_bind(|_, item| {
        let Some(header) = item.downcast_ref::<gtk::ListHeader>() else {
            return;
        };
        let Some(object) = header.item().and_downcast::<glib::BoxedAnyObject>() else {
            return;
        };
        let data = object.borrow::<RowItem>();
        if let Some(child) = header.child() {
            child.set_visible(!data.spacer);
        }
        if data.spacer {
            return;
        }
        let Some(session) = data.sessions.get(data.row.session) else {
            return;
        };
        let shots = &data.shots[session.shots.clone()];
        let Some(check) = header
            .child()
            .and_then(|c| c.first_child())
            .and_downcast::<gtk::CheckButton>()
        else {
            return;
        };
        let target = u32::try_from(data.row.session).unwrap_or(u32::MAX);
        check.set_action_target_value(Some(&target.to_variant()));
        show_mixed(
            &check,
            data.selection.borrow().state_of(session.shots.clone()),
        );
        let this_year = glib::DateTime::now_local().map_or(0, |now| now.year());
        let title_text = session_title(shots, this_year);
        let detail_text = session_detail(shots);
        check.update_property(&[gtk::accessible::Property::Label(&session_check_label(
            &title_text,
            &detail_text,
        ))]);
        let Some(line) = check.next_sibling() else {
            return;
        };
        let (Some(title), Some(detail)) = (
            line.first_child(),
            line.first_child().and_then(|c| c.next_sibling()),
        ) else {
            return;
        };
        if let Some(label) = title.downcast_ref::<gtk::Label>() {
            label.set_label(&title_text);
        }
        if let Some(label) = detail.downcast_ref::<gtk::Label>() {
            label.set_label(&detail_text);
        }
    });
    factory
}

/// What a screen reader says of the check box of a session: “Select
/// session: Saturday, October 25, 07:52–11:18, 96 photos, 2 videos, 11.2
/// GB”.
fn session_check_label(title: &str, detail: &str) -> String {
    let session = format!("{title}, {}", detail.replace(" · ", ", "));
    // Translators: the check box of a session of photos, for a screen
    // reader; {session} is its date, hours, shots and size.
    gettext("Select session: {session}").replace("{session}", &session)
}

/// “Saturday, October 25”, with the year when it is not this one (D26);
/// “No Date” for the shots without a time.
fn session_title(shots: &[Shot], this_year: i32) -> String {
    let Some(taken) = shots.first().and_then(|s| s.main.taken.as_ref()) else {
        return gettext("No Date");
    };
    date_text(&taken.time, this_year)
}

fn date_text(time: &LocalTime, this_year: i32) -> String {
    let format = if time.year == this_year {
        // Translators: the date of a session of photos: the day of the
        // week, the month and the day, in the codes of
        // g_date_time_format(); %B is the month as in a date (“25
        // października” in Polish).
        gettext("%A, %B %-d")
    } else {
        // Translators: the date of a session of photos of another year:
        // the day of the week, the month, the day and the year, in the
        // codes of g_date_time_format().
        gettext("%A, %B %-d, %Y")
    };
    let text = glib::DateTime::from_utc(
        time.year,
        i32::from(time.month),
        i32::from(time.day),
        12,
        0,
        0.0,
    )
    .and_then(|date| date.format(&format))
    .map(|s| s.to_string())
    .unwrap_or_else(|_| time.iso());
    // The day of the week starts the header: “Sobota”, not “sobota”.
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// “07:52–11:18 · 96 photos (12 with RAW), 2 videos · 11.2 GB”: the hours,
/// from the date of a file marked “~” (PLAN.md 4.4), the shots (D29), the
/// size of their files.
fn session_detail(shots: &[Shot]) -> String {
    let mut parts = Vec::new();
    let clock = |shot: Option<&Shot>| {
        let taken = shot?.main.taken.as_ref()?;
        let mark = if taken.source == DateSource::Modified {
            "~"
        } else {
            ""
        };
        Some(format!(
            "{mark}{:02}:{:02}",
            taken.time.hour, taken.time.minute
        ))
    };
    match (clock(shots.first()), clock(shots.last())) {
        (Some(first), Some(last)) if first != last => parts.push(format!("{first}–{last}")),
        (Some(first), _) => parts.push(first),
        _ => {}
    }
    parts.push(shots_text(shots));
    let size: u64 = shots
        .iter()
        .flat_map(|s| std::iter::once(&s.main).chain(s.raw.as_ref()))
        .map(|f| f.size)
        .sum();
    parts.push(glib::format_size(size).to_string());
    parts.join(" · ")
}

/// “3 sessions”, for the subtitle of the window.
pub(super) fn sessions_text(n: usize) -> String {
    ngettext(
        "{n} session",
        "{n} sessions",
        u32::try_from(n).unwrap_or(u32::MAX),
    )
    .replace("{n}", &n.to_string())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::scan::{Kind, MediaFile, Taken};
    use crate::shots;

    fn file(name: &str, kind: Kind, time: &str, source: DateSource, size: u64) -> MediaFile {
        MediaFile {
            path: PathBuf::from(format!("/card/{name}")),
            name: name.to_owned(),
            kind,
            size,
            mtime_ns: 0,
            taken: Some(Taken {
                time: LocalTime::from_exif(time, None).unwrap(),
                source,
            }),
            duration: None,
        }
    }

    #[test]
    fn the_date_has_its_year_only_when_it_is_not_this_one() {
        let time = LocalTime::from_exif("2025:10:25 08:00:00", None).unwrap();
        // The tests run in the C locale, with the texts untranslated.
        assert_eq!(date_text(&time, 2025), "Saturday, October 25");
        assert_eq!(date_text(&time, 2026), "Saturday, October 25, 2025");
    }

    #[test]
    fn the_detail_of_a_session_counts_its_shots() {
        let exif = DateSource::Exif;
        let files = [
            file(
                "P1.JPG",
                Kind::Photo,
                "2026:10:25 07:52:10",
                exif,
                1_000_000,
            ),
            file("P1.RW2", Kind::Raw, "2026:10:25 07:52:10", exif, 2_000_000),
            file(
                "P2.MP4",
                Kind::Video,
                "2026:10:25 09:05:00",
                exif,
                3_000_000,
            ),
            file(
                "P3.JPG",
                Kind::Photo,
                "2026:10:25 11:18:59",
                DateSource::Modified,
                500_000,
            ),
        ];
        let shots = shots::shots(&files);
        assert_eq!(
            session_detail(&shots),
            "07:52–~11:18 · 2 photos (1 with RAW), 1 video · 6.5\u{a0}MB"
        );
        assert_eq!(
            session_detail(&shots[..1]),
            "07:52 · 1 photo (1 with RAW) · 3.0\u{a0}MB"
        );
    }
}
