#!/usr/bin/env python3
"""Checks the Qt interface on a session bus of its own: one instance, start
as a service, activation, opening a chat, and the end after idling.

The bus is private: it listens in a throwaway folder, knows no service files,
so it cannot start anything, and has no display in its environment.

    python3 tests/qt_bus.py [--app BINARY]
"""

import os
import subprocess
import sys
import tempfile
import shutil
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "tests"))
from qt_shots import environment, leftovers, stop  # noqa: E402

NAME = "app.confluence.Confluence"
CONFIG = """<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={path}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"""


def main():
    app = sys.argv[2] if len(sys.argv) > 2 else os.path.join(ROOT, "qt", "build", "confluence-qt")
    home = tempfile.mkdtemp(prefix="confluence-qt-", dir="/var/tmp")
    processes = []
    try:
        env = environment(home, "es_MX.UTF-8")
        bus = os.path.join(home, "bus")
        with open(os.path.join(home, "bus.conf"), "w") as f:
            f.write(CONFIG.format(path=bus))
        env["DBUS_SESSION_BUS_ADDRESS"] = "unix:path=" + bus
        processes.append(subprocess.Popen(["dbus-daemon", "--nofork", "--config-file=" + os.path.join(home, "bus.conf")], env=env))
        fake_log = open(os.path.join(home, "daemon.log"), "w+")
        processes.append(subprocess.Popen(
            [sys.executable, os.path.join(ROOT, "tests", "qt_fake_daemon.py"), os.path.join(home, "run", "confluence", "daemon.sock"), os.path.join(home, "made-up")],
            env=env, stdout=fake_log, stderr=fake_log))
        wait(lambda: os.path.exists(bus) and os.path.exists(os.path.join(home, "run", "confluence", "daemon.sock")))

        def log():
            with open(fake_log.name) as f:
                return f.read()

        def owned():
            out = subprocess.run(["dbus-send", "--session", "--print-reply", "--dest=org.freedesktop.DBus", "/", "org.freedesktop.DBus.NameHasOwner", "string:" + NAME],
                                 env=env, capture_output=True, text=True, timeout=10).stdout
            return "true" in out

        def gdbus(method, *args):
            return subprocess.run(["gdbus", "call", "--session", "--dest", NAME, "--object-path", "/app/confluence/Confluence",
                                   "--method", "org.freedesktop.Application." + method, *args], env=env, capture_output=True, text=True, timeout=10)

        # As the desktop starts it: no window until asked, then it stays.
        service = subprocess.Popen([app, "--gapplication-service"], env=env)
        processes.append(service)
        wait(owned)
        wait(lambda: "list_chats" in log())
        assert '"focus"' not in log() or '["' not in log().split('"focus"')[-1].split("\n")[0]
        called = gdbus("ActivateAction", "open-chat", "[<('whatsapp-1', 'marta')>]", "{}")
        assert called.returncode == 0, called.stderr
        wait(lambda: '"chat": "marta"' in log())
        print("a service start answers open-chat")

        started = time.time()
        second = subprocess.run([app, "--chat", "telegram-1", "pablo"], env=env, timeout=10)
        assert second.returncode == 0
        wait(lambda: '"chat": "pablo"' in log())
        print(f"a second start with --chat hands over and ends in {time.time() - started:.1f} s")
        assert subprocess.run([app], env=env, timeout=10).returncode == 0
        for name in ("add-account", "accounts", "stickers", "appearance", "about"):
            called = gdbus("ActivateAction", name, "[]", "{}")
            assert called.returncode == 0, called.stderr
        assert gdbus("Activate", "{}").returncode == 0
        assert gdbus("Open", "[]", "{}").returncode == 0
        bad = gdbus("ActivateAction", "open-chat", "[<'one'>]", "{}")
        assert bad.returncode == 0, bad.stderr
        time.sleep(11)
        assert service.poll() is None, "it must stay while it has a window"
        assert gdbus("ActivateAction", "quit", "[]", "{}").returncode == 0
        assert service.wait(timeout=10) == 0
        print("every action is taken, the window outlives the idle time, and quit ends it")

        idle = subprocess.Popen([app, "--gapplication-service"], env=env)
        processes.append(idle)
        assert idle.wait(timeout=20) == 0
        print("a service nobody asks for a window ends on its own")
        return 0
    finally:
        for process in reversed(processes):
            stop(process)
        for pid in leftovers(home):
            print(f"leftover process {pid}")
            os.kill(pid, 15)
        shutil.rmtree(home, ignore_errors=True)


def wait(check, seconds=30):
    deadline = time.time() + seconds
    while not check():
        if time.time() > deadline:
            raise TimeoutError("it did not happen in time")
        time.sleep(0.1)


if __name__ == "__main__":
    sys.exit(main())
