#!/usr/bin/env python3
"""Checks the Qt interface on a session bus of its own: one instance, start
as a service, activation, opening a chat, the end after idling, what plays on
with the window closed, which the media keys of the system then rule, and the
loudspeaker of a call, where the system has a service for it.

The bus is private: it listens in a throwaway folder, knows no service files,
so it cannot start anything, and has no display in its environment.

    python3 tests/qt_bus.py [--app BINARY] [--out DIR]

--out is where the pictures of the call go.

Needs python-gobject, for the stand-in of that service, and what
tests/qt_shots.py needs.
"""

import argparse
import json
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


PLAYER = "org.mpris.MediaPlayer2.confluence"
# Run inside the interface: plays a voice message, with a finger on its
# position, and closes the maximized window, as the user would. Then it says how
# the window comes back.
CLOSER = """import QtQuick
import Confluence
Item {
    property int step: 0
    property var window: null
    Timer {
        interval: 100
        running: true
        repeat: true
        onTriggered: {
            if (step === 0 && App.visible) {
                App.openChat("whatsapp-1", "voices");
                step = Chat.chat === "voices" ? 1 : 0;
            } else if (step === 1 && !Chat.loading) {
                Player.play("q1-here-theirs");
                step = 2;
            } else if (step === 2 && Player.position > 200) {
                step = 3;
                window = tour.find("messages").Window.window;
                window.showMaximized();
                tour.hold("voice-seek", -30, 0, 200, -4);
            } else if (step === 3) {
                step = 4;
                console.warn("held at " + Player.message + " " + Player.fraction);
                tour.close();
            } else if (step === 4 && App.visible) {
                step = 5;
                console.warn("the window is back, maximized: " + (window.visibility === Window.Maximized));
            }
        }
    }
}
"""
# The service of a phone that takes the sound of a call to the earpiece or to
# the loudspeaker.
CALL_AUDIO = """
from gi.repository import Gio, GLib

NAME, PATH = "org.mobian_project.CallAudio", "/org/mobian_project/CallAudio"
INTERFACE = '''<node><interface name="org.mobian_project.CallAudio">
<method name="EnableSpeaker"><arg name="enable" type="b" direction="in"/><arg name="success" type="b" direction="out"/></method>
<property name="SpeakerState" type="u" access="read"/>
</interface></node>'''
state = 0


def call(bus, sender, path, interface, method, parameters, invocation):
    global state
    state = int(parameters.unpack()[0])
    print(method, state, flush=True)
    changed = GLib.Variant("(sa{sv}as)", (NAME, {"SpeakerState": GLib.Variant("u", state)}, []))
    bus.emit_signal(None, PATH, "org.freedesktop.DBus.Properties", "PropertiesChanged", changed)
    invocation.return_value(GLib.Variant("(b)", (True,)))


bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
bus.register_object(PATH, Gio.DBusNodeInfo.new_for_xml(INTERFACE).interfaces[0], call, lambda *_: GLib.Variant("u", state), None)
Gio.bus_own_name_on_connection(bus, NAME, Gio.BusNameOwnerFlags.NONE, lambda *_: print("there", flush=True), None)
GLib.MainLoop().run()
"""
# Run inside the interface: a call, first without that service, then with it,
# and until it goes away.
CALLER = """import QtQuick
import Confluence
Item {
    property int step: 0
    function next(what) {
        console.warn("call: " + what);
        ++step;
    }
    Component.onCompleted: tour.resize(360, 720)
    Timer {
        interval: 200
        running: true
        repeat: true
        onTriggered: {
            if (step === 0 && App.visible) {
                // Its buttons have their place by the next turn.
                if (Chat.chat !== "marta")
                    App.openChat("whatsapp-1", "marta");
                else if (tour.find("call-voice") && tour.tap("call-voice"))
                    step = 1;
            } else if (step === 1 && Calls.shown) {
                next("no loudspeaker " + !Calls.hasSpeaker + " " + !tour.find("call-speaker"));
                Calls.hangUp();
            } else if (step === 2 && !Calls.active && tour.read(tour.option("WANTED")) !== "") {
                tour.tap("call-video");
                step = 3;
            } else if (step === 3 && Calls.hasSpeaker) {
                step = 4;
            } else if (step === 4) {
                tour.shot("speaker");
                next("there is one, and it is off " + !Calls.speakerOn);
                tour.tap("call-speaker");
            } else if (step === 5 && Calls.speakerOn) {
                step = 6;
            } else if (step === 6) {
                tour.shot("speaker-on");
                next("it is on");
            } else if (step === 7 && !Calls.hasSpeaker) {
                next("it went away " + !tour.find("call-speaker"));
                Calls.hangUp();
            } else if (step === 8 && !Calls.active) {
                tour.finish(0);
            }
        }
    }
}
"""


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--app", default=os.path.join(ROOT, "qt", "build", "confluence-qt"))
    parser.add_argument("--out")
    options = parser.parse_args()
    app = options.app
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
        for name, *parameter in (("add-account",), ("settings",), ("settings-page", "storage"), ("settings-page", "kitchen"), ("accounts",), ("stickers",), ("appearance",), ("about",)):
            called = gdbus("ActivateAction", name, "[" + ", ".join(f"<'{one}'>" for one in parameter) + "]", "{}")
            assert called.returncode == 0, called.stderr
        # Only the settings ask for it.
        wait(lambda: '"storage_usage"' in log())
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

        play_on(app, env, home, processes, log)
        loudspeaker(app, env, home, processes, options.out)
        return 0
    finally:
        for process in reversed(processes):
            stop(process)
        for pid in leftovers(home):
            print(f"leftover process {pid}")
            os.kill(pid, 15)
        shutil.rmtree(home, ignore_errors=True)


