use adbwire_identity::{self, Role};
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose as Usage,
    IsCa, KeyPair, PKCS_ED25519,
};
use rustls_pki_types::PrivatePkcs8KeyDer;
use std::{
    fs,
    net::{Ipv4Addr, TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::tempdir;

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn bridge_command_binds_persistent_loopback_port_with_development_certificates() {
    let temporary = tempdir().unwrap();
    let root = temporary.path();
    let identity_dir = root.join("identity");
    adbwire_identity::init(&identity_dir, Role::Bridge).unwrap();
    let der = adbwire_identity::load_pkcs8(&identity_dir, Role::Bridge).unwrap();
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
    params.extended_key_usages = vec![Usage::ClientAuth];
    let cert = params.signed_by(&key, &ca).unwrap().der().clone();
    let cert_path = root.join("bridge.der");
    let ca_path = root.join("ca.der");
    fs::write(&cert_path, cert.as_ref()).unwrap();
    fs::write(&ca_path, ca.der().as_ref()).unwrap();

    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config_path = root.join("bridge.toml");
    fs::write(
        &config_path,
        format!(
            "version = 1\n[bridge]\nrelay = \"127.0.0.1:9\"\nbind = \"127.0.0.1\"\nfirst_port = {port}\n[transport]\nmode = \"tcp\"\n"
        ),
    )
    .unwrap();
    let data_dir = root.join("bridge-data");
    let pin = "aa".repeat(44);
    let device_id = "11".repeat(32);
    let mut child = Process(
        Command::new(env!("CARGO_BIN_EXE_adbwire"))
            .args(["bridge", "--config"])
            .arg(&config_path)
            .arg("--data-dir")
            .arg(&data_dir)
            .arg("--identity-dir")
            .arg(&identity_dir)
            .arg("--certificate")
            .arg(&cert_path)
            .arg("--root")
            .arg(&ca_path)
            .args(["--relay-server-name", "relay.test", "--relay-pin", &pin])
            .args(["--device-id", &device_id, "--device-pin", &pin])
            .args(["--device-server-name", "relay.test", "--alias", "phone"])
            .args(["--port", &port.to_string()])
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(child.0.try_wait().unwrap().is_none(), "bridge exited early");
        if TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "bridge did not bind loopback port"
        );
        thread::sleep(Duration::from_millis(20));
    }
    assert!(child.0.try_wait().unwrap().is_none());
    assert_eq!(
        fs::metadata(data_dir.join("bridge.db"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    drop(child);

    let devices = Command::new(env!("CARGO_BIN_EXE_adbwire"))
        .args(["devices", "--data-dir"])
        .arg(&data_dir)
        .arg("--json")
        .output()
        .unwrap();
    assert!(devices.status.success());
    let devices_json: serde_json::Value = serde_json::from_slice(&devices.stdout).unwrap();
    assert_eq!(devices_json["devices"][0]["alias"], "phone");
    assert_eq!(
        devices_json["devices"][0]["endpoint"],
        format!("127.0.0.1:{port}")
    );

    let endpoint = Command::new(env!("CARGO_BIN_EXE_adbwire"))
        .args(["endpoint", "--data-dir"])
        .arg(&data_dir)
        .args(["phone", "--json"])
        .output()
        .unwrap();
    assert!(endpoint.status.success());
    let endpoint_json: serde_json::Value = serde_json::from_slice(&endpoint.stdout).unwrap();
    assert_eq!(endpoint_json["endpoint"], format!("127.0.0.1:{port}"));

    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let fake = bin.join("adb");
    fs::write(
        &fake,
        r#"#!/bin/sh
printf '%s\n' "$@"
exit 7
"#,
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new(env!("CARGO_BIN_EXE_adbwire"))
        .env("PATH", path)
        .args(["adb", "--data-dir"])
        .arg(&data_dir)
        .args(["phone", "shell", "echo", "hi"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(7));
    let lines: Vec<_> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        lines,
        vec![
            "-s".to_string(),
            format!("127.0.0.1:{port}"),
            "shell".to_string(),
            "echo".to_string(),
            "hi".to_string()
        ]
    );
}

#[test]
fn bridge_profile_loads_relative_paths() {
    let temporary = tempdir().unwrap();
    let root = temporary.path();
    let identity_dir = root.join("identity");
    adbwire_identity::init(&identity_dir, Role::Bridge).unwrap();
    let der = adbwire_identity::load_pkcs8(&identity_dir, Role::Bridge).unwrap();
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
    params.extended_key_usages = vec![Usage::ClientAuth];
    let cert = params.signed_by(&key, &ca).unwrap().der().clone();
    fs::write(root.join("bridge.der"), cert.as_ref()).unwrap();
    fs::write(root.join("ca.der"), ca.der().as_ref()).unwrap();

    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    fs::write(
        root.join("bridge.toml"),
        format!(
            "version = 1\n[bridge]\nrelay = \"127.0.0.1:9\"\nbind = \"127.0.0.1\"\nfirst_port = {port}\n[transport]\nmode = \"tcp\"\n"
        ),
    )
    .unwrap();
    let data_dir = root.join("bridge-data");
    let pin = "aa".repeat(44);
    let device_id = "11".repeat(32);
    let profiles = root.join("profiles");
    fs::create_dir(&profiles).unwrap();
    let profile = profiles.join("bridge-profile.json");
    fs::write(
        &profile,
        serde_json::json!({
            "config": "../bridge.toml",
            "data_dir": "../bridge-data",
            "identity_dir": "../identity",
            "certificate": "../bridge.der",
            "root": "../ca.der",
            "relay_server_name": "relay.test",
            "relay_pin": pin,
            "device_id": device_id,
            "device_pin": pin,
            "device_server_name": "relay.test",
            "port": port
        })
        .to_string(),
    )
    .unwrap();
    let mut child = Process(
        Command::new(env!("CARGO_BIN_EXE_adbwire"))
            .args(["bridge", "--profile"])
            .arg(&profile)
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(child.0.try_wait().unwrap().is_none(), "bridge exited early");
        if TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_ok() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "profile bridge did not bind loopback port"
        );
        thread::sleep(Duration::from_millis(20));
    }
    drop(child);

    let devices = Command::new(env!("CARGO_BIN_EXE_adbwire"))
        .args(["devices", "--data-dir"])
        .arg(&data_dir)
        .arg("--json")
        .output()
        .unwrap();
    assert!(devices.status.success());
    let devices_json: serde_json::Value = serde_json::from_slice(&devices.stdout).unwrap();
    assert_eq!(devices_json["devices"][0]["alias"], "device");
    assert_eq!(
        devices_json["devices"][0]["endpoint"],
        format!("127.0.0.1:{port}")
    );
}

#[test]
fn tcpip_command_persists_port_switches_and_verifies_reconnect() {
    let temporary = tempdir().unwrap();
    let root = temporary.path();
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let device = adbwire_bridge::BridgeDeviceId::from_bytes([0x22; 32]).unwrap();
    let data_dir = root.join("bridge-data");
    {
        let mut store = adbwire_bridge::BridgeStore::open(&data_dir).unwrap();
        let endpoint = store
            .endpoint(
                device,
                "phone2",
                Some(port),
                Ipv4Addr::LOCALHOST.into(),
                port,
            )
            .unwrap();
        drop(endpoint);
    }
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let fake = bin.join("adb");
    fs::write(
        &fake,
        r#"#!/bin/sh
{
  printf 'CALL'
  for arg in "$@"; do printf ' <%s>' "$arg"; done
  printf '\n'
} >> "$ADB_LOG"
case "$*" in
  *"shell run-as dev.adbwire.adbwire"*) printf '5557\n'; exit 0 ;;
  *"getprop service.adb.tcp.port"*) printf '5557\n'; exit 0 ;;
  *"tcpip 5557"*) printf 'restarting in TCP mode port: 5557\n'; exit 0 ;;
  *"disconnect 127.0.0.1:"*) exit 0 ;;
  *"connect 127.0.0.1:"*) printf 'connected\n'; exit 0 ;;
  *"get-state"*) printf 'device\n'; exit 0 ;;
  *) printf 'unexpected adb invocation: %s\n' "$*" >&2; exit 99 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let log = root.join("adb.log");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new(env!("CARGO_BIN_EXE_adbwire"))
        .env("PATH", path)
        .env("ADB_LOG", &log)
        .args(["tcpip", "--data-dir"])
        .arg(&data_dir)
        .args(["--port", "5557", "--json", "phone2"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["alias"], "phone2");
    assert_eq!(value["port"], 5557);
    assert_eq!(value["endpoint"], format!("127.0.0.1:{port}"));
    assert_eq!(value["device_id"], "22".repeat(32));

    let log = fs::read_to_string(log).unwrap();
    let calls: Vec<&str> = log.lines().collect();
    assert!(calls[0].contains(&format!("<127.0.0.1:{port}> <get-state>")));
    assert!(calls[1].contains("<shell> <run-as dev.adbwire.adbwire sh -c"));
    assert!(calls[1].contains("echo 5557"));
    let persist = calls
        .iter()
        .position(|call| call.contains("local-adbd-port"))
        .unwrap();
    let switch = calls
        .iter()
        .position(|call| call.contains(&format!("<127.0.0.1:{port}> <tcpip> <5557>")))
        .unwrap();
    let disconnect = calls
        .iter()
        .position(|call| *call == format!("CALL <disconnect> <127.0.0.1:{port}>"))
        .unwrap();
    assert!(persist < switch);
    assert!(switch < disconnect);
    assert!(
        calls
            .iter()
            .any(|call| { *call == format!("CALL <connect> <127.0.0.1:{port}>") })
    );
    assert!(
        calls
            .last()
            .unwrap()
            .contains("getprop service.adb.tcp.port")
    );
}

