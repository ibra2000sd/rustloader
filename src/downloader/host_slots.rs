//! A cap on simultaneous connections to one host, shared by every download
//! (AUD-03). Without it, `max_concurrent` downloads of `segments` connections
//! each could open, say, 5 x 16 = 80 connections to the same server, which
//! some servers throttle or ban.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Connections one host gets at a time, across all downloads. Equal to the
/// most segments a single download may use, so one download is never held
/// back; parallel downloads from the same host share it.
pub const MAX_CONNECTIONS_PER_HOST: usize = 32;

#[derive(Debug)]
pub struct HostSlots {
    per_host: usize,
    hosts: Mutex<HashMap<String, Arc<Semaphore>>>,
}

impl HostSlots {
    pub fn new(per_host: usize) -> Self {
        Self {
            per_host: per_host.max(1),
            hosts: Mutex::new(HashMap::new()),
        }
    }

    /// Wait for a free connection to `url`'s host; the connection is held
    /// until the returned permit is dropped. `None` (no limit) for a URL
    /// without a host, which can't be fetched anyway.
    pub async fn acquire(&self, url: &str) -> Option<OwnedSemaphorePermit> {
        let key = host_key(url)?;
        let semaphore = {
            let mut hosts = self.hosts.lock().unwrap_or_else(|e| e.into_inner());
            // A host nobody holds or waits for is forgotten, so the map
            // doesn't grow with every host ever seen.
            hosts.retain(|_, s| Arc::strong_count(s) > 1);
            Arc::clone(
                hosts
                    .entry(key)
                    .or_insert_with(|| Arc::new(Semaphore::new(self.per_host))),
            )
        };
        semaphore.acquire_owned().await.ok()
    }
}

/// `host:port`, so two servers on one machine are limited separately.
fn host_key(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    Some(format!(
        "{}:{}",
        url.host_str()?.to_ascii_lowercase(),
        url.port_or_known_default()?
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn a_host_gets_at_most_its_cap() {
        let slots = HostSlots::new(2);
        let a = slots.acquire("http://example.com/a").await;
        let b = slots.acquire("http://EXAMPLE.com:80/b").await;
        assert!(a.is_some() && b.is_some());

        let third = tokio::time::timeout(
            Duration::from_millis(50),
            slots.acquire("http://example.com/c"),
        )
        .await;
        assert!(third.is_err(), "a third connection to a capped host");

        drop(a);
        let third = tokio::time::timeout(
            Duration::from_millis(50),
            slots.acquire("http://example.com/c"),
        )
        .await;
        assert!(matches!(third, Ok(Some(_))), "a freed slot is reused");
    }

    #[tokio::test]
    async fn hosts_and_ports_are_limited_separately() {
        let slots = HostSlots::new(1);
        let _a = slots.acquire("http://example.com/x").await;
        for other in [
            "http://example.org/x",
            "http://example.com:8080/x",
            "https://example.com/x",
        ] {
            let got = tokio::time::timeout(Duration::from_millis(50), slots.acquire(other)).await;
            assert!(
                matches!(got, Ok(Some(_))),
                "{other} waited on example.com:80"
            );
        }
    }

    #[tokio::test]
    async fn idle_hosts_are_forgotten() {
        let slots = HostSlots::new(1);
        drop(slots.acquire("http://one.example/").await);
        let _held = slots.acquire("http://two.example/").await;
        assert_eq!(
            slots.hosts.lock().unwrap().keys().collect::<Vec<_>>(),
            vec!["two.example:80"]
        );
    }

    #[tokio::test]
    async fn a_url_without_a_host_is_not_limited() {
        let slots = HostSlots::new(1);
        assert!(slots.acquire("not a url").await.is_none());
    }
}
