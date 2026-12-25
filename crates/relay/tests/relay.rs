use adbwire_identity::{self, Role};
use adbwire_registry::{Enrollment, Registry};
use adbwire_relay::Relay;
use adbwire_route::{CONTROL_HEARTBEAT, DeviceId, RouteRequest, StreamId, WireRequest};
use adbwire_transport::Endpoint;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose as Usage,
    IsCa, KeyPair, PKCS_ED25519, PublicKeyData,
};
use rustls_pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex as StdMutex},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{Duration, timeout},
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

struct Fixture {
    _directory: tempfile::TempDir,
    ca: Authority,
    relay_member: Node,
    bridge_member: Node,
    device_member: Node,
    device_inner: Node,
    device_id: DeviceId,
    registry: Arc<StdMutex<Registry>>,
}

impl Fixture {
    fn new() -> Self {
        let ca = authority();
        let relay_member = Node::new(&ca, Role::Server);
        let bridge_member = Node::new(&ca, Role::Bridge);
        let device_member = Node::new(&ca, Role::Bridge);
        let device_inner = Node::new(&ca, Role::Server);
        let device_id = DeviceId::from_bytes([5; 32]).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path().join("data");
        let mut registry = Registry::open(&data).unwrap();
        let bridge_token = registry.create_invite(Enrollment::Bridge, 100, 60).unwrap();
        registry
            .redeem(&bridge_token, &bridge_member.spki(), 101)
            .unwrap();
        let device_token = registry
            .create_invite(Enrollment::Device(device_id), 100, 60)
            .unwrap();
        registry
            .redeem_with_inner(
                &device_token,
                &device_member.spki(),
                Some(&device_inner.spki()),
                101,
            )
            .unwrap();
        Self {
            _directory: directory,
            ca,
            relay_member,
            bridge_member,
            device_member,
            device_inner,
            device_id,
            registry: Arc::new(StdMutex::new(registry)),
        }
    }

    fn relay_endpoint(&self) -> Endpoint {
        let pins = self
            .registry
            .lock()
            .unwrap()
            .membership()
            .unwrap()
            .peer_spkis();
        self.relay_member
            .endpoint_with_peers(vec![self.ca.der().clone()], pins)
    }
}

fn make_payload(length: usize, marker: &[u8], seed: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; length];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = ((index * seed + 11) % 251) as u8;
    }
    bytes[100..100 + marker.len()].copy_from_slice(marker);
    bytes
}

fn outer_endpoint(fixture: &Fixture, member: &Node) -> Endpoint {
    member.endpoint(vec![fixture.ca.der().clone()], &fixture.relay_member.spki())
}

fn inner_bridge_endpoint(fixture: &Fixture) -> Endpoint {
    fixture
        .bridge_member
        .endpoint(vec![fixture.ca.der().clone()], &fixture.device_inner.spki())
}

fn inner_device_endpoint(fixture: &Fixture) -> Endpoint {
    fixture.device_inner.endpoint(
        vec![fixture.ca.der().clone()],
        &fixture.bridge_member.spki(),
    )
}

