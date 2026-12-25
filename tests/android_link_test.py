#!/usr/bin/env python3
"""Test of the helper that types a pairing code into WhatsApp for Android.

packaging/confluence-android-link is loaded as a module and run against a
made-up Android container: a stand-in `waydroid` runs what it is given with
stand-ins for `uiautomator`, `input`, `am`, `monkey` and `pm`, which show one
screen after another and write down what was done. They are the whole PATH, so
no real container is reached. It needs no root, and takes no time: the clock
of the helper is made up too.

    python3 tests/android_link_test.py
"""

import contextlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
from unittest import mock
from xml.sax.saxutils import quoteattr

# Nothing is left next to the scripts.
sys.dont_write_bytecode = True

from packaging_smoke import ROOT, calls, tools

HELPER = os.path.join(ROOT, "packaging", "confluence-android-link")
CODE = "abcd1234"

ENGLISH = {
    "more_options": "More options",
    "linked_devices": "Linked devices",
    "link_device": "Link a device",
    "ok": "OK",
    "with_number": "Link with phone number instead",
}
SPANISH = {
    "more_options": "Más opciones",
    "linked_devices": "Dispositivos vinculados",
    "link_device": "Vincular un dispositivo",
    "ok": "Aceptar",
    "with_number": "Vincular con el número de teléfono",
}
# In no table of the helper.
GERMAN = {
    "more_options": "Weitere Optionen",
    "linked_devices": "Verknüpfte Geräte",
    "link_device": "Gerät hinzufügen",
    "ok": "Weiter",
    "with_number": "Stattdessen mit Telefonnummer verknüpfen",
}
# Where each control is on the screens below: its middle.
PLACES = {"more_options": (650, 80), "linked_devices": (400, 300), "link_device": (360, 500), "ok": (360, 900), "with_number": (360, 1200)}
FIELD = (100, 640)


def load():
    loader = SourceFileLoader("confluence_android_link", HELPER)
    module = module_from_spec(spec_from_loader(loader.name, loader))
    loader.exec_module(module)
    return module


class Clock:
    """Time that passes only when somebody waits."""

    def __init__(self):
        self.now = 0.0

    def time(self):
        return self.now

    def sleep(self, seconds):
        self.now += seconds


def node(label, middle, kind="android.widget.TextView", described=False):
    x, y = middle
    text, description = ("", label) if described else (label, "")
    return (
        f"<node text={quoteattr(text)} content-desc={quoteattr(description)} class={quoteattr(kind)}"
        f' bounds="[{x - 40},{y - 20}][{x + 40},{y + 20}]" />'
    )


def screens(labels, explained):
    """The screens in order: (name, its nodes, what is to be tapped on it)."""
    # Things that are on the screen and must not be taken for a control.
    chat = node("Ana: see you tomorrow", (300, 700))
    walk = [
        ("chats", [chat, node(labels["more_options"], PLACES["more_options"], "android.widget.ImageView", True)], "more_options"),
        ("menu", [node("New group", (400, 200)), node(labels["linked_devices"], PLACES["linked_devices"])], "linked_devices"),
        ("devices", [node(labels["link_device"], PLACES["link_device"], "android.widget.Button")], "link_device"),
    ]
    if explained:
        walk.append(("explained", [node(labels["ok"], PLACES["ok"], "android.widget.Button")], "ok"))
    walk.append(("scanner", [node(labels["with_number"], PLACES["with_number"])], "with_number"))
    return walk


