//! Loopback-only relay ingress for host testing.
//! No public listener, enrollment transport, certificate issuance or Android integration.
use adbwire_registry::Registry;
use adbwire_route::{
    CONTROL_HEARTBEAT, DeviceId, Error as RouteError, Membership, PeerKind, RouteLease, Router,
    StreamId, WireRequest,
};
use adbwire_transport::{AsyncChannel, Endpoint};
use std::{
    collections::HashMap,
    io,
    net::SocketAddr,
    num::NonZeroUsize,
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf},
    net::{TcpListener, TcpStream},
    sync::{mpsc, watch},
    time::MissedTickBehavior,
};

type RouteKey = (DeviceId, StreamId);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("relay ingress must bind a loopback address")]
    NonLoopback,
    #[error("relay I/O failed")]
    Io(#[from] io::Error),
    #[error("relay member authentication failed")]
    Transport(#[from] adbwire_transport::Error),
    #[error("relay route request failed")]
    Route(#[from] RouteError),
    #[error("relay registry failed")]
    Registry(#[from] adbwire_registry::Error),
    #[error("relay state is unavailable")]
    State,
}

struct PendingLeg {
    kind: PeerKind,
    peer_spki: Vec<u8>,
    created: Instant,
    reader: ReadHalf<AsyncChannel<TcpStream>>,
    writer: WriteHalf<AsyncChannel<TcpStream>>,
}

struct ActiveRoute {
    bridge_pin: Vec<u8>,
    device_pin: Vec<u8>,
    /// Last time bytes arrived on the device leg of this route.
    device_active: Arc<StdMutex<Instant>>,
    shutdown: watch::Sender<bool>,
}

struct ControlEntry {
    id: u64,
    peer_spki: Vec<u8>,
    sender: mpsc::Sender<(StreamId, Vec<u8>)>,
}

#[derive(Default)]
struct State {
    pending: HashMap<RouteKey, PendingLeg>,
    active: HashMap<RouteKey, ActiveRoute>,
    controls: HashMap<DeviceId, ControlEntry>,
    next_control: u64,
    /// Last control registration or heartbeat, kept across reconnects.
    device_seen: HashMap<DeviceId, Instant>,
}

impl State {
    /// Close routes whose device has been silent on both the control channel
    /// and the route itself. A proxy in front of the relay can keep a vanished
    /// device's TCP connection open, so socket state alone is not evidence.
    fn close_silent_routes(&mut self, limit: Duration) {
        let Self {
            active,
            device_seen,
            ..
        } = self;
        active.retain(|(device, _), route| {
            let route_alive = route
                .device_active
                .lock()
                .is_ok_and(|active| active.elapsed() <= limit);
            let alive = route_alive
                || device_seen
                    .get(device)
                    .is_some_and(|seen| seen.elapsed() <= limit);
            if !alive {
                let _ = route.shutdown.send(true);
            }
            alive
        });
    }
}

pub struct Relay {
    listener: TcpListener,
    endpoint: Arc<Endpoint>,
    registry: Arc<StdMutex<Registry>>,
    router: Arc<Router>,
    state: Arc<StdMutex<State>>,
    max_routes: usize,
    heartbeat_timeout: Duration,
}

impl Relay {
    pub async fn bind(
        bind: SocketAddr,
        endpoint: Endpoint,
        registry: Arc<StdMutex<Registry>>,
        max_routes: NonZeroUsize,
    ) -> Result<Self, Error> {
        ensure_loopback(bind)?;
        Self::bind_inner(bind, endpoint, registry, max_routes).await
    }

    /// Explicit opt-in for a manually configured reachable/relay address.
    /// Callers must supply their own listener/firewall exposure decision.
    pub async fn bind_public(
        bind: SocketAddr,
        endpoint: Endpoint,
        registry: Arc<StdMutex<Registry>>,
        max_routes: NonZeroUsize,
    ) -> Result<Self, Error> {
        Self::bind_inner(bind, endpoint, registry, max_routes).await
    }

    async fn bind_inner(
        bind: SocketAddr,
        endpoint: Endpoint,
        registry: Arc<StdMutex<Registry>>,
        max_routes: NonZeroUsize,
    ) -> Result<Self, Error> {
        let listener = TcpListener::bind(bind).await?;
        Ok(Self {
            listener,
            endpoint: Arc::new(endpoint),
            registry,
            router: Arc::new(Router::new(max_routes)),
            state: Arc::new(StdMutex::new(State::default())),
            max_routes: max_routes.get(),
            heartbeat_timeout: Duration::from_secs(90),
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub fn with_heartbeat_timeout(mut self, timeout: Duration) -> Self {
        self.heartbeat_timeout = timeout.max(Duration::from_millis(1));
        self
    }

    pub async fn serve(self) -> Result<(), Error> {
        let Self {
            listener,
            endpoint,
            registry,
            router,
            state,
            max_routes,
            heartbeat_timeout,
        } = self;
        let mut ticker = tokio::time::interval(Duration::from_millis(50));
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut last_revision = {
            let registry = registry.lock().map_err(|_| Error::State)?;
            registry.revision()?
        };
        loop {
            tokio::select! {
                incoming = listener.accept() => {
                    let (stream, _) = incoming?;
                    let endpoint = Arc::clone(&endpoint);
                    let registry = Arc::clone(&registry);
                    let router = Arc::clone(&router);
                    let state = Arc::clone(&state);
                    tokio::spawn(async move {
                        let _ = handle_leg(
                            stream,
                            endpoint,
                            registry,
                            router,
                            state,
                            max_routes,
                            heartbeat_timeout,
                        )
                        .await;
                    });
                }
                _ = ticker.tick() => {
                    {
                        let mut state = state.lock().map_err(|_| Error::State)?;
                        let cutoff = Instant::now() - Duration::from_secs(60);
                        state.pending.retain(|_, leg| leg.created > cutoff);
                        state.close_silent_routes(heartbeat_timeout);
                    }
                    let (revision, membership) = {
                        let registry = registry.lock().map_err(|_| Error::State)?;
                        (registry.revision()?, registry.membership()?)
                    };
                    if revision != last_revision {
                        last_revision = revision;
                        let allowed = membership.peer_spkis();
                        let mut state = state.lock().map_err(|_| Error::State)?;
                        state.pending.retain(|_, leg| {
                            allowed
                                .iter()
                                .any(|pin| pin.as_slice() == leg.peer_spki.as_slice())
                        });
                        state.controls.retain(|_, control| {
                            allowed
                                .iter()
                                .any(|pin| pin.as_slice() == control.peer_spki.as_slice())
                        });
                        let revoked: Vec<RouteKey> = state
                            .active
                            .iter()
                            .filter_map(|(key, route)| {
                                let bridge_ok = allowed
                                    .iter()
                                    .any(|pin| pin.as_slice() == route.bridge_pin.as_slice());
                                let device_ok = allowed
                                    .iter()
                                    .any(|pin| pin.as_slice() == route.device_pin.as_slice());
                                (!bridge_ok || !device_ok).then_some(*key)
                            })
                            .collect();
                        for key in revoked {
                            if let Some(route) = state.active.remove(&key) {
                                let _ = route.shutdown.send(true);
                            }
                        }
                    }
                }
            }
        }
    }
}

async fn handle_leg(
    stream: TcpStream,
    endpoint: Arc<Endpoint>,
    registry: Arc<StdMutex<Registry>>,
    router: Arc<Router>,
    state: Arc<StdMutex<State>>,
    max_routes: usize,
    heartbeat_timeout: Duration,
) -> Result<(), Error> {
    let membership: Membership = {
        let registry = registry.lock().map_err(|_| Error::State)?;
        registry.membership()?
    };
    let peer_pins = membership.peer_spkis();
    let mut channel = endpoint.accept_async_with_peers(stream, &peer_pins).await?;
    let peer_spki = channel.peer_spki().to_vec();
    let message = WireRequest::read_from_async(&mut channel).await?;
    let request = match message {
        WireRequest::Control(device) => {
            membership.admit_control(&peer_spki, device)?;
            let (sender, mut receiver) = mpsc::channel::<(StreamId, Vec<u8>)>(64);
            let control_id = {
                let mut state = state.lock().map_err(|_| Error::State)?;
                if state.controls.contains_key(&device) {
                    return Err(RouteError::Duplicate.into());
                }
                state.next_control = state.next_control.wrapping_add(1).max(1);
                let id = state.next_control;
                state.device_seen.insert(device, Instant::now());
                state.controls.insert(
                    device,
                    ControlEntry {
                        id,
                        peer_spki: peer_spki.clone(),
                        sender,
                    },
                );
                for ((pending_device, stream), leg) in &state.pending {
                    if *pending_device == device
                        && leg.kind == PeerKind::Bridge
                        && let Some(control) = state.controls.get(&device)
                    {
                        let _ = control.sender.try_send((*stream, leg.peer_spki.clone()));
                    }
                }
                id
            };
            channel.write_all(&[0u8; 10]).await?;
            channel.flush().await?;
            let state = Arc::clone(&state);
            tokio::spawn(async move {
                let _guard = ControlGuard {
                    state: Arc::clone(&state),
                    device,
                    id: control_id,
                };
                let mut channel = channel;
                let mut heartbeat = [0u8; 1];
                let mut last_heartbeat = Instant::now();
                let poll = (heartbeat_timeout / 4)
                    .max(Duration::from_millis(10))
                    .min(Duration::from_secs(5));
                let mut heartbeat_timer = tokio::time::interval(poll);
                heartbeat_timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
                loop {
                    tokio::select! {
                        message = receiver.recv() => match message {
                            Some((stream, pin)) => {
                                let Ok(pin_len) = u16::try_from(pin.len()) else {
                                    break;
                                };
                                let mut header = [0u8; 10];
                                header[..8].copy_from_slice(&stream.get().to_be_bytes());
                                header[8..].copy_from_slice(&pin_len.to_be_bytes());
                                if channel.write_all(&header).await.is_err()
                                    || channel.write_all(&pin).await.is_err()
                                {
                                    break;
                                }
                                if channel.flush().await.is_err() {
                                    break;
                                }
                            }
                            None => break,
                        },
                        result = channel.read(&mut heartbeat) => match result {
                            Ok(0) | Err(_) => break,
                            Ok(_) if heartbeat[0] == CONTROL_HEARTBEAT => {
                                last_heartbeat = Instant::now();
                                let Ok(mut state) = state.lock() else {
                                    break;
                                };
                                state.device_seen.insert(device, last_heartbeat);
                            }
                            Ok(_) => break,
                        },
                        _ = heartbeat_timer.tick() => {
                            if last_heartbeat.elapsed() > heartbeat_timeout {
                                break;
                            }
                        },
                    }
                }
            });
            return Ok(());
        }
        WireRequest::DeviceInnerSpki(device) => {
            membership.admit_bridge(&peer_spki)?;
            let inner = {
                let registry = registry.lock().map_err(|_| Error::State)?;
                registry.device_inner_spki(device)?
            };
            let bytes = inner.unwrap_or_default();
            let len = u16::try_from(bytes.len()).map_err(|_| Error::State)?;
            channel.write_all(&len.to_be_bytes()).await?;
            if !bytes.is_empty() {
                channel.write_all(&bytes).await?;
            }
            channel.flush().await?;
            let _ = channel.close().await;
            return Ok(());
        }
        WireRequest::Route(request) => {
            membership.admit(&peer_spki, request)?;
            request
        }
    };
    let (reader, writer) = tokio::io::split(channel);
    let key = (request.device, request.stream);
    let existing = {
        let mut state = state.lock().map_err(|_| Error::State)?;
        if let Some(existing) = state.pending.remove(&key) {
            if existing.kind == request.kind {
                state.pending.insert(key, existing);
                return Err(RouteError::Duplicate.into());
            }
            existing
        } else {
            if state.pending.len() + state.active.len() >= max_routes {
                return Err(RouteError::Limit.into());
            }
            if request.kind == PeerKind::Bridge
                && let Some(control) = state.controls.get(&request.device)
                && control
                    .sender
                    .try_send((request.stream, peer_spki.clone()))
                    .is_err()
            {
                return Err(RouteError::Unavailable.into());
            }
            state.pending.insert(
                key,
                PendingLeg {
                    kind: request.kind,
                    peer_spki,
                    created: Instant::now(),
                    reader,
                    writer,
                },
            );
            return Ok(());
        }
    };
    let lease: RouteLease = router.reserve(request.device, request.stream)?;
    let (bridge_reader, bridge_writer, device_reader, device_writer, bridge_pin, device_pin) =
        match (existing.kind, request.kind) {
            (PeerKind::Bridge, PeerKind::Device) => (
                existing.reader,
                existing.writer,
                reader,
                writer,
                existing.peer_spki,
                peer_spki,
            ),
            (PeerKind::Device, PeerKind::Bridge) => (
                reader,
                writer,
                existing.reader,
                existing.writer,
                peer_spki,
                existing.peer_spki,
            ),
            _ => return Err(RouteError::Role.into()),
        };
    let (shutdown, mut shutdown_rx) = watch::channel(false);
    let device_active = Arc::new(StdMutex::new(Instant::now()));
    {
        let mut state = state.lock().map_err(|_| Error::State)?;
        state.active.insert(
            key,
            ActiveRoute {
                bridge_pin,
                device_pin,
                device_active: Arc::clone(&device_active),
                shutdown,
            },
        );
    }
    tokio::spawn(async move {
        let _guard = ActiveGuard {
            state,
            key,
            _lease: lease,
        };
        let forward = async {
            tokio::join!(
                copy(bridge_reader, device_writer, None),
                copy(device_reader, bridge_writer, Some(&device_active)),
            );
        };
        tokio::select! {
            _ = forward => {}
            _ = async {
                let _ = shutdown_rx.wait_for(|closed| *closed).await;
            } => {}
        }
    });
    Ok(())
}

struct ActiveGuard {
    state: Arc<StdMutex<State>>,
    key: RouteKey,
    _lease: RouteLease,
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.active.remove(&self.key);
        }
    }
}

struct ControlGuard {
    state: Arc<StdMutex<State>>,
    device: DeviceId,
    id: u64,
}

impl Drop for ControlGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock()
            && state
                .controls
                .get(&self.device)
                .is_some_and(|entry| entry.id == self.id)
        {
            state.controls.remove(&self.device);
        }
    }
}

async fn copy<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    mut reader: R,
    mut writer: W,
    activity: Option<&StdMutex<Instant>>,
) {
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => {
                if let Some(Ok(mut active)) = activity.map(StdMutex::lock) {
                    *active = Instant::now();
                }
                if writer.write_all(&buffer[..read]).await.is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = writer.shutdown().await;
}

fn ensure_loopback(bind: SocketAddr) -> Result<(), Error> {
    if bind.ip().is_loopback() {
        Ok(())
    } else {
        Err(Error::NonLoopback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ingress_accepts_loopback_only() {
        assert!(ensure_loopback("127.0.0.1:443".parse().unwrap()).is_ok());
        assert!(ensure_loopback("[::1]:443".parse().unwrap()).is_ok());
        assert!(matches!(
            ensure_loopback("0.0.0.0:443".parse().unwrap()),
            Err(Error::NonLoopback)
        ));
        assert!(matches!(
            ensure_loopback("192.0.2.1:443".parse().unwrap()),
            Err(Error::NonLoopback)
        ));
    }
}
