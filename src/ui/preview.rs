// SPDX-License-Identifier: GPL-3.0-or-later

//! A thumbnail of a file in 3:2 on a `.card`, for the screens of an import
//! (D45). It comes from the disk cache of the thumbnails, or else from the
//! verified copy of the file on the disk, on a worker thread, and is then
//! cached for the grid: the card is not read. Until a picture is ready the
//! one before stays; only before the first there is an icon. A new picture
//! comes in with a cross-fade.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib};

use crate::db::FileRecord;
use crate::scan::{self, Kind};
use crate::thumbs::{self, ThumbKey, Thumbnail};

/// The length of the cross-fade, in milliseconds.
const FADE_MS: u32 = 400;

/// The narrowest it gets, in pixels.
const MIN_WIDTH: i32 = 48;

mod imp {
    use super::*;

    #[derive(Default)]
    pub(crate) struct Preview {
        pub(crate) stack: gtk::Stack,
        /// Two pictures, so that one fades into the other.
        pub(crate) pictures: [gtk::Picture; 2],
        pub(crate) icon: gtk::Image,
        /// The picture shown now.
        pub(crate) shown: Cell<usize>,
        /// The file asked for last.
        pub(crate) key: RefCell<Option<ThumbKey>>,
        /// A picture is being made.
        pub(crate) loading: Cell<bool>,
        /// A picture was shown.
        pub(crate) pictured: Cell<bool>,
        /// Its width when nothing tells it.
        pub(crate) natural: Cell<i32>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Preview {
        const NAME: &'static str = "HarvestPreview";
        type Type = super::Preview;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for Preview {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.add_css_class("card");
            // The picture takes the rounded corners of the card.
            obj.set_overflow(gtk::Overflow::Hidden);
            self.natural.set(480);
            self.stack
                .set_transition_type(gtk::StackTransitionType::Crossfade);
            self.stack.set_transition_duration(FADE_MS);
            for picture in &self.pictures {
                picture.set_content_fit(gtk::ContentFit::Cover);
                picture.set_can_shrink(true);
                picture.set_accessible_role(gtk::AccessibleRole::Presentation);
                self.stack.add_child(picture);
            }
            self.icon.set_pixel_size(64);
            self.icon.add_css_class("dimmed");
            self.icon
                .set_accessible_role(gtk::AccessibleRole::Presentation);
            self.stack.add_child(&self.icon);
            self.stack.set_visible_child(&self.icon);
            self.icon.set_icon_name(Some("image-x-generic-symbolic"));
            self.stack.set_parent(&*obj);
        }

        fn dispose(&self) {
            self.stack.unparent();
        }
    }

