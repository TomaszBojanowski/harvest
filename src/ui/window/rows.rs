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
use std::ops::Range;
use std::rc::Rc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use super::content::tile_content;
use super::selecting::Spot;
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

    impl TileRow {
        /// The pool of its tiles, which `TileRow::new` gives it.
        pub(super) fn pool(&self) -> &TilePool {
            self.pool.get().expect("set when the row is made")
        }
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
            let places = slots(width, columns, rtl);
            let lay_out = |tile: &Tile, (x, w): &(i32, i32)| {
                // Measured before it is allocated, a tile new in the row too.
                tile.measure(gtk::Orientation::Vertical, *w);
                tile.size_allocate(&gtk::Allocation::new(*x, 0, *w, height), -1);
            };
            for (tile, place) in tiles.iter().zip(&places) {
                lay_out(tile, place);
            }
            if self.fresh.take() {
                for (tile, place) in tiles.iter().zip(&places) {
                    if let Some(key) = tile.key() {
                        self.pool().loader.request(&key, tile);
                        // A thumbnail in memory shows at once, and the tile
                        // is laid out with it now: a breakpoint of the window
                        // draws the rows before the next layout.
                        lay_out(tile, place);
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
    pub(super) fn columns(&self) -> usize {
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
        let pool = imp.pool();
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

    /// The shots of the row, while it shows some.
    pub(super) fn shots(&self) -> Option<Range<usize>> {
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
        for tile in tiles {
            imp.pool().give(tile);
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

/// Where the point `x`, `y` of a row `width` wide and `height` high, with
/// `columns` places for its shots `shots`, is among them: on the tile of a
/// place, that shot; beside a tile, in its margins, between it and the
/// shot before or after it, as the side is; above or below the tiles,
/// before the first shot of the row or after its last; in an empty place,
/// after the last. A point beside the row is as at its edge.
pub(super) fn spot_in_row(
    (x, y): (f64, f64),
    (width, height): (i32, i32),
    columns: usize,
    rtl: bool,
    shots: Range<usize>,
) -> Spot {
    let margin = f64::from(tile::MARGIN);
    if y < margin {
        return Spot::Before(shots.start);
    }
    if y >= f64::from(height) - margin {
        return Spot::Before(shots.end);
    }
    let x = x.clamp(0.0, f64::from(width.max(1)) - 1.0);
    let place = slots(width, columns, rtl)
        .into_iter()
        .enumerate()
        .find(|(_, (left, w))| x >= f64::from(*left) && x < f64::from(left + w));
    let Some((place, (left, w))) = place else {
        return Spot::Before(shots.end);
    };
    let shot = shots.start + place;
    // On the side of the shots before it: the left in a left-to-right
    // language.
    let before = if x < f64::from(left) + margin {
        !rtl
    } else if x >= f64::from(left + w) - margin {
        rtl
    } else if shot < shots.end {
        return Spot::On(shot);
    } else {
        return Spot::Before(shots.end);
    };
    Spot::Before(if before { shot } else { shot + 1 }.min(shots.end))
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
    use super::{Spot, slots, spot_in_row, widest_slot};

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

    #[test]
    fn a_point_in_a_row_is_on_a_tile_or_between_two_shots() {
        // 700 px for 6 places of 117 and 116 px, 150 high, shots 12 to 16:
        // the sixth place is empty. The margins of a tile are 6 px.
        let at = |x: f64, y: f64| spot_in_row((x, y), (700, 150), 6, false, 12..17);
        assert_eq!(at(58.0, 75.0), Spot::On(12));
        assert_eq!(at(130.0, 75.0), Spot::On(13));
        assert_eq!(at(500.0, 140.0), Spot::On(16));
        // Between two tiles: the side of each.
        assert_eq!(at(113.0, 75.0), Spot::Before(13));
        assert_eq!(at(120.0, 75.0), Spot::Before(13));
        // The margin before the first tile, and beside the row.
        assert_eq!(at(3.0, 75.0), Spot::Before(12));
        assert_eq!(at(-40.0, 75.0), Spot::Before(12));
        // Above and below the tiles.
        assert_eq!(at(130.0, 2.0), Spot::Before(12));
        assert_eq!(at(130.0, 147.0), Spot::Before(17));
        // The empty place, its margins and past it.
        assert_eq!(at(640.0, 75.0), Spot::Before(17));
        assert_eq!(at(586.0, 75.0), Spot::Before(17));
        assert_eq!(at(900.0, 75.0), Spot::Before(17));
    }

    #[test]
    fn a_point_in_a_row_follows_the_order_of_the_language() {
        // Right to left: the first place at the right edge.
        let at = |x: f64| spot_in_row((x, 75.0), (700, 150), 6, true, 12..17);
        assert_eq!(at(640.0), Spot::On(12));
        assert_eq!(at(60.0), Spot::Before(17));
        // The margin left of the first tile is after it, right of the
        // second before it.
        assert_eq!(at(586.0), Spot::Before(13));
        assert_eq!(at(579.0), Spot::Before(13));
        assert_eq!(at(698.0), Spot::Before(12));
        assert_eq!(at(-40.0), Spot::Before(17));
    }

    #[test]
    fn a_row_of_one_place_is_one_shot() {
        let at = |x: f64, y: f64| spot_in_row((x, y), (348, 400), 1, false, 7..8);
        assert_eq!(at(170.0, 200.0), Spot::On(7));
        assert_eq!(at(2.0, 200.0), Spot::Before(7));
        assert_eq!(at(346.0, 200.0), Spot::Before(8));
        assert_eq!(at(170.0, 398.0), Spot::Before(8));
        // A row without places: after its shots.
        assert_eq!(
            spot_in_row((10.0, 75.0), (700, 150), 0, false, 3..3),
            Spot::Before(3)
        );
    }
}
