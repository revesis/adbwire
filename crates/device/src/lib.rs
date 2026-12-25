//! Outbound device-side runtime. No Android APIs, ADB parsing or enrollment.
//! The platform adapter must revalidate a local debugging endpoint for every
//! stream; the provider returns a fresh connected local socket.
use adbwire_route::{CONTROL_HEARTBEAT, DeviceId, RouteRequest, StreamId, WireRequest};
use adbwire_transport::{AsyncChannel, Endpoint};
use std::{
    io,
    net::{SocketAddr, TcpStream as StdTcpStream},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{oneshot, watch},
    time::{MissedTickBehavior, timeout},
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_delay_is_bounded() {
        let policy = RetryPolicy {
            initial: Duration::from_millis(100),
            max: Duration::from_millis(500),
        };
        for attempt in 0..12 {
            let factor = 1u32 << attempt.min(20);
            let capped = policy.max.min(policy.initial.saturating_mul(factor));
            let delay = policy.delay(attempt);
            assert!(delay <= capped);
            assert!(delay >= capped / 2);
        }
        let zero = RetryPolicy {
            initial: Duration::ZERO,
            max: Duration::ZERO,
        };
        assert_eq!(zero.delay(0), Duration::ZERO);
    }

    #[test]
    fn permanent_runtime_errors_do_not_retry() {
        assert!(Error::Timeout.recoverable());
        assert!(!Error::Protocol.recoverable());
        assert!(!Error::Stream.recoverable());
        assert!(!Error::Denied.recoverable());
    }
}

pub type LocalProvider = dyn Fn() -> Result<StdTcpStream, Error> + Send + Sync;
pub type RelayConnector = dyn Fn() -> Result<StdTcpStream, Error> + Send + Sync;
pub type HostAuthorizer = dyn Fn(&[u8]) -> bool + Send + Sync;
pub type StreamErrorHandler = dyn Fn(&Error) + Send + Sync;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlStatus {
    Stopped,
    Connecting,
    Connected,
    Reconnecting,
    Failed,
}

pub type ControlStatusHandler = dyn Fn(ControlStatus, Option<&Error>) + Send + Sync;

fn report_control(
    handler: &Option<Arc<ControlStatusHandler>>,
    status: ControlStatus,
    error: Option<&Error>,
) {
    if let Some(handler) = handler {
        handler(status, error);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RetryPolicy {
    pub initial: Duration,
    pub max: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            initial: Duration::from_secs(1),
            max: Duration::from_secs(30),
        }
    }
}

impl RetryPolicy {
    fn delay(self, attempt: u32) -> Duration {
        let factor = 1u32 << attempt.min(20);
        let capped = self.max.min(self.initial.saturating_mul(factor));
        let nanos = capped.as_nanos().min(u128::from(u64::MAX)) as u64;
        let half = nanos / 2;
        if half == 0 {
            return Duration::from_nanos(nanos);
        }
        let span = nanos - half;
        Duration::from_nanos(half + (retry_entropy(attempt) % (span + 1)))
    }
}

fn retry_entropy(attempt: u32) -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let mut value = now ^ u64::from(attempt).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    value ^= value >> 30;
    value = value.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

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

impl Error {
    fn recoverable(&self) -> bool {
        match self {
            Self::Io(_) | Self::Timeout | Self::Relay => true,
            Self::Transport(error) => matches!(
                error,
                adbwire_transport::Error::Io(_) | adbwire_transport::Error::Ready
            ),
            Self::Route(error) => matches!(
                error,
                adbwire_route::Error::Io(_)
                    | adbwire_route::Error::Duplicate
                    | adbwire_route::Error::Limit
                    | adbwire_route::Error::Unavailable
            ),
            Self::Protocol | Self::Stream | Self::Local | Self::Denied => false,
        }
    }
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
    control_status: Option<Arc<ControlStatusHandler>>,
    handshake_timeout: Duration,
    retry: RetryPolicy,
    heartbeat_interval: Duration,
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
            control_status: None,
            handshake_timeout: Duration::from_secs(5),
            retry: RetryPolicy::default(),
            heartbeat_interval: Duration::from_secs(30),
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

    pub fn with_control_status(mut self, handler: Arc<ControlStatusHandler>) -> Self {
        self.control_status = Some(handler);
        self
    }

    pub fn with_retry_policy(mut self, policy: RetryPolicy) -> Self {
        self.retry = RetryPolicy {
            initial: policy.initial,
            max: policy.max.max(policy.initial),
        };
        self
    }

    pub fn with_handshake_timeout(mut self, handshake_timeout: Duration) -> Self {
        self.handshake_timeout = handshake_timeout;
        self
    }

