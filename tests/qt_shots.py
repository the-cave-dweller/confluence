#!/usr/bin/env python3
"""Runs the Qt interface off screen against a throwaway daemon, drives it from
the inside (tests/qt_tour.qml) and saves screenshots.

Nothing touches the real desktop, session bus, home directory or accounts:
there is no display, the bus address leads nowhere and HOME is a new folder.
Nor does it reach a real camera, microphone or sound card: it fails if a
program of the run holds one open.

    python3 tests/qt_shots.py OUT_DIR [--size 400x760]... [--scene absent|bubbles|calls|camera|conversation|demo|details|full|groups|leave|limited|linking|looks|media|messages|older|photos|replaced|rows|sends|settings|signin|states|stickers|tabs|trouble|voice|window|writing]...
                              [--scheme dark|light] [--motion on|off] [--lang es_MX.UTF-8]
                              [--bin DIR] [--app BINARY] [--daemon BINARY] [--older-service]

Scenes: `demo`, `conversation`, `linking` and `sends` use the real daemon with its
demo account; the others use tests/qt_fake_daemon.py, which has more networks and
contacts nothing. `bubbles` is what is inside one: who it is from, what it
quotes, its files with their words, what others gave it, and where its links
lead, which is only asked for once the user wants it; `sends` is the same with
what the demo account has, and with what waits to be sent or did not leave. `groups`
is what a conversation looks like as a whole, in light and in dark whatever
--scheme says: the messages that belong together, every ready-made theme, the
patterns, the tails, the ticks and the day that is told while it is scrolled.
`conversation` goes from the header of one to its end: its menu, what waits to
be sent, which is there again after the interface was killed, what is new and
what has nothing; `states` is the same with networks that go away. In
`leave` things are left half done and found again; in `trouble` that daemon
fails, goes away and comes back. `media` has files in every state, the viewer
and messages that are too wide, and is as narrow as a phone gets, and so is
`voice`, with voice messages in every state and the bar of the player; `messages`
is what can be done with one, what is sent and looked for; `writing` is the place
where one is written, with what the Enter key does, emoji and a recording that is
held, locked, paused and heard, and the page about the look; `stickers` is their
panel, the preview and the manager, by packs, by folders and all together, with
packs in every state on every network and some that are downloaded on the way; it
fails if any of their words is cut but the title of a pack. `photos` has albums
and better copies, and its chat gets another id; `older` has a daemon made before downloads were its business, and in `replaced` the
interface puts the real one in its place. `tabs` is the list of chats with
accounts of many networks, and then with one; in `absent` there is no daemon
until the user tries again, and then it takes its time. `rows` is what the rows
of that list say and what their menu does, the archive, the search over all the
chats, and the conversations and groups that begin there. `linking` begins with
no account and goes through every way to link one, which the daemon plays by
itself; in `signin` more goes wrong on the way, and WhatsApp for Android is on the
same device. `window` is about the window: its size, which is there again the next
time, the width of the list, the keys, what appears under the pointer, and what
is said when something fails. `details` is the page
about a chat, in the three places it has by the width of the window: people,
groups the user runs and others, what is done to them, and the links. `settings`
goes through every page of the settings and changes what is on them; in
`limited` the daemon has settings but neither the switches nor the storage, does
not say what a chat allows, knows no packs of stickers, and there is no camera. `calls` is a phone with two
cameras: calls that come and go, one more during another, and how they end. In
`camera` there is one. In `demo` there are three. All of them are patterns: it
fails if anything else was opened, or the system was asked for its cameras.

--motion starts the interface with that choice for the animations; without it
they follow the system, which says nothing here. `looks` makes its own choices.

--bin is a folder with `confluence-qt` and `confluenced`. Without it the
interface is the one of qt/build, and the daemon the one beside the interface
or else the one built last. The interface keeps the daemon it finds, instead
of replacing it with the one beside it, when the daemon lacks `transfers` and
with --older-service, which is for one made before the interface.

Needs python-pillow and gst-launch-1.0.
"""

import argparse
import glob
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tests"))
from daemon_smoke import Client, built, stage_sends, write_png  # noqa: E402

