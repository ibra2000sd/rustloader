//! Search in sources that publish torrents of what they hold: the Internet
//! Archive, Academic Torrents and Linux distributions' own release lists.
//!
//! A provider names the addresses to read, all on its own hosts, and says
//! what the answers hold; [`SearchCoordinator`] does the reading. Nothing
//! here downloads a torrent: a result is a link New Download checks like one
//! the user pasted (I-20). The sources' terms, as read when this was
//! written, are in `docs/engineering/m2/SEARCH.md`.

pub mod academic_torrents;
pub mod coordinator;
pub mod internet_archive;
pub mod linux_distributions;

pub use coordinator::SearchCoordinator;

use crate::torrent::preview::reorders_text;
use reqwest::Url;
use std::sync::Arc;
use std::time::Duration;

/// Results on one page.
pub const PAGE: usize = 25;
/// Words of a query that are used; more are dropped.
const MAX_WORDS: usize = 12;

/// What a search may be narrowed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Video,
    Audio,
    Text,
    Software,
    Data,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::Video,
        Kind::Audio,
        Kind::Text,
        Kind::Software,
        Kind::Data,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Video => "Video",
            Kind::Audio => "Audio",
            Kind::Text => "Text",
            Kind::Software => "Software",
            Kind::Data => "Data",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub kind: Option<Kind>,
    /// Only items their source says carry an open licence, from the sources
    /// that say (`ProviderCapabilities::licences`).
    pub open_licence_only: bool,
    /// The first page is 1.
    pub page: u32,
}

impl SearchQuery {
    /// The words looked for: letters and digits, in lower case. Everything
    /// else only separates words, so no word is read as a source's query
    /// syntax (`AND`, `title:`, a quote).
    pub fn words(&self) -> Vec<String> {
        self.text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .take(MAX_WORDS)
            .collect()
    }
}

/// Where a result's torrent is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TorrentLink {
    Magnet(String),
    /// The https address of a `.torrent` file on the source's own host.
    File(String),
}

impl TorrentLink {
    pub fn as_str(&self) -> &str {
        match self {
            TorrentLink::Magnet(link) | TorrentLink::File(link) => link,
        }
    }
}

/// One thing a source has. Only what the source said: a field it did not
/// give is `None`, never a guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub about: Option<String>,
    /// Who made or published it.
    pub by: Option<String>,
    /// The source's own sort: "Video", "Dataset", "Linux release".
    pub kind: Option<&'static str>,
    pub size: Option<u64>,
    /// A year or a date, as the source gives it.
    pub published: Option<String>,
    /// The licence the item declares, in short: "CC BY 4.0".
    pub licence: Option<String>,
    /// Its page at the source.
    pub page: String,
    pub link: TorrentLink,
}

/// One page of a source's results.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Page {
    pub results: Vec<SearchResult>,
    /// The source has a page after this one.
    pub more: bool,
}

impl Page {
    /// Page `page` of everything a source that is searched on this Mac found.
    fn of(all: Vec<SearchResult>, page: u32) -> Page {
        let start = (page.max(1) as usize - 1) * PAGE;
        Page {
            more: all.len() > start + PAGE,
            results: all.into_iter().skip(start).take(PAGE).collect(),
        }
    }
}

/// What a source can do with a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderCapabilities {
    /// The kinds it holds; a search for another kind doesn't ask it.
    pub kinds: &'static [Kind],
    /// It says which licence an item declares, and can leave out the items
    /// that declare none.
    pub licences: bool,
    /// The query's words are sent to it. Otherwise it publishes a list,
    /// which is fetched and searched on this Mac.
    pub sends_words: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderMetadata {
    pub id: &'static str,
    pub name: &'static str,
    /// What it holds and who answers for it, in a sentence or two.
    pub holds: &'static str,
    /// The only hosts a request goes to, and the only ones a result's page
    /// or `.torrent` file may be on.
    pub hosts: &'static [&'static str],
    pub capabilities: ProviderCapabilities,
}

