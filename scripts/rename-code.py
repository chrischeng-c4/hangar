#!/usr/bin/env python3
"""Rename 8: the names inside the code (docs/rename.md, section 7).

    scripts/rename-code.py [--no-fmt] [folder]

Changes identifiers, words in comments, the package and tests/hangar_ui.rs.
No value changes: strings, the program name, paths, variables and fields that
are written to a file stay until Rename 9. Everything is computed before the
first file is written. Python 3.9 or newer, no other packages.
"""
import argparse
import re
import subprocess
import sys
from pathlib import Path

WORDS = (("hangar", "rusterm"), ("Hangar", "Rusterm"), ("HANGAR", "RUSTERM"))
BASE = {"hangar", "Hangar", "HANGAR", "hangard"}
# In these files the old name means the old installation.
OLD_FILE = re.compile(r"(src|tests)/(old|move)_[a-z_]+\.rs")

TOKEN = re.compile(
    r"""(?P<line>//[^\n]*(?:\n[ \t]*//[^\n]*)*)
      | (?P<block>/\*)
      | (?P<raw>\b(?:br|cr|r)(?P<hash>\#*)")
      | (?P<string>(?:\b[bc])?"(?:[^"\\]|\\.)*")
      | (?P<char>(?:\bb)?'(?:[^'\\\n]|\\(?:x[0-9a-fA-F]{2}|u\{[^}]*\}|.))')
      | (?P<lifetime>'[A-Za-z_]\w*)
      | (?P<ident>(?:\br\#)?[A-Za-z_]\w*)
      | (?P<other>.)""",
    re.S | re.X,
)
KINDS = ("line", "string", "char", "lifetime", "ident", "other")
# A piece of a comment without blanks, quotes and brackets around it.
WORD = re.compile(r"[^\s`\"'(),;\[\]]+")
VERSION_AFTER = re.compile(r"\s+(?:of\s+)?v?\d+\.\d")
OLDER = re.compile(r"\b(?:old|older|previous|earlier)\s+(?://[/!]?\s+)?[\[`]*$", re.I)
# An empty line of a comment. A quote that is open there does not go on.
PARAGRAPH = re.compile(r"\n[ \t]*//[/!]?[ \t]*(?=\n)")
CODE_NAME = re.compile(r"&?(?:mut )?\w+(?:::\w+)*(?:\(\))?")


class Refused(Exception):
    pass


def renamed(name):
    for old, new in WORDS:
        name = name.replace(old, new)
    return name


def has_old(name):
    return renamed(name) != name


def tokens(text):
    """(kind, text) for each token; joined they are `text` again."""
    found, at = [], 0
    while at < len(text):
        match = TOKEN.match(text, at)
        end = match.end()
        if match.group("block"):
            kind, depth = "comment", 1
            while depth:
                mark = re.compile(r"/\*|\*/").search(text, end)
                if not mark:
                    raise Refused("a comment has no end")
                depth += 1 if mark.group() == "/*" else -1
                end = mark.end()
        elif match.group("raw"):
            kind, close = "string", '"' + match.group("hash")
            end = text.index(close, end) + len(close)
        else:
            kind = next(k for k in KINDS if match.group(k) is not None)
            kind = "comment" if kind == "line" else kind
        found.append((kind, text[at:end]))
        at = end
    return found


def code_of(found):
    """The positions of the tokens that are neither blank nor a comment."""
    return [i for i, (kind, text) in enumerate(found) if kind != "comment" and not text.isspace()]


def type_names(found):
    """The old names of fields and variants: (position, name, is it written)."""
    at = code_of(found)
    texts = [found[i][1] for i in at]
    result = []
    for i, text in enumerate(texts):
        if text not in ("struct", "enum") or found[at[i]][0] != "ident":
            continue
        # The attributes before it: back over `pub` and each whole `#[…]`.
        head, j = [], i - 1
        while j >= 0:
            if texts[j] == "]":
                end, depth = j, 0
                while j >= 0:
                    depth += (texts[j] == "]") - (texts[j] == "[")
                    if not depth:
                        break
                    j -= 1
                if texts[j - 1] != "#":
                    break
                head += texts[j:end]
                j -= 2
            elif texts[j] in ("pub", "(", ")", "crate", "super", "self", "in", ":"):
                j -= 1
            else:
                break
        written = "derive" in head and bool({"Serialize", "Deserialize"} & set(head))
        # The body starts at the first bracket that is not in the generics.
        j, angle, square, where = i + 1, 0, 0, False
        while j < len(texts):
            where |= texts[j] == "where"
            square += (texts[j] == "[") - (texts[j] == "]")
            if texts[j] == "<":
                angle += 1
            elif texts[j] == ">" and texts[j - 1] != "-":
                angle -= 1
            elif not angle and not square and (texts[j] in "{;" or (texts[j] == "(" and not where)):
                break
            j += 1
        depth = 0
        while j < len(texts):
            depth += texts[j] in ("{", "(", "[")
            depth -= texts[j] in ("}", ")", "]")
            if not depth:
                break
            before, after = texts[j - 1], texts[j + 1 : j + 3]
            first = before in ("{", ",", "]", ")", "pub", "(")
            field = after[:1] == [":"] and after != [":", ":"]
            variant = after[:1] and after[0] in (",", "}", "=", "{", "(")
            if found[at[j]][0] == "ident" and has_old(texts[j]) and first and (field or variant):
                result.append((at[j], texts[j], written))
            j += 1
    return result