#[tokio::test]
async fn loopback_relay_authenticates_registry_members_and_forwards_inner_tls() {
    let fixture = Fixture::new();
    let bridge_outer = outer_endpoint(&fixture, &fixture.bridge_member);
    let device_outer = outer_endpoint(&fixture, &fixture.device_member);
    let bridge_inner = inner_bridge_endpoint(&fixture);
    let server_inner = inner_device_endpoint(&fixture);
    let relay_pin = fixture.relay_member.spki();
    let bridge_pin = fixture.bridge_member.spki();
    let device_inner_pin = fixture.device_inner.spki();
    let stream_id = StreamId::new(77).unwrap();

    let relay = Relay::bind(
        "127.0.0.1:0".parse().unwrap(),
        fixture.relay_endpoint(),
        fixture.registry.clone(),
        NonZeroUsize::new(2).unwrap(),
    )
    .await
    .unwrap();
    let address = relay.local_addr().unwrap();
    let serve_task = tokio::spawn(relay.serve());

    let marker = b"adbwire-relay-opaque-marker";
    let payload = make_payload(32_000, marker, 29);
    let reply = make_payload(16_000, marker, 17);

    let transfer = async {
        let bridge_task = async {
            let stream = TcpStream::connect(address).await.unwrap();
            let mut outer = bridge_outer.connect_async(stream).await.unwrap();
            assert_eq!(outer.peer_spki(), relay_pin.as_slice());
            RouteRequest::bridge(fixture.device_id, stream_id)
                .write_to_async(&mut outer)
                .await
                .unwrap();
            outer.flush().await.unwrap();
            let mut inner = bridge_inner.connect_async(outer).await.unwrap();
            assert_eq!(inner.peer_spki(), device_inner_pin.as_slice());
            inner.write_all(&payload).await.unwrap();
            inner.flush().await.unwrap();
            let mut received = vec![0u8; reply.len()];
            inner.read_exact(&mut received).await.unwrap();
            assert_eq!(received, reply);
            let _ = inner.close().await;
        };
        let device_task = async {
            let stream = TcpStream::connect(address).await.unwrap();
            let mut outer = device_outer.connect_async(stream).await.unwrap();
            RouteRequest::device(fixture.device_id, stream_id)
                .write_to_async(&mut outer)
                .await
                .unwrap();
            outer.flush().await.unwrap();
            let mut inner = server_inner.accept_async(outer).await.unwrap();
            assert_eq!(inner.peer_spki(), bridge_pin.as_slice());
            let mut received = vec![0u8; payload.len()];
            inner.read_exact(&mut received).await.unwrap();
            assert_eq!(received, payload);
            inner.write_all(&reply).await.unwrap();
            inner.flush().await.unwrap();
            let _ = inner.close().await;
        };
        tokio::join!(bridge_task, device_task);
    };
    timeout(Duration::from_secs(10), transfer)
        .await
        .expect("relay transfer timed out");
    serve_task.abort();
    let _ = serve_task.await;
}

#[tokio::test]
async fn revocation_closes_active_route_and_blocks_new_members() {
    let fixture = Fixture::new();
    let bridge_outer = outer_endpoint(&fixture, &fixture.bridge_member);
    let device_outer = outer_endpoint(&fixture, &fixture.device_member);
    let bridge_inner = inner_bridge_endpoint(&fixture);
    let server_inner = inner_device_endpoint(&fixture);
    let stream_id = StreamId::new(78).unwrap();

    let relay = Relay::bind(
        "127.0.0.1:0".parse().unwrap(),
        fixture.relay_endpoint(),
        fixture.registry.clone(),
        NonZeroUsize::new(2).unwrap(),
    )
    .await
    .unwrap();
    let address = relay.local_addr().unwrap();
    let serve_task = tokio::spawn(relay.serve());

    let setup = async {
        let bridge_task = async {
            let stream = TcpStream::connect(address).await.unwrap();
            let mut outer = bridge_outer.connect_async(stream).await.unwrap();
            RouteRequest::bridge(fixture.device_id, stream_id)
                .write_to_async(&mut outer)
                .await
                .unwrap();
            outer.flush().await.unwrap();
            bridge_inner.connect_async(outer).await.unwrap()
        };
        let device_task = async {
            let stream = TcpStream::connect(address).await.unwrap();
            let mut outer = device_outer.connect_async(stream).await.unwrap();
            RouteRequest::device(fixture.device_id, stream_id)
                .write_to_async(&mut outer)
                .await
                .unwrap();
            outer.flush().await.unwrap();
            server_inner.accept_async(outer).await.unwrap()
        };
        tokio::join!(bridge_task, device_task)
    };
    let (mut bridge_channel, _device_channel) = timeout(Duration::from_secs(5), setup)
        .await
        .expect("initial route handshake timed out");

    fixture
        .registry
        .lock()
        .unwrap()
        .revoke(&fixture.device_member.spki())
        .unwrap();
    let closed = timeout(Duration::from_secs(2), async {
        let mut byte = [0u8; 1];
        bridge_channel.read(&mut byte).await
    })
    .await
    .expect("active route was not closed after revocation");
    assert!(matches!(closed, Ok(0) | Err(_)));

    fixture
        .registry
        .lock()
        .unwrap()
        .revoke(&fixture.bridge_member.spki())
        .unwrap();
    let rejected = timeout(Duration::from_secs(2), async {
        let stream = TcpStream::connect(address).await.unwrap();
        bridge_outer.connect_async(stream).await
    })
    .await
    .expect("rejected member handshake did not finish");
    assert!(rejected.is_err());

    serve_task.abort();
    let _ = serve_task.await;
}

