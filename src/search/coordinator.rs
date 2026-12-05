//! Asks one source for one page of results: reads the addresses the source
//! names, keeps answers for a while so the same thing is not asked twice,
//! waits when a source says to, and lets through only results whose links
//! are the source's own.

use super::{
    on_hosts, tidy, Page, ProviderMetadata, ProviderRegistry, Request, SearchError, SearchQuery,
    SearchResult, TorrentLink,
};
use crate::utils::public_fetch;
use futures::future::BoxFuture;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How one address is read; the network, or a test's stand-in.
pub type Fetch =
    Arc<dyn Fn(Request) -> BoxFuture<'static, Result<Vec<u8>, SearchError>> + Send + Sync>;

/// One answer and everything after a redirect must arrive within this.
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
/// A source that asks for a pause without saying how long.
const PAUSE: u64 = 60;
/// The longest pause a source is given, whatever it asks.
const LONGEST_PAUSE: u64 = 60 * 60;
/// Answers kept at once; the oldest goes first.
const KEPT: usize = 24;
/// The longest title and description a result is shown with.
const TITLE: usize = 160;
const ABOUT: usize = 280;

/// An answer, and when it was read.
type Kept = (Instant, Arc<Vec<u8>>);

pub struct SearchCoordinator {
    registry: ProviderRegistry,
    fetch: Fetch,
    /// Answers by address.
    kept: Mutex<HashMap<String, Kept>>,
    /// Sources that asked for a pause, and until when.
    paused: Mutex<HashMap<&'static str, Instant>>,
}

impl SearchCoordinator {
    /// Reads the network.
    pub fn new(registry: ProviderRegistry) -> Self {
        Self::with_fetch(registry, Arc::new(|request| Box::pin(fetch(request))))
    }

    pub fn with_fetch(registry: ProviderRegistry, fetch: Fetch) -> Self {
        Self {
            registry,
            fetch,
            kept: Mutex::default(),
            paused: Mutex::default(),
        }
    }

    /// One page of `source`'s results for `query`.
    pub async fn search(&self, source: &str, query: &SearchQuery) -> Result<Page, SearchError> {
        let provider = self.registry.get(source).ok_or(SearchError::NoSuchSource)?;
        let source = provider.metadata();
        if query.words().is_empty() {
            return Err(SearchError::NoWords);
        }
        if query
            .kind
            .is_some_and(|kind| !source.capabilities.kinds.contains(&kind))
        {
            return Ok(Page::default());
        }
        if let Some(left) = self.pause_left(source) {
            return Err(SearchError::Busy(left));
        }
        let requests = provider.requests(query)?;
        // A source reads only its own hosts, whatever its code asks for.
        if requests
            .iter()
            .any(|request| !on_hosts(source, &request.url))
        {
            return Err(SearchError::Unreadable);
        }
        let answers =
            futures::future::join_all(requests.into_iter().map(|request| self.answer(request)))
                .await;
        if let Some(seconds) = answers.iter().find_map(|answer| match answer {
            Err(SearchError::Busy(seconds)) => Some(*seconds),
            _ => None,
        }) {
            let until = Instant::now() + Duration::from_secs(seconds);
            self.paused.lock().expect("paused").insert(source.id, until);
        }
        let mut page = provider.results(query, answers)?;
        page.results.retain(|result| own_links(source, result));
        for result in &mut page.results {
            result.title = tidy(&result.title, TITLE);
            let line = |text: &String, most| Some(tidy(text, most)).filter(|text| !text.is_empty());
            result.about = result.about.as_ref().and_then(|text| line(text, ABOUT));
            result.by = result.by.as_ref().and_then(|text| line(text, 80));
            result.published = result.published.as_ref().and_then(|text| line(text, 20));
            result.licence = result.licence.as_ref().and_then(|text| line(text, 40));
        }
        page.results.retain(|result| !result.title.is_empty());
        Ok(page)
    }

    /// The seconds `source` still asked not to be disturbed for.
    fn pause_left(&self, source: &ProviderMetadata) -> Option<u64> {
        let mut paused = self.paused.lock().expect("paused");
        let left = paused
            .get(source.id)?
            .checked_duration_since(Instant::now());
        if left.is_none() {
            paused.remove(source.id);
        }
        left.map(|left| left.as_secs().max(1))
    }

    async fn answer(&self, request: Request) -> Result<Vec<u8>, SearchError> {
        let (url, keep) = (request.url.clone(), request.keep);
        if let Some((read, answer)) = self.kept.lock().expect("kept").get(&url) {
            if read.elapsed() < keep {
                return Ok(answer.to_vec());
            }
        }
        let answer = (self.fetch)(request).await?;
        if !keep.is_zero() {
            let mut kept = self.kept.lock().expect("kept");
            if kept.len() >= KEPT {
                let oldest = kept.iter().min_by_key(|(_, (read, _))| *read);
                if let Some(oldest) = oldest.map(|(url, _)| url.clone()) {
                    kept.remove(&oldest);
                }
            }
            kept.insert(url, (Instant::now(), Arc::new(answer.clone())));
        }
        Ok(answer)
    }
}

