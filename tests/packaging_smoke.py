#!/usr/bin/env python3
"""Smoke test of the packaging scripts.

Nothing is installed and nothing outside a throwaway directory is written:
tools/install.sh and packaging/postinst run with a PATH that only holds
stand-ins for apt, sudo and systemctl, which write down how they were called,
and packaging/build-deb.sh packs made-up binaries into a dist/ of its own. What
it packs is unpacked and looked at, in the same throwaway directory (in TMPDIR,
or else in /var/tmp).

    python3 tests/packaging_smoke.py

Needs dpkg, dpkg-deb and what packaging/build-deb.sh itself needs.
"""

import configparser
import glob
import gzip
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# The ELF machine of each Debian architecture the packages are made for.
MACHINES = {"arm64": 183, "amd64": 62}
PROGRAMS = ("confluence", "confluenced", "confluence-lottie")
# What the service needs is in both packages, whatever the interface.
NEEDED = (
    "libgstreamer1.0-0", "libgstreamer-plugins-base1.0-0", "gstreamer1.0-tools", "gstreamer1.0-plugins-base",
    "gstreamer1.0-plugins-good", "gstreamer1.0-pulseaudio",
)
RECOMMENDED = ("gstreamer1.0-pipewire", "gstreamer1.0-plugins-bad", "ffmpeg")


def tools(directory, real=(), fake=None):
    """Fills a directory to be the whole PATH of a script: links to the real
    programs named, and stand-ins that add their name and arguments to the
    file `calls` in it and then run the shell lines given for them."""
    os.makedirs(directory)
    for name in real:
        path = shutil.which(name)
        if not path:
            sys.exit(f"packaging smoke test: needs {name}")
        os.symlink(path, os.path.join(directory, name))
    for name, lines in (fake or {}).items():
        path = os.path.join(directory, name)
        with open(path, "w") as f:
            f.write(f'#!/bin/sh\necho "{name} $*" >> "{directory}/calls"\n{lines}\n')
        os.chmod(path, 0o755)
    return directory


def calls(directory):
    with open(os.path.join(directory, "calls")) as f:
        return f.read().splitlines()


def host_architecture():
    return subprocess.run(["dpkg", "--print-architecture"], capture_output=True, text=True, check=True).stdout.strip()


def check_install(tmp):
    """The installer takes the highest version, not the last name."""
    arch = host_architecture()
    here = os.path.join(tmp, "packages")
    os.makedirs(here)
    shutil.copy(os.path.join(ROOT, "tools", "install.sh"), here)
    for ui in ("gtk", "qt"):
        for version in ("0.2.0", "0.9.0", "0.10.0~rc1", "0.10.0"):
            open(os.path.join(here, f"confluence-{ui}_{version}_{arch}.deb"), "w").close()
        open(os.path.join(here, f"confluence-{ui}_0.11.0_other.deb"), "w").close()
    for ui in ("gtk", "qt"):
        path = tools(os.path.join(tmp, f"install-{ui}"), real=("dirname", "basename", "id", "dpkg"), fake={"apt": "", "sudo": ""})
        run = subprocess.run(["/bin/sh", os.path.join(here, "install.sh"), ui], env={"PATH": path}, cwd=here, capture_output=True, text=True)
        assert run.returncode == 0, run
        done = calls(path)
        assert len(done) == 1, done
        words = done[0].split()
        assert words[-3:-1] == ["apt", "install"] and os.path.basename(words[-1]) == f"confluence-{ui}_0.10.0_{arch}.deb", done
    # With no package for the interface it stops before installing anything.
    path = tools(os.path.join(tmp, "install-none"), real=("dirname", "basename", "id", "dpkg"), fake={"apt": "", "sudo": ""})
    empty = os.path.join(tmp, "empty", "tools")
    os.makedirs(empty)
    shutil.copy(os.path.join(ROOT, "tools", "install.sh"), empty)
    run = subprocess.run(["/bin/sh", os.path.join(empty, "install.sh"), "gtk"], env={"PATH": path}, cwd=empty, capture_output=True, text=True)
    assert run.returncode == 1 and not os.path.exists(os.path.join(path, "calls")), run


