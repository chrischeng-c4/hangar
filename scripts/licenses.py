#!/usr/bin/env python3
"""Collects the licence texts that go with Rusterm.app (docs/bundled-rush.md).

    licenses.py OUT RUSTERM_DIR RUSTERM_METADATA RUSH_DIR RUSH_METADATA STANDARD_DIR

OUT is the Licenses folder in the app. The two metadata files are the output of
`cargo metadata` for Rusterm and for Rush. The script writes:

    rusterm-LICENSE, rush-LICENSE   the licences of the two programs
    <font>-OFL.txt                  the licences of the fonts in assets/fonts
    THIRD-PARTY.txt                 the texts of the crates that are linked in
    rush-THIRD_PARTY_NOTICES        rush's own list, when its tag has one

It stops with a message that names the crate when a crate has no licence text.
It never leaves a crate out without a word. Only a crate that is listed in
STANDARD_DIR/no-text-in-package.txt may go without a text of its own: it gets the
standard text of its SPDX licence (STANDARD_DIR/spdx/<id>.txt) with its authors, and
THIRD-PARTY.txt says so.

Data of others inside a crate is listed in STANDARD_DIR/embedded-data.txt.
"""
import hashlib
import json
import os
import re
import shutil
import sys

# Licence files of assets, like OFL.txt or Font-OFL.txt (not RobotoFlex-Regular.ttf).
ASSET_NAMES = re.compile(r"licen[cs]e|(^|[-_.])ofl([-_.]|$)", re.I)
NAMES = re.compile(r"^(licen[cs]e|copying|notice|unlicense)([-_. ].*)?$", re.I)


def fail(message):
    sys.exit("error: " + message)


def load(path):
    with open(path, encoding="utf-8") as f:
        text = f.read()
    return json.loads(text) if text.strip() else {}


def linked(meta, program):
    """The packages that the program links in: the normal dependencies of the root."""
    packages = {p["id"]: p for p in meta.get("packages", [])}
    resolve = meta.get("resolve") or {}
    root = resolve.get("root")
    nodes = {n["id"]: n for n in resolve.get("nodes", [])}
    if root is None:
        fail("the cargo metadata of %s has no root package, so its crates are not known" % program)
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
            if os.path.isfile(path) and ASSET_NAMES.search(name):
                found.append(path)
    return found


def repository(folder):
    """The folder of the git checkout that `folder` is in, at most four levels up, or None."""
    for _ in range(5):
        if os.path.exists(os.path.join(folder, ".git")):
            return folder
        folder = os.path.dirname(folder)
    return None


def embedded_data(packages, standard):
    """The licences of data inside the linked crates, as (label, text), and what is wrong."""
    listed = []
    with open(os.path.join(standard, "embedded-data.txt"), encoding="utf-8") as f:
        for line in f:
            if line.strip() and not line.startswith("#"):
                listed.append([part.strip() for part in line.split("|", 2)])
    known = {folder for _, folder, _ in listed}
    found, wrong, roots = [], [], set()
    for package in packages:
        root = repository(os.path.dirname(package["manifest_path"]))
        if root:
            roots.add(root)
        for crate, folder, what in listed:
            if crate != package["name"]:
                continue
            files = texts_in(os.path.join(root, "third-party", folder)) if root else []
            if files:
                label = "%s, in %s %s" % (what, crate, package["version"])
                found.append((label, "\n".join(read(f) for f in files)))
            else:
                wrong.append("%s (data in %s %s)" % (folder, crate, package["version"]))
    for root in sorted(roots):
        third = os.path.join(root, "third-party")
        for name in sorted(os.listdir(third)) if os.path.isdir(third) else []:
            path = os.path.join(third, name)
            # A crate there is in the metadata itself when it is linked in.
            if os.path.isdir(path) and name not in known and not os.path.exists(os.path.join(path, "Cargo.toml")):
                wrong.append("%s (not listed in licenses/embedded-data.txt)" % path)
    return found, wrong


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


PREFERENCE = ["MIT", "Zlib", "Apache-2.0", "CC0-1.0"]


def standard_text(package, standard):
    """The standard text of the licence of a crate that has none of its own, or None."""
    listed = set()
    with open(os.path.join(standard, "no-text-in-package.txt"), encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if line and not line.startswith("#"):
                listed.add(line)
    if package["name"] not in listed:
        return None
    ids = [i for i in re.split(r"\s+OR\s+|/|\s+AND\s+|[()]", package.get("license") or "") if i.strip()]
    ids = [i.strip() for i in ids]
    for wanted in PREFERENCE:
        path = os.path.join(standard, "spdx", wanted + ".txt")
        if wanted in ids and os.path.isfile(path):
            authors = [re.sub(r"\s*<[^>]*>", "", a) for a in package.get("authors") or []]
            who = ", ".join(authors) or "the authors of %s" % package["name"]
            with open(path, encoding="utf-8") as f:
                body = f.read().replace("{copyright}", who)
            note = ("(The package of this crate has no licence file. This is the standard text of %s, "
                    "with the authors named in its Cargo.toml%s.)\n\n" % (
                        wanted, ", repository " + package["repository"] if package.get("repository") else ""))
            return note + body
    return None


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read().strip("\n") + "\n"


def main():
    if len(sys.argv) != 7:
        fail("usage: licenses.py OUT RUSTERM_DIR RUSTERM_METADATA RUSH_DIR RUSH_METADATA STANDARD_DIR")
    out, rusterm_dir, rusterm_meta, rush_dir, rush_meta, standard = sys.argv[1:]
    os.makedirs(out, exist_ok=True)

    for name, folder in (("rusterm", rusterm_dir), ("rush", rush_dir)):
        source = os.path.join(folder, "LICENSE")
        if not os.path.isfile(source):
            fail("%s has no LICENSE file at %s" % (name, source))
        shutil.copyfile(source, os.path.join(out, name + "-LICENSE"))

    fonts = os.path.join(rusterm_dir, "assets", "fonts")
    if os.path.isdir(fonts):
        for name in sorted(os.listdir(fonts)):
            if ASSET_NAMES.search(name):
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
        packages = linked(load(meta_path), program)
        data, wrong = embedded_data(packages, standard)
        if wrong:
            fail("no licence text for data linked into %s: %s" % (program, "; ".join(wrong)))
        for label, body in data:
            names = groups.setdefault(body, [])
            if label not in names:
                names.append(label)
        for package in packages:
            files = licence_files(package)
            if not files and standard_text(package, standard):
                body = standard_text(package, standard)
                label = "%s %s" % (package["name"], package["version"])
                names = groups.setdefault(body, [])
                if label not in names:
                    names.append(label)
                continue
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
             ". Check its repository; if the text is there, list the crate in licenses/no-text-in-package.txt.")

    with open(os.path.join(out, "THIRD-PARTY.txt"), "w", encoding="utf-8") as f:
        f.write("Third-party software in this app.\n\n")
        for body, names in sorted(groups.items(), key=lambda kv: kv[1][0]):
            f.write("=" * 78 + "\n")
            f.write("\n".join(names) + "\n")
            f.write("=" * 78 + "\n\n")
            f.write(body + "\n")


main()
