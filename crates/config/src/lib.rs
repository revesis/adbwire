//! Offline configuration validation. Never resolve DNS or open a listener.
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroU16;

pub const VERSION: u32 = 1;
pub const SERVER_EXAMPLE: &str = include_str!("../examples/server.toml");
pub const BRIDGE_EXAMPLE: &str = include_str!("../examples/bridge.toml");

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid TOML or schema at byte {0}")]
    Schema(usize),
    #[error("unsupported configuration version (expected 1)")]
    Version,
    #[error("define exactly one [server] or [bridge] table")]
    Role,
    #[error("expected a DNS name, IPv4 address or bracketed IPv6 address with a nonzero port")]
    Endpoint,
    #[error("bridge.bind must be an IPv4 or IPv6 loopback address")]
    Bind,
    #[error(
        "server.listen requires distinct, non-overlapping unicast or wildcard sockets with nonzero ports"
    )]
    Listen,
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Schema(_) => "schema",
            Self::Version => "version",
            Self::Role => "role",
            Self::Endpoint => "endpoint",
            Self::Bind => "bind",
            Self::Listen => "listen",
        }
    }
}

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Auto,
    Quic,
    Tcp,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transport {
    #[serde(default)]
    mode: Mode,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    pub public_endpoint: String,
    pub listen: Vec<SocketAddr>,
    #[serde(default = "default_devices")]
    pub max_devices: NonZeroU16,
    #[serde(default = "default_sessions")]
    pub max_sessions: NonZeroU16,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bridge {
    pub relay: String,
    #[serde(default = "loopback")]
    pub bind: IpAddr,
    #[serde(default = "first_port")]
    pub first_port: NonZeroU16,
}

fn loopback() -> IpAddr {
    std::net::Ipv4Addr::LOCALHOST.into()
}
fn first_port() -> NonZeroU16 {
    NonZeroU16::new(15555).unwrap()
}
fn default_devices() -> NonZeroU16 {
    NonZeroU16::new(100).unwrap()
}
fn default_sessions() -> NonZeroU16 {
    NonZeroU16::new(50).unwrap()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    server: Option<Server>,
    bridge: Option<Bridge>,
    #[serde(default)]
    transport: Transport,
}

#[derive(Debug)]
pub enum Role {
    Server(Server),
    Bridge(Bridge),
}

#[derive(Debug)]
pub struct Config {
    pub role: Role,
    pub mode: Mode,
}

impl Config {
    pub fn role_name(&self) -> &'static str {
        match self.role {
            Role::Server(_) => "server",
            Role::Bridge(_) => "bridge",
        }
    }
}

fn multicast_or_broadcast(ip: IpAddr) -> bool {
    ip.is_multicast() || matches!(ip, IpAddr::V4(v4) if v4.is_broadcast())
}

fn valid_endpoint(value: &str) -> bool {
    if let Ok(addr) = value.parse::<SocketAddr>() {
        let ip = addr.ip().to_canonical();
        return addr.port() != 0
            && !ip.is_unspecified()
            && !multicast_or_broadcast(ip)
            && !value.contains('%');
    }
    let Some((host, port)) = value.rsplit_once(':') else {
        return false;
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    port.bytes().all(|c| c.is_ascii_digit())
        && port.parse::<NonZeroU16>().is_ok()
        && host.len() <= 253
        && host.bytes().any(|c| c.is_ascii_alphabetic())
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

fn valid_listen(addrs: &[SocketAddr]) -> bool {
    !addrs.is_empty()
        && addrs.iter().enumerate().all(|(i, addr)| {
            let ip = addr.ip();
            addr.port() != 0
                && ip == ip.to_canonical()
                && !multicast_or_broadcast(ip)
                && !addrs[..i].iter().any(|other| {
                    addr.port() == other.port()
                        && addr.is_ipv4() == other.is_ipv4()
                        && (ip.is_unspecified() || other.ip().is_unspecified() || ip == other.ip())
                })
        })
}

pub fn parse(input: &str) -> Result<Config, Error> {
    // Do not echo TOML source, unknown fields or their values in diagnostics.
    let doc: Document =
        toml::from_str(input).map_err(|e| Error::Schema(e.span().map_or(0, |s| s.start)))?;
    if doc.version != VERSION {
        return Err(Error::Version);
    }
    let role = match (doc.server, doc.bridge) {
        (Some(server), None) => {
            if !valid_endpoint(&server.public_endpoint) {
                return Err(Error::Endpoint);
            }
            if !valid_listen(&server.listen) {
                return Err(Error::Listen);
            }
            Role::Server(server)
        }
        (None, Some(bridge)) => {
            if !valid_endpoint(&bridge.relay) {
                return Err(Error::Endpoint);
            }
            if !bridge.bind.is_loopback() {
                return Err(Error::Bind);
            }
            Role::Bridge(bridge)
        }
        _ => return Err(Error::Role),
    };
    Ok(Config {
        role,
        mode: doc.transport.mode,
    })
}
