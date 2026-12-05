//! Academic Torrents: research datasets, papers and course recordings. The
//! site publishes its whole list as one feed (`database.xml`, linked "DB" on
//! its front page); it is fetched, kept a few hours and searched on this
//! Mac, so the words of a search are not sent anywhere.

use super::{
    Kind, Page, ProviderCapabilities, ProviderMetadata, Request, SearchError, SearchProvider,
    SearchQuery, SearchResult, TorrentLink,
};
use serde::Deserialize;
use std::time::Duration;

pub const METADATA: ProviderMetadata = ProviderMetadata {
    id: "academic-torrents",
    name: "Academic Torrents",
    holds: "Research datasets, papers and course recordings shared by researchers. \
            Its terms require that uploads be legal to share; its list names no \
            licence for an entry.",
    hosts: &["academictorrents.com"],
    capabilities: ProviderCapabilities {
        kinds: &[Kind::Video, Kind::Text, Kind::Data],
        licences: false,
        sends_words: false,
    },
};

const FEED: &str = "https://academictorrents.com/database.xml";
/// The feed was 3.4 MB with 3,651 entries on 2026-12-04.
const FEED_LIMIT: usize = 32 * 1024 * 1024;

#[derive(Deserialize)]
struct Feed {
    channel: Channel,
}

#[derive(Deserialize)]
struct Channel {
    #[serde(default, rename = "item")]
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    title: String,
    #[serde(default)]
    category: String,
    #[serde(default)]
    infohash: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    size: String,
}

pub struct AcademicTorrents;

impl SearchProvider for AcademicTorrents {
    fn metadata(&self) -> &'static ProviderMetadata {
        &METADATA
    }

    fn requests(&self, _query: &SearchQuery) -> Result<Vec<Request>, SearchError> {
        Ok(vec![Request {
            url: FEED.to_string(),
            keep: Duration::from_secs(6 * 60 * 60),
            limit: FEED_LIMIT,
        }])
    }

    fn results(
        &self,
        query: &SearchQuery,
        mut answers: Vec<Result<Vec<u8>, SearchError>>,
    ) -> Result<Page, SearchError> {
        let body = answers.pop().ok_or(SearchError::Unreadable)??;
        let feed: Feed = std::str::from_utf8(&body)
            .ok()
            .and_then(|text| quick_xml::de::from_str(text).ok())
            .ok_or(SearchError::Unreadable)?;
        let words = query.words();
        if words.is_empty() {
            return Err(SearchError::NoWords);
        }
        let category = query.kind.map(|kind| match kind {
            Kind::Video => "Course",
            Kind::Text => "Paper",
            _ => "Dataset",
        });
        // Entries with every word in the title first, then the ones that
        // have a word only in the description; the feed's order within each.
        let mut in_title = Vec::new();
        let mut elsewhere = Vec::new();
        for entry in feed.channel.entries {
            if category.is_some_and(|category| category != entry.category) {
                continue;
            }
            let title = entry.title.to_lowercase();
            let all_in = |text: &str| words.iter().all(|word| text.contains(word.as_str()));
            let found = if all_in(&title) {
                &mut in_title
            } else if all_in(&format!("{title} {}", entry.description.to_lowercase())) {
                &mut elsewhere
            } else {
                continue;
            };
            found.extend(result(entry));
        }
        in_title.append(&mut elsewhere);
        Ok(Page::of(in_title, query.page))
    }
}