/// Every source there is, in the order they are shown.
pub const PROVIDERS: [&ProviderMetadata; 3] = [
    &internet_archive::METADATA,
    &academic_torrents::METADATA,
    &linux_distributions::METADATA,
];

/// One address to read for a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub url: String,
    /// How long its answer may be used again without asking.
    pub keep: Duration,
    /// The most bytes of an answer that are read.
    pub limit: usize,
}

/// Why a source gave no results; each reads after "Couldn't search <source>: ".
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SearchError {
    #[error("type a word to look for")]
    NoWords,
    #[error("it could not be reached ({0})")]
    Unreachable(String),
    #[error("it asked for a pause; try again in {0} seconds")]
    Busy(u64),
    #[error("it answered {0}")]
    Status(u16),
    #[error("its answer was larger than {0} bytes")]
    TooLarge(usize),
    #[error("its answer could not be read")]
    Unreadable,
    #[error("it did not accept the search ({0})")]
    Rejected(String),
    #[error("Rustloader has no source of this name")]
    NoSuchSource,
}

/// A source of torrents that says which addresses hold a query's answer and
/// what the answers say. It never reads the network itself.
pub trait SearchProvider: Send + Sync {
    fn metadata(&self) -> &'static ProviderMetadata;

    /// The addresses to read, all https on `metadata().hosts`.
    fn requests(&self, query: &SearchQuery) -> Result<Vec<Request>, SearchError>;

    /// The results in `answers`, which are in the order of `requests`.
    fn results(
        &self,
        query: &SearchQuery,
        answers: Vec<Result<Vec<u8>, SearchError>>,
    ) -> Result<Page, SearchError>;
}

/// The sources a coordinator may ask.
#[derive(Clone)]
pub struct ProviderRegistry(Vec<Arc<dyn SearchProvider>>);

impl ProviderRegistry {
    pub fn new(providers: Vec<Arc<dyn SearchProvider>>) -> Self {
        Self(providers)
    }

    /// The sources of [`PROVIDERS`].
    pub fn built_in() -> Self {
        Self(vec![
            Arc::new(internet_archive::InternetArchive),
            Arc::new(academic_torrents::AcademicTorrents),
            Arc::new(linux_distributions::LinuxDistributions),
        ])
    }

    pub fn get(&self, id: &str) -> Option<&Arc<dyn SearchProvider>> {
        self.0.iter().find(|provider| provider.metadata().id == id)
    }

    pub fn metadata(&self) -> Vec<&'static ProviderMetadata> {
        self.0.iter().map(|provider| provider.metadata()).collect()
    }
}

/// Whether `address` is an https address on one of `source`'s hosts.
pub fn on_hosts(source: &ProviderMetadata, address: &str) -> bool {
    Url::parse(address).is_ok_and(|url| {
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url
                .host_str()
                .is_some_and(|host| source.hosts.contains(&host))
    })
}

