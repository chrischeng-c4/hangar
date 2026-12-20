"""What a move changed: `compare.py <before> <after> [--starts log] [--resumed
ids] [--chains map]`. One line for each difference; exit 1 when there is one.

The two files are `workspaces.json` before and after. --starts is the log of the
stand-in for `claude` (JSON lines or a list), with the conversations each start
resumed and the processes that had it open then. --resumed lists the ids that
must have been resumed. --chains maps a saved id to the end of its chain."""

import argparse
import json
import sys

# A key that is absent means the same as these.
DEFAULTS = (None, False, "", {}, [], "manual", "grouped")
FILE = ["font_size", "features", "inspector_open", "profile_index"]
DESK = ["selected", "filter", "workspace_sort"]
WORKSPACE = ["folder", "selected", "pinned", "tab_sort", "features",
             "worktree_layout"]
TAB = ["folder", "pinned", "features", "auth_source"]

differences = []


def differ(*words):
    differences.append(" ".join(str(word) for word in words))


def value(item, key):
    found = item.get(key)
    return None if found in DEFAULTS else found


def fields(where, keys, old, new):
    for key in keys:
        if value(old, key) != value(new, key):
            differ(where, key, value(old, key), "->", value(new, key))


def named(items, name):
    """Items by their name, and by the count of that name before them."""
    found = {}
    for item in items:
        label, n = name(item), 1
        while (label, n) in found:
            n += 1
        found[(label, n)] = item
    return found


def order(where, old, new):
    both = set(old) & set(new)
    if [k for k in old if k in both] != [k for k in new if k in both]:
        differ(where, "order changed")


def tab(where, old, new, chains):
    fields(where, TAB, old, new)
    for key in ("session_name", "former_name"):
        # A name of a claude that ended becomes the former name.
        if old.get(key) and old[key] not in (new.get("session_name"),
                                             new.get("former_name")):
            differ(where, key, old[key], "->", new.get(key))
    ident = old.get("claude_session_id")
    kept = {new.get("claude_session_id"), new.get("waiting_claude_session_id")}
    if ident and ident not in kept and chains.get(ident, ident) not in kept:
        differ(where, "lost the conversation", ident)
    if not ident and new.get("claude_session_id"):
        differ(where, "got a conversation", new["claude_session_id"])


def tabs(where, old, new, chains):
    by_id = {t["tab_id"]: t for t in new if t.get("tab_id")}
    if all(t.get("tab_id") for t in old):
        ids = [t["tab_id"] for t in old]
        for ident in ids:
            if ident not in by_id:
                differ(where, "lost the tab", ident)
        for t in new:
            if t.get("tab_id") not in ids:
                differ(where, "has a new tab", t.get("tab_id"))
        order(where, ids, [t.get("tab_id") for t in new])
        pairs = [(i, t, by_id[i]) for i, t in zip(ids, old) if i in by_id]
    else:
        # Without an id of its own a tab is its place.
        if len(old) != len(new):
            differ(where, "has", len(old), "tabs ->", len(new))
        pairs = [(f"tab {n}", a, b)
                 for n, (a, b) in enumerate(zip(old, new), 1)]
    for label, a, b in pairs:
        tab(f"{where} {label}", a, b, chains)


def desks(saved):
    every = [saved] + saved.get("inactive", [])
    return named(every, lambda d: d.get("profile", {}).get("name", "Default"))


def compare(before, after, chains):
    fields("file", FILE, before, after)
    old_desks, new_desks = desks(before), desks(after)
    for key in sorted(set(old_desks) | set(new_desks)):
        where = f"profile {key[0]}:"
        old, new = old_desks.get(key), new_desks.get(key)
        if old is None or new is None:
            differ(where, "lost" if new is None else "added")
            continue
        fields(where, DESK, old, new)
        a = named(old["workspaces"], lambda w: w["name"])
        b = named(new["workspaces"], lambda w: w["name"])
        for name in a:
            if name not in b:
                differ(where, "lost the workspace", name[0])
        for name in b:
            if name not in a:
                differ(where, "has a new workspace", name[0])
        order(f"{where} workspaces", list(a), list(b))
        for name in a:
            if name in b:
                fields(f"{where} {name[0]}", WORKSPACE, a[name], b[name])
                tabs(f"{where} {name[0]}", a[name]["tabs"], b[name]["tabs"],
                     chains)


def resumes(starts, required, chains):
    seen = set()
    for start in starts:
        ident = start.get("resume")
        if not ident:
            continue
        end = chains.get(ident, ident)
        if end in seen:
            differ("resumed twice:", ident)
        if start.get("open"):
            differ("resumed while it was open:", ident, start["open"])
        seen.add(end)
    for ident in required:
        if chains.get(ident, ident) not in seen:
            differ("not resumed:", ident)


def read(path):
    with open(path) as file:
        text = file.read()
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return [json.loads(line) for line in text.splitlines() if line.strip()]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("before")
    parser.add_argument("after")
    for option in ("--starts", "--resumed", "--chains"):
        parser.add_argument(option)
    args = parser.parse_args()
    chains = read(args.chains) if args.chains else {}
    compare(read(args.before), read(args.after), chains)
    starts = read(args.starts) if args.starts else []
    if isinstance(starts, dict):
        starts = [starts]
    resumes(starts, read(args.resumed) if args.resumed else [], chains)
    for line in differences:
        print(line)
    return 1 if differences else 0


sys.exit(main())
