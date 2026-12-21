"""What a move changed: `compare.py <before> <after> [--starts log] [--resumed
ids] [--chains map]`. One line for each difference; exit 1 when there is one,
2 when an input cannot be used.

The two files are `workspaces.json` before and after. --starts is the log of the
stand-in for `claude` (JSON lines or a list), with the conversations each start
resumed and the processes that had it open then. --resumed lists the ids that
must have been resumed. --chains maps a saved id to the end of its chain."""

import argparse
import json
import sys

# What an absent key means. For every other key, absent is only null.
DEFAULTS = {
    "pinned": False, "features": {}, "tab_sort": "manual",
    "workspace_sort": "manual", "worktree_layout": "grouped", "filter": "",
    "inspector_open": False, "profile_index": 0, "auth_source": "native",
    "compact": False, "configured": False, "source": "native",
}

# Every field is compared. These may differ, each for its reason.
MAY_DIFFER = {
    "file": {"version": "the new app writes its own version of the file"},
    "tab": {
        "last_status": "state of the run, not of the tab",
        "task_summary": "state of the run, not of the tab",
        "resume_pending": "set by the resume after the move",
    },
}
# Compared by rules of their own, below.
FILE_PARTS = {"profile", "filter", "selected", "workspaces", "workspace_sort"}
TAB_PARTS = {"tab_id", "claude_session_id", "waiting_claude_session_id",
             "session_name", "former_name"}
DEFAULT_PROFILE = {"id": "default", "name": "Default", "configured": True}

differences = []


class Unusable(Exception):
    """An input that says nothing; this is no difference."""


def differ(*words):
    differences.append(" ".join(str(word) for word in words))


def fields(where, old, new, handled=()):
    for key in sorted(set(old) | set(new)):
        if key in handled:
            continue
        a, b = (item.get(key, DEFAULTS.get(key)) for item in (old, new))
        if a != b:
            differ(where, key, a, "->", b)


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
    fields(where, old, new, TAB_PARTS | set(MAY_DIFFER["tab"]))
    # A name of a claude that ended becomes the former name.
    names = [(t.get("session_name"), t.get("former_name")) for t in (old, new)]
    for key, name in zip(("session_name", "former_name"), names[0]):
        if name and name not in names[1]:
            differ(where, key, name, "->", new.get(key))
    for key, name in zip(("session_name", "former_name"), names[1]):
        if name and name not in names[0]:
            differ(where, key, "is new:", name)
    saved = old.get("claude_session_id")
    waiting = old.get("waiting_claude_session_id")
    now = new.get("claude_session_id")
    now_waiting = new.get("waiting_claude_session_id")

    def forms(ident):
        return {ident, chains.get(ident, ident)}

    for ident in (saved, waiting):
        if ident and not forms(ident) & {now, now_waiting}:
            differ(where, "lost the conversation", ident)
    known = {form for ident in (saved, waiting) if ident
             for form in forms(ident)}
    for key, ident in (("claude_session_id", now),
                       ("waiting_claude_session_id", now_waiting)):
        if ident and ident not in known:
            differ(where, key, "is new:", ident)


def unique(label, saved):
    seen = set()
    for desk in [saved] + saved.get("inactive", []):
        for workspace in desk["workspaces"]:
            for t in workspace["tabs"]:
                ident = t.get("tab_id")
                if ident in seen:
                    differ(label, "has a duplicate tab_id", ident)
                if ident:
                    seen.add(ident)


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
    active = {k: v for k, v in saved.items() if k in FILE_PARTS}
    every = [active] + saved.get("inactive", [])
    return named(every, lambda d: d.get("profile", DEFAULT_PROFILE)["name"])


def compare(before, after, chains):
    fields("file", before, after,
           FILE_PARTS | {"inactive"} | set(MAY_DIFFER["file"]))
    unique("before:", before)
    unique("after:", after)
    old_desks, new_desks = desks(before), desks(after)
    for key in sorted(set(old_desks) | set(new_desks)):
        where = f"profile {key[0]}:"
        old, new = old_desks.get(key), new_desks.get(key)
        if old is None or new is None:
            differ(where, "lost" if new is None else "added")
            continue
        fields(where, old, new, {"profile", "workspaces"})
        # A file without profiles is the Default profile.
        fields(f"{where} profile", old.get("profile", DEFAULT_PROFILE),
               new.get("profile", DEFAULT_PROFILE))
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
                fields(f"{where} {name[0]}", a[name], b[name], {"tabs"})
                tabs(f"{where} {name[0]}", a[name]["tabs"], b[name]["tabs"],
                     chains)


def resumes(starts, required, chains):
    seen = set()
    for start in starts:
        ident = start["resume"]
        if not ident:
            continue
        end = chains.get(ident, ident)
        if end in seen:
            differ("resumed twice:", ident)
        if start["open"]:
            differ("resumed while it was open:", ident, start["open"])
        seen.add(end)
    for ident in required:
        if chains.get(ident, ident) not in seen:
            differ("not resumed:", ident)


def read(path):
    with open(path) as file:
        text = file.read()
    if not text.strip():
        raise Unusable(f"{path} is empty")
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return [json.loads(line) for line in text.splitlines() if line.strip()]


def read_starts(path):
    starts = read(path)
    if isinstance(starts, dict):
        starts = [starts]
    if not starts or not all("resume" in s and "open" in s for s in starts):
        raise Unusable(f"{path} is no log of starts")
    return starts


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("before")
    parser.add_argument("after")
    for option in ("--starts", "--resumed", "--chains"):
        parser.add_argument(option)
    args = parser.parse_args()
    try:
        chains = read(args.chains) if args.chains else {}
        compare(read(args.before), read(args.after), chains)
        starts = read_starts(args.starts) if args.starts else []
        resumes(starts, read(args.resumed) if args.resumed else [], chains)
    except (Unusable, OSError, ValueError, KeyError, TypeError) as error:
        print(f"cannot compare: {error!r}", file=sys.stderr)
        return 2
    for line in differences:
        print(line)
    return 1 if differences else 0


sys.exit(main())