def old_file_names(found):
    """The names that change in a file of the old installation, by position."""
    code = code_of(found)
    texts = [found[i][1] for i in code]
    # A variable of the type `Hangar` is the window of this app.
    window = any(
        texts[i] == "hangar"
        and re.match(r":(&('\w+)?(mut)?)?(\w+::)*Hangar\b", "".join(texts[i + 1 : i + 14]))
        for i in range(len(code))
    )
    change = set()
    for i, at in enumerate(code):
        path = texts[i] == "hangar" and texts[i + 1 : i + 3] == [":", ":"]
        if path or texts[i] == "Hangar" or (window and texts[i] == "hangar"):
            change.add(at)
    return change, window


def inside(before, after, mark):
    """Whether a place in a comment is between two of `mark`."""
    before, after = PARAGRAPH.split(before)[-1], PARAGRAPH.split(after)[0]
    if (before.count(mark) + after.count(mark)) % 2:
        # One of them has no partner: only the line counts.
        before = before.rsplit("\n", 1)[-1]
    return before.count(mark) % 2 == 1


def comment(text, names, values):
    def name(piece):
        """A name or a path of the code, like `&crate::Hangar` or `f()`."""
        parts = re.split(r"(\W+)", piece)
        for i, part in enumerate(parts):
            crate = part == "hangar" and i + 1 < len(parts) and parts[i + 1].startswith("::")
            if crate or part == "Hangar" or (part in names and part not in BASE | values):
                parts[i] = renamed(part)
        return "".join(parts)

    def word(match):
        piece, start = match.group(), match.start()
        bare = piece.rstrip(".:!?")
        if not has_old(bare):
            return piece
        before, after = text[:start], text[match.end() :]
        # A version or a word like "old" says that the old app is meant.
        if VERSION_AFTER.match(after) or OLDER.search(before):
            return piece
        if inside(before, after, "`"):
            # Only a name of the code changes. `hangar` alone is the command,
            # and anything longer is a command or a text on the screen.
            span = before.rsplit("`", 1)[1] + piece + re.split(r"[`\n]", after, maxsplit=1)[0]
            if span == "hangar" or not CODE_NAME.fullmatch(span):
                return piece
            return renamed(piece) if span == "hangard" else name(piece)
        if inside(before, after, '"'):
            return piece
        if "::" in bare or (bare in names and bare not in BASE):
            return name(piece)
        # "Hangar Preview" and "Hangar Material" are names, and so is what
        # follows "named".
        if re.match(r"\s(Preview|Material)\b", after) or re.search(r"\b(named|called)\s$", before):
            return piece
        if re.fullmatch(r"(Hangar|hangard|hangar)(-(?!preview|hive)[a-z]+)?", bare):
            return renamed(piece)
        return piece

    return WORD.sub(word, text)


def string(text, variables, functions):
    def capture(match):
        name = match.group(2)
        return match.group(1) + variables.get(name, name) + match.group(3)

    # `{name}` of a format string, but not `{{name}}`.
    text = re.sub(r"((?<![{$])(?:\{\{)*\{)([A-Za-z_]\w*)([:}])", capture, text)
    return re.sub(r"(::)([A-Za-z_]\w*)\b", lambda m: m[1] + functions.get(m[2], m[2]), text)


def cargo_toml(text):
    if 'name = "hangar"\n' not in text.split("[[bin]]")[0]:
        return text
    if "[[bin]]" in text:
        raise Refused("Cargo.toml: there is a [[bin]] already")
    head, rest = text.split("[package]\n", 1)
    package, mark, rest = rest.partition("\n[")
    package = package.replace('name = "hangar"\n', 'name = "rusterm"\n', 1)
    program = (
        "\n# The program gets its new name in Rename 9 (docs/rename.md).\n"
        '[[bin]]\nname = "hangar"\npath = "src/main.rs"\n'
    )
    return head + "[package]\n" + package + program + mark + rest


def cargo_lock(text):
    head, *packages = text.split("[[package]]\n")
    if not any(p.startswith('name = "hangar"\n') for p in packages):
        return text
    packages = [p.replace('name = "hangar"\n', 'name = "rusterm"\n', 1).rstrip("\n") for p in packages]
    # Stable, so packages with one name keep their order.
    packages.sort(key=lambda p: p.split('"')[1])
    return head + "\n\n".join("[[package]]\n" + p for p in packages) + "\n"


