//! Persistent bridge device mappings and local loopback ADB endpoints.
//! No relay connection, ADB protocol handling or Android integration.
pub use adbwire_route::DeviceId as BridgeDeviceId;
use adbwire_route::{DeviceId, RouteRequest, StreamId, WireRequest};
use adbwire_transport::Endpoint;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use rustix::{io::Errno, net::sockopt, process::geteuid};
use std::{
    fs::{self, DirBuilder, Permissions},
    io,
    net::{IpAddr, SocketAddr, TcpListener},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("bridge data directory or database is unsafe")]
    Unsafe,
    #[error("bridge storage operation failed")]
    Storage,
    #[error("bridge bind address must be loopback")]
    NotLoopback,
    #[error("alias must be 1 through 64 printable characters")]
    InvalidAlias,
    #[error("alias is already assigned to another device")]
    AliasTaken,
    #[error("port must be between 1 and 65535")]
    InvalidPort,
    #[error("requested port is already assigned to another device")]
    PortAssigned,
    #[error("loopback port is already in use")]
    PortInUse,
    #[error("no loopback port is available in the configured range")]
    NoPort,
    #[error("device mapping was not found")]
    NotFound,
    #[error("bridge I/O failed")]
    Io(#[from] io::Error),
    #[error("bridge relay transport failed")]
    Transport(#[from] adbwire_transport::Error),
    #[error("bridge route request failed")]
    Route(#[from] adbwire_route::Error),
    #[error("bridge handshake timed out")]
    Timeout,
    #[error("bridge stream identifier exhausted")]
    Stream,
    #[error("device inner pin is unavailable from the relay")]
    DevicePinUnavailable,
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unsafe => "bridge_unsafe",
            Self::Storage => "bridge_storage",
            Self::NotLoopback => "bridge_not_loopback",
            Self::InvalidAlias => "bridge_invalid_alias",
            Self::AliasTaken => "bridge_alias_taken",
            Self::InvalidPort => "bridge_invalid_port",
            Self::PortAssigned => "bridge_port_assigned",
            Self::PortInUse => "bridge_port_in_use",
            Self::NoPort => "bridge_no_port",
            Self::NotFound => "bridge_not_found",
            Self::Io(_) => "bridge_io",
            Self::Transport(_) | Self::Timeout | Self::Stream => "bridge_relay",
            Self::DevicePinUnavailable => "bridge_device_pin",
            Self::Route(_) => "bridge_route",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Mapping {
    pub device_id: DeviceId,
    pub alias: String,
    pub port: u16,
}

pub struct BridgeStore {
    db: Connection,
}

fn private_dir(path: &Path) -> Result<(), Error> {
    if path.as_os_str().is_empty() {
        return Err(Error::Unsafe);
    }
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|_| Error::Unsafe)?;
    let meta = fs::symlink_metadata(path).map_err(|_| Error::Unsafe)?;
    if !meta.is_dir() || meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err(Error::Unsafe);
    }
    Ok(())
}

fn check_database(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_file()
                || meta.nlink() != 1
                || meta.uid() != geteuid().as_raw()
                || meta.mode() & 0o077 != 0
            {
                return Err(Error::Unsafe);
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Error::Unsafe),
    }
}

fn validate_alias(alias: &str) -> Result<(), Error> {
    let count = alias.chars().count();
    if !(1..=64).contains(&count) || alias.chars().any(char::is_control) {
        return Err(Error::InvalidAlias);
    }
    Ok(())
}

fn validate_port(port: u16) -> Result<(), Error> {
    if port == 0 {
        Err(Error::InvalidPort)
    } else {
        Ok(())
    }
}

fn read_mapping(db: &Connection, device_id: DeviceId) -> Result<Option<Mapping>, Error> {
    db.query_row(
        "SELECT alias, port FROM devices WHERE device_id = ?1",
        params![device_id.as_bytes()],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
    )
    .optional()
    .map_err(|_| Error::Storage)?
    .map(|(alias, port)| {
        Ok(Mapping {
            device_id,
            alias,
            port: u16::try_from(port).map_err(|_| Error::Storage)?,
        })
    })
    .transpose()
}

