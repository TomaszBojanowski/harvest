// SPDX-License-Identifier: GPL-3.0-or-later

//! How a test leaves out what this computer does not have (PLAN.md §8): a
//! library or a plugin the test needs and does not find is a failure under
//! `meson test`, which sets `HARVEST_TESTS_STRICT=1`; with plain
//! `cargo test` the test says so and passes.

/// Leaves the test out for something missing, or fails it under
/// `HARVEST_TESTS_STRICT=1`.
pub(crate) fn skip(test: &str, why: &str) {
    if std::env::var_os("HARVEST_TESTS_STRICT").is_some_and(|value| value == "1") {
        panic!("{test}: {why}; HARVEST_TESTS_STRICT=1 allows no skipped test");
    }
    eprintln!("{test} skipped: {why}");
}
