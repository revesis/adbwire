//! Android JNI device agent controller. Production enrollment and UI lifecycle
//! are not implemented; config and certificates are explicit local development
//! inputs. The Kotlin connector owns fresh local endpoint validation per stream.
use crate::hosts::{
    HostTrust, POLICY_ALLOW_WHILE_RUNNING, POLICY_ASK, POLICY_BLOCKED, RequestDecision,
};
use adbwire_device::{
    ControlStatus, DeviceRuntime, Error as DeviceError, HostAuthorizer, LocalProvider,
    RelayConnector,
};
use adbwire_enroll::{EnrollPayload, enroll};
use adbwire_identity::Role;
use adbwire_pki::{UsageKind, make_request};
use adbwire_route::DeviceId;
use adbwire_transport::Endpoint;
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JObject, JString, JValue},
    sys::{jboolean, jint, jstring},
};
use rustls_pki_types::CertificateDer;
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs::File,
    io::Read,
    net::{SocketAddr, ToSocketAddrs},
    os::fd::FromRawFd,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Duration,
};
use tokio::sync::watch;

const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const MAX_DER_BYTES: u64 = 64 * 1024;
const MAX_PIN_BYTES: usize = 4096;

static RUNNING: AtomicBool = AtomicBool::new(false);
const PHASE_STOPPED: u8 = 0;
const PHASE_CONNECTING: u8 = 1;
const PHASE_CONNECTED: u8 = 2;
const PHASE_RECONNECTING: u8 = 3;
const PHASE_FAILED: u8 = 4;
static DEVICE_AGENT_PHASE: AtomicU8 = AtomicU8::new(PHASE_STOPPED);
static STATE: LazyLock<Mutex<Option<Running>>> = LazyLock::new(|| Mutex::new(None));
static LAST_ERROR: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));

struct PendingApproval {
    id: u64,
    pin_hex: String,
    reply: mpsc::SyncSender<bool>,
}

static PENDING_APPROVAL: LazyLock<Mutex<Option<PendingApproval>>> =
    LazyLock::new(|| Mutex::new(None));
static NEXT_APPROVAL: AtomicU64 = AtomicU64::new(1);
static ALLOWED_WHILE_RUNNING: LazyLock<Mutex<HashSet<String>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

fn clear_runtime_allowances() {
    if let Ok(mut allowed) = ALLOWED_WHILE_RUNNING.lock() {
        allowed.clear();
    }
}

fn is_allowed_while_running(pin_hex: &str) -> bool {
    RUNNING.load(Ordering::SeqCst)
        && ALLOWED_WHILE_RUNNING
            .lock()
            .map(|allowed| allowed.contains(pin_hex))
            .unwrap_or(false)
}

fn cancel_pending_for(pin_hex: &str) {
    let pending = PENDING_APPROVAL.lock().ok().and_then(|mut pending| {
        if pending
            .as_ref()
            .is_some_and(|value| value.pin_hex == pin_hex)
        {
            pending.take()
        } else {
            None
        }
    });
    if let Some(pending) = pending {
        let _ = pending.reply.try_send(false);
    }
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        write!(output, "{byte:02x}").unwrap();
    }
    output
}

struct ApprovalGuard(u64);

impl Drop for ApprovalGuard {
    fn drop(&mut self) {
        if let Ok(mut pending) = PENDING_APPROVAL.lock()
            && pending.as_ref().is_some_and(|value| value.id == self.0)
        {
            *pending = None;
        }
    }
}

fn android_authorizer(trust: HostTrust) -> Arc<HostAuthorizer> {
    Arc::new(move |pin: &[u8]| {
        let pin_hex = encode_hex(pin);
        let decision = match trust.decision(&pin_hex, is_allowed_while_running(&pin_hex)) {
            Ok(decision) => decision,
            Err(_) => return false,
        };
        match decision {
            RequestDecision::Deny => return false,
            RequestDecision::Allow => return true,
            RequestDecision::Ask => {}
        }
        let id = NEXT_APPROVAL.fetch_add(1, Ordering::Relaxed).max(1);
        let (reply, receiver) = mpsc::sync_channel(1);
        {
            let Ok(mut pending) = PENDING_APPROVAL.lock() else {
                return false;
            };
            if pending.is_some() {
                return false;
            }
            *pending = Some(PendingApproval {
                id,
                pin_hex: pin_hex.clone(),
                reply,
            });
        }
        let _guard = ApprovalGuard(id);
        let approved = receiver
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or(false);
        if !approved {
            return false;
        }
        trust
            .record_approval(&pin_hex, now_seconds())
            .unwrap_or(false)
    })
}

