// SPDX-License-Identifier: GPL-3.0-or-later

//! The shots of the source shown, in sessions (PLAN.md 4.2, D17): a list of
//! rows of tiles (`rows.rs`), with a header for each session. A row has as
//! many places for tiles as fit in the width of the list, one to six; when
//! that number changes, the rows are made again and the shot at the top of
//! the list stays there.
//!
//! The list is flattened from one list of rows a session, which makes each
//! session a section of the list view, with its header: the check box of
//! the session, its date, its hours, its shots and their size.

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gdk, gio, glib};

use super::HarvestWindow;
use super::clock::{capitalized, clock_text, day_text};
use super::content::{Scan, key_of, short_shots_text, shots_text};
use super::rows::{self, ROW_MARGIN, TilePool};
use super::selecting::show_mixed;
use crate::dates::LocalTime;
use crate::scan::DateSource;
use crate::selection::Selection;
use crate::sessions::{self, Move, Row, Session};
use crate::shots::Shot;
use crate::ui::count;
use crate::ui::thumbnails::{ThumbnailLoader, after_next_frame};
use crate::ui::tile::{self, Tile};

/// The shots of a source as the list shows them.
pub(crate) struct ShotList {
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
pub(super) struct RowItem {
    pub(super) shots: Rc<[Shot]>,
    pub(super) sessions: Rc<[Session]>,
    pub(super) selection: Rc<RefCell<Selection>>,
    pub(super) focus: Rc<Cell<Option<usize>>>,
    pub(super) row: Row,
    /// The places of the row, filled or not.
    pub(super) columns: usize,
}

/// How many of the first shots, of these sizes, fit in `limit` bytes.
#[cfg(debug_assertions)]
fn shots_within(sizes: impl Iterator<Item = u64>, limit: u64) -> usize {
    let mut total = 0_u64;
    sizes
        .take_while(|size| {
            total = total.saturating_add(*size);
            total <= limit
        })
        .count()
}

impl ShotList {
    /// Leaves selected only the first shots up to `limit` bytes (debug
    /// builds, for a trial import).
    #[cfg(debug_assertions)]
    pub(crate) fn limit_selection(&self, limit: u64) {
        let sizes = self.shots.iter().map(|s| s.files().map(|f| f.size).sum());
        let within = shots_within(sizes, limit);
        let mut selection = self.selection.borrow_mut();
        for shot in within..self.shots.len() {
            selection.set(shot, false);
        }
    }

    /// The shots of a source, selected unless imported already (D46);
    /// after a refresh, as they were in `previous` (by their paths). A
    /// break of more than `pause` seconds starts a session.
    pub(crate) fn new(shots: Vec<Shot>, pause: i64, previous: Option<&Self>) -> Self {
        let shots: Rc<[Shot]> = shots.into();
        let at_first = shots.iter().map(|s| (s.main.path.as_path(), !s.imported()));
        let selection = match previous {
            Some(old) => Selection::carried(
                at_first,
                old.shots.iter().map(|s| s.main.path.as_path()),
                &old.selection.borrow(),
            ),
            None => Selection::new(at_first.map(|(_, selected)| selected).collect()),
        };
        Self::with_selection(shots, pause, selection)
    }

    /// The shots of `old` made again, after the photos on disk were looked
    /// through or a setting changed (D46): selected as at first unless the
    /// user changed the selection of `old`.
    pub(crate) fn again(shots: Vec<Shot>, pause: i64, old: &Self) -> Self {
        let shots: Rc<[Shot]> = shots.into();
        let selection = Selection::again(
            shots.iter().map(|s| (s.main.path.as_path(), !s.imported())),
            old.shots.iter().map(|s| s.main.path.as_path()),
            &old.selection.borrow(),
        );
        let list = Self::with_selection(shots, pause, selection);
        list.focus.set(old.focus.get());
        list
    }

