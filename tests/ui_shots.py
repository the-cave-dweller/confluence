#!/usr/bin/env python3
"""Runs the daemon and the app on a private X server, bus and HOME with the
demo account, drives a few steps with xdotool and saves screenshots.

Nothing touches the real desktop, session bus or home directory, nor a real
camera, microphone or sound card.

    python3 tests/ui_shots.py [--older-service] OUT_DIR [WIDTHxHEIGHT] [LANG] [BIN_DIR]

BIN_DIR holds `confluenced` and `confluence`; without it each is the one that
was built last, release or debug. `cargo test` builds neither: run
`cargo build` first.

--older-service is for a `confluenced` made before the interface next to it:
the interface keeps it instead of replacing it with the one installed. Such a
service has no samples and tells nothing of its downloads; what is tried then
is that a file it lacks comes at a tap, that the menu of a message offers only
what that service can do, and that the settings say how to get a newer one.
CONFLUENCE_SHOTS_MOTION=off|on sets the animations; without it they follow the
system.

Needs Xvfb, xdotool, dbus-run-session and PyGObject with GTK 4.
"""

import argparse
import ctypes
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tests"))
from daemon_smoke import Client, built, write_png  # noqa: E402
import xwd2png  # noqa: E402


APP = "app.confluence.Confluence"
# Stand in for the camera, the microphone and the sound card.
TEST_SOURCES = {
    "CONFLUENCE_CAMERA": "videotestsrc is-live=true pattern=ball",
    "CONFLUENCE_MICROPHONE": "audiotestsrc is-live=true wave=pink-noise volume=0.3",
    "CONFLUENCE_AUDIO_SINK": "fakesink sync=true",
}
# Where the first sticker of the panel sits: from the left edge, and up
# from the bottom edge.
HELD = (58, 128)
# The WhatsApp and Telegram rows of the protocol list, down from the top of
# the dialog.
ROWS = (200, 260)
# The narrowest phone: no message may ask for more width than it has.
NARROWEST = 360
# The samples of the chat `media` that come by themselves.
SAMPLES = ("m-photo", "m-voice-1", "m-voice-2", "m-video", "m-song")
# Where they are, at 400x760 and at 1100x720: turns of the wheel up from the
# end of the conversation, and the place of the button or the picture then.
PLACES = {
    "narrow": {
        "m-photo": (12, 166, 330), "m-voice-1": (12, 46, 526), "m-video": (6, 166, 301), "m-song": (6, 46, 461),
        "m-flaky": (0, 100, 404), "m-big": (0, 166, 544),
    },
    "wide": {
        "m-photo": (12, 524, 200), "m-voice-1": (12, 394, 404), "m-video": (6, 524, 205), "m-song": (6, 394, 372),
        "m-flaky": (0, 440, 349), "m-big": (0, 524, 497),
    },
}
# The bar of the player takes this height, and the button of the speed comes
# this far after the one that plays.
PLAYER_BAR = 46
SPEED = {"narrow": 270, "wide": 298}
# What a new day in the middle of the samples takes: they are some hours old,
# so that once a day midnight falls between them.
DAY_ROW = 37
# The middle of the sticker of the chat `family` while it is the last message:
# from the left edge, at the same two sizes, and up from the bottom edge.
STICKER = {"narrow": (77, 170), "wide": (425, 170)}
# The quotes in two messages of the chat `ana` as it opens: the first one's
# original is some pages up, the other's never comes.
QUOTES = {
    "narrow": {"I would go back there today": (210, 158), "And that evening we missed it": (120, 362)},
    "wide": {"I would go back there today": (870, 118), "And that evening we missed it": (470, 320)},
}
# The last message when it is a line of the other side, and the line of ours
# above it: from the left edge, and up from the bottom edge.
THEIRS = {"narrow": (60, 124), "wide": (400, 120)}
# The row of tabs of the chat list: how far up from the bottom edge it is, or
# down from the top one, and where its buttons are. The toggles are where they
# come to once the row is scrolled to its end. An account is in the row below.
TABS = {
    "narrow": {"row": -28, "whatsapp": 185, "unread": 276, "groups": 353, "accounts": -28, "second": 270, "show all": (200, 452)},
    "wide": {"row": 70, "whatsapp": 185, "unread": 171, "groups": 247, "accounts": 108, "second": 240, "show all": (145, 500)},
}
MINE = {"narrow": (360, 183), "wide": (990, 179)}
MPRIS = "org.mpris.MediaPlayer2.confluence"


# Another program where somebody copied a link, or, with the name of a file, a
# picture of a web page: both come with their address, as a list of files and
# as a text.
COPIED = """
import sys

import gi

gi.require_version("Gdk", "4.0")
gi.require_version("Gtk", "4.0")
from gi.repository import Gdk, GLib, GObject, Gtk

Gtk.init()
address = sys.argv[1].encode()
parts = [Gdk.ContentProvider.new_for_value(GObject.Value(Gdk.Texture, Gdk.Texture.new_from_filename(name))) for name in sys.argv[2:]]
for mime, data in (("text/uri-list", address + b"\\r\\n"), ("text/plain;charset=utf-8", address), ("text/plain", address)):
    parts.append(Gdk.ContentProvider.new_for_bytes(mime, GLib.Bytes.new(data)))
Gdk.Display.get_default().get_clipboard().set_content(Gdk.ContentProvider.new_union(parts))
print("copied", flush=True)
GLib.MainLoop().run()
"""

BUS_CONFIG = """<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir={dir}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"""


def sweep(home):
    """Ends every process still attached to the private bus of a run."""
    try:
        with open(os.path.join(home, "bus")) as f:
            bus = ("DBUS_SESSION_BUS_ADDRESS=" + f.read().strip()).encode()
    except OSError:
        return
    for pid in [int(name) for name in os.listdir("/proc") if name.isdigit()]:
        if pid == os.getpid():
            continue
        try:
            with open(f"/proc/{pid}/environ", "rb") as f:
                attached = bus in f.read().split(b"\0")
        except OSError:
            continue
        if attached:
            print(f"ui shots: ending leftover process {pid}")
            try:
                os.kill(pid, signal.SIGTERM)
            except OSError:
                pass


def real_devices(pid):
    """The cameras and sound cards a process holds open."""
    folder = f"/proc/{pid}/fd"
    held = []
    for name in os.listdir(folder):
        try:
            held.append(os.readlink(os.path.join(folder, name)))
        except OSError:
            continue
    return [path for path in held if path.startswith(("/dev/video", "/dev/snd/"))]


