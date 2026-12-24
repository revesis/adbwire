use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose as Usage,
    IsCa, KeyPair, PKCS_ED25519, PublicKeyData,
};
use rustls_pki_types::PrivatePkcs8KeyDer;
use std::path::PathBuf;
use std::{
    fs,
    io::Write,
    os::unix::{
        fs::{PermissionsExt, symlink},
        net::{UnixListener, UnixStream},
    },
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tempfile::tempdir;

const BIN: &str = env!("CARGO_BIN_EXE_adbwire");
const SERVER: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../config/examples/server.toml"
);
const BRIDGE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../config/examples/bridge.toml"
);

fn command(root: &Path, config: &str) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(["server", "--config", config, "--runtime-dir"])
        .arg(root.join("run"))
        .arg("--data-dir")
        .arg(root.join("data"));
    cmd
}

fn status(root: &Path) -> serde_json::Value {
    let out = Command::new(BIN)
        .args(["admin", "status", "--json", "--runtime-dir"])
        .arg(root.join("run"))
        .output()
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["ok"], out.status.success());
    json
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(root: &Path) -> Server {
    let mut child = Server(command(root, SERVER).stderr(Stdio::null()).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(child.0.try_wait().unwrap().is_none(), "early server exit");
        if root.join("run/admin.sock").exists() && status(root)["status"]["pid"] == child.0.id() {
            return child;
        }
        assert!(Instant::now() < deadline, "startup timed out");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn shutdown_cleanup_restart_and_persistence() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for (i, signal) in ["-TERM", "-INT"].iter().enumerate() {
        let mut server = start(root);
        for (file, mode) in [
            ("run", 0o700),
            ("run/admin.sock", 0o600),
            ("data", 0o700),
            ("data/adbwire.db", 0o600),
            ("data/registry", 0o700),
            ("data/registry/registry.db", 0o600),
        ] {
            assert_eq!(
                fs::metadata(root.join(file)).unwrap().permissions().mode() & 0o777,
                mode
            );
        }
        let health = status(root);
        assert_eq!(health["status"]["starts"], i + 1);
        assert_eq!(health["status"]["relay_active"], false);
        assert!(
            Command::new("kill")
                .arg(signal)
                .arg(server.0.id().to_string())
                .status()
                .unwrap()
                .success()
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while server.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(20));
        }
        assert!(server.0.wait().unwrap().success());
        assert!(!root.join("run/admin.sock").exists());
        assert_eq!(status(root)["error"], "admin");
    }
}

fn admin_json(root: &Path, args: &[&str]) -> (bool, serde_json::Value) {
    let mut command = Command::new(BIN);
    command.arg("admin").args(args).arg("--json");
    command.arg("--runtime-dir").arg(root.join("run"));
    let out = command.output().unwrap();
    assert!(out.stderr.is_empty());
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["ok"], out.status.success());
    (out.status.success(), json)
}

fn decode_hex(value: &str) -> Vec<u8> {
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
        .collect()
}

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn admin_socket_manages_registry_invitations_and_revocation() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let server = start(root);

    let (ok, invite) = admin_json(root, &["invite", "--role", "bridge", "--ttl", "60"]);
    assert!(ok);
    assert_eq!(invite["role"], "bridge");
    let token_hex = invite["token"].as_str().unwrap();
    assert_eq!(token_hex.len(), 64);

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 1;
    let token =
        adbwire_registry::EnrollmentToken::from_bytes(decode_hex(token_hex).try_into().unwrap());
    let peer = vec![0xef; 44];
    let mut registry = adbwire_registry::Registry::open(&root.join("data/registry")).unwrap();
    registry.redeem(&token, &peer, now).unwrap();
    drop(registry);

    let (ok, list) = admin_json(root, &["list"]);
    assert!(ok);
    assert_eq!(list["members"][0]["peer_spki"], encode_hex(&peer));
    assert_eq!(list["members"][0]["revoked"], false);

    let peer_hex = encode_hex(&peer);
    let (ok, revoked) = admin_json(root, &["revoke", "--peer-spki", &peer_hex]);
    assert!(ok);
    assert_eq!(revoked["revoked"], true);

    let (_, list) = admin_json(root, &["list"]);
    assert_eq!(list["members"][0]["revoked"], true);
    assert_eq!(status(root)["status"]["relay_active"], false);
    drop(server);
}

