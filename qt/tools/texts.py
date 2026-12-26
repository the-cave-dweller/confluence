#!/usr/bin/env python3
"""Writes the table of interface texts the Qt interface carries.

    python3 texts.py [--strict] OUT.json I18N.rs OWN.json [SOURCE_DIR...]

The English source strings and their Spanish come from the table of the GTK
interface (`i18n.rs`), so neither is kept twice; `OWN.json` adds the ones only
Qt needs. A text in both is taken from the first, with a warning. With source
directories, texts used there that neither has are reported: as warnings, or
with --strict as an error, and then nothing is written.
"""

import argparse
import json
import os
import re
import sys

STRING = r'"((?:[^"\\]|\\.)*)"'
PAIR = re.compile(r"\(\s*" + STRING + r"\s*,\s*" + STRING + r"\s*,?\s*\)", re.S)
# What the lookups are called with, and what is marked to be looked up later.
USED = re.compile(r"\b(?:T\.of|T\.fill2?|text|textWith2?|QT_TR_NOOP)\(\s*" + STRING)
# A text that counts has two wordings.
COUNTED = re.compile(r"\b(?:T\.count|textCount)\(\s*" + STRING + r"\s*,\s*" + STRING)
# What was not done, after the error that kept it from being done.
EXPLAINED = re.compile(r"\bexplain\([^,\"]*,\s*" + STRING)


def unescape(raw):
    raw = re.sub(r"\\\n\s*", "", raw)
    raw = re.sub(r"\\u\{([0-9a-fA-F]+)\}", lambda m: chr(int(m[1], 16)), raw)
    plain = {"n": "\n", "t": "\t", "r": "\r", "0": "\0"}
    return re.sub(r"\\(.)", lambda m: plain.get(m[1], m[1]), raw)


def shared_table(path):
    with open(path, encoding="utf-8") as f:
        source = f.read()
    start = source.index("const ES:")
    body = source[source.index("&[", source.index("=", start)) : source.index("\n];", start)]
    body = "\n".join(line for line in body.splitlines() if not line.lstrip().startswith("//"))
    table = {unescape(en): unescape(es) for en, es in PAIR.findall(body)}
    if len(table) < 100:
        sys.exit(f"texts: only {len(table)} strings found in {path}; has its format changed?")
    return table


def used_in(folder):
    """The texts the sources of a folder use, each with the file it is in."""
    for name in sorted(os.listdir(folder)):
        if name.endswith((".qml", ".cpp", ".h")):
            with open(os.path.join(folder, name), encoding="utf-8") as f:
                source = f.read()
            for raw in USED.findall(source) + EXPLAINED.findall(source) + [wording for both in COUNTED.findall(source) for wording in both]:
                yield name, unescape(raw)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--strict", action="store_true")
    parser.add_argument("out")
    parser.add_argument("shared")
    parser.add_argument("own")
    parser.add_argument("sources", nargs="*")
    options = parser.parse_args()
    table = shared_table(options.shared)
    with open(options.own, encoding="utf-8") as f:
        for en, es in json.load(f).items():
            if en in table:
                print(f"texts: warning: {en!r} is already in the shared table", file=sys.stderr)
            table.setdefault(en, es)
    missing = [(name, en) for folder in options.sources for name, en in used_in(folder) if en not in table]
    for name, en in missing:
        print(f"texts: {'error' if options.strict else 'warning'}: {name}: no translation of {en!r}", file=sys.stderr)
    if missing and options.strict:
        sys.exit(1)
    with open(options.out, "w", encoding="utf-8") as f:
        json.dump(table, f, ensure_ascii=False, indent=0, sort_keys=True)


if __name__ == "__main__":
    main()
