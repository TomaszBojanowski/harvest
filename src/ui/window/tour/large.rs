// SPDX-License-Identifier: GPL-3.0-or-later

//! A shot large (D83), in the tour with the test card: Enter and a double
//! click open it, the arrows go through the shots, Space and the check box
//! toggle the one shown, Escape comes back to its tile. A file that cannot
//! be shown says so, and the dialog goes with the source.

use gtk::gdk::{Key, ModifierType};

use super::*;
use crate::ui::large_preview::Shown;

impl Tour {
    /// The name of the file shown large, the page, and whether its picture
    /// is there.
    pub(super) fn seen_large(&self) -> Option<(String, Option<String>, bool)> {
        let dialog = self.window.large_preview()?;
        let (page, width, height) = dialog.page();
        Some((dialog.title().to_string(), page, width > 0 && height > 0))
    }

    /// The shot `n` is shown large, with its picture.
    async fn is_large(&self, what: &str, n: usize) {
        let name = self.window.shown_list().and_then(|list| {
            let path = &list.shots().get(n)?.main.path;
            Some(path.file_name()?.to_string_lossy().into_owned())
        });
        self.expect(
            what,
            || self.seen_large(),
            |seen| {
                seen.as_ref().is_some_and(|(title, page, picture)| {
                    Some(title) == name.as_ref() && page.as_deref() == Some("picture") && *picture
                })
            },
        )
        .await;
    }

    fn large_key(&self, key: Key) {
        self.check(
            self.window.large_key(key),
            &format!("{key:?} acts on the photo shown large"),
        );
    }

    pub(super) async fn large(&self) {
        self.activate("win.select-all");
        let before = self.selected();
        self.window.focus_shot(0);
        self.expect(
            "the first tile has the focus for the large preview",
            || self.window.focused_shot(),
            |f| *f == Some(0),
        )
        .await;
        self.key(Key::Return, ModifierType::empty());
        self.is_large("Enter shows the shot large", 0).await;
        let Some(dialog) = self.window.large_preview() else {
            return;
        };
        self.expect(
            "the dialog has its place in the window",
            || (dialog.is_mapped(), dialog.width(), self.window.width()),
            |(mapped, width, window)| *mapped && *width > 0 && width <= window,
        )
        .await;
        self.survey_in(dialog.upcast_ref(), "the shot shown large", || {
            vec![Target::LargeCheck, Target::Close]
        })
        .await;
        self.large_key(Key::Left);
        self.is_large("Left of the first shot stays at it", 0).await;
        // The video too, and the last one.
        for n in 1..SHOTS {
            self.large_key(Key::Right);
            self.is_large(&format!("Right shows shot {n} large"), n)
                .await;
        }
        self.large_key(Key::Right);
        self.is_large("Right of the last shot stays at it", SHOTS - 1)
            .await;
        // All but the last one are selected after it, by Space and back by
        // the check box.
        let last = format!("{}.", &before[..SHOTS - 1]);
        let button = find_all::<gtk::CheckButton>(dialog.upcast_ref())
            .first()
            .cloned();
        let check = || button.as_ref().is_some_and(gtk::CheckButton::is_active);
        self.large_key(Key::space);
        self.expect(
            "Space clears the shot shown large, on its tile too",
            || (self.selected(), check()),
            |(selected, check)| *selected == last && !check,
        )
        .await;
        // Clicked only once it can be, as a person would; what it did at
        // once is told too, when the selection is not as it should be.
        self.expect(
            "the check box can be clicked",
            || button.as_ref().map(|b| (b.is_mapped(), b.is_sensitive())),
            |seen| *seen == Some((true, true)),
        )
        .await;
        let at_once = button.as_ref().map(|b| {
            b.activate();
            (self.selected(), b.is_active())
        });
        self.expect(
            "the check box selects it again",
            || (self.selected(), check(), at_once.clone()),
            |(selected, check, _)| *selected == before && *check,
        )
        .await;
        // A file that went away meanwhile.
        dialog.show(Shown {
            key: crate::thumbs::ThumbKey {
                path: "/nonexistent/P1.JPG".into(),
                size: 1,
                mtime_ns: 0,
            },
            name: "P1.JPG".to_owned(),
            detail: String::new(),
            accessible: "P1.JPG".to_owned(),
            selected: false,
        });
        self.expect(
            "a file that cannot be shown says so",
            || self.seen_large().map(|(title, page, _)| (title, page)),
            |seen| *seen == Some(("P1.JPG".to_owned(), Some("none".to_owned()))),
        )
        .await;
        self.window.large_over(&dialog, SHOTS - 1);
        self.is_large("the shot is shown again", SHOTS - 1).await;
        dialog.close();
        self.expect(
            "closed, the tile of the shot shown last has the focus",
            || {
                (
                    self.window.large_preview().is_none(),
                    self.window.focused_shot(),
                )
            },
            |(closed, focus)| *closed && *focus == Some(SHOTS - 1),
        )
        .await;
        self.double_click().await;
        self.large_goes_with_its_source().await;
        self.activate("win.select-all");
    }

    /// The two clicks of a double click leave the selection as it was.
    async fn double_click(&self) {
        let before = self.selected();
        self.click_tile(1).await;
        self.click_tile(1).await;
        if let Some((x, y)) = self.tile_point(1) {
            self.window.double_click(x, y);
        }
        self.is_large("a double click shows the shot large", 1)
            .await;
        self.check(
            self.selected() == before,
            &format!(
                "a double click leaves the selection: {before} {}",
                self.selected()
            ),
        );
    }

    /// Another source shown takes the dialog of this one away.
    async fn large_goes_with_its_source(&self) {
        let shown = self.title();
        let others = [self.card.clone(), self.listed_folder()];
        let other = others.into_iter().flatten().find(|name| *name != shown);
        let path = |name: &str| {
            (self.imp().sources.borrow().iter())
                .find(|entry| entry.source.name == name)
                .map(|entry| entry.source.path.clone())
        };
        let (Some(other), Some(back)) = (other.and_then(|name| path(&name)), path(&shown)) else {
            if let Some(dialog) = self.window.large_preview() {
                dialog.close();
            }
            return;
        };
        self.window.show_source_at(&other);
        self.expect(
            "the dialog goes with its source",
            || (self.window.large_preview().is_none(), self.page()),
            |(gone, page)| *gone && page == "files",
        )
        .await;
        self.window.show_source_at(&back);
        until(WAIT, || self.title() == shown && self.page() == "files").await;

        next_frame(&self.window).await;
    }
}
