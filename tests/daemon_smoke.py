#!/usr/bin/env python3
"""Smoke test of confluenced with the offline demo account.

Starts the daemon in a throwaway HOME, links the demo account, reads chats and
history, sends a message, waits for the echo, restarts the daemon to check
that everything was stored, and removes the account. Then it links it again and
goes through the settings, and once more for the downloads and the storage and
for the conversation that has a file of each kind: what arrives, what is sent,
and with and without a program that converts audio.

    python3 tests/daemon_smoke.py [path/to/confluenced]

Without a path it runs the daemon that was built last, release or debug, and
says which one. `cargo test` builds neither: run `cargo build` first.
"""

import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def built(name, directory=None):
    """Path of one of the project's programs: the one in `directory`, or else
    whichever of the release and debug builds was made last."""
    if directory:
        return os.path.join(directory, name)
    found = [os.path.join(ROOT, "target", kind, name) for kind in ("release", "debug")]
    found = [path for path in found if os.path.isfile(path)]
    if not found:
        sys.exit(f"{name} is not built: run `cargo build` or `cargo build --release` first")
    return max(found, key=os.path.getmtime)


class Client:
    def __init__(self, path):
        deadline = time.time() + 10
        while True:
            try:
                self.sock = socket.socket(socket.AF_UNIX)
                self.sock.connect(path)
                break
            except OSError:
                if time.time() > deadline:
                    raise
                time.sleep(0.05)
        self.file = self.sock.makefile("rwb")
        self.next = 1
        self.events = []

    def read(self, timeout=10):
        self.sock.settimeout(timeout)
        line = self.file.readline()
        if not line:
            raise EOFError("daemon closed the socket")
        return json.loads(line)

    def call(self, method, **params):
        rid = self.next
        self.next += 1
        body = {"method": method, **params}
        self.file.write(json.dumps({"t": "req", "id": rid, "body": body}).encode() + b"\n")
        self.file.flush()
        while True:
            frame = self.read()
            if frame["t"] == "ev":
                self.events.append(frame["body"])
            elif frame["t"] == "res" and frame["id"] == rid:
                if frame["body"]["reply"] == "error":
                    raise RuntimeError(f"{method}: {frame['body']['message']}")
                return frame["body"]

    def wait_event(self, match, timeout=10):
        deadline = time.time() + timeout
        while True:
            for i, ev in enumerate(self.events):
                if match(ev):
                    return self.events.pop(i)
            left = deadline - time.time()
            if left <= 0:
                raise TimeoutError("event did not arrive")
            frame = self.read(left)
            if frame["t"] == "ev":
                self.events.append(frame["body"])


def write_png(path, width, height, color):
    """Writes a plain RGBA picture; no imaging library is needed for this."""
    import struct
    import zlib

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    row = b"\0" + bytes(color) * width
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n")
        f.write(chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)))
        f.write(chunk(b"IDAT", zlib.compress(row * height)))
        f.write(chunk(b"IEND", b""))


# The settings before anybody changes one.
DEFAULT_SETTINGS = {
    "auto_download": {
        "unmetered": {"images": True, "voice": True, "audio": True, "video": True, "files": False,
                      "max_mb": 25, "direct": True, "groups": True, "channels": True},
        "metered": {"images": True, "voice": True, "audio": False, "video": False, "files": False,
                    "max_mb": 2, "direct": True, "groups": True, "channels": False},
    },
    "storage": {"images_days": 0, "videos_days": 0, "voice_days": 0, "files_days": 0, "max_mb": 0, "include_sent": False},
    "playback": {"continue_next": True, "speed": 100},
    "privacy": {"read_receipts": True, "typing": True, "played": True, "online": True, "link_previews": False},
    "notifications": {"enabled": True, "preview": True, "sound": True, "groups": "all", "calls": True, "accounts": {}},
    "service": {"background": True, "autostart": True},
    "stickers": {"import": True, "grouping": "pack"},
    "accounts": {"connect": {}},
    "calls": {"camera": "last", "last_camera": None, "rotation": {}, "voice_route": None, "video_route": None,
              "microphone": None, "ringtone": True},
    "composer": {"enter_sends": "auto"},
    "interface": {"tab": "all", "unread_only": False, "groups_only": False, "folder": None, "stories": True, "looks": True},
    "lock": {"after_minutes": 5, "whole_program": False},
    "stories": {"notify": False},
}


def start(daemon, env):
    return subprocess.Popen([daemon], env=env)


def stop(proc, timeout=10):
    proc.send_signal(signal.SIGTERM)
    try:
        proc.wait(timeout=timeout)
    except subprocess.TimeoutExpired:
        # It is not left running; the test still fails for it.
        proc.kill()
        proc.wait()
        raise


def arrives(client, chat, match):
    """Waits for the message of `chat` that `match` accepts and returns it.
    Other messages may be sent again at any time, alone or in the same event."""
    found = []

    def carries(ev):
        if ev["event"] != "messages" or ev["chat"] != chat:
            return False
        found[:] = [m for m in ev["messages"] if match(m)]
        return bool(found)

    client.wait_event(carries)
    return found[0]


def link_demo(client):
    """Links the demo account and returns its id."""
    flow = client.call("login", start={"kind": "demo"})["flow"]
    done = client.wait_event(lambda e: e["event"] == "login" and e["flow"] == flow and e["step"]["step"] in ("done", "failed"))
    assert done["step"]["step"] == "done", done
    return done["step"]["account"]


