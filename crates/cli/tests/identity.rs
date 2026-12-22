use serde_json::Value;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::Command,
    thread,
};
use tempfile::tempdir;

fn call(dir: &Path, action: &str, role: &str) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_adbwire"))
        .args(["identity", action, "--role", role, "--json", "--dir"])
        .arg(dir)
        .output()
        .unwrap();
    assert!(out.stderr.is_empty());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["ok"], out.status.success());
    assert_eq!(
        out.status.code(),
        Some(if out.status.success() { 0 } else { 1 })
    );
    json
}

#[test]
fn explicit_provisioning_stable_and_separate() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path().join("private");
    assert_eq!(call(&dir, "show", "server")["error"], "identity_missing");
    assert!(!dir.exists());
    let server = call(&dir, "init", "server");
    assert_eq!(server["ok"], true);
    assert_eq!(server.as_object().unwrap().len(), 4);
    let hash = server["node_id"]
        .as_str()
        .unwrap()
        .strip_prefix("ed25519:")
        .unwrap();
    assert_eq!(hash.len(), 64);
    assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(server["fingerprint"], format!("sha256:{hash}"));
    assert_eq!(call(&dir, "show", "server"), server);
    let bridge = call(&dir, "init", "bridge");
    assert_eq!(bridge["role"], "bridge");
    assert_ne!(bridge["node_id"], server["node_id"]);
    assert_eq!(call(&dir, "show", "bridge"), bridge);
    for (path, mode) in [
        (&dir, 0o700),
        (&dir.join("server.key"), 0o600),
        (&dir.join("bridge.key"), 0o600),
    ] {
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            mode
        );
    }
}

#[test]
fn concurrent_initializers_cannot_replace_the_winner() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path().join("keys");
    let results = thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| call(&dir, "init", "server")))
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().unwrap())
            .collect::<Vec<_>>()
    });
    let current = call(&dir, "show", "server");
    assert_eq!(current["ok"], true);
    assert_eq!(results.iter().filter(|v| **v == current).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|v| v["error"] == "identity_exists")
            .count(),
        7
    );
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn rejects_unsafe_paths_and_permissions() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path().join("keys");
    let key = dir.join("server.key");
    let alias = tmp.path().join("alias");
    assert_eq!(call(&dir, "init", "server")["ok"], true);
    symlink(&dir, &alias).unwrap();
    assert_eq!(call(&alias, "show", "server")["error"], "identity_unsafe");
    assert_eq!(
        call(&alias.join(""), "show", "server")["error"],
        "identity_unsafe"
    );
    assert_eq!(
        call(&alias.join("nested"), "init", "server")["error"],
        "identity_unsafe"
    );
    assert!(!dir.join("nested").exists());
    symlink(&key, dir.join("bridge.key")).unwrap();
    assert_eq!(call(&dir, "show", "bridge")["error"], "identity_unsafe");
    fs::set_permissions(&key, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(call(&dir, "show", "server")["error"], "identity_unsafe");
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&key, dir.join("copy")).unwrap();
    assert_eq!(call(&dir, "show", "server")["error"], "identity_unsafe");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(call(&dir, "init", "bridge")["error"], "identity_unsafe");
}

#[test]
fn corruption_is_never_repaired_or_echoed() {
    let tmp = tempdir().unwrap();
    let dir = tmp.path().join("keys");
    let key = dir.join("bridge.key");
    assert_eq!(call(&dir, "init", "bridge")["ok"], true);
    for bytes in [b"private-marker".to_vec(), vec![0; 2048], vec![]] {
        fs::write(&key, &bytes).unwrap();
        let result = call(&dir, "show", "bridge");
        assert_eq!(result["error"], "identity_invalid");
        assert!(!result.to_string().contains("private-marker"));
        assert_eq!(call(&dir, "init", "bridge")["error"], "identity_exists");
        assert!(fs::read(&key).unwrap() == bytes);
    }
}
