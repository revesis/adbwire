use adbwire_bridge::{BridgeRuntime, BridgeStore, resolve_device_pin};
use adbwire_identity::{self, Role};
use adbwire_registry::{Enrollment, Registry};
use adbwire_relay::Relay;
use adbwire_route::{DeviceId, RouteRequest, StreamId};
use adbwire_transport::Endpoint;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose as Usage,
    IsCa, KeyPair, PKCS_ED25519, PublicKeyData,
};
use rustls_pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::{
    net::{IpAddr, Ipv4Addr, TcpListener},
    num::NonZeroUsize,
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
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
    base: tempfile::TempDir,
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
        let base = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(&base.path().join("registry")).unwrap();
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
            base,
            ca,
            relay_member,
            bridge_member,
            device_member,
            device_inner,
            device_id,
            registry: Arc::new(StdMutex::new(registry)),
        }
    }
}

fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn payload(length: usize, marker: &[u8], seed: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; length];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = ((index * seed + 7) % 251) as u8;
    }
    bytes[100..100 + marker.len()].copy_from_slice(marker);
    bytes
}

#[tokio::test]
async fn bridge_forwards_local_connections_over_relay_and_end_to_end_tls() {
    let fixture = Fixture::new();
    let pins = fixture
        .registry
        .lock()
        .unwrap()
        .membership()
        .unwrap()
        .peer_spkis();
    let relay_endpoint = fixture
        .relay_member
        .endpoint_with_peers(vec![fixture.ca.der().clone()], pins);
    let relay = Relay::bind(
        "127.0.0.1:0".parse().unwrap(),
        relay_endpoint,
        fixture.registry.clone(),
        NonZeroUsize::new(2).unwrap(),
    )
    .await
    .unwrap();
    let relay_address = relay.local_addr().unwrap();
    let relay_task = tokio::spawn(relay.serve());

    let mut store = BridgeStore::open(&fixture.base.path().join("bridge")).unwrap();
    let mapped = store
        .endpoint(
            fixture.device_id,
            "phone",
            None,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            free_port(),
        )
        .unwrap();
    let loopback_address = mapped.local_addr().unwrap();
    let bridge_outer = fixture
        .bridge_member
        .endpoint(vec![fixture.ca.der().clone()], &fixture.relay_member.spki());
    let resolved = resolve_device_pin(relay_address, &bridge_outer, fixture.device_id)
        .await
        .unwrap();
    assert_eq!(resolved, fixture.device_inner.spki());
    let bridge_inner = fixture
        .bridge_member
        .endpoint(vec![fixture.ca.der().clone()], &fixture.device_inner.spki());
    let runtime = BridgeRuntime::from_endpoint(mapped, relay_address, bridge_outer, bridge_inner)
        .with_handshake_timeout(Duration::from_secs(5));
    let runtime_task = tokio::spawn(runtime.serve());

    let marker = b"adbwire-bridge-runtime-marker";
    let payload_a = payload(8_000, marker, 13);
    let reply_a = payload(4_000, marker, 17);
    let payload_b = payload(6_000, marker, 19);
    let reply_b = payload(3_000, marker, 23);

    for (stream_number, payload, reply) in [(1u64, payload_a, reply_a), (2u64, payload_b, reply_b)]
    {
        let exchange = async {
            let local_task = async {
                let mut local = TcpStream::connect(loopback_address).await.unwrap();
                local.write_all(&payload).await.unwrap();
                local.flush().await.unwrap();
                let mut received = vec![0u8; reply.len()];
                local.read_exact(&mut received).await.unwrap();
                assert_eq!(received, reply);
            };
            let device_task = async {
                let device_outer = fixture
                    .device_member
                    .endpoint(vec![fixture.ca.der().clone()], &fixture.relay_member.spki());
                let device_server = fixture.device_inner.endpoint(
                    vec![fixture.ca.der().clone()],
                    &fixture.bridge_member.spki(),
                );
                let stream = TcpStream::connect(relay_address).await.unwrap();
                let mut outer = device_outer.connect_async(stream).await.unwrap();
                RouteRequest::device(fixture.device_id, StreamId::new(stream_number).unwrap())
                    .write_to_async(&mut outer)
                    .await
                    .unwrap();
                outer.flush().await.unwrap();
                let mut inner = device_server.accept_async(outer).await.unwrap();
                let mut received = vec![0u8; payload.len()];
                inner.read_exact(&mut received).await.unwrap();
                assert_eq!(received, payload);
                inner.write_all(&reply).await.unwrap();
                inner.flush().await.unwrap();
                let _ = inner.close().await;
            };
            tokio::join!(device_task, local_task);
        };
        timeout(Duration::from_secs(5), exchange)
            .await
            .expect("bridge forwarding timed out");
    }

    runtime_task.abort();
    let _ = runtime_task.await;
    relay_task.abort();
    let _ = relay_task.await;
}