def write_binaries(directory, machine, names=PROGRAMS):
    """Stand-ins for the programs: just the start of an ELF header."""
    os.makedirs(directory, exist_ok=True)
    for name in names:
        path = os.path.join(directory, name)
        with open(path, "wb") as f:
            f.write(b"\x7fELF\x02\x01\x01" + bytes(9) + struct.pack("<HH", 2, machine) + bytes(44))
        os.chmod(path, 0o755)


def field(package, name):
    return subprocess.run(["dpkg-deb", "-f", package, name], capture_output=True, text=True, check=True).stdout.strip()


def text_of(*parts):
    with open(os.path.join(*parts), encoding="utf-8") as f:
        return f.read()


def version():
    """The version of the whole program, from the only file that has it."""
    return re.search(r'^version = "(.*)"$', text_of(ROOT, "Cargo.toml"), re.M).group(1)


def check_number(packed):
    """A release has the version of the program. A build that comes before one
    has a suffix, after the version of the program or after a later one that
    the program does not carry yet."""
    number, _, suffix = packed.partition("~")
    if not suffix:
        assert packed == version(), packed
        return
    assert re.fullmatch(r"\d+(\.\d+)+", number) and re.fullmatch(r"[a-z0-9.]+", suffix), packed
    later = subprocess.run(["dpkg", "--compare-versions", number, "ge", version()])
    assert later.returncode == 0, f"{packed} comes before {version()}"


def elements_of_calls():
    """The elements that the sound of calls uses, each with its package: the
    code has a table of them, in whatever crate it is."""
    found = {}
    for path in glob.glob(os.path.join(ROOT, "crates", "*", "src", "**", "*.rs"), recursive=True):
        for table in re.findall(r"^(?:pub(?:\([a-z]+\))? )?(?:const|static) ELEMENTS\b.*?^\];$", text_of(path), re.M | re.S):
            found.update(re.findall(r'^\s*\("(\w+)", "((?:lib)?gstreamer[\w.-]+)"\),$', table, re.M))
    assert {"pulsesrc", "pulsesink", "appsrc", "webrtcdsp"} <= set(found), f"no table of the elements of a call: {found}"
    return found


def named_in(package, relation):
    """The packages named in a line of the control file, without versions."""
    return {name.split()[0] for name in re.split(r"[,|]", field(package, relation))}


def check_version():
    """A new version changes the root Cargo.toml and adds a release to the
    metainfo. No other file has a copy that somebody could forget."""
    script = text_of(ROOT, "packaging", "build-deb.sh")
    assert len(re.findall(r"^version=", script, re.M)) == 1, "the version is read in one line of its own"
    releases = ET.parse(os.path.join(ROOT, "data", "app.confluence.Confluence.metainfo.xml")).findall("releases/release")
    assert releases and releases[0].get("version") == version(), [release.get("version") for release in releases]
    for name in ("README.md", os.path.join("docs", "BACKGROUND.md"), os.path.join("tools", "install.sh")):
        assert not re.search(r"confluence-(gtk|qt)_\d", text_of(ROOT, name)), f"{name} names the version of a package"


