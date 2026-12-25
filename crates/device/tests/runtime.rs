use adbwire_bridge::{BridgeRuntime, BridgeStore};
use adbwire_device::{ControlStatus, DeviceRuntime, Error as DeviceError, RetryPolicy};
use adbwire_identity::{self, Role};
use adbwire_registry::{Enrollment, Registry};
use adbwire_relay::Relay;
use adbwire_route::{DeviceId, WireRequest};
use adbwire_transport::Endpoint;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose as Usage,
    IsCa, KeyPair, PKCS_ED25519, PublicKeyData,
};
use rustls_pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    num::NonZeroUsize,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{oneshot, watch},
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
            .redeem(&device_token, &device_member.spki(), 101)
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
    std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn payload(length: usize, marker: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0u8; length];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = ((index * 29 + 7) % 251) as u8;
    }
    bytes[100..100 + marker.len()].copy_from_slice(marker);
    bytes
}

#[tokio::test]
async fn device_control_and_bridge_forward_loopback_traffic_end_to_end() {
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

    let adb_listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let adb_address = adb_listener.local_addr().unwrap();
    let adb_task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = adb_listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                loop {
                    match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            if stream.write_all(&buffer[..read]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });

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
    let bridge_inner = fixture
        .bridge_member
        .endpoint(vec![fixture.ca.der().clone()], &fixture.device_inner.spki());
    let bridge_runtime =
        BridgeRuntime::from_endpoint(mapped, relay_address, bridge_outer, bridge_inner)
            .with_handshake_timeout(Duration::from_secs(5));
    let bridge_task = tokio::spawn(bridge_runtime.serve());

    let device_membership = fixture
        .device_member
        .endpoint(vec![fixture.ca.der().clone()], &fixture.relay_member.spki());
    let device_inner = fixture.device_inner.endpoint(
        vec![fixture.ca.der().clone()],
        &fixture.bridge_member.spki(),
    );
    let connector_calls = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&connector_calls);
    let relay_provider = Arc::new(move || {
        calls.fetch_add(1, Ordering::SeqCst);
        std::net::TcpStream::connect(relay_address).map_err(DeviceError::Io)
    });
    let connected = Arc::new(AtomicUsize::new(0));
    let connected_sink = Arc::clone(&connected);
    let device_runtime = DeviceRuntime::new(
        relay_address,
        fixture.device_id,
        device_membership,
        device_inner,
        adb_address,
    )
    .with_relay_provider(relay_provider)
    .with_authorizer(Arc::new(|_| true))
    .with_handshake_timeout(Duration::from_secs(5))
    .with_heartbeat_interval(Duration::from_millis(10))
    .with_control_status(Arc::new(move |status, _| {
        if status == ControlStatus::Connected {
            connected_sink.fetch_add(1, Ordering::SeqCst);
        }
    }));
    let (ready_sender, ready_receiver) = oneshot::channel();
    let device_task = tokio::spawn(device_runtime.run_with_ready(Some(ready_sender)));
    timeout(Duration::from_secs(5), ready_receiver)
        .await
        .expect("device control registration timed out")
        .unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(connected.load(Ordering::SeqCst), 1);

    let marker = b"adbwire-device-runtime-marker";
    for length in [8_000usize, 5_000, 20_000_000] {
        let payload = payload(length, marker);
        let exchange = async {
            let mut local = TcpStream::connect(loopback_address).await.unwrap();
            let (mut reader, mut writer) = local.split();
            let mut received = vec![0u8; payload.len()];
            let (sent, read) =
                tokio::join!(writer.write_all(&payload), reader.read_exact(&mut received));
            sent.unwrap();
            read.unwrap();
            assert!(received == payload, "payload of {length} bytes changed");
        };
        timeout(Duration::from_secs(20), exchange)
            .await
            .expect("end-to-end local exchange timed out");
    }

    assert!(connector_calls.load(Ordering::SeqCst) >= 3);
    device_task.abort();
    let _ = device_task.await;
    bridge_task.abort();
    let _ = bridge_task.await;
    relay_task.abort();
    let _ = relay_task.await;
    adb_task.abort();
    let _ = adb_task.await;
}