struct Running {
    shutdown: watch::Sender<bool>,
    thread: JoinHandle<()>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    relay: String,
    device_id: String,
    membership_identity_dir: PathBuf,
    inner_identity_dir: PathBuf,
    membership_certificate: PathBuf,
    inner_certificate: PathBuf,
    root: PathBuf,
    relay_server_name: String,
    relay_pin: String,
    bridge_server_name: String,
    bridge_pin: String,
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, &'static str> {
    let file = File::open(path).map_err(|_| "config_io")?;
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "config_io")?;
    if bytes.is_empty() || bytes.len() as u64 > limit {
        return Err("config_size");
    }
    Ok(bytes)
}

fn decode_hex(value: &str, max_bytes: usize) -> Option<Vec<u8>> {
    if value.is_empty() || !value.len().is_multiple_of(2) || value.len() / 2 > max_bytes {
        return None;
    }
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        output.push(((high << 4) | low) as u8);
    }
    Some(output)
}

fn parse_config(text: &str) -> Result<Config, &'static str> {
    let config: Config = serde_json::from_str(text).map_err(|_| "config_schema")?;
    let device = decode_hex(&config.device_id, 32).ok_or("config_device")?;
    if device.len() != 32 || device.iter().all(|byte| *byte == 0) {
        return Err("config_device");
    }
    if decode_hex(&config.relay_pin, MAX_PIN_BYTES).is_none()
        || decode_hex(&config.bridge_pin, MAX_PIN_BYTES).is_none()
    {
        return Err("config_pin");
    }
    if config.relay_server_name.is_empty()
        || config.bridge_server_name.is_empty()
        || config.relay_server_name.len() > 253
        || config.bridge_server_name.len() > 253
    {
        return Err("config_name");
    }
    Ok(config)
}

fn trust_for_config(config_path: &Path) -> Result<Option<HostTrust>, &'static str> {
    match std::fs::metadata(config_path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("config_io"),
        Ok(meta) if !meta.is_file() => return Err("config_io"),
        Ok(_) => {}
    }
    let bytes = read_bounded(config_path, MAX_CONFIG_BYTES)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "config_encoding")?;
    let config: Config = serde_json::from_str(text).map_err(|_| "config_schema")?;
    let pin = decode_hex(&config.bridge_pin, MAX_PIN_BYTES).ok_or("config_pin")?;
    HostTrust::new(config_path, &encode_hex(&pin)).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bootstrap {
    enroll: String,
    relay: String,
    relay_server_name: String,
    relay_pin: String,
    device_id: String,
    device_name: String,
    bridge_pin: String,
    token: String,
    ca_certificate: String,
}

fn set_last_error(code: &'static str) {
    if let Ok(mut error) = LAST_ERROR.lock() {
        error.clear();
        error.push_str(code);
    }
}

fn set_runtime_error(message: String) {
    if let Ok(mut error) = LAST_ERROR.lock() {
        *error = message;
    }
}

fn clear_runtime_error() {
    if let Ok(mut error) = LAST_ERROR.lock() {
        error.clear();
    }
}

fn enroll_device(bootstrap_path: &str) -> Result<(), &'static str> {
    set_last_error("");
    let result = enroll_device_inner(bootstrap_path);
    if let Err(code) = result {
        set_last_error(code);
    }
    result
}