def files_below(directory):
    """Every file of a folder with its size, those of the database left out:
    it is written to at any time."""
    found = {}
    for folder, _, names in os.walk(directory):
        for name in names:
            if not name.startswith("confluence.db"):
                path = os.path.join(folder, name)
                found[path] = os.path.getsize(path)
    return found


def downloads_and_storage(c, env):
    """What comes by itself, what is asked for, what was listened to, and how
    the files are counted and deleted. `c`: a service without accounts."""
    features = c.call("hello")["features"]
    assert {"transfers", "storage", "played"} <= set(features), features
    account = link_demo(c)
    media = os.path.join(env["XDG_CACHE_HOME"], "confluence", "media", account)

    def message(chat, match):
        page = c.call("get_messages", account=account, chat=chat, before=None, limit=100)
        return next(m for m in page["messages"] if match(m))

    def sticker():
        return message("family", lambda m: m["id"] == "demo-sticker")["content"]

    def transfer(state):
        return c.wait_event(lambda e: e["event"] == "transfer" and e["transfer"]["message"] == "demo-sticker"
                            and e["transfer"]["state"] == state)["transfer"]

    # A sticker comes by itself once its chat is shown.
    c.events.clear()
    assert sticker().get("path") is None
    assert transfer("done")["upload"] is False
    path = sticker()["path"]
    assert os.path.dirname(path) == media and os.path.isfile(path), path
    assert c.call("list_transfers")["transfers"] == []
    # One that is here is not fetched again: asking for it says that it is used.
    year_ago = time.time() - 365 * 86400
    os.utime(path, (year_ago, year_ago))
    c.events.clear()
    c.call("fetch_media", account=account, chat="family", message="demo-sticker")
    assert os.path.getmtime(path) > time.time() - 3600
    assert not any(e["event"] == "transfer" for e in c.events), c.events
    # Cancelling what does not run is no error.
    c.call("cancel_transfer", account=account, chat="family", message="demo-sticker")
    assert os.path.isfile(sticker()["path"])

    # Nor does a voice message wait for anybody to ask for it.
    def voice():
        return message("ana", lambda m: m["content"].get("kind") == "voice")

    note = voice()
    assert note.get("played", False) is False, note
    c.call("fetch_media", account=account, chat="ana", message=note["id"])
    voice_path = voice()["content"]["path"]
    assert os.path.dirname(voice_path) == media, voice()
    c.events.clear()
    c.call("mark_played", account=account, chat="ana", message=note["id"])
    assert arrives(c, "ana", lambda m: m["id"] == note["id"])["played"] is True
    assert voice()["played"] is True

    # What the files take, by kind and by conversation.
    size, voice_size = os.path.getsize(path), os.path.getsize(voice_path)
    assert voice()["content"]["size"] == voice_size, voice()
    usage = c.call("storage_usage")["usage"]
    items = {item["class"]: item for item in usage["items"]}
    assert len(items) == len(usage["items"]) == 9, usage
    assert items["stickers"]["bytes"] == size and items["stickers"]["files"] == 1, usage
    assert items["voice"]["bytes"] == voice_size and items["voice"]["files"] == 1, usage
    assert not any(items[kind]["clearable"] for kind in ("previews", "library", "history")), usage
    assert all(items[kind]["clearable"] for kind in ("images", "videos", "voice", "files", "stickers", "other")), usage
    assert items["history"]["bytes"] > 0, usage
    of_chats = [{"account": account, "chat": "family", "bytes": size, "files": 1},
                {"account": account, "chat": "ana", "bytes": voice_size, "files": 1}]
    assert usage["chats"] == sorted(of_chats, key=lambda item: -item["bytes"]), usage

    # Deleting them leaves alone what a network keeps next to them, however old.
    kept = [os.path.join(media, name) for name in ("sticker-zz.webp", "pack-zz.zip", "avatar-zz.jpg")]
    for name in kept:
        with open(name, "w") as f:
            f.write("kept")
        os.utime(name, (year_ago, year_ago))
    data = os.path.join(env["XDG_DATA_HOME"], "confluence")
    before = files_below(data)
    c.events.clear()
    assert c.call("clear_storage", classes=["voice"], older_than_days=0, account=None)["freed"] == voice_size
    assert not os.path.exists(voice_path) and os.path.isfile(path), os.listdir(media)
    c.wait_event(lambda e: e["event"] == "media_removed" and e["freed"] == voice_size)
    cleared = c.call("clear_storage", classes=list(items), older_than_days=0, account=None)
    assert cleared["freed"] == size and cleared["usage"]["chats"] == [], cleared
    told = c.wait_event(lambda e: e["event"] == "media_removed")
    assert told["freed"] == size and told["files"] == 1, told
    assert not os.path.exists(path) and all(os.path.isfile(name) for name in kept), os.listdir(media)
    assert files_below(data) == before, before

    # It is no failure that it is not here: it comes back when it is shown.
    c.events.clear()
    content = sticker()
    assert content.get("path") is None and content["state"] == "remote", content
    transfer("done")
    assert os.path.isfile(sticker()["path"])

    # One the user deleted does not, until the user asks for it.
    c.events.clear()
    c.call("drop_media", account=account, chat="family", message="demo-sticker")
    dropped = arrives(c, "family", lambda m: m["id"] == "demo-sticker")["content"]
    assert dropped.get("path") is None and dropped["state"] == "declined" and not os.path.exists(path), dropped
    sticker()
    time.sleep(1)
    assert sticker()["state"] == "declined" and not any(e["event"] == "transfer" for e in c.events), c.events
    c.call("fetch_media", account=account, chat="family", message="demo-sticker")
    assert sticker()["state"] == "remote" and os.path.isfile(sticker()["path"])

    # A conversation whose files are not deleted by themselves.
    c.events.clear()
    c.call("set_chat_keep_media", account=account, chat="family", keep=True)
    c.wait_event(lambda e: e["event"] == "chat" and e["chat"]["id"] == "family" and e["chat"]["keep_media"])
    return account, note["id"]