def plan(root):
    """The new text of each file that changes, and what a person should read."""
    # Below tests/fixtures are sources for the old app: scripts/try-rename.sh
    # builds them in a clone of 0.6.2.
    tests = [p for p in root.glob("tests/**/*.rs") if p.relative_to(root).parts[1] != "fixtures"]
    paths = [*root.glob("src/**/*.rs"), *tests, root / "build.rs"]
    read = {}
    for path in sorted(p for p in paths if p.is_file()):
        name = path.relative_to(root).as_posix()
        try:
            read[name] = tokens(path.read_text(encoding="utf-8"))
        except (Refused, ValueError) as err:
            raise Refused(f"{name}: cannot read the tokens: {err}")

    idents = {name: {t for k, t in found if k == "ident"} for name, found in read.items()}
    old_files = {name for name in read if OLD_FILE.fullmatch(name)}
    in_old = set().union(*(idents[n] for n in old_files)) - BASE
    in_new = set().union(*(idents[n] for n in read if n not in old_files))
    shared = {n for n in in_old & in_new if has_old(n)}
    names = {n: renamed(n) for n in in_new - shared if has_old(n)}
    functions = {
        found[i + 2][1]
        for name, found in read.items()
        if name not in old_files
        for i in range(len(found) - 2)
        if found[i][1] == "fn" and found[i + 1][1].isspace()
    }
    functions = {n: names[n] for n in functions if n in names and n not in BASE}

    # `"hangard_protocol"`: a name that is a value too, so a comment may mean that.
    values = {
        t[1:-1] for found in read.values() for k, t in found if k == "string" and t[1:-1] in names
    } - BASE

    changes, notes = {}, []
    for name, found in read.items():
        old = name in old_files
        at, window = old_file_names(found) if old else (None, False)
        local = {
            t: renamed(t)
            for i, (k, t) in enumerate(found)
            if k == "ident" and has_old(t) and (i in at if old else t not in shared)
        }
        for taken in sorted(set(local.values()) & idents[name]):
            raise Refused(f"{name}: the name {taken} exists already")
        for i, field, written in type_names(found):
            if field in local and (not old or i in at):
                if written:
                    raise Refused(f"{name}: the name {field} is written to a file, so it is a value")
                line = 1 + sum(t.count("\n") for _, t in found[:i])
                notes.append(f"{name}:{line}: field or variant {field}")
        result, line = [], 1
        for i, (kind, text) in enumerate(found):
            new = text
            if kind == "ident" and text in local and (not old or i in at):
                new = local[text]
            elif kind == "comment":
                new = text.replace("hangar::", "rusterm::") if old else comment(text, names, values)
                for n, left in enumerate(new.split("\n")):
                    if not old and has_old(left):
                        notes.append(f"{name}:{line + n}: comment left: {left.strip()}")
            elif kind == "string":
                new = string(text, local if window or not old else {}, functions)
                if new != text:
                    notes.append(f"{name}:{line}: string {text} -> {new}")
                for left in sorted(set(re.findall(r"\w+", new)) & set(functions)):
                    notes.append(f"{name}:{line}: string left: {new} names {left}")
            result.append(new)
            line += text.count("\n")
        if "".join(result) != "".join(t for _, t in found):
            changes[name] = "".join(result)
    notes += [f"kept, shared with a file of the old installation: {n}" for n in sorted(shared)]
    for name, change in (("Cargo.toml", cargo_toml), ("Cargo.lock", cargo_lock)):
        before = (root / name).read_text(encoding="utf-8")
        if change(before) != before:
            changes[name] = change(before)
    return changes, notes


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--no-fmt", action="store_true", help="do not run cargo fmt at the end")
    parser.add_argument("folder", nargs="?", default=Path(__file__).resolve().parent.parent, type=Path)
    args = parser.parse_args()
    root = args.folder
    ui, new_ui = root / "tests/hangar_ui.rs", root / "tests/rusterm_ui.rs"
    try:
        changes, notes = plan(root)
        if ui.exists() and new_ui.exists():
            raise Refused("tests/rusterm_ui.rs: exists already")
    except Refused as err:
        print(f"nothing was changed: {err}", file=sys.stderr)
        return 1
    for name, text in changes.items():
        (root / name).write_text(text, encoding="utf-8")
    if ui.exists():
        ui.rename(new_ui)
    print("\n".join([*notes, f"{len(changes)} files changed"]))
    if not args.no_fmt:
        return subprocess.run(["cargo", "fmt", "--all"], cwd=root).returncode
    return 0


if __name__ == "__main__":
    sys.exit(main())
