#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# No option without a use:
# - every key of the settings schema is read by the code;
# - every action the app installs (`win.…`, `app.…`) has an accelerator,
#   a menu item, a widget with its `action-name`, or is activated by the
#   code.
# Code under `#[cfg(test)]` does not count.
#
# Usage: options.py SOURCE_ROOT

import pathlib
import re
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from rust_code import program  # noqa: E402

WINDOW_ACTION = re.compile(r"install_action(?:_async)?\(\s*\"(win\.[a-z-]+)\"")
APP_ACTION = re.compile(r"ActionEntry::builder\(\s*\"([a-z-]+)\"\s*\)")


def main():
    root = pathlib.Path(sys.argv[1])
    texts, _, ui = program(root)
    code = "\n".join(texts.values())
    problems = []

    for schema in sorted((root / "data").glob("*.gschema.xml")):
        for key in re.findall(r"<key name=\"([^\"]+)\"", schema.read_text()):
            if f'"{key}"' not in code:
                problems.append(f"the settings key {key} is not read by the code")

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
    print("every settings key and action is used")
    return 0


if __name__ == "__main__":
    sys.exit(main())
