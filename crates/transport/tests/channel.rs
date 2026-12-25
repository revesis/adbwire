use adbwire_identity::{self, Role};
use adbwire_transport::{Channel, Endpoint, Error};
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose as Usage,
    IsCa, KeyPair, PKCS_ED25519, PublicKeyData,
};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::{
    io::{Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    thread,
    time::Duration,
};

const NAME: &str = "relay.test";
type Authority = CertifiedIssuer<'static, KeyPair>;

fn authority() -> Authority {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(DnType::CommonName, "Ephemeral test root");
    CertifiedIssuer::self_signed(params, KeyPair::generate_for(&PKCS_ED25519).unwrap()).unwrap()
}

fn params(role: Role, serial: u64) -> CertificateParams {
    let (name, usage) = match role {
        Role::Server => (NAME, Usage::ServerAuth),
        Role::Bridge => ("bridge.test", Usage::ClientAuth),
    };
    let mut params = CertificateParams::new(vec![name.into()]).unwrap();
    params.distinguished_name.push(DnType::CommonName, name);
    params.extended_key_usages = vec![usage];
    params.serial_number = Some((serial * 2 + u64::from(matches!(role, Role::Bridge))).into());
    params
}

struct Node {
    _dir: tempfile::TempDir,
    key_dir: std::path::PathBuf,
    role: Role,
    key: KeyPair,
    cert: CertificateDer<'static>,
}

impl Node {
    fn new(ca: &Authority, role: Role) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let key_dir = dir.path().join("keys");
        adbwire_identity::init(&key_dir, role).unwrap();
        let der = adbwire_identity::load_pkcs8(&key_dir, role).unwrap();
        let key = KeyPair::from_pkcs8_der_and_sign_algo(
            &PrivatePkcs8KeyDer::from(der.as_slice()),
            &PKCS_ED25519,
        )
        .unwrap();
        let cert = params(role, 1).signed_by(&key, ca).unwrap().der().clone();
        Self {
            _dir: dir,
            key_dir,
            role,
            key,
            cert,
        }
    }

    fn renew(&mut self, ca: &Authority, serial: u64) {
        self.cert = params(self.role, serial)
            .signed_by(&self.key, ca)
            .unwrap()
            .der()
            .clone();
    }

    fn spki(&self) -> Vec<u8> {
        self.key.subject_public_key_info()
    }

    fn endpoint(&self, roots: Vec<CertificateDer<'static>>, expected: &[u8]) -> Endpoint {
        self.endpoint_with_peers(roots, vec![expected.to_vec()])
    }

    fn endpoint_with_peers(
        &self,
        roots: Vec<CertificateDer<'static>>,
        expected: Vec<Vec<u8>>,
    ) -> Endpoint {
        Endpoint::new_with_peers(
            self.role,
            &self.key_dir,
            vec![self.cert.clone()],
            roots,
            NAME,
            expected,
        )
        .unwrap()
    }
}

fn timeout(stream: &UnixStream) {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
}

fn pair(
    client: &Endpoint,
    server: &Endpoint,
) -> (
    Result<Channel<UnixStream>, Error>,
    Result<Channel<UnixStream>, Error>,
) {
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    timeout(&client_stream);
    timeout(&server_stream);
    thread::scope(|scope| {
        let server_task = scope.spawn(|| server.accept(server_stream));
        let client_result = client.connect(client_stream);
        let server_result = server_task.join().unwrap();
        (client_result, server_result)
    })
}

fn copy_capture(mut from: UnixStream, mut to: UnixStream) -> Vec<u8> {
    let mut captured = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                captured.extend_from_slice(&buffer[..n]);
                if to.write_all(&buffer[..n]).is_err() {
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => panic!("relay copy failed: {error}"),
        }
    }
    let _ = to.shutdown(Shutdown::Write);
    captured
}

