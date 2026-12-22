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
    sync::Arc,
};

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
            || expected_peer_spkis.is_empty()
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
