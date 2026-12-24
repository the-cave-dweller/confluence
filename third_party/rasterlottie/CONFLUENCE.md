# This copy is modified

These are the sources of rasterlottie 0.3.0 as published on crates.io (commit
7ccb665b1f969bd750ae7f7c881e4cf7a0255e47 of
https://github.com/neodyland/rasterlottie), with one correction made for
Confluence in December 2026. The authors of rasterlottie have no part in it.

Changed files:

- `src/render/values.rs`
- `src/render/drawing_paths.rs`

Everything else is as published, `Cargo.toml` and its version included. This
file was added.

## What was changed, and why

The renderer keeps the parsed keyframes of each animated property under the
address of the property. Some properties are not stored in the model but built
again every time they are asked for, so two of them are often found at the
same address, and the second was then drawn with the keyframes of the first:
two groups that turn each their own way turned together.

Those properties are now sampled without that cache: the rotation of a group,
the end of a trim path, the colours, end point and highlight length of a
gradient, the roundness of a rectangle, every property of a polystar, the dash
pattern of a stroke and the transform of a repeater.

The change as a patch, to apply to another version, is
`crates/confluence-convert/patches/rasterlottie-0.3.0-sample-cache.patch`. The
test `siblings_keep_their_own_keyframes` of that crate fails without it.

## Use

`[patch.crates-io]` in the `Cargo.toml` of the workspace puts this copy in the
place of the published one. Once a release of rasterlottie has the correction,
remove that line, this directory and the patch.

## Licence

As the original: MIT or Apache-2.0, see `LICENSE-MIT` and `LICENSE-APACHE`.