#[test]
fn authenticated_channels_forward_binary_payload_through_opaque_proxy() {
    let ca = authority();
    let bridge = Node::new(&ca, Role::Bridge);
    let relay = Node::new(&ca, Role::Server);
    let client_endpoint = bridge.endpoint(vec![ca.der().clone()], &relay.spki());
    let server_endpoint = relay.endpoint(vec![ca.der().clone()], &bridge.spki());

    let (client_stream, relay_client_end) = UnixStream::pair().unwrap();
    let (relay_server_end, server_stream) = UnixStream::pair().unwrap();
    for stream in [
        &client_stream,
        &server_stream,
        &relay_client_end,
        &relay_server_end,
    ] {
        timeout(stream);
    }
    let relay_client_read = relay_client_end.try_clone().unwrap();
    let relay_server_read = relay_server_end.try_clone().unwrap();
    let client_to_server = thread::spawn(move || copy_capture(relay_client_end, relay_server_end));
    let server_to_client =
        thread::spawn(move || copy_capture(relay_server_read, relay_client_read));

    let (client_channel, server_channel) = thread::scope(|scope| {
        let server_task = scope.spawn(|| server_endpoint.accept(server_stream));
        let client_channel = client_endpoint.connect(client_stream).unwrap();
        let server_channel = server_task.join().unwrap().unwrap();
        (client_channel, server_channel)
    });

    let marker = b"adbwire-opaque-marker";
    let mut payload = vec![0u8; 48_000];
    for (index, byte) in payload.iter_mut().enumerate() {
        *byte = ((index * 37 + 11) % 251) as u8;
    }
    payload[100..100 + marker.len()].copy_from_slice(marker);
    let mut reply = vec![0u8; 32_000];
    for (index, byte) in reply.iter_mut().enumerate() {
        *byte = ((index * 19 + 7) % 253) as u8;
    }
    reply[200..200 + marker.len()].copy_from_slice(marker);

    thread::scope(|scope| {
        let client_task = scope.spawn(|| {
            let mut channel = client_channel;
            channel.write_all(&payload).unwrap();
            channel.flush().unwrap();
            let mut received = vec![0u8; reply.len()];
            channel.read_exact(&mut received).unwrap();
            assert_eq!(received, reply);
            channel.close().unwrap();
        });
        let server_task = scope.spawn(|| {
            let mut channel = server_channel;
            let mut received = vec![0u8; payload.len()];
            channel.read_exact(&mut received).unwrap();
            assert_eq!(received, payload);
            channel.write_all(&reply).unwrap();
            channel.flush().unwrap();
            channel.close().unwrap();
        });
        client_task.join().unwrap();
        server_task.join().unwrap();
    });

    let captured_client_to_server = client_to_server.join().unwrap();
    let captured_server_to_client = server_to_client.join().unwrap();
    for captured in [&captured_client_to_server, &captured_server_to_client] {
        assert!(!captured.is_empty());
        assert!(
            captured
                .windows(marker.len())
                .all(|window| window != marker)
        );
        assert!(
            captured
                .windows(b"adbwire-ready/1\n".len())
                .all(|window| window != b"adbwire-ready/1\n")
        );
    }
    assert!(captured_client_to_server.len() >= payload.len());
    assert!(captured_server_to_client.len() >= reply.len());
}

#[test]
fn renewed_certificate_keeps_the_authenticated_peer() {
    let ca = authority();
    let bridge = Node::new(&ca, Role::Bridge);
    let mut relay = Node::new(&ca, Role::Server);
    for serial in [1, 2] {
        if serial == 2 {
            relay.renew(&ca, serial);
        }
        let client_endpoint = bridge.endpoint(vec![ca.der().clone()], &relay.spki());
        let server_endpoint = relay.endpoint(vec![ca.der().clone()], &bridge.spki());
        let (client, server) = pair(&client_endpoint, &server_endpoint);
        let (mut client, mut server) = (client.unwrap(), server.unwrap());
        client.write_all(b"ping").unwrap();
        client.flush().unwrap();
        let mut ping = [0u8; 4];
        server.read_exact(&mut ping).unwrap();
        assert_eq!(&ping, b"ping");
        server.write_all(b"pong").unwrap();
        server.flush().unwrap();
        let mut pong = [0u8; 4];
        client.read_exact(&mut pong).unwrap();
        assert_eq!(&pong, b"pong");
        client.close().unwrap();
        let _ = server.close();
    }
}

#[test]
fn wrong_peer_pin_closes_without_exposing_a_channel() {
    let ca = authority();
    let bridge = Node::new(&ca, Role::Bridge);
    let relay = Node::new(&ca, Role::Server);
    let wrong = KeyPair::generate_for(&PKCS_ED25519)
        .unwrap()
        .subject_public_key_info();

    let client = bridge.endpoint(vec![ca.der().clone()], &wrong);
    let server = relay.endpoint(vec![ca.der().clone()], &bridge.spki());
    let (client_result, server_result) = pair(&client, &server);
    assert!(matches!(client_result, Err(Error::PeerIdentity)));
    assert!(server_result.is_err());

    let client = bridge.endpoint(vec![ca.der().clone()], &relay.spki());
    let server = relay.endpoint(vec![ca.der().clone()], &wrong);
    let (client_result, server_result) = pair(&client, &server);
    assert!(matches!(server_result, Err(Error::PeerIdentity)));
    assert!(client_result.is_err());
}

