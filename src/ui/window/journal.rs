// SPDX-License-Identifier: GPL-3.0-or-later

//! The Log view (D50, docs/makiety/README.md, 07): the imports, the latest
//! first, under the month they started in, and the details of one in the
//! layout of the summary of an import (D45), with the button back and its
//! title in the header bar of the window. Over the list, only while the
//! photos on disk are looked through, how far that got (D49). The list is
//! read from the database when the view is shown and when an import ends.

use std::path::{Path, PathBuf};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};

use super::HarvestWindow;
use super::clock::clock_text;
use super::job::duration_text;
use crate::dates::LocalTime;
use crate::db::{ImportListing, ImportState};
use crate::import;
use crate::sources;
use crate::thumbs::ThumbKey;
use crate::ui::import_summary::{SummaryDetails, SummaryFacts};
use crate::ui::preview::Preview;
use crate::ui::thumbnails;

/// The name of the widget of a row of the list (debug builds look for it).
pub(super) const ROW_NAME: &str = "journal-row";

impl HarvestWindow {
    pub(super) fn setup_journal(&self) {
        let imp = self.imp();
        imp.journal_list.set_factory(Some(&row_factory()));
        imp.journal_list.set_header_factory(Some(&month_factory()));
        imp.journal_list.connect_activate(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |_, position| window.open_import_at(position)
        ));
        imp.journal_view.connect_visible_page_notify(glib::clone!(
            #[weak(rename_to = window)]
            self,
            move |view| {
                if view.visible_page_tag().as_deref() != Some("details") {
                    window.imp().journal_shown.replace(None);
                    window.show_journal();
                }
                window.update_content();
            }
        ));
        imp.view_stack
            .connect_visible_child_name_notify(glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |stack| {
                    if stack.visible_child_name().as_deref() == Some("log") {
                        window.show_journal();
                    }
                }
            ));
        self.action_set_enabled("win.journal-back", false);
        // A narrow window has no room for the time in the title.
        imp.selection_menu_button
            .connect_visible_notify(glib::clone!(
                #[weak(rename_to = window)]
                self,
                move |_| window.update_content()
            ));
        imp.journal_summary.set_in_log();
        self.show_journal();
    }

    /// Reads the imports again into the list, unless the details of one
    /// are shown; a list with nothing new stays as it is, where it was
    /// scrolled to.
    pub(super) fn show_journal(&self) {
        let imp = self.imp();
        if imp.journal_shown.borrow().is_some() {
            return;
        }
        let mut imports = self
            .with_database(|database| database.imports())
            .and_then(|r| {
                r.inspect_err(|e| glib::g_warning!("harvest", "cannot read the imports: {e}"))
                    .ok()
            })
            .unwrap_or_default();
        // One left running by a program that ended has stopped.
        if !self.import_is_running() {
            for import in &mut imports {
                if import.state == ImportState::Running {
                    import.state = ImportState::Interrupted;
                }
            }
        }
        if *imp.journal_imports.borrow() == imports {
            return;
        }
        imp.journal_imports.replace(imports.clone());
        imp.journal_stack
            .set_visible_child_name(if imports.is_empty() {
                "empty"
            } else {
                "imports"
            });
        let months = gio::ListStore::new::<gio::ListStore>();
        let mut current: Option<(String, gio::ListStore)> = None;
        for import in imports {
            let month = month_text(import.started_at);
            if current.as_ref().is_none_or(|(m, _)| *m != month) {
                if let Some((_, store)) = current.take() {
                    months.append(&store);
                }
                current = Some((month, gio::ListStore::new::<glib::BoxedAnyObject>()));
            }
            if let Some((_, store)) = &current {
                store.append(&glib::BoxedAnyObject::new(import));
            }
        }
        if let Some((_, store)) = current {
            months.append(&store);
        }
        let flat = gtk::FlattenListModel::new(Some(months));
        imp.journal_list
            .set_model(Some(&gtk::NoSelection::new(Some(flat))));
    }

    /// Shows the details of the import at `position` of the list.
    pub(super) fn open_import_at(&self, position: u32) {
        let imp = self.imp();
        let Some(import) = imp
            .journal_list
            .model()
            .and_then(|m| m.item(position))
            .and_downcast::<glib::BoxedAnyObject>()
            .map(|o| o.borrow::<ImportListing>().clone())
            // The one running shows its own screen on its source.
            .filter(|import| import.state != ImportState::Running)
        else {
            return;
        };
        let destination = PathBuf::from(&import.destination);
        let read = self.with_database(|database| {
            let files = database.files(import.id)?;
            let outcome = import::outcome_of(database, import.id, &destination)?;
            Ok::<_, crate::db::DbError>((files, outcome))
        });
        let (files, mut outcome) = match read {
            Some(Ok(read)) => read,
            Some(Err(e)) => {
                glib::g_warning!("harvest", "cannot read the import: {e}");
                return;
            }
            None => return,
        };
        outcome.interrupted = import.state == ImportState::Interrupted;
        // Copies moved since are no failure of the import.
        outcome.missing.clear();
        let size: u64 = files.iter().map(|f| f.size).sum();
        let details = SummaryDetails {
            source: import.source_label.clone(),
            destination: destination.clone(),
            shown_destination: sources::display_path(&destination, &glib::home_dir()),
            size: glib::format_size(size).to_string(),
            time: import
                .finished_at
                .map(|end| duration_text((end - import.started_at).max(0).cast_unsigned())),
        };
        imp.journal_summary.show_facts(&SummaryFacts {
            outcome,
            files,
            details,
            source: import.source_label.clone(),
            root: PathBuf::from(&import.source_path),
            destination,
            card: import.card,
        });
        // What a screen reader calls the page.
        if let Some(page) = imp.journal_view.find_page("details") {
            page.set_title(&details_title(&import, true));
        }
        imp.journal_shown.replace(Some(import));
        if imp.journal_view.visible_page_tag().as_deref() == Some("details") {
            self.update_content();
        } else {
            imp.journal_view.push_by_tag("details");
        }
    }

    /// “Back” in the header bar, and Escape, on the details of an import.
    pub(super) fn journal_back(&self) {
        let imp = self.imp();
        if imp.journal_view.visible_page_tag().as_deref() == Some("details") {
            imp.journal_view.pop();
        }
    }

    /// The title of the window on the Log view while it shows the details
    /// of an import.
    fn journal_title(&self) -> Option<String> {
        let imp = self.imp();
        let on_log = imp.view_stack.visible_child_name().as_deref() == Some("log");
        // Its own property: the bar around it is hidden on this view.
        let narrow = imp.selection_menu_button.get_visible();
        let shown = imp.journal_shown.borrow();
        shown
            .as_ref()
            .filter(|_| on_log)
            .map(|import| details_title(import, !narrow))
    }

    /// Shows “Back” with the details of an import, and gives the title the
    /// window has then.
    pub(super) fn update_journal_header(&self) -> Option<String> {
        let title = self.journal_title();
        self.imp().journal_back.set_visible(title.is_some());
        self.action_set_enabled("win.journal-back", title.is_some());
        title
    }

    /// The line over the list while the photos on disk are looked through.
    pub(super) fn show_browsing(&self) {
        let imp = self.imp();
        // Nothing to tell until some are known or found.
        let progress = imp.browsing_progress.get().filter(|(_, of)| *of > 0);
        imp.browsing_line.set_visible(progress.is_some());
        if let Some((done, estimate)) = progress {
            imp.browsing_label.set_label(&browsing_text(done, estimate));
        }
    }

    /// The titles of the rows of the list, and the import whose details are
    /// shown, by its title (debug builds, for the tour).
    #[cfg(debug_assertions)]
    pub(super) fn journal_rows(&self) -> (Vec<String>, Option<String>) {
        let imp = self.imp();
        let rows = imp
            .journal_list
            .model()
            .map(|model| {
                (0..model.n_items())
                    .filter_map(|i| model.item(i).and_downcast::<glib::BoxedAnyObject>())
                    .map(|o| title_text(&o.borrow::<ImportListing>()))
                    .collect()
            })
            .unwrap_or_default();
        (rows, self.journal_title())
    }
}

