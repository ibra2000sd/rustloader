# librqbit 9.1.0, patched

The crates.io release of `librqbit` 9.1.0 (Apache-2.0, `LICENSE`), used
through `[patch.crates-io]` in Rustloader's `Cargo.toml`. `src`, `examples`,
`resources`, `Cargo.toml`, `build.rs` and `README.md` are the release's,
unchanged apart from the two hunks below. Left out: the release's `webui`
folder (the sources of rqbit's web page, built only with the `webui`
feature, which Rustloader does not turn on), its `Cargo.lock`,
`Cargo.toml.orig`, `.gitignore` and `.cargo_vcs_info.json`. `LICENSE` is the
notice the two other patched crates carry; the release names its licence in
`Cargo.toml` and ships no file.
Remove this copy when a librqbit release has both checks.

## The changes

### 1. Metadata a peer sends out of turn

`src/peer_info_reader/mod.rs`, `Handler::on_received_message`: a piece of a
torrent's metadata that was not asked for is an error, and the peer is
dropped like any other that breaks the protocol.

The pieces are collected in a list that exists from the moment the peer
says how large the metadata is until the last piece is in. A piece that
arrived outside that time was put through `unwrap()` on a list that was not
there. Rustloader's release build aborts on a panic, so one peer answering
a magnet link's search closed the app.

Found on 2026-12-05 by the second security review of the torrent work.
Rustloader's test, which panics at that `unwrap()` with the change taken
out: `metadata_a_peer_sends_out_of_turn_is_refused_without_a_panic` in
`src/torrent/engine.rs`.

### 2. How many peers a peer may name

`src/torrent_state/live/mod.rs`, `on_pex_message`: the peers a peer names
(peer exchange) are added while a torrent knows fewer than 4096 peers
(`MOST_KNOWN_PEERS`).

Every address named was added, with its own record, and the engine gives
up on an address that does not answer only after tries spread over a day. A peer
could keep naming addresses that do not exist, and the app's memory grew
with each message.

The limit is on what peer exchange adds. Peers from trackers, the DHT and
local discovery count towards the 4096 and are still added past it: a
torrent that knows that many loses only what other peers would have named.
How many are known is read once for each message, and peers' messages are
handled side by side, so messages that arrive at the same moment can each
add up to the room there was: the number can pass 4096 by that much, and
no further.

Found by the same review. Rustloader's test, which counts 8001 known peers
after four messages of 2000 with the change taken out:
`a_peers_lists_of_other_peers_are_taken_up_to_a_limit` in
`src/torrent/engine.rs`.

Upstream's `main` (`f23bacd`, of 2026-11-03) had both on 2026-12-05, and
9.1.0 was the newest release on crates.io.
