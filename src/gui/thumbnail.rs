//! Thumbnails for New Download's preview card and the Queue: fetched once
//! from the address the site's extractor reported, decoded here under size
//! limits and scaled down, so the UI only ever receives plain pixels.

use iced::futures::future::BoxFuture;
use iced::widget::image::Handle;
use reqwest::Url;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

/// A thumbnail larger than this is not worth the wait.
const MAX_BYTES: usize = 4 * 1024 * 1024;
/// Decoding refuses anything larger: no thumbnail is this big.
const MAX_SIDE: u32 = 8192;
/// Stored size at most, 16:9 like every frame that shows it: sharp on
/// Retina screens, and a cached picture stays under 0.6 MB.
const BOX: (u32, u32) = (480, 270);

/// The host and port of the link the user typed: the one place a thumbnail
/// may come from even when it isn't public (a media server on their network).
type Origin = (String, u16);

/// How a name is looked up: the system resolver, or a test's stand-in.
type Lookup = fn(String) -> BoxFuture<'static, std::io::Result<Vec<SocketAddr>>>;

fn system_lookup(host: String) -> BoxFuture<'static, std::io::Result<Vec<SocketAddr>>> {
    Box::pin(async move { Ok(tokio::net::lookup_host((host.as_str(), 0)).await?.collect()) })
}

/// Fetch and decode the image at `url`, the thumbnail the extractor reported
/// for the link the user checked, `checked`. The address comes from the
/// page, so it is untrusted: it must be http(s), and on a public address
/// unless it is `checked`'s own host and port. Every redirect, and every
/// address a name resolves to, is held to the same rule.
pub async fn fetch(url: String, checked: String) -> Result<Handle, String> {
    fetch_with(url, checked, system_lookup).await
}

async fn fetch_with(url: String, checked: String, lookup: Lookup) -> Result<Handle, String> {
    let parsed = Url::parse(&url).map_err(|_| "not a web address".to_string())?;
    let origin: Option<Origin> = Url::parse(&checked)
        .ok()
        .and_then(|u| Some((u.host_str()?.to_string(), u.port_or_known_default()?)));
    if !allowed(&parsed, origin.as_ref()) {
        return Err("not a public web address".to_string());
    }
    let hop_origin = origin.clone();
    let client = reqwest::Client::builder()
        .user_agent(concat!("rustloader/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 3 {
                attempt.error("too many redirects")
            } else if allowed(attempt.url(), hop_origin.as_ref()) {
                attempt.follow()
            } else {
                attempt.error("redirected to a private address")
            }
        }))
        .dns_resolver(Arc::new(PublicOnly {
            origin: origin.map(|(host, _)| host),
            lookup,
        }))
        // A proxy would resolve names itself, past the check above.
        .no_proxy()
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = client.get(parsed).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("answered {}", response.status()));
    }
    let is_image = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|v| v.starts_with("image/"));
    if !is_image {
        return Err("not an image".to_string());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_BYTES {
            return Err("too large".to_string());
        }
    }
    tokio::task::spawn_blocking(move || decode(&bytes))
        .await
        .map_err(|e| e.to_string())?
}

/// http(s), and either the checked link's own host and port or not a
/// private address. Names are checked again when resolved (`PublicOnly`).
fn allowed(url: &Url, origin: Option<&Origin>) -> bool {
    if !matches!(url.scheme(), "https" | "http") {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    if let Some((trusted, port)) = origin {
        if host == trusted {
            // The user's own host, so only on the port they chose. A name
            // is still resolved by `PublicOnly`.
            return url.port_or_known_default() == Some(*port);
        }
    }
    // The parser has already normalised IPv4 forms ("2130706433", "0x7f.1").
    match host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
    {
        Ok(ip) => is_public(ip),
        Err(_) => {
            let name = host.trim_end_matches('.').to_ascii_lowercase();
            name != "localhost" && !name.ends_with(".localhost")
        }
    }
}

/// IPv4 special-purpose ranges (IANA registry): never a public web server.
const SPECIAL_V4: [(Ipv4Addr, u32); 15] = [
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(224, 0, 0, 0), 4),
    (Ipv4Addr::new(240, 0, 0, 0), 4),
];

