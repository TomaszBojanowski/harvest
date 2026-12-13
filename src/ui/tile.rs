// SPDX-License-Identifier: GPL-3.0-or-later

//! A tile of the list of shots: the thumbnail of a shot on a `.card`, 3:2, with
//! the time it was taken at the bottom left, for a video or a RAW+JPG pair
//! a label at the top right, and a check box at the bottom right that says
//! whether the shot is selected; the picture of a shot not selected is
//! dimmed (docs/makiety/README.md, 01; D20). A shot the photos on disk know
//! has a mark at the top left, and one imported already is gray while it
//! is not selected (D46): the tile draws itself through a color matrix,
//! the drawing of GTK, not a style. The whole tile takes the clicks (D30),
//! the list handles them.
//!
//! For a screen reader a tile is a check box, checked when its shot is
//! selected, named after its file, its time and its kind; what it draws
//! over the picture stays out. One tile of the list at a time takes the
//! keyboard focus (`window/keyboard.rs`). Built of
//! GTK widgets: a picture and labels on an overlay. A time that is only
//! the date of the file reads “~14:32”, with a tooltip saying so
//! (PLAN.md 4.4).
//!
//! The thumbnail threads scale the texture to the tile's size in physical
//! pixels (its pixel bounds), so that it is drawn pixel for pixel; until it
//! comes, or when there is none, the tile shows an icon.
//!
//! The rows of the list take their tiles from a pool and give them back
//! (`window/rows.rs`): `set_content` and `set_selected` set all a tile
//! shows, whatever it showed before.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gettextrs::gettext;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};

use crate::thumbs::ThumbKey;

/// From the edge of a tile to what is over its picture: small enough for
/// the mark, “RAW+JPG”, “~10:05” and the check box to be apart on a tile of
/// a window 360 px wide.
const OVER: i32 = 4;

/// The narrowest tile the list makes, without its margins: three fit in
/// 360 px.
const MIN_WIDTH: i32 = 100;
const NATURAL_WIDTH: i32 = 150;
pub(super) const MARGIN: i32 = 6;
/// The place of the narrowest tile in a row, its margins included.
pub(super) const MIN_SLOT: i32 = MIN_WIDTH + 2 * MARGIN;
/// The place a tile asks for in a row, its margins included.
pub(super) const NATURAL_SLOT: i32 = NATURAL_WIDTH + 2 * MARGIN;
/// The picture of a shot not selected (D20).
const DIMMED: f64 = 0.5;
/// Each channel of a pixel to its luminance (Rec. 709), as the filter
/// `grayscale(1)` of GTK: a row for each channel taken.
const GRAY: [f32; 16] = [
    0.2126, 0.2126, 0.2126, 0.0, //
    0.7152, 0.7152, 0.7152, 0.0, //
    0.0722, 0.0722, 0.0722, 0.0, //
    0.0, 0.0, 0.0, 1.0,
];

/// Called when the pixel bounds of a tile change.
type BoundsChanged = Rc<dyn Fn(&Tile)>;

/// The tiles alive, in a row or not (debug builds, for the tour).
#[cfg(debug_assertions)]
static LIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many tiles are alive (debug builds, for the tour).
#[cfg(debug_assertions)]
pub(super) fn live() -> usize {
    LIVE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The height of a tile `width` wide without its margins, as it measures
/// itself, smallest and natural: 3:2; without a width, none at the
/// narrowest and 3:2 of its natural width.
fn content_height(width: i32) -> (i32, i32) {
    if width <= 0 {
        (0, NATURAL_WIDTH * 2 / 3)
    } else {
        let height = width * 2 / 3;
        (height, height)
    }
}

/// The height of a tile in a place `slot` wide (-1: none given), its
/// margins included, smallest and natural: what GTK measures for it.
pub(super) fn height_in(slot: i32) -> (i32, i32) {
    let width = if slot < 0 {
        -1
    } else {
        (slot - 2 * MARGIN).max(0)
    };
    let (min, natural) = content_height(width);
    (min + 2 * MARGIN, natural + 2 * MARGIN)
}

/// What a tile shows of its shot, but its picture (debug builds, for the
/// tour): a tile from the pool shows what a new one would.
#[cfg(debug_assertions)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TileShown {
    pub(crate) shot: Option<usize>,
    pub(crate) key: Option<ThumbKey>,
    pub(crate) icon: Option<String>,
    pub(crate) time: Option<String>,
    pub(crate) time_tooltip: Option<String>,
    pub(crate) badge: Option<String>,
    pub(crate) tooltip: Option<String>,
    pub(crate) accessible: String,
    pub(crate) selected: bool,
    pub(crate) opacity: String,
    /// The mark of a shot the photos on disk know.
    pub(crate) marked: bool,
    pub(crate) gray: bool,
}