    fn with_selection(shots: Rc<[Shot]>, pause: i64, selection: Selection) -> Self {
        let sessions: Rc<[Session]> = sessions::sessions(&shots, pause).into();
        let selection = Rc::new(RefCell::new(selection));
        let focus: Rc<Cell<Option<usize>>> = Rc::default();
        let sections = gio::ListStore::new::<gio::ListStore>();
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

    pub(crate) fn model(&self) -> &gtk::NoSelection {
        &self.model
    }

    pub(crate) fn shots(&self) -> &[Shot] {
        &self.shots
    }

    /// The places of a row (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn columns(&self) -> usize {
        self.columns.get()
    }

    pub(crate) fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// The shots of session `session`.
    pub(crate) fn session_range(&self, session: usize) -> Option<Range<usize>> {
        self.sessions.get(session).map(|s| s.shots.clone())
    }

    /// The shots of the session of shot `shot`.
    pub(crate) fn session_of(&self, shot: usize) -> Option<Range<usize>> {
        self.sessions
            .iter()
            .find(|s| s.shots.contains(&shot))
            .map(|s| s.shots.clone())
    }

    pub(crate) fn focus(&self) -> Option<usize> {
        self.focus.get()
    }

    pub(crate) fn set_focus(&self, shot: Option<usize>) {
        self.focus.set(shot);
    }

    /// The shot a key moves the focus to from `shot`.
    pub(crate) fn moved(&self, shot: usize, step: Move) -> Option<usize> {
        sessions::moved(&self.rows.borrow(), shot, step)
    }

    pub(crate) fn selection(&self) -> Ref<'_, Selection> {
        self.selection.borrow()
    }

    pub(crate) fn selection_mut(&self) -> RefMut<'_, Selection> {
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
        self.sections.splice(0, self.sections.n_items(), &stores);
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

    /// The shot the list opens at: the first of the first session with a
    /// new shot, when sessions imported already come before it (D83).
    fn first_new(&self) -> Option<usize> {
        let new = self.shots.iter().position(|shot| !shot.imported())?;
        let session = self.session_of(new)?;
        (session.start > 0).then_some(session.start)
    }

    /// The position in the list of the row of the shot `shot`.
    pub(crate) fn position_of(&self, shot: usize) -> Option<u32> {
        sessions::row_of(&self.rows.borrow(), shot).and_then(|row| u32::try_from(row).ok())
    }

    /// The shot whose tile shows `file`.
    pub(crate) fn shot_of(&self, file: &std::path::Path) -> Option<usize> {
        self.shots.iter().position(|shot| shot.main.path == file)
    }
}

impl HarvestWindow {
    pub(super) fn setup_shot_list(&self, loader: &ThumbnailLoader) {
        let imp = self.imp();
        let list = &imp.shot_list;
        list.set_factory(Some(&rows::row_factory(&Rc::new(TilePool::new(loader)))));
        list.set_header_factory(Some(&header_factory()));
        // At its start the list stays there: the list view moves it as it
        // lays out its rows or makes them again, and it goes back, until
        // the user scrolls it or a shot is brought into view. Back at its
        // start, with nothing holding it, it stays there again.
        let adjustment = imp.list_scroll.vadjustment();
        adjustment.connect_value_changed(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |adjustment| {
                let imp = window.imp();
                if adjustment.value() <= adjustment.lower() {
                    if !imp.list_held.get() && imp.opens_at.get().is_none() {
                        imp.at_start.set(true);
                    }
                } else if imp.at_start.get() {
                    adjustment.set_value(adjustment.lower());
                }
            }
        ));
        self.leave_start_on_input();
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
    /// it again would scroll back to the top. The list goes to its start,
    /// where the header of the first session shows whether it is laid out
    /// yet or not, and stays there until it is scrolled; or to the first
    /// session with a new shot, after those imported already (D83).
    pub(super) fn show_shots(&self, list: &Rc<ShotList>) {
        if !self.put_shots(list) {
            return;
        }
        let first_new = list.first_new();
        self.imp().opens_at.set(first_new);
        if let Some(shot) = first_new {
            self.keep_at_top(list, shot);
        }
    }