fn enroll_device_inner(bootstrap_path: &str) -> Result<(), &'static str> {
    let bootstrap_file = Path::new(bootstrap_path);
    let bytes = read_bounded(bootstrap_file, MAX_CONFIG_BYTES)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "config_encoding")?;
    let bootstrap: Bootstrap = serde_json::from_str(text).map_err(|_| "config_schema")?;
    let token = decode_hex(&bootstrap.token, 32)
        .filter(|bytes| bytes.len() == 32)
        .ok_or("config_token")?;
    let token: [u8; 32] = token.try_into().map_err(|_| "config_token")?;
    let device_bytes = decode_hex(&bootstrap.device_id, 32)
        .filter(|bytes| bytes.len() == 32)
        .ok_or("config_device")?;
    let device_bytes: [u8; 32] = device_bytes.try_into().map_err(|_| "config_device")?;
    let _device_id = DeviceId::from_bytes(device_bytes).map_err(|_| "config_device")?;
    let relay_pin = decode_hex(&bootstrap.relay_pin, MAX_PIN_BYTES).ok_or("config_pin")?;
    let _bridge_pin = decode_hex(&bootstrap.bridge_pin, MAX_PIN_BYTES).ok_or("config_pin")?;
    let ca_certificate =
        decode_hex(&bootstrap.ca_certificate, MAX_DER_BYTES as usize).ok_or("config_ca")?;
    if bootstrap.relay_server_name.is_empty()
        || bootstrap.device_name.is_empty()
        || bootstrap.relay_server_name.len() > 253
        || bootstrap.device_name.len() > 253
    {
        return Err("config_name");
    }
    let Some((host, port)) = bootstrap.relay.rsplit_once(':') else {
        return Err("config_relay");
    };
    if host.is_empty()
        || port.parse::<std::num::NonZeroU16>().is_err()
        || bootstrap.relay.contains(char::is_whitespace)
    {
        return Err("config_relay");
    }
    let enroll_address = bootstrap
        .enroll
        .to_socket_addrs()
        .map_err(|_| "config_enroll")?
        .next()
        .ok_or("config_enroll")?;
    let base = bootstrap_file.parent().ok_or("config_output")?;
    let agent_dir = base.join("agent");
    if agent_dir.exists() {
        return Err("config_exists");
    }
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&agent_dir)
        .map_err(|_| "config_output")?;
    let membership_dir = agent_dir.join("membership");
    let inner_dir = agent_dir.join("inner");
    adbwire_identity::init(&membership_dir, Role::Bridge).map_err(|_| "config_identity")?;
    adbwire_identity::init(&inner_dir, Role::Server).map_err(|_| "config_identity")?;
    let membership_csr = make_request(
        &membership_dir,
        Role::Bridge,
        &bootstrap.device_name,
        UsageKind::Client,
    )
    .map_err(|_| "config_csr")?;
    let inner_csr = make_request(
        &inner_dir,
        Role::Server,
        &bootstrap.device_name,
        UsageKind::Server,
    )
    .map_err(|_| "config_csr")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "config_runtime")?;
    let bundle = runtime
        .block_on(enroll(
            enroll_address,
            vec![CertificateDer::from(ca_certificate)],
            &bootstrap.relay_server_name,
            &relay_pin,
            &EnrollPayload {
                token: token.to_vec(),
                device_id: device_bytes,
                device_name: bootstrap.device_name.clone(),
                membership_csr,
                inner_csr,
            },
        ))
        .map_err(|error| match error {
            adbwire_enroll::Error::Rejected { .. } => "enroll_rejected",
            adbwire_enroll::Error::Timeout => "enroll_timeout",
            adbwire_enroll::Error::Transport(_) => "enroll_transport",
            _ => "enroll_failed",
        })?;
    let write_file = |name: &str, contents: &[u8]| -> Result<(), &'static str> {
        let path = agent_dir.join(name);
        std::fs::write(&path, contents).map_err(|_| "config_output")?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .map_err(|_| "config_output")
    };
    write_file("membership.der", &bundle.membership_certificate)?;
    write_file("inner.der", &bundle.inner_certificate)?;
    write_file("ca.der", &bundle.ca_certificate)?;
    let base_text = base.to_string_lossy();
    let document = serde_json::json!({
        "relay": bootstrap.relay,
        "device_id": bootstrap.device_id,
        "membership_identity_dir": format!("{base_text}/agent/membership"),
        "inner_identity_dir": format!("{base_text}/agent/inner"),
        "membership_certificate": format!("{base_text}/agent/membership.der"),
        "inner_certificate": format!("{base_text}/agent/inner.der"),
        "root": format!("{base_text}/agent/ca.der"),
        "relay_server_name": bootstrap.relay_server_name,
        "relay_pin": bootstrap.relay_pin,
        "bridge_server_name": bootstrap.device_name,
        "bridge_pin": bootstrap.bridge_pin
    });
    let mut config = serde_json::to_vec_pretty(&document).map_err(|_| "config_output")?;
    config.push(b'\n');
    let config_path = base.join("device-agent.json");
    std::fs::write(&config_path, config).map_err(|_| "config_output")?;
    std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600))
        .map_err(|_| "config_output")?;
    let _ = std::fs::remove_file(bootstrap_file);
    Ok(())
}

