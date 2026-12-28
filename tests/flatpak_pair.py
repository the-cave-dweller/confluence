#!/usr/bin/env python3
"""Offline experiment with Confluence and a second sandbox emulating ARTON.

Run with a GNOME 51 system runtime and the path to a local Confluence bundle.
No real apps, credentials, host commands from the sandbox or account data.
"""

import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import time

APP = "io.github.the_cave_dweller.Confluence"
PEER = "org.example.ConfluenceTestPeer"
CHAT = "12345@s.whatsapp.net"


def endpoint():
    return Path(os.environ["PAIR_DIR"]) / "demo.sock"


def peer():
    """Imitate only the replies needed for the experiment. No command runner."""
    assert os.environ["FLATPAK_ID"] == PEER
    with socket.socket(socket.AF_UNIX) as server:
        server.bind(str(endpoint()))
        server.listen()
        server.settimeout(25)
        granted = messages = denied_once = False
        while True:
            conn, _ = server.accept()
            with conn, conn.makefile("rwb", buffering=0) as pipe:
                conn.settimeout(10)
                action = pipe.readline(128).strip().decode()

                def reply(**fields):
                    pipe.write(json.dumps(dict(v=1, ok=True) | fields).encode() + b"\n")

                if action == "request":
                    granted = True
                elif action == "request-chats" and granted:
                    messages = denied_once
                    denied_once = True
                elif action == "revoke":
                    reply(allowed=False)
                    return
                elif action == "chats" and messages:
                    reply(event="state", running=True, registered=True, held=False, reason="")
                    chats = [dict(id=CHAT, name="Demo", group=False, archived=False, unread=0, marked=False, ts=1700000000000)]
                    reply(event="chats", chats=chats)
                    while raw := pipe.readline(4096):
                        q = json.loads(raw)
                        if q["op"] == "chats":
                            reply(id=q["id"], chats=chats)
                        elif q["op"] == "messages":
                            reply(id=q["id"], messages=[], more=False)
                        else:
                            reply(id=q["id"], ok=False)
                    continue
                elif action != "status":
                    reply(ok=False)
                    continue
                reply(provider="confluence" if granted else "", allowed=granted, chats=True, messages=messages)


def adapter():
    """Connect the existing demo-only CLI contract to the test socket."""
    import select

    _, _, api, kind, action, package, owner = sys.argv
    assert (api, kind, package, owner) == ("integrations", "delegated", "com.whatsapp", "confluence")
    assert os.environ["FLATPAK_ID"] == APP and os.environ["CONFLUENCE_DEMO"] == "1"
    with socket.socket(socket.AF_UNIX) as conn:
        conn.connect(str(endpoint()))
        conn.sendall(action.encode() + b"\n")
        inputs = [conn, 0] if action == "chats" else [conn]
        while True:
            for src in select.select(inputs, [], [], 12)[0]:
                if src == 0:
                    data = os.read(0, 65536)
                    if not data:
                        return
                    conn.sendall(data)
                else:
                    data = conn.recv(65536)
                    if not data:
                        return
                    sys.stdout.buffer.write(data)
                    sys.stdout.buffer.flush()


def exercise():
    from daemon_smoke import Client, comes_true, link_demo, refused, stop

    assert os.environ["FLATPAK_ID"] == APP
    root = Path.cwd()
    assert root.parent == Path("/var/tmp")
    wrapper = root / "arton-demo"
    wrapper.write_text('#!/bin/sh\nexec python3 flatpak_pair.py adapter "$@"\n')
    wrapper.chmod(0o700)
    env = dict(os.environ, CONFLUENCE_DEMO="1", CONFLUENCE_DEMO_ARTON=str(wrapper),
               CONFLUENCE_METERED="0", HOME=str(root), XDG_DATA_HOME=str(root / "data"),
               XDG_CACHE_HOME=str(root / "cache"), XDG_STATE_HOME=str(root / "state"),
               XDG_CONFIG_HOME=str(root / "config"), DBUS_SESSION_BUS_ADDRESS="unix:path=/nonexistent")
    daemon = subprocess.Popen(["/app/bin/confluenced"], env=env)
    try:
        c = Client(str(Path(env["XDG_RUNTIME_DIR"]) / "app" / APP / "daemon.sock"))
        assert c.call("list_accounts")["accounts"] == []
        link_demo(c)
        c.call("set_settings", changes={"accounts": {"whatsapp": "arton"}})
        change = {"accounts": {"whatsapp_chats": True}}
        refused(c, "Access to the chats of WhatsApp was not granted", "set_settings", changes=change)
        assert not c.call("get_settings")["settings"]["accounts"]["whatsapp_chats"]
        assert not c.call("list_chats", account="whatsapp-native")["chats"]
        c.call("set_settings", changes=change)
        chats = comes_true(lambda: c.call("list_chats", account="whatsapp-native")["chats"], "No demo chat")
        assert [item["id"] for item in chats] == [CHAT]
        c.call("set_settings", changes={"accounts": {"whatsapp": "none"}})
        print("PASS: separate sandboxes, refusal, simulated grant, one synthetic chat and revocation")
    finally:
        stop(daemon)


