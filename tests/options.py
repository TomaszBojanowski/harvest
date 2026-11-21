#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# No option without a use:
# - every key of the settings schema is read by the code;
# - every feature of Cargo.toml is used in a `cfg(feature = …)` or in a
#   meson.build;
# - every action the app installs (`win.…`, `app.…`) has an accelerator,
#   a menu item, a widget with its `action-name`, or is activated by the
#   code.
# Code under `#[cfg(test)]` does not count.
#
# Usage: options.py SOURCE_ROOT

import pathlib
import re
import sys
import tomllib

TEST_MODULE = re.compile(r"^#\[cfg\(test\)\]\s*\n\s*(?:pub )?mod tests", re.MULTILINE)
WINDOW_ACTION = re.compile(r"install_action(?:_async)?\(\s*\"(win\.[a-z-]+)\"")
APP_ACTION = re.compile(r"ActionEntry::builder\(\s*\"([a-z-]+)\"\s*\)")


def without_tests(text):
    match = TEST_MODULE.search(text)
    return text[: match.start()] if match else text


def main():
    root = pathlib.Path(sys.argv[1])
    code = "\n".join(without_tests(p.read_text()) for p in sorted((root / "src").rglob("*.rs")))
    ui = "\n".join(p.read_text() for p in sorted((root / "src").rglob("*.ui")))
    problems = []

    for schema in sorted((root / "data").glob("*.gschema.xml")):
        for key in re.findall(r"<key name=\"([^\"]+)\"", schema.read_text()):
            if f'"{key}"' not in code:
                problems.append(f"the settings key {key} is not read by the code")

    features = tomllib.loads((root / "Cargo.toml").read_text()).get("features", {})
    meson = "\n".join(p.read_text() for p in root.rglob("meson.build") if "build" not in p.parts[:-1])
    for feature in features:
        if f'feature = "{feature}"' not in code and f"'{feature}'" not in meson:
            problems.append(f"the Cargo feature {feature} is not used")

    window_actions = WINDOW_ACTION.findall(code)
    actions = set(window_actions) | {f"app.{a}" for a in APP_ACTION.findall(code)}
    for action in sorted(actions):
        # A window action is named once where it is installed; an action
        # of the application without its `app.` prefix.
        defined = window_actions.count(action)
        used_in_code = code.count(f'"{action}"') > defined
        used_in_ui = (
            f">{action}</attribute>" in ui
            or f">{action}</property>" in ui
        )
        if not used_in_code and not used_in_ui:
            problems.append(f"the action {action} has no accelerator, menu item or widget")

    for problem in problems:
        print(problem)
    if problems:
        return 1
    print("every settings key, feature and action is used")
    return 0


if __name__ == "__main__":
    sys.exit(main())