SCENES = ["absent", "bubbles", "calls", "camera", "conversation", "demo", "details", "full", "groups", "leave", "limited", "linking", "looks", "media", "messages", "older", "photos", "replaced", "rows", "sends", "settings", "signin", "states", "stickers", "tabs", "trouble", "voice", "window", "writing"]
SIZES = {scene: ["360x720", "1100x720"] for scene in ("bubbles", "calls", "camera", "conversation", "groups", "limited", "linking", "media", "messages", "photos", "rows", "sends", "settings", "signin", "states", "stickers", "tabs", "voice", "window", "writing")}
SIZES["details"] = ["360x720", "1100x720", "1300x720"]
# Those with the real daemon.
REAL = ("conversation", "demo", "linking", "sends")


# The cameras of a phone, each with a pattern of its own.
CAMERAS = [
    {"id": id_, "name": name, "facing": facing, "source": f"videotestsrc is-live=true pattern={pattern}"}
    for id_, name, facing, pattern in (("test.front", "Front Camera", "front", "ball"), ("test.back", "Back Camera 1", "back", "smpte"), ("test.back2", "Back Camera 2", "back", "snow"))
]
# How many of them each scene has. One where nothing is said.
MANY = {"demo": 3, "calls": 2, "settings": 2, "limited": 0}

# Plugins of GStreamer that look for cameras and sound cards as soon as they
# are loaded, and those that play into one or record from it.
DEVICE_PLUGINS = ("1394", "alsa", "dc1394", "decklink", "jack", "openal", "oss4", "ossaudio", "pipewire", "pulseaudio", "uvcgadget", "uvch264", "v4l2codecs", "video4linux2")


def plugins(home):
    """A folder with the plugins of this system that reach no device."""
    folder = os.path.join(home, "gstreamer")
    os.makedirs(folder)
    for path in glob.glob("/usr/lib/gstreamer-1.0/*.so") + glob.glob("/usr/lib64/gstreamer-1.0/*.so") + glob.glob("/usr/lib/*/gstreamer-1.0/*.so"):
        name = os.path.basename(path)
        if name.removeprefix("libgst").removesuffix(".so") not in DEVICE_PLUGINS and not os.path.lexists(os.path.join(folder, name)):
            os.symlink(path, os.path.join(folder, name))
    return folder


def environment(home, lang):
    env = {
        "HOME": home,
        "XDG_RUNTIME_DIR": os.path.join(home, "run"),
        "XDG_DATA_HOME": os.path.join(home, "data"),
        "XDG_CACHE_HOME": os.path.join(home, "cache"),
        "XDG_CONFIG_HOME": os.path.join(home, "config"),
        "TMPDIR": os.path.join(home, "tmp"),
        "PATH": os.environ["PATH"],
        "LANG": lang,
        "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent",
        "DBUS_SYSTEM_BUS_ADDRESS": "unix:path=/nonexistent",
        "QT_QPA_PLATFORM": "offscreen",
        "QT_QUICK_BACKEND": "software",
        "QT_QPA_PLATFORMTHEME": "",
        "QT_FORCE_STDERR_LOGGING": "1",
        "CONFLUENCE_DEMO": "1",
        "CONFLUENCE_LOG": "info",
        # No real microphone, camera or sound card.
        "CONFLUENCE_MICROPHONE": "audiotestsrc is-live=true wave=pink-noise volume=0.3",
        "CONFLUENCE_CAMERAS": json.dumps(CAMERAS[:1]),
        "CONFLUENCE_AUDIO_SINK": "fakesink sync=true",
        "GST_PLUGIN_SYSTEM_PATH_1_0": plugins(home),
        # The daemon that is there is the one to talk to.
        "CONFLUENCE_KEEP_SERVICE": "1",
    }
    # Files that are kept go to the last one.
    for name in ("run", "tmp", "Downloads"):
        os.makedirs(os.path.join(home, name), mode=0o700)
    return env


def leftovers(home):
    """Processes whose environment names this throwaway home."""
    mark = ("HOME=" + home).encode()
    found = []
    for pid in [int(name) for name in os.listdir("/proc") if name.isdigit()]:
        try:
            with open(f"/proc/{pid}/environ", "rb") as f:
                if mark in f.read().split(b"\0"):
                    found.append(pid)
        except OSError:
            pass
    return found


def devices(home):
    """The cameras and sound cards the processes of this home hold open."""
    held = set()
    for pid in leftovers(home):
        for fd in glob.glob(f"/proc/{pid}/fd/*"):
            try:
                path = os.readlink(fd)
            except OSError:
                continue
            if path.startswith(("/dev/video", "/dev/media", "/dev/snd/")):
                held.add(path)
    return held


