//! Outbound device-side runtime for host tests.
//! The Android platform adapter must revalidate a local debugging endpoint
//! before calling this runtime. No Android APIs, ADB parsing or enrollment.
use adbwire_route::{DeviceId, RouteRequest, StreamId, WireRequest};
use adbwire_transport::Endpoint;
use std::{io, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::oneshot,
    time::timeout,
};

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
}

pub struct DeviceRuntime {
    relay_addr: SocketAddr,
    device_id: DeviceId,
    membership_endpoint: Arc<Endpoint>,
    inner_endpoint: Arc<Endpoint>,
    adb_addr: SocketAddr,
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
        Self {
            relay_addr,
            device_id,
            membership_endpoint: Arc::new(membership_endpoint),
            inner_endpoint: Arc::new(inner_endpoint),
            adb_addr,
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

    /// Establish the device control channel, wait for relay acknowledgement,
    /// optionally signal readiness, then serve stream notifications forever.
    pub async fn run_with_ready(self, ready: Option<oneshot::Sender<()>>) -> Result<(), Error> {
        let Self {
            relay_addr,
            device_id,
            membership_endpoint,
            inner_endpoint,
            adb_addr,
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
            control.read_exact(&mut message).await?;
            let stream_id =
                StreamId::new(u64::from_be_bytes(message)).map_err(|_| Error::Stream)?;
            let membership_endpoint = Arc::clone(&membership_endpoint);
            let inner_endpoint = Arc::clone(&inner_endpoint);
            tokio::spawn(async move {
                let _ = forward_stream(
                    relay_addr,
                    device_id,
                    membership_endpoint,
                    inner_endpoint,
                    adb_addr,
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
    adb_addr: SocketAddr,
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
    let mut adb = timeout(handshake_timeout, TcpStream::connect(adb_addr))
        .await
        .map_err(|_| Error::Timeout)??;
    let _ = tokio::io::copy_bidirectional(&mut adb, &mut inner).await?;
    let _ = inner.close().await;
    Ok(())
}
