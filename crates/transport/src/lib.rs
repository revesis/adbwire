//! Authenticated TLS 1.3 byte streams over caller-supplied I/O.
//! No listener, enrollment, certificate issuer or production trust store.
use adbwire_identity::Role;
use rustls::{
    ClientConfig, ClientConnection, Connection, ProtocolVersion, RootCertStore, ServerConfig,
    ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName},
    server::{ParsedCertificate, WebPkiClientVerifier},
    version::TLS13,
};
use std::{
    io::{self, Read, Write},
    path::Path,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};

const READY: &[u8] = b"adbwire-ready/1\n";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("node identity could not be loaded")]
    Identity(#[from] adbwire_identity::Error),
    #[error("invalid TLS configuration or endpoint role")]
    Configuration,
    #[error("TLS protocol error")]
    Tls(#[from] rustls::Error),
    #[error("transport I/O failed")]
    Io(#[from] io::Error),
    #[error("peer presented no certificate")]
    NoPeerCertificate,
    #[error("TLS 1.3 is required")]
    TlsVersion,
    #[error("peer public key does not match the expected pin")]
    PeerIdentity,
    #[error("peer did not finish the encrypted channel handshake")]
    Ready,
}

enum Mode {
    Client {
        config: Arc<ClientConfig>,
        server_name: ServerName<'static>,
    },
    Server {
        config: Arc<ServerConfig>,
    },
}

/// One endpoint's TLS policy. The peer identity is a complete DER
/// SubjectPublicKeyInfo pin, not an alias or a relay-supplied identifier.
pub struct Endpoint {
    mode: Mode,
    expected_peer_spkis: Vec<Vec<u8>>,
}

impl Endpoint {
    /// Load the private key through the checked identity store and combine it
    /// with caller-supplied certificate material and trust roots.
    pub fn new(
        role: Role,
        key_dir: &Path,
        certificate_chain: Vec<CertificateDer<'static>>,
        roots: Vec<CertificateDer<'static>>,
        server_name: &str,
        expected_peer_spki: &[u8],
    ) -> Result<Self, Error> {
        Self::new_with_peers(
            role,
            key_dir,
            certificate_chain,
            roots,
            server_name,
            vec![expected_peer_spki.to_vec()],
        )
    }

    /// Configure one expected peer for a client, or an allowlist of pinned
    /// peers for a server. The accepted peer's pin is available on the channel.
    pub fn new_with_peers(
        role: Role,
        key_dir: &Path,
        certificate_chain: Vec<CertificateDer<'static>>,
        roots: Vec<CertificateDer<'static>>,
        server_name: &str,
        expected_peer_spkis: Vec<Vec<u8>>,
    ) -> Result<Self, Error> {
        if certificate_chain.is_empty()
            || expected_peer_spkis.iter().any(Vec::is_empty)
            || (matches!(role, Role::Bridge) && expected_peer_spkis.len() != 1)
        {
            return Err(Error::Configuration);
        }
        let key_der = adbwire_identity::load_pkcs8(key_dir, role)?;
        let key: PrivateKeyDer<'static> = PrivatePkcs8KeyDer::from(key_der.to_vec()).into();
        let mut store = RootCertStore::empty();
        for root in roots {
            store.add(root).map_err(|_| Error::Configuration)?;
        }
        let server_name =
            ServerName::try_from(server_name.to_owned()).map_err(|_| Error::Configuration)?;
        let mode = match role {
            Role::Bridge => {
                let config = ClientConfig::builder_with_protocol_versions(&[&TLS13])
                    .with_root_certificates(store)
                    .with_client_auth_cert(certificate_chain, key)?;
                Mode::Client {
                    config: Arc::new(config),
                    server_name,
                }
            }
            Role::Server => {
                let verifier = WebPkiClientVerifier::builder(Arc::new(store))
                    .build()
                    .map_err(|_| Error::Configuration)?;
                let config = ServerConfig::builder_with_protocol_versions(&[&TLS13])
                    .with_client_cert_verifier(verifier)
                    .with_single_cert(certificate_chain, key)?;
                Mode::Server {
                    config: Arc::new(config),
                }
            }
        };
        Ok(Self {
            mode,
            expected_peer_spkis,
        })
    }

    /// Complete mutual authentication and the readiness exchange before
    /// exposing application bytes.
    pub fn connect<S: Read + Write>(&self, stream: S) -> Result<Channel<S>, Error> {
        let Mode::Client {
            config,
            server_name,
        } = &self.mode
        else {
            return Err(Error::Configuration);
        };
        let connection = ClientConnection::new(config.clone(), server_name.clone())?.into();
        finish(connection, stream, &self.expected_peer_spkis)
    }

    /// Complete mutual authentication and the readiness exchange before
    /// exposing application bytes.
    pub fn accept<S: Read + Write>(&self, stream: S) -> Result<Channel<S>, Error> {
        let Mode::Server { config } = &self.mode else {
            return Err(Error::Configuration);
        };
        let connection = ServerConnection::new(config.clone())?.into();
        finish(connection, stream, &self.expected_peer_spkis)
    }

    /// Asynchronous client handshake over any Tokio byte stream.
    pub async fn connect_async<T>(&self, stream: T) -> Result<AsyncChannel<T>, Error>
    where
        T: AsyncRead + AsyncWrite + Unpin,
    {
        let Mode::Client {
            config,
            server_name,
        } = &self.mode
        else {
            return Err(Error::Configuration);
        };
        let connection = ClientConnection::new(config.clone(), server_name.clone())?.into();
        finish_async(connection, stream, &self.expected_peer_spkis).await
    }

    /// Asynchronous server handshake over any Tokio byte stream.
    pub async fn accept_async<T>(&self, stream: T) -> Result<AsyncChannel<T>, Error>
    where
        T: AsyncRead + AsyncWrite + Unpin,
    {
        let Mode::Server { config } = &self.mode else {
            return Err(Error::Configuration);
        };
        let connection = ServerConnection::new(config.clone())?.into();
        finish_async(connection, stream, &self.expected_peer_spkis).await
    }

    /// Asynchronous server handshake using a caller-supplied, freshly checked
    /// pinned-peer allowlist. Each accepted channel reports the matched pin.
    pub async fn accept_async_with_peers<T>(
        &self,
        stream: T,
        expected_peer_spkis: &[Vec<u8>],
    ) -> Result<AsyncChannel<T>, Error>
    where
        T: AsyncRead + AsyncWrite + Unpin,
    {
        let Mode::Server { config } = &self.mode else {
            return Err(Error::Configuration);
        };
        if expected_peer_spkis.is_empty() || expected_peer_spkis.iter().any(Vec::is_empty) {
            return Err(Error::Configuration);
        }
        let connection = ServerConnection::new(config.clone())?.into();
        finish_async(connection, stream, expected_peer_spkis).await
    }
}

/// Server-authenticated TLS 1.3 endpoint for bootstrap enrollment. Clients do
/// not present a certificate here; enrollment credentials authenticate the
/// request before certificates are issued.
pub struct EnrollmentServerEndpoint {
    config: Arc<ServerConfig>,
}

impl EnrollmentServerEndpoint {
    pub fn new(
        role: Role,
        key_dir: &Path,
        certificate_chain: Vec<CertificateDer<'static>>,
    ) -> Result<Self, Error> {
        if !matches!(role, Role::Server) || certificate_chain.is_empty() {
            return Err(Error::Configuration);
        }
        let key_der = adbwire_identity::load_pkcs8(key_dir, role)?;
        let key: PrivateKeyDer<'static> = PrivatePkcs8KeyDer::from(key_der.to_vec()).into();
        let config = ServerConfig::builder_with_protocol_versions(&[&TLS13])
            .with_no_client_auth()
            .with_single_cert(certificate_chain, key)?;
        Ok(Self {
            config: Arc::new(config),
        })
    }

    pub async fn accept_async<T>(&self, stream: T) -> Result<AsyncChannel<T>, Error>
    where
        T: AsyncRead + AsyncWrite + Unpin,
    {
        let connection = ServerConnection::new(self.config.clone())?.into();
        finish_async_inner(connection, stream, None).await
    }
}

/// Client endpoint for bootstrap enrollment. It verifies the relay certificate
/// chain, server name and pinned server public key but presents no client cert.
pub struct EnrollmentClientEndpoint {
    config: Arc<ClientConfig>,
    server_name: ServerName<'static>,
    expected_server_pin: Vec<u8>,
}

impl EnrollmentClientEndpoint {
    pub fn new(
        roots: Vec<CertificateDer<'static>>,
        server_name: &str,
        expected_server_pin: &[u8],
    ) -> Result<Self, Error> {
        if roots.is_empty() || expected_server_pin.is_empty() {
            return Err(Error::Configuration);
        }
        let mut store = RootCertStore::empty();
        for root in roots {
            store.add(root).map_err(|_| Error::Configuration)?;
        }
        let server_name =
            ServerName::try_from(server_name.to_owned()).map_err(|_| Error::Configuration)?;
        let config = ClientConfig::builder_with_protocol_versions(&[&TLS13])
            .with_root_certificates(store)
            .with_no_client_auth();
        Ok(Self {
            config: Arc::new(config),
            server_name,
            expected_server_pin: expected_server_pin.to_vec(),
        })
    }

    pub async fn connect_async<T>(&self, stream: T) -> Result<AsyncChannel<T>, Error>
    where
        T: AsyncRead + AsyncWrite + Unpin,
    {
        let connection =
            ClientConnection::new(self.config.clone(), self.server_name.clone())?.into();
        finish_async(
            connection,
            stream,
            std::slice::from_ref(&self.expected_server_pin),
        )
        .await
    }
}

fn verify_peer(connection: &Connection, expected_spkis: &[Vec<u8>]) -> Result<Vec<u8>, Error> {
    let certificate = connection
        .peer_certificates()
        .and_then(|chain| chain.first())
        .ok_or(Error::NoPeerCertificate)?;
    let spki = ParsedCertificate::try_from(certificate)?.subject_public_key_info();
    expected_spkis
        .iter()
        .find(|pin| pin.as_slice() == spki.as_ref())
        .cloned()
        .ok_or(Error::PeerIdentity)
}

fn finish<S: Read + Write>(
    mut connection: Connection,
    mut stream: S,
    expected_spkis: &[Vec<u8>],
) -> Result<Channel<S>, Error> {
    while connection.is_handshaking() {
        connection.complete_io(&mut stream)?;
    }
    if connection.protocol_version() != Some(ProtocolVersion::TLSv1_3) {
        return Err(Error::TlsVersion);
    }
    let peer_spki = verify_peer(&connection, expected_spkis)?;

    // Both endpoints must pass their local pin check before sending READY.
    // A rejected peer closes without READY, so neither side exposes a channel.
    connection.writer().write_all(READY)?;
    send_pending(&mut connection, &mut stream)?;
    stream.flush()?;

    let mut ready = [0u8; READY.len()];
    let mut offset = 0;
    while offset < ready.len() {
        match connection.reader().read(&mut ready[offset..]) {
            Ok(0) => return Err(Error::Ready),
            Ok(read) => {
                offset += read;
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
            Err(error) => return Err(Error::Io(error)),
        }
        let (read_bytes, written_bytes) = connection.complete_io(&mut stream)?;
        if read_bytes == 0 && written_bytes == 0 {
            return Err(Error::Ready);
        }
    }
    if ready != READY {
        return Err(Error::Ready);
    }

    let inner = match connection {
        Connection::Client(connection) => Inner::Client(StreamOwned::new(connection, stream)),
        Connection::Server(connection) => Inner::Server(StreamOwned::new(connection, stream)),
    };
    Ok(Channel { inner, peer_spki })
}

fn send_pending<S: Read + Write>(connection: &mut Connection, stream: &mut S) -> Result<(), Error> {
    while connection.wants_write() {
        match connection.write_tls(stream) {
            Ok(0) => return Err(Error::Io(io::ErrorKind::WriteZero.into())),
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(Error::Io(error)),
        }
    }
    Ok(())
}

enum Inner<S: Read + Write> {
    Client(StreamOwned<ClientConnection, S>),
    Server(StreamOwned<ServerConnection, S>),
}

/// Opaque bidirectional byte stream. The underlying encrypted transport is
/// deliberately not exposed.
pub struct Channel<S: Read + Write> {
    inner: Inner<S>,
    peer_spki: Vec<u8>,
}

impl<S: Read + Write> Read for Channel<S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match &mut self.inner {
            Inner::Client(stream) => stream.read(buffer),
            Inner::Server(stream) => stream.read(buffer),
        }
    }
}

impl<S: Read + Write> Write for Channel<S> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match &mut self.inner {
            Inner::Client(stream) => stream.write(buffer),
            Inner::Server(stream) => stream.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.inner {
            Inner::Client(stream) => stream.flush(),
            Inner::Server(stream) => stream.flush(),
        }
    }
}

