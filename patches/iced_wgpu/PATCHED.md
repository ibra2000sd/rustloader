# iced_wgpu 0.12.1, patched

The crates.io release of `iced_wgpu` 0.12.1 (MIT licence, unchanged apart
from the one hunk below), used through `[patch.crates-io]` in Rustloader's
`Cargo.toml`. Remove it with the iced upgrade (DEC-3).

## The change

`src/image.rs`, `Data::render`: return early when `instance_count` is 0.

Each image layer keeps two instance buffers, one for each filter method:
`nearest` (icons) and `linear` (photos). A layer with images of only one kind
still issued a draw for the other kind with an empty instance range,
`draw(0..6, 0..0)`. On this Mac (Intel, macOS 13, Metal) that draw rendered
one instance from whatever the buffer last held. That was the previous
screen's thumbnail, drawn over Settings or New Download whenever a scrolling
page had an icon layer and no photo.

## How it was found (2026-12-02)

Probes in `image.rs` logged every image draw during a screenshot render. The
layer that showed the stale photo reported `nearest 3, linear 0`, and the
stray picture was always the last image written to that layer's linear buffer.
With the guard, the same screens show no stray picture (see
`docs/engineering/next-generation/VISUAL_POLISH.md`).