#[test]
fn unrelated_authority_is_rejected_in_both_directions() {
    let ca = authority();
    let foreign = authority();
    let bridge = Node::new(&ca, Role::Bridge);
    let relay = Node::new(&ca, Role::Server);

    let client = bridge.endpoint(vec![foreign.der().clone()], &relay.spki());
    let server = relay.endpoint(vec![ca.der().clone()], &bridge.spki());
    let (client_result, server_result) = pair(&client, &server);
    assert!(client_result.is_err());
    assert!(server_result.is_err());

    let client = bridge.endpoint(vec![ca.der().clone()], &relay.spki());
    let server = relay.endpoint(vec![foreign.der().clone()], &bridge.spki());
    let (client_result, server_result) = pair(&client, &server);
    assert!(client_result.is_err());
    assert!(server_result.is_err());
}

#[test]
fn server_accepts_multiple_pinned_peers_and_reports_identity() {
    let ca = authority();
    let relay = Node::new(&ca, Role::Server);
    let bridge = Node::new(&ca, Role::Bridge);
    let device = Node::new(&ca, Role::Bridge);
    let server =
        relay.endpoint_with_peers(vec![ca.der().clone()], vec![bridge.spki(), device.spki()]);
    for peer in [&bridge, &device] {
        let client = peer.endpoint(vec![ca.der().clone()], &relay.spki());
        let (client_channel, server_channel) = pair(&client, &server);
        let (mut client_channel, mut server_channel) =
            (client_channel.unwrap(), server_channel.unwrap());
        assert_eq!(client_channel.peer_spki(), relay.spki());
        assert_eq!(server_channel.peer_spki(), peer.spki());
        client_channel.write_all(b"ok").unwrap();
        client_channel.flush().unwrap();
        let mut bytes = [0u8; 2];
        server_channel.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"ok");
        client_channel.close().unwrap();
        let _ = server_channel.close();
    }
}

#[test]
fn server_rejects_peer_outside_allowlist() {
    let ca = authority();
    let relay = Node::new(&ca, Role::Server);
    let bridge = Node::new(&ca, Role::Bridge);
    let other = Node::new(&ca, Role::Bridge);
    let server = relay.endpoint_with_peers(vec![ca.der().clone()], vec![other.spki()]);
    let client = bridge.endpoint(vec![ca.der().clone()], &relay.spki());
    let (client_result, server_result) = pair(&client, &server);
    assert!(matches!(server_result, Err(Error::PeerIdentity)));
    assert!(client_result.is_err());
}

#[test]
fn client_requires_single_expected_server_pin() {
    let ca = authority();
    let relay = Node::new(&ca, Role::Server);
    let bridge = Node::new(&ca, Role::Bridge);
    let other = KeyPair::generate_for(&PKCS_ED25519)
        .unwrap()
        .subject_public_key_info();
    let result = Endpoint::new_with_peers(
        Role::Bridge,
        &bridge.key_dir,
        vec![bridge.cert.clone()],
        vec![ca.der().clone()],
        NAME,
        vec![relay.spki(), other],
    );
    assert!(matches!(result, Err(Error::Configuration)));
}

#[tokio::test]
async fn async_channels_exchange_bytes_and_report_peer_identity() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let ca = authority();
    let bridge = Node::new(&ca, Role::Bridge);
    let relay = Node::new(&ca, Role::Server);
    let client = bridge.endpoint(vec![ca.der().clone()], &relay.spki());
    let server = relay.endpoint(vec![ca.der().clone()], &bridge.spki());
    let (client_stream, server_stream) = tokio::io::duplex(64 * 1024);
    let (client_result, server_result) = tokio::join!(
        client.connect_async(client_stream),
        server.accept_async(server_stream)
    );
    let (mut client_channel, mut server_channel) = (client_result.unwrap(), server_result.unwrap());
    assert_eq!(client_channel.peer_spki(), relay.spki());
    assert_eq!(server_channel.peer_spki(), bridge.spki());
    let payload: Vec<u8> = (0..24_000).map(|index| (index * 13 % 251) as u8).collect();
    let reply: Vec<u8> = (0..12_000).map(|index| (index * 7 % 253) as u8).collect();
    let client_task = async {
        client_channel.write_all(&payload).await.unwrap();
        client_channel.flush().await.unwrap();
        let mut received = vec![0u8; reply.len()];
        client_channel.read_exact(&mut received).await.unwrap();
        assert_eq!(received, reply);
        let _ = client_channel.close().await;
    };
    let server_task = async {
        let mut received = vec![0u8; payload.len()];
        server_channel.read_exact(&mut received).await.unwrap();
        assert_eq!(received, payload);
        server_channel.write_all(&reply).await.unwrap();
        server_channel.flush().await.unwrap();
        let _ = server_channel.close().await;
    };
    tokio::join!(client_task, server_task);
}

