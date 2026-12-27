#!/usr/bin/env python3
"""A stand-in for the daemon with several made-up networks.

It answers the protocol from memory and contacts nothing, so the Qt interface
can show what the demo account does not have: several networks, every kind of
message, the steps of a sign-in, and calls with video.

    python3 tests/qt_fake_daemon.py SOCKET DATA_DIR

Used by tests/qt_shots.py. Words that make it do things, sent as a text:

    call, video   a contact calls back; with a name after it, somebody with
                  that name who is in no chat
    connecting    the call that was placed is about to begin
    answer        and is answered
    unheard       nothing is heard of the other side for three seconds
    end REASON    the last call ends for that reason
    lost          the first of the calls there are loses its connection
    odd           the answer is of a kind no interface knows
    cut           a contact calls, and once that is answered the daemon goes
                  away for two seconds; meanwhile the call ends and a message
                  arrives
    newer         the daemon goes away and comes back with another protocol
    offline       the Matrix account loses its connection
    online        and has it again
    clean         every downloaded file is deleted, as by another interface
    restart       the daemon goes away for two seconds and is the same again
    revoke ID     the message with that id is deleted for everyone
    remove ID     it is deleted, and nothing is left of it
    late          the messages that are asked for next take three seconds
    lose ID       the same, and nobody is told
    recording     the other side records a voice message for some seconds
    copies N      as many copies of stickers as that are being made
    fail          what is sent next, whatever it is, does not leave
    refuse        what is sent next is not even taken
    slow          a file that is sent next takes four seconds to go up
    bridges down  two networks of the Beeper account lose their connection
    bridges up    and have it again
    one network   only the first WhatsApp account is left, with its chats
    many chats    ten more chats come in on it
    others        in every other chat somebody writes for some seconds
    broken        the Matrix account fails, and says why
    signed out    it has to be linked again
    unlocked      its encrypted history can be read
    ffmpeg        is installed, which nobody is told of until the settings are
                  asked for again
    hd            somebody sends a photo, and two seconds later there is a
                  better copy of it
    album N       somebody sends N photos together, that come one by one
    part          one more that belongs to those comes late
    quick         somebody sends a sticker that is large and moves fast
    rename NAME   the network calls this chat something else: it has another
                  id, and that name; no file arrives until then

What is sent has a row of its own at once, and becomes another one with the id
of the network 0.3 seconds later. In "Envíos" there is one of everything that
did not leave: failed ones that can be tried again or not, and some that wait.
"Notas de voz" and "Archivos" are told apart by `list_media`, and all the chats
can be searched.

Of Pablo's chat a picture and a document are known by files that are gone;
the picture is fetched when the chat is opened, the document once it is asked
for. In "Archivos" there is a file of every kind in every state; the downloads
that are on their way there never end, the others can be asked for, and the
one named Informe.pdf fails the first time. "Mensajes anchos" has whatever
could make a bubble wider than the screen. "Notas de voz" has voice messages
and sounds in every state from both sides, and at its end four to play one
after another: one that is here, one that is gone, one to fetch and another
that is here.

Four seconds into a video call the contact turns the phone on its side. Every
three seconds a key picture is asked for. Of what the camera sends, the log has
each key picture with how many others came since the last one, and in the end
how many packets of each kind there were.

A setting that is not what it was made for is refused, and `storage.max_mb`
is always. An account that is paused goes offline, and connects again when it
is not. One that is removed takes its time to leave.

With FAKE_TROUBLE=1 a chat changes while the list is on its way, and in every
chat the first text sent and the first request for older messages fail. In the
one of Marta, who has little more than a page stored, that is the first one
that reaches the network.

Of who is in a chat it tells how many they are, that Marta is there and when
Pablo was, with what they are known by; the Matrix account does not tell.

With FAKE_NETWORKS=1 there are two accounts more: one of Beeper with chats of
several networks, one of them in no table, and another one of WhatsApp.
FAKE_KEPT is the tab the settings remember. What can be done with a chat is
done, and what each one allows is told apart: the group of walkers is the
user's own, "Palomar" was left, in the one of Marta the other side can lose it
too, Noor's is only emptied here, and in "general" everything is refused. A chat
with more than ten messages goes and comes back when it is emptied. The Telegram
account has contacts and makes no groups, the Matrix one has neither; a contact
that is an address is found by writing it, looking for "fail" does not work,
"Nadie" cannot be written to and a group with the name "fail" is not made. With FAKE_SLOW=SECONDS the lists of
accounts and chats take that long, and the settings half a second more.

With FAKE_PHOTOS=1 there is "Fotos del viaje", with photos of every quality and
albums of two and up to eight parts: of files, of both, with a file in every
state, and one that did not leave as a whole.

With FAKE_BUBBLES=1 there is "Excursión al lago", where five people with and
without a picture write one after the other: texts with links and with what
looks like markup, every kind of file, albums with a caption for each part,
quotes, also of what is not loaded, and reactions, one of them a picture of the
network and one a text. "Avisos del refugio" is a channel. What a link leads to
is told of those that say `lago` or `sendero`; of `solo` there is a site and
nothing more, and nothing at all of the others.

With FAKE_GROUPS=1 there is "Cena del viernes", where Ana, Bruno and the user
write several messages in a row, some of them a year and some a few days ago,
and where what became of those of the user is not always the same.

With FAKE_PEOPLE=1 there are two groups more, with who is in each: "Huerto del
barrio", which the user runs and where there are links, and "Vecinos del portal
5", where they are one of five; and of the many of the channel three are told.
What is done to the first one is done. Vera can only be invited to it, Nadie not
even that, and Bruno stays what he is there; a group is not renamed to "fail".

With FAKE_PACKS=1 the stickers are those of packs in every state: two that are
all here, one of which nothing is, one that is being copied, one a network does
not take, one that was put away, one that was taken off, the user's own, of
emoji, of masks and imported, in every folder there is and in one of the user's,
which has another one with nothing in it. A pack is downloaded in less than a
second; "Aves perdidas" fails the first time. What is put on a network is there
after a moment and what is taken off is not, but WhatsApp never takes "Olas".
The sync takes some seconds, both ways.

With FAKE_STORED=1 a document was downloaded in every chat, of another size in
each. FAKE_WITHOUT names what it cannot do of what it says otherwise, as in
`switches,storage`.

With FAKE_NOBODY=1 there is no account yet. An account is linked in some
seconds, whatever the way: a code that is scanned fails the first time, as does
a number that ends in 0; the code for one that ends in 9 is good for no more
than a second, and only one that ends in 1 is ever typed on that phone. No
homeserver with "fail" in its name answers, and the password "wrong" is wrong.

With FAKE_OLDER=1 it is a daemon from before the optional parts of the
protocol: it names none, fetches nothing by itself, and knows no transfers,
settings or storage.
"""

import glob
import json
import math
import os
import re
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time

NOW = int(time.time() * 1000)
MINUTE = 60_000
DAY = 24 * 60 * MINUTE
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# Of the same version as the interface it is tested with.
with open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8") as manifest:
    VERSION = re.search(r'^version = "(.*)"', manifest.read(), re.M)[1]
# What it implements of the optional parts of the protocol, by their names in
# `ipc::feature`.
FEATURES = [name for name in ("settings", "transfers", "storage", "played", "voice_guard", "resend", "edit", "forward", "search", "recording", "replaces", "switches", "caps",
                         "mute", "chats", "chat_actions", "contacts", "identity", "details", "link_previews", "packs")
            if name not in os.environ.get("FAKE_WITHOUT", "").split(",")]
OLDER = os.environ.get("FAKE_OLDER") == "1"
TROUBLE = os.environ.get("FAKE_TROUBLE") == "1"
NETWORKS = os.environ.get("FAKE_NETWORKS") == "1"
STORED = os.environ.get("FAKE_STORED") == "1"
PHOTOS = os.environ.get("FAKE_PHOTOS") == "1"
PEOPLE = os.environ.get("FAKE_PEOPLE") == "1"
BUBBLES = os.environ.get("FAKE_BUBBLES") == "1"
GROUPS = os.environ.get("FAKE_GROUPS") == "1"
PACKS = os.environ.get("FAKE_PACKS") == "1"
NOBODY = os.environ.get("FAKE_NOBODY") == "1"
SLOW = float(os.environ.get("FAKE_SLOW", "0"))
# What the networks ask for, in their words.
TELEGRAM_CODE = "Enter the code Telegram sent to your other devices"
TELEGRAM_PASSWORD = "Enter your two-step verification password (hint: the cat)"
BEEPER_CODE = "Enter the code Beeper sent to your e-mail"
# What an older daemon does not know.
SINCE = ("list_transfers", "cancel_transfer", "get_settings", "set_settings", "network_hint", "storage_usage", "clear_storage", "mark_played",
         "drop_media", "set_chat_keep_media", "resend", "forward", "search_messages", "list_media", "reconnect_account", "set_chat_unread", "set_chat_pinned",
         "set_chat_muted", "set_chat_archived", "clear_chat", "set_blocked", "leave_chat", "delete_chat", "list_contacts", "start_chat", "create_group", "chat_details",
         "administer", "link_preview", "list_sticker_packs", "fetch_pack", "set_pack_network", "set_pack_folder", "edit_sticker_folder")
# The folders that are always the same, in their order.
FOLDERS = ("favourites", "recent", "installed", "mine", "premium", "archived", "emoji", "masks", "imported", "loose")
# What the made-up networks can do, and what the last one cannot.
ABLE = {"edit": True, "delete": True, "reply_media": True, "upload_progress": True, "recording": True, "pin": True, "archive": True, "mute": True,
        "delete_chat": True, "contacts": True, "new_group": True, "details": True}
# What a chat allows, where it says nothing of its own.
CAPS = ["chat.unread", "chat.clear", "chat.block", "chat.leave"]
CONTACTS = ["Alba Ferrer", "Bruno", "Carmen Ortiz", "Élena Brandt", "Íñigo Sáenz", "Joaquín del Valle y Montes de Oca", "Lola", "Nadie", "Óscar", "Paula", "Quim", "Vera"]
# What has to be allowed for each thing that is done to a group.
RIGHTS = {"rename": "admin.name", "describe": "admin.description", "add": "admin.add", "invite": "admin.add", "remove": "admin.remove", "role": "admin.roles"}
# Of a request that is answered once something has happened.
LATER = {}
ASLEEP = {"reply": "error", "message": "the phone did not answer; it has to be online to send older messages"}
GONE = "The file is no longer on the server"
# What kind of file belongs to which part of the storage page.
CLASSES = {"image": "images", "video": "videos", "voice": "voice", "audio": "voice", "file": "files", "sticker": "stickers"}
SETTINGS = {
    "auto_download": {name: {"images": True, "voice": True, "audio": free, "video": free, "files": False, "max_mb": 25 if free else 2,
                             "direct": True, "groups": True, "channels": free} for name, free in (("unmetered", True), ("metered", False))},
    "storage": {"images_days": 0, "videos_days": 0, "voice_days": 0, "files_days": 0, "max_mb": 0, "include_sent": False},
    "playback": {"continue_next": True, "speed": 100},
    "privacy": {"read_receipts": True, "typing": True, "played": True, "online": True, "link_previews": False},
    "notifications": {"enabled": True, "preview": True, "sound": True, "groups": "all", "calls": True, "accounts": {}},
    "interface": {"tab": os.environ.get("FAKE_KEPT", "all"), "unread_only": False, "groups_only": False},
    "service": {"background": True, "autostart": True},
    "stickers": {"import": True, "grouping": "pack"},
    "accounts": {"connect": {}},
    "calls": {"camera": "last", "rotation": {}},
    "composer": {"enter_sends": "auto"},
}
WAVE = [int(20 + 75 * abs(math.sin(i / 3.1) * math.cos(i / 9))) for i in range(64)]