impl<S: Read + Write> Channel<S> {
    /// The exact DER SubjectPublicKeyInfo that matched the endpoint policy.
    pub fn peer_spki(&self) -> &[u8] {
        &self.peer_spki
    }

    /// Send TLS close_notify and flush it before releasing the transport.
    pub fn close(mut self) -> Result<(), Error> {
        match &mut self.inner {
            Inner::Client(stream) => {
                stream.conn.send_close_notify();
                stream.flush()?;
            }
            Inner::Server(stream) => {
                stream.conn.send_close_notify();
                stream.flush()?;
            }
        }
        Ok(())
    }
}

async fn flush_tls_async<T: AsyncWrite + Unpin>(
    connection: &mut Connection,
    stream: &mut T,
) -> Result<(), Error> {
    let mut bytes = Vec::new();
    while connection.wants_write() {
        if connection.write_tls(&mut bytes)? == 0 {
            break;
        }
    }
    if !bytes.is_empty() {
        stream.write_all(&bytes).await?;
        stream.flush().await?;
    }
    Ok(())
}

async fn read_tls_async<T: AsyncRead + Unpin>(
    connection: &mut Connection,
    stream: &mut T,
) -> Result<(), Error> {
    let mut buffer = [0u8; 16 * 1024];
    let read = stream.read(&mut buffer).await?;
    if read == 0 {
        return Err(Error::Ready);
    }
    let mut cursor = &buffer[..read];
    while !cursor.is_empty() {
        if connection.read_tls(&mut cursor)? == 0 {
            break;
        }
        connection.process_new_packets()?;
    }
    connection.process_new_packets()?;
    Ok(())
}

