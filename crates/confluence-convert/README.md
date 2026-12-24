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

## Tests

    cargo test -p confluence-convert

Those that need `ffmpeg` or GStreamer say "skipped" where the program is
missing. With `CONFLUENCE_REQUIRE_TOOLS=1` they fail instead.

`rasterlottie` 0.3.0 draws some animated properties with the keyframes of
another one. `patches/rasterlottie-0.3.0-sample-cache.patch` corrects it and
says how; it takes effect once the workspace builds with the corrected
sources. Until then `siblings_keep_their_own_keyframes` is ignored.

## Third-party code

No source is copied into this directory, apart from the lines of
`rasterlottie` that the patch above shows. Compiled in through crates:

- libwebp, inside `libwebp-sys`: BSD-3-Clause, with a patent grant. The
  bindings are MIT.
- `rasterlottie`: MIT or Apache-2.0.
- `flate2`, `tempfile`, `serde_json`: MIT or Apache-2.0.

## Trying it

    cargo run --release -p confluence-convert --example convert -- webp in.tgs out.webp