#[test]
fn role_methods_cannot_be_swapped() {
    let ca = authority();
    let bridge = Node::new(&ca, Role::Bridge);
    let relay = Node::new(&ca, Role::Server);
    let client_endpoint = bridge.endpoint(vec![ca.der().clone()], &relay.spki());
    let server_endpoint = relay.endpoint(vec![ca.der().clone()], &bridge.spki());
    let (a, b) = UnixStream::pair().unwrap();
    assert!(matches!(
        client_endpoint.accept(a),
        Err(Error::Configuration)
    ));
    assert!(matches!(
        server_endpoint.connect(b),
        Err(Error::Configuration)
    ));
}

/// Bulk data through both TLS layers and a relay-style copy loop. Small link
/// buffers and paused readers leave writes partially flushed most of the time.
#[tokio::test]
async fn nested_channels_keep_bulk_data_intact_under_backpressure() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let ca = authority();
    let bridge = Node::new(&ca, Role::Bridge);
    let relay = Node::new(&ca, Role::Server);
    // As in production, the device has separate membership and inner identities.
    let device = Node::new(&ca, Role::Bridge);
    let device_inner = Node::new(&ca, Role::Server);
    let roots = || vec![ca.der().clone()];
    let bulk: Vec<u8> = (0..3_000_000u32)
        .map(|index| (index.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();

    for link in [1_000usize, 7_000, 64 * 1024] {
        let (bridge_leg, relay_bridge_leg) = tokio::io::duplex(link);
        let (device_leg, relay_device_leg) = tokio::io::duplex(link);
        let bridge_outer = bridge.endpoint(roots(), &relay.spki());
        let device_outer = device.endpoint(roots(), &relay.spki());
        let relay_bridge = relay.endpoint(roots(), &bridge.spki());
        let relay_device = relay.endpoint(roots(), &device.spki());
        let (a, b, c, d) = tokio::join!(
            bridge_outer.connect_async(bridge_leg),
            relay_bridge.accept_async(relay_bridge_leg),
            device_outer.connect_async(device_leg),
            relay_device.accept_async(relay_device_leg),
        );
        let (bridge_channel, mut left, device_channel, mut right) =
            (a.unwrap(), b.unwrap(), c.unwrap(), d.unwrap());
        let relay_task =
            tokio::spawn(async move { tokio::io::copy_bidirectional(&mut left, &mut right).await });
        let bridge_inner = bridge.endpoint(roots(), &device_inner.spki());
        let device_inner = device_inner.endpoint(roots(), &bridge.spki());
        let (client, server) = tokio::join!(
            bridge_inner.connect_async(bridge_channel),
            device_inner.accept_async(device_channel),
        );
        let (mut client, mut server) = (client.unwrap(), server.unwrap());

        let (mut app, mut bridge_local) = tokio::io::duplex(link);
        let (mut adbd, mut device_local) = tokio::io::duplex(link);
        let bridge_task = tokio::spawn(async move {
            tokio::io::copy_bidirectional(&mut bridge_local, &mut client).await
        });
        let device_task = tokio::spawn(async move {
            tokio::io::copy_bidirectional(&mut device_local, &mut server).await
        });
        // The device sends in bulk while the host keeps sending small replies.
        let exchange = async {
            let (mut app_reader, mut app_writer) = tokio::io::split(&mut app);
            let (mut adbd_reader, mut adbd_writer) = tokio::io::split(&mut adbd);
            tokio::join!(
                async {
                    adbd_writer.write_all(&bulk).await.unwrap();
                    adbd_writer.flush().await.unwrap();
                },
                async {
                    let mut received = vec![0u8; bulk.len()];
                    for (index, part) in received.chunks_mut(50_000).enumerate() {
                        app_reader.read_exact(part).await.unwrap();
                        if index % 8 == 0 {
                            tokio::time::sleep(Duration::from_millis(2)).await;
                        }
                    }
                    assert!(received == bulk, "bulk data changed, link {link}");
                },
                async {
                    for _ in 0..2_000 {
                        app_writer.write_all(&[7u8; 24]).await.unwrap();
                        tokio::task::yield_now().await;
                    }
                },
                async {
                    let mut replies = vec![0u8; 2_000 * 24];
                    adbd_reader.read_exact(&mut replies).await.unwrap();
                    assert!(replies.iter().all(|byte| *byte == 7));
                },
            );
        };
        tokio::time::timeout(Duration::from_secs(20), exchange)
            .await
            .unwrap_or_else(|_| panic!("bulk exchange stalled, link {link}"));
        drop((app, adbd));
        for task in [bridge_task, device_task, relay_task] {
            task.abort();
        }
    }
}
