//! The Internet Archive's item search (`advancedsearch.php`, documented at
//! archive.org/advancedsearch.php and archive.org/help/aboutsearch.htm).
//! Only items that have a torrent are asked for, and by default only items
//! that declare a Creative Commons licence or the public domain: the
//! Archive's terms say it does not vouch for what its users upload.

use super::{
    tidy, Kind, Page, ProviderCapabilities, ProviderMetadata, Request, SearchError, SearchProvider,
    SearchQuery, SearchResult, TorrentLink, PAGE,
};
use reqwest::Url;
use serde_json::Value;
use std::time::Duration;

pub const METADATA: ProviderMetadata = ProviderMetadata {
    id: "internet-archive",
    name: "Internet Archive",
    holds: "Films, music, books and software that people and libraries have uploaded. \
            The Archive does not check who owns an upload, so Rustloader shows the \
            licence each item declares.",
    hosts: &["archive.org"],
    capabilities: ProviderCapabilities {
        kinds: &Kind::ALL,
        licences: true,
        sends_words: true,
    },
};

const SEARCH: &str = "https://archive.org/advancedsearch.php";
const FIELDS: [&str; 8] = [
    "identifier",
    "title",
    "description",
    "creator",
    "date",
    "item_size",
    "licenseurl",
    "mediatype",
];
/// Paged results end at the 10,000th (archive.org/help/aboutsearch.htm).
const DEEPEST: u64 = 10_000;

pub struct InternetArchive;

impl SearchProvider for InternetArchive {
    fn metadata(&self) -> &'static ProviderMetadata {
        &METADATA
    }

    fn requests(&self, query: &SearchQuery) -> Result<Vec<Request>, SearchError> {
        let words = query.words();
        if words.is_empty() {
            return Err(SearchError::NoWords);
        }
        // The words in an item's title, maker or subjects, not anywhere in
        // its text, and the most downloaded first: the plain query's own
        // order put unrelated items ahead of a film named exactly so (tried
        // 2026-12-04). Items with a torrent carry this format
        // (help.archive.org, "Archive BitTorrents").
        let words = words.join(" ");
        let mut wanted = format!(
            "(title:({words}) OR creator:({words}) OR subject:({words})) \
             AND format:\"Archive BitTorrent\""
        );
        if let Some(kind) = query.kind {
            wanted.push_str(match kind {
                Kind::Video => " AND mediatype:(movies)",
                // "etree" is the Live Music Archive's concerts.
                Kind::Audio => " AND mediatype:(audio OR etree)",
                Kind::Text => " AND mediatype:(texts)",
                Kind::Software => " AND mediatype:(software)",
                Kind::Data => " AND mediatype:(data)",
            });
        }
        if query.open_licence_only {
            wanted.push_str(" AND licenseurl:*");
        }
        let page = u64::from(query.page.max(1)).min(DEEPEST / PAGE as u64);
        let mut url = Url::parse(SEARCH).expect("a fixed address");
        {
            let mut asked = url.query_pairs_mut();
            asked.append_pair("q", &wanted);
            for field in FIELDS {
                asked.append_pair("fl[]", field);
            }
            asked
                .append_pair("rows", &PAGE.to_string())
                .append_pair("page", &page.to_string())
                .append_pair("sort[]", "downloads desc")
                .append_pair("output", "json");
        }
        Ok(vec![Request {
            url: url.into(),
            keep: Duration::from_secs(5 * 60),
            limit: 2 * 1024 * 1024,
        }])
    }

    fn results(
        &self,
        query: &SearchQuery,
        mut answers: Vec<Result<Vec<u8>, SearchError>>,
    ) -> Result<Page, SearchError> {
        let body = answers.pop().ok_or(SearchError::Unreadable)??;
        let answer: Value = serde_json::from_slice(&body).map_err(|_| SearchError::Unreadable)?;
        // A query it can't read is answered 200 with only this.
        if let Some(why) = answer.get("error").and_then(Value::as_str) {
            return Err(SearchError::Rejected(tidy(why, 120)));
        }
        let response = answer.get("response").ok_or(SearchError::Unreadable)?;
        let items = response
            .get("docs")
            .and_then(Value::as_array)
            .ok_or(SearchError::Unreadable)?;
        let shown = response.get("start").and_then(Value::as_u64).unwrap_or(0) + items.len() as u64;
        let found = response
            .get("numFound")
            .and_then(Value::as_u64)
            .unwrap_or(shown);
        Ok(Page {
            results: items
                .iter()
                .filter_map(|item| result(item, query.open_licence_only))
                .collect(),
            // An empty page ends the list, whatever the count says.
            more: !items.is_empty() && shown < found.min(DEEPEST),
        })
    }
}