    pub fn with_heartbeat_interval(mut self, interval: Duration) -> Self {
        self.heartbeat_interval = interval.max(Duration::from_millis(1));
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
        mut ready: Option<oneshot::Sender<()>>,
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
            control_status,
            handshake_timeout,
            retry,
            heartbeat_interval,
        } = self;
        let mut attempt: u32 = 0;
        report_control(&control_status, ControlStatus::Connecting, None);
        loop {
            if *shutdown.borrow() {
                report_control(&control_status, ControlStatus::Stopped, None);
                return Ok(());
            }
            let control = match connect_control(
                relay_addr,
                device_id,
                Arc::clone(&membership_endpoint),
                relay_provider.clone(),
                handshake_timeout,
            )
            .await
            {
                Ok(control) => {
                    attempt = 0;
                    if let Some(ready) = ready.take() {
                        let _ = ready.send(());
                    }
                    report_control(&control_status, ControlStatus::Connected, None);
                    control
                }
                Err(error) => {
                    if !error.recoverable() {
                        report_control(&control_status, ControlStatus::Failed, Some(&error));
                        return Err(error);
                    }
                    report_control(&control_status, ControlStatus::Reconnecting, Some(&error));
                    if !wait_retry(&mut shutdown, retry.delay(attempt)).await {
                        report_control(&control_status, ControlStatus::Stopped, None);
                        return Ok(());
                    }
                    attempt = attempt.saturating_add(1);
                    continue;
                }
            };
            let result = drive_control(
                control,
                relay_addr,
                device_id,
                Arc::clone(&membership_endpoint),
                Arc::clone(&inner_endpoint),
                Arc::clone(&local_provider),
                relay_provider.clone(),
                Arc::clone(&authorizer),
                stream_error.clone(),
                handshake_timeout,
                heartbeat_interval,
                &mut shutdown,
            )
            .await;
            match result {
                Ok(()) => {
                    report_control(&control_status, ControlStatus::Stopped, None);
                    return Ok(());
                }
                Err(error) => {
                    if !error.recoverable() {
                        report_control(&control_status, ControlStatus::Failed, Some(&error));
                        return Err(error);
                    }
                    report_control(&control_status, ControlStatus::Reconnecting, Some(&error));
                    if !wait_retry(&mut shutdown, retry.delay(attempt)).await {
                        report_control(&control_status, ControlStatus::Stopped, None);
                        return Ok(());
                    }
                    attempt = attempt.saturating_add(1);
                }
            }
        }
    }
}

async fn wait_retry(shutdown: &mut watch::Receiver<bool>, delay: Duration) -> bool {
    if *shutdown.borrow() {
        return false;
    }
    tokio::select! {
        _ = tokio::time::sleep(delay) => !*shutdown.borrow(),
        changed = shutdown.changed() => !(changed.is_err() || *shutdown.borrow()),
    }
}

async fn connect_control(
    relay_addr: SocketAddr,
    device_id: DeviceId,
    membership_endpoint: Arc<Endpoint>,
    relay_provider: Option<Arc<RelayConnector>>,
    handshake_timeout: Duration,
) -> Result<AsyncChannel<TcpStream>, Error> {
    let (control, ack) = timeout(handshake_timeout, async {
        let stream = connect_relay(relay_addr, relay_provider).await?;
        let mut outer = membership_endpoint.connect_async(stream).await?;
        WireRequest::Control(device_id)
            .write_to_async(&mut outer)
            .await?;
        outer.flush().await?;
        let mut ack = [0u8; 10];
        outer.read_exact(&mut ack).await?;
        Ok::<_, Error>((outer, ack))
    })
    .await
    .map_err(|_| Error::Timeout)??;
    if u64::from_be_bytes(ack[..8].try_into().unwrap()) != 0 || ack[8..] != [0, 0] {
        return Err(Error::Protocol);
    }
    Ok(control)
}

#[allow(clippy::too_many_arguments)]
async fn drive_control(
    control: AsyncChannel<TcpStream>,
    relay_addr: SocketAddr,
    device_id: DeviceId,
    membership_endpoint: Arc<Endpoint>,
    inner_endpoint: Arc<Endpoint>,
    local_provider: Arc<LocalProvider>,
    relay_provider: Option<Arc<RelayConnector>>,
    authorizer: Arc<HostAuthorizer>,
    stream_error: Option<Arc<StreamErrorHandler>>,
    handshake_timeout: Duration,
    heartbeat_interval: Duration,
    shutdown: &mut watch::Receiver<bool>,
) -> Result<(), Error> {
    let (mut reader, mut writer) = tokio::io::split(control);
    let mut heartbeat = tokio::time::interval_at(
        tokio::time::Instant::now() + heartbeat_interval,
        heartbeat_interval,
    );
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        let mut header = [0u8; 10];
        tokio::select! {
            result = reader.read_exact(&mut header) => {
                result?;
            }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    return Ok(());
                }
                continue;
            }
            _ = heartbeat.tick() => {
                writer.write_all(&[CONTROL_HEARTBEAT]).await?;
                writer.flush().await?;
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
        reader.read_exact(&mut bridge_pin).await?;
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
