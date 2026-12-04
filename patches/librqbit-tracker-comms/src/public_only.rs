//! Added by Rustloader (PATCHED.md): where an announce may go.
//!
//! A tracker is named by a torrent, which is someone else's file, and an
//! announce is a request sent from inside the user's network. A name is
//! called only at its public addresses, and a redirect is followed only to
//! a public address. An address written as numbers in the tracker's own URL
//! is left to the caller, who can read it before handing it over.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// IPv4 special-purpose ranges (IANA registry).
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
/// a prefix that embeds or tunnels to IPv4 (6to4, Teredo), nor documentation.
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

/// Resolves a name to its public addresses only. The connection uses what
/// this returns, so the name can't point elsewhere between check and use.
struct PublicOnly;

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let name = name.as_str().to_string();
        Box::pin(async move {
            let found: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), 0))
                .await?
                .filter(|a| is_public(a.ip()))
                .collect();
            if found.is_empty() {
                return Err("no public address".into());
            }
            Ok(Box::new(found.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// The client HTTP announces are made with, in place of the session's: that
/// one follows any redirect and resolves any name. It uses no proxy (a
/// proxy resolves names itself) and not the session's bind device.
pub(crate) fn client() -> anyhow::Result<&'static reqwest::Client> {
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .user_agent("Rustloader")
                .connect_timeout(Duration::from_secs(20))
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    let public = match attempt.url().host() {
                        Some(url::Host::Ipv4(ip)) => is_public(ip.into()),
                        Some(url::Host::Ipv6(ip)) => is_public(ip.into()),
                        // Held to the same rule when it is resolved.
                        Some(url::Host::Domain(_)) => true,
                        None => false,
                    };
                    if attempt.previous().len() > 3 {
                        attempt.error("too many redirects")
                    } else if public {
                        attempt.follow()
                    } else {
                        attempt.error("redirected to a private address")
                    }
                }))
                .dns_resolver(Arc::new(PublicOnly))
                .no_proxy()
                .build()
                .ok()
        })
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("the HTTP client for trackers can't be made"))
}

#[cfg(test)]
mod tests {
    use super::is_public;

    #[test]
    fn only_public_addresses_are_public() {
        for private in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "::ffff:127.0.0.1",
            "2002:7f00:1::",
            "2001:db8::1",
        ] {
            assert!(!is_public(private.parse().unwrap()), "{private}");
        }
        for public in ["1.1.1.1", "93.184.216.34", "2606:4700:4700::1111"] {
            assert!(is_public(public.parse().unwrap()), "{public}");
        }
    }
}
