//! Linux distributions' own torrents: Arch Linux's release list (JSON) and
//! the folders where Debian, Fedora and Ubuntu publish `.torrent` files
//! beside their images. The lists are fetched, kept a few hours and searched
//! on this Mac.

use super::{
    Kind, Page, ProviderCapabilities, ProviderMetadata, Request, SearchError, SearchProvider,
    SearchQuery, SearchResult, TorrentLink,
};
use serde::Deserialize;
use std::time::Duration;

pub const METADATA: ProviderMetadata = ProviderMetadata {
    id: "linux-distributions",
    name: "Linux distributions",
    holds: "Install images of Arch Linux, Debian, Fedora and Ubuntu, from the lists \
            each project publishes on its own site.",
    hosts: &[
        "archlinux.org",
        "cdimage.debian.org",
        "torrent.fedoraproject.org",
        "releases.ubuntu.com",
    ],
    capabilities: ProviderCapabilities {
        kinds: &[Kind::Software],
        licences: false,
        sends_words: false,
    },
};

enum Shape {
    /// `archlinux.org/releng/releases/json/`.
    ArchReleases,
    /// A web server's folder listing: one link per `.torrent` file.
    Folder,
}

struct Listing {
    distribution: &'static str,
    url: &'static str,
    shape: Shape,
    /// The page a person would read about these images.
    page: &'static str,
}

// shortcut: Ubuntu's folders are named by release, so its two long-term
// releases are listed by hand; add the next one (28.04) when it is out.
const LISTINGS: [Listing; 6] = [
    Listing {
        distribution: "Arch Linux",
        url: "https://archlinux.org/releng/releases/json/",
        shape: Shape::ArchReleases,
        page: "https://archlinux.org/releng/releases/",
    },
    Listing {
        distribution: "Debian",
        url: "https://cdimage.debian.org/debian-cd/current/amd64/bt-cd/",
        shape: Shape::Folder,
        page: "https://cdimage.debian.org/debian-cd/current/amd64/bt-cd/",
    },
    Listing {
        distribution: "Debian",
        url: "https://cdimage.debian.org/debian-cd/current/arm64/bt-cd/",
        shape: Shape::Folder,
        page: "https://cdimage.debian.org/debian-cd/current/arm64/bt-cd/",
    },
    Listing {
        distribution: "Fedora",
        url: "https://torrent.fedoraproject.org/torrents/",
        shape: Shape::Folder,
        page: "https://torrent.fedoraproject.org/torrents/",
    },
    Listing {
        distribution: "Ubuntu",
        url: "https://releases.ubuntu.com/26.04/",
        shape: Shape::Folder,
        page: "https://releases.ubuntu.com/26.04/",
    },
    Listing {
        distribution: "Ubuntu",
        url: "https://releases.ubuntu.com/24.04/",
        shape: Shape::Folder,
        page: "https://releases.ubuntu.com/24.04/",
    },
];

#[derive(Deserialize)]
struct ArchList {
    releases: Vec<ArchRelease>,
}

#[derive(Deserialize)]
struct ArchRelease {
    #[serde(default)]
    version: String,
    release_date: Option<String>,
    /// Still on the mirrors; older releases are listed but not kept.
    #[serde(default)]
    available: bool,
    #[serde(default)]
    magnet_uri: String,
    torrent: Option<ArchTorrent>,
}

#[derive(Deserialize)]
struct ArchTorrent {
    file_name: Option<String>,
    file_length: Option<u64>,
}

pub struct LinuxDistributions;