fn relay_material(root: &Path) -> (PathBuf, PathBuf, PathBuf, Vec<u8>) {
    let key_dir = root.join("identity");
    adbwire_identity::init(&key_dir, adbwire_identity::Role::Server).unwrap();
    let der = adbwire_identity::load_pkcs8(&key_dir, adbwire_identity::Role::Server).unwrap();
    let key = KeyPair::from_pkcs8_der_and_sign_algo(
        &PrivatePkcs8KeyDer::from(der.as_slice()),
        &PKCS_ED25519,
    )
    .unwrap();
    let mut ca_params = CertificateParams::default();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "Ephemeral test root");
    let ca = CertifiedIssuer::self_signed(ca_params, KeyPair::generate_for(&PKCS_ED25519).unwrap())
        .unwrap();
    let mut params = CertificateParams::new(vec!["relay.test".into()]).unwrap();
    params
        .distinguished_name
        .push(DnType::CommonName, "relay.test");
    params.extended_key_usages = vec![Usage::ServerAuth];
    let cert = params.signed_by(&key, &ca).unwrap().der().clone();
    let cert_path = root.join("relay.der");
    let ca_path = root.join("ca.der");
    let pin = key.subject_public_key_info();
    fs::write(&cert_path, cert.as_ref()).unwrap();
    fs::write(&ca_path, ca.der().as_ref()).unwrap();
    (key_dir, cert_path, ca_path, pin)
}

#[test]
fn server_starts_loopback_relay_and_reports_address() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let (identity_dir, certificate, root_ca, _) = relay_material(root);
    let mut child = Server(
        command(root, SERVER)
            .args(["--relay-bind", "127.0.0.1:0", "--identity-dir"])
            .arg(&identity_dir)
            .arg("--relay-cert")
            .arg(&certificate)
            .arg("--relay-ca")
            .arg(&root_ca)
            .args(["--relay-server-name", "relay.test"])
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(child.0.try_wait().unwrap().is_none(), "early server exit");
        if root.join("run/admin.sock").exists() {
            let health = status(root);
            if health["status"]["pid"] == child.0.id() {
                assert_eq!(health["status"]["relay_active"], true);
                let address = health["status"]["relay_address"].as_str().unwrap();
                assert!(address.starts_with("127.0.0.1:"));
                assert!(!address.ends_with(":0"));
                break;
            }
        }
        assert!(Instant::now() < deadline, "startup timed out");
        thread::sleep(Duration::from_millis(20));
    }
    let (ok, list) = admin_json(root, &["list"]);
    assert!(ok);
    assert_eq!(list["members"].as_array().unwrap().len(), 0);
    drop(child);
}