    /// Puts `list` into the list view, at its start, and tells whether it
    /// was not there. The thumbnails of the shots not on screen are made
    /// meanwhile, in their order.
    fn put_shots(&self, list: &Rc<ShotList>) -> bool {
        let imp = self.imp();
        let view = &imp.shot_list;
        if view.model().as_ref() == Some(list.model().upcast_ref()) {
            self.update_columns();
            return false;
        }
        list.set_columns(self.fitting_columns());
        imp.opens_at.set(None);
        imp.at_start.set(true);
        // With the rows of the list before still there: without any the
        // list view would take another row for the one at its top.
        let adjustment = imp.list_scroll.vadjustment();
        adjustment.set_value(adjustment.lower());
        view.set_model(Some(list.model()));
        if let Some(loader) = imp.thumbnails.get() {
            loader.prefetch(list.shots().iter().map(|s| key_of(&s.main)).collect());
        }
        true
    }

    /// The list leaves its start when the user scrolls it down, presses on
    /// it or types in it: by the wheel, the touchpad, the scroll bar, a
    /// finger or the keyboard. Let go of at its start, by a button or a
    /// finger, it is at its start again.
    fn leave_start_on_input(&self) {
        let imp = self.imp();
        let leave = glib::clone!(
            #[weak(rename_to = window)]
            self,
            move || window.leave_start()
        );
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        let on_scroll = leave.clone();
        scroll.connect_scroll(move |_, _, dy| {
            // Up at the start the list does not move.
            if dy > 0.0 {
                on_scroll();
            }
            glib::Propagation::Proceed
        });
        imp.list_scroll.add_controller(scroll);
        // Every press and release, those another gesture takes too: the
        // scroll bar is dragged with the button down.
        let press = gtk::EventControllerLegacy::new();
        press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let on_press = leave.clone();
        press.connect_event(glib::clone!(
            #[weak(rename_to = window)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, event| {
                let imp = window.imp();
                match event.event_type() {
                    gdk::EventType::ButtonPress | gdk::EventType::TouchBegin => {
                        imp.list_held.set(true);
                        on_press();
                    }
                    gdk::EventType::ButtonRelease
                    | gdk::EventType::TouchEnd
                    | gdk::EventType::TouchCancel
                    | gdk::EventType::GrabBroken => {
                        imp.list_held.set(false);
                        let adjustment = imp.list_scroll.vadjustment();
                        if adjustment.value() <= adjustment.lower() {
                            imp.at_start.set(true);
                        }
                    }
                    _ => {}
                }
                glib::Propagation::Proceed
            }
        ));
        imp.list_scroll.add_controller(press);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, _, _, _| {
            leave();
            glib::Propagation::Proceed
        });
        imp.list_scroll.add_controller(keys);
    }

    /// The list is free to scroll from its start.
    pub(super) fn leave_start(&self) {
        let imp = self.imp();
        imp.at_start.set(false);
        imp.opens_at.set(None);
        imp.settling.set(imp.settling.get() + 1);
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
        // Not laid out yet, the list is not where it opens.
        let top = imp.opens_at.get().or_else(|| self.top_shot(&list));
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

    /// Puts `new`, the shots of `old` made again, into the list view in place
    /// of `old`, when it shows: the shot at the top and the focus stay.
    pub(super) fn show_again(&self, old: &ShotList, new: &Rc<ShotList>) {
        let imp = self.imp();
        if imp.shot_list.model().as_ref() != Some(old.model().upcast_ref()) {
            return;
        }
        let top = self.top_shot(old);
        let focused = self.focused_shot();
        self.put_shots(new);
        if let Some(shot) = top {
            self.keep_at_top(new, shot);
        }
        if let Some(shot) = focused {
            self.focus_shot(shot);
        }
    }

    /// Scrolls the row of `shot` to the top of the list: into view first,
    /// then, once it is laid out, to the top. The first row of a session
    /// goes there with the header of the session above it.
    fn keep_at_top(&self, list: &ShotList, shot: usize) {
        let Some(position) = list.position_of(shot) else {
            return;
        };
        let imp = self.imp();
        imp.at_start.set(false);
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
        let last = imp.settling.get() + 1;
        imp.settling.set(last);
        settle(
            self.downgrade(),
            last,
            file,
            session.filter(|_| first_row),
            FRAMES_TO_SETTLE,
        );
    }
}