/// What a tile shows of its shot.
pub(crate) struct TileContent {
    /// The number of the shot in its source.
    pub(crate) shot: usize,
    pub(crate) key: ThumbKey,
    pub(crate) video: bool,
    /// “14:03”.
    pub(crate) time: Option<String>,
    /// The time is only when the file was modified (PLAN.md 4.4).
    pub(crate) modified: bool,
    /// “RAW+JPG”, “▶ 0:42”.
    pub(crate) badge: Option<String>,
    pub(crate) tooltip: String,
    /// “P1034126.JPG, 10:08, photo RAW+JPG”, for a screen reader.
    pub(crate) accessible: String,
    /// The photos on disk know the shot: it has a mark (D46).
    pub(crate) marked: bool,
    /// Imported already: gray while it is not selected.
    pub(crate) imported: bool,
}

mod imp {
    use super::*;

    pub(crate) struct Tile {
        pub(crate) overlay: gtk::Overlay,
        pub(crate) picture: gtk::Picture,
        pub(crate) icon: gtk::Image,
        pub(crate) time_box: gtk::Box,
        pub(crate) time: gtk::Label,
        pub(crate) badge_box: gtk::Box,
        pub(crate) badge: gtk::Label,
        pub(crate) check: gtk::CheckButton,
        pub(crate) mark_box: gtk::Box,
        pub(crate) mark: gtk::Image,
        pub(crate) imported: Cell<bool>,
        /// Drawn in shades of gray.
        pub(crate) gray: Cell<bool>,
        pub(crate) shot: Cell<Option<usize>>,
        pub(crate) key: RefCell<Option<ThumbKey>>,
        pub(crate) has_texture: Cell<bool>,
        /// The pixel bounds the texture was scaled to cover.
        pub(crate) texture_bounds: Cell<Option<(u32, u32)>>,
        /// The pixel bounds at the last allocation or scale change.
        pub(crate) bounds: Cell<Option<(u32, u32)>>,
        pub(crate) on_bounds_changed: RefCell<Option<BoundsChanged>>,
        /// The surface whose scale the tile follows, and the handler.
        pub(crate) scale_watch:
            RefCell<Option<(glib::WeakRef<gdk::Surface>, glib::SignalHandlerId)>>,
        /// What it tells a screen reader (debug builds, for the tour).
        #[cfg(debug_assertions)]
        pub(crate) accessible: RefCell<String>,
        /// The shot of the texture shown (debug builds, for the tour).
        #[cfg(debug_assertions)]
        pub(crate) texture_of: RefCell<Option<ThumbKey>>,
    }