impl BridgeStore {
    pub fn open(data_dir: &Path) -> Result<Self, Error> {
        private_dir(data_dir)?;
        let path = data_dir.join("bridge.db");
        check_database(&path)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let db = Connection::open_with_flags(&path, flags).map_err(|_| Error::Storage)?;
        fs::set_permissions(&path, Permissions::from_mode(0o600)).map_err(|_| Error::Storage)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS devices (
                device_id BLOB PRIMARY KEY NOT NULL CHECK (length(device_id) = 32),
                alias TEXT NOT NULL UNIQUE,
                port INTEGER NOT NULL UNIQUE CHECK (port BETWEEN 1 AND 65535),
                CHECK (length(alias) BETWEEN 1 AND 64)
            );",
        )
        .map_err(|_| Error::Storage)?;
        Ok(Self { db })
    }

    pub fn mapping(&self, device_id: DeviceId) -> Result<Option<Mapping>, Error> {
        read_mapping(&self.db, device_id)
    }

    pub fn find_by_alias(&self, alias: &str) -> Result<Mapping, Error> {
        let row: Option<(Vec<u8>, i64)> = self
            .db
            .query_row(
                "SELECT device_id, port FROM devices WHERE alias = ?1",
                rusqlite::params![alias],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|_| Error::Storage)?;
        let Some((device, port)) = row else {
            return Err(Error::NotFound);
        };
        let bytes: [u8; 32] = device.as_slice().try_into().map_err(|_| Error::Storage)?;
        let device_id = DeviceId::from_bytes(bytes).map_err(|_| Error::Storage)?;
        Ok(Mapping {
            device_id,
            alias: alias.to_owned(),
            port: u16::try_from(port).map_err(|_| Error::Storage)?,
        })
    }

    pub fn mappings(&self) -> Result<Vec<Mapping>, Error> {
        let mut statement = self
            .db
            .prepare("SELECT device_id, alias, port FROM devices ORDER BY port")
            .map_err(|_| Error::Storage)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(|_| Error::Storage)?;
        let mut mappings = Vec::new();
        for row in rows {
            let (device, alias, port) = row.map_err(|_| Error::Storage)?;
            let bytes: [u8; 32] = device.as_slice().try_into().map_err(|_| Error::Storage)?;
            let device_id = DeviceId::from_bytes(bytes).map_err(|_| Error::Storage)?;
            let port = u16::try_from(port).map_err(|_| Error::Storage)?;
            mappings.push(Mapping {
                device_id,
                alias,
                port,
            });
        }
        Ok(mappings)
    }

    pub fn rename(&mut self, device_id: DeviceId, alias: &str) -> Result<(), Error> {
        validate_alias(alias)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Storage)?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM devices WHERE device_id = ?1",
                params![device_id.as_bytes()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| Error::Storage)?;
        if exists.is_none() {
            return Err(Error::NotFound);
        }
        let taken: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM devices WHERE alias = ?1 AND device_id != ?2",
                params![alias, device_id.as_bytes()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| Error::Storage)?;
        if taken.is_some() {
            return Err(Error::AliasTaken);
        }
        tx.execute(
            "UPDATE devices SET alias = ?1 WHERE device_id = ?2",
            params![alias, device_id.as_bytes()],
        )
        .map_err(|_| Error::Storage)?;
        tx.commit().map_err(|_| Error::Storage)?;
        Ok(())
    }

    pub fn endpoint(
        &mut self,
        device_id: DeviceId,
        alias: &str,
        requested_port: Option<u16>,
        bind: IpAddr,
        first_port: u16,
    ) -> Result<BridgeEndpoint, Error> {
        if !bind.is_loopback() {
            return Err(Error::NotLoopback);
        }
        validate_port(first_port)?;
        if let Some(port) = requested_port {
            validate_port(port)?;
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Storage)?;
        if let Some(mapping) = read_mapping(&tx, device_id)? {
            let listener = TcpListener::bind(SocketAddr::new(bind, mapping.port))
                .map_err(|_| Error::PortInUse)?;
            tx.commit().map_err(|_| Error::Storage)?;
            return Ok(BridgeEndpoint { mapping, listener });
        }
        validate_alias(alias)?;
        let alias_taken: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM devices WHERE alias = ?1",
                params![alias],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| Error::Storage)?;
        if alias_taken.is_some() {
            return Err(Error::AliasTaken);
        }
        let candidate = if let Some(port) = requested_port {
            let assigned: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM devices WHERE port = ?1",
                    params![i64::from(port)],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|_| Error::Storage)?;
            if assigned.is_some() {
                return Err(Error::PortAssigned);
            }
            let listener =
                TcpListener::bind(SocketAddr::new(bind, port)).map_err(|_| Error::PortInUse)?;
            Some((port, listener))
        } else {
            let mut found = None;
            for port in first_port..=u16::MAX {
                let assigned: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM devices WHERE port = ?1",
                        params![i64::from(port)],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|_| Error::Storage)?;
                if assigned.is_some() {
                    continue;
                }
                if let Ok(listener) = TcpListener::bind(SocketAddr::new(bind, port)) {
                    found = Some((port, listener));
                    break;
                }
            }
            found
        };
        let Some((port, listener)) = candidate else {
            return Err(Error::NoPort);
        };
        tx.execute(
            "INSERT INTO devices (device_id, alias, port) VALUES (?1, ?2, ?3)",
            params![device_id.as_bytes().as_slice(), alias, i64::from(port)],
        )
        .map_err(|_| Error::Storage)?;
        tx.commit().map_err(|_| Error::Storage)?;
        Ok(BridgeEndpoint {
            mapping: Mapping {
                device_id,
                alias: alias.to_owned(),
                port,
            },
            listener,
        })
    }
}

