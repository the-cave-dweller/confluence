#!/usr/bin/env python3
"""Smoke test of confluenced with the offline demo account.

Starts the daemon in a throwaway HOME, links the demo account, reads chats and
history, sends a message, waits for the echo, restarts the daemon to check
that everything was stored, and removes the account. Then it links it again and
goes through the settings, and once more for the downloads and the storage and
for the conversation that has a file of each kind: what arrives, what is sent,
what is changed, deleted, forwarded and found again, and with and without a
program that converts audio. Then comes what cannot leave at once, which waits
and goes by itself, also after a restart, the conversations of several networks,
a second account, what a network tells of twice or under another name, and the
calls, and last what the switches of the user stop:
muted conversations, paused accounts, and when the service runs at all. Among
them is what is done with whole conversations and with the people in them.

    python3 tests/daemon_smoke.py [path/to/confluenced]

With `CONFLUENCE_NO_CONVERTER=1` the whole run is without such a program.
With `CONFLUENCE_DEMO_LINKING=1` accounts of the networks are linked too, with
nobody at the other end. That takes a daemon that was built without them
(`--no-default-features`): any other is refused, as it would call the networks.
Without a path it runs the daemon that was built last, release or debug, and
says which one. `cargo test` builds neither: run `cargo build` first.
"""

import json
import os
import shutil
import signal
import socket
import struct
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

    def close(self):
        self.file.close()
        self.sock.close()


def write_png(path, width, height, color):
    """Writes a plain RGBA picture; no imaging library is needed for this."""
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
    "accounts": {"connect": {}, "whatsapp":"none", "whatsapp_chats": False, "whatsapp_service":False},
    "calls": {"camera": "last", "last_camera": None, "rotation": {}, "voice_route": None, "video_route": None,
              "microphone": None, "ringtone": True},
    "composer": {"enter_sends": "auto"},
    "interface": {"tab": "all", "unread_only": False, "groups_only": False, "folder": None, "stories": True, "looks": True},
    "lock": {"after_minutes": 5, "whole_program": False},
    "stories": {"notify": False},
}


def start(daemon, env, *args):
    return subprocess.Popen([daemon, *args], env=env)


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


def settles(client, sent):
    """Waits until a message that was sent has its final id, and returns it as
    it is then. There is one of it at every moment: the event that brings the
    final one names the one it takes the place of, which goes right after."""
    chat, local = sent["chat"], sent["id"]
    told = client.wait_event(lambda e: e["event"] == "messages" and e["chat"] == chat
                             and any(m.get("replaces") == local for m in e["messages"]))
    message = next(m for m in told["messages"] if m.get("replaces") == local)
    client.wait_event(lambda e: e["event"] == "message_removed" and e["chat"] == chat and e["message"] == local)
    assert message["id"] != local and message["outgoing"] and message["status"] == "sent", message
    assert message["error"] is None and message["send"] is None, message
    return message


def messages_of(client, account, chat):
    """The messages of a conversation by their ids, the oldest first."""
    page = client.call("get_messages", account=account, chat=chat, before=None, limit=200)
    return {m["id"]: m for m in page["messages"]}


def comes_true(match, why, timeout=10):
    """Looks until `match` gives something, and returns that."""
    deadline = time.time() + timeout
    while not (found := match()):
        assert time.time() < deadline, why
        time.sleep(0.05)
    return found


# What `stage_sends` leaves behind, and how each of them is on its way.
STAGED = {"local-demo-failed": "failed", "local-demo-waiting": "waiting", "local-demo-uploading": "uploading"}


def demo_account(client):
    return next(a["id"] for a in client.call("list_accounts")["accounts"] if a["protocol"] == "demo")


def stage_sends(client, seconds=45):
    """Leaves three messages in the conversation `ana` of the demo account: a
    photo that failed and can be tried again, a text that waits for so many
    seconds, and a photo that is stuck on its way up. They go through the queue
    like those of anybody. Returns them by their ids; `unstage_sends` takes them
    back, and until then the photo that is stuck holds what is written there."""
    account = demo_account(client)

    def send(local, item):
        client.call("send", account=account, chat="ana", item=item, options={"local_id": local})

    def staged():
        messages = messages_of(client, account, "ana")
        there = {local: messages.get(local) for local in STAGED}
        are_so = all(m and m["send"] and m["send"]["phase"] == STAGED[local] for local, m in there.items())
        return there if are_so else None

    with tempfile.TemporaryDirectory(prefix="confluence-staged-", dir="/var/tmp") as folder:
        def photo(name, color, caption):
            path = os.path.join(folder, name)
            write_png(path, 640, 480, color)
            return {"type": "media", "kind": "image", "path": path, "mime": "image/png", "caption": caption}

        send("local-demo-failed", photo("harbour.png", (52, 101, 164, 255), "/fail upload"))
        send("local-demo-waiting", {"type": "text", "body": f"/wait {seconds}"})
        send("local-demo-uploading", photo("lighthouse.png", (206, 92, 0, 255), "/stuck"))
        # The service has copies of its own by then.
        return comes_true(staged, "the messages are not on their way as they should be")


def unstage_sends(client):
    """Takes back what `stage_sends` left, and waits until one can write there
    at once, which takes as long as the text had to wait."""
    account = demo_account(client)
    for local in messages_of(client, account, "ana").keys() & STAGED.keys():
        client.call("delete_message", account=account, chat="ana", message=local, for_everyone=True)
    while True:
        waits = [a.get("send_wait") for a in client.call("list_accounts")["accounts"] if a["id"] == account]
        chats = client.call("list_chats", account=account)["chats"]
        waits += [(chat.get("limits") or {}).get("next_send") for chat in chats if chat["id"] == "ana"]
        left = max(until or 0 for until in waits) / 1000 - time.time()
        if left <= 0:
            return
        time.sleep(min(left + 0.01, 1))


def refused(client, why, method, **params):
    """Asks for something that must be refused, for this reason."""
    try:
        client.call(method, **params)
    except RuntimeError as e:
        assert str(e) == f"{method}: {why}", e
        return
    raise AssertionError(f"{method} must be refused: {why}")


def link_demo(client):
    """Links a demo account, waits until it is connected and returns its id."""
    flow = client.call("login", start={"kind": "demo"})["flow"]
    done = client.wait_event(lambda e: e["event"] == "login" and e["flow"] == flow and e["step"]["step"] in ("done", "failed"))
    assert done["step"]["step"] == "done", done
    account = done["step"]["account"]
    client.wait_event(lambda e: e["event"] == "account" and e["account"]["id"] == account and e["account"]["state"]["state"] == "online")
    return account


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


def link_previews(c, account, env):
    """What a link looks like: nothing while the user does not want it, a card
    that is made up for the link of the demo, and nothing of this device."""
    assert "link_previews" in c.call("hello")["features"]
    links = os.path.join(env["XDG_CACHE_HOME"], "confluence", "links")
    page = c.call("get_messages", account=account, chat="luis", before=None, limit=200)["messages"]
    body = next(m for m in page if m["id"] == "demo-link")["content"]["body"]
    link = body.split()[-1]
    assert link == "https://example.org/", body

    def preview(url):
        return c.call("link_preview", url=url)["preview"]

    def wants(it):
        privacy = c.call("set_settings", changes={"privacy": {"link_previews": it}})["settings"]["privacy"]
        assert privacy["link_previews"] is it, privacy

    assert c.call("get_settings")["settings"]["privacy"]["link_previews"] is False
    assert preview(link) is None and not os.path.exists(links)
    wants(True)
    card = preview(link)
    assert card["url"] == link and card["site"] and card["title"] and card["description"], card
    assert os.path.dirname(card["image"]) == links and os.path.isfile(card["image"]), card
    assert preview("https://example.org") == {**card, "url": "https://example.org"}
    # Nobody is asked here, nor about what is no page.
    with socket.create_server(("127.0.0.1", 0)) as nobody:
        port = nobody.getsockname()[1]
        for url in (f"http://127.0.0.1:{port}/", f"http://localhost:{port}/", f"ftp://127.0.0.1:{port}/", "file:///etc/hostname", "x"):
            assert preview(url) is None, url
        nobody.settimeout(0.2)
        try:
            nobody.accept()
            raise AssertionError("something was asked of this device")
        except TimeoutError:
            pass
    other = next(i for i in c.call("storage_usage")["usage"]["items"] if i["class"] == "other")
    assert other["files"] >= 1 and other["bytes"] >= os.path.getsize(card["image"]), other
    c.call("clear_storage", classes=["other"], older_than_days=0, account=None)
    assert not os.path.exists(card["image"]) and preview(link) == card and os.path.isfile(card["image"])
    wants(False)
    assert preview(link) is None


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