#[tokio::test]
async fn bridge_can_fetch_device_inner_pin_from_registry() {
    let fixture = Fixture::new();
    let relay = Relay::bind(
        "127.0.0.1:0".parse().unwrap(),
        fixture.relay_endpoint(),
        fixture.registry.clone(),
        NonZeroUsize::new(2).unwrap(),
    )
    .await
    .unwrap();
    let address = relay.local_addr().unwrap();
    let serve_task = tokio::spawn(relay.serve());

    let stream = TcpStream::connect(address).await.unwrap();
    let bridge_outer = outer_endpoint(&fixture, &fixture.bridge_member);
    let mut outer = bridge_outer.connect_async(stream).await.unwrap();
    WireRequest::DeviceInnerSpki(fixture.device_id)
        .write_to_async(&mut outer)
        .await
        .unwrap();
    outer.flush().await.unwrap();
    let mut header = [0u8; 2];
    timeout(Duration::from_secs(2), outer.read_exact(&mut header))
        .await
        .unwrap()
        .unwrap();
    let length = usize::from(u16::from_be_bytes(header));
    let mut pin = vec![0u8; length];
    timeout(Duration::from_secs(2), outer.read_exact(&mut pin))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pin, fixture.device_inner.spki());

    let stream = TcpStream::connect(address).await.unwrap();
    let device_outer = outer_endpoint(&fixture, &fixture.device_member);
    let mut outer = device_outer.connect_async(stream).await.unwrap();
    WireRequest::DeviceInnerSpki(fixture.device_id)
        .write_to_async(&mut outer)
        .await
        .unwrap();
    outer.flush().await.unwrap();
    let denied = timeout(Duration::from_secs(2), outer.read_exact(&mut header)).await;
    assert!(matches!(denied, Ok(Err(_))));

    serve_task.abort();
    let _ = serve_task.await;
}

#[tokio::test]
async fn control_heartbeat_keeps_control_alive_then_missing_heartbeat_closes() {
    let fixture = Fixture::new();
    let relay = Relay::bind(
        "127.0.0.1:0".parse().unwrap(),
        fixture.relay_endpoint(),
        fixture.registry.clone(),
        NonZeroUsize::new(2).unwrap(),
    )
    .await
    .unwrap()
    .with_heartbeat_timeout(Duration::from_millis(200));
    let address = relay.local_addr().unwrap();
    let serve_task = tokio::spawn(relay.serve());

    let device_outer = outer_endpoint(&fixture, &fixture.device_member);
    let stream = TcpStream::connect(address).await.unwrap();
    let mut outer = device_outer.connect_async(stream).await.unwrap();
    WireRequest::Control(fixture.device_id)
        .write_to_async(&mut outer)
        .await
        .unwrap();
    outer.flush().await.unwrap();
    let mut ack = [0u8; 10];
    timeout(Duration::from_secs(2), outer.read_exact(&mut ack))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ack, [0u8; 10]);

    for _ in 0..4 {
        outer.write_all(&[CONTROL_HEARTBEAT]).await.unwrap();
        outer.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        let mut probe = [0u8; 1];
        let early = timeout(Duration::from_millis(20), outer.read(&mut probe)).await;
        assert!(
            early.is_err(),
            "control closed while heartbeats were flowing"
        );
    }

    let mut probe = [0u8; 1];
    let closed = timeout(Duration::from_secs(2), outer.read(&mut probe))
        .await
        .expect("control stayed open after heartbeats stopped");
    assert!(matches!(closed, Ok(0) | Err(_)));
    serve_task.abort();
    let _ = serve_task.await;
}

