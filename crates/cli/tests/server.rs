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
