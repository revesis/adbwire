//! Loopback-only relay ingress for host testing.
//! No public listener, enrollment, persistence or Android integration.
use adbwire_route::{
    DeviceId, Error as RouteError, Membership, PeerKind, RouteLease, RouteRequest, Router, StreamId,
};
use adbwire_transport::{AsyncChannel, Endpoint};
use std::{collections::HashMap, io, net::SocketAddr, num::NonZeroUsize, sync::Arc};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf},
    net::{TcpListener, TcpStream},
    sync::Mutex,
};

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
}

struct PendingLeg {
    kind: PeerKind,
    reader: ReadHalf<AsyncChannel<TcpStream>>,
    writer: WriteHalf<AsyncChannel<TcpStream>>,
}

pub struct Relay {
    listener: TcpListener,
    endpoint: Arc<Endpoint>,
    membership: Arc<Membership>,
    router: Arc<Router>,
    pending: Arc<Mutex<HashMap<(DeviceId, StreamId), PendingLeg>>>,
    max_routes: usize,
}

impl Relay {
    pub async fn bind(
        bind: SocketAddr,
        endpoint: Endpoint,
        membership: Membership,
        max_routes: NonZeroUsize,
    ) -> Result<Self, Error> {
        ensure_loopback(bind)?;
        let listener = TcpListener::bind(bind).await?;
        Ok(Self {
            listener,
            endpoint: Arc::new(endpoint),
            membership: Arc::new(membership),
            router: Arc::new(Router::new(max_routes)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            max_routes: max_routes.get(),
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub async fn serve(self) -> Result<(), Error> {
        let Self {
            listener,
            endpoint,
            membership,
            router,
            pending,
            max_routes,
        } = self;
        loop {
            let (stream, _) = listener.accept().await?;
            let endpoint = Arc::clone(&endpoint);
            let membership = Arc::clone(&membership);
            let router = Arc::clone(&router);
            let pending = Arc::clone(&pending);
            tokio::spawn(async move {
                let _ = handle_leg(stream, endpoint, membership, router, pending, max_routes).await;
            });
        }
    }
}

async fn handle_leg(
    stream: TcpStream,
    endpoint: Arc<Endpoint>,
    membership: Arc<Membership>,
    router: Arc<Router>,
    pending: Arc<Mutex<HashMap<(DeviceId, StreamId), PendingLeg>>>,
    max_routes: usize,
) -> Result<(), Error> {
    let mut channel = endpoint.accept_async(stream).await?;
    let peer_spki = channel.peer_spki().to_vec();
    let request = RouteRequest::read_from_async(&mut channel).await?;
    membership.admit(&peer_spki, request)?;
    let (reader, writer) = tokio::io::split(channel);
    let key = (request.device, request.stream);
    let existing = {
        let mut pending = pending.lock().await;
        if let Some(existing) = pending.remove(&key) {
            if existing.kind == request.kind {
                pending.insert(key, existing);
                return Err(RouteError::Duplicate.into());
            }
            existing
        } else {
            if pending.len() + router.active_routes() >= max_routes {
                return Err(RouteError::Limit.into());
            }
            pending.insert(
                key,
                PendingLeg {
                    kind: request.kind,
                    reader,
                    writer,
                },
            );
            return Ok(());
        }
    };
    let lease: RouteLease = router.reserve(request.device, request.stream)?;
    let (bridge_reader, bridge_writer, device_reader, device_writer) =
        match (existing.kind, request.kind) {
            (PeerKind::Bridge, PeerKind::Device) => {
                (existing.reader, existing.writer, reader, writer)
            }
            (PeerKind::Device, PeerKind::Bridge) => {
                (reader, writer, existing.reader, existing.writer)
            }
            _ => return Err(RouteError::Role.into()),
        };
    tokio::spawn(async move {
        let _lease = lease;
        tokio::join!(
            copy(bridge_reader, device_writer),
            copy(device_reader, bridge_writer),
        );
    });
    Ok(())
}

async fn copy<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(mut reader: R, mut writer: W) {
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => {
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