UNCONFIRMED = "The network did not confirm it. It may have arrived"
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

    def copy(self, message, name):
        """Where the service keeps its copy of a file that it was given."""
        return os.path.join(self.folder, "outgoing", message["id"], name)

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
        got = settles(self.client, message)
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
    assert next(chat for chat in chats if chat["id"] == "media")["network"] == "whatsapp", chats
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
    message = s.send(voice, "voice", "audio/x-opus+ogg")
    got = s.sent(message, "Voice message received: Ogg/Opus mono, 7 s")
    assert (got["kind"], got["mime"], got["path"]) == ("voice", "audio/ogg; codecs=opus", s.copy(message, "voice.ogg")), got

    # A voice message is one or does not leave, and never as something else.
    c.events.clear()
    message = s.send(wav, "voice", "audio/x-wav")
    if converter:
        got = s.sent(message, "Voice message received: Ogg/Opus mono, 3 s")
        folder, name = os.path.split(got["path"])
        assert folder == s.copy(message, "")[:-1] and os.listdir(folder) == [name], got
        assert got["file_name"] == "Tone.ogg" and got["size"] == os.path.getsize(got["path"]) and got["waveform"], got
    else:
        left = s.not_sent(message, NO_CONVERTER)
        assert left["content"]["kind"] == "voice" and left["content"]["path"] == wav, left
        assert left["send"]["phase"] == "failed" and left["send"]["code"] == "bad_media", left
        assert s.ends(message["id"], "failed")["error"] == NO_CONVERTER
        # As a file it can leave: it is another message then.
        c.events.clear()
        again = c.call("resend", **s.of(message["id"]), as_file=True)["message"]
        assert again["id"] != message["id"] and again["content"]["kind"] == "audio" and again["status"] == "pending", again
        c.wait_event(lambda e: e["event"] == "message_removed" and e["message"] == message["id"])
        got = s.sent(again, "File received: Tone.wav")
        assert (got["kind"], got["path"]) == ("file", s.copy(again, "Tone.wav")) and message["id"] not in s.messages(), got

    # This conversation is one of WhatsApp, which does not play every format.
    c.events.clear()
    message = s.send(song, "audio", "audio/x-mp3")
    got = s.sent(message, "Audio received: audio/mpeg")
    assert (got["kind"], got["mime"], got["path"]) == ("audio", "audio/mpeg", s.copy(message, "song.mp3")), got
    c.events.clear()
    message = s.send(wav, "audio", "audio/x-wav")
    if converter:
        got = s.sent(message, "Audio received: audio/ogg; codecs=opus")
        assert got["kind"] == "audio" and got["file_name"] == "Tone.ogg", got
        # Some networks take the name from the file itself.
        assert got["path"] == s.copy(message, "Tone.ogg"), got
    else:
        got = s.sent(message, "File received: Tone.wav")
        assert (got["kind"], got["mime"], got["path"]) == ("file", "audio/x-wav", s.copy(message, "Tone.wav")), got
    assert {path: os.path.getsize(path) for path in before} == before


def samples_change(s, own):
    """Answers, changes, deletions, copies, and what is found again."""
    c = s.client
    everybody = {"account": s.account, "chat": "media"}

    # A file can answer a message, as a text can.
    c.events.clear()
    media = {"kind": "voice", "path": os.path.join(own, "voice.ogg"), "mime": "audio/ogg", "reply_to": "m-photo"}
    sent = c.call("send_media", **everybody, media=media)["message"]
    answer = settles(c, sent)
    assert sent["reply_to"] == answer["reply_to"] == "m-photo", answer

    # One's own text can be changed, and nobody else's.
    sent = settles(c, s.text("Helo"))
    c.call("edit_message", **s.of(sent["id"]), body="Hello")
    edited = arrives(c, "media", lambda m: m["id"] == sent["id"] and m.get("edited"))
    assert edited["content"]["body"] == "Hello", edited
    refused(c, "Only your own text messages can be edited", "edit_message", **s.of("m-photo"), body="Hello")

    # It can be deleted for everybody, and here alone.
    c.call("delete_message", **s.of(sent["id"]), for_everyone=True)
    assert s.messages()[sent["id"]]["content"]["type"] == "deleted", s.messages()[sent["id"]]
    c.call("delete_message", **s.of(sent["id"]), for_everyone=False)
    c.wait_event(lambda e: e["event"] == "message_removed" and e["message"] == sent["id"])
    assert sent["id"] not in s.messages()
    refused(c, "no such message", "delete_message", **s.of(sent["id"]), for_everyone=False)
    # What was made, or copied, to send a message goes with it.
    made = os.path.join(s.folder, "outgoing")
    for message in s.messages().values():
        if message["outgoing"] and message["content"].get("kind") == "voice":
            path = message["content"]["path"]
            c.call("delete_message", **s.of(message["id"]), for_everyone=False)
            assert os.path.exists(path) is not path.startswith(made), path
    settles(c, c.call("send_media", **everybody, media=media)["message"])

    # The text, without a difference between capitals and small letters.
    def found(**params):
        page = c.call("search_messages", account=s.account, **params)
        return [m["id"] for m in page["messages"]], page["more"]

    assert found(chat=None, query="sunset", limit=10) == (["m-photo"], False)
    assert found(chat="media", query="SUNSET from", limit=10) == (["m-photo"], False)
    assert found(chat="ana", query="sunset", limit=10) == found(chat=None, query="caption", limit=10) == ([], False)

    # A copy stays a picture with its caption.
    copy = c.call("forward", **s.of("m-photo"), to_account=s.account, to_chat="media")["message"]
    copy = settles(c, copy)
    photos = [m for m in s.messages().values() if m["content"].get("caption") == "Sunset from the roof"]
    assert [m["id"] for m in photos] == ["m-photo", copy["id"]], photos
    first, second = (m["content"]["path"] for m in photos)
    with open(first, "rb") as one, open(second, "rb") as other:
        assert second.startswith(made) and one.read() == other.read(), photos
    assert found(chat=None, query="sunset", limit=1) == ([copy["id"]], True)
    assert found(chat=None, query="sunset", limit=1, before=copy["ts"], before_id=copy["id"]) == (["m-photo"], False)
    refused(c, "Could not forward: the file is no longer available", "forward", **s.of("m-gone"),
            to_account=s.account, to_chat="media")
    c.call("delete_message", **s.of(copy["id"]), for_everyone=False)
    assert os.path.isfile(first) and not os.path.exists(second), copy

    # Every voice message once, the newest first.
    notes, last = [], {}
    while True:
        page = c.call("list_media", **everybody, kinds=["voice"], limit=1, **last)
        notes += page["messages"]
        if not page["more"]:
            break
        last = {"before": notes[-1]["ts"], "before_id": notes[-1]["id"]}
    voices = [m["id"] for m in s.messages().values() if m["content"].get("kind") == "voice"]
    assert [m["id"] for m in notes] == voices[::-1] and {"m-voice-1", "m-voice-2"} < set(voices), (notes, voices)

    # One that fails stays the same message however often it is tried, and says
    # why it failed. An interface from before the queue asks for that with
    # `resend`, and reads the state and the reason of the message alone.
    c.events.clear()
    first = s.text("/fail")
    for method in ("resend", "retry_send"):
        left = s.not_sent(first, UNCONFIRMED)
        assert left["send"]["phase"] == "failed" and left["send"]["code"] == "unconfirmed" and left["send"]["retry"], left
        again = c.call(method, **s.of(first["id"]))["message"]
        assert again["id"] == first["id"] and again["status"] == "pending" and again["error"] is None, again
        assert again["send"]["phase"] == "queued", again
    s.not_sent(first, UNCONFIRMED)
    c.call("delete_message", **s.of(first["id"]), for_everyone=True)
    assert first["id"] not in s.messages()

    # The network may tell of a message before it answers, or without.
    for body in ("/echo-first", "/fail-delivered"):
        c.events.clear()
        sent = s.text(body)
        final = settles(c, sent)
        time.sleep(1)
        same = [m for m in s.messages().values() if m["outgoing"] and m["content"].get("body") == body]
        assert [m["id"] for m in same] == [final["id"]] and same[0]["replaces"] is None, same


