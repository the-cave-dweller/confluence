"""Inspect the same metadata that a Flatpak catalog reads from a release asset."""

import configparser
import gzip
from pathlib import Path
import sys
import tomllib
import xml.etree.ElementTree as ET

import gi

gi.require_version("Flatpak", "1.0")
from gi.repository import Flatpak, Gio  # noqa: E402


def check(filename):
    path = Path(filename)
    ref = Flatpak.BundleRef.new(Gio.File.new_for_path(str(path.absolute())))
    app, arch = ref.get_name(), ref.get_arch()
    assert app == "io.github.the_cave_dweller.Confluence"
    assert arch in ("aarch64", "x86_64") and ref.get_branch() == "stable"
    assert path.name == f"{app}-{arch}.flatpak"
    assert ref.get_runtime_repo_url() == "https://dl.flathub.org/repo/flathub.flatpakrepo"
    meta = configparser.ConfigParser()
    meta.read_string(ref.get_metadata().get_data().decode())
    assert meta["Application"]["runtime"] == f"org.gnome.Platform/{arch}/51"
    assert meta["Application"]["command"] == "confluence"
    assert "filesystems" not in meta["Context"]
    assert "wayland" in meta["Context"]["sockets"].split(";")
    for size in (64, 128):
        assert ref.get_icon(size).get_data().startswith(b"\x89PNG")
    data = ref.get_appstream().get_data()
    root = ET.fromstring(gzip.decompress(data) if data.startswith(b"\x1f\x8b") else data)
    component = root.find("component")
    assert component is not None and component.findtext("id") == app
    assert component.findtext("name") == "Confluence" and component.findtext("summary")
    manifest = Path(__file__).resolve().parents[1] / "Cargo.toml"
    version = tomllib.loads(manifest.read_text())["workspace"]["package"]["version"]
    assert component.find("releases/release").get("version") == version
    print(f"PASS: {path.name}, version {version}, runtime repository, permissions, icons and AppStream")


if __name__ == "__main__":
    for filename in sys.argv[1:]:
        check(filename)
