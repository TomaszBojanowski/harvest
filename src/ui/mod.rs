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
mod thumbnails;
mod tile;
mod upload_group;
mod window;

pub(crate) use window::HarvestWindow;

use gtk::prelude::*;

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