struct JniConnector {
    vm: JavaVM,
    connector: GlobalRef,
}

fn jni_provider(connector: Arc<JniConnector>) -> Arc<LocalProvider> {
    Arc::new(move || {
        let mut env = connector
            .vm
            .attach_current_thread()
            .map_err(|_| DeviceError::Local)?;
        let fd = env
            .call_method(connector.connector.as_obj(), "openLocalAdb", "()I", &[])
            .and_then(|value| value.i())
            .map_err(|_| DeviceError::Local)?;
        drop(env);
        if fd < 0 {
            return Err(DeviceError::Local);
        }
        // Kotlin transfers ownership of a freshly connected local socket fd.
        let stream = unsafe { std::net::TcpStream::from_raw_fd(fd) };
        Ok(stream)
    })
}

fn jni_relay_provider(
    connector: Arc<JniConnector>,
    host: String,
    port: u16,
) -> Arc<RelayConnector> {
    let port = jint::from(port);
    Arc::new(move || {
        let mut env = connector
            .vm
            .attach_current_thread()
            .map_err(|_| DeviceError::Relay)?;
        let host_arg = env
            .new_string(host.as_str())
            .map_err(|_| DeviceError::Relay)?;
        let fd = env
            .call_method(
                connector.connector.as_obj(),
                "openRelaySocket",
                "(Ljava/lang/String;I)I",
                &[JValue::Object(&host_arg), JValue::Int(port)],
            )
            .and_then(|value| value.i())
            .map_err(|_| DeviceError::Relay)?;
        drop(env);
        if fd < 0 {
            return Err(DeviceError::Relay);
        }
        // Kotlin transfers ownership of a freshly connected relay socket fd.
        let stream = unsafe { std::net::TcpStream::from_raw_fd(fd) };
        Ok(stream)
    })
}

fn relay_target(value: &str) -> Result<(String, u16), &'static str> {
    let (host, port) = value.rsplit_once(':').ok_or("config_relay")?;
    let host = host
        .strip_prefix('[')
        .and_then(|trimmed| trimmed.strip_suffix(']'))
        .unwrap_or(host);
    if host.is_empty() || host.len() > 253 || host.chars().any(char::is_whitespace) {
        return Err("config_relay");
    }
    let port: u16 = port.parse().map_err(|_| "config_relay")?;
    if port == 0 {
        return Err("config_relay");
    }
    Ok((host.to_string(), port))
}

fn start_agent(config_path: &str, connector: GlobalRef, vm: JavaVM) -> Result<(), &'static str> {
    if let Ok(mut error) = LAST_ERROR.lock() {
        error.clear();
    }
    let result = start_agent_inner(config_path, connector, vm);
    if let Err(code) = result {
        set_last_error(code);
    }
    result
}