pub struct BridgeEndpoint {
    mapping: Mapping,
    listener: TcpListener,
}

impl BridgeEndpoint {
    pub fn mapping(&self) -> &Mapping {
        &self.mapping
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub fn listener(&self) -> &TcpListener {
        &self.listener
    }

    pub fn into_listener(self) -> TcpListener {
        self.listener
    }
}

/// Local ADB loopback endpoint. Each accepted connection becomes one
/// authenticated relay route and one end-to-end TLS byte stream.
pub struct BridgeRuntime {
    mapping: Mapping,
    listener: TcpListener,
    relay_addr: SocketAddr,
    relay_endpoint: Arc<Endpoint>,
    device_endpoint: Arc<Endpoint>,
    next_stream: AtomicU64,
    handshake_timeout: Duration,
}

impl BridgeRuntime {
    pub fn from_endpoint(
        endpoint: BridgeEndpoint,
        relay_addr: SocketAddr,
        relay_endpoint: Endpoint,
        device_endpoint: Endpoint,
    ) -> Self {
        let mapping = endpoint.mapping.clone();
        Self {
            mapping,
            listener: endpoint.listener,
            relay_addr,
            relay_endpoint: Arc::new(relay_endpoint),
            device_endpoint: Arc::new(device_endpoint),
            next_stream: AtomicU64::new(1),
            handshake_timeout: Duration::from_secs(45),
        }
    }

    pub fn with_handshake_timeout(mut self, timeout: Duration) -> Self {
        self.handshake_timeout = timeout;
        self
    }

