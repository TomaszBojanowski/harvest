// SPDX-License-Identifier: GPL-3.0-or-later

//! The rows of tiles of the list of shots (D17, D31). A row lays its tiles
//! out in equal parts of its width, as a homogeneous box does, and is as
//! high as they are at that width whether it holds them or not.
//!
//! A row holds tiles only while the list view shows it, and while it has
//! the shot whose tile takes the focus: the list view keeps the widgets of
//! 200 rows around what it shows and binds them again in batches as it
//! scrolls, and with six tiles in each of them a frame would lay out up to
//! 1200 tiles. The list view allocates only the rows it shows, so a row
//! gets its tiles when it is allocated, and gives them back when it is
//! hidden. The tiles come from a pool and go back to it; a tile from the
//! pool gets all it shows from its new shot, and asks for its thumbnail
//! once it has its size.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use super::content::tile_content;
use super::shot_list::RowItem;
use crate::ui::thumbnails::ThumbnailLoader;
use crate::ui::tile::{self, Tile};

/// The margin of a row at each side: with the margins of its tiles, the
/// tiles are 12 px from the edge of the list.
pub(super) const ROW_MARGIN: i32 = 6;

/// The tiles the rows do not hold.
pub(super) struct TilePool {
    free: RefCell<Vec<Tile>>,
    loader: ThumbnailLoader,
}

impl TilePool {
    pub(super) fn new(loader: &ThumbnailLoader) -> Self {
        Self {
            free: RefCell::default(),
            loader: loader.clone(),
        }
    }

    /// A tile from the pool, or a new one that asks the loader again when
    /// its size changes.
    fn take(&self) -> Tile {
        self.free.borrow_mut().pop().unwrap_or_else(|| {
            let tile = Tile::default();
            let loader = self.loader.clone();
            tile.connect_bounds_changed(move |tile| loader.refresh(tile));
            tile
        })
    }

