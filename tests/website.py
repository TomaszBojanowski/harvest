#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Nothing of the website is left over: each class that website/style.css
# styles is in a class attribute of one of its two pages, and each file of
# website/ is named by a page (src, srcset, href), by url() of the style or
# by README.md. The screenshots of each release stay, whatever uses them
# (the metainfo of that release names them), as do CNAME, which GitHub
# Pages reads, robots.txt and sitemap.xml, which search engines read, and
# the licence next to a file of others.
#
# Usage: website.py SOURCE_ROOT

import pathlib
import re
import sys

KEPT = ["CNAME", "robots.txt", "sitemap.xml", "screenshots/", ".license"]


def main():
    root = pathlib.Path(sys.argv[1])
    site = root / "website"
    pages = [site / "index.html", site / "pl" / "index.html"]
    html = "\n".join(p.read_text(encoding="utf-8") for p in pages)
    style = (site / "style.css").read_text(encoding="utf-8")
    readme = (root / "README.md").read_text(encoding="utf-8")
    used = set()
    for attribute in re.findall(r'\bclass="([^"]*)"', html):
        used.update(attribute.split())
    # Comments name classes too.
    rules = re.sub(r"/\*.*?\*/", "", style, flags=re.DOTALL)
    rules = re.sub(r"\{[^{}]*\}", "{}", rules)
    styled = set(re.findall(r"\.([a-zA-Z][\w-]*)", rules))
    problems = [f"style.css: .{name} is in no page" for name in sorted(styled - used)]
    named = html + style + readme
    for path in sorted(site.rglob("*")):
        relative = path.relative_to(site).as_posix()
        if path.is_dir() or any(k in relative for k in KEPT) or path in pages:
            continue
        if path.name == "style.css":
            continue
        if not re.search(r"(?<![\w-])" + re.escape(path.name) + r"(?![\w-])", named):
            problems.append(f"website/{relative} is named by no page, style or README")
    for problem in problems:
        print(problem)
    if problems or not styled:
        return 1
    print(f"each of the {len(styled)} classes of the style is in a page, and each file is used")
    return 0


if __name__ == "__main__":
    sys.exit(main())
