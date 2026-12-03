# Cross-platform readiness

| | macOS | Windows | Linux |
|---|---|---|---|
| CI: tests, clippy, fmt | ✅ | ✅ | ✅ |
| CI: release build + one real download (smoke) | ✅ | ✅ | ✅ |
| Release artifact | bare binary (arm64, x86_64) + hand-built `.dmg` | bare `.exe` in a `.zip` | bare binary in a `.tar.gz` |
| yt-dlp / ffmpeg / JS runtime bundled | ✅ `.dmg` only | ❌ user installs | ❌ user installs |
| Installer / package | `.dmg` | ❌ no installer, no Start-menu entry | ❌ no AppImage, Flatpak or `.deb` |
| Signed | ❌ not signed or notarised | ❌ SmartScreen warns | n/a (no signature file) |
| App data paths | `dirs::data_dir()/Rustloader` | `dirs::data_dir()/Rustloader` | `dirs::data_dir()/rustloader` |
| Tested by hand this cycle | ✅ (CLI, release build) | ❌ | ❌ |

**Platform code.** `src/utils/platform.rs` defines `app_data_dir`, `config_dir` and `log_dir` for each OS, with a fallback for other systems. There are 13 `target_os = "macos"`, 9 `windows`, 11 `linux` and 13 `cfg(unix)` sites.

## Findings

- **AUD-20: Windows and Linux are second-class.** Without a bundled yt-dlp and ffmpeg, the first YouTube download fails until the user installs them. The startup check warns, but there is no guided install.
- **AUD-24: Windows reserved device names are not sanitized** (`CON`, `NUL`, …).
- **AUD-18: nothing is signed.** Users are taught to bypass Gatekeeper and SmartScreen.
- **Linux runtime dependencies are undocumented.** CI installs GTK 3, WebKitGTK and AppIndicator development packages to build. Which of them the binary needs at run time is not stated.
- **Linux glibc floor is untested.** The binary is built on `ubuntu-latest`, so it is expected to need a glibc at least that new; older distributions are not tested.
- **Observed on the maintainer's Mac:** a freshly installed binary pays about 55 s of Gatekeeper scanning on first launch. That is why the `.dmg` bundles yt-dlp as a one-dir build.

## Recommendations

1. **Windows:** an installer (MSI or Inno Setup) that bundles yt-dlp, ffmpeg and Deno like the `.dmg` does, plus code signing.
2. **Linux:** an AppImage first (bundles tools, no root needed), then Flatpak. Document runtime dependencies. Test on the oldest supported distribution.
3. **All OSes:** move the `.dmg` build into `release.yml` so every artifact comes from CI and is listed in `SHA256SUMS.txt`.
