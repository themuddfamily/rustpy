//! Same-process registry of the debug adapter endpoints that live sessions use,
//! so that two sessions of this IDE do not drive the same adapter.
//!
//! An endpoint is registered in one of two ways:
//! - *Requested*: a host and port the user configured (attach to a server,
//!   listen for a connecting debugger, a console's adapter). A second request
//!   for an endpoint that a live session already uses is a genuine conflict and
//!   is refused.
//! - *Published*: the port the operating system assigned to a debugger this
//!   IDE launched, as reported by that debugger once it is listening. The
//!   operating system has just bound it for that debugger, so nothing else can
//!   be listening there: any older registration of the same number is stale and
//!   is replaced rather than rejected.
//!
//! A launched session registers nothing before its debugger publishes the port,
//! so no speculative number is ever held. The registry does not claim
//! ownership against other processes.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

type EndpointKey = (String, u16);

struct Registration {
    /// The lease generation that owns the entry; a replaced owner's leases
    /// no longer affect it.
    owner: u64,
    /// Leases of that owner (a session and the child sessions it shares with).
    holders: usize,
}

fn registry() -> &'static Mutex<HashMap<EndpointKey, Registration>> {
    static ENDPOINTS: OnceLock<Mutex<HashMap<EndpointKey, Registration>>> = OnceLock::new();
    ENDPOINTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock() -> std::sync::MutexGuard<'static, HashMap<EndpointKey, Registration>> {
    registry().lock().unwrap_or_else(|error| error.into_inner())
}

fn next_owner() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Names of the same machine compare equal: `localhost`, `127.0.0.1` and `::1`.
fn endpoint_key(host: &str, port: u16) -> EndpointKey {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback());
    let host = if loopback {
        "localhost".to_owned()
    } else {
        host.to_ascii_lowercase()
    };
    (host, port)
}

pub(crate) struct DebugPortLease {
    key: Option<EndpointKey>,
    owner: u64,
}

impl DebugPortLease {
    /// A launched session whose debugger has not published its port yet.
    pub(crate) fn unregistered() -> Self {
        Self {
            key: None,
            owner: 0,
        }
    }

    /// Registers an endpoint the user asked for; refused while another live
    /// session uses it.
    pub(crate) fn claim(host: &str, port: u16) -> anyhow::Result<Self> {
        let key = endpoint_key(host, port);
        let mut endpoints = lock();
        anyhow::ensure!(
            !endpoints.contains_key(&key),
            "Debug adapter port {port} on {host} is already used by another debug session"
        );
        let owner = next_owner();
        endpoints.insert(key.clone(), Registration { owner, holders: 1 });
        Ok(Self {
            key: Some(key),
            owner,
        })
    }

    /// Registers the port a launched debugger reported after binding it. The
    /// operating system assigned it to that live debugger, so an existing
    /// registration of the number belongs to an endpoint that has stopped
    /// listening, and this one takes its place.
    pub(crate) fn published(host: &str, port: u16) -> Self {
        let key = endpoint_key(host, port);
        let owner = next_owner();
        lock().insert(key.clone(), Registration { owner, holders: 1 });
        Self {
            key: Some(key),
            owner,
        }
    }

    /// A lease for a child session that talks to the same adapter, keeping
    /// the endpoint registered until both have ended.
    pub(crate) fn shared(&self) -> Self {
        if let Some(key) = &self.key {
            if let Some(entry) = lock().get_mut(key) {
                if entry.owner == self.owner {
                    entry.holders += 1;
                }
            }
        }
        Self {
            key: self.key.clone(),
            owner: self.owner,
        }
    }

    #[cfg(test)]
    pub(crate) fn port(&self) -> Option<u16> {
        self.key.as_ref().map(|(_, port)| *port)
    }
}

impl Drop for DebugPortLease {
    fn drop(&mut self) {
        let Some(key) = &self.key else {
            return;
        };
        let mut endpoints = lock();
        if let Some(entry) = endpoints.get_mut(key) {
            if entry.owner == self.owner {
                entry.holders -= 1;
                if entry.holders == 0 {
                    endpoints.remove(key);
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn is_leased(port: u16) -> bool {
    lock().contains_key(&endpoint_key("localhost", port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A port number no other test in this process registers: it stays bound
    /// for the life of the returned listener.
    fn unique_port() -> (TcpListener, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        (listener, port)
    }

    #[test]
    fn a_requested_endpoint_in_use_is_refused_until_released() {
        let (_reserved, port) = unique_port();
        let first = DebugPortLease::claim("127.0.0.1", port).unwrap();
        let error = DebugPortLease::claim("localhost", port)
            .err()
            .expect("same endpoint under another loopback name")
            .to_string();
        assert!(
            error.contains(&format!("port {port}")) && error.contains("another debug session"),
            "{error}"
        );
        assert!(DebugPortLease::claim("::1", port).is_err());
        drop(first);
        assert!(!is_leased(port));
        let again = DebugPortLease::claim("localhost", port).unwrap();
        assert!(is_leased(port));
        drop(again);
        assert!(!is_leased(port));
    }

    #[test]
    fn the_same_port_on_different_hosts_is_not_a_conflict() {
        // Two remote debug servers on their default port, e.g. two containers.
        let first = DebugPortLease::claim("192.0.2.10", 5678).unwrap();
        let second = DebugPortLease::claim("192.0.2.11", 5678).unwrap();
        assert!(DebugPortLease::claim("192.0.2.10", 5678).is_err());
        drop((first, second));
        assert!(DebugPortLease::claim("192.0.2.10", 5678).is_ok());
    }

    #[test]
    fn a_published_port_replaces_a_stale_registration() {
        let (_reserved, port) = unique_port();
        // A session whose adapter has stopped listening but which is still
        // open, and its subprocess session.
        let stale = DebugPortLease::claim("127.0.0.1", port).unwrap();
        let stale_child = stale.shared();
        let live = DebugPortLease::published("127.0.0.1", port);
        assert_eq!(live.port(), Some(port));
        // Ending the stale sessions does not unregister the live one.
        drop(stale);
        drop(stale_child);
        assert!(is_leased(port));
        // An explicit request for the live session's endpoint is a real conflict.
        assert!(DebugPortLease::claim("localhost", port).is_err());
        // A stale published registration is replaced the same way.
        let newer = DebugPortLease::published("127.0.0.1", port);
        drop(live);
        assert!(is_leased(port));
        drop(newer);
        assert!(!is_leased(port));
    }

    #[test]
    fn an_unpublished_launch_registers_nothing() {
        let lease = DebugPortLease::unregistered();
        assert_eq!(lease.port(), None);
        let shared = lease.shared();
        assert_eq!(shared.port(), None);
    }

    #[test]
    fn subprocess_lease_outlives_parent_without_allowing_unrelated_claim() {
        let (_reserved, port) = unique_port();
        let parent = DebugPortLease::published("127.0.0.1", port);
        let child = parent.shared();
        drop(parent);
        assert!(DebugPortLease::claim("127.0.0.1", port).is_err());
        drop(child);
        assert!(DebugPortLease::claim("127.0.0.1", port).is_ok());
    }
}
