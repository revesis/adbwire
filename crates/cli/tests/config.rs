use std::{
    io::Write,
    process::{Command, Output, Stdio},
};

fn invoke(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_adbwire"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn example_round_trips_through_stdin() {
    for role in ["server", "bridge"] {
        let example = invoke(&["config", "example", role], &[]);
        assert!(example.status.success() && example.stderr.is_empty());
        let result = invoke(
            &["config", "check", "-", "--role", role, "--json"],
            &example.stdout,
        );
        assert!(result.status.success() && result.stderr.is_empty());
        let value: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"ok":true, "version":1, "mode":"auto", "role":role})
        );
    }
}

#[test]
fn errors_do_not_echo_configuration() {
    let raw = b"version=1\nsecret='must-not-leak'";
    let result = invoke(&["config", "check", "-"], raw);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&result.stderr).contains("must-not-leak"));
    let json = invoke(&["config", "check", "-", "--json"], raw);
    assert!(!json.status.success() && json.stderr.is_empty());
    assert!(!String::from_utf8_lossy(&json.stdout).contains("must-not-leak"));
}

#[test]
fn checks_files_and_reports_missing_paths() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../config/examples/server.toml"
    );
    let valid = invoke(&["config", "check", path, "--role", "server"], &[]);
    assert!(valid.status.success() && valid.stderr.is_empty());
    let missing = invoke(
        &["config", "check", &format!("{path}/missing"), "--json"],
        &[],
    );
    let value: serde_json::Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert_eq!(value["error"], "io");
}

#[test]
fn bounded_input_and_role_check() {
    for (input, expected) in [
        (vec![b'x'; 65537], "size"),
        (vec![255], "encoding"),
        (adbwire_config::BRIDGE_EXAMPLE.as_bytes().to_vec(), "role"),
    ] {
        let result = invoke(
            &["config", "check", "-", "--role", "server", "--json"],
            &input,
        );
        assert_eq!(result.status.code(), Some(1));
        let value: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(value["error"], expected);
    }
}