NO_CONVERTER = "This audio is not Ogg/Opus and no converter is installed (ffmpeg or gstreamer1.0-tools)"
# What the settings of the start let come by itself of the conversation with
# the samples, and what waits to be asked for.
COMES = ("m-photo", "m-voice-1", "m-voice-2", "m-video", "m-song")
WAITS = ("m-doc", "m-flaky", "m-big")


class Samples:
    """The conversation of the demo account that has a file of each kind, over
    one connection to the service."""

    def __init__(self, client, account, env):
        self.client = client
        self.account = account
        self.folder = os.path.join(env["XDG_CACHE_HOME"], "confluence", "media", account)

    def of(self, message):
        return {"account": self.account, "chat": "media", "message": message}

    def messages(self):
        page = self.client.call("get_messages", account=self.account, chat="media", before=None, limit=200)
        return {m["id"]: m for m in page["messages"]}

    def ends(self, message, state):
        """Waits for the end of a transfer and returns it."""
        ends = ("done", "failed", "gone", "cancelled")
        found = self.client.wait_event(lambda e: e["event"] == "transfer" and e["transfer"]["message"] == message
                                       and e["transfer"]["state"] in ends)["transfer"]
        assert found["state"] == state, found
        return found

    def text(self, body):
        return self.client.call("send_text", account=self.account, chat="media", body=body, reply_to=None)["message"]

    def send(self, path, kind, mime):
        media = {"kind": kind, "path": path, "mime": mime}
        message = self.client.call("send_media", account=self.account, chat="media", media=media)["message"]
        assert message["status"] == "pending" and message["id"].startswith("local-"), message
        return message

    def sent(self, message, answer):
        """Waits until a file is sent and the other side says what it got.
        Returns the message as it is then."""
        upload = self.ends(message["id"], "done")
        assert upload["upload"] is True and upload["done"] == upload["total"], upload
        got = arrives(self.client, "media", lambda m: m["outgoing"] and m["status"] == "sent" and m["ts"] == message["ts"])
        said = arrives(self.client, "media", lambda m: m["content"]["type"] == "notice")["content"]["body"]
        assert said == answer, said
        return got["content"]

    def not_sent(self, message, why):
        left = arrives(self.client, "media", lambda m: m["id"] == message["id"] and m["status"] == "failed")
        assert left["error"] == why, left
        return left


def ask(client, method, **params):
    """Sends a request without waiting for its answer; `answer_to` does."""
    rid = client.next
    client.next += 1
    client.file.write(json.dumps({"t": "req", "id": rid, "body": {"method": method, **params}}).encode() + b"\n")
    client.file.flush()
    return rid


def answer_to(client, rid):
    while True:
        frame = client.read()
        if frame["t"] == "res" and frame["id"] == rid:
            return frame["body"]


def samples_arrive(s, other):
    """What comes by itself, and what becomes of the rest. `other`: a second
    connection to the service."""
    c = s.client
    chats = c.call("list_chats", account=s.account)["chats"]
    assert chats[-1]["id"] == "media" and chats[-1]["network"] == "whatsapp", chats
    c.events.clear()
    messages = s.messages()
    assert all(messages[name]["content"].get("path") is None for name in COMES + WAITS + ("m-gone",)), messages
    for name in COMES:
        done = s.ends(name, "done")
        assert done["upload"] is False and done["done"] == done["total"] == messages[name]["content"]["size"], done
    s.ends("m-gone", "gone")
    messages = s.messages()
    for name in COMES:
        content = messages[name]["content"]
        assert os.path.getsize(content["path"]) == content["size"], content
    assert messages["m-gone"]["content"]["state"] == "gone", messages["m-gone"]
    for name in WAITS:
        assert messages[name]["content"].get("path") is None and messages[name]["content"]["state"] == "remote", messages[name]
    assert not any(messages[name].get("played") for name in COMES), messages
    assert c.call("list_transfers")["transfers"] == []

    # One that fails says so, and can be asked for again.
    try:
        c.call("fetch_media", **s.of("m-flaky"))
        raise AssertionError("the report arrives at the second try only")
    except RuntimeError as e:
        assert str(e) == "fetch_media: Connection lost", e
    assert s.ends("m-flaky", "failed")["error"] == "Connection lost"
    assert s.messages()["m-flaky"]["content"]["state"] == "failed"
    c.call("fetch_media", **s.of("m-flaky"))
    c.call("fetch_media", **s.of("m-doc"))
    messages = s.messages()
    with open(messages["m-flaky"]["content"]["path"], "rb") as f:
        assert f.read(5) == b"%PDF-", messages["m-flaky"]
    assert os.path.isfile(messages["m-doc"]["content"]["path"]), messages["m-doc"]

    # A large one is watched, and stopped, which leaves nothing of it.
    c.events.clear()
    asked = ask(other, "fetch_media", **s.of("m-big"))
    seen = [c.wait_event(lambda e: e["event"] == "transfer" and e["transfer"]["message"] == "m-big"
                         and e["transfer"]["done"] > 0)["transfer"] for _ in range(3)]
    assert seen[0]["done"] < seen[1]["done"] < seen[2]["done"] < seen[2]["total"] == 60 << 20, seen
    running = c.call("list_transfers")["transfers"]
    assert [(t["message"], t["state"], t["upload"]) for t in running] == [("m-big", "running", False)], running
    c.call("cancel_transfer", **s.of("m-big"))
    assert answer_to(other, asked) == {"reply": "error", "message": "Cancelled"}
    s.ends("m-big", "cancelled")
    # It does not come by itself after that.
    assert s.messages()["m-big"]["content"]["state"] == "declined"
    assert c.call("list_transfers")["transfers"] == []
    assert not [name for name in os.listdir(s.folder) if name.endswith(".part")], os.listdir(s.folder)
    assert not os.path.exists(os.path.join(s.folder, "Holiday.webm"))

    c.call("mark_played", **s.of("m-voice-1"))
    assert arrives(c, "media", lambda m: m["id"] == "m-voice-1")["played"] is True


