#!/usr/bin/env python3
"""A stand-in for the daemon with several made-up networks.

It answers the protocol from memory and contacts nothing, so the Qt interface
can show what the demo account does not have: several networks, every kind of
message, the steps of a sign-in, and calls with video.

    python3 tests/qt_fake_daemon.py SOCKET DATA_DIR

Used by tests/qt_shots.py. Words that make it do things, sent as a text:

    call, video   a contact calls back
    odd           the answer is of a kind no interface knows
    cut           a contact calls, and once that is answered the daemon goes
                  away for two seconds; meanwhile the call ends and a message
                  arrives
    newer         the daemon goes away and comes back with another protocol
    offline       the Matrix account loses its connection
    online        and has it again

Of Pablo's chat a picture and a document are known by files that are gone;
asked for again, they come after a moment. Four seconds into a video call the
contact turns the phone on its side.

With FAKE_TROUBLE=1 a chat changes while the list is on its way, and in every
chat the first text sent and the first request for older messages fail. In the
one of Marta, who has little more than a page stored, that is the first one
that reaches the network.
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
FEATURES = []
TROUBLE = os.environ.get("FAKE_TROUBLE") == "1"
ASLEEP = {"reply": "error", "message": "the phone did not answer; it has to be online to send older messages"}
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


class Fake:
    def __init__(self, path, data):
        self.path, self.data = path, data
        self.clients = []
        self.lock = threading.RLock()
        self.server = None
        self.protocol = 1
        self.failed = set()
        self.cut = None
        self.flow = 0
        self.login = None
        self.calls = {}
        self.sync = {"enabled": False, "running": False, "copied": 0, "failed": 0,
                     "pending": [{"network": "telegram", "count": 6}, {"network": "matrix", "count": 8}]}
        self.accounts = [
            self.account("whatsapp-1", "whatsapp", "+34 600 000 001", "Lucía", calls=True),
            self.account("telegram-1", "telegram", "+34 600 000 001", "Lucía"),
            self.account("matrix-1", "matrix", "@lucia:example.org", None, needs_verification=True),
        ]
        self.chats = [
            self.chat("whatsapp-1", "team", "Equipo de senderismo", "group", 12, 2 * MINUTE, "Marcos: ¿Salimos el sábado?"),
            self.chat("whatsapp-1", "marta", "Marta Gil", "direct", 0, 40 * MINUTE, "🎤"),
            self.chat("telegram-1", "news", "Noticias del barrio", "channel", 120, 3 * 60 * MINUTE, "Corte de agua mañana de 9 a 12", muted=True),
            self.chat("telegram-1", "pablo", "Pablo", "direct", 1, DAY, "🏷"),
            self.chat("matrix-1", "room", "Sala de proyectos con un nombre muy largo que no cabe", "group", 0, 3 * DAY, "Nuria: De acuerdo"),
            self.chat("matrix-1", "bridge", "Tía Rosa", "direct", 0, 30 * DAY, "📷", network="whatsapp"),
        ]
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
        packs = [("Caritas", ["whatsapp"]), ("Caritas", ["whatsapp", "telegram"]), ("Colores", ["telegram"]), ("Colores", ["telegram"]),
                 ("Colores", ["whatsapp"]), (None, []), (None, ["matrix"]), ("Un paquete de nombre largo", [])]
        words = [["😂", "risa"], ["❤️", "amor"], ["👍"], ["😢"], ["😡"], [], ["🎉"], ["😴"]]
        self.stickers = [
            {"id": f"s{i}", "path": os.path.join(data, f"sticker{i}.webp"), "favorite": i in (0, 3), "last_used": NOW - i * MINUTE if i < 5 else 0,
             "pack": pack, "animated": False, "keywords": words[i], "networks": networks, "mirrored": [], "excluded": []}
            for i, (pack, networks) in enumerate(packs)
        ]
        self.stickers.insert(0, {"id": "moving", "path": os.path.join(data, "moving.webp"), "favorite": True, "last_used": NOW, "pack": "Caritas",
                                 "animated": True, "keywords": ["👋", "hola"], "networks": ["whatsapp"], "mirrored": [], "excluded": []})

    @staticmethod
    def account(id_, protocol, label, name, **more):
        return {"id": id_, "protocol": protocol, "label": label, "display_name": name, "state": {"state": "online"},
                "needs_verification": False, "calls": False, **more}

    @staticmethod
    def chat(account, id_, name, kind, unread, ago, preview, **more):
        return {"account": account, "id": id_, "name": name, "avatar": None, "kind": kind, "unread": unread, "muted": False, "pinned": False,
                "archived": False, "last_ts": NOW - ago, "preview": preview, "network": None, **more}

    @staticmethod
    def message(chat, id_, content, ts, mine=False, who=None, **more):
        if isinstance(content, str):
            content = {"type": "text", "body": content}
        return {"account": chat["account"], "chat": chat["id"], "id": id_, "sender": who or chat["id"], "sender_name": who or chat["name"],
                "outgoing": mine, "ts": ts, "content": content, "reply_to": None, "reactions": [], "status": "sent", "edited": False, **more}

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
            self.message(chat, "m3", media("image", path=file("photo.jpg"), width=640, height=420, caption="Así estaba el mes pasado"), t + 3 * MINUTE, who="Nuria"),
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

    def answer(self, body):
        handler = getattr(self, "on_" + body["method"], None)
        if handler is None:
            return {"reply": "ok"}
        return handler(body) or {"reply": "ok"}

    def on_hello(self, body):
        assert isinstance(body.get("understands", []), list)
        return {"reply": "hello", "version": self.protocol, "daemon": VERSION, "features": FEATURES}

    def on_list_accounts(self, _):
        self.later(0.1, self.emit, "something_new")
        return {"reply": "accounts", "accounts": self.accounts}

    def on_list_chats(self, _):
        chats = [dict(chat) for chat in self.chats]
        if TROUBLE:
            # Newer than the list it overtakes.
            self.chats[1].update(unread=3, preview="Marta: ¿Me lees?")
            self.emit("chat", chat=self.chats[1])
        return {"reply": "chats", "chats": chats}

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
        return {"reply": "messages", "messages": older[-body["limit"]:], "more": len(older) > body["limit"]}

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
        return {"reply": "messages", "messages": [], "more": False}

    def on_mark_read(self, body):
        for chat in self.chats:
            if (chat["account"], chat["id"]) == (body["account"], body["chat"]):
                chat["unread"] = 0
                self.later(0.01, self.emit, "chat", chat=dict(chat))

    def find_chat(self, body):
        return next(c for c in self.chats if (c["account"], c["id"]) == (body["account"], body["chat"]))

    def sent(self, body, content, **more):
        chat = self.find_chat(body)
        ts = int(time.time() * 1000)
        message = self.message(chat, f"sent{ts}", content, ts, mine=True, who="Lucía", **more)
        self.messages[(chat["account"], chat["id"])].append(message)
        self.later(0.3, self.emit, "messages", account=chat["account"], chat=chat["id"], messages=[{**message, "status": "read"}])
        return {"reply": "sent", "message": {**message, "status": "pending"}}

    def on_fetch_media(self, body):
        if body["chat"] == "pablo":
            self.later(1, self.fetched, body)

    def fetched(self, body):
        """The file is back where the message always said it was."""
        message = next(m for m in self.messages[(body["account"], body["chat"])] if m["id"] == body["message"])
        os.makedirs(os.path.dirname(message["content"]["path"]), exist_ok=True)
        shutil.copy(os.path.join(self.data, "photo.jpg"), message["content"]["path"])
        self.emit("messages", account=body["account"], chat=body["chat"], messages=[message])

    def on_send_text(self, body):
        word = body["body"]
        if self.fails(body):
            return {"reply": "error", "message": "WhatsApp is not connected"}
        if word == "odd":
            return {"reply": "something_new", "unknown_field": 1}
        if word in ("call", "video"):
            self.later(0.5, self.ring, body, word == "video")
        elif word == "cut":
            self.later(2, self.ring, body, False, cut=True)
        elif word == "newer":
            self.protocol = 2
            self.later(0.5, self.go_away)
        elif word in ("offline", "online"):
            self.accounts[2]["state"] = {"state": word}
            self.later(0.1, self.emit, "account", account=self.accounts[2])
        return self.sent(body, body["body"], reply_to=body.get("reply_to"))

    def on_send_media(self, body):
        media = body["media"]
        return self.sent(body, {"type": "media", **{k: v for k, v in media.items() if v is not None}})

    def on_send_sticker(self, body):
        sticker = next(s for s in self.stickers if s["id"] == body["sticker"])
        return self.sent(body, {"type": "media", "kind": "sticker", "mime": "image/webp", "path": sticker["path"], "width": 160, "height": 160})

    def on_react(self, body):
        for message in self.messages[(body["account"], body["chat"])]:
            if message["id"] == body["message"]:
                message["reactions"] = [r for r in message["reactions"] if not r["mine"]]
                if body["emoji"]:
                    message["reactions"].append({"emoji": body["emoji"], "count": 1, "mine": True})
                self.later(0.05, self.emit, "messages", account=body["account"], chat=body["chat"], messages=[message])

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
        self.sync = {**self.sync, "enabled": body["enabled"]}
        if body["enabled"]:
            self.sync = {**self.sync, "copied": 14, "pending": []}
        return {"reply": "sticker_sync", "status": self.sync}

    def on_undo_sticker_sync(self, _):
        # It takes a while, and says how it goes.
        for seconds, copied in ((0, self.sync["copied"]), (1.5, 5), (3, 0)):
            self.later(seconds, self.removing, copied)
        self.sync = {**self.sync, "enabled": False, "running": True}
        return {"reply": "sticker_sync", "status": self.sync}

    def removing(self, copied):
        self.sync = {**self.sync, "copied": copied, "running": copied > 0, "pending": [{"network": "telegram", "count": 6}]}
        self.emit("sticker_sync", status=self.sync)

    # Signing in.

    def step(self, step, **more):
        self.emit("login", flow=self.flow, step={"step": step, **more})

    def on_login(self, body):
        self.flow += 1
        self.login = body["start"]
        kind = self.login["kind"]
        self.later(0.2, self.step, "working", message="Connecting…")
        if kind in ("whatsapp_qr", "telegram_qr"):
            data = "tg://login?token=" + "A1b2C3d4" * 6 if kind == "telegram_qr" else "2@" + "x9Yz0Kq7" * 24
            self.later(0.6, self.step, "show_qr", data=data)
        elif kind == "whatsapp_code":
            self.later(0.6, self.step, "show_pair_code", code="ABCD-2345")
        elif kind == "matrix_sso":
            self.later(0.6, self.step, "open_url", url="https://login.example.org/_matrix/client/v3/login/sso/redirect?redirectUrl=http%3A%2F%2Flocalhost")
        elif kind == "matrix_password":
            self.later(0.6, self.step, "failed", message="Wrong user or password")
        else:
            self.later(0.6, self.step, "need_input", prompt="Code")
        return {"reply": "flow", "flow": self.flow}

    # Calls.

    def ring(self, body, video, cut=False):
        chat = self.find_chat(body)
        call = {"id": f"call{len(self.calls)}", "account": chat["account"], "chat": chat["id"], "peer_name": "Marta Gil", "video": video,
                "outgoing": False, "state": {"state": "ringing"}, "started_ts": 0, "muted": False, "camera_on": video, "video_socket": None}
        self.calls[call["id"]] = call
        self.cut = call["id"] if cut else None
        self.emit("call", call=call)

    def on_call(self, body):
        action = body["action"]
        if action["action"] == "start":
            chat = self.find_chat({"account": body["account"], "chat": action["chat"]})
            call = {"id": f"call{len(self.calls)}", "account": chat["account"], "chat": chat["id"], "peer_name": chat["name"], "video": action["video"],
                    "outgoing": True, "state": {"state": "dialing"}, "started_ts": 0, "muted": False, "camera_on": action["video"], "video_socket": None}
            self.calls[call["id"]] = call
            self.later(0.05, self.emit, "call", call=dict(call))
            return {"reply": "call", "call": call["id"]}
        call = self.calls[action["call"]]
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
            call["state"] = {"state": "ended", "reason": ""}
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
                while True:
                    header = client.recv(13, socket.MSG_WAITALL)
                    if len(header) < 13:
                        return
                    kind, _, size = struct.unpack(">BQI", header)
                    if size:
                        client.recv(size, socket.MSG_WAITALL)
                    if kind not in got:
                        print(f"fake daemon: first packet of kind {kind}, {size} bytes", flush=True)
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
            self.write(client, {"t": "res", "id": frame["id"], "body": self.answer(frame["body"])})
        self.clients.remove(client)


if __name__ == "__main__":
    pictures(sys.argv[2])
    Fake(sys.argv[1], sys.argv[2]).serve()