#[tokio::test]
async fn device_control_reconnects_with_backoff_after_disconnect() {
    let fixture = Fixture::new();
    let pins = fixture
        .registry
        .lock()
        .unwrap()
        .membership()
        .unwrap()
        .peer_spkis();
    let relay_endpoint = Arc::new(
        fixture
            .relay_member
            .endpoint_with_peers(vec![fixture.ca.der().clone()], pins),
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let relay_address = listener.local_addr().unwrap();
    let accepted = Arc::new(AtomicUsize::new(0));
    let registrations = Arc::new(AtomicUsize::new(0));
    let device_pin = fixture.device_member.spki();
    let device_id = fixture.device_id;
    let relay_task = {
        let relay_endpoint = Arc::clone(&relay_endpoint);
        let accepted = Arc::clone(&accepted);
        let registrations = Arc::clone(&registrations);
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let drop_first = accepted.fetch_add(1, Ordering::SeqCst) == 0;
                let endpoint = Arc::clone(&relay_endpoint);
                let registrations = Arc::clone(&registrations);
                let device_pin = device_pin.clone();
                tokio::spawn(async move {
                    if drop_first {
                        drop(stream);
                        return;
                    }
                    let Ok(mut channel) = endpoint
                        .accept_async_with_peers(stream, std::slice::from_ref(&device_pin))
                        .await
                    else {
                        return;
                    };
                    let Ok(WireRequest::Control(device)) =
                        WireRequest::read_from_async(&mut channel).await
                    else {
                        return;
                    };
                    if device != device_id {
                        return;
                    }
                    if channel.write_all(&[0u8; 10]).await.is_err()
                        || channel.flush().await.is_err()
                    {
                        return;
                    }
                    registrations.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                });
            }
        })
    };
    let device_membership = fixture
        .device_member
        .endpoint(vec![fixture.ca.der().clone()], &fixture.relay_member.spki());
    let device_inner = fixture.device_inner.endpoint(
        vec![fixture.ca.der().clone()],
        &fixture.bridge_member.spki(),
    );
    let statuses = Arc::new(StdMutex::new(Vec::new()));
    let status_sink = Arc::clone(&statuses);
    let runtime = DeviceRuntime::new(
        relay_address,
        fixture.device_id,
        device_membership,
        device_inner,
        SocketAddr::from((Ipv4Addr::LOCALHOST, 1)),
    )
    .with_retry_policy(RetryPolicy {
        initial: Duration::from_millis(10),
        max: Duration::from_millis(40),
    })
    .with_handshake_timeout(Duration::from_secs(2))
    .with_control_status(Arc::new(move |status, _| {
        status_sink.lock().unwrap().push(status);
    }));
    let (shutdown, shutdown_rx) = watch::channel(false);
    let (ready_sender, ready_receiver) = oneshot::channel();
    let device_task = tokio::spawn(runtime.run_cancellable(Some(ready_sender), shutdown_rx));
    timeout(Duration::from_secs(5), ready_receiver)
        .await
        .expect("device did not reconnect after the dropped connection")
        .unwrap();
    timeout(Duration::from_secs(5), async {
        while registrations.load(Ordering::SeqCst) < 3 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("device did not reconnect after control disconnects");
    assert!(accepted.load(Ordering::SeqCst) >= 4);
    shutdown.send(true).unwrap();
    let result = timeout(Duration::from_secs(5), device_task)
        .await
        .expect("device runtime did not stop")
        .unwrap();
    assert!(result.is_ok());
    let observed = statuses.lock().unwrap().clone();
    assert_eq!(observed.first(), Some(&ControlStatus::Connecting));
    assert!(observed.contains(&ControlStatus::Connected));
    assert!(observed.contains(&ControlStatus::Reconnecting));
    assert_eq!(observed.last(), Some(&ControlStatus::Stopped));
    relay_task.abort();
    let _ = relay_task.await;
}
