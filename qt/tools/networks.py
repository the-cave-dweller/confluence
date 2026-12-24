#!/usr/bin/env python3
"""Checks that the Qt interface has the networks of the rest of the program.

    python3 networks.py NETWORK.rs NETWORKS.cpp ICONS_DIR [STAMP]

The table of networks is in the core (`network.rs`); `Networks.cpp` holds a
copy, since C++ cannot read the other. The two have to agree in the ids, the
names, the colours and their order, in what a network without an entry gets, and
in the names bridges give them. Any difference is an error, and so is a network
without its icon in ICONS_DIR. STAMP is written when all is well.
"""

import os
import re
import sys

ENTRY = re.compile(r'Network \{ id: "([^"]*)", name: "([^"]*)", icon: "([^"]*)", color: "([^"]*)" \}')
COPY = re.compile(r'\{"([^"]*)", "([^"]*)", "([^"]*)"\}')
SPELLING = re.compile(r'\{"([^"]*)", "([^"]*)"\}')


def read(path):
    with open(path, encoding="utf-8") as f:
        # Entries can be broken into lines at any place.
        return re.sub(r"\s+", " ", re.sub(r"^\s*//.*$", "", f.read(), flags=re.M))


def part(source, start, end, path):
    """What stands between the first `start` and the `end` after it."""
    if start not in source:
        sys.exit(f"networks: no {start!r} in {path}; has it changed?")
    return source.split(start, 1)[1].split(end, 1)[0]


def value(source, name, path):
    found = re.search(rf'{name}(?:: &str)? = "([^"]*)"', source)
    if not found:
        sys.exit(f"networks: no {name} in {path}; has it changed?")
    return found[1]


def of_core(path):
    source = read(path)
    table = part(source, "NETWORKS: &[Network] = &[", "];", path)
    entries = [(id_, name, color, icon) for id_, name, icon, color in ENTRY.findall(table)]
    if len(entries) < 3 or len(entries) != table.count("Network {"):
        sys.exit(f"networks: the table in {path} is not understood; has its format changed?")
    # `"one" | "another" => "id"`, with or without braces around the id.
    match = part(part(source, "fn normalize(", "\0", path), "match id {", "other => other", path)
    spellings = {}
    for left, id_ in re.findall(r'((?:"[^"]*"(?: \| )?)+) => (?:\{ )?"([^"]*)"', match):
        spellings.update({spelling: id_ for spelling in re.findall(r'"([^"]*)"', left)})
    if len(spellings) + match.count("=>") != match.count('"') / 2:
        sys.exit(f"networks: `normalize` in {path} is not understood; has its format changed?")
    return entries, spellings, value(source, "GENERIC_ICON", path), value(source, "GENERIC_COLOR", path)


def of_copy(path):
    source = read(path)
    entries = [(*entry, f"confluence-{entry[0]}-symbolic") for entry in COPY.findall(part(source, "NETWORKS[] = {", "};", path))]
    spellings = dict(SPELLING.findall(part(source, "SPELLINGS[] = {", "};", path)))
    return entries, spellings, value(source, r"\*GENERIC_ICON", path), value(source, r"\*GENERIC_COLOR", path)


def differences(core, copy):
    (entries, spellings, icon, color), (ours, our_spellings, our_icon, our_color) = core, copy
    for at in range(max(len(entries), len(ours))):
        there, here = (table[at] if at < len(table) else None for table in (entries, ours))
        if there != here:
            yield f"entry {at + 1} is {here} and should be {there}"
    for spelling in sorted(spellings.keys() | our_spellings.keys()):
        if spellings.get(spelling) != our_spellings.get(spelling):
            yield f"{spelling!r} leads to {our_spellings.get(spelling)} and should lead to {spellings.get(spelling)}"
    if (icon, color) != (our_icon, our_color):
        yield f"a network without an entry has {our_icon} {our_color} and should have {icon} {color}"


def main():
    if len(sys.argv) not in (4, 5):
        sys.exit(__doc__)
    core_path, copy_path, icons = sys.argv[1:4]
    core = of_core(core_path)
    wrong = [f"{copy_path}: {line}" for line in differences(core, of_copy(copy_path))]
    for icon in [*(entry[3] for entry in core[0]), core[2]]:
        if not os.path.exists(os.path.join(icons, icon + ".svg")):
            wrong.append(f"no {icon}.svg in {icons}")
    for line in wrong:
        print("networks: error:", line, file=sys.stderr)
    if wrong:
        print(f"networks: {copy_path} is a copy of {core_path}: change it to match", file=sys.stderr)
        sys.exit(1)
    if len(sys.argv) == 5:
        with open(sys.argv[4], "w", encoding="utf-8") as f:
            f.write(f"{len(core[0])} networks\n")


if __name__ == "__main__":
    main()