def run(bundle):
    assert bundle.name == f"{APP}-{os.uname().machine}.flatpak" and bundle.is_file()
    subprocess.run(["flatpak", "info", "--system", "org.gnome.Platform//51"], check=True, stdout=subprocess.DEVNULL)
    source = Path(__file__).resolve()
    with tempfile.TemporaryDirectory(dir="/var/tmp", prefix="cf-pair.") as tmp:
        root = Path(tmp)
        folder = "cf-" + secrets.token_hex(6)
        for d in ["run", "home", "data", "config", "cache", "state", "run/" + folder]:
            (root / d).mkdir(mode=0o700)
        env = dict(PATH="/usr/bin:/bin", HOME=str(root / "home"), FLATPAK_USER_DIR=str(root / "flatpak"),
                   XDG_RUNTIME_DIR=str(root / "run"), XDG_DATA_HOME=str(root / "data"),
                   XDG_CONFIG_HOME=str(root / "config"), XDG_CACHE_HOME=str(root / "cache"),
                   XDG_STATE_HOME=str(root / "state"))

        def flat(*args):
            subprocess.run(["flatpak", *args], env=env, check=True, cwd=root, timeout=60)

        build = root / "build"
        (build / "files/bin").mkdir(parents=True)
        shutil.copyfile(source, build / "files/bin/peer.py")
        (build / "metadata").write_text(
            f"[Application]\nname={PEER}\nruntime=org.gnome.Platform/{os.uname().machine}/51\n"
            f"sdk=org.gnome.Sdk/{os.uname().machine}/51\n")
        flat("build-finish", "--command=python3", "build")
        flat("build-export", "repo", "build", "stable")
        flat("build-bundle", "repo", "peer.flatpak", PEER, "stable")
        for file in [bundle, root / "peer.flatpak"]:
            flat("install", "--user", "--noninteractive", "--no-deps", "--no-related", "--bundle", str(file))
        base = ["flatpak", "run", "--user", "--unshare=network", "--unshare=ipc", "--nodevice=all",
                "--nosocket=wayland", "--nosocket=x11", "--nosocket=fallback-x11", "--nosocket=pulseaudio",
                f"--env=PAIR_DIR={root}/run/{folder}"]
        grant = f"--filesystem=xdg-run/{folder}"
        server = subprocess.Popen([*base, grant, PEER, "/app/bin/peer.py", "peer"], cwd=root, env=env)
        try:
            for _ in range(150):
                if (root / "run" / folder / "demo.sock").is_socket():
                    break
                assert server.poll() is None
                time.sleep(0.05)
            else:
                raise TimeoutError("No test socket")
            # The same Flatpak without the temporary permission cannot see it.
            subprocess.run([*base, "--command=sh", APP, "-ec", 'test ! -S "$PAIR_DIR/demo.sock"'],
                           env=env, check=True, cwd=root, timeout=15)
            data = subprocess.check_output(["tar", "-cf", "-", "flatpak_pair.py", "daemon_smoke.py"], cwd=source.parent)
            script = 'cd "$(mktemp -d /var/tmp/pair.XXXXXX)" && tar -xf - && exec python3 flatpak_pair.py exercise'
            subprocess.run([*base, grant, "--command=sh", APP, "-ec", script],
                           input=data, env=env, check=True, cwd=root, timeout=45)
            assert server.wait(timeout=5) == 0
        finally:
            if server.poll() is None:
                server.terminate()
                server.wait(timeout=5)


if __name__ == "__main__":
    if sys.argv[1] == "peer":
        peer()
    elif sys.argv[1] == "adapter":
        adapter()
    elif sys.argv[1] == "exercise":
        exercise()
    else:
        run(Path(sys.argv[1]).resolve())
