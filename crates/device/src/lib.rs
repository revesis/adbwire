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
pub type RelayConnector = dyn Fn() -> Result<StdTcpStream, Error> + Send + Sync;
pub type HostAuthorizer = dyn Fn(&[u8]) -> bool + Send + Sync;
pub type StreamErrorHandler = dyn Fn(&Error) + Send + Sync;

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
    #[error("relay connection is unavailable")]
    Relay,
    #[error("host was not approved")]
    Denied,
}

pub struct DeviceRuntime {
    relay_addr: SocketAddr,
    device_id: DeviceId,
    membership_endpoint: Arc<Endpoint>,
    inner_endpoint: Arc<Endpoint>,
    local_provider: Arc<LocalProvider>,
    relay_provider: Option<Arc<RelayConnector>>,
    authorizer: Arc<HostAuthorizer>,
    stream_error: Option<Arc<StreamErrorHandler>>,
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
            relay_provider: None,
            authorizer: Arc::new(|_| false),
            stream_error: None,
            handshake_timeout: Duration::from_secs(5),
        }
    }

    /// Use a platform connector for every outbound relay connection. Returning
    /// an error fails the connection without falling back to the default network.
    pub fn with_relay_provider(mut self, provider: Arc<RelayConnector>) -> Self {
        self.relay_provider = Some(provider);
        self
    }

    pub fn with_authorizer(mut self, authorizer: Arc<HostAuthorizer>) -> Self {
        self.authorizer = authorizer;
        self
    }

    pub fn with_stream_error(mut self, handler: Arc<StreamErrorHandler>) -> Self {
        self.stream_error = Some(handler);
        self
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
            relay_provider,
            authorizer,
            stream_error,
            handshake_timeout,
        } = self;
        let mut control = timeout(handshake_timeout, async {
            let stream = connect_relay(relay_addr, relay_provider.clone()).await?;
            let mut outer = membership_endpoint.connect_async(stream).await?;
            WireRequest::Control(device_id)
                .write_to_async(&mut outer)
                .await?;
            outer.flush().await?;
            Ok::<_, Error>(outer)
        })
        .await
        .map_err(|_| Error::Timeout)??;
        let mut ack = [0u8; 10];
        timeout(handshake_timeout, control.read_exact(&mut ack))
            .await
            .map_err(|_| Error::Timeout)??;
        if u64::from_be_bytes(ack[..8].try_into().unwrap()) != 0 || ack[8..] != [0, 0] {
            return Err(Error::Protocol);
        }
        if let Some(ready) = ready {
            let _ = ready.send(());
        }
        loop {
            let mut header = [0u8; 10];
            tokio::select! {
                result = control.read_exact(&mut header) => {
                    result?;
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        return Ok(());
                    }
                    continue;
                }
            }
            let stream_id = StreamId::new(u64::from_be_bytes(header[..8].try_into().unwrap()))
                .map_err(|_| Error::Stream)?;
            let pin_len = usize::from(u16::from_be_bytes([header[8], header[9]]));
            if pin_len == 0 || pin_len > 4096 {
                return Err(Error::Protocol);
            }
            let mut bridge_pin = vec![0u8; pin_len];
            control.read_exact(&mut bridge_pin).await?;
            let membership_endpoint = Arc::clone(&membership_endpoint);
            let inner_endpoint = Arc::clone(&inner_endpoint);
            let local_provider = Arc::clone(&local_provider);
            let relay_provider = relay_provider.clone();
            let authorizer = Arc::clone(&authorizer);
            let stream_error = stream_error.clone();
            tokio::spawn(async move {
                if let Err(error) = forward_stream(
                    relay_addr,
                    device_id,
                    membership_endpoint,
                    inner_endpoint,
                    local_provider,
                    relay_provider,
                    authorizer,
                    stream_id,
                    bridge_pin,
                    handshake_timeout,
                )
                .await
                    && let Some(handler) = stream_error
                {
                    handler(&error);
                }
            });
        }
    }
}

async fn connect_relay(
    relay_addr: SocketAddr,
    provider: Option<Arc<RelayConnector>>,
) -> Result<TcpStream, Error> {
    match provider {
        Some(provider) => {
            let raw = tokio::task::spawn_blocking(move || provider())
                .await
                .map_err(|_| Error::Relay)??;
            raw.set_nonblocking(true).map_err(Error::Io)?;
            TcpStream::from_std(raw).map_err(Error::Io)
        }
        None => Ok(TcpStream::connect(relay_addr).await?),
    }
}

#[allow(clippy::too_many_arguments)]
async fn forward_stream(
    relay_addr: SocketAddr,
    device_id: DeviceId,
    membership_endpoint: Arc<Endpoint>,
    inner_endpoint: Arc<Endpoint>,
    local_provider: Arc<LocalProvider>,
    relay_provider: Option<Arc<RelayConnector>>,
    authorizer: Arc<HostAuthorizer>,
    stream_id: StreamId,
    bridge_pin: Vec<u8>,
    handshake_timeout: Duration,
) -> Result<(), Error> {
    let pin_for_auth = bridge_pin.clone();
    let approved = tokio::task::spawn_blocking(move || (authorizer)(&pin_for_auth))
        .await
        .map_err(|_| Error::Denied)?;
    if !approved {
        return Err(Error::Denied);
    }
    let mut inner = timeout(handshake_timeout, async {
        let stream = connect_relay(relay_addr, relay_provider).await?;
        let mut outer = membership_endpoint.connect_async(stream).await?;
        RouteRequest::device(device_id, stream_id)
            .write_to_async(&mut outer)
            .await?;
        outer.flush().await?;
        let inner = inner_endpoint
            .accept_async_with_peers(outer, std::slice::from_ref(&bridge_pin))
            .await?;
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
