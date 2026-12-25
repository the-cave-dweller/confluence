#!/bin/sh
# Build confluence-<ui>_<version>_<arch>.deb into dist/ from already compiled
# binaries.
#
#   packaging/build-deb.sh [gtk|qt] [ARCH] [BIN_DIR] [QT_BINARY]
#
# The two packages hold the same service and one interface each, and replace
# each other: confluence-gtk for Phosh, GNOME and the rest, confluence-qt for
# Plasma and other Qt desktops. tools/install.sh picks one.
#
# ARCH is the Debian architecture (default: the one dpkg reports, else arm64).
# BIN_DIR holds the release binaries `confluence`, `confluenced` and
# `confluence-lottie` for that architecture (default: target/<triple>/release
# when it exists, else target/release when ARCH is the architecture of this
# machine). QT_BINARY is the Qt interface (default: qt/build/confluence-qt).
# Binaries built for another architecture are refused.
# Compile on the same Debian release the package is meant for, so the
# libraries match: see README.md.
set -e
cd "$(dirname "$0")/.."

ui=gtk
case "${1:-}" in
    gtk|qt) ui=$1; shift ;;
esac
host=$(dpkg --print-architecture 2>/dev/null || echo arm64)
arch=${1:-$host}
# The triple of Rust and the machine number of ELF for each architecture.
case "$arch" in
    arm64) triple=aarch64-unknown-linux-gnu; machine=183 ;;
    amd64) triple=x86_64-unknown-linux-gnu; machine=62 ;;
    *) echo "unsupported architecture: $arch" >&2; exit 1 ;;
esac
if [ -n "${2:-}" ]; then
    bin=$2
    [ -d "$bin" ] || { echo "no such directory: $bin" >&2; exit 1; }
else
    bin=target/$triple/release
    # A plain `cargo build --release` is for the machine it ran on.
    if [ ! -d "$bin" ] && [ "$arch" = "$host" ]; then
        bin=target/release
    fi
fi
front=$bin/confluence
[ "$ui" = qt ] && front=${3:-qt/build/confluence-qt}

# The machine an ELF binary runs on: bytes 18 and 19 of its header.
machine_of() {
    set -- $(od -An -tu1 -j18 -N2 "$1" 2>/dev/null)
    echo $(( ${1:-0} + ${2:-0} * 256 ))
}
for b in "$front" "$bin/confluenced" "$bin/confluence-lottie"; do
    [ -x "$b" ] || { echo "missing $b: build it first, see README.md" >&2; exit 1; }
    [ "$(machine_of "$b")" = "$machine" ] || { echo "$b is not built for $arch" >&2; exit 1; }
done

# The service is in both packages, and so is what it needs. It is linked to
# GStreamer for the sound of calls and uses elements of plugins-base and of
# pulseaudio; tools has gst-launch-1.0, for calls and to convert stickers and
# sound with plugins-good. It works without the recommended ones, but not as
# well: pipewire lists the cameras of a phone, plugins-bad takes the echo out
# of a call, and ffmpeg is the converter that is tried first.
if [ "$ui" = gtk ]; then
    depends="libc6, libgtk-4-1 (>= 4.12), libadwaita-1-0 (>= 1.5), libglib2.0-0t64 | libglib2.0-0, libgstreamer1.0-0, libgstreamer-plugins-base1.0-0, gstreamer1.0-tools, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-pulseaudio, dbus-user-session | dbus-x11"
    recommends="gstreamer1.0-pipewire, gstreamer1.0-plugins-bad, gstreamer1.0-libav, xdg-desktop-portal-gtk, ffmpeg"
    about="This package has the interface made with GTK 4 and libadwaita, for Phosh\n and GNOME. Install confluence-qt instead on Plasma and other Qt desktops.\n Both keep the same accounts and settings."
else
    depends="libc6, libqt6core6t64 (>= 6.8) | libqt6core6 (>= 6.8), libqt6gui6, libqt6widgets6, libqt6network6, libqt6dbus6, libqt6qml6, libqt6quick6, libqt6svg6, libqt6multimedia6, qml6-module-qtqml, qml6-module-qtqml-models, qml6-module-qtqml-workerscript, qml6-module-qtquick, qml6-module-qtquick-controls, qml6-module-qtquick-dialogs, qml6-module-qtquick-layouts, qml6-module-qtquick-templates, qml6-module-qtquick-window, qml6-module-qt-labs-folderlistmodel, qt6-qpa-plugins, qt6-svg-plugins, qt6-image-formats-plugins, qt6-wayland, libglib2.0-0t64 | libglib2.0-0, libgstreamer1.0-0, libgstreamer-plugins-base1.0-0, gstreamer1.0-tools, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-pulseaudio, dbus-user-session | dbus-x11"
    recommends="gstreamer1.0-pipewire, gstreamer1.0-plugins-bad, gstreamer1.0-libav, xdg-desktop-portal, ffmpeg"
    about="This package has the interface made with Qt 6 Quick, for Plasma, Plasma\n Mobile and other Qt desktops. Install confluence-gtk instead on Phosh and\n GNOME. Both keep the same accounts and settings."
