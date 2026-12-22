use adbwire_identity::{self, Role};
use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};
use tempfile::tempdir;

fn call(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_adbwire"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn pki_cli_issues_certificates_and_writes_device_config() {
    let temporary = tempdir().unwrap();
    let root = temporary.path();
    let pki_dir = root.join("pki");
    let pki_arg = pki_dir.display().to_string();
    let init = call(&["pki", "init", "--dir", &pki_arg, "--json"]);
    assert!(init.status.success());
    let init_json: Value = serde_json::from_slice(&init.stdout).unwrap();
    assert_eq!(init_json["ok"], true);
    for file in ["ca.key", "ca.der"] {
        assert_eq!(
            fs::metadata(pki_dir.join(file))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    let bridge_dir = root.join("bridge-identity");
    let device_dir = root.join("device-identity");
    adbwire_identity::init(&bridge_dir, Role::Bridge).unwrap();
    adbwire_identity::init(&device_dir, Role::Server).unwrap();
    let bridge_out = root.join("bridge.der");
    let device_cert = root.join("device-client.der");
    let issued = call(&[
        "pki",
        "issue",
        "--dir",
        &pki_arg,
        "--identity-dir",
        &bridge_dir.display().to_string(),
        "--role",
        "bridge",
        "--usage",
        "client",
        "--name",
        "bridge.test",
        "--out",
        &bridge_out.display().to_string(),
        "--json",
    ]);
    assert!(issued.status.success());
    let issued_json: Value = serde_json::from_slice(&issued.stdout).unwrap();
    assert_eq!(issued_json["ok"], true);
    assert_eq!(issued_json["spki"].as_str().unwrap().len(), 88);
    assert!(!fs::read(&bridge_out).unwrap().is_empty());
    let device_issued = call(&[
        "pki",
        "issue",
        "--dir",
        &pki_arg,
        "--identity-dir",
        &device_dir.display().to_string(),
        "--role",
        "server",
        "--usage",
        "client",
        "--name",
        "device.test",
        "--out",
        &device_cert.display().to_string(),
        "--json",
    ]);
    assert!(device_issued.status.success());

    let config_path = root.join("device-agent.json");
    let pin = "aa".repeat(44);
    let output = call(&[
        "device-config",
        "--output",
        &config_path.display().to_string(),
        "--relay",
        "127.0.0.1:7443",
        "--device-id",
        &"11".repeat(32),
        "--membership-identity-dir",
        &bridge_dir.display().to_string(),
        "--inner-identity-dir",
        &device_dir.display().to_string(),
        "--membership-certificate",
        &bridge_out.display().to_string(),
        "--inner-certificate",
        &device_cert.display().to_string(),
        "--root",
        &pki_dir.join("ca.der").display().to_string(),
        "--relay-server-name",
        "relay.test",
        "--relay-pin",
        &pin,
        "--bridge-server-name",
        "device.test",
        "--bridge-pin",
        &pin,
    ]);
    assert!(output.status.success());
    let config: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    assert_eq!(config.as_object().unwrap().len(), 11);
    assert_eq!(config["relay"], "127.0.0.1:7443");
    assert_eq!(config["device_id"], "11".repeat(32));
    assert_eq!(
        fs::metadata(&config_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}