def features(socket_path):
    """What the daemon says it can do."""
    return Client(socket_path).call("hello").get("features", [])


def stop(process):
    if process.poll() is None:
        process.send_signal(signal.SIGTERM)
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def when_linked(socket_path):
    """A client of the daemon, once the tour links the demo account."""
    client = Client(socket_path)
    client.wait_event(lambda e: e["event"] == "account" and e["account"]["state"]["state"] == "online", timeout=60)
    return client


def leave_sends(socket_path):
    """Messages that wait or did not leave, for longer than the tour takes."""
    client = when_linked(socket_path)
    time.sleep(1)
    stage_sends(client, 240)


def android(home, app):
    """A copy of the interface beside a helper that only writes down what it is
    told, on a device that has Android in it as far as this path goes."""
    folder = os.path.join(home, "with-android")
    os.makedirs(folder)
    said = os.path.join(folder, "said")
    for name, line in (("waydroid", "exit 1"), ("andromeda", "exit 1"), ("pkexec", 'exec "$@"'), ("confluence-android-link", f'echo "$@" >> "{said}"; [ "$1" != type ] || sleep 0.6')):
        path = os.path.join(folder, name)
        with open(path, "w") as f:
            f.write(f"#!/bin/sh\n{line}\n")
        os.chmod(path, 0o755)
    return shutil.copy(app, os.path.join(folder, "confluence-qt")), folder, said


def fill_library(socket_path, home):
    """Gives the demo account a few stickers."""
    client = when_linked(socket_path)
    account = client.call("list_accounts")["accounts"][0]["id"]
    time.sleep(1)
    client.call("save_sticker", account=account, chat="family", message="demo-sticker")
    pack = os.path.join(home, "Colours")
    os.makedirs(pack)
    colours = [(220, 60, 60), (60, 160, 60), (60, 90, 220), (230, 180, 40), (150, 70, 200), (40, 180, 190)]
    for i, (r, g, b) in enumerate(colours):
        write_png(os.path.join(pack, f"{i}.png"), 96 + 16 * i, 96, (r, g, b, 255))
    assert client.call("import_stickers", path=pack)["count"] == len(colours)