def what_waits_goes_by_itself(c, account, folder):
    """What cannot leave at once, or not as one, and what is given twice.
    `folder`: one of the user, for the pictures."""
    luis = {"account": account, "chat": "luis"}

    def send(chat, item, **options):
        return c.call("send", account=account, chat=chat, item=item, options=options)["message"]

    def text(body, chat="luis", **options):
        return send(chat, {"type": "text", "body": body}, **options)

    def mine(chat="luis"):
        return [m for m in messages_of(c, account, chat).values() if m["outgoing"]]

    def now(message, chat="luis"):
        return messages_of(c, account, chat)[message["id"]]

    def pace(chat="luis"):
        return next(ch for ch in c.call("list_chats", account=account)["chats"] if ch["id"] == chat)["limits"]

    assert "outbox" in c.call("hello")["features"]
    # Given twice, as after a connection to the service that broke, it is one.
    c.events.clear()
    first = text("Only once", local_id="local-smoke-once")
    assert first["id"] == "local-smoke-once" and first["status"] == "pending", first
    assert text("Only once", local_id="local-smoke-once")["id"] == first["id"]
    final = settles(c, first)
    assert text("Only once", local_id="local-smoke-once")["id"] == final["id"]
    assert [m["id"] for m in mine() if m["content"].get("body") == "Only once"] == [final["id"]]
    refused(c, "Bad request", "send", **luis, item={"type": "text", "body": "x"}, options={"local_id": "mine"})

    # Without a connection everything waits, and then goes in its order; what
    # is taken back meanwhile does not.
    c.events.clear()
    lost = text("/offline 2")
    state_of_account(c, account, "offline")
    one, never, two = text("One"), text("Never"), text("Two")
    waiting = comes_true(lambda: (now(lost)["send"] or {}).get("phase") == "waiting" and now(lost), "nothing waits")
    assert waiting["send"]["code"] == "offline" and waiting["status"] == "pending" and waiting["error"] is None, waiting
    for behind in (one, never, two):
        behind = now(behind)
        assert behind["status"] == "pending" and behind["send"]["phase"] in ("queued", "waiting"), behind
    c.call("delete_message", **luis, message=never["id"], for_everyone=False)
    c.wait_event(lambda e: e["event"] == "message_removed" and e["message"] == never["id"])
    state_of_account(c, account, "online")
    settled = [settles(c, message)["id"] for message in (lost, one, two)]
    bodies = [m["content"].get("body") for m in mine()]
    assert bodies[-3:] == ["/offline 2", "One", "Two"] and "Never" not in bodies, bodies
    assert [m["id"] for m in mine()][-3:] == settled

    # The network may ask to wait, and says for how long.
    c.events.clear()
    began = time.time()
    slow = text("/wait 2")
    waiting = comes_true(lambda: (now(slow)["send"] or {}).get("phase") == "waiting" and now(slow), "it does not wait")
    assert waiting["send"]["code"] == "slow_mode" and waiting["send"]["at"] > began * 1000, waiting
    assert pace()["next_send"] > began * 1000 + 1500, pace()
    settles(c, slow)
    assert time.time() - began >= 2
    # Or there is a pace that a conversation has for everybody.
    assert pace("tg-stargazers")["slow_mode"] == 10, pace("tg-stargazers")
    settles(c, text("Clear skies", chat="tg-stargazers"))
    assert comes_true(lambda: pace("tg-stargazers").get("next_send"), "one could write at once") > time.time() * 1000 + 5000

    # Two pictures as one, and one text as two.
    c.events.clear()
    items = []
    for name, color in (("one.png", (200, 30, 30, 255)), ("two.png", (30, 30, 200, 255))):
        write_png(os.path.join(folder, name), 64, 48, color)
        items.append({"kind": "image", "path": os.path.join(folder, name), "mime": "image/png"})
    items[0]["caption"] = "Red and blue"
    sent = send("luis", {"type": "album", "items": items})
    pictures = [m for m in mine() if m["content"].get("mime") == "image/png"]
    assert len(pictures) == 2 and pictures[0]["id"] == sent["id"] and {m["album"] for m in pictures} == {sent["id"]}, pictures
    for picture in pictures:
        settles(c, picture)
    pictures = [m for m in mine() if m["content"].get("mime") == "image/png"]
    assert [m["content"]["caption"] for m in pictures] == ["Red and blue", None], pictures
    assert len({m["album"] for m in pictures}) == 1 and {m["status"] for m in pictures} == {"sent"}, pictures

    limit = pace("tg-old-flat")["text"]
    words = " ".join(f"word{n}" for n in range(limit // 6))
    assert limit < len(words) < 2 * limit, len(words)
    before = len(mine("tg-old-flat"))
    sent = text(words, chat="tg-old-flat")
    parts = mine("tg-old-flat")[before:]
    assert len(parts) == 2 and parts[0]["id"] == sent["id"] and all(len(m["content"]["body"]) <= limit for m in parts), parts
    for part in parts:
        settles(c, part)
    assert " ".join(m["content"]["body"] for m in mine("tg-old-flat")[before:]) == words

    # One that arrived although nobody said so, and is tried again.
    c.events.clear()
    unsure = text("/fail-delivered")
    left = arrives(c, "luis", lambda m: m["id"] == unsure["id"] and m["status"] == "failed")
    assert left["error"] == UNCONFIRMED and left["send"]["retry"] is True, left
    assert c.call("retry_send", **luis, message=unsure["id"])["message"]["id"] == unsure["id"]
    final = settles(c, unsure)
    time.sleep(1.5)
    assert [m["id"] for m in mine() if m["content"].get("body") == "/fail-delivered"] == [final["id"]], mine()


def stage_sends_gives_the_three_states(c, account):
    before = messages_of(c, account, "ana")
    staged = stage_sends(c, 4)
    failed, waiting, uploading = (staged[local]["send"] for local in STAGED)
    assert (failed["code"], failed["retry"], staged["local-demo-failed"]["status"]) == ("upload", True, "failed"), failed
    assert waiting["code"] == "slow_mode" and waiting["at"] > time.time() * 1000, waiting
    photo = staged["local-demo-uploading"]
    assert photo["status"] == "pending" and os.path.isfile(photo["content"]["path"]), photo
    size = photo["content"]["size"]
    up = [t for t in c.call("list_transfers")["transfers"] if t["message"] == photo["id"]]
    assert len(up) == 1 and up[0]["upload"] is True and (up[0]["done"], up[0]["total"]) == (size * 2 // 5, size), up
    unstage_sends(c)
    assert messages_of(c, account, "ana") == before and not os.path.exists(photo["content"]["path"])
    assert c.call("list_transfers")["transfers"] == []
    # They can be there once more, and one can write again.
    assert stage_sends(c, 3).keys() == STAGED.keys()
    unstage_sends(c)
    settles(c, c.call("send_text", account=account, chat="ana", body="and on", reply_to=None)["message"])


def photos_have_their_time(s, env):
    """The files of a kind go when the user gives them so many days."""
    c = s.client
    path = s.messages()["m-photo"]["content"]["path"]
    voices = {m["content"]["path"] for m in s.messages().values() if m["content"].get("kind") == "voice"}
    before = c.call("get_settings")["settings"]
    old = time.time() - 10 * 86400
    os.utime(path, (old, old))
    c.events.clear()
    after = c.call("set_settings", changes={"storage": {"images_days": 7}})["settings"]
    assert after == {**before, "storage": {**before["storage"], "images_days": 7}}, after
    assert c.wait_event(lambda e: e["event"] == "media_removed")["files"] == 1
    assert not os.path.exists(path)
    assert all(os.path.isfile(voice) for voice in voices), voices
    with open(os.path.join(env["XDG_CONFIG_HOME"], "confluence", "daemon.json")) as f:
        stored = json.load(f)
    assert stored["settings"]["storage"]["images_days"] == 7, stored
    # Its message says so, and it comes back when it is shown.
    c.events.clear()
    gone = s.messages()["m-photo"]["content"]
    assert gone["path"] is None and gone["state"] == "remote", gone
    s.ends("m-photo", "done")
    c.call("set_settings", changes={"storage": {"images_days": 0}})


def networks_and_accounts(c, account):
    """The conversations of the networks behind the demo account, those of a
    second one, and messages that answer others of long ago."""
    assert {"replaces", "resend", "edit", "forward", "search", "recording"} <= set(c.call("hello")["features"])
    chats = {chat["id"]: chat for chat in c.call("list_chats", account=account)["chats"]}
    networks = {name: chat.get("network") for name, chat in chats.items()}
    assert networks == {"ana": None, "family": None, "luis": None, "media": "whatsapp", "wa-marta": "whatsapp",
                        "wa-neighbours": "whatsapp", "tg-stargazers": "telegram", "tg-old-flat": "telegram",
                        "sg-noor": "signal", "broken": None, "wa-15550126": "whatsapp", "wa-photos": "whatsapp"}, networks
    assert chats["wa-neighbours"]["unread"] == 4 and chats["wa-neighbours"]["kind"] == "group", chats["wa-neighbours"]
    for state, name in (("pinned", "wa-marta"), ("muted", "tg-stargazers"), ("archived", "tg-old-flat")):
        assert [chat["id"] for chat in chats.values() if chat.get(state)] == [name], (state, chats)
    bridges = c.call("list_accounts")["accounts"][0]["bridges"]
    assert [(b["network"], b["connected"]) for b in bridges] == [("whatsapp", True), ("telegram", True), ("signal", False)], bridges
    assert bridges[2]["detail"], bridges

    second = link_demo(c)
    others = c.call("list_chats", account=second)["chats"]
    assert second != account and len(others) == 5 and not {chat["id"] for chat in others} & set(chats), others
    c.call("remove_account", account=second)
    assert {chat["id"] for chat in c.call("list_chats", account=None)["chats"]} == set(chats)

    def of_ana():
        page = c.call("get_messages", account=account, chat="ana", before=None, limit=200)
        return {m["id"]: m for m in page["messages"]}

    answers = [m["reply_to"] for m in of_ana().values() if m.get("reply_to")]
    assert answers == ["demo-old", "demo-old", "demo-lost"], answers
    # Each conversation has its own pages.
    assert c.call("load_older", account=account, chat="luis")["more"] is True
    assert c.call("load_older", account=account, chat="ana")["more"] is True
    assert "demo-old" not in of_ana()
    assert c.call("load_older", account=account, chat="ana")["more"] is True
    old = of_ana()["demo-old"]
    assert old["content"]["kind"] == "image" and old["ts"] < min(m["ts"] for m in of_ana().values() if m.get("reply_to")), old


def one_message_is_one_bubble(c, account, sock):
    """What a network tells late, twice, in parts, under another name, or in a
    kind that not every interface knows."""
    assert "identity" in c.call("hello")["features"]

    def held(chat):
        return c.call("get_messages", account=account, chat=chat, before=None, limit=200)["messages"]

    def say(chat, body):
        return settles(c, c.call("send_text", account=account, chat=chat, body=body, reply_to=None)["message"])

    def quality_of(m):
        return m["content"].get("quality", "standard")

    def is_over(message):
        return lambda e: e["event"] == "transfer" and e["transfer"]["message"] == message and e["transfer"]["state"] == "done"

    # Two albums with a word of somebody else between them, and one of files.
    albums = [m.get("album") for m in held("wa-photos")]
    assert albums == [None] + ["demo-four"] * 4 + [None] + ["demo-two"] * 2 + ["demo-files"] * 2, albums
    # A photo, and later its better copy, which stands where the photo stood.
    c.wait_event(is_over("demo-plain-1"))
    before = held("wa-photos")
    plain = before[0]
    assert plain["id"] == "demo-plain-1" and quality_of(plain) == "standard", plain
    small = plain["content"]["path"]
    assert os.path.isfile(small), plain
    c.events.clear()
    said = say("wa-photos", "/hd")
    better = arrives(c, "wa-photos", lambda m: quality_of(m) == "hd")
    assert better["id"] == plain["id"] and better["ts"] == plain["ts"] and better["content"]["width"] == 1280, better
    # The plain file is shown until the better one is here, and then it goes.
    assert better["content"]["path"] == small, better
    c.wait_event(is_over(plain["id"]))
    after = held("wa-photos")
    assert [m["id"] for m in after] == [m["id"] for m in before] + [said["id"]], after
    assert after[0]["content"]["path"].endswith("photo.jpg") and after[0]["content"]["path"] != small, after[0]
    end = time.time() + 10
    while os.path.exists(small) and time.time() < end:
        time.sleep(0.1)
    assert not os.path.exists(small), after[0]
    # It was told of twice, and heard of once: the rest is about its download.
    time.sleep(0.5)
    c.call("hello")
    again = [m for e in c.events if e["event"] == "messages" and e["chat"] == "wa-photos" for m in e["messages"]
             if quality_of(m) == "hd" and m["content"].get("path") == small]
    assert again == [] and not any(e["event"] == "message_removed" for e in c.events), again

    # The parts of an album come one by one, and none disturbs the others.
    c.events.clear()
    say("wa-photos", "/album")
    parts = []
    while len(parts) < 3:
        known = [part["id"] for part in parts]
        parts.append(arrives(c, "wa-photos", lambda m: m.get("album") and m["ts"] > said["ts"] and m["id"] not in known))
    assert len({part["album"] for part in parts}) == 1, parts
    assert [m["id"] for m in held("wa-photos")][-3:] == [part["id"] for part in parts]
    line = next(chat for chat in c.call("list_chats", account=account)["chats"] if chat["id"] == "wa-photos")["preview"]
    assert line == "Olga: 📷 One, two, three", line

    # What says the same as what is known is no news.
    for part in parts:
        c.wait_event(is_over(part["id"]))
    chats = c.call("list_chats", account=account)["chats"]
    c.events.clear()
    c.call("reconnect_account", account=account)
    state_of_account(c, account, "connecting", "online")
    time.sleep(0.5)
    assert c.call("list_chats", account=account)["chats"] == chats
    told = [e for e in c.events if e["event"] in ("chat", "messages", "chat_removed", "message_removed")]
    assert told == [], told

    # A number turns out to be somebody: one conversation, which goes on.
    before = held("wa-15550126")
    c.call("set_draft", account=account, chat="wa-15550126", text="See you on")
    c.events.clear()
    sent = c.call("send_text", account=account, chat="wa-15550126", body="/rename", reply_to=None)["message"]
    renamed = c.wait_event(lambda e: e["event"] == "chat_renamed")
    assert renamed["old"] == "wa-15550126" and renamed["chat"]["id"] == "wa-otto" and renamed["chat"]["name"] == "Otto", renamed
    c.wait_event(lambda e: e["event"] == "chat" and e["chat"]["id"] == "wa-otto" and e["chat"].get("replaces") == "wa-15550126")
    c.wait_event(lambda e: e["event"] == "chat_removed" and e["chat"] == "wa-15550126")
    settled = settles(c, {**sent, "chat": "wa-otto"})
    names = [chat["id"] for chat in c.call("list_chats", account=account)["chats"]]
    assert sorted(names) == sorted("wa-otto" if chat["id"] == "wa-15550126" else chat["id"] for chat in chats), names
    assert [m["id"] for m in held("wa-otto")] == [m["id"] for m in before] + [settled["id"]]
    assert held("wa-15550126") == []

    # Whoever does not know a kind of message reads what it is.
    old, new = Client(sock), Client(sock)
    old.call("hello")
    new.call("hello", understands=["kinds"])
    say("wa-photos", "/poll")
    question = "When do we go to the lake?"
    readable = {"type": "unsupported", "description": f"Poll: {question}"}
    line = arrives(old, "wa-photos", lambda m: m["content"]["type"] not in ("text", "media"))
    assert line["content"] == readable, line
    poll = arrives(new, "wa-photos", lambda m: m["content"]["type"] == "poll")
    assert poll["id"] == line["id"] and poll["content"]["question"] == question and len(poll["content"]["options"]) == 2, poll
    for client, kind in ((old, "unsupported"), (new, "poll")):
        last = client.call("get_messages", account=account, chat="wa-photos", before=None, limit=1)["messages"][0]
        assert last["id"] == poll["id"] and last["content"]["type"] == kind, last
        client.close()


# What ends a call of the demo account, by the word it is asked for with.
ENDINGS = {"busy": "busy", "declined": "declined", "missed": "missed", "lost": "connection_lost", "failed": "failed",
           "elsewhere": "elsewhere", "noaudio": "no_audio"}


def calls_go_as_told(c, account):
    """Every call that a text can ask for, and the pictures of one."""
    def say(body):
        c.call("send_text", account=account, chat="ana", body=body, reply_to=None)

    def act(action, call):
        c.call("call", account=account, action={"action": action, "call": call})

    def call(match):
        return c.wait_event(lambda e: e["event"] == "call" and match(e["call"]))["call"]

    def state(name, call_id=None):
        return lambda one: one["state"]["state"] == name and call_id in (None, one["id"])

    c.events.clear()
    for word in ENDINGS:
        say(f"/call {word}")
    placed = [call(state("dialing"))["id"] for _ in ENDINGS]
    for call_id, reason in zip(placed, ENDINGS.values()):
        ended = call(state("ended", call_id))
        assert ended["ended"] == ended["state"]["reason"] == reason and ended["chat"] == "ana", ended

    say("/call connecting")
    stuck = call(state("connecting"))["id"]
    act("hangup", stuck)
    assert call(state("ended", stuck))["ended"] == "hangup"
    say("/call reconnecting")
    falters = call(state("active"))["id"]
    call(lambda one: state("active", falters)(one) and one["reconnecting"])
    call(lambda one: state("active", falters)(one) and not one["reconnecting"])
    act("hangup", falters)
    assert call(state("ended", falters))["ended"] == "hangup"

    # The other side calls, and shows what the camera here sees.
    say("/videocall")
    ringing = call(state("ringing"))
    assert ringing["outgoing"] is False and ringing["video"] is True and not ringing.get("video_socket"), ringing
    act("accept", ringing["id"])
    path = call(state("active", ringing["id"]))["video_socket"]
    assert os.stat(path).st_mode & 0o777 == 0o600, path
    with socket.socket(socket.AF_UNIX) as camera:
        camera.settimeout(10)
        camera.connect(path)
        stream = camera.makefile("rb")

        def packet():
            kind, when, length = struct.unpack(">BQI", stream.read(13))
            return kind, when, stream.read(length)

        key, delta, key_wanted = 1, 0, 2
        assert packet() == (key_wanted, 0, b"")
        for sent in ((key, 40, b"\0\0\0\1\x67" * 100), (delta, 80, b"\0\0\0\1\x41")):
            camera.sendall(struct.pack(">BQI", sent[0], sent[1], len(sent[2])) + sent[2])
            assert packet() == sent
    act("hangup", ringing["id"])
    assert call(state("ended", ringing["id"]))["ended"] == "hangup"
    assert c.call("list_calls")["calls"] == [] and not os.path.exists(path)


def upload_is_stopped(s, own):
    """A large file is watched on its way out, and stopped. What waits behind
    it leaves then, but for a text that was deleted meanwhile."""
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
    regretted, kept = s.text("Regretted"), s.text("Kept")
    c.call("delete_message", **s.of(regretted["id"]), for_everyone=True)
    c.call("cancel_transfer", **s.of(message["id"]))
    s.not_sent(message, "Cancelled")
    s.ends(message["id"], "cancelled")
    settles(c, kept)
    said = arrives(c, "media", lambda m: (m["content"].get("body") or "").startswith("You said: "))
    assert said["content"]["body"] == "You said: Kept", said
    assert not any(m["content"].get("body") == "Regretted" for m in s.messages().values())
    assert not any(e["event"] == "messages" and any(m["content"]["type"] == "notice" for m in e["messages"]) for e in c.events), c.events
    assert os.path.isfile(large)
    return large


def chats_are_muted(c, account):
    """The demo mutes a conversation as a network does, and ends that itself."""
    def mute(until, chat="ana"):
        c.events.clear()
        c.call("set_chat_muted", account=account, chat=chat, until=until)
        return told(until is not None)

    def told(muted):
        return c.wait_event(lambda e: e["event"] == "chat" and e["chat"]["id"] == "ana" and e["chat"]["muted"] is muted)["chat"]

    def ana():
        return next(chat for chat in c.call("list_chats", account=account)["chats"] if chat["id"] == "ana")

    assert "mute" in c.call("hello")["features"]
    assert c.call("list_accounts")["accounts"][0]["features"]["mute"] is True
    assert mute(0).get("muted_until") is None and ana()["muted"] is True
    assert mute(None).get("muted_until") is None and ana()["muted"] is False
    soon = int(time.time() * 1000) + 1500
    assert mute(soon)["muted_until"] == soon and ana()["muted"] is True
    # The time passes.
    assert told(False).get("muted_until") is None and time.time() * 1000 >= soon and ana()["muted"] is False
    refused(c, "no such chat", "set_chat_muted", account=account, chat="nobody", until=0)


def people_and_their_chats(c, account):
    """What is done with a conversation as a whole, and with who is in it."""
    def ask(method, chat, **params):
        return c.call(method, account=account, chat=chat, **params)

    def chats():
        return {chat["id"]: chat for chat in c.call("list_chats", account=account)["chats"]}

    def names_for_admins(chat):
        return sorted(name for name in chats()[chat]["caps"] if name.startswith("admin."))

    def administer(what, **params):
        return ask("administer", "family", action={"do": what, **params})["result"]

    def members():
        return {m["id"]: m for m in ask("chat_details", "family")["details"]["members"]}

    assert {"chats", "contacts", "details", "caps", "chat_actions"} <= set(c.call("hello")["features"])
    # Who there is, and a conversation with somebody new.
    contacts = c.call("list_contacts", account=account, query=None)["contacts"]
    assert len(contacts) > 10 and all(contact["account"] == account for contact in contacts), contacts
    found = c.call("list_contacts", account=account, query="mart")["contacts"]
    assert [(contact["name"], contact.get("chat")) for contact in found] == [("Marta", "wa-marta")], found
    chat = c.call("start_chat", account=account, contact="bruno")["chat"]
    assert chat["name"] == "Bruno" and chats()["bruno"]["kind"] == "direct", chat
    settles(c, ask("send_text", "bruno", body="hello", reply_to=None)["message"])
    details = ask("chat_details", "luis")["details"]
    assert details["last_seen"] < time.time() * 1000 and details["chat"] == "luis", details

    # A group one administers, and one where one is a member.
    assert names_for_admins("family") == ["admin.add", "admin.description", "admin.name", "admin.remove", "admin.roles"]
    assert names_for_admins("wa-neighbours") == []
    refused(c, "Not supported in this chat", "administer", account=account, chat="wa-neighbours", action={"do": "rename", "name": "Mine"})
    result = administer("add", users=["olga", "vera"])
    assert [contact["name"] for contact in result["invite"]] == ["Vera"], result
    administer("role", user="olga", role="admin")
    administer("remove", users=["carlos"])
    administer("rename", name="The family")
    people = members()
    assert people["olga"]["admin"] is True and not {"vera", "carlos"} & set(people) and chats()["family"]["name"] == "The family", people
    refused(c, "Not supported by this service", "administer", account=account, chat="family", action={"do": "role", "user": "olga", "role": "owner"})
    group = c.call("create_group", account=account, name="Trip", members=["ana", "luis"])["chat"]
    assert group["kind"] == "group" and len(ask("chat_details", group["id"])["details"]["members"]) == 3, group

    # The chat list.
    ask("set_chat_pinned", "luis", pinned=True)
    ask("set_chat_archived", "luis", archived=True)
    luis = chats()["luis"]
    assert luis["pinned"] is True and luis["archived"] is True, luis
    for chat in ("luis", "sg-noor"):
        ask("set_chat_unread", chat, unread=True)
        assert chats()[chat]["marked_unread"] is True, chat
    ask("mark_read", "luis")
    assert not chats()["luis"].get("marked_unread")
    ask("set_chat_archived", "luis", archived=False)

    c.events.clear()
    ask("clear_chat", "wa-marta")
    c.wait_event(lambda e: e["event"] in ("message_removed", "chat_removed") and e["chat"] == "wa-marta")
    assert ask("get_messages", "wa-marta", before=None, limit=10)["messages"] == [] and "wa-marta" in chats()
    ask("leave_chat", "wa-neighbours", delete=False)
    left = chats()["wa-neighbours"]
    assert left["membership"] == "left" and ask("get_messages", "wa-neighbours", before=None, limit=10)["messages"], left
    ask("leave_chat", group["id"], delete=True)
    ask("delete_chat", "tg-old-flat")
    c.wait_event(lambda e: e["event"] == "chat_removed" and e["chat"] == "tg-old-flat")
    assert not {group["id"], "tg-old-flat"} & set(chats())

    c.call("set_blocked", account=account, user="bruno", blocked=True)
    assert chats()["bruno"]["blocked"] is True
    refused(c, "You blocked this contact", "send_text", account=account, chat="bruno", body="hello?", reply_to=None)
    c.call("set_blocked", account=account, user="bruno", blocked=False)
    assert not chats()["bruno"].get("blocked")

    step = ask("report", "tg-stargazers", messages=["demo-wide-file"])["step"]
    assert not step.get("done") and [option[0] for option in step["options"]] == ["spam", "other"], step
    step = ask("report", "tg-stargazers", messages=["demo-wide-file"], option="other")["step"]
    assert step["ask_text"] is True, step
    step = ask("report", "tg-stargazers", messages=["demo-wide-file"], option="other", text="It is not a telescope")["step"]
    assert step["done"] is True, step
    assert ask("report", "media", messages=[], block=True)["step"]["done"] is True
    assert chats()["media"]["blocked"] is True
    c.call("set_blocked", account=account, user="media", blocked=False)

    refused(c, "Connection lost", "load_older", account=account, chat="broken")
    ask("set_draft", "luis", text="half a sent")
    ask("set_draft", "wa-marta", text="written here")
    assert chats()["luis"]["draft"] == "half a sent"


def chats_are_as_they_were_left(c, account):
    """After a restart."""
    chats = {chat["id"]: chat for chat in c.call("list_chats", account=account)["chats"]}
    assert chats["luis"]["draft"] == "half a sent" and chats["wa-marta"]["draft"] == "written here", chats
    assert chats["sg-noor"]["marked_unread"] is True and chats["luis"]["pinned"] is True, chats
    assert chats["wa-neighbours"]["membership"] == "left" and "tg-old-flat" not in chats, chats


def accounts_are_linked(c):
    """The steps of linking an account of each network. Returns the accounts."""
    def link(start, *answers):
        c.events.clear()
        flow = c.call("login", start=start)["flow"]
        shown, answers = [], list(answers)
        while True:
            step = c.wait_event(lambda e: e["event"] == "login" and e["flow"] == flow, 20)["step"]
            if step["step"] == "need_input":
                shown.append(step["prompt"])
                c.call("login_input", flow=flow, text=answers.pop(0))
            elif step["step"] in ("show_qr", "show_pair_code"):
                shown.append(step)
            elif step["step"] in ("done", "failed"):
                return shown, step

    linked = []
    shown, end = link({"kind": "whatsapp_qr"})
    assert len(shown) == 1 and shown[0]["data"], shown
    linked.append(end["account"])
    shown, end = link({"kind": "whatsapp_code", "phone": "+1 555 0111"})
    assert len(shown) == 1 and len(shown[0]["code"]) == 8 and shown[0]["valid_ms"] == 60000, shown
    linked.append(end["account"])
    shown, end = link({"kind": "whatsapp_code", "phone": "+1 555 0110"})
    assert shown == [] and end["message"] == "the demo does not link a number that ends in 0", end
    shown, end = link({"kind": "telegram", "phone": ""}, "+1 555 0112", "12345")
    assert shown == ["Enter your phone number with its country code", "Enter the code Telegram sent to your other devices"], shown
    linked.append(end["account"])
    shown, end = link({"kind": "matrix_password", "homeserver": "", "user": "", "password": ""}, "example.org", "anything")
    assert shown == ["Enter the address of your server", "Enter your password"], shown
    linked.append(end["account"])
    known = {a["id"]: (a["protocol"], a["label"]) for a in c.call("list_accounts")["accounts"]}
    assert [known[account] for account in linked] == [("whatsapp", "+1 555 0142"), ("whatsapp", "+1 555 0111"),
                                                      ("telegram", "+1 555 0112"), ("matrix", "@demo:example.org")], known
    return linked


def state_of_account(c, account, *states):
    """Waits for the account to go through these states, one after the other,
    and returns the last one."""
    for name in states:
        told = c.wait_event(lambda e: e["event"] == "account" and e["account"]["id"] == account and e["account"]["state"]["state"] == name)
    return told["account"]["state"]


def account_changes_its_state(c, account):
    """Every state an account can be in, and a connection that is made anew."""
    def say(body):
        c.call("send_text", account=account, chat="luis", body=body, reply_to=None)

    c.events.clear()
    say("/error The server is asleep")
    assert state_of_account(c, account, "error")["message"] == "The server is asleep"
    c.call("reconnect_account", account=account)
    state_of_account(c, account, "connecting", "online")
    say("/logout")
    state_of_account(c, account, "needs_login")
    # That is not mended by connecting again.
    c.call("reconnect_account", account=account)
    state_of_account(c, account, "connecting", "needs_login")
    say("/online")
    state_of_account(c, account, "online")
    began = time.time()
    c.call("reconnect_account", account=account)
    state_of_account(c, account, "connecting", "online")
    assert time.time() - began >= 0.9
    refused(c, "no such account", "reconnect_account", account="demo-9")


def account_is_paused(c, account):
    """Its history stays, and nothing else."""
    c.events.clear()
    c.call("set_settings", changes={"accounts": {"connect": {account: False}}})
    state_of_account(c, account, "offline")
    assert_paused(c, account)


def assert_paused(c, account):
    known = c.call("list_accounts")["accounts"]
    assert [a["state"]["state"] for a in known if a["id"] == account] == ["offline"], known
    assert c.call("get_messages", account=account, chat="ana", before=None, limit=5)["messages"]
    paused = "The account is paused"
    refused(c, paused, "send_text", account=account, chat="ana", body="hello", reply_to=None)
    refused(c, paused, "reconnect_account", account=account)
    refused(c, paused, "set_chat_muted", account=account, chat="ana", until=0)


def own_stickers_are_wanted(c, account):
    """The stickers an account has on its network come only when they may."""
    def known():
        return {sticker["id"] for sticker in c.call("list_stickers")["stickers"]}

    before = known()
    c.call("set_settings", changes={"stickers": {"import": False}})
    c.events.clear()
    c.call("send_text", account=account, chat="luis", body="/stickers", reply_to=None)
    c.call("reconnect_account", account=account)
    state_of_account(c, account, "connecting", "online")
    time.sleep(1)
    assert known() == before
    c.call("save_sticker", account=account, chat="family", message="demo-sticker")
    saved = known()
    assert saved >= before
    c.events.clear()
    c.call("set_settings", changes={"stickers": {"import": True}})
    deadline = time.time() + 10
    while len(known()) < len(saved) + 2:
        assert time.time() < deadline, "the stickers of the account did not come"
        time.sleep(0.05)
    assert len(known()) == len(saved) + 2


def pack_of(c, title):
    return next((p for p in c.call("list_sticker_packs")["packs"] if p["title"] == title), None)


def pack_state(c, title, network):
    pack = pack_of(c, title)
    return next((on["state"] for on in pack["on"] if on["network"] == network), None) if pack else None


def pack_becomes(c, title, network, state, timeout=10):
    comes_true(lambda: pack_state(c, title, network) == state, f"{title} is not {state} on {network}", timeout)
    return pack_of(c, title)


def stickers_of_pack(c, title):
    pack = pack_of(c, title)["id"]
    return [s for s in c.call("list_stickers")["stickers"] if s.get("pack_id") == pack]


def packs_are_known(c, account, home):
    """Sticker packs: the list, what one brings, on and off a network by
    themselves and by the folder, and a sync that leaves out what it must."""
    assert "packs" in c.call("hello")["features"]
    caps = next(a["caps"] for a in c.call("list_accounts")["accounts"] if a["id"] == account)
    assert {"packs", "packs.own"} <= set(caps), caps
    # What the user imported is in packs already.
    before = c.call("list_sticker_packs")
    assert [p["title"] for p in before["packs"]] == ["My pack"] and all(f["fixed"] for f in before["folders"]), before

    c.events.clear()
    c.call("send_text", account=account, chat="ana", body="/packs", reply_to=None)
    c.wait_event(lambda e: e["event"] == "sticker_packs")
    pack_becomes(c, "Shapes", "demo", "excluded")
    known = c.call("list_sticker_packs")
    packs = {p["title"]: p for p in known["packs"]}
    assert set(packs) == {"My pack", "Weather", "Fruit", "Shapes"}, known
    assert [(packs[title]["have"], packs[title]["count"]) for title in ("Weather", "Fruit", "Shapes")] == [(6, 6), (0, 6), (6, 6)], packs
    assert packs["Fruit"]["origin"] == "telegram" and packs["Shapes"].get("origin") is None, packs
    assert all(os.path.isfile(p["icon"]) for p in packs.values()), packs
    mine = [f for f in known["folders"] if not f["fixed"]]
    assert [f["name"] for f in mine] == ["For work"], known["folders"]
    folder = mine[0]["id"]
    assert {title: p["folder"] for title, p in packs.items()} == {
        "My pack": "imported", "Weather": folder, "Fruit": "installed", "Shapes": "imported"}, packs
    assert all(len(s["keywords"]) == 1 for s in stickers_of_pack(c, "Weather"))

    # One comes a sticker at a time, which another window sees as it does.
    fruit = packs["Fruit"]["id"]
    seen = []
    other = Client(c.sock.getpeername())
    try:
        body = {"method": "fetch_pack", "pack": fruit}
        other.file.write(json.dumps({"t": "req", "id": 0, "body": body}).encode() + b"\n")
        other.file.flush()
        comes_true(lambda: seen.append(pack_of(c, "Fruit")["have"]) or seen[-1] == 6, "the pack did not come")
        while (frame := other.read())["t"] != "res":
            pass
        assert frame["body"]["reply"] != "error", frame
    finally:
        other.close()
    assert seen == sorted(seen) and set(seen) - {0, 6}, seen
    assert len(stickers_of_pack(c, "Fruit")) == 6
    refused(c, "no such pack", "fetch_pack", pack="telegram:nothing")

    def put(present, network="demo", **what):
        return c.call("set_pack_network", network=network, present=present, **what)

    # Off its own network and back, where its stickers stay in the library.
    assert pack_state(c, "Fruit", "demo") == "native"
    put(False, pack=fruit)
    assert pack_becomes(c, "Fruit", "demo", "excluded")["have"] == 6
    put(True, pack=fruit)
    pack_becomes(c, "Fruit", "demo", "native")
    # Another one is copied there as one.
    shapes = packs["Shapes"]["id"]
    put(True, pack=shapes)
    assert pack_state(c, "Shapes", "demo") == "working", pack_of(c, "Shapes")
    pack_becomes(c, "Shapes", "demo", "copied")
    assert all(s["networks"] == ["demo"] for s in stickers_of_pack(c, "Shapes"))
    refused(c, "No account of that network is connected", "set_pack_network", pack=shapes, network="matrix", present=True)

    # A folder: everything in it at once.
    c.call("set_pack_folder", pack=shapes, folder=folder)
    put(False, folder=folder)
    for title in ("Weather", "Shapes"):
        pack_becomes(c, title, "demo", "excluded")
    comes_true(lambda: not any(s["networks"] for s in stickers_of_pack(c, "Shapes")), "the copies are still there")
    # One of a pack that is out may be kept there all the same.
    kept = stickers_of_pack(c, "Shapes")[0]["id"]
    c.call("file_sticker", sticker=kept, network="demo", favorite=False)

    def on_the_demo(title):
        return [s["id"] for s in stickers_of_pack(c, title) if "demo" in s["networks"]]

    comes_true(lambda: on_the_demo("Shapes") == [kept], "the sticker was not kept")
    # The sync copies what is not in a pack that is out, and nothing else.
    late = os.path.join(home, "Late pack")
    os.makedirs(late)
    write_png(os.path.join(late, "grey.png"), 48, 48, (120, 120, 120, 255))
    assert c.call("import_stickers", path=late)["count"] == 1 and on_the_demo("Late pack") == []
    c.call("set_sticker_sync", enabled=True)
    comes_true(lambda: len(on_the_demo("Late pack")) == 1, "the sync copied nothing")
    comes_true(lambda: not c.call("sticker_sync_status")["status"]["running"], "the sync did not end")
    status = c.call("sticker_sync_status")["status"]
    assert status["pending"] == [{"network": "demo", "count": 0}] and status["failed"] == 0, status
    assert on_the_demo("Shapes") == [kept] and pack_state(c, "Shapes", "demo") == "excluded", pack_of(c, "Shapes")
    c.call("undo_sticker_sync")
    comes_true(lambda: not c.call("sticker_sync_status")["status"]["running"], "the undoing did not end")
    put(True, folder=folder)
    pack_becomes(c, "Weather", "demo", "native")
    pack_becomes(c, "Shapes", "demo", "copied")

    # Folders come, take packs, change their name and go.
    refused(c, "A folder needs a name", "edit_sticker_folder", id="", name=" ")
    made = c.call("edit_sticker_folder", id="", name="Food")["folders"][-1]
    assert (made["name"], made["fixed"]) == ("Food", False), made
    c.call("set_pack_folder", pack=fruit, folder=made["id"])
    c.call("edit_sticker_folder", id=made["id"], name="To eat")
    assert pack_of(c, "Fruit")["folder"] == made["id"]
    assert c.call("list_sticker_packs")["folders"][-1]["name"] == "To eat"
    c.call("edit_sticker_folder", id=made["id"], name=None)
    assert pack_of(c, "Fruit")["folder"] == "installed", pack_of(c, "Fruit")

    settings = c.call("set_settings", changes={"stickers": {"grouping": "folder"}})["settings"]
    assert settings["stickers"]["grouping"] == "folder" and c.call("get_settings")["settings"] == settings
    c.call("set_settings", changes={"stickers": {"grouping": "pack"}})
    put(False, pack=shapes)
    pack_becomes(c, "Shapes", "demo", "excluded")


def packs_go_to_other_networks(c, account):
    """What the demo does with its packs where WhatsApp is linked, which takes
    the stickers one by one, with a pause after each."""
    c.call("send_text", account=account, chat="ana", body="/packs", reply_to=None)
    pack_becomes(c, "Weather", "whatsapp", "working")
    weather = pack_becomes(c, "Weather", "whatsapp", "copied", 60)
    assert [on["count"] for on in weather["on"] if on["network"] == "whatsapp"] == [6], weather
    pack_becomes(c, "Shapes", "whatsapp", "excluded")
    assert not any("whatsapp" in s["networks"] for s in stickers_of_pack(c, "Shapes"))
    c.call("set_pack_network", pack=weather["id"], network="whatsapp", present=False)
    pack_becomes(c, "Weather", "whatsapp", "excluded", 60)
    assert not any("whatsapp" in s["networks"] for s in stickers_of_pack(c, "Weather"))
    assert pack_state(c, "Weather", "demo") == "native"


def session_is_refused(daemon, env):
    """The service the session starts ends at once, with nothing to complain of."""
    began = time.time()
    session = subprocess.run([daemon, "--session"], env=env, capture_output=True, timeout=10)
    assert session.returncode == 0 and time.time() - began < 5, session
    assert not os.path.exists(os.path.join(env["XDG_RUNTIME_DIR"], "confluence", "daemon.sock")), session


def ends_by_itself(proc, after, sock):
    """Waits for the service to end as it does when nobody uses it any more."""
    began = time.time()
    assert proc.wait(timeout=30) == 0, proc.returncode
    assert time.time() - began >= after - 0.05 and not os.path.exists(sock), time.time() - began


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
    linking = os.environ.get("CONFLUENCE_DEMO_LINKING") == "1"
    if linking:
        with open(daemon, "rb") as f:
            assert b"CONFLUENCE_DEMO_LINKING" in f.read(), "this daemon has the networks in it, and would call them"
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
        "CONFLUENCE_DEMO": "1",
        # No session bus: the daemon must run without notifications.
        "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent",
        # Nor does the run depend on the connection of the machine, or start
        # cleaning by itself.
        "CONFLUENCE_METERED": "0",
        "CONFLUENCE_CLEAN_START": "0",
    }
    # As if the machine had no program that converts audio.
    if os.environ.get("CONFLUENCE_NO_CONVERTER"):
        env["CONFLUENCE_NO_CONVERTER"] = os.environ["CONFLUENCE_NO_CONVERTER"]
    if linking:
        env["CONFLUENCE_DEMO_LINKING"] = "1"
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
        assert settles(c, sent)["content"]["body"] == "hello"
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
        assert settles(c, sent)["content"]["kind"] == "sticker"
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
        assert copied["accounts"] == [account] and copied["mirrored_accounts"] == [account], copied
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
        assert undone["accounts"] == [] and undone["mirrored_accounts"] == [], undone
        # One that is asked for is copied also while the sync is off.
        c.events.clear()
        c.call("file_sticker", sticker=red["id"], network="demo", favorite=False)
        c.wait_event(lambda e: e["event"] == "sticker_sync" and e["status"]["asked"] == 1 and not e["status"]["enabled"])
        c.wait_event(lambda e: e["event"] == "sticker_sync" and e["status"]["asked"] == 0)
        assert sticker(red["id"])["mirrored_accounts"] == [account], sticker(red["id"])
        c.call("unfile_sticker", sticker=red["id"], network="demo")
        assert sticker(red["id"])["accounts"] == [], sticker(red["id"])
        refused(c, "No account of that network is connected", "file_sticker", sticker=red["id"], network="telegram", favorite=False)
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
        c.call("set_settings", changes={"accounts":{"whatsapp":"matrix"}})
        account, note = downloads_and_storage(c, env)
        link_previews(c, account, env)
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
        c.wait_event(lambda e: e["event"] == "recording" and e["chat"] == "media" and e["users"] == ["Media samples"])
        c.wait_event(lambda e: e["event"] == "recording" and e["chat"] == "media" and e["users"] == [])
        note = arrives(c, "media", lambda m: m["id"].startswith("demo-voice-"))
        assert note["content"]["kind"] == "voice" and not note.get("played"), note
        s.ends(note["id"], "done")
        assert os.path.isfile(s.messages()[note["id"]]["content"]["path"])
        voices = [m for m in s.messages().values() if m["outgoing"] and m["content"].get("kind") == "voice" and m["status"] == "sent"]
        assert not any(m.get("played") for m in voices), voices
        s.text("/played")
        assert arrives(c, "media", lambda m: m["outgoing"] and m.get("played"))["id"] == voices[-1]["id"], voices

        samples_change(s, own)
        what_waits_goes_by_itself(c, account, own)
        stage_sends_gives_the_three_states(c, account)
        photos_have_their_time(s, env)
        networks_and_accounts(c, account)
        one_message_is_one_bubble(c, account, sock)
        calls_go_as_told(c, account)

        # The service ends while it is sending, and while something waits.
        def say(body):
            return c.call("send_text", account=account, chat="luis", body=body, reply_to=None)["message"]

        waiting, behind = say("/wait 4"), say("After the wait")
        comes_true(lambda: (messages_of(c, account, "luis")[waiting["id"]]["send"] or {}).get("phase") == "waiting", "it does not wait")
        message = s.send(large, "file", None)
        c.wait_event(lambda e: e["event"] == "transfer" and e["transfer"]["message"] == message["id"] and e["transfer"]["done"] > 0)
        there = files_below(s.folder)
        stop(proc)
        proc = start(daemon, {**env, "CONFLUENCE_NO_CONVERTER": "1"})
        c = Client(sock)
        s = Samples(c, account, env)
        # All of it goes in the next run, in its order and once.
        assert settles(c, message)["content"]["file_name"] == "large.bin"
        settled = [settles(c, one)["id"] for one in (waiting, behind)]
        assert [m["id"] for m in messages_of(c, account, "luis").values() if m["outgoing"]][-2:] == settled
        messages = s.messages()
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
        with_tools = {name: value for name, value in env.items() if name != "CONFLUENCE_NO_CONVERTER"}
        proc = start(daemon, {**with_tools, "PATH": tools + os.pathsep + env["PATH"]})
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
        # It is made anew in the next run, if there is a program for that.
        proc = start(daemon, env)
        s = Samples(Client(sock), account, env)
        if converter:
            assert settles(s.client, message)["content"]["file_name"] == "Tone.ogg"
        else:
            left = comes_true(lambda: s.messages()[message["id"]]["status"] == "failed" and s.messages()[message["id"]], "it still waits")
            assert left["error"] == NO_CONVERTER, left

        # From here on, the switches: what is muted, and what is paused.
        assert "switches" in s.client.call("hello")["features"]
        chats_are_muted(s.client, account)
        account_changes_its_state(s.client, account)
        own_stickers_are_wanted(s.client, account)
        packs_are_known(s.client, account, home)
        people_and_their_chats(s.client, account)
        account_is_paused(s.client, account)
        stop(proc)
        proc = start(daemon, env)
        c = Client(sock)
        assert_paused(c, account)
        chats_are_as_they_were_left(c, account)
        c.events.clear()
        c.call("set_settings", changes={"accounts": {"connect": {account: True}}})
        state_of_account(c, account, "connecting", "online")
        chats_are_as_they_were_left(c, account)
        settles(c, c.call("send_text", account=account, chat="ana", body="hello", reply_to=None)["message"])

        # The networks, where this daemon plays them.
        if linking:
            c.call("set_settings", changes={"accounts":{"whatsapp":"bridge"}})
            linked = accounts_are_linked(c)
            packs_go_to_other_networks(c, account)
            stop(proc)
            proc = start(daemon, env)
            c = Client(sock)
            for other in linked:
                deadline = time.time() + 10
                while next(a for a in c.call("list_accounts")["accounts"] if a["id"] == other)["state"]["state"] != "online":
                    assert time.time() < deadline, f"{other} is not connected again"
                    time.sleep(0.05)
                assert len(c.call("list_chats", account=other)["chats"]) == 2
                c.call("remove_account", account=other)
            # The last upload below uses the demo account's Matrix portal.
            c.call("set_settings", changes={"accounts": {"whatsapp": "matrix"}})

        # When the service runs. Whoever needs it now gets it in any case.
        usage = subprocess.run([daemon, "--help"], env=env, capture_output=True, timeout=10)
        assert usage.returncode == 0 and b"--session" in usage.stdout, usage
        for switch in ("autostart", "background"):
            c.call("set_settings", changes={"service": {switch: False}})
            stop(proc)
            session_is_refused(daemon, env)
            proc = start(daemon, env)
            c = Client(sock)
            assert c.call("set_settings", changes={"service": {switch: True}})["settings"]["service"][switch] is True
        stop(proc)
        proc = start(daemon, {**env, "CONFLUENCE_IDLE_EXIT_MS": "300"}, "--session")
        c = Client(sock)
        assert c.call("hello")["version"] == 1
        # The session may take a while to open a window.
        c.call("set_settings", changes={"service": {"background": False}})
        c.close()
        time.sleep(1.5)
        assert proc.poll() is None
        stop(proc)

        # Out of the background, it ends with its last window.
        proc = start(daemon, {**env, "CONFLUENCE_IDLE_EXIT_MS": "1500"})
        c, other = Client(sock), Client(sock)
        assert c.call("hello") and other.call("hello")
        other.close()
        time.sleep(2)
        assert proc.poll() is None
        # Another one in time, or the switch, and it goes on.
        c.close()
        time.sleep(0.5)
        c = Client(sock)
        time.sleep(2)
        c.call("set_settings", changes={"service": {"background": True}})
        c.close()
        time.sleep(2)
        assert proc.poll() is None
        c = Client(sock)
        c.call("set_settings", changes={"service": {"background": False}})
        c.close()
        ends_by_itself(proc, 1.5, sock)
        # But not before it has sent what it was given.
        proc = start(daemon, {**env, "CONFLUENCE_IDLE_EXIT_MS": "500"})
        s = Samples(Client(sock), account, env)
        while s.client.call("list_accounts")["accounts"][0]["state"]["state"] != "online":
            time.sleep(0.05)
        message = s.send(large, "file", None)
        s.client.wait_event(lambda e: e["event"] == "transfer" and e["transfer"]["message"] == message["id"] and e["transfer"]["done"] > 0)
        s.client.close()
        ends_by_itself(proc, 0.5, sock)
        proc = start(daemon, env)
        s = Samples(Client(sock), account, env)
        sent = [m for m in s.messages().values() if m["outgoing"] and m["content"].get("file_name") == "large.bin"]
        assert sent[-1]["status"] == "sent" and message["id"] not in s.messages(), sent[-1]
        s.client.call("set_settings", changes={"service": {"background": True}})
        print("daemon smoke test: ok")
    finally:
        try:
            if proc.poll() is None:
                stop(proc)
        finally:
            shutil.rmtree(home, ignore_errors=True)


if __name__ == "__main__":
    main()
