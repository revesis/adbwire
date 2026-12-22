use adbwire_identity::{self, Role};
use adbwire_route::{
    DeviceId, Duplex, Error, Membership, RouteRequest, Router, StreamId, WriteHalf,
};
use adbwire_transport::Endpoint;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose as Usage,
    IsCa, KeyPair, PKCS_ED25519, PublicKeyData,
};
use rustls_pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::{
    io::{self, Read, Write},
    net::Shutdown,
    num::NonZeroUsize,
    os::unix::net::UnixStream,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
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
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
}

fn pair() -> (UnixStream, UnixStream) {
    let (a, b) = UnixStream::pair().unwrap();
    timeout(&a);
    timeout(&b);
    (a, b)
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn snapshot(&self) -> Vec<u8> {
        self.0.lock().unwrap().clone()
    }
}

struct SpyStream {
    stream: UnixStream,
    capture: Capture,
}

struct SpyReader {
    stream: UnixStream,
    capture: Capture,
}

struct SpyWriter {
    stream: UnixStream,
    capture: Capture,
}

impl Read for SpyReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.stream.read(buffer)?;
        if read > 0 {
            self.capture
                .0
                .lock()
                .unwrap()
                .extend_from_slice(&buffer[..read]);
        }
        Ok(read)
    }
}

impl Write for SpyWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let written = self.stream.write(buffer)?;
        if written > 0 {
            self.capture
                .0
                .lock()
                .unwrap()
                .extend_from_slice(&buffer[..written]);
        }
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

impl WriteHalf for SpyWriter {
    fn shutdown_write(&mut self) -> io::Result<()> {
        self.stream.shutdown(Shutdown::Write)
    }
}

impl Duplex for SpyStream {
    type Reader = SpyReader;
    type Writer = SpyWriter;

    fn split(self) -> io::Result<(Self::Reader, Self::Writer)> {
        let reader = self.stream.try_clone()?;
        Ok((
            SpyReader {
                stream: reader,
                capture: self.capture.clone(),
            },
            SpyWriter {
                stream: self.stream,
                capture: self.capture,
            },
        ))
    }
}

fn encode(request: RouteRequest) -> Vec<u8> {
    let mut bytes = Vec::new();
    request.write_to(&mut bytes).unwrap();
    bytes
}

fn closed(stream: &mut UnixStream) -> bool {
    let mut byte = [0u8; 1];
    match stream.read(&mut byte) {
        Ok(0) => true,
        Err(error) => matches!(
            error.kind(),
            io::ErrorKind::BrokenPipe
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::NotConnected
        ),
        _ => false,
    }
}

fn rejected(bridge_bytes: &[u8], device_bytes: &[u8]) -> Error {
    let router = Router::new(NonZeroUsize::new(2).unwrap());
    let (mut bridge_client, bridge_relay) = pair();
    let (mut device_client, device_relay) = pair();
    bridge_client.write_all(bridge_bytes).unwrap();
    device_client.write_all(device_bytes).unwrap();
    let error = router.pair(bridge_relay, device_relay).unwrap_err();
    assert!(closed(&mut bridge_client));
    assert!(closed(&mut device_client));
    error
}

