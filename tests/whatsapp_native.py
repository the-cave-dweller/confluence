#!/usr/bin/env python3
"""The WhatsApp in ARTON as an account, over the real socket and offline.

An imitation of ARTON holds a few chats and takes what is sent. Run with a
daemon built without network backends:
    python3 tests/whatsapp_native.py target/debug/confluenced
"""
import json
import mmap
import os
from pathlib import Path
import socket
import sys
import tempfile
import time
import zipfile

from daemon_smoke import Client, link_demo, refused, start, stop, write_png

NATIVE = "whatsapp-native"
ANA, GROUP = "1555@s.whatsapp.net", "77@g.us"

FAKE = '''#!/usr/bin/env python3
import json, os, select, shutil, sys, time
from pathlib import Path
root = Path(os.environ["HOME"])
_, api, kind, op, package, app, *rest = sys.argv
assert (api, kind, package, app) == ("integrations", "delegated", "com.whatsapp", "confluence")
with (root / "controls").open("a") as f:
    print(op, *rest, file=f)
grant, chats, given = root / "grant", root / "chats-grant", root / "given"
given.mkdir(exist_ok=True)

def say(**doc):
    print(json.dumps(dict(v=1, ok=True) | doc), flush=True)

def packs():
    return [dict(id=p.name, version=p.read_text()) for p in given.iterdir()]

def version(path, ident):
    doc = json.loads((Path(path) / "contents.json").read_text())["sticker_packs"][0]
    assert doc["identifier"] == ident and 3 <= len(doc["stickers"]) <= 30
    for sticker in doc["stickers"]:
        assert (Path(path) / ident / sticker["image_file"]).stat().st_size
    return doc["name"] + " " + doc["image_data_version"]

if op == "request":
    grant.touch()
if op == "request-chats" and not (root / "deny").exists():
    chats.touch()
if op == "revoke":
    grant.unlink(missing_ok=True)
    chats.unlink(missing_ok=True)
if op in ("status", "request", "request-chats", "revoke", "hide", "show"):
    say(allowed=grant.exists(), provider="confluence" if grant.exists() else "", hidden=False, stickers=True,
        sync=True, chats=True, messages=chats.exists())
elif op.startswith("sticker-"):
    if op == "sticker-update":
        assert (given / rest[1]).exists()
        (given / rest[1]).write_text(version(*rest))
    if op == "sticker-forget":
        (given / rest[1]).unlink()
    say(packs=packs())
elif op == "stickers":
    assert not (root / "open").exists(), "the hidden session must make room"
    (given / rest[1]).write_text(version(*rest))
    say(result="added")
elif op == "chats":
    if not chats.exists():
        print(json.dumps(dict(v=1, ok=False, error="ARTON permission required.")))
        sys.exit(2)
    store = json.loads((root / "store").read_text())
    def save():
        (root / "store").write_text(json.dumps(store))
    def state(running, held=False):
        (root / "open").touch() if running else (root / "open").unlink(missing_ok=True)
        say(event="state", registered=True, running=running, held=held, reason="")
    state(False)
    say(event="chats", chats=store["chats"])
    state(True)
    seen, pending = 0, b""
    while True:
        news = (root / "news").read_text().splitlines() if (root / "news").exists() else []
        for line in news[seen:]:
            doc = json.loads(line)
            if doc["event"] == "messages":
                store["messages"] = doc["messages"] + store["messages"]
                save()
            say(**doc)
        seen = len(news)
        if not select.select([0], [], [], 0.05)[0]:
            continue
        part = os.read(0, 65536)
        if not part:
            (root / "open").unlink(missing_ok=True)
            (root / "closed").touch()
            break
        pending += part
        while b"\\n" in pending:
            line, _, pending = pending.partition(b"\\n")
            q = json.loads(line)
            i, what = q["id"], q["op"]
            chat = q.get("chat")
            if what in ("yield", "resume"):
                state(what == "resume", what == "yield")
                say(id=i)
            elif what == "chats":
                say(id=i, chats=store["chats"])
            elif what == "messages":
                of = [m for m in store["messages"] if m["chat"] == chat and (q["before"] is None or m["place"] < q["before"])]
                say(id=i, messages=of[:q["limit"]], more=len(of) > q["limit"])
            elif what == "media":
                say(id=i, path=str(root / "a.jpg") if q["message"] == "I1" else None)
            elif what == "read":
                next(c for c in store["chats"] if c["id"] == chat)["unread"] = 0
                save()
                say(id=i)
                say(event="chats", chats=store["chats"])
            elif what == "send":
                with (root / "sent").open("a") as f:
                    print(json.dumps(q), file=f)
                if q["text"] == "lost":
                    print(json.dumps(dict(v=1, ok=False, id=i, error="unknown")), flush=True)
                    continue
                n = max(m["place"] for m in store["messages"]) + 1
                new = dict(id=f"K{n}", chat=chat, place=n, mine=True, sender="", name="", ts=int(time.time() * 1000), edited=False,
                           starred=False, reply="", reactions=[], status="sent", kind="text", text=q["text"])
                store["messages"].insert(0, new)
                save()
                # Its own news comes before the answer.
                say(event="messages", messages=[new])
                say(id=i, message=new["id"])
'''