def samples_leave(s, own, converter):
    """What the other side gets of what is sent. `own`: a folder of the user
    with the files; `converter`: the name of the program that converts audio."""
    c = s.client
    voice, wav, song = (os.path.join(own, name) for name in ("voice.ogg", "Tone.wav", "song.mp3"))
    before = {path: os.path.getsize(path) for path in (voice, wav, song)}
    c.events.clear()
    got = s.sent(s.send(voice, "voice", "audio/x-opus+ogg"), "Voice message received: Ogg/Opus mono, 7 s")
    assert (got["kind"], got["mime"], got["path"]) == ("voice", "audio/ogg; codecs=opus", voice), got

    # A voice message is one or does not leave, and never as something else.
    c.events.clear()
    message = s.send(wav, "voice", "audio/x-wav")
    if converter:
        got = s.sent(message, "Voice message received: Ogg/Opus mono, 3 s")
        assert os.path.dirname(got["path"]) == os.path.join(s.folder, "outgoing"), got
        assert got["file_name"] == "Tone.ogg" and got["size"] == os.path.getsize(got["path"]) and got["waveform"], got
    else:
        left = s.not_sent(message, NO_CONVERTER)
        assert left["content"]["kind"] == "voice" and left["content"]["path"] == wav, left
        assert s.ends(message["id"], "failed")["error"] == NO_CONVERTER

    # This conversation is one of WhatsApp, which does not play every format.
    c.events.clear()
    got = s.sent(s.send(song, "audio", "audio/x-mp3"), "Audio received: audio/mpeg")
    assert (got["kind"], got["mime"], got["path"]) == ("audio", "audio/mpeg", song), got
    c.events.clear()
    message = s.send(wav, "audio", "audio/x-wav")
    if converter:
        got = s.sent(message, "Audio received: audio/ogg; codecs=opus")
        assert got["kind"] == "audio" and got["file_name"] == "Tone.ogg", got
        # Some networks take the name from the file itself.
        assert got["path"] == os.path.join(s.folder, "outgoing", message["id"], "Tone.ogg"), got
    else:
        got = s.sent(message, "File received: Tone.wav")
        assert (got["kind"], got["mime"], got["path"]) == ("file", "audio/x-wav", wav), got
    assert {path: os.path.getsize(path) for path in before} == before


def upload_is_stopped(s, own):
    """A large file is watched on its way out, and stopped."""
    c = s.client
    large = os.path.join(own, "large.bin")
    with open(large, "wb") as f:
        f.write(bytes(3 << 20))
    c.events.clear()
    message = s.send(large, "file", None)
    seen = [c.wait_event(lambda e: e["event"] == "transfer" and e["transfer"]["message"] == message["id"]
                         and e["transfer"]["done"] > 0)["transfer"] for _ in range(3)]
    assert seen[0]["done"] < seen[1]["done"] < seen[2]["done"] < seen[2]["total"] == 3 << 20, seen
    running = c.call("list_transfers")["transfers"]
    assert [(t["message"], t["state"], t["upload"]) for t in running] == [(message["id"], "running", True)], running
    c.call("cancel_transfer", **s.of(message["id"]))
    s.not_sent(message, "Cancelled")
    s.ends(message["id"], "cancelled")
    time.sleep(0.6)
    c.call("list_transfers")
    assert not any(e["event"] == "messages" and any(m["content"]["type"] == "notice" for m in e["messages"]) for e in c.events), c.events
    assert os.path.isfile(large)
    return large


def slow_converter(directory):
    """Makes a program that converts audio, but takes far too long for it."""
    os.makedirs(directory)
    path = os.path.join(directory, "ffmpeg")
    with open(path, "w") as f:
        f.write('#!/bin/sh\ncase "$*" in\n*-encoders*) echo libopus ;;\n*) exec sleep 60 ;;\nesac\n')
    os.chmod(path, 0o700)


