#!/usr/bin/env python3
"""Writes the license texts of the crates built into the programs.

    python3 tools/third_party_notices.py > THIRD-PARTY-LICENSES.txt

The crates are the ones `cargo` resolves for the machine it runs on (normal and
build dependencies of the workspace). Each distinct text is written once, with
the crates it comes with.
"""
import hashlib
import json
import os
import re
import subprocess
import sys

WANTED = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense|patents)([-_.].*)?$", re.I)
SKIPPED = {"tests", "test", "benches", "examples", "docs", "doc", "fuzz", "target", ".git", "node_modules"}
DEPTH = 3


def host():
    out = subprocess.run(["rustc", "-vV"], check=True, capture_output=True, text=True).stdout
    return next(line.split(": ", 1)[1] for line in out.splitlines() if line.startswith("host: "))


def metadata():
    target = os.environ.get("CARGO_BUILD_TARGET") or host()
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target],
        check=True, capture_output=True, text=True,
    ).stdout
    return json.loads(out)


def built_in(meta):
    """Ids of the third-party crates reached through normal and build dependencies."""
    nodes = {node["id"]: node for node in meta["resolve"]["nodes"]}
    ours = set(meta["workspace_members"])
    seen, queue = set(ours), list(ours)
    while queue:
        for dep in nodes[queue.pop()]["deps"]:
            kinds = {kind["kind"] for kind in dep.get("dep_kinds", [])} or {None}
            if kinds == {"dev"} or dep["pkg"] in seen:
                continue
            seen.add(dep["pkg"])
            queue.append(dep["pkg"])
    return seen - ours


def texts(folder):
    """The license files of a crate, vendored code included: (relative path, text)."""
    found = []
    for here, folders, files in os.walk(folder):
        depth = os.path.relpath(here, folder).count(os.sep) + (here != folder)
        folders[:] = sorted(f for f in folders if f.lower() not in SKIPPED) if depth < DEPTH else []
        for name in sorted(files):
            if not WANTED.match(name):
                continue
            path = os.path.join(here, name)
            if os.path.getsize(path) > 200_000:
                continue
            with open(path, encoding="utf-8", errors="replace") as file:
                text = file.read().strip()
            if text:
                found.append((os.path.relpath(path, folder), text))
    return found


def main():
    meta = metadata()
    wanted = built_in(meta)
    crates = sorted((p for p in meta["packages"] if p["id"] in wanted), key=lambda p: (p["name"].lower(), p["version"]))
    by_text, order, bare = {}, [], []
    for crate in crates:
        label = "%s %s" % (crate["name"], crate["version"])
        files = texts(os.path.dirname(crate["manifest_path"]))
        if not files:
            bare.append(label)
        for path, text in files:
            key = hashlib.sha256(" ".join(text.split()).encode()).hexdigest()
            if key not in by_text:
                by_text[key] = (text, [])
                order.append(key)
            by_text[key][1].append("%s (%s)" % (label, path))

    out = sys.stdout
    out.write("Confluence is built with the following third-party crates. Each one keeps its\n")
    out.write("own license; the texts that come with them follow the list.\n\n")
    for crate in crates:
        out.write("%s %s  [%s]  %s\n" % (
            crate["name"], crate["version"], crate.get("license") or "see its files",
            crate.get("repository") or crate.get("homepage") or ""))
    if bare:
        out.write("\nThese crates carry no license file of their own; the expression above applies:\n")
        out.write("".join("  %s\n" % label for label in bare))
    for key in order:
        text, users = by_text[key]
        out.write("\n" + "=" * 78 + "\n")
        out.write("".join("%s\n" % user for user in users))
        out.write("-" * 78 + "\n" + text + "\n")


if __name__ == "__main__":
    main()
