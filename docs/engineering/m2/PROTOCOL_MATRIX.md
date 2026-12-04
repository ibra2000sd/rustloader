# M2 protocol matrix

What Rustloader's torrent support does, feature by feature. Each row has
exactly one of four states:

- **Supported and tested**: a test in this repository runs it.
- **Supported by dependency but not tested**: librqbit 9.1.0 implements it
  and Rustloader leaves it on, but no test here exercises it.
- **Unsupported**: it does not work, and what happens instead is stated.
- **Deferred with justified limitation**: left out on purpose, with the
  reason.

"Tested" means a loopback swarm on one Mac. What was run once against the
public network is in the last section and changes no row's state. Engine
facts were read in the librqbit 9.1.0 source in the cargo registry on
2026-12-04.

| Feature | State | Evidence or reason |
|---|---|---|
| Peer wire protocol over TCP, v1 piece hashing (BEP 3) | Supported and tested | `selected_files_arrive_whole_and_the_torrent_then_leaves_the_session`; `tests/gui_headless.rs` |
| `.torrent` file, multi-file | Supported and tested | the tests above; `preview.rs` tests |
| `.torrent` file, single-file | Supported and tested | `a_single_file_torrent_arrives_as_its_file` |
| Magnet link, v1, hex and base32 hash | Supported and tested | `a_plain_magnet_gives_its_hash_name_and_trackers`, `a_base32_hash_is_the_same_torrent_as_its_hex_form` |
| Metadata from peers (BEP 9, BEP 10) | Supported and tested | `a_magnet_link_gets_its_file_list_from_a_peer_before_anything_is_written` |
| Magnet `so=` select-only (BEP 53) | Supported and tested | parsing: `select_only_lists_files_and_ranges`; the card pre-ticks the listed files (`tests/gui_headless.rs`, the magnet scenario) |
| Selective download | Supported and tested | `a_torrents_selected_files_land_in_the_library_and_nothing_else_does`, `files_chosen_again_while_a_torrent_runs_arrive_and_the_choice_is_kept` |
| Watching a file while it downloads: verified bytes only, pieces after the read position first | Supported and tested | `a_player_reads_its_file_while_the_torrent_downloads_and_nobody_else_reads_anything`; the actor test (watch, pause, hand-over to the library); `tests/gui_headless.rs` (the Watch button to a player's read); AVPlayer runs in `WATCH_WHILE_DOWNLOADING.md` |
| Re-verification on resume and after damage | Supported and tested | `forgetting_a_torrent_frees_its_folder_and_damage_is_fetched_again`, `a_paused_torrent_survives_a_restart_and_a_cancelled_one_leaves_nothing` |
| HTTP and HTTPS trackers (BEP 3) | Supported by dependency but not tested | tests run with trackers off; which trackers reach the session is tested (`the_session_is_given_only_the_trackers_the_preview_lists`) |
| UDP trackers (BEP 15) | Supported by dependency but not tested | as above |
| Multiple trackers (BEP 12) | Supported by dependency but not tested | tiers are flattened to one list of at most 100 |
| DHT (BEP 5) | Supported by dependency but not tested | on by default; off under the test hook |
| Peer exchange (BEP 11) | Supported by dependency but not tested | |
| Local peer discovery (BEP 14) | Supported by dependency but not tested | |
| Private torrents (BEP 27) | Supported by dependency but not tested | the flag is read and shown (`a_private_torrent_is_read_as_one`); what follows from it is the engine's and is not tested here: it skips DHT, local discovery and peer exchange for it and announces to the first tracker only (`session.rs` 1551–1574, `torrent_state/live/mod.rs` 1098–1191) |
| Padding files (BEP 47) | Supported by dependency but not tested | left out of the file list (`files_keep_their_place_in_the_list_and_padding_is_left_out`); a download with padding has not been run |
| Hybrid torrents (BEP 52), v1 side | Supported by dependency but not tested | recognised and labelled (`a_hybrid_torrent_is_read_by_its_v1_part_and_a_v2_only_one_is_named`); downloaded as v1; no hybrid download has been run |
| BitTorrent v2 only (BEP 52) | Unsupported | refused with "This torrent is BitTorrent v2 only" for a file and for a magnet with only a `btmh` hash; the engine has no v2 piece layers |
| Uploading while downloading | Supported by dependency but not tested | the engine answers requests for verified pieces; the row shows the uploaded amount |
| Seeding after completion | Supported and tested | off unless asked; from the library's files, read only, checked piece by piece first: `a_finished_torrent_is_shared_from_the_library_until_it_is_stopped_or_changes` (a second engine downloads from the share), `a_finished_torrent_is_shared_by_the_rules_and_again_after_a_restart`, `tests/gui_headless.rs` |
| Recheck of a finished torrent on request | Supported and tested | `a_finished_torrent_is_checked_where_it_lies_and_nothing_is_written`: a changed, a shortened and a missing file are each found, nothing is written |
| Stop sharing at a ratio | Supported and tested | `a_finished_torrent_is_shared_by_the_rules_and_again_after_a_restart` |
| Web seeds (BEP 19), HTTP seeds (BEP 17) | Unsupported | the engine has neither; a `url-list` is dropped from the kept description |
| uTP (BEP 29) | Deferred with justified limitation | the engine's uTP is off by its own default and not called stable upstream; its dependency carries RUSTSEC-2026-0293. TCP only |
| Protocol encryption (MSE/PE) | Unsupported | the engine has none; peers that require it do not connect |
| Fast extension (BEP 6) | Unsupported | the engine has none |
| Per-file priorities | Unsupported | the engine has files on or off only; the one priority there is belongs to a file being watched |
| A `.torrent` file from a web address | Supported and tested | `a_torrent_files_address_is_fetched_within_the_size_limit` (the size limit; a redirect to another port of this Mac, to another device on its network or to a local name is refused and nothing is sent there; the address the user gave may itself be on their network) |
| Upload rate limit, all torrents together | Supported by dependency but not tested | the setting is passed to the engine's limiter (`TorrentEngine::set_upload_limit`); no test measures the rate |
| Download rate limit | Deferred with justified limitation | the engine has one; no setting is wired |
| Trackers or web seeds on this Mac or its own network | Unsupported, on purpose | dropped when the torrent is read (`a_tracker_on_this_mac_or_its_own_network_is_not_one`, by the address as written); a tracker's name that resolves there, and a tracker's redirect there, are refused when the announce is made (`a_tracker_cannot_send_an_announce_into_this_network`). Web seeds are not used at all |

## Integrity: what is verified, and the test that shows it

Every row is a test in this repository on a loopback swarm. The hashing
itself is librqbit's (SHA-1 per piece, BEP 3); what is tested here is that
Rustloader never treats bytes as downloaded, playable or shareable before
that hash has matched.

| Rule | Test |
|---|---|
| A piece whose bytes do not match is refused, however often a peer sends it; the download does not finish from it | `a_peer_that_sends_damaged_bytes_is_not_believed` (a seed whose file changed after it checked it) |
| A refused piece is fetched again, and what an earlier run wrote is hashed before it is trusted | the same test's second half; `forgetting_a_torrent_frees_its_folder_and_damage_is_fetched_again` |
| A player is never given bytes of a piece that has not matched | `a_peer_that_sends_damaged_bytes_is_not_believed` (the read waits); `a_player_reads_its_file_while_the_torrent_downloads_and_nobody_else_reads_anything` |
| After a pause, a quit or a crash everything on disk is hashed again | `a_dropped_download_leaves_the_session_and_the_next_call_finishes_it`, `a_paused_torrent_survives_a_restart_and_a_cancelled_one_leaves_nothing` |
| A task is `Completed` only when every selected piece has matched and the files are in the library | `selected_files_arrive_whole_and_the_torrent_then_leaves_the_session`, `a_torrents_selected_files_land_in_the_library_and_nothing_else_does` |
| Pieces that span two files: a file left out gets at most the pieces it shares with a selected neighbour, and a recheck judges a file by the pieces that lie in it | `selected_files_arrive_whole_and_the_torrent_then_leaves_the_session`, `a_part_of_a_torrent_is_checked_by_the_pieces_that_lie_in_it` |
| A full recheck on request finds a changed, a shortened and a missing file, and writes nothing | `a_finished_torrent_is_checked_where_it_lies_and_nothing_is_written` |
| Only pieces that matched at the start of a share are uploaded; a file that changes while shared ends the share | `a_finished_torrent_is_shared_from_the_library_until_it_is_stopped_or_changes`, `a_file_that_changed_after_it_was_opened_is_not_read_again` |
| A magnet link's file list is checked like a `.torrent` file's before anything is written | `a_magnet_link_gets_its_file_list_from_a_peer_before_anything_is_written`; that the list a peer sends hashes to the link's info-hash is librqbit's check (BEP 9) and has no test here |

## One run on the public network (2026-12-05)

Everything above is a loopback swarm. This is one run, by hand, of the
ignored test `the_public_network_from_a_search_result_to_verified_files`
(`cargo test --lib torrent::engine::tests::the_public_network -- --ignored
--nocapture`): an Intel MacBook Pro on macOS 13, a debug build, a home
connection, the engine as the app configures it (DHT, trackers, TCP). It
was run on the candidate's code, with the patched tracker client. It shows
that the path works against real sources and real peers on that day. It
does not tell whether the peers came from a tracker or from the DHT, it is
not a measurement of speed, and it is not repeated in CI.

| Step | What happened |
|---|---|
| Search the Internet Archive, open the first result's `.torrent` | "Night of the living dead Trailer": 6 files, 57,224,003 bytes, 2 trackers, pieces of 524,288 bytes. Described, not downloaded |
| Search the Linux distributions' lists for "debian netinst", open the first `.torrent` | `debian-13.8.0-amd64-netinst.iso`: 1 file, 794,820,608 bytes, 1 tracker. Described, not downloaded |
| Search Academic Torrents for "mnist", download the smallest result | "MNIST Database": 4 files, 11,594,722 bytes, 2 trackers. Downloaded and every piece verified in 8.0 s; 7 of 41 known peers were connected at the one progress report in that time |
| Move it to the library and check it again there | 4 files intact, none changed, no piece left unchecked |
| Share it for one minute | It was checked and offered; no peer connected and nothing was uploaded. Uploading to a public peer has therefore not been seen |
| Search for Arch Linux, check the first result's magnet link | `archlinux-2026.12.01-x86_64.iso`: its file list came from a peer in 0.9 s, 1,333,084,160 bytes, the size the search result gave. Nothing downloaded |

Not run on the public network: a multi-gigabyte download, a pause and
resume, a restart in the middle, watching while downloading, a private
tracker, IPv6, a swarm with few or slow peers, and anything on Apple
Silicon.
