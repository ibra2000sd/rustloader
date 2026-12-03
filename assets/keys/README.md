# Pinned keys

`yt-dlp.public.key.asc` is yt-dlp's release-signing key, downloaded verbatim
on 2026-12-02 from https://github.com/yt-dlp/yt-dlp/raw/master/public.key
(the README's "Release Files" section points to it). `yt-dlp.gpg` is the same
key without the ASCII armour; `src/utils/engine_update.rs` embeds it.

- Fingerprint: `AC0C BBE6 848D 6A87 3464 AF4E 57CF 6593 3B5A 7581` (RSA 4096).
- It verifies the real `SHA2-256SUMS.sig` of yt-dlp 2026.11.23 (a unit test
  in `src/utils/openpgp.rs`).
- If yt-dlp ever rotates its key, engine updates will stop installing with
  "the update couldn't be verified" until this file is replaced in a reviewed
  change.
