#!/usr/bin/env python3
"""Smoke test of the packaging scripts.

Nothing is installed and nothing outside a throwaway directory is written:
tools/install.sh and packaging/postinst run with a PATH that only holds
stand-ins for apt, sudo and systemctl, which write down how they were called,
and packaging/build-deb.sh packs made-up binaries into a dist/ of its own.

    python3 tests/packaging_smoke.py

Needs dpkg, dpkg-deb and what packaging/build-deb.sh itself needs.
"""

import os
import shutil
import struct
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# The ELF machine of each Debian architecture the packages are made for.
MACHINES = {"arm64": 183, "amd64": 62}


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


def write_binaries(directory, machine):
    """Stand-ins for the two programs: just the start of an ELF header."""
    os.makedirs(directory, exist_ok=True)
    for name in ("confluence", "confluenced"):
        path = os.path.join(directory, name)
        with open(path, "wb") as f:
            f.write(b"\x7fELF\x02\x01\x01" + bytes(9) + struct.pack("<HH", 2, machine) + bytes(44))
        os.chmod(path, 0o755)


def field(package, name):
    return subprocess.run(["dpkg-deb", "-f", package, name], capture_output=True, text=True, check=True).stdout.strip()


def check_build(tmp):
    """Binaries of another architecture are refused, and the package depends
    on the programs that call audio runs."""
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
    assert not os.path.exists(dist), os.listdir(dist)

    run = build("gtk", foreign, "cross")
    assert run.returncode == 0, run
    (name,) = os.listdir(dist)
    package = os.path.join(dist, name)
    assert name.startswith("confluence-gtk_") and name.endswith(f"_{foreign}.deb"), name
    assert field(package, "Architecture") == foreign
    depends = [d.strip() for d in field(package, "Depends").split(",")]
    assert "gstreamer1.0-tools" in depends, depends
    assert "gstreamer1.0-tools" not in field(package, "Recommends")
    os.remove(package)

    # Without a directory, target/release is taken for this machine only.
    if host in MACHINES:
        write_binaries(os.path.join(tree, "target", "release"), MACHINES[host])
        run = build("gtk")
        assert run.returncode == 0, run
        assert os.listdir(dist) == [name.replace(f"_{foreign}.deb", f"_{host}.deb")], os.listdir(dist)


def check_postinst(tmp):
    """After an upgrade the service of every logged-in user is restarted."""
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
    tmp = tempfile.mkdtemp(prefix="confluence-packaging-", dir="/var/tmp")
    try:
        check_install(tmp)
        check_build(tmp)
        check_postinst(tmp)
        print("packaging smoke test: ok")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