def run(options, scene, size):
    out = os.path.join(os.path.abspath(options.out), f"{scene}-{size}-{options.scheme}" + (f"-motion-{options.motion}" if options.motion else ""))
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    width, height = size.split("x")
    home = tempfile.mkdtemp(prefix="confluence-qt-", dir="/var/tmp")
    processes = []
    code = 1
    try:
        env = environment(home, options.lang)
        env["CONFLUENCE_CAMERAS"] = json.dumps(CAMERAS[:MANY.get(scene, 1)])
        if scene == "trouble":
            env["FAKE_TROUBLE"] = "1"
        if scene in ("older", "replaced"):
            env["FAKE_OLDER"] = "1"
        if scene in ("absent", "rows", "settings", "states", "tabs", "window"):
            env["FAKE_NETWORKS"] = "1"
        if scene == "settings":
            env["FAKE_STORED"] = "1"
        if scene == "photos":
            env["FAKE_PHOTOS"] = "1"
        if scene == "bubbles":
            env["FAKE_BUBBLES"] = "1"
        if scene == "groups":
            env["FAKE_GROUPS"] = "1"
        if scene == "stickers":
            env["FAKE_PACKS"] = "1"
        if scene == "limited":
            env["FAKE_WITHOUT"] = "switches,storage,caps,chat_actions,packs"
        if scene in ("details", "limited"):
            env["FAKE_PEOPLE"] = "1"
        if scene == "signin":
            env["FAKE_NOBODY"] = "1"
        if scene == "window" and int(width) >= 700:
            # Off screen no button knows that the pointer is over it.
            env["QT_QUICK_CONTROLS_HOVER_ENABLED"] = "1"
        if scene == "linking":
            env["CONFLUENCE_DEMO_LINKING"] = "1"
        if scene == "absent":
            env.update(FAKE_KEPT="signal", FAKE_SLOW="1.5")
        if scene == "replaced":
            del env["CONFLUENCE_KEEP_SERVICE"]
            env["CONFLUENCE_SHOW_ALL_ROWS"] = "1"
            env["PATH"] = os.path.dirname(options.daemon) + os.pathsep + env["PATH"]
        # A new home has no list of GStreamer's plugins; making it takes a while.
        subprocess.run(["gst-inspect-1.0", "opusenc"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=60)
        socket_path = os.path.join(env["XDG_RUNTIME_DIR"], "confluence", "daemon.sock")
        data = os.path.join(home, "made-up")
        command = [options.daemon] if scene in REAL else [sys.executable, os.path.join(ROOT, "tests", "qt_fake_daemon.py"), socket_path, data]
        # The tour writes this one when it wants the daemon to be there.
        wanted = os.path.join(home, "daemon-wanted")
        # And this one to be killed, once: a second round goes on after it.
        end = os.path.join(home, "kill-wanted")
        # The same after an end of its own.
        again = os.path.join(home, "again-wanted")

        def start_daemon():
            with open(os.path.join(out, "daemon.log"), "w") as log:
                processes.append(subprocess.Popen(command, env=env, stdout=log, stderr=log, stdin=subprocess.DEVNULL))

        if scene != "absent":
            start_daemon()
        deadline = time.time() + 60
        while scene != "absent" and not os.path.exists(socket_path):
            if processes[0].poll() is not None or time.time() > deadline:
                raise RuntimeError("the daemon did not start, see " + out + "/daemon.log")
            time.sleep(0.1)
        if scene in REAL:
            fills, given = (leave_sends, (socket_path,)) if scene == "sends" else (fill_library, (socket_path, home))
            # Here the accounts are not those with the chats that are filled.
            if scene != "linking":
                threading.Thread(target=fills, args=given, daemon=True).start()
            if "transfers" in features(socket_path) and not options.older_service:
                del env["CONFLUENCE_KEEP_SERVICE"]

        # As in Plasma: the accent of its colour scheme is the default one.
        os.makedirs(os.path.join(env["XDG_CONFIG_HOME"], "confluence"), exist_ok=True)
        look = os.path.join(env["XDG_CONFIG_HOME"], "confluence", "appearance.json")
        if options.motion:
            with open(look, "w") as f:
                json.dump({"motion": options.motion}, f)
        if scene == "looks":
            env["XDG_CURRENT_DESKTOP"] = "KDE"
            with open(os.path.join(env["XDG_CONFIG_HOME"], "kdeglobals"), "w") as f:
                f.write("[Colors:Selection]\nBackgroundNormal=200,60,140\n")
        app_env = {
            **env,
            "CONFLUENCE_QT_TOUR": os.path.join(ROOT, "tests", "qt_tour.qml"),
            "CONFLUENCE_QT_TOUR_OUT": out,
            "CONFLUENCE_QT_TOUR_SCENE": scene,
            "CONFLUENCE_QT_TOUR_SCHEME": options.scheme,
            "CONFLUENCE_QT_TOUR_WIDTH": width,
            "CONFLUENCE_QT_TOUR_HEIGHT": height,
            "CONFLUENCE_QT_TOUR_NARROW": "1" if int(width) < 700 else "0",
            "CONFLUENCE_QT_TOUR_LOOK": look,
            "CONFLUENCE_QT_TOUR_MOTION": options.motion or "",
            "CONFLUENCE_QT_TOUR_PLASMA": os.path.join(env["XDG_CONFIG_HOME"], "kdeglobals"),
            "CONFLUENCE_QT_TOUR_PHOTO": os.path.join(data, "photo.jpg"),
            "CONFLUENCE_QT_TOUR_LOG": os.path.join(out, "daemon.log"),
            "CONFLUENCE_QT_TOUR_SAID": os.path.join(out, "app.log"),
            "CONFLUENCE_QT_TOUR_WANTED": wanted,
            "CONFLUENCE_QT_TOUR_KILL": end,
            "CONFLUENCE_QT_TOUR_AGAIN": again,
            "CONFLUENCE_QT_TOUR_DRAFTS": os.path.join(home, ".local", "state", "confluence", "drafts-qt.json"),
            "CONFLUENCE_QT_TOUR_ROUND": "1",
        }

        program = options.app
        if scene == "signin":
            program, folder, app_env["CONFLUENCE_QT_TOUR_ANDROID"] = android(home, options.app)
            app_env["PATH"] = folder + os.pathsep + app_env["PATH"]

        def start_app():
            with open(os.path.join(out, "app.log"), "a") as log:
                processes.append(subprocess.Popen([program], env=app_env, stdout=log, stderr=log, stdin=subprocess.DEVNULL))
            return processes[-1]

        app = start_app()
        # The demo account takes its time to call and to answer.
        deadline = time.time() + (300 if scene in REAL else 180)
        held = set()
        while app.poll() is None or (app.returncode == 0 and app_env["CONFLUENCE_QT_TOUR_ROUND"] == "1" and os.path.exists(again)):
            if time.time() > deadline:
                raise TimeoutError("the interface did not end, see " + out + "/app.log")
            held |= devices(home)
            if scene == "absent" and len(processes) == 1 and os.path.exists(wanted):
                start_daemon()
            if app_env["CONFLUENCE_QT_TOUR_ROUND"] == "1" and (os.path.exists(end) or (app.poll() is not None and os.path.exists(again))):
                app.kill()
                app.wait()
                app_env["CONFLUENCE_QT_TOUR_ROUND"] = "2"
                app = start_app()
            time.sleep(0.3)
        code = app.returncode
        if scene == "replaced":
            # The one the interface started stays after it.
            if processes[0].poll() != 0:
                print("the older daemon was not asked to leave")
                code = code or 1
            else:
                Client(socket_path).call("quit")
                until = time.time() + 10
                while leftovers(home) and time.time() < until:
                    time.sleep(0.1)
        if held:
            print("a real device was open:", ", ".join(sorted(held)))
            code = code or 1
        if scene == "looks":
            with open(look) as f:
                saved = json.load(f)
            wanted = {"scheme": "dark", "accent": "#123456", "text_percent": 130, "radius": 4, "bubble_mine": None, "motion": "system", "media_motion": None,
                      "network_mark": "badge", "compact": False, "preset": None, "pattern": "doodles", "tails": "drawn", "time_always": False, "dim": 0, "other": "kept"}
            if any(saved.get(key, "missing") != value for key, value in wanted.items()):
                print("the appearance file is not as expected:", saved)
                code = 1
    finally:
        for process in reversed(processes):
            stop(process)
        for pid in leftovers(home):
            print(f"qt shots: ending leftover process {pid}")
            code = code or 2
            try:
                os.kill(pid, signal.SIGTERM)
            except OSError:
                pass
        shutil.rmtree(home, ignore_errors=True)
    with open(os.path.join(out, "app.log")) as f:
        log = f.read()
    # The interface goes on after these, without what it was doing.
    if re.search(r"^qrc:.*(TypeError|ReferenceError|Binding loop|Unable to assign)", log, re.M):
        print("the interface has errors of its own")
        code = code or 1
    started = re.findall(r"camera on: (.*)", log)
    if "asking the system for its cameras" in log or any("(videotestsrc is-live=true " not in line for line in started):
        print("it went for a real camera")
        code = code or 1
    if len(started) != log.count("camera off"):
        print("a camera was left on")
        code = code or 1
    if scene in ("calls", "camera", "demo") and not started:
        print("no camera was used")
        code = code or 1
    print(f"{scene} {size} {options.scheme}: exit {code}, {len([n for n in os.listdir(out) if n.endswith('.png')])} screenshots in {out}")
    if log:
        print(log.rstrip())
    return code


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("out")
    parser.add_argument("--size", action="append")
    parser.add_argument("--scene", action="append", choices=SCENES)
    parser.add_argument("--scheme", default="dark", choices=["dark", "light"])
    parser.add_argument("--motion", choices=["on", "off"])
    parser.add_argument("--lang", default="es_MX.UTF-8")
    parser.add_argument("--bin")
    parser.add_argument("--app")
    parser.add_argument("--daemon")
    parser.add_argument("--older-service", action="store_true")
    options = parser.parse_args()
    options.app = os.path.abspath(options.app or os.path.join(options.bin or os.path.join(ROOT, "qt", "build"), "confluence-qt"))
    if not options.daemon:
        beside = os.path.join(options.bin or os.path.dirname(options.app), "confluenced")
        options.daemon = beside if options.bin or os.path.exists(beside) else built("confluenced")
    options.daemon = os.path.abspath(options.daemon)
    codes = [run(options, scene, size) for scene in options.scene or SCENES for size in options.size or SIZES.get(scene, ["400x760", "1100x720"])]
    return max(codes)


if __name__ == "__main__":
    sys.exit(main())