/// A field's text; some fields hold a list, whose first entry is taken.
fn field<'a>(item: &'a Value, name: &str) -> Option<&'a str> {
    match item.get(name)? {
        Value::String(text) => Some(text),
        Value::Array(texts) => texts.first()?.as_str(),
        _ => None,
    }
}

fn result(item: &Value, open_licence_only: bool) -> Option<SearchResult> {
    // An identifier is part of two addresses below; one that is not the
    // Archive's plain form is left out.
    let id = field(item, "identifier").filter(|id| {
        (1..=100).contains(&id.len())
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    })?;
    let licence = field(item, "licenseurl").and_then(licence);
    if open_licence_only && licence.is_none() {
        return None;
    }
    Some(SearchResult {
        title: field(item, "title").unwrap_or(id).to_string(),
        about: field(item, "description").map(str::to_string),
        by: field(item, "creator").map(str::to_string),
        kind: field(item, "mediatype").and_then(|sort| match sort {
            "movies" => Some("Video"),
            "audio" | "etree" => Some("Audio"),
            "texts" => Some("Text"),
            "software" => Some("Software"),
            "data" => Some("Data"),
            "image" => Some("Image"),
            _ => None,
        }),
        size: item.get("item_size").and_then(Value::as_u64),
        // Most dates are a year written as its first of January.
        published: field(item, "date")
            .and_then(|date| date.get(..4))
            .filter(|year| year.chars().all(|c| c.is_ascii_digit()))
            .map(str::to_string),
        licence,
        page: format!("https://archive.org/details/{id}"),
        link: TorrentLink::File(format!(
            "https://archive.org/download/{id}/{id}_archive.torrent"
        )),
    })
}

/// The short name of a Creative Commons licence or public-domain mark, from
/// its address at creativecommons.org. Anything else declares no licence
/// Rustloader knows to be open.
pub(crate) fn licence(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    if !matches!(
        url.host_str()?,
        "creativecommons.org" | "www.creativecommons.org"
    ) {
        return None;
    }
    let parts: Vec<&str> = url
        .path_segments()?
        .filter(|part| !part.is_empty())
        .collect();
    match parts.as_slice() {
        ["licenses", "publicdomain", ..] => Some("Public domain".to_string()),
        ["licenses", terms, number, ..] if terms.starts_with("by") => {
            let terms_plain = terms.chars().all(|c| c.is_ascii_lowercase() || c == '-');
            terms_plain
                .then(|| version(number))
                .flatten()
                .map(|number| format!("CC {} {number}", terms.to_ascii_uppercase()))
        }
        ["publicdomain", "zero", number, ..] => version(number).map(|n| format!("CC0 {n}")),
        ["publicdomain", "mark", ..] => Some("Public domain".to_string()),
        _ => None,
    }
}