/// The local time of `unix` seconds, as a camera would note it.
fn local_time(unix: i64) -> Option<(glib::DateTime, LocalTime)> {
    let date = glib::DateTime::from_unix_local(unix).ok()?;
    let time = LocalTime {
        year: date.year(),
        month: u8::try_from(date.month()).ok()?,
        day: u8::try_from(date.day_of_month()).ok()?,
        hour: u8::try_from(date.hour()).ok()?,
        minute: u8::try_from(date.minute()).ok()?,
        second: u8::try_from(date.second()).ok()?,
        subsec: None,
    };
    Some((date, time))
}

/// “November 2026”: the header of the imports of a month.
fn month_text(unix: i64) -> String {
    // Translators: the month of the imports under it in the Log, in the
    // codes of g_date_time_format(): %OB is the name of the month on its
    // own, in Polish the nominative “listopad”.
    let format = gettext("%OB %Y");
    let text = local_time(unix)
        .and_then(|(date, _)| date.format(&format).ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// “LUMIX → ~/Pictures”, “Folder “photos” → ~/Pictures”.
fn title_text(import: &ImportListing) -> String {
    let source = if import.card {
        import.source_label.clone()
    } else {
        // Translators: a folder imported from, in the Log.
        gettext("Folder “{name}”").replace("{name}", &import.source_label)
    };
    let destination = sources::display_path(Path::new(&import.destination), &glib::home_dir());
    format!("{source} → {destination}")
}

/// “November 25, 14:02”, “307 of 310 files”, “16.1 GB”: the parts of the
/// subtitle of a row.
fn subtitle_parts(import: &ImportListing) -> Vec<String> {
    let when = local_time(import.started_at).map_or_else(String::new, |(date, time)| {
        // Translators: the day of an import in the Log, in the codes of
        // g_date_time_format(): in Polish “%-d %B”.
        let format = gettext("%B %-d");
        let day = date
            .format(&format)
            .map(|s| s.to_string())
            .unwrap_or_default();
        format!("{day}, {}", clock_text(&time))
    });
    let count = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
    let files = match import.state {
        ImportState::Interrupted => ngettext(
            "stopped: {done} of {n} file",
            "stopped: {done} of {n} files",
            count(import.files),
        ),
        ImportState::Running => ngettext(
            "importing: {done} of {n} file",
            "importing: {done} of {n} files",
            count(import.files),
        ),
        _ if import.copied < import.files => ngettext(
            "{done} of {n} file",
            "{done} of {n} files",
            count(import.files),
        ),
        _ => ngettext("{n} file", "{n} files", count(import.files)),
    }
    .replace("{done}", &import.copied.to_string())
    .replace("{n}", &import.files.to_string());
    let mut parts = vec![when, files];
    if !matches!(
        import.state,
        ImportState::Interrupted | ImportState::Running
    ) {
        parts.push(glib::format_size(import.size).to_string());
    }
    parts.retain(|p| !p.is_empty());
    parts
}

/// “3 files were not copied”, when some were not.
fn failed_text(import: &ImportListing) -> Option<String> {
    (import.failed > 0).then(|| {
        ngettext(
            "{n} file was not copied",
            "{n} files were not copied",
            u32::try_from(import.failed).unwrap_or(u32::MAX),
        )
        .replace("{n}", &import.failed.to_string())
    })
}

/// “LUMIX · November 25, 2026, 14:02”: the title of the details, in
/// a narrow window without the time.
fn details_title(import: &ImportListing, with_time: bool) -> String {
    let when = local_time(import.started_at).map_or_else(String::new, |(date, time)| {
        // Translators: the day of an import in the title of its details,
        // in the codes of g_date_time_format(): in Polish “%-d %B %Y”.
        let format = gettext("%B %-d, %Y");
        let day = date
            .format(&format)
            .map(|s| s.to_string())
            .unwrap_or_default();
        if with_time {
            format!("{day}, {}", clock_text(&time))
        } else {
            day
        }
    });
    format!("{} · {when}", import.source_label)
}

/// `12 400`: thousands apart by a narrow no-break space.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut text = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push('\u{202f}');
        }
        text.push(digit);
    }
    text
}