impl SearchProvider for LinuxDistributions {
    fn metadata(&self) -> &'static ProviderMetadata {
        &METADATA
    }

    fn requests(&self, _query: &SearchQuery) -> Result<Vec<Request>, SearchError> {
        Ok(LISTINGS
            .iter()
            .map(|listing| Request {
                url: listing.url.to_string(),
                keep: Duration::from_secs(6 * 60 * 60),
                limit: 2 * 1024 * 1024,
            })
            .collect())
    }

    fn results(
        &self,
        query: &SearchQuery,
        answers: Vec<Result<Vec<u8>, SearchError>>,
    ) -> Result<Page, SearchError> {
        let words = query.words();
        if words.is_empty() {
            return Err(SearchError::NoWords);
        }
        let mut found = Vec::new();
        let mut failed = None;
        let mut read = 0;
        for (listing, answer) in LISTINGS.iter().zip(answers) {
            let images = answer.and_then(|body| match listing.shape {
                Shape::ArchReleases => arch_releases(listing, &body),
                Shape::Folder => Ok(folder(listing, &body)),
            });
            match images {
                Ok(images) => {
                    read += 1;
                    found.extend(images.into_iter().filter(|image| {
                        // "linux" finds every image.
                        let named = format!("{} linux {}", listing.distribution, image.title)
                            .to_lowercase();
                        words.iter().all(|word| named.contains(word.as_str()))
                    }));
                }
                // One project's list being away doesn't hide the others.
                Err(why) => failed = failed.or(Some(why)),
            }
        }
        match failed {
            Some(why) if read == 0 => Err(why),
            _ => {
                // Newest first; an image whose list gives no date goes last.
                found.sort_by(|a, b| b.published.cmp(&a.published));
                Ok(Page::of(found, query.page))
            }
        }
    }
}

fn image(
    listing: &Listing,
    title: String,
    size: Option<u64>,
    published: Option<String>,
    link: TorrentLink,
) -> SearchResult {
    SearchResult {
        title,
        about: None,
        by: Some(listing.distribution.to_string()),
        kind: Some("Linux image"),
        size,
        published,
        licence: None,
        page: listing.page.to_string(),
        link,
    }
}

fn arch_releases(listing: &Listing, body: &[u8]) -> Result<Vec<SearchResult>, SearchError> {
    let list: ArchList = serde_json::from_slice(body).map_err(|_| SearchError::Unreadable)?;
    Ok(list
        .releases
        .into_iter()
        .filter(|release| release.available && !release.magnet_uri.is_empty())
        .map(|release| {
            let torrent = release.torrent;
            let name = torrent
                .as_ref()
                .and_then(|torrent| torrent.file_name.clone());
            image(
                listing,
                name.unwrap_or_else(|| format!("Arch Linux {}", release.version)),
                torrent.and_then(|torrent| torrent.file_length),
                release.release_date,
                // Its `.torrent` address doesn't end in ".torrent"; the
                // magnet link names the same torrent.
                TorrentLink::Magnet(release.magnet_uri),
            )
        })
        .collect())
}

/// The `.torrent` files a folder listing links to. A link is taken only if
/// it is a plain file name, so every address stays inside the folder.
fn folder(listing: &Listing, body: &[u8]) -> Vec<SearchResult> {
    let page = String::from_utf8_lossy(body);
    let mut found: Vec<SearchResult> = Vec::new();
    let mut rest: &str = &page;
    while let Some(at) = rest.find("href=\"") {
        rest = &rest[at + 6..];
        let Some(end) = rest.find('"') else { break };
        let name = &rest[..end];
        rest = &rest[end..];
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-');
        let Some(title) = name
            .strip_suffix(".torrent")
            .filter(|title| !title.is_empty() && !name.starts_with('.') && name.chars().all(plain))
        else {
            continue;
        };
        // Some listings link each file twice, from its icon and its name.
        if found.iter().any(|image| image.title == title) {
            continue;
        }
        // The file's date is on its own line of the listing.
        let line = rest.split('\n').next().unwrap_or_default();
        found.push(image(
            listing,
            title.to_string(),
            None,
            date_in(line),
            TorrentLink::File(format!("{}{name}", listing.url)),
        ));
    }
    found
}