#[test]
fn admin_enrollment_issues_device_bundle_from_one_command() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let pki_dir = root.join("pki");
    adbwire_pki::Pki::init(&pki_dir).unwrap();
    let mut command = command(root, SERVER);
    command.arg("--pki-dir").arg(&pki_dir).stderr(Stdio::null());
    let mut child = Server(command.spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(child.0.try_wait().unwrap().is_none(), "early server exit");
        if root.join("run/admin.sock").exists() && status(root)["status"]["pid"] == child.0.id() {
            break;
        }
        assert!(Instant::now() < deadline, "startup timed out");
        thread::sleep(Duration::from_millis(20));
    }
    let output = root.join("bundle");
    let device_id = "22".repeat(32);
    let relay_pin = "aa".repeat(44);
    let bridge_pin = "bb".repeat(44);
    let out = Command::new(BIN)
        .args(["device-enroll", "--output"])
        .arg(&output)
        .args(["--device-id", &device_id, "--relay", "127.0.0.1:17443"])
        .args([
            "--relay-server-name",
            "relay.test",
            "--relay-pin",
            &relay_pin,
        ])
        .args([
            "--device-server-name",
            "device.test",
            "--bridge-pin",
            &bridge_pin,
        ])
        .arg("--json")
        .arg("--runtime-dir")
        .arg(root.join("run"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["ok"], true);
    let membership_spki = json["membership_spki"].as_str().unwrap();
    for file in [
        "membership/bridge.key",
        "inner/server.key",
        "membership.der",
        "inner.der",
        "ca.der",
        "device-agent.json",
    ] {
        assert!(output.join(file).is_file(), "missing {file}");
    }
    let config: serde_json::Value =
        serde_json::from_slice(&fs::read(output.join("device-agent.json")).unwrap()).unwrap();
    assert_eq!(config["relay"], "127.0.0.1:17443");
    assert_eq!(config["device_id"], device_id);
    assert_eq!(
        config["bridge_pin"], bridge_pin,
        "device config must carry bridge pin"
    );
    let (ok, list) = admin_json(root, &["list"]);
    assert!(ok);
    let members = list["members"].as_array().unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0]["role"], "device");
    assert_eq!(members[0]["peer_spki"], membership_spki);
    assert_eq!(members[0]["revoked"], false);
    drop(child);
}

#[test]
fn network_enrollment_issues_certificates_over_server_authenticated_tls() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let (identity_dir, certificate, root_ca, server_pin) = relay_material(root);
    let pki_dir = root.join("pki");
    adbwire_pki::Pki::init(&pki_dir).unwrap();
    let enroll_port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut command = command(root, SERVER);
    command
        .args(["--relay-bind", "127.0.0.1:0", "--identity-dir"])
        .arg(&identity_dir)
        .arg("--relay-cert")
        .arg(&certificate)
        .arg("--relay-ca")
        .arg(&root_ca)
        .args(["--relay-server-name", "relay.test", "--pki-dir"])
        .arg(&pki_dir)
        .arg("--enroll-bind")
        .arg(format!("127.0.0.1:{enroll_port}"))
        .stderr(Stdio::null());
    let mut child = Server(command.spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(child.0.try_wait().unwrap().is_none(), "early server exit");
        if root.join("run/admin.sock").exists() && status(root)["status"]["pid"] == child.0.id() {
            break;
        }
        assert!(Instant::now() < deadline, "startup timed out");
        thread::sleep(Duration::from_millis(20));
    }
    let device_id = "22".repeat(32);
    let (_, invite) = admin_json(
        root,
        &[
            "invite",
            "--role",
            "device",
            "--device-id",
            &device_id,
            "--ttl",
            "120",
        ],
    );
    let token = decode_hex(invite["token"].as_str().unwrap());
    let membership_dir = root.join("device-membership");
    let inner_dir = root.join("device-inner");
    adbwire_identity::init(&membership_dir, adbwire_identity::Role::Bridge).unwrap();
    adbwire_identity::init(&inner_dir, adbwire_identity::Role::Server).unwrap();
    let membership_csr = adbwire_pki::make_request(
        &membership_dir,
        adbwire_identity::Role::Bridge,
        "device.test",
        adbwire_pki::UsageKind::Client,
    )
    .unwrap();
    let inner_csr = adbwire_pki::make_request(
        &inner_dir,
        adbwire_identity::Role::Server,
        "device.test",
        adbwire_pki::UsageKind::Server,
    )
    .unwrap();
    let ca_der = rustls_pki_types::CertificateDer::from(fs::read(&root_ca).unwrap());
    let bundle = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(adbwire_enroll::enroll(
            format!("127.0.0.1:{enroll_port}").parse().unwrap(),
            vec![ca_der],
            "relay.test",
            &server_pin,
            &adbwire_enroll::EnrollPayload {
                token,
                device_id: [0x22; 32],
                device_name: "device.test".into(),
                membership_csr,
                inner_csr,
            },
        ))
        .unwrap();
    assert!(!bundle.membership_certificate.is_empty());
    assert!(!bundle.inner_certificate.is_empty());
    assert!(!bundle.ca_certificate.is_empty());
    let (ok, list) = admin_json(root, &["list"]);
    assert!(ok);
    assert_eq!(list["members"][0]["role"], "device");
    assert_eq!(
        list["members"][0]["peer_spki"],
        encode_hex(&bundle.membership_spki)
    );
    drop(child);
}

