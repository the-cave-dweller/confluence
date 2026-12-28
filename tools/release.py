#!/usr/bin/env python3
"""Verify the two build jobs, then publish only a complete GitHub release."""
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib
import xml.etree.ElementTree as ET

REPO = "the-cave-dweller/confluence"
MACHINES = {"amd64": 62, "arm64": 183}
META = Path("data/app.confluence.Confluence.metainfo.xml")


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def version():
    package = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]
    value = package["version"]
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", value), "expected X.Y.Z")
    root = ET.parse(META).getroot()
    require(root.find("releases/release").get("version") == value, "update AppStream first")
    require(root.findtext("project_license") == package["license"] == "MIT", "license mismatch")
    return value


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def inspect_deb(path, ui, arch, value):
    for field, expected in (("Package", "confluence-" + ui), ("Version", value), ("Architecture", arch)):
        actual = subprocess.check_output(["dpkg-deb", "-f", path, field], text=True).strip()
        require(actual == expected, f"{path.name}: wrong {field}")
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run(["dpkg-deb", "-x", path, tmp], check=True)
        usr = Path(tmp) / "usr"
        for name in ("confluence", "confluenced", "confluence-lottie"):
            binary = usr / "bin" / name
            with binary.open("rb") as stream:
                header = stream.read(20)
            require(header[:6] == b"\x7fELF\x02\x01" and int.from_bytes(header[18:20], "little")
                    == MACHINES[arch], f"{path.name}: wrong machine for {name}")
        folder = usr / "share/doc/confluence"
        require((folder / "LICENSE").read_bytes() == Path("LICENSE").read_bytes(), "wrong license")
        with gzip.open(folder / "THIRD-PARTY-LICENSES.txt.gz") as notices:
            require(len(notices.read()) > 1000, "missing dependency notices")
        require((usr / "share/metainfo" / META.name).read_bytes() == META.read_bytes(), "wrong metadata")
        return digest(usr / "bin/confluenced")


def packages(root, value):
    files = {"install.sh": Path("tools/install.sh")}
    for arch in MACHINES:
        folder = root / ("deb-" + arch)
        require((folder / "install.sh").read_bytes() == files["install.sh"].read_bytes(), "installer mismatch")
        sums = set()
        services = set()
        for ui in ("gtk", "qt"):
            deb = folder / f"confluence-{ui}_{value}_{arch}.deb"
            services.add(inspect_deb(deb, ui, arch, value))
            files[deb.name] = deb
            sums.add(f"{digest(deb)}  {deb.name}")
        require(len(services) == 1, "GTK and Qt must include the same daemon")
        require(sorted(sums) == sorted((folder / ("SHA256SUMS-" + arch)).read_text().splitlines()),
                "artifact checksum mismatch")
    checksums = root / "SHA256SUMS"
    checksums.write_text("".join(f"{digest(path)}  {name}\n" for name, path in sorted(files.items())))
    files[checksums.name] = checksums
    return files


def api(endpoint, *args):
    return json.loads(subprocess.check_output(["gh", "api", f"repos/{REPO}/{endpoint}", *args]))


def check_assets(assets, files):
    require(len(assets) == len(files) and {a["name"] for a in assets} == files.keys(), "incomplete asset set")
    for item in assets:
        require(item["state"] == "uploaded" and item["digest"] == "sha256:" + digest(files[item["name"]]),
                f"checksum mismatch for {item['name']}")


def tag_for(value, sha, releases):
    tag = "v" + value
    for release in releases:
        name = release["tag_name"]
        if release["draft"] or release["prerelease"] or not re.fullmatch(r"v\d+\.\d+\.\d+", name):
            continue
        require(tuple(map(int, name[1:].split("."))) <= tuple(map(int, value.split("."))),
                "version precedes a published release")
    existing = next((r for r in releases if r["tag_name"] == tag), None)
    if existing and not existing["draft"] and existing["target_commitish"] != sha:
        return f"{tag}-build.{sha[:12]}", True
    return tag, False


def publish(value, sha, files):
    if api("git/ref/heads/main")["object"]["sha"] != sha:
        print("A newer commit is on main. Skipping this build.")
        return
    releases = api("releases?per_page=100")
    tag = "v" + value
    if not any(r["tag_name"] == tag for r in releases):
        refs = api("git/matching-refs/tags/" + tag)
        if any(r["ref"] == "refs/tags/" + tag for r in refs):
            releases.append(api("releases/tags/" + tag))
    tag, preview = tag_for(value, sha, releases)
    title = "Confluence " + value
    notes = Path("docs/releases") / (tag + ".md")
    if preview:
        title += " · " + sha[:12]
        body = "Compilación de prueba de " + sha[:12] + ". La versión estable se conserva por separado."
    else:
        body = notes.read_text() if notes.is_file() else title + " para Debian, GTK y Qt en ARM64 y AMD64."
    draft = next((r for r in releases if r["tag_name"] == tag), None)
    if draft:
        require(draft["target_commitish"] == sha and draft["prerelease"] == preview, "refusing to replace a release")
        if not draft["draft"]:
            require(api("git/ref/tags/" + tag)["object"]["sha"] == sha, "tag mismatch")
            print("Already published", draft["html_url"])
            return
        require(draft["name"] == title and draft["body"].strip() == body.strip(), "draft changed")
    else:
        require(not any(r["ref"] == "refs/tags/" + tag for r in api("git/matching-refs/tags/" + tag)),
                "refusing to move an existing tag")
        draft = api("releases", "-X", "POST", "-f", "tag_name=" + tag, "-f", "target_commitish=" + sha,
                    "-f", "name=" + title, "-f", "body=" + body, "-F", "draft=true",
                    "-F", "prerelease=" + str(preview).lower())
    missing = files.copy()
    for asset in draft["assets"]:
        key = asset["name"]
        check_assets([asset], {key: missing.pop(key)})
    if missing:
        subprocess.run(["gh", "release", "upload", tag, *missing.values(), "--repo", REPO], check=True)
    endpoint = f"releases/{draft['id']}"
    current = api(endpoint)
    require(current["draft"] and current["target_commitish"] == sha and current["tag_name"] == tag
            and current["prerelease"] == preview, "draft changed during upload")
    check_assets(current["assets"], files)
    require(api("git/ref/heads/main")["object"]["sha"] == sha, "main changed during upload")
    result = api(endpoint, "-X", "PATCH", "-F", "draft=false", "-f",
                 "make_latest=" + str(not preview).lower())
    require(not result["draft"] and api("git/ref/tags/" + tag)["object"]["sha"] == sha, "tag mismatch")
    check_assets(result["assets"], files)
    print(result["html_url"])


if __name__ == "__main__":
    value = version()
    files = packages(Path("packages"), value)
    if sys.argv[1:] == ["--publish"]:
        sha = os.environ["GITHUB_SHA"]
        require(os.environ["GITHUB_REPOSITORY"] == REPO and os.environ["GITHUB_REF"] == "refs/heads/main"
                and subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip() == sha,
                "unexpected repository, branch or checkout")
        publish(value, sha, files)
    else:
        require(sys.argv[1:] == ["--check"], "use --check or --publish")
