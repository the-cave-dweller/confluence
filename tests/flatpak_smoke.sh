#!/usr/bin/env bash
# Test the installed bundle without giving the demo a display, network or real
# session bus. The test files go over stdin, not through a filesystem grant.
set -euo pipefail
cd "$(dirname "$0")"
id=io.github.the_cave_dweller.Confluence
tar -cf - daemon_smoke.py flatpak_smoke.py | flatpak run --user --command=sh \
    --unshare=network --unshare=ipc --nosocket=wayland --nosocket=x11 \
    --nosocket=fallback-x11 --nosocket=pulseaudio --nodevice=all "$id" -eu -c '
    umask 077
    cd "$(mktemp -d /var/tmp/confluence.XXXXXX)"
    export HOME="$PWD" XDG_RUNTIME_DIR="$PWD/run" XDG_DATA_HOME="$PWD/data"
    export XDG_CONFIG_HOME="$PWD/config" XDG_CACHE_HOME="$PWD/cache" XDG_STATE_HOME="$PWD/state"
    export CONFLUENCE_DEMO=1 CONFLUENCE_METERED=0 GDK_BACKEND=broadway BROADWAY_DISPLAY=:7
    export GSK_RENDERER=cairo GTK_A11Y=none
    mkdir run data config cache state
    tar -xf -
    exec dbus-run-session -- python3 flatpak_smoke.py
'
