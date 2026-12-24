# confluence-convert

Converts animated stickers between Telegram's formats (Lottie `.tgs`, WebM
video) and animated WebP, the format of WhatsApp and Matrix. Makes voice notes
and audio files fit to send, see [below](#voice-notes-and-audio-files).

| From | To | How |
| --- | --- | --- |
| `.tgs` | WebP | `rasterlottie` draws the frames, libwebp encodes them |
| WebM | WebP | `ffmpeg` or `gst-launch-1.0` decodes VP9, libwebp encodes |
| WebP | WebM | libwebp decodes, `ffmpeg` or `gst-launch-1.0` encodes VP9 |

The limits of each network are constants in `src/webp.rs` and `src/vp9.rs`,
with the page they come from.

WebM keeps transparency as a second VP9 stream. `src/webm.rs` takes the two
streams apart and puts them together, so the programs only ever see plain VP9
and the GStreamer elements of the "base" and "good" sets are enough.

## The drawing program

    confluence-lottie animated|still INPUT OUTPUT

A second program of this crate that draws one `.tgs` to a WebP file and exits.
A single frame of a strange file can take minutes, and only a process can be
stopped in the middle of one. `src/helper.rs` starts it where it finds it, and
kills it after 120 seconds, drawing and encoding together:

1. the file that `CONFLUENCE_LOTTIE_HELPER` names;
2. `confluence-lottie` next to the program that is running;
3. `confluence-lottie` in `PATH`.

Without it the library draws the same by itself and looks at the time only
between frames. It does so too when the program fails for a reason that is not
the animation: it does not start, it does not know its command line (exit
status 2), it cannot read its input or write its output (3), or somebody else
stops it (SIGHUP, SIGINT, SIGTERM). What it refuses (1), dies of or takes too
long over is an error.

## Voice notes and audio files

`src/voice.rs`. A voice note is one Ogg stream of mono Opus. `inspect()` tells
whether a file is one from its first and last bytes, without running a program;
`prepare()` converts the others. `audio_mime()` names the audio formats that
WhatsApp plays; `prepare_audio()` converts the others to Opus.

`ffmpeg` with `libopus` is used where it is installed, else `gst-launch-1.0`.
They work in a private directory where the file is always called `in`, so its
own name never reaches a command line. `CONFLUENCE_NO_CONVERTER=1` makes the
module behave as if neither were installed.

## Needed to build

A C compiler, for libwebp. Rust 1.92 or later, for `rasterlottie`.

## Needed to run

Nothing for `.tgs`, nor for sound that is already right. For video and for
other sound, either of:

- `ffmpeg`
- `gstreamer1.0-tools`, `gstreamer1.0-plugins-base` and
  `gstreamer1.0-plugins-good`

`capabilities()` tells what was found for video, `voice::converter()` for sound.

[The drawing program](#the-drawing-program) is optional too, but belongs in
every package that has a program with this crate in it.

## Tests

    cargo test -p confluence-convert

Those that need `ffmpeg` or GStreamer say "skipped" where the program is
missing. With `CONFLUENCE_REQUIRE_TOOLS=1` they fail instead.

The unit tests draw without the drawing program; `tests/lottie_helper.rs` is
about it.

`rasterlottie` 0.3.0 draws some animated properties with the keyframes of
another one. `patches/rasterlottie-0.3.0-sample-cache.patch` corrects it and
says how; the workspace builds with the corrected sources, which are in
`third_party/rasterlottie`.

## Third-party code

No source is copied into this directory, apart from the lines of
`rasterlottie` that the patch above shows. Compiled in through crates:

- libwebp, inside `libwebp-sys`: BSD-3-Clause, with a patent grant. The
  bindings are MIT.
- `rasterlottie`, modified as said above: MIT or Apache-2.0.
- `flate2`, `tempfile`, `serde_json`: MIT or Apache-2.0.

## Trying it

    cargo run --release -p confluence-convert --example convert -- webp in.tgs out.webp
