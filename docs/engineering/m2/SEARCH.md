# Search: the sources, their terms as read, and how it is built

Written 2026-12-04 against `feature/m2-torrent-engine`. The rules search must
keep are I-20 in `docs/ai-os/invariants.md`. Everything below marked "read"
or "answered" was fetched on 2026-12-04; what could not be confirmed is said
so in section 6.

## 1. What it does

The Search page asks up to three sources for torrents that match the words
typed, and lists each source's results under its own name: title, kind,
size, date, who published it, the licence the source records, and a
description. "Page" opens the result's page at the source. "Add" takes the
result's link to New Download, where the torrent's files are shown like any
pasted link's and nothing is fetched until Download is pressed.

Nothing is asked of any source until Search is pressed. There is no
suggestion-as-you-type, no background refresh and no telemetry.

## 2. The sources

| | Internet Archive | Academic Torrents | Linux distributions |
|---|---|---|---|
| Holds | Films, audio, texts, software and data that people and institutions upload | Research datasets, papers, course recordings | Install images of Arch Linux, Debian, Fedora, Ubuntu |
| What is read | `https://archive.org/advancedsearch.php` (JSON) | `https://academictorrents.com/database.xml`, the site's whole list | Arch: `https://archlinux.org/releng/releases/json/`. Debian: `cdimage.debian.org/debian-cd/current/{amd64,arm64}/bt-cd/`. Fedora: `torrent.fedoraproject.org/torrents/`. Ubuntu: `releases.ubuntu.com/{26.04,24.04}/` |
| A documented API? | Yes: the Archive's search API, no key | No. The feed is linked "DB" on the site's front page; no API page could be read (section 6) | Arch's list is JSON the project publishes; the others are the web servers' folder listings |
| Are the words sent? | Yes | No: the list is fetched and searched on this Mac | No |
| A result's link | `https://archive.org/download/<id>/<id>_archive.torrent` | `https://academictorrents.com/download/<infohash>.torrent` | Arch: the list's magnet link. Others: the `.torrent` file beside the image |
| Licence per item | `licenseurl`, when the uploader set one | None in the list | None in the lists |
| Kept for | 5 minutes | 6 hours | 6 hours |

Linux Mint and Kali were looked at and left out: Mint's torrent folder
answered 404 and Kali publishes an HTML page only.

Facts about the answers, each seen in a real answer on 2026-12-04:

- **Internet Archive.** The query is
  `(title:(w) OR creator:(w) OR subject:(w)) AND format:"Archive BitTorrent"`,
  sorted by `downloads desc`, 25 rows a page. The plain form `(w)` put
  unrelated items ahead of exact titles; four forms were compared and this
  one kept. `mediatype:(…)` narrows the kind and `licenseurl:*` keeps items
  that declare a licence. A query the Archive rejects is answered `200` with
  `{"error": …}`; a page past 10,000 results is answered `507`
  (`[DEEP_PAGING]`), so More results stops there. The torrent's name was
  confirmed against `/metadata/<id>/files` (`<id>_archive.torrent`, format
  "Archive BitTorrent"); its address redirects to a download host under
  `us.archive.org`.
- **Academic Torrents.** The feed was 3,392,042 bytes with 3,651 entries
  (2,135 datasets, 1,225 papers, 291 courses); each has a title, category,
  info-hash, description and size. `/download/<infohash>.torrent` answered
  `200 application/x-bittorrent`.
- **Arch Linux.** 197 releases listed, 3 still on the mirrors
  (`available`). The magnet links carry no tracker; the project's download
  page says "A DHT capable client is required." The list's own `.torrent`
  address does not end in `.torrent`, so the magnet link is used.
- **Debian, Fedora, Ubuntu.** Each listing links the `.torrent` files by
  plain name; the date on the same line is shown when there is one.

## 3. The terms, as read

**Internet Archive, Terms of Use** (`https://archive.org/about/terms`, dated
"31 Dec 2014", read in a browser):

> Access to the Archive's Collections is provided at no cost to you and is
> granted for scholarship and research purposes only.

> […] you certify that your use of any part of the Archive's Collections
> will be limited to noninfringing or fair use under copyright law. If a
> Creative Commons or other license has been declared for particular
> material on the Archive, to the extent you trust the declaration and
> declarer (which is rarely the Internet Archive), you may use the content
> according to the terms and conditions of the applicable license.

> The Archive does not endorse or sponsor any content in the Collections,
> nor does it guarantee or warrant that the content available in the
> Collections is accurate, complete, noninfringing, or legally accessible in
> your jurisdiction […]

**Internet Archive, rules for automated requests**
(`https://archive.org/developers/bots.html`, read through a fetch agent):
"All automated requests to archive.org must include a descriptive User-Agent
header" naming the tool and its version; honour `429` and `Retry-After`;
cache; back off.

**Academic Torrents, Terms** (`https://academictorrents.com/terms.php`,
footer "Last updated: 8/31/2016", read through a fetch agent): "All files
uploaded to Academic Torrents must be legal to share." No rule on request
rate or User-Agent was found on that page.

**The distributions.** Their images are free software the projects publish
for download; no terms page was read for the listings themselves, which are
the public download folders.