class Relay:
    """Stands between the program and the service. What the program asks for is
    kept, and it can be told something the service did not say."""

    def __init__(self, service, own):
        self.service, self.near = service, None
        self.asked = []
        self.telling = threading.Lock()
        os.makedirs(os.path.dirname(own), mode=0o700)
        self.server = socket.socket(socket.AF_UNIX)
        self.server.bind(own)
        self.server.listen()
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            self.near, _ = self.server.accept()
            far = socket.socket(socket.AF_UNIX)
            far.connect(self.service)
            for work in (self.up, self.down):
                threading.Thread(target=work, args=(self.near, far), daemon=True).start()

    def up(self, near, far):
        try:
            for line in near.makefile("rb"):
                self.asked.append(json.loads(line)["body"])
                far.sendall(line)
            far.shutdown(socket.SHUT_WR)
        except OSError:
            pass  # one of the two has ended

    def down(self, near, far):
        try:
            for line in far.makefile("rb"):
                with self.telling:
                    near.sendall(line)
            near.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass

    def tell(self, event, **about):
        line = json.dumps({"t": "ev", "body": {"event": event, **about}}).encode() + b"\n"
        with self.telling:
            self.near.sendall(line)

    def requests(self, method):
        return [body for body in self.asked if body["method"] == method]


class CloseMessage(ctypes.Structure):
    """An X client message, with the room every X event takes."""

    _fields_ = [
        ("type", ctypes.c_int),
        ("serial", ctypes.c_ulong),
        ("send_event", ctypes.c_int),
        ("display", ctypes.c_void_p),
        ("window", ctypes.c_ulong),
        ("message_type", ctypes.c_ulong),
        ("format", ctypes.c_int),
        ("data", ctypes.c_long * 5),
        ("rest", ctypes.c_long * 12),
    ]


def close_window(display, window):
    """Asks a window to close, as its button does. The way of xdotool goes
    through a window manager, and there is none here."""
    x11 = ctypes.CDLL("libX11.so.6")
    x11.XOpenDisplay.restype = ctypes.c_void_p
    x11.XInternAtom.restype = ctypes.c_ulong
    x11.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
    x11.XSendEvent.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_long, ctypes.c_void_p]
    x11.XCloseDisplay.argtypes = [ctypes.c_void_p]
    connection = x11.XOpenDisplay(display.encode())
    assert connection, f"no X server at {display}"
    message = CloseMessage(type=33, window=int(window), format=32)
    message.message_type = x11.XInternAtom(connection, b"WM_PROTOCOLS", 0)
    message.data[0] = x11.XInternAtom(connection, b"WM_DELETE_WINDOW", 0)
    x11.XSendEvent(connection, int(window), 0, 0, ctypes.byref(message))
    x11.XCloseDisplay(connection)


