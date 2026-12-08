// SPDX-License-Identifier: GPL-3.0-or-later

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use crate::config::{APP_ID, BASE_ID, RESOURCE_BASE_PATH, VERSION, app_name};
use crate::ui::HarvestWindow;

pub(crate) fn run() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(APP_ID)
        // The development profile has its own ID, but the resources of the
        // default one; libadwaita loads `shortcuts-dialog.ui` from here.
        .resource_base_path(RESOURCE_BASE_PATH)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    app.connect_startup(setup_actions);
    app.connect_activate(|app| {
        if let Some(window) = show_window(app) {
            window.present();
        }
    });
    // The system starts the app for a card, with the folder it is mounted
    // on; Files with folders and files to rename (PLAN.md 4.11).
    app.connect_open(|app, files, _| {
        let Some(window) = show_window(app) else {
            return;
        };
        window.present();
        let paths: Vec<std::path::PathBuf> = files.iter().filter_map(FileExt::path).collect();
        window.open_paths(&paths);
    });
    app.run()
}

/// The window of the app, made when there is none; none without its settings.
fn show_window(app: &adw::Application) -> Option<HarvestWindow> {
    let open = app.windows().into_iter();
    if let Some(window) = open.filter_map(|w| w.downcast().ok()).next() {
        return Some(window);
    }
    if gio::SettingsSchemaSource::default()
        .and_then(|s| s.lookup(BASE_ID, true))
        .is_none()
    {
        eprintln!(
            "harvest: GSettings schema {BASE_ID} not found. \
             Run from the build directory with `meson devenv -C build ./src/harvest`, \
             or install the application."
        );
        app.quit();
        return None;
    }
    let window = HarvestWindow::new(app);
    #[cfg(debug_assertions)]
    debug::prepare(&window);
    window.present();
    window.look_through_photos_on_disk();
    window.upload_afresh();
    #[cfg(debug_assertions)]
    debug::screenshot(app, &window);
    #[cfg(debug_assertions)]
    debug::film(&window);
    Some(window)
}

fn setup_actions(app: &adw::Application) {
    // Through the windows, so that each one saves its size.
    let quit = gio::ActionEntry::builder("quit")
        .activate(|app: &adw::Application, _, _| {
            for window in app.windows() {
                window.close();
            }
        })
        .build();
    let about = gio::ActionEntry::builder("about")
        .activate(|app: &adw::Application, _, _| show_about(app))
        .build();
    // Of a notification, with the number of its import.
    let show_import = gio::ActionEntry::builder("show-import")
        .parameter_type(Some(glib::VariantTy::INT64))
        .activate(|app: &adw::Application, _, import| {
            let import = import.and_then(|i| i.get::<i64>());
            if let (Some(window), Some(import)) = (show_window(app), import) {
                window.show_import(import);
            }
        })
        .build();
    app.add_action_entries([quit, about, show_import]);
    app.set_accels_for_action("app.quit", &["<Control>q"]);
    app.set_accels_for_action("window.close", &["<Control>w"]);
    app.set_accels_for_action("win.choose-folder", &["<Control>o"]);
    app.set_accels_for_action("win.preferences::general", &["<Control>comma"]);
    app.set_accels_for_action("win.toggle-sidebar", &["F9"]);
    app.set_accels_for_action("win.refresh", &["F5", "<Control>r"]);
    app.set_accels_for_action("win.import", &["<Control>i"]);
    app.set_accels_for_action("win.eject", &["<Control>e"]);
    app.set_accels_for_action("win.select-all", &["<Control>a"]);
    app.set_accels_for_action("win.select-none", &["<Control><Shift>a"]);
    app.set_accels_for_action("win.undo-rename", &["<Control>z"]);
}

fn show_about(app: &adw::Application) {
    let dialog = adw::AboutDialog::builder()
        .application_name(app_name())
        .application_icon(APP_ID)
        .developer_name("Tomasz Bojanowski")
        .version(VERSION)
        .comments(gettext("Import photos from camera cards"))
        .copyright("© 2026 Tomasz Bojanowski")
        .license_type(gtk::License::Gpl30)
        // Translators: your name and email, one translator per line.
        .translator_credits(gettext("translator-credits"))
        .build();
    dialog.add_other_app(
        "me.bojanowski.Kadr",
        "Kadr",
        &gettext("Browse and organize your photos"),
    );
    dialog.set_other_apps_title(&gettext("Other Apps by the Author"));
    dialog.present(app.active_window().as_ref());
}

/// Debug builds only: settings for looking at the window without a mouse.
/// GNOME Shell does not let other programs take screenshots, so the window
/// renders itself to a PNG.
#[cfg(debug_assertions)]
pub(crate) mod debug {
    use adw::prelude::*;
    use gtk::{gdk, gio, glib};

