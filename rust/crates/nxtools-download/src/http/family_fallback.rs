use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use reqwest::Client;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};

const MAX_OBSERVED_HOSTS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AddressFamily {
    V4,
    V6,
}

impl AddressFamily {
    pub(super) const fn opposite(self) -> Self {
        match self {
            Self::V4 => Self::V6,
            Self::V6 => Self::V4,
        }
    }

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::V4 => "ipv4",
            Self::V6 => "ipv6",
        }
    }

    pub(super) const fn from_ip(ip: IpAddr) -> Self {
        match ip {
            IpAddr::V4(_) => Self::V4,
            IpAddr::V6(_) => Self::V6,
        }
    }

    pub(super) const fn from_socket_addr(addr: SocketAddr) -> Self {
        Self::from_ip(addr.ip())
    }

    pub(super) const fn matches_addr(self, addr: &SocketAddr) -> bool {
        matches!(
            (self, addr),
            (Self::V4, SocketAddr::V4(_)) | (Self::V6, SocketAddr::V6(_))
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct HostFamilyRecord {
    pub(super) has_v4: bool,
    pub(super) has_v6: bool,
    pub(super) first_family: Option<AddressFamily>,
}

impl HostFamilyRecord {
    pub(super) const fn has_family(self, family: AddressFamily) -> bool {
        match family {
            AddressFamily::V4 => self.has_v4,
            AddressFamily::V6 => self.has_v6,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct FamilyObservation {
    hosts: Mutex<FamilyObservationState>,
}

#[derive(Debug, Default)]
struct FamilyObservationState {
    entries: HashMap<String, HostFamilyRecord>,
    order: Vec<String>,
}

impl FamilyObservation {
    pub(super) fn record(&self, host: &str, addrs: &[SocketAddr]) {
        if addrs.is_empty() {
            return;
        }
        let key = host.trim().trim_end_matches('.').to_ascii_lowercase();
        let has_v4 = addrs.iter().any(|addr| addr.is_ipv4());
        let has_v6 = addrs.iter().any(|addr| addr.is_ipv6());
        let first_family = addrs.first().copied().map(AddressFamily::from_socket_addr);
        let record = HostFamilyRecord {
            has_v4,
            has_v6,
            first_family,
        };
        if let Ok(mut guard) = self.hosts.lock() {
            if !guard.entries.contains_key(&key) {
                if guard.order.len() >= MAX_OBSERVED_HOSTS {
                    let evicted = guard.order.remove(0);
                    guard.entries.remove(&evicted);
                }
                guard.order.push(key.clone());
            }
            guard.entries.insert(key, record);
        }
    }

    pub(super) fn get(&self, host: &str) -> Option<HostFamilyRecord> {
        let key = host.trim().trim_end_matches('.').to_ascii_lowercase();
        self.hosts
            .lock()
            .ok()
            .and_then(|guard| guard.entries.get(&key).copied())
    }
}

pub(super) struct FamilyAwareResolver {
    inner: Option<Arc<dyn Resolve>>,
    filter: Option<AddressFamily>,
    observations: Arc<FamilyObservation>,
}

impl FamilyAwareResolver {
    pub(super) fn new(
        inner: Option<Arc<dyn Resolve>>,
        filter: Option<AddressFamily>,
        observations: Arc<FamilyObservation>,
    ) -> Self {
        Self {
            inner,
            filter,
            observations,
        }
    }
}

impl Resolve for FamilyAwareResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let inner = self.inner.clone();
        let filter = self.filter;
        let observations = Arc::clone(&self.observations);
        let host = name.as_str().to_owned();
        let fut = inner.as_ref().map(|resolver| resolver.resolve(name));
        Box::pin(async move {
            let resolved: Vec<SocketAddr> = match fut {
                Some(resolving) => resolving.await?.collect(),
                None => tokio::net::lookup_host((host.as_str(), 0)).await?.collect(),
            };
            observations.record(&host, &resolved);
            let output: Vec<SocketAddr> = match filter {
                Some(family) => resolved
                    .into_iter()
                    .filter(|addr| family.matches_addr(addr))
                    .collect(),
                None => resolved,
            };
            if output.is_empty() && filter.is_some() {
                return Err(Box::new(io::Error::new(
                    io::ErrorKind::AddrNotAvailable,
                    "no addresses resolved for requested IP family",
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(output.into_iter()) as Addrs)
        })
    }
}

#[derive(Default)]
pub(super) struct FamilyClientPool {
    v4: Mutex<Option<Client>>,
    v6: Mutex<Option<Client>>,
}

impl FamilyClientPool {
    pub(super) fn get(&self, family: AddressFamily) -> Option<Client> {
        let slot = match family {
            AddressFamily::V4 => &self.v4,
            AddressFamily::V6 => &self.v6,
        };
        slot.lock().ok().and_then(|guard| guard.clone())
    }

    pub(super) fn set(&self, family: AddressFamily, client: Client) {
        let slot = match family {
            AddressFamily::V4 => &self.v4,
            AddressFamily::V6 => &self.v6,
        };
        if let Ok(mut guard) = slot.lock() {
            *guard = Some(client);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observation_records_families_and_evicts_bounded_capacity() {
        let obs = FamilyObservation::default();
        obs.record(
            "Dual.Example.COM.",
            &[
                "[::1]:0".parse().expect("loopback socket address"),
                "127.0.0.1:0".parse().expect("loopback socket address"),
            ],
        );
        let rec = obs
            .get("dual.example.com")
            .expect("recorded address family");
        assert!(rec.has_v4);
        assert!(rec.has_v6);
        assert_eq!(rec.first_family, Some(AddressFamily::V6));

        for idx in 0..(MAX_OBSERVED_HOSTS + 10) {
            obs.record(
                &format!("host-{idx}.example"),
                &["127.0.0.1:0".parse().expect("loopback socket address")],
            );
        }
        assert!(obs.get("dual.example.com").is_none());
    }
}
