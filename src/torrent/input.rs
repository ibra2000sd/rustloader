//! What the user hands over: a magnet link, or a `.torrent` file. Both are
//! untrusted, so both are bounded before the engine sees them.

use super::{preview::MAX_FILES, TorrentError};
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::time::Duration;

/// The largest `.torrent` file read. A 64 GiB torrent with 256 KiB pieces
/// carries about 5 MiB of piece hashes; this leaves room for far larger ones.
pub const MAX_TORRENT_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// The longest magnet link read. Real ones are a few hundred bytes plus
/// their trackers.
const MAX_MAGNET_BYTES: usize = 64 * 1024;

/// Trackers kept from one magnet link or torrent file; the rest are dropped.
pub(super) const MAX_TRACKERS: usize = 100;

/// A tracker address the engine may announce to: http, https or udp, and not
/// written as this Mac or a device on its own network. A torrent is someone
/// else's file, and an announce is a request sent in the user's name.
// This judges the address as written. Where a name resolves and where a
// tracker redirects are held to the same rule when the announce is made, in
// the patched tracker client (patches/librqbit-tracker-comms), which leaves
// an address written as numbers to this function.
pub(super) fn is_tracker(address: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(address) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https" | "udp") {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        return is_public(ip);
    }
    // A last label that starts with a digit is no domain: it is an address
    // in a spelling the system's resolver reads (0x7f.1, 2130706433).
    let numeric = host
        .rsplit('.')
        .next()
        .is_some_and(|label| label.starts_with(|c: char| c.is_ascii_digit()));
    // A name without a dot, or under .local or .lan, is a device on this
    // network.
    !numeric && !crate::utils::public_fetch::is_local_name(&host)
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(a == 0
                || ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_multicast()
                // 100.64/10 carrier NAT, 192.0.0/24, 198.18/15 benchmarks,
                // 240/4 reserved and broadcast.
                || (a == 100 && b & 0xc0 == 64)
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && b & 0xfe == 18)
                || a >= 240)
        }
        IpAddr::V6(ip) => {
            let parts = ip.segments();
            // An IPv4 address carried in an IPv6 one is judged as itself:
            // ::a.b.c.d (and so ::1 and ::), ::ffff:a.b.c.d, NAT64, 6to4.
            let carried = match parts {
                [0, 0, 0, 0, 0, 0 | 0xffff, hi, lo]
                | [0x64, 0xff9b, 0, 0, 0, 0, hi, lo]
                | [0x2002, hi, lo, ..] => Some((hi, lo)),
                _ => None,
            };
            if let Some((hi, lo)) = carried {
                let ip = Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo));
                return is_public(IpAddr::V4(ip));
            }
            // Any other must be a global unicast address.
            crate::utils::public_fetch::is_public(IpAddr::V6(ip))
        }
    }
}

/// A magnet link Rustloader can download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MagnetLink {
    /// The v1 info-hash: 40 lowercase hex digits.
    pub info_hash: String,
    /// `dn`: the name the link claims. Shown as a hint only; the real name
    /// comes with the metadata.
    pub name: Option<String>,
    /// `tr`: http, https and udp trackers, in the link's order.
    pub trackers: Vec<String>,
    /// `so` (BEP 53): the file indexes the link asks for.
    pub select_only: Option<Vec<usize>>,
    /// The link rebuilt from the parts Rustloader keeps: its hashes and
    /// `trackers`. This, never the text that was pasted, goes to the engine.
    pub link: String,
}