/// “Looking through the photos on disk: 12 400 of about 41 000”.
fn browsing_text(done: usize, estimate: usize) -> String {
    // Translators: over the Log while the photos and videos on the disk are
    // looked through, to know those imported before by other programs.
    gettext("Looking through the photos on disk: {done} of about {total}")
        .replace("{done}", &grouped(done))
        .replace("{total}", &grouped(estimate))
}

fn month_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(header) = item.downcast_ref::<gtk::ListHeader>() else {
            return;
        };
        let label = gtk::Label::new(None);
        label.add_css_class("heading");
        label.set_xalign(0.0);
        label.set_margin_top(18);
        label.set_margin_bottom(6);
        label.set_margin_start(12);
        header.set_child(Some(&label));
    });
    factory.connect_bind(|_, item| {
        let Some(header) = item.downcast_ref::<gtk::ListHeader>() else {
            return;
        };
        let (Some(object), Some(label)) = (
            header.item().and_downcast::<glib::BoxedAnyObject>(),
            header.child().and_downcast::<gtk::Label>(),
        ) else {
            return;
        };
        label.set_label(&month_text(object.borrow::<ImportListing>().started_at));
    });
    factory
}

/// A row: the thumbnail of a file of the import, where from and to, when,
/// its files and their size, what needs a look, and the arrow to the
/// details.
fn row_factory() -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let photo = Preview::default();
        photo.set_natural_width(48);
        photo.set_valign(gtk::Align::Center);
        let title = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        let failed = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["warning"])
            .build();
        let warning = gtk::Image::from_icon_name("dialog-warning-symbolic");
        warning.add_css_class("warning");
        let attention = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        attention.append(&warning);
        attention.append(&failed);
        let subtitle = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes(["dimmed"])
            .build();
        let names = gtk::Box::new(gtk::Orientation::Vertical, 2);
        names.append(&title);
        names.append(&subtitle);
        // What needs a look is at the end of the row, or under the subtitle
        // when both do not fit.
        let texts = adw::WrapBox::new();
        texts.set_hexpand(true);
        texts.set_valign(gtk::Align::Center);
        texts.set_child_spacing(12);
        texts.set_line_spacing(2);
        texts.set_justify(adw::JustifyMode::Spread);
        texts.set_justify_last_line(true);
        texts.append(&names);
        texts.append(&attention);
        // A grid: in a box the thumbnail, 3:2 at its width, and the wrapping
        // subtitle make GTK measure the row higher at its least than at its
        // natural size.
        let arrow = gtk::Image::from_icon_name("go-next-symbolic");
        arrow.add_css_class("dimmed");
        let row = gtk::Grid::new();
        row.set_column_spacing(12);
        row.set_widget_name(ROW_NAME);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        row.set_margin_start(6);
        row.set_margin_end(6);
        row.attach(&photo, 0, 0, 1, 1);
        row.attach(&texts, 1, 0, 1, 1);
        row.attach(&arrow, 2, 0, 1, 1);
        // The row says it all to a screen reader.
        for part in [
            photo.upcast_ref::<gtk::Widget>(),
            texts.upcast_ref(),
            arrow.upcast_ref(),
        ] {
            part.set_accessible_role(gtk::AccessibleRole::Presentation);
        }
        item.set_child(Some(&row));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let (Some(object), Some(row)) = (
            item.item().and_downcast::<glib::BoxedAnyObject>(),
            item.child(),
        ) else {
            return;
        };
        let import = object.borrow::<ImportListing>();
        let Some(photo) = row.first_child().and_downcast::<Preview>() else {
            return;
        };
        let Some(texts) = photo.next_sibling() else {
            return;
        };
        let title = texts
            .first_child()
            .and_then(|names| names.first_child())
            .and_downcast::<gtk::Label>();
        let subtitle = title
            .as_ref()
            .and_then(|t| t.next_sibling())
            .and_downcast::<gtk::Label>();
        let Some(attention) = texts.last_child() else {
            return;
        };
        let (title_text, parts, failed) = (
            title_text(&import),
            subtitle_parts(&import),
            failed_text(&import),
        );
        if let Some(label) = title {
            label.set_label(&title_text);
        }
        if let Some(label) = subtitle {
            // A line does not start with the dot.
            label.set_label(&parts.join("\u{a0}· "));
        }
        attention.set_visible(failed.is_some());
        if let Some(label) = attention.last_child().and_downcast::<gtk::Label>() {
            label.set_label(failed.as_deref().unwrap_or_default());
        }
        let mut spoken = format!("{title_text}, {}", parts.join(", "));
        if let Some(failed) = &failed {
            spoken.push_str(", ");
            spoken.push_str(failed);
        }
        item.set_accessible_label(&spoken);
        item.set_activatable(import.state != ImportState::Running);
        match &import.photo {
            Some(file) => {
                let key = ThumbKey {
                    path: Path::new(&import.source_path).join(&file.source_path),
                    size: file.size,
                    mtime_ns: i128::from(file.mtime_ns),
                };
                let name = file
                    .source_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&file.source_path);
                photo.show(
                    &thumbnails::cache_root(),
                    key,
                    Path::new(&import.destination).join(&file.target_path),
                    name,
                );
            }
            None => photo.clear(),
        }
    });
    // A row used again does not show the photo of another import meanwhile.
    factory.connect_unbind(|_, item| {
        if let Some(photo) = item
            .downcast_ref::<gtk::ListItem>()
            .and_then(|item| item.child()?.first_child())
            .and_downcast::<Preview>()
        {
            photo.clear();
        }
    });
    factory
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(state: ImportState, files: u64, copied: u64, failed: u64) -> ImportListing {
        ImportListing {
            id: 1,
            started_at: 1_790_000_000,
            finished_at: None,
            card: true,
            source_label: "LUMIX".to_owned(),
            source_path: "/run/media/u/LUMIX".to_owned(),
            destination: "/mnt/photos".to_owned(),
            state,
            files,
            copied,
            failed,
            size: 16_100_000_000,
            photo: None,
        }
    }

    /// The files of an import as its row tells them, after its day.
    #[test]
    fn a_row_tells_the_files_of_its_import_and_those_not_copied() {
        let row = |state, files, copied, failed| {
            let import = listing(state, files, copied, failed);
            (
                subtitle_parts(&import)[1..].join(" · "),
                failed_text(&import),
            )
        };
        let size = "16.1\u{a0}GB";
        assert_eq!(
            row(ImportState::Finished, 96, 96, 0),
            (format!("96 files · {size}"), None)
        );
        assert_eq!(
            row(ImportState::Finished, 310, 307, 3),
            (
                format!("307 of 310 files · {size}"),
                Some("3 files were not copied".to_owned())
            )
        );
        assert_eq!(
            row(ImportState::Interrupted, 212, 140, 0),
            ("stopped: 140 of 212 files".to_owned(), None)
        );
    }

    #[test]
    fn a_folder_is_told_from_a_card_in_the_title_of_a_row() {
        let card = listing(ImportState::Finished, 1, 1, 0);
        assert_eq!(title_text(&card), "LUMIX → /mnt/photos");
        let folder = ImportListing {
            card: false,
            source_label: "holidays".to_owned(),
            ..card
        };
        assert_eq!(title_text(&folder), "Folder “holidays” → /mnt/photos");
    }

    #[test]
    fn the_photos_looked_through_are_counted_with_thousands_apart() {
        assert_eq!(
            [0, 999, 1850, 41_000, 1_234_567].map(grouped),
            [
                "0",
                "999",
                "1\u{202f}850",
                "41\u{202f}000",
                "1\u{202f}234\u{202f}567"
            ]
        );
    }
}
