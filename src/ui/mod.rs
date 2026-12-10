// SPDX-License-Identifier: GPL-3.0-or-later

mod gate_card;
mod immich_text;
mod import_panel;
mod import_progress;
mod import_summary;
mod path_preview;
mod preferences;
mod preview;
mod rename_page;
mod smooth_bar;
mod thumbnails;
mod tile;
mod upload_group;
mod window;

pub(crate) use window::HarvestWindow;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::glib;

/// A row of a file with how it went: its name, what happened, more of it in
/// a tooltip and for a screen reader, and an icon of `class`, which a
/// screen reader passes over.
pub(crate) fn marked_row(
    title: &str,
    subtitle: &str,
    detail: Option<&str>,
    icon: &str,
    class: &str,
) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(glib::markup_escape_text(title).as_str())
        .subtitle(glib::markup_escape_text(subtitle).as_str())
        .build();
    if let Some(detail) = detail {
        row.set_tooltip_text(Some(detail));
        row.upcast_ref::<gtk::Widget>()
            .update_property(&[gtk::accessible::Property::Description(detail)]);
    }
    let image = gtk::Image::from_icon_name(icon);
    image.add_css_class(class);
    image.set_accessible_role(gtk::AccessibleRole::Presentation);
    row.add_prefix(&image);
    row
}

/// How long an import takes: “40 s”, “2 min”, “2 min 5 s”, then hours and
/// minutes, “1 h 5 min”.
pub(crate) fn time_text(seconds: u64) -> String {
    if seconds < 60 {
        // Translators: how long an import takes.
        gettext("{seconds} s").replace("{seconds}", &seconds.to_string())
    } else if seconds < 3600 && seconds.is_multiple_of(60) {
        // Translators: how long an import takes, in minutes.
        gettext("{minutes} min").replace("{minutes}", &(seconds / 60).to_string())
    } else if seconds < 3600 {
        // Translators: how long an import takes.
        gettext("{minutes} min {seconds} s")
            .replace("{minutes}", &(seconds / 60).to_string())
            .replace("{seconds}", &(seconds % 60).to_string())
    } else {
        // Translators: how long an import takes, in hours and minutes.
        gettext("{hours} h {minutes} min")
            .replace("{hours}", &(seconds / 3600).to_string())
            .replace("{minutes}", &(seconds % 3600 / 60).to_string())
    }
}

/// `n` as the number by which `ngettext` picks a plural form; one past
/// `u32::MAX` takes the form of the largest.
pub(crate) fn count(n: impl TryInto<u32>) -> u32 {
    n.try_into().unwrap_or(u32::MAX)
}

/// Once `panel`, just opened in a bottom sheet, is on screen, the keyboard
/// focus goes to its first widget, unless it is in it already: Escape
/// closes the sheet only from there, and Tab goes through the panel, not
/// through what is under it.
pub(crate) fn focus_sheet_panel(panel: &gtk::Widget) {
    let target = panel.clone();
    thumbnails::after_next_frame(panel, move || {
        let focus = target.root().and_then(|root| root.focus());
        if !target.is_mapped() || focus.is_some_and(|f| f.is_ancestor(&target)) {
            return;
        }
        if !target.child_focus(gtk::DirectionType::TabForward) {
            forget_focus(&target);
            target.child_focus(gtk::DirectionType::TabForward);
        }
    });
}

/// Forgets which child had the focus last, in `widget` and all under it:
/// GTK moves the focus first to that child, and to nothing when it is
/// hidden since.
pub(crate) fn forget_focus(widget: &gtk::Widget) {
    widget.set_focus_child(None::<&gtk::Widget>);
    let mut child = widget.first_child();
    while let Some(c) = child {
        forget_focus(&c);
        child = c.next_sibling();
    }
}
