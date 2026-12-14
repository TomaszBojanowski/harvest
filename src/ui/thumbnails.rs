// SPDX-License-Identifier: GPL-3.0-or-later
// From Kadr: src/ui/thumbnail_loader.rs (e79beaa), adapted: the tiles of one list, without the details panel; the waiting tiles by their address, as tiles go back to the pool of the rows by the dozen as the list scrolls.

//! Connects the tiles of the list of shots with the thumbnail threads, from Kadr.
//! Lives in the UI thread: textures are made here and kept in an LRU
//! cache limited in bytes.
//!
//! A tile asks for its shot at its size in physical pixels; the threads
//! scale the 512 px thumbnail from the disk cache to cover it, once, and
//! the tile draws the texture pixel for pixel. When a tile's size changes
//! (the window, the scale) it asks again once the size settles.
//!
//! A row gets its tiles when the list view shows it, also just outside the
//! screen, and the row with the focus keeps them off screen, so a request
//! goes to the threads not when a tile asks but after the next frame, and
//! only while the tile is on screen; the top left one is sent last, so that
//! the LIFO queue takes it first. A request whose tile has left the screen
//! is taken back from the queue until the tile shows again.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, glib};

use super::tile::Tile;
use crate::thumbs::{ByteLru, ThumbError, ThumbJob, ThumbKey, ThumbPool, Thumbnail};

/// The folder of the disk cache of the thumbnails.
pub(super) fn cache_root() -> PathBuf {
    glib::user_cache_dir()
        .join(crate::config::APP_ID)
        .join("thumbnails")
}

/// Memory for decoded thumbnails, as in Kadr.
const CACHE_BUDGET_BYTES: usize = 200 * 1024 * 1024;
/// How long the size of a tile with a texture must stay put before it
/// asks for another: a window being resized.
const RESIZE_DELAY: Duration = Duration::from_millis(150);

#[derive(Clone)]
pub(crate) struct ThumbnailLoader(Rc<Inner>);

/// A tile that waits for a texture.
struct Pending {
    tile: glib::WeakRef<Tile>,
    key: ThumbKey,
    /// Its job in the pool, once sent.
    sent: Option<ThumbJob>,
}

struct Inner {
    pool: ThumbPool,
    cache: RefCell<ByteLru<ThumbJob, gdk::Texture>>,
    /// The waiting tiles, by address: a tile that goes back to the pool of
    /// the rows is found without going through them.
    pending: RefCell<HashMap<usize, Pending>>,
    failed: RefCell<HashSet<ThumbKey>>,
    /// The scrolled window of the list: what shows in it is sent.
    viewport: RefCell<Option<glib::WeakRef<gtk::ScrolledWindow>>>,
    flush_queued: Cell<bool>,
    /// Tiles whose size changed, by address, with the time of the last
    /// change: asked again once it is `RESIZE_DELAY` old.
    resized: RefCell<HashMap<usize, (glib::WeakRef<Tile>, Instant)>>,
    resize_timeout: RefCell<Option<glib::SourceId>>,
    /// The scale the cached textures were made for.
    scale: Cell<f64>,
    /// Nothing is read under this folder: a card about to be ejected.
    held: RefCell<Option<PathBuf>>,
}

/// Where a tile is on screen, to order the requests.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    y: f32,
    x: f32,
}

impl ThumbnailLoader {
    pub(crate) fn new(cache_root: &Path) -> Self {
        let (sender, receiver) = async_channel::unbounded();
        // Two: one reads the card while the other decodes. More read the
        // card at once and get less from it: on the Lumix card (cache
        // dropped) 292 thumbnails in the first 12 s with two threads, 265
        // with three, 251 with four.
        let inner = Rc::new(Inner {
            pool: ThumbPool::new(2, cache_root, &sender),
            cache: RefCell::new(ByteLru::new(CACHE_BUDGET_BYTES)),
            pending: RefCell::default(),
            failed: RefCell::default(),
            viewport: RefCell::default(),
            flush_queued: Cell::new(false),
            resized: RefCell::default(),
            resize_timeout: RefCell::default(),
            scale: Cell::new(0.0),
            held: RefCell::default(),
        });
        let weak: Weak<Inner> = Rc::downgrade(&inner);
        glib::spawn_future_local(async move {
            while let Ok((job, result)) = receiver.recv().await {
                let Some(inner) = weak.upgrade() else { break };
                ThumbnailLoader(inner).deliver(job, result);
            }
        });
        Self(inner)
    }