/// How many frames the list gets to come to rest with a shot at its top:
/// the rows are made again as the sidebar comes or goes, and the list
/// scrolls to one in its next layout.
const FRAMES_TO_SETTLE: u32 = 10;

/// Puts the row of the shot of `file`, with the header of `session` above
/// it when it has one, at the top of the list once that shows it, and again
/// until it stays there, while this is the `last` such move and the user
/// has not scrolled.
fn settle(
    window: glib::WeakRef<HarvestWindow>,
    last: u64,
    file: std::path::PathBuf,
    session: Option<usize>,
    frames: u32,
) {
    let Some(list) = window.upgrade().map(|w| w.imp().shot_list.get()) else {
        return;
    };
    after_shown(list.clone().upcast_ref(), move || {
        let Some(window_now) = window.upgrade() else {
            return;
        };
        let imp = window_now.imp();
        if imp.settling.get() != last {
            return;
        }
        let scroll: &gtk::Widget = imp.list_scroll.upcast_ref();
        let header = session
            .and_then(|session| session_header(list.upcast_ref(), session))
            .and_then(|h| h.compute_bounds(scroll))
            .map(|b| b.y());
        let tile = || {
            tiles(list.upcast_ref())
                .into_iter()
                .find(|t| t.key().is_some_and(|k| k.path == file))
                .and_then(|t| t.compute_bounds(scroll))
                .map(|b| b.y() - tile::MARGIN as f32)
        };
        let adjustment = imp.list_scroll.vadjustment();
        let before = adjustment.value();
        let top = header.or_else(tile);
        if let Some(top) = top {
            adjustment.set_value(before + f64::from(top));
        }
        // It is there, or the list ends before.
        let still = (adjustment.value() - before).abs() < 1.0;
        if (top.is_none() || !still) && frames > 0 {
            settle(window, last, file, session, frames - 1);
        }
    });
}