def check_contents(tmp, package, ui, arch):
    """What is in a package and what it asks for."""
    check_number(field(package, "Version"))
    assert os.path.basename(package) == f"confluence-{ui}_{field(package, 'Version')}_{arch}.deb", package
    assert field(package, "Package") == f"confluence-{ui}"
    assert field(package, "Architecture") == arch

    depends, recommends = named_in(package, "Depends"), named_in(package, "Recommends")
    assert depends >= set(NEEDED), set(NEEDED) - depends
    assert recommends >= set(RECOMMENDED), set(RECOMMENDED) - recommends
    assert not depends & recommends, depends & recommends
    elements = elements_of_calls()
    assert set(elements.values()) <= depends | recommends, elements

    root = os.path.join(tmp, f"{ui}-{arch}")
    subprocess.run(["dpkg-deb", "-x", package, root], check=True)
    programs = os.path.join(root, "usr", "bin")
    assert sorted(os.listdir(programs)) == sorted(PROGRAMS), os.listdir(programs)
    for name in PROGRAMS:
        path = os.path.join(programs, name)
        with open(path, "rb") as f:
            header = f.read(20)
        assert header[:4] == b"\x7fELF" and struct.unpack("<H", header[18:])[0] == MACHINES[arch], name
        assert os.stat(path).st_mode & 0o777 == 0o755, name

    # The session starts the service in one of two ways, and in both the
    # service looks first at whether the user wants that.
    units = os.path.join(root, "usr", "lib", "systemd", "user")
    unit = configparser.ConfigParser(interpolation=None)
    unit.optionxform = str
    unit.read_string(text_of(units, "confluenced.service"))
    assert unit["Service"]["ExecStart"] == "/usr/bin/confluenced --session"
    # Status 0 is an end that was meant and 1 a start that failed.
    assert unit["Service"]["Restart"] == "on-failure"
    assert unit["Service"]["RestartPreventExitStatus"] == "1"
    link = os.path.join(units, "graphical-session.target.wants", "confluenced.service")
    assert os.path.islink(link) and os.path.samefile(link, os.path.join(units, "confluenced.service"))
    entry = text_of(root, "etc", "xdg", "autostart", "confluenced-autostart.desktop")
    assert re.findall(r"^Exec=(.*)$", entry, re.M) == ["confluenced --session"], entry
    assert re.search(r"^X-systemd-skip=true$", entry, re.M), entry

    # What the unit and the README send the user to is in the package.
    documents = os.path.join(root, "usr", "share", "doc", "confluence")
    pages = [re.sub("^file://", root, address) for address in unit["Unit"]["Documentation"].split()]
    assert set(pages) == {os.path.join(documents, "README.md"), os.path.join(documents, "docs", "BACKGROUND.md")}, pages
    for page in pages:
        assert os.path.isfile(page) and os.stat(page).st_mode & 0o777 == 0o644, page
    assert "](docs/BACKGROUND.md)" in text_of(documents, "README.md")

    # The library that is built from a changed copy is named as such.
    with gzip.open(os.path.join(documents, "THIRD-PARTY-LICENSES.txt.gz"), "rt", encoding="utf-8") as f:
        notices = f.read()
    (line,) = re.findall(r"^rasterlottie .*\]  .*$", notices, re.M)
    assert "modified by Confluence" in line and "[MIT OR Apache-2.0]" in line, line
    assert notices.count(", modified by Confluence (") == 1
    for part in ("# This copy is modified", "rasterlottie 0.3.0 (LICENSE-MIT)", "rasterlottie 0.3.0 (LICENSE-APACHE)"):
        assert part in notices, part
    assert re.search(r"^Files: \(rasterlottie [\d.]+, modified,", text_of(documents, "copyright"), re.M)