    /// The list's scrolled window: what shows in it decides what is sent.
    pub(crate) fn set_viewport(&self, viewport: &gtk::ScrolledWindow) {
        self.0.viewport.replace(Some(viewport.downgrade()));
        let flush_later = |weak: Weak<Inner>| {
            move || {
                if let Some(inner) = weak.upgrade() {
                    ThumbnailLoader(inner).queue_flush();
                }
            }
        };
        let adjustment = viewport.vadjustment();
        let on_scroll = flush_later(Rc::downgrade(&self.0));
        adjustment.connect_value_changed(move |_| on_scroll());
        // The page size changes with the window, the rows with the width.
        let on_resize = flush_later(Rc::downgrade(&self.0));
        adjustment.connect_changed(move |_| on_resize());
        // Back from another view, or from a minimized window.
        let on_map = flush_later(Rc::downgrade(&self.0));
        viewport.connect_map(move |_| on_map());
    }

    /// Shows the thumbnail of `key` in `tile`, now or when it is ready.
    pub(crate) fn request(&self, key: &ThumbKey, tile: &Tile) {
        if self.0.failed.borrow().contains(key) {
            self.forget(tile);
            tile.set_failed();
            return;
        }
        if let Some(bounds) = tile.pixel_bounds() {
            let job = ThumbJob {
                key: key.clone(),
                bounds,
            };
            let cached = self.0.cache.borrow_mut().get(&job);
            if let Some(texture) = cached {
                self.forget(tile);
                tile.set_texture(&texture, bounds);
                return;
            }
        }
        let mut pending = self.0.pending.borrow_mut();
        // An entry of a tile that is gone, at the same address, is replaced.
        let address = tile.as_ptr() as usize;
        match pending
            .get_mut(&address)
            .filter(|p| p.tile.upgrade().as_ref() == Some(tile))
        {
            Some(p) if p.key == *key => {}
            Some(p) => {
                // Not released before another shot: the flush drops the old job.
                p.key = key.clone();
            }
            None => {
                pending.insert(
                    address,
                    Pending {
                        tile: tile.downgrade(),
                        key: key.clone(),
                        sent: None,
                    },
                );
            }
        }
        drop(pending);
        self.queue_flush();
    }

    /// `tile` lets go of its shot; the work is cancelled if no other tile
    /// waits for it.
    pub(crate) fn release(&self, tile: &Tile) {
        self.forget(tile);
    }

    /// The size of `tile` changed: once it has stayed put for
    /// `RESIZE_DELAY`, the tile gets a texture of the new size (meanwhile it
    /// scales the one it has).
    pub(crate) fn refresh(&self, tile: &Tile) {
        let address = tile.as_ptr() as usize;
        self.0
            .resized
            .borrow_mut()
            .insert(address, (tile.downgrade(), Instant::now()));
        if self.0.resize_timeout.borrow().is_none() {
            self.ask_resized_after(RESIZE_DELAY);
        }
    }

    /// Puts the thumbnails of `keys` into the disk cache when no tile waits,
    /// in this order; replaces the earlier list.
    pub(crate) fn prefetch(&self, mut keys: Vec<ThumbKey>) {
        if let Some(root) = self.0.held.borrow().as_ref() {
            keys.retain(|key| !key.path.starts_with(root));
        }
        self.0.pool.set_background(keys);
    }

    /// Reads nothing more under `root`, or goes on reading with none.
    pub(crate) fn hold(&self, root: Option<&Path>) {
        self.0.held.replace(root.map(Path::to_owned));
        if let Some(root) = root {
            self.0.pool.drop_under(root);
            for waiting in self.0.pending.borrow_mut().values_mut() {
                if waiting.key.path.starts_with(root) {
                    waiting.sent = None;
                }
            }
        } else {
            self.queue_flush();
        }
    }

    /// A file under `root` is being read.
    pub(crate) fn is_reading(&self, root: &Path) -> bool {
        self.0.pool.is_reading(root)
    }

    /// Forgets failures, so that a refresh tries again.
    pub(crate) fn clear_failures(&self) {
        self.0.failed.borrow_mut().clear();
    }

    fn ask_resized_after(&self, delay: Duration) {
        let weak = Rc::downgrade(&self.0);
        let id = glib::timeout_add_local_once(delay, move || {
            let Some(inner) = weak.upgrade() else { return };
            // It has run: its id must not be removed any more.
            inner.resize_timeout.take();
            ThumbnailLoader(inner).ask_resized();
        });
        self.0.resize_timeout.replace(Some(id));
    }

