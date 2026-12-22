//! Android JNI device agent controller. Production enrollment and UI lifecycle
//! are not implemented; config and certificates are explicit local development
//! inputs. The Kotlin connector owns fresh local endpoint validation per stream.
use adbwire_device::{DeviceRuntime, Error as DeviceError, LocalProvider};
use adbwire_identity::Role;
use adbwire_route::DeviceId;
use adbwire_transport::Endpoint;
use jni::{
    JNIEnv, JavaVM,
    objects::{GlobalRef, JObject, JString},
    sys::{jboolean, jstring},
};
use rustls_pki_types::CertificateDer;
use serde::Deserialize;
use std::{
    fs::File,
    io::Read,
    net::ToSocketAddrs,
    os::fd::FromRawFd,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};
use tokio::sync::watch;

const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const MAX_DER_BYTES: u64 = 64 * 1024;
const MAX_PIN_BYTES: usize = 4096;

static RUNNING: AtomicBool = AtomicBool::new(false);
static STATE: LazyLock<Mutex<Option<Running>>> = LazyLock::new(|| Mutex::new(None));
static LAST_ERROR: LazyLock<Mutex<&'static str>> = LazyLock::new(|| Mutex::new(""));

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

fn jni_provider(connector: GlobalRef, vm: JavaVM) -> Arc<LocalProvider> {
    let state = Arc::new(Mutex::new(Some((vm, connector))));
    Arc::new(move || {
        let guard = state.lock().map_err(|_| DeviceError::Local)?;
        let Some((vm, connector)) = guard.as_ref() else {
            return Err(DeviceError::Local);
        };
        let mut env = vm.attach_current_thread().map_err(|_| DeviceError::Local)?;
        let fd = env
            .call_method(connector, "openLocalAdb", "()I", &[])
            .and_then(|value| value.i())
            .map_err(|_| DeviceError::Local)?;
        drop(env);
        drop(guard);
        if fd < 0 {
            return Err(DeviceError::Local);
        }
        // Kotlin transfers ownership of a freshly connected local socket fd.
        let stream = unsafe { std::net::TcpStream::from_raw_fd(fd) };
        Ok(stream)
    })
}

fn start_agent(config_path: &str, connector: GlobalRef, vm: JavaVM) -> Result<(), &'static str> {
    if let Ok(mut error) = LAST_ERROR.lock() {
        *error = "";
    }
    let result = start_agent_inner(config_path, connector, vm);
    if let Err(code) = result
        && let Ok(mut error) = LAST_ERROR.lock()
    {
        *error = code;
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
    let relay_address = config
        .relay
        .to_socket_addrs()
        .map_err(|_| "config_relay")?
        .next()
        .ok_or("config_relay")?;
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
    let agent = DeviceRuntime::new_with_provider(
        relay_address,
        device_id,
        membership,
        inner,
        jni_provider(connector, vm),
    );
    let (shutdown, shutdown_rx) = watch::channel(false);
    RUNNING.store(true, Ordering::SeqCst);
    let thread = std::thread::Builder::new()
        .name("adbwire-device".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map(|runtime| runtime.block_on(agent.run_cancellable(None, shutdown_rx)));
            drop(result);
            RUNNING.store(false, Ordering::SeqCst);
        })
        .map_err(|_| {
            RUNNING.store(false, Ordering::SeqCst);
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
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_stopDeviceAgent(
    _: JNIEnv,
    _: JObject,
) -> jboolean {
    let Ok(mut state) = STATE.lock() else {
        return 0;
    };
    let Some(running) = state.take() else {
        RUNNING.store(false, Ordering::SeqCst);
        return 1;
    };
    let _ = running.shutdown.send(true);
    let _ = running.thread.join();
    RUNNING.store(false, Ordering::SeqCst);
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
pub extern "system" fn Java_dev_adbwire_adbwire_NativeCore_deviceAgentLastError(
    env: JNIEnv,
    _: JObject,
) -> jstring {
    let code = LAST_ERROR.lock().map(|error| *error).unwrap_or("state");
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