    use crate::ui::HarvestWindow;

    /// The value of the variable `name` of the environment, unless empty.
    pub(crate) fn var(name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }

    /// `HARVEST_DEBUG_IMPORT_LIMIT=4000000000`: of a source that has been
    /// read, only the first shots up to that many bytes stay selected
    /// (`build-aux/proba-importu.sh`).
    pub(crate) fn import_limit() -> Option<u64> {
        var("HARVEST_DEBUG_IMPORT_LIMIT")?.parse().ok()
    }

    /// Before the window is shown: `HARVEST_DEBUG_SIZE=360x700` gives it
    /// that size, `HARVEST_DEBUG_FOLDERS=/a:/b` adds those folders as
    /// sources, `HARVEST_DEBUG_VIEW=rename` opens that view,
    /// `HARVEST_DEBUG_RENAME=/a` opens that folder on the Rename view,
    /// `HARVEST_DEBUG_TOUR=1` walks through the window (`tests/tour.sh`).
    pub(crate) fn prepare(window: &HarvestWindow) {
        if let Some((w, h)) = var("HARVEST_DEBUG_SIZE").and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        }) {
            window.unmaximize();
            window.set_default_size(w, h);
        }
        for folder in var("HARVEST_DEBUG_FOLDERS")
            .iter()
            .flat_map(|s| s.split(':'))
        {
            window.add_folder(folder.into());
        }
        if let Some(view) = var("HARVEST_DEBUG_VIEW") {
            window.show_view(&view);
        }
        if let Some(folder) = var("HARVEST_DEBUG_RENAME") {
            window.open_for_renaming(folder.into(), None);
        }
        window.start_tour();
    }

    /// `HARVEST_DEBUG_SCREENSHOT=/path/shot.png` saves the window to a PNG
    /// after `HARVEST_DEBUG_SCREENSHOT_DELAY` seconds (default 3) and quits;
    /// a second before (or `HARVEST_DEBUG_ACTION_LEAD` seconds),
    /// `HARVEST_DEBUG_ACTION=win.import,win.preferences::names` activates
    /// those actions, 300 ms apart, in the dialog that is open or the
    /// window (`pause=2000` waits as many milliseconds more, `response=ok`
    /// answers the question that is open), `HARVEST_DEBUG_SCROLL=0.5` scrolls the list half way,
    /// `HARVEST_DEBUG_CLEAR=0,2,5` clears those shots, `HARVEST_DEBUG_LOG=0`
    /// opens the details of that import of the Log, `HARVEST_DEBUG_LOG=list`
    /// the Log. The window is rendered at the scale of its surface, so the
    /// PNG has the pixels of the screen.
    pub(crate) fn screenshot(app: &adw::Application, window: &HarvestWindow) {
        let Some(path) = var("HARVEST_DEBUG_SCREENSHOT") else {
            return;
        };
        let delay: u32 = var("HARVEST_DEBUG_SCREENSHOT_DELAY")
            .and_then(|s| s.parse().ok())
            .unwrap_or(3);
        if let Some(fraction) = var("HARVEST_DEBUG_SCROLL").and_then(|s| s.parse().ok()) {
            // Two seconds before: the indicator of the scrollbar is hidden
            // again a second after the list stops moving.
            glib::timeout_add_seconds_local_once(
                delay.saturating_sub(2),
                glib::clone!(
                    #[weak]
                    window,
                    move || window.scroll_files(fraction)
                ),
            );
        }
        if let Some(shots) = var("HARVEST_DEBUG_CLEAR") {
            let shots: Vec<usize> = shots.split(',').filter_map(|s| s.parse().ok()).collect();
            glib::timeout_add_seconds_local_once(
                delay.saturating_sub(1),
                glib::clone!(
                    #[weak]
                    window,
                    move || window.clear_shots(&shots)
                ),
            );
        }
        if let Some(import) = var("HARVEST_DEBUG_LOG") {
            glib::timeout_add_seconds_local_once(
                delay.saturating_sub(1),
                glib::clone!(
                    #[weak]
                    window,
                    move || {
                        window.show_view("log");
                        if let Ok(import) = import.parse() {
                            window.open_import_at(import);
                        }
                    }
                ),
            );
        }
        let actions = var("HARVEST_DEBUG_ACTION").unwrap_or_default();
        let lead: u32 = var("HARVEST_DEBUG_ACTION_LEAD")
            .and_then(|s| s.parse().ok())
            .unwrap_or(1);
        let mut at = u64::from(delay.saturating_sub(lead)) * 1000;
        for action in actions.split(',').filter(|a| !a.is_empty()) {
            if let Some(pause) = action.strip_prefix("pause=") {
                at += pause.parse::<u64>().unwrap_or(0);
                continue;
            }
            let action = action.to_owned();
            glib::timeout_add_local_once(
                std::time::Duration::from_millis(at),
                glib::clone!(
                    #[weak]
                    window,
                    move || {
                        if let Some(response) = action.strip_prefix("response=") {
                            answer(&window, response);
                            return;
                        }
                        // The widget's lookup goes up to `app.` actions too.
                        let activated =
                            gio::Action::parse_detailed_name(&action).and_then(|(name, target)| {
                                let dialog = window.visible_dialog().map(Cast::upcast);
                                // Those of the Rename view are its own.
                                let view =
                                    name.starts_with("rename.").then(|| window.rename_page());
                                let from: gtk::Widget =
                                    dialog.or(view).unwrap_or_else(|| window.clone().upcast());
                                WidgetExt::activate_action(&from, &name, target.as_ref()).map_err(
                                    |e| glib::Error::new(gio::IOErrorEnum::Failed, &e.to_string()),
                                )
                            });
                        if let Err(e) = activated {
                            eprintln!("harvest: cannot activate {action}: {e}");
                        }
                    }
                ),
            );
            at += 300;
        }
        let window: &gtk::Window = window.upcast_ref();
        glib::timeout_add_seconds_local_once(
            delay,
            glib::clone!(
                #[weak]
                app,
                #[weak]
                window,
                move || {
                    save_png(&window, &path);
                    app.quit();
                }
            ),
        );
    }

    fn answer(window: &HarvestWindow, response: &str) {
        match window.visible_dialog().and_downcast::<adw::AlertDialog>() {
            Some(dialog) => {
                dialog.force_close();
                let detail = glib::Quark::from_str(response);
                dialog.emit_by_name_with_details::<()>("response", detail, &[&response]);
            }
            None => eprintln!("harvest: no question to answer with {response}"),
        }
    }

    /// The window as it is drawn now, at the scale of its surface.
    fn render(window: &gtk::Window) -> Option<gdk::Texture> {
        let paintable = gtk::WidgetPaintable::new(Some(window));
        let snapshot = gtk::Snapshot::new();
        let scale = window
            .native()
            .and_then(|n| n.surface())
            .map_or(1.0, |s| s.scale());
        let (dx, dy) = window
            .native()
            .map_or((0.0, 0.0), |n| n.surface_transform());
        snapshot.scale(scale as f32, scale as f32);
        snapshot.translate(&gtk::graphene::Point::new(dx as f32, dy as f32));
        paintable.snapshot(&snapshot, window.width().into(), window.height().into());
        let node = snapshot.to_node()?;
        Some(window.native()?.renderer()?.render_texture(&node, None))
    }

    fn save_png(window: &gtk::Window, path: &str) {
        match render(window) {
            Some(t) => match t.save_to_png(path) {
                Ok(()) => eprintln!(
                    "harvest: screenshot saved to {path} ({}×{} px)",
                    t.width(),
                    t.height()
                ),
                Err(e) => eprintln!("harvest: cannot save screenshot: {e}"),
            },
            None => eprintln!("harvest: nothing to render"),
        }
    }

    /// `HARVEST_DEBUG_FILM=/path/film`: each frame the window paints is
    /// drawn again and its pixels added to that file as they are (BGRA,
    /// premultiplied, row by row), and the time of the frame on the clock
    /// of the frames, in microseconds, and its width and height to
    /// `/path/film.times`, a line each. Nothing is written while nothing
    /// changes. `build-aux/kadry-strony.sh` takes the frames of the steps
    /// of the website from it.
    pub(crate) fn film(window: &HarvestWindow) {
        use std::io::Write;
        let Some(path) = var("HARVEST_DEBUG_FILM") else {
            return;
        };
        let open = |path: &str| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
        };
        let (frames, times) = match (open(&path), open(&format!("{path}.times"))) {
            (Ok(frames), Ok(times)) => (frames, times),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("harvest: cannot film to {path}: {e}");
                return;
            }
        };
        let Some(clock) = window.frame_clock() else {
            eprintln!("harvest: no clock of the frames to film by");
            return;
        };
        let window: gtk::Window = window.clone().upcast();
        let pixels = std::cell::RefCell::new(Vec::new());
        clock.connect_after_paint(move |clock| {
            let Some(texture) = render(&window) else {
                return;
            };
            let (width, height) = (texture.width() as usize, texture.height() as usize);
            let mut pixels = pixels.borrow_mut();
            pixels.resize(width * height * 4, 0);
            texture.download(&mut pixels, width * 4);
            let line = format!("{} {width} {height}\n", clock.frame_time());
            if let Err(e) = (&frames)
                .write_all(&pixels)
                .and_then(|()| (&times).write_all(line.as_bytes()))
            {
                eprintln!("harvest: cannot film to {path}: {e}");
            }
        });
    }
}
