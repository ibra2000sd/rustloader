# Security Policy

## Supported versions

| Version | Supported |
| ------- | --------- |
| The latest release, on macOS | Yes |
| v0.12.0 on Windows and Linux | No. It was the last release for them and receives no fixes |
| Anything older | No |

Fixed advisories are listed under
[Security advisories](https://github.com/ibra2000sd/rustloader/security/advisories).

## Reporting a vulnerability

Please don't put the details in a public issue.

GitHub's private reporting ("Report a vulnerability" on the repository's
Security tab) is the intended channel, but as of 2026-12-04 it is not turned
on for this repository. Until it is, open an issue that says only that you
have a security report for the maintainer, with no details; the maintainer
can then arrange a private channel.

A useful report has: what the problem is, the steps to reproduce it, the
version (`rustloader --version`, or About in Settings) and what an attacker
gains.

Rustloader is maintained by one person. Reports are read and answered as soon
as the maintainer can; there is no guaranteed response time.

## What the project does

- `cargo audit` runs in CI on every pull request to `main` and every push
  to it.
- A `deny.toml` (licences, sources) exists for `cargo deny`, but CI doesn't
  run it and it needs updating for the current cargo-deny.
- File names from servers are sanitized, and downloads can't be written into
  the app's data folder.
- Bundled tools are pinned versions checked against their publishers'
  SHA-256; video-engine updates are checked against yt-dlp's signed checksum
  list.
- Release builds have no Developer ID signature and are not notarized (see
  [SIGNING.md](SIGNING.md)); verify a download against `SHA256SUMS.txt`.

## Known issues

See [KNOWN_ISSUES.md](KNOWN_ISSUES.md) for current security-related
limitations.