    /// Asks again for the tiles whose size has stayed put long enough,
    /// and waits for the others.
    fn ask_resized(&self) {
        let now = Instant::now();
        let (mut due, mut next) = (Vec::new(), None::<Duration>);
        self.0.resized.borrow_mut().retain(|_, (tile, changed)| {
            let Some(tile) = tile.upgrade() else {
                return false;
            };
            let waited = now.duration_since(*changed);
            if waited >= RESIZE_DELAY {
                due.push(tile);
                return false;
            }
            let left = RESIZE_DELAY - waited;
            next = Some(next.map_or(left, |n| n.min(left)));
            true
        });
        for tile in due {
            if let Some(key) = tile.key().filter(|_| !tile.texture_fits()) {
                self.request(&key, &tile);
            }
        }
        if let Some(delay) = next {
            self.ask_resized_after(delay);
        }
    }

    /// Drops the entry of `tile` and cancels its job if no other tile
    /// waits for it. The entries of tiles that are gone go at the next
    /// flush.
    fn forget(&self, tile: &Tile) {
        let removed = self
            .0
            .pending
            .borrow_mut()
            .remove(&(tile.as_ptr() as usize));
        let Some(job) = removed.and_then(|p| p.sent) else {
            return;
        };
        let wanted = self
            .0
            .pending
            .borrow()
            .values()
            .any(|p| p.sent.as_ref() == Some(&job));
        if !wanted {
            self.0.pool.cancel(&job);
        }
    }

    fn queue_flush(&self) {
        if self.0.flush_queued.get() || self.0.pending.borrow().is_empty() {
            return;
        }
        self.0.flush_queued.set(true);
        let weak = Rc::downgrade(&self.0);
        let flush = move || {
            if let Some(inner) = weak.upgrade() {
                ThumbnailLoader(inner).flush();
            }
        };
        match self.viewport() {
            Some(viewport) => after_next_frame(&viewport, flush),
            None => {
                glib::idle_add_local_once(flush);
            }
        }
    }

    fn viewport(&self) -> Option<gtk::ScrolledWindow> {
        self.0.viewport.borrow().as_ref().and_then(|w| w.upgrade())
    }

    /// Another scale: the cached textures are of no use any more.
    fn check_scale(&self, viewport: Option<&gtk::ScrolledWindow>) {
        let scale = viewport
            .and_then(|v| v.native())
            .and_then(|n| n.surface())
            .map(|s| s.scale());
        if let Some(scale) = scale
            && self.0.scale.replace(scale) != scale
        {
            self.0.cache.borrow_mut().clear();
        }
    }

    /// Sends the jobs of waiting tiles on screen, at their present size,
    /// and takes back those of tiles that have left it or changed size.
    /// Runs after a frame, when GTK has shown, hidden and allocated the
    /// grid's tiles for the new scroll position.
    fn flush(&self) {
        self.0.flush_queued.set(false);
        let viewport = self.viewport();
        self.check_scale(viewport.as_ref());

        let mut to_send: Vec<(Place, ThumbJob)> = Vec::new();
        let mut from_cache = Vec::new();
        let mut dropped = Vec::new();
        let held = self.0.held.borrow().clone();
        let is_held = |key: &ThumbKey| held.as_ref().is_some_and(|r| key.path.starts_with(r));
        {
            let mut cache = self.0.cache.borrow_mut();
            self.0.pending.borrow_mut().retain(|_, p| {
                let Some(tile) = p
                    .tile
                    .upgrade()
                    .filter(|t| t.key().as_ref() == Some(&p.key))
                else {
                    dropped.extend(p.sent.take());
                    return false;
                };
                let wanted = place(&tile, viewport.as_ref())
                    .filter(|_| !is_held(&p.key))
                    .zip(tile.pixel_bounds())
                    .map(|(place, bounds)| {
                        let job = ThumbJob {
                            key: p.key.clone(),
                            bounds,
                        };
                        (place, job)
                    });
                let Some((place, job)) = wanted else {
                    // Off screen: waits, with nothing in the pool.
                    dropped.extend(p.sent.take());
                    return true;
                };
                if p.sent.as_ref() == Some(&job) {
                    return true;
                }
                dropped.extend(p.sent.take());
                if let Some(texture) = cache.get(&job) {
                    from_cache.push((tile, texture, job.bounds));
                    return false;
                }
                p.sent = Some(job.clone());
                to_send.push((place, job));
                true
            });
        }
        for (tile, texture, bounds) in from_cache {
            tile.set_texture(&texture, bounds);
        }
        if !dropped.is_empty() {
            let pending = self.0.pending.borrow();
            let wanted: HashSet<&ThumbJob> =
                pending.values().filter_map(|p| p.sent.as_ref()).collect();
            for job in dropped.iter().filter(|j| !wanted.contains(j)) {
                self.0.pool.cancel(job);
            }
        }
        sort_for_lifo(&mut to_send, |item| item.0);
        for (_, job) in to_send {
            self.0.pool.request(job);
        }
    }

