use adbwire_identity::{self, Role};
use adbwire_relay::Relay;
use adbwire_route::{DeviceId, Membership, RouteRequest, StreamId};
use adbwire_transport::Endpoint;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose as Usage,
    IsCa, KeyPair, PKCS_ED25519, PublicKeyData,
};
use rustls_pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::num::NonZeroUsize;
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

fn make_payload(length: usize, marker: &[u8], seed: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; length];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = ((index * seed + 11) % 251) as u8;
    }
    bytes[100..100 + marker.len()].copy_from_slice(marker);
    bytes
}

#[tokio::test]
async fn loopback_relay_authenticates_members_and_forwards_inner_tls() {
    let ca = authority();
    let relay_member = Node::new(&ca, Role::Server);
    let bridge_member = Node::new(&ca, Role::Bridge);
    let device_member = Node::new(&ca, Role::Bridge);
    let device_inner = Node::new(&ca, Role::Server);
    let device_id = DeviceId::from_bytes([5; 32]).unwrap();
    let stream_id = StreamId::new(77).unwrap();

    let mut membership = Membership::new();
    membership.add_bridge(bridge_member.spki()).unwrap();
    membership
        .add_device(device_member.spki(), device_id)
        .unwrap();
    let relay_endpoint =
        relay_member.endpoint_with_peers(vec![ca.der().clone()], membership.peer_spkis());
    let bridge_outer = bridge_member.endpoint(vec![ca.der().clone()], &relay_member.spki());
    let device_outer = device_member.endpoint(vec![ca.der().clone()], &relay_member.spki());
    let bridge_inner = bridge_member.endpoint(vec![ca.der().clone()], &device_inner.spki());
    let server_inner = device_inner.endpoint(vec![ca.der().clone()], &bridge_member.spki());
    let relay_pin = relay_member.spki();
    let bridge_pin = bridge_member.spki();
    let device_inner_pin = device_inner.spki();

    let relay = Relay::bind(
        "127.0.0.1:0".parse().unwrap(),
        relay_endpoint,
        membership,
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
            RouteRequest::bridge(device_id, stream_id)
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
            RouteRequest::device(device_id, stream_id)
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