    impl WidgetImpl for Preview {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let natural = self.natural.get();
            match orientation {
                gtk::Orientation::Horizontal => (MIN_WIDTH, natural, -1, -1),
                // 3:2 at the width given, or from the least to the natural
                // one when none is.
                _ if for_size < 0 => (MIN_WIDTH * 2 / 3, natural * 2 / 3, -1, -1),
                // A centred box asks for the height at the width around it,
                // and then gives the preview no more than its natural width.
                _ => {
                    let width = for_size.min(natural);
                    (width * 2 / 3, width * 2 / 3, -1, -1)
                }
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.stack.allocate(width, height, baseline, None);
        }
    }
}

glib::wrapper! {
    pub(crate) struct Preview(ObjectSubclass<imp::Preview>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for Preview {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl Preview {
    /// Its width when the container leaves it free.
    pub(crate) fn set_natural_width(&self, width: i32) {
        self.imp().natural.set(width);
        self.queue_resize();
    }

    /// Shows the thumbnail of `file`, of the source in `root`, from the
    /// cache, or made from `copy`, its copy on the disk; its name is the
    /// tooltip and is told to a screen reader.
    pub(crate) fn show(&self, file: &FileRecord, root: &Path, copy: PathBuf) {
        let key = ThumbKey {
            path: root.join(&file.source_path),
            size: file.size,
            mtime_ns: i128::from(file.mtime_ns),
        };
        self.show_key(key, file.name(), copy);
    }

    /// Shows the thumbnail of a file on the disk, named `name`.
    pub(crate) fn show_file(&self, key: &ThumbKey, name: &str) {
        self.show_key(key.clone(), name, key.path.clone());
    }

    fn show_key(&self, key: ThumbKey, name: &str, copy: PathBuf) {
        let imp = self.imp();
        if imp.key.borrow().as_ref() == Some(&key) {
            return;
        }
        self.set_tooltip_text(Some(name));
        self.update_property(&[gtk::accessible::Property::Description(name)]);
        let video = scan::kind_of(&key.path) == Some(Kind::Video);
        let cache = super::thumbnails::cache_root();
        imp.key.replace(Some(key.clone()));
        imp.loading.set(true);
        let preview = self.downgrade();
        glib::spawn_future_local(async move {
            let made = {
                let key = key.clone();
                gio::spawn_blocking(move || {
                    (thumbs::from_copy(&cache, &key, &copy))
                        .inspect_err(|e| {
                            eprintln!("harvest: no preview of {}: {e}", copy.display())
                        })
                        .ok()
                })
                .await
                .ok()
                .flatten()
            };
            let Some(preview) = preview.upgrade() else {
                return;
            };
            preview.imp().loading.set(false);
            if preview.imp().key.borrow().as_ref() != Some(&key) {
                return;
            }
            preview.set_thumbnail(made, video);
        });
    }

    /// A picture is being made (for the screen of progress, which asks for
    /// the next one only after).
    pub(crate) fn is_loading(&self) -> bool {
        self.imp().loading.get()
    }

    /// Fades to `thumbnail`; without one the picture before stays, or the
    /// icon of a photo or a video shows.
    fn set_thumbnail(&self, thumbnail: Option<Thumbnail>, video: bool) {
        let imp = self.imp();
        match thumbnail {
            Some(thumb) => {
                let texture = gdk::MemoryTexture::new(
                    i32::try_from(thumb.width).unwrap_or(i32::MAX),
                    i32::try_from(thumb.height).unwrap_or(i32::MAX),
                    gdk::MemoryFormat::R8g8b8,
                    &glib::Bytes::from_owned(thumb.rgb),
                    thumb.width as usize * 3,
                );
                let next = 1 - imp.shown.get();
                imp.pictures[next].set_paintable(Some(&texture));
                imp.stack.set_visible_child(&imp.pictures[next]);
                imp.shown.set(next);
                imp.pictured.set(true);
            }
            None if imp.pictured.get() => {}
            None => {
                imp.icon.set_pixel_size(64);
                imp.icon.set_icon_name(Some(if video {
                    "video-x-generic-symbolic"
                } else {
                    "image-x-generic-symbolic"
                }));
                imp.stack.set_visible_child(&imp.icon);
            }
        }
    }

    /// An icon in place of a thumbnail.
    pub(crate) fn show_icon(&self, name: &str) {
        let imp = self.imp();
        imp.key.replace(None);
        imp.pictured.set(false);
        imp.icon.set_icon_name(Some(name));
        imp.icon.set_pixel_size(16);
        imp.stack.set_visible_child(&imp.icon);
    }

    /// Nothing shown, the next file starts afresh.
    pub(crate) fn clear(&self) {
        let imp = self.imp();
        imp.key.replace(None);
        imp.pictured.set(false);
        self.set_tooltip_text(None);
        imp.icon.set_icon_name(Some("image-x-generic-symbolic"));
        imp.stack.set_visible_child(&imp.icon);
    }

    /// A file is shown, whose thumbnail is to come: not an icon in place
    /// of one (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn wants_picture(&self) -> bool {
        self.imp().key.borrow().is_some()
    }

    /// A thumbnail is shown, not the icon (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn has_picture(&self) -> bool {
        let imp = self.imp();
        imp.stack.visible_child().as_ref() != Some(imp.icon.upcast_ref())
    }
}
