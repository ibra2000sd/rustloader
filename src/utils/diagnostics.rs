//! Settings › Advanced › Diagnostics: the tools Rustloader runs, where they
//! are and which versions they report. Runs only when asked; nothing is sent
//! anywhere.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// How long one tool may take to name its version. macOS scans a binary it
/// hasn't seen before on its first run, which can take this long.
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// One tool to report: its label, where it is (if anywhere), and the
/// arguments that make it print its version.
struct Tool {
    label: &'static str,
    path: Option<PathBuf>,
    args: &'static [&'static str],
    /// yt-dlp reads config files from its working directory.
    is_ytdlp: bool,
}

/// The report, one line per item, ready to show or copy.
pub async fn report() -> String {
    // The same lookups the app uses: yt-dlp by its own search, the rest on
    // PATH as yt-dlp finds them (the app puts its bundled tools first).
    let tools = vec![
        Tool {
            label: "Video engine (yt-dlp)",
            path: crate::utils::platform::ytdlp_path(),
            args: &["--version"],
            is_ytdlp: true,
        },
        Tool {
            label: "JavaScript runtime (deno)",
            path: which::which("deno").ok(),
            args: &["--version"],
            is_ytdlp: false,
        },
        Tool {
            label: "JavaScript runtime (node)",
            path: which::which("node").ok(),
            args: &["--version"],
            is_ytdlp: false,
        },
        Tool {
            label: "ffmpeg",
            path: which::which("ffmpeg").ok(),
            args: &["-version"],
            is_ytdlp: false,
        },
        Tool {
            label: "ffprobe",
            path: which::which("ffprobe").ok(),
            args: &["-version"],
            is_ytdlp: false,
        },
    ];
    let mut lines = vec![format!(
        "Rustloader {} ({} {})",
        crate::utils::version::describe(),
        std::env::consts::OS,
        std::env::consts::ARCH
    )];
    lines.extend(tool_lines(&tools, PROBE_TIMEOUT).await);
    lines.push(match crate::utils::try_app_support_dir() {
        Ok(dir) => format!("Data folder: {}", dir.display()),
        Err(e) => format!("Data folder: unavailable ({e})"),
    });
    lines.join("\n")
}

/// "label: version — path" for each tool, one at a time.
async fn tool_lines(tools: &[Tool], limit: Duration) -> Vec<String> {
    let mut lines = Vec::with_capacity(tools.len());
    for tool in tools {
        lines.push(match &tool.path {
            None => format!("{}: not found", tool.label),
            Some(path) => format!(
                "{}: {} — {}",
                tool.label,
                version(path, tool.args, tool.is_ytdlp, limit).await,
                path.display()
            ),
        });
    }
    lines
}

/// The first line the tool prints, or why there is none. I-1: bounded, and
/// the child is killed when the timeout drops it.
async fn version(path: &Path, args: &[&str], is_ytdlp: bool, limit: Duration) -> String {
    let mut cmd = tokio::process::Command::new(path);
    if is_ytdlp {
        crate::extractor::ytdlp::isolate_ytdlp(&mut cmd);
    }
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(limit, cmd.output()).await {
        Err(_) => format!("didn't answer within {} s", limit.as_secs()),
        Ok(Err(e)) => format!("couldn't run ({e})"),
        Ok(Ok(out)) if !out.status.success() => format!("exited with {}", out.status),
        Ok(Ok(out)) => String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string(),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Signed system tools: macOS assesses a newly written executable on its
    /// first run, which can take seconds while other new ones are assessed.
    #[tokio::test]
    async fn reports_versions_missing_tools_and_hung_ones() {
        let tools = [
            Tool {
                label: "quick",
                path: Some(PathBuf::from("/bin/echo")),
                args: &["quick 1.2.3"],
                is_ytdlp: false,
            },
            Tool {
                label: "absent",
                path: None,
                args: &["--version"],
                is_ytdlp: false,
            },
            Tool {
                label: "hung",
                path: Some(PathBuf::from("/bin/sleep")),
                args: &["30"],
                is_ytdlp: false,
            },
            Tool {
                label: "broken",
                path: Some(PathBuf::from("/usr/bin/false")),
                args: &[],
                is_ytdlp: false,
            },
        ];
        let started = Instant::now();
        let lines = tool_lines(&tools, Duration::from_secs(1)).await;
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "a hung tool held the report"
        );
        assert_eq!(lines[0], "quick: quick 1.2.3 — /bin/echo");
        assert_eq!(lines[1], "absent: not found");
        assert_eq!(lines[2], "hung: didn't answer within 1 s — /bin/sleep");
        assert!(lines[3].starts_with("broken: exited with"), "{lines:?}");
    }
}