/// The header of session `session` under `root`, while it is bound: the
/// header that holds its check box.
pub(super) fn session_header(root: &gtk::Widget, session: usize) -> Option<gtk::Widget> {
    let target = u32::try_from(session).ok()?;
    let mut child = root.first_child();
    while let Some(widget) = child {
        // A header out of use, unmapped, may keep an old target.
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

/// Debug builds: the milliseconds the check box of a header stays
/// unmapped after the header is bound, for the tour: the header is laid
/// out, but not on screen yet, as when a frame has not drawn it.
#[cfg(debug_assertions)]
static HEADER_DELAY_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Shows the check box of each header bound from now on only after `ms`
/// milliseconds; 0 at once (debug builds, for the tour).
#[cfg(debug_assertions)]
pub(super) fn delay_headers(ms: u32) {
    HEADER_DELAY_MS.store(ms, std::sync::atomic::Ordering::Relaxed);
}

/// Keeps `check` unmapped for the delay of [`delay_headers`], laid out as
/// it is.
#[cfg(debug_assertions)]
fn show_late(check: &gtk::CheckButton) {
    let ms = HEADER_DELAY_MS.load(std::sync::atomic::Ordering::Relaxed);
    if ms == 0 {
        return;
    }
    check.set_child_visible(false);
    glib::timeout_add_local_once(
        std::time::Duration::from_millis(ms.into()),
        glib::clone!(
            #[weak]
            check,
            move || check.set_child_visible(true)
        ),
    );
}

/// The header of a session: the check box of its shots, its date, then
/// its hours and its shots, which go under the date when they do not fit
/// beside it. The RAW files and the size are in the tooltip (D83).
fn header_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(header) = item.downcast_ref::<gtk::ListHeader>() else {
            return;
        };
        // Its target, the number of the session, comes with each session.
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
        let all_imported = gtk::Label::new(Some(&all_imported_text()));
        all_imported.add_css_class("success");
        all_imported.set_xalign(0.0);
        all_imported.set_visible(false);
        line.append(&all_imported);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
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
        let Some(child) = header.child() else {
            return;
        };
        // Above the first session only the padding of the header, as on
        // the mockup.
        child.set_margin_top(if data.row.session == 0 { 0 } else { 18 });
        let Some(session) = data.sessions.get(data.row.session) else {
            return;
        };
        let shots = &data.shots[session.shots.clone()];
        let Some(check) = child.first_child().and_downcast::<gtk::CheckButton>() else {
            return;
        };
        let target = count(data.row.session);
        check.set_action_target_value(Some(&target.to_variant()));
        #[cfg(debug_assertions)]
        show_late(&check);
        show_mixed(
            &check,
            data.selection.borrow().state_of(session.shots.clone()),
        );
        let this_year = glib::DateTime::now_local().map_or(0, |now| now.year());
        let title_text = session_title(shots, this_year);
        let detail_text = session_detail(shots);
        let all_imported = shots.iter().all(Shot::imported);
        let spoken = if all_imported {
            format!("{detail_text} · {}", all_imported_text())
        } else {
            detail_text.clone()
        };
        check.update_property(&[gtk::accessible::Property::Label(&session_check_label(
            &title_text,
            &spoken,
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
            label.set_label(&session_summary(shots));
            label.set_tooltip_text(Some(&detail_text));
        }
        if let Some(label) = detail.next_sibling() {
            label.set_visible(all_imported);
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

/// “Oct 25, 09:10–10:05”: a session in the import panel.
pub(super) fn session_label(shots: &[Shot]) -> String {
    let Some(taken) = shots.first().and_then(|s| s.main.taken.as_ref()) else {
        return gettext("No Date");
    };
    let time = &taken.time;
    // Translators: the short date of a session in the import panel, in the
    // codes of g_date_time_format(): in Polish “%-d %b”.
    let date = day_text(time, &gettext("%b %-d"));
    match hours_text(shots) {
        Some(hours) => format!("{date}, {hours}"),
        None => date,
    }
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
    // The day of the week starts the header.
    capitalized(&day_text(time, &format))
}

/// “07:52–11:18”, the hours of `shots`, from the date of a file marked “~”
/// (PLAN.md 4.4).
fn hours_text(shots: &[Shot]) -> Option<String> {
    let clock = |shot: Option<&Shot>| {
        let taken = shot?.main.taken.as_ref()?;
        let mark = if taken.source == DateSource::Modified {
            "~"
        } else {
            ""
        };
        Some(format!("{mark}{}", clock_text(&taken.time)))
    };
    match (clock(shots.first()), clock(shots.last())) {
        (Some(first), Some(last)) if first != last => Some(format!("{first}–{last}")),
        (first, _) => first,
    }
}

/// “07:52–11:18 · 96 photos, 2 videos · 3 imported already”: the hours,
/// from the date of a file marked “~” (PLAN.md 4.4), the shots (D83), and
/// how many of them were imported before when some were (D46); when all
/// were, the header says so on its own.
fn session_summary(shots: &[Shot]) -> String {
    session_text(shots, vec![short_shots_text(shots)])
}

/// “07:52–11:18 · 96 photos (12 with RAW), 2 videos · 11.2 GB · 3 imported
/// already”: the same with the RAW files and the size, for the tooltip and
/// a screen reader.
fn session_detail(shots: &[Shot]) -> String {
    let size: u64 = shots.iter().flat_map(Shot::files).map(|f| f.size).sum();
    let size = glib::format_size(size).to_string();
    session_text(shots, vec![shots_text(shots), size])
}

fn session_text(shots: &[Shot], counted: Vec<String>) -> String {
    let mut parts: Vec<String> = hours_text(shots).into_iter().chain(counted).collect();
    let imported = shots.iter().filter(|s| s.imported()).count();
    if imported > 0 && imported < shots.len() {
        // Translators: in the header of a session, how many of its photos
        // and videos were imported before.
        let text = ngettext(
            "{n} imported already",
            "{n} imported already",
            count(imported),
        );
        parts.push(text.replace("{n}", &imported.to_string()));
    }
    parts.join(" · ")
}

/// “Imported already”, in the header of a session of shots all imported
/// before (D46).
fn all_imported_text() -> String {
    // Translators: in the header of a session whose photos and videos were
    // all imported before.
    gettext("Imported already")
}

/// “3 sessions”, for the subtitle of the window.
pub(super) fn sessions_text(n: usize) -> String {
    ngettext("{n} session", "{n} sessions", count(n)).replace("{n}", &n.to_string())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::on_disk::OnDisk;

    #[cfg(debug_assertions)]
    #[test]
    fn a_limit_keeps_the_first_shots_that_fit() {
        assert_eq!(shots_within([4, 4, 4].into_iter(), 8), 2);
        assert_eq!(shots_within([4, 4, 4].into_iter(), 7), 1);
        assert_eq!(shots_within([9, 1].into_iter(), 8), 0);
        assert_eq!(shots_within([1, 2].into_iter(), 100), 2);
    }
    use crate::scan::{Kind, MediaFile, Taken};
    use crate::shots;

    fn file(name: &str, kind: Kind, time: &str, source: DateSource, size: u64) -> MediaFile {
        MediaFile {
            path: PathBuf::from(format!("/card/{name}")),
            name: name.to_owned(),
            kind,
            size,
            mtime_ns: 0,
            taken: Some(Taken::new(
                LocalTime::from_exif(time, None).unwrap(),
                source,
            )),
            camera: None,
            duration: None,
            key: None,
            on_disk: OnDisk::New,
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
        let shots = shots::shots(&files, true);
        assert_eq!(
            session_detail(&shots),
            "07:52–~11:18 · 2 photos (1 with RAW), 1 video · 6.5\u{a0}MB"
        );
        assert_eq!(
            session_detail(&shots[..1]),
            "07:52 · 1 photo (1 with RAW) · 3.0\u{a0}MB"
        );
        assert_eq!(session_summary(&shots), "07:52–~11:18 · 2 photos, 1 video");
    }

    /// The header counts the shots imported before when some are; when all
    /// are, it says so with a label of its own (D46).
    #[test]
    fn the_detail_of_a_session_counts_the_shots_imported_already() {
        let exif = DateSource::Exif;
        let on_disk = |name: &str, time: &str, on_disk: OnDisk| MediaFile {
            on_disk,
            ..file(name, Kind::Photo, time, exif, 1_000_000)
        };
        let there = || OnDisk::There(PathBuf::from("/h/Obrazy/a.JPG"));
        let files = [
            on_disk("P1.JPG", "2026:10:25 07:52:10", there()),
            on_disk("P2.JPG", "2026:10:25 07:53:10", there()),
            on_disk("P3.JPG", "2026:10:25 07:54:10", OnDisk::New),
        ];
        let shots = shots::shots(&files, true);
        assert_eq!(
            session_detail(&shots),
            "07:52–07:54 · 3 photos · 3.0\u{a0}MB · 2 imported already"
        );
        assert_eq!(
            session_summary(&shots),
            "07:52–07:54 · 3 photos · 2 imported already"
        );
        assert_eq!(
            session_detail(&shots[..2]),
            "07:52–07:53 · 2 photos · 2.0\u{a0}MB"
        );
        assert!(shots[..2].iter().all(Shot::imported));
    }
}
