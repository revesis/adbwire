//! Outbound device-side runtime. No Android APIs, ADB parsing or enrollment.
//! The platform adapter must revalidate a local debugging endpoint for every
//! stream; the provider returns a fresh connected local socket.
use adbwire_route::{DeviceId, RouteRequest, StreamId, WireRequest};
use adbwire_transport::Endpoint;
use std::{
    io,
    net::{SocketAddr, TcpStream as StdTcpStream},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{oneshot, watch},
    time::timeout,
};

pub type LocalProvider = dyn Fn() -> Result<StdTcpStream, Error> + Send + Sync;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("device runtime I/O failed")]
    Io(#[from] io::Error),
    #[error("device membership transport failed")]
    Transport(#[from] adbwire_transport::Error),
    #[error("device route request failed")]
    Route(#[from] adbwire_route::Error),
    #[error("device handshake timed out")]
    Timeout,
    #[error("device control protocol failed")]
    Protocol,
    #[error("device stream identifier is invalid")]
    Stream,
    #[error("local ADB endpoint is unavailable")]
    Local,
}

pub struct DeviceRuntime {
    relay_addr: SocketAddr,
    device_id: DeviceId,
    membership_endpoint: Arc<Endpoint>,
    inner_endpoint: Arc<Endpoint>,
    local_provider: Arc<LocalProvider>,
    handshake_timeout: Duration,
}

impl DeviceRuntime {
    pub fn new(
        relay_addr: SocketAddr,
        device_id: DeviceId,
        membership_endpoint: Endpoint,
        inner_endpoint: Endpoint,
        adb_addr: SocketAddr,
    ) -> Self {
        let provider: Arc<LocalProvider> =
            Arc::new(move || StdTcpStream::connect(adb_addr).map_err(Error::Io));
        Self::new_with_provider(
            relay_addr,
            device_id,
            membership_endpoint,
            inner_endpoint,
            provider,
        )
    }

    /// The provider is called for every stream and must perform fresh local
    /// endpoint validation before returning a connected local socket.
    pub fn new_with_provider(
        relay_addr: SocketAddr,
        device_id: DeviceId,
        membership_endpoint: Endpoint,
        inner_endpoint: Endpoint,
        local_provider: Arc<LocalProvider>,
    ) -> Self {
        Self {
            relay_addr,
            device_id,
            membership_endpoint: Arc::new(membership_endpoint),
            inner_endpoint: Arc::new(inner_endpoint),
            local_provider,
            handshake_timeout: Duration::from_secs(5),
        }
    }

    pub fn with_handshake_timeout(mut self, handshake_timeout: Duration) -> Self {
        self.handshake_timeout = handshake_timeout;
        self
    }

    pub async fn run(self) -> Result<(), Error> {
        self.run_with_ready(None).await
    }

    pub async fn run_with_ready(self, ready: Option<oneshot::Sender<()>>) -> Result<(), Error> {
        let (_shutdown, shutdown_rx) = watch::channel(false);
        self.run_cancellable(ready, shutdown_rx).await
    }

    pub async fn run_cancellable(
        self,
        ready: Option<oneshot::Sender<()>>,
        mut shutdown: watch::Receiver<bool>,
    ) -> Result<(), Error> {
        let Self {
            relay_addr,
            device_id,
            membership_endpoint,
            inner_endpoint,
            local_provider,
            handshake_timeout,
        } = self;
        let stream = TcpStream::connect(relay_addr).await?;
        let mut control = timeout(handshake_timeout, async {
            let mut outer = membership_endpoint.connect_async(stream).await?;
            WireRequest::Control(device_id)
                .write_to_async(&mut outer)
                .await?;
            outer.flush().await?;
            Ok::<_, Error>(outer)
        })
        .await
        .map_err(|_| Error::Timeout)??;
        let mut ack = [0u8; 8];
        timeout(handshake_timeout, control.read_exact(&mut ack))
            .await
            .map_err(|_| Error::Timeout)??;
        if u64::from_be_bytes(ack) != 0 {
            return Err(Error::Protocol);
        }
        if let Some(ready) = ready {
            let _ = ready.send(());
        }
        loop {
            let mut message = [0u8; 8];
            tokio::select! {
                result = control.read_exact(&mut message) => {
                    result?;
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return Ok(());
                    }
                    continue;
                }
            }
            let stream_id =
                StreamId::new(u64::from_be_bytes(message)).map_err(|_| Error::Stream)?;
            let membership_endpoint = Arc::clone(&membership_endpoint);
            let inner_endpoint = Arc::clone(&inner_endpoint);
            let local_provider = Arc::clone(&local_provider);
            tokio::spawn(async move {
                let _ = forward_stream(
                    relay_addr,
                    device_id,
                    membership_endpoint,
                    inner_endpoint,
                    local_provider,
                    stream_id,
                    handshake_timeout,
                )
                .await;
            });
        }
    }
}

async fn forward_stream(
    relay_addr: SocketAddr,
    device_id: DeviceId,
    membership_endpoint: Arc<Endpoint>,
    inner_endpoint: Arc<Endpoint>,
    local_provider: Arc<LocalProvider>,
    stream_id: StreamId,
    handshake_timeout: Duration,
) -> Result<(), Error> {
    let mut inner = timeout(handshake_timeout, async {
        let stream = TcpStream::connect(relay_addr).await?;
        let mut outer = membership_endpoint.connect_async(stream).await?;
        RouteRequest::device(device_id, stream_id)
            .write_to_async(&mut outer)
            .await?;
        outer.flush().await?;
        let inner = inner_endpoint.accept_async(outer).await?;
        Ok::<_, Error>(inner)
    })
    .await
    .map_err(|_| Error::Timeout)??;
    let adb = tokio::task::spawn_blocking(move || (local_provider)())
        .await
        .map_err(|_| Error::Local)??;
    adb.set_nonblocking(true).map_err(Error::Io)?;
    let mut adb = TcpStream::from_std(adb).map_err(Error::Io)?;
    let _ = tokio::io::copy_bidirectional(&mut adb, &mut inner).await?;
    let _ = inner.close().await;
    Ok(())
}
