//! Which build this is: a release, or a development build of a commit.

/// The version in `Cargo.toml`, e.g. "0.11.0".
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The source commit of a development build; empty for a release build.
pub const COMMIT: &str = env!("RUSTLOADER_COMMIT");

/// "0.11.0", or "0.11.0 (development build 6a0287a)".
pub fn describe() -> String {
    describe_parts(VERSION, COMMIT)
}

fn describe_parts(version: &str, commit: &str) -> String {
    if commit.is_empty() {
        version.to_string()
    } else {
        format!("{version} (development build {commit})")
    }
}

/// `describe()` for places that need a `&'static str` (the CLI's --version).
pub fn describe_static() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(describe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_development_build_names_its_commit() {
        assert_eq!(describe_parts("0.11.0", ""), "0.11.0");
        assert_eq!(
            describe_parts("0.11.0", "6a0287a"),
            "0.11.0 (development build 6a0287a)"
        );
        assert!(describe().starts_with(VERSION));
    }
}
