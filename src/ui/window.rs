use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};

use crate::config;

mod imp {
    use std::cell::OnceCell;

    use super::*;

    #[derive(Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/bojanowski/Harvest/ui/window.ui")]
    pub struct HarvestWindow {
        #[template_child]
        pub view_stack: TemplateChild<adw::ViewStack>,
        pub settings: OnceCell<gio::Settings>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for HarvestWindow {
        const NAME: &'static str = "HarvestWindow";
        type Type = super::HarvestWindow;
        type ParentType = adw::ApplicationWindow;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for HarvestWindow {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            // The striped header bar of libadwaita marks a development build.
            if config::is_development() {
                obj.add_css_class("devel");
            }
            obj.load_window_state();
        }
    }

    impl WidgetImpl for HarvestWindow {}

    impl WindowImpl for HarvestWindow {
        fn close_request(&self) -> glib::Propagation {
            self.obj().save_window_state();
            self.parent_close_request()
        }
    }

    impl ApplicationWindowImpl for HarvestWindow {}
    impl AdwApplicationWindowImpl for HarvestWindow {}
}

glib::wrapper! {
    pub struct HarvestWindow(ObjectSubclass<imp::HarvestWindow>)
        @extends adw::ApplicationWindow, gtk::ApplicationWindow, gtk::Window, gtk::Widget,
        @implements gio::ActionGroup, gio::ActionMap, gtk::Accessible, gtk::Buildable,
            gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager;
}

impl HarvestWindow {
    pub fn new(app: &adw::Application) -> Self {
        glib::Object::builder().property("application", app).build()
    }

    /// Opens a view: `import`, `rename` or `log`.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub fn show_view(&self, name: &str) {
        let stack = &self.imp().view_stack;
        if stack.child_by_name(name).is_some() {
            stack.set_visible_child_name(name);
        } else {
            glib::g_warning!("harvest", "no view named {name}");
        }
    }

    fn settings(&self) -> &gio::Settings {
        self.imp()
            .settings
            .get_or_init(|| gio::Settings::new(config::BASE_ID))
    }

    fn load_window_state(&self) {
        let settings = self.settings();
        self.set_default_size(settings.int("window-width"), settings.int("window-height"));
        if settings.boolean("window-maximized") {
            self.maximize();
        }
    }

    fn save_window_state(&self) {
        let settings = self.settings();
        let mut results = Vec::new();
        // The size before maximizing, so that the window comes back to it.
        if !self.is_maximized() {
            let (width, height) = self.default_size();
            results.push(settings.set_int("window-width", width));
            results.push(settings.set_int("window-height", height));
        }
        results.push(settings.set_boolean("window-maximized", self.is_maximized()));
        for e in results.into_iter().filter_map(Result::err) {
            glib::g_warning!("harvest", "cannot save the window size: {e}");
        }
    }
}