/// A public unicast address. IPv6 must be global unicast (2000::/3) and not
/// a prefix that embeds or tunnels to IPv4 (6to4, Teredo; NAT64 and
/// IPv4-compatible addresses are outside 2000::/3), nor documentation.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let n = u32::from(v4);
            !SPECIAL_V4
                .iter()
                .any(|&(net, len)| n >> (32 - len) == u32::from(net) >> (32 - len))
        }
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_public(IpAddr::V4(v4)),
            None => {
                let s = v6.segments();
                let global_unicast = s[0] & 0xE000 == 0x2000;
                let teredo = s[0] == 0x2001 && s[1] == 0;
                let six_to_four = s[0] == 0x2002;
                let documentation =
                    (s[0] == 0x2001 && s[1] == 0x0db8) || (s[0] == 0x3fff && s[1] < 0x1000);
                global_unicast && !teredo && !six_to_four && !documentation
            }
        },
    }
}

/// A name only the user's own network answers for (mDNS, the router's DNS,
/// the hosts file): nobody outside it decides where it points.
fn is_local_name(host: &str) -> bool {
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    !name.contains('.')
        || [".local", ".localhost", ".home.arpa", ".internal", ".lan"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
}

/// Resolves names, keeping only public addresses; the connection uses
/// exactly what this returns, so a name can't be re-pointed at a private
/// address between a check and the connection (DNS rebinding).
///
/// The checked link's own host may be private only when it is a local name.
/// A public name's DNS belongs to whoever runs the site: answering the
/// user's check from a public address and the thumbnail's lookup with one
/// on their network would otherwise send a request there.
struct PublicOnly {
    origin: Option<String>,
    lookup: Lookup,
}

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let trusted = self.origin.as_deref() == Some(name.as_str()) && is_local_name(name.as_str());
        let found = (self.lookup)(name.as_str().to_string());
        Box::pin(async move {
            let found: Vec<SocketAddr> = found
                .await?
                .into_iter()
                .filter(|a| trusted || is_public(a.ip()))
                .collect();
            if found.is_empty() {
                return Err("no public address".into());
            }
            Ok(Box::new(found.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// Decode under limits, crop to 16:9 around the centre, scale down to fit
/// `BOX`, and keep RGBA pixels. The frames are 16:9, so the picture fills
/// them exactly: nothing left for the renderer to clip (iced 0.12's
/// cover-fit doesn't centre, and its clip layer misdraws on the GPU), and
/// YouTube's letterbox bars are cut off.
fn decode(bytes: &[u8]) -> Result<Handle, String> {
    let mut reader = image::io::Reader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    // The page picks these bytes, and a decoder panic aborts the app: only
    // the formats sites use for thumbnails reach a decoder.
    use image::ImageFormat::{Gif, Jpeg, Png, WebP};
    if !matches!(reader.format(), Some(Jpeg | Png | WebP | Gif)) {
        return Err("not a thumbnail format".to_string());
    }
    let mut limits = image::io::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|e| e.to_string())?;
    let (w, h) = (image.width(), image.height());
    let (cw, ch) = if u64::from(w) * 9 > u64::from(h) * 16 {
        (h * 16 / 9, h)
    } else {
        (w, w * 9 / 16)
    };
    let image = image.crop_imm((w - cw) / 2, (h - ch) / 2, cw.max(1), ch.max(1));
    let image = if image.width() > BOX.0 || image.height() > BOX.1 {
        // Keeps the aspect ratio.
        image.resize(BOX.0, BOX.1, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    Ok(Handle::from_pixels(
        rgba.width(),
        rgba.height(),
        rgba.into_raw(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([200, 90, 40, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut out, image::ImageOutputFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn only_public_or_same_host_addresses_are_fetched() {
        let url = |s: &str| Url::parse(s).unwrap();
        for private in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "192.0.0.8",
            "192.88.99.1",
            "198.18.0.1",
            "240.0.0.1",
            "224.0.0.251",
            "::1",
            "::",
            "fc00::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::1",
            "2001::1",
            "2001:db8::1",
        ] {
            assert!(
                !is_public(private.parse().unwrap()),
                "{private} counted as public"
            );
        }
        for public in [
            "8.8.8.8",
            "142.250.80.46",
            "2606:4700::1111",
            "2a00:1450:4001::1",
            "::ffff:8.8.8.8",
        ] {
            assert!(is_public(public.parse().unwrap()), "{public} refused");
        }
        let origin = |host: &str, port: u16| Some((host.to_string(), port));
        let page = origin("evil.example", 443);
        let page = page.as_ref();
        assert!(!allowed(&url("http://127.0.0.1:9091/admin"), page));
        assert!(!allowed(&url("http://2130706433/x.png"), page));
        assert!(!allowed(&url("http://0x7f.1/x.png"), page));
        assert!(!allowed(&url("http://[::1]/x.png"), page));
        assert!(!allowed(&url("http://localhost/x.png"), page));
        assert!(!allowed(&url("http://api.localhost./x.png"), page));
        assert!(!allowed(&url("file:///etc/passwd"), page));
        assert!(allowed(&url("https://i.ytimg.com/vi/x/hq.jpg"), page));
        // The checked link's own host and port, wherever it is: the user
        // chose to contact it. Another port on that host is not theirs.
        let nas = origin("nas.local", 8096);
        assert!(allowed(&url("http://nas.local:8096/x.png"), nas.as_ref()));
        assert!(!allowed(&url("http://nas.local:22/x.png"), nas.as_ref()));
        let lan = origin("127.0.0.1", 8096);
        assert!(allowed(&url("http://127.0.0.1:8096/x.png"), lan.as_ref()));
        assert!(!allowed(&url("http://127.0.0.1:9091/x.png"), lan.as_ref()));
    }

    #[tokio::test]
    async fn names_resolving_to_private_addresses_are_refused() {
        use reqwest::dns::Resolve;
        use std::str::FromStr;
        let name = || reqwest::dns::Name::from_str("localhost").unwrap();
        let resolver = |origin: &str| PublicOnly {
            origin: Some(origin.to_string()),
            lookup: system_lookup,
        };
        assert!(resolver("evil.example").resolve(name()).await.is_err());
        // Unless it is the page's own host, and a local name.
        let found = resolver("localhost")
            .resolve(name())
            .await
            .expect("resolves");
        assert!(found.into_iter().all(|a| a.ip().is_loopback()));
    }

    #[test]
    fn only_names_the_local_network_answers_for_are_local() {
        for local in [
            "nas",
            "nas.local",
            "NAS.Local.",
            "tv.home.arpa",
            "pi.lan",
            "x.internal",
        ] {
            assert!(is_local_name(local), "{local}");
        }
        for public in [
            "evil.example",
            "localhost.evil.example",
            "local",
            "a.local.io",
            "lan.com",
        ] {
            assert_eq!(is_local_name(public), !public.contains('.'), "{public}");
        }
    }

    /// Answers every request on a loopback port with a small PNG, or with a
    /// redirect when the path is `/to/<address>`; counts the requests.
    async fn image_server() -> (u16, Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&hits);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                counted.fetch_add(1, Ordering::SeqCst);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = request.split(' ').nth(1).unwrap_or("/");
                let reply = match path.strip_prefix("/to/") {
                    Some(target) => format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{target}/t.png\r\n\
                         Content-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .into_bytes(),
                    None => {
                        let body = png(32, 18);
                        let mut reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\n\
                             Content-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        reply.extend(body);
                        reply
                    }
                };
                let _ = socket.write_all(&reply).await;
            }
        });
        (port, hits)
    }

    fn to_loopback(_host: String) -> BoxFuture<'static, std::io::Result<Vec<SocketAddr>>> {
        Box::pin(async { Ok(vec![SocketAddr::from(([127, 0, 0, 1], 0))]) })
    }

    /// S-1, against a real listener: what reaches a private address, and
    /// what must never get there.
    #[tokio::test]
    async fn a_private_address_is_reached_only_as_the_checked_links_own_host() {
        use std::sync::atomic::Ordering::SeqCst;
        let (port, hits) = image_server().await;
        let (other, other_hits) = image_server().await;
        let here = format!("http://127.0.0.1:{port}");

        // The link the user typed is on their network: its thumbnail loads.
        fetch(format!("{here}/t.png"), format!("{here}/watch"))
            .await
            .expect("the checked host's own thumbnail");
        assert_eq!(hits.swap(0, SeqCst), 1);

        // A public page naming an address on the user's network: refused
        // before anything is sent.
        let public = "https://video.example/watch".to_string();
        let refused = fetch(format!("{here}/t.png"), public.clone()).await;
        assert_eq!(refused.err().as_deref(), Some("not a public web address"));
        // The same host on another port, directly or by redirect.
        let direct = fetch(
            format!("http://127.0.0.1:{other}/t.png"),
            format!("{here}/watch"),
        );
        assert!(direct.await.is_err());
        let hop = fetch(
            format!("{here}/to/127.0.0.1:{other}"),
            format!("{here}/watch"),
        );
        assert!(hop.await.is_err());
        assert_eq!(hits.swap(0, SeqCst), 1, "only the redirecting request");
        assert_eq!(other_hits.load(SeqCst), 0, "another port was contacted");

        // DNS rebinding: the checked link's host is a public name whose
        // lookup now answers with a private address. Nothing is sent.
        let rebound = format!("http://rebind.example:{port}");
        let refused = fetch_with(
            format!("{rebound}/t.png"),
            format!("{rebound}/watch"),
            to_loopback,
        );
        assert!(refused.await.is_err());
        // Any other public name re-pointed the same way.
        let refused = fetch_with(
            format!("http://cdn.example:{port}/t.png"),
            public,
            to_loopback,
        );
        assert!(refused.await.is_err());
        assert_eq!(
            hits.load(SeqCst),
            0,
            "a re-pointed name reached the listener"
        );

        // A local name is the user's network's to answer for.
        let nas = format!("http://nas.local:{port}");
        fetch_with(format!("{nas}/t.png"), format!("{nas}/watch"), to_loopback)
            .await
            .expect("a local name's own thumbnail");
        assert_eq!(hits.load(SeqCst), 1);
    }

    #[test]
    fn thumbnails_are_scaled_down_and_bad_input_refused() {
        let size = |bytes: &[u8]| match decode(bytes).expect("decodes").data() {
            iced::advanced::image::Data::Rgba { width, height, .. } => (*width, *height),
            other => panic!("expected pixels, got {other:?}"),
        };
        // A 1280x720 frame becomes 480x270; a tall one is held to 360 high.
        // 16:9 stays whole; 4:3 (YouTube's hqdefault) and tall pictures
        // are cropped to 16:9 around the centre.
        assert_eq!(size(&png(1280, 720)), (480, 270));
        assert_eq!(size(&png(480, 360)), (480, 270));
        assert_eq!(size(&png(400, 4000)), (400, 225));
        assert_eq!(size(&png(320, 180)), (320, 180));
        assert_eq!(size(&png(3, 1)), (1, 1));
        // Wider than any thumbnail: refused before decoding it all.
        assert!(decode(&png(MAX_SIDE + 1, 2)).is_err());
        // Not an image at all.
        assert!(decode(b"<html>not a picture</html>").is_err());
        // A real image, but not a thumbnail format: never decoded.
        let mut bmp = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::new(16, 9))
            .write_to(&mut bmp, image::ImageOutputFormat::Bmp)
            .unwrap();
        assert_eq!(
            decode(bmp.get_ref()).err().as_deref(),
            Some("not a thumbnail format")
        );
    }
}