#[test]
fn tcpip_command_fails_before_restart_when_debug_app_write_fails() {
    let temporary = tempdir().unwrap();
    let root = temporary.path();
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let device = adbwire_bridge::BridgeDeviceId::from_bytes([0x33; 32]).unwrap();
    let data_dir = root.join("bridge-data");
    {
        let mut store = adbwire_bridge::BridgeStore::open(&data_dir).unwrap();
        let endpoint = store
            .endpoint(
                device,
                "phone2",
                Some(port),
                Ipv4Addr::LOCALHOST.into(),
                port,
            )
            .unwrap();
        drop(endpoint);
    }
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let fake = bin.join("adb");
    fs::write(
        &fake,
        r#"#!/bin/sh
{
  printf 'CALL'
  for arg in "$@"; do printf ' <%s>' "$arg"; done
  printf '\n'
} >> "$ADB_LOG"
case "$*" in
  *"shell run-as dev.adbwire.adbwire"*) printf 'run-as: package not debuggable\n' >&2; exit 1 ;;
  *"get-state"*) printf 'device\n'; exit 0 ;;
  *) printf 'unexpected adb invocation: %s\n' "$*" >&2; exit 99 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let log = root.join("adb.log");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new(env!("CARGO_BIN_EXE_adbwire"))
        .env("PATH", path)
        .env("ADB_LOG", &log)
        .args(["tcpip", "--data-dir"])
        .arg(&data_dir)
        .args(["--json", "phone2"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"], "tcpip_app");
    let log = fs::read_to_string(log).unwrap();
    assert!(log.contains("<shell> <run-as dev.adbwire.adbwire sh -c"));
    assert!(!log.contains("tcpip> <5555>"));
}
