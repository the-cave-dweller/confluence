#!/usr/bin/env bash
# Build the GTK interface, its service and the sticker renderer. No package
# installation, signing, publishing or changes to the user's remotes.
set -euo pipefail
cd "$(dirname "$0")/.."
id=io.github.the_cave_dweller.Confluence
native=app.confluence.Confluence
platform=51
arch=${1:-$(uname -m)}
case "$arch" in
    aarch64) machine=183 ;;
    x86_64) machine=62 ;;
    *) echo "Unsupported Flatpak architecture: $arch" >&2; exit 1 ;;
esac

# An empty pair overrides local build credentials, including telegram-api.env.
# A user can supply their own credentials in the Telegram login form.
export CONFLUENCE_TELEGRAM_API_ID= CONFLUENCE_TELEGRAM_API_HASH=
export CONFLUENCE_FLATPAK_ID="$id"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target/flatpak}"
bin="$CARGO_TARGET_DIR"
if [[ "$arch" != "$(uname -m)" ]]; then
    export CARGO_BUILD_TARGET="$arch-unknown-linux-gnu"
fi
if [[ -n "${CARGO_BUILD_TARGET:-}" ]]; then
    bin="$bin/$CARGO_BUILD_TARGET"
fi
cargo build --locked --release --workspace
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
build="$root/build"
files="$build/files"
share="$files/share"
doc="$share/doc/confluence"
icons="$share/icons/hicolor"
mkdir -p "$files/bin" "$doc" "$share/applications" "$share/metainfo" \
    "$share/dbus-1/services" "$icons/scalable/apps" "$icons/symbolic/apps"
for name in confluence confluenced confluence-lottie; do
    exe="$bin/release/$name"
    if [[ $(od -An -tu2 -j18 -N2 "$exe") -ne $machine ]]; then
        echo "$exe was not built for $arch" >&2
        exit 1
    fi
    install -m755 "$exe" "$files/bin/"
done
for name in confluence confluenced; do
    grep -aFq "$id" "$files/bin/$name" || { echo "Wrong application ID in $name" >&2; exit 1; }
done

# The native package installs a systemd user service. In Flatpak the window
# starts the sibling service in its own sandbox instead.
sed "s/^Icon=.*/Icon=$id/" "data/$native.desktop" > "$share/applications/$id.desktop"
sed -e "s/^Name=.*/Name=$id/" -e 's|^Exec=/usr/|Exec=/app/|' \
    "data/$native.service" > "$share/dbus-1/services/$id.service"
install -m644 "data/icons/$native.svg" "$icons/scalable/apps/$id.svg"
install -m644 "data/icons/$native-symbolic.svg" "$icons/symbolic/apps/$id-symbolic.svg"
install -m644 data/icons/hicolor/symbolic/apps/*.svg "$icons/symbolic/apps/"
install -m644 LICENSE packaging/copyright "$doc/"
python3 tools/third_party_notices.py | gzip -9n > "$doc/THIRD-PARTY-LICENSES.txt.gz"
test "$(gzip -dc "$doc/THIRD-PARTY-LICENSES.txt.gz" | wc -l)" -gt 100

meta="$share/metainfo/$id.metainfo.xml"
sed -e "s/$native/$id/g" \
    -e '/<metadata_license>/a\  <developer id="io.github.the_cave_dweller"><name>the-cave-dweller</name></developer>\n  <url type="homepage">https://github.com/the-cave-dweller/confluence</url>' \
    -e 's|<project_license>.*</project_license>|<project_license>LicenseRef-proprietary</project_license>|' \
    "data/$native.metainfo.xml" > "$meta"
desktop-file-validate "$share/applications/$id.desktop"
appstreamcli validate --no-net "$meta"
appstream-compose --prefix="$files" --origin=flatpak --basename="$id" "$id"
test -s "$share/app-info/xmls/$id.xml.gz"

# The binaries are already built for the target. Construct the application
# tree directly so a cross build does not need to execute the target SDK.
cat > "$build/metadata" <<EOF
[Application]
name=$id
runtime=org.gnome.Platform/$arch/$platform
sdk=org.gnome.Sdk/$arch/$platform
EOF
flatpak build-finish --command=confluence --share=network --share=ipc \
    --socket=wayland --socket=fallback-x11 --device=dri --socket=pulseaudio \
    --talk-name=org.freedesktop.Notifications "$build"
flatpak build-export --arch="$arch" "$root/repo" "$build" stable
bundle="$id-$arch.flatpak"
mkdir -p dist
flatpak build-bundle --arch="$arch" \
    --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
    "$root/repo" "$root/$bundle" "$id" stable
mv "$root/$bundle" dist/
(cd dist && sha256sum "$bundle" > "$bundle.sha256")
echo "dist/$bundle"
