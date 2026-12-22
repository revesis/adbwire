use adbwire_registry::{EnrollmentToken, MemberKind, Registry};
use serde_json::Value;
use std::{
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::tempdir;

fn call(args: Vec<String>) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_adbwire"))
        .args(args)
        .output()
        .unwrap();
    assert!(output.stderr.is_empty());
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    (output.status.code().unwrap(), json)
}

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn decode_hex(value: &str) -> Vec<u8> {
    (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).unwrap())
        .collect()
}

fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| part.to_string()).collect()
}

#[test]
fn invite_list_and_revoke_use_private_local_registry() {
    let temporary = tempdir().unwrap();
    let data = temporary.path().join("registry");
    let data_arg = data.display().to_string();

    let (code, invite) = call(args(&[
        "registry", "invite", "--dir", &data_arg, "--role", "bridge", "--ttl", "60", "--json",
    ]));
    assert_eq!(code, 0);
    assert_eq!(invite["ok"], true);
    assert_eq!(invite["role"], "bridge");
    assert!(invite["device_id"].is_null());
    let token_hex = invite["token"].as_str().unwrap();
    assert_eq!(token_hex.len(), 64);
    assert!(token_hex.bytes().all(|byte| byte.is_ascii_hexdigit()));

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 1;
    let token_bytes: [u8; 32] = decode_hex(token_hex).try_into().unwrap();
    let token = EnrollmentToken::from_bytes(token_bytes);
    let peer = vec![0xab; 44];
    let mut registry = Registry::open(&data).unwrap();
    let member = registry.redeem(&token, &peer, now).unwrap();
    assert_eq!(member.kind, MemberKind::Bridge);
    drop(registry);

    let (code, list) = call(args(&["registry", "list", "--dir", &data_arg, "--json"]));
    assert_eq!(code, 0);
    assert_eq!(list["ok"], true);
    let members = list["members"].as_array().unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(members[0]["peer_spki"], encode_hex(&peer));
    assert_eq!(members[0]["role"], "bridge");
    assert_eq!(members[0]["revoked"], false);

    let peer_hex = encode_hex(&peer);
    let (code, revoked) = call(args(&[
        "registry",
        "revoke",
        "--dir",
        &data_arg,
        "--peer-spki",
        &peer_hex,
        "--json",
    ]));
    assert_eq!(code, 0);
    assert_eq!(revoked["revoked"], true);
    assert_eq!(revoked["peer_spki"], peer_hex);

    let (_, list) = call(args(&["registry", "list", "--dir", &data_arg, "--json"]));
    assert_eq!(list["members"][0]["revoked"], true);
}

#[test]
fn registry_cli_validates_role_arguments_and_unknown_members() {
    let temporary = tempdir().unwrap();
    let data_arg = temporary.path().join("registry").display().to_string();

    let (code, missing) = call(args(&[
        "registry", "invite", "--dir", &data_arg, "--role", "device", "--json",
    ]));
    assert_eq!(code, 1);
    assert_eq!(missing["ok"], false);
    assert_eq!(missing["error"], "registry_args");

    let device_id = "11".repeat(32);
    let (code, bridge_with_device) = call(args(&[
        "registry",
        "invite",
        "--dir",
        &data_arg,
        "--role",
        "bridge",
        "--device-id",
        &device_id,
        "--json",
    ]));
    assert_eq!(code, 1);
    assert_eq!(bridge_with_device["error"], "registry_args");

    let (code, short_device) = call(args(&[
        "registry",
        "invite",
        "--dir",
        &data_arg,
        "--role",
        "device",
        "--device-id",
        "11",
        "--json",
    ]));
    assert_eq!(code, 1);
    assert_eq!(short_device["error"], "registry_args");

    let (code, device_invite) = call(args(&[
        "registry",
        "invite",
        "--dir",
        &data_arg,
        "--role",
        "device",
        "--device-id",
        &device_id,
        "--ttl",
        "30",
        "--json",
    ]));
    assert_eq!(code, 0);
    assert_eq!(device_invite["role"], "device");
    assert_eq!(device_invite["device_id"], device_id);

    let (code, unknown) = call(args(&[
        "registry",
        "revoke",
        "--dir",
        &data_arg,
        "--peer-spki",
        &encode_hex(&[0xcd; 44]),
        "--json",
    ]));
    assert_eq!(code, 1);
    assert_eq!(unknown["error"], "registry_not_found");
}
