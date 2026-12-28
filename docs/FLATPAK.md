# Confluence on Flatpak

The GTK 4 and libadwaita bundle targets Phosh and desktop Linux. The CI job
runs on a native machine for each architecture and leaves private build artifacts.
It runs on a version tag or manual dispatch. The Debian workflow still produces
both GTK and Qt packages for arm64 and amd64.

| Device | File |
| --- | --- |
| FuriPhone FLX1s and other 64-bit ARM devices | `io.github.the_cave_dweller.Confluence-aarch64.flatpak` |
| 64-bit Intel and AMD PCs | `io.github.the_cave_dweller.Confluence-x86_64.flatpak` |

## Building and testing

Use the Rust, GTK and GStreamer dependencies in the README, plus Flatpak,
AppStream, appstream-util and desktop-file-utils. The build runs Cargo with the
lockfile, exports the three binaries with the desktop entry, D-Bus activation
file, icons, AppStream data and license notices, then writes the bundle and a
SHA-256 checksum to `dist/`. Cross builds require the Rust target, linker and
pkg-config sysroot for the selected architecture.

```sh
packaging/build-flatpak.sh
(cd dist && sha256sum -c "io.github.the_cave_dweller.Confluence-$(uname -m).flatpak.sha256")
flatpak install --user --bundle "dist/io.github.the_cave_dweller.Confluence-$(uname -m).flatpak"
tests/flatpak_smoke.sh
```

The CI job also checks the bundle's name, architecture, release version, runtime
repository, permissions, icons and AppStream record with `tests/flatpak_bundle.py`.

The smoke test runs inside the installed GNOME 51 runtime. It checks dynamic libraries,
starts GTK on a private Broadway display, connects to the service GTK launched,
links a demo account, submits two PNGs, checks the caption and replays the
request. It uses a temporary profile, a private D-Bus session and no network.

## Integration

The Flatpak ID is `io.github.the_cave_dweller.Confluence`. The system package
keeps `app.confluence.Confluence`. Each installation uses its own application
bus name, media player name, settings, sessions and history. Opening the Flatpak
for the first time requires linking accounts. Telegram asks for the user's API
ID and API hash. The packaging script excludes the builder's credentials.

The GTK process starts the service inside the sandbox. Later launches can reach
it through the per-app runtime directory. Systemd user units, the host Android
integration and login autostart are specific to native packages. Background
operation in Flatpak depends on the desktop's background policy.

The bundle uses Wayland with an X11 fallback, graphics acceleration, networking,
audio input and output and desktop notifications. GTK uses the document portal
for selected files. There is no home directory grant or general access to host
commands. Camera availability depends on sandbox access to a video source.

## Launching from another application

A native launcher can use the exported desktop file with GIO. If both editions
are installed, present the choices by desktop ID and confirm which one to open.
Activation takes no message or recipient. A sandboxed launcher can activate the
Flatpak over the session bus using the following values.

| Field | Value |
| --- | --- |
| Destination | `io.github.the_cave_dweller.Confluence` |
| Object | `/io/github/the_cave_dweller/Confluence` |
| Method | `org.freedesktop.Application.Activate` |
| Platform data | Empty `a{sv}` dictionary |

The caller needs permission to talk to that bus name. This permission covers
the destination's other exported interfaces too. For a launcher that should
only be able to open apps, prefer a native component accepting approved desktop
IDs and a single activation operation. Never derive command lines from speech.

## Offline integration experiment

On a test phone with a system installation of the GNOME 51 runtime, run

```sh
python3 tests/flatpak_pair.py "dist/io.github.the_cave_dweller.Confluence-$(uname -m).flatpak"
```

The test creates a temporary Flatpak user installation. It installs the actual
bundle and a separate mock provider. It checks that the channel is invisible
by default, grants a temporary runtime directory for the test, and exercises
the existing delegation protocol with refusal, a simulated consent, a single
synthetic conversation and revocation. Neither sandbox has network access.

This checks transport and application behavior only. The test peer provides
no production authentication. ARTON still needs to verify the installed
caller, prompt for each permission and revoke stale grants after an update.
The release bundle does not request that test directory or host execution.

## FuriHub release checklist

- Check the [submission form](https://github.com/FuriHub/repo/issues/new?template=add-app.yml)
  and [repository](https://github.com/FuriHub/repo) before submission.
- Keep the application ID, version in AppStream, release tag and download names
  consistent. The runtime repository in each bundle points to Flathub.
- Record the device, FuriOS version and known limitations. Test touch input,
  picking files, notifications, audio and cameras separately on the device.
- Section 4.2 of the project license requires prior written permission for
  third-party redistribution. Obtain it before requesting inclusion.
- Use a public, stable release containing the ARM bundle. A separate public
  repository for approved release artifacts can keep the source project private.
  FuriHub can match the file names above without a custom asset pattern.

Building the bundles does not publish a release, add a remote to the phone or
request inclusion in FuriHub.
