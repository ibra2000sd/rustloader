# librqbit-tracker-comms 9.1.0, patched

The crates.io release of `librqbit-tracker-comms` 9.1.0 (Apache-2.0,
`LICENSE`; unchanged apart from what is listed below), used through
`[patch.crates-io]` in Rustloader's `Cargo.toml`. Remove it when a librqbit
release has both.

## The changes

### 1. A tracker's reply is bounded

`src/tracker_comms.rs`, `tracker_one_request_http`: one request to an HTTP
tracker, with its reply, takes at most 30 seconds, and at most 1 MiB of the
reply is read (`HTTP_REPLY_TIME`, `HTTP_REPLY_BYTES`). Past either the
request fails, and the tracker is asked again later as after any failure.

The reply was read with `response.bytes()` on a client that has no timeout.
A tracker named by a torrent could answer with a body that never ends, and
the app's memory grew for as long as the torrent was checked, downloaded or
shared. A real reply is small: 6 bytes for each peer in the compact form.

Found on 2026-12-05 by the security review of the torrent work, which read
the path. Rustloader's test:
`a_tracker_that_never_stops_answering_is_hung_up_on` in
`src/torrent/engine.rs`.

### 2. An announce goes to public addresses only

`src/public_only.rs` (new), used from `src/tracker_comms.rs`:

- HTTP announces are made with this crate's own client, not the one the
  session passes in (the field stays, unread). It follows a redirect only to
  a public address, at most three of them, resolves a name to its public
  addresses only and connects to exactly those, and uses no proxy.
- A UDP tracker's name is called at its public addresses only
  (`udp_tracker_to_socket_addrs`).

A tracker is named by the torrent. The session's client followed any
redirect and resolved any name, so a tracker on the internet could pass the
announce (a GET with the path and query it chooses) to this Mac or to a
device on its network, and a name could simply resolve there.

What it does not do, and what follows from it:

- An address written as numbers in the tracker's own URL is not judged
  here. The caller reads it before handing it over (Rustloader:
  `torrent::input::is_tracker`).
- The session's proxy and bind device do not apply to HTTP announces. Do not
  set either in `SessionOptions` without changing this file first.
- The announce's User-Agent is `Rustloader`, without a version.

Found on 2026-12-05: the security review recorded it as a limit of
librqbit; an automated review of the commit that added this copy asked for
it to be closed here, and it was reproduced before the change. Rustloader's
test: `a_tracker_cannot_send_an_announce_into_this_network` in
`src/torrent/engine.rs`. This crate's own:
`cargo test -p librqbit-tracker-comms --lib public_only`.

Upstream's `main` had both on 2026-12-05.