fi

# The root Cargo.toml has the version of every program, and no other file does.
# A build that comes before a release adds its suffix (`~t1`) here: Cargo and
# CMake refuse the tilde.
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)~t2
root=$(mktemp -d)
chmod 755 "$root"
trap 'rm -rf "$root"' EXIT

install -d "$root/DEBIAN" "$root/usr/bin" \
    "$root/usr/share/applications" \
    "$root/usr/share/dbus-1/services" \
    "$root/usr/share/metainfo" \
    "$root/usr/share/icons/hicolor/scalable/apps" \
    "$root/usr/share/icons/hicolor/symbolic/apps" \
    "$root/usr/lib/systemd/user/graphical-session.target.wants" \
    "$root/etc/xdg/autostart" \
    "$root/usr/share/doc/confluence/docs"
install -m 755 "$front" "$root/usr/bin/confluence"
# The Qt interface is built with debugging symbols; the package goes without.
if [ "$ui" = qt ] && command -v strip >/dev/null 2>&1; then
    strip --strip-unneeded "$root/usr/bin/confluence" 2>/dev/null || true
fi
# The service, and the program it runs to draw Lottie stickers, which it can
# stop when one takes too long.
install -m 755 "$bin/confluenced" "$bin/confluence-lottie" "$root/usr/bin/"
install -d "$root/usr/libexec/confluence"
install -m 755 packaging/confluence-android-link "$root/usr/libexec/confluence/"
install -m 644 data/app.confluence.Confluence.desktop "$root/usr/share/applications/"
install -m 644 data/app.confluence.Confluence.service "$root/usr/share/dbus-1/services/"
install -m 644 data/app.confluence.Confluence.metainfo.xml "$root/usr/share/metainfo/"
install -m 644 data/icons/app.confluence.Confluence.svg "$root/usr/share/icons/hicolor/scalable/apps/"
install -m 644 data/icons/app.confluence.Confluence-symbolic.svg "$root/usr/share/icons/hicolor/symbolic/apps/"
install -m 644 data/icons/hicolor/symbolic/apps/*.svg "$root/usr/share/icons/hicolor/symbolic/apps/"
install -m 644 data/confluenced.service "$root/usr/lib/systemd/user/"
# Started with the graphical session of every user, like an enabled unit.
ln -s ../confluenced.service "$root/usr/lib/systemd/user/graphical-session.target.wants/confluenced.service"
install -m 644 data/confluenced-autostart.desktop "$root/etc/xdg/autostart/"
install -m 644 README.md LICENSE packaging/copyright "$root/usr/share/doc/confluence/"
# The README and the unit send the user to this page.
install -m 644 docs/BACKGROUND.md "$root/usr/share/doc/confluence/docs/"
# The licenses of the crates built into the programs go with the package.
python3 tools/third_party_notices.py | gzip -9n > "$root/usr/share/doc/confluence/THIRD-PARTY-LICENSES.txt.gz"
[ "$(gzip -dc "$root/usr/share/doc/confluence/THIRD-PARTY-LICENSES.txt.gz" | wc -l)" -gt 100 ] \
    || { echo "the third-party notices came out empty" >&2; exit 1; }

size=$(du -sk "$root/usr" | cut -f1)
sed -e "s/@UI@/$ui/" -e "s/@VERSION@/$version/" -e "s/@ARCH@/$arch/" -e "s/@SIZE@/$size/" \
    -e "s/@DEPENDS@/$depends/" -e "s/@RECOMMENDS@/$recommends/" -e "s/@ABOUT@/$about/" \
    packaging/control.in > "$root/DEBIAN/control"
install -m 755 packaging/postinst packaging/prerm "$root/DEBIAN/"
echo /etc/xdg/autostart/confluenced-autostart.desktop > "$root/DEBIAN/conffiles"

mkdir -p dist
dpkg-deb --root-owner-group --build "$root" "dist/confluence-${ui}_${version}_${arch}.deb"
