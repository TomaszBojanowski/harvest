// SPDX-License-Identifier: GPL-3.0-or-later

//! Compiles the interface files and the icon into a GResource bundle that
//! the binary includes, so that `cargo build` alone gives a working program,
//! and links gexiv2. Its API changed incompatibly in 0.15 (errors through
//! GError), so only the 0.16 series is accepted.

fn main() {
    if let Err(e) = pkg_config::Config::new()
        .range_version("0.16".."0.17")
        .probe("gexiv2-0.16")
    {
        panic!(
            "gexiv2 0.16 not found through pkg-config ({e}); on Fedora: dnf install libgexiv2-devel"
        );
    }
    glib_build_tools::compile_resources(
        &["src", "data"],
        "src/harvest.gresource.xml",
        "harvest.gresource",
    );
}