/// A licence's version: digits and dots.
fn version(text: &str) -> Option<&str> {
    (!text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || c == '.')).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(text: &str) -> SearchQuery {
        SearchQuery {
            text: text.to_string(),
            kind: None,
            open_licence_only: true,
            page: 1,
        }
    }

    /// What the request asks for, by parameter.
    fn asked(query: &SearchQuery) -> Vec<(String, String)> {
        let request = InternetArchive.requests(query).unwrap().remove(0);
        assert!(super::super::on_hosts(&METADATA, &request.url));
        Url::parse(&request.url)
            .unwrap()
            .query_pairs()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    fn wanted(query: &SearchQuery) -> String {
        asked(query)
            .into_iter()
            .find(|(name, _)| name == "q")
            .unwrap()
            .1
    }

    #[test]
    fn a_search_asks_for_items_with_a_torrent_and_a_declared_licence() {
        assert_eq!(
            wanted(&query("Night of the \"Living\" Dead")),
            "(title:(night of the living dead) OR creator:(night of the living dead) \
             OR subject:(night of the living dead)) \
             AND format:\"Archive BitTorrent\" AND licenseurl:*"
        );
        let mut films = query("prelinger");
        films.kind = Some(Kind::Video);
        films.open_licence_only = false;
        films.page = 3;
        assert_eq!(
            wanted(&films),
            "(title:(prelinger) OR creator:(prelinger) OR subject:(prelinger)) \
             AND format:\"Archive BitTorrent\" AND mediatype:(movies)"
        );
        let sent = asked(&films);
        let value = |name: &str| {
            let found = sent.iter().find(|(n, _)| n == name);
            found.map(|(_, v)| v.as_str())
        };
        assert_eq!(value("rows"), Some("25"));
        assert_eq!(value("page"), Some("3"));
        assert_eq!(value("output"), Some("json"));
        assert_eq!(value("sort[]"), Some("downloads desc"));
        assert_eq!(
            sent.iter().filter(|(name, _)| name == "fl[]").count(),
            FIELDS.len()
        );
        // The typed text can't add a clause of its own.
        assert_eq!(
            wanted(&query("x) OR mediatype:(texts")),
            "(title:(x or mediatype texts) OR creator:(x or mediatype texts) \
             OR subject:(x or mediatype texts)) \
             AND format:\"Archive BitTorrent\" AND licenseurl:*"
        );
        // Never past the last page the Archive serves.
        let mut far = query("a");
        far.page = 5_000;
        assert!(asked(&far).contains(&("page".to_string(), "400".to_string())));
        assert_eq!(
            InternetArchive.requests(&query(" () ")),
            Err(SearchError::NoWords)
        );
    }

    // The Archive's answer to "prelinger", films, on 2026-12-04, cut to
    // three items; the third is as it would be without a licence.
    const ANSWER: &str = r#"{"responseHeader":{"status":0,"QTime":433,"params":{"rows":2,"start":0}},
        "response":{"numFound":2792,"start":0,"docs":[
        {"creator":"Carlton Mackey","description":"just as an electron revolves around a nucleus, revolution is elemental.",
         "identifier":"Revolution-weAreAllWheels","item_size":209188937,
         "licenseurl":"http://creativecommons.org/licenses/by-nc-nd/3.0/us/","mediatype":"movies",
         "title":"Revolution-We Are All Wheels"},
        {"creator":["Handy (Jam) Organization","Chevrolet"],"date":"1950-01-01T00:00:00Z",
         "description":["Travelogue, made for theatrical showing, promoting tourism in Arizona."],
         "identifier":"RoadstoR1950_2","item_size":227880647,
         "licenseurl":"http://creativecommons.org/licenses/publicdomain/","mediatype":"movies",
         "title":"Roads to Romance: The Santa Cruz Trail and Land of the Giant Cactus"},
        {"identifier":"NightOfTheLivingDead720p1968","item_size":1112690010,"mediatype":"movies",
         "title":"Night Of The Living Dead 720p 1968"}]}}"#;

    #[test]
    fn an_answer_gives_each_item_its_page_torrent_and_licence() {
        let page = InternetArchive
            .results(&query("prelinger"), vec![Ok(ANSWER.as_bytes().to_vec())])
            .unwrap();
        assert!(page.more, "3 of 2792");
        assert_eq!(
            page.results.len(),
            2,
            "the one without a licence is left out"
        );
        assert_eq!(
            page.results[1],
            SearchResult {
                title: "Roads to Romance: The Santa Cruz Trail and Land of the Giant Cactus"
                    .to_string(),
                about: Some(
                    "Travelogue, made for theatrical showing, promoting tourism in Arizona."
                        .to_string()
                ),
                by: Some("Handy (Jam) Organization".to_string()),
                kind: Some("Video"),
                size: Some(227_880_647),
                published: Some("1950".to_string()),
                licence: Some("Public domain".to_string()),
                page: "https://archive.org/details/RoadstoR1950_2".to_string(),
                link: TorrentLink::File(
                    "https://archive.org/download/RoadstoR1950_2/RoadstoR1950_2_archive.torrent"
                        .to_string()
                ),
            }
        );
        assert_eq!(page.results[0].licence.as_deref(), Some("CC BY-NC-ND 3.0"));
        assert_eq!(page.results[0].published, None);

        let mut any = query("prelinger");
        any.open_licence_only = false;
        let page = InternetArchive
            .results(&any, vec![Ok(ANSWER.as_bytes().to_vec())])
            .unwrap();
        assert_eq!(page.results.len(), 3);
        assert_eq!(page.results[2].licence, None);
    }

    #[test]
    fn an_answer_that_is_not_a_result_list_is_an_error_not_an_empty_page() {
        let results =
            |body: &str| InternetArchive.results(&query("a"), vec![Ok(body.as_bytes().to_vec())]);
        assert_eq!(
            results(r#"{"error":"a group is empty (near char \")\" at position 4)"}"#),
            Err(SearchError::Rejected(
                "a group is empty (near char \")\" at position 4)".to_string()
            ))
        );
        assert_eq!(
            results("<html>Service Unavailable</html>"),
            Err(SearchError::Unreadable)
        );
        assert_eq!(results(r#"{"response":{}}"#), Err(SearchError::Unreadable));
        assert_eq!(
            InternetArchive.results(&query("a"), vec![Err(SearchError::Status(503))]),
            Err(SearchError::Status(503))
        );
        // The last page: nothing after it.
        let last = results(r#"{"response":{"numFound":26,"start":25,"docs":[]}}"#).unwrap();
        assert_eq!(last, Page::default());
    }

    #[test]
    fn an_identifier_that_is_not_a_plain_name_is_left_out() {
        for id in ["../../etc", "a/b", "a b", "a?x=1", "a%2Fb", "", "a\"b"] {
            let body = serde_json::json!({"response": {"numFound": 1, "start": 0, "docs": [{
                "identifier": id, "mediatype": "movies",
                "licenseurl": "https://creativecommons.org/publicdomain/zero/1.0/",
            }]}});
            let page = InternetArchive
                .results(&query("a"), vec![Ok(body.to_string().into_bytes())])
                .unwrap();
            assert!(page.results.is_empty(), "{id:?}");
        }
    }

    #[test]
    fn only_creative_commons_addresses_name_an_open_licence() {
        let named = |address: &str| licence(address);
        assert_eq!(
            named("https://creativecommons.org/licenses/by/4.0/").as_deref(),
            Some("CC BY 4.0")
        );
        assert_eq!(
            named("http://creativecommons.org/licenses/by-nc-sa/3.0/us/").as_deref(),
            Some("CC BY-NC-SA 3.0")
        );
        assert_eq!(
            named("https://creativecommons.org/publicdomain/zero/1.0/").as_deref(),
            Some("CC0 1.0")
        );
        assert_eq!(
            named("http://creativecommons.org/publicdomain/mark/1.0/").as_deref(),
            Some("Public domain")
        );
        assert_eq!(
            named("http://creativecommons.org/licenses/publicdomain/").as_deref(),
            Some("Public domain")
        );
        for other in [
            "http://rightsstatements.org/vocab/InC/1.0/",
            "https://creativecommons.org.evil.example/licenses/by/4.0/",
            "https://creativecommons.org/licenses/by/latest/",
            "https://creativecommons.org/licenses/GPL/2.0/",
            "https://creativecommons.org/",
            "all rights reserved",
        ] {
            assert_eq!(named(other), None, "{other}");
        }
    }
}
