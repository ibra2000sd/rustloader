# librqbit-core 9.1.0, patched

The crates.io release of `librqbit-core` 9.1.0 (Apache-2.0, `LICENSE`;
unchanged apart from the hunks below), used through `[patch.crates-io]` in
Rustloader's `Cargo.toml`. Remove it when a librqbit release has both checks.

## The changes

### 1. A piece length that cannot be right

`src/lengths.rs`, `Lengths::new`: a piece length of 0, or a piece count that
does not fit `u32`, is an error (`Error::BadTorrentPieceLength`, added in
`src/error.rs`).

Every torrent's metadata goes through this function: a `.torrent` file's
(`TorrentMetaV1Info::validate`) and what a peer sends for a magnet link
(`librqbit`'s `session.rs`, before Rustloader sees it). With a piece length
of 0 the line `total_length.div_ceil(piece_length as u64)` divides by zero.
Rustloader's release build aborts on a panic, so one such torrent, or one
peer answering a magnet link's check, closed the app. A count over `u32` was
cut short by `as u32`, and `total_pieces - 1` could wrap.

Found on 2026-12-05 by the security review of the torrent work, which read
the path. Rustloader's test:
`a_torrent_whose_piece_length_cannot_be_right_is_refused` in
`src/torrent/engine.rs`.

### 2. An id that decodes to the wrong number of bytes

`src/hash_id.rs`, `Id::from_str`: a base32 string that decodes to another
number of bytes than the id has is an error.

The function took a string for base32 by its length alone, decoded it, and
copied the result into the id with `copy_from_slice`, which panics when the
lengths differ. They can: 32 characters that end in `=` padding are fewer
than 20 bytes, and the 56 characters accepted for a 32-byte id are 35 bytes.
`Magnet::parse` hands it the text after `urn:btih:` and `urn:btmh:1220`, so
a magnet link (pasted, copied, clicked in a browser, sent by the extension)
closed the app.

Found on 2026-12-05 by an automated review of the commit that added this
copy, and reproduced before the change. Rustloader's test:
`links_that_are_not_usable_magnets_are_refused` in `src/torrent/input.rs`.

Upstream's `main` had both faults on 2026-12-05.