def check_build(tmp):
    """Binaries of another architecture are refused, and so is a build without
    one of the programs. The packages hold what they should."""
    # The project as it is, but with a target/ and a dist/ of its own.
    tree = os.path.join(tmp, "tree")
    shutil.copytree(os.path.join(ROOT, "packaging"), os.path.join(tree, "packaging"))
    for name in os.listdir(ROOT):
        if name not in ("packaging", "target", "dist", "qt", ".git") and not name.endswith(".env"):
            os.symlink(os.path.join(ROOT, name), os.path.join(tree, name))
    script = os.path.join(tree, "packaging", "build-deb.sh")
    dist = os.path.join(tree, "dist")

    def build(*args):
        return subprocess.run(["/bin/sh", script, *args], capture_output=True, text=True)

    host = host_architecture()
    foreign = "amd64" if host == "arm64" else "arm64"
    other = "arm64" if foreign == "amd64" else "amd64"
    # What a plain `cargo build --release` leaves: binaries for this machine.
    write_binaries(os.path.join(tree, "target", "release"), MACHINES[other])
    write_binaries(os.path.join(tree, "cross"), MACHINES[foreign])

    run = build("gtk", foreign)
    assert run.returncode != 0 and "missing" in run.stderr, run
    run = build("gtk", foreign, "target/release")
    assert run.returncode != 0 and f"not built for {foreign}" in run.stderr, run
    run = build("gtk", foreign, "no/such/place")
    assert run.returncode != 0 and "no such directory" in run.stderr, run
    # Only the service was built, or the program that draws is an old one.
    write_binaries(os.path.join(tree, "partial"), MACHINES[foreign], ("confluence", "confluenced"))
    run = build("gtk", foreign, "partial")
    assert run.returncode != 0 and "missing partial/confluence-lottie" in run.stderr, run
    write_binaries(os.path.join(tree, "partial"), MACHINES[other], ("confluence-lottie",))
    run = build("gtk", foreign, "partial")
    assert run.returncode != 0 and f"confluence-lottie is not built for {foreign}" in run.stderr, run
    assert not os.path.exists(dist), os.listdir(dist)

    run = build("gtk", foreign, "cross")
    assert run.returncode == 0, run
    (name,) = os.listdir(dist)
    package = os.path.join(dist, name)
    check_contents(tmp, package, "gtk", foreign)
    os.remove(package)

    # The other interface comes from a build of its own.
    run = build("qt", foreign, "cross")
    assert run.returncode != 0 and "missing qt/build/confluence-qt" in run.stderr, run
    write_binaries(os.path.join(tree, "qt", "build"), MACHINES[foreign], ("confluence-qt",))
    run = build("qt", foreign, "cross")
    assert run.returncode == 0, run
    (qt,) = os.listdir(dist)
    check_contents(tmp, os.path.join(dist, qt), "qt", foreign)
    os.remove(os.path.join(dist, qt))

    # Without a directory, target/release is taken for this machine only.
    if host in MACHINES:
        write_binaries(os.path.join(tree, "target", "release"), MACHINES[host])
        run = build("gtk")
        assert run.returncode == 0, run
        assert os.listdir(dist) == [name.replace(f"_{foreign}.deb", f"_{host}.deb")], os.listdir(dist)


def check_postinst(tmp):
    """After an upgrade the service of every logged-in user is restarted where
    systemd runs it. None is started: the user may not want one, or have one
    that the app started, which the app replaces."""
    listing = "\\n".join(f"user@{uid}.service loaded active running User Manager for UID {uid}" for uid in (1000, 1001))
    path = tools(
        os.path.join(tmp, "postinst"),
        real=("sed",),
        fake={"systemctl": f"case \"$1\" in list-units) printf '{listing}\\n' ;; esac"},
    )
    run = subprocess.run(["/bin/sh", os.path.join(ROOT, "packaging", "postinst"), "configure", "0.1.0"], env={"PATH": path}, capture_output=True, text=True)
    assert run.returncode == 0, run
    done = [call for call in calls(path) if "list-units" not in call]
    wanted = []
    for uid in (1000, 1001):
        wanted.append(f"systemctl --user -M {uid}@ daemon-reload")
        wanted.append(f"systemctl --user -M {uid}@ --no-block try-restart confluenced.service")
    assert done == wanted, done


def main():
    for name in ("dpkg", "dpkg-deb"):
        if not shutil.which(name):
            sys.exit(f"packaging smoke test: needs {name}")
    tmp = tempfile.mkdtemp(prefix="confluence-packaging-", dir=os.environ.get("TMPDIR", "/var/tmp"))
    try:
        check_version()
        check_install(tmp)
        check_build(tmp)
        check_postinst(tmp)
        print("packaging smoke test: ok")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
