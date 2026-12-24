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
is that a file it lacks comes at a tap.
CONFLUENCE_SHOTS_MOTION=off|on sets the animations; without it they follow the
system.

Needs Xvfb, xdotool and dbus-run-session.
"""

import argparse
import ctypes
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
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
MPRIS = "org.mpris.MediaPlayer2.confluence"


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
        client = Client(os.path.join(env["XDG_RUNTIME_DIR"], "confluence", "daemon.sock"))

        with open(app_log, "w") as log:
            # It names what it asks of the service, and says how wide the
            # messages are.
            told = {**env, "CONFLUENCE_LOG": "info,confluence=debug"}
            procs.append(subprocess.Popen([app], env=told, stderr=log))
        window = procs[-1]
        subprocess.run(
            ["xdotool", "search", "--sync", "--onlyvisible", "--class", "confluence"],
            env=env, check=True, timeout=30, stdout=subprocess.DEVNULL,
        )
        time.sleep(1)
        # No window manager to maximize it: size the window to the screen.
        xdo("search", "--onlyvisible", "--class", "confluence", "windowsize", str(width), str(height))
        time.sleep(1)
        shot("01-empty")
        narrow = width < 700

        flow = client.call("login", start={"kind": "demo"})["flow"]
        client.wait_event(lambda e: e["event"] == "login" and e["flow"] == flow and e["step"]["step"] == "done")
        account = client.call("list_accounts")["accounts"][0]["id"]
        time.sleep(1)
        shot("02-list")

        def held_by(chat):
            return {m["id"]: m for m in client.call("get_messages", account=account, chat=chat, limit=100)["messages"]}

        open_chat("ana")
        shot("03-chat")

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

        # Appearance.
        action("appearance")
        shot("14-appearance")
        # Down to the end, from the margin: over a number the wheel changes it.
        xdo("mousemove", str(10 if narrow else width // 2 - 308), str(height // 2), "click", "--repeat", "40", "--delay", "20", "5")
        shot("14b-motion")
        xdo("key", "Escape")
        time.sleep(0.8)

        pane = 0 if narrow else min(max(width // 4, 280), 380)  # where the conversation starts
        middle = pane + (width - pane) // 2

        def wheel(button, turns):
            xdo("mousemove", str(middle), str(height // 2), "click", "--repeat", str(turns), "--delay", "15", button)
            time.sleep(1)

        def day_of(message):
            return time.localtime(message["ts"] / 1000)[:3]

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
            xdo("key", "Escape")
            time.sleep(0.5)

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

        if args.older_service:
            sticker_of_an_older_service()
        else:
            show_media()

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
        if narrow:
            xdo("windowsize", windows()[0], str(width), str(height))
            time.sleep(1)
        needs = [int(px) for px in logged(r"the messages need (\d+) px of width")]
        print(f"ui shots: the messages need {needs[-1]} px, and never more than {max(needs)}", flush=True)
        assert max(needs) <= NARROWEST, f"a conversation asks for {max(needs)} px of width"

        if not args.older_service:
            play_unseen()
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
