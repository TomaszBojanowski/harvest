// SPDX-License-Identifier: GPL-3.0-or-later

//! The preferences in the tour (D64): each of their pages with what can be
//! clicked on it, and each of their settings as it shows in the window.

use super::*;
use crate::ui::preferences::Preferences;

impl Tour {
    /// “Preferences” of the main menu opens them; what can be clicked on
    /// each page is known, and a setting changed shows at once.
    pub(super) async fn preferences(&self) {
        self.activate("win.preferences");
        let opened = until(2_000, || self.window.open_preferences().is_some()).await;
        self.check(opened, "win.preferences opens the preferences");
        let Some(dialog) = self.window.open_preferences() else {
            return;
        };
        pause(SETTLE).await;
        self.survey_in(
            dialog.upcast_ref(),
            "the preferences, General",
            &[
                Target::Close,
                Target::PreferencesSearch,
                Target::ChangeDestination,
                Target::SessionBreak,
            ],
        );
        self.general(&dialog).await;
        dialog.close();
        let closed = until(2_000, || self.window.visible_dialog().is_none()).await;
        self.check(closed, "the preferences close");
    }

    /// The destination as the sidebar shows it, and the break between
    /// sessions, which lists the shots again.
    async fn general(&self, dialog: &Preferences) {
        let inner = dialog.imp();
        let folder = self.imp().destination_item.title().unwrap_or_default();
        let told = until(5_000, || {
            let subtitle = inner.folder_row.subtitle().unwrap_or_default();
            subtitle.starts_with(folder.as_str()) && subtitle.contains(" · ")
        })
        .await;
        self.check(
            told,
            &format!(
                "the preferences tell the destination and its space: {:?}",
                inner.folder_row.subtitle()
            ),
        );
        if self.page() != "files" {
            return;
        }
        let sessions = || self.window.shown_list().map(|l| l.session_count());
        let selected = self.selected();
        let spin = &inner.session_break;
        let first = spin.value();
        spin.set_value(45.0);
        let more = until(2_000, || sessions() == Some(SESSIONS + 1)).await;
        pause(SETTLE).await;
        self.check(
            first == 90.0 && more && self.selected() == selected,
            &format!(
                "a shorter break makes more sessions and keeps the selection: {first} min, {:?} {}",
                sessions(),
                self.selected()
            ),
        );
        spin.set_value(90.0);
        let back = until(2_000, || {
            sessions() == Some(SESSIONS) && self.selected() == selected
        })
        .await;
        self.check(
            back,
            &format!("the break set back: {:?} {}", sessions(), self.selected()),
        );
    }
}

/// What `widget` of the preferences is.
pub(super) fn target(widget: &gtk::Widget, dialog: &Preferences) -> Option<Target> {
    let inner = dialog.imp();
    let session_break = inner.session_break.upcast_ref::<gtk::Widget>();
    if widget == session_break || widget.is_ancestor(session_break) {
        return Some(Target::SessionBreak);
    }
    if let Some(button) = widget.downcast_ref::<gtk::ToggleButton>()
        && button.icon_name().as_deref() == Some("edit-find-symbolic")
    {
        return Some(Target::PreferencesSearch);
    }
    let action = widget
        .dynamic_cast_ref::<gtk::Actionable>()
        .and_then(|a| a.action_name())?;
    match action.as_str() {
        "window.close" | "sheet.close" => Some(Target::Close),
        "win.choose-destination" => Some(Target::ChangeDestination),
        _ => None,
    }
}