/// Read a magnet link. A v2-only link (`urn:btmh` without `urn:btih`) is
/// refused by name: the engine downloads v1 and hybrid torrents.
pub fn parse_magnet(link: &str) -> Result<MagnetLink, TorrentError> {
    let link = link.trim();
    if link.len() > MAX_MAGNET_BYTES {
        return Err(TorrentError::BadMagnet(format!(
            "it is {} bytes long",
            link.len()
        )));
    }
    let url = reqwest::Url::parse(link)
        .ok()
        .filter(|url| url.scheme() == "magnet")
        .ok_or_else(|| TorrentError::BadMagnet("it doesn't start with magnet:".into()))?;

    // The engine's own reader builds a list as long as a `so` range says, so
    // it is given a link with the hashes and the kept trackers and no more.
    let mut clean = url.clone();
    clean.set_fragment(None);
    let mut name = None;
    let mut trackers = Vec::new();
    let mut select_only = vec![false; MAX_FILES];
    {
        let mut kept = clean.query_pairs_mut();
        kept.clear();
        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "xt" => {
                    kept.append_pair("xt", &value);
                }
                "tr" if trackers.len() < MAX_TRACKERS && is_tracker(&value) => {
                    kept.append_pair("tr", &value);
                    trackers.push(value.into_owned());
                }
                "dn" if !value.trim().is_empty() => name = Some(value.into_owned()),
                "so" => select_files(&value, &mut select_only),
                _ => {}
            }
        }
    }
    let link = String::from(clean);
    let parsed =
        librqbit::Magnet::parse(&link).map_err(|e| TorrentError::BadMagnet(root_cause(e)))?;
    let Some(id) = parsed.as_id20() else {
        return Err(TorrentError::V2Only);
    };
    let select_only: Vec<usize> = (0..MAX_FILES).filter(|&file| select_only[file]).collect();
    Ok(MagnetLink {
        info_hash: id.as_string(),
        name,
        trackers,
        select_only: (!select_only.is_empty()).then_some(select_only),
        link,
    })
}

/// BEP 53: `0,2,4-6`, marked in a list as long as the most files a torrent
/// may have. Parts that aren't numbers are skipped, and so is any index past
/// that list: it could never name a file.
fn select_files(value: &str, wanted: &mut [bool]) {
    for part in value.split(',') {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        if let (Ok(first), Ok(last)) = (first.parse::<usize>(), last.parse::<usize>()) {
            let last = last.min(wanted.len() - 1);
            if first <= last {
                wanted[first..=last].fill(true);
            }
        }
    }
}

/// The raw value of `key` in the bencoded dictionary `dict`, if it is one
/// and has that key. Enough to tell a v2 torrent from a v1 (BEP 52): the
/// engine's reader knows only the v1 keys.
pub(super) fn dict_value<'a>(dict: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let mut rest = dict.strip_prefix(b"d")?;
    while !rest.starts_with(b"e") {
        let (name, after) = byte_string(rest)?;
        let len = value_len(after, 0)?;
        if name == key {
            return Some(&after[..len]);
        }
        rest = &after[len..];
    }
    None
}

/// `<length>:<bytes>` at the start of `at`: the bytes, and what follows.
fn byte_string(at: &[u8]) -> Option<(&[u8], &[u8])> {
    let colon = at.iter().take(20).position(|byte| *byte == b':')?;
    let len: usize = std::str::from_utf8(&at[..colon]).ok()?.parse().ok()?;
    let end = (colon + 1).checked_add(len)?;
    Some((at.get(colon + 1..end)?, &at[end..]))
}

/// How many bytes the bencoded value at the start of `at` takes.
fn value_len(at: &[u8], depth: usize) -> Option<usize> {
    match at.first()? {
        b'i' => at.iter().position(|byte| *byte == b'e').map(|end| end + 1),
        // A dictionary is its keys and values in turn: a list, to count it.
        b'l' | b'd' if depth < 64 => {
            let mut used = 1;
            while *at.get(used)? != b'e' {
                used += value_len(&at[used..], depth + 1)?;
            }
            Some(used + 1)
        }
        b'0'..=b'9' => byte_string(at).map(|(_, rest)| at.len() - rest.len()),
        _ => None,
    }
}

/// The innermost message of an engine error: the part that names the fault.
fn root_cause(error: anyhow::Error) -> String {
    error.root_cause().to_string()
}

