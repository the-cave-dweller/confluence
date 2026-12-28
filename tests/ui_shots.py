#!/usr/bin/env python3
"""Runs the daemon and the app on a private X server, bus and HOME with the
demo account, drives a few steps with xdotool and saves screenshots.

Nothing touches the real desktop, session bus or home directory, nor a real
camera, microphone or sound card.

    python3 tests/ui_shots.py [--older-service] [--attachment-pair] OUT_DIR [WIDTHxHEIGHT] [LANG] [BIN_DIR]

BIN_DIR holds `confluenced` and `confluence`; without it each is the one that
was built last, release or debug. `cargo test` builds neither: run
`cargo build` first.

The steps know where things are at 400x760, the size it has without one, and at
1100x720. From 1200 on, as with 1300x720, only the page beside the conversation
is tried, which the others have no room for.

--attachment-pair runs only the two-PNG preview, refusal and retry. With
--older-service it checks the individual-file fallback.

--older-service is for a `confluenced` made before the interface next to it:
the interface keeps it instead of replacing it with the one installed. Such a
service has no samples and tells nothing of its downloads; what is tried then
is that a file it lacks comes at a tap, that the menu of a message offers only
what that service can do, and that the settings say how to get a newer one.
CONFLUENCE_SHOTS_MOTION=off|on sets the animations; without it they follow the
system. With `off` each step is looked at twice, a moment after it was taken and
once more at the usual time: whatever does not go on by itself is there at
once. A step whose first picture is another one is left as NAME-early beside the
usual one, and is an error unless it is one of LATE.

Needs Xvfb, xdotool, xprop, dbus-run-session and PyGObject with GTK 4.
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
from daemon_smoke import Client, built, pack_becomes, pack_of, pack_state, stage_sends, unstage_sends, write_png  # noqa: E402
import xwd2png  # noqa: E402


APP = "app.confluence.Confluence"
# The cameras of a phone, each a pattern of its own.
CAMERAS = [
    {"id": id, "name": name, "facing": facing, "source": f"videotestsrc is-live=true pattern={pattern}"}
    for id, name, facing, pattern in (
        ("test.front", "Front Camera", "front", "ball"),
        ("test.back", "Back Camera 1", "back", "smpte"),
        ("test.back2", "Back Camera 2", "back", "snow"),
    )
]
# Stand in for the camera, the microphone and the sound card.
TEST_SOURCES = {
    "CONFLUENCE_CAMERAS": json.dumps(CAMERAS[:1]),
    "CONFLUENCE_MICROPHONE": "audiotestsrc is-live=true wave=pink-noise volume=0.3",
    "CONFLUENCE_AUDIO_SINK": "fakesink sync=true",
}
# The steps that are not the same a second later without anything that moves in
# between, by what goes on in them.
LATE = {
    "an answer came": ("05-typing", "07-calling", "54b-calling-again"),
    "the clock of a call goes on, and what its cameras see": (
        "08-in-call", "08c-rotate-with-one-camera", "51-video-call", "51b-back-camera", "51c-cameras", "51d-third-camera",
        "51e-turned", "51f-camera-off", "52-call-bar", "52b-muted-from-the-bar", "52c-back-in-the-call", "53-two-cameras",
        "53b-held", "53c-did-not-start", "53d-stopped", "57-speaker", "57b-speaker-on", "57c-every-button", "n24-called-again",
    ),
    "something plays or is recorded": (
        "16-voice-playing", "17-voice-list", "18-voice-next", "18b-faster", "19b-next-page", "20-video-viewer", "29-back-again",
        "59g-goes-on", "59k-heard-further", "59l-goes-on-again", "59o-from-a-tap", "59u-narrowest-locked",
    ),
    "a file is on its way": ("26-progress",),
    "a time is counted down": ("35-waiting", "99-on-the-way", "99b-failed", "99c-failed-dark", "linking-whatsapp-code"),
    "the buttons beside a message, and what a button says, wait for the pointer to stay": (
        "08b-call-ended", "14c-narrowest-110", "n23-folder-menu", "n23-removed-undo",
    ),
    "the line that says how far a list is scrolled goes away, and most of it is covered": ("14e-pattern", "34b-failed-menu"),
    "the frame round what has the focus goes away, and the pointer cuts a piece off it": ("87e-renamed-by-another",),
    "the light at the end of a list that was turned further goes away": ("n23-folder-half",),
    "what is older is asked for once more": ("81f-followed",),
    "the service copied the last sticker": ("n23-narrowest-manager",),
    "everything was restored, and that the program does not move with it": ("14j-restored",),
    "a note was there long enough": ("63-search-archived",),
    "the day over the messages goes away once they stand still": (
        "63e-at-the-message", "70b-plain-photo", "71d-menu-of-a-part", "72d-albums-dark", "80-away-from-the-end", "96b-group-above",
        "96c-group-further-up", "96d-group-further-up", "96e-group-further-up", "96g-group-dark", "hover-after-a-scroll",
    ),
    "the list hears that somebody stopped writing": ("76-online", "78i-found", "78k-recorded-before-the-restart"),
    "the chats of the other networks go one by one": ("44-one-network",),
}
# With nothing to be seen that moves the program takes no more of a processor than
# this, in seconds of ten.
AT_REST = 0.1
# The narrowest phone, and what its window leaves for a conversation: no message
# may ask for more width than that.
NARROWEST = 360
ROOM = 350
# From this width on there is room for the page about a chat beside it.
VERY_WIDE = 1200
# The samples of the chat `media` that come by themselves.
SAMPLES = ("m-photo", "m-voice-1", "m-voice-2", "m-video", "m-song")
# Where they are, at 400x760 and at 1100x720: turns of the wheel up from the
# end of the conversation, and the place of the button or the picture then.
PLACES = {
    "narrow": {
        "m-photo": (12, 166, 387), "m-voice-1": (12, 46, 559), "m-video": (6, 166, 330), "m-song": (6, 46, 485),
        "m-flaky": (0, 100, 418), "m-big": (0, 166, 554),
    },
    "wide": {
        "m-photo": (12, 560, 256), "m-voice-1": (12, 430, 434), "m-video": (6, 560, 232), "m-song": (6, 430, 396),
        "m-flaky": (0, 476, 362), "m-big": (0, 560, 506),
    },
}
# The bar of the player takes this height, and the button of the speed comes
# this far after the one that plays.
PLAYER_BAR = 46
SPEED = {"narrow": 270, "wide": 298}
# What a new day in the middle of the samples takes: they are some hours old,
# so that once a day midnight falls between them.
DAY_ROW = 39
# The middle of the sticker of the chat `family` while it is the last message:
# from the left edge, at the same two sizes, and up from the bottom edge.
STICKER = {"narrow": (115, 160), "wide": (499, 160)}
# The quotes in two messages of the chat `ana` as it opens: the first one's
# original is some pages up, the other's never comes.
QUOTES = {
    "narrow": {"I would go back there today": (210, 278), "And that evening we missed it": (120, 453)},
    "wide": {"I would go back there today": (906, 251), "And that evening we missed it": (506, 413)},
}
# The last message when it is a line of the other side, and the line of ours
# above it: from the left edge, and up from the bottom edge.
THEIRS = {"narrow": (60, 93), "wide": (436, 93)}
# The row of tabs of the chat list: how far up from the bottom edge it is, or
# down from the top one, and where its buttons are. The toggles are where they
# come to once the row is scrolled to its end. An account is in the row below.
TABS = {
    "narrow": {"row": -28, "whatsapp": 185, "unread": 276, "groups": 353, "accounts": -28, "second": 270, "show all": (190, 464)},
    "wide": {"row": 70, "whatsapp": 185, "unread": 243, "groups": 319, "accounts": 108, "second": 240, "show all": (176, 500)},
}
MINE = {"narrow": (340, 133), "wide": (1026, 133)}
# The entries of the menu of the open conversation, and one of the page with for
# how long.
CHAT_MENU = {
    "narrow": {
        "search": (250, 92), "media": (250, 136), "mute": (250, 180), "details": (250, 268), "appearance": (250, 312), "a week": (250, 136),
    },
    "wide": {
        "search": (950, 82), "media": (950, 114), "mute": (950, 146), "details": (950, 210), "appearance": (950, 242), "a week": (950, 114),
    },
}
# The page about a chat: what opens it in the header, and what is on it. The first
# ones are those of the chat `family` as it opens, then those at its end, and then
# those of the sheet that adds people.
DETAILS = {
    "narrow": {
        "head": (120, 28), "middle": 200, "rename": (235, 196), "rename again": (260, 196), "describe": (346, 314), "media": 393, "mute": 448, "keep": (346, 502),
        "add": 312, "leave": 661, "remove": 379,
        "search members": (200, 303), "last member": 508, "media of a person": 391, "links": (346, 80),
        "accept": (321, 393), "yes": (266, 422),
        "field": (200, 225), "do add": (200, 725), "invite": (150, 280),
    },
    "wide": {
        "head": (402, 28), "middle": 550, "rename": (585, 200), "rename again": (610, 200), "describe": (735, 305), "media": 379, "mute": 433, "keep": (729, 488),
        "add": 252, "leave": 600, "remove": 358,
        "search members": (550, 336), "last member": 448, "media of a person": 400, "links": (874, 64),
        "accept": (705, 386), "yes": (616, 400),
        "field": (550, 120), "do add": (550, 635), "invite": (500, 160),
    },
}
# The buttons of the composer, up from the bottom edge: the one beside the entry,
# which records and sends, what opens the panel, what attaches a file, and in
# place of the entry those of a recording.
RECORD = {"narrow": (370, 730), "wide": (1033, 690)}
COMPOSER = {
    "narrow": {"panel": 28, "attach": 308, "pause": 314, "discard": 28, "listen": 76},
    "wide": {"panel": 415, "attach": 978, "pause": 979, "discard": 416, "listen": 464},
}
# The panel that this opens, from the left edge and up from the bottom one: its
# search, the first of its tabs, which are the emoji, and how far apart they are,
# the first emoji, the first sticker under the heading that stays, what is in that
# heading, and the button that opened it. How the stickers are grouped is chosen
# with a button for each way or, on a phone, in a sheet.
PANEL = {
    "narrow": {
        "search": (150, 307), "tabs": (33, 263), "pitch": 44, "emoji": (30, 128), "sticker": (58, 152), "closes": (28, 357),
        "demo": (271, 216), "whatsapp": (315, 216), "network": (363, 216), "title": (80, 216),
        "group": (313, 307), "pack": (200, 151), "folder": (200, 97), "all": (200, 43),
    },
    "wide": {
        "search": (636, 247), "tabs": (416, 205), "pitch": 44, "emoji": (416, 122), "sticker": (430, 109), "closes": (415, 298),
        "demo": (810, 163), "whatsapp": (854, 163), "network": (972, 163), "title": (466, 163),
        "pack": (895, 247), "folder": (938, 247), "all": (981, 247),
    },
}
# The sticker manager, with the demo account and one of WhatsApp: its menus, the
# switch, how they are grouped, what is in the heading that stays, and the first two
# stickers under it. Then the rows of the menu of a pack, and the answer that has
# the sync begin.
MANAGER = {
    "narrow": {
        "add": (33, 143), "menu": (317, 143), "sync": (353, 214), "select": (331, 275),
        "pack": (77, 324), "folder": (197, 324), "all": (321, 324), "on whatsapp": (307, 378), "more": (359, 378),
        "first": (76, 448), "second": (200, 448), "title": (90, 378),
        "move": (200, 609), "new folder": (200, 663), "yes": (266, 513),
    },
    "wide": {
        "add": (293, 63), "menu": (767, 63), "sync": (783, 123), "select": (760, 177),
        "pack": (369, 221), "folder": (548, 221), "all": (729, 221), "on whatsapp": (742, 265), "more": (794, 265),
        "first": (334, 332), "second": (442, 332), "title": (350, 265),
        "move": (790, 323), "new folder": (790, 395), "yes": (616, 491),
    },
}
# The button of a voice message of ours that is the last one, up from the bottom.
VOICE = {"narrow": (82, 107), "wide": (722, 112)}
# The buttons of the header that call, from the right edge.
HEADER = {"narrow": {"video": 137, "voice": 87}, "wide": {"video": 108, "voice": 68}}
# The chat with the albums, some turns of the wheel up from its end: a photo of
# its own, and the third picture of the album of four under it. Then the quote in
# the answer to that one, at the end.
PHOTOS = {
    "narrow": {"turns": 6, "photo": (150, 312), "third": (80, 657), "quote": (330, 585)},
    "wide": {"turns": 6, "photo": (560, 154), "third": (476, 574), "quote": (986, 545)},
}
# The chat list: the middle of its first row and how far apart they are, and
# the only result of a search. Then the tick of a question about a direct chat,
# and in the sheet for a conversation its field, the row for a group, and the
# button that makes one, while nothing is written under it.
LIST = {
    "narrow": {
        "first": 103, "pitch": 74, "result": (150, 184), "tick": (212, 399),
        "field": (200, 225), "new group": (200, 283), "create": (330, 725),
    },
    "wide": {
        "first": 133, "pitch": 66, "result": (150, 174), "tick": (540, 379),
        "field": (550, 120), "new group": (550, 178), "create": (715, 635),
    },
}
# The dialog that links an account, on the line of its middle: the first row of
# the welcome and that of its own list, what the pages of the networks have, the
# button that copies a code or asks for another one, and those of a failure.
LINKING = {
    "narrow": {
        "welcome": 420, "row": 421, "number": 521, "qr": 709, "email": 642, "server": 453, "browser": 520, "user": 587,
        "code": 709, "again": 652, "other": 709,
    },
    "wide": {
        "welcome": 394, "row": 239, "number": 465, "qr": 356, "email": 422, "server": 327, "browser": 394, "user": 461,
        "code": 492, "again": 470, "other": 527,
    },
}
# What tries once more in a toast over a conversation, and what is in the bar
# beside the last message of the chat `ana` that is ours.
AGAIN = {"narrow": (300, 640), "wide": (845, 603)}
HOVER = {"message": (900, 528), "react": (738, 528), "reply": (768, 528), "in a group": (530, 452)}
# The buttons of a call, from the middle of its screen: in a call without
# pictures, in one with them and one camera, and with several.
CALL_BUTTONS = {
    "voice": {"mute": -46, "hangup": 46},
    "speaker": {"mute": -88, "speaker": 0, "hangup": 88},
    "video": {"mute": -88, "camera": 0, "hangup": 88},
    "cameras": {"mute": -109, "camera": -31, "flip": 39, "hangup": 109},
}
# Why a call ends, as the demo is asked for it.
REASONS = ("busy", "declined", "missed", "failed", "elsewhere", "noaudio", "lost")
CALL_AUDIO = "org.mobian_project.CallAudio"
MPRIS = "org.mpris.MediaPlayer2.confluence"


# What is in the last bubble of a conversation, from its lower edge: the link
# that begins a text, the picture of its card, and the first reaction. And the
# switch of the previews, from the upper one.
BUBBLES = {
    "narrow": {"link": (80, 111), "card": (120, 180), "reaction": (47, 119), "previews": (345, 490)},
    "wide": {"link": (456, 94), "card": (496, 180), "reaction": (431, 118), "previews": (921, 405)},
}
# The page about the look: how light it is and two of its themes, the last one with
# their row at its end. Then, some turns of the wheel down, the rows for how dark the
# picture is and for the pattern, further down those for the tails and the time, and
# the one that is the last. And the answer to what that one asks. The messages on top
# are between two corners. A few turns down: what marks two themes, what takes a
# colour back, and the buttons that show them.
LOOK = {
    "narrow": {
        "System": (62, 603), "Solid": (333, 603), "dark": (343, 456), "as the system": (257, 456),
        "dim": (221, 451), "pattern": (250, 506), "doodles": (320, 623), "tails": (250, 525), "drawn": (320, 606), "time": (341, 580),
        "restore": (200, 700), "yes": (195, 384), "preview": (17, 183, 383, 363),
        "System is worn": (79, 425), "Ocean is worn": (175, 425), "no accent": (297, 573), "no own": (297, 628),
        "own": (344, 628), "background": (344, 738),
    },
    "wide": {
        "System": (457, 517), "Solid": (873, 517), "dark": (888, 371), "as the system": (822, 371),
        "dim": (715, 355), "pattern": (670, 410), "doodles": (882, 527), "tails": (670, 429), "drawn": (882, 510), "time": (886, 484),
        "restore": (670, 625), "yes": (550, 363), "preview": (416, 98, 923, 278),
        "System is worn": (478, 337), "Ocean is worn": (574, 337), "no accent": (837, 485), "no own": (837, 540),
        "own": (884, 540), "background": (884, 650),
    },
}
# The ready-made themes as they are saved when they are chosen in the light: accent,
# own bubbles, those of others and what is behind them. That of the last one is
# all of the accent, as far as white can be read on it.
THEMES = {
    "Ocean": ("#1c71d8", "#d0e3fa", "#ffffff", "#e8f0fa"),
    "Forest": ("#26a269", "#cdeed9", "#ffffff", "#e9f4ed"),
    "Sunset": ("#e66100", "#fde0c8", "#ffffff", "#fbf0e8"),
    "Grape": ("#9141ac", "#ecd9f3", "#ffffff", "#f5eef8"),
    "Rose": ("#e01b6a", "#fbd0de", "#ffffff", "#fff5f8"),
    "Sand": ("#986a44", "#e8d5b5", "#ffffff", "#f3eadb"),
    "Solid": (None, "#3077cd", None, None),
}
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

# The service of a phone that moves the sound of a call between the earpiece
# and the loudspeaker.
PHONE_AUDIO = """
from gi.repository import Gio, GLib

NAME, PATH = "org.mobian_project.CallAudio", "/org/mobian_project/CallAudio"
INTERFACE = '''<node><interface name="org.mobian_project.CallAudio">
<method name="EnableSpeaker"><arg name="enable" type="b" direction="in"/><arg name="success" type="b" direction="out"/></method>
<property name="SpeakerState" type="u" access="read"/>
</interface></node>'''
state = 0


def call(bus, sender, path, interface, method, parameters, invocation):
    global state
    state = int(parameters.unpack()[0])
    changed = GLib.Variant("(sa{sv}as)", (NAME, {"SpeakerState": GLib.Variant("u", state)}, []))
    bus.emit_signal(None, PATH, "org.freedesktop.DBus.Properties", "PropertiesChanged", changed)
    invocation.return_value(GLib.Variant("(b)", (True,)))


def tell(bus, sender, path, interface, name):
    return GLib.Variant("u", state)


bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
bus.register_object(PATH, Gio.DBusNodeInfo.new_for_xml(INTERFACE).interfaces[0], call, tell, None)
Gio.bus_own_name_on_connection(bus, NAME, Gio.BusNameOwnerFlags.NONE, lambda *_: print("there", flush=True), None)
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
    kept, and it can be told something the service did not say, or be refused
    something by name, with the words for it in `refused`. What `answers` gives
    for a request, if anything, is said in place of the service."""

    def __init__(self, service, own):
        self.service, self.near = service, None
        self.asked, self.refused = [], {}
        # The last linking that was started.
        self.flow = 0
        self.answers = lambda body: None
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
                frame = json.loads(line)
                self.asked.append(frame["body"])
                words = self.refused.get(frame["body"]["method"])
                body = {"reply": "error", "message": words} if words else self.answers(frame["body"])
                if body is None:
                    far.sendall(line)
                    continue
                answer = {"t": "res", "id": frame["id"], "body": body}
                with self.telling:
                    near.sendall(json.dumps(answer).encode() + b"\n")
            far.shutdown(socket.SHUT_WR)
        except OSError:
            pass  # one of the two has ended

    def down(self, near, far):
        try:
            for line in far.makefile("rb"):
                self.flow = max(self.flow, json.loads(line)["body"].get("flow") or 0)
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
    parser.add_argument("--attachment-pair", action="store_true", help="Exercise a two-file selection and retry only")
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
    # What opens a link here only notes it: no browser of this machine is ever
    # started, and no page is asked for.
    opened = os.path.join(home, "opened")
    opener = os.path.join(home, "open-link")
    with open(opener, "w") as f:
        f.write(f'#!/bin/sh\nprintf "%s\\n" "$1" >> "{opened}"\n')
    os.chmod(opener, 0o700)
    os.makedirs(os.path.join(env["XDG_DATA_HOME"], "applications"))
    with open(os.path.join(env["XDG_DATA_HOME"], "applications", "links.desktop"), "w") as f:
        f.write(f"[Desktop Entry]\nType=Application\nName=Links\nExec={opener} %u\nMimeType=x-scheme-handler/http;x-scheme-handler/https;\n")
    os.makedirs(env["XDG_CONFIG_HOME"], exist_ok=True)
    with open(os.path.join(env["XDG_CONFIG_HOME"], "mimeapps.list"), "w") as f:
        f.write("[Default Applications]\nx-scheme-handler/http=links.desktop\nx-scheme-handler/https=links.desktop\n")
    procs = []
    app_log = os.path.join(home, "app.log")

    # The steps of a run without movement whose first picture was another one.
    uneven = []

    def apart(one, other):
        """The parts of the screen that are not the same in two pictures of it, each
        from the left, the top, the right and the bottom. Three things come and go
        by themselves and are none of it: the cursor of a text, the line that says
        how far a list is scrolled and the frame, in a colour, round what has the
        focus."""
        left = set()
        for y, (a, b) in enumerate(zip(one, other)):
            if a != b:
                left.update((i // 3, y) for i in range(0, len(a), 3) if a[i : i + 3] != b[i : i + 3])

        def box(points):
            columns, rows = [x for x, _ in points], [y for _, y in points]
            return min(columns), min(rows), max(columns), max(rows)

        parts = []
        while left:
            # All that hangs together.
            piece = [left.pop()]
            for x, y in piece:
                near = [(x + i, y + j) for i in (-1, 0, 1) for j in (-1, 0, 1) if (x + i, y + j) in left]
                left.difference_update(near)
                piece += near
            x0, y0, x1, y1 = box(piece)
            within = sum(x0 + 10 <= x <= x1 - 10 and y0 + 10 <= y <= y1 - 10 for x, y in piece)
            tint = sum(abs(one[y][3 * x + 2] - one[y][3 * x]) for x, y in piece) / len(piece)
            is_line = x1 - x0 < 8 and y1 - y0 >= 15 or y1 - y0 < 8 and x1 - x0 >= 100
            is_frame = min(x1 - x0, y1 - y0) >= 28 and within * 20 < len(piece) and tint > 20
            # The round ends of such a line are apart from it.
            if not (is_line or is_frame or len(piece) < 6):
                parts.append((x0, y0, x1, y1))

        # The letters of a word are one part.
        joined = []
        for part in sorted(parts, key=lambda part: (part[1], part[0])):
            for i, (x0, y0, x1, y1) in enumerate(joined):
                if part[0] <= x1 + 12 and part[2] >= x0 - 12 and part[1] <= y1 + 12 and part[3] >= y0 - 12:
                    joined[i] = (min(x0, part[0]), min(y0, part[1]), max(x1, part[2]), max(y1, part[3]))
                    break
            else:
                joined.append(part)
        return joined

    def shot(name):
        early = None
        if motion == "off":
            for by in ("1", "-1"):
                time.sleep(0.1)
                subprocess.run(["xdotool", "mousemove_relative", "--", by, by], env=env, check=True)
            time.sleep(0.05)
            early = os.path.join(home, "early")
            shutil.copy(os.path.join(fbdir, "Xvfb_screen0"), early)
        # Without a window manager GTK only paints a new frame on input.
        time.sleep(0.4)
        subprocess.run(["xdotool", "mousemove_relative", "--", "1", "1"], env=env, check=True)
        time.sleep(0.4)
        subprocess.run(["xdotool", "mousemove_relative", "--", "-1", "-1"], env=env, check=True)
        time.sleep(0.3)
        xwd2png.main(os.path.join(fbdir, "Xvfb_screen0"), os.path.join(out, f"{name}-{size}.png"))
        if early:
            parts = apart(xwd2png.read(early)[1], xwd2png.read(os.path.join(fbdir, "Xvfb_screen0"))[1])
            if parts:
                xwd2png.main(early, os.path.join(out, f"{name}-early-{size}.png"))
                uneven.append((name, parts))
        held = [path for p in procs if p.poll() is None for path in real_devices(p.pid)]
        assert not held, f"a real device is open: {held}"
        # The toolkit says so of what gets less room than what is in it needs,
        # which then goes on outside of it.
        short = logged("Trying to measure .*") if os.path.exists(app_log) else []
        assert not short, f"something is not as high as what it holds: {short}"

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

    def click(x, y, button="1"):
        xdo("mousemove", str(x), str(y), "click", button)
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

    def place_of(of, name):
        """Where a button of the call on screen is: its screen is a sheet at the
        bottom of a phone, and a card in the middle of a wide window."""
        up = 84 if width < 700 else (height - 680) // 2 + 80
        return width // 2 + CALL_BUTTONS[of][name], height - up

    def header_button(name):
        """Calls who the conversation is with."""
        click(width - HEADER["narrow" if narrow else "wide"][name], 24)

    def call_button(of, name, button="1"):
        click(*place_of(of, name), button)

    def links_opened():
        """The links that were opened so far. Asked before one is touched, it
        makes sure that this is all that comes of it."""
        for scheme in ("http", "https"):
            says = subprocess.run(["gio", "mime", f"x-scheme-handler/{scheme}"], env=env, stdout=subprocess.PIPE, text=True, timeout=20)
            assert "links.desktop" in says.stdout.splitlines()[0], says.stdout
        if not os.path.exists(opened):
            return []
        with open(opened, encoding="utf-8") as f:
            return f.read().splitlines()

    def camera_log():
        """The cameras that were started so far, and how many are on."""
        started = logged(r"camera on: (\S+)")
        return started, len(started) - len(logged("camera off"))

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

        def start_program(sized=True, **other):
            """Starts the program and waits for its window."""
            with open(app_log, "a") as log:
                procs.append(subprocess.Popen([app], env={**told, **other}, stderr=log))
            subprocess.run(
                ["xdotool", "search", "--sync", "--onlyvisible", "--class", "confluence"],
                env=env, check=True, timeout=30, stdout=subprocess.DEVNULL,
            )
            time.sleep(1)
            # No window manager to maximize it: size the window to the screen.
            if sized:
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
            click(200 if narrow else pane // 2, 482 if narrow else 480)  # the button
            assert logged("looking for the daemon once more"), "the button does not try again"
            shot("00b-loading")
            assert gave_up() == 1, "too slow a machine for this picture"
            procs.remove(alone)
            alone.terminate()
            alone.wait(timeout=10)

            # One that ends right after each connection is not there either.
            os.makedirs(os.path.join(nowhere, "confluence"), mode=0o700)
            ends = socket.socket(socket.AF_UNIX)
            ends.bind(os.path.join(nowhere, "confluence", "daemon.sock"))
            ends.listen()
            came = []

            def hang_up():
                while True:
                    try:
                        near, _ = ends.accept()
                    except OSError:
                        return
                    came.append(time.time())
                    near.close()

            threading.Thread(target=hang_up, daemon=True).start()
            alone = start_program(XDG_RUNTIME_DIR=nowhere, CONFLUENCE_KEEP_SERVICE="1")
            until("it gave up on one that ends again and again", lambda: gave_up() > 1)
            assert len(came) > 2, came
            shot("00c-ends-again-and-again")
            procs.remove(alone)
            alone.terminate()
            alone.wait(timeout=10)
            ends.shutdown(socket.SHUT_RDWR)
            ends.close()

        narrow = width < 700
        # Beside a conversation the list takes a third of the window, within these
        # limits.
        pane = 0 if narrow else min(max(width * 32 // 100, 300), 420)
        if not args.older_service and not args.attachment_pair:
            without_a_service()
        relay = Relay(service, os.path.join(home, "relay", "confluence", "daemon.sock"))

        window = start_program()
        time.sleep(1)
        shot("01-welcome")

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

        if args.attachment_pair:
            from pathlib import Path
            open_chat("luis")
            paths = [Path(home) / name for name in ("red.png", "blue.png")]
            for path, color in zip(paths, [(220, 35, 35, 255), (35, 35, 220, 255)]):
                write_png(str(path), 640, 400, color)
            uris = "\r\n".join(path.as_uri() for path in paths)
            clip = subprocess.Popen([sys.executable, "-c", COPIED, uris], env=env, stdout=subprocess.PIPE, text=True)
            procs.append(clip)
            assert clip.stdout.readline() == "copied\n"
            xdo("key", "ctrl+v")
            time.sleep(1)
            xdo("type", "--delay", "12", "Red and blue")
            shot("pair-preview")

            def pictures():
                return [m for m in held_by("luis").values() if m["outgoing"] and m["content"].get("mime") == "image/png"]

            method = "send_media" if args.older_service else "send_files"
            relay.refused[method] = "This kind of message is not allowed in this chat"
            xdo("key", "Return")
            first = until("pictures offered", lambda: relay.requests(method))[0]
            if not args.older_service:
                selection = first["selection"]
                assert [i["path"] for i in selection["files"]] == list(map(str, paths))
                assert selection["caption"] == "Red and blue"
                assert not relay.requests("send_media")
            shot("pair-refused")
            assert not pictures()
            del relay.refused[method]
            xdo("key", "Return")
            until("the same pictures offered again", lambda: len(relay.requests(method)) >= 2)
            assert relay.requests(method)[1] == first
            until("two pictures sent", lambda: len(pictures()) == 2 and all(m["status"] == "sent" for m in pictures()))
            sent = pictures()
            if not args.older_service:
                assert sent[0]["album"] and sent[0]["album"] == sent[1]["album"]
                assert len(relay.requests(method)) == 2
            else:
                assert len(relay.requests(method)) == 3
            assert [m["content"]["caption"] for m in sent] == ["Red and blue", None]
            shot("pair-sent")
            return 0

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

        def rests(what):
            """With nothing in sight that plays or moves, the program has nothing to
            do."""
            pid = next(p.pid for p in reversed(procs) if p.args == [app])

            def spent():
                with open(f"/proc/{pid}/stat") as f:
                    told = f.read().rsplit(")", 1)[1].split()
                return (int(told[11]) + int(told[12])) / os.sysconf("SC_CLK_TCK")

            time.sleep(12)  # the cursor of a text blinks for ten after a key
            before = spent()
            time.sleep(10)
            took = spent() - before
            print(f"ui shots: {took:.2f} s of a processor in ten, with {what}", flush=True)
            assert took <= AT_REST, f"the program does not rest with {what}"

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

            click(40, row)  # the focus is in the row, and goes along
            for key, tab in enumerate(("whatsapp", "telegram", "matrix", "signal"), 2):
                xdo("key", f"ctrl+{key}")
                shot(f"40-tab-{tab}")
                assert interface()["tab"] == tab, interface()
                if narrow and tab in ("matrix", "signal"):
                    _, lines = xwd2png.read(os.path.join(fbdir, "Xvfb_screen0"))
                    edge = lines[row][3 * (width - 12) :][:3]
                    assert max(edge) - min(edge) <= 25, f"{tab} is on, and nothing is to be seen of the one after it"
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

        def row_of(chat):
            """Where the row of a chat is, in the tab with all of them."""
            chats = [c for c in client.call("list_chats")["chats"] if not c.get("archived")]
            chats.sort(key=lambda c: (not c.get("pinned"), -c["last_ts"]))
            at = 1 + next(i for i, c in enumerate(chats) if c["id"] == chat)  # after the archive
            place = LIST["narrow" if narrow else "wide"]
            return 150, place["first"] + place["pitch"] * at

        def menu_on(chat):
            """Opens the menu of a chat. Gives where that was."""
            at = row_of(chat)
            click(*at, "3")
            return at

        def choose(at, entry, entries):
            """Touches an entry of that menu, counted from the first one."""
            from_end = entries - 1 - entry
            if narrow:
                click(120, height - 44 - 54 * from_end)
            elif at[1] + 30 + 36 * entries < height:
                click(at[0], at[1] + 40 + 36 * entry)
            else:  # it opened upwards
                click(at[0], at[1] - 40 - 36 * from_end)
            time.sleep(0.4)

        def escape():
            xdo("key", "Escape")
            time.sleep(0.6)

        def look_for(text):
            """Writes in the search field that has the focus, over what is there."""
            xdo("key", "ctrl+a")
            xdo("type", "--delay", "30", text)
            time.sleep(1.5)

        def chat_now(id):
            return next((c for c in client.call("list_chats")["chats"] if c["id"] == id), None)

        def the_rows():
            """What the rows say of their chats, the menu of a chat, and what is
            asked before something is lost."""
            place = LIST["narrow" if narrow else "wide"]
            xdo("key", "ctrl+1")
            time.sleep(0.5)
            chats = {c["id"]: c for c in client.call("list_chats")["chats"]}
            marks = {
                "ana": {"last_outgoing": True, "last_status": "delivered", "marked_unread": True},
                "luis": {"last_outgoing": True, "last_status": "failed", "preview": "🚫"},
                "media": {"last_outgoing": True, "last_status": "pending", "preview": "📷 Sunset from the roof", "unread": 120},
                "wa-marta": {"muted": True, "marked_unread": True},
                "tg-old-flat": {"muted": True, "unread": 2},
            }
            for id, change in marks.items():
                relay.tell("chat", chat={**chats[id], **change})
            relay.tell("typing", account=account, chat="family", users=["Carlos"])
            shot("60-rows")
            restyle(compact=True)
            shot("60b-compact")
            restyle(compact=False)
            relay.tell("typing", account=account, chat="family", users=[])
            for id in marks:
                relay.tell("chat", chat=chats[id])
            time.sleep(0.5)

            for chat, name in (
                ("family", "61-menu-of-a-group"),
                ("ana", "61b-menu-of-a-direct-chat"),
                ("wa-neighbours", "61c-menu-of-a-member"),
            ):
                menu_on(chat)
                shot(name)
                escape()

            # For how long is another page of the menu.
            at = menu_on("luis")
            choose(at, 2, 7)
            shot("61d-menu-mute")
            choose(at, 3, 4)
            until("it is muted", lambda: chat_now("luis")["muted"])
            assert relay.requests("set_chat_muted")[-1]["until"] == 0, relay.requests("set_chat_muted")

            # To leave a question does nothing.
            for chat, entry, method, name in (
                ("ana", 4, "clear_chat", "62-ask-to-clear"),
                ("ana", 5, "set_blocked", "62b-ask-to-block"),
                ("ana", 6, "delete_chat", "62c-ask-to-delete"),
                ("wa-neighbours", 6, "leave_chat", "62d-ask-to-delete-and-leave"),
            ):
                choose(menu_on(chat), entry, 7)
                shot(name)
                if method == "delete_chat":
                    click(*place["tick"])
                    shot(f"{name}-for-both")
                escape()
                assert not relay.requests(method), f"{method} without a yes"

            # A group that was left stays in the list, with nothing to leave.
            choose(menu_on("wa-neighbours"), 5, 7)
            xdo("key", "--delay", "200", "Tab", "Return")  # from the answer that does nothing
            until("the group was left", lambda: chat_now("wa-neighbours").get("membership") == "left")
            time.sleep(0.5)
            menu_on("wa-neighbours")
            shot("61e-menu-of-a-group-left")
            escape()

            # What was not done is said, and the row stays as it was.
            relay.refused["set_chat_pinned"] = "Connection lost"
            choose(menu_on("ana"), 1, 7)
            shot("62e-refused")
            relay.refused.clear()
            assert not chat_now("ana")["pinned"], "it was pinned all the same"

        def the_search():
            """The search in everything, whatever the tab, and the archive."""
            place = LIST["narrow" if narrow else "wide"]
            if narrow:
                click(24, 24)
            # With a keyboard it is enough to type.
            xdo("type", "--delay", "30", "flat")
            time.sleep(1.5)
            shot("63-search-archived")
            look_for("the")
            shot("63b-search-both")
            look_for("zzz")
            shot("63c-nothing-found")
            look_for("noor")
            xdo("mousemove", *map(str, place["result"]), "mousedown", "1")  # held, as with a finger
            time.sleep(1)
            xdo("mouseup", "1")
            shot("63d-held")
            escape()
            click(150, 84 if narrow else 74)  # the field
            # What was found follows its message: an edit, then a deletion for
            # everyone. Only the program is told of them, and once the service
            # has nothing more to say of that message: its file is here.
            look_for("sunset")
            until("the photo is here", lambda: held_by("media")["m-photo"]["content"]["path"])
            photo = held_by("media")["m-photo"]
            time.sleep(0.5)
            for body, name in (
                ({**photo["content"], "caption": "A quiet sunset over the hills"}, "63f-found-and-edited"),
                ({"type": "deleted"}, "63g-found-and-deleted"),
            ):
                relay.tell("messages", account=account, chat="media", messages=[{**photo, "content": body}])
                shot(name)
            look_for("roof")
            went = arrivals()
            click(*place["result"])
            until("it went to the message", lambda: arrivals() > went)
            shot("63e-at-the-message")
            if narrow:
                click(24, 24)
            escape()

            click(150, place["first"])
            shot("64-archive")
            click(150, 103 if narrow else 93, "3")
            shot("64b-menu-in-the-archive")
            escape()
            escape()
            shot("64c-back")

        def new_conversations():
            """The sheet to begin a conversation, and the page of a group."""
            place = LIST["narrow" if narrow else "wide"]
            if narrow:
                click(width - 48, height - 92)
                time.sleep(1)
                shot("65-new-conversation")
                click(*place["field"])
            else:
                xdo("key", "ctrl+n")
                time.sleep(1.5)
                shot("65-new-conversation")
            look_for("elena")
            shot("65b-without-accents")
            look_for("+1 555 0199")
            shot("65c-an-address")
            look_for("zzz")
            shot("65e-nobody")
            # Why nobody is there is said once, however much is typed.
            relay.refused["list_contacts"] = "Connection lost"
            look_for("nobody here")
            shot("65f-nobody-can-say")
            relay.refused.clear()
            # The service may find somebody by another name than the list has.
            elena = next(c for c in client.call("list_contacts", account=account)["contacts"] if c["name"].endswith("Brandt"))
            asks = lambda body: body["method"] == "list_contacts" and body.get("query") == "@ellie"
            relay.answers = lambda body: {"reply": "contacts", "contacts": [elena]} if asks(body) else None
            look_for("@ellie")
            shot("65g-by-another-name")
            relay.answers = lambda body: None

            # Enter right behind the last letter is for what was written, and
            # waits for somebody whom only the service can find.
            for pause in ("8", "100"):
                asked = len(relay.requests("start_chat"))
                xdo("key", "ctrl+a")
                xdo("type", "--delay", pause, "luis")
                xdo("key", "Return")
                until("the conversation opened", lambda: len(relay.requests("start_chat")) > asked)
                assert relay.requests("start_chat")[-1]["contact"] == "luis", relay.requests("start_chat")
                time.sleep(1)
                if narrow:
                    click(24, 24)
                action("new-chat")
                click(*place["field"])
            known = {c["id"] for c in client.call("list_chats")["chats"]}
            time.sleep(1)  # the whole list is there
            relay.answers = lambda body: time.sleep(3) if body["method"] == "list_contacts" else None
            xdo("type", "--delay", "8", "+1 555 0199")
            xdo("key", "Return")
            shot("65h-waited-for")
            relay.answers = lambda body: None
            begun = until("the conversation began", lambda: {c["id"] for c in client.call("list_chats")["chats"]} - known).pop()
            assert begun == "+1 555 0199", begun
            time.sleep(1)
            shot("65d-begun")
            if narrow:
                click(24, 24)
            # For the other side too, which is a part of the question.
            choose(menu_on(begun), 6, 7)
            click(*place["tick"])
            xdo("key", "--delay", "200", "Tab", "Tab", "Return")
            until("the chat is gone", lambda: not chat_now(begun))
            assert relay.requests("delete_chat")[-1]["for_everyone"], relay.requests("delete_chat")

            action("new-chat")
            click(*place["new group"])
            time.sleep(0.5)
            shot("66-new-group")
            click(*place["field"])
            for name in ("bruno", "elena"):
                look_for(name)
                xdo("key", "Return")
                time.sleep(0.3)
            shot("66b-two-people")
            x, y = place["create"]
            click(x - 200, y)  # the field for the name
            xdo("type", "--delay", "30", "Senderismo")
            shot("66c-ready")
            # Why it was refused is said there, and what was filled in stays.
            relay.refused["create_group"] = "Connection lost"
            click(x, y)
            shot("66d-refused")
            relay.refused.clear()
            click(x, y - 20)  # over the words
            made = lambda: next((c for c in client.call("list_chats")["chats"] if c["name"] == "Senderismo"), None)
            group = until("the group was made", made)["id"]
            assert len(relay.requests("create_group")[-1]["members"]) == 2, relay.requests("create_group")
            time.sleep(1)
            shot("66e-group-opened")
            if narrow:
                click(24, 24)

            # One's own group can be deleted for all.
            menu_on(group)
            shot("67-menu-of-an-own-group")
            escape()
            choose(menu_on(group), 7, 8)
            shot("67b-ask-to-delete-for-everyone")
            xdo("key", "--delay", "200", "shift+Tab", "Return")  # over the answer that does nothing
            until("the group is gone", lambda: not chat_now(group))
            time.sleep(1)
            shot("67c-gone")

            # An account is chosen where there are several.
            second = link_account()
            action("new-chat")
            shot("68-accounts-to-choose-from")
            escape()
            client.call("remove_account", account=second)
            time.sleep(0.5)

        def the_third_pane():
            """The page about a chat beside the conversation, on a window that has
            room for both, and where it is when the window has no more."""
            head = (470, 28)
            page = width - 180

            def size(to):
                xdo("windowsize", windows()[0], str(to), str(height))
                time.sleep(1)

            open_chat("family")
            click(*head)
            time.sleep(0.8)
            shot("95-beside")
            open_chat("ana")
            shot("95b-of-another-chat")
            click(page, 400)
            time.sleep(1)
            shot("95c-media-beside-it")
            open_chat("family")
            size(1000)
            shot("95d-without-room")
            click(*DETAILS["wide"]["head"])
            time.sleep(0.8)
            shot("95e-a-dialog")
            size(width)
            shot("95f-beside-again")

            # It goes with the group that is left, or that is gone, and so does the
            # sheet that adds people. It comes with the next chat.
            def own_group():
                group = client.call("create_group", account=account, name="Senderismo", members=["bruno", "elena"])["chat"]["id"]
                open_chat(group)
                return group

            def add():
                click(page, 622)
                time.sleep(1)

            group = own_group()
            shot("95g-own-group")
            add()
            shot("95h-adding")
            client.call("leave_chat", account=account, chat=group)
            until("the group was left", lambda: chat_now(group)["membership"] == "left")
            time.sleep(1)
            shot("95i-left")
            open_chat("family")
            shot("95j-there-again")
            group = own_group()
            add()
            client.call("leave_chat", account=account, chat=group, delete=True)
            until("the group is gone", lambda: not chat_now(group))
            time.sleep(1)
            shot("95k-gone")
            open_chat("family")
            click(*head)
            time.sleep(0.8)
            shot("95l-closed")
            open_chat("ana")
            shot("95m-stays-closed")

        def how_it_went():
            client.call("hello")
            ok = all(p.poll() is None for p in procs)
            explained = True
            for name, parts in uneven:
                why = next((why for why, names in LATE.items() if name in names), None)
                print(f"ui shots: {name} was another one at first, {why or 'AND NOBODY KNOWS WHY'}: {parts[:4]}", flush=True)
                explained = explained and why is not None
            print("ui shots:", "A PROCESS DIED" if not ok else "ok" if explained else "SOMETHING MOVED", "->", out)
            return 0 if ok and explained else 1

        if width >= VERY_WIDE:
            the_third_pane()
            return how_it_went()
        if not args.older_service:
            tabs()
            the_rows()
            the_search()
            new_conversations()
        open_chat("ana")
        shot("03-chat")
        if not args.older_service:
            quotes()

        click(width - 200, height - 32)  # the message entry
        xdo("type", "--delay", "20", "Hola, probando")
        shot("04-typed")
        known = held_by("ana")
        xdo("key", "ctrl+Return")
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

        panel = PANEL["narrow" if narrow else "wide"]

        def in_panel(name, tab=None):
            """Touches something of the sticker panel, or one of its tabs."""
            x, up = panel[name]
            click(x + (panel["pitch"] * tab if tab else 0), height - up)

        if narrow:
            click(COMPOSER["narrow"]["panel"], height - 28)
            time.sleep(1)
            shot("06b-stickers")
            # Holding a sticker shows it large and sends nothing.
            before = held_by("ana")
            x, up = panel["sticker"]  # the saved one, among the favourites
            xdo("mousemove", str(x), str(height - up), "mousedown", "1")
            time.sleep(1.2)
            xdo("mouseup", "1")
            time.sleep(1)
            shot("06b2-preview")
            assert held_by("ana").keys() == before.keys(), "holding a sticker sent it"
            xdo("key", "Escape")
            time.sleep(0.6)
            in_panel("sticker")
            time.sleep(1)
            shot("06c-sticker-sent")
            sent = [m for key, m in held_by("ana").items() if key not in before]
            assert len(sent) == 1 and sent[0]["outgoing"], "a tap on a sticker did not send it"
            # After the emoji: the recent ones, the favourites, the pack.
            in_panel("tabs", 3)
            shot("06d-pack")
            in_panel("search")
            xdo("type", "--delay", "20", "colo")
            time.sleep(0.8)
            shot("06e-search")
            # One step back at a time: what is looked for, the panel, and only
            # then the conversation.
            xdo("key", "Escape")
            time.sleep(0.6)
            shot("06f-search-left")
            click(24, 24)
            time.sleep(0.5)
            shot("06g-panel-left")

        # Video call button in the conversation header. With one camera there
        # is nothing to change it for.
        assert camera_log() == ([], 0), "a camera was opened without a call"
        header_button("video")
        time.sleep(0.5)
        shot("07-calling")
        if not args.older_service:
            until("the camera is on", lambda: camera_log() == (["test.front"], 1))
            time.sleep(1)
            shot("08-in-call")
            call_button("video", "camera", "3")
            shot("08c-rotate-with-one-camera")
            xdo("key", "Escape")
            time.sleep(0.6)
            assert client.call("list_calls")["calls"], "Escape in the menu of the camera ended the call"
        else:
            time.sleep(2.5)
            # What such a service does once a call was answered on its
            # notification: the screen of the call stays.
            open_chat("ana")
            shot("08-in-call")
            assert not logged("its screen was left"), "the screen of the call went away"
        for call in client.call("list_calls")["calls"]:
            client.call("call", account=call["account"], action={"action": "hangup", "call": call["id"]})
        shot("08b-call-ended")
        assert camera_log()[1] == 0, "the camera is on after the call"

        if narrow:
            click(24, 24)  # back to the list
            shot("09-back")
        open_chat("family")  # it holds a received sticker
        shot("09b-group")
        if narrow:
            click(24, 24)
        # The primary menu, at the end of the list.
        click((width if narrow else pane) - 24, 24)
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
        first = height - 339 if narrow else height // 2 - 121  # the row of WhatsApp
        click(width // 2, first)
        shot("12-whatsapp")
        leave_dialog()
        action("add-account")
        click(width // 2, first + 69)  # Telegram
        shot("12b-telegram")
        leave_dialog()

        # The sticker manager.
        action("stickers")
        shot("13-manager")
        xdo("key", "Escape")
        time.sleep(0.8)

        # The settings: where their dialog starts, and in it the middle of a
        # row and the control at its end. Down from there everything is at the
        # same place on a phone and beside the index, but for the end of a page
        # that goes on out of sight.
        settings_top = height - 635 if narrow else (height - 640) // 2
        row_middle, row_end = (150, width - 43) if narrow else (width // 2 + 50, width // 2 + 335)

        def settings_page(name):
            action("settings-page", f"'{name}'")

        def press(x, down, at_end=False):
            click(x, settings_top + down - (10 if narrow and at_end else 0))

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
        time.sleep(0.5)
        shot("14-appearance")
        to_the_end()
        shot("14b-motion")
        leave_settings()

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
                click(24, 74)  # back to the list, under the bar of the player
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
            tap("m-photo")
            time.sleep(0.5)

            def drag(down):
                """A picture is taken down so far, and let go of."""
                xdo("mousemove", str(width // 2), str(height // 2), "mousedown", "1")
                for _ in range(down // 10):
                    xdo("mousemove_relative", "--", "0", "10")
                    time.sleep(0.03)
                time.sleep(0.2)
                glance(f"19c-dragged-down-{down}")
                xdo("mouseup", "1")

            def is_black():
                """Whether what is around a picture is all there is beside it. The line
                of the focus is at the edge of the window."""
                _, lines = xwd2png.read(os.path.join(fbdir, "Xvfb_screen0"))
                return not any(lines[height * 9 // 10][3 * 10 : 3 * 40])

            drag(60)
            shot("19d-came-back")
            assert is_black(), "a picture that was let go of too early is gone"
            xdo("mousemove", str(width // 2), str(height // 2), "click", "--repeat", "2", "--delay", "60", "1")
            shot("19e-looked-at-closely")
            xdo("click", "--repeat", "2", "--delay", "60", "1")
            time.sleep(0.5)
            drag(120)
            shot("19f-taken-away")
            assert not is_black(), "a picture that was dragged down is still there"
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
            click(*CHAT_MENU["narrow" if narrow else "wide"]["media"])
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

        def send():
            """Has what is written leave, from the keyboard. On a phone Enter
            alone begins a new line."""
            xdo("key", "ctrl+Return" if narrow else "Return")

        def say(text):
            """Sends a text and waits for the answer. There is one bubble for
            it the whole time, whatever the service tells first."""
            holds = lambda: [int(n) for n in logged(r"the list holds (\d+) messages")]
            write(text)
            before, told, held = held_by("ana"), len(holds()), holds()[-1]
            send()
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
            send()
            until("it was edited", lambda: any(m["edited"] and m["content"]["body"] == "Claro que si" for m in held_by("ana").values()))

            # One that is not sent, not at the second time either, and goes.
            before = held_by("ana")
            write("/fail")
            send()
            until("it failed", lambda: any(m["status"] == "failed" for m in newer(before, True)))
            time.sleep(0.5)
            shot("34-failed")
            click(width - 120 if narrow else 976, height - 116)
            assert relay.requests("resend"), "a touch did not try again"
            until("it failed again", lambda: any(m["status"] == "failed" for m in newer(before, True)))
            time.sleep(0.5)
            # Low enough for the menu to open above, as the others do.
            at = menu_of({"narrow": (360, 166), "wide": (1026, 148)})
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
            menu_of({"narrow": (360, 130), "wide": (1026, 130)})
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
            pick(menu_of({"narrow": (360, 93), "wide": (1026, 93)}), 2)
            xdo("type", "--delay", "15", " todo")
            time.sleep(0.3)
            relay.tell("messages", account=account, chat="luis", messages=[{**told, "content": {"type": "deleted"}}])
            shot("32b-deleted-while-editing")
            edits = len(relay.requests("edit_message"))
            send()
            until("it left as a message", lambda: relay.requests("send_text")[-1]["body"] == "Casi todo")
            assert len(relay.requests("edit_message")) == edits, "it changed a message that is deleted"
            relay.tell("message_removed", account=account, chat="luis", message="told-1")

            # A look at a picture before it leaves.
            folder = os.path.join(home, "pictures")
            os.makedirs(folder)
            write_png(os.path.join(folder, "sunset.png"), 640, 400, (220, 120, 60, 255))
            click(COMPOSER["narrow" if narrow else "wide"]["attach"], height - 28)
            click(*((120, height - 165) if narrow else (991, 544)))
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
            files_method = "send_files" if "send_files" in client.call("hello")["features"] else "send_media"
            assert not relay.requests(files_method), "it left before anybody looked at it"
            xdo("key", "Return")
            sent = until("the picture left", lambda: relay.requests(files_method))[0]
            if files_method == "send_files":
                assert sent["selection"]["files"][0]["kind"] == "image"
                assert sent["selection"]["caption"] == "Mira que cielo"
            else:
                assert (sent["media"]["kind"], sent["media"]["caption"]) == ("image", "Mira que cielo"), sent

            # What was copied in a browser: a link is a text, and a picture
            # with its address is a picture.
            link = "https://example.org/some/page"
            for name, what in (("37b-pasted-link", [link]), ("37c-pasted-picture", [link, os.path.join(folder, "sunset.png")])):
                browser = subprocess.Popen([sys.executable, "-c", COPIED, *what], env=env, stdout=subprocess.PIPE, text=True)
                procs.append(browser)
                assert browser.stdout.readline() == "copied\n"
                texts, media = len(relay.requests("send_text")), len(relay.requests(files_method))
                write("Lee ")
                xdo("key", "ctrl+v")
                time.sleep(1)
                shot(name)
                if len(what) == 1:
                    send()
                    until("the link left", lambda: relay.requests("send_text")[texts:])
                    assert relay.requests("send_text")[-1]["body"] == "Lee " + link, relay.requests("send_text")[-1]
                else:
                    xdo("key", "Return")
                    sent = until("the pasted picture left", lambda: relay.requests(files_method)[media:])[0]
                    picture = sent["selection"]["files"][0] if files_method == "send_files" else sent["media"]
                    assert picture["kind"] == "image"
                    assert len(relay.requests("send_text")) == texts, "the address left as well"
                procs.remove(browser)
                browser.terminate()
                browser.wait()

            # The search, and from what it finds to where it is.
            open_chat("ana")
            click(width - 28, 28)
            click(*CHAT_MENU["narrow" if narrow else "wide"]["search"])
            xdo("type", "--delay", "20", "window")
            time.sleep(1)
            shot("38-search")
            went = arrivals()
            click(middle, 100 if narrow else 90)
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

        def the_composer():
            """What a message is written with: the entry, what is answered over it,
            the emoji, what Enter does, and a recording from the finger on the
            button to the bubble."""
            kind = "narrow" if narrow else "wide"
            place, (at, up) = COMPOSER[kind], RECORD[kind]
            row = height - 28
            media = lambda: relay.requests("send_media")
            texts = lambda: [asked["body"] for asked in relay.requests("send_text")]

            open_chat("ana")
            shot("58-empty")
            write("Una linea")
            shot("58b-with-text")
            xdo("key", "ctrl+a")
            for n in range(9):
                xdo("type", "--delay", "10", f"Linea {n + 1}, que sigue un poco")
                xdo("key", "shift+Return")
            shot("58c-as-high-as-it-gets")
            xdo("key", "ctrl+a", "BackSpace")
            glance("58d-low-again")
            time.sleep(0.5)
            pick(menu_of(THEIRS), 4)
            shot("58e-with-a-reply")
            xdo("type", "--delay", "15", "Claro que si, a las ocho")
            shot("58f-an-answer")
            restyle(scheme="dark")
            shot("58g-an-answer-dark")
            restyle(scheme="system")
            xdo("key", "ctrl+a", "BackSpace")
            escape()
            shot("58h-no-reply")

            # Enter does what was chosen, and by itself what suits the window.
            def enters(choice, sends):
                client.call("set_settings", changes={"composer": {"enter_sends": choice}})
                time.sleep(0.5)
                before = len(texts())
                write(f"Con {choice}")
                xdo("key", "Return")
                time.sleep(1)
                assert texts()[before:] == ([f"Con {choice}"] if sends else []), (choice, texts()[before:])
                if not sends:
                    xdo("type", "--delay", "15", "y otra")
                    xdo("key", "ctrl+Return")
                    until("it was sent", lambda: texts()[before:] == [f"Con {choice}\ny otra"])

            enters("on", True)
            enters("off", False)
            enters("auto", not narrow)
            until("all of it was answered", lambda: not list(held_by("ana").values())[-1]["outgoing"])
            time.sleep(1)

            # The emoji, which go in the text.
            write("Vale ")
            click(place["panel"], row)
            in_panel("tabs")
            time.sleep(0.5)
            shot("58i-emoji")
            in_panel("emoji")
            in_panel("search")
            xdo("type", "--delay", "20", "corazon")
            time.sleep(0.8)
            shot("58j-emoji-search")
            in_panel("emoji")
            shot("58k-emoji-chosen")
            before = len(texts())
            in_panel("closes")
            time.sleep(0.5)
            write("")
            xdo("key", "ctrl+Return")
            until("it left", lambda: texts()[before:])
            words = texts()[-1]
            assert words.startswith("Vale ") and len(words) > 6 and all(ord(sign) > 0x2000 for sign in words[5:].strip()), words

            # A recording, for as long as the button is held.
            def hold(seconds):
                xdo("mousemove", str(at), str(up), "mousedown", "1")
                time.sleep(seconds)

            def slide(across, down):
                for _ in range(10):
                    xdo("mousemove_relative", "--", str(across), str(down))
                    time.sleep(0.03)

            open_chat("luis")
            time.sleep(0.5)
            write("")
            xdo("key", "ctrl+a", "BackSpace")  # what may be there from before
            rests("a conversation on screen")
            before = len(media())
            hold(1.6)
            glance("59-held")
            slide(-6, 0)
            glance("59b-sliding-to-cancel")
            slide(-6, 0)
            glance("59c-cancelled")
            xdo("mouseup", "1")
            time.sleep(5)  # one thing is told after another
            hold(0.45)
            xdo("mouseup", "1")
            glance("59d-too-short")
            time.sleep(5)
            assert len(media()) == before, media()[before:]
            hold(1.5)
            xdo("mouseup", "1")
            until("what was held was sent", lambda: len(media()) == before + 1)
            length = media()[-1]["media"]["duration_ms"]
            assert 1200 <= length <= 2400, length

            # Kept without the finger, it can wait and be heard before it leaves.
            hold(1)
            slide(0, -5)
            glance("59e-on-the-way-to-the-lock")
            slide(0, -3)
            glance("59f-locked")
            xdo("mouseup", "1")
            began = time.time()
            shot("59g-goes-on")
            click(place["pause"], row)
            first = time.time() - began
            shot("59h-paused")
            time.sleep(2)
            glance("59i-still-paused")
            click(place["listen"], row)
            glance("59j-heard")
            time.sleep(0.6)
            shot("59k-heard-further")
            click(place["pause"], row)
            began = time.time()
            shot("59l-goes-on-again")
            time.sleep(1)
            assert len(media()) == before + 1, "it was sent before anybody said so"
            click(at, up)
            second = time.time() - began
            sent = until("it was sent", lambda: media()[before + 1:])[0]["media"]
            told = sent["duration_ms"] / 1000
            assert sent["kind"] == "voice" and sent["waveform"], sent
            # From the button to the lock there was a second more, and none of the
            # wait.
            assert first + second <= told <= first + second + 2.5, (told, first, second)

            name = os.path.basename(sent["path"])

            def as_sent():
                """The recording in the conversation, once its file is there."""
                here = [m["content"] for m in held_by("luis").values() if m["outgoing"] and m["content"].get("file_name") == name]
                return here and here[-1]["path"]

            with open(until("its file is there", as_sent), "rb") as f:
                sound = f.read()
            # The last page of the file says how many samples there are, at 48 kHz.
            page = sound.rindex(b"OggS")
            holds = int.from_bytes(sound[page + 6 : page + 14], "little") / 48_000
            print(f"ui shots: {told:.2f} s recorded, {holds:.2f} s in the file, in {first:.1f} s and {second:.1f} s with a pause between", flush=True)
            assert abs(holds - told) < 0.4, (holds, told)
            time.sleep(1.5)
            shot("59m-sent")
            x, above = VOICE[kind]
            click(x, height - above)
            until("it plays", lambda: "Playing" in playing("PlaybackStatus"))
            length = int(re.search(r"'mpris:length': <int64 (\d+)>", playing("Metadata")).group(1)) / 1_000_000
            assert abs(length - told) < 0.4, (length, told)
            glance("59n-played")
            until("the player ended", lambda: not playing("PlaybackStatus"), told + 10)

            # A call ends a recording and keeps it, and so does one that rings.
            click(at, up)
            time.sleep(1.5)
            shot("59o-from-a-tap")
            call = ask_for("/call", "ana")
            time.sleep(1.5)
            shot("59p-a-call-rings")
            do("reject", call)
            time.sleep(2)
            shot("59q-kept-after-it")
            assert len(media()) == before + 2, "a call sent what was recorded"
            click(place["discard"], row)
            time.sleep(0.6)
            shot("59r-discarded")
            rests("a recorder that was closed")

            # All of it on the narrowest phone.
            if narrow:
                less = width - NARROWEST
                xdo("windowsize", windows()[0], str(NARROWEST), str(height))
                time.sleep(1)
                write("El domingo por la tarde vamos a casa")
                shot("59s-narrowest")
                xdo("key", "ctrl+a", "BackSpace")
                xdo("mousemove", str(at - less), str(up), "mousedown", "1")
                time.sleep(1.2)
                glance("59t-narrowest-held")
                slide(0, -8)
                xdo("mouseup", "1")
                shot("59u-narrowest-locked")
                click(place["pause"] - less, row)
                shot("59v-narrowest-paused")
                click(place["discard"], row)
                xdo("windowsize", windows()[0], str(width), str(height))
                time.sleep(1)

        def photos():
            """A picture and its better copy, albums and one that grows, and
            the viewer on a part of an album."""
            place = PHOTOS["narrow" if narrow else "wide"]
            open_chat("wa-photos")
            until("the pictures came", lambda: all(m["content"]["path"] for k, m in held_by("wa-photos").items() if k.startswith(("demo-view", "demo-plain"))))
            time.sleep(1)
            shot("70-albums")
            wheel("4", place["turns"])
            shot("70b-plain-photo")

            def at(name, message):
                x, y = place[name]
                held = held_by("wa-photos")
                return (x, y if day_of(held[message]) == day_of(held["demo-files-2"]) else y - DAY_ROW)

            def beside(name, message):
                """A column of the screen through a picture, off its mark."""
                x, _ = at(name, message)
                _, rows = xwd2png.read(os.path.join(fbdir, "Xvfb_screen0"))
                return [row[3 * x : 3 * x + 3] for row in rows[60 : height - 90]]

            def nothing_moved(after):
                # The better copy is not the same to the last bit.
                others = lambda a, b: any(abs(one - other) > 24 for one, other in zip(a, b))
                moved = sum(map(others, before, beside("photo", "demo-plain-1")))
                assert moved < 20, f"{moved} rows of the screen are others after {after}"

            # Its better copy takes its place, and nothing on screen moves.
            before = beside("photo", "demo-plain-1")
            plain = held_by("wa-photos")["demo-plain-1"]["content"]
            assert plain["quality"] == "standard", plain
            client.call("send_text", account=account, chat="wa-photos", body="/hd")

            def better():
                now = held_by("wa-photos")["demo-plain-1"]["content"]
                return now["quality"] == "hd" and now["path"] and now["path"] != plain["path"]

            until("the better copy came", better)
            shot("70c-better-copy")
            nothing_moved("the better copy")
            click(*at("photo", "demo-plain-1"))
            shot("71-better-copy-in-the-viewer")
            escape()
            time.sleep(0.5)
            nothing_moved("the viewer")

            # A part of an album, and the one after it.
            click(*at("third", "demo-view-3"))
            shot("71b-third-part")
            xdo("key", "Right")
            time.sleep(0.6)
            shot("71c-fourth-part")
            escape()
            time.sleep(0.5)
            nothing_moved("the parts in the viewer")
            # A part of the next album comes late, further down than what is on
            # screen. The program alone is told of it.
            late = {**held_by("wa-photos")["demo-view-6"], "id": "told-late"}
            late["order"] = late.get("order", 0) + 1
            relay.tell("messages", account=account, chat="wa-photos", messages=[late])
            time.sleep(1)
            nothing_moved("a part that came further down")
            relay.tell("message_removed", account=account, chat="wa-photos", message="told-late")
            time.sleep(1)
            nothing_moved("a part that went further down")
            at_part = at("third", "demo-view-3")
            click(*at_part, "3")
            shot("71d-menu-of-a-part")
            # What is chosen there is about that part, and a touch on what was
            # quoted goes back to the album.
            pick(at_part, 7)
            xdo("type", "--delay", "15", "Esta")
            shot("71e-answering-a-part")
            before = held_by("wa-photos")
            send()
            until("the answer came", lambda: any(k not in before and not m["outgoing"] for k, m in held_by("wa-photos").items()))
            assert relay.requests("send_text")[-1]["reply_to"] == "demo-view-3", relay.requests("send_text")[-1]
            time.sleep(0.5)
            shot("71f-answered")
            went = arrivals()
            click(*place["quote"])
            until("it went to the album", lambda: arrivals() > went)
            glance("71g-back-at-the-album")

            # One whose parts come one after the other.
            wheel("5", 40)
            known = held_by("wa-photos")
            client.call("send_text", account=account, chat="wa-photos", body="/album")
            parts = lambda: [m for k, m in held_by("wa-photos").items() if k not in known and m["album"]]
            until("its first part came", parts)
            glance("72-album-begins")
            until("the album is whole", lambda: len(parts()) == 3 and all(m["content"]["path"] for m in parts()))
            shot("72b-album-whole")
            assert len({m["album"] for m in parts()}) == 1, parts()
            restyle(scheme="dark")
            shot("72c-albums-dark")
            wheel("4", place["turns"])
            shot("72d-albums-dark")
            restyle(scheme="system")

            # More than have a place of their own, and what became of an album of
            # ours. The program alone is told of them.
            now = int(time.time() * 1000)
            row = {"account": account, "chat": "luis", "sender": "demo@localhost", "sender_name": "Demo", "outgoing": True}
            of = lambda n: held_by("wa-photos")[f"demo-view-{1 + n % 6}"]["content"]
            album = lambda name, size, ts, status: [
                {
                    **row, "id": f"told-{name}-{i}", "ts": ts, "order": i + 1, "album": name,
                    "status": status[i % len(status)], "content": {**of(i), "caption": None},
                }
                for i in range(size)
            ]
            open_chat("luis")
            told = album("eight", 8, now, ["read"]) + album("five", 5, now + 1, ["read", "delivered", "sent"])
            relay.tell("messages", account=account, chat="luis", messages=told)
            time.sleep(1)
            shot("73-eight-and-five")
            for m in told:
                relay.tell("message_removed", account=account, chat="luis", message=m["id"])
            # In a small place the marks and the time leave the button free, also
            # with large text: a better video and a photo that are not here.
            three = album("three", 3, now, ["read"])
            for m, more in zip(three[1:], ({"kind": "video", "mime": "video/mp4", "quality": "hd", "duration_ms": 65_000}, {})):
                m["content"].update(more, path=None, state="remote", size=5_000_000)
            relay.tell("messages", account=account, chat="luis", messages=three)
            time.sleep(1)
            shot("73b-not-here")
            restyle(text_percent=200)
            shot("73c-not-here-200")
            restyle(text_percent=0)
            for m in three:
                relay.tell("message_removed", account=account, chat="luis", message=m["id"])

        def renamed():
            """A chat gets another id while somebody writes in it."""
            old, new = "wa-15550126", "wa-otto"
            if narrow:
                click(24, 24)
                shot("74-list-before-the-rename")
            open_chat(old)
            write("Hola, soy")
            shot("74b-before-the-rename")
            client.call("send_text", account=account, chat=old, body="/rename")
            until("the chat has another id", lambda: chat_now(new) and not chat_now(old))
            time.sleep(1)
            shot("75-after-the-rename")
            assert relay.requests("focus")[-1]["chat"] == [account, new], relay.requests("focus")[-1]
            xdo("type", "--delay", "15", " yo")
            send()
            until("it left for the new one", lambda: any(m["content"].get("body") == "Hola, soy yo" for m in held_by(new).values()))
            if narrow:
                click(24, 24)
                shot("75b-list-after")
            assert relay.requests("send_text")[-1]["chat"] == new, relay.requests("send_text")[-1]

        def the_conversation():
            """What its header and its menu say, what waits to be sent in it,
            where the new messages begin, the way to the end, and that it is
            loading, failed or has nothing."""
            nonlocal window
            place, record = (of["narrow" if narrow else "wide"] for of in (CHAT_MENU, RECORD))
            drafts = os.path.join(env["HOME"], ".local/state/confluence/drafts-gtk.json")
            me = next(a for a in client.call("list_accounts")["accounts"] if a["id"] == account)

            # Who is there, and through what. Nothing moves when that changes.
            for chat, name in (("ana", "76-online"), ("luis", "76b-last-seen"), ("tg-stargazers", "76c-members")):
                open_chat(chat)
                shot(name)
            relay.tell("typing", account=account, chat="tg-stargazers", users=["Vera"])
            shot("76d-typing")
            relay.tell("typing", account=account, chat="tg-stargazers", users=[])
            relay.tell("account", account={**me, "state": {"state": "offline"}})
            shot("76e-offline")
            relay.tell("account", account={**me, "protocol": "matrix", "label": "@demo:beeper.com"})
            shot("76f-through-beeper")
            relay.tell("account", account=me)
            second = link_account()
            open_chat("ana")
            shot("76g-two-accounts")
            client.call("remove_account", account=second)
            time.sleep(0.5)

            # The menu.
            client.call("set_chat_muted", account=account, chat="luis", until=None)
            open_chat("luis")
            asked = len(relay.requests("set_chat_muted"))
            click(width - 28, 28)
            shot("77-menu")
            click(*place["mute"])
            shot("77b-menu-mute")
            click(*place["a week"])
            until("it is muted", lambda: chat_now("luis")["muted"])
            click(width - 28, 28)
            shot("77c-menu-of-a-muted-chat")
            click(*place["mute"])
            until("it is not muted", lambda: not chat_now("luis")["muted"])
            assert len(relay.requests("set_chat_muted")) == asked + 2, relay.requests("set_chat_muted")
            click(width - 28, 28)
            click(*place["appearance"])
            time.sleep(1)
            shot("77d-appearance")
            leave_settings()

            # A message is answered by pulling it, and what is written then
            # waits for the user, also when the program starts again.
            write("x")
            xdo("key", "ctrl+a", "BackSpace")  # with what was left there before
            theirs = lambda: [m for m in held_by("luis").values() if not m["outgoing"]]
            before = len(theirs())
            client.call("send_text", account=account, chat="luis", body="Nos vemos el lunes")
            until("the answer came", lambda: len(theirs()) > before)
            time.sleep(1)
            answered = theirs()[-1]["id"]
            x, up = THEIRS["narrow" if narrow else "wide"]
            xdo("mousemove", str(x), str(height - up), "mousedown", "1")
            for _ in range(10):
                xdo("mousemove_relative", "--", "8", "0")
                time.sleep(0.03)
            glance("78-pulled")
            xdo("mouseup", "1")
            time.sleep(0.5)
            write("Llevo el")
            shot("78b-draft")
            if narrow:
                click(24, 24)
            else:
                open_chat("ana")
            shot("78c-draft-in-the-list")
            # Neither is a recording lost that is under way when another chat
            # comes: it waits with the rest.
            open_chat("wa-marta")
            click(*record)
            time.sleep(2)
            open_chat("luis")
            shot("78d-draft-taken-up")
            write(" postre")
            time.sleep(1.5)
            # It ends without a word, as when the phone runs out of battery.
            procs.remove(window)
            window.kill()
            window.wait()
            window = start_program()
            time.sleep(1)
            shot("78e-list-after-a-restart")
            open_chat("luis")
            shot("78f-draft-after-a-restart")
            before = len(relay.requests("send_text"))
            click(width - 200, height - 32)
            send()
            until("it was sent", lambda: relay.requests("send_text")[before:])
            sent = relay.requests("send_text")[-1]
            assert (sent["body"], sent["reply_to"]) == ("Llevo el postre", answered), sent
            open_chat("wa-marta")
            shot("78k-recorded-before-the-restart")
            before = len(relay.requests("send_media"))
            click(*record)
            until("the recording was sent", lambda: relay.requests("send_media")[before:])
            media = relay.requests("send_media")[-1]["media"]
            assert media["kind"] == "voice" and media["duration_ms"] > 2000, media
            until("nothing waits any more", lambda: not os.path.exists(drafts))
            until("it left", lambda: not any(m["status"] == "pending" for m in held_by("wa-marta").values()))
            time.sleep(1.5)
            open_chat("luis")

            # One that is deleted for everyone is not answered any more, and is
            # not found either. What was written stays.
            now = int(time.time() * 1000) + 60_000
            told = {
                "account": account, "chat": "luis", "id": "told-2", "sender": "luis", "sender_name": "Luis", "outgoing": False,
                "ts": now, "status": "sent", "content": {"type": "text", "body": "Trae pan"},
            }
            relay.tell("messages", account=account, chat="luis", messages=[told])
            time.sleep(1)
            xdo("mousemove", str(x), str(height - up), "click", "--repeat", "2", "--delay", "80", "1")
            time.sleep(0.5)
            write("Vale")
            shot("78g-answering")
            relay.tell("messages", account=account, chat="luis", messages=[{**told, "content": {"type": "deleted"}}])
            shot("78h-answered-one-deleted")
            relay.tell("message_removed", account=account, chat="luis", message="told-2")
            send()
            until("it left", lambda: relay.requests("send_text")[-1]["body"] == "Vale")
            assert not relay.requests("send_text")[-1].get("reply_to"), relay.requests("send_text")[-1]
            click(width - 28, 28)
            click(*place["search"])
            xdo("type", "--delay", "20", "lunes")
            until("it was looked for", lambda: relay.requests("search_messages"))
            shot("78i-found")
            gone = next(m["id"] for m in held_by("luis").values() if m["content"].get("body") == "Nos vemos el lunes")
            client.call("delete_message", account=account, chat="luis", message=gone, for_everyone=True)
            shot("78j-found-one-deleted")
            escape()

            # A change left half way is taken up again. On a phone the keyboard
            # stays away until the entry is touched.
            open_chat("ana")
            say("Sin acabar")
            pick(menu_of(MINE), 2)
            xdo("type", "--delay", "15", " del todo")
            if narrow:
                click(24, 24)
            open_chat("luis")
            open_chat("ana")
            if narrow:
                xdo("type", "--delay", "15", "zz")
            shot("78l-change-taken-up")
            time.sleep(1)
            with open(drafts, encoding="utf-8") as f:
                kept = [entry["edit"]["text"] for entry in json.load(f)]
            assert kept == ["Sin acabar del todo"], kept
            click(width - 200, height - 32)
            escape()
            until("nothing waits any more", lambda: not os.path.exists(drafts))

            # Where the new ones begin.
            before = len(held_by("wa-marta"))
            for word in ("Una", "Dos", "Tres"):
                client.call("send_text", account=account, chat="wa-marta", body=word)
            until("the answers came", lambda: len(held_by("wa-marta")) >= before + 6)
            # The demo does not count them: the program is told.
            relay.tell("chat", chat={**chat_now("wa-marta"), "unread": 3})
            open_chat("wa-marta")
            shot("79-unread")
            relay.tell("chat", chat=chat_now("wa-marta"))
            open_chat("ana")
            open_chat("wa-marta")
            shot("79b-read")

            # Away from the end, and back.
            wheel("4", 12)
            shot("80-away-from-the-end")
            before = len(held_by("wa-marta"))
            client.call("send_text", account=account, chat="wa-marta", body="Y otra")
            until("the answer came", lambda: len(held_by("wa-marta")) >= before + 2)
            shot("80b-one-came")
            click(width - 34, height - 88)
            shot("80c-at-the-end")

            # Slow, failed and empty.
            relay.answers = lambda body: time.sleep(5) if body["method"] == "get_messages" else None
            open_chat("family")
            shot("81-loading")
            relay.answers = lambda body: None
            time.sleep(4)
            open_chat("broken")
            until("it failed", lambda: relay.requests("load_older"))
            time.sleep(1)
            shot("81b-failed")
            tries = len(relay.requests("load_older"))
            click(middle, 94 if narrow else 84)
            until("it was tried again", lambda: len(relay.requests("load_older")) > tries)
            shot("81c-failed-again")
            if not any(sticker["favorite"] for sticker in client.call("list_stickers")["stickers"]):
                client.call("save_sticker", account=account, chat="family", message="demo-sticker")
            open_chat("tg-old-flat")
            write("Hola")
            client.call("clear_chat", account=account, chat="tg-old-flat")
            time.sleep(1)
            shot("81d-nothing")
            xdo("key", "ctrl+a", "BackSpace")

            # A short chat that opened at what is new follows what comes after,
            # though nothing was scrolled: there was nothing in the one before.
            relay.tell("chat", chat={**chat_now("broken"), "unread": 2})
            open_chat("broken")
            shot("81e-new-in-a-short-chat")
            now = int(time.time() * 1000) + 60_000
            for n in range(14):
                line = {
                    "account": account, "chat": "broken", "id": f"told-{n}", "sender": "rosa", "sender_name": "Rosa", "outgoing": False,
                    "ts": now + n, "status": "sent", "content": {"type": "text", "body": f"Paso {n + 1}"},
                }
                relay.tell("messages", account=account, chat="broken", messages=[line])
                time.sleep(0.1)
            shot("81f-followed")

            def bubbles_now():
                left = 60 if narrow else 436
                _, rows = xwd2png.read(os.path.join(fbdir, "Xvfb_screen0"))
                return [row[3 * left : 3 * (left + 40)] for row in rows[60 : height - 90]]

            seen = bubbles_now()
            wheel("5", 40)
            assert bubbles_now() == seen, "a short chat does not follow what comes"

            # A network that cannot clear a chat still has its history, and none
            # of it is shown again: it is not asked for without end.
            asked = lambda: len(relay.requests("load_older"))
            open_chat("sg-noor")
            time.sleep(1.5)
            before = asked()
            client.call("clear_chat", account=account, chat="sg-noor")
            until("it was cleared", lambda: not held_by("sg-noor"))
            time.sleep(3)
            shot("81g-cleared-on-this-device")
            assert asked() == before, f"{asked() - before} pages were asked for after the chat was cleared"
            open_chat("ana")
            time.sleep(1.5)
            before = asked()
            open_chat("sg-noor")
            time.sleep(4)
            shot("81h-cleared-and-opened-again")
            assert asked() - before <= 2, f"{asked() - before} pages were asked for in a chat that was cleared"
            if not narrow:
                xdo("key", "ctrl+k")
                shot("82-search-of-the-list")
                escape()
                # The conversation is still the page that is open.
                open_chat("ana")
                xdo("key", "ctrl+k")
                escape()
                xdo("windowsize", windows()[0], "400", str(height))
                time.sleep(1)
                shot("82b-narrow-after-the-search")
                xdo("windowsize", windows()[0], str(width), str(height))
                time.sleep(1)

        def text(body):
            return {"type": "text", "body": body}

        def tells(chat, rows):
            relay.tell("messages", account=account, chat=chat, messages=rows)
            time.sleep(1)

        def takes_back(chat, rows):
            for m in rows:
                relay.tell("message_removed", account=account, chat=chat, message=m["id"])

        def the_look():
            """How a conversation looks as a whole: bubbles that belong together,
            their tails and their time, what is behind them, the days, and every
            ready-made theme, all of it in the light and in the dark."""
            minute = 60_000
            photos, media = held_by("wa-photos"), held_by("media")
            view = lambda n, **more: {**photos[f"demo-view-{n}"]["content"], "caption": None, **more}
            names = {"mum": "Mum", "carlos": "Carlos", "me": "Demo"}
            start = int(time.time() * 1000) - 40 * minute
            rows = []

            def one(sender, content, at, status="read", **more):
                mine = sender == "me"
                rows.append(
                    {
                        "account": account, "chat": "family", "id": f"look-{len(rows)}", "sender": sender, "sender_name": names[sender],
                        "outgoing": mine, "ts": start + at * minute + len(rows), "status": status if mine else "sent", "content": content, **more,
                    }
                )

            one("mum", text("Hola a todos"), 0)
            one("mum", text("¿Cenamos el sábado en casa de la abuela? Me ha dicho que pone ella la mesa"), 0)
            one("mum", text("Yo llevo el postre"), 1)
            one("me", text("Yo voy"), 6)
            one("me", text("Salgo del trabajo a las ocho, así que llegaré un poco tarde"), 6)
            one("me", text("¿A las nueve?"), 7, edited=True)
            for i in range(3):
                one("carlos", view(i + 1), 12, album="look", order=i + 1)
            one("carlos", text("Así quedó la otra vez"), 12)
            one("carlos", text("Yo pongo la mesa plegable, que si no, no cabemos todos en el comedor"), 13)
            one("carlos", {"type": "notice", "body": "Carlos cambió la descripción del grupo"}, 14)
            one("carlos", text("Ya está"), 14)
            one("me", view(4), 20)
            # One that was read, one that arrived and one that left, together.
            one("me", text("Y esta es la de casa"), 20)
            one("me", text("Me falta el pan"), 21, "delivered", reactions=[{"emoji": "👍", "count": 2, "mine": False}])
            one("me", text("Lo compro yo"), 21, "sent")
            open_chat("family")
            tells("family", rows)

            def both(name, up=0):
                """The end of the conversation, or some turns further up, in the
                light and in the dark."""
                wheel("5", 60)
                if up:
                    wheel("4", up)
                    time.sleep(1.8)  # the day over the messages goes
                for scheme in ("light", "dark"):
                    restyle(scheme=scheme)
                    shot(f"{name}-{scheme}")
                restyle(scheme="light")

            further = 5 if narrow else 4
            restyle(scheme="light")
            both("92-groups")
            both("92b-groups-above", further)
            restyle(time_always=True)
            both("92c-every-time")
            restyle(time_always=False, tails="drawn")
            both("92d-tails")
            both("92e-tails-above", further)
            restyle(radius=26)
            both("92f-round-tails")
            restyle(tails="corner")
            both("92g-round")
            restyle(radius=4)
            both("92h-square")
            restyle(radius=None, pattern="doodles")
            both("93-doodles")
            restyle(pattern="none")
            both("93b-no-pattern")
            wall = os.path.join(home, "wall.png")
            write_png(wall, 64, 64, (214, 156, 78, 255))
            restyle(pattern="dots", wallpaper=wall, tails="drawn")
            both("93c-picture")
            restyle(wallpaper=None, tails="corner")
            for theme, colors in THEMES.items():
                restyle(preset=theme, **dict(zip(("accent", "bubble_mine", "bubble_theirs", "background"), colors)))
                both(f"94-{theme.lower()}")
            restyle(preset=None, accent=None, bubble_mine=None, bubble_theirs=None, background=None, scheme="system")
            takes_back("family", rows)

        def the_texts():
            """In a chat between two, each bubble holds all of its text, and the
            time after it, however long the text and its lines are. In a group,
            the first message that is new does not go on with the one above."""
            words = "Mañana por la tarde vamos a casa de la abuela con los niños y después cenamos todos juntos en el jardín si no llueve".split()
            lengths = [" ".join(words[:n]) for n in range(len(words) + 1)]
            short = (
                "Hola\nqué tal", "Leche\nPan\nHuevos", "Sí\nno", "Comprar:\nleche y pan de molde",
                "Dirección:\nCalle Mayor 12, 3º B", "Un texto algo más largo que el otro\nfin",
            )
            open_chat("luis")
            for name, texts in (("92m-lengths", [body for body in lengths if len(body) >= 45]), ("92n-short-lines", short)):
                now = int(time.time() * 1000)
                rows = [
                    {
                        "account": account, "chat": "luis", "id": f"look-text-{n}", "sender": "me" if n % 2 else "luis",
                        "sender_name": "Demo" if n % 2 else "Luis", "outgoing": bool(n % 2), "ts": now + n,
                        "status": "read" if n % 4 == 1 else "delivered", "content": text(body),
                    }
                    for n, body in enumerate(body for body in texts for _ in range(2))
                ]
                tells("luis", rows)
                shot(name)
                takes_back("luis", rows)
                time.sleep(0.5)

            held = [m for m in held_by("tg-stargazers").values()]
            joined = lambda a, b: not b["outgoing"] and a["sender"] == b["sender"] and b["ts"] - a["ts"] < 5 * 60_000
            at = next(n for n in range(1, len(held)) if joined(held[n - 1], held[n]))
            unread = sum(not m["outgoing"] for m in held[at:])
            relay.tell("chat", chat={**chat_now("tg-stargazers"), "unread": unread})
            open_chat("tg-stargazers")
            shot("92o-new-in-a-group")

        def the_days():
            """Of which day the messages are stays over them while they are
            scrolled, and for a moment after that."""
            open_chat("ana")
            wheel("4", 12)
            glance("92i-day")
            time.sleep(2.2)
            shot("92j-day-went")
            # The nearer a day is, the less has to be said of it.
            open_chat("luis")
            wheel("4", 120)
            days = [
                {"account": account, "chat": "luis", "id": f"look-day-{n}", "sender": "luis", "sender_name": "Luis", "outgoing": False,
                 "status": "sent", "ts": int(time.time() * 1000) - n * 86_400_000, "content": text(f"Hace {n} días")}
                for n in (400, 40, 7, 6, 3)
            ]
            tells("luis", days)
            wheel("4", 120)
            shot("92k-days")
            takes_back("luis", days)

        def far(one, other):
            """Whether two lines of a screen differ. A picture or a letter is not
            drawn the same to the last bit each time."""
            return one != other and any(abs(x - y) > 24 for x, y in zip(one, other))

        def differ(a, b):
            return sum(map(far, a, b)) > 3

        def choose_a_look():
            """The same choices as in the pictures of it, from their page."""
            place = LOOK["narrow" if narrow else "wide"]

            def look():
                with open(os.path.join(env["XDG_CONFIG_HOME"], "confluence", "appearance.json")) as f:
                    return json.load(f)

            def saved(**what):
                """Whether that is what was chosen, as it is kept."""
                kept = look()
                return all(kept.get(name) == value for name, value in what.items())

            def preview(less=0):
                """The messages on top, in a window with so much less room."""
                left, top, right, bottom = place["preview"]
                _, lines = xwd2png.read(os.path.join(fbdir, "Xvfb_screen0"))
                return [line[3 * left : 3 * (right - less)] for line in lines[top:bottom]]

            def color(name):
                x, y = place[name]
                _, lines = xwd2png.read(os.path.join(fbdir, "Xvfb_screen0"))
                return "#" + lines[y][3 * x : 3 * x + 3].hex()

            def larger(name, less=0):
                """The messages on top hold a larger text too. Under the last of
                them there is nothing but what is behind them."""
                for percent in (110, 130, 200):
                    restyle(text_percent=percent)
                    shot(f"14c-{name}-{percent}")
                    under = [line[3 * 14 : -3 * 14] for line in preview(less)[-5:-1]]
                    behind = under[-1][:3] * (len(under[-1]) // 3)
                    assert not any(far(line, behind) for line in under), f"with a text of {percent} % a message hangs out of its bubble"
                restyle(text_percent=0)

            restyle(of_another_version="kept")
            action("appearance")
            click(*place["dark"])
            until("the scheme was saved", lambda: saved(scheme="dark"))
            shot("14c-dark")
            click(*place["as the system"])
            until("the scheme was saved", lambda: saved(scheme="system"))
            larger("text")
            if narrow:
                xdo("windowsize", windows()[0], str(NARROWEST), str(height))
                time.sleep(1)
                larger("narrowest", width - NARROWEST)
                xdo("windowsize", windows()[0], str(width), str(height))
                time.sleep(1)

            # What a colour is taken back from is not worn any more, and the others
            # are shown as they are then.
            accent, mine, theirs, behind = THEMES["Ocean"]
            restyle(preset="Ocean", accent=accent, bubble_mine=mine, bubble_theirs=theirs, background=behind)
            wheel("5", 4)
            shot("14c-a-theme")
            shown = [color(name) for name in ("Ocean is worn", "own", "background")]
            assert shown == [accent, mine, behind], shown
            click(*place["no own"])
            until("the colour went", lambda: saved(preset=None, accent=accent, bubble_mine=None, background=behind))
            shot("14c-no-theme")
            assert accent not in (color("Ocean is worn"), color("System is worn")), "a theme is marked that is not worn"
            restyle(preset=None, accent="#c01c28", bubble_mine=None, bubble_theirs=None, background=None)
            shot("14c-an-accent")
            red = [color(name) for name in ("own", "background")]
            click(*place["no accent"])
            until("the accent went", lambda: saved(preset=None, accent=None))
            shot("14c-no-accent")
            blue = [color(name) for name in ("own", "background")]
            reddish = lambda color: int(color[1:3], 16) > int(color[5:7], 16)
            assert all(map(reddish, red)) and not any(map(reddish, blue)), f"the buttons do not show the colours in use: {red}, {blue}"
            assert color("System is worn") != color("Ocean is worn"), "nothing marks the theme that is worn"
            wheel("4", 12)
            x, y = place["System"]
            xdo("mousemove", str(x), str(y), "click", "--repeat", "12", "--delay", "20", "7")
            time.sleep(1)
            click(*place["Solid"])
            until("the theme was saved", lambda: saved(preset="Solid", accent=None, bubble_mine="#3077cd", bubble_theirs=None))
            shot("14c-theme-chosen")
            wheel("5", 12)
            shot("14d-messages")
            for row, before, after, turns in (("pattern", "dots", "doodles", 0), ("tails", "corner", "drawn", 5)):
                assert saved(**{row: before}), f"the {row} is not what it was"
                if turns:
                    wheel("5", turns)
                corners = preview()
                click(*place[row])
                shot(f"14e-{row}")
                click(*place[after])
                until(f"the {row} was saved", lambda: saved(**{row: after}))
            shot("14e-tails-drawn")
            drawn = preview()
            assert differ(corners, drawn), "the messages on top have no tails"
            click(*place["time"])
            until("the time was saved", lambda: saved(time_always=True, preset="Solid", text_percent=0, radius=None))
            shot("14f-all-chosen")
            assert differ(drawn, preview()), "the messages on top do not have their time"
            leave_settings()
            open_chat("family")
            shot("92l-all-chosen")

            # A picture can be made darker, and there is no pattern on it.
            restyle(wallpaper=os.path.join(home, "wall.png"))
            action("appearance")
            wheel("5", 12)
            shot("14g-with-a-picture")
            click(*place["dim"])
            until("it is darker", lambda: 25 <= look()["dim"] <= 50 and look()["dim"] % 5 == 0)
            shot("14h-darker")

            # All of it goes back, once the user is sure, and what only another
            # version knows stays.
            wheel("5", 60)
            before = look()
            click(*place["restore"])
            shot("14i-ask-to-restore")
            escape()
            assert look() == before, "it was restored without a yes"
            click(*place["restore"])
            click(*place["yes"])
            until("it is as it was", lambda: saved(preset=None, wallpaper=None, bubble_mine=None))
            shot("14j-restored")
            first = {
                "scheme": "system", "accent": None, "bubble_mine": None, "bubble_theirs": None, "background": None, "wallpaper": None, "dim": 0,
                "pattern": "dots", "preset": None, "text_percent": 0, "radius": None, "tails": "corner", "time_always": False, "compact": False,
                "network_mark": "badge", "motion": "system", "media_motion": None,
            }
            assert look() == {**first, "of_another_version": "kept"}, look()
            leave_settings()
            if motion:
                restyle(motion=motion)

        def the_bubbles():
            """What is in the bubbles: faces and names in their colours, what
            was reacted, quotes, links that open and what they look like, and
            what has not left yet."""
            place = BUBBLES["narrow" if narrow else "wide"]
            up = lambda name: (place[name][0], height - place[name][1])
            minute = 60_000
            photos, media = held_by("wa-photos"), held_by("media")
            view = lambda n, caption=None: {**photos[f"demo-view-{n}"]["content"], "caption": caption}

            # A group whose people have faces, with a bubble of every kind.
            faces = {}
            for name, color in (("mum", (196, 98, 16, 255)), ("carlos", (38, 126, 120, 255))):
                faces[name] = os.path.join(home, f"face-{name}.png")
                write_png(faces[name], 96, 96, color)
            people = client.call("chat_details", account=account, chat="family")["details"]
            for member in people["members"]:
                member["avatar"] = faces.get(member["id"])
            asked = lambda body: body["method"] == "chat_details" and body["chat"] == "family"
            relay.answers = lambda body: {"reply": "chat_details", "details": people} if asked(body) else None
            names = {"mum": "Mum", "carlos": "Carlos", "elena": "Élena Brandt", "lucia": "Lucía", "me": "Demo"}
            start = int(time.time() * 1000) + minute
            rows = []

            def one(sender, content, at, **more):
                mine = sender == "me"
                rows.append(
                    {
                        "account": account, "chat": "family", "id": f"told-{len(rows)}", "sender": sender, "sender_name": names[sender],
                        "outgoing": mine, "ts": start + at * minute + len(rows), "status": "read" if mine else "sent", "content": content, **more,
                    }
                )
                return rows[-1]["id"]

            sample = lambda id, **more: {**media[id]["content"], **more}
            one("mum", text("He mirado el tiempo: el sábado hará sol"), 0)
            fridge = one("mum", text("¿Quién lleva la nevera?"), 0)
            one(
                "mum", text("Todo está en https://example.org/ y en <b>su</b> web & más"), 1,
                reactions=[
                    {"emoji": "👍", "count": 3, "mine": True}, {"emoji": "😮", "count": 1, "mine": False},
                    {"emoji": "emoji:party", "count": 2, "mine": False, "picture": faces["carlos"]}, {"emoji": "emoji:gone", "count": 1, "mine": False},
                ],
            )
            parts = [one("carlos", view(i + 1), 2, album="trip", order=i + 1) for i in range(4)]
            one("carlos", text("Así estaba el año pasado"), 2, reply_to=fridge, reactions=[{"emoji": "❤️", "count": 12, "mine": False}])
            one("me", text("Yo la llevo"), 3, reply_to=parts[1], reactions=[{"emoji": "🎉", "count": 2, "mine": True}])
            one("elena", sample("m-photo", caption="El puerto"), 4)
            one("elena", sample("m-video"), 4)
            one("carlos", {"type": "deleted"}, 5)
            one("carlos", {"type": "call", "video": True, "missed": False, "duration_ms": 65_000}, 6)
            one("elena", sample("m-song"), 8)
            one("lucia", sample("m-voice-1"), 9)
            one("lucia", {"type": "unsupported", "description": "Mapa en directo"}, 9)
            one("me", sample("m-doc"), 10, reply_to=parts[0])
            open_chat("family")
            tells("family", rows)
            shot("96-group")
            for name in ("96b-group-above", "96c-group-further-up", "96d-group-further-up", "96e-group-further-up"):
                wheel("4", 6 if narrow else 5)
                shot(name)
            restyle(scheme="dark")
            shot("96f-group-dark")
            wheel("5", 6)
            shot("96g-group-dark")
            wheel("5", 40)
            shot("96h-group-dark")
            restyle(scheme="system")
            takes_back("family", rows)

            # Whose words are quoted may turn out once the quote is there: from
            # those who are in the group, or from a message of theirs.
            def on_screen(left=0):
                """The messages on screen, from so far to the right on, with
                the pointer out of their way."""
                for away in (0, 1, 0):
                    xdo("mousemove", str(middle + away), str(height - 32))
                    time.sleep(0.4)
                _, lines = xwd2png.read(os.path.join(fbdir, "Xvfb_screen0"))
                return [line[3 * (pane + left) : 3 * (width - 20)] for line in lines[60 : height - 90]]

            known = threading.Event()

            def in_time(body):
                if not asked(body):
                    return None
                known.wait(20)
                return {"reply": "chat_details", "details": people}

            def quotes_of(name, id, at):
                return {
                    "account": account, "chat": "family", "id": id, "sender": "mum", "sender_name": "Mum", "outgoing": False, "status": "sent",
                    "ts": start + 20 * minute + at, "content": text("Sí"), "reply_to": f"before-{id}", "reply": {"sender_name": name, "text": "¿Llevo pan?"},
                }

            open_chat("luis")
            relay.answers = in_time
            open_chat("family")
            rows = [quotes_of("Élena Brandt", "told-of-elena", 1), quotes_of("Nadia", "told-of-nadia", 2)]
            tells("family", rows)
            shot("96i-nobody-known-yet")
            beside_faces = 60 if narrow else 136
            quoted = lambda: on_screen(beside_faces)[-210:]
            before = quoted()
            known.set()
            time.sleep(1.5)
            shot("96j-a-member-is-quoted")
            now = quoted()
            assert differ(now, before), "the quote of a member has the same colour as before"
            rows.append({**rows[0], "id": "told-by-nadia", "sender": "nadia", "sender_name": "Nadia", "ts": start + 20 * minute, "reply_to": None, "reply": None})
            tells("family", rows[-1:])
            shot("96k-who-wrote-is-quoted")
            assert differ(quoted()[-100:], now[-100:]), "the quote of who wrote has the same colour as before"
            relay.answers = lambda body: None
            takes_back("family", rows)

            # Albums with one caption and with several, and one of files.
            now = int(time.time() * 1000) + minute
            row = {"account": account, "chat": "luis", "sender": "luis", "sender_name": "Luis", "outgoing": False, "status": "sent"}
            album = lambda name, at, contents, **more: [
                {**row, "id": f"told-{name}-{i}", "ts": now + at, "order": i + 1, "album": name, "content": content, **more}
                for i, content in enumerate(contents)
            ]
            page = lambda name, caption: sample("m-doc", file_name=name, caption=caption, path=None, state="remote")
            rows = album("one", 0, [view(1), view(2, "La vuelta, en https://example.org/")])
            rows += album("files", 1, [page("Uno.pdf", "Este va primero"), page("Dos.pdf", "Y este después")])
            rows += album("two", 2, [view(3, "El primero"), view(4, "El segundo")])
            rows[-1]["reactions"] = [{"emoji": "👍", "count": 1, "mine": True}]
            open_chat("luis")
            tells("luis", rows)
            shot("97-captions")
            # What was given to a part is taken back from that part.
            relay.answers = lambda body: {"reply": "ok"} if body["method"] == "react" else None
            before = len(relay.requests("react"))
            click(*up("reaction"))
            until("it was taken back", lambda: relay.requests("react")[before:])
            back = relay.requests("react")[-1]
            assert (back["message"], back["emoji"]) == ("told-two-1", ""), back
            relay.answers = lambda body: None
            takes_back("luis", rows)
            # What is under a picture goes on in another line where that ends,
            # and the time stays in the bubble.
            many = [("👍", 2), ("❤️", 1), ("😂", 24), ("🎉", 2), ("😮", 1), ("🙏", 5), ("🔥", 1)]
            given = lambda of: [{"emoji": emoji, "count": count, "mine": False} for emoji, count in of]
            rows = [{**row, "id": "told-long", "ts": now, "content": view(5, "Las vistas desde la ventana, la primera de las tardes"), "reactions": given(many)}]
            tells("luis", rows)
            shot("97e-long-caption")
            # What was tapped is gone and had the focus: the list stays at its
            # end all the same, and goes there with what comes next.
            _, lines = xwd2png.read(os.path.join(fbdir, "Xvfb_screen0"))
            disc = [lines[height - 103 + y][3 * (width - 39 + x) :][:3] for x in (-13, 13) for y in (-5, 5)]
            assert any(min(pixel) < 252 for pixel in disc), "the button to the end is there, at the end"
            rows.append({**rows[0], "id": "told-after", "ts": now + 1, "content": text("Y otra después"), "reactions": []})
            tells("luis", rows[-1:])
            before = on_screen()
            wheel("5", 12)
            assert not differ(on_screen(), before), "the last message was not in view"
            takes_back("luis", rows)

            # Stickers that are on their way, over a preview and without one.
            waits = {**held_by("family")["demo-sticker"]["content"], "path": None, "state": "remote", "thumbnail": None}
            relay.answers = lambda body: {"reply": "ok"} if body["method"] == "fetch_media" else None
            rows = [
                {**row, "id": f"told-sticker-{i}", "ts": now + i, "content": {**waits, "thumbnail": preview}}
                for i, preview in enumerate((view(2)["path"] or view(2)["thumbnail"], None))
            ]
            tells("luis", rows)
            shot("97f-stickers-on-their-way")
            relay.answers = lambda body: None
            takes_back("luis", rows)

            # A reaction of others is joined with a tap, and left with another.
            open_chat("ana")
            say("Quedamos el lunes")
            answer = max(held_by("ana").values(), key=lambda m: (m["ts"], m.get("order", 0)))
            reacted = lambda of: [{**answer, "reactions": given(of)}]
            tells("ana", reacted(many))
            shot("97b-reactions")
            tells("ana", reacted(many[:2]))
            before = len(relay.requests("react"))
            mine = lambda: [r["emoji"] for r in held_by("ana")[answer["id"]].get("reactions") or [] if r["mine"]]
            click(*up("reaction"))
            until("it was joined", lambda: mine() == ["👍"])
            shot("97c-joined")
            click(*up("reaction"))
            until("it was left", lambda: not mine())
            shot("97d-left")
            asked = [(asked["message"], asked["emoji"]) for asked in relay.requests("react")[before:]]
            assert asked == [(answer["id"], "👍"), (answer["id"], "")], asked

            # A link opens with a tap. Its message can be held and pulled there
            # as anywhere else.
            known = links_opened()
            now = int(time.time() * 1000) + minute
            says = lambda id, at, body: {**row, "id": id, "ts": now + at, "content": text(body)}
            rows = [says("told-far", 0, "https://later.example/ es para luego")]
            rows += [says(f"told-between-{n}", n + 1, f"Paso {n + 1}") for n in range(24)]
            rows += [says("told-link", 40, "https://example.org/ es la web, y esto es texto")]
            open_chat("luis")
            tells("luis", rows)
            shot("98-link")
            link = up("link")
            bare = on_screen()
            opens = lambda: links_opened()[len(known):]
            click(*link)
            until("the link was opened", lambda: opens() == ["https://example.org/"])

            def twice(x, y):
                xdo("mousemove", str(x), str(y), "click", "--repeat", "2", "--delay", "80", "1")
                time.sleep(1.5)

            # Twice in a row is once, and answers nothing.
            twice(*link)
            assert opens() == ["https://example.org/"] * 2, opens()
            assert not differ(on_screen(), bare), "two clicks on a link did more than to open it"

            def drags(x, y, across, down):
                xdo("mousemove", str(x), str(y), "mousedown", "1")
                for _ in range(10):
                    xdo("mousemove_relative", "--", str(across), str(down))
                    time.sleep(0.03)
                time.sleep(0.2)
                xdo("mouseup", "1")
                time.sleep(0.6)

            def pulls(x, y):
                drags(x, y, 8, 0)

            def stays(**places):
                """Dragged anywhere but to the right a message stays as it is,
                and nothing is opened or answered."""
                before, known = on_screen(), links_opened()
                for name, (x, y) in places.items():
                    for across, down in ((-8, 0), (0, -8), (0, 8)):
                        drags(x, y, across, down)
                        way = f"dragged by {across}, {down} from the {name}"
                        assert all(p.poll() is None for p in procs), f"the program ended, {way}"
                        assert links_opened() == known, f"a link was opened, {way}"
                        assert not differ(on_screen(), before), f"the messages are not as they were, {way}"

            stays(link=link, text=(link[0] + 150, link[1]), other=(link[0], link[1] - 34))
            xdo("mousemove", *map(str, link), "mousedown", "1")
            time.sleep(0.8)
            xdo("mouseup", "1")
            shot("98b-held-on-a-link")
            escape()
            time.sleep(0.5)
            click(*link, "3")
            shot("98c-menu-on-a-link")
            escape()
            time.sleep(0.5)

            pulls(*link)
            shot("98d-pulled-from-a-link")
            answers_none = (width - 32 if narrow else 1036, height - 86)
            click(*answers_none)
            assert len(opens()) == 2, "holding or pulling a message opened its link"

            # Nobody asks what a link looks like unless the user wants to know.
            # Then it is asked for those on screen alone, and once.
            wanted = lambda: [asked["url"] for asked in relay.requests("link_preview")]
            assert wanted() == [], f"nobody wants to know what {wanted()} look like"
            # Only the page of the demo is ever asked of the service.
            of_others = lambda body: body["method"] == "link_preview" and body["url"] != "https://example.org/"
            relay.answers = lambda body: {"reply": "link_preview", "preview": None} if of_others(body) else None

            def switch_previews(name, on):
                settings_page("privacy")
                time.sleep(0.5)
                changes = lambda: [asked["changes"] for asked in relay.requests("set_settings")]
                before = len(changes())
                click(*place["previews"])
                until("the switch was sent", lambda: changes()[before:])
                assert changes()[before:] == [{"privacy": {"link_previews": on}}], changes()[before:]
                shot(name)
                leave_settings()

            switch_previews("98e-previews-on", True)
            until("the link was asked", wanted)
            time.sleep(1.5)
            shot("98f-link-card")
            assert wanted() == ["https://example.org/"], wanted()
            restyle(scheme="dark")
            shot("98g-link-card-dark")
            restyle(scheme="system")
            click(*up("card"))
            until("the page was opened", lambda: opens() == ["https://example.org/"] * 3)
            twice(*up("card"))
            assert opens() == ["https://example.org/"] * 4, opens()
            stays(card=up("card"))
            pulls(*up("card"))
            shot("98h-pulled-from-a-card")
            click(*answers_none)
            assert len(opens()) == 4, "pulling a message opened its link"
            assert wanted() == ["https://example.org/"], f"{wanted()} are not all on screen"
            wheel("4", 9)
            until("the other link was asked", lambda: wanted()[1:] == ["https://later.example/"])
            wheel("5", 40)
            wheel("4", 9)
            open_chat("ana")
            open_chat("luis")
            wheel("4", 40)
            time.sleep(1)
            seen = wanted()
            assert len(set(seen)) == len(seen), f"a link was asked for more than once: {seen}"
            # The same messages again: what is known of their link is shown at
            # once, and goes when nobody wants it any more.
            tells("luis", rows)
            wheel("5", 120)
            assert differ(on_screen(), bare), "the card did not come back"
            switch_previews("98i-previews-off", False)
            wheel("5", 120)
            shot("98j-no-card")
            assert not differ(on_screen(), bare), "the messages are not as they were before the previews"
            rows.append(says("told-more", 41, "Y https://more.example/ también"))
            tells("luis", rows[-1:])
            time.sleep(1)
            shot("98k-another-link")
            assert wanted() == seen, f"nobody wants to know any more what {wanted()} look like"
            relay.answers = lambda body: None
            takes_back("luis", rows)

            # What did not leave, what waits, and what is on its way.
            stage_sends(client, 30)
            open_chat("ana")
            shot("99-on-the-way")
            wheel("4", 4)
            shot("99b-failed")
            restyle(scheme="dark")
            shot("99c-failed-dark")
            restyle(scheme="system")
            unstage_sends(client)
            open_chat("ana")
            client.call("send_text", account=account, chat="ana", body="/offline 6")
            time.sleep(1)
            shot("99d-waits-for-the-connection")
            until("all of it left", lambda: not any(m["status"] == "pending" for m in held_by("ana").values()))

        def the_details():
            """The page about a chat: who it is or who is in it, what is done there
            by those who run a group, the links, and a group that is left."""
            place = DETAILS["narrow" if narrow else "wide"]
            x = place["middle"]
            done = lambda: relay.requests("administer")
            asked = lambda: len(relay.requests("chat_details"))

            def head():
                click(*place["head"])
                time.sleep(0.6)

            def to_its_end():
                xdo("mousemove", str(x), str(height // 2), "click", "--repeat", "40", "--delay", "10", "5")
                time.sleep(0.8)

            def leave(told=False):
                """Goes back. Escape would only take away what was told."""
                if told:
                    time.sleep(5.5)
                escape()

            def people():
                return client.call("chat_details", account=account, chat="family")["details"]["members"]

            def role(id):
                return next((m["role"] for m in people() if m["id"] == id), None)

            def row(id=None):
                """How far down the row of a member is at the end of the page, or
                without one the row that adds."""
                ids = [None] + [m["id"] for m in people()]
                return place["add"] + 55 * (5 - len(ids[ids.index(id):]))

            def on_member(id, entry):
                """Touches an entry of the menu of a member."""
                to_its_end()
                y = row(id)
                click(x, y)
                choose((x, y + 27), entry, 3)

            # A person, from the header and from the menu.
            words = {"topic": "En el trabajo hasta las seis. Mejor por escrito."}
            told = lambda body: body["method"] == "chat_details" and body["chat"] == "ana"
            known = client.call("chat_details", account=account, chat="ana")["details"]
            relay.answers = lambda body: {"reply": "chat_details", "details": {**known, **words}} if told(body) else None
            open_chat("ana")
            before = asked()
            head()
            shot("83-person")
            assert asked() == before + 1, "opening the page does not ask who is there"
            leave()
            relay.answers = lambda body: None
            open_chat("luis")
            click(width - 28, 28)
            click(*CHAT_MENU["narrow" if narrow else "wide"]["details"])
            time.sleep(0.6)
            shot("83b-from-the-menu")
            click(x, place["mute"])
            shot("83c-mute-for")
            escape()
            leave()

            # A group that the user helps to run.
            open_chat("family")
            head()
            shot("84-group")
            to_its_end()
            shot("84b-members-and-danger")
            click(x, row("carlos"))
            shot("84c-member-menu")
            escape()
            before = asked()
            on_member("carlos", 1)
            until("he is an admin", lambda: role("carlos") == "admin")
            until("the page asks who is there", lambda: asked() > before)
            shot("84d-made-admin")
            # What the network refuses is said, and he stays what he was.
            relay.refused["administer"] = "Only an administrator can do that"
            on_member("carlos", 1)
            shot("84e-refused")
            relay.refused.clear()
            assert role("carlos") == "admin", "it was done all the same"
            on_member("carlos", 1)
            until("he is none any more", lambda: role("carlos") == "member")
            # While the service is busy the row says so.
            relay.answers = lambda body: time.sleep(3) if body["method"] == "administer" else None
            on_member("elena", 1)
            glance("84f-busy")
            relay.answers = lambda body: None
            until("she is an admin", lambda: role("elena") == "admin")
            on_member("elena", 1)
            until("she is none any more", lambda: role("elena") == "member")

            # To take somebody out is asked first, and to leave the question does
            # nothing.
            before = len(done())
            on_member("carlos", 2)
            shot("85-ask-to-remove")
            escape()
            assert len(done()) == before, "somebody was taken out without a yes"
            on_member("carlos", 2)
            click(x, place["remove"])
            until("he is out", lambda: role("carlos") is None)
            time.sleep(1)
            shot("85b-removed")
            assert done()[-1]["action"] == {"do": "remove", "users": ["carlos"], "delete_messages": False}, done()[-1]

            # To bring people in: one who can only be invited, one whom the network
            # refuses, and one who was there.
            to_its_end()
            click(x, row())
            time.sleep(1)
            shot("86-add")
            click(*place["field"])
            for name in ("vera", "petra", "carlos"):
                look_for(name)
                xdo("key", "Return")
                time.sleep(0.3)
            shot("86b-chosen")
            click(*place["do add"])
            until("he is there again", lambda: role("carlos") == "member")
            time.sleep(1)
            shot("86c-only-to-be-invited")
            assert done()[-1]["action"]["users"] == ["vera", "petra", "carlos"], done()[-1]
            before = asked()
            click(*place["invite"])
            until("she was invited", lambda: done()[-1]["action"] == {"do": "invite", "users": ["vera"]})
            until("the page asks who is there", lambda: asked() > before)
            shot("86d-invited")
            leave(told=True)

            # Another name and another topic, and a name that is refused.
            leave()
            head()
            click(*place["rename"])
            shot("87-rename")
            xdo("key", "ctrl+a")
            xdo("type", "--delay", "20", "Los de casa")
            xdo("key", "Return")
            until("it has another name", lambda: chat_now("family")["name"] == "Los de casa")
            click(*place["describe"])
            xdo("key", "ctrl+a")
            xdo("type", "--delay", "20", "Cenas y cumples")
            shot("87b-describe")
            leave()  # the text, and not the page
            shot("87c-as-it-was")
            relay.refused["administer"] = "Only an administrator can do that"
            click(*place["rename again"])  # beside a longer name
            xdo("key", "ctrl+a")
            xdo("type", "--delay", "20", "Otro nombre")
            xdo("key", "Return")
            shot("87d-refused")
            relay.refused.clear()
            assert chat_now("family")["name"] == "Los de casa"
            client.call("administer", account=account, chat="family", action={"do": "rename", "name": "Family"})
            shot("87e-renamed-by-another")

            # What can be set, and what the service does not take.
            time.sleep(5)  # one thing is told after another
            relay.refused["set_chat_keep_media"] = "Connection lost"
            click(*place["keep"])
            shot("87f-refused")
            relay.refused.clear()
            assert not chat_now("family")["keep_media"]
            click(*place["keep"])
            until("its media are kept", lambda: chat_now("family")["keep_media"])
            click(*place["keep"])
            until("they are not", lambda: not chat_now("family")["keep_media"])
            leave(told=True)

            # A group where the user is one of many: nothing to change, somebody
            # to look for, and a way to write to a member.
            open_chat("tg-stargazers")
            head()
            shot("88-one-of-many")
            xdo("mousemove", str(x), str(height // 2), "click", "--repeat", "4", "--delay", "10", "5")
            time.sleep(0.8)
            click(*place["search members"])
            xdo("type", "--delay", "30", "inigo")
            time.sleep(0.8)
            shot("88b-search")
            xdo("key", "ctrl+a", "BackSpace")
            to_its_end()
            shot("88c-not-all-of-them")
            before = len(relay.requests("start_chat"))
            click(x, place["last member"])
            shot("88d-menu-of-a-member")
            choose((x, place["last member"] + 27), 0, 1)
            until("a conversation begins", lambda: len(relay.requests("start_chat")) > before)
            assert relay.requests("start_chat")[-1]["contact"] == "inigo", relay.requests("start_chat")[-1]
            time.sleep(1)
            shot("88e-written-to")
            client.call("delete_chat", account=account, chat="inigo", for_everyone=False)

            # The links that were sent, and only what is one. None is opened here.
            for body in ("El plano: https://example.org/plano?piso=2, y las fotos (http://example.org/fotos).", "Lo de http no era un enlace"):
                client.call("send_text", account=account, chat="luis", body=body)
            time.sleep(1)
            open_chat("luis")
            head()
            before = len(relay.requests("search_messages"))
            click(x, place["media of a person"])
            time.sleep(1)
            shot("89-media")
            click(*place["links"])
            time.sleep(1)
            shot("89b-links")
            asked_for = relay.requests("search_messages")[before:]
            assert asked_for and all((a["query"], a["chat"]) == ("http", "luis") for a in asked_for), asked_for
            escape()
            time.sleep(0.6)
            shot("89c-back")
            if not narrow:
                head()
            click(x, place["media of a person"] + 165)
            time.sleep(0.6)
            shot("89d-search-in-it")
            escape()

            # A group of one's own, which has no topic until one is written, and
            # which is left while its page is open.
            group = client.call("create_group", account=account, name="Senderismo", members=["bruno", "elena"])["chat"]["id"]
            open_chat(group)
            head()
            shot("90-own-group")
            click(*place["describe"])
            xdo("type", "--delay", "20", "Rutas cortas")
            click(*place["accept"])
            until("it has a topic", lambda: done()[-1]["action"] == {"do": "describe", "text": "Rutas cortas"})
            time.sleep(0.6)
            shot("90b-described")
            to_its_end()
            shot("90c-danger-of-an-own-group")
            click(x, place["leave"] - 55)  # there is one more under it
            shot("90d-ask-to-leave")
            click(*place["yes"])
            until("the group was left", lambda: chat_now(group)["membership"] == "left")
            time.sleep(1)
            shot("90e-left")
            head()
            shot("90f-page-of-a-group-that-was-left")
            leave()
            if narrow:
                click(24, 24)
            menu_on(group)
            shot("90g-menu-of-a-group-that-was-left")
            escape()
            client.call("delete_chat", account=account, chat=group, for_everyone=False)

            # One that is left somewhere else while people are chosen for it: the
            # sheet goes with the page, and the header can be touched again.
            group = client.call("create_group", account=account, name="Senderismo", members=["bruno", "elena"])["chat"]["id"]
            open_chat(group)
            head()
            to_its_end()
            click(x, place["add"])
            time.sleep(1)
            shot("90h-adding")
            client.call("leave_chat", account=account, chat=group)
            until("the group was left", lambda: chat_now(group)["membership"] == "left")
            time.sleep(1.5)
            shot("90i-left-while-adding")
            before = asked()
            head()
            assert asked() > before, "something is still over the conversation"
            leave()
            client.call("delete_chat", account=account, chat=group, for_everyone=False)
            open_chat("ana")

        def calls():
            return client.call("list_calls")["calls"]

        def ask_for(command, chat="luis"):
            """Has the demo make a call, and waits for it."""
            before = [call["id"] for call in calls()]
            client.call("send_text", account=account, chat=chat, body=command)
            new = lambda: [call for call in calls() if call["id"] not in before]
            return until(f"{command} came", new)[0]["id"]

        def do(action, call, **about):
            client.call("call", account=account, action={"action": action, "call": call, **about})

        def state_of(call):
            return next((one["state"]["state"] for one in calls() if one["id"] == call), None)

        def raised_by_calls():
            """With the window closed, only a call that is to notify brings it
            back."""
            client.call("set_settings", changes={"notifications": {"calls": False}})
            call = ask_for("/call")
            time.sleep(2)
            assert not windows(), "a call that is not to notify brought the window back"
            do("reject", call)
            client.call("set_settings", changes={"notifications": {"calls": True}})
            call = ask_for("/call")
            until("the window came back", windows)
            xdo("windowsize", windows()[0], str(width), str(height))
            time.sleep(1)
            shot("50-incoming-call")
            do("reject", call)
            time.sleep(1)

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
            media_player("org.mpris.MediaPlayer2.Player.Pause")
            close_window(env["DISPLAY"], windows()[0])
            until("the window closed", lambda: not windows())
            raised_by_calls()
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
            press(row_middle, 310)
            xdo("key", "Down", "Return")
            until("the camera was chosen", lambda: sent()[-1] == {"calls": {"camera": "test.front"}})
            until("it is kept", lambda: kept()["calls"]["camera"] == "test.front")
            shot("46g-camera-chosen")
            client.call("set_settings", changes={"calls": {"camera": "usb.1"}})
            shot("46h-camera-gone")
            client.call("set_settings", changes={"calls": {"camera": "last"}})
            assert not logged("asking the system for its cameras"), "the test asked for the cameras of this machine"
            assert camera_log()[1] == 0, "the settings opened a camera"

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
            press(row_end, 589, True)
            shot("21d-sync-question")
            xdo("key", "Tab", "Return")
            until("the sync is on", lambda: client.call("sticker_sync_status")["status"]["enabled"])
            until("it has copied", lambda: not client.call("sticker_sync_status")["status"]["running"])
            to_the_end()
            shot("21e-copies")

            # Each kind of files has a row: without what was sent and the picture
            # of a link, the button beneath them is in sight.
            client.call("clear_storage", classes=["files", "other"], older_than_days=0, account=None)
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
            press(row_end, pictures, True)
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
            press(row_middle, 589, True)
            to_the_end()
            shot("22d-by-conversation")
            press(row_middle, 589, True)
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
            press(200 if narrow else width // 2 + 118, 594 if narrow else 589, True)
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
            left with a service that knows fewer settings, and less of what can
            be done with a group."""
            nonlocal client
            leave_program()
            service_there = next(p for p in procs if p.args == [daemon])
            procs.remove(service_there)
            service_there.terminate()
            service_there.wait(timeout=10)
            procs.append(subprocess.Popen([daemon], env={**env, "CONFLUENCE_HIDE_FEATURES": "switches,caps,chat_actions"}))
            client = Client(service)
            start_program(CONFLUENCE_KEEP_SERVICE="1", CONFLUENCE_CAMERAS="[]")
            action("settings")
            shot("48-without-switches")
            settings_page("general")
            time.sleep(0.5)
            shot("46i-no-camera")
            settings_page("media")
            to_the_end()
            shot("48b-media-without-switches")
            settings_page("accounts")
            shot("48c-accounts-without-switches")
            leave_settings()
            open_chat("family")
            click(*DETAILS["narrow" if narrow else "wide"]["head"])
            time.sleep(0.6)
            shot("91-only-to-be-read")
            xdo("mousemove", str(middle), str(height // 2), "click", "--repeat", "40", "--delay", "10", "5")
            time.sleep(0.8)
            shot("91b-its-end")
            escape()
            leave_program()
            procs[-1].terminate()
            procs.pop().wait(timeout=10)
            procs.append(subprocess.Popen([daemon], env=env))
            client = Client(service)
            start_program(CONFLUENCE_SHOW_ALL_ROWS="1")
            settings_page("privacy")
            shot("24c-privacy-every-row")
            leave_settings()

        def the_calls():
            """The screen of a call: its cameras, leaving it, why it ended, and
            what else there may be."""
            settings = lambda: client.call("get_settings")["settings"]["calls"]
            sent = lambda: [asked["changes"] for asked in relay.requests("set_settings")]
            asked_of_calls = lambda: [asked["action"] for asked in relay.requests("call")]
            ended = lambda: len(logged(r"\[call\] it ended"))
            screen = height - 760 if narrow else (height - 680) // 2 - 38  # its top edge, beside that of a phone
            center = width // 2
            again = (center, screen + (498 if narrow else 480))
            leave = (33 if narrow else center - 182, screen + 66)

            def stage():
                """The pictures of the other side, above one's own."""
                xdo("mousemove_relative", "--", "1", "1")
                time.sleep(0.2)
                xdo("mousemove_relative", "--", "-1", "-1")
                time.sleep(0.2)
                _, rows = xwd2png.read(os.path.join(fbdir, "Xvfb_screen0"))
                return [row[3 * (center - 180):3 * (center + 180)] for row in rows[screen + 160:screen + 500]]

            def pictures(camera, call):
                """The pictures of this camera come back, and go on coming."""
                until(f"{camera} is on", lambda: camera_log()[0][-1:] == [camera] and camera_log()[1] == 1)
                time.sleep(1.5)
                before = stage()
                until(f"the pictures of {camera} move", lambda: stage() != before)
                assert state_of(call) == "active", "the change of camera ended the call"

            def with_cameras(*cameras):
                leave_program()
                start_program(CONFLUENCE_CAMERAS=json.dumps(cameras))
                open_chat("ana")

            with_cameras(*CAMERAS)
            call = ask_for("/videocall")
            time.sleep(1)
            shot("50b-incoming-video-call")
            assert camera_log()[1] == 0, "a camera is on before the call was answered"
            do("accept", call)
            pictures("test.front", call)
            shot("51-video-call")
            before = len(sent())
            call_button("cameras", "flip")
            pictures("test.back", call)
            shot("51b-back-camera")
            assert sent()[before:] == [{"calls": {"last_camera": "test.back"}}], sent()[before:]
            assert settings()["camera"] == "last", "a flip changed the camera that calls start with"

            # The third one is in the menu only.
            call_button("cameras", "flip", "3")
            shot("51c-cameras")
            click(*((150, height - 98) if narrow else (center + 39, height - 204)))
            pictures("test.back2", call)
            shot("51d-third-camera")
            call_button("cameras", "flip", "3")
            click(*((150, height - 44) if narrow else (center + 39, height - 168)))
            until("it was turned", lambda: settings()["rotation"] == {"test.back2": 1})
            xdo("key", "Escape")
            pictures("test.back2", call)
            shot("51e-turned")
            call_button("cameras", "flip")
            pictures("test.front", call)
            call_button("cameras", "flip")
            pictures("test.back2", call)

            call_button("cameras", "camera")
            until("the camera is off", lambda: camera_log()[1] == 0)
            shot("51f-camera-off")
            call_button("cameras", "camera")
            pictures("test.back2", call)

            # Somewhere else, and back.
            click(*leave)
            until("nobody is filmed", lambda: camera_log()[1] == 0)
            shot("52-call-bar")
            assert state_of(call) == "active", "leaving the screen ended the call"
            click(width - 72, 26)
            until("it is muted", lambda: calls()[0]["muted"])
            shot("52b-muted-from-the-bar")
            click(150, 26)
            pictures("test.back2", call)
            shot("52c-back-in-the-call")
            # A window that is closed would leave nothing to end the call with:
            # first its screen goes, and then comes back.
            for on in (0, 1):
                close_window(env["DISPLAY"], windows()[0])
                until("the camera follows the screen", lambda: camera_log()[1] == on)
                time.sleep(1)
                assert windows() and state_of(call) == "active", "closing the window lost the call"
            call_button("cameras", "hangup")
            until("it ended", lambda: not calls())
            time.sleep(1)
            assert camera_log()[1] == 0, "the camera is on after the call"

            # One that was chosen, and stays chosen after a flip.
            chosen = {"camera": "test.back2", "last_camera": None, "rotation": {"test.back2": None}}
            client.call("set_settings", changes={"calls": chosen})
            header_button("video")
            call = until("the call began", calls)[0]["id"]
            pictures("test.back2", call)
            assert settings()["last_camera"] == "test.back2", "the camera a call started with is not the last one used"
            call_button("cameras", "flip")
            pictures("test.front", call)
            until("it is the last one", lambda: settings()["last_camera"] == "test.front")
            assert settings()["camera"] == "test.back2", "a flip changed the camera that calls start with"
            do("hangup", call)
            time.sleep(1)

            # That one is not there any more. Two are enough for the button.
            with_cameras(*CAMERAS[:2])
            header_button("video")
            call = until("the call began", calls)[0]["id"]
            pictures("test.front", call)
            shot("53-two-cameras")
            # Held, the button opens the menu and changes nothing.
            started = camera_log()[0]
            xdo("mousemove", *map(str, place_of("cameras", "flip")), "mousedown", "1")
            time.sleep(1.2)
            xdo("mouseup", "1")
            time.sleep(0.8)
            shot("53b-held")
            xdo("key", "Escape")
            time.sleep(0.6)
            assert camera_log()[0] == started, "holding the button changed the camera"
            do("hangup", call)
            time.sleep(1)
            client.call("set_settings", changes={"calls": {"camera": "last"}})

            # One that does not start: the one before goes on.
            with_cameras(CAMERAS[0], {**CAMERAS[1], "id": "test.broken", "source": "videotestsrc num-buffers=0"})
            header_button("video")
            call = until("the call began", calls)[0]["id"]
            pictures("test.front", call)
            before = len(sent())
            call_button("cameras", "flip")
            until("it did not start", lambda: logged(r"camera test\.broken"))
            shot("53c-did-not-start")
            pictures("test.front", call)
            assert len(sent()) == before, "a camera that did not start is remembered"
            do("hangup", call)
            time.sleep(1)

            # The one a call starts with does not start: a tap leads away from
            # it, also where the cameras do not say how they face.
            desk = [{"id": id, "name": id, "source": source} for id, source in (
                ("test.dead", "videotestsrc num-buffers=0"), ("test.desk", "videotestsrc is-live=true pattern=smpte"))]
            with_cameras(*desk)
            header_button("video")
            call = until("the call began", calls)[0]["id"]
            until("it did not start", lambda: logged(r"camera test\.dead"))
            time.sleep(1)
            call_button("cameras", "flip")
            pictures("test.desk", call)
            assert camera_log()[0][-2:] == ["test.dead", "test.desk"], camera_log()
            do("hangup", call)
            time.sleep(1)

            # One that stops by itself is off, and is tried again when it is
            # turned on.
            with_cameras({**CAMERAS[0], "id": "test.short", "source": "videotestsrc is-live=true num-buffers=120"})
            header_button("video")
            call = until("the call began", calls)[0]["id"]
            until("it stopped", lambda: logged("the camera stopped"))
            until("it is off", lambda: not calls()[0]["camera_on"])
            shot("53d-stopped")
            before = len(camera_log()[0])
            call_button("video", "camera")
            until("it was tried again", lambda: len(camera_log()[0]) == before + 1)
            do("hangup", call)
            time.sleep(1)
            with_cameras(*CAMERAS[:2])

            for reason in REASONS:
                before = ended()
                ask_for(f"/call {reason}")
                until(f"it ended: {reason}", lambda: ended() > before)
                shot(f"54-ended-{reason}")
                time.sleep(3)
            # The last one stays, and can be placed again from its screen.
            before = len(asked_of_calls())
            click(*again)
            call = until("the call began", calls)[0]["id"]
            assert asked_of_calls()[before:] == [{"action": "start", "chat": "luis", "video": False}], asked_of_calls()[before:]
            shot("54b-calling-again")
            do("hangup", call)
            time.sleep(1)
            # Hung up before the service told of the next one: that one ends
            # without ever being on screen.
            ask_for("/call lost")
            until("it ended", lambda: not calls())
            time.sleep(1)
            before = len(asked_of_calls())
            with relay.telling:
                click(*again)
                until("the call began", calls)
                shot("54c-placing")
                call_button("voice", "mute")
                call_button("voice", "hangup")
            until("it was given up", lambda: not calls())
            time.sleep(1)
            shot("54d-given-up")
            assert [asked["action"] for asked in asked_of_calls()[before:]] == ["start", "hangup"], asked_of_calls()[before:]

            # Without sound for a while, and with another call meanwhile.
            call = ask_for("/call reconnecting")
            other = ask_for("/call", "ana")
            until("the sound is lost", lambda: next(one for one in calls() if one["id"] == call)["reconnecting"])
            shot("55-reconnecting")
            assert state_of(other) == "ringing", "the second call was declined"
            assert not [asked for asked in asked_of_calls() if asked["action"] == "reject"]
            # Hung up from the bar: that call is over, and the other one rings.
            click(*leave)
            click(width - 30, 26)
            until("the first one ended", lambda: state_of(call) is None)
            time.sleep(1)
            shot("56-the-other-call")
            do("reject", other)
            time.sleep(1)
            # The same when the first one loses its connection.
            client.call("send_text", account=account, chat="ana", body="/call")
            time.sleep(0.5)
            call = ask_for("/call lost")
            until("the other one waits", lambda: len(calls()) == 2)
            other = next(one["id"] for one in calls() if one["id"] != call)
            until("the first one ended", lambda: state_of(call) is None)
            shot("56b-instead-of-the-lost-one")
            click(*((81, height - 94) if narrow else (center - 134, height - 114)))
            until("it was declined on its screen", lambda: {"action": "reject", "call": other} in asked_of_calls())
            until("it ended", lambda: not calls())
            time.sleep(1)

            # One that does not begin.
            ask_for("/call connecting")
            time.sleep(5)
            shot("n24-connecting")
            time.sleep(3.5)
            shot("n24-connecting-call-again")
            before = len(asked_of_calls())
            click(*again)
            until("it was placed again", lambda: len(asked_of_calls()) == before + 2)
            assert [asked["action"] for asked in asked_of_calls()[before:]] == ["hangup", "start"]
            call = until("the call began", calls)[0]["id"]
            until("it is answered", lambda: state_of(call) == "active")
            shot("n24-called-again")
            do("hangup", call)
            time.sleep(1)

            # A phone that can move the sound to its loudspeaker.
            phone = subprocess.Popen([sys.executable, "-c", PHONE_AUDIO], env=env, stdout=subprocess.PIPE, text=True)
            procs.insert(0, phone)
            assert phone.stdout.readline() == "there\n"
            # With somebody who has a picture.
            face = os.path.join(home, "face.png")
            write_png(face, 200, 200, (40, 120, 90, 255))
            relay.tell("chat", chat={**next(c for c in client.call("list_chats")["chats"] if c["id"] == "ana"), "avatar": face})
            time.sleep(0.5)
            header_button("voice")
            call = until("the call began", calls)[0]["id"]
            until("the call-audio service was found", lambda: logged("call-audio service answers"))
            time.sleep(1)
            shot("57-speaker")
            call_button("speaker", "speaker")
            shot("57b-speaker-on")
            spoken = subprocess.run(
                ["gdbus", "call", "--session", "--dest", CALL_AUDIO, "--object-path", "/org/mobian_project/CallAudio",
                 "--method", "org.freedesktop.DBus.Properties.Get", CALL_AUDIO, "SpeakerState"],
                env=env, stdout=subprocess.PIPE, text=True, timeout=20,
            ).stdout
            assert "uint32 1" in spoken, spoken
            do("hangup", call)
            time.sleep(1)
            # As many buttons as there may be, on the narrowest phone.
            if narrow:
                xdo("windowsize", windows()[0], str(NARROWEST), str(height))
            call = ask_for("/videocall")
            do("accept", call)
            pictures("test.front", call)
            shot("57c-every-button")
            do("hangup", call)
            time.sleep(1)

            with open(app_log, encoding="utf-8", errors="replace") as f:
                pipelines = re.findall(r"camera on: (.*)", f.read())
            assert pipelines and all("(videotestsrc " in pipeline for pipeline in pipelines), pipelines
            assert not logged("asking the system for its cameras"), "the test asked for the cameras of this machine"

        def settings_of_an_older_service():
            action("settings")
            shot("49-older-service")
            settings_page("storage")
            shot("49b-older-service-page")
            settings_page("appearance")
            shot("49c-older-service-look")
            leave_settings()

        def second_service(name, hides="", first_run=False):
            """Another service in a folder of its own, where accounts of WhatsApp
            and of Telegram can be linked as well, and the program with it. All
            that is asked for from here on is asked of that one. On its first run
            it has no account yet."""
            nonlocal client, relay, account
            place = os.path.join(home, name)
            own = {f"XDG_{of}_HOME": os.path.join(place, of.lower()) for of in ("DATA", "CACHE", "CONFIG", "STATE")}
            own |= {"XDG_RUNTIME_DIR": os.path.join(place, "run"), "CONFLUENCE_DEMO_LINKING": "1", "CONFLUENCE_HIDE_FEATURES": hides}
            os.makedirs(own["XDG_RUNTIME_DIR"], mode=0o700)
            procs.append(subprocess.Popen([daemon], env={**env, **own}))
            theirs = os.path.join(own["XDG_RUNTIME_DIR"], "confluence", "daemon.sock")
            client = Client(theirs)
            relay = Relay(theirs, os.path.join(place, "relay", "confluence", "daemon.sock"))
            start_program(XDG_RUNTIME_DIR=os.path.join(place, "relay"))
            account = None if first_run else link_account()

        def link(start, *answers):
            """Links an account the demo makes for another network."""
            flow, answers = client.call("login", start=start)["flow"], list(answers)
            while True:
                step = client.wait_event(lambda e: e["event"] == "login" and e["flow"] == flow, 20)["step"]
                if step["step"] == "need_input":
                    client.call("login_input", flow=flow, text=answers.pop(0))
                elif step["step"] in ("done", "failed"):
                    assert step["step"] == "done", step
                    return

        def say_packs():
            """The packs of the demo: two of its account, one of them in a folder
            of the user, and one that was imported."""
            client.call("save_sticker", account=account, chat="family", message="demo-sticker")
            client.call("send_text", account=account, chat="ana", body="/packs", reply_to=None)
            until("the packs are there", lambda: pack_of(client, "Weather") and pack_of(client, "Fruit") and pack_of(client, "Shapes"))

        def the_packs():
            """The stickers by pack and by folder, in the panel and in the
            manager, and packs that go to a network and leave it."""
            kind = "narrow" if narrow else "wide"
            grouping = lambda: client.call("get_settings")["settings"]["stickers"]["grouping"]
            leave_program()
            second_service("linked")
            link({"kind": "whatsapp_qr"})

            # What could not be had is asked for again the next time it is opened.
            asked = lambda: len(relay.requests("list_sticker_packs"))
            open_chat("ana")
            relay.refused["list_sticker_packs"] = "the demo is busy"
            click(COMPOSER[kind]["panel"], height - 28)
            until("the packs were asked for", asked)
            shot("n23-panel-not-had")
            in_panel("closes")
            relay.refused.clear()
            before = asked()

            # Until the library is known there are grey places.
            slow = [True]

            def late(body):
                if body["method"] == "list_sticker_packs" and slow[0]:
                    time.sleep(2.5)

            relay.answers = late
            click(COMPOSER[kind]["panel"], height - 28)
            glance("n23-panel-loading")
            until("the packs were asked for again", lambda: asked() > before)
            slow[0] = False
            say_packs()
            pack_becomes(client, "Weather", "whatsapp", "working")
            glance("n23-panel-working")
            pack_becomes(client, "Weather", "whatsapp", "copied", 30)
            pack_becomes(client, "Shapes", "whatsapp", "excluded")
            time.sleep(1)
            shot("n23-panel-by-pack")

            # A tab goes to its pack: after the emoji come the favourites, two moods
            # and the packs. The one that was not here came by then.
            until("the pack came", lambda: pack_of(client, "Fruit")["have"] == 6)
            asked = [asked["pack"] for asked in relay.requests("fetch_pack")]
            assert asked.count(pack_of(client, "Fruit")["id"]) == 1 and len(set(asked)) == len(asked), asked
            in_panel("tabs", 4)
            shot("n23-panel-at-a-pack")
            in_panel("tabs", 2)
            shot("n23-panel-a-mood")
            in_panel("tabs", 5)  # it has none of that mood
            shot("n23-panel-mood-left")

            # Three ways to group them, which the service keeps.
            if narrow:
                in_panel("group")
                shot("n23-panel-grouping-menu")
            in_panel("folder")
            until("the folders were kept", lambda: grouping() == "folder")
            shot("n23-panel-by-folder")
            if narrow:
                in_panel("group")
            in_panel("all")
            until("the grid was kept", lambda: grouping() == "all")
            shot("n23-panel-all")
            # Another program chooses, and this one follows.
            client.call("set_settings", changes={"stickers": {"grouping": "pack"}})
            time.sleep(1)
            shot("n23-panel-followed")
            assert len(relay.requests("set_settings")) == 2, relay.requests("set_settings")

            # Of one network only.
            in_panel("network")
            shot("n23-panel-networks")
            escape()

            # A copy leaves at once, and can be brought back.
            in_panel("tabs", 4)
            in_panel("whatsapp")
            shot("n23-removed-undo")
            pack_becomes(client, "Weather", "whatsapp", "excluded", 30)
            asked = relay.requests("set_pack_network")
            assert [(one["network"], one["present"]) for one in asked] == [("whatsapp", False)], asked
            time.sleep(1)
            shot("n23-panel-taken-out")
            in_panel("whatsapp")
            pack_becomes(client, "Weather", "whatsapp", "copied", 30)
            time.sleep(1)
            # What the account itself has is asked about first.
            in_panel("demo")
            shot("n23-remove-native-ask")
            escape()
            assert len(relay.requests("set_pack_network")) == 2 and pack_state(client, "Weather", "demo") == "native"

            # What can be done with a pack, from its heading.
            x, up = panel["title"]
            click(x, height - up, "3")
            shot("n23-heading-menu")
            escape()

            # How else it may stand: a network that does not take it, one that is
            # put away, and one of which nothing came.
            here = client.call("list_sticker_packs")
            weather, fruit = (next(pack for pack in here["packs"] if pack["title"] == title) for title in ("Weather", "Fruit"))
            weather["on"][1] |= {"state": "refused", "count": 0, "reason": "the demo takes no more packs"}
            weather["on"][0]["count"] = 4
            weather["short_name"] = "https://example.org/weather"
            fruit |= {"id": "telegram:dogs", "title": "Dogs of every kind and of every place", "have": 0, "count": 18, "archived": True}
            relay.refused["fetch_pack"] = "the demo has no such pack"

            def in_a_while(body):
                if body["method"] == "list_sticker_packs":
                    time.sleep(0.7)
                    return here

            def changes():
                """As while stickers are copied: before an answer is there,
                something else has changed."""
                for _ in range(16):
                    relay.tell("sticker_packs")
                    time.sleep(0.5)

            relay.answers = in_a_while
            before = len(relay.requests("set_pack_network"))
            copying = threading.Thread(target=changes)
            copying.start()
            time.sleep(3)
            shot("n23-heading-states")
            in_panel("whatsapp")
            shot("n23-refused-why")
            assert copying.is_alive(), "this has to be seen while it changes"
            assert len(relay.requests("set_pack_network")) == before, "what is known is not shown while it changes"
            copying.join()
            in_panel("whatsapp")
            assert len(relay.requests("set_pack_network")) == before + 1, "a second tap does not try again"
            in_panel("tabs", 5)
            shot("n23-panel-placeholders")
            asked = lambda: [one["pack"] for one in relay.requests("fetch_pack")].count("telegram:dogs")
            assert asked() == 1, asked()
            x, up = panel["sticker"]
            click(x + 60, height - up - 24)  # what failed is tried again
            until("it was asked for again", lambda: asked() == 2)
            shot("n23-panel-failed-again")
            relay.answers = lambda body: None
            relay.refused.clear()
            relay.tell("sticker_packs")
            time.sleep(1)
            in_panel("closes")
            the_manager(kind)

            # A service that knows of no packs.
            leave_program()
            second_service("no-packs", "packs")
            link({"kind": "whatsapp_qr"})
            client.call("save_sticker", account=account, chat="family", message="demo-sticker")
            assert client.call("import_stickers", path=os.path.join(home, "Colours"))["count"]
            open_chat("ana")
            click(COMPOSER[kind]["panel"], height - 28)
            shot("n23-panel-without-packs")
            action("stickers")
            shot("n23-manager-without-packs")
            assert not relay.requests("list_sticker_packs"), "it asks for what the service does not have"
            escape()

        def the_manager(kind):
            """The same packs in the manager, where they go to folders and the
            sync leaves out what the user took out."""
            place = MANAGER[kind]
            at = lambda name, button="1": click(*place[name], button)
            folders = lambda: {folder["name"]: folder["id"] for folder in client.call("list_sticker_packs")["folders"] if not folder["fixed"]}
            # With no favourites a pack is the first one.
            for sticker in client.call("list_stickers")["stickers"]:
                if sticker["favorite"]:
                    client.call("set_sticker_favorite", sticker=sticker["id"], favorite=False)
            action("stickers")
            shot("n23-manager-by-pack")
            for name in ("menu", "add"):
                at(name)
                shot(f"n23-manager-{name}")
                escape()

            # A tap shows it, and does not select it.
            at("first")
            shot("n23-manager-preview")
            escape()
            at("select")
            at("first")
            at("second")
            shot("n23-manager-selected")
            escape()
            shot("n23-manager-nothing-selected")

            # A pack goes to a folder that is made for it.
            at("more")
            shot("n23-manager-heading-menu")
            at("move")
            shot("n23-manager-move-to-folder")
            at("new folder")
            xdo("type", "--delay", "20", "Viajes")
            shot("n23-manager-new-folder")
            xdo("key", "Return")
            until("the pack is in the new folder", lambda: pack_of(client, "Weather")["folder"] == folders().get("Viajes"))
            client.call("set_pack_folder", pack=pack_of(client, "Fruit")["id"], folder=folders()["Viajes"])
            time.sleep(1)
            at("folder")
            shot("n23-manager-by-folder")
            xdo("mousemove", *map(str, place["second"]))
            for _ in range(40):
                xdo("click", "5")
            shot("n23-folder-half")
            assert pack_state(client, "Weather", "whatsapp") == "copied" and pack_state(client, "Fruit", "whatsapp") == "absent"
            at("on whatsapp")
            pack_becomes(client, "Fruit", "whatsapp", "copied", 30)
            time.sleep(1)
            shot("n23-folder-whole")
            at("title", "3")
            shot("n23-folder-menu")
            escape()
            at("all")
            shot("n23-manager-all")
            at("pack")

            # What the user took out of a network the sync does not bring back.
            client.call("set_pack_network", pack=pack_of(client, "Weather")["id"], network="whatsapp", present=False)
            pack_becomes(client, "Weather", "whatsapp", "excluded", 30)
            time.sleep(1)
            at("sync")
            shot("n23-manager-sync-ask")
            at("yes")
            status = lambda: client.call("sticker_sync_status")["status"]
            glance("n23-manager-copying")
            until("the sync ended", lambda: status()["enabled"] and not status()["running"] and not status()["asked"], 60)
            time.sleep(1)
            shot("n23-manager-alike")
            for title in ("Weather", "Shapes"):
                assert pack_state(client, title, "whatsapp") == "excluded", f"the sync brought {title} back"
            escape()
            open_chat("ana")

            if narrow:
                # On the narrowest phone, with one more network.
                link({"kind": "telegram", "phone": ""}, "+1 555 0112", "12345")
                xdo("windowsize", windows()[0], str(NARROWEST), str(height))
                time.sleep(1)
                click(COMPOSER[kind]["panel"], height - 28)
                in_panel("tabs", 3)
                shot("n23-narrowest-panel")
                click(COMPOSER[kind]["panel"], height - panel["closes"][1])
                action("stickers")
                x, y = place["select"]
                click(x - width + NARROWEST, y)
                at("first")
                shot("n23-narrowest-manager")
                escape()
                escape()
                xdo("windowsize", windows()[0], str(width), str(height))
                time.sleep(1)

            # A step back at a time, also after a menu: out of the selection and
            # then out of here.
            def header():
                """That of the conversation, which is darker under a dialog."""
                _, lines = xwd2png.read(os.path.join(fbdir, "Xvfb_screen0"))
                return [line[3 * (pane + 10) : 3 * (pane + 200)] for line in lines[8:50]]

            bare = header()
            action("stickers")
            for name in ("select", "first", "more"):
                at(name)
            escape()
            shot("n23-manager-menu-closed")
            escape()
            shot("n23-manager-still-open")
            assert differ(header(), bare), "it was closed together with the selection"
            escape()
            time.sleep(0.5)
            assert not differ(header(), bare), "after a menu Escape does not close it"

            # A pack that was taken off its own network is among the loose ones,
            # and the copies there are can be taken back while others wait.
            fruit = pack_of(client, "Fruit")["id"]
            client.call("set_pack_folder", pack=fruit, folder="")
            client.call("set_pack_network", pack=fruit, network="demo", present=False)
            until("the pack is loose", lambda: pack_of(client, "Fruit")["folder"] == "loose", 30)
            action("stickers")
            at("folder")
            xdo("mousemove", *map(str, place["second"]))
            for _ in range(5 if narrow else 3):
                xdo("click", "5")
            shot("n23-manager-loose-packs")
            waits = {"enabled": False, "running": False, "pending": [], "copied": 12, "failed": 0, "removing": True, "asked": 0}
            relay.tell("sticker_sync", status=waits)
            time.sleep(0.5)
            at("menu")
            shot("n23-manager-copies-wait")
            escape()
            at("pack")
            escape()

        def the_linking():
            """What somebody goes through who links the accounts that the demo
            stands for: what each network asks for, every step on the way, what goes
            wrong, and how it ends."""
            nonlocal account
            place = LINKING["narrow" if narrow else "wide"]
            starts = lambda: [asked["start"] for asked in relay.requests("login")]

            def at(name):
                click(width // 2, place[name])

            def type_in(text, *then):
                xdo("type", "--delay", "15", text)
                time.sleep(0.4)
                if then:
                    xdo("key", *then)
                    time.sleep(1.2)

            def network(which):
                action("add-account")
                click(width // 2, place["row"] + 69 * which)

            def told(**step):
                """The step of the way that comes next, whatever the demo does."""
                relay.tell("login", flow=relay.flow, step=step)
                time.sleep(0.8)

            def ends(how):
                client.wait_event(lambda e: e["event"] == "login" and e["flow"] == relay.flow and e["step"]["step"] == how, 20)

            leave_program()
            second_service("linking", first_run=True)
            shot("linking-welcome")
            # As if the program had been built with credentials of its own.
            relay.answers = lambda body: {"reply": "flag", "value": True} if body["method"] == "telegram_api" else None
            click(width // 2, place["welcome"] + 69)
            shot("linking-telegram")
            at("number")
            type_in("15550112")
            shot("linking-telegram-number")
            xdo("key", "Return")
            time.sleep(1.2)
            assert (starts()[-1]["kind"], starts()[-1]["phone"]) == ("telegram", "+15550112"), starts()
            shot("linking-telegram-code")
            told(step="need_input", prompt="Enter your two-step verification password")
            shot("linking-telegram-password")
            told(step="need_input", prompt="Enter the word you got by SMS")
            shot("linking-telegram-word")
            told(step="need_input", prompt="That code is not right. Enter the code Telegram sent to your other devices")
            type_in("12345")
            shot("linking-telegram-wrong-code")
            assert not relay.requests("login_input"), "after a mistake the code goes by itself"
            xdo("key", "Return")
            ends("done")
            time.sleep(0.3)
            glance("linking-telegram-linked")
            time.sleep(2)
            shot("linking-first-chats")
            account = client.call("list_accounts")["accounts"][0]["id"]

            network(0)
            shot("linking-whatsapp")
            at("qr")
            shot("linking-whatsapp-qr")
            told(step="failed", message="update WhatsApp on the phone and try again")
            shot("linking-failed")
            at("again")
            assert starts()[-2:] == [{"kind": "whatsapp_qr"}] * 2, starts()
            told(step="failed", message="")
            at("other")
            at("number")
            type_in("34612345670", "Return")
            ends("failed")
            shot("linking-whatsapp-refused")
            at("other")
            at("number")
            xdo("key", "ctrl+a")
            type_in("34612345671", "Return")
            shot("linking-whatsapp-code")
            at("code")
            # It says so for two seconds.
            glance("linking-whatsapp-code-copied")
            told(step="show_pair_code", code="DEMO2468", valid_ms=1000)
            time.sleep(1)
            shot("linking-whatsapp-code-expired")
            at("code")
            assert starts()[-2:] == [{"kind": "whatsapp_code", "phone": "34612345671"}] * 2, starts()
            for _ in range(3):
                escape()

            network(2)
            shot("linking-beeper")
            at("email")
            type_in("someone@example.org", "Return")
            shot("linking-beeper-code")
            # A code of this length needs no button.
            type_in("123456")
            until("the code went by itself", lambda: relay.requests("login_input")[-1]["text"] == "123456")
            ends("done")
            time.sleep(3)
            # An account of Beeper is asked for its key as soon as it is linked.
            network(2)
            at("email")
            type_in("someone@example.org", "Return")
            of_beeper = {**client.call("list_accounts")["accounts"][-1], "id": "matrix-9", "protocol": "matrix", "label": "@demo:beeper.com", "needs_verification": True}
            relay.tell("account", account=of_beeper)
            told(step="done", account="matrix-9")
            time.sleep(2.5)
            shot("linking-beeper-key")
            escape()

            network(3)
            shot("linking-matrix")
            at("server")
            shot("linking-matrix-server")
            click(width // 2, height - 363 if narrow else 300)
            time.sleep(0.5)
            at("browser")
            time.sleep(0.5)
            pages = len(links_opened())
            told(step="open_url", url="https://example.org/_matrix/client/v3/login/sso/redirect?redirectUrl=http://localhost")
            shot("linking-matrix-browser")
            assert len(links_opened()) == pages + 1, "the page of the server was not opened"
            told(step="working", message="Preparing the demo account")
            shot("linking-matrix-back-here")
            escape()
            at("user")
            type_in("demo", "Tab")
            type_in("a password")
            shot("linking-matrix-password")
            xdo("key", "Return")
            ends("done")
            expected = {"kind": "matrix_password", "homeserver": "matrix.org", "user": "demo", "password": "a password"}
            assert starts()[-1] == expected, starts()[-1]["kind"]
            time.sleep(3)
            for kind in ("whatsapp_qr", "whatsapp_code"):
                pages = [asked for asked in starts() if asked["kind"] == kind]
                assert len(pages) == (2 if kind == "whatsapp_qr" else 3), pages

        def the_desktop():
            """What is there for a keyboard and a mouse: the keys and their window,
            and the bar over a message."""
            opened_last = lambda: relay.requests("get_messages")[-1]["chat"]
            shows = lambda: len(windows())
            entry = (middle, height - 32)
            open_chat("ana")
            click(*entry)
            before = shows()
            xdo("key", "ctrl+question")
            until("the window with the keys is there", lambda: shows() == before + 1)
            time.sleep(0.5)
            shot("keys-window")
            escape()
            until("the window with the keys is gone", lambda: shows() == before)

            for keys, chat in (("alt+Down", "luis"), ("alt+Up", "ana")):
                xdo("key", keys)
                until(f"{keys} went to {chat}", lambda: opened_last() == chat)
            for keys, name in (("ctrl+k", "search"), ("ctrl+f", "search-again"), ("ctrl+n", "new"), ("ctrl+comma", "settings")):
                xdo("key", keys)
                time.sleep(1)
                shot(f"keys-{name}")
                escape()
            shot("keys-left")

            # Up goes to the last message that can be changed, but only from an
            # empty field.
            click(*entry)
            before = held_by("ana")
            type_words = lambda words: xdo("type", "--delay", "15", words)
            type_words("One thing")
            xdo("key", "Up")
            time.sleep(0.5)
            shot("keys-up-in-a-text")
            xdo("key", "ctrl+Return")
            until("it was sent", lambda: newer(before, True))
            time.sleep(2)
            xdo("key", "Up")
            time.sleep(0.5)
            shot("keys-up")
            type_words(" more")
            xdo("key", "ctrl+Return")
            until("it was changed", lambda: relay.requests("edit_message"))
            assert relay.requests("edit_message")[-1]["body"] == "One thing more"
            # Escape takes away the last thing first.
            xdo("key", "Up")
            time.sleep(0.5)
            click(COMPOSER["wide"]["panel"], height - 28)
            shot("keys-panel-over-a-change")
            escape()
            shot("keys-panel-left")
            escape()
            shot("keys-change-left")

            open_chat("luis")
            open_chat("ana")

        def the_bar():
            """What comes up beside the message under the pointer."""
            place = {name: (str(x), str(y)) for name, (x, y) in HOVER.items()}
            xdo("mousemove", *place["message"])
            time.sleep(0.5)
            shot("hover-bar")
            xdo("mousemove", *place["react"], "click", "1")
            time.sleep(0.8)
            shot("hover-reactions")
            escape()
            shot("hover-left")
            xdo("mousemove", *place["message"])
            time.sleep(0.5)
            xdo("mousemove", *place["reply"], "click", "1")
            time.sleep(0.8)
            shot("hover-reply")
            escape()
            # Beside the bubble too where a face stands before it.
            open_chat("family")
            xdo("mousemove", *place["in a group"])
            time.sleep(0.5)
            shot("hover-in-a-group")
            xdo("click", "--repeat", "2", "4")
            time.sleep(1)
            shot("hover-after-a-scroll")
            open_chat("ana")

        def what_goes_wrong():
            """What the user is told of it: what did not happen, why when that is
            known, and a button for another try when that can help."""
            asked = lambda: len(relay.requests("call"))
            open_chat("ana")
            relay.refused["call"] = "account demo-1 is not connected"
            header_button("voice")
            until("a call was asked for", lambda: asked() == 1)
            shot("error-no-connection")
            relay.refused["call"] = "CALL_FAILED: 500"
            click(*AGAIN["narrow" if narrow else "wide"])
            until("it was tried once more", lambda: asked() == 2)
            shot("error-unknown")
            relay.refused.clear()
            me = next(a for a in client.call("list_accounts")["accounts"] if a["id"] == account)
            relay.tell("account", account={**me, "state": {"state": "error", "message": "The session has ended"}})
            time.sleep(0.8)
            if narrow:
                click(24, 24)
            shot("error-banner")
            relay.tell("account", account=me)

        def the_size_is_kept():
            """The window opens again as large as it was left."""
            file = os.path.join(home, ".local", "state", "confluence", "window-gtk.json")

            def shape():
                told = subprocess.run(["xdotool", "getwindowgeometry", "--shell", windows()[0]], env=env, stdout=subprocess.PIPE, text=True)
                return tuple(int(px) for px in re.search(r"WIDTH=(\d+)\nHEIGHT=(\d+)\n", told.stdout).groups())

            def left():
                """What the file says once the program is gone."""
                leave_program()
                with open(file) as f:
                    return json.load(f)

            def starts_with(written):
                with open(file, "w") as f:
                    f.write(written)
                start_program(sized=False)

            smaller = (width - 60, height - 50)
            kept = {"width": smaller[0], "height": smaller[1], "maximized": False}
            xdo("windowsize", windows()[0], *map(str, smaller))
            time.sleep(1)
            assert (now := left()) == kept, now
            start_program(sized=False)
            shot("size-kept")
            assert shape() == smaller, shape()
            leave_program()
            # One that makes no sense is as none, and no window is larger than the
            # screen.
            for written, size_of_it in (("{", (min(width, 1000), min(height, 700))), ('{"width": 9000, "height": 9000}', (width, height))):
                starts_with(written)
                assert shape() == size_of_it, (written, shape())
                leave_program()
            # Nothing here makes a window fill the screen: what can be seen is that
            # it asks for it, and that the size it had before is not lost.
            starts_with(json.dumps({**kept, "maximized": True}))
            asks = subprocess.run(["xprop", "-id", windows()[0], "_NET_WM_STATE"], env=env, stdout=subprocess.PIPE, text=True).stdout
            assert "_NET_WM_STATE_MAXIMIZED_VERT" in asks and "_NET_WM_STATE_MAXIMIZED_HORZ" in asks, asks
            assert (now := left()) == {**kept, "maximized": True}, now
            start_program()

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

        def with_larger_text():
            """The widest there is with the text of the messages at 150 and
            200 %, and with files that were edited: their time takes the most
            width. The program alone is told of those."""
            samples = held_by("media")
            named = {"type": "media", "kind": "file", "mime": "application/zip", "file_name": long_name, "size": 24_900_000, "state": "remote"}
            bodies = (named, samples["m-voice-1"]["content"], samples["m-song"]["content"], {"type": "text", "body": "Eso"})
            edited = [
                {
                    "account": account, "chat": "family", "id": f"told-edited-{i}", "sender": "demo@localhost", "sender_name": "Demo",
                    "outgoing": True, "ts": int(time.time() * 1000) + i, "status": "read", "edited": True, "content": body,
                }
                for i, body in enumerate(bodies)
            ]
            for percent in (150, 200):
                restyle(text_percent=percent)
                shot(f"28c-wide-messages-{percent}")
                open_chat("family")
                relay.tell("messages", account=account, chat="family", messages=edited)
                time.sleep(1)
                shot(f"28d-edited-{percent}")
                open_chat("media")
                shot(f"28e-media-{percent}")
                open_chat("wa-photos")
                shot(f"28f-albums-{percent}")
                open_chat("tg-stargazers")
            restyle(text_percent=0)

        if args.older_service:
            settings_of_an_older_service()
            sticker_of_an_older_service()
            open_chat("luis")
            open_chat("ana")
            menu_of({"narrow": (320, 160), "wide": (436, 110)})  # on the phone, a sticker of ours
            shot("31-message-menu")
            xdo("key", "Escape")
            time.sleep(0.6)
        else:
            show_media()
            talk()
            the_composer()
            photos()
            renamed()
            the_conversation()
            the_look()
            the_texts()
            the_days()
            choose_a_look()
            the_bubbles()
            the_details()

        # Long words, on the narrowest phone. In a group, where the sender is
        # named.
        long_name = "KernelDSP-1.19.0-Experimental-release-signed-arm64-v8a.apk"
        long = "Mira: https://github.com/organicmaps/organicmaps/blob/master/data/fonts_and_more/DATA_LICENSE.txt"
        client.call("send_text", account=account, chat="family", body=long)

        def arrived():
            return [m for m in held_by("family").values() if m["content"].get("body") == long and not m["id"].startswith("local-")]

        first = until("it was sent", arrived)[0]
        client.call("send_text", account=account, chat="family", body="Eso", reply_to=first["id"])
        file = os.path.join(home, long_name)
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
            with_larger_text()
        if narrow:
            xdo("windowsize", windows()[0], str(width), str(height))
            time.sleep(1)
        needs = [int(px) for px in logged(r"the messages need (\d+) px of width")]
        print(f"ui shots: the messages need {needs[-1]} px, and never more than {max(needs)}", flush=True)
        assert max(needs) <= ROOM, f"a conversation asks for {max(needs)} px of width"

        if not args.older_service:
            play_unseen()
            come_back()
            the_settings()
            settings_of_others()
            the_calls()
            the_packs()
            the_linking()
            leave_program()
            second_service("desktop")
            open_chat("ana")
            if not narrow:
                the_bar()
                the_desktop()
            what_goes_wrong()
            the_size_is_kept()
        return how_it_went()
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