def play_on(app, env, home, processes, log):
    """A voice message goes on without a window, and the program ends with it."""
    def player(method, *args, interface="org.mpris.MediaPlayer2.Player"):
        out = subprocess.run(["gdbus", "call", "--session", "--dest", PLAYER, "--object-path", "/org/mpris/MediaPlayer2", "--method", f"{interface}.{method}", *args],
                             env=env, capture_output=True, text=True, timeout=10)
        assert out.returncode == 0, out.stderr
        return out.stdout

    def says(name, interface="org.mpris.MediaPlayer2.Player"):
        return player("Get", interface, name, interface="org.freedesktop.DBus.Properties")

    def there():
        out = subprocess.run(["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path", "/", "--method", "org.freedesktop.DBus.NameHasOwner", PLAYER],
                             env=env, capture_output=True, text=True, timeout=10).stdout
        return "true" in out

    script = os.path.join(home, "closer.qml")
    with open(script, "w") as f:
        f.write(CLOSER)
    monitor_log = open(os.path.join(home, "monitor.log"), "w+")
    monitor = subprocess.Popen(["gdbus", "monitor", "--session", "--dest", PLAYER], env=env, stdout=monitor_log, stderr=monitor_log)
    processes.append(monitor)

    def logged(name):
        with open(os.path.join(home, name)) as f:
            return f.read()

    def start():
        with open(os.path.join(home, "app.log"), "w") as f:
            started = subprocess.Popen([app], env={**env, "CONFLUENCE_QT_TOUR": script, "CONFLUENCE_QT_TOUR_OUT": home}, stdout=f, stderr=f)
        processes.append(started)
        wait(lambda: "the window is closed and playing goes on" in logged("app.log"))
        wait(there)
        assert started.poll() is None
        return started

    assert not there(), "nothing plays yet"
    playing = start()
    # What a shell asks for, and a look at everything it may read.
    assert "Playing" in says("PlaybackStatus")
    about = says("Metadata")
    assert "Mensaje de voz de Notas de voz" in about and "'mpris:length': <int64 3" in about and "/app/confluence/track/t" in about, about
    every = player("GetAll", "org.mpris.MediaPlayer2.Player", interface="org.freedesktop.DBus.Properties")
    for name in ("PlaybackStatus", "Rate", "Metadata", "Volume", "Position", "MinimumRate", "MaximumRate", "CanGoNext", "CanGoPrevious", "CanPlay", "CanPause", "CanSeek", "CanControl"):
        assert f"'{name}'" in every, name + " is missing in " + every
    assert "'Confluence'" in says("Identity", "org.mpris.MediaPlayer2") and "app.confluence.Confluence" in says("DesktopEntry", "org.mpris.MediaPlayer2")
    position = lambda: int(says("Position").split("int64 ")[1].split(">")[0])
    at = position()
    time.sleep(0.3)
    assert position() > at, "the finger that was on it still holds it"
    player("Pause")
    wait(lambda: "Paused" in says("PlaybackStatus"))
    at = position()
    assert 200_000 < at < 3_300_000, at
    time.sleep(0.5)
    assert position() == at, "it moves while it is paused"
    assert playing.poll() is None, "it must stay while something is paused"
    player("SetPosition", "/app/confluence/track/tother", "0")
    assert position() == at, "that was for another track"
    player("SetPosition", about.split("objectpath '")[1].split("'")[0], "500000")
    wait(lambda: abs(position() - 500_000) < 60_000)
    player("Seek", "--", "-300000")
    wait(lambda: abs(position() - 200_000) < 60_000)
    player("Set", "org.mpris.MediaPlayer2.Player", "Rate", "<2.0>", interface="org.freedesktop.DBus.Properties")
    wait(lambda: "2.0" in says("Rate"))
    wait(lambda: '"speed": 200' in log())
    player("PlayPause")
    wait(lambda: "Playing" in says("PlaybackStatus"))
    print("a voice message plays on with the window closed, and the system pauses it, moves it and makes it faster")

    # The next one is gone, the one after it has to be fetched.
    player("Next")
    wait(lambda: "q3_2dremote" in says("Metadata"))
    player("Previous")
    wait(lambda: "q1_2dhere" in says("Metadata"))
    assert playing.wait(timeout=30) == 0
    assert not there()
    monitor.terminate()
    monitor.wait(timeout=10)
    told = logged("monitor.log")
    assert "PropertiesChanged" in told and "'PlaybackStatus': <'Paused'>" in told and "Seeked" in told, told
    assert "PropertiesChanged ('org.mpris.MediaPlayer2.Player', {'Position'" not in told
    print("the next ones follow, and the program ends with the last one")

    # With its window back it is as if that had never been closed.
    playing = start()
    player("Raise", interface="org.mpris.MediaPlayer2")
    wait(lambda: "the window is back" in logged("app.log"))
    assert "the window is back, maximized: true" in logged("app.log"), logged("app.log")
    player("Stop")
    wait(lambda: not there())
    time.sleep(1)
    assert playing.poll() is None, "it must stay while it has a window"
    subprocess.run(["gdbus", "call", "--session", "--dest", NAME, "--object-path", "/app/confluence/Confluence", "--method", "org.freedesktop.Application.ActivateAction", "quit", "[]", "{}"],
                   env=env, check=True, stdout=subprocess.DEVNULL, timeout=10)
    assert playing.wait(timeout=10) == 0
    with open(window_file(home)) as f:
        assert json.load(f)["maximized"] is True
    print("raised, it stays when nothing plays any more, and it is kept that the window filled the screen")


