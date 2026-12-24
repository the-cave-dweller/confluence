#!/usr/bin/env python3
"""Writes the table of interface texts the Qt interface carries.

    python3 texts.py OUT.json I18N.rs OWN.json [SOURCE_DIR...]

The English source strings and their Spanish come from the table of the GTK
interface (`i18n.rs`), so neither is kept twice; `OWN.json` adds the ones only
Qt needs. With source directories, texts used there that no table has are
reported as warnings.
"""

import json
import os
import re
import sys

STRING = r'"((?:[^"\\]|\\.)*)"'
PAIR = re.compile(r"\(\s*" + STRING + r"\s*,\s*" + STRING + r"\s*,?\s*\)", re.S)
USED = re.compile(r"\b(?:T\.of|T\.fill|text|textWith)\(\s*" + STRING)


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


def main():
    out, shared, own = sys.argv[1:4]
    table = shared_table(shared)
    with open(own, encoding="utf-8") as f:
        for en, es in json.load(f).items():
            if en in table:
                print(f"texts: warning: {en!r} is already in the shared table", file=sys.stderr)
            table.setdefault(en, es)
    for folder in sys.argv[4:]:
        for name in sorted(os.listdir(folder)):
            if name.endswith((".qml", ".cpp", ".h")):
                with open(os.path.join(folder, name), encoding="utf-8") as f:
                    for raw in USED.findall(f.read()):
                        if unescape(raw) not in table:
                            print(f"texts: warning: {name}: no translation of {unescape(raw)!r}", file=sys.stderr)
    with open(out, "w", encoding="utf-8") as f:
        json.dump(table, f, ensure_ascii=False, indent=0, sort_keys=True)


if __name__ == "__main__":
    main()