async fn finish_async<T>(
    connection: Connection,
    stream: T,
    expected_spkis: &[Vec<u8>],
) -> Result<AsyncChannel<T>, Error>
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    finish_async_inner(connection, stream, Some(expected_spkis)).await
}

async fn finish_async_inner<T>(
    mut connection: Connection,
    mut stream: T,
    expected_spkis: Option<&[Vec<u8>]>,
) -> Result<AsyncChannel<T>, Error>
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    while connection.is_handshaking() {
        flush_tls_async(&mut connection, &mut stream).await?;
        if connection.is_handshaking() {
            read_tls_async(&mut connection, &mut stream).await?;
        }
    }
    if connection.protocol_version() != Some(ProtocolVersion::TLSv1_3) {
        return Err(Error::TlsVersion);
    }
    let peer_spki = match expected_spkis {
        Some(expected) => verify_peer(&connection, expected)?,
        None => Vec::new(),
    };
    connection.writer().write_all(READY)?;
    flush_tls_async(&mut connection, &mut stream).await?;
    let mut ready = [0u8; READY.len()];
    let mut offset = 0;
    while offset < ready.len() {
        match connection.reader().read(&mut ready[offset..]) {
            Ok(0) => return Err(Error::Ready),
            Ok(read) => {
                offset += read;
                continue;
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
            Err(error) => return Err(Error::Io(error)),
        }
        read_tls_async(&mut connection, &mut stream).await?;
    }
    if ready != READY {
        return Err(Error::Ready);
    }
    Ok(AsyncChannel {
        connection,
        stream,
        pending_tls: Vec::new(),
        pending_offset: 0,
        pending_error: None,
        shutdown_sent: false,
        incoming_tls: Vec::new(),
        incoming_offset: 0,
        peer_spki,
    })
}