    /// `tile` leaves its row and its shot.
    fn give(&self, tile: Tile) {
        self.loader.release(&tile);
        tile.clear();
        tile.unparent();
        self.free.borrow_mut().push(tile);
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub(crate) struct TileRow {
        pub(super) item: RefCell<Option<glib::BoxedAnyObject>>,
        /// Its tiles, from the first shot of the row on.
        pub(super) tiles: RefCell<Vec<Tile>>,
        pub(super) pool: OnceCell<Rc<TilePool>>,
        /// Its tiles got their shots since its last allocation: they ask
        /// for their thumbnails once they have their size.
        pub(super) fresh: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TileRow {
        const NAME: &'static str = "HarvestTileRow";
        type Type = super::TileRow;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for TileRow {
        fn dispose(&self) {
            self.obj().give_back();
        }
    }

    impl WidgetImpl for TileRow {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        /// As a homogeneous box of `columns` tiles measures, with the tiles
        /// in it or not.
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let columns = i32::try_from(self.obj().columns()).unwrap_or(0);
            if columns == 0 {
                return (0, 0, -1, -1);
            }
            let (min, natural) = match orientation {
                gtk::Orientation::Horizontal => {
                    (columns * 2 * tile::MARGIN, columns * tile::NATURAL_SLOT)
                }
                _ if for_size < 0 => tile::height_in(-1),
                _ => tile::height_in(widest_slot(for_size, columns)),
            };
            (min, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let obj = self.obj();
            if self.tiles.borrow().is_empty() {
                obj.fill();
            }
            let rtl = obj.direction() == gtk::TextDirection::Rtl;
            let columns = obj.columns();
            let tiles = self.tiles.borrow();
            for (tile, (x, w)) in tiles.iter().zip(slots(width, columns, rtl)) {
                // Measured before it is allocated, a tile new in the row too.
                tile.measure(gtk::Orientation::Vertical, w);
                tile.size_allocate(&gtk::Allocation::new(x, 0, w, height), -1);
            }
            if self.fresh.take()
                && let Some(pool) = self.pool.get()
            {
                for tile in tiles.iter() {
                    if let Some(key) = tile.key() {
                        pool.loader.request(&key, tile);
                    }
                }
            }
        }

        fn unmap(&self) {
            self.parent_unmap();
            self.obj().trim();
        }
    }
}

glib::wrapper! {
    pub(crate) struct TileRow(ObjectSubclass<imp::TileRow>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl TileRow {
    fn new(pool: &Rc<TilePool>) -> Self {
        let row: Self = glib::Object::new();
        let _ = row.imp().pool.set(pool.clone());
        row.set_margin_start(ROW_MARGIN);
        row.set_margin_end(ROW_MARGIN);
        row
    }

    /// How many tiles fit in the row: its places, filled or not.
    fn columns(&self) -> usize {
        self.imp()
            .item
            .borrow()
            .as_ref()
            .map_or(0, |o| o.borrow::<RowItem>().columns)
    }

    /// The row shows `item`, or nothing once the list lets go of it. The
    /// tiles it holds show their new shots at once; without tiles it gets
    /// them when it is allocated.
    fn set_item(&self, item: Option<glib::BoxedAnyObject>) {
        let columns = self.columns();
        self.imp().item.replace(item);
        if self.columns() != columns {
            self.queue_resize();
        }
        if self.imp().tiles.borrow().is_empty() {
            self.queue_allocate();
        } else if self.is_mapped() {
            self.fill();
            self.queue_allocate();
        } else {
            self.trim();
        }
    }

    /// Gives the row the tiles of its shots, each set from its shot,
    /// while it is shown: those it holds first, then from the pool.
    fn fill(&self) {
        let imp = self.imp();
        let Some(pool) = imp.pool.get() else {
            return;
        };
        let object = imp.item.borrow().clone();
        let Some(object) = object.filter(|_| self.is_mapped()) else {
            self.give_back();
            return;
        };
        let data = object.borrow::<RowItem>();
        let shots = data.row.shots.clone();
        let mut tiles = imp.tiles.take();
        while tiles.len() > shots.len() {
            if let Some(tile) = tiles.pop() {
                pool.give(tile);
            }
        }
        let held = tiles.len();
        while tiles.len() < shots.len() {
            tiles.push(pool.take());
        }
        let selection = data.selection.borrow();
        for (n, (tile, index)) in tiles.iter().zip(shots).enumerate() {
            if let Some(shot) = data.shots.get(index) {
                pool.loader.release(tile);
                tile.set_content(tile_content(index, shot));
                tile.set_selected(selection.is_selected(index));
                tile.set_focusable(data.focus.get() == Some(index));
            }
            // In the row only once it shows its shot: a new tooltip on a
            // tile on screen would make GTK look for one under the pointer,
            // as if the mouse moved.
            if n >= held {
                tile.set_parent(self);
            }
        }
        imp.tiles.replace(tiles);
        imp.fresh.set(true);
    }

    /// The row gives its tiles back to the pool when it is not shown,
    /// unless it has the shot whose tile takes the focus.
    pub(super) fn trim(&self) {
        if !self.is_mapped() && !self.has_focus_shot() {
            self.give_back();
        }
    }

    /// The shots of the row (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn shots(&self) -> Option<std::ops::Range<usize>> {
        let item = self.imp().item.borrow();
        let data = item.as_ref()?.borrow::<RowItem>();
        (data.columns > 0).then(|| data.row.shots.clone())
    }

    /// The tiles it holds (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn tiles(&self) -> Vec<Tile> {
        self.imp().tiles.borrow().clone()
    }

    fn has_focus_shot(&self) -> bool {
        let item = self.imp().item.borrow();
        let Some(data) = item.as_ref().map(|o| o.borrow::<RowItem>()) else {
            return false;
        };
        data.focus
            .get()
            .is_some_and(|shot| data.row.shots.contains(&shot))
    }

    fn give_back(&self) {
        let imp = self.imp();
        let tiles = imp.tiles.take();
        if tiles.is_empty() {
            return;
        }
        if let Some(pool) = imp.pool.get() {
            for tile in tiles {
                pool.give(tile);
            }
        } else {
            for tile in tiles {
                tile.unparent();
            }
        }
    }
}

/// The rows bound under `list`, shown or not.
pub(super) fn bound_rows(list: &gtk::ListView) -> Vec<TileRow> {
    let mut rows = Vec::new();
    let mut child = list.first_child();
    while let Some(widget) = child {
        rows.extend(widget.first_child().and_downcast::<TileRow>());
        child = widget.next_sibling();
    }
    rows
}

/// The widest place of a row `width` wide with `columns` places.
fn widest_slot(width: i32, columns: i32) -> i32 {
    width / columns + i32::from(width % columns > 0)
}

/// The places of a row `width` wide, from its first shot on: their left
/// edge and width. As in a homogeneous box, the pixels that do not divide
/// go one each to the first places; from the right in a right-to-left
/// language.
fn slots(width: i32, columns: usize, rtl: bool) -> Vec<(i32, i32)> {
    let Some(n) = i32::try_from(columns).ok().filter(|n| *n > 0) else {
        return Vec::new();
    };
    let (size, extra) = (width / n, width % n);
    let mut x = 0;
    (0..n)
        .map(|i| {
            let w = size + i32::from(i < extra);
            let left = if rtl { width - x - w } else { x };
            x += w;
            (left, w)
        })
        .collect()
}

/// A row of a list view: a `TileRow` with tiles from `pool`.
pub(super) fn row_factory(pool: &Rc<TilePool>) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let setup_pool = pool.clone();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        // The tiles are what the user acts on, not the rows.
        item.set_activatable(false);
        item.set_selectable(false);
        item.set_focusable(false);
        item.set_child(Some(&TileRow::new(&setup_pool)));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        if let Some(row) = item.child().and_downcast::<TileRow>() {
            row.set_item(item.item().and_downcast::<glib::BoxedAnyObject>());
        }
    });
    factory.connect_unbind(|_, item| {
        let row = item
            .downcast_ref::<gtk::ListItem>()
            .and_then(|i| i.child())
            .and_downcast::<TileRow>();
        if let Some(row) = row {
            row.set_item(None);
        }
    });
    factory
}

#[cfg(test)]
mod tests {
    use super::{slots, widest_slot};

    #[test]
    fn the_places_of_a_row_share_its_width_as_a_homogeneous_box() {
        // 700 px for 6: 116 each, the first four one more.
        let places = slots(700, 6, false);
        assert_eq!(
            places,
            [
                (0, 117),
                (117, 117),
                (234, 117),
                (351, 117),
                (468, 116),
                (584, 116)
            ]
        );
        assert_eq!(widest_slot(700, 6), 117);
        assert_eq!(widest_slot(696, 6), 116);
        // Right to left: the first place at the right edge.
        let rtl = slots(700, 6, true);
        assert_eq!(rtl[0], (583, 117));
        assert_eq!(rtl[5], (0, 116));
        assert!(slots(700, 0, false).is_empty());
    }
}
