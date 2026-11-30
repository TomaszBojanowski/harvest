// SPDX-License-Identifier: GPL-3.0-or-later

//! The preferences (D64; docs/makiety/README.md, 11): what does not change
//! from one import to another. Each row writes its setting at once; the
//! window and the import panel follow the settings.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};

mod imp {
    use super::*;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/bojanowski/Harvest/ui/preferences.ui")]
    pub struct Preferences {
        #[template_child]
        pub folder_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub session_break: TemplateChild<adw::SpinRow>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Preferences {
        const NAME: &'static str = "HarvestPreferences";
        type Type = super::Preferences;
        type ParentType = adw::PreferencesDialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for Preferences {}
    impl WidgetImpl for Preferences {}
    impl AdwDialogImpl for Preferences {}
    impl PreferencesDialogImpl for Preferences {}
}

glib::wrapper! {
    pub struct Preferences(ObjectSubclass<imp::Preferences>)
        @extends adw::PreferencesDialog, adw::Dialog, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::ShortcutManager;
}

impl Preferences {
    /// The dialog for `settings`.
    pub fn new(settings: &gio::Settings) -> Self {
        let dialog: Self = glib::Object::new();
        let imp = dialog.imp();
        settings
            .bind("session-break", &*imp.session_break, "value")
            .build();
        dialog
    }

    /// Shows where the copies go: “~/Pictures · 718 GB free”.
    pub fn show_destination(&self, folder: &str) {
        self.imp()
            .folder_row
            .set_subtitle(&glib::markup_escape_text(folder));
    }
}