## 4. Decisions that follow from the terms

- **Open licences first.** The Archive warrants nothing about what is
  uploaded, and says a declared licence is the uploader's word. So the page
  starts with "Only items that declare an open licence" ticked: the query
  carries `licenseurl:*`, and an item is shown only if that address is a
  Creative Commons licence or public-domain mark at `creativecommons.org`
  (shown as "CC BY-SA 4.0", "CC0 1.0", "Public domain"). Unticking it is the
  user's choice; such results say "No licence declared".
- **Rustloader vouches for nothing.** The page says what each source holds
  and who answers for it. A licence shown is the one the source records, not
  a finding of Rustloader's.
- **A named client.** Every request carries `User-Agent: rustloader/<version>`
  (`utils::public_fetch`), as the Archive asks.
- **A pause is kept.** A `429`, or a `5xx` with `Retry-After`, stops requests
  to that source for the time it names (60 s if it names none, an hour at
  most). The page says how long.
- **Few requests.** One per source and search; answers are kept (table
  above) so More results and a repeated search do not ask twice. The two
  list sources are read at most once in six hours.
- **Only the source's own hosts.** A request, a result's page and a result's
  `.torrent` address must be https on a host the source lists; a magnet link
  must be one Rustloader's own reader accepts. Anything else is dropped
  before it is shown.

## 5. How it is built

```
src/search/
  mod.rs                 SearchQuery, SearchResult, TorrentLink, Page, Kind,
                         ProviderMetadata, ProviderCapabilities, PROVIDERS,
                         SearchProvider, ProviderRegistry, SearchError,
                         on_hosts, tidy
  coordinator.rs         SearchCoordinator: fetch, keep, pause, filter
  internet_archive.rs    the Archive's query and answer
  academic_torrents.rs   the feed, searched here
  linux_distributions.rs Arch's JSON and three folder listings
```

A `SearchProvider` never touches the network. It says which addresses hold
the answer to a query (`requests`) and what the fetched bytes mean
(`results`); `SearchCoordinator::search(source, query)` does the rest:

1. no words, or a kind the source does not hold: no request;
2. a remembered pause: `SearchError::Busy`, no request;
3. every request checked against the source's hosts, then fetched through
   `utils::public_fetch` (public addresses only, no cookies, no proxy, 30 s,
   a size limit per request: 2 MiB, 32 MiB for the feed) or taken from the
   24 kept answers;
4. the provider reads the answers; each result is kept only with links on
   the source's hosts, and its texts are made plain (`tidy`: no markup, no
   control or direction-changing characters, title 160 characters,
   description 280).

The window sends `BackendCommand::Search { id, source, query }` for each
ticked source and gets `BackendEvent::SearchAnswered { id, source, result }`;
an answer to an older search is dropped. A new source is one file
implementing `SearchProvider`, its `METADATA` in `PROVIDERS`, and a line in
`ProviderRegistry::built_in`.

Academic Torrents' feed is XML, read with `quick-xml` (0.41, a crate the
tree already built for librqbit's UPnP code). It does not read DTDs, so an
entity defined inside the document is an error, not an expansion; a test
feeds it one.

## 6. Not confirmed, not done

- **No API documentation for Academic Torrents could be read.**
  `/docs/api.html` and `/api.html` answered 404 and the browse page showed a
  browser check. The feed is what the site itself links, but it is a
  published list, not a documented API with stated terms of use.
- **Archive torrents may not download.** Their trackers were closed when
  checked and the torrents name web seeds; Rustloader's engine has no web
  seeds (BEP 19). An Archive result with no BitTorrent peers will wait for
  peers. No real Archive result has been downloaded through Add yet.
- **Arch results need DHT.** They are magnet links without trackers.
- **Ubuntu's two folders are written in the code** (26.04 and 24.04); the
  next long-term release has to be added by hand.
- **The terms were read once, on one day.** Nothing re-reads them; a change
  in a source's terms or addresses needs a person.
- **The bots page and Academic Torrents' terms were read by a fetch agent**,
  whose quotations are reproduced above; the Archive's Terms of Use was read
  directly.
- Not built: saved searches, sorting or filtering of shown results, more
  sources, results in other languages' scripts beyond what the font draws.

## 7. Tests, and how to repeat the live check

- `cargo test --lib search::` — each provider against real answers of
  2026-12-04 (shortened), the coordinator's rules, `tidy`, `on_hosts`.
- `cargo test --lib search_tests` — the page's state: what a search sends,
  stale answers, More results, a failure.
- `cargo test --lib search_answers_can_come_from_a_folder` — the backend
  command and its answer.
- `tests/gui_headless.rs` — the page in the window: three sources, one
  unreachable, a result added to New Download and its files shown, nothing
  fetched. It sets `RUSTLOADER_SEARCH_ANSWERS=<folder>`: answers are read
  from `<folder>/<host>` and no request leaves the Mac.
- Against the real sources (needs the network; not part of the gates):
  `cargo test --lib search::coordinator::tests::the_real_sources -- --ignored --nocapture`.
  On 2026-12-04 it returned 25 Archive results with more to come, 5 Academic
  Torrents results for "mnist" and 25 distribution images.