fn queue_tls_output(
    connection: &mut Connection,
    pending: &mut Vec<u8>,
    offset: &mut usize,
) -> Result<(), Error> {
    // Records already queued must reach the peer in order, so only drop sent bytes.
    pending.drain(..*offset);
    *offset = 0;
    while connection.wants_write() {
        if connection.write_tls(pending)? == 0 {
            break;
        }
    }
    Ok(())
}

fn poll_flush_pending<T: AsyncWrite + Unpin>(
    stream: &mut T,
    pending: &mut Vec<u8>,
    offset: &mut usize,
    cx: &mut Context<'_>,
) -> Poll<io::Result<()>> {
    while *offset < pending.len() {
        match Pin::new(&mut *stream).poll_write(cx, &pending[*offset..]) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(Ok(0)) => {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            Poll::Ready(Ok(written)) => *offset += written,
            Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
        }
    }
    pending.clear();
    *offset = 0;
    Poll::Ready(Ok(()))
}

fn into_io_error(error: Error) -> io::Error {
    match error {
        Error::Io(error) => error,
        other => io::Error::other(other.to_string()),
    }
}

/// Asynchronous opaque TLS stream. The peer pin is available for membership
/// admission and the underlying encrypted transport is not exposed.
pub struct AsyncChannel<T> {
    connection: Connection,
    stream: T,
    pending_tls: Vec<u8>,
    pending_offset: usize,
    pending_error: Option<io::Error>,
    shutdown_sent: bool,
    incoming_tls: Vec<u8>,
    incoming_offset: usize,
    peer_spki: Vec<u8>,
}