def main():
    parser = argparse.ArgumentParser(description="Screenshots of the interface with the demo account.")
    parser.add_argument("out")
    parser.add_argument("size", nargs="?", default="400x760")
    parser.add_argument("lang", nargs="?", default="es_ES.UTF-8")
    parser.add_argument("bins", nargs="?")
    parser.add_argument("--older-service", action="store_true")
    args = parser.parse_args()
    out, size = os.path.abspath(args.out), args.size
    motion = os.environ.get("CONFLUENCE_SHOTS_MOTION")
    if motion not in (None, "on", "off"):
        parser.error("CONFLUENCE_SHOTS_MOTION is on or off")
    daemon, app = built("confluenced", args.bins), built("confluence", args.bins)
    width, height = (int(v) for v in size.split("x"))
    os.makedirs(out, exist_ok=True)

    if "CONFLUENCE_SHOTS_HOME" not in os.environ:
        # A private session bus keeps GApplication and notifications off the
        # real one. Services the bus starts on demand inherit the bus's own
        # environment, so the bus itself gets the private home and no display:
        # with the real ones, a desktop portal started by it would open on the
        # real desktop and outlive the run.
        home = tempfile.mkdtemp(prefix="confluence-ui-", dir="/var/tmp")
        os.makedirs(os.path.join(home, "run"), mode=0o700)
        env = {
            "HOME": home,
            "XDG_RUNTIME_DIR": os.path.join(home, "run"),
            "XDG_DATA_HOME": os.path.join(home, "data"),
            "XDG_CACHE_HOME": os.path.join(home, "cache"),
            "XDG_CONFIG_HOME": os.path.join(home, "config"),
            "PATH": os.environ["PATH"],
            "CONFLUENCE_SHOTS_HOME": home,
        }
        if motion:
            env["CONFLUENCE_SHOTS_MOTION"] = motion
        # The bus gets a configuration of its own, without service folders:
        # it can start nothing on demand. With the session's usual ones a
        # desktop's own services (KDE's kded and friends) come up on this bus,
        # and programs that look for the session through them find this one.
        config = os.path.join(home, "bus.conf")
        with open(config, "w") as f:
            f.write(BUS_CONFIG.format(dir=os.path.join(home, "run")))
        try:
            return subprocess.call(["dbus-run-session", "--config-file=" + config, "--", sys.executable, *sys.argv], env=env)
        finally:
            sweep(home)
            shutil.rmtree(home, ignore_errors=True)

    home = os.environ["CONFLUENCE_SHOTS_HOME"]
    print("ui shots: running", daemon, "and", app, flush=True)
    # For the outer process, which ends whatever is still attached to this bus.
    with open(os.path.join(home, "bus"), "w") as f:
        f.write(os.environ["DBUS_SESSION_BUS_ADDRESS"])
    fbdir = os.path.join(home, "fb")
    os.makedirs(fbdir)
    env = {
        "HOME": home,
        "XDG_RUNTIME_DIR": os.path.join(home, "run"),
        "XDG_DATA_HOME": os.path.join(home, "data"),
        "XDG_CACHE_HOME": os.path.join(home, "cache"),
        "XDG_CONFIG_HOME": os.path.join(home, "config"),
        # The icons of this tree, wherever the programs were copied to.
        "XDG_DATA_DIRS": os.path.join(ROOT, "data") + ":/usr/local/share:/usr/share",
        "PATH": os.environ["PATH"],
        "DBUS_SESSION_BUS_ADDRESS": os.environ["DBUS_SESSION_BUS_ADDRESS"],
        "GDK_BACKEND": "x11",
        "GSK_RENDERER": "cairo",
        "LANG": args.lang,
        "CONFLUENCE_DEMO": "1",
        "CONFLUENCE_LOG": "info",
        "GTK_A11Y": "none",
        # No desktop portal: nothing gets started on the bus behind our back.
        "GTK_USE_PORTAL": "0",
        "GDK_DEBUG": "no-portals",
        "ADW_DISABLE_PORTAL": "1",
        # Nor is there anybody who keeps what the toolkit's file dialog saves.
        "GSETTINGS_BACKEND": "memory",
        # What downloads by itself does not depend on this machine's network.
        "CONFLUENCE_METERED": "0",
        "CONFLUENCE_CLEAN_START": "0",
        **TEST_SOURCES,
    }
    if args.older_service:
        env["CONFLUENCE_KEEP_SERVICE"] = "1"
    # No window buttons, as on a phone shell.
    os.makedirs(os.path.join(env["XDG_CONFIG_HOME"], "gtk-4.0"))
    with open(os.path.join(env["XDG_CONFIG_HOME"], "gtk-4.0", "settings.ini"), "w") as f:
        f.write("[Settings]\ngtk-decoration-layout=:\n")
    if motion:
        os.makedirs(os.path.join(env["XDG_CONFIG_HOME"], "confluence"))
        with open(os.path.join(env["XDG_CONFIG_HOME"], "confluence", "appearance.json"), "w") as f:
            json.dump({"motion": motion}, f)
    procs = []
    app_log = os.path.join(home, "app.log")

    def shot(name):
        # Without a window manager GTK only paints a new frame on input.
        time.sleep(0.4)
        subprocess.run(["xdotool", "mousemove_relative", "--", "1", "1"], env=env, check=True)
        time.sleep(0.4)
        subprocess.run(["xdotool", "mousemove_relative", "--", "-1", "-1"], env=env, check=True)
        time.sleep(0.3)
        xwd2png.main(os.path.join(fbdir, "Xvfb_screen0"), os.path.join(out, f"{name}-{size}.png"))
        held = [path for p in procs if p.poll() is None for path in real_devices(p.pid)]
        assert not held, f"a real device is open: {held}"

    def glance(name):
        """A picture of this very moment, of what does not last."""
        subprocess.run(["xdotool", "mousemove_relative", "--", "1", "1"], env=env, check=True)
        time.sleep(0.15)
        xwd2png.main(os.path.join(fbdir, "Xvfb_screen0"), os.path.join(out, f"{name}-{size}.png"))

    def xdo(*args):
        subprocess.run(["xdotool", *args], env=env, check=True)

    def action(name, *parameter):
        # The entries of the primary menu, without depending on where they sit.
        subprocess.run(["gapplication", "action", APP, name, *parameter], env=env, check=True, timeout=20)
        time.sleep(1.5)

    def open_chat(chat):
        # By its id, as a notification does: where it sits in the list
        # depends on what the demo account holds.
        action("open-chat", f"('{account}', '{chat}')")

    def click(x, y):
        xdo("mousemove", str(x), str(y), "click", "1")
        time.sleep(0.8)

    def until(what, true, limit=15):
        """Waits for something to be so, and gives what it was."""
        deadline = time.time() + limit
        while True:
            is_so = true()
            if is_so:
                return is_so
            assert time.time() < deadline, f"it did not happen: {what}"
            time.sleep(0.2)

    def logged(pattern):
        """What the program wrote down so far that matches."""
        with open(app_log, encoding="utf-8", errors="replace") as f:
            return re.findall(pattern, f.read())

    def windows():
        found = subprocess.run(
            ["xdotool", "search", "--onlyvisible", "--class", "confluence"], env=env, stdout=subprocess.PIPE, text=True
        )
        return found.stdout.split()

    def media_player(method, *parameters):
        """Asks the player on the private bus as a shell does."""
        asked = subprocess.run(
            ["gdbus", "call", "--session", "--dest", MPRIS, "--object-path", "/org/mpris/MediaPlayer2", "--method", method, *parameters],
            env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=20,
        )
        return asked.stdout.strip() if asked.returncode == 0 else None

    def track_of(metadata):
        return re.search(r"/app/confluence/track/\w+", metadata).group()

    def playing(name):
        return media_player("org.freedesktop.DBus.Properties.Get", "org.mpris.MediaPlayer2.Player", name) or ""

    try:
        # The server picks a free display itself, so two runs, or another
        # program's tests, never end up drawing on each other's screen.
        read_end, write_end = os.pipe()
        procs.append(
            subprocess.Popen(
                ["Xvfb", "-displayfd", str(write_end), "-screen", "0", f"{width}x{height}x24", "-fbdir", fbdir, "-nolisten", "tcp"],
                pass_fds=(write_end,),
            )
        )
        os.close(write_end)
        # Up to the end of the line: it comes in a write of its own, and the
        # server gives up when nobody reads it any more.
        with os.fdopen(read_end) as f:
            env["DISPLAY"] = ":" + f.readline().strip()
        procs.append(subprocess.Popen([daemon], env=env))
        service = os.path.join(env["XDG_RUNTIME_DIR"], "confluence", "daemon.sock")
        client = Client(service)
        # It names what it asks of the service, and says how wide the messages
        # are.
        told = {**env, "CONFLUENCE_LOG": "info,confluence=debug", "XDG_RUNTIME_DIR": os.path.join(home, "relay")}

        def start_program(**other):
            """Starts the program and waits for its window."""
            with open(app_log, "a") as log:
                procs.append(subprocess.Popen([app], env={**told, **other}, stderr=log))
            subprocess.run(
                ["xdotool", "search", "--sync", "--onlyvisible", "--class", "confluence"],
                env=env, check=True, timeout=30, stdout=subprocess.DEVNULL,
            )
            time.sleep(1)
            # No window manager to maximize it: size the window to the screen.
            xdo("search", "--onlyvisible", "--class", "confluence", "windowsize", str(width), str(height))
            return procs[-1]

        def without_a_service():
            """What the list says once it is clear that nobody answers, and
            while that is not known."""
            nowhere = os.path.join(home, "nowhere")
            os.makedirs(nowhere, mode=0o700)
            alone = start_program(XDG_RUNTIME_DIR=nowhere, CONFLUENCE_KEEP_SERVICE="1")
            gave_up = lambda: len(logged("nobody answers as the service"))
            until("it gave up", gave_up)
            shot("00-not-running")
            click(200 if narrow else 145, 482 if narrow else 480)  # the button
            assert logged("looking for the daemon once more"), "the button does not try again"
            shot("00b-loading")
            assert gave_up() == 1, "too slow a machine for this picture"
            procs.remove(alone)
            alone.terminate()
            alone.wait(timeout=10)

        narrow = width < 700
        if not args.older_service:
            without_a_service()
        relay = Relay(service, os.path.join(home, "relay", "confluence", "daemon.sock"))

        window = start_program()
        time.sleep(1)
        shot("01-empty")

        def link_account():
            """Links one more demo account and gives its id."""
            flow = client.call("login", start={"kind": "demo"})["flow"]
            client.wait_event(lambda e: e["event"] == "login" and e["flow"] == flow and e["step"]["step"] == "done")
            time.sleep(1)
            return client.call("list_accounts")["accounts"][-1]["id"]

        account = link_account()
        shot("02-list")

        def held_by(chat):
            return {m["id"]: m for m in client.call("get_messages", account=account, chat=chat, limit=100)["messages"]}

        def day_of(message):
            return time.localtime(message["ts"] / 1000)[:3]

        def arrivals():
            return len(logged("went to a message"))

        def quotes():
            """A touch on a quote goes to what it quotes, some pages up; when
            that is too far back it says so and stays."""
            for words, name, found in (
                ("I would go back there today", "30-quote", True),
                ("And that evening we missed it", "30b-quote-too-far", False),
            ):
                held = list(held_by("ana").values())
                x, y = QUOTES["narrow" if narrow else "wide"][words]
                if day_of(next(m for m in held if m["content"].get("body") == words)) != day_of(held[-1]):
                    y -= DAY_ROW
                went, pages = arrivals(), len(logged("looking for a message"))
                click(x, y)
                if found:
                    until("the quoted message came", lambda: arrivals() > went)
                    glance(name)
                else:
                    until("the pages ended", lambda: logged("the message is too far back"))
                    shot(name)
                    assert arrivals() == went, "it went to a message that is not there"
                pages = len(logged("looking for a message")) - pages
                print(f"ui shots: {pages} older pages for {words!r}", flush=True)
                assert 1 <= pages <= 20, "it did not look in older pages"
                open_chat("luis")
                open_chat("ana")

        def interface():
            return client.call("get_settings")["settings"]["interface"]

        def restyle(**changes):
            """Changes the look as the other interface does: in the file."""
            file = os.path.join(env["XDG_CONFIG_HOME"], "confluence", "appearance.json")
            look = {}
            if os.path.exists(file):
                with open(file) as f:
                    look = json.load(f)
            with open(file + ".new", "w") as f:
                json.dump({**look, **changes}, f)
            os.rename(file + ".new", file)
            time.sleep(1)

        def tabs():
            """The tabs of the list, the toggles beside them, the accounts of
            a tab, and what is left when there is little to choose from."""
            place = TABS["narrow" if narrow else "wide"]
            row, below = (place[name] % height for name in ("row", "accounts"))

            def toggle(name):
                xdo("mousemove", "150", str(row), "click", "--repeat", "20", "--delay", "15", "5")
                time.sleep(0.5)
                click(place[name], row)

            def back_to_list():
                if narrow:
                    click(24, 24)

            for key, tab in enumerate(("whatsapp", "telegram", "matrix", "signal"), 2):
                xdo("key", f"ctrl+{key}")
                shot(f"40-tab-{tab}")
                assert interface()["tab"] == tab, interface()
            xdo("key", "ctrl+Tab")  # after the last one comes the first
            time.sleep(0.5)
            assert interface()["tab"] == "all", interface()
            xdo("key", "ctrl+shift+Tab")
            time.sleep(0.5)
            assert interface()["tab"] == "signal", interface()
            xdo("key", "ctrl+1")
            time.sleep(0.5)
            click(place["whatsapp"], row)
            assert interface()["tab"] == "whatsapp", interface()

            toggle("unread")
            assert interface()["unread_only"], interface()
            shot("41-unread")
            client.call("mark_read", account=account, chat="wa-neighbours")
            shot("41b-nothing-unread")
            click(*place["show all"])
            assert not interface()["unread_only"], interface()
            xdo("key", "ctrl+1")
            toggle("groups")
            assert interface()["groups_only"], interface()
            shot("41c-groups")
            toggle("groups")
            # One that is read by being opened stays among the unread ones,
            # until another choice.
            toggle("unread")
            open_chat("tg-stargazers")
            back_to_list()
            chats = client.call("list_chats")["chats"]
            assert not next(c for c in chats if c["id"] == "tg-stargazers")["unread"], "it was not read"
            shot("41d-opened-and-read")
            toggle("unread")

            # One more account in some of the networks, and with it a row to
            # tell them apart.
            second = link_account()
            xdo("key", "ctrl+2")
            shot("42-accounts")
            click(place["second"], below)
            shot("42b-one-account")
            # What the tab does not have opens all the same, and is in the list.
            open_chat("sg-noor")
            back_to_list()
            shot("42c-opened-from-outside")
            assert interface()["tab"] == "whatsapp", "where the program went by itself is not what the user chose"
            toggle("groups")
            assert interface()["tab"] == "all" and interface()["groups_only"], "what is kept was never on screen"
            toggle("groups")
            client.call("remove_account", account=second)

            # Bridges that are down, of an account of Beeper: whatever the
            # names take, the header says what is wrong with them.
            me = client.call("list_accounts")["accounts"][0]
            for name, down in (("42d-a-bridge-down", ["whatsapp"]), ("42e-bridges-down", ["whatsapp", "telegram"])):
                bridges = [{"network": network, "connected": False} for network in down]
                relay.tell("account", account={**me, "protocol": "matrix", "label": "@demo:beeper.com", "bridges": bridges})
                shot(name)
            relay.tell("account", account=me)

            # The network of each chat at the edge, and in a search.
            xdo("mousemove", "150", str(row))
            restyle(network_mark="edge")
            shot("43-edge")
            restyle(network_mark="badge")
            click(24, 24)
            xdo("type", "--delay", "20", "a")
            time.sleep(0.8)
            shot("43b-search")

            # With one network there is nothing to choose from, up to a point.
            xdo("key", "ctrl+5")
            time.sleep(0.5)
            chats = client.call("list_chats")["chats"]
            others = [c for c in chats if c["network"]]
            for c in others:
                relay.tell("chat_removed", account=account, chat=c["id"])
            shot("44-one-network")
            more = [{**next(c for c in chats if c["id"] == "luis"), "id": f"told-{i}", "name": f"Chat {i}"} for i in range(12)]
            for c in more:
                relay.tell("chat", chat=c)
            shot("44b-many-chats")
            for c in more:
                relay.tell("chat_removed", account=account, chat=c["id"])
            for c in others:
                relay.tell("chat", chat=c)
            time.sleep(0.5)

        if not args.older_service:
            tabs()
        open_chat("ana")
        shot("03-chat")
        if not args.older_service:
            quotes()

        click(width - 200, height - 32)  # the message entry
        xdo("type", "--delay", "20", "Hola, probando")
        shot("04-typed")
        known = held_by("ana")
        xdo("key", "Return")
        client.wait_event(lambda e: e["event"] == "typing" and e["chat"] == "ana" and e["users"])
        time.sleep(0.2)
        shot("05-typing")
        client.wait_event(
            lambda e: e["event"] == "messages"
            and e["chat"] == "ana"
            and any(not m["outgoing"] and m["id"] not in known for m in e["messages"])
        )
        time.sleep(0.5)
        shot("06-reply")

        # Stickers: fill the library through the daemon, then use the panel.
        client.call("save_sticker", account=account, chat="family", message="demo-sticker")
        pack = os.path.join(home, "Colours")
        os.makedirs(pack)
        colours = [(220, 60, 60), (60, 160, 60), (60, 90, 220), (230, 180, 40), (150, 70, 200), (40, 180, 190)]
        for i, (r, g, b) in enumerate(colours):
            write_png(os.path.join(pack, f"{i}.png"), 96 + 16 * i, 96, (r, g, b, 255))
        assert client.call("import_stickers", path=pack)["count"] == len(colours)

        if narrow:
            click(68, height - 32)  # the sticker button
            time.sleep(1)
            shot("06b-stickers")
            # Holding a sticker shows it large and sends nothing.
            before = held_by("ana")
            xdo("mousemove", str(HELD[0]), str(height - HELD[1]), "mousedown", "1")
            time.sleep(1.2)
            xdo("mouseup", "1")
            time.sleep(1)
            shot("06b2-preview")
            assert held_by("ana").keys() == before.keys(), "holding a sticker sent it"
            xdo("key", "Escape")
            time.sleep(0.5)
            click(HELD[0], height - HELD[1])  # the saved sticker, in the favourites tab
            time.sleep(1)
            shot("06c-sticker-sent")
            sent = [m for key, m in held_by("ana").items() if key not in before]
            assert len(sent) == 1 and sent[0]["outgoing"], "a tap on a sticker did not send it"
            click(170, height - 194)  # the imported pack's tab
            shot("06d-pack")
            click(332, height - 230)  # the search button of the panel
            xdo("type", "--delay", "20", "colo")
            time.sleep(0.8)
            shot("06e-search")
            click(68, height - 270)  # the sticker button again closes the panel

        # Video call button in the conversation header.
        click(width - 108, 24)
        time.sleep(0.5)
        shot("07-calling")
        time.sleep(2.5)
        shot("08-in-call")
        calls = client.call("list_calls")["calls"]
        for call in calls:
            client.call("call", account=call["account"], action={"action": "hangup", "call": call["id"]})
        shot("08b-call-ended")

        if narrow:
            click(24, 24)  # back to the list
            shot("09-back")
        open_chat("family")  # it holds a received sticker
        shot("09b-group")
        if narrow:
            click(24, 24)
        # The primary menu, at the end of the list: beside a conversation the
        # list takes a quarter of the window, within these limits.
        click((width if narrow else min(max(width // 4, 280), 380)) - 24, 24)
        shot("10-menu")
        xdo("key", "Escape")
        time.sleep(0.5)

        def leave_dialog():
            """The first Escape goes back to the list of protocols."""
            for _ in range(2):
                xdo("key", "Escape")
                time.sleep(0.6)

        action("add-account")
        shot("11-add-account")
        top = height - 620 if narrow else (height - 620) // 2  # where the dialog starts
        left = 200 if narrow else width // 2
        click(left, top + ROWS[0])  # WhatsApp
        shot("12-whatsapp")
        leave_dialog()
        action("add-account")
        click(left, top + ROWS[1])  # Telegram
        shot("12b-telegram")
        leave_dialog()

        # The sticker manager.
        action("stickers")
        shot("13-manager")
        xdo("key", "Escape")
        time.sleep(0.8)

        # The settings: where their dialog starts, and in it the middle of a
        # row and the control at its end. Down from there everything is at the
        # same place on a phone and beside the index.
        settings_top = height - 645 if narrow else (height - 640) // 2
        row_middle, row_end = (150, width - 43) if narrow else (width // 2 + 50, width // 2 + 335)

        def settings_page(name):
            action("settings-page", f"'{name}'")

        def press(x, down):
            click(x, settings_top + down)

        def to_the_end():
            """Down to the end of a page, from its margin: over a number the
            wheel changes it."""
            x = 12 if narrow else width // 2 - 160
            xdo("mousemove", str(x), str(height // 2), "click", "--repeat", "40", "--delay", "20", "5")
            time.sleep(0.8)

        def leave_settings():
            """On a phone the first Escape goes back to the index."""
            for _ in range(2 if narrow else 1):
                xdo("key", "Escape")
                time.sleep(0.8)

        # Appearance.
        action("appearance")
        shot("14-appearance")
        to_the_end()
        shot("14b-motion")
        leave_settings()

        pane = 0 if narrow else min(max(width // 4, 280), 380)  # where the conversation starts
        middle = pane + (width - pane) // 2

        def wheel(button, turns):
            xdo("mousemove", str(middle), str(height // 2), "click", "--repeat", str(turns), "--delay", "15", button)
            time.sleep(1)

        def tap(sample):
            """Goes to a sample and touches it. Tells where that was."""
            turns, x, y = PLACES["narrow" if narrow else "wide"][sample]
            media = held_by("media")
            if day_of(media[sample]) != day_of(media["m-big"]):
                y -= DAY_ROW
            wheel("5", 40)
            if turns:
                wheel("4", turns)
            click(x, y)
            return x, y

        def sample(name):
            return held_by("media")[name]

        def sticker_of_an_older_service():
            """Nobody fetches a file there that is not asked for: a tap does,
            on a sticker too."""
            sticker = held_by("family")["demo-sticker"]["content"]["path"]
            os.remove(sticker)
            open_chat("ana")
            asked = len(logged("asks for fetch_media"))
            open_chat("family")
            shot("15-older-sticker")
            assert len(logged("asks for fetch_media")) == asked, "opening a conversation asked for a file"
            x, up = STICKER["narrow" if narrow else "wide"]
            click(x, height - up)
            assert len(logged("asks for fetch_media")) == asked + 1, "a tap on a sticker did not ask for its file"
            until("the sticker came", lambda: os.path.isfile(sticker))
            shot("15b-older-sticker-came")

        def show_media():
            """The chat with the samples: what comes by itself, players, viewers
            and downloads."""
            # The service asks for what comes by itself: the program asks for
            # nothing when a conversation is opened.
            asked = len(logged("asks for fetch_media"))
            open_chat("media")

            def samples():
                media = held_by("media")
                here = all(media[m]["content"]["path"] for m in SAMPLES)
                return media if here and media["m-gone"]["content"].get("state") == "gone" else None

            until("the samples came", samples)
            time.sleep(1)
            shot("15-media")
            assert len(logged("asks for fetch_media")) == asked, "opening a conversation asked for files"

            # Two voice messages, one after the other.
            tap("m-voice-1")
            shot("16-voice-playing")
            assert sample("m-voice-1")["played"] and not sample("m-voice-2")["played"], "the first voice message does not play"
            if narrow:
                click(24, 70)  # back to the list, under the bar of the player
                shot("17-voice-list")
                open_chat("media")
            until("the second voice message plays", lambda: sample("m-voice-2")["played"])
            shot("18-voice-next")
            until("the player ended", lambda: not playing("PlaybackStatus"))

            # Faster, and then a sound of another kind at that speed.
            x, y = tap("m-voice-1")
            click(x + SPEED["narrow" if narrow else "wide"], y + PLAYER_BAR)
            assert client.call("get_settings")["settings"]["playback"]["speed"] == 150, "the speed was not kept"
            assert "1.5" in playing("Rate")
            shot("18b-faster")
            media_player("org.mpris.MediaPlayer2.Player.Stop")
            tap("m-song")
            assert "Tone.wav" in playing("Metadata"), "the sound file does not play"
            until("the player ended", lambda: not playing("PlaybackStatus"))
            client.call("set_settings", changes={"playback": {"speed": 100}})

            # The viewers. Nothing beneath gets a key while one is open.
            tap("m-photo")
            shot("19-picture-viewer")
            xdo("key", "Right")
            shot("19b-next-page")
            xdo("key", "Escape")
            time.sleep(0.5)
            tap("m-video")
            shot("20-video-viewer")
            xdo("key", "Escape")
            time.sleep(0.5)

            # Downloads: one that fails, and one that takes its time.
            tap("m-flaky")
            until("the file failed", lambda: sample("m-flaky")["content"].get("state") == "failed")
            shot("25-failed-download")
            tap("m-big")
            xdo("mousemove", str(middle), "28")  # off the button, whose hint covers the number
            shot("26-progress")
            tap("m-big")  # the same button stops it
            until("the download was stopped", lambda: sample("m-big")["content"].get("state") == "declined")
            assert not client.call("list_transfers")["transfers"]
            click(width - 28, 28)
            shot("27-keep-media")
            click(width - 150, 80)  # the first entry
            time.sleep(1)
            shot("36-shared-media")
            assert relay.requests("list_media"), "nobody asked for the media of the conversation"
            click(pane + 24, 24)

        def menu_of(place):
            """Opens the menu of a message. Gives where that was."""
            x, up = place["narrow" if narrow else "wide"]
            xdo("mousemove", str(x), str(height - up), "click", "3")
            time.sleep(0.8)
            return x, height - up

        def pick(at, from_end):
            """Touches an entry of that menu, counted from the last one."""
            if narrow:
                click(120, height - 44 - 54 * from_end)
            else:
                click(at[0] + 40, at[1] - 40 - 36 * from_end)

        def write(text):
            click(width - 200, height - 32)
            xdo("type", "--delay", "15", text)
            time.sleep(0.3)

        def newer(before, outgoing):
            return [m for k, m in held_by("ana").items() if k not in before and m["outgoing"] == outgoing]

        def say(text):
            """Sends a text and waits for the answer. There is one bubble for
            it the whole time, whatever the service tells first."""
            holds = lambda: [int(n) for n in logged(r"the list holds (\d+) messages")]
            write(text)
            before, told, held = held_by("ana"), len(holds()), holds()[-1]
            xdo("key", "Return")
            until("the answer came", lambda: newer(before, False))
            time.sleep(0.5)
            assert holds()[told:] == [held + 1, held + 2], f"from {held}, {text!r} made it {holds()[told:]}"
            return newer(before, True)[0]

        def talk():
            """The menu of a message and what it does, a message that fails and
            one that waits, a file looked at before it leaves, and the search."""
            open_chat("ana")
            say("Uno solo")
            say("/echo-first")
            at = menu_of(THEIRS)
            shot("31-message-menu")
            pick(at, 4)
            shot("31b-reply")
            answered = list(held_by("ana").values())[-1]["id"]
            assert say("Claro")["reply_to"] == answered, "the reply lost what it answers"

            at = menu_of(MINE)
            shot("31c-own-message-menu")
            pick(at, 2)
            xdo("type", "--delay", "15", " que si")
            shot("32-editing")
            xdo("key", "Return")
            until("it was edited", lambda: any(m["edited"] and m["content"]["body"] == "Claro que si" for m in held_by("ana").values()))

            # One that is not sent, not at the second time either, and goes.
            before = held_by("ana")
            write("/fail")
            xdo("key", "Return")
            until("it failed", lambda: any(m["status"] == "failed" for m in newer(before, True)))
            time.sleep(0.5)
            shot("34-failed")
            click(width - 120 if narrow else 940, height - 126)
            assert relay.requests("resend"), "a touch did not try again"
            until("it failed again", lambda: any(m["status"] == "failed" for m in newer(before, True)))
            time.sleep(0.5)
            # Low enough for the menu to open above, as the others do.
            at = menu_of({"narrow": (360, 176), "wide": (990, 158)})
            shot("34b-failed-menu")
            pick(at, 0)
            until("it is gone", lambda: not newer(before, True))

            # What waits. The service of the demo sends at once: these rows
            # are told to the program only.
            open_chat("luis")
            now = int(time.time() * 1000)
            row = {
                "account": account, "chat": "luis", "sender": "demo@localhost", "sender_name": "Demo",
                "outgoing": True, "ts": now, "status": "pending",
            }
            waits = [
                {**row, "id": f"local-waits-{i}", "content": {"type": "text", "body": body}, "send": {"phase": "waiting", **why}}
                for i, (body, why) in enumerate((
                    ("Sin red", {"code": "offline"}),
                    ("Demasiado seguido", {"code": "rate", "at": now + 95_000}),
                    ("Para luego", {"code": "scheduled", "at": now + 7_200_000}),
                ))
            ]
            # Above them, one with a reaction that is a picture of the network.
            given = [{"emoji": "👍", "count": 2, "mine": False}, {"emoji": "emoji:77", "count": 3, "mine": True}, {"emoji": "emoji:78", "count": 1, "mine": False}]
            words = {"type": "text", "body": "Con una cara propia"}
            waits.insert(0, {**row, "id": "told-reactions", "ts": now - 1, "status": "read", "content": words, "reactions": given})
            relay.tell("messages", account=account, chat="luis", messages=waits)
            time.sleep(1)
            shot("35-waiting")
            menu_of({"narrow": (360, 140), "wide": (990, 140)})
            shot("35b-waiting-menu")
            xdo("key", "Escape")
            time.sleep(0.6)
            for m in waits:
                relay.tell("message_removed", account=account, chat="luis", message=m["id"])

            # One that is deleted elsewhere while it is being changed. What was
            # written stays, and leaves as a message of its own.
            told = {**row, "id": "told-1", "status": "sent", "content": {"type": "text", "body": "Casi"}}
            relay.tell("messages", account=account, chat="luis", messages=[told])
            time.sleep(1)
            pick(menu_of({"narrow": (360, 124), "wide": (990, 120)}), 2)
            xdo("type", "--delay", "15", " todo")
            time.sleep(0.3)
            relay.tell("messages", account=account, chat="luis", messages=[{**told, "content": {"type": "deleted"}}])
            shot("32b-deleted-while-editing")
            edits = len(relay.requests("edit_message"))
            xdo("key", "Return")
            until("it left as a message", lambda: relay.requests("send_text")[-1]["body"] == "Casi todo")
            assert len(relay.requests("edit_message")) == edits, "it changed a message that is deleted"
            relay.tell("message_removed", account=account, chat="luis", message="told-1")

            # A look at a picture before it leaves.
            folder = os.path.join(home, "pictures")
            os.makedirs(folder)
            write_png(os.path.join(folder, "sunset.png"), 640, 400, (220, 120, 60, 255))
            click(pane + (24 if narrow else 91), height - 32)
            click(*((120, height - 156) if narrow else (pane + 140, 559)))
            time.sleep(1)
            xdo("type", "--delay", "15", folder + "/")
            time.sleep(0.5)
            xdo("key", "Return")
            time.sleep(1)
            click(200, 93)
            xdo("key", "Return")
            time.sleep(1.5)
            xdo("type", "--delay", "15", "Mira que cielo")
            shot("37-send-preview")
            assert not relay.requests("send_media"), "it left before anybody looked at it"
            xdo("key", "Return")
            sent = until("the picture left", lambda: relay.requests("send_media"))[0]["media"]
            assert (sent["kind"], sent["caption"]) == ("image", "Mira que cielo"), sent

            # What was copied in a browser: a link is a text, and a picture
            # with its address is a picture.
            link = "https://example.org/some/page"
            for name, what in (("37b-pasted-link", [link]), ("37c-pasted-picture", [link, os.path.join(folder, "sunset.png")])):
                browser = subprocess.Popen([sys.executable, "-c", COPIED, *what], env=env, stdout=subprocess.PIPE, text=True)
                procs.append(browser)
                assert browser.stdout.readline() == "copied\n"
                texts, media = len(relay.requests("send_text")), len(relay.requests("send_media"))
                write("Lee ")
                xdo("key", "ctrl+v")
                time.sleep(1)
                shot(name)
                xdo("key", "Return")
                if len(what) == 1:
                    until("the link left", lambda: relay.requests("send_text")[texts:])
                    assert relay.requests("send_text")[-1]["body"] == "Lee " + link, relay.requests("send_text")[-1]
                else:
                    until("the pasted picture left", lambda: relay.requests("send_media")[media:])
                    assert relay.requests("send_media")[-1]["media"]["kind"] == "image"
                    assert len(relay.requests("send_text")) == texts, "the address left as well"
                procs.remove(browser)
                browser.terminate()
                browser.wait()

            # The search, and from what it finds to where it is.
            open_chat("ana")
            click(width - 28, 28)
            click(width - 150, 112)
            xdo("type", "--delay", "20", "window")
            time.sleep(1)
            shot("38-search")
            went = arrivals()
            click(middle, 90)
            until("it went to what was found", lambda: arrivals() > went)
            glance("38b-found")

            open_chat("luis")
            open_chat("ana")
            at = menu_of(MINE)
            pick(at, 3)
            xdo("type", "--delay", "15", "no")
            time.sleep(0.5)
            shot("33-forward")
            click(width // 2, (height - 560 if narrow else (height - 560) // 2) + 130)
            until("it was forwarded", lambda: any(m["content"].get("body") == "Claro que si" for m in held_by("sg-noor").values()))

        def play_unseen():
            """Playing goes on with the window closed, and the system's controls
            work it."""
            open_chat("media")
            tap("m-voice-1")
            close_window(env["DISPLAY"], windows()[0])
            until("the window closed", lambda: not windows())
            assert "Playing" in playing("PlaybackStatus"), "closing the window stopped the voice message"
            about = playing("Metadata")
            assert "xesam:title" in about and "Media samples" in about and "mpris:length" in about, about
            media_player("org.mpris.MediaPlayer2.Player.Pause")
            assert "Paused" in playing("PlaybackStatus")
            media_player("org.mpris.MediaPlayer2.Player.SetPosition", track_of(about), "1000000")
            position = int(re.search(r"\d{4,}", playing("Position")).group())
            assert 900_000 <= position <= 1_100_000, position
            media_player("org.mpris.MediaPlayer2.Player.PlayPause")
            media_player("org.mpris.MediaPlayer2.Player.Next")
            time.sleep(0.5)
            assert track_of(playing("Metadata")) != track_of(about), "the next voice message does not play"
            assert not windows(), "the window came back by itself"
            media_player("org.mpris.MediaPlayer2.Raise")
            until("the window came back", windows)
            time.sleep(0.5)
            shot("29-back-again")
            media_player("org.mpris.MediaPlayer2.Player.Previous")
            close_window(env["DISPLAY"], windows()[0])
            print("ui shots: playing to the end without a window", flush=True)
            # With nothing left to play and no window, the program ends.
            assert window.wait(timeout=25) == 0
            procs.remove(window)
            assert not playing("PlaybackStatus")

        def the_settings():
            """Every page. What is changed leaves at once and by itself, what
            the service tells is shown and not sent back, and nothing is
            deleted before it was asked about."""
            kept = lambda: client.call("get_settings")["settings"]
            sent = lambda: [asked["changes"] for asked in relay.requests("set_settings")]

            def changes(what, x, down):
                """Presses a control, which has to send this and no more."""
                before, now = sent(), kept()
                press(x, down)
                until(f"{what} was sent", lambda: len(sent()) > len(before))
                time.sleep(0.5)
                assert sent()[len(before):] == [what], sent()[len(before):]
                for group, values in what.items():
                    now[group].update(values)
                assert kept() == now, f"{what} changed more than that"

            def escape_closes(after):
                """The keys still go to the dialog when the row that was
                pressed is gone: Escape takes the toast away, on a phone goes
                back to the index, and closes it. One that is opened asks for
                the settings, one that was still there does not."""
                asked = lambda: len(relay.requests("get_settings"))
                before = asked()
                for _ in range(3 if narrow else 2):
                    xdo("key", "Escape")
                    time.sleep(0.8)
                settings_page("storage")
                assert asked() > before, f"Escape did not close the settings after {after}"

            action("settings")
            shot("46-settings")
            settings_page("general")
            shot("46b-general")
            changes({"service": {"background": False}}, row_end, 137)
            shot("46c-general-off")
            settings_page("notifications")
            shot("46d-only-while-open")
            settings_page("general")
            changes({"service": {"background": True}}, row_end, 137)

            settings_page("notifications")
            shot("46e-notifications")
            changes({"notifications": {"enabled": False}}, row_end, 97)
            shot("46f-notifications-off")
            changes({"notifications": {"enabled": True}}, row_end, 97)

            settings_page("media")
            shot("21-settings-media")
            press(row_middle, 222)  # the lower one first: the upper one moves it
            press(row_middle, 160)
            shot("21b-both-connections")
            to_the_end()
            shot("21c-stickers")
            press(row_end, 589)
            shot("21d-sync-question")
            xdo("key", "Tab", "Return")
            until("the sync is on", lambda: client.call("sticker_sync_status")["status"]["enabled"])
            until("it has copied", lambda: not client.call("sticker_sync_status")["status"]["running"])
            to_the_end()
            shot("21e-copies")

            settings_page("storage")
            shot("22-settings-storage")
            usage = lambda: client.call("storage_usage")["usage"]
            files = lambda: [item for item in usage()["items"] if item["files"]]
            press(row_middle, 237 + 55 * len(files()))  # after them and the free space
            shot("23-clear-dialog")
            xdo("key", "Tab", "Return")
            until("they are cleared", lambda: not [item for item in files() if item["clearable"] and item["class"] != "other"])
            shot("23b-cleared")
            escape_closes("clearing the files")
            # Some come again, for what is next.
            for m in ("m-photo", "m-voice-1"):
                client.call("fetch_media", account=account, chat="media", message=m)
            until("they came", lambda: [chat for chat in usage()["chats"] if chat["files"] > 1])
            settings_page("storage")
            to_the_end()
            pictures = 196  # the row of the pictures, now that the end is in sight
            press(row_end, pictures)
            xdo("key", "Down", "Down", "Down", "Return")  # from never to a week
            time.sleep(0.8)
            shot("22b-delete-confirm")
            assert kept()["storage"]["images_days"] == 0, "it was sent before the answer"
            xdo("key", "Return")  # what is chosen already is to leave it
            time.sleep(0.8)
            shot("22c-not-deleted")
            assert kept()["storage"]["images_days"] == 0, "the question was answered by itself"

            # The conversation with the fewest files, the last one.
            fewest = usage()["chats"][-1]
            press(row_middle, 589)
            to_the_end()
            shot("22d-by-conversation")
            press(row_middle, 589)
            shot("22e-delete-its-files")
            xdo("key", "Tab", "Return")
            until("its files are gone", lambda: all(chat["chat"] != fewest["chat"] for chat in usage()["chats"]))
            shot("22f-its-files-deleted")
            escape_closes("deleting those of a conversation")

            before, now = len(sent()), kept()
            client.call("set_settings", changes={"storage": {"videos_days": 30}})
            time.sleep(1)
            to_the_end()
            shot("24b-settings-live")
            now["storage"]["videos_days"] = 30
            assert kept() == now, "something else changed with it"
            assert len(sent()) == before, "what the service told was sent back"

            settings_page("privacy")
            shot("24-settings-privacy")

            # One account that is connected, one that failed, one that was
            # signed out, and one that is not wanted connected.
            failed, out_there, paused = (link_account() for _ in range(3))
            why = "The server at example.org does not answer: connection refused (os error 111)"
            client.call("send_text", account=failed, chat="ana", body="/error " + why)
            client.call("send_text", account=out_there, chat="ana", body="/logout")
            settings_page("accounts")
            row = lambda n: 107 + 77 * n
            press(row_end, row(3))
            until("it is paused", lambda: kept()["accounts"]["connect"] == {paused: False})
            time.sleep(1)
            shot("47-accounts")
            press(row_middle, row(1))
            shot("47b-account-failed")
            settings_page("accounts")
            press(row_middle, row(2))
            shot("47c-account-signed-out")
            settings_page("accounts")
            press(row_middle, row(3))
            shot("47d-account-paused")
            to_the_end()
            press(200 if narrow else width // 2 + 118, 594 if narrow else 589)
            shot("47e-remove-account")
            xdo("key", "Tab", "Return")
            until("it is gone", lambda: all(a["id"] != paused for a in client.call("list_accounts")["accounts"]))
            shot("47f-account-removed")
            settings_page("notifications")
            shot("47g-notifying-accounts")
            action("settings")
            shot("47h-need-attention")
            for one in (failed, out_there):
                client.call("remove_account", account=one)
            leave_settings()

        def leave_program():
            window = procs[-1]
            close_window(env["DISPLAY"], windows()[0])
            assert window.wait(timeout=25) == 0
            procs.remove(window)

        def settings_of_others():
            """The rows that need an account of another network, and what is
            left with a service that knows fewer settings."""
            nonlocal client
            leave_program()
            service_there = next(p for p in procs if p.args == [daemon])
            procs.remove(service_there)
            service_there.terminate()
            service_there.wait(timeout=10)
            procs.append(subprocess.Popen([daemon], env={**env, "CONFLUENCE_HIDE_FEATURES": "switches"}))
            client = Client(service)
            start_program(CONFLUENCE_KEEP_SERVICE="1")
            action("settings")
            shot("48-without-switches")
            settings_page("media")
            to_the_end()
            shot("48b-media-without-switches")
            settings_page("accounts")
            shot("48c-accounts-without-switches")
            leave_settings()
            leave_program()
            procs[-1].terminate()
            procs.pop().wait(timeout=10)
            procs.append(subprocess.Popen([daemon], env=env))
            client = Client(service)
            start_program(CONFLUENCE_SHOW_ALL_ROWS="1")
            settings_page("privacy")
            shot("24c-privacy-every-row")

        def settings_of_an_older_service():
            action("settings")
            shot("49-older-service")
            settings_page("storage")
            shot("49b-older-service-page")
            settings_page("appearance")
            shot("49c-older-service-look")
            leave_settings()

        def come_back():
            """The next time it starts where it was left, with the tab in
            sight: the last one of the row, which has no room for all of them.
            A chat that is not there opens with the list that has it."""
            client.call("set_settings", changes={"interface": {"tab": "signal"}})
            start_program()
            time.sleep(1)
            shot("45-remembered")
            open_chat("wa-marta")
            shot("45b-opened-from-outside")
            if narrow:
                click(24, 24)
                shot("45c-list-behind-it")

        if args.older_service:
            settings_of_an_older_service()
            sticker_of_an_older_service()
            open_chat("luis")
            open_chat("ana")
            menu_of({"narrow": (320, 170), "wide": (400, 120)})  # on the phone, a sticker of ours
            shot("31-message-menu")
            xdo("key", "Escape")
            time.sleep(0.6)
        else:
            show_media()
            talk()

        # Long words, on the narrowest phone. In a group, where the sender is
        # named.
        long = "Mira: https://github.com/organicmaps/organicmaps/blob/master/data/fonts_and_more/DATA_LICENSE.txt"
        client.call("send_text", account=account, chat="family", body=long)

        def arrived():
            return [m for m in held_by("family").values() if m["content"].get("body") == long and not m["id"].startswith("local-")]

        first = until("it was sent", arrived)[0]
        client.call("send_text", account=account, chat="family", body="Eso", reply_to=first["id"])
        file = os.path.join(home, "KernelDSP-1.19.0-Experimental-release-signed-arm64-v8a.apk")
        with open(file, "wb") as f:
            f.write(bytes(249_000))
        client.call("send_media", account=account, chat="family", media={"kind": "file", "path": file})
        open_chat("family")
        if narrow:
            xdo("windowsize", windows()[0], str(NARROWEST), str(height))
        time.sleep(1.5)
        shot("28-long-words")
        if not args.older_service:
            open_chat("tg-stargazers")
            shot("28b-wide-messages")
        if narrow:
            xdo("windowsize", windows()[0], str(width), str(height))
            time.sleep(1)
        needs = [int(px) for px in logged(r"the messages need (\d+) px of width")]
        print(f"ui shots: the messages need {needs[-1]} px, and never more than {max(needs)}", flush=True)
        assert max(needs) <= NARROWEST, f"a conversation asks for {max(needs)} px of width"

        if not args.older_service:
            play_unseen()
            come_back()
            the_settings()
            settings_of_others()
        client.call("hello")
        ok = all(p.poll() is None for p in procs)
        print("ui shots:", "ok" if ok else "A PROCESS DIED", "->", out)
        return 0 if ok else 1
    finally:
        for p in reversed(procs):
            if p.poll() is None:
                p.send_signal(signal.SIGTERM)
                try:
                    p.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    p.kill()
        if os.path.exists(app_log):
            for line in logged(r"(?m)^.*(?:WARN|ERROR|CRITICAL|WARNING).*$"):
                print("confluence:", line)


if __name__ == "__main__":
    sys.exit(main())
