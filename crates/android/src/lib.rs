//! JNI boundary for local diagnostics. No networking or DNS.
mod demo;
mod device;
mod hosts;
mod runtime;
use jni::{
    JNIEnv,
    objects::{JByteArray, JObject},
    sys::{jboolean, jint, jstring},
};
use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6};

fn endpoint(raw: &[u8], scope: jint, port: jint) -> Option<SocketAddr> {
    let port = u16::try_from(port).ok()?;
    let scope = u32::try_from(scope).ok()?;
    match raw.len() {
        4 if scope == 0 => Some(SocketAddr::from((<[u8; 4]>::try_from(raw).ok()?, port))),
        16 => {
            let ip = Ipv6Addr::from(<[u8; 16]>::try_from(raw).ok()?);
            Some(SocketAddr::V6(SocketAddrV6::new(ip, port, 0, scope)))
        }
        _ => None,
    }
}

fn matches(candidate: SocketAddr, assigned: SocketAddr) -> bool {
    // NSD must not advertise loopback, even though manual endpoints may use it.
    !candidate.ip().to_canonical().is_loopback()
        && adbwire_core::is_local_candidate(candidate, &[assigned])
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_version(
    env: JNIEnv,
    _: JObject,
) -> jstring {
    env.new_string(adbwire_core::VERSION)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_matchesLocal(
    env: JNIEnv,
    _: JObject,
    candidate: JByteArray,
    scope: jint,
    port: jint,
    assigned: JByteArray,
    interface_index: jint,
) -> jboolean {
    let Ok(raw) = env.convert_byte_array(candidate) else {
        return 0;
    };
    let Some(target) = endpoint(&raw, scope, port) else {
        return 0;
    };
    let Ok(local) = env.convert_byte_array(assigned) else {
        return 0;
    };
    let index = if local.len() == 16 {
        interface_index
    } else {
        0
    };
    let Some(addr) = endpoint(&local, index, 0) else {
        return 0;
    };
    matches(target, addr).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_inputs_fail_closed() {
        let ip = [192, 0, 2, 1];
        for port in [-1, 65536] {
            assert!(endpoint(&ip, 0, port).is_none());
        }
        assert!(endpoint(&ip[..3], 0, 80).is_none());
        assert!(endpoint(&ip, -1, 80).is_none());
        let local = endpoint(&ip, 0, 0).unwrap();
        assert!(!matches(local, local));
        assert!(matches(endpoint(&ip, 0, 443).unwrap(), local));
        assert!(!matches(endpoint(&[127, 0, 0, 1], 0, 443).unwrap(), local));
    }

    #[test]
    fn scope_must_match_the_interface() {
        let ip = "fe80::1".parse::<Ipv6Addr>().unwrap().octets();
        let local = endpoint(&ip, 7, 0).unwrap();
        for scope in [0, 1, 7] {
            assert_eq!(
                matches(endpoint(&ip, scope, 443).unwrap(), local),
                scope == 7
            );
        }
    }
}
