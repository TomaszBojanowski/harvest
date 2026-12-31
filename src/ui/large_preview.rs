// SPDX-License-Identifier: GPL-3.0-or-later

//! A shot large, in a dialog over the list (D83): the preview its camera
//! embedded in the file, so a card reads little, and the first frame of a
//! video. The name of the file is the title, its time and size are under
//! it, and the check box says whether the shot is selected.
//!
//! One picture is read at a time, on a worker thread: passing over many
//! shots reads the one under way and then only the last. The picture before
//! stays until then, unless it takes long.
//!
//! What the keys do is told by the window (`window/large.rs`).

use std::cell::{Cell, RefCell};
#[cfg(debug_assertions)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use super::thumbnails::texture_from;
use crate::thumbs::{self, ThumbKey};

/// A picture read for longer than that gives way to a spinner.
pub(crate) const PATIENCE: Duration = Duration::from_millis(250);

/// Each picture is read as much later, for the tour.
#[cfg(debug_assertions)]
pub(crate) static DELAY_MS: AtomicU64 = AtomicU64::new(0);

/// The size it has where the window has room for it, for a picture of 3:2.
const WIDTH: i32 = 1_080;
const HEIGHT: i32 = 766;

/// What is shown of a shot.
pub(crate) struct Shown {
    /// The file the tile shows.
    pub(crate) key: ThumbKey,
    pub(crate) name: String,
    /// “Oct 7, 2026, 20:03:04 · 8.4 MB”.
    pub(crate) detail: String,
    /// What a screen reader says of the tile.
    pub(crate) accessible: String,
    pub(crate) selected: bool,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub(crate) struct LargePreview {
        pub(crate) title: adw::WindowTitle,
        pub(crate) check: gtk::CheckButton,
        pub(crate) stack: gtk::Stack,
        pub(crate) picture: gtk::Picture,
        pub(crate) key: RefCell<Option<ThumbKey>>,
        /// A picture is being read.
        pub(crate) loading: Cell<bool>,
        /// Ends the patience with the picture waited for.
        pub(crate) patience: RefCell<Option<glib::SourceId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LargePreview {
        const NAME: &'static str = "HarvestLargePreview";
        type Type = super::LargePreview;
        type ParentType = adw::Dialog;
    }

    impl ObjectImpl for LargePreview {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_content_width(WIDTH);
            obj.set_content_height(HEIGHT);

            // It shows the state as that of a tile does; Space changes it.
            self.check.add_css_class("selection-mode");
            self.check.set_action_name(Some("win.toggle-large"));
            let header = adw::HeaderBar::new();
            header.pack_start(&self.check);
            header.set_title_widget(Some(&self.title));

            self.picture.set_can_shrink(true);
            self.picture.set_content_fit(gtk::ContentFit::ScaleDown);
            let spinner = adw::Spinner::new();
            let none = adw::StatusPage::builder()
                .icon_name("image-x-generic-symbolic")
                // Translators: in place of a large photo that cannot be shown.
                .title(gettext("No Preview"))
                .build();
            self.stack.set_vexpand(true);
            self.stack.add_named(&self.picture, Some("picture"));
            self.stack.add_named(&spinner, Some("loading"));
            self.stack.add_named(&none, Some("none"));

            let view = adw::ToolbarView::new();
            view.add_top_bar(&header);
            view.set_content(Some(&self.stack));
            obj.set_child(Some(&view));
        }
    }

    impl WidgetImpl for LargePreview {}
    impl AdwDialogImpl for LargePreview {}
}

glib::wrapper! {
    pub(crate) struct LargePreview(ObjectSubclass<imp::LargePreview>)
        @extends adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl LargePreview {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    /// The file shown, or being read.
    pub(crate) fn key(&self) -> Option<ThumbKey> {
        self.imp().key.borrow().clone()
    }

    pub(crate) fn show(&self, shown: Shown) {
        let imp = self.imp();
        self.set_title(&shown.name);
        imp.title.set_title(&shown.name);
        imp.title.set_subtitle(&shown.detail);
        for widget in [
            imp.picture.upcast_ref::<gtk::Widget>(),
            imp.check.upcast_ref(),
        ] {
            widget.update_property(&[gtk::accessible::Property::Label(&shown.accessible)]);
        }
        self.set_selected(shown.selected);
        if imp.key.replace(Some(shown.key.clone())) != Some(shown.key) {
            self.load();
        }
    }

    pub(crate) fn set_selected(&self, selected: bool) {
        self.imp().check.set_active(selected);
    }

    /// Reads the file of the key, unless another is being read: then once
    /// that is done.
    fn load(&self) {
        let imp = self.imp();
        if imp.loading.get() {
            return;
        }
        let Some(key) = self.key() else {
            return;
        };
        imp.loading.set(true);
        // The file of the photo before may have taken some of it already.
        if imp.patience.borrow().is_none() {
            let timer = glib::timeout_add_local_once(
                PATIENCE,
                glib::clone!(
                    #[weak(rename_to = dialog)]
                    self,
                    move || {
                        let imp = dialog.imp();
                        imp.patience.take();
                        imp.stack.set_visible_child_name("loading");
                    }
                ),
            );
            imp.patience.replace(Some(timer));
        }
        let path = key.path.clone();
        let read = gio::spawn_blocking(move || {
            #[cfg(debug_assertions)]
            std::thread::sleep(Duration::from_millis(DELAY_MS.load(Ordering::Relaxed)));
            thumbs::large(&path)
        });
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = dialog)]
            self,
            async move {
                let read = read.await;
                let imp = dialog.imp();
                imp.loading.set(false);
                if imp.key.borrow().as_ref() != Some(&key) {
                    dialog.load();
                    return;
                }
                if let Some(timer) = imp.patience.take() {
                    timer.remove();
                }
                match read {
                    Ok(Ok(thumb)) => {
                        imp.picture.set_paintable(Some(&texture_from(thumb)));
                        imp.stack.set_visible_child_name("picture");
                    }
                    Ok(Err(e)) => {
                        glib::g_message!("harvest", "{}: no preview: {e}", key.path.display());
                        imp.stack.set_visible_child_name("none");
                    }
                    Err(_) => imp.stack.set_visible_child_name("none"),
                }
            }
        ));
    }

    /// The page shown, and the size of the picture on it (debug builds, for
    /// the tour).
    #[cfg(debug_assertions)]
    pub(crate) fn page(&self) -> (Option<String>, i32, i32) {
        let imp = self.imp();
        let picture = imp.picture.paintable();
        (
            imp.stack.visible_child_name().map(|n| n.to_string()),
            picture.as_ref().map_or(0, |p| p.intrinsic_width()),
            picture.as_ref().map_or(0, |p| p.intrinsic_height()),
        )
    }
}
