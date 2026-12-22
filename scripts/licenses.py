#!/usr/bin/env python3
"""Collects the licence texts that go with Rusterm.app (docs/bundled-rush.md).

    licenses.py OUT RUSTERM_DIR RUSTERM_METADATA RUSH_DIR RUSH_METADATA

OUT is the Licenses folder in the app. The two metadata files are the output of
`cargo metadata` for Rusterm and for Rush. The script writes:

    rusterm-LICENSE, rush-LICENSE   the licences of the two programs
    <font>-OFL.txt                  the licences of the fonts in assets/fonts
    THIRD-PARTY.txt                 the texts of the crates that are linked in
    rush-THIRD_PARTY_NOTICES        rush's own list, when its tag has one

It stops with a message that names the crate when a crate has no licence text.
It never leaves a crate out without a word.
"""
import hashlib
import json
import os
import re
import shutil
import sys

NAMES = re.compile(r"^(licen[cs]e|copying|notice|unlicense)([-_. ].*)?$", re.I)


def fail(message):
    sys.exit("error: " + message)


def load(path):
    with open(path, encoding="utf-8") as f:
        text = f.read()
    return json.loads(text) if text.strip() else {}


def linked(meta):
    """The packages that the program links in: the normal dependencies of the root."""
    packages = {p["id"]: p for p in meta.get("packages", [])}
    resolve = meta.get("resolve") or {}
    root = resolve.get("root")
    nodes = {n["id"]: n for n in resolve.get("nodes", [])}
    if root is None:
        return []
    seen, todo = set(), [root]
    while todo:
        current = todo.pop()
        for dep in nodes.get(current, {}).get("deps", []):
            kinds = dep.get("dep_kinds") or [{"kind": None}]
            if not any(k.get("kind") is None for k in kinds):
                continue
            if dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                todo.append(dep["pkg"])
    found = [packages[i] for i in seen if i in packages]
    return sorted(found, key=lambda p: (p["name"], p["version"]))


def texts_in(folder):
    """The licence files of one folder, and the licence files in its assets."""
    found = []
    if os.path.isdir(folder):
        for name in sorted(os.listdir(folder)):
            path = os.path.join(folder, name)
            if os.path.isfile(path) and NAMES.match(name):
                found.append(path)
    assets = os.path.join(folder, "assets")
    if os.path.isdir(assets):
        for name in sorted(os.listdir(assets)):
            path = os.path.join(assets, name)
            if os.path.isfile(path) and re.search(r"licen[cs]e|ofl", name, re.I):
                found.append(path)
    return found


def licence_files(package):
    """The licence texts of a package. A crate of a workspace in a git checkout
    has its text above its own folder, in the folder of the repository: look up
    to that folder, at most four levels."""
    here = os.path.dirname(package["manifest_path"])
    found = texts_in(here)
    if found:
        return found
    top, ups = here, 0
    while ups < 4 and not os.path.exists(os.path.join(top, ".git")):
        parent = os.path.dirname(top)
        if parent == top:
            return []
        top, ups = parent, ups + 1
    if not os.path.exists(os.path.join(top, ".git")):
        return []
    while top != here:
        here = os.path.dirname(here)
        found = texts_in(here)
        if found:
            return found
    return []


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read().strip("\n") + "\n"


def main():
    if len(sys.argv) != 6:
        fail("usage: licenses.py OUT RUSTERM_DIR RUSTERM_METADATA RUSH_DIR RUSH_METADATA")
    out, rusterm_dir, rusterm_meta, rush_dir, rush_meta = sys.argv[1:]
    os.makedirs(out, exist_ok=True)

    for name, folder in (("rusterm", rusterm_dir), ("rush", rush_dir)):
        source = os.path.join(folder, "LICENSE")
        if not os.path.isfile(source):
            fail("%s has no LICENSE file at %s" % (name, source))
        shutil.copyfile(source, os.path.join(out, name + "-LICENSE"))

    fonts = os.path.join(rusterm_dir, "assets", "fonts")
    if os.path.isdir(fonts):
        for name in sorted(os.listdir(fonts)):
            if re.search(r"licen[cs]e|ofl", name, re.I):
                shutil.copyfile(os.path.join(fonts, name), os.path.join(out, name))

    # Rush lists its own crates (THIRD_PARTY_NOTICES at the root of its tag, checked by its CI). That
    # file is taken as it is. A Rush without it (before 0.8.0) is walked like Rusterm.
    programs = [("rusterm", rusterm_meta)]
    notices = os.path.join(rush_dir, "THIRD_PARTY_NOTICES")
    if os.path.isfile(notices):
        shutil.copyfile(notices, os.path.join(out, "rush-THIRD_PARTY_NOTICES"))
    else:
        programs.append(("rush", rush_meta))

    groups = {}  # text -> [packages]
    missing = []
    for program, meta_path in programs:
        for package in linked(load(meta_path)):
            files = licence_files(package)
            if not files:
                missing.append("%s %s (%s, linked into %s)" % (
                    package["name"], package["version"], package.get("license") or "no SPDX", program))
                continue
            body = "\n".join(read(f) for f in files)
            label = "%s %s" % (package["name"], package["version"])
            names = groups.setdefault(body, [])
            if label not in names:
                names.append(label)
    if missing:
        fail("no licence text for: " + "; ".join(missing) +
             ". Add the text to the app by hand or drop the crate.")

    with open(os.path.join(out, "THIRD-PARTY.txt"), "w", encoding="utf-8") as f:
        f.write("Third-party software in this app.\n\n")
        for body, names in sorted(groups.items(), key=lambda kv: kv[1][0]):
            f.write("=" * 78 + "\n")
            f.write("\n".join(names) + "\n")
            f.write("=" * 78 + "\n\n")
            f.write(body + "\n")


main()