/// A result's page and `.torrent` file are on its source's hosts, and a
/// magnet link is one Rustloader reads. What a source says can't send the
/// window, or the torrent check, anywhere else.
fn own_links(source: &ProviderMetadata, result: &SearchResult) -> bool {
    on_hosts(source, &result.page)
        && match &result.link {
            TorrentLink::File(address) => {
                on_hosts(source, address) && address.to_ascii_lowercase().ends_with(".torrent")
            }
            TorrentLink::Magnet(link) => crate::torrent::parse_magnet(link).is_ok(),
        }
}

/// Reads one address from the network: public hosts only, no redirect
/// followed (it could lead off the source's hosts), no proxy
/// (`public_fetch`), and never more than `request.limit` bytes.
async fn fetch(request: Request) -> Result<Vec<u8>, SearchError> {
    // No link of the user's is being followed, so there is no host that may
    // be on their own network.
    let none_checked = "";
    let mut response = public_fetch::get(
        &request.url,
        none_checked,
        public_fetch::system_lookup,
        FETCH_TIMEOUT,
        1,
    )
    .await
    .map_err(SearchError::Unreachable)?;
    let status = response.status();
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|seconds| seconds.trim().parse::<u64>().ok());
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || (status.is_server_error() && retry_after.is_some())
    {
        return Err(SearchError::Busy(
            retry_after.unwrap_or(PAUSE).clamp(1, LONGEST_PAUSE),
        ));
    }
    if !status.is_success() {
        return Err(SearchError::Status(status.as_u16()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| SearchError::Unreachable(e.to_string()))?
    {
        body.extend_from_slice(&chunk);
        if body.len() > request.limit {
            return Err(SearchError::TooLarge(request.limit));
        }
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::super::{internet_archive, Kind, ProviderCapabilities, SearchProvider, PROVIDERS};
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn query(text: &str) -> SearchQuery {
        SearchQuery {
            text: text.to_string(),
            kind: None,
            open_licence_only: true,
            page: 1,
        }
    }

    /// A coordinator whose network is `answer`, and the count of fetches.
    fn coordinator(
        registry: ProviderRegistry,
        answer: impl Fn(&Request) -> Result<Vec<u8>, SearchError> + Send + Sync + 'static,
    ) -> (SearchCoordinator, Arc<AtomicUsize>) {
        let fetched = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&fetched);
        let fetch: Fetch = Arc::new(move |request| {
            count.fetch_add(1, Ordering::SeqCst);
            let answer = answer(&request);
            Box::pin(async move { answer })
        });
        (SearchCoordinator::with_fetch(registry, fetch), fetched)
    }

    const ARCHIVE: &str = r#"{"response":{"numFound":1,"start":0,"docs":[{
        "identifier":"RoadstoR1950_2","title":"<b>Roads</b> to\u202e Romance","mediatype":"movies",
        "description":"<p>Travelogue</p>","licenseurl":"http://creativecommons.org/licenses/publicdomain/"}]}}"#;

    #[tokio::test]
    async fn a_search_reads_the_source_once_and_keeps_the_answer() {
        let (search, fetched) = coordinator(ProviderRegistry::built_in(), |request| {
            assert!(request
                .url
                .starts_with("https://archive.org/advancedsearch.php?q="));
            Ok(ARCHIVE.as_bytes().to_vec())
        });
        let page = search
            .search("internet-archive", &query("roads"))
            .await
            .unwrap();
        assert_eq!(page.results.len(), 1);
        // What the source wrote is made plain before it is shown.
        assert_eq!(page.results[0].title, "Roads to Romance");
        assert_eq!(page.results[0].about.as_deref(), Some("Travelogue"));
        // The same search again asks nobody; another search does.
        search
            .search("internet-archive", &query("ROADS!"))
            .await
            .unwrap();
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
        search
            .search("internet-archive", &query("romance"))
            .await
            .unwrap();
        assert_eq!(fetched.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn nothing_is_asked_without_a_word_or_of_a_source_without_the_kind() {
        let (search, fetched) = coordinator(ProviderRegistry::built_in(), |_| {
            Err(SearchError::Unreachable("not asked".to_string()))
        });
        for source in PROVIDERS {
            assert_eq!(
                search.search(source.id, &query(" \"*\" ")).await,
                Err(SearchError::NoWords)
            );
        }
        let mut films = query("ubuntu");
        films.kind = Some(Kind::Video);
        assert_eq!(
            search.search("linux-distributions", &films).await,
            Ok(Page::default())
        );
        assert_eq!(
            search.search("the-pirate-bay", &query("ubuntu")).await,
            Err(SearchError::NoSuchSource)
        );
        assert_eq!(fetched.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_source_that_asks_for_a_pause_is_left_alone() {
        let (search, fetched) = coordinator(ProviderRegistry::built_in(), |_| {
            Err(SearchError::Busy(120))
        });
        assert_eq!(
            search.search("internet-archive", &query("roads")).await,
            Err(SearchError::Busy(120))
        );
        // Asked again at once: no request is made, and the wait is told.
        let again = search.search("internet-archive", &query("another")).await;
        assert!(matches!(again, Err(SearchError::Busy(left)) if (1..=120).contains(&left)));
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
        // The other sources are not paused with it.
        assert!(search.pause_left(&internet_archive::METADATA).is_some());
        assert!(search.pause_left(PROVIDERS[1]).is_none());
    }

    /// A source whose answers point outside its own host.
    struct Stray;

    const STRAY: ProviderMetadata = ProviderMetadata {
        id: "stray",
        name: "Stray",
        holds: "",
        hosts: &["good.example"],
        capabilities: ProviderCapabilities {
            kinds: &Kind::ALL,
            licences: false,
            sends_words: false,
        },
    };

    impl SearchProvider for Stray {
        fn metadata(&self) -> &'static ProviderMetadata {
            &STRAY
        }

        fn requests(&self, query: &SearchQuery) -> Result<Vec<Request>, SearchError> {
            let host = if query.text == "elsewhere" {
                "evil.example"
            } else {
                "good.example"
            };
            Ok(vec![Request {
                url: format!("https://{host}/list"),
                keep: Duration::ZERO,
                limit: 1024,
            }])
        }

        fn results(
            &self,
            _query: &SearchQuery,
            _answers: Vec<Result<Vec<u8>, SearchError>>,
        ) -> Result<Page, SearchError> {
            let result = |title: &str, page: &str, link: TorrentLink| SearchResult {
                title: title.to_string(),
                about: Some(" \u{7} ".to_string()),
                by: None,
                kind: None,
                size: None,
                published: None,
                licence: None,
                page: page.to_string(),
                link,
            };
            let file = |address: &str| TorrentLink::File(address.to_string());
            let own = "https://good.example/item";
            Ok(Page {
                results: vec![
                    result("kept", own, file("https://good.example/a.torrent")),
                    result("another host", own, file("https://evil.example/a.torrent")),
                    result("not https", own, file("http://good.example/a.torrent")),
                    result(
                        "not a torrent file",
                        own,
                        file("https://good.example/a.dmg"),
                    ),
                    result(
                        "a private address",
                        own,
                        file("https://127.0.0.1/a.torrent"),
                    ),
                    result(
                        "a page elsewhere",
                        "https://evil.example/item",
                        file("https://good.example/a.torrent"),
                    ),
                    result(
                        "a script",
                        "javascript:alert(1)",
                        file("https://good.example/a.torrent"),
                    ),
                    result(
                        "not a magnet link",
                        own,
                        TorrentLink::Magnet("magnet:?xt=urn:btih:zz".to_string()),
                    ),
                    result(
                        "kept too",
                        own,
                        TorrentLink::Magnet(
                            "magnet:?xt=urn:btih:183b68f910ff6d73eaac7e06d65042324b09c413"
                                .to_string(),
                        ),
                    ),
                    result("<i></i>", own, file("https://good.example/b.torrent")),
                ],
                more: false,
            })
        }
    }

    #[tokio::test]
    async fn a_result_is_shown_only_with_links_on_its_sources_own_hosts() {
        let (search, fetched) = coordinator(ProviderRegistry::new(vec![Arc::new(Stray)]), |_| {
            Ok(Vec::new())
        });
        let page = search.search("stray", &query("anything")).await.unwrap();
        let titles: Vec<&str> = page.results.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["kept", "kept too"]);
        assert_eq!(page.results[0].about, None, "nothing left of it to show");
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
        // A source that names an address off its hosts is not read at all.
        assert_eq!(
            search.search("stray", &query("elsewhere")).await,
            Err(SearchError::Unreadable)
        );
        assert_eq!(fetched.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn only_so_many_answers_are_kept() {
        let (search, _) = coordinator(ProviderRegistry::built_in(), |_| {
            Ok(br#"{"response":{"numFound":0,"start":0,"docs":[]}}"#.to_vec())
        });
        for n in 0..KEPT + 6 {
            let asked = query(&format!("word{n}"));
            search.search("internet-archive", &asked).await.unwrap();
        }
        assert_eq!(search.kept.lock().unwrap().len(), KEPT);
    }

    /// The real sources, over the network. Run by hand:
    /// `cargo test --lib search::coordinator::tests::the_real_sources -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "needs the network"]
    async fn the_real_sources_answer() {
        let search = SearchCoordinator::new(ProviderRegistry::built_in());
        for (source, words) in [
            ("internet-archive", "night of the living dead"),
            ("academic-torrents", "mnist"),
            ("linux-distributions", "linux"),
        ] {
            let page = search.search(source, &query(words)).await.unwrap();
            println!(
                "{source}: {} results, more: {}",
                page.results.len(),
                page.more
            );
            for result in page.results.iter().take(3) {
                println!("  {result:?}");
            }
            assert!(!page.results.is_empty(), "{source}");
        }
    }
}