class Android:
    """The made-up container, in a directory of its own."""

    def __init__(self, tmp, labels=ENGLISH, explained=False, running=True, packages=("com.whatsapp",), container="waydroid"):
        self.link = load()
        self.dir = tempfile.mkdtemp(prefix="android-", dir=tmp)
        self.path = os.path.join(self.dir, "bin")
        here = self.dir
        self.write("status", "Session:\t%s\nContainer:\tRUNNING\n" % ("RUNNING" if running else "STOPPED"))
        self.write("apps", "".join(f"Name: App\npackageName: {name}\ncategories:\n" for name in ("com.android.settings", *packages)))
        self.write("packages", "".join(f"package:{name}\n" for name in ("com.android.settings", *packages)))
        self.write("now", "home\n")
        self.write("modes", "")
        taps = []
        walk = screens(labels, explained)
        for (name, nodes, control), following in zip(walk, [step[0] for step in walk[1:]] + ["code"]):
            self.screen(name, nodes)
            taps.append("%s %d %d %s\n" % (name, *PLACES[control], following))
        self.screen("home", [node("Clock", (100, 100))])
        self.screen("code", [node("Enter code", (300, 300)), node("", FIELD, "android.widget.EditText"), node("", (200, 640), "android.widget.EditText")])
        self.write("taps", "".join(taps))
        # What runs inside the container finds these before anything else.
        fake = {
            "uiautomator": f'cat "{here}/screen-$(cat "{here}/now")" > "$2"\nstat -c %a "$2" >> "{here}/modes"',
            "input": (
                f'[ "$1" = tap ] || exit 0\nnow=$(cat "{here}/now")\n'
                f'while read -r screen x y next; do\n'
                f'    [ "$screen $x $y" = "$now $2 $3" ] && echo "$next" > "{here}/now"\n'
                f'done < "{here}/taps"'
            ),
            "am": f'echo home > "{here}/now"',
            "monkey": f'echo chats > "{here}/now"',
            "pm": f'cat "{here}/packages"',
        }
        if container:
            fake[container] = (
                f'case "$1 $2" in\n    "status ") cat "{here}/status" ;;\n    "app list") cat "{here}/apps" ;;\n'
                f'    "app launch") ;;\n    "shell --") shift 2; exec "$@" ;;\n    *) exit 9 ;;\nesac'
            )
        tools(self.path, real=("sh", "cat", "rm", "stat"), fake=fake)
        self.link.DUMP = os.path.join(here, "dump.xml")
        self.link.OLD_DUMP = os.path.join(here, "old-dump.xml")
        self.link.LABELS_FILE = os.path.join(here, "labels.json")
        # What an earlier version could have left.
        self.write("old-dump.xml", "<hierarchy />")

    def write(self, name, text):
        with open(os.path.join(self.dir, name), "w", encoding="utf-8") as f:
            f.write(text)

    def screen(self, name, nodes):
        self.write(f"screen-{name}", '<?xml version="1.0" encoding="UTF-8"?><hierarchy rotation="0">' + "".join(nodes) + "</hierarchy>")

    def run(self, *arguments, uid=0, env=None):
        """Runs the helper. What it said (output, errors) and how it ended:
        nothing, or what it gave to sys.exit."""
        out, err, end = io.StringIO(), io.StringIO(), None
        environment = {"PATH": self.path, "LC_ALL": "C.UTF-8", **(env or {})}
        with (
            mock.patch.dict(os.environ, environment, clear=True),
            mock.patch.object(os, "geteuid", lambda: uid),
            mock.patch.object(self.link, "time", Clock()),
            mock.patch.object(sys, "argv", ["confluence-android-link", *arguments]),
            contextlib.redirect_stdout(out),
            contextlib.redirect_stderr(err),
        ):
            try:
                self.link.main()
            except SystemExit as e:
                end = e.code
        return out.getvalue(), err.getvalue(), end

    def done(self, *names):
        """The calls of these programs, in order."""
        if not os.path.exists(os.path.join(self.path, "calls")):
            return []
        return [call for call in calls(self.path) if call.split()[0] in names]

    def is_clean(self):
        """No picture of the screen is left, and nobody else could read one."""
        modes = open(os.path.join(self.dir, "modes")).read().split()
        return not os.path.exists(self.link.DUMP) and not os.path.exists(self.link.OLD_DUMP) and set(modes) <= {"600"}


def tapped(*controls):
    return ["input tap %d %d" % PLACES[control] for control in controls]


def check_walk(tmp):
    """The code is typed where it belongs, in both languages, with and without
    the screen that explains the feature."""
    for labels in (ENGLISH, SPANISH):
        for explained in (False, True):
            android = Android(tmp, labels, explained)
            out, err, end = android.run("type", CODE)
            assert (out, err, end) == ("typed\n", "", None), (out, err, end)
            controls = [name for name in PLACES if explained or name != "ok"]
            wanted = [*tapped(*controls), "input tap %d %d" % FIELD, f"input text {CODE.upper()}"]
            assert android.done("input") == wanted, android.done("input")
            assert android.done("am") == ["am force-stop com.whatsapp"], android.done("am")
            assert android.is_clean()


def check_lost(tmp):
    """A control that is not found ends it with its name. Nothing is typed,
    and no picture of the screen stays."""
    for missing in ("more_options", "linked_devices", "link_device", "with_number"):
        android = Android(tmp, {**ENGLISH, missing: "Something else"})
        out, _, end = android.run("type", CODE)
        assert out == "" and end == f"could not find the '{missing}' control in WhatsApp", (out, end)
        assert not [call for call in android.done("input") if "text" in call]
        assert android.is_clean()

    # The same when a command hangs half way.
    android = Android(tmp)
    with mock.patch.object(android.link, "tap", side_effect=subprocess.TimeoutExpired("waydroid", 30)):
        try:
            android.run("type", CODE)
            raise AssertionError("it went on")
        except subprocess.TimeoutExpired:
            pass
    assert android.is_clean()


