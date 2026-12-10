// SPDX-License-Identifier: GPL-3.0-or-later

//! The work of a window that goes on in the background, on another thread
//! and then on the main loop, named while it lasts (debug builds): the tour
//! waits for it to be over before a step that would meet it half done.

use std::cell::RefCell;
use std::collections::BTreeMap;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::glib;

use super::HarvestWindow;

/// The work under way, by name, with how many of each.
#[derive(Default)]
pub(crate) struct Busy(RefCell<BTreeMap<&'static str, usize>>);

/// One piece of work under way: it is over once this is dropped, at the
/// end of the task that holds it, after what the task does on the main
/// loop.
pub(crate) struct Working {
    window: glib::WeakRef<HarvestWindow>,
    what: &'static str,
}

impl Drop for Working {
    fn drop(&mut self) {
        if let Some(window) = self.window.upgrade() {
            let mut work = window.imp().busy.0.borrow_mut();
            if let Some(n) = work.get_mut(self.what) {
                *n -= 1;
                if *n == 0 {
                    work.remove(self.what);
                }
            }
        }
    }
}

impl HarvestWindow {
    /// `what` goes on in the background until the value is dropped.
    pub(super) fn working(&self, what: &'static str) -> Working {
        *self.imp().busy.0.borrow_mut().entry(what).or_default() += 1;
        Working {
            window: self.downgrade(),
            what,
        }
    }

    /// What goes on in the background now; nothing once it is all over.
    pub(crate) fn background_work(&self) -> Vec<&'static str> {
        let imp = self.imp();
        let mut work: Vec<&'static str> = imp.busy.0.borrow().keys().copied().collect();
        if imp.rename_page.is_renaming() {
            work.push("renaming");
        }
        work
    }
}
