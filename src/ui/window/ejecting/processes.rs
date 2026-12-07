// SPDX-License-Identifier: GPL-3.0-or-later

//! The processes that use a card, as a mount operation of GIO tells them: in
//! an array of GLib, which has no safe wrapper.

#![allow(
    unsafe_code,
    reason = "the processes of a mount operation have no safe wrapper"
)]

use gtk::glib;
use gtk::glib::translate::ToGlibPtr;

/// The numbers of the processes in an array of a signal.
pub(super) fn processes_of(value: &glib::Value) -> Vec<i32> {
    if value.type_().name() != "GArray" {
        return Vec::new();
    }
    // SAFETY: the value holds a GArray, as its type says, of GPid, which is
    // an int; it lives as long as the value.
    unsafe {
        let array = glib::gobject_ffi::g_value_get_boxed(value.to_glib_none().0)
            .cast::<glib::ffi::GArray>();
        if array.is_null() || (*array).len == 0 {
            return Vec::new();
        }
        std::slice::from_raw_parts((*array).data.cast::<i32>(), (*array).len as usize).to_vec()
    }
}

#[cfg(test)]
mod tests {
    use gtk::prelude::*;

    use super::*;

    /// The processes of the signal as the system gives them.
    #[test]
    fn the_processes_of_a_mount_operation_are_read() {
        let pids: [i32; 3] = [11, 22, 33];
        let mut value;
        // SAFETY: an array of three numbers, taken over by the value.
        unsafe {
            let array = glib::ffi::g_array_new(0, 0, 4);
            glib::ffi::g_array_append_vals(array, pids.as_ptr().cast(), 3);
            value =
                glib::Value::from_type(glib::translate::from_glib(glib::ffi::g_array_get_type()));
            glib::gobject_ffi::g_value_take_boxed(
                glib::translate::ToGlibPtrMut::to_glib_none_mut(&mut value).0,
                array.cast(),
            );
        }
        assert_eq!(processes_of(&value), pids);
        assert!(processes_of(&"not an array".to_value()).is_empty());
    }
}