#[tokio::test]
async fn control_without_heartbeat_closes_after_timeout() {
    let fixture = Fixture::new();
    let relay = Relay::bind(
        "127.0.0.1:0".parse().unwrap(),
        fixture.relay_endpoint(),
        fixture.registry.clone(),
        NonZeroUsize::new(2).unwrap(),
    )
    .await
    .unwrap()
    .with_heartbeat_timeout(Duration::from_millis(120));
    let address = relay.local_addr().unwrap();
    let serve_task = tokio::spawn(relay.serve());

    let device_outer = outer_endpoint(&fixture, &fixture.device_member);
    let stream = TcpStream::connect(address).await.unwrap();
    let mut outer = device_outer.connect_async(stream).await.unwrap();
    WireRequest::Control(fixture.device_id)
        .write_to_async(&mut outer)
        .await
        .unwrap();
    outer.flush().await.unwrap();
    let mut ack = [0u8; 10];
    timeout(Duration::from_secs(2), outer.read_exact(&mut ack))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ack, [0u8; 10]);

    let mut probe = [0u8; 1];
    let closed = timeout(Duration::from_secs(2), outer.read(&mut probe))
        .await
        .expect("control stayed open without any heartbeat");
    assert!(matches!(closed, Ok(0) | Err(_)));
    serve_task.abort();
    let _ = serve_task.await;
}

#[tokio::test]
async fn silent_device_closes_route_but_heartbeat_or_traffic_keeps_it() {
    let fixture = Fixture::new();
    let limit = Duration::from_millis(400);
    let relay = Relay::bind(
        "127.0.0.1:0".parse().unwrap(),
        fixture.relay_endpoint(),
        fixture.registry.clone(),
        NonZeroUsize::new(2).unwrap(),
    )
    .await
    .unwrap()
    .with_heartbeat_timeout(limit);
    let address = relay.local_addr().unwrap();
    let serve_task = tokio::spawn(relay.serve());

    let device_outer = outer_endpoint(&fixture, &fixture.device_member);
    let bridge_outer = outer_endpoint(&fixture, &fixture.bridge_member);
    let stream = TcpStream::connect(address).await.unwrap();
    let mut control = device_outer.connect_async(stream).await.unwrap();
    WireRequest::Control(fixture.device_id)
        .write_to_async(&mut control)
        .await
        .unwrap();
    control.flush().await.unwrap();
    let mut ack = [0u8; 10];
    control.read_exact(&mut ack).await.unwrap();

    let stream_id = StreamId::new(79).unwrap();
    let stream = TcpStream::connect(address).await.unwrap();
    let mut bridge = bridge_outer.connect_async(stream).await.unwrap();
    RouteRequest::bridge(fixture.device_id, stream_id)
        .write_to_async(&mut bridge)
        .await
        .unwrap();
    bridge.flush().await.unwrap();
    let stream = TcpStream::connect(address).await.unwrap();
    let mut device = device_outer.connect_async(stream).await.unwrap();
    RouteRequest::device(fixture.device_id, stream_id)
        .write_to_async(&mut device)
        .await
        .unwrap();
    device.flush().await.unwrap();

    // An idle route outlives the limit while heartbeats arrive.
    let mut byte = [0u8; 1];
    for _ in 0..10 {
        control.write_all(&[CONTROL_HEARTBEAT]).await.unwrap();
        control.flush().await.unwrap();
        assert!(
            timeout(limit / 5, bridge.read(&mut byte)).await.is_err(),
            "idle route closed while heartbeats were flowing"
        );
    }

    // Device traffic alone also keeps it open, without any heartbeat.
    for _ in 0..10 {
        device.write_all(&[7]).await.unwrap();
        device.flush().await.unwrap();
        timeout(Duration::from_secs(2), bridge.read_exact(&mut byte))
            .await
            .unwrap()
            .expect("active route closed without heartbeats");
        assert_eq!(byte, [7]);
        tokio::time::sleep(limit / 5).await;
    }

    // Both device sockets stay open but silent, as behind a proxy. Bytes
    // from the bridge must not count as evidence that the device is alive.
    bridge.write_all(&[1]).await.unwrap();
    bridge.flush().await.unwrap();
    let closed = timeout(Duration::from_secs(2), bridge.read(&mut byte))
        .await
        .expect("route to a silent device stayed open");
    assert!(matches!(closed, Ok(0) | Err(_)));
    drop((control, device));
    serve_task.abort();
    let _ = serve_task.await;
}