    fn deliver(&self, job: ThumbJob, result: Result<Thumbnail, ThumbError>) {
        match result {
            Ok(thumb) => {
                let bytes = thumb.rgb.len();
                let texture = texture_from(thumb);
                let (mut fitting, mut stand_in) = (Vec::new(), Vec::new());
                self.0.pending.borrow_mut().retain(|_, p| {
                    if p.key != job.key {
                        return true;
                    }
                    let Some(tile) = p.tile.upgrade() else {
                        return false;
                    };
                    if tile.pixel_bounds() == Some(job.bounds) {
                        fitting.push(tile);
                        return false;
                    }
                    // Its size changed meanwhile: sent again at the next flush.
                    if p.sent.as_ref() == Some(&job) {
                        p.sent = None;
                    }
                    if !tile.has_texture() {
                        stand_in.push(tile);
                    }
                    true
                });
                let again = !stand_in.is_empty();
                // Better than the icon until the right size comes.
                for tile in fitting.iter().chain(&stand_in) {
                    if tile.key().as_ref() == Some(&job.key) {
                        tile.set_texture(&texture, job.bounds);
                    }
                }
                self.0.cache.borrow_mut().insert(job, texture, bytes);
                if again {
                    self.queue_flush();
                }
            }
            Err(e) => {
                if !matches!(e, ThumbError::FailedBefore) {
                    eprintln!("harvest: no thumbnail for {}: {e}", job.key.path.display());
                }
                let mut tiles = Vec::new();
                self.0.pending.borrow_mut().retain(|_, p| {
                    if p.key != job.key {
                        return true;
                    }
                    tiles.extend(p.tile.upgrade());
                    false
                });
                for tile in tiles.iter().filter(|t| t.key().as_ref() == Some(&job.key)) {
                    tile.set_failed();
                }
                self.0.failed.borrow_mut().insert(job.key);
            }
        }
    }
}

/// Where `tile` is, if its thumbnail is needed now: while GTK shows it (it
/// hides the tiles off screen).
fn place(tile: &Tile, viewport: Option<&gtk::ScrolledWindow>) -> Option<Place> {
    if !tile.is_mapped() {
        return None;
    }
    let Some(viewport) = viewport else {
        return Some(Place { y: 0.0, x: 0.0 });
    };
    let bounds = tile.compute_bounds(viewport)?;
    Some(Place {
        y: bounds.y(),
        x: bounds.x(),
    })
}

/// Orders `items` so that sending them one by one to the LIFO pool makes
/// it take them from the top left.
fn sort_for_lifo<T>(items: &mut [T], place: impl Fn(&T) -> Place) {
    items.sort_by(|a, b| {
        let (a, b) = (place(a), place(b));
        b.y.total_cmp(&a.y).then(b.x.total_cmp(&a.x))
    });
}

pub(super) fn texture_from(thumb: Thumbnail) -> gdk::Texture {
    let stride = thumb.width as usize * 3;
    gdk::MemoryTexture::new(
        thumb.width as i32,
        thumb.height as i32,
        gdk::MemoryFormat::R8g8b8,
        &glib::Bytes::from_owned(thumb.rgb),
        stride,
    )
    .upcast()
}

/// Runs `f` once, after the next frame of `widget`'s window has been laid
/// out and drawn; on the next idle when the window is not realized.
pub(super) fn after_next_frame(widget: &impl IsA<gtk::Widget>, f: impl FnOnce() + 'static) {
    let clock = widget
        .root()
        .and_then(|root| root.frame_clock())
        .or_else(|| widget.frame_clock());
    let Some(clock) = clock else {
        glib::idle_add_local_once(f);
        return;
    };
    let f = RefCell::new(Some(f));
    let handler: Rc<Cell<Option<glib::SignalHandlerId>>> = Rc::default();
    let handler_in = Rc::clone(&handler);
    let id = clock.connect_after_paint(move |clock| {
        if let Some(id) = handler_in.take() {
            clock.disconnect(id);
        }
        if let Some(f) = f.borrow_mut().take() {
            f();
        }
    });
    handler.set(Some(id));
    clock.request_phase(gdk::FrameClockPhase::AFTER_PAINT);
}

#[cfg(test)]
mod tests {
    use super::{Place, sort_for_lifo};

    #[test]
    fn the_top_left_tile_is_sent_last() {
        let at = |y: f32, x: f32| Place { y, x };
        let mut items = [at(0.0, 200.0), at(150.0, 0.0), at(0.0, 0.0)];
        sort_for_lifo(&mut items, |p| *p);
        assert_eq!(items, [at(150.0, 0.0), at(0.0, 200.0), at(0.0, 0.0)]);
    }
}