#[test]
fn routes_matching_streams_and_keeps_inner_tls_opaque() {
    let router = Arc::new(Router::new(NonZeroUsize::new(2).unwrap()));
    let device_id = DeviceId::from_bytes([7; 32]).unwrap();
    let stream_id = StreamId::new(99).unwrap();
    let ca = authority();
    let bridge_node = Node::new(&ca, Role::Bridge);
    let device_node = Node::new(&ca, Role::Server);
    let bridge_endpoint = bridge_node.endpoint(vec![ca.der().clone()], &device_node.spki());
    let device_endpoint = device_node.endpoint(vec![ca.der().clone()], &bridge_node.spki());

    let (mut bridge_client, bridge_relay) = pair();
    let (mut device_client, device_relay) = pair();
    let bridge_capture = Capture::default();
    let device_capture = Capture::default();
    let bridge_relay = SpyStream {
        stream: bridge_relay,
        capture: bridge_capture.clone(),
    };
    let device_relay = SpyStream {
        stream: device_relay,
        capture: device_capture.clone(),
    };

    let marker = b"adbwire-route-opaque-marker";
    let mut payload = vec![0u8; 40_000];
    for (index, byte) in payload.iter_mut().enumerate() {
        *byte = ((index * 31 + 5) % 251) as u8;
    }
    payload[100..100 + marker.len()].copy_from_slice(marker);
    let mut reply = vec![0u8; 20_000];
    for (index, byte) in reply.iter_mut().enumerate() {
        *byte = ((index * 17 + 3) % 253) as u8;
    }
    reply[200..200 + marker.len()].copy_from_slice(marker);

    let result = thread::scope(|scope| {
        let router_thread = router.clone();
        let route_task = scope.spawn(move || router_thread.pair(bridge_relay, device_relay));
        let bridge_ref = &bridge_endpoint;
        let device_ref = &device_endpoint;
        let payload_ref = &payload;
        let reply_ref = &reply;
        let bridge_task = scope.spawn(move || {
            RouteRequest::bridge(device_id, stream_id)
                .write_to(&mut bridge_client)
                .unwrap();
            let mut channel = bridge_ref.connect(bridge_client).unwrap();
            channel.write_all(payload_ref).unwrap();
            channel.flush().unwrap();
            let mut received = vec![0u8; reply_ref.len()];
            channel.read_exact(&mut received).unwrap();
            assert_eq!(received, *reply_ref);
            channel.close().unwrap();
        });
        let device_task = scope.spawn(move || {
            RouteRequest::device(device_id, stream_id)
                .write_to(&mut device_client)
                .unwrap();
            let mut channel = device_ref.accept(device_client).unwrap();
            let mut received = vec![0u8; payload_ref.len()];
            channel.read_exact(&mut received).unwrap();
            assert_eq!(received, *payload_ref);
            channel.write_all(reply_ref).unwrap();
            channel.flush().unwrap();
            let _ = channel.close();
        });
        bridge_task.join().unwrap();
        device_task.join().unwrap();
        route_task.join().unwrap()
    });
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(router.active_routes(), 0);

    for capture in [&bridge_capture, &device_capture] {
        let bytes = capture.snapshot();
        assert!(bytes.len() > 42);
        assert_eq!(bytes[0], 1);
        assert!(bytes.windows(marker.len()).all(|window| window != marker));
    }
}

#[test]
fn invalid_requests_are_rejected_and_peers_are_closed() {
    let device = DeviceId::from_bytes([3; 32]).unwrap();
    let other_device = DeviceId::from_bytes([4; 32]).unwrap();
    let stream = StreamId::new(1).unwrap();
    let bridge = encode(RouteRequest::bridge(device, stream));
    let device_bytes = encode(RouteRequest::device(device, stream));

    let mut old_version = bridge.clone();
    old_version[0] = 2;
    assert!(matches!(
        rejected(&old_version, &device_bytes),
        Error::Version
    ));

    let mut invalid_kind = bridge.clone();
    invalid_kind[1] = 9;
    assert!(matches!(
        rejected(&invalid_kind, &device_bytes),
        Error::InvalidRequest
    ));

    let mut zero_device = bridge.clone();
    zero_device[2..34].fill(0);
    assert!(matches!(
        rejected(&zero_device, &device_bytes),
        Error::Identifier
    ));

    let mut zero_stream = bridge.clone();
    zero_stream[34..42].fill(0);
    assert!(matches!(
        rejected(&zero_stream, &device_bytes),
        Error::Identifier
    ));

    let swapped_bridge = encode(RouteRequest::device(device, stream));
    let swapped_device = encode(RouteRequest::bridge(device, stream));
    assert!(matches!(
        rejected(&swapped_bridge, &swapped_device),
        Error::Role
    ));

    let mismatch = encode(RouteRequest::device(other_device, stream));
    assert!(matches!(rejected(&bridge, &mismatch), Error::Mismatch));

    let other_stream = encode(RouteRequest::device(device, StreamId::new(2).unwrap()));
    assert!(matches!(rejected(&bridge, &other_stream), Error::Mismatch));
}