/// The first `YYYY-MM-DD` in `line`.
fn date_in(line: &str) -> Option<String> {
    line.as_bytes().windows(10).find_map(|window| {
        let dated = window.iter().enumerate().all(|(at, byte)| match at {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        });
        dated.then(|| String::from_utf8_lossy(window).to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // One release that is on the mirrors and one that is not, as the list
    // gave them on 2026-12-04 (checksums and signing fields left out).
    const ARCH: &str = r#"{"version":1,"releases":[
        {"release_date":"2026-12-01","version":"2026.12.01","kernel_version":"7.3.6","available":true,
         "iso_url":"/iso/2026.12.01/archlinux-2026.12.01-x86_64.iso",
         "magnet_uri":"magnet:?xt=urn:btih:183b68f910ff6d73eaac7e06d65042324b09c413&dn=archlinux-2026.12.01-x86_64.iso",
         "torrent_url":"/releng/releases/2026.12.01/torrent/","info":"",
         "torrent":{"comment":"Arch Linux 2026.12.01 <https://archlinux.org>","announce":null,
                    "file_name":"archlinux-2026.12.01-x86_64.iso","file_length":1333084160,
                    "piece_count":2543.0,"piece_length":524288,
                    "info_hash":"183b68f910ff6d73eaac7e06d65042324b09c413"}},
        {"release_date":"2026-09-01","version":"2026.09.01","available":false,
         "magnet_uri":"magnet:?xt=urn:btih:0000000000000000000000000000000000000000&dn=archlinux-2026.09.01-x86_64.iso",
         "torrent":null}],"latest_version":"2026.12.01"}"#;

    // Rows of the three folder listings as they were served on 2026-12-04.
    const UBUNTU: &str = r#"<tr><td valign="top"><img src="../cdicons/torrent.png" alt="[   ]" width="22" height="22"></td><td><a href="ubuntu-26.04.1-desktop-amd64.iso.torrent">ubuntu-26.04.1-desktop-amd64.iso.torrent</a></td><td align="right">2026-09-15 19:11  </td><td align="right">486K</td><td>Desktop image for 64-bit PC (AMD64) computers (<a href="https://help.ubuntu.com/community/BitTorrent">BitTorrent</a> download)</td></tr>
<tr><td valign="top"><img src="../cdicons/iso.png" alt="[   ]" width="22" height="22"></td><td><a href="ubuntu-26.04.1-desktop-amd64.iso">ubuntu-26.04.1-desktop-amd64.iso</a></td><td align="right">2026-09-14 23:20  </td><td align="right">6.0G</td></tr>
<tr><td><a href="ubuntu-26.04.1-live-server-amd64.iso.torrent">ubuntu-26.04.1-live-server-amd64.iso.torrent</a></td><td align="right">2026-09-10 16:57  </td></tr>
<tr><td><a href="../evil.torrent">up</a> <a href="https://evil.example/x.torrent">x</a> <a href="a b.torrent">y</a> <a href=".torrent">z</a> <a href="/abs.torrent">w</a> <a href="q.torrent?x=1">v</a></td></tr>"#;
    const DEBIAN: &str = r#"   <tr class="odd"><td class="indexcolicon"><a href="debian-13.8.0-amd64-netinst.iso.torrent"><img src="/icons2/emblem-shared.png" alt="[P2P]"></a></td><td class="indexcolname"><a href="debian-13.8.0-amd64-netinst.iso.torrent">debian-13.8.0-amd64-netinst.iso.torrent</a></td><td class="indexcollastmod">2026-11-21 12:45  </td><td class="indexcolsize"> 60K</td></tr>"#;
    const FEDORA: &str = r#"<img src="/icons/unknown.gif" alt="[   ]"> <a href="Fedora-Workstation-Live-x86_64-45.torrent">Fedora-Workstation-Live-x86_64-45.torrent</a>      2026-10-31 21:59  218K
<img src="/icons/unknown.gif" alt="[   ]"> <a href="Fedora-Workstation-Live-x86_64-44.torrent">Fedora-Workstation-Live-x86_64-44.torrent</a>      2026-04-28 06:42  213K  "#;

    fn search(text: &str, answers: Vec<Result<Vec<u8>, SearchError>>) -> Result<Page, SearchError> {
        let query = SearchQuery {
            text: text.to_string(),
            kind: None,
            open_licence_only: true,
            page: 1,
        };
        LinuxDistributions.results(&query, answers)
    }

    /// Every list answered: Arch, Debian amd64, Debian arm64 (empty), Fedora,
    /// Ubuntu 26.04, Ubuntu 24.04 (empty).
    fn all() -> Vec<Result<Vec<u8>, SearchError>> {
        [ARCH, DEBIAN, "", FEDORA, UBUNTU, ""]
            .map(|body| Ok(body.as_bytes().to_vec()))
            .to_vec()
    }

    #[test]
    fn every_list_is_asked_on_its_projects_own_host() {
        let query = SearchQuery {
            text: "ubuntu".to_string(),
            kind: None,
            open_licence_only: true,
            page: 1,
        };
        let requests = LinuxDistributions.requests(&query).unwrap();
        assert_eq!(requests.len(), LISTINGS.len());
        for (request, listing) in requests.iter().zip(&LISTINGS) {
            assert!(super::super::on_hosts(&METADATA, &request.url));
            assert!(super::super::on_hosts(&METADATA, listing.page));
            assert!(request.url.ends_with('/'));
        }
    }

    #[test]
    fn linux_finds_every_image_newest_first() {
        let found = search("linux", all()).unwrap().results;
        let titles: Vec<&str> = found.iter().map(|image| image.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "archlinux-2026.12.01-x86_64.iso",
                "debian-13.8.0-amd64-netinst.iso",
                "Fedora-Workstation-Live-x86_64-45",
                "ubuntu-26.04.1-desktop-amd64.iso",
                "ubuntu-26.04.1-live-server-amd64.iso",
                "Fedora-Workstation-Live-x86_64-44",
            ]
        );
        assert_eq!(
            found[0],
            SearchResult {
                title: "archlinux-2026.12.01-x86_64.iso".to_string(),
                about: None,
                by: Some("Arch Linux".to_string()),
                kind: Some("Linux image"),
                size: Some(1_333_084_160),
                published: Some("2026-12-01".to_string()),
                licence: None,
                page: "https://archlinux.org/releng/releases/".to_string(),
                link: TorrentLink::Magnet(
                    "magnet:?xt=urn:btih:183b68f910ff6d73eaac7e06d65042324b09c413\
                     &dn=archlinux-2026.12.01-x86_64.iso"
                        .to_string()
                ),
            }
        );
        // Linked twice in Debian's listing, found once.
        assert_eq!(found[1].published.as_deref(), Some("2026-11-21"));
        assert_eq!(
            found[1].link,
            TorrentLink::File(
                "https://cdimage.debian.org/debian-cd/current/amd64/bt-cd/\
                 debian-13.8.0-amd64-netinst.iso.torrent"
                    .to_string()
            )
        );
        assert_eq!(found[3].published.as_deref(), Some("2026-09-15"));
        for image in &found {
            assert!(super::super::on_hosts(&METADATA, &image.page));
            if let TorrentLink::File(address) = &image.link {
                assert!(super::super::on_hosts(&METADATA, address), "{address}");
            }
        }
    }

    #[test]
    fn words_narrow_by_project_and_name() {
        let titles = |text: &str| -> Vec<String> {
            let found = search(text, all()).unwrap().results;
            found.into_iter().map(|image| image.title).collect()
        };
        assert_eq!(
            titles("ubuntu desktop"),
            ["ubuntu-26.04.1-desktop-amd64.iso"]
        );
        assert_eq!(titles("arch"), ["archlinux-2026.12.01-x86_64.iso"]);
        assert_eq!(titles("Fedora 45"), ["Fedora-Workstation-Live-x86_64-45"]);
        assert!(titles("windows").is_empty());
    }

    #[test]
    fn a_link_that_is_not_a_file_of_the_folder_is_not_a_result() {
        let found = folder(&LISTINGS[4], UBUNTU.as_bytes());
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn one_list_away_hides_only_its_own_images() {
        let mut answers = all();
        answers[0] = Err(SearchError::Status(503));
        answers[3] = Ok(b"{ not the list".to_vec());
        let found = search("linux", answers).unwrap().results;
        assert_eq!(
            found.len(),
            3,
            "Fedora's page had no links, Arch's was away"
        );

        let mut answers = all();
        answers[0] = Ok(b"<html>maintenance</html>".to_vec());
        assert_eq!(search("arch", answers), Ok(Page::default()));

        let none = LISTINGS
            .iter()
            .map(|_| Err(SearchError::Unreachable("offline".to_string())))
            .collect();
        assert_eq!(
            search("linux", none),
            Err(SearchError::Unreachable("offline".to_string()))
        );
    }

    #[test]
    fn a_date_is_ten_characters_of_digits_and_dashes() {
        assert_eq!(
            date_in("</a>  2026-10-31 21:59  218K").as_deref(),
            Some("2026-10-31")
        );
        assert_eq!(date_in("no date here 12-34"), None);
        assert_eq!(date_in(""), None);
    }
}
