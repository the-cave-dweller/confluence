# Confluence, Qt interface

The interface for Plasma (desktop and Mobile), LXQt and Lomiri. It is a second
client of the same daemon as the GTK one (`crates/confluence-app`), with the
same functions and the same settings. It holds no accounts or messages itself.

## Build

Needs Qt 6.8 or later, CMake 3.22, a C++20 compiler and Python 3.

    cmake -S qt -B qt/build -G Ninja
    cmake --build qt/build

The result is one file, `qt/build/confluence-qt`: the QML, the texts and the
icons are inside it. Packages install it as `/usr/bin/confluence`. Its version
is the one in the root `Cargo.toml`, read by the first command: run it again
when that changes. `-DBUILD_TESTING=OFF` leaves the tests out.

On Debian:

- To build: `cmake ninja-build g++ python3 qt6-base-dev qt6-declarative-dev
  qt6-svg-dev qt6-multimedia-dev`.
- To run, besides the libraries it is linked to: `qml6-module-qtquick
  qml6-module-qtquick-templates qml6-module-qtquick-dialogs
  qml6-module-qtqml-models qml6-module-qtqml-workerscript`, with
  `qt6-image-formats-plugins` for WebP and `qt6-svg-plugins` for SVG
  wallpapers. Voice messages and the pictures of calls use `gst-launch-1.0`:
  `gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good
  gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly gstreamer1.0-libav`.

## How it is made

`src/` holds bridges, QObjects that QML sees as singletons of the module
`Confluence`: `App`, `T` (texts), `Theme`, `Accounts`, `Chats`, `Chat`,
`Library`, `SignIn`, `Calls`, `Recorder` and `Player`. `Link` is the only one
that talks to the daemon; it starts it if needed and connects again when it
goes away. `Paging` is the arithmetic of older messages. `Activation` is the
program on the session bus: one instance, `--gapplication-service`,
`--chat ACCOUNT CHAT`. Without a bus it runs as a plain window.

`qml/` holds the screens, drawn over `QtQuick.Templates` with the colours of
`Theme`. `Ui` lets any screen ask for a question, a menu or a file. File
dialogs are the desktop's own where there are any.

- **Texts** come from the table in `crates/confluence-app/src/i18n.rs`, read by
  `tools/texts.py` during the build. What only this interface says is in
  `texts.json`; a text in both is taken from the first, with a warning. The
  build ends with an error when a text has no translation. One that is not
  written where it is looked up is marked with `QT_TR_NOOP`.
- **Icons** are the ones in `icons/` and `data/icons`, painted in the colour of
  the text.
- **Appearance** is `~/.config/confluence/appearance.json`, shared with the GTK
  interface; a change made by one shows in the other at once. On Plasma the
  default accent is the highlight of the colour scheme.
- **Animated stickers** use the WebP plugin of Qt (`AnimatedImage`), and stop
  while the window is not visible.

## Rules

- What can be tapped is at least 44 px. Nothing depends on hover or on a
  keyboard.
- One column under 700 px, two from there on. Text columns have a widest size.
- No polling and no animation at rest.
- A field takes the focus only when the user asked to write.
- Text that comes from outside is always plain text (`Txt`).
- A property never starts with `on` and a capital: QML takes it for a handler.
- No Qt function newer than 6.8, no KDE Frameworks.
- Names, comments and log messages in English; the interface in Spanish and
  English.

## Tests

    ctest --test-dir qt/build --output-on-failure   # what needs no window
    python3 tests/qt_shots.py OUT_DIR               # screenshots of every screen
    python3 tests/qt_bus.py                         # single instance and activation

Each file of `qt/tests/` is one test. To add one, write `qt/tests/NAME.cpp`
with a class of Qt Test and end it with `CONFLUENCE_TEST(Class, "NAME")` and
`#include "NAME.moc"`; `ctest` runs it after the next build. All the sources
but `main.cpp` are at hand, and `Peer.h` is the other end of `Link` for what
depends on the answers of the daemon. The program that holds them,
`qt/build/confluence-qt-tests [NAME [FUNCTION]]`, is not installed.

All of them run off screen in a throwaway home, without the session bus, a
microphone, a camera or a sound card. The second drives the program with
`tests/qt_tour.qml`, which the variable `CONFLUENCE_QT_TOUR` loads;
`tests/qt_fake_daemon.py` stands in for the daemon where the demo account
falls short. Variables of the program that tests set:

- `CONFLUENCE_MICROPHONE` and `CONFLUENCE_CAMERA`: the GStreamer element to
  record from.
- `CONFLUENCE_AUDIO_SINK`: with any value, no sound device is opened to play.
- `CONFLUENCE_KEEP_SERVICE=1`: the daemon is not started when it is not there.

## Not there yet

- Deleting or editing a sent message: the daemon has no request for either.
- When the other side of a call asks for a key picture, none is made at once;
  there is one every two seconds.
