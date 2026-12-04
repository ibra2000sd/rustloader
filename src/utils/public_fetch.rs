//! Fetching an address somebody else chose: the thumbnail a page named, the
//! `.torrent` file behind a link, wherever a server's redirect points. Such
//! a request is sent in the user's name from inside their network, so it
//! goes to public addresses only, apart from the host and port of the link
//! the user gave themselves.

use futures::future::BoxFuture;
use reqwest::Url;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

/// The host and port of the link the user typed: the one place a thumbnail
/// may come from even when it isn't public (a media server on their network).
pub(crate) type Origin = (String, u16);

/// How a name is looked up: the system resolver, or a test's stand-in.
pub(crate) type Lookup = fn(String) -> BoxFuture<'static, std::io::Result<Vec<SocketAddr>>>;

pub(crate) fn system_lookup(host: String) -> BoxFuture<'static, std::io::Result<Vec<SocketAddr>>> {
    Box::pin(async move { Ok(tokio::net::lookup_host((host.as_str(), 0)).await?.collect()) })
}

/// GET `url` on behalf of the link the user gave, `checked` (the two are the
/// same when the user gave `url` itself). `url` must be http(s), and on a
/// public address unless it is `checked`'s own host and port. Every redirect
/// (the chain is at most `requests` long, the first one counted), and every
/// address a name resolves to, is held to the same rule, and no redirect
/// leaves https for http.
pub(crate) async fn get(
    url: &str,
    checked: &str,
    lookup: Lookup,
    timeout: Duration,
    requests: usize,
) -> Result<reqwest::Response, String> {
    let parsed = Url::parse(url).map_err(|_| "not a web address".to_string())?;
    let origin: Option<Origin> = Url::parse(checked)
        .ok()
        .and_then(|u| Some((u.host_str()?.to_string(), u.port_or_known_default()?)));
    if !allowed(&parsed, origin.as_ref()) {
        return Err("not a public web address".to_string());
    }
    let hop_origin = origin.clone();
    let client = reqwest::Client::builder()
        .user_agent(concat!("rustloader/", env!("CARGO_PKG_VERSION")))
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            let downgrade = attempt.url().scheme() == "http"
                && attempt.previous().last().map(Url::scheme) == Some("https");
            if attempt.previous().len() >= requests {
                attempt.error("too many redirects")
            } else if downgrade {
                attempt.error("redirected from https to http")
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
    client.get(parsed).send().await.map_err(|e| {
        // The policy's own reason is the cause, under reqwest's sentence.
        let mut cause: &dyn std::error::Error = &e;
        while let Some(deeper) = cause.source() {
            cause = deeper;
        }
        cause.to_string()
    })
}

/// http(s), and either the checked link's own host and port or not a
/// private address. Names are checked again when resolved (`PublicOnly`).
pub(crate) fn allowed(url: &Url, origin: Option<&Origin>) -> bool {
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
pub(crate) const SPECIAL_V4: [(Ipv4Addr, u32); 15] = [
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
pub(crate) fn is_public(ip: IpAddr) -> bool {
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
pub(crate) fn is_local_name(host: &str) -> bool {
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
pub(crate) struct PublicOnly {
    pub(crate) origin: Option<String>,
    pub(crate) lookup: Lookup,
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