def check_labels(tmp):
    """The labels file adds a language. One that is of no use is said and left
    alone, and the languages that are built in go on working."""
    more = {name: [label] for name, label in GERMAN.items()}
    android = Android(tmp, GERMAN, True)
    assert android.run("type", CODE)[2] == "could not find the 'more_options' control in WhatsApp"
    android = Android(tmp, GERMAN, True)
    android.write("labels.json", json.dumps(more))
    assert android.run("type", CODE) == ("typed\n", "", None)
    android = Android(tmp, SPANISH)
    android.write("labels.json", json.dumps(more))
    assert android.run("type", CODE) == ("typed\n", "", None)

    # The variable names another file, for whoever tries one out as root.
    android = Android(tmp, GERMAN, True)
    android.write("mine.json", json.dumps(more))
    mine = os.path.join(android.dir, "mine.json")
    assert android.run("type", CODE, env={"CONFLUENCE_ANDROID_LABELS": mine}) == ("typed\n", "", None)

    # An empty label would be found in anything on the screen.
    for text in ("{", "[]", '{"ok": "OK"}', '{"ok": [""]}', '{"ok": [" "]}', '{"ok": [1]}'):
        android = Android(tmp)
        android.write("labels.json", text)
        out, err, end = android.run("type", CODE)
        assert (out, end) == ("typed\n", None), (text, out, err, end)
        assert err.startswith(f"ignoring {android.link.LABELS_FILE}: "), (text, err)


def check_example(tmp):
    """The labels file that the README shows is one the helper takes."""
    with open(os.path.join(ROOT, "README.md"), encoding="utf-8") as f:
        text = f.read()
    link = load()
    assert link.LABELS_FILE in text
    (example,) = re.findall(r"```json\n(.*?)```", text, re.S)
    example = json.loads(example)
    assert set(example) == set(link.LABELS), example
    android = Android(tmp, {name: labels[0] for name, labels in example.items()}, True)
    android.write("labels.json", json.dumps(example))
    assert android.run("type", CODE) == ("typed\n", "", None)


def check_refusals(tmp):
    """What cannot work is said before anything is touched."""
    android = Android(tmp)
    assert "needs root" in android.run("type", CODE, uid=1000)[2]
    for code in ("", "abcd123", "abcd12345", "abcd 123", "abcd12$(", "abcd-1234"):
        assert android.run("type", code)[2] == "the pairing code is eight letters and digits", code
    assert android.done("waydroid", "input", "am", "monkey", "pm") == []

    # The last one only sounds like it.
    absent = ({"running": False}, {"container": None}, {"packages": ()}, {"packages": ("com.whatsapp.clone",)})
    for android in (Android(tmp, **about) for about in absent):
        assert "not running or WhatsApp is not installed" in android.run("type", CODE)[2]
        assert android.done("input", "am", "monkey") == []
    assert "type CODE" in Android(tmp).run("paint")[2]


def check_status(tmp):
    """What the app is told before it offers to do this."""

    def status(**about):
        out, err, end = Android(tmp, **about).run("status", uid=1000)
        assert err == "" and end is None and out.count("\n") == 1, (out, err, end)
        return json.loads(out)

    assert status() == {"tool": "waydroid", "running": True, "package": "com.whatsapp"}
    assert status(container="andromeda") == {"tool": "andromeda", "running": True, "package": "com.whatsapp"}
    assert status(packages=("com.whatsapp.w4b",))["package"] == "com.whatsapp.w4b"
    assert status(packages=("com.whatsapp.clone",))["package"] is None
    assert status(running=False) == {"tool": "waydroid", "running": False, "package": None}
    assert status(container=None) == {"tool": None, "running": False, "package": None}


def check_launch(tmp):
    android = Android(tmp)
    assert android.run("launch", uid=1000) == ("", "", None)
    assert android.done("waydroid")[-1] == "waydroid app launch com.whatsapp"
    assert android.run("launch", uid=1000)[2] is None
    assert Android(tmp, packages=()).run("launch", uid=1000)[2] == "WhatsApp for Android could not be opened"


def main():
    tmp = tempfile.mkdtemp(prefix="confluence-android-", dir=os.environ.get("TMPDIR", "/var/tmp"))
    try:
        for check in (check_walk, check_lost, check_labels, check_example, check_refusals, check_status, check_launch):
            check(tmp)
        print("android link test: ok")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
