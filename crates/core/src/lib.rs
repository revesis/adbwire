//! Platform-independent checks for Android NSD candidates.
//! A local address is necessary, not sufficient, to authenticate adbd.

use std::net::{IpAddr, SocketAddr};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Filter a resolved service before attempting any local connection.
/// Supply a fresh snapshot of addresses assigned to this phone, not its subnets.
/// Preserve the interface scope on link-local IPv6 endpoints.
pub fn is_local_candidate(candidate: SocketAddr, assigned: &[SocketAddr]) -> bool {
    let ip = candidate.ip().to_canonical();
    if candidate.port() == 0 || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    if ip.is_loopback() {
        return true;
    }
    match ip {
        IpAddr::V4(v4) if v4.is_broadcast() => false,
        IpAddr::V6(v6) if v6.is_unicast_link_local() => {
            let SocketAddr::V6(addr) = candidate else {
                return false;
            };
            addr.scope_id() != 0
                && assigned.iter().any(|local| {
                    matches!(local, SocketAddr::V6(other)
                    if other.ip() == &v6 && other.scope_id() == addr.scope_id())
                })
        }
        _ => assigned.iter().any(|local| local.ip().to_canonical() == ip),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(input: &str) -> SocketAddr {
        input.parse().unwrap()
    }

    #[test]
    fn only_current_local_addresses_qualify() {
        let phone = [addr("192.0.2.10:0"), addr("[2001:db8::10]:0")];
        for input in [
            "192.0.2.10:1234",
            "[::ffff:192.0.2.10]:1234",
            "[2001:db8::10]:1234",
        ] {
            assert!(is_local_candidate(addr(input), &phone));
            assert!(!is_local_candidate(addr(input), &[]));
        }
        assert!(!is_local_candidate(addr("192.0.2.11:1234"), &phone));
    }

    #[test]
    fn reject_invalid_endpoints_even_if_listed() {
        for input in [
            "127.0.0.1:0",
            "0.0.0.0:1",
            "[::]:1",
            "[ff02::1]:1",
            "255.255.255.255:1",
        ] {
            assert!(!is_local_candidate(addr(input), &[addr(input)]));
        }
        assert!(is_local_candidate(addr("[::1]:1234"), &[]));
    }

    #[test]
    fn link_local_must_match_scope() {
        let phone = [addr("[fe80::1%3]:0")];
        assert!(is_local_candidate(addr("[fe80::1%3]:1234"), &phone));
        assert!(!is_local_candidate(addr("[fe80::1%4]:1234"), &phone));
        assert!(!is_local_candidate(addr("[fe80::1]:1234"), &phone));
    }
}
