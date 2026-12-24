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
the interface keeps it instead of replacing it with the one installed.
CONFLUENCE_SHOTS_MOTION=off|on sets the animations; without it they follow the
system.

Needs Xvfb, xdotool and dbus-run-session.
"""

import argparse
import json
import os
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

        procs.append(subprocess.Popen([app], env=env))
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
        click(width - 64, 24)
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
        action("add-account")
        shot("11-add-account")
        top = height - 620 if narrow else (height - 620) // 2  # where the dialog starts
        left = 200 if narrow else width // 2
        click(left, top + ROWS[0])  # WhatsApp
        shot("12-whatsapp")
        xdo("key", "Escape")
        time.sleep(0.8)
        action("add-account")
        click(left, top + ROWS[1])  # Telegram
        shot("12b-telegram")
        xdo("key", "Escape")
        time.sleep(0.8)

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


if __name__ == "__main__":
    sys.exit(main())