impl<T: AsyncRead + AsyncWrite + Unpin> AsyncChannel<T> {
    pub fn peer_spki(&self) -> &[u8] {
        &self.peer_spki
    }

    pub async fn close(mut self) -> Result<(), Error> {
        self.shutdown().await?;
        Ok(())
    }
}

impl<T: AsyncRead + AsyncWrite + Unpin> AsyncRead for AsyncChannel<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if let Some(error) = this.pending_error.take() {
            return Poll::Ready(Err(error));
        }
        loop {
            // Keep reading while a send is blocked. Otherwise two peers with full
            // send buffers would wait for each other forever.
            if let Poll::Ready(Err(error)) = poll_flush_pending(
                &mut this.stream,
                &mut this.pending_tls,
                &mut this.pending_offset,
                cx,
            ) {
                return Poll::Ready(Err(error));
            }
            let unfilled = buffer.initialize_unfilled();
            if unfilled.is_empty() {
                return Poll::Ready(Ok(()));
            }
            match this.connection.reader().read(unfilled) {
                Ok(0) => return Poll::Ready(Ok(())),
                Ok(read) => {
                    buffer.advance(read);
                    return Poll::Ready(Ok(()));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Poll::Ready(Err(error)),
            }
            if this.incoming_offset < this.incoming_tls.len() {
                let before = this.incoming_tls.len() - this.incoming_offset;
                let mut cursor = &this.incoming_tls[this.incoming_offset..];
                if let Err(error) = this.connection.read_tls(&mut cursor) {
                    return Poll::Ready(Err(error));
                }
                let consumed = before - cursor.len();
                if consumed == 0 {
                    return Poll::Ready(Err(io::Error::other("TLS buffer made no progress")));
                }
                this.incoming_offset += consumed;
                if this.incoming_offset == this.incoming_tls.len() {
                    this.incoming_tls.clear();
                    this.incoming_offset = 0;
                }
                if let Err(error) = this.connection.process_new_packets() {
                    return Poll::Ready(Err(io::Error::new(io::ErrorKind::InvalidData, error)));
                }
                if let Err(error) = queue_tls_output(
                    &mut this.connection,
                    &mut this.pending_tls,
                    &mut this.pending_offset,
                ) {
                    return Poll::Ready(Err(into_io_error(error)));
                }
                continue;
            }
            let mut temporary = [0u8; 16 * 1024];
            let mut read_buffer = ReadBuf::new(&mut temporary);
            match Pin::new(&mut this.stream).poll_read(cx, &mut read_buffer) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                Poll::Ready(Ok(())) => {
                    let filled = read_buffer.filled();
                    if filled.is_empty() {
                        let _ = this.connection.read_tls(&mut &[][..]);
                        if let Err(error) = this.connection.process_new_packets() {
                            return Poll::Ready(Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                error,
                            )));
                        }
                        return Poll::Ready(Ok(()));
                    }
                    this.incoming_tls = filled.to_vec();
                    this.incoming_offset = 0;
                }
            }
        }
    }
}