/// Read a `.torrent` file the user picked, dropped or opened. Only a regular
/// file up to [`MAX_TORRENT_FILE_BYTES`] is read.
pub fn read_torrent_file(path: &Path) -> Result<Vec<u8>, TorrentError> {
    let meta = std::fs::metadata(path).map_err(|e| TorrentError::BadTorrentFile(e.to_string()))?;
    if !meta.is_file() {
        return Err(TorrentError::BadTorrentFile("it is not a file".into()));
    }
    if meta.len() > MAX_TORRENT_FILE_BYTES {
        return Err(TorrentError::TorrentFileTooLarge(meta.len()));
    }
    let bytes = std::fs::read(path).map_err(|e| TorrentError::BadTorrentFile(e.to_string()))?;
    // The file may have grown between the two calls.
    if bytes.len() as u64 > MAX_TORRENT_FILE_BYTES {
        return Err(TorrentError::TorrentFileTooLarge(bytes.len() as u64));
    }
    Ok(bytes)
}

/// How long the server of a `.torrent` file's address gets to send it (I-1).
const FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// Fetch the `.torrent` file at a web address the user gave. At most
/// [`MAX_TORRENT_FILE_BYTES`] are read, whatever the server says or sends.
/// The address may be a device on the user's own network; where its server
/// redirects to may not (`public_fetch`), and the fetch goes through no
/// proxy.
pub async fn fetch_torrent_file(address: &str) -> Result<Vec<u8>, TorrentError> {
    use crate::utils::public_fetch;
    let failed = |why: String| TorrentError::BadTorrentFile(why);
    let address = address.trim();
    let mut response = public_fetch::get(
        address,
        address,
        public_fetch::system_lookup,
        FETCH_TIMEOUT,
        6,
    )
    .await
    .map_err(|e| failed(format!("its address could not be reached ({e})")))?;
    if !response.status().is_success() {
        return Err(failed(format!("the server answered {}", response.status())));
    }
    if let Some(size) = response
        .content_length()
        .filter(|size| *size > MAX_TORRENT_FILE_BYTES)
    {
        return Err(TorrentError::TorrentFileTooLarge(size));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| failed(format!("the download stopped ({e})")))?
    {
        bytes.extend_from_slice(&chunk);
        if bytes.len() as u64 > MAX_TORRENT_FILE_BYTES {
            return Err(TorrentError::TorrentFileTooLarge(bytes.len() as u64));
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c";

    #[test]
    fn a_plain_magnet_gives_its_hash_name_and_trackers() {
        let magnet = parse_magnet(&format!(
            " magnet:?xt=urn:btih:{}&dn=Big+Buck+Bunny&tr=udp%3A%2F%2Ft.example%3A6969&tr=https%3A%2F%2Ft.example%2Fannounce ",
            HEX.to_uppercase()
        ))
        .expect("magnet");
        assert_eq!(magnet.info_hash, HEX);
        assert_eq!(magnet.name.as_deref(), Some("Big Buck Bunny"));
        assert_eq!(
            magnet.trackers,
            ["udp://t.example:6969", "https://t.example/announce"]
        );
        assert_eq!(magnet.select_only, None);
        assert!(magnet.link.starts_with("magnet:?xt="));
    }

    #[test]
    fn a_base32_hash_is_the_same_torrent_as_its_hex_form() {
        // RFC 4648 base32 of the 20 bytes above.
        let base32 = "3WBFL3G4PSSV7MF37AJSHWDQMLNR63I4";
        let magnet = parse_magnet(&format!("magnet:?xt=urn:btih:{base32}")).expect("magnet");
        assert_eq!(magnet.info_hash, HEX);
    }

    #[test]
    fn select_only_lists_files_and_ranges() {
        let magnet =
            parse_magnet(&format!("magnet:?xt=urn:btih:{HEX}&so=0,2,4-6")).expect("magnet");
        assert_eq!(magnet.select_only, Some(vec![0, 2, 4, 5, 6]));
    }

    #[test]
    fn a_select_only_range_of_any_size_costs_no_more_than_the_file_limit() {
        // The engine's own reader would build a list of 2^64 numbers here.
        let huge = format!(
            "magnet:?xt=urn:btih:{HEX}&so=7,5000-4,x-3,-,9-18446744073709551615&so={}",
            "0-99999999999,".repeat(4000)
        );
        let started = std::time::Instant::now();
        let magnet = parse_magnet(&huge).expect("magnet");
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        let files = magnet.select_only.expect("selection");
        assert_eq!(files, (0..MAX_FILES).collect::<Vec<_>>());
        assert!(!magnet.link.contains("so="), "{}", magnet.link);
    }

    #[test]
    fn a_hybrid_magnet_is_read_by_its_v1_hash_and_a_v2_only_one_is_named() {
        let v2 = "1220caf1e1c30e81cb361b9ee167c4aa64228a7fa4fa9f6105232b28ad099f3a302e";
        let hybrid = parse_magnet(&format!("magnet:?xt=urn:btih:{HEX}&xt=urn:btmh:{v2}"));
        assert_eq!(hybrid.expect("hybrid").info_hash, HEX);
        assert_eq!(
            parse_magnet(&format!("magnet:?xt=urn:btmh:{v2}")),
            Err(TorrentError::V2Only)
        );
    }

    #[test]
    fn links_that_are_not_usable_magnets_are_refused() {
        for bad in [
            "",
            "https://example.org/a.torrent",
            "magnet:",
            "magnet:?dn=name-only",
            "magnet:?xt=urn:btih:tooshort",
            "magnet:?xt=urn:btih:zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
            "magnet:?xt=urn:sha1:3WBFL3G4PSSV7MF37AJSHWDQMLNR63I4",
            // The right number of base32 characters for fewer or more bytes
            // than an id has: the engine's reader ended the app on these
            // (patches/librqbit-core).
            "magnet:?xt=urn:btih:AAAAAAAAAAAAAAAAAAAAAAAAAA======",
            "magnet:?xt=urn:btmh:1220AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ] {
            assert!(
                matches!(parse_magnet(bad), Err(TorrentError::BadMagnet(_))),
                "{bad:?} was accepted"
            );
        }
        let long = format!(
            "magnet:?xt=urn:btih:{HEX}&dn={}",
            "a".repeat(MAX_MAGNET_BYTES)
        );
        assert!(matches!(
            parse_magnet(&long),
            Err(TorrentError::BadMagnet(_))
        ));
    }

    #[test]
    fn only_http_https_and_udp_trackers_are_kept_and_their_number_is_capped() {
        let mut link = format!(
            "magnet:?xt=urn:btih:{HEX}&tr=ws%3A%2F%2Fa.example&tr=file%3A%2F%2F%2Fetc%2Fpasswd&tr=not+a+url"
        );
        for i in 0..150 {
            link.push_str(&format!("&tr=udp%3A%2F%2Ft{i}.example%3A1"));
        }
        let magnet = parse_magnet(&link).expect("magnet");
        assert_eq!(magnet.trackers.len(), MAX_TRACKERS);
        assert!(magnet.trackers.iter().all(|t| t.starts_with("udp://")));
        // What the engine is given names the kept trackers and no others.
        let given = librqbit::Magnet::parse(&magnet.link).expect("rebuilt link");
        assert_eq!(given.trackers, magnet.trackers);
    }

    #[test]
    fn a_tracker_on_this_mac_or_its_own_network_is_not_one() {
        for local in [
            "http://127.0.0.1:8080/announce",
            "http://0x7f.1/announce",
            "http://2130706433/announce",
            "udp://127.0.0.1:6969",
            "udp://0x7f.1:6969",
            "udp://2130706433:6969",
            "http://localhost/announce",
            "https://router.localhost./announce",
            "http://192.168.1.1/apply.cgi?reboot=1",
            "http://10.0.0.1/announce",
            "udp://172.16.4.4:1",
            "http://169.254.169.254/latest/meta-data",
            "http://0.0.0.0/announce",
            "http://[::1]:6969/announce",
            "udp://[::1]:6969",
            "http://[::ffff:127.0.0.1]/announce",
            "http://[fe80::1]/announce",
            "http://[fd00::1]/announce",
            "http://0.1.2.3/announce",
            "http://100.64.1.1/announce",
            "http://192.0.0.8/announce",
            "http://198.19.0.1/announce",
            "http://240.0.0.1/announce",
            "http://255.255.255.255/announce",
            "http://[::7f00:1]/announce",
            "http://[64:ff9b::c0a8:101]/announce",
            "http://[2002:c0a8:101::1]/announce",
            "http://[fec0::1]/announce",
            "http://[ff02::1]/announce",
            // Not global unicast: an IPv4 address in a form above's
            // neighbour, a network's own NAT64 range, the discard range.
            "http://[::ffff:0:7f00:1]/announce",
            "udp://[64:ff9b:1::a00:1]:1",
            "http://[100::1]/announce",
            "http://router/apply.cgi",
            "udp://nas.local:6969",
            "http://router.lan/apply.cgi?reboot=1",
            "https://tracker.home.arpa/announce",
            "udp://nas.internal:6969",
        ] {
            assert!(!is_tracker(local), "{local} was accepted");
        }
        for public in [
            "udp://tracker.opentrackr.org:1337/announce",
            "https://tracker.example.org/announce",
            "http://bt1.archive.org:6969/announce",
            "udp://93.184.216.34:6969",
            "http://[2606:2800:220:1:248:1893:25c8:1946]/announce",
            "http://[2002:5db8:d822::1]/announce",
            "http://[64:ff9b::5db8:d822]/announce",
            "http://100.128.0.1/announce",
            "http://198.20.0.1/announce",
        ] {
            assert!(is_tracker(public), "{public} was refused");
        }
    }

    #[test]
    fn a_torrent_file_must_be_a_regular_file_within_the_size_limit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let small = dir.path().join("small.torrent");
        std::fs::write(&small, b"d4:infod4:name1:aee").expect("write");
        assert_eq!(
            read_torrent_file(&small).expect("read"),
            b"d4:infod4:name1:aee"
        );

        assert!(matches!(
            read_torrent_file(dir.path()),
            Err(TorrentError::BadTorrentFile(_))
        ));
        assert!(matches!(
            read_torrent_file(&dir.path().join("missing.torrent")),
            Err(TorrentError::BadTorrentFile(_))
        ));

        // A sparse file: over the limit without writing 64 MiB.
        let big = dir.path().join("big.torrent");
        let file = std::fs::File::create(&big).expect("create");
        file.set_len(MAX_TORRENT_FILE_BYTES + 1).expect("set_len");
        assert_eq!(
            read_torrent_file(&big),
            Err(TorrentError::TorrentFileTooLarge(
                MAX_TORRENT_FILE_BYTES + 1
            ))
        );
    }

    #[test]
    fn a_dictionarys_value_is_found_by_its_key_and_nothing_else_is() {
        let torrent = b"d8:announce3:udp4:infod5:filesld6:lengthi5e4:pathl1:aeee12:meta versioni2e4:name1:xe3:zzzi0ee";
        let info = dict_value(torrent, b"info").expect("info");
        assert!(info.starts_with(b"d5:files") && info.ends_with(b"1:xe"));
        assert_eq!(dict_value(info, b"meta version"), Some(&b"i2e"[..]));
        assert_eq!(dict_value(info, b"name"), Some(&b"1:x"[..]));
        // A key inside a value is not a key of the dictionary.
        assert_eq!(dict_value(torrent, b"meta version"), None);
        assert_eq!(dict_value(info, b"length"), None);
        assert_eq!(dict_value(torrent, b"zzz"), Some(&b"i0e"[..]));

        for broken in [
            &b""[..],
            b"i2e",
            b"d4:info",
            b"d4:infod",
            b"d99999999999999999999:x",
            b"d1:ai2",
            b"d1:a5:xe",
        ] {
            assert_eq!(dict_value(broken, b"zzz"), None, "{broken:?}");
        }
        // Nested past the limit: given up on, not followed to the end.
        let deep = [b"d1:a".to_vec(), vec![b'l'; 100], vec![b'e'; 101]].concat();
        assert_eq!(dict_value(&deep, b"b"), None);
    }

    #[tokio::test]
    async fn a_torrent_files_address_is_fetched_within_the_size_limit() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0u8; 2048];
                let read = socket.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).to_string();
                let reply = if let Some(to) = request.strip_prefix("GET /to/") {
                    let to = to.split(' ').next().unwrap_or_default();
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                } else if request.starts_with("GET /a.torrent") {
                    "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nd1:ae"
                        .to_string()
                } else if request.starts_with("GET /huge.torrent") {
                    // Says it is over the limit; none of it is read.
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        MAX_TORRENT_FILE_BYTES + 1
                    )
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                };
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });

        assert_eq!(
            fetch_torrent_file(&format!("{base}/a.torrent")).await,
            Ok(b"d1:ae".to_vec())
        );
        assert_eq!(
            fetch_torrent_file(&format!("{base}/huge.torrent")).await,
            Err(TorrentError::TorrentFileTooLarge(
                MAX_TORRENT_FILE_BYTES + 1
            ))
        );
        // The user's own host may redirect to itself, and nowhere else on
        // their network: not another port of this Mac, not their router.
        let here = base.trim_start_matches("http://");
        assert_eq!(
            fetch_torrent_file(&format!("{base}/to/{here}/a.torrent")).await,
            Ok(b"d1:ae".to_vec())
        );
        let other = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let other_port = other.local_addr().expect("addr").port();
        for refused in [
            format!("{base}/missing.torrent"),
            format!("{base}/to/127.0.0.1:{other_port}/a.torrent"),
            format!("{base}/to/192.168.1.1/a.torrent"),
            format!("{base}/to/localhost:{other_port}/a.torrent"),
            "file:///etc/hosts".into(),
            "ftp://example.com/a.torrent".into(),
        ] {
            assert!(
                matches!(
                    fetch_torrent_file(&refused).await,
                    Err(TorrentError::BadTorrentFile(_))
                ),
                "{refused}"
            );
        }
        // Nothing was sent to the port the redirect named.
        let knocked = tokio::time::timeout(Duration::from_millis(200), other.accept()).await;
        assert!(knocked.is_err(), "a request reached the other port");
    }

    proptest::proptest! {
        /// Whatever is pasted, dropped or sent by the extension, reading it
        /// as a magnet link, as a tracker's address or as a dictionary
        /// never panics.
        #[test]
        fn reading_arbitrary_text_never_panics(
            text in "(?s).{0,300}",
            bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300),
        ) {
            let _ = parse_magnet(&text);
            let _ = parse_magnet(&format!("magnet:?{text}"));
            let _ = is_tracker(&text);
            let _ = dict_value(&bytes, b"info");
            // Few arbitrary bytes begin as a dictionary does: these do, with
            // the bytes where a key is read, and where a value is.
            let _ = dict_value(&[b"d", bytes.as_slice()].concat(), b"info");
            let _ = dict_value(&[b"d4:info", bytes.as_slice()].concat(), b"info");
        }

        /// The same for a magnet link that is cut short or has one
        /// character changed.
        #[test]
        fn reading_a_cut_or_mangled_magnet_never_panics(
            cut in 0usize..120,
            at in 0usize..120,
            with in proptest::char::any(),
        ) {
            let whole = format!(
                "magnet:?xt=urn:btih:{HEX}&dn=A+name&tr=udp%3A%2F%2Ft.test%3A80&so=0,2-4"
            );
            let mut link: Vec<char> = whole.chars().collect();
            if let Some(c) = link.get_mut(at) {
                *c = with;
            }
            link.truncate(link.len().saturating_sub(cut));
            let _ = parse_magnet(&link.into_iter().collect::<String>());
        }
    }
}
