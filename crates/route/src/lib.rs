//! Local opaque stream routing over caller-supplied byte streams.
//! No listener, relay membership authentication, enrollment or ADB parsing.
use std::{
    collections::HashSet,
    io::{self, Read, Write},
    num::NonZeroUsize,
    sync::{Arc, Mutex},
    thread,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const VERSION: u8 = 1;
const HEADER_LEN: usize = 42;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("route request I/O failed")]
    Io(#[from] io::Error),
    #[error("invalid route request")]
    InvalidRequest,
    #[error("unsupported route request version")]
    Version,
    #[error("invalid device or stream identifier")]
    Identifier,
    #[error("route request has the wrong peer role")]
    Role,
    #[error("bridge and device route requests do not match")]
    Mismatch,
    #[error("route is already active")]
    Duplicate,
    #[error("route limit reached")]
    Limit,
    #[error("route state is unavailable")]
    State,
    #[error("invalid or duplicate relay member")]
    Member,
    #[error("peer is not a registered relay member")]
    NotMember,
    #[error("relay member is not allowed to make this route request")]
    Forbidden,
    #[error("device control channel is unavailable")]
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct DeviceId([u8; 32]);

impl DeviceId {
    pub fn from_bytes(bytes: [u8; 32]) -> Result<Self, Error> {
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(Error::Identifier);
        }
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct StreamId(u64);

impl StreamId {
    pub fn new(value: u64) -> Result<Self, Error> {
        if value == 0 {
            return Err(Error::Identifier);
        }
        Ok(Self(value))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PeerKind {
    Bridge,
    Device,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RouteRequest {
    pub kind: PeerKind,
    pub device: DeviceId,
    pub stream: StreamId,
}

impl RouteRequest {
    pub fn bridge(device: DeviceId, stream: StreamId) -> Self {
        Self {
            kind: PeerKind::Bridge,
            device,
            stream,
        }
    }

    pub fn device(device: DeviceId, stream: StreamId) -> Self {
        Self {
            kind: PeerKind::Device,
            device,
            stream,
        }
    }

    fn encode(&self) -> [u8; HEADER_LEN] {
        let mut bytes = [0u8; HEADER_LEN];
        bytes[0] = VERSION;
        bytes[1] = match self.kind {
            PeerKind::Bridge => 1,
            PeerKind::Device => 2,
        };
        bytes[2..34].copy_from_slice(self.device.as_bytes());
        bytes[34..42].copy_from_slice(&self.stream.get().to_be_bytes());
        bytes
    }

    pub fn write_to<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        writer.write_all(&self.encode())
    }

    pub fn read_from<R: Read>(reader: &mut R) -> Result<Self, Error> {
        let mut bytes = [0u8; HEADER_LEN];
        reader.read_exact(&mut bytes)?;
        Self::decode(bytes)
    }

    pub async fn write_to_async<W: AsyncWrite + Unpin>(&self, writer: &mut W) -> io::Result<()> {
        writer.write_all(&self.encode()).await
    }

    pub async fn read_from_async<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Self, Error> {
        let mut bytes = [0u8; HEADER_LEN];
        reader.read_exact(&mut bytes).await?;
        Self::decode(bytes)
    }

    fn decode(bytes: [u8; HEADER_LEN]) -> Result<Self, Error> {
        if bytes[0] != VERSION {
            return Err(Error::Version);
        }
        let kind = match bytes[1] {
            1 => PeerKind::Bridge,
            2 => PeerKind::Device,
            _ => return Err(Error::InvalidRequest),
        };
        let mut device = [0u8; 32];
        device.copy_from_slice(&bytes[2..34]);
        let device = DeviceId::from_bytes(device)?;
        let stream = StreamId::new(u64::from_be_bytes(bytes[34..42].try_into().unwrap()))?;
        Ok(Self {
            kind,
            device,
            stream,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WireRequest {
    Route(RouteRequest),
    Control(DeviceId),
    DeviceInnerSpki(DeviceId),
}

const CONTROL_KIND: u8 = 3;
const DEVICE_INNER_SPKI_KIND: u8 = 4;
/// Device-to-relay control-channel keepalive byte. It carries no payload.
pub const CONTROL_HEARTBEAT: u8 = 0;

impl WireRequest {
    pub fn write_to<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        match self {
            Self::Route(request) => request.write_to(writer),
            Self::Control(device) => {
                let mut bytes = [0u8; HEADER_LEN];
                bytes[0] = VERSION;
                bytes[1] = CONTROL_KIND;
                bytes[2..34].copy_from_slice(device.as_bytes());
                writer.write_all(&bytes)
            }
            Self::DeviceInnerSpki(device) => {
                let mut bytes = [0u8; HEADER_LEN];
                bytes[0] = VERSION;
                bytes[1] = DEVICE_INNER_SPKI_KIND;
                bytes[2..34].copy_from_slice(device.as_bytes());
                writer.write_all(&bytes)
            }
        }
    }

    pub async fn write_to_async<W: AsyncWrite + Unpin>(&self, writer: &mut W) -> io::Result<()> {
        let mut bytes = Vec::with_capacity(HEADER_LEN);
        self.write_to(&mut bytes)?;
        writer.write_all(&bytes).await
    }

    pub fn read_from<R: Read>(reader: &mut R) -> Result<Self, Error> {
        let mut bytes = [0u8; HEADER_LEN];
        reader.read_exact(&mut bytes)?;
        Self::decode(bytes)
    }

    pub async fn read_from_async<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Self, Error> {
        let mut bytes = [0u8; HEADER_LEN];
        reader.read_exact(&mut bytes).await?;
        Self::decode(bytes)
    }

    fn decode(bytes: [u8; HEADER_LEN]) -> Result<Self, Error> {
        if bytes[0] != VERSION {
            return Err(Error::Version);
        }
        if bytes[1] == CONTROL_KIND || bytes[1] == DEVICE_INNER_SPKI_KIND {
            if bytes[34..42].iter().any(|byte| *byte != 0) {
                return Err(Error::InvalidRequest);
            }
            let mut device = [0u8; 32];
            device.copy_from_slice(&bytes[2..34]);
            let device = DeviceId::from_bytes(device)?;
            return Ok(if bytes[1] == CONTROL_KIND {
                Self::Control(device)
            } else {
                Self::DeviceInnerSpki(device)
            });
        }
        Ok(Self::Route(RouteRequest::decode(bytes)?))
    }
}

pub trait WriteHalf: Write + Send {
    fn shutdown_write(&mut self) -> io::Result<()>;
}

/// Splits a bidirectional stream into reader and writer handles. Production
/// relay ingress must authenticate its membership leg before passing it here.
pub trait Duplex: Send + 'static {
    type Reader: Read + Send + 'static;
    type Writer: WriteHalf + 'static;

    fn split(self) -> io::Result<(Self::Reader, Self::Writer)>;
}

#[cfg(unix)]
impl Duplex for std::os::unix::net::UnixStream {
    type Reader = Self;
    type Writer = Self;

    fn split(self) -> io::Result<(Self, Self)> {
        let reader = self.try_clone()?;
        Ok((reader, self))
    }
}

#[cfg(unix)]
impl WriteHalf for std::os::unix::net::UnixStream {
    fn shutdown_write(&mut self) -> io::Result<()> {
        self.shutdown(std::net::Shutdown::Write)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MemberKind {
    Bridge,
    Device(DeviceId),
}

#[derive(Clone, Default)]
pub struct Membership {
    entries: Vec<(Vec<u8>, MemberKind)>,
}

impl Membership {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_bridge(&mut self, peer_spki: Vec<u8>) -> Result<(), Error> {
        self.add(peer_spki, MemberKind::Bridge)
    }

    pub fn add_device(&mut self, peer_spki: Vec<u8>, device: DeviceId) -> Result<(), Error> {
        if self
            .entries
            .iter()
            .any(|(_, kind)| *kind == MemberKind::Device(device))
        {
            return Err(Error::Member);
        }
        self.add(peer_spki, MemberKind::Device(device))
    }

    fn add(&mut self, peer_spki: Vec<u8>, kind: MemberKind) -> Result<(), Error> {
        if peer_spki.is_empty()
            || self
                .entries
                .iter()
                .any(|(pin, _)| pin.as_slice() == peer_spki.as_slice())
        {
            return Err(Error::Member);
        }
        self.entries.push((peer_spki, kind));
        Ok(())
    }

    pub fn peer_spkis(&self) -> Vec<Vec<u8>> {
        self.entries.iter().map(|(pin, _)| pin.clone()).collect()
    }

    pub fn admit_control(&self, peer_spki: &[u8], device: DeviceId) -> Result<(), Error> {
        let (_, kind) = self
            .entries
            .iter()
            .find(|(pin, _)| pin.as_slice() == peer_spki)
            .ok_or(Error::NotMember)?;
        match kind {
            MemberKind::Device(id) if *id == device => Ok(()),
            _ => Err(Error::Forbidden),
        }
    }

    pub fn admit_bridge(&self, peer_spki: &[u8]) -> Result<(), Error> {
        let (_, kind) = self
            .entries
            .iter()
            .find(|(pin, _)| pin.as_slice() == peer_spki)
            .ok_or(Error::NotMember)?;
        match kind {
            MemberKind::Bridge => Ok(()),
            MemberKind::Device(_) => Err(Error::Forbidden),
        }
    }

    /// Check a route request against the authenticated member identity. The
    /// caller must pass only the pin returned by a verified transport handshake.
    pub fn admit(&self, peer_spki: &[u8], request: RouteRequest) -> Result<(), Error> {
        let (_, kind) = self
            .entries
            .iter()
            .find(|(pin, _)| pin.as_slice() == peer_spki)
            .ok_or(Error::NotMember)?;
        match (*kind, request.kind) {
            (MemberKind::Bridge, PeerKind::Bridge) => Ok(()),
            (MemberKind::Device(device), PeerKind::Device) if device == request.device => Ok(()),
            _ => Err(Error::Forbidden),
        }
    }
}

pub struct Router {
    max_routes: NonZeroUsize,
    active: Arc<Mutex<HashSet<(DeviceId, StreamId)>>>,
}

impl Router {
    pub fn new(max_routes: NonZeroUsize) -> Self {
        Self {
            max_routes,
            active: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn active_routes(&self) -> usize {
        self.active.lock().map_or(0, |active| active.len())
    }

    pub fn reserve(&self, device: DeviceId, stream: StreamId) -> Result<RouteLease, Error> {
        let key = (device, stream);
        let mut active = self.active.lock().map_err(|_| Error::State)?;
        if active.contains(&key) {
            return Err(Error::Duplicate);
        }
        if active.len() >= self.max_routes.get() {
            return Err(Error::Limit);
        }
        active.insert(key);
        Ok(RouteLease {
            active: self.active.clone(),
            key,
        })
    }

    /// Validate both route requests, reserve one bounded route and copy bytes
    /// opaquely until both directions close. The route key is released on exit.
    pub fn pair<B: Duplex, D: Duplex>(&self, bridge: B, device: D) -> Result<(), Error> {
        let (mut bridge_reader, mut bridge_writer) = bridge.split()?;
        let (mut device_reader, mut device_writer) = device.split()?;
        let bridge_request = RouteRequest::read_from(&mut bridge_reader)?;
        let device_request = RouteRequest::read_from(&mut device_reader)?;
        if bridge_request.kind != PeerKind::Bridge || device_request.kind != PeerKind::Device {
            return Err(Error::Role);
        }
        if bridge_request.device != device_request.device
            || bridge_request.stream != device_request.stream
        {
            return Err(Error::Mismatch);
        }
        let _lease = self.reserve(bridge_request.device, bridge_request.stream)?;
        let bridge_to_device = thread::spawn(move || pump(&mut bridge_reader, &mut device_writer));
        let device_to_bridge = thread::spawn(move || pump(&mut device_reader, &mut bridge_writer));
        bridge_to_device.join().map_err(|_| Error::State)??;
        device_to_bridge.join().map_err(|_| Error::State)??;
        Ok(())
    }
}

pub struct RouteLease {
    active: Arc<Mutex<HashSet<(DeviceId, StreamId)>>>,
    key: (DeviceId, StreamId),
}

impl Drop for RouteLease {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.key);
        }
    }
}

fn peer_disconnected(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::NotConnected
    )
}

fn pump<R: Read, W: WriteHalf>(reader: &mut R, writer: &mut W) -> Result<(), Error> {
    let mut buffer = [0u8; 8192];
    let result = loop {
        match reader.read(&mut buffer) {
            Ok(0) => break Ok(()),
            Ok(read) => {
                if let Err(error) = writer.write_all(&buffer[..read]) {
                    break if peer_disconnected(&error) {
                        Ok(())
                    } else {
                        Err(Error::Io(error))
                    };
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if peer_disconnected(&error) => break Ok(()),
            Err(error) => break Err(Error::Io(error)),
        }
    };
    let _ = writer.shutdown_write();
    result
}