fn result(entry: Entry) -> Option<SearchResult> {
    let hash = entry.infohash.trim().to_ascii_lowercase();
    if hash.len() != 40 || !hash.chars().all(|c| c.is_ascii_hexdigit()) || entry.title.is_empty() {
        return None;
    }
    Some(SearchResult {
        title: entry.title,
        about: Some(entry.description).filter(|text| !text.trim().is_empty()),
        by: None,
        kind: match entry.category.as_str() {
            "Dataset" => Some("Dataset"),
            "Course" => Some("Course"),
            "Paper" => Some("Paper"),
            _ => None,
        },
        size: entry.size.trim().parse().ok(),
        published: None,
        licence: None,
        page: format!("https://academictorrents.com/details/{hash}"),
        link: TorrentLink::File(format!(
            "https://academictorrents.com/download/{hash}.torrent"
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Four entries of the feed as it was on 2026-12-04 (one description
    // shortened), and a fifth with a hash that is not one.
    const FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss xmlns:academictorrents="https://academictorrents.com" version="2.0">
<channel>
<title>Academic Torrents</title>
<description>All Torrents</description>
<link>https://academictorrents.com/</link>
<item>
<title>Matrix Calculus For Machine Learning And Beyond (MIT 18.S096) - Lecture notes 2023</title>
<category>Course</category>
<infohash>fa25a56886572bfc0897428f9d85fe604635929e</infohash>
<guid>https://academictorrents.com/details/fa25a56886572bfc0897428f9d85fe604635929e</guid>
<link>https://academictorrents.com/details/fa25a56886572bfc0897428f9d85fe604635929e</link>
<description>Modern applications such as machine learning and large-scale optimization require the next big step, "matrix calculus" and calculus on arbitrary vector spaces.</description>
<size>12345678</size>
</item>
<item>
<title>ChemY11annotated.pdf</title>
<category>Paper</category>
<infohash>5a19ccf846b424d516cd00099d42ad1f636af82f</infohash>
<guid>https://academictorrents.com/details/5a19ccf846b424d516cd00099d42ad1f636af82f</guid>
<link>https://academictorrents.com/details/5a19ccf846b424d516cd00099d42ad1f636af82f</link>
<description>Textbook for Western Australia Year 11 Chemistry with Annotations</description>
<size>404187973</size>
</item>
<item>
<title>National Caseload Data</title>
<category>Dataset</category>
<infohash>fb5edbe1d5afc8e4afa16a3b784e52ad8dc0945d</infohash>
<guid>https://academictorrents.com/details/fb5edbe1d5afc8e4afa16a3b784e52ad8dc0945d</guid>
<link>https://academictorrents.com/details/fb5edbe1d5afc8e4afa16a3b784e52ad8dc0945d</link>
<description/>
<size>61476519237</size>
</item>
<item>
<title>Library of Congress linked data ontologies &amp; controlled vocabularies (lc-linked-data-20250314)</title>
<category>Dataset</category>
<infohash>7cadc91b57bcc7b36d05a3918c02bb3815dbaf1b</infohash>
<guid>https://academictorrents.com/details/7cadc91b57bcc7b36d05a3918c02bb3815dbaf1b</guid>
<link>https://academictorrents.com/details/7cadc91b57bcc7b36d05a3918c02bb3815dbaf1b</link>
<description/>
<size>32372740444</size>
</item>
<item>
<title>Data with a hash that is not one</title>
<category>Dataset</category>
<infohash>../../download/x</infohash>
<description>data</description>
<size>1</size>
</item>
</channel>
</rss>"#;

    fn search(text: &str, kind: Option<Kind>) -> Result<Page, SearchError> {
        let query = SearchQuery {
            text: text.to_string(),
            kind,
            open_licence_only: true,
            page: 1,
        };
        AcademicTorrents.results(&query, vec![Ok(FEED.as_bytes().to_vec())])
    }

    #[test]
    fn the_feed_is_searched_here_and_gives_each_entry_its_torrent() {
        let request = AcademicTorrents
            .requests(&SearchQuery {
                text: "anything".to_string(),
                kind: None,
                open_licence_only: true,
                page: 1,
            })
            .unwrap()
            .remove(0);
        // The same address whatever is typed: the words stay on this Mac.
        assert_eq!(request.url, "https://academictorrents.com/database.xml");
        assert!(super::super::on_hosts(&METADATA, &request.url));

        let found = search("congress vocabularies", None).unwrap();
        assert_eq!(
            found.results,
            [SearchResult {
                title: "Library of Congress linked data ontologies & controlled vocabularies \
                        (lc-linked-data-20250314)"
                    .to_string(),
                about: None,
                by: None,
                kind: Some("Dataset"),
                size: Some(32_372_740_444),
                published: None,
                licence: None,
                page: "https://academictorrents.com/details/\
                       7cadc91b57bcc7b36d05a3918c02bb3815dbaf1b"
                    .to_string(),
                link: TorrentLink::File(
                    "https://academictorrents.com/download/\
                     7cadc91b57bcc7b36d05a3918c02bb3815dbaf1b.torrent"
                        .to_string()
                ),
            }]
        );
        assert!(!found.more);
    }

    #[test]
    fn a_title_match_comes_before_a_description_match() {
        // "data" is in two titles and in one description; the entry with a
        // bad hash is left out.
        let titles: Vec<String> = search("data", None)
            .unwrap()
            .results
            .into_iter()
            .map(|result| result.title)
            .collect();
        assert_eq!(titles.len(), 2);
        assert!(titles[0].starts_with("National Caseload Data"));
        assert!(titles[1].starts_with("Library of Congress linked data"));
        // In the description only.
        let found = search("optimization", None).unwrap().results;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, Some("Course"));
        assert!(search("no such thing", None).unwrap().results.is_empty());
    }

    #[test]
    fn a_kind_keeps_only_its_category() {
        let titles = |kind| -> Vec<String> {
            let found = search("a", Some(kind)).unwrap().results;
            found.into_iter().map(|result| result.title).collect()
        };
        assert_eq!(titles(Kind::Text), ["ChemY11annotated.pdf"]);
        assert_eq!(titles(Kind::Video).len(), 1);
        assert_eq!(titles(Kind::Data).len(), 2);
    }

    #[test]
    fn a_feed_that_is_not_the_feed_is_an_error() {
        let results = |body: &[u8]| {
            let query = SearchQuery {
                text: "a".to_string(),
                kind: None,
                open_licence_only: true,
                page: 1,
            };
            AcademicTorrents.results(&query, vec![Ok(body.to_vec())])
        };
        assert_eq!(
            results(b"<html><body>checking browser</body></html>"),
            Err(SearchError::Unreadable)
        );
        assert_eq!(results(b"\xff\xfe"), Err(SearchError::Unreadable));
        // A definition of its own is not expanded: the parser reads none.
        let bomb = br#"<?xml version="1.0"?><!DOCTYPE rss [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;">]>
            <rss><channel><item><title>&b;&b;&b;</title><infohash>fa25a56886572bfc0897428f9d85fe604635929e</infohash></item></channel></rss>"#;
        assert_eq!(results(bomb), Err(SearchError::Unreadable));
        // An empty list is a list.
        assert_eq!(
            results(b"<rss><channel></channel></rss>"),
            Ok(Page::default())
        );
    }
}