def pictures(data):
    """Draws the pictures, stickers and sound the made-up chats use."""
    from PIL import Image, ImageDraw

    os.makedirs(data, exist_ok=True)
    photo = Image.new("RGB", (640, 420))
    for y in range(420):
        for x in range(640):
            photo.putpixel((x, y), (40 + x // 5, 90 + y // 4, 200 - y // 3))
    ImageDraw.Draw(photo).ellipse((430, 50, 540, 160), fill=(255, 225, 120))
    photo.save(os.path.join(data, "photo.jpg"))
    photo.resize((64, 42)).save(os.path.join(data, "small.jpg"))
    # Fine lines, to see whether every point of it is shown.
    tall = Image.new("RGB", (1200, 1800), (24, 60, 52))
    draw = ImageDraw.Draw(tall)
    for i in range(0, 1800, 40):
        draw.line((0, i, 1200, i), fill=(90, 160, 130), width=3)
        draw.text((20, i + 8), f"{i}", fill=(240, 240, 220))
    draw.ellipse((350, 650, 850, 1150), outline=(250, 200, 90), width=14)
    tall.save(os.path.join(data, "tall.jpg"))

    if PHOTOS or BUBBLES or GROUPS:
        # Each can be told from the others, whatever part of it is shown.
        for i, (size, sky, ground) in enumerate((((900, 600), (140, 190, 240), (70, 120, 60)), ((600, 900), (240, 170, 120), (90, 60, 80)), ((800, 800), (60, 70, 130), (30, 40, 60)),
                                                 ((1200, 500), (200, 220, 230), (190, 160, 110)), ((900, 600), (250, 210, 130), (150, 90, 50)), ((600, 800), (110, 160, 170), (40, 80, 90)),
                                                 ((900, 600), (230, 150, 170), (100, 50, 90)), ((900, 600), (170, 210, 150), (60, 100, 110)))):
            view = Image.new("RGB", size, sky)
            draw = ImageDraw.Draw(view)
            width, height = size
            draw.polygon([(0, height * 0.7), (width * (0.2 + 0.08 * i), height * 0.35), (width, height * 0.75), (width, height), (0, height)], fill=ground)
            draw.ellipse((width * 0.42, height * 0.12, width * 0.42 + 90, height * 0.12 + 90), fill=(255, 250, 225))
            for dot in range(i + 1):
                draw.ellipse((width * 0.4 + 26 * dot, height * 0.6, width * 0.4 + 26 * dot + 18, height * 0.6 + 18), fill=(255, 255, 255))
            view.save(os.path.join(data, f"view{i}.jpg"), quality=90)
            view.resize((width // 20, height // 20)).save(os.path.join(data, f"view{i}-small.jpg"))

    def face(color, turn=0, size=160):
        image = Image.new("RGBA", (size, size), (0, 0, 0, 0))
        draw = ImageDraw.Draw(image)
        draw.ellipse((6, 6, size - 6, size - 6), fill=color + (255,))
        for x in (50, 95):
            draw.ellipse((x, 45 + turn, x + 16, 65 + turn), fill=(30, 30, 30, 255))
        draw.arc((45, 60, 115, 120), 20, 160, fill=(30, 30, 30, 255), width=7)
        return image

    colors = [(250, 200, 60), (240, 120, 120), (120, 200, 130), (120, 170, 240), (200, 140, 230), (90, 200, 200), (240, 160, 80), (180, 180, 190)]
    for i, color in enumerate(colors):
        face(color).save(os.path.join(data, f"sticker{i}.webp"), lossless=True)
    face((230, 170, 120)).save(os.path.join(data, "face.png"))
    for name, color in (("ana", (110, 150, 220)), ("bruno", (210, 120, 90)), ("elena", (120, 170, 110))):
        whole = Image.new("RGB", (160, 160), color)
        head = face(tuple(min(255, part + 70) for part in color))
        whole.paste(head, (0, 0), head)
        whole.save(os.path.join(data, f"face-{name}.png"))
    if PACKS:
        # Each pack has a color, and each sticker of it a number of dots.
        for name, color, many in (("cats", (245, 170, 80), 24), ("dogs", (150, 120, 220), 30), ("office", (90, 170, 230), 4), ("mine", (240, 120, 160), 4), ("waves", (70, 190, 200), 3),
                                  ("birds", (130, 190, 90), 9), ("old", (170, 160, 150), 4), ("tiny", (250, 210, 80), 6), ("masks", (120, 130, 170), 2), ("signs", (220, 90, 80), 6), ("alone", (200, 200, 90), 3), ("off", (90, 200, 160), 3)):
            for i in range(many):
                image = Image.new("RGBA", (160, 160), (0, 0, 0, 0))
                draw = ImageDraw.Draw(image)
                shade = tuple(max(0, part - 4 * i) for part in color)
                draw.rounded_rectangle((8, 8, 152, 152), radius=(72, 40, 20)[len(name) % 3], fill=shade + (255,))
                for dot in range(i + 1):
                    x, y = 34 + 20 * (dot % 5), 34 + 18 * (dot // 5)
                    draw.ellipse((x, y, x + 13, y + 13), fill=(255, 255, 255, 255))
                image.save(os.path.join(data, f"{name}{i}.webp"), lossless=True)
    frames = [face((250, 120 + 12 * i, 90), turn=i * 3) for i in range(8)]
    frames[0].save(os.path.join(data, "moving.webp"), save_all=True, append_images=frames[1:], duration=90, loop=0, lossless=True)
    subprocess.run(
        ["gst-launch-1.0", "-q", "audiotestsrc", "num-buffers=150", "!", "audioconvert", "!", "opusenc", "!", "oggmux", "!", "filesink", f"location={data}/voice.ogg"],
        check=True, timeout=60)
    subprocess.run(
        ["gst-launch-1.0", "-q", "videotestsrc", "num-buffers=60", "pattern=smpte", "!", "video/x-raw,width=640,height=360,framerate=15/1", "!",
         "x264enc", "tune=zerolatency", "key-int-max=15", "!", "h264parse", "config-interval=-1", "!",
         "video/x-h264,stream-format=byte-stream,alignment=au", "!", "multifilesink", f"location={data}/video-%03d.h264"],
        check=True, timeout=60)
    subprocess.run(
        ["gst-launch-1.0", "-q", "videotestsrc", "num-buffers=75", "!", "video/x-raw,width=480,height=270,framerate=15/1", "!", "vp8enc", "deadline=1", "!", "queue", "!",
         "webmmux", "name=mux", "!", "filesink", f"location={data}/clip.webm", "audiotestsrc", "num-buffers=215", "volume=0.2", "!", "audioconvert", "!", "opusenc", "!", "queue", "!", "mux."],
        check=True, timeout=60)
    # One that says it needs a decoder nobody has, and one that is no video.
    with open(os.path.join(data, "clip.webm"), "rb") as f:
        clip = f.read()
    assert clip.count(b"V_VP8") == 1
    with open(os.path.join(data, "odd.webm"), "wb") as f:
        f.write(clip.replace(b"V_VP8", b"V_ODD"))
    with open(os.path.join(data, "damaged.webm"), "wb") as f:
        f.write(b"\x1a\x45\xdf\xa3" + bytes(range(256)) * 40)
    with open(os.path.join(data, "damaged.ogg"), "wb") as f:
        f.write(b"no sound at all\n" * 40)
    with open(os.path.join(data, "file.bin"), "wb") as f:
        f.write(b"x" * 4000)


class Fake:
    def __init__(self, path, data):
        self.path, self.data = path, data
        # Where the real one keeps what it downloads.
        self.cache = os.path.join(os.environ.get("XDG_CACHE_HOME", data), "confluence", "media", "made-up")
        self.clients = []
        self.lock = threading.RLock()
        self.server = None
        self.protocol = 1
        self.failed = set()
        # Whether files take long to begin.
        self.files_wait = False
        # What is on its way, by account, chat and message, and who waits for it.
        self.transfers = {}
        self.waiting = {}
        self.replying = threading.local()
        self.settings = json.loads(json.dumps(SETTINGS))
        self.status = {"metered": False, "metered_source": "unknown", "voice_converter": None}
        self.cut = None
        # What happens to what is sent next.
        self.next = None
        self.locals = 0
        self.flow = 0
        self.login = None
        # The ways to sign in that were begun once.
        self.tried = set()
        self.calls = {}
        self.placed = 0
        self.sync = {"enabled": False, "running": False, "copied": 0, "failed": 0, "removing": False, "asked": 0,
                     "pending": [{"network": "telegram", "count": 6}, {"network": "matrix", "count": 8}]}
        self.accounts = [
            self.account("whatsapp-1", "whatsapp", "+34 600 000 001", "Lucía", calls=True, features=ABLE),
            self.account("telegram-1", "telegram", "+34 600 000 001", "Lucía", features={**ABLE, "new_group": False}),
            self.account("matrix-1", "matrix", "@lucia:example.org", None, needs_verification=True, features={**ABLE, "reply_media": False, "upload_progress": False,
                                                                                                                              "contacts": False, "new_group": False, "details": False}),
        ]
        if OLDER:
            for account in self.accounts:
                del account["features"], account["caps"]
        self.chats = [
            self.chat("whatsapp-1", "team", "Equipo de senderismo", "group", 12, 2 * MINUTE, "Marcos: ¿Salimos el sábado?", caps=[*CAPS, "chat.delete_all"]),
            self.chat("whatsapp-1", "marta", "Marta Gil", "direct", 0, 40 * MINUTE, "🎤", caps=[*CAPS, "chat.clear_all", "chat.delete_all"]),
            self.chat("telegram-1", "news", "Noticias del barrio", "channel", 120, 3 * 60 * MINUTE, "Corte de agua mañana de 9 a 12", muted=True),
            self.chat("telegram-1", "pablo", "Pablo", "direct", 1, DAY, "🏷"),
            self.chat("matrix-1", "room", "Sala de proyectos con un nombre muy largo que no cabe", "group", 0, 3 * DAY, "Nuria: De acuerdo"),
            self.chat("matrix-1", "bridge", "Tía Rosa", "direct", 0, 30 * DAY, "📷", network="whatsapp", last_outgoing=True, last_status="sent"),
            self.chat("whatsapp-1", "files", "Archivos", "direct", 0, 40 * DAY, "📎 Informe.pdf", last_outgoing=True, last_status="delivered"),
            self.chat("whatsapp-1", "wide", "🐾 Zelix Wolf 🐾 - Music, Tech, & Video - DENFUR", "group", 0, 41 * DAY, "https://github.com/organicmaps/organicmaps"),
            self.chat("whatsapp-1", "voices", "Notas de voz", "direct", 0, 42 * DAY, "🎤", avatar=os.path.join(data, "face.png"), last_outgoing=True, last_status="pending"),
            self.chat("whatsapp-1", "unsent", "Envíos", "direct", 0, 43 * DAY, "Esto no salió", last_outgoing=True, last_status="failed"),
        ]
        if NETWORKS:
            self.more_networks()
        if PHOTOS:
            self.chats.append(self.chat("whatsapp-1", "photos", "Fotos del viaje", "group", 0, MINUTE, "Olga: 📷 La subida al refugio"))
        if BUBBLES:
            self.chats += [
                self.chat("whatsapp-1", "lake", "Excursión al lago", "group", 0, MINUTE, "Ana: ¿A qué hora salimos?"),
                self.chat("telegram-1", "refuge", "Avisos del refugio", "channel", 0, 3 * MINUTE, "Abierto todo el puente"),
            ]
        if GROUPS:
            self.chats.append(self.chat("whatsapp-1", "dinner", "Cena del viernes", "group", 0, MINUTE, "Ana: ¿A las nueve?"))
        # Who is in a chat and what it is about, where that is known.
        self.people = {}
        if PEOPLE:
            self.groups()
        # The ids that chats had.
        self.moved = {}
        self.messages = {("whatsapp-1", "team"): self.showcase()}
        for chat in self.chats[1:]:
            self.messages[(chat["account"], chat["id"])] = [
                self.message(chat, "a", "Hola, ¿cómo va todo?", chat["last_ts"] - 5 * MINUTE),
                self.message(chat, "b", "Muy bien, gracias. ¿Y tú?", chat["last_ts"], mine=True, status="read"),
            ]
        if TROUBLE:
            marta = self.chats[1]
            self.messages[("whatsapp-1", "marta")] = [
                self.message(marta, f"old{i}", f"Mensaje número {i + 1}", marta["last_ts"] - (44 - i) * MINUTE, mine=i % 2 == 0, status="read")
                for i in range(44)]
        pablo = self.chats[3]
        gone = lambda name: os.path.join(data, "emptied", name)
        self.messages[("telegram-1", "pablo")] += [
            self.message(pablo, "photo", {"type": "media", "kind": "image", "mime": "image/jpeg", "path": gone("photo.jpg"), "width": 640, "height": 420}, pablo["last_ts"] + MINUTE),
            self.message(pablo, "paper", {"type": "media", "kind": "file", "mime": "", "path": gone("Recibo.pdf"), "size": 52_000, "file_name": "Recibo.pdf"}, pablo["last_ts"] + 2 * MINUTE),
        ]
        self.messages[("whatsapp-1", "files")] = self.files()
        self.messages[("whatsapp-1", "wide")] = self.wide()
        self.messages[("whatsapp-1", "voices")] = self.voices()
        self.messages[("whatsapp-1", "unsent")] = self.unsent()
        if PHOTOS:
            self.messages[("whatsapp-1", "photos")] = self.photos()
        if BUBBLES:
            self.messages[("whatsapp-1", "lake")] = self.lake()
            self.messages[("telegram-1", "refuge")] = self.refuge()
        if GROUPS:
            self.messages[("whatsapp-1", "dinner")] = self.dinner()
        if NOBODY:
            self.accounts, self.chats = [], []
        if PEOPLE:
            self.messages[("whatsapp-1", "garden")] = self.garden()
        if STORED:
            self.store_some()
        # Those that failed to come once, and how many come at the same time.
        self.missed, self.coming = set(), 0
        if PACKS:
            self.many_packs()
            return
        packs = [("Caritas", ["whatsapp"]), ("Caritas", ["whatsapp", "telegram"]), ("Colores", ["telegram"]), ("Colores", ["telegram"]),
                 ("Colores", ["whatsapp"]), (None, []), (None, ["matrix"]), ("Un paquete de nombre largo", [])]
        words = [["😂", "risa"], ["❤️", "amor"], ["👍"], ["😢"], ["😡"], [], ["🎉"], ["😴"]]
        ids = {"Caritas": "telegram:caritas", "Colores": "telegram:colores", "Un paquete de nombre largo": "local:largo", None: None}
        self.stickers = [
            {"id": f"s{i}", "path": os.path.join(data, f"sticker{i}.webp"), "favorite": i in (0, 3), "last_used": NOW - i * MINUTE if i < 5 else 0,
             "pack": pack, "pack_id": ids[pack], "position": i, "animated": False, "keywords": words[i], "networks": networks, "mirrored": [], "excluded": []}
            for i, (pack, networks) in enumerate(packs)
        ]
        self.stickers.insert(0, {"id": "moving", "path": os.path.join(data, "moving.webp"), "favorite": True, "last_used": NOW, "pack": "Caritas", "pack_id": "telegram:caritas",
                                 "position": 9, "animated": True, "keywords": ["👋", "hola"], "networks": ["whatsapp"], "mirrored": [], "excluded": []})
        self.packs = [
            self.pack("telegram:caritas", "Caritas", "installed", 3, telegram="native", whatsapp="copied"),
            self.pack("telegram:colores", "Colores", "installed", 3, telegram="native"),
            self.pack("local:largo", "Un paquete de nombre largo", "imported", 1),
        ]
        self.own_folders = []

    def pack(self, id_, title, folder, count, have=None, short=None, icon=None, **on):
        """A pack; what is said of a network is its state, or that and a reason."""
        states = {network: (state, None) if isinstance(state, str) else state for network, state in on.items()}
        have = count if have is None else have
        return {"id": id_, "title": title, "short_name": short, "origin": None if id_.startswith("local:") else id_.partition(":")[0], "folder": folder, "home": folder,
                "position": 0, "count": count, "have": have, "icon": icon and os.path.join(self.data, icon), "animated": False,
                "kind": folder if folder in ("emoji", "masks") else "stickers", "owned": folder == "mine", "archived": folder == "archived",
                "on": [{"network": network, "state": states.get(network, ("absent",))[0], "count": have if states.get(network, ("absent",))[0] in ("native", "copied") else 0,
                        "reason": states.get(network, ("", None))[1]} for network in ("whatsapp", "telegram", "matrix")]}

    def many_packs(self):
        self.packs = [
            self.pack("telegram:cats", "Gatos", "installed", 24, short="GatosDelBarrio", icon="cats0.webp", telegram="native", whatsapp="copied"),
            self.pack("telegram:dogs", "Perros de todas las razas y de ninguna", "installed", 30, have=0, short="Perros", icon="dogs0.webp", telegram="native"),
            self.pack("telegram:office", "Oficina", "user:1", 4, icon="office0.webp", telegram="native", whatsapp="copied"),
            self.pack("telegram:mine", "Mis garabatos", "mine", 4, telegram="native", whatsapp="working"),
            self.pack("telegram:waves", "Olas", "premium", 3, telegram="native", whatsapp=("refused", "WhatsApp does not take stickers this long")),
            self.pack("telegram:birds", "Aves perdidas", "installed", 9, have=2, telegram="native"),
            self.pack("telegram:old", "Del verano pasado", "archived", 4, telegram="native"),
            self.pack("telegram:tiny", "Caras pequeñas", "emoji", 6, short="CarasPeq", telegram="native"),
            self.pack("telegram:masks", "Antifaces", "masks", 2, telegram="native"),
            self.pack("local:signs", "Señales", "user:1", 6, telegram="excluded"),
            self.pack("telegram:off", "De otra época", "loose", 3, telegram="excluded"),
        ]
        self.own_folders = [{"id": "user:1", "name": "Trabajo"}, {"id": "user:2", "name": "Para después"}]
        self.stickers = []
        for pack in self.packs:
            self.bring(pack, pack["have"])
        for i in range(3):
            self.stickers.append(self.sticker("alone", i, None, i, [["matrix"], [], ["whatsapp"]][i]))
        # The last used ones come first.
        for ago, id_ in enumerate(("cats2", "alone0", "office1", "cats5", "signs0", "waves1")):
            sticker = next(s for s in self.stickers if s["id"] == id_)
            sticker["last_used"] = NOW - ago * MINUTE
            self.stickers.remove(sticker)
            self.stickers.insert(ago, sticker)
        for id_, words in (("cats2", ["😂"]), ("office1", ["👍", "vale"]), ("cats7", ["❤️"]), ("signs1", ["❤️", "ojo"]), ("alone1", ["👋"]), ("mine0", ["😢"])):
            next(s for s in self.stickers if s["id"] == id_).update(keywords=words, favorite=id_ in ("cats2", "cats7", "mine0"))

    def sticker(self, name, i, pack, position, networks):
        return {"id": f"{name}{i}", "path": os.path.join(self.data, f"{name}{i}.webp"), "favorite": False, "last_used": 0, "pack": pack and pack["title"], "pack_id": pack and pack["id"],
                "position": position, "animated": False, "keywords": [], "networks": networks, "mirrored": [], "excluded": []}

    def bring(self, pack, many):
        """The first ones of a pack are here now."""
        there = {s["id"] for s in self.stickers}
        name = pack["id"].partition(":")[2]
        networks = [on["network"] for on in pack["on"] if on["state"] in ("native", "copied")]
        self.stickers += [self.sticker(name, i, pack, i, list(networks)) for i in range(many) if f"{name}{i}" not in there]
        pack["have"] = many
        for on in pack["on"]:
            if on["state"] in ("native", "copied"):
                on["count"] = many

    def more_networks(self):
        """An account with bridges and another one of a network there is."""
        up = lambda *names: [{"network": name, "connected": True, "detail": None} for name in names]
        self.accounts += [
            self.account("beeper-1", "matrix", "@lucia:beeper.com", "Lucía", features=ABLE, bridges=up("whatsapp", "telegram", "discord", "instagram", "signal")),
            self.account("whatsapp-2", "whatsapp", "+52 55 1234 5678", "Lucía (trabajo)", calls=True, features=ABLE),
        ]
        chat = lambda id_, name, kind, unread, ago, preview, network, **more: self.chat("beeper-1", id_, name, kind, unread, ago * MINUTE, preview, network=network, **more)
        self.chats += [
            self.chat("whatsapp-2", "office", "Oficina", "group", 2, 25 * MINUTE, "Irene: Está en la carpeta", pinned=True),
            chat("noor", "Noor", "direct", 1, 5, "¿Quedamos en el andén seis?", "signal", caps=[]),
            chat("readers", "Club de lectura", "group", 5, 12, "Eva: Voy por el capítulo diez", "whatsapp"),
            chat("carla", "Carla Montenegro de la Fuente", "direct", 0, 55, "Te lo mando luego", "whatsapp", last_outgoing=True, last_status="read"),
            chat("general", "general", "group", 30, 65, "bot: Compilación terminada", "discord", muted=True),
            chat("studio", "Estudio Luz", "direct", 0, 90, "Gracias, me encantan", "instagram", marked_unread=True),
            chat("loft", "Palomar", "group", 0, 130, "Han vuelto todas", "carrier-pigeon", membership="left"),
            chat("flat", "Piso antiguo", "group", 4, 9000, "Adiós a todos", "telegram", archived=True),
        ]

    def groups(self):
        """A group the user runs, one where they are one more, and those of a channel that are told."""
        def who(id_, name, role="member", detail=None, **more):
            return {"id": id_, "name": name, "avatar": None, "admin": role != "member", "me": False, "role": role, "tag": None, "detail": detail, **more}
        me = lambda role: who("me", "Lucía", role, "+34 600 000 001", me=True)
        face = os.path.join(self.data, "face.png")
        # Some of them are contacts as well.
        known = [who(f"new{i}", name, detail=f"+34 611 000 0{10 + i}") for i, name in enumerate(CONTACTS[:5])]
        others = [who(f"other{i}", name, detail=f"+34 622 000 0{10 + i}") for i, name in enumerate((
            "Pilar", "Ramón Ibarra", "Sofía", "Teo", "Úrsula Márquez de la Torre y Fernández", "Víctor", "Wanda", "Xavi", "Yolanda", "Zoe", "Amparo", "Benito", "Candela", "Darío", "Emma", "Fermín"))]
        admin = [*CAPS, "chat.delete_all", "admin.name", "admin.description", "admin.add", "admin.remove", "admin.roles"]
        self.chats += [
            self.chat("whatsapp-1", "garden", "Huerto del barrio", "group", 0, MINUTE, "Olga: ¿Quién riega mañana?", caps=admin),
            self.chat("whatsapp-1", "stairs", "Vecinos del portal 5", "group", 0, 90 * MINUTE, "Teo: El lunes viene el técnico"),
        ]
        self.people = {
            ("whatsapp-1", "garden"): {"topic": "Turnos de riego, semillas y compost.\nLos sábados a las diez, en la puerta.", "members": [
                who("olga", "Olga Ruiz", "owner", "+34 633 000 001", avatar=face), me("admin"), who("marcos", "Marcos", "admin", "+34 633 000 002"), *known, *others]},
            ("whatsapp-1", "stairs"): {"topic": "Avisos de la comunidad", "members": [who("olga", "Olga Ruiz", "admin", "+34 633 000 001", avatar=face), me("member"), known[0], *others[3:5]]},
            ("telegram-1", "news"): {"topic": "Lo que pasa en el barrio, cada mañana", "count": 1250,
                                     "members": [who("editor", "Redacción", "owner", "@redaccion"), who("teo", "Teo", "admin", "@teo"), who("me", "Lucía", me=True)]},
        }

    def lake(self):
        """Every kind of bubble, from several people in a group."""
        chat = next(c for c in self.chats if c["id"] == "lake")
        people = {"ana": "Ana", "bruno": "Bruno", "carla": "Carla Montenegro de la Fuente y Ortiz", "david": "David", "elena": "Elena"}
        self.people[("whatsapp-1", "lake")] = {"topic": "Sábado, a las ocho", "members": [
            {"id": "me", "name": "Lucía", "avatar": None, "admin": False, "me": True, "role": "member", "tag": None, "detail": None},
            *({"id": id_, "name": name, "avatar": os.path.join(self.data, f"face-{id_}.png") if id_ in ("ana", "bruno", "elena") else None, "admin": False, "me": False,
               "role": "member", "tag": None, "detail": None} for id_, name in people.items())]}
        file = lambda name: os.path.join(self.data, name)
        paper = lambda name, size, **more: {"type": "media", "kind": "file", "mime": "application/pdf", "file_name": name, "size": size, "path": file("file.bin"), **more}
        voice = {"type": "media", "kind": "voice", "mime": "audio/ogg", "path": file("voice.ogg"), "duration_ms": 3000, "waveform": WAVE}
        film = {"type": "media", "kind": "video", "mime": "video/webm", "path": file("clip.webm"), "thumbnail": file("small.jpg"), "duration_ms": 5000, "width": 480, "height": 270}
        gave = lambda emoji, count=1, mine=False, **more: {"emoji": emoji, "count": count, "mine": mine, **more}
        many = [gave("👍", 12, True), gave("❤️", 5), gave("😂", 3), gave("😮"), gave("🎉", 2), gave("🙏"), gave("🔥", 4), gave("👏")]
        # {who, minutes since the one before, id, content, more}
        rows = [
            ("ana", 0, "l1", "¡Hola a todos!", {}),
            ("ana", 1, "l2", "He mirado el tiempo: sol por la mañana & algo de viento por la tarde, <b>así que mejor salir pronto</b>.", {}),
            ("ana", 1, "l3", "El sitio es este: https://example.org/lago?dia=sábado&hora=8 (con <i>aparcamiento</i>), y el plano está en http://example.org/plano.", {}),
            ("bruno", 1, "l4", "Yo llevo la nevera", {"reactions": [gave("👍", 2), gave("❤️", 1, True)]}),
            ("carla", 1, "l5", self.view(0), {}),
            ("carla", 1, "l6", self.view(1, caption="Y esta es la bajada, con mucha piedra suelta. Hay otra en https://example.org/solo"), {"reactions": many}),
            (None, 1, "l7", "¡Qué bonito! ¿Es difícil?", {"reply_to": "l5", "status": "read"}),
            (None, 1, "l8", "Lo digo por los niños, que se cansan enseguida y luego hay que llevarlos en brazos.", {"status": "read", "reactions": [gave("😂", 2)]}),
            ("david", 1, "l9", voice, {}),
            ("elena", 1, "l10", "Nada difícil, lo hice el año pasado con los míos.", {"reply_to": "l8"}),
            ("elena", 1, "l11", "Mirad esto: https://example.org/sendero", {}),
            ("bruno", 7, "l12", "Yo también lo hice", {"reply_to": "older", "reply": {"sender_name": "Elena", "text": "¿Quién conoce el sendero de la orilla? Dicen que está cortado desde las lluvias de la primavera."}}),
            ("bruno", 1, "l13", film, {"reactions": [gave("emoji:5368324170671202286", 3, picture=file("sticker4.webp")), gave("emoji:1"), gave("¡Muy bien hecho, de verdad!")]}),
            (None, 1, "l14", paper("Lista de la compra.pdf", 31_000), {"status": "delivered"}),
            ("ana", 1, "l15", paper("Mapa.pdf", 2_300_000, caption="El mapa, por si no hay cobertura"), {}),
            (None, 1, "l16", {"type": "media", "kind": "sticker", "mime": "image/webp", "path": file("sticker2.webp"), "width": 160, "height": 160}, {"status": "delivered"}),
            ("david", 1, "l17", {"type": "notice", "body": "David cambió la foto del grupo"}, {}),
        ]
        albums = [
            ("elena", "views", [(self.view(4, caption="La orilla"), {}), (self.view(5), {"reactions": [gave("❤️", 1, True)]}), (self.view(6), {})]),
            ("elena", "papers", [(paper("Horarios.pdf", 214_000, caption="Los del autobús de ida"), {}), (paper("Reserva.pdf", 96_000), {}),
                                 (paper("Normas del refugio.pdf", 48_000, caption="Leedlas, están en https://example.org/normas"), {"reactions": [gave("👍")]})]),
            (None, "both", [(self.view(2), {"status": "read"}), (paper("Presupuesto.pdf", 12_000), {"status": "read"})]),
        ]
        out, at = [], chat["last_ts"] - 26 * MINUTE
        for who, wait, id_, content, more in rows:
            at += wait * MINUTE
            out.append(self.message(chat, id_, content, at, mine=who is None, who=people.get(who, "Lucía"), **{"sender": who or "me", **more}))
        for who, album, parts in albums:
            at += MINUTE
            out += [self.message(chat, f"{album}-{i + 1}", content, at, mine=who is None, who=people.get(who, "Lucía"), album=album, order=i, **{"sender": who or "me", **more})
                    for i, (content, more) in enumerate(parts)]
        out.append(self.message(chat, "l18", "¿A qué hora salimos?", chat["last_ts"], who="Ana", sender="ana", reply_to="views-2"))
        return out

    def refuge(self):
        """All of a channel comes from the same one."""
        chat = next(c for c in self.chats if c["id"] == "refuge")
        return [self.message(chat, f"r{i}", body, chat["last_ts"] - (2 - i) * MINUTE, reactions=[{"emoji": "👍", "count": 40 + i, "mine": False}]) for i, body in enumerate((
            "Este fin de semana hay cena para todos.", "La fuente vuelve a tener agua.", "Abierto todo el puente. Más en https://example.org/lago"))]

    def dinner(self):
        """Some in a row from each of three, on several days."""
        chat = next(c for c in self.chats if c["id"] == "dinner")
        people = {"ana": "Ana", "bruno": "Bruno"}
        self.people[("whatsapp-1", "dinner")] = {"topic": "", "members": [
            {"id": "me", "name": "Lucía", "avatar": None, "admin": False, "me": True, "role": "member", "tag": None, "detail": None},
            *({"id": id_, "name": name, "avatar": os.path.join(self.data, f"face-{id_}.png"), "admin": False, "me": False, "role": "member", "tag": None, "detail": None}
              for id_, name in people.items())]}
        voice = {"type": "media", "kind": "voice", "mime": "audio/ogg", "path": os.path.join(self.data, "voice.ogg"), "duration_ms": 3000, "waveform": WAVE}
        sticker = {"type": "media", "kind": "sticker", "mime": "image/webp", "path": os.path.join(self.data, "sticker2.webp"), "width": 160, "height": 160}
        read, there, sent = {"status": "read"}, {"status": "delivered"}, {"status": "sent"}
        # {days ago, those of the day: {who, content, more}}
        days = [
            (400, [("ana", "El año que viene repetimos", {}), ("ana", "Pero con menos postre", {}), (None, "Hecho", read)]),
            (9, [("bruno", "¿Hacemos la cena de siempre?", {}), ("bruno", "En mi casa cabemos todos", {}), ("bruno", self.view(0), {}), ("ana", "¡Sí!", {})]),
            (3, [(None, "Yo llevo la ensalada", read), (None, "Y el pan, que hay una panadería buena al lado del trabajo y salgo pronto", {**read, "edited": True}), (None, "¿Falta algo?", read), ("bruno", "Hielo", {})]),
            (1, [("ana", "He invitado a Elena", {}), ("ana", "Viene con su hermano", {"reactions": [{"emoji": "🎉", "count": 2, "mine": True}]}), ("bruno", voice, {}), (None, voice, {**read, "played": True}), (None, "Perfecto, así somos seis", read),
                 ("bruno", sticker, {"reactions": [{"emoji": "😂", "count": 2, "mine": False}, {"emoji": "❤️", "count": 1, "mine": True}]}),
                 (None, sticker, {"status": "failed", "error": "Connection lost", "send": {"phase": "failed", "attempts": 3, "code": "network", "retry": True}}),
                 (None, sticker, {"status": "pending", "send": {"phase": "waiting", "attempts": 1, "code": "offline", "retry": True}})]),
            (0, [("ana", "Buenos días", {}), ("ana", "Al final salgo a las ocho, así que llego un poco más tarde de lo que os dije ayer", {"edited": True}), ("ana", "Empezad sin mí", {}),
                 ("bruno", "Vale", {}), ("bruno", "Hay sitio para aparcar detrás de la casa, junto a la fuente", {}),
                 (None, "Voy andando", read), (None, "Desde el trabajo son diez minutos", read), (None, "Llevo también una tarta", there), ("bruno", "¡Qué bien!", {}),
                 (None, sticker, there), (None, "Salgo ya", {"status": "failed"}), (None, "¿Abrís vosotros?", sent), ("ana", "שלום לכולם", {}), ("ana", "¿A las nueve?", {})]),
        ]
        out = []
        for ago, rows in days:
            # At noon, and today in the half an hour that ends now, or in what
            # there is of the day.
            now = time.localtime(NOW / 1000)
            day = lambda hour: int(time.mktime((now.tm_year, now.tm_mon, now.tm_mday - ago, hour, 0, 0, 0, 0, -1)) * 1000)
            start, end = (day(12), day(12) + (len(rows) - 1) * MINUTE) if ago else (max(day(0), NOW - 25 * MINUTE), chat["last_ts"])
            for i, (who, content, more) in enumerate(rows):
                at = start + max(0, end - start) * i // (len(rows) - 1)
                out.append(self.message(chat, f"d{ago}-{i + 1}", content, at, mine=who is None, who=people.get(who, "Lucía"), **{"sender": who or "me", **more}))
        return out

    def garden(self):
        """Messages with links, and some that only seem to have one."""
        chat = next(c for c in self.chats if c["id"] == "garden")
        olga, marcos = {"who": "Olga", "sender": "olga"}, {"who": "Marcos", "sender": "marcos"}
        long = "https://example.org/huerto/planos/2026/primavera/bancales-del-fondo-con-el-riego-por-goteo-y-las-medidas-de-cada-uno.pdf"
        rows = [
            ("El plano de los bancales: " + long, olga),
            ("Las semillas son de aquí (https://example.org/semillas). ¿Las pedimos? Quedan pocas de tomate rosa y de calabacín, y las de judía llegan la semana que viene.", marcos),
            ("Sí, las pido yo", {"mine": True, "status": "read"}),
            ({"type": "media", "kind": "image", "mime": "image/jpeg", "path": os.path.join(self.data, "photo.jpg"), "width": 640, "height": 420, "caption": "Así quedó. Más en http://example.org/fotos"}, olga),
            ("https://example.org/turnos https://example.org/compost", {"mine": True, "status": "read"}),
            ("Sin la s, con http a secas, no entra", marcos),
            ("¿Quién riega mañana?", olga),
        ]
        return [self.message(chat, f"g{i}", content, chat["last_ts"] - (len(rows) - 1 - i) * 7 * MINUTE, **more) for i, (content, more) in enumerate(rows)]

    def store_some(self):
        """A document in every chat, that takes no room on the disk."""
        os.makedirs(self.cache, exist_ok=True)
        for i, chat in enumerate(self.chats):
            path = os.path.join(self.cache, f"stored-{i}.pdf")
            with open(path, "wb") as f:
                f.truncate((len(self.chats) - i) * 4_100)
            content = {"type": "media", "kind": "file", "mime": "application/pdf", "path": path, "size": os.path.getsize(path), "file_name": f"Acta {i + 1}.pdf"}
            self.messages[(chat["account"], chat["id"])].insert(0, self.message(chat, "stored", content, chat["last_ts"] - 20 * DAY))

    @staticmethod
    def account(id_, protocol, label, name, **more):
        return {"id": id_, "protocol": protocol, "label": label, "display_name": name, "state": {"state": "online"},
                "needs_verification": False, "calls": False, "caps": CAPS, **more}

    @staticmethod
    def chat(account, id_, name, kind, unread, ago, preview, **more):
        return {"account": account, "id": id_, "name": name, "avatar": None, "kind": kind, "unread": unread, "muted": False, "pinned": False,
                "archived": False, "last_ts": NOW - ago, "preview": preview, "network": None, "membership": "member", **more}

    @staticmethod
    def message(chat, id_, content, ts, mine=False, who=None, **more):
        if isinstance(content, str):
            content = {"type": "text", "body": content}
        return {"account": chat["account"], "chat": chat["id"], "id": id_, "sender": who or chat["id"], "sender_name": who or chat["name"],
                "outgoing": mine, "ts": ts, "content": content, "reply_to": None, "reactions": [], "status": "sent", "edited": False, "played": False, "error": None, **more}

    def showcase(self):
        chat = self.chats[0]
        media = lambda kind, **more: {"type": "media", "kind": kind, "mime": "", **more}
        file = lambda name: os.path.join(self.data, name)
        t = NOW - 5 * DAY
        # Eight of them share a time, and the first page ends among them.
        out = [self.message(chat, f"old{i}", f"Mensaje antiguo número {i + 1}", t + (60 if 60 <= i < 68 else i) * MINUTE, mine=i % 3 == 0, who="Marcos", status="read")
               for i in range(90)]
        t = NOW - DAY
        out += [
            self.message(chat, "n1", {"type": "notice", "body": "Marcos añadió a Nuria"}, t),
            self.message(chat, "m1", "¿Quién se apunta a la ruta del sábado? Son unos 14 km, con parada para comer junto al río y vuelta antes de que anochezca.", t + MINUTE,
                         who="Marcos", reactions=[{"emoji": "👍", "count": 4, "mine": True}, {"emoji": "❤️", "count": 1, "mine": False}]),
            self.message(chat, "m2", "¡Yo!", t + 2 * MINUTE, mine=True, status="read", reply_to="m1"),
            self.message(chat, "m3", media("image", path=file("photo.jpg"), width=640, height=420, caption="Así estaba el mes pasado"), t + 3 * MINUTE, who="Nuria",
                         # The second is a picture of its network, under a name.
                         reactions=[{"emoji": "😮", "count": 1, "mine": False}, {"emoji": "emoji:5368324170671202286", "count": 3, "mine": False}]),
            self.message(chat, "m4", media("voice", path=file("voice.ogg"), duration_ms=3000, waveform=WAVE), t + 4 * MINUTE, who="Marcos"),
            self.message(chat, "m5", media("voice", path=file("voice.ogg"), duration_ms=3000, waveform=WAVE), t + 5 * MINUTE, mine=True, status="delivered"),
            self.message(chat, "m6", {"type": "deleted"}, t + 6 * MINUTE, who="Nuria"),
            self.message(chat, "m7", {"type": "call", "video": False, "missed": True, "duration_ms": None}, t + 7 * MINUTE, who="Marcos"),
            self.message(chat, "m8", media("video", size=7_400_000, file_name="ruta.mp4"), t + 8 * MINUTE, who="Marcos"),
            self.message(chat, "m9", media("file", path=file("photo.jpg"), size=48_000, file_name="Itinerario del sábado con mapas.pdf"), NOW - 9 * MINUTE, mine=True, status="sent"),
            self.message(chat, "m10", media("sticker", path=file("moving.webp"), width=160, height=160), NOW - 8 * MINUTE, who="Nuria"),
            self.message(chat, "m11", "Yo llevo la comida, y el café", NOW - 7 * MINUTE, mine=True, status="delivered", edited=True),
            self.message(chat, "m12", "Esto no salió", NOW - 6 * MINUTE, mine=True, status="failed"),
            self.message(chat, "m13", "¿Salimos el sábado?", NOW - 2 * MINUTE, who="Marcos", reply_to="m3"),
        ]
        return out

    def files(self):
        """Every kind of file in every state."""
        chat = next(c for c in self.chats if c["id"] == "files")
        own = self.cache
        os.makedirs(own, exist_ok=True)
        small = os.path.join(self.data, "small.jpg")
        # What each is a copy of, by message.
        self.sources = {}
        kinds = {
            "image": ("tall.jpg", {"mime": "image/jpeg", "width": 1200, "height": 1800, "size": 480_000}),
            "video": ("clip.webm", {"mime": "video/webm", "width": 480, "height": 270, "thumbnail": small, "size": 7_400_000, "duration_ms": 5000}),
            "voice": ("voice.ogg", {"mime": "audio/ogg; codecs=opus", "duration_ms": 3000, "waveform": WAVE, "size": 18_400}),
            "audio": ("voice.ogg", {"mime": "audio/ogg", "duration_ms": 3000, "file_name": "Canción de la abuela con guitarra.ogg", "size": 3_200_000}),
            "file": ("file.bin", {"mime": "application/pdf", "file_name": "Informe.pdf", "size": 1_249_000}),
            "sticker": ("sticker3.webp", {"mime": "image/webp", "width": 160, "height": 160}),
        }
        states = [("file", "failed"), ("file", "gone"), ("file", "waiting"), ("file", "running"), ("file", "remote"), ("file", "here"),
                  ("sticker", "failed"), ("sticker", "waiting"), ("audio", "remote"), ("audio", "here"),
                  ("voice", "remote"), ("voice", "running"), ("voice", "failed"), ("voice", "gone"), ("voice", "here"),
                  ("video", "gone"), ("video", "failed"), ("video", "running"), ("video", "damaged"), ("video", "odd"), ("video", "remote"), ("video", "here"),
                  ("image", "gone"), ("image", "failed"), ("image", "waiting"), ("image", "running"), ("image", "remote"), ("image", "here")]
        out = []
        start = chat["last_ts"] - len(states) * MINUTE
        for i, (kind, state) in enumerate(states):
            source, content = kinds[kind]
            id_ = f"{kind}-{state}"
            content = {"type": "media", "kind": kind, "state": state if state in ("failed", "gone") else "remote", **content}
            if state in ("odd", "damaged"):
                source = state + ".webm"
            self.sources[id_] = source
            if state in ("here", "odd", "damaged"):
                content["path"] = os.path.join(own, id_ + os.path.splitext(source)[1])
                shutil.copy(os.path.join(self.data, source), content["path"])
            if kind == "image" and state in ("remote", "running"):
                content["thumbnail"] = small
            if id_ == "image-here":
                content["caption"] = "Las cuentas del año, línea por línea"
            if id_ == "video-gone":
                del content["thumbnail"]
            if state in ("waiting", "running") and not OLDER:
                self.transfers[(chat["account"], chat["id"], id_)] = self.transfer(chat, id_, state, 562_050 if state == "running" else 0, 1_249_000)
            # The first and the last ones are on two sides.
            out.append(self.message(chat, id_, content, start + i * MINUTE, mine=i % 5 == 4, status="read"))
        return out

    def voices(self):
        """Voice messages and sounds in every state, from both sides."""
        chat = next(c for c in self.chats if c["id"] == "voices")
        own = self.cache
        voice = {"mime": "audio/ogg; codecs=opus", "duration_ms": 3000, "waveform": WAVE, "size": 18_400}
        plain = {"mime": "audio/ogg; codecs=opus", "duration_ms": 3000, "size": 18_400}
        song = {"mime": "audio/ogg", "duration_ms": 3000, "file_name": "Canción de la abuela con guitarra y palmas.ogg", "size": 3_200_000}
        rows = [(kind, state, mine, content, {}) for kind, states, content in (
                    ("voice", ("here", "remote", "waiting", "running", "failed", "gone", "damaged"), voice),
                    ("audio", ("here", "remote", "failed"), song))
                for state in states for mine in (False, True)]
        rows += [
            ("heard", "here", False, voice, {"played": True}),
            ("heard", "here", True, voice, {"played": True}),
            ("plain", "here", False, plain, {"reactions": [{"emoji": "❤️", "count": 1, "mine": True}]}),
            ("plain", "remote", True, plain, {}),
            # Nobody says how long it is.
            ("short", "remote", False, {"mime": "audio/ogg", "size": 18_400}, {}),
            ("unsent", "here", True, voice, {"status": "failed", "error": "This audio is not Ogg/Opus and no converter is installed (ffmpeg or gstreamer1.0-tools)"}),
            ("q1", "here", False, voice, {}),
            ("q2", "gone", False, voice, {}),
            ("q3", "remote", False, voice, {}),
            ("q4", "here", True, voice, {}),
        ]
        out = []
        start = chat["last_ts"] - len(rows) * MINUTE
        for i, (name, state, mine, content, more) in enumerate(rows):
            id_ = f"{name}-{state}-{'own' if mine else 'theirs'}"
            content = {"type": "media", "kind": "audio" if name == "audio" else "voice", "state": state if state in ("failed", "gone") else "remote", **content}
            self.sources[id_] = "damaged.ogg" if state == "damaged" else "voice.ogg"
            if state in ("here", "damaged"):
                content["path"] = os.path.join(own, id_ + ".ogg")
                shutil.copy(os.path.join(self.data, self.sources[id_]), content["path"])
            if state in ("waiting", "running") and not OLDER:
                self.transfers[(chat["account"], chat["id"], id_)] = self.transfer(chat, id_, state, 8_280 if state == "running" else 0, 18_400)
            out.append(self.message(chat, id_, content, start + i * MINUTE, mine=mine, **{"status": "read" if mine else "sent", **more}))
        return out

    def wide(self):
        """What could make a bubble wider than the screen."""
        chat = next(c for c in self.chats if c["id"] == "wide")
        media = lambda kind, **more: {"type": "media", "kind": kind, "mime": "", **more}
        file = lambda name: os.path.join(self.data, name)
        who = chat["name"]
        address = "https://github.com/organicmaps/organicmaps/blob/master/data/copyright/of/every/map/that/is/shown/DATA_LICENSE.txt"
        name = "KernelDSP-1.19.0-Experimental-aarch64-unknown-linux-gnu-release-with-debug-info.apk"
        reactions = [{"emoji": e, "count": 11 * (i + 1), "mine": i == 2} for i, e in enumerate("👍❤️😂😮😢🙏🔥🎉👏🤔😡💯".replace("\ufe0f", ""))]
        contents = [
            ({"type": "notice", "body": f"{who} cambió el nombre del grupo a {who} y su descripción a {address}"}, {}),
            ({"type": "text", "body": f"Los datos están en {address}"}, {}),
            ({"type": "text", "body": "W" * 90}, {"reactions": reactions}),
            ({"type": "text", "body": "Sí"}, {"reactions": reactions + [{"emoji": "una reacción escrita con muchas letras", "count": 3, "mine": False}], "mine": True, "status": "failed", "edited": True}),
            ({"type": "text", "body": "¿Este?"}, {"reply_to": "w1"}),
            (media("file", size=24_900_000, file_name=name), {}),
            (media("file", path=file("file.bin"), size=24_900_000, file_name=name), {"mine": True, "status": "read", "reply_to": "w5", "reactions": reactions[:3]}),
            (media("audio", path=file("voice.ogg"), duration_ms=3_723_000, file_name=name), {"reply_to": "w5"}),
            (media("voice", duration_ms=3_723_000, waveform=WAVE, size=9_000_000, state="failed"), {}),
            (media("image", path=file("photo.jpg"), width=640, height=420, caption=address), {"reactions": reactions}),
            (media("image", path=file("photo.jpg"), width=640, height=420), {"mine": True, "status": "failed", "edited": True}),
            (media("video", width=2000, height=300, size=7_400_000, duration_ms=3_723_000, state="gone"), {"reply_to": "w6"}),
            (media("sticker", path=file("moving.webp"), width=160, height=160), {"reply_to": "w5"}),
            ({"type": "call", "video": True, "missed": False, "duration_ms": 3_723_000}, {}),
        ]
        start = chat["last_ts"] - len(contents) * MINUTE
        return [self.message(chat, f"w{i}", content, start + i * MINUTE, who=who, **more) for i, (content, more) in enumerate(contents)]

    def view(self, i, state="here", quality=None, **more):
        """One of the photos, by its number."""
        width, height = [(900, 600), (600, 900), (800, 800), (1200, 500), (900, 600), (600, 800), (900, 600), (900, 600)][i % 8]
        content = {"type": "media", "kind": "image", "mime": "image/jpeg", "width": width, "height": height, "size": 1_249_000,
                   "state": state if state in ("failed", "gone") else "remote", **more}
        if quality:
            content["quality"] = quality
        if state == "here":
            content["path"] = os.path.join(self.data, f"view{i % 8}.jpg")
        else:
            content["thumbnail"] = os.path.join(self.data, f"view{i % 8}-small.jpg")
        return content

    def photos(self):
        """Photos of every quality, and what was sent together."""
        chat = next(c for c in self.chats if c["id"] == "photos")
        paper = lambda name, size, here, **more: {"type": "media", "kind": "file", "mime": "application/pdf", "file_name": name, "size": size, "state": "remote",
                                                  **({"path": os.path.join(self.data, "file.bin")} if here else {}), **more}
        film = {"type": "media", "kind": "video", "mime": "video/webm", "path": os.path.join(self.data, "clip.webm"), "duration_ms": 5000, "width": 480, "height": 270}
        love = [{"emoji": "❤️", "count": 1, "mine": False}]
        groups = [
            (None, "Olga", [("said", "¡Ya tengo las fotos!", {})]),
            (None, "Olga", [("plain", self.view(0, quality="standard"), {})]),
            (None, None, [("own-hd", self.view(3, quality="hd", caption="La cresta, en alta calidad"), {"status": "read"})]),
            (None, "Olga", [("far-hd", self.view(4, "remote", "hd"), {})]),
            ("two", "Olga", [("two-1", self.view(0, caption="La subida al refugio"), {}), ("two-2", self.view(4), {"reactions": love})]),
            (None, "Marcos", [("between", "¡Qué día!", {})]),
            ("three", None, [("three-1", self.view(1), {"status": "read"}), ("three-2", film, {"status": "read"}), ("three-3", self.view(6, quality="hd"), {"status": "delivered"})]),
            ("four", "Olga", [("four-1", self.view(4), {"reactions": love}), ("four-2", self.view(1, "remote"), {}), ("four-3", self.view(6, "running"), {}),
                              ("four-4", self.view(3, "failed", caption="Y esta la hizo Marcos"), {"reactions": [{"emoji": "❤️", "count": 1, "mine": True}]})]),
            ("five", None, [(f"five-{i + 1}", self.view(i), {"status": "read"}) for i in range(4)]
             + [("local-five", self.view(4), {"status": "failed", "error": "Connection lost", "send": {"phase": "failed", "attempts": 3, "code": "network", "retry": True}})]),
            ("papers", "Olga", [("paper-1", paper("Horarios del autobús.pdf", 214_000, True, caption="Todo lo de la reserva"), {}),
                                ("paper-2", paper("Reserva.pdf", 96_000, False), {}),
                                ("paper-3", paper("Mapa de la zona con todos los senderos señalizados.pdf", 24_900_000, False), {})]),
            ("both", None, [("both-1", self.view(5), {"status": "delivered"}), ("both-2", self.view(2), {"status": "delivered"}),
                            ("both-3", paper("Lista.pdf", 31_000, True), {"status": "delivered"})]),
            ("eight", "Olga", [(f"eight-{i + 1}", self.view(i), {}) for i in range(8)]),
            (None, None, [("thanks", "Gracias, me las guardo todas", {"status": "read"})]),
        ]
        out = []
        start = chat["last_ts"] - len(groups) * MINUTE
        for i, (album, who, parts) in enumerate(groups):
            for order, (id_, content, more) in enumerate(parts):
                # Those of an album have one time, and are told apart by their order.
                out.append(self.message(chat, id_, content, start + i * MINUTE, mine=who is None, who=who or "Lucía", order=order, **({"album": album} if album else {}), **more))
                if id_ == "four-3" and not OLDER:
                    self.transfers[(chat["account"], chat["id"], id_)] = self.transfer(chat, id_, "running", 562_050, 1_249_000)
        return out

    def comes(self, body, id_, content, **more):
        """Somebody sends something."""
        with self.lock:
            chat = self.find_chat({**body, "chat": self.moved.get(body["chat"], body["chat"])})
            message = self.message(chat, id_, content, more.pop("ts", int(time.time() * 1000)), who="Olga", **more)
            messages = self.messages[(chat["account"], chat["id"])]
            messages[:] = [m for m in messages if m["id"] != id_] + [message]
            messages.sort(key=lambda m: (m["ts"], m.get("order", 0)))
            self.emit("messages", account=chat["account"], chat=chat["id"], messages=[message])

    def sends_photos(self, body, many):
        self.album = {"ts": int(time.time() * 1000) + 500, "many": many, "id": f"new{self.locals}"}
        for i in range(many):
            self.later(0.5 * (i + 1), self.sends_part, body, i)

    def sends_part(self, body, i):
        self.comes(body, f"{self.album['id']}-{i + 1}", self.view(i, **({} if i else {"caption": "Las últimas"})), ts=self.album["ts"], order=i, album=self.album["id"])

    def sends_quick(self, body):
        """A sticker of 512 by 512 with a new picture every 16 ms."""
        from PIL import Image, ImageDraw

        path = os.path.join(self.data, "quick.webp")
        if not os.path.exists(path):
            frames = []
            for i in range(48):
                image = Image.new("RGBA", (512, 512), (0, 0, 0, 0))
                x, y = (256 + 130 * turn(2 * math.pi * i / 48) for turn in (math.cos, math.sin))
                ImageDraw.Draw(image).ellipse((x - 110, y - 110, x + 110, y + 110), fill=(250, 5 * i, 90, 255))
                frames.append(image)
            frames[0].save(path, save_all=True, append_images=frames[1:], duration=16, loop=0, method=0)
        self.comes(body, "quick", {"type": "media", "kind": "sticker", "mime": "image/webp", "path": path, "width": 512, "height": 512})

    def renames(self, body, name):
        """The chat goes on under another id, which is told in every way there is."""
        with self.lock:
            self.files_wait = False
            chat = self.find_chat(body)
            account, old = chat["account"], chat["id"]
            chat.update(id=old + "+", name=name)
            self.moved[old] = chat["id"]
            messages = self.messages[(account, chat["id"])] = self.messages.pop((account, old))
            for message in messages:
                message["chat"] = chat["id"]
            # What came in ends; whoever looks at it there asks for it again.
            for key in [key for key, transfer in self.transfers.items() if key[:2] == (account, old) and not transfer["upload"]]:
                self.report(key, "cancelled")
                self.answer_waiting(key, "Cancelled")
            self.emit("chat_renamed", account=account, old=old, chat=dict(chat))
            self.emit("chat", chat={**chat, "replaces": old})
            self.emit("chat_removed", account=account, chat=old)

    def unsent(self):
        """What did not leave, and why."""
        chat = next(c for c in self.chats if c["id"] == "unsent")
        file = lambda name: os.path.join(self.data, name)
        failed = lambda code, retry=True: {"status": "failed", "send": {"phase": "failed", "attempts": 3, "code": code, "retry": retry}}
        waits = lambda **more: {"status": "pending", "send": {"phase": "waiting", "attempts": 1, "retry": True, **more}}
        voice = {"type": "media", "kind": "voice", "mime": "audio/ogg; codecs=opus", "path": file("voice.ogg"), "duration_ms": 3000, "waveform": WAVE}
        photo = {"type": "media", "kind": "image", "mime": "image/jpeg", "path": file("photo.jpg"), "width": 640, "height": 420}
        rows = [
            ("in", "¿Me lo mandas hoy?", False, {}),
            ("local-1", "Esto no salió", True, {**failed("network"), "error": "Connection lost"}),
            ("local-2", voice, True, {**failed("voice_format"), "error": "This audio is not Ogg/Opus and no converter is installed (ffmpeg or gstreamer1.0-tools)"}),
            ("local-3", "Ya no estás en el grupo", True, {**failed("forbidden", False), "error": "you are no longer in this chat"}),
            ("local-4", photo, True, {**failed("network"), "error": "Connection lost"}),
            ("local-5", "En cuanto haya red", True, waits(code="offline", at=NOW + MINUTE)),
            ("local-6", "Un poco más tarde", True, waits(code="slow_mode", at=NOW + 9 * MINUTE)),
            ("local-7", "Mucho más tarde", True, waits(code="network", at=NOW + 5 * 60 * MINUTE)),
        ]
        start = chat["last_ts"] - len(rows) * MINUTE
        return [self.message(chat, id_, content, start + i * MINUTE, mine=mine, **more) for i, (id_, content, mine, more) in enumerate(rows)]

    # Files.

    @staticmethod
    def transfer(chat, id_, state, done=0, total=None, error=None):
        return {"account": chat["account"], "chat": chat["id"], "message": id_, "upload": False, "state": state, "done": done, "total": total, "error": error}

    def report(self, key, state, done=0, total=None, error=None):
        transfer = self.transfer({"account": key[0], "id": key[1]}, key[2], state, done, total, error)
        if state in ("waiting", "running"):
            self.transfers[key] = transfer
        else:
            self.transfers.pop(key, None)
        if not OLDER:
            self.emit("transfer", transfer=transfer)

    def begin(self, key):
        """Fetches a file in half a second, in steps."""
        with self.lock:
            if key in self.transfers:
                return
            self.report(key, "waiting")
        self.later(5 if self.files_wait else 0.15, self.go_on, key, 0)

    def go_on(self, key, step):
        with self.lock:
            # Stopped by the user.
            if key not in self.transfers:
                return
            message = self.find_message(key)
            content = message["content"]
            total = content.get("size") or 4000
            if step < 5:
                self.report(key, "running", total * step // 5, total)
                self.later(0.1, self.go_on, key, step + 1)
                return
            error = None
            if content.get("state") == "gone":
                error, state = GONE, "gone"
            elif content.get("file_name") == "Informe.pdf" and key not in self.failed:
                self.failed.add(key)
                content["state"], error, state = "failed", "Connection lost", "failed"
            else:
                state = "done"
                content["state"] = "remote"
                self.arrive(key, content)
            self.report(key, state, total if state == "done" else 0, total, error)
            self.emit("messages", account=key[0], chat=key[1], messages=[message])
            self.answer_waiting(key, error)

    def arrive(self, key, content):
        """The file is where the message always said, or among the others."""
        source = getattr(self, "sources", {}).get(key[2], "photo.jpg")
        path = content.get("path") or os.path.join(self.cache, key[2] + os.path.splitext(source)[1])
        os.makedirs(os.path.dirname(path), exist_ok=True)
        shutil.copy(os.path.join(self.data, source), path)
        content["path"] = path

    def answer_waiting(self, key, error):
        for client, id_ in self.waiting.pop(key, []):
            self.write(client, {"t": "res", "id": id_, "body": {"reply": "error", "message": error} if error else {"reply": "ok"}})

    def find_message(self, key):
        return next(m for m in self.messages[(key[0], key[1])] if m["id"] == key[2])

    @staticmethod
    def key_of(body):
        return body["account"], body["chat"], body["message"]

    def on_fetch_media(self, body):
        """Answered once the file is there, or will not come."""
        key = self.key_of(body)
        content = self.find_message(key)["content"]
        if os.path.exists(content.get("path") or ""):
            return None
        self.waiting.setdefault(key, []).append((self.replying.client, self.replying.id))
        self.begin(key)
        return LATER

    def on_drop_media(self, body):
        content = self.find_message(self.key_of(body))["content"]
        path = content.get("path") or ""
        if not os.path.exists(path):
            return
        freed = os.path.getsize(path)
        if os.path.dirname(path) != self.data:
            os.unlink(path)
        content.pop("path")
        content["state"] = "remote"
        self.later(0.05, self.emit, "media_removed", freed=freed, files=1)

    def on_set_chat_keep_media(self, body):
        chat = self.find_chat(body)
        chat["keep_media"] = body["keep"]
        self.later(0.05, self.emit, "chat", chat=dict(chat))

    def on_cancel_transfer(self, body):
        key = self.key_of(body)
        with self.lock:
            if key in self.transfers and self.transfers[key]["upload"]:
                self.report(key, "cancelled")
                # It stays as one that was not sent, and can be tried again.
                message = self.find_message(key)
                message.update(status="failed", error="Cancelled", send={"phase": "failed", "attempts": message["send"]["attempts"], "code": "other", "retry": True})
                self.emit("messages", account=key[0], chat=key[1], messages=[message])
            elif key in self.transfers:
                self.report(key, "cancelled")
                self.answer_waiting(key, "Cancelled")

    def on_list_transfers(self, _):
        return {"reply": "transfers", "transfers": list(self.transfers.values())}

    def on_mark_played(self, body):
        message = self.find_message(self.key_of(body))
        if not message["played"]:
            message["played"] = True
            self.later(0.05, self.emit, "messages", account=body["account"], chat=body["chat"], messages=[message])

    def downloaded(self, classes=None, before=None):
        """The files that came, by chat, with what they are."""
        for (account, chat), messages in self.messages.items():
            for message in messages:
                content = message["content"]
                path = content.get("path") or ""
                # What was drawn at the start is not in a cache.
                if content["type"] == "media" and os.path.exists(path) and os.path.dirname(path) != self.data and (classes is None or CLASSES[content["kind"]] in classes) \
                        and (before is None or message["ts"] < before):
                    yield (account, chat), path, CLASSES[content["kind"]]

    def usage(self):
        items = {name: {"class": name, "bytes": 0, "files": 0, "clearable": True} for name in dict.fromkeys(CLASSES.values())}
        chats = {}
        for key, path, name in self.downloaded():
            chat = chats.setdefault(key, {"account": key[0], "chat": key[1], "bytes": 0, "files": 0})
            for one in (items[name], chat):
                one["bytes"] += os.path.getsize(path)
                one["files"] += 1
        kept = [{"class": name, "bytes": size, "files": files, "clearable": False} for name, size, files in
                (("previews", 1_310_000, 24), ("library", 214_000, len(self.stickers)), ("history", 102_816, 3))]
        return {"items": [*items.values(), *kept], "free": 48_000_000_000, "chats": sorted(chats.values(), key=lambda chat: -chat["bytes"])}

    def on_storage_usage(self, _):
        return {"reply": "storage", "usage": self.usage(), "freed": 0}

    def on_clear_storage(self, body):
        days = body.get("older_than_days", 0)
        old = int(time.time() * 1000) - days * DAY if days else None
        files = [(key, path) for key, path, _ in self.downloaded(body["classes"], old) if body.get("account") in (None, key[0])]
        freed = sum(os.path.getsize(path) for _, path in files)
        for _, path in files:
            os.unlink(path)
        if files:
            self.emit("media_removed", freed=freed, files=len(files))
        return {"reply": "storage", "usage": self.usage(), "freed": freed}

    def on_quit(self, _):
        def leave():
            os.unlink(self.path)
            os._exit(0)

        self.later(0.1, leave)

    # Settings.

    def settings_now(self):
        return {"settings": self.settings, "status": self.status}

    def on_get_settings(self, _):
        return self.takes(SLOW + 0.5 if SLOW else 0, {"reply": "settings", **self.settings_now()})

    def on_set_settings(self, body):
        def merge(into, changes, path=()):
            for name, value in changes.items():
                if isinstance(value, dict):
                    merge(into.setdefault(name, {}), value, (*path, name))
                elif value is None:
                    into.pop(name, None)
                elif ".".join((*path, name)) == "storage.max_mb" or (name in into and type(into[name]) is not type(value)):
                    raise ValueError(name)
                else:
                    into[name] = value

        changed = json.loads(json.dumps(self.settings))
        try:
            merge(changed, body["changes"])
        except ValueError:
            return {"reply": "error", "message": "Could not save the settings"}
        before, self.settings = self.settings["accounts"]["connect"], changed
        self.emit("settings", **self.settings_now())
        for account in self.accounts:
            connects = changed["accounts"]["connect"].get(account["id"], True)
            if connects != before.get(account["id"], True):
                self.connects(account, "connecting" if connects else "offline")
        return {"reply": "settings", **self.settings_now()}

    def connects(self, account, state):
        account["state"] = {"state": state}
        self.later(0.05, self.emit, "account", account=dict(account))
        if state == "connecting":
            self.later(1.5, self.connected, account)

    def connected(self, account):
        # Unless it was paused meanwhile.
        if account["state"]["state"] == "connecting":
            self.connects(account, "online")

    def on_reconnect_account(self, body):
        self.connects(next(a for a in self.accounts if a["id"] == body["account"]), "connecting")

    def on_remove_account(self, body):
        self.later(1.2, self.leaves, body["account"])
        return self.takes(1.3, {"reply": "ok"})

    def leaves(self, account):
        self.accounts = [a for a in self.accounts if a["id"] != account]
        self.chats = [chat for chat in self.chats if chat["account"] != account]
        self.messages = {key: messages for key, messages in self.messages.items() if key[0] != account}
        self.emit("account_removed", account=account)

    def on_network_hint(self, body):
        self.status = {**self.status, "metered": body["metered"], "metered_source": "interface"}
        self.emit("settings", **self.settings_now())

    # Sending.

    def write(self, client, frame):
        with self.lock:
            try:
                client.sendall(json.dumps(frame).encode() + b"\n")
            except OSError:
                pass

    def emit(self, event, **body):
        # A field and a kind of event a client does not know must not matter.
        for client in list(self.clients):
            self.write(client, {"t": "ev", "body": {"event": event, "unknown_field": 1, **body}})

    def later(self, seconds, run, *args, **more):
        timer = threading.Timer(seconds, run, args, more)
        timer.daemon = True
        timer.start()

    # Requests.

    def takes(self, seconds, answer):
        """An answer that is given after a while."""
        if not seconds:
            return answer
        self.later(seconds, self.write, self.replying.client, {"t": "res", "id": self.replying.id, "body": answer})
        return LATER

    def answer(self, body):
        if OLDER and body["method"] in SINCE:
            return {"reply": "error", "message": f"bad frame: unknown variant `{body['method']}`"}
        handler = getattr(self, "on_" + body["method"], None)
        if handler is None:
            return {"reply": "ok"}
        answer = handler(body)
        return {"reply": "ok"} if answer is None else answer

    def on_hello(self, body):
        assert isinstance(body.get("understands", []), list)
        hello = {"reply": "hello", "version": self.protocol, "daemon": VERSION, "features": FEATURES}
        if OLDER:
            del hello["features"]
        return hello

    def on_list_accounts(self, _):
        self.later(0.1, self.emit, "something_new")
        return self.takes(SLOW, {"reply": "accounts", "accounts": self.accounts})

    def on_list_chats(self, _):
        chats = [dict(chat) for chat in self.chats]
        if TROUBLE:
            # Newer than the list it overtakes.
            self.chats[1].update(unread=3, preview="Marta: ¿Me lees?")
            self.emit("chat", chat=self.chats[1])
        return self.takes(SLOW, {"reply": "chats", "chats": chats})

    def on_list_calls(self, _):
        return {"reply": "calls", "calls": list(self.calls.values())}

    def on_list_stickers(self, _):
        return {"reply": "stickers", "stickers": self.stickers}

    def on_get_messages(self, body):
        every = self.messages.get((body["account"], body["chat"]), [])
        before = body.get("before")
        if before is not None and body["chat"] != "marta" and self.fails(body):
            return ASLEEP
        older = [m for m in every if before is None or m["ts"] < before]
        if body["chat"] == "pablo" and not OLDER:
            for message in older:
                content = message["content"]
                if content.get("kind") == "image" and not os.path.exists(content["path"]):
                    self.later(1, self.begin, (body["account"], body["chat"], message["id"]))
        return self.in_time({"reply": "messages", "messages": older[-body["limit"]:], "more": len(older) > body["limit"]})

    def fails(self, body):
        """Whether this is the first request of its kind in a chat, in trouble."""
        what = (body["method"], body["chat"])
        if not TROUBLE or what in self.failed:
            return False
        self.failed.add(what)
        return True

    def on_load_older(self, body):
        if body["chat"] == "marta" and self.fails(body):
            return ASLEEP
        return self.in_time({"reply": "messages", "messages": [], "more": False})

    def in_time(self, answer):
        """The answer with messages, which is late when that was asked for."""
        if self.next != "late":
            return answer
        self.next = None
        return self.takes(3, answer)

    def on_chat_details(self, body):
        chat = self.find_chat(body)
        details = {"account": chat["account"], "chat": chat["id"]}
        group = self.people.get((chat["account"], chat["id"]))
        if group:
            details.update(member_count=group.get("count", len(group["members"])), members=group["members"], topic=group["topic"])
        elif chat["kind"] != "direct":
            details["member_count"] = 3 + len(chat["name"])
        elif chat["id"] == "marta":
            details.update(online=True, address="+34 600 123 456", topic="Siempre cuesta arriba")
        elif chat["id"] == "pablo":
            details.update(online=False, last_seen=NOW - 40 * MINUTE, address="@pablo")
        return {"reply": "chat_details", "details": details}

    def on_administer(self, body):
        """Something is done to a group, as far as it is allowed."""
        chat, action, result = self.find_chat(body), body["action"], {}
        assert RIGHTS[action["do"]] in chat["caps"] and chat["membership"] == "member"
        if action.get("name") == "fail":
            return self.takes(0.6, {"reply": "error", "message": "Connection lost"})
        group = self.people[(body["account"], body["chat"])]
        known = {c["id"]: c for c in self.contacts(body["account"])}
        reason = "this chat does not allow that kind of message"
        with self.lock:
            inside = {member["id"]: member for member in group["members"]}
            if action["do"] == "describe":
                group["topic"] = action["text"]
            elif action["do"] == "remove":
                group["members"] = [member for member in group["members"] if member["id"] not in action["users"]]
            elif action["do"] == "role" and inside[action["user"]]["name"] == "Bruno":
                result["refused"] = [[action["user"], reason]]
            elif action["do"] == "role":
                changed = {**inside[action["user"]], "role": action["role"], "admin": action["role"] != "member"}
                group["members"] = [changed if member["id"] == action["user"] else member for member in group["members"]]
            elif action["do"] == "add":
                assert not inside.keys() & set(action["users"])
                asked = [known[user] for user in action["users"]]
                result = {"invite": [one for one in asked if one["name"] == "Vera"], "refused": [[one["id"], reason] for one in asked if one["name"] == "Nadie"]}
                group["members"] = group["members"] + [
                    {"id": one["id"], "name": one["name"], "avatar": one["avatar"], "admin": False, "me": False, "role": "member", "tag": None, "detail": one["detail"]}
                    for one in asked if one["name"] not in ("Vera", "Nadie")]
            self.becomes(body, after=0.6, **({"name": action["name"]} if action["do"] == "rename" else {}))
        return self.takes(0.6, {"reply": "admin", "result": result})

    def on_mark_read(self, body):
        # One that was marked by hand is no longer.
        self.becomes(body, after=0.01, unread=0, marked_unread=False)

    def find_chat(self, body):
        return next(c for c in self.chats if (c["account"], c["id"]) == (body["account"], body["chat"]))

    def becomes(self, body, after=0.05, **what):
        """A chat changes, which every interface is told of."""
        with self.lock:
            chat = self.find_chat(body)
            chat.update(what)
            self.later(after, self.emit, "chat", chat=dict(chat))

    def goes(self, body):
        """Nothing is left of a chat."""
        with self.lock:
            self.chats.remove(self.find_chat(body))
            del self.messages[(body["account"], body["chat"])]
            self.later(0.05, self.emit, "chat_removed", account=body["account"], chat=body["chat"])

    def refuses(self, body):
        """Why something of a chat cannot be done, unless it can."""
        return {"reply": "error", "message": "Connection lost"} if body["chat"] == "general" or self.fails(body) else None

    def on_set_chat_unread(self, body):
        return self.refuses(body) or self.becomes(body, marked_unread=body["unread"])

    def on_set_chat_pinned(self, body):
        return self.refuses(body) or self.becomes(body, pinned=body["pinned"])

    def on_set_chat_archived(self, body):
        return self.refuses(body) or self.becomes(body, archived=body["archived"])

    def on_set_chat_muted(self, body):
        # Until nobody knows when is a zero.
        until = body.get("until")
        assert not until or until > NOW
        return self.refuses(body) or self.becomes(body, muted=until is not None, muted_until=until or None)

    def on_set_blocked(self, body):
        body = {**body, "chat": body["user"]}
        assert self.find_chat(body)["kind"] == "direct"
        return self.refuses(body) or self.becomes(body, blocked=body["blocked"], closed="blocked" if body["blocked"] else None)

    def on_clear_chat(self, body):
        refused = self.refuses(body)
        if refused:
            return refused
        of = {"account": body["account"], "chat": body["chat"]}
        with self.lock:
            messages, self.messages[(body["account"], body["chat"])] = self.messages[(body["account"], body["chat"])], []
            if len(messages) > 10:
                self.later(0.05, self.emit, "chat_removed", **of)
            else:
                for message in messages:
                    self.later(0.05, self.emit, "message_removed", message=message["id"], **of)
        return self.becomes(body, after=0.1, preview="", unread=0, marked_unread=False, last_outgoing=False)

    def on_leave_chat(self, body):
        refused = self.refuses(body)
        if refused:
            return refused
        assert self.find_chat(body)["kind"] != "direct"
        group = self.people.get((body["account"], body["chat"]))
        if group:
            group["members"] = [member for member in group["members"] if not member["me"]]
        return self.goes(body) if body["delete"] else self.becomes(body, membership="left")

    def on_delete_chat(self, body):
        return self.refuses(body) or self.goes(body)

    def contacts(self, account):
        """Those of an account: who has a direct chat, and others."""
        known = [{"account": account, "id": c["id"], "name": c["name"], "detail": None, "avatar": c["avatar"], "chat": c["id"]}
                 for c in self.chats if c["account"] == account and c["kind"] == "direct"]
        names = [] if account == "telegram-1" else CONTACTS
        return known + [{"account": account, "id": f"new{i}", "name": name, "detail": f"+34 611 000 0{10 + i}", "avatar": None, "chat": None} for i, name in enumerate(names)]

    def on_list_contacts(self, body):
        found, query = self.contacts(body["account"]), (body.get("query") or "").strip().lower()
        if query == "fail":
            return self.takes(0.3, {"reply": "error", "message": "Connection lost"})
        if query:
            found = [c for c in found if query in c["name"].lower() or query in (c["detail"] or "")]
            if re.fullmatch(r"\+[\d ]{8,}|@\w{4,}", query) and not found:
                found = [{"account": body["account"], "id": query, "name": query, "detail": query, "avatar": None, "chat": None}]
        return self.takes(0.3, {"reply": "contacts", "contacts": found})

    def made(self, account, id_, name, kind, preview=""):
        with self.lock:
            chat = self.chat(account, id_, name, kind, 0, 0, preview, last_ts=int(time.time() * 1000))
            self.chats.append(chat)
            self.messages[(account, id_)] = []
            self.later(0.05, self.emit, "chat", chat=dict(chat))
            return chat

    def on_start_chat(self, body):
        if body["contact"].startswith(("+", "@")):
            name = body["contact"]
        else:
            # Somebody in a group need not be a contact.
            others = [member for (account, _), group in self.people.items() if account == body["account"] for member in group["members"]]
            who = next(c for c in self.contacts(body["account"]) + others if c["id"] == body["contact"])
            name = who["name"]
            if who.get("chat"):
                return {"reply": "chat", "chat": self.find_chat({**body, "chat": who["chat"]})}
        if name == "Nadie":
            return self.takes(0.3, {"reply": "error", "message": "Connection lost"})
        chat = next((c for c in self.chats if (c["account"], c["id"]) == (body["account"], f"with-{body['contact']}")), None)
        return self.takes(0.3, {"reply": "chat", "chat": chat or self.made(body["account"], f"with-{body['contact']}", name, "direct")})

    def on_create_group(self, body):
        assert body["members"] and body["name"] == body["name"].strip() != ""
        if body["name"] == "fail":
            return self.takes(0.5, {"reply": "error", "message": "Connection lost"})
        return self.takes(0.5, {"reply": "chat", "chat": self.made(body["account"], f"group{len(self.chats)}", body["name"], "group")})

    def sent(self, body, content, **more):
        chat = self.find_chat(body)
        with self.lock:
            self.locals += 1
            message = self.message(chat, f"local-9{self.locals}", content, int(time.time() * 1000), mine=True, who="Lucía", **{**more, "status": "pending"})
            self.messages[(chat["account"], chat["id"])].append(message)
            self.leave(message)
            self.emit("messages", account=chat["account"], chat=chat["id"], messages=[message])
            return {"reply": "sent", "message": dict(message)}

    def leave(self, message, tries=1):
        """What was sent arrives, or does not."""
        how, self.next = self.next, None
        message.update(status="pending", error=None, send={"phase": "sending", "attempts": tries, "retry": True})
        key = (message["account"], message["chat"], message["id"])
        if how == "slow" and message["content"].get("type") == "media":
            for step in range(1, 9):
                self.later(0.5 * step, self.goes_up, key, tries, step, 8)
        elif how == "fail":
            self.later(0.3, self.not_sent, key, tries)
        else:
            self.later(0.3, self.arrived, key)

    def goes_up(self, key, tries, step, steps):
        with self.lock:
            key = self.key_now(key)
            message = next((m for m in self.messages[key[:2]] if m["id"] == key[2]), None)
            # It was stopped, and may be on another try since.
            if message is None or message["status"] != "pending" or message["send"]["attempts"] != tries:
                return
            total = 8_000_000
            transfer = {**self.transfer({"account": key[0], "id": key[1]}, key[2], "running" if step < steps else "done", total * step // steps, total), "upload": True}
            if step < steps:
                self.transfers[key] = transfer
            else:
                self.transfers.pop(key, None)
            self.emit("transfer", transfer=transfer)
            if step == steps:
                self.arrived(key)

    def key_now(self, key):
        """Its chat may have another id since it was sent."""
        return key[0], self.moved.get(key[1], key[1]), key[2]

    def not_sent(self, key, tries):
        with self.lock:
            key = self.key_now(key)
            message = self.find_message(key)
            message.update(status="failed", error="Connection lost", send={"phase": "failed", "attempts": tries, "code": "network", "retry": True})
            self.emit("messages", account=key[0], chat=key[1], messages=[message])

    def arrived(self, key):
        """It gets the id of the network: another row, which says what it was."""
        with self.lock:
            key = self.key_now(key)
            message = next((m for m in self.messages[key[:2]] if m["id"] == key[2]), None)
            if message is None:
                return
            message.pop("send", None)
            message.update(status="read", error=None)
            if not OLDER:
                message["id"] = key[2].replace("local-", "sent")
                self.emit("messages", account=key[0], chat=key[1], messages=[{**message, "replaces": key[2]}])
                self.emit("message_removed", account=key[0], chat=key[1], message=key[2])
            else:
                self.emit("messages", account=key[0], chat=key[1], messages=[message])

    def on_resend(self, body):
        with self.lock:
            message = self.find_message(self.key_of(body))
            if body.get("as_file"):
                # Another message, of another kind.
                self.messages[(body["account"], body["chat"])].remove(message)
                self.emit("message_removed", account=body["account"], chat=body["chat"], message=message["id"])
                content = {**message["content"], "kind": "audio", "file_name": "Audio.ogg"}
                content.pop("waveform", None)
                return self.sent(body, content, reply_to=message["reply_to"])
            self.leave(message, message["send"]["attempts"] + 1)
            self.emit("messages", account=body["account"], chat=body["chat"], messages=[message])
            return {"reply": "sent", "message": message}

    def on_edit_message(self, body):
        message = self.find_message(self.key_of(body))
        if body["body"] == "fail":
            return {"reply": "error", "message": "Connection lost"}
        message["content"] = {"type": "text", "body": body["body"]}
        message["edited"] = True
        self.later(0.05, self.emit, "messages", account=body["account"], chat=body["chat"], messages=[message])

    def on_delete_message(self, body):
        how = "remove" if body["message"].startswith("local-") or not body["for_everyone"] else "revoke"
        self.later(0.05, self.drop, body, how, body["message"])

    def on_forward(self, body):
        message = self.find_message(self.key_of(body))
        return self.sent({"account": body["to_account"], "chat": body["to_chat"]}, message["content"])

    @staticmethod
    def page_of(found, body):
        """The newest ones first, from the one that is named."""
        found = sorted(found, key=lambda m: (m["ts"], m["id"]), reverse=True)
        if body.get("before") is not None:
            found = [m for m in found if (m["ts"], m["id"]) < (body["before"], body.get("before_id") or "")]
        return {"reply": "messages", "messages": found[:body["limit"]], "more": len(found) > body["limit"]}

    def on_search_messages(self, body):
        def words(content):
            return (content["body"] if content["type"] == "text" else content.get("caption") if content["type"] == "media" else None) or ""

        # Without a chat, those of all of them.
        every = [m for (account, chat), some in self.messages.items() if account == body["account"] and body["chat"] in (chat, None) for m in some]
        return self.page_of([m for m in every if body["query"].lower() in words(m["content"]).lower()], body)

    def on_list_media(self, body):
        every = self.messages[(body["account"], body["chat"])]
        return self.page_of([m for m in every if m["content"]["type"] == "media" and (not body["kinds"] or m["content"]["kind"] in body["kinds"])], body)

    def records(self, body):
        """The other side records, and then does not."""
        who = {"account": body["account"], "chat": body["chat"]}
        users = [self.find_chat(body)["name"]]
        self.emit("typing", users=users, **who)
        self.emit("recording", users=users, **who)
        self.later(5, self.emit, "recording", users=[], **who)
        self.later(5, self.emit, "typing", users=[], **who)

    def on_send_text(self, body):
        word = body["body"]
        if self.fails(body):
            return {"reply": "error", "message": "WhatsApp is not connected"}
        if word == "odd":
            return {"reply": "something_new", "unknown_field": 1}
        if word.split(" ")[0] in ("call", "video"):
            self.later(0.5, self.ring, body, word.startswith("video"), name=word.partition(" ")[2])
        elif word == "connecting":
            self.later(0.1, self.goes_on, state={"state": "connecting"})
        elif word == "answer":
            self.later(0.1, self.begins)
        elif word == "unheard":
            self.later(0.1, self.goes_on, reconnecting=True)
            self.later(3, self.goes_on, reconnecting=False)
        elif word.startswith("end "):
            self.later(0.1, self.ends, word.partition(" ")[2])
        elif word == "lost":
            self.later(0.1, self.ends, "connection_lost", 0)
        elif word == "cut":
            self.later(2, self.ring, body, False, cut=True)
        elif word == "newer":
            self.protocol = 2
            self.later(0.5, self.go_away)
        elif word == "restart":
            self.later(0.5, self.go_away)
        elif word.split(" ")[0] in ("revoke", "remove", "lose"):
            self.later(0.1, self.drop, body, *word.split(" "))
        elif word == "recording":
            self.later(0.1, self.records, body)
        elif word in ("fail", "slow", "refuse", "late"):
            answer = self.sent(body, word)
            self.next = word
            return answer
        elif word.startswith("copies "):
            self.later(0.1, self.asked, int(word.partition(" ")[2]))
        elif word == "clean":
            self.later(0.1, self.on_clear_storage, {"classes": list(CLASSES.values())})
        elif word in ("offline", "online"):
            self.accounts[2]["state"] = {"state": word}
            self.later(0.1, self.emit, "account", account=self.accounts[2])
        elif word in ("broken", "signed out"):
            self.accounts[2]["state"] = {"state": "error", "message": "Connection lost"} if word == "broken" else {"state": "needs_login"}
            self.later(0.1, self.emit, "account", account=self.accounts[2])
        elif word == "unlocked":
            self.accounts[2]["needs_verification"] = False
            self.later(0.1, self.emit, "account", account=self.accounts[2])
        elif word == "ffmpeg":
            self.status = {**self.status, "voice_converter": word}
        elif word in ("bridges down", "bridges up"):
            beeper = next(a for a in self.accounts if a.get("bridges"))
            for bridge in beeper["bridges"]:
                bridge["connected"] = word == "bridges up" or bridge["network"] not in ("whatsapp", "discord")
                bridge["detail"] = None if bridge["connected"] else "Logged out from the phone"
            self.later(0.1, self.emit, "account", account=beeper)
        elif word == "one network":
            self.accounts, others = self.accounts[:1], self.accounts[1:]
            self.chats = [chat for chat in self.chats if chat["account"] == self.accounts[0]["id"]]
            for account in others:
                self.later(0.1, self.emit, "account_removed", account=account["id"])
        elif word == "hd":
            photo, at = f"photo{self.locals}", int(time.time() * 1000) + 500
            self.later(0.2, self.comes, body, photo, self.view(6, quality="standard", caption="Esta es buena"), ts=at)
            self.later(2.2, self.comes, body, photo, self.view(6, quality="hd", caption="Esta es buena", width=1800, height=1200), ts=at)
        elif word.startswith("album "):
            self.sends_photos(body, int(word.partition(" ")[2]))
        elif word == "part":
            self.later(1.5, self.sends_part, body, self.album["many"])
            self.album["many"] += 1
        elif word == "quick":
            self.later(0.1, self.sends_quick, body)
        elif word.startswith("rename "):
            # What is asked for until then is still on its way.
            self.files_wait = True
            self.later(1.5, self.renames, body, word.partition(" ")[2])
        elif word == "others":
            for chat in self.chats:
                if chat["id"] != body["chat"]:
                    for after, users in ((0.1, ["Eva"]), (5, [])):
                        self.later(after, self.emit, "typing", account=chat["account"], chat=chat["id"], users=users)
        elif word == "many chats":
            for i in range(10):
                more = self.chat(self.accounts[0]["id"], f"more{i}", f"Vecino {i + 1}", "direct", i % 3, (50 + i) * DAY, "Hola")
                self.chats.append(more)
                self.messages[(more["account"], more["id"])] = []
                self.later(0.1, self.emit, "chat", chat=more)
        return self.sent(body, body["body"], reply_to=body.get("reply_to"))

    def drop(self, body, how, id_):
        """A message is deleted, in one of three ways."""
        of = {"account": body["account"], "chat": body["chat"]}
        messages = self.messages[(body["account"], body["chat"])]
        message = next(m for m in messages if m["id"] == id_)
        if how == "revoke":
            message["content"] = {"type": "deleted"}
            self.emit("messages", messages=[message], **of)
            return
        messages.remove(message)
        if how == "remove":
            self.emit("message_removed", message=id_, **of)

    def on_send_media(self, body):
        if self.next == "refuse":
            self.next = None
            return {"reply": "error", "message": "WhatsApp is not connected"}
        media = {k: v for k, v in body["media"].items() if v is not None}
        reply = media.pop("reply_to", None)
        if media["kind"] == "image":
            media.update(width=640, height=420)
        return self.sent(body, {"type": "media", "file_name": os.path.basename(media["path"]), "size": os.path.getsize(media["path"]), **media}, reply_to=reply)

    def on_send_sticker(self, body):
        sticker = next(s for s in self.stickers if s["id"] == body["sticker"])
        return self.sent(body, {"type": "media", "kind": "sticker", "mime": "image/webp", "path": sticker["path"], "width": 160, "height": 160}, reply_to=body.get("reply_to"))

    def on_link_preview(self, body):
        url, shown = body["url"], None
        data = lambda name: os.path.join(self.data, name)
        if "lago" in url:
            shown = {"url": url, "site": "Turismo del valle", "title": "El lago <b>y su refugio</b> & alrededores: cómo llegar, dónde comer y qué ver en un día",
                     "description": "Un paseo de tres horas junto al agua, con fuentes y sombra.\nApto para niños a partir de seis años, y para perros con correa. Aparcamiento gratuito a la entrada.",
                     "image": data("view3.jpg")}
        elif "sendero" in url:
            shown = {"url": url, "site": None, "title": "El sendero de la orilla", "description": None, "image": None}
        elif "solo" in url:
            shown = {"url": url, "site": "example.org", "title": None, "description": None, "image": None}
        return self.takes(0.4, {"reply": "link_preview", "preview": shown})

    def on_react(self, body):
        for message in self.messages[(body["account"], body["chat"])]:
            if message["id"] == body["message"]:
                # Each has one reaction at most, which is counted with those of
                # the others.
                left = [{**r, "count": r["count"] - r["mine"], "mine": False} for r in message["reactions"]]
                same = next((r for r in left if r["emoji"] == body["emoji"]), None)
                if same:
                    same.update(count=same["count"] + 1, mine=True)
                elif body["emoji"]:
                    left.append({"emoji": body["emoji"], "count": 1, "mine": True})
                message["reactions"] = [r for r in left if r["count"] > 0]
                self.later(0.05, self.emit, "messages", account=body["account"], chat=body["chat"], messages=[message])

    def on_list_sticker_packs(self, _=None):
        fixed = {pack["folder"] for pack in self.packs}
        fixed |= {name for name, some in (("favourites", any(s["favorite"] for s in self.stickers)), ("recent", any(s["last_used"] for s in self.stickers)),
                                          ("loose", any(s["pack_id"] is None for s in self.stickers))) if some}
        folders = [{"id": id_, "name": None, "position": i, "fixed": True} for i, id_ in enumerate(FOLDERS) if id_ in fixed]
        folders += [{**folder, "position": i, "fixed": False} for i, folder in enumerate(self.own_folders)]
        return {"reply": "sticker_packs", "packs": [{k: v for k, v in pack.items() if k != "home"} for pack in self.packs], "folders": folders, "next": None}

    def packs_changed(self):
        self.emit("sticker_packs")
        self.emit("stickers")

    def on_fetch_pack(self, body):
        pack = next((p for p in self.packs if p["id"] == body["pack"]), None)
        if pack is None:
            return {"reply": "error", "message": "no such pack"}
        self.coming += 1
        print("a pack is asked for:", pack["id"], self.coming, flush=True)
        fails = pack["id"] == "telegram:birds" and pack["id"] not in self.missed

        def over():
            self.coming -= 1
            if fails:
                self.missed.add(pack["id"])
            else:
                self.bring(pack, pack["count"])
                self.packs_changed()

        self.later(0.8, over)
        return self.takes(0.9, {"reply": "error", "message": "Its stickers are not here, and no account that has them is connected"} if fails else {"reply": "ok"})

    def on_set_pack_network(self, body):
        network, present = body["network"], body["present"]
        for pack in self.packs:
            on = next(on for on in pack["on"] if on["network"] == network)
            if (pack["id"] != body.get("pack") and pack["folder"] != body.get("folder")) or pack["kind"] != "stickers" or present == (on["state"] in ("native", "copied")):
                continue
            before = dict(on)
            on.update(state="working", reason=None)
            self.later(1.2, self.settles, pack, on, before, present)
        return self.on_list_sticker_packs()

    def settles(self, pack, on, before, present):
        """What was asked of a pack on a network is done, or it is not possible."""
        if present and before["state"] == "refused":
            on.update(before)
        elif present:
            on.update(state="native" if pack["origin"] == on["network"] else "copied", count=pack["have"])
        else:
            on.update(state="absent" if before["state"] == "native" else "excluded", count=0)
        for sticker in self.stickers:
            if sticker["pack_id"] == pack["id"] and before["state"] != "refused":
                sticker["networks"] = [n for n in sticker["networks"] if n != on["network"]] + ([on["network"]] if present else [])
        self.packs_changed()

    def on_set_pack_folder(self, body):
        for pack in self.packs:
            if pack["id"] == body["pack"]:
                pack["folder"] = body["folder"] or pack["home"]
        self.later(0.05, self.emit, "sticker_packs")

    def on_edit_sticker_folder(self, body):
        if body["name"] is None:
            self.own_folders = [f for f in self.own_folders if f["id"] != body["id"]]
            for pack in self.packs:
                if pack["folder"] == body["id"]:
                    pack["folder"] = pack["home"]
        elif body["name"] == "fail":
            return {"reply": "error", "message": "There is a folder with that name"}
        elif body["id"]:
            next(f for f in self.own_folders if f["id"] == body["id"])["name"] = body["name"]
        else:
            last = max([int(f["id"].partition(":")[2]) for f in self.own_folders], default=0)
            self.own_folders.append({"id": f"user:{last + 1}", "name": body["name"]})
        self.later(0.05, self.emit, "sticker_packs")
        return self.on_list_sticker_packs()

    def on_import_stickers(self, _):
        return {"reply": "imported", "count": 0}

    def on_export_stickers(self, body):
        return {"reply": "imported", "count": len(body["stickers"])}

    def on_telegram_api(self, _):
        return {"reply": "flag", "value": os.environ.get("FAKE_TELEGRAM_API") == "1"}

    def on_file_sticker(self, body):
        self.change(body["sticker"], lambda s: s["networks"].append(body["network"]) if body["network"] not in s["networks"] else None)

    def on_unfile_sticker(self, body):
        self.change(body["sticker"], lambda s: s["networks"].remove(body["network"]) if body["network"] in s["networks"] else None)

    def on_set_sticker_favorite(self, body):
        self.change(body["sticker"], lambda s: s.update(favorite=body["favorite"]))

    def on_remove_sticker(self, body):
        self.stickers = [s for s in self.stickers if s["id"] != body["sticker"]]
        self.later(0.05, self.emit, "stickers")

    def change(self, id_, how):
        for sticker in self.stickers:
            if sticker["id"] == id_:
                how(sticker)
        self.later(0.05, self.emit, "stickers")

    def on_sticker_sync_status(self, _):
        return {"reply": "sticker_sync", "status": self.sync}

    def on_set_sticker_sync(self, body):
        # Off, it still ends the copy that is under way.
        self.sync = {**self.sync, "enabled": body["enabled"]}
        if body["enabled"] and not self.sync["running"]:
            lacks = [lack["count"] for lack in self.sync["pending"]]
            self.sync = {**self.sync, "running": True}
            for step in (1, 2, 3):
                self.later(0.7 * step, self.copying, [round(count * (3 - step) / 3) for count in lacks], sum(lacks))
        return {"reply": "sticker_sync", "status": self.sync}

    def copying(self, left, of):
        self.sync = {**self.sync, "copied": of - sum(left), "running": any(left),
                     "pending": [{"network": lack["network"], "count": count} for lack, count in zip(self.sync["pending"], left) if any(left)]}
        self.emit("sticker_sync", status=self.sync)

    def on_undo_sticker_sync(self, _):
        # It takes a while, and says how it goes.
        for seconds, copied in ((0, self.sync["copied"]), (1.5, 5), (3, 0)):
            self.later(seconds, self.removing, copied)
        self.sync = {**self.sync, "enabled": False, "running": True, "removing": True}
        return {"reply": "sticker_sync", "status": self.sync}

    def removing(self, copied):
        self.sync = {**self.sync, "copied": copied, "running": copied > 0, "removing": copied > 0, "pending": [{"network": "telegram", "count": 6}]}
        self.emit("sticker_sync", status=self.sync)

    def asked(self, left):
        """What the user asked for is copied, whatever the sync does."""
        self.sync = {**self.sync, "asked": left, "running": left > 0}
        self.emit("sticker_sync", status=self.sync)

    # Signing in. A flow that is over, or given up, says nothing more.

    def tells(self, seconds, step, **more):
        self.later(seconds, self.step, self.flow, step, **more)

    def step(self, flow, step, **more):
        with self.lock:
            if flow != self.flow or self.login is None:
                return
            if step in ("done", "failed"):
                self.login = None
        self.emit("login", flow=flow, step={"step": step, **more})

    def on_login(self, body):
        self.flow += 1
        self.login = dict(body["start"])
        kind, flow = self.login["kind"], self.flow
        again = kind in self.tried
        self.tried.add(kind)
        self.tells(0.2, "working", message="Connecting…")
        if kind in ("whatsapp_qr", "telegram_qr"):
            telegram = kind == "telegram_qr"
            self.tells(0.6, "show_qr", data="tg://login?token=" + "A1b2C3d4" * 6 if telegram else "2@" + "x9Yz0Kq7" * 24)
            if again:
                self.later(4, self.linked, flow)
            else:
                self.tells(3, "failed", message="the time to scan the code ran out" if telegram else "update WhatsApp on the phone and try again")
        elif kind == "whatsapp_code":
            number = self.login["phone"]
            if number.endswith("0"):
                self.tells(0.6, "failed", message="This number is not on WhatsApp")
                return {"reply": "flow", "flow": flow}
            self.tells(0.6, "show_pair_code", code="ABCD2345", valid_ms=1500 if number.endswith("9") else 60_000)
            if number.endswith("1"):
                self.later(4, self.linked, flow)
        elif kind == "matrix_sso":
            if "fail" in self.login["homeserver"]:
                self.tells(0.6, "failed", message="could not find a Matrix server with that address: error sending request for url (https://fail.example.org/.well-known/matrix/client)")
                return {"reply": "flow", "flow": flow}
            self.tells(0.6, "open_url", url="https://login.example.org/_matrix/client/v3/login/sso/redirect?redirectUrl=http%3A%2F%2Flocalhost")
            self.tells(3, "working", message="Signing in…")
            self.later(4, self.linked, flow)
        elif kind == "matrix_password":
            if self.login["password"] == "wrong":
                self.tells(0.6, "failed", message="the server rejected the user name or password")
            else:
                self.later(1, self.linked, flow)
        else:
            self.asks(BEEPER_CODE if kind == "beeper" else TELEGRAM_CODE)
        return {"reply": "flow", "flow": flow}

    def asks(self, prompt):
        self.login["prompt"] = prompt
        self.tells(0.6, "need_input", prompt=prompt)

    def on_login_input(self, body):
        """The code is 12345, and that of Beeper 123456. 99999 fails, and with
        77777 the daemon goes away for two seconds. Telegram asks for a password
        after it, which is any but "wrong"."""
        if self.login is None or body["flow"] != self.flow:
            return
        kind, prompt, text = self.login["kind"], self.login["prompt"], body["text"]
        if text == "99999":
            self.tells(0.4, "failed", message="too many attempts; wait a few minutes")
        elif text == "77777":
            self.login = None
            self.later(0.3, self.go_away)
        elif "password" in prompt:
            if text == "wrong":
                self.asks("That password is not right. " + TELEGRAM_PASSWORD)
            else:
                self.later(0.6, self.linked, self.flow)
        elif text != ("123456" if kind == "beeper" else "12345"):
            self.asks("That code is not right. " + (BEEPER_CODE if kind == "beeper" else TELEGRAM_CODE))
        elif kind == "telegram":
            self.asks(TELEGRAM_PASSWORD)
        else:
            self.later(0.6, self.linked, self.flow)

    def on_login_cancel(self, body):
        if body["flow"] == self.flow:
            self.login = None

    def linked(self, flow):
        """The account is there before that is said."""
        if flow != self.flow or self.login is None:
            return
        kind, number = self.login["kind"], self.login.get("phone", "+34 600 000 077")
        if kind.startswith("matrix"):
            made = ("matrix", "@nora:example.org", None)
        elif kind == "beeper":
            made = ("matrix", "@nora:beeper.com", "Nora")
        else:
            made = (kind.split("_")[0], number if number.startswith("+") else "+" + number, "Nora")
        account = self.account(f"new-{flow}", *made, features=ABLE, needs_verification=kind == "beeper")
        self.accounts.append(account)
        self.emit("account", account=dict(account))
        self.step(flow, "done", account=account["id"])

    # Calls.

    def call(self, chat, name, **more):
        self.placed += 1
        call = {"id": f"call{self.placed}", "account": chat["account"], "chat": chat["id"], "peer_name": name, "started_ts": 0, "muted": False,
                "camera_on": more["video"], "video_socket": None, "reconnecting": False, "ended": None, **more}
        self.calls[call["id"]] = call
        return call

    def ring(self, body, video, cut=False, name=""):
        chat = {"account": body["account"], "id": "nobody"} if name else self.find_chat(body)
        call = self.call(chat, name or "Marta Gil", video=video, outgoing=False, state={"state": "ringing"})
        self.cut = call["id"] if cut else None
        self.emit("call", call=call)

    def goes_on(self, **what):
        """Something of the last call changes."""
        if self.calls:
            call = list(self.calls.values())[-1]
            call.update(what)
            self.emit("call", call=dict(call))

    def begins(self):
        call = list(self.calls.values())[-1]
        self.goes_on(state={"state": "active"}, started_ts=int(time.time() * 1000), video_socket=self.serve_video(call["id"]) if call["video"] else None)

    def ends(self, reason, which=-1):
        call = self.calls.pop(list(self.calls)[which])
        self.emit("call", call={**call, "state": {"state": "ended", "reason": reason}, "ended": reason})

    def on_call(self, body):
        action = body["action"]
        if action["action"] == "start":
            chat = self.find_chat({"account": body["account"], "chat": action["chat"]})
            call = self.call(chat, chat["name"], video=action["video"], outgoing=True, state={"state": "dialing"})
            self.later(0.05, self.emit, "call", call=dict(call))
            return {"reply": "call", "call": call["id"]}
        call = self.calls.get(action["call"])
        if not call:
            return {"reply": "error", "message": "That call is over"}
        if action["action"] == "accept":
            call.update(state={"state": "active"}, started_ts=int(time.time() * 1000))
            if call["video"]:
                call["video_socket"] = self.serve_video(call["id"])
            if call["id"] == self.cut:
                self.later(2, self.go_away, over=call)
        elif action["action"] == "mute":
            call["muted"] = action["muted"]
        elif action["action"] == "camera":
            call["camera_on"] = action["enabled"]
        else:
            call.update(state={"state": "ended", "reason": "hangup"}, ended="hangup")
            self.calls.pop(call["id"])
        self.later(0.05, self.emit, "call", call=dict(call))

    def serve_video(self, id_):
        path = os.path.join(os.path.dirname(self.path), id_ + ".sock")
        server = socket.socket(socket.AF_UNIX)
        server.bind(path)
        server.listen(1)
        units = [open(name, "rb").read() for name in sorted(glob.glob(os.path.join(self.data, "video-*.h264")))]

        def relay():
            client, _ = server.accept()
            got = {}

            def drain():
                others = 0
                while True:
                    header = client.recv(13, socket.MSG_WAITALL)
                    if len(header) < 13:
                        return
                    kind, _, size = struct.unpack(">BQI", header)
                    if size:
                        client.recv(size, socket.MSG_WAITALL)
                    if kind == 1:
                        print(f"fake daemon: key picture of {size} bytes after {others} others", flush=True)
                    elif kind not in got or kind != 0:
                        print(f"fake daemon: packet of kind {kind}, {size} bytes", flush=True)
                    others = 0 if kind == 1 else others + 1
                    got[kind] = got.get(kind, 0) + 1

            threading.Thread(target=drain, daemon=True).start()
            try:
                for i in range(100_000):
                    if id_ not in self.calls:
                        break
                    # Something of a later version, and the phone turned.
                    if i == 20:
                        client.sendall(struct.pack(">BQI", 99, 0, 3) + b"new")
                    elif i == 60:
                        client.sendall(struct.pack(">BQI", 4, 0, 1) + b"\1")
                    if i % 45 == 30:
                        client.sendall(struct.pack(">BQI", 2, 0, 0))
                    unit = units[i % len(units)]
                    key = b"\0\0\1\x65" in unit or b"\0\0\1\x25" in unit
                    client.sendall(struct.pack(">BQI", 1 if key else 0, i * 66, len(unit)) + unit)
                    time.sleep(1 / 15)
            except OSError:
                pass
            print(f"fake daemon: video packets received by kind: {got}", flush=True)
            client.close()
            server.close()

        threading.Thread(target=relay, daemon=True).start()
        return path

    def go_away(self, over=None):
        """Ends every connection, and takes none for a while."""
        if over:
            self.calls.pop(over["id"])
            chat = self.find_chat(over)
            self.messages[(chat["account"], chat["id"])].append(self.message(chat, "missed", "Se cortó. ¿Hablamos luego?", int(time.time() * 1000), who="Marcos"))
        os.unlink(self.path)
        # Wakes `serve`, which waits for a connection.
        self.server.shutdown(socket.SHUT_RDWR)
        for client in list(self.clients):
            client.shutdown(socket.SHUT_RDWR)

    def serve(self):
        os.makedirs(os.path.dirname(self.path), mode=0o700, exist_ok=True)
        while True:
            self.server = socket.socket(socket.AF_UNIX)
            self.server.bind(self.path)
            self.server.listen(8)
            try:
                while True:
                    client, _ = self.server.accept()
                    self.clients.append(client)
                    threading.Thread(target=self.read, args=(client,), daemon=True).start()
            except OSError:
                self.server.close()
                time.sleep(2)

    def read(self, client):
        for line in client.makefile("rb"):
            frame = json.loads(line)
            print("fake daemon:", json.dumps(frame["body"], ensure_ascii=False), flush=True)
            self.replying.client, self.replying.id = client, frame["id"]
            answer = self.answer(frame["body"])
            if answer is not LATER:
                self.write(client, {"t": "res", "id": frame["id"], "body": answer})
        self.clients.remove(client)


if __name__ == "__main__":
    pictures(sys.argv[2])
    Fake(sys.argv[1], sys.argv[2]).serve()