#[test]
fn server_rejects_non_loopback_relay_bind() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let (identity_dir, certificate, root_ca, _) = relay_material(root);
    let output = command(root, SERVER)
        .args(["--relay-bind", "0.0.0.0:0", "--identity-dir"])
        .arg(&identity_dir)
        .arg("--relay-cert")
        .arg(&certificate)
        .arg("--relay-ca")
        .arg(&root_ca)
        .args(["--relay-server-name", "relay.test"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!root.join("run/admin.sock").exists());
}

#[test]
fn concurrent_clients_and_duplicate_instance() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let first = start(root);
    let mut stalled = UnixStream::connect(root.join("run/admin.sock")).unwrap();
    stalled.write_all(b"s").unwrap();
    assert!(!command(root, SERVER).output().unwrap().status.success());
    assert_eq!(status(root)["status"]["pid"], first.0.id());
}

#[test]
fn refuses_insecure_directory_and_unexpected_files() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    assert!(!command(root, BRIDGE).output().unwrap().status.success());
    assert!(!root.join("run").exists());
    let dir = root.join("run");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!command(root, SERVER).output().unwrap().status.success());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = dir.join("admin.sock");
    fs::write(&socket, "keep").unwrap();
    assert!(!command(root, SERVER).output().unwrap().status.success());
    assert_eq!(fs::read_to_string(&socket).unwrap(), "keep");
    fs::remove_file(&socket).unwrap();
    symlink(root.join("missing"), &socket).unwrap();
    assert!(!command(root, SERVER).output().unwrap().status.success());
    assert!(socket.is_symlink());
}

#[test]
fn reclaims_a_stale_socket_but_not_a_live_one() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("run");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let addr = dir.join("admin.sock");
    let other = UnixListener::bind(&addr).unwrap();
    assert!(!command(root, SERVER).output().unwrap().status.success());
    drop(other);
    let _server = start(root);
    assert_eq!(status(root)["status"]["starts"], 1);
}

#[test]
fn server_profile_starts_relay_from_relative_paths() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let _ = relay_material(root);
    fs::copy(SERVER, root.join("server.toml")).unwrap();
    let profile = root.join("server-profile.json");
    fs::write(
        &profile,
        serde_json::json!({
            "config": "server.toml",
            "runtime_dir": "run",
            "data_dir": "data",
            "relay_bind": "127.0.0.1:0",
            "identity_dir": "identity",
            "relay_cert": "relay.der",
            "relay_ca": "ca.der",
            "relay_server_name": "relay.test"
        })
        .to_string(),
    )
    .unwrap();
    let mut child = Server(
        Command::new(BIN)
            .args(["server", "--profile"])
            .arg(&profile)
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(child.0.try_wait().unwrap().is_none(), "early server exit");
        if root.join("run/admin.sock").exists() && status(root)["status"]["pid"] == child.0.id() {
            assert_eq!(status(root)["status"]["relay_active"], true);
            break;
        }
        assert!(Instant::now() < deadline, "startup timed out");
        thread::sleep(Duration::from_millis(20));
    }
    drop(child);
}