fn start_agent_inner(
    config_path: &str,
    connector: GlobalRef,
    vm: JavaVM,
) -> Result<(), &'static str> {
    {
        let mut state = STATE.lock().map_err(|_| "state")?;
        if RUNNING.load(Ordering::SeqCst) {
            return Err("already_running");
        }
        if let Some(stale) = state.take() {
            let _ = stale.thread.join();
        }
    }
    let text = read_bounded(Path::new(config_path), MAX_CONFIG_BYTES)?;
    let text = std::str::from_utf8(&text).map_err(|_| "config_encoding")?;
    let config = parse_config(text)?;
    let device_bytes = decode_hex(&config.device_id, 32).ok_or("config_device")?;
    let device_bytes: [u8; 32] = device_bytes.try_into().map_err(|_| "config_device")?;
    let device_id = DeviceId::from_bytes(device_bytes).map_err(|_| "config_device")?;
    let relay_pin = decode_hex(&config.relay_pin, MAX_PIN_BYTES).ok_or("config_pin")?;
    let bridge_pin = decode_hex(&config.bridge_pin, MAX_PIN_BYTES).ok_or("config_pin")?;
    let trust = HostTrust::new(Path::new(config_path), &encode_hex(&bridge_pin))?;
    let (relay_host, relay_port) = relay_target(&config.relay)?;
    // Android's relay provider selects and binds the network per connection.
    let relay_address = SocketAddr::from(([127, 0, 0, 1], 0));
    let membership_cert =
        CertificateDer::from(read_bounded(&config.membership_certificate, MAX_DER_BYTES)?);
    let inner_cert = CertificateDer::from(read_bounded(&config.inner_certificate, MAX_DER_BYTES)?);
    let root = CertificateDer::from(read_bounded(&config.root, MAX_DER_BYTES)?);
    let membership = Endpoint::new(
        Role::Bridge,
        &config.membership_identity_dir,
        vec![membership_cert],
        vec![root.clone()],
        &config.relay_server_name,
        &relay_pin,
    )
    .map_err(|_| "config_endpoint")?;
    let inner = Endpoint::new(
        Role::Server,
        &config.inner_identity_dir,
        vec![inner_cert],
        vec![root],
        &config.bridge_server_name,
        &bridge_pin,
    )
    .map_err(|_| "config_endpoint")?;
    let jni = Arc::new(JniConnector { vm, connector });
    let agent = DeviceRuntime::new_with_provider(
        relay_address,
        device_id,
        membership,
        inner,
        jni_provider(Arc::clone(&jni)),
    )
    .with_relay_provider(jni_relay_provider(jni, relay_host, relay_port))
    .with_authorizer(android_authorizer(trust))
    .with_stream_error(Arc::new(|error| {
        set_runtime_error(format!("forward:{error:?}"));
    }))
    .with_control_status(Arc::new(|status, error| {
        match status {
            ControlStatus::Connecting | ControlStatus::Connected | ControlStatus::Stopped => {
                clear_runtime_error();
            }
            ControlStatus::Reconnecting | ControlStatus::Failed => {
                if let Some(error) = error {
                    set_runtime_error(format!("control:{error:?}"));
                }
            }
        }
        let phase = match status {
            ControlStatus::Stopped => PHASE_STOPPED,
            ControlStatus::Connecting => PHASE_CONNECTING,
            ControlStatus::Connected => PHASE_CONNECTED,
            ControlStatus::Reconnecting => PHASE_RECONNECTING,
            ControlStatus::Failed => PHASE_FAILED,
        };
        DEVICE_AGENT_PHASE.store(phase, Ordering::SeqCst);
    }));
    let (shutdown, shutdown_rx) = watch::channel(false);
    clear_runtime_error();
    clear_runtime_allowances();
    DEVICE_AGENT_PHASE.store(PHASE_CONNECTING, Ordering::SeqCst);
    RUNNING.store(true, Ordering::SeqCst);
    let thread = std::thread::Builder::new()
        .name("adbwire-device".into())
        .spawn(move || {
            let result = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime.block_on(agent.run_cancellable(None, shutdown_rx)),
                Err(error) => Err(DeviceError::Io(error)),
            };
            match result {
                Ok(()) => {
                    if DEVICE_AGENT_PHASE.load(Ordering::SeqCst) != PHASE_FAILED {
                        DEVICE_AGENT_PHASE.store(PHASE_STOPPED, Ordering::SeqCst);
                    }
                }
                Err(error) => {
                    set_runtime_error(format!("control:{error:?}"));
                    DEVICE_AGENT_PHASE.store(PHASE_FAILED, Ordering::SeqCst);
                }
            }
            clear_runtime_allowances();
            RUNNING.store(false, Ordering::SeqCst);
        })
        .map_err(|_| {
            RUNNING.store(false, Ordering::SeqCst);
            DEVICE_AGENT_PHASE.store(PHASE_STOPPED, Ordering::SeqCst);
            "thread"
        })?;
    *STATE.lock().map_err(|_| "state")? = Some(Running { shutdown, thread });
    Ok(())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_startDeviceAgent(
    mut env: JNIEnv,
    _: JObject,
    config_path: JString,
    connector: JObject,
) -> jboolean {
    let Ok(path) = env.get_string(&config_path) else {
        return 0;
    };
    let path: String = path.into();
    let Ok(vm) = env.get_java_vm() else {
        return 0;
    };
    let Ok(connector) = env.new_global_ref(&connector) else {
        return 0;
    };
    start_agent(&path, connector, vm).is_ok().into()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_deviceAgentPendingApproval(
    env: JNIEnv,
    _: JObject,
) -> jstring {
    let value = PENDING_APPROVAL
        .lock()
        .ok()
        .and_then(|pending| pending.as_ref().map(|value| value.pin_hex.clone()))
        .unwrap_or_default();
    env.new_string(value)
        .map(|output| output.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_deviceAgentApproveHost(
    _: JNIEnv,
    _: JObject,
) -> jboolean {
    let pending = PENDING_APPROVAL
        .lock()
        .ok()
        .and_then(|mut pending| pending.take());
    match pending {
        Some(pending) => pending.reply.try_send(true).is_ok().into(),
        None => 0,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_deviceAgentDenyHost(
    _: JNIEnv,
    _: JObject,
) -> jboolean {
    let pending = PENDING_APPROVAL
        .lock()
        .ok()
        .and_then(|mut pending| pending.take());
    match pending {
        Some(pending) => pending.reply.try_send(false).is_ok().into(),
        None => 0,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_pairedHosts(
    mut env: JNIEnv,
    _: JObject,
    config_path: JString,
) -> jstring {
    let Ok(path) = env.get_string(&config_path) else {
        return std::ptr::null_mut();
    };
    let path: String = path.into();
    let result = (|| -> Result<String, &'static str> {
        let Some(trust) = trust_for_config(Path::new(&path))? else {
            return Ok("[]".to_string());
        };
        let allowed = is_allowed_while_running(trust.pin_hex());
        let hosts = trust.list(allowed)?;
        let values: Vec<_> = hosts
            .into_iter()
            .map(|host| {
                serde_json::json!({
                    "pinHex": host.pin_hex,
                    "fingerprint": host.fingerprint,
                    "policy": match host.policy {
                        POLICY_BLOCKED => "blocked",
                        POLICY_ALLOW_WHILE_RUNNING => "allowWhileRunning",
                        _ => "ask",
                    },
                    "lastApprovedAt": host.last_approved_at,
                })
            })
            .collect();
        serde_json::to_string(&values).map_err(|_| "host_json")
    })();
    match result {
        Ok(text) => env
            .new_string(text)
            .map(|output| output.into_raw())
            .unwrap_or(std::ptr::null_mut()),
        Err(_) => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_setHostPolicy(
    mut env: JNIEnv,
    _: JObject,
    config_path: JString,
    pin_hex: JString,
    policy: jint,
) -> jboolean {
    let Ok(path) = env.get_string(&config_path) else {
        return 0;
    };
    let Ok(pin) = env.get_string(&pin_hex) else {
        return 0;
    };
    let path: String = path.into();
    let pin: String = pin.into();
    let applied = (|| -> Result<bool, &'static str> {
        let Some(trust) = trust_for_config(Path::new(&path))? else {
            return Ok(false);
        };
        if !trust.matches_pin(&pin) {
            return Ok(false);
        }
        match policy {
            POLICY_ASK => {
                trust.set_blocked(false)?;
                if let Ok(mut allowed) = ALLOWED_WHILE_RUNNING.lock() {
                    allowed.remove(trust.pin_hex());
                }
                Ok(true)
            }
            POLICY_ALLOW_WHILE_RUNNING => {
                if !RUNNING.load(Ordering::SeqCst) {
                    return Ok(false);
                }
                trust.set_blocked(false)?;
                if let Ok(mut allowed) = ALLOWED_WHILE_RUNNING.lock() {
                    allowed.insert(trust.pin_hex().to_string());
                }
                Ok(true)
            }
            POLICY_BLOCKED => {
                trust.set_blocked(true)?;
                if let Ok(mut allowed) = ALLOWED_WHILE_RUNNING.lock() {
                    allowed.remove(trust.pin_hex());
                }
                cancel_pending_for(trust.pin_hex());
                Ok(true)
            }
            _ => Ok(false),
        }
    })()
    .unwrap_or(false);
    applied.into()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_enrollDevice(
    mut env: JNIEnv,
    _: JObject,
    bootstrap_path: JString,
) -> jboolean {
    let Ok(path) = env.get_string(&bootstrap_path) else {
        return 0;
    };
    let path: String = path.into();
    enroll_device(&path).is_ok().into()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_stopDeviceAgent(
    _: JNIEnv,
    _: JObject,
) -> jboolean {
    let failed = DEVICE_AGENT_PHASE.load(Ordering::SeqCst) == PHASE_FAILED;
    let Ok(mut state) = STATE.lock() else {
        return 0;
    };
    if let Some(running) = state.take() {
        let _ = running.shutdown.send(true);
        let _ = running.thread.join();
    }
    clear_runtime_allowances();
    RUNNING.store(false, Ordering::SeqCst);
    if !failed {
        DEVICE_AGENT_PHASE.store(PHASE_STOPPED, Ordering::SeqCst);
        clear_runtime_error();
    }
    1
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_deviceAgentRunning(
    _: JNIEnv,
    _: JObject,
) -> jboolean {
    RUNNING.load(Ordering::SeqCst).into()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_deviceAgentState(
    _: JNIEnv,
    _: JObject,
) -> jint {
    jint::from(DEVICE_AGENT_PHASE.load(Ordering::SeqCst))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_deviceAgentLastError(
    env: JNIEnv,
    _: JObject,
) -> jstring {
    let code = LAST_ERROR
        .lock()
        .map(|error| error.clone())
        .unwrap_or_else(|_| "state".into());
    env.new_string(code)
        .map(|value| value.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> String {
        serde_json::json!({
            "relay":"127.0.0.1:1234",
            "device_id":"11".repeat(32),
            "membership_identity_dir":"/x/m",
            "inner_identity_dir":"/x/i",
            "membership_certificate":"/x/m.der",
            "inner_certificate":"/x/i.der",
            "root":"/x/ca.der",
            "relay_server_name":"relay.test",
            "relay_pin":"aa".repeat(44),
            "bridge_server_name":"relay.test",
            "bridge_pin":"bb".repeat(44)
        })
        .to_string()
    }

    #[test]
    fn relay_target_requires_bounded_host_and_port() {
        assert_eq!(
            relay_target("relay.example:443").unwrap(),
            ("relay.example".to_string(), 443)
        );
        assert_eq!(
            relay_target("[2001:db8::1]:443").unwrap(),
            ("2001:db8::1".to_string(), 443)
        );
        for bad in [
            "",
            "relay.example",
            ":443",
            "relay.example:",
            "relay.example:0",
            "relay.example:70000",
            "bad host:443",
        ] {
            assert_eq!(relay_target(bad).unwrap_err(), "config_relay");
        }
    }

    #[test]
    fn config_fails_closed_on_bad_fields() {
        assert!(parse_config(&sample()).is_ok());
        let mut value: serde_json::Value = serde_json::from_str(&sample()).unwrap();
        value["device_id"] = "00".repeat(32).into();
        assert_eq!(
            parse_config(&value.to_string()).unwrap_err(),
            "config_device"
        );
        value["device_id"] = "11".repeat(31).into();
        assert_eq!(
            parse_config(&value.to_string()).unwrap_err(),
            "config_device"
        );
        let mut value: serde_json::Value = serde_json::from_str(&sample()).unwrap();
        value["relay_pin"] = "zz".into();
        assert_eq!(parse_config(&value.to_string()).unwrap_err(), "config_pin");
        let mut value: serde_json::Value = serde_json::from_str(&sample()).unwrap();
        value["extra"] = true.into();
        assert_eq!(
            parse_config(&value.to_string()).unwrap_err(),
            "config_schema"
        );
    }
}
