"""Run via flatpak_smoke.sh inside a disposable, offline profile."""

import os
from pathlib import Path
import subprocess

from daemon_smoke import Client, comes_true, link_demo, messages_of, settles, stop, write_png


def check_album(client):
    assert "send_files" in client.call("hello")["features"]
    assert not client.call("list_accounts")["accounts"]
    assert not client.call("telegram_api")["value"]
    account = link_demo(client)
    assert account.startswith("demo-")
    files = []
    for i, color in enumerate([(205, 34, 38, 255), (46, 64, 205, 255)]):
        path = str(Path.cwd() / f"{i}.png")
        write_png(path, 640, 400, color)
        files.append(dict(kind="image", path=path, mime="image/png"))
    selection = dict(local_id="local-pair", files=files, caption="Pair", as_files=False, as_voice=False, reply_to=None)

    def submit():
        return client.call("send_files", account=account, chat="luis", selection=selection)["message"]

    sent = submit()
    messages = messages_of(client, account, "luis").values()
    album = [m for m in messages if m.get("album") == sent["id"]]
    assert len(album) == 2
    # The first replacement event can still refer to the local album. Read
    # the final group after both messages have their remote IDs.
    confirmed = [settles(client, item)["id"] for item in album]
    stored = messages_of(client, account, "luis")
    final = [stored[mid] for mid in confirmed]
    assert final[0]["album"] and final[0]["album"] == final[1]["album"]
    assert [m["content"]["caption"] for m in final] == ["Pair", None]
    assert submit()["id"] == final[0]["id"]
    messages = messages_of(client, account, "luis").values()
    assert sum(m["outgoing"] and m["content"].get("mime") == "image/png" for m in messages) == 2


def main():
    app = "io.github.the_cave_dweller.Confluence"
    assert Path("/.flatpak-info").is_file() and os.environ["FLATPAK_ID"] == app
    assert os.environ["CONFLUENCE_DEMO"] == "1" and Path.home() == Path.cwd()
    assert Path.cwd().parent == Path("/var/tmp")
    for name in ("confluence", "confluenced", "confluence-lottie"):
        deps = subprocess.check_output(["ldd", f"/app/bin/{name}"], text=True)
        assert "not found" not in deps, deps
    display = subprocess.Popen(["gtk4-broadwayd", "--unixsocket", str(Path.cwd() / "web"), ":7"])
    window = client = None
    try:
        comes_true(lambda: any(Path("run").glob("broadway*.socket")), "Broadway did not start")
        # Have GTK start its own service, just as a launcher on the phone does.
        window = subprocess.Popen(["/app/bin/confluence"])
        client = Client(str(Path("run") / "app" / app / "daemon.sock"))
        assert window.poll() is None
        check_album(client)
        subprocess.run(["gdbus", "call", "--session", "--dest", app, "--object-path",
                        "/" + app.replace(".", "/"), "--method", "org.gtk.Actions.Activate",
                        "quit", "[]", "{}"], check=True, timeout=10)
        assert window.wait(timeout=10) == 0
        print("PASS: Flatpak GTK, private service, two PNGs, caption and retry")
    finally:
        if window and window.poll() is None:
            stop(window)
        if client:
            client.call("quit")
        stop(display)


if __name__ == "__main__":
    main()