    #[cfg(debug_assertions)]
    impl Drop for Tile {
        fn drop(&mut self) {
            LIVE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// A widget the tile draws: no part of what a screen reader gets, as
    /// the tile itself says it all. GTK takes the role only when the
    /// widget is made; a hidden state does not keep it out.
    fn drawn<W: IsA<gtk::Widget> + IsA<glib::Object> + glib::object::IsClass>() -> W {
        glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .build()
    }

    impl Default for Tile {
        fn default() -> Self {
            #[cfg(debug_assertions)]
            LIVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Self {
                overlay: drawn(),
                picture: drawn(),
                icon: drawn(),
                time_box: drawn(),
                time: drawn(),
                badge_box: drawn(),
                badge: drawn(),
                check: drawn(),
                mark_box: drawn(),
                mark: drawn(),
                imported: Cell::default(),
                gray: Cell::default(),
                shot: Cell::default(),
                key: RefCell::default(),
                has_texture: Cell::default(),
                texture_bounds: Cell::default(),
                bounds: Cell::default(),
                on_bounds_changed: RefCell::default(),
                scale_watch: RefCell::default(),
                #[cfg(debug_assertions)]
                accessible: RefCell::default(),
                #[cfg(debug_assertions)]
                texture_of: RefCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Tile {
        const NAME: &'static str = "HarvestTile";
        type Type = super::Tile;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            // A shot to select, as the tile takes clicks and Space.
            klass.set_accessible_role(gtk::AccessibleRole::Checkbox);
        }
    }

    impl ObjectImpl for Tile {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.add_css_class("card");
            // The picture takes the rounded corners of the card.
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.set_margin_top(MARGIN);
            obj.set_margin_bottom(MARGIN);
            obj.set_margin_start(MARGIN);
            obj.set_margin_end(MARGIN);

            self.picture.set_content_fit(gtk::ContentFit::Cover);
            self.picture.set_can_shrink(true);
            self.overlay.set_child(Some(&self.picture));

            self.icon.set_pixel_size(32);
            self.icon.set_halign(gtk::Align::Center);
            self.icon.set_valign(gtk::Align::Center);
            self.icon.add_css_class("dimmed");
            self.overlay.add_overlay(&self.icon);

            let label = |label: &gtk::Label, extra: Option<&str>| {
                label.set_margin_start(6);
                label.set_margin_end(6);
                label.set_margin_top(2);
                label.set_margin_bottom(2);
                if let Some(class) = extra {
                    label.add_css_class(class);
                }
            };
            label(&self.time, Some("numeric"));
            self.time_box.append(&self.time);
            self.time_box.add_css_class("osd");
            self.time_box.set_halign(gtk::Align::Start);
            self.time_box.set_valign(gtk::Align::End);
            self.time_box.set_margin_start(OVER);
            self.time_box.set_margin_bottom(OVER);
            self.overlay.add_overlay(&self.time_box);

            label(&self.badge, Some("caption"));
            self.badge_box.append(&self.badge);
            self.badge_box.add_css_class("osd");
            self.badge_box.set_halign(gtk::Align::End);
            self.badge_box.set_valign(gtk::Align::Start);
            self.badge_box.set_margin_end(OVER);
            self.badge_box.set_margin_top(OVER);
            self.overlay.add_overlay(&self.badge_box);

            // The corner the badge, the time and the check box leave free.
            self.mark.set_icon_name(Some("folder-download-symbolic"));
            self.mark.set_pixel_size(16);
            self.mark.set_margin_start(2);
            self.mark.set_margin_end(2);
            self.mark.set_margin_top(2);
            self.mark.set_margin_bottom(2);
            self.mark_box.append(&self.mark);
            self.mark_box.add_css_class("osd");
            self.mark_box.set_halign(gtk::Align::Start);
            self.mark_box.set_valign(gtk::Align::Start);
            self.mark_box.set_margin_start(OVER);
            self.mark_box.set_margin_top(OVER);
            self.mark_box.set_visible(false);
            self.overlay.add_overlay(&self.mark_box);

            // It shows the state; the click goes to the whole tile.
            self.check.add_css_class("selection-mode");
            self.check.set_can_target(false);
            self.check.set_focusable(false);
            self.check.set_halign(gtk::Align::End);
            self.check.set_valign(gtk::Align::End);
            self.check.set_margin_end(OVER);
            self.check.set_margin_bottom(OVER);
            self.overlay.add_overlay(&self.check);

            self.overlay.set_parent(&*obj);
            // The tile takes the focus itself: Shift+Tab into it would stop
            // at the check box, which takes none.
            self.overlay.set_can_focus(false);
            obj.set_focusable(false);
        }

        fn dispose(&self) {
            self.overlay.unparent();
        }
    }

    impl WidgetImpl for Tile {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        /// 3:2 at any width. The list decides how many tiles fit in a
        /// row (`MIN_SLOT`), so a tile asks for no width of its own: while
        /// the window narrows, the rows of the old width do not hold it.
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Horizontal => (0, NATURAL_WIDTH, -1, -1),
                _ => {
                    let (min, natural) = content_height(for_size);
                    (min, natural, -1, -1)
                }
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.overlay.allocate(width, height, baseline, None);
            self.obj().update_bounds();
        }

        /// In shades of gray, a shot imported already and not selected. The
        /// card under it and the focus ring around it keep their colors.
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            if self.gray.get() {
                snapshot.push_color_matrix(
                    &graphene::Matrix::from_float(GRAY),
                    &graphene::Vec4::zero(),
                );
                self.obj().snapshot_child(&self.overlay, snapshot);
                snapshot.pop();
            } else {
                self.parent_snapshot(snapshot);
            }
        }

        fn realize(&self) {
            self.parent_realize();
            let obj = self.obj();
            if let Some(surface) = obj.native().and_then(|n| n.surface()) {
                let weak = obj.downgrade();
                let id = surface.connect_scale_notify(move |_| {
                    if let Some(tile) = weak.upgrade() {
                        tile.update_bounds();
                    }
                });
                self.scale_watch.replace(Some((surface.downgrade(), id)));
            }
        }

        fn unrealize(&self) {
            if let Some((surface, id)) = self.scale_watch.take()
                && let Some(surface) = surface.upgrade()
            {
                surface.disconnect(id);
            }
            self.parent_unrealize();
        }
    }
}

glib::wrapper! {
    pub(crate) struct Tile(ObjectSubclass<imp::Tile>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Tile {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Tile {
    /// Shows `content`, with its icon until the thumbnail comes.
    pub(crate) fn set_content(&self, content: TileContent) {
        let imp = self.imp();
        imp.shot.set(Some(content.shot));
        imp.key.replace(Some(content.key));
        imp.has_texture.set(false);
        imp.texture_bounds.set(None);
        imp.picture.set_paintable(gdk::Paintable::NONE);
        #[cfg(debug_assertions)]
        imp.texture_of.replace(None);
        imp.icon.set_icon_name(Some(if content.video {
            "video-x-generic-symbolic"
        } else {
            "image-x-generic-symbolic"
        }));
        imp.icon.set_visible(true);
        imp.time_box.set_visible(content.time.is_some());
        let time = content.time.unwrap_or_default();
        if content.modified {
            imp.time.set_label(&format!("~{time}"));
            imp.time_box.set_tooltip_text(Some(&file_date_tooltip()));
        } else {
            imp.time.set_label(&time);
            imp.time_box.set_tooltip_text(None);
        }
        imp.badge_box.set_visible(content.badge.is_some());
        imp.badge
            .set_label(content.badge.as_deref().unwrap_or_default());
        imp.mark_box.set_visible(content.marked);
        imp.imported.set(content.imported);
        self.update_gray();
        self.set_tooltip_text(Some(&content.tooltip));
        self.update_property(&[gtk::accessible::Property::Label(&content.accessible)]);
        #[cfg(debug_assertions)]
        imp.accessible.replace(content.accessible);
    }

    /// Back to empty, when its row gives the tile back to the pool.
    pub(crate) fn clear(&self) {
        let imp = self.imp();
        imp.shot.set(None);
        imp.key.replace(None);
        imp.has_texture.set(false);
        imp.texture_bounds.set(None);
        imp.picture.set_paintable(gdk::Paintable::NONE);
        #[cfg(debug_assertions)]
        imp.texture_of.replace(None);
    }

    /// The number of the shot shown, in its source.
    pub(crate) fn shot(&self) -> Option<usize> {
        self.imp().shot.get()
    }

    /// Shows whether the shot is selected: the check box, and the picture
    /// dimmed when it is not.
    pub(crate) fn set_selected(&self, selected: bool) {
        let imp = self.imp();
        imp.check.set_active(selected);
        let checked = if selected {
            gtk::AccessibleTristate::True
        } else {
            gtk::AccessibleTristate::False
        };
        self.update_state(&[gtk::accessible::State::Checked(checked)]);
        let opacity = if selected { 1.0 } else { DIMMED };
        // Most tiles keep their state when the selection changes.
        if (imp.picture.opacity() - opacity).abs() > f64::EPSILON {
            imp.picture.set_opacity(opacity);
            imp.icon.set_opacity(opacity);
        }
        self.update_gray();
    }

    /// Gray when the shot is imported already and not selected (D46).
    fn update_gray(&self) {
        let imp = self.imp();
        let gray = imp.imported.get() && !imp.check.is_active();
        if imp.gray.replace(gray) != gray {
            self.queue_draw();
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn is_selected(&self) -> bool {
        self.imp().check.is_active()
    }

    pub(crate) fn key(&self) -> Option<ThumbKey> {
        self.imp().key.borrow().clone()
    }

    /// The tile's size in physical pixels, once allocated.
    pub(crate) fn pixel_bounds(&self) -> Option<(u32, u32)> {
        self.imp().bounds.get()
    }

    /// It has a texture made for its present bounds.
    pub(crate) fn texture_fits(&self) -> bool {
        let imp = self.imp();
        imp.has_texture.get() && imp.texture_bounds.get() == imp.bounds.get()
    }

    pub(crate) fn has_texture(&self) -> bool {
        self.imp().has_texture.get()
    }

    /// `f` runs when the pixel bounds change while the tile shows a shot.
    pub(crate) fn connect_bounds_changed(&self, f: impl Fn(&Self) + 'static) {
        self.imp().on_bounds_changed.replace(Some(Rc::new(f)));
    }

    pub(crate) fn set_texture(&self, texture: &gdk::Texture, bounds: (u32, u32)) {
        let imp = self.imp();
        imp.picture.set_paintable(Some(texture));
        imp.icon.set_visible(false);
        imp.has_texture.set(true);
        imp.texture_bounds.set(Some(bounds));
        #[cfg(debug_assertions)]
        imp.texture_of.replace(imp.key.borrow().clone());
    }

    /// What is over the picture: the time, the badge, the mark of a shot the
    /// photos on disk know and the check box (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn over_the_picture(&self) -> [gtk::Widget; 4] {
        let imp = self.imp();
        [
            imp.time_box.clone().upcast(),
            imp.badge_box.clone().upcast(),
            imp.mark_box.clone().upcast(),
            imp.check.clone().upcast(),
        ]
    }

    /// What the tile shows, but its picture (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn shown(&self) -> TileShown {
        let imp = self.imp();
        let label = |shown: bool, label: &gtk::Label| shown.then(|| label.label().to_string());
        TileShown {
            shot: imp.shot.get(),
            key: imp.key.borrow().clone(),
            icon: imp.icon.icon_name().map(|n| n.to_string()),
            time: label(imp.time_box.is_visible(), &imp.time),
            time_tooltip: imp.time_box.tooltip_text().map(|t| t.to_string()),
            badge: label(imp.badge_box.is_visible(), &imp.badge),
            tooltip: self.tooltip_text().map(|t| t.to_string()),
            accessible: imp.accessible.borrow().clone(),
            selected: imp.check.is_active(),
            opacity: format!("{:.2} {:.2}", imp.picture.opacity(), imp.icon.opacity()),
            marked: imp.mark_box.is_visible(),
            gray: imp.gray.get(),
        }
    }

    /// The picture is of the tile's shot, or the icon shows (debug builds,
    /// for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn picture_fits(&self) -> bool {
        let imp = self.imp();
        let texture = imp.texture_of.borrow();
        let own = texture.is_none() || *texture == *imp.key.borrow();
        let shown = imp.picture.paintable().is_some();
        own && shown == texture.is_some()
            && shown == imp.has_texture.get()
            && shown != imp.icon.is_visible()
    }

    /// No thumbnail can be made: the icon stays.
    pub(crate) fn set_failed(&self) {
        self.imp().icon.set_visible(true);
    }

    fn update_bounds(&self) {
        let imp = self.imp();
        let scale = self
            .native()
            .and_then(|n| n.surface())
            .map_or(1.0, |s| s.scale());
        let (width, height) = (self.width(), self.height());
        let bounds = (width > 0 && height > 0).then(|| {
            (
                (f64::from(width) * scale).round() as u32,
                (f64::from(height) * scale).round() as u32,
            )
        });
        if imp.bounds.replace(bounds) == bounds || imp.key.borrow().is_none() {
            return;
        }
        let callback = imp.on_bounds_changed.borrow().clone();
        if let Some(f) = callback {
            f(self);
        }
    }
}

fn file_date_tooltip() -> String {
    // Translators: on the time of a photo or video that has no date of its
    // own, so the time the file was modified stands in.
    gettext("Time from the file date — no date in the metadata")
}