/// Text from a source, fit for a line of the window: no markup, nothing that
/// changes how the line is drawn, runs of space as one, and at most `most`
/// characters.
pub(crate) fn tidy(text: &str, most: usize) -> String {
    let mut plain = String::new();
    let mut chars = text.chars().peekable();
    let mut in_tag = false;
    // No answer needs more than this read to fill `most` characters.
    for _ in 0..most.saturating_mul(16) {
        let Some(c) = chars.next() else { break };
        if in_tag {
            in_tag = c != '>';
        } else if c == '<'
            && chars
                .peek()
                .is_some_and(|next| next.is_alphabetic() || matches!(next, '/' | '!'))
        {
            in_tag = true;
            plain.push(' ');
        } else if c.is_control() || reorders_text(c) {
            plain.push(' ');
        } else {
            plain.push(c);
        }
    }
    // After the tags are gone, so an escaped "<b>" stays text.
    for (entity, c) in [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&apos;", "'"),
        ("&nbsp;", " "),
        ("&amp;", "&"),
    ] {
        plain = plain.replace(entity, c);
    }
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if plain.chars().count() <= most {
        return plain;
    }
    let mut cut: String = plain.chars().take(most.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_querys_words_are_letters_and_digits_only() {
        let query = |text: &str| SearchQuery {
            text: text.to_string(),
            kind: None,
            open_licence_only: true,
            page: 1,
        };
        assert_eq!(
            query(" Night of the \"Living\" Dead (1968) ").words(),
            ["night", "of", "the", "living", "dead", "1968"]
        );
        // A source's operators and field names are only words.
        assert_eq!(
            query("a AND b OR title:x) NOT [* TO *]").words(),
            ["a", "and", "b", "or", "title", "x", "not", "to"]
        );
        assert_eq!(
            query("Çà et là — 日本語").words(),
            ["çà", "et", "là", "日本語"]
        );
        assert!(query(" \"():*-+ ").words().is_empty());
        assert_eq!(query(&"w ".repeat(40)).words().len(), MAX_WORDS);
    }

    #[test]
    fn text_from_a_source_is_made_plain() {
        assert_eq!(
            tidy(
                "<p>Tom &amp; Jerry<br />in <a href=\"x\">colour</a></p>\n\n  1950",
                80
            ),
            "Tom & Jerry in colour 1950"
        );
        // Not a tag: the text goes on.
        assert_eq!(tidy("a < b and b > c", 80), "a < b and b > c");
        // An escaped tag stays text and is not read as a tag afterwards.
        assert_eq!(tidy("&lt;b&gt;bold&lt;/b&gt;", 80), "<b>bold</b>");
        // Nothing that redraws the line: a film that shows as "evilexe.mp4".
        assert_eq!(tidy("evil\u{202E}4pm.exe\u{7}", 80), "evil 4pm.exe");
        assert_eq!(tidy("abcdefghij", 5), "abcd…");
        assert_eq!(tidy(&"<".repeat(100_000), 10), "<<<<<<<<<…");
        assert_eq!(tidy(&"<b>".repeat(100_000), 10), "");
    }

    #[test]
    fn a_page_is_twenty_five_of_what_was_found() {
        let found = |count: usize| -> Vec<SearchResult> {
            (0..count)
                .map(|n| SearchResult {
                    title: n.to_string(),
                    about: None,
                    by: None,
                    kind: None,
                    size: None,
                    published: None,
                    licence: None,
                    page: String::new(),
                    link: TorrentLink::Magnet(String::new()),
                })
                .collect()
        };
        let first = Page::of(found(60), 1);
        assert_eq!((first.results.len(), first.more), (PAGE, true));
        let last = Page::of(found(60), 3);
        assert_eq!((last.results.len(), last.more), (10, false));
        assert_eq!(last.results[0].title, "50");
        assert!(!Page::of(found(PAGE), 1).more);
        assert!(Page::of(found(3), 9).results.is_empty());
    }

    #[test]
    fn a_link_is_on_a_source_only_as_https_on_its_own_host() {
        let source = &internet_archive::METADATA;
        assert!(on_hosts(source, "https://archive.org/details/x"));
        for elsewhere in [
            "http://archive.org/details/x",
            "https://archive.org.evil.example/details/x",
            "https://evil.example/archive.org",
            "https://archive.org:8443/details/x",
            "https://user@archive.org/details/x",
            "https://dn1.us.archive.org/x",
            "file:///etc/passwd",
            "archive.org/details/x",
        ] {
            assert!(!on_hosts(source, elsewhere), "{elsewhere}");
        }
    }

    #[test]
    fn the_built_in_sources_are_the_ones_shown() {
        let ids: Vec<_> = ProviderRegistry::built_in()
            .metadata()
            .iter()
            .map(|source| source.id)
            .collect();
        assert_eq!(ids, PROVIDERS.map(|source| source.id));
        assert!(ProviderRegistry::built_in().get("pirate-bay").is_none());
    }
}