def converting(runtime):
    """The programs at work in a folder that was made to convert a file."""
    found = []
    for pid in filter(str.isdigit, os.listdir("/proc")):
        try:
            if os.readlink(f"/proc/{pid}/cwd").startswith(os.path.join(runtime, "confluence-convert-")):
                found.append(int(pid))
        except OSError:
            pass
    return found


def main():
    daemon = sys.argv[1] if len(sys.argv) > 1 else built("confluenced")
    print("daemon smoke test: running", daemon, flush=True)
    home = tempfile.mkdtemp(prefix="confluence-smoke-", dir="/var/tmp")
    env = {
        "HOME": home,
        "XDG_RUNTIME_DIR": os.path.join(home, "run"),
        "XDG_DATA_HOME": os.path.join(home, "data"),
        "XDG_CACHE_HOME": os.path.join(home, "cache"),
        "XDG_CONFIG_HOME": os.path.join(home, "config"),
        "PATH": os.environ["PATH"],
        "CONFLUENCE_LOG": "info",
        # No session bus: the daemon must run without notifications.
        "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent",
        # Nor does the run depend on the connection of the machine, or start
        # cleaning by itself.
        "CONFLUENCE_METERED": "0",
        "CONFLUENCE_CLEAN_START": "0",
    }
    os.makedirs(env["XDG_RUNTIME_DIR"], mode=0o700)
    sock = os.path.join(env["XDG_RUNTIME_DIR"], "confluence", "daemon.sock")
    proc = start(daemon, env)
    try:
        c = Client(sock)
        assert c.call("hello")["version"] == 1
        assert c.call("list_accounts")["accounts"] == []

        flow = c.call("login", start={"kind": "demo"})["flow"]
        done = c.wait_event(lambda e: e["event"] == "login" and e["flow"] == flow and e["step"]["step"] in ("done", "failed"))
        assert done["step"]["step"] == "done", done
        account = done["step"]["account"]
        c.wait_event(lambda e: e["event"] == "account" and e["account"]["state"]["state"] == "online")

        chats = c.call("list_chats", account=None)["chats"]
        assert [ch["id"] for ch in chats][:3] == ["family", "ana", "luis"], chats
        assert chats[0]["unread"] == 3 and chats[0]["preview"].startswith("Carlos: "), chats[0]

        page = c.call("get_messages", account=account, chat="ana", before=None, limit=2)
        assert len(page["messages"]) == 2 and page["more"] is True
        older = c.call("get_messages", account=account, chat="ana", before=page["messages"][0]["ts"], limit=100)
        assert older["messages"] and older["more"] is False
        whole = c.call("get_messages", account=account, chat="ana", before=None, limit=100)
        assert [m["id"] for m in whole["messages"]] == [m["id"] for m in older["messages"] + page["messages"]], (older, page)

        # A second daemon must refuse to start next to this one.
        second = subprocess.run([daemon], env=env, capture_output=True, timeout=10)
        assert second.returncode == 1 and b"already running" in second.stderr, second

        # History reported while linking is not what the next checks wait for.
        c.events.clear()
        sent = c.call("send_text", account=account, chat="ana", body="hello", reply_to=None)["message"]
        assert sent["status"] == "pending" and sent["id"].startswith("local-")
        c.wait_event(lambda e: e["event"] == "message_removed" and e["message"] == sent["id"])
        echoed = arrives(c, "ana", lambda m: m["outgoing"] and m["content"].get("body") == "hello" and m["status"] == "sent")
        assert echoed["id"] != sent["id"], echoed
        c.wait_event(lambda e: e["event"] == "typing" and e["users"] == ["Ana"])
        arrives(c, "ana", lambda m: m["content"].get("body") == "You said: hello")

        failed = c.call("send_text", account=account, chat="ana", body="/fail", reply_to=None)["message"]
        arrives(c, "ana", lambda m: m["id"] == failed["id"] and m["status"] == "failed")

        c.call("mark_read", account=account, chat="family")
        ev = c.wait_event(lambda e: e["event"] == "chat" and e["chat"]["id"] == "family")
        assert ev["chat"]["unread"] == 0

        assert c.call("load_older", account=account, chat="luis")["more"] is True
        c.wait_event(lambda e: e["event"] == "messages" and e["chat"] == "luis" and len(e["messages"]) == 20)

        call = c.call("call", account=account, action={"action": "start", "chat": "ana", "video": True})["call"]
        c.wait_event(lambda e: e["event"] == "call" and e["call"]["state"]["state"] == "active")
        assert len(c.call("list_calls")["calls"]) == 1
        c.call("call", account=account, action={"action": "hangup", "call": call})
        c.wait_event(lambda e: e["event"] == "call" and e["call"]["state"]["state"] == "ended")
        assert c.call("list_calls")["calls"] == []

        # Stickers: one library for every account.
        assert c.call("list_stickers")["stickers"] == []
        c.events.clear()
        c.call("save_sticker", account=account, chat="family", message="demo-sticker")
        c.wait_event(lambda e: e["event"] == "stickers")
        saved = c.call("list_stickers")["stickers"]
        assert len(saved) == 1 and saved[0]["favorite"] and saved[0]["last_used"] == 0, saved
        with open(saved[0]["path"], "rb") as f:
            head = f.read(12)
        assert head[:4] == b"RIFF" and head[8:] == b"WEBP", head
        # Saving it again adds nothing.
        c.call("save_sticker", account=account, chat="family", message="demo-sticker")
        assert len(c.call("list_stickers")["stickers"]) == 1

        pack = os.path.join(home, "My pack")
        os.makedirs(pack)
        write_png(os.path.join(pack, "red.png"), 40, 20, (220, 30, 30, 255))
        write_png(os.path.join(pack, "blue.png"), 64, 64, (30, 30, 220, 255))
        with open(os.path.join(pack, "notes.txt"), "w") as f:
            f.write("not a picture")
        assert c.call("import_stickers", path=pack)["count"] == 2
        library = c.call("list_stickers")["stickers"]
        assert len(library) == 3 and sum(s.get("pack") == "My pack" for s in library) == 2, library
        blue = next(s for s in library if s.get("pack") == "My pack")
        c.call("set_sticker_favorite", sticker=blue["id"], favorite=True)
        assert sum(s["favorite"] for s in c.call("list_stickers")["stickers"]) == 2

        c.events.clear()
        sent = c.call("send_sticker", account=account, chat="ana", sticker=blue["id"])["message"]
        assert sent["content"]["kind"] == "sticker" and sent["content"]["path"] == blue["path"], sent
        c.wait_event(lambda e: e["event"] == "message_removed" and e["message"] == sent["id"])
        arrives(c, "ana", lambda m: m["outgoing"] and m["content"]["kind"] == "sticker" and m["status"] == "sent")
        library = c.call("list_stickers")["stickers"]
        assert library[0]["id"] == blue["id"] and library[0]["last_used"] > 0, library
        assert c.call("list_chats", account=None)["chats"][0]["id"] == "ana"

        c.call("remove_sticker", sticker=blue["id"])
        assert len(c.call("list_stickers")["stickers"]) == 2 and not os.path.exists(blue["path"])
        try:
            c.call("send_sticker", account=account, chat="ana", sticker=blue["id"])
            raise AssertionError("sending a removed sticker must fail")
        except RuntimeError:
            pass

        # Whether Telegram can link with just a QR code depends on the build.
        assert c.call("telegram_api")["value"] in (True, False)

        # The sticker sync copies what a network lacks, once, and can be undone.
        def sticker(sid):
            return next(s for s in c.call("list_stickers")["stickers"] if s["id"] == sid)

        red = next(s for s in c.call("list_stickers")["stickers"] if s.get("pack") == "My pack")
        assert red["networks"] == [] and saved[0]["id"] != red["id"]
        assert sticker(saved[0]["id"])["networks"] == ["demo"]
        status = c.call("sticker_sync_status")["status"]
        assert status == {"enabled": False, "running": False, "pending": [{"network": "demo", "count": 1}], "copied": 0, "failed": 0, "removing": False, "asked": 0}, status
        c.events.clear()
        assert c.call("set_sticker_sync", enabled=True)["status"]["enabled"] is True
        done = c.wait_event(lambda e: e["event"] == "sticker_sync" and not e["status"]["running"] and e["status"]["copied"] == 1)
        assert done["status"]["pending"] == [{"network": "demo", "count": 0}], done
        copied = sticker(red["id"])
        assert copied["networks"] == ["demo"] and copied["mirrored"] == ["demo"] and not copied["favorite"], copied
        with open(os.path.join(env["XDG_CONFIG_HOME"], "confluence", "daemon.json")) as f:
            assert json.load(f)["sticker_sync"] is True

        # Taken out of a network, a sticker is not copied there again.
        c.call("unfile_sticker", sticker=red["id"], network="demo")
        purged = sticker(red["id"])
        assert purged["networks"] == [] and purged["excluded"] == ["demo"], purged
        assert c.call("sticker_sync_status")["status"]["pending"] == [{"network": "demo", "count": 0}]
        # Until the user puts it back.
        c.events.clear()
        c.call("file_sticker", sticker=red["id"], network="demo", favorite=False)
        c.wait_event(lambda e: e["event"] == "stickers")
        for _ in range(50):
            if sticker(red["id"])["networks"] == ["demo"]:
                break
            time.sleep(0.1)
        back = sticker(red["id"])
        assert back["networks"] == ["demo"] and back["excluded"] == [] and back["mirrored"] == ["demo"], back

        c.events.clear()
        assert c.call("undo_sticker_sync")["status"]["enabled"] is False
        c.wait_event(lambda e: e["event"] == "sticker_sync" and not e["status"]["running"] and e["status"]["copied"] == 0)
        undone = sticker(red["id"])
        assert undone["networks"] == [] and undone["mirrored"] == [], undone
        assert sticker(saved[0]["id"])["networks"] == ["demo"]
        stickers_left = len(c.call("list_stickers")["stickers"])

        try:
            c.call("send_text", account="nope", chat="x", body="x", reply_to=None)
            raise AssertionError("sending from an unknown account must fail")
        except RuntimeError:
            pass

        # Everything must survive a restart.
        stop(proc)
        proc = start(daemon, env)
        c = Client(sock)
        accounts = c.call("list_accounts")["accounts"]
        assert len(accounts) == 1 and accounts[0]["label"] == "demo@localhost", accounts
        chats = c.call("list_chats", account=account)["chats"]
        assert chats[0]["id"] == "ana" and chats[0]["preview"] == "🏷", chats[0]
        # What there was, the text and its answer, the text that failed, the sticker.
        stored = c.call("get_messages", account=account, chat="ana", before=None, limit=100)["messages"]
        assert len(stored) == len(whole["messages"]) + 4, stored
        assert len(c.call("list_stickers")["stickers"]) == stickers_left

        # The files of an account go away with it: what it downloaded, which
        # for the demo is its one sticker, and what a network keeps for its
        # session, which the demo does not have and is put here in its place.
        media = os.path.join(env["XDG_CACHE_HOME"], "confluence", "media", account)
        assert os.path.isfile(os.path.join(media, "sticker.webp")), media
        session = os.path.join(env["XDG_DATA_HOME"], "confluence", "accounts", account)
        os.makedirs(session, exist_ok=True)
        with open(os.path.join(session, "session"), "w") as f:
            f.write("demo")
        c.call("remove_account", account=account)
        assert c.call("list_accounts")["accounts"] == []
        assert c.call("list_chats", account=None)["chats"] == []
        assert not os.path.exists(media) and not os.path.exists(session), (media, session)
        # The library belongs to the user, not to the account that fed it.
        assert len(c.call("list_stickers")["stickers"]) == stickers_left

        mode = os.stat(os.path.join(env["XDG_DATA_HOME"], "confluence", "confluence.db")).st_mode & 0o777
        assert mode == 0o600, oct(mode)

        # From here on, what the settings need. The account again, first.
        flow = c.call("login", start={"kind": "demo"})["flow"]
        done = c.wait_event(lambda e: e["event"] == "login" and e["flow"] == flow and e["step"]["step"] in ("done", "failed"))
        assert done["step"]["step"] == "done", done
        account = done["step"]["account"]
        hello = c.call("hello")
        assert hello["version"] == 1 and "settings" in hello["features"], hello

        # A request the daemon does not know is answered under its own id.
        other = Client(sock)
        other.file.write(b'{"t": "req", "id": 7, "body": {"method": "from_a_newer_client"}}\n')
        other.file.flush()
        answer = other.read()
        while answer["t"] == "ev":
            answer = other.read()
        assert answer["id"] == 7 and answer["body"]["reply"] == "error", answer

        def stored_file():
            with open(os.path.join(env["XDG_CONFIG_HOME"], "confluence", "daemon.json")) as f:
                return json.load(f)

        got = c.call("get_settings")
        assert got["settings"] == DEFAULT_SETTINGS, got["settings"]
        assert got["status"]["metered"] is False and got["status"]["metered_source"] == "environment", got["status"]
        assert "settings" not in stored_file(), stored_file()

        # A change carries only what changes, and everybody hears of it.
        expected = json.loads(json.dumps(DEFAULT_SETTINGS))
        expected["storage"]["images_days"] = 7
        assert c.call("set_settings", changes={"storage": {"images_days": 7}})["settings"] == expected
        for client in (c, other):
            told = client.wait_event(lambda e: e["event"] == "settings" and e["settings"]["storage"]["images_days"] == 7)
            assert told["settings"] == expected and told["status"] == got["status"], told
        expected["playback"]["speed"] = 150
        expected["notifications"]["accounts"] = {account: False}
        changes = {"playback": {"speed": 150}, "notifications": {"accounts": {account: False}}}
        assert other.call("set_settings", changes=changes)["settings"] == expected
        try:
            c.call("set_settings", changes={"playback": {"speed": 200}, "storage": {"images_days": "x"}})
            raise AssertionError("a value of the wrong type must be refused")
        except RuntimeError:
            pass
        assert c.call("get_settings")["settings"] == expected
        assert stored_file() == {"sticker_sync": False, "settings": expected}, stored_file()

        # They are there after a restart; what an account had goes with it.
        stop(proc)
        proc = start(daemon, {**env, "CONFLUENCE_METERED": "1", "CONFLUENCE_HIDE_FEATURES": "settings,search"})
        c = Client(sock)
        assert "settings" not in c.call("hello")["features"]
        got = c.call("get_settings")
        assert got["settings"] == expected and got["status"]["metered"] is True, got
        c.call("remove_account", account=account)
        expected["notifications"]["accounts"] = {}
        told = c.wait_event(lambda e: e["event"] == "settings" and e["settings"]["notifications"]["accounts"] == {})
        assert told["settings"] == expected, told
        assert stored_file()["settings"] == expected, stored_file()

        # From here on, the downloads and the storage, on the settings of the start.
        stop(proc)
        os.remove(os.path.join(env["XDG_CONFIG_HOME"], "confluence", "daemon.json"))
        proc = start(daemon, env)
        c = Client(sock)
        account, note = downloads_and_storage(c, env)
        # What was listened to and what is kept is known after a restart.
        stop(proc)
        proc = start(daemon, env)
        c = Client(sock)
        messages = c.call("get_messages", account=account, chat="ana", before=None, limit=100)["messages"]
        assert next(m for m in messages if m["id"] == note)["played"] is True, messages
        chats = c.call("list_chats", account=account)["chats"]
        assert [ch["id"] for ch in chats if ch.get("keep_media")] == ["family"], chats

        # From here on, the conversation with a file of each kind.
        assert "voice_guard" in c.call("hello")["features"]
        converter = c.call("get_settings")["status"]["voice_converter"]
        assert converter in ("ffmpeg", "gstreamer", None), converter
        if converter is None:
            assert os.environ.get("CONFLUENCE_REQUIRE_TOOLS", "0") in ("", "0"), "no program converts audio here"
            print("daemon smoke test: no program converts audio here, so that is left out")
        s = Samples(c, account, env)
        samples_arrive(s, Client(sock))
        own = os.path.join(home, "own")
        os.makedirs(own)
        messages = s.messages()
        shutil.copy(messages["m-voice-1"]["content"]["path"], os.path.join(own, "voice.ogg"))
        shutil.copy(messages["m-song"]["content"]["path"], own)
        with open(os.path.join(own, "song.mp3"), "wb") as f:
            f.write(b"ID3\x04\0\0\0\0\0\0")
        samples_leave(s, own, converter)
        large = upload_is_stopped(s, own)

        # The other side records a voice message, which comes like any other,
        # and listens to the last one it was sent.
        c.events.clear()
        s.text("/voice")
        note = arrives(c, "media", lambda m: m["id"].startswith("demo-voice-"))
        assert note["content"]["kind"] == "voice" and not note.get("played"), note
        s.ends(note["id"], "done")
        assert os.path.isfile(s.messages()[note["id"]]["content"]["path"])
        voices = [m for m in s.messages().values() if m["outgoing"] and m["content"].get("kind") == "voice" and m["status"] == "sent"]
        assert not any(m.get("played") for m in voices), voices
        s.text("/played")
        assert arrives(c, "media", lambda m: m["outgoing"] and m.get("played"))["id"] == voices[-1]["id"], voices

        # The service ends while it is sending.
        message = s.send(large, "file", None)
        c.wait_event(lambda e: e["event"] == "transfer" and e["transfer"]["message"] == message["id"] and e["transfer"]["done"] > 0)
        there = files_below(s.folder)
        stop(proc)
        proc = start(daemon, {**env, "CONFLUENCE_NO_CONVERTER": "1"})
        c = Client(sock)
        s = Samples(c, account, env)
        messages = s.messages()
        left = messages[message["id"]]
        assert left["status"] == "failed" and left["error"] == "The service stopped before this was sent", left
        assert messages["m-voice-1"]["played"] is True and not messages["m-voice-2"].get("played"), messages

        # What is here is not brought again, and what is brought again takes
        # the place of what there was.
        try:
            c.call("fetch_media", **s.of("m-flaky"))
        except RuntimeError as e:
            raise AssertionError("it was here already") from e
        c.call("drop_media", **s.of("m-doc"))
        c.call("fetch_media", **s.of("m-doc"))
        assert files_below(s.folder) == there, (files_below(s.folder), there)

        # The same without a program that converts audio.
        assert c.call("get_settings")["status"]["voice_converter"] is None
        samples_leave(s, own, None)

        # On a connection that is paid for by its use, less comes by itself.
        freed = c.call("clear_storage", classes=["images", "videos", "voice", "files"], older_than_days=0, account=None)["freed"]
        assert freed > 0 and not [name for name in os.listdir(s.folder) if name in ("photo.jpg", "clip.webm", "voice-a.ogg")]
        stop(proc)
        proc = start(daemon, {**env, "CONFLUENCE_METERED": "1"})
        c = Client(sock)
        s = Samples(c, account, env)
        assert c.call("get_settings")["status"]["metered"] is True
        c.events.clear()
        s.messages()
        for name in ("m-photo", "m-voice-1", "m-voice-2"):
            s.ends(name, "done")
        time.sleep(1)
        messages = s.messages()
        for name in ("m-video", "m-song"):
            assert messages[name]["content"].get("path") is None and messages[name]["content"]["state"] == "remote", messages[name]

        # The service does not wait for a conversion when it stops, and leaves
        # neither the program nor its folder behind.
        stop(proc)
        tools = os.path.join(home, "tools")
        slow_converter(tools)
        proc = start(daemon, {**env, "PATH": tools + os.pathsep + env["PATH"]})
        c = Client(sock)
        s = Samples(c, account, env)
        message = s.send(os.path.join(own, "Tone.wav"), "voice", "audio/x-wav")
        deadline = time.time() + 10
        while not converting(env["XDG_RUNTIME_DIR"]):
            assert time.time() < deadline, "the conversion did not start"
            time.sleep(0.05)
        try:
            stop(proc, 20)
            assert proc.returncode == 0, proc.returncode
            assert converting(env["XDG_RUNTIME_DIR"]) == []
            left = [name for name in os.listdir(env["XDG_RUNTIME_DIR"]) if name.startswith("confluence-convert-")]
            assert left == [], left
        finally:
            for pid in converting(env["XDG_RUNTIME_DIR"]):
                os.kill(pid, signal.SIGKILL)
        proc = start(daemon, env)
        s = Samples(Client(sock), account, env)
        left = s.messages()[message["id"]]
        assert left["status"] == "failed" and left["error"] == "The service stopped before this was sent", left
        print("daemon smoke test: ok")
    finally:
        try:
            if proc.poll() is None:
                stop(proc)
        finally:
            shutil.rmtree(home, ignore_errors=True)


if __name__ == "__main__":
    main()
