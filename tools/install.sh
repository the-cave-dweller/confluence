#!/bin/sh
# Installs the package that suits this system out of the ones next to this
# script: the Qt interface on Plasma and other Qt desktops, the GTK one on
# Phosh, GNOME and the rest, for the architecture of the machine.
#
#   tools/install.sh [gtk|qt]
#
# Run it as yourself: it asks for the password when it installs.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
arch=$(dpkg --print-architecture)
ui=${1:-}

if [ -z "$ui" ]; then
    case "${XDG_CURRENT_DESKTOP:-}:${XDG_SESSION_DESKTOP:-}:${DESKTOP_SESSION:-}" in
        *KDE*|*kde*|*[Pp]lasma*|*LXQt*|*lxqt*|*[Ll]omiri*) ui=qt ;;
        *GNOME*|*gnome*|*[Pp]hosh*|*XFCE*|*xfce*|*MATE*|*[Cc]innamon*|*[Bb]udgie*|*[Pp]antheon*|*sxmo*) ui=gtk ;;
    esac
fi
if [ -z "$ui" ]; then
    # No desktop to go by (a terminal over SSH): the toolkit that is already here.
    if dpkg -s libadwaita-1-0 >/dev/null 2>&1; then
        ui=gtk
    elif dpkg -s libqt6quick6 >/dev/null 2>&1; then
        ui=qt
    else
        ui=gtk
    fi
fi
case "$ui" in
    gtk|qt) ;;
    *) echo "usage: $0 [gtk|qt]" >&2; exit 2 ;;
esac

package=
newest=
for dir in "$here" "$here/.." "$here/../dist" "$PWD"; do
    for file in "$dir"/confluence-"$ui"_*_"$arch".deb; do
        [ -f "$file" ] || continue
        # Of several versions the highest one, as Debian orders them: 0.10
        # comes after 0.9, which the order of the names gets wrong.
        version=${file##*/confluence-"$ui"_}
        version=${version%_"$arch".deb}
        if [ -z "$package" ] || dpkg --compare-versions "$version" gt "$newest"; then
            package=$file
            newest=$version
        fi
    done
    [ -n "$package" ] && break
done
if [ -z "$package" ]; then
    echo "confluence-${ui}_*_${arch}.deb is not next to this script" >&2
    exit 1
fi

echo "Installing $(basename "$package") ($ui interface, $arch)"
if [ "$(id -u)" = 0 ]; then
    apt install "$package"
else
    sudo apt install "$package"
fi
