#!/usr/bin/env python3
"""Smoke test of confluenced with the offline demo account.

Starts the daemon in a throwaway HOME, links the demo account, reads chats and
history, sends a message, waits for the echo, restarts the daemon to check
that everything was stored, and removes the account. Then it links it again and
goes through the settings.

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
        print("daemon smoke test: ok")
    finally:
        try:
            if proc.poll() is None:
                stop(proc)
        finally:
            shutil.rmtree(home, ignore_errors=True)


if __name__ == "__main__":
    main()
