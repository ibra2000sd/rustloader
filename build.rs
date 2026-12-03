//! Records which source a build came from, so a development build can say
//! so (`utils::version`). A build of the release tag for this version, or
//! one made without git, reports only its version.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

fn main() {
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let release = git(&["describe", "--tags", "--exact-match", "HEAD"])
        .is_some_and(|tag| tag.trim_start_matches('v') == version);
    let commit = if release {
        None
    } else {
        git(&["rev-parse", "--short=7", "HEAD"])
    };
    println!(
        "cargo:rustc-env=RUSTLOADER_COMMIT={}",
        commit.unwrap_or_default()
    );

    // Run again when HEAD moves (a commit, a checkout) or a tag is added,
    // not on every edit. Only existing paths: Cargo treats a missing one as
    // always changed.
    println!("cargo:rerun-if-changed=build.rs");
    let mut watch = vec![
        "HEAD".to_string(),
        "packed-refs".to_string(),
        "refs/tags".to_string(),
    ];
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        watch.push(branch);
    }
    for path in watch {
        if let Some(file) = git(&["rev-parse", "--git-path", &path]) {
            if std::path::Path::new(&file).exists() {
                println!("cargo:rerun-if-changed={file}");
            }
        }
    }
}