    pub fn mapping(&self) -> &Mapping {
        &self.mapping
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub async fn serve(self) -> io::Result<()> {
        let Self {
            mapping,
            listener,
            relay_addr,
            relay_endpoint,
            device_endpoint,
            next_stream,
            handshake_timeout,
        } = self;
        listener.set_nonblocking(true)?;
        let listener = tokio::net::TcpListener::from_std(listener)?;
        loop {
            let (local, _) = listener.accept().await?;
            let stream = next_stream.fetch_add(1, Ordering::Relaxed);
            let Ok(stream_id) = StreamId::new(stream) else {
                continue;
            };
            let relay_endpoint = Arc::clone(&relay_endpoint);
            let device_endpoint = Arc::clone(&device_endpoint);
            let device_id = mapping.device_id;
            tokio::spawn(async move {
                let _ = forward(
                    local,
                    relay_addr,
                    relay_endpoint,
                    device_endpoint,
                    device_id,
                    stream_id,
                    handshake_timeout,
                )
                .await;
            });
        }
    }
}

/// Fetch the enrolled device's inner TLS SPKI from the relay using the
/// authenticated bridge membership identity. A missing legacy record fails
/// closed with `DevicePinUnavailable`; the relay never accepts a caller pin.
pub async fn resolve_device_pin(
    relay_addr: SocketAddr,
    relay_endpoint: &Endpoint,
    device_id: DeviceId,
) -> Result<Vec<u8>, Error> {
    let exchange = async {
        let stream = TcpStream::connect(relay_addr).await?;
        let mut outer = relay_endpoint.connect_async(stream).await?;
        WireRequest::DeviceInnerSpki(device_id)
            .write_to_async(&mut outer)
            .await?;
        outer.flush().await?;
        let mut header = [0u8; 2];
        outer.read_exact(&mut header).await?;
        let length = usize::from(u16::from_be_bytes(header));
        if length == 0 || length > 4096 {
            return Err(Error::DevicePinUnavailable);
        }
        let mut pin = vec![0u8; length];
        outer.read_exact(&mut pin).await?;
        let _ = outer.close().await;
        Ok(pin)
    };
    timeout(Duration::from_secs(5), exchange)
        .await
        .map_err(|_| Error::Timeout)?
}

/// Notice a dead path to the relay on an otherwise idle stream, so that the
/// local ADB socket is closed instead of staying `device` indefinitely.
fn detect_dead_relay(stream: &TcpStream) -> Result<(), Errno> {
    sockopt::set_tcp_keepidle(stream, Duration::from_secs(30))?;
    sockopt::set_tcp_keepintvl(stream, Duration::from_secs(10))?;
    sockopt::set_tcp_keepcnt(stream, 3)?;
    sockopt::set_tcp_user_timeout(stream, 60_000)?;
    sockopt::set_socket_keepalive(stream, true)
}

async fn forward(
    mut local: TcpStream,
    relay_addr: SocketAddr,
    relay_endpoint: Arc<Endpoint>,
    device_endpoint: Arc<Endpoint>,
    device_id: DeviceId,
    stream_id: StreamId,
    handshake_timeout: Duration,
) -> Result<(), Error> {
    let mut inner = timeout(handshake_timeout, async {
        let stream = TcpStream::connect(relay_addr).await?;
        detect_dead_relay(&stream).map_err(io::Error::from)?;
        let mut outer = relay_endpoint.connect_async(stream).await?;
        RouteRequest::bridge(device_id, stream_id)
            .write_to_async(&mut outer)
            .await?;
        tokio::io::AsyncWriteExt::flush(&mut outer).await?;
        let inner = device_endpoint.connect_async(outer).await?;
        Ok::<_, Error>(inner)
    })
    .await
    .map_err(|_| Error::Timeout)??;
    let _ = tokio::io::copy_bidirectional(&mut local, &mut inner).await?;
    let _ = inner.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn relay_socket_detects_a_dead_path() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        detect_dead_relay(&stream).unwrap();
        assert!(sockopt::socket_keepalive(&stream).unwrap());
        assert_eq!(
            sockopt::tcp_keepidle(&stream).unwrap(),
            Duration::from_secs(30)
        );
        assert_eq!(sockopt::tcp_user_timeout(&stream).unwrap(), 60_000);
    }
}
