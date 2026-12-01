#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The crates of Cargo.lock as sources of the Flatpak, each with its sum, so
# that the build needs no network: build-aux/flatpak/cargo-sources.yml. Run
# it again when Cargo.lock changes.
#
# Usage: build-aux/flatpak/cargo-sources.py

import json
import pathlib
import tomllib

HERE = pathlib.Path(__file__).resolve().parent
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
CONFIG = """[source.vendored-sources]
directory = "cargo/vendor"

[source.crates-io]
replace-with = "vendored-sources"
"""


def main():
    lock = tomllib.loads((HERE / "../../Cargo.lock").read_text())
    sources = []
    for package in lock["package"]:
        if "source" not in package:
            continue  # the app
        if package["source"] != REGISTRY:
            raise SystemExit(f"{package['name']} is not from crates.io")
        name, version, sha256 = package["name"], package["version"], package["checksum"]
        dest = f"cargo/vendor/{name}-{version}"
        sources.append(
            {
                "type": "archive",
                "archive-type": "tar-gzip",
                "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
                "sha256": sha256,
                "dest": dest,
            }
        )
        sources.append(
            {
                "type": "inline",
                "contents": json.dumps({"package": sha256, "files": {}}),
                "dest": dest,
                "dest-filename": ".cargo-checksum.json",
            }
        )
    sources.append(
        {
            "type": "inline",
            "contents": CONFIG,
            "dest": "cargo",
            "dest-filename": "config.toml",
        }
    )
    head = "# SPDX-License-Identifier: GPL-3.0-or-later\n# Made by cargo-sources.py.\n"
    (HERE / "cargo-sources.yml").write_text(head + json.dumps(sources, indent=1) + "\n")
    print(f"{len(sources) // 2} crates")


if __name__ == "__main__":
    main()