def message(ident, place, chat=ANA, **more):
    return dict(id=ident, chat=chat, place=place, mine=False, sender=ANA, name="Ana", ts=1_700_000_000_000 + place, edited=False,
                starred=False, reply="", reactions=[], kind="text", text=f"text {place}") | more


def run(daemon, root):
    with daemon.open("rb") as file, mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as binary:
        if binary.find(b"CONFLUENCE_DEMO_LINKING") < 0 or binary.find(b"confluence-whatsapp/src/") >= 0:
            raise SystemExit("Use a demo build without network backends.")
    fake = root / "arton"
    fake.write_text(FAKE)
    fake.chmod(0o700)
    (root / "a.jpg").write_bytes(b"a picture")
    (root / "run").mkdir(mode=0o700)
    history = [message(f"M{n}", n) for n in range(130, 10, -1)] + [
        message("I1", 5, GROUP, kind="image", text="a hill", mime="image/jpeg", file="", size=9, width=4, height=3, seconds=0, here=True),
        message("I2", 4, GROUP, kind="image", text="", mime="image/jpeg", file="", size=9, width=4, height=3, seconds=0, here=False)]
    chats = [dict(id=ANA, name="Ana", group=False, archived=False, unread=2, marked=False, ts=1_700_000_000_130),
             dict(id=GROUP, name="Hikers", group=True, archived=True, unread=0, marked=False, ts=1_700_000_000_005)]
    (root / "store").write_text(json.dumps(dict(chats=chats, messages=history)))
    env = {
        "PATH": os.environ["PATH"], "HOME": str(root),
        "XDG_DATA_HOME": str(root / "data"), "XDG_CACHE_HOME": str(root / "cache"),
        "XDG_CONFIG_HOME": str(root / "config"), "XDG_RUNTIME_DIR": str(root / "run"),
        "CONFLUENCE_DEMO": "1", "CONFLUENCE_DEMO_LINKING": "1", "CONFLUENCE_METERED": "0",
        "CONFLUENCE_DEMO_ARTON": str(fake), "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent",
    }
    sock = str(root / "run/confluence/daemon.sock")
    proc = start(str(daemon), env)

    def news(**doc):
        with (root / "news").open("a") as f:
            print(json.dumps(doc), file=f)

    def until(what, limit=15):
        end = time.time() + limit
        while not (value := what()):
            assert time.time() < end, "it did not happen"
            time.sleep(0.1)
        return value

    def view(**request):
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(20)
            client.connect(str(root / "run/confluence/official.sock"))
            client.sendall(json.dumps(request).encode() + b"\n")
            with client.makefile("rb") as response:
                return json.loads(response.readline())

    try:
        c = Client(sock)
        demo = link_demo(c)

        def native():
            return next((a for a in c.call("list_accounts")["accounts"] if a["id"] == NATIVE), None)

        def online():
            return native() and native()["state"]["state"] == "online"

        def listed():
            return {chat["id"]: chat for chat in c.call("list_chats", account=NATIVE)["chats"]}

        def said(chat, limit=200):
            return c.call("get_messages", account=NATIVE, chat=chat, before=None, limit=limit)["messages"]

        def choose(**accounts):
            return c.call("set_settings", changes={"accounts": accounts})

        # Its own interface first: an account without chats.
        choose(whatsapp="arton")
        assert native()["state"]["state"] == "offline" and not listed()
        assert "chats" not in (root / "controls").read_text().split()
        (root / "deny").touch()
        refused(c, "Access to the chats of WhatsApp was not granted", "set_settings", changes={"accounts": {"whatsapp_chats": True}})
        assert not c.call("get_settings")["settings"]["accounts"]["whatsapp_chats"]
        (root / "deny").unlink()

        choose(whatsapp_chats=True)
        until(online)
        until(lambda: len(listed()) == 2 and len(said(ANA)) >= 50)
        ana, group = listed()[ANA], listed()[GROUP]
        assert (ana["name"], ana["unread"], ana["caps"]) == ("Ana", 2, ["send.text"]) and group["archived"] and group["kind"] == "group"
        # History comes page by page.
        first = len(said(ANA))
        assert c.call("load_older", account=NATIVE, chat=ANA)["more"]
        assert len(said(ANA)) == first + 50
        assert not c.call("load_older", account=NATIVE, chat=ANA)["more"]
        assert [m["id"] for m in said(ANA)] == [f"M{n}" for n in range(11, 131)]

        pictures = {m["id"]: m["content"] for m in until(lambda: len(said(GROUP)) == 2 and said(GROUP))}
        assert pictures["I2"]["state"] == "declined"
        path = c.call("fetch_media", account=NATIVE, chat=GROUP, message="I1")
        kept = until(lambda: next(m for m in said(GROUP) if m["id"] == "I1")["content"]["path"])
        assert Path(kept).read_bytes() == b"a picture" and str(root / "cache") in kept, path
        refused(c, "WhatsApp has not downloaded this file. Open the chat in WhatsApp", "fetch_media", account=NATIVE, chat=GROUP, message="I2")

        # What is sent is one message, whoever tells of it first.
        sent = c.call("send_text", account=NATIVE, chat=ANA, body="hello", reply_to=None)
        assert sent["reply"] != "error"
        until(lambda: [m["status"] for m in said(ANA) if m["content"].get("body") == "hello"] == ["sent"])
        time.sleep(0.5)
        assert [m["id"] for m in said(ANA)][-1] == "K131" and len(said(ANA)) == 121
        c.call("send_text", account=NATIVE, chat=ANA, body="lost", reply_to=None)
        lost = until(lambda: next((m for m in said(ANA) if m["content"].get("body") == "lost" and m["status"] == "failed"), None))
        time.sleep(2)
        tried = [json.loads(line)["text"] for line in (root / "sent").read_text().splitlines()]
        assert tried == ["hello", "lost"], "what may have left is not sent again by itself"
        c.call("delete_message", account=NATIVE, chat=ANA, message=lost["id"], for_everyone=False)
        c.call("mark_read", account=NATIVE, chat=ANA)
        until(lambda: listed()[ANA]["unread"] == 0)
        news(event="messages", messages=[message("N1", 900, text="news", ts=int(time.time() * 1000))])
        c.wait_event(lambda e: e["event"] == "messages" and any(m["id"] == "N1" for m in e["messages"]))

        # Packs: divided, accepted one by one, and then kept as they are here.
        def pack(ident):
            found = next(p for p in c.call("list_sticker_packs")["packs"] if p["id"] == ident)
            return found, next((on for on in found["on"] if on["network"] == "whatsapp"), None)

        archive = root / "Cats.zip"
        with zipfile.ZipFile(archive, "w") as z:
            for n in range(31):
                write_png(root / "one.png", 64, 64, (n * 8, 90, 200 - n * 5, 255))
                z.write(root / "one.png", f"{n:02}.png")
        assert c.call("import_stickers", path=str(archive))["count"] == 31
        packs = [p for p in c.call("list_sticker_packs")["packs"] if p["kind"] == "stickers"]
        chosen = max(packs, key=lambda p: p["have"])["id"]
        c.call("set_pack_network", pack=chosen, network="whatsapp", present=True)
        assert pack(chosen)[1]["state"] == "working"
        on = until(lambda: pack(chosen)[1] if pack(chosen)[1]["state"] != "working" else None)
        assert on["waiting"] == 2 and on["count"] == 0, on
        for _ in range(on["waiting"]):
            assert view(action="stickers", pack={"source": ""}) == {"v": 1, "ok": True, "result": "added"}
        on = until(lambda: pack(chosen)[1] if pack(chosen)[1]["waiting"] == 0 else None)
        assert on["state"] == "copied" and on["count"] == 31, on
        until(online)
        assert view(action="stickers", pack={"source": chosen}) == {"v": 1, "ok": False}
        versions = {p.name: p.read_text() for p in (root / "given").iterdir()}
        c.call("set_pack_alias", pack=chosen, name="Renamed")
        until(lambda: all(p.read_text().startswith("Renamed") for p in (root / "given").iterdir()))
        assert versions.keys() == {p.name for p in (root / "given").iterdir()}
        c.call("set_pack_network", pack=chosen, network="whatsapp", present=False)
        assert not list((root / "given").iterdir())
        assert pack(chosen)[1]["state"] == "excluded" and "Delete it in WhatsApp too" in pack(chosen)[1]["reason"]

        # What is locked or hidden meanwhile leaves, and what was written arrives.
        (root / "closed").unlink(missing_ok=True)
        stop(proc)
        assert (root / "closed").exists() and not (root / "open").exists()
        store = json.loads((root / "store").read_text())
        store["chats"] = store["chats"][:1]
        store["chats"][0]["ts"] = int(time.time() * 1000) + 5
        store["messages"].insert(0, message("L1", 901, text="later", ts=store["chats"][0]["ts"]))
        (root / "store").write_text(json.dumps(store))
        (root / "news").unlink()
        asked = (root / "controls").read_text().count("request")
        proc = start(str(daemon), env)
        c = Client(sock)
        until(online)
        until(lambda: listed().keys() == {ANA} and said(ANA)[-1]["id"] == "L1")
        assert (root / "controls").read_text().count("request") == asked

        # Another connection: this one ends and is hidden, and keeps its history.
        (root / "closed").unlink()
        choose(whatsapp="matrix")
        assert (root / "closed").exists() and not (root / "grant").exists()
        assert native()["state"]["state"] == "offline" and not listed()
        assert any(p["on"] for p in c.call("list_sticker_packs")["packs"])
        choose(whatsapp="arton")
        until(online)
        assert said(ANA)[-1]["id"] == "L1"
        c.call("remove_account", account=NATIVE)
        assert not c.call("get_settings")["settings"]["accounts"]["whatsapp_chats"]
        assert (root / "grant").exists() and demo
        c.close()
        print("Native WhatsApp checks passed")
    finally:
        if proc.poll() is None:
            stop(proc)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="confluence-native-", dir="/var/tmp") as folder:
        run(Path(sys.argv[1]).resolve(), Path(folder))
