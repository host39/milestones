//! Charge the real peer before parsing. A trusted reverse proxy can reuse
//! its socket for different clients, so reassign it on every request.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use axum::http::HeaderMap;
use rsauth::{IpRange, client_ip};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum Address {
    ProxyHeaders(IpAddr),
    Client(IpAddr),
}

pub(super) struct Addresses {
    trusted: Arc<[IpRange]>,
    limit: usize,
    counts: Mutex<HashMap<Address, usize>>,
}

pub(super) struct Lease {
    book: Arc<Addresses>,
    peer: IpAddr,
    current: Mutex<Address>,
}

impl Addresses {
    pub fn new(trusted: Arc<[IpRange]>, limit: usize) -> Arc<Self> {
        Arc::new(Self {
            trusted,
            limit,
            counts: Mutex::default(),
        })
    }

    pub fn accept(self: &Arc<Self>, peer: IpAddr) -> Option<Lease> {
        let peer = peer.to_canonical();
        let key = if self.trusted.iter().any(|range| range.contains(peer)) {
            Address::ProxyHeaders(peer)
        } else {
            Address::Client(peer)
        };
        let mut counts = self.counts.lock().expect("address counts");
        if !self.add(&mut counts, key) {
            return None;
        }
        Some(Lease {
            book: self.clone(),
            peer,
            current: Mutex::new(key),
        })
    }

    fn add(&self, counts: &mut HashMap<Address, usize>, key: Address) -> bool {
        let count = counts.entry(key).or_default();
        if *count >= self.limit {
            return false;
        }
        *count += 1;
        true
    }
}

fn release(counts: &mut HashMap<Address, usize>, key: Address) {
    let count = counts.get_mut(&key).expect("reserved address");
    *count -= 1;
    if *count == 0 {
        counts.remove(&key);
    }
}

impl Lease {
    pub fn admit(&self, headers: &HeaderMap) -> bool {
        let forwarded = headers
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|value| value.to_str().ok());
        let client = client_ip(Some(self.peer), forwarded, &self.book.trusted).unwrap_or(self.peer);
        let key = Address::Client(client);
        let mut current = self.current.lock().expect("socket address");
        if key == *current {
            return true;
        }
        let mut counts = self.book.counts.lock().expect("address counts");
        if !self.book.add(&mut counts, key) {
            return false;
        }
        release(&mut counts, *current);
        *current = key;
        true
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut counts = self.book.counts.lock().expect("address counts");
        release(
            &mut counts,
            *self.current.get_mut().expect("socket address"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn reservations_include_direct_connections_before_headers_arrive() {
        let addresses = Addresses::new(Arc::default(), 64);
        let direct = "192.0.2.1".parse().unwrap();
        let held: Vec<_> = (0..1024).filter_map(|_| addresses.accept(direct)).collect();
        assert_eq!(held.len(), 64);
        let mut spoof = HeaderMap::new();
        spoof.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.1"));
        assert!(held[0].admit(&spoof));
        assert!(
            addresses
                .accept("::ffff:192.0.2.1".parse().unwrap())
                .is_none()
        );
        assert!(addresses.accept("203.0.113.1".parse().unwrap()).is_some());
        drop(held);
        assert!(addresses.counts.lock().unwrap().is_empty());
    }

    #[test]
    fn a_reused_proxy_connection_follows_the_nearest_untrusted_hop() {
        let proxy = "192.0.2.3".parse().unwrap();
        let addresses = Addresses::new(vec!["192.0.2.3".parse().unwrap()].into(), 1);
        let first = addresses.accept(proxy).unwrap();
        let mut headers = HeaderMap::new();
        headers.append("x-forwarded-for", HeaderValue::from_static("203.0.113.7"));
        headers.append(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.1, 192.0.2.3"),
        );
        assert!(first.admit(&headers));
        let next = addresses.accept(proxy).unwrap();
        assert!(!next.admit(&headers));
        assert!(first.admit(&HeaderMap::new()));
        assert!(next.admit(&headers));
        assert!(addresses.accept("203.0.113.7".parse().unwrap()).is_some());
    }
}
