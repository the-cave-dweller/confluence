#!/usr/bin/env python3
"""Exercise the three routes over the real Unix socket, entirely offline.

Run with a daemon built without network backends:
    python3 tests/whatsapp_modes.py target/debug/confluenced
"""
import json
import mmap
import os
from pathlib import Path
import socket
import sys
import tempfile

from daemon_smoke import Client, link_demo, refused, start, stop

INACTIVE = "Choose the matching WhatsApp connection in Settings"

FAKE = '''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
root = Path(os.environ["HOME"])
_, api, kind, op, package, app = sys.argv
assert (api, kind, package, app) == ("integrations", "delegated", "com.whatsapp", "confluence")
assert op in ("request", "status", "revoke", "hide", "show")
with (root / "controls").open("a") as f:
    print(op, file=f)
grant = root / "grant"
hidden = root / "hidden"
if op == "request" and not (root / "deny").exists():
    grant.touch()
if op == "hide" and grant.exists():
    hidden.touch()
if op == "show":
    hidden.unlink(missing_ok=True)
if op == "revoke" and not (root / "refuse_revoke").exists():
    grant.unlink(missing_ok=True)
    hidden.unlink(missing_ok=True)
print(json.dumps({"v": 1, "ok": True, "allowed": grant.exists(),
                  "provider": "confluence" if grant.exists() else "", "hidden": hidden.exists()}))
'''


def run(daemon, root):
    # Refuse builds that might contact a real network.
    with daemon.open("rb") as file, mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as binary:
        if binary.find(b"CONFLUENCE_DEMO_LINKING") < 0 or binary.find(b"confluence-whatsapp/src/") >= 0:
            raise SystemExit("Use a demo build without network backends.")
    fake = root / "arton"
    fake.write_text(FAKE)
    fake.chmod(0o700)
    (root / "run").mkdir(mode=0o700)
    env = {
        "PATH": os.environ["PATH"], "HOME": str(root),
        "XDG_DATA_HOME": str(root / "data"), "XDG_CACHE_HOME": str(root / "cache"),
        "XDG_CONFIG_HOME": str(root / "config"), "XDG_RUNTIME_DIR": str(root / "run"),
        "CONFLUENCE_DEMO": "1", "CONFLUENCE_DEMO_LINKING": "1", "CONFLUENCE_METERED": "0",
        "CONFLUENCE_DEMO_ARTON": str(fake), "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent",
    }
    sock = str(root / "run/confluence/daemon.sock")
    proc = start(str(daemon), env)
    try:
        c, other = Client(sock), Client(sock)
        assert "whatsapp_mode" in c.call("hello")["features"]
        account = link_demo(c)

        def selection():
            return c.call("get_settings")["settings"]["accounts"]["whatsapp"]

        def choose(mode):
            changes = {"accounts": {"whatsapp": mode}}
            assert c.call("set_settings", changes=changes)["settings"]["accounts"]["whatsapp"] == mode
            assert other.call("get_settings")["settings"]["accounts"]["whatsapp"] == mode

        def chats():
            return {chat["id"] for chat in c.call("list_chats", account=account)["chats"]}

        def hidden():
            assert {"ana", "tg-stargazers", "sg-noor"} <= chats()
            assert "wa-marta" not in chats()
            refused(other, INACTIVE, "send_text", account=account, chat="wa-marta", body="private", reply_to=None)
            refused(other, INACTIVE, "get_messages", account=account, chat="wa-marta", before=None, limit=1)

        def direct_online():
            return any(a["state"]["state"] == "online" and a["id"] == direct for a in c.call("list_accounts")["accounts"])

        def official(action):
            with socket.socket(socket.AF_UNIX) as client:
                client.settimeout(5)
                client.connect(str(root / "run/confluence/official.sock"))
                client.sendall(json.dumps({"action": action}).encode() + b"\n")
                with client.makefile("rb") as response:
                    return json.loads(response.readline())

        assert selection() == "none"
        hidden()
        assert not official("hide")["ok"]
        refused(c, INACTIVE, "login", start={"kind": "whatsapp_qr"})
        choose("matrix")
        assert "wa-marta" in chats()
        history = c.call("get_messages", account=account, chat="wa-marta", before=None, limit=20)["messages"]
        assert history
        refused(c, INACTIVE, "login", start={"kind": "whatsapp_qr"})
        (root / "deny").touch()
        refused(c, "Access to WhatsApp was not granted", "set_settings", changes={"accounts": {"whatsapp": "arton"}})
        assert selection() == "matrix" and "wa-marta" in chats()
        (root / "deny").unlink()

        choose("bridge")
        hidden()
        flow = c.call("login", start={"kind": "whatsapp_code", "phone": ""})["flow"]
        c.wait_event(lambda ev: ev["event"] == "login" and ev["flow"] == flow and ev["step"]["step"] == "need_input")
        choose("matrix")
        c.wait_event(lambda ev: ev["event"] == "login" and ev["flow"] == flow and ev["step"]["step"] == "failed")
        choose("bridge")
        flow = c.call("login", start={"kind": "whatsapp_qr"})["flow"]
        done = c.wait_event(lambda ev: ev["event"] == "login" and ev["flow"] == flow and ev["step"]["step"] == "done", 20)
        direct = done["step"]["account"]
        c.wait_event(lambda ev: ev["event"] == "account" and ev["account"]["id"] == direct and
                     ev["account"]["state"]["state"] == "online")
        assert direct_online()
        (root / "deny").touch()
        refused(c, "Access to WhatsApp was not granted", "set_settings", changes={"accounts": {"whatsapp": "arton"}})
        c.wait_event(lambda ev: ev["event"] == "account" and ev["account"]["id"] == direct and
                     ev["account"]["state"]["state"] == "online")
        assert selection() == "bridge" and direct_online()
        (root / "deny").unlink()
        choose("arton")
        hidden()
        assert not direct_online() and (root / "grant").exists()
        assert not official("status")["hidden"]
        assert official("hide")["hidden"]
        assert not official("show")["hidden"]
        assert official("hide")["hidden"]
        assert not official("pair")["ok"]
        refused(c, INACTIVE, "reconnect_account", account=direct)
        refused(c, INACTIVE, "file_sticker", sticker="unused", network="whatsapp")
        c.close()
        other.close()
        stop(proc)

        # Starting again must not re-request consent or resume the direct device.
        before = (root / "controls").read_text().count("request")
        proc = start(str(daemon), env)
        c, other = Client(sock), Client(sock)
        assert selection() == "arton" and not direct_online()
        assert before == (root / "controls").read_text().count("request")
        hidden()
        (root / "refuse_revoke").touch()
        refused(c, "Could not restore the WhatsApp launcher", "set_settings", changes={"accounts": {"whatsapp": "matrix"}})
        assert selection() == "arton" and not direct_online()
        (root / "refuse_revoke").unlink()
        choose("matrix")
        assert not (root / "grant").exists() and "wa-marta" in chats()
        assert not (root / "hidden").exists() and not official("hide")["ok"]
        assert history == c.call("get_messages", account=account, chat="wa-marta", before=None, limit=20)["messages"]
        choose("bridge")
        c.wait_event(lambda ev: ev["event"] == "account" and ev["account"]["id"] == direct and
                     ev["account"]["state"]["state"] == "online")
        assert direct_online()
        hidden()
        c.close()
        other.close()
        print("WhatsApp route checks passed")
    finally:
        if proc.poll() is None:
            stop(proc)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="confluence-routes-", dir="/var/tmp") as folder:
        run(Path(sys.argv[1]).resolve(), Path(folder))