#[test]
fn authenticated_members_admit_only_matching_route_requests() {
    let ca = authority();
    let relay = Node::new(&ca, Role::Server);
    let bridge = Node::new(&ca, Role::Bridge);
    let device_member = Node::new(&ca, Role::Bridge);
    let device_id = DeviceId::from_bytes([6; 32]).unwrap();
    let other_device = DeviceId::from_bytes([8; 32]).unwrap();
    let stream = StreamId::new(44).unwrap();

    let mut membership = Membership::new();
    membership.add_bridge(bridge.spki()).unwrap();
    membership
        .add_device(device_member.spki(), device_id)
        .unwrap();
    let relay_endpoint = relay.endpoint_with_peers(vec![ca.der().clone()], membership.peer_spkis());
    let bridge_endpoint = bridge.endpoint(vec![ca.der().clone()], &relay.spki());
    let device_endpoint = device_member.endpoint(vec![ca.der().clone()], &relay.spki());
    let bridge_pin = bridge.spki();
    let device_pin = device_member.spki();

    let (bridge_client, bridge_relay_stream) = pair();
    let (device_client, device_relay_stream) = pair();
    thread::scope(|scope| {
        let relay_ref = &relay_endpoint;
        let bridge_accept = scope.spawn(move || relay_ref.accept(bridge_relay_stream));
        let device_accept = scope.spawn(move || relay_ref.accept(device_relay_stream));
        let mut bridge_channel = bridge_endpoint.connect(bridge_client).unwrap();
        let mut device_channel = device_endpoint.connect(device_client).unwrap();
        let mut bridge_relay_channel = bridge_accept.join().unwrap().unwrap();
        let mut device_relay_channel = device_accept.join().unwrap().unwrap();
        assert_eq!(bridge_relay_channel.peer_spki(), bridge_pin.as_slice());
        assert_eq!(device_relay_channel.peer_spki(), device_pin.as_slice());

        RouteRequest::bridge(device_id, stream)
            .write_to(&mut bridge_channel)
            .unwrap();
        RouteRequest::device(device_id, stream)
            .write_to(&mut device_channel)
            .unwrap();
        bridge_channel.flush().unwrap();
        device_channel.flush().unwrap();
        let bridge_request = RouteRequest::read_from(&mut bridge_relay_channel).unwrap();
        let device_request = RouteRequest::read_from(&mut device_relay_channel).unwrap();
        membership
            .admit(bridge_relay_channel.peer_spki(), bridge_request)
            .unwrap();
        membership
            .admit(device_relay_channel.peer_spki(), device_request)
            .unwrap();
        assert!(matches!(
            membership.admit(
                bridge_relay_channel.peer_spki(),
                RouteRequest::device(device_id, stream)
            ),
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            membership.admit(
                device_relay_channel.peer_spki(),
                RouteRequest::device(other_device, stream)
            ),
            Err(Error::Forbidden)
        ));
        assert!(matches!(
            membership.admit(b"unknown-pin", bridge_request),
            Err(Error::NotMember)
        ));
        let _ = bridge_channel.close();
        let _ = device_channel.close();
    });
}

#[test]
fn membership_rejects_duplicate_or_empty_pins() {
    let mut membership = Membership::new();
    let pin = vec![1u8; 32];
    let device = DeviceId::from_bytes([2; 32]).unwrap();
    membership.add_bridge(pin.clone()).unwrap();
    assert!(matches!(
        membership.add_bridge(pin.clone()),
        Err(Error::Member)
    ));
    assert!(matches!(
        membership.add_bridge(Vec::new()),
        Err(Error::Member)
    ));
    membership.add_device(vec![3u8; 32], device).unwrap();
    assert!(matches!(
        membership.add_device(vec![4u8; 32], device),
        Err(Error::Member)
    ));
}

#[test]
fn duplicate_and_limit_are_isolated() {
    let router = Arc::new(Router::new(NonZeroUsize::new(1).unwrap()));
    let device = DeviceId::from_bytes([9; 32]).unwrap();
    let stream = StreamId::new(5).unwrap();
    let (mut bridge_client, bridge_relay) = pair();
    let (mut device_client, device_relay) = pair();
    RouteRequest::bridge(device, stream)
        .write_to(&mut bridge_client)
        .unwrap();
    RouteRequest::device(device, stream)
        .write_to(&mut device_client)
        .unwrap();
    let first_router = router.clone();
    let first_route = thread::spawn(move || first_router.pair(bridge_relay, device_relay));
    let deadline = Instant::now() + Duration::from_secs(2);
    while router.active_routes() == 0 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(router.active_routes(), 1);

    let (mut duplicate_bridge, duplicate_bridge_relay) = pair();
    let (mut duplicate_device, duplicate_device_relay) = pair();
    RouteRequest::bridge(device, stream)
        .write_to(&mut duplicate_bridge)
        .unwrap();
    RouteRequest::device(device, stream)
        .write_to(&mut duplicate_device)
        .unwrap();
    assert!(matches!(
        router.pair(duplicate_bridge_relay, duplicate_device_relay),
        Err(Error::Duplicate)
    ));

    let other = StreamId::new(6).unwrap();
    let (mut limit_bridge, limit_bridge_relay) = pair();
    let (mut limit_device, limit_device_relay) = pair();
    RouteRequest::bridge(device, other)
        .write_to(&mut limit_bridge)
        .unwrap();
    RouteRequest::device(device, other)
        .write_to(&mut limit_device)
        .unwrap();
    assert!(matches!(
        router.pair(limit_bridge_relay, limit_device_relay),
        Err(Error::Limit)
    ));

    drop(bridge_client);
    drop(device_client);
    first_route.join().unwrap().unwrap();
    assert_eq!(router.active_routes(), 0);
}