def window_file(home):
    return os.path.join(home, ".local", "state", "confluence", "window-qt.json")


def loudspeaker(app, env, home, processes, out):
    """The sound of a call goes where the user wants it, on a phone that can."""
    # One that fills the screen here is wider than that.
    os.remove(window_file(home))
    out = os.path.abspath(out or os.path.join(home, "pictures"))
    os.makedirs(out, exist_ok=True)
    script, wanted, log = (os.path.join(home, name) for name in ("caller.qml", "speaker-wanted", "caller.log"))
    with open(script, "w") as f:
        f.write(CALLER)

    def said():
        with open(log) as f:
            return f.read()

    with open(log, "w") as f:
        program = subprocess.Popen([app], env={**env, "CONFLUENCE_QT_TOUR": script, "CONFLUENCE_QT_TOUR_OUT": out, "CONFLUENCE_QT_TOUR_WANTED": wanted}, stdout=f, stderr=f)
    processes.append(program)
    wait(lambda: "call: no loudspeaker true true" in said())
    phone = subprocess.Popen([sys.executable, "-c", CALL_AUDIO], env=env, stdout=subprocess.PIPE, text=True)
    processes.append(phone)
    assert phone.stdout.readline() == "there\n"
    with open(wanted, "w") as f:
        f.write("yes")
    wait(lambda: "call: there is one, and it is off true" in said())
    assert phone.stdout.readline() == "EnableSpeaker 1\n"
    wait(lambda: "call: it is on" in said())
    phone.terminate()
    phone.wait(timeout=10)
    wait(lambda: "call: it went away true" in said())
    assert program.wait(timeout=10) == 0
    print("a call has a button for the loudspeaker while the system has a service for it")


def wait(check, seconds=30):
    deadline = time.time() + seconds
    while not check():
        if time.time() > deadline:
            raise TimeoutError("it did not happen in time")
        time.sleep(0.1)


if __name__ == "__main__":
    sys.exit(main())