impl<T: AsyncRead + AsyncWrite + Unpin> AsyncWrite for AsyncChannel<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if let Some(error) = this.pending_error.take() {
            return Poll::Ready(Err(error));
        }
        if this.pending_offset < this.pending_tls.len() {
            match poll_flush_pending(
                &mut this.stream,
                &mut this.pending_tls,
                &mut this.pending_offset,
                cx,
            ) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                Poll::Ready(Ok(())) => {}
            }
        }
        if buffer.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let written = match this.connection.writer().write(buffer) {
            Ok(written) => written,
            Err(error) => return Poll::Ready(Err(error)),
        };
        if let Err(error) = queue_tls_output(
            &mut this.connection,
            &mut this.pending_tls,
            &mut this.pending_offset,
        ) {
            return Poll::Ready(Err(into_io_error(error)));
        }
        if let Poll::Ready(Err(error)) = poll_flush_pending(
            &mut this.stream,
            &mut this.pending_tls,
            &mut this.pending_offset,
            cx,
        ) {
            this.pending_error = Some(error);
        }
        Poll::Ready(Ok(written))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if let Some(error) = this.pending_error.take() {
            return Poll::Ready(Err(error));
        }
        match poll_flush_pending(
            &mut this.stream,
            &mut this.pending_tls,
            &mut this.pending_offset,
            cx,
        ) {
            // The stream below may be another channel with its own queue.
            Poll::Ready(Ok(())) => Pin::new(&mut this.stream).poll_flush(cx),
            other => other,
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if let Some(error) = this.pending_error.take() {
            return Poll::Ready(Err(error));
        }
        if this.pending_offset < this.pending_tls.len() {
            match poll_flush_pending(
                &mut this.stream,
                &mut this.pending_tls,
                &mut this.pending_offset,
                cx,
            ) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                Poll::Ready(Ok(())) => {}
            }
        }
        if !this.shutdown_sent {
            this.connection.send_close_notify();
            if let Err(error) = queue_tls_output(
                &mut this.connection,
                &mut this.pending_tls,
                &mut this.pending_offset,
            ) {
                return Poll::Ready(Err(into_io_error(error)));
            }
            this.shutdown_sent = true;
        }
        match poll_flush_pending(
            &mut this.stream,
            &mut this.pending_tls,
            &mut this.pending_offset,
            cx,
        ) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
            Poll::Ready(Ok(())) => {}
        }
        Pin::new(&mut this.stream).poll_shutdown(cx)
    }
}
