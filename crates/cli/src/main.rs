use adbwire_bridge::{BridgeRuntime, BridgeStore, resolve_device_pin};
use adbwire_config::{self as config, Config};
use adbwire_identity as identity;
use adbwire_pki::{Pki, UsageKind};
use adbwire_registry::{Enrollment, MemberKind, Registry};
use adbwire_transport::Endpoint;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use clap::{Parser, Subcommand, ValueEnum};
use rustls_pki_types::CertificateDer;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use std::{
    fs::File,
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Parser)]
#[command(version, about = "adbwire local control plane")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ServerProfile {
    config: PathBuf,
    #[serde(default)]
    runtime_dir: Option<PathBuf>,
    data_dir: PathBuf,
    #[serde(default)]
    relay_bind: Option<SocketAddr>,
    #[serde(default)]
    identity_dir: Option<PathBuf>,
    #[serde(default)]
    relay_cert: Option<PathBuf>,
    #[serde(default)]
    relay_ca: Option<PathBuf>,
    #[serde(default)]
    relay_server_name: Option<String>,
    #[serde(default)]
    allow_public: bool,
    #[serde(default)]
    pki_dir: Option<PathBuf>,
    #[serde(default)]
    enroll_bind: Option<SocketAddr>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BridgeProfile {
    config: PathBuf,
    data_dir: PathBuf,
    identity_dir: PathBuf,
    certificate: PathBuf,
    root: PathBuf,
    relay_server_name: String,
    relay_pin: String,
    device_id: String,
    #[serde(default)]
    device_pin: Option<String>,
    device_server_name: String,
    #[serde(default = "default_alias")]
    alias: String,
    #[serde(default)]
    port: Option<u16>,
}

fn default_alias() -> String {
    "device".to_owned()
}

fn resolve_profile_path(base: &Path, path: PathBuf) -> PathBuf {
    let joined = if path.is_absolute() {
        path
    } else {
        base.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn required<T>(value: Option<T>, code: &'static str, name: &str) -> Result<T, Failure> {
    value.ok_or_else(|| Failure(code, format!("{name} is required without --profile")))
}

fn load_profile<T: DeserializeOwned>(
    path: &Path,
    code: &'static str,
) -> Result<(T, PathBuf), Failure> {
    let metadata = std::fs::metadata(path).map_err(|e| Failure(code, e.to_string()))?;
    if metadata.len() > 64 * 1024 {
        return Err(Failure(code, "profile exceeds 64 KiB".into()));
    }
    let bytes = std::fs::read(path).map_err(|e| Failure(code, e.to_string()))?;
    let profile =
        serde_json::from_slice(&bytes).map_err(|_| Failure(code, "invalid profile JSON".into()))?;
    let absolute = std::path::absolute(path).map_err(|e| Failure(code, e.to_string()))?;
    let base = absolute
        .parent()
        .unwrap_or_else(|| Path::new("/"))
        .to_path_buf();
    Ok((profile, base))
}

#[derive(Subcommand)]
enum Command {
    /// Generate or validate configuration without network access.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Create or inspect a local Ed25519 node identity.
    Identity {
        action: IdentityAction,
        #[arg(long)]
        role: Role,
        /// Private directory (0700) for role-specific keys.
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Start the local management service and optional loopback relay.
    Server {
        /// JSON launch profile. Do not combine with explicit server options.
        #[arg(long, short = 'p')]
        profile: Option<PathBuf>,
        #[arg(long)]
        config: Option<PathBuf>,
        /// Private socket directory. Defaults to $XDG_RUNTIME_DIR/adbwire.
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        /// Private persistent directory for SQLite.
        #[arg(long)]
        data_dir: Option<PathBuf>,
        /// Optional loopback address for the host relay listener.
        #[arg(long)]
        relay_bind: Option<SocketAddr>,
        /// Private identity directory containing server.key (required with relay options).
        #[arg(long)]
        identity_dir: Option<PathBuf>,
        /// DER certificate chain for the relay membership endpoint.
        #[arg(long)]
        relay_cert: Option<PathBuf>,
        /// DER trust root for the relay membership endpoint.
        #[arg(long)]
        relay_ca: Option<PathBuf>,
        /// Expected TLS server name for the relay membership endpoint.
        #[arg(long)]
        relay_server_name: Option<String>,
        /// Explicit opt-in for a non-loopback relay bind address.
        #[arg(long)]
        relay_allow_public: bool,
        /// Existing development PKI directory for admin enrollment.
        #[arg(long)]
        pki_dir: Option<PathBuf>,
        /// Optional enrollment TLS listener (requires relay certificate options).
        #[arg(long)]
        enroll_bind: Option<SocketAddr>,
    },
    /// Query a local management service.
    #[command(subcommand)]
    Admin(AdminCommand),
    /// Manage the private relay membership registry (local files only).
    #[command(subcommand)]
    Registry(RegistryCommand),
    /// Create a local development CA and issue member certificates.
    #[command(subcommand)]
    Pki(PkiCommand),
    /// Create a device bootstrap file for Android network enrollment.
    DeviceBootstrap {
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        enroll: String,
        #[arg(long)]
        relay: String,
        #[arg(long)]
        device_id: String,
        #[arg(long)]
        relay_server_name: String,
        #[arg(long)]
        relay_pin: String,
        #[arg(long)]
        device_server_name: String,
        #[arg(long)]
        bridge_pin: String,
        #[arg(long)]
        ca_file: PathBuf,
        #[arg(long, default_value_t = 300)]
        ttl: u64,
        /// Print a scannable enrollment QR code to stdout.
        #[arg(long)]
        qr: bool,
        /// Write a scannable enrollment QR code as an SVG file.
        #[arg(long)]
        qr_svg: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Create device keys, redeem an admin invitation and write Android files.
    DeviceEnroll {
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        device_id: String,
        #[arg(long)]
        relay: String,
        #[arg(long)]
        relay_server_name: String,
        #[arg(long)]
        relay_pin: String,
        #[arg(long)]
        device_server_name: String,
        #[arg(long)]
        bridge_pin: String,
        #[arg(long, default_value_t = 300)]
        ttl: u64,
        #[arg(long)]
        json: bool,
    },
    /// Write an Android device-agent JSON configuration using existing files.
    DeviceConfig {
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        relay: String,
        #[arg(long)]
        device_id: String,
        #[arg(long)]
        membership_identity_dir: PathBuf,
        #[arg(long)]
        inner_identity_dir: PathBuf,
        #[arg(long)]
        membership_certificate: PathBuf,
        #[arg(long)]
        inner_certificate: PathBuf,
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        relay_server_name: String,
        #[arg(long)]
        relay_pin: String,
        #[arg(long)]
        bridge_server_name: String,
        #[arg(long)]
        bridge_pin: String,
    },
    /// List persisted bridge device mappings.
    Devices {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long, default_value = "127.0.0.1")]
        bind: IpAddr,
        #[arg(long)]
        json: bool,
    },
    /// Print a device's persisted loopback endpoint.
    Endpoint {
        #[arg(long)]
        data_dir: PathBuf,
        alias: String,
        #[arg(long, default_value = "127.0.0.1")]
        bind: IpAddr,
        #[arg(long)]
        json: bool,
    },
    /// Invoke stock adb against a device's persisted loopback endpoint.
    Adb {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long, default_value = "127.0.0.1")]
        bind: IpAddr,
        alias: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Switch a wireless-connected device to adb TCP mode using stock adb.
    ///
    /// Requires an online debuggable development app (run-as) so it can persist
    /// local-adbd-port before adbd restarts. The device then listens on plain
    /// TCP; switch back with stock `adb usb` or reboot to close that listener.
    Tcpip {
        #[arg(long)]
        data_dir: PathBuf,
        #[arg(long, default_value = "127.0.0.1")]
        bind: IpAddr,
        #[arg(long, default_value_t = 5555)]
        port: u16,
        #[arg(long)]
        json: bool,
        alias: String,
    },
    /// Run a loopback bridge endpoint with explicit development certificates.
    Bridge {
        /// JSON launch profile. Do not combine with explicit bridge options.
        #[arg(long, short = 'p')]
        profile: Option<PathBuf>,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long)]
        identity_dir: Option<PathBuf>,
        #[arg(long)]
        certificate: Option<PathBuf>,
        #[arg(long)]
        root: Option<PathBuf>,
        #[arg(long)]
        relay_server_name: Option<String>,
        #[arg(long)]
        relay_pin: Option<String>,
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long)]
        device_pin: Option<String>,
        #[arg(long)]
        device_server_name: Option<String>,
        #[arg(long)]
        alias: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
}

#[derive(Subcommand)]
enum PkiCommand {
    /// Generate a new owner-only development CA in DIR (ca.key and ca.der).
    Init {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Issue a certificate for an existing identity key.
    Issue {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        identity_dir: PathBuf,
        #[arg(long)]
        role: Role,
        #[arg(long)]
        usage: PkiUsage,
        #[arg(long)]
        name: String,
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum PkiUsage {
    Client,
    Server,
    Both,
}

#[derive(Subcommand)]
enum RegistryCommand {
    /// Create a short-lived single-use enrollment invitation.
    Invite {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        role: RegistryRole,
        /// 64 hexadecimal characters for a device member.
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long, default_value_t = 300)]
        ttl: u64,
        #[arg(long)]
        json: bool,
    },
    /// List registered members, including revoked records.
    List {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Revoke a registered member by full SPKI hex.
    Revoke {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        peer_spki: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum RegistryRole {
    Bridge,
    Device,
}

impl RegistryRole {
    fn name(self) -> &'static str {
        match self {
            Self::Bridge => "bridge",
            Self::Device => "device",
        }
    }
}

#[derive(Subcommand)]
enum AdminCommand {
    /// Read local service health, not relay connectivity.
    Status {
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Create a registry invitation through the private admin socket.
    Invite {
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        role: RegistryRole,
        #[arg(long)]
        device_id: Option<String>,
        #[arg(long, default_value_t = 300)]
        ttl: u64,
        #[arg(long)]
        json: bool,
    },
    /// List registry members through the private admin socket.
    List {
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Revoke a registry member through the private admin socket.
    Revoke {
        #[arg(long)]
        runtime_dir: Option<PathBuf>,
        #[arg(long)]
        peer_spki: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Print a TOML template to stdout. No files are modified.
    Example { role: Role },
    /// Validate TOML from a path or '-' for stdin.
    Check {
        file: PathBuf,
        /// Require a specific role.
        #[arg(long)]
        role: Option<Role>,
        /// Emit one JSON object, including on validation failure.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum IdentityAction {
    Init,
    Show,
}

#[derive(Clone, Copy, ValueEnum)]
enum Role {
    Server,
    Bridge,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Bridge => "bridge",
        }
    }
}

struct Failure(&'static str, String);

fn validate(input: impl Read, role: Option<Role>) -> Result<Config, Failure> {
    const MAX_BYTES: u64 = 65536;
    let mut bytes = Vec::new();
    input
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Failure("io", e.to_string()))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Failure("size", "configuration exceeds 64 KiB".into()));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| Failure("encoding", "configuration must be UTF-8".into()))?;
    let config = config::parse(text).map_err(|e| Failure(e.code(), e.to_string()))?;
    if let Some(expected) = role
        && config.role_name() != expected.name()
    {
        return Err(Failure(
            "role",
            format!("expected a {} configuration", expected.name()),
        ));
    }
    Ok(config)
}

fn runtime_path(dir: Option<PathBuf>) -> Result<PathBuf, Failure> {
    dir.or_else(|| {
        std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(|v| PathBuf::from(v).join("adbwire"))
    })
    .ok_or_else(|| Failure("runtime_dir", "set --runtime-dir or XDG_RUNTIME_DIR".into()))
}

fn read_der(path: &Path) -> Result<Vec<u8>, Failure> {
    let file = File::open(path).map_err(|e| Failure("io", e.to_string()))?;
    let mut bytes = Vec::new();
    file.take(65 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| Failure("io", e.to_string()))?;
    if bytes.is_empty() || bytes.len() > 64 * 1024 {
        return Err(Failure(
            "bridge_args",
            "certificate file must be 1 through 65536 DER bytes".into(),
        ));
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

fn encode_hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        write!(output, "{byte:02x}").unwrap();
    }
    output
}

fn registry_error(error: adbwire_registry::Error) -> Failure {
    Failure(error.code(), error.to_string())
}

fn registry_role(kind: MemberKind) -> &'static str {
    match kind {
        MemberKind::Bridge => "bridge",
        MemberKind::Device(_) => "device",
    }
}

fn admin_call(
    runtime_dir: Option<PathBuf>,
    payload: serde_json::Value,
) -> Result<serde_json::Value, Failure> {
    let path = runtime_path(runtime_dir)?;
    let mut request =
        serde_json::to_vec(&payload).map_err(|_| Failure("admin", "invalid request".into()))?;
    request.push(b'\n');
    let response = adbwire_server::admin_request(&path, &request, 64 * 1024)
        .map_err(|error| Failure("admin", error.to_string()))?;
    let value: serde_json::Value = serde_json::from_slice(&response)
        .map_err(|_| Failure("admin", "invalid admin response".into()))?;
    if value.get("ok") != Some(&serde_json::Value::Bool(true)) {
        let message = value
            .get("message")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("registry request failed");
        return Err(Failure("admin", message.into()));
    }
    Ok(value)
}

fn parse_device(value: &str) -> Result<Enrollment, Failure> {
    let bytes = decode_hex(value, 32)
        .filter(|bytes| bytes.len() == 32)
        .ok_or_else(|| {
            Failure(
                "registry_args",
                "device id must be 64 hexadecimal characters".into(),
            )
        })?;
    let bytes: [u8; 32] = bytes.try_into().unwrap();
    let device = adbwire_registry::DeviceId::from_bytes(bytes)
        .map_err(|_| Failure("registry_args", "device id must not be all zero".into()))?;
    Ok(Enrollment::Device(device))
}

fn pki_error(error: adbwire_pki::Error) -> Failure {
    Failure(error.code(), error.to_string())
}

fn validate_pin(value: &str, label: &str) -> Result<(), Failure> {
    decode_hex(value, 4096)
        .filter(|bytes| !bytes.is_empty())
        .map(|_| ())
        .ok_or_else(|| Failure("device_config", format!("{label} must be hex encoded")))
}

const DEVICE_APP_PACKAGE: &str = "dev.adbwire.adbwire";
const TCPIP_RECONNECT_TIMEOUT: Duration = Duration::from_secs(30);

fn adb_output<I, S>(args: I) -> Result<std::process::Output, Failure>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    std::process::Command::new("adb")
        .args(args)
        .output()
        .map_err(|error| Failure("tcpip_adb", error.to_string()))
}

fn bounded_diagnostic(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    text.trim().chars().take(240).collect()
}

fn adb_diagnostic(output: &std::process::Output) -> String {
    let stderr = bounded_diagnostic(&output.stderr);
    if !stderr.is_empty() {
        return stderr;
    }
    let stdout = bounded_diagnostic(&output.stdout);
    if !stdout.is_empty() {
        return stdout;
    }
    format!("adb exited with {}", output.status)
}

fn switch_to_tcpip(endpoint: &str, port: u16) -> Result<(), Failure> {
    if port == 0 {
        return Err(Failure("tcpip_args", "port must be 1 through 65535".into()));
    }
    let state = adb_output(["-s", endpoint, "get-state"])?;
    if !state.status.success() || String::from_utf8_lossy(&state.stdout).trim() != "device" {
        return Err(Failure(
            "tcpip_device",
            format!(
                "device at {endpoint} is not online ({})",
                adb_diagnostic(&state)
            ),
        ));
    }

    let port_text = port.to_string();
    let persist = format!(
        "run-as {DEVICE_APP_PACKAGE} sh -c 'mkdir -p files && echo {port} > files/local-adbd-port && cat files/local-adbd-port'"
    );
    let written = adb_output(["-s", endpoint, "shell", &persist])?;
    if !written.status.success()
        || String::from_utf8_lossy(&written.stdout).trim() != port_text.as_str()
    {
        return Err(Failure(
            "tcpip_app",
            format!(
                "could not persist local-adbd-port through the debuggable app ({})",
                adb_diagnostic(&written)
            ),
        ));
    }

    let switched = adb_output(["-s", endpoint, "tcpip", &port_text])?;
    if !switched.status.success() {
        return Err(Failure(
            "tcpip_adb",
            format!("stock adb tcpip failed ({})", adb_diagnostic(&switched)),
        ));
    }

    let deadline = Instant::now() + TCPIP_RECONNECT_TIMEOUT;
    loop {
        let _ = adb_output(["disconnect", endpoint])?;
        let _ = adb_output(["connect", endpoint])?;
        let state = adb_output(["-s", endpoint, "get-state"])?;
        if state.status.success() && String::from_utf8_lossy(&state.stdout).trim() == "device" {
            break;
        }
        if Instant::now() >= deadline {
            return Err(Failure(
                "tcpip_timeout",
                format!("device at {endpoint} did not reconnect after tcpip {port}"),
            ));
        }
        std::thread::sleep(Duration::from_millis(500));
    }

    let verify = adb_output(["-s", endpoint, "shell", "getprop service.adb.tcp.port"])?;
    if !verify.status.success()
        || String::from_utf8_lossy(&verify.stdout).trim() != port_text.as_str()
    {
        return Err(Failure(
            "tcpip_verify",
            format!(
                "service.adb.tcp.port did not verify as {port} ({})",
                adb_diagnostic(&verify)
            ),
        ));
    }
    Ok(())
}

fn mapping_endpoint(bind: IpAddr, port: u16) -> Result<SocketAddr, Failure> {
    if !bind.is_loopback() {
        return Err(Failure(
            "bridge_bind",
            "bind must be a loopback address".into(),
        ));
    }
    Ok(SocketAddr::new(bind, port))
}

fn run_pki(command: PkiCommand) -> Result<(), Failure> {
    match command {
        PkiCommand::Init {
            dir,
            json: json_output,
        } => {
            let pki = Pki::init(&dir).map_err(pki_error)?;
            let ca = dir.join("ca.der");
            if json_output {
                println!(
                    "{}",
                    json!({"ok":true,"dir":dir.to_string_lossy(),"ca":ca.to_string_lossy(),
                    "ca_bytes":pki.ca_der().as_ref().len()})
                );
            } else {
                println!("Development CA created: {}", ca.display());
                println!("CA key is stored in the owner-only directory; never commit or share it.");
            }
            Ok(())
        }
        PkiCommand::Issue {
            dir,
            identity_dir,
            role,
            usage,
            name,
            out,
            json: json_output,
        } => {
            let pki = Pki::open(&dir).map_err(pki_error)?;
            let identity_role = match role {
                Role::Server => identity::Role::Server,
                Role::Bridge => identity::Role::Bridge,
            };
            let usage = match usage {
                PkiUsage::Client => UsageKind::Client,
                PkiUsage::Server => UsageKind::Server,
                PkiUsage::Both => UsageKind::Both,
            };
            let issued = pki
                .issue(&identity_dir, identity_role, &name, usage)
                .map_err(pki_error)?;
            std::fs::write(&out, issued.certificate.as_ref())
                .map_err(|error| Failure("io", error.to_string()))?;
            if json_output {
                println!(
                    "{}",
                    json!({"ok":true,"certificate":out.to_string_lossy(),
                    "spki":encode_hex(&issued.spki)})
                );
            } else {
                println!("Certificate: {}", out.display());
                println!("SPKI pin: {}", encode_hex(&issued.spki));
            }
            Ok(())
        }
    }
}

fn run_registry(command: RegistryCommand) -> Result<(), Failure> {
    match command {
        RegistryCommand::Invite {
            dir,
            role,
            device_id,
            ttl,
            json: json_output,
        } => {
            let enrollment = match (role, device_id) {
                (RegistryRole::Bridge, None) => Enrollment::Bridge,
                (RegistryRole::Bridge, Some(_)) => {
                    return Err(Failure(
                        "registry_args",
                        "bridge invitations must not include --device-id".into(),
                    ));
                }
                (RegistryRole::Device, None) => {
                    return Err(Failure(
                        "registry_args",
                        "device invitations require --device-id".into(),
                    ));
                }
                (RegistryRole::Device, Some(value)) => parse_device(&value)?,
            };
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| Failure("registry_time", "system clock is before epoch".into()))?
                .as_secs();
            let mut registry = Registry::open(&dir).map_err(registry_error)?;
            let token = registry
                .create_invite(enrollment, now, ttl)
                .map_err(registry_error)?;
            let token_hex = encode_hex(token.as_bytes());
            let device_hex = match enrollment {
                Enrollment::Bridge => None,
                Enrollment::Device(device) => Some(encode_hex(device.as_bytes())),
            };
            if json_output {
                println!(
                    "{}",
                    json!({"ok":true,"role":role.name(),"token":token_hex,
                        "device_id":device_hex,"ttl":ttl,"expires":now.saturating_add(ttl)})
                );
            } else {
                println!(
                    "Role: {}\nToken: {}\nTTL: {ttl}s\nThis token is shown once and stored only as a hash.",
                    role.name(),
                    token_hex
                );
            }
            Ok(())
        }
        RegistryCommand::List {
            dir,
            json: json_output,
        } => {
            let registry = Registry::open(&dir).map_err(registry_error)?;
            let members = registry.members().map_err(registry_error)?;
            if json_output {
                let entries: Vec<_> = members
                    .iter()
                    .map(|member| {
                        let device = match member.kind {
                            MemberKind::Bridge => None,
                            MemberKind::Device(device) => Some(encode_hex(device.as_bytes())),
                        };
                        json!({"peer_spki":encode_hex(&member.peer_spki),
                            "inner_spki":member.inner_spki.as_ref().map(|pin| encode_hex(pin)),
                            "role":registry_role(member.kind),
                            "device_id":device,"revoked":member.revoked})
                    })
                    .collect();
                println!("{}", json!({"ok":true,"members":entries}));
            } else if members.is_empty() {
                println!("No registered members.");
            } else {
                for member in members {
                    let device = match member.kind {
                        MemberKind::Bridge => "-".into(),
                        MemberKind::Device(device) => encode_hex(device.as_bytes()),
                    };
                    println!(
                        "{} {} {} {}",
                        registry_role(member.kind),
                        encode_hex(&member.peer_spki),
                        device,
                        if member.revoked { "revoked" } else { "active" }
                    );
                }
            }
            Ok(())
        }
        RegistryCommand::Revoke {
            dir,
            peer_spki,
            json: json_output,
        } => {
            let peer_spki = decode_hex(&peer_spki, 4096)
                .filter(|bytes| !bytes.is_empty())
                .ok_or_else(|| {
                    Failure(
                        "registry_args",
                        "peer SPKI must be hex encoded and at most 4096 bytes".into(),
                    )
                })?;
            let mut registry = Registry::open(&dir).map_err(registry_error)?;
            registry.revoke(&peer_spki).map_err(registry_error)?;
            if json_output {
                println!(
                    "{}",
                    json!({"ok":true,"revoked":true,"peer_spki":encode_hex(&peer_spki)})
                );
            } else {
                println!("Revoked member: {}", encode_hex(&peer_spki));
            }
            Ok(())
        }
    }
}

fn enrollment_link(document: &serde_json::Value) -> Result<String, String> {
    let compact = serde_json::to_vec(document).map_err(|error| error.to_string())?;
    if compact.is_empty() || compact.len() > 64 * 1024 {
        return Err("bootstrap is too large".into());
    }
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder
        .write_all(&compact)
        .map_err(|error| error.to_string())?;
    let compressed = encoder.finish().map_err(|error| error.to_string())?;
    if compressed.len() > 1600 {
        return Err("compressed bootstrap is too large for a QR code".into());
    }
    Ok(format!(
        "adbwire://enroll?d={}",
        URL_SAFE_NO_PAD.encode(compressed)
    ))
}

fn render_enrollment_qr(link: &str, svg_path: Option<&Path>, terminal: bool) -> Result<(), String> {
    let code = qrcode::QrCode::with_error_correction_level(link.as_bytes(), qrcode::EcLevel::M)
        .map_err(|error| error.to_string())?;
    if terminal {
        let image = code
            .render::<qrcode::render::unicode::Dense1x2>()
            .quiet_zone(true)
            .build();
        println!("{image}");
    }
    if let Some(path) = svg_path {
        let svg = code
            .render::<qrcode::render::svg::Color>()
            .min_dimensions(320, 320)
            .quiet_zone(true)
            .build();
        std::fs::write(path, svg).map_err(|error| error.to_string())?;
        std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn run(cmd: Command) -> Result<(), Failure> {
    match cmd {
        Command::Identity {
            action,
            role,
            dir,
            json,
        } => {
            let kind = match role {
                Role::Server => identity::Role::Server,
                Role::Bridge => identity::Role::Bridge,
            };
            let public = match action {
                IdentityAction::Init => identity::init(&dir, kind),
                IdentityAction::Show => identity::show(&dir, kind),
            }
            .map_err(|err| Failure(err.code(), err.to_string()))?;
            if json {
                println!(
                    "{}",
                    json!({"ok":true,"role":role.name(),"node_id":public.node_id,
                    "fingerprint":public.fingerprint})
                );
            } else {
                println!(
                    "Role: {}\nNode ID: {}\nFingerprint: {}",
                    role.name(),
                    public.node_id,
                    public.fingerprint
                );
            }
            Ok(())
        }
        Command::Server {
            profile,
            config,
            runtime_dir,
            data_dir,
            relay_bind,
            identity_dir,
            relay_cert,
            relay_ca,
            relay_server_name,
            relay_allow_public,
            pki_dir,
            enroll_bind,
        } => {
            let (
                config,
                runtime_dir,
                data_dir,
                relay_bind,
                identity_dir,
                relay_cert,
                relay_ca,
                relay_server_name,
                relay_allow_public,
                pki_dir,
                enroll_bind,
            ) = if let Some(profile_path) = profile {
                if config.is_some()
                    || runtime_dir.is_some()
                    || data_dir.is_some()
                    || relay_bind.is_some()
                    || identity_dir.is_some()
                    || relay_cert.is_some()
                    || relay_ca.is_some()
                    || relay_server_name.is_some()
                    || relay_allow_public
                    || pki_dir.is_some()
                    || enroll_bind.is_some()
                {
                    return Err(Failure(
                        "server_args",
                        "provide either --profile or explicit server options, not both".into(),
                    ));
                }
                let (profile, base) =
                    load_profile::<ServerProfile>(&profile_path, "server_profile")?;
                (
                    resolve_profile_path(&base, profile.config),
                    profile
                        .runtime_dir
                        .map(|path| resolve_profile_path(&base, path)),
                    resolve_profile_path(&base, profile.data_dir),
                    profile.relay_bind,
                    profile
                        .identity_dir
                        .map(|path| resolve_profile_path(&base, path)),
                    profile
                        .relay_cert
                        .map(|path| resolve_profile_path(&base, path)),
                    profile
                        .relay_ca
                        .map(|path| resolve_profile_path(&base, path)),
                    profile.relay_server_name,
                    profile.allow_public,
                    profile
                        .pki_dir
                        .map(|path| resolve_profile_path(&base, path)),
                    profile.enroll_bind,
                )
            } else {
                (
                    required(config, "server_args", "--config")?,
                    runtime_dir,
                    required(data_dir, "server_args", "--data-dir")?,
                    relay_bind,
                    identity_dir,
                    relay_cert,
                    relay_ca,
                    relay_server_name,
                    relay_allow_public,
                    pki_dir,
                    enroll_bind,
                )
            };
            let file = File::open(config).map_err(|e| Failure("io", e.to_string()))?;
            let cfg = validate(file, Some(Role::Server))?;
            let config::Role::Server(server) = cfg.role else {
                unreachable!()
            };
            let relay = match (
                relay_bind,
                identity_dir,
                relay_cert,
                relay_ca,
                relay_server_name,
                enroll_bind,
            ) {
                (None, None, None, None, None, None) if !relay_allow_public => None,
                (
                    Some(bind),
                    Some(identity_dir),
                    Some(certificate),
                    Some(root),
                    Some(server_name),
                    enroll_bind,
                ) => Some(adbwire_server::RelayOptions {
                    bind,
                    identity_dir,
                    certificate,
                    root,
                    server_name,
                    allow_public: relay_allow_public,
                    enroll_bind,
                }),
                _ => {
                    return Err(Failure(
                        "relay_args",
                        "provide --relay-bind, --identity-dir, --relay-cert, --relay-ca and --relay-server-name together".into(),
                    ));
                }
            };
            adbwire_server::serve(
                server,
                cfg.mode,
                &runtime_path(runtime_dir)?,
                &data_dir,
                relay,
                pki_dir,
            )
            .map_err(|e| Failure("server", e.to_string()))
        }
        Command::Admin(command) => match command {
            AdminCommand::Status { runtime_dir, json } => {
                let status = adbwire_server::status(&runtime_path(runtime_dir)?)
                    .map_err(|e| Failure("admin", e.to_string()))?;
                if json {
                    println!("{}", json!({"ok":true, "status":status}));
                } else {
                    println!(
                        "Local management: ready\nRelay: {}\nPID: {}\nUptime: {}s\nStarts: {}",
                        status.relay_address.as_deref().unwrap_or("inactive"),
                        status.pid,
                        status.uptime_secs,
                        status.starts
                    );
                }
                Ok(())
            }
            AdminCommand::Invite {
                runtime_dir,
                role,
                device_id,
                ttl,
                json: json_output,
            } => {
                let device = match (role, device_id) {
                    (RegistryRole::Bridge, None) => Ok(None),
                    (RegistryRole::Bridge, Some(_)) => Err(Failure(
                        "registry_args",
                        "bridge invitations must not include --device-id".into(),
                    )),
                    (RegistryRole::Device, None) => Err(Failure(
                        "registry_args",
                        "device invitations require --device-id".into(),
                    )),
                    (RegistryRole::Device, Some(value)) => {
                        parse_device(&value).map(|enrollment| match enrollment {
                            Enrollment::Device(device) => Some(encode_hex(device.as_bytes())),
                            Enrollment::Bridge => None,
                        })
                    }
                }?;
                let value = admin_call(
                    runtime_dir,
                    json!({"op":"registry_invite","role":role.name(),"device_id":device,"ttl":ttl}),
                )?;
                if json_output {
                    println!("{value}");
                } else {
                    let token = value["token"].as_str().unwrap_or("");
                    println!(
                        "Role: {}\nToken: {}\nTTL: {ttl}s\nThis token is shown once and stored only as a hash.",
                        role.name(),
                        token
                    );
                }
                Ok(())
            }
            AdminCommand::List {
                runtime_dir,
                json: json_output,
            } => {
                let value = admin_call(runtime_dir, json!({"op":"registry_list"}))?;
                if json_output {
                    println!("{value}");
                } else {
                    let members = value["members"].as_array().cloned().unwrap_or_default();
                    if members.is_empty() {
                        println!("No registered members.");
                    } else {
                        for member in members {
                            println!(
                                "{} {} {} {}",
                                member["role"].as_str().unwrap_or("-"),
                                member["peer_spki"].as_str().unwrap_or("-"),
                                member["device_id"].as_str().unwrap_or("-"),
                                if member["revoked"].as_bool().unwrap_or(false) {
                                    "revoked"
                                } else {
                                    "active"
                                }
                            );
                        }
                    }
                }
                Ok(())
            }
            AdminCommand::Revoke {
                runtime_dir,
                peer_spki,
                json: json_output,
            } => {
                let peer_spki = decode_hex(&peer_spki, 4096)
                    .filter(|bytes| !bytes.is_empty())
                    .ok_or_else(|| {
                        Failure(
                            "registry_args",
                            "peer SPKI must be hex encoded and at most 4096 bytes".into(),
                        )
                    })?;
                let value = admin_call(
                    runtime_dir,
                    json!({"op":"registry_revoke","peer_spki":encode_hex(&peer_spki)}),
                )?;
                if json_output {
                    println!("{value}");
                } else {
                    println!("Revoked member: {}", encode_hex(&peer_spki));
                }
                Ok(())
            }
        },
        Command::Registry(command) => run_registry(command),
        Command::Pki(command) => run_pki(command),
        Command::Devices {
            data_dir,
            bind,
            json: json_output,
        } => {
            if !bind.is_loopback() {
                return Err(Failure(
                    "bridge_bind",
                    "bind must be a loopback address".into(),
                ));
            }
            let store = BridgeStore::open(&data_dir)
                .map_err(|error| Failure(error.code(), error.to_string()))?;
            let mappings = store
                .mappings()
                .map_err(|error| Failure(error.code(), error.to_string()))?;
            if json_output {
                let entries: Vec<_> = mappings
                    .iter()
                    .map(|mapping| {
                        json!({"alias":mapping.alias,
                            "device_id":encode_hex(mapping.device_id.as_bytes()),
                            "port":mapping.port,
                            "endpoint":SocketAddr::new(bind, mapping.port).to_string()})
                    })
                    .collect();
                println!("{}", json!({"ok":true,"devices":entries}));
            } else if mappings.is_empty() {
                println!("No bridge devices.");
            } else {
                for mapping in mappings {
                    println!(
                        "{} {} {} {}",
                        mapping.alias,
                        encode_hex(mapping.device_id.as_bytes()),
                        mapping.port,
                        SocketAddr::new(bind, mapping.port)
                    );
                }
            }
            Ok(())
        }
        Command::Endpoint {
            data_dir,
            alias,
            bind,
            json: json_output,
        } => {
            let store = BridgeStore::open(&data_dir)
                .map_err(|error| Failure(error.code(), error.to_string()))?;
            let mapping = store
                .find_by_alias(&alias)
                .map_err(|error| Failure(error.code(), error.to_string()))?;
            let endpoint = mapping_endpoint(bind, mapping.port)?;
            if json_output {
                println!(
                    "{}",
                    json!({"ok":true,"alias":mapping.alias,
                    "device_id":encode_hex(mapping.device_id.as_bytes()),
                    "port":mapping.port,"endpoint":endpoint.to_string()})
                );
            } else {
                println!("{endpoint}");
            }
            Ok(())
        }
        Command::Adb {
            data_dir,
            bind,
            alias,
            args,
        } => {
            let store = BridgeStore::open(&data_dir)
                .map_err(|error| Failure(error.code(), error.to_string()))?;
            let mapping = store
                .find_by_alias(&alias)
                .map_err(|error| Failure(error.code(), error.to_string()))?;
            let endpoint = mapping_endpoint(bind, mapping.port)?;
            let status = std::process::Command::new("adb")
                .arg("-s")
                .arg(endpoint.to_string())
                .args(args)
                .status()
                .map_err(|error| Failure("adb", error.to_string()))?;
            std::process::exit(status.code().unwrap_or(1));
        }
        Command::Tcpip {
            data_dir,
            bind,
            alias,
            port,
            json: json_output,
        } => {
            if port == 0 {
                return Err(Failure("tcpip_args", "port must be 1 through 65535".into()));
            }
            let store = BridgeStore::open(&data_dir)
                .map_err(|error| Failure(error.code(), error.to_string()))?;
            let mapping = store
                .find_by_alias(&alias)
                .map_err(|error| Failure(error.code(), error.to_string()))?;
            let endpoint = mapping_endpoint(bind, mapping.port)?;
            switch_to_tcpip(&endpoint.to_string(), port)?;
            if json_output {
                println!(
                    "{}",
                    json!({"ok":true,"alias":mapping.alias,
                    "device_id":encode_hex(mapping.device_id.as_bytes()),
                    "port":port,"endpoint":endpoint.to_string()})
                );
            } else {
                println!("{} {} tcpip {}", mapping.alias, endpoint, port);
            }
            Ok(())
        }
        Command::DeviceBootstrap {
            runtime_dir,
            output,
            enroll,
            relay,
            device_id,
            relay_server_name,
            relay_pin,
            device_server_name,
            bridge_pin,
            ca_file,
            ttl,
            qr,
            qr_svg,
            json: json_output,
        } => {
            let device_bytes = decode_hex(&device_id, 32)
                .filter(|bytes| bytes.len() == 32)
                .ok_or_else(|| {
                    Failure(
                        "device_bootstrap",
                        "device id must be 64 hexadecimal characters".into(),
                    )
                })?;
            let device_bytes: [u8; 32] = device_bytes.try_into().unwrap();
            adbwire_registry::DeviceId::from_bytes(device_bytes).map_err(|_| {
                Failure("device_bootstrap", "device id must not be all zero".into())
            })?;
            validate_pin(&relay_pin, "relay pin")?;
            validate_pin(&bridge_pin, "bridge pin")?;
            if relay_server_name.is_empty()
                || device_server_name.is_empty()
                || relay_server_name.len() > 253
                || device_server_name.len() > 253
            {
                return Err(Failure("device_bootstrap", "invalid server names".into()));
            }
            for (label, value) in [("enroll", &enroll), ("relay", &relay)] {
                let Some((host, port)) = value.rsplit_once(':') else {
                    return Err(Failure(
                        "device_bootstrap",
                        format!("{label} must be host:port"),
                    ));
                };
                if host.is_empty()
                    || port.parse::<std::num::NonZeroU16>().is_err()
                    || value.contains(char::is_whitespace)
                {
                    return Err(Failure(
                        "device_bootstrap",
                        format!("{label} must be host:port"),
                    ));
                }
            }
            let ca = std::fs::read(&ca_file).map_err(|error| Failure("io", error.to_string()))?;
            if ca.is_empty() || ca.len() > 64 * 1024 {
                return Err(Failure(
                    "device_bootstrap",
                    "invalid CA certificate file".into(),
                ));
            }
            let invite = admin_call(
                runtime_dir,
                json!({"op":"registry_invite","role":"device","device_id":device_id,"ttl":ttl}),
            )?;
            let token = invite["token"].as_str().unwrap_or_default();
            let document = json!({
                "enroll": enroll,
                "relay": relay,
                "relay_server_name": relay_server_name,
                "relay_pin": relay_pin,
                "device_id": device_id,
                "device_name": device_server_name,
                "bridge_pin": bridge_pin,
                "token": token,
                "ca_certificate": encode_hex(&ca)
            });
            let mut bytes = serde_json::to_vec_pretty(&document)
                .map_err(|error| Failure("device_bootstrap", error.to_string()))?;
            bytes.push(b'\n');
            std::fs::write(&output, bytes).map_err(|error| Failure("io", error.to_string()))?;
            std::fs::set_permissions(&output, std::os::unix::fs::PermissionsExt::from_mode(0o600))
                .map_err(|error| Failure("io", error.to_string()))?;
            let qr_link = if qr || qr_svg.is_some() {
                let link =
                    enrollment_link(&document).map_err(|error| Failure("enrollment_qr", error))?;
                render_enrollment_qr(&link, qr_svg.as_deref(), qr && !json_output)
                    .map_err(|error| Failure("enrollment_qr", error))?;
                Some(link)
            } else {
                None
            };
            if json_output {
                let mut value =
                    json!({"ok":true,"output":output.to_string_lossy(),"device_id":device_id});
                if let Some(link) = qr_link {
                    value["qr_link"] = json!(link);
                }
                println!("{value}");
            } else {
                println!("Device bootstrap written: {}", output.display());
            }
            Ok(())
        }
        Command::DeviceEnroll {
            runtime_dir,
            output,
            device_id,
            relay,
            relay_server_name,
            relay_pin,
            device_server_name,
            bridge_pin,
            ttl,
            json: json_output,
        } => {
            let device_bytes = decode_hex(&device_id, 32)
                .filter(|bytes| bytes.len() == 32)
                .ok_or_else(|| {
                    Failure(
                        "device_enroll",
                        "device id must be 64 hexadecimal characters".into(),
                    )
                })?;
            let device_bytes: [u8; 32] = device_bytes.try_into().unwrap();
            adbwire_registry::DeviceId::from_bytes(device_bytes)
                .map_err(|_| Failure("device_enroll", "device id must not be all zero".into()))?;
            validate_pin(&relay_pin, "relay pin")?;
            validate_pin(&bridge_pin, "bridge pin")?;
            if relay_server_name.is_empty()
                || device_server_name.is_empty()
                || relay_server_name.len() > 253
                || device_server_name.len() > 253
            {
                return Err(Failure(
                    "device_enroll",
                    "server names must be 1 through 253 characters".into(),
                ));
            }
            let Some((host, port)) = relay.rsplit_once(':') else {
                return Err(Failure("device_enroll", "relay must be host:port".into()));
            };
            if host.is_empty()
                || port.parse::<std::num::NonZeroU16>().is_err()
                || relay.contains(char::is_whitespace)
            {
                return Err(Failure("device_enroll", "relay must be host:port".into()));
            }
            if output.exists() {
                return Err(Failure(
                    "device_enroll",
                    "output directory already exists".into(),
                ));
            }
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&output)
                .map_err(|error| Failure("io", error.to_string()))?;
            let membership_dir = output.join("membership");
            let inner_dir = output.join("inner");
            identity::init(&membership_dir, identity::Role::Bridge)
                .map_err(|error| Failure(error.code(), error.to_string()))?;
            identity::init(&inner_dir, identity::Role::Server)
                .map_err(|error| Failure(error.code(), error.to_string()))?;
            let membership_csr = adbwire_pki::make_request(
                &membership_dir,
                identity::Role::Bridge,
                &device_server_name,
                UsageKind::Client,
            )
            .map_err(pki_error)?;
            let inner_csr = adbwire_pki::make_request(
                &inner_dir,
                identity::Role::Server,
                &device_server_name,
                UsageKind::Server,
            )
            .map_err(pki_error)?;
            let invite = admin_call(
                runtime_dir.clone(),
                json!({"op":"registry_invite","role":"device","device_id":device_id,"ttl":ttl}),
            )?;
            let token = invite["token"].as_str().unwrap_or_default().to_string();
            let enrolled = admin_call(
                runtime_dir,
                json!({
                    "op":"registry_enroll",
                    "token":token,
                    "device_id":device_id,
                    "device_name":device_server_name,
                    "membership_csr":encode_hex(&membership_csr),
                    "inner_csr":encode_hex(&inner_csr)
                }),
            )?;
            let write_hex = |field: &str, path: &std::path::Path| -> Result<(), Failure> {
                let bytes = decode_hex(enrolled[field].as_str().unwrap_or_default(), 64 * 1024)
                    .ok_or_else(|| Failure("device_enroll", format!("invalid {field} response")))?;
                std::fs::write(path, bytes).map_err(|error| Failure("io", error.to_string()))?;
                std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
                    .map_err(|error| Failure("io", error.to_string()))
            };
            write_hex("membership_certificate", &output.join("membership.der"))?;
            write_hex("inner_certificate", &output.join("inner.der"))?;
            write_hex("ca_certificate", &output.join("ca.der"))?;
            let base = "/data/user/0/dev.adbwire.adbwire/files/agent";
            let document = json!({
                "relay": relay,
                "device_id": device_id,
                "membership_identity_dir": format!("{base}/membership"),
                "inner_identity_dir": format!("{base}/inner"),
                "membership_certificate": format!("{base}/membership.der"),
                "inner_certificate": format!("{base}/inner.der"),
                "root": format!("{base}/ca.der"),
                "relay_server_name": relay_server_name,
                "relay_pin": relay_pin,
                "bridge_server_name": device_server_name,
                "bridge_pin": bridge_pin
            });
            let mut bytes = serde_json::to_vec_pretty(&document)
                .map_err(|error| Failure("device_enroll", error.to_string()))?;
            bytes.push(b'\n');
            let config_path = output.join("device-agent.json");
            std::fs::write(&config_path, bytes)
                .map_err(|error| Failure("io", error.to_string()))?;
            std::fs::set_permissions(
                &config_path,
                std::os::unix::fs::PermissionsExt::from_mode(0o600),
            )
            .map_err(|error| Failure("io", error.to_string()))?;
            if json_output {
                println!(
                    "{}",
                    json!({"ok":true,"output":output.to_string_lossy(),
                    "membership_spki":enrolled["membership_spki"],
                    "inner_spki":enrolled["inner_spki"]})
                );
            } else {
                println!("Device bundle written: {}", output.display());
                println!(
                    "Push output contents into the app files directory (agent/* and device-agent.json)."
                );
            }
            Ok(())
        }
        Command::DeviceConfig {
            output,
            relay,
            device_id,
            membership_identity_dir,
            inner_identity_dir,
            membership_certificate,
            inner_certificate,
            root,
            relay_server_name,
            relay_pin,
            bridge_server_name,
            bridge_pin,
        } => {
            let device_bytes = decode_hex(&device_id, 32)
                .filter(|bytes| bytes.len() == 32)
                .ok_or_else(|| {
                    Failure(
                        "device_config",
                        "device id must be 64 hexadecimal characters".into(),
                    )
                })?;
            let device_bytes: [u8; 32] = device_bytes.try_into().unwrap();
            adbwire_registry::DeviceId::from_bytes(device_bytes)
                .map_err(|_| Failure("device_config", "device id must not be all zero".into()))?;
            validate_pin(&relay_pin, "relay pin")?;
            validate_pin(&bridge_pin, "bridge pin")?;
            if relay_server_name.is_empty()
                || bridge_server_name.is_empty()
                || relay_server_name.len() > 253
                || bridge_server_name.len() > 253
            {
                return Err(Failure(
                    "device_config",
                    "server names must be 1 through 253 characters".into(),
                ));
            }
            let Some((host, port)) = relay.rsplit_once(':') else {
                return Err(Failure("device_config", "relay must be host:port".into()));
            };
            if host.is_empty()
                || port.parse::<std::num::NonZeroU16>().is_err()
                || relay.contains(char::is_whitespace)
            {
                return Err(Failure("device_config", "relay must be host:port".into()));
            }
            let document = json!({
                "relay": relay,
                "device_id": device_id,
                "membership_identity_dir": membership_identity_dir.to_string_lossy(),
                "inner_identity_dir": inner_identity_dir.to_string_lossy(),
                "membership_certificate": membership_certificate.to_string_lossy(),
                "inner_certificate": inner_certificate.to_string_lossy(),
                "root": root.to_string_lossy(),
                "relay_server_name": relay_server_name,
                "relay_pin": relay_pin,
                "bridge_server_name": bridge_server_name,
                "bridge_pin": bridge_pin
            });
            let mut bytes = serde_json::to_vec_pretty(&document)
                .map_err(|error| Failure("device_config", error.to_string()))?;
            bytes.push(b'\n');
            std::fs::write(&output, bytes).map_err(|error| Failure("io", error.to_string()))?;
            std::fs::set_permissions(&output, std::os::unix::fs::PermissionsExt::from_mode(0o600))
                .map_err(|error| Failure("io", error.to_string()))?;
            println!("Device configuration written: {}", output.display());
            Ok(())
        }
        Command::Bridge {
            profile,
            config,
            data_dir,
            identity_dir,
            certificate,
            root,
            relay_server_name,
            relay_pin,
            device_id,
            device_pin,
            device_server_name,
            alias,
            port,
        } => {
            let (
                config,
                data_dir,
                identity_dir,
                certificate,
                root,
                relay_server_name,
                relay_pin,
                device_id,
                device_pin,
                device_server_name,
                alias,
                port,
            ) = if let Some(profile_path) = profile {
                if config.is_some()
                    || data_dir.is_some()
                    || identity_dir.is_some()
                    || certificate.is_some()
                    || root.is_some()
                    || relay_server_name.is_some()
                    || relay_pin.is_some()
                    || device_id.is_some()
                    || device_pin.is_some()
                    || device_server_name.is_some()
                    || alias.is_some()
                    || port.is_some()
                {
                    return Err(Failure(
                        "bridge_args",
                        "provide either --profile or explicit bridge options, not both".into(),
                    ));
                }
                let (profile, base) =
                    load_profile::<BridgeProfile>(&profile_path, "bridge_profile")?;
                (
                    resolve_profile_path(&base, profile.config),
                    resolve_profile_path(&base, profile.data_dir),
                    resolve_profile_path(&base, profile.identity_dir),
                    resolve_profile_path(&base, profile.certificate),
                    resolve_profile_path(&base, profile.root),
                    profile.relay_server_name,
                    profile.relay_pin,
                    profile.device_id,
                    profile.device_pin,
                    profile.device_server_name,
                    profile.alias,
                    profile.port,
                )
            } else {
                (
                    required(config, "bridge_args", "--config")?,
                    required(data_dir, "bridge_args", "--data-dir")?,
                    required(identity_dir, "bridge_args", "--identity-dir")?,
                    required(certificate, "bridge_args", "--certificate")?,
                    required(root, "bridge_args", "--root")?,
                    required(relay_server_name, "bridge_args", "--relay-server-name")?,
                    required(relay_pin, "bridge_args", "--relay-pin")?,
                    required(device_id, "bridge_args", "--device-id")?,
                    device_pin,
                    required(device_server_name, "bridge_args", "--device-server-name")?,
                    alias.unwrap_or_else(default_alias),
                    port,
                )
            };
            let file = File::open(config).map_err(|e| Failure("io", e.to_string()))?;
            let cfg = validate(file, Some(Role::Bridge))?;
            let config::Role::Bridge(bridge_config) = cfg.role else {
                unreachable!()
            };
            let relay_pin = decode_hex(&relay_pin, 4096)
                .filter(|bytes| !bytes.is_empty())
                .ok_or_else(|| Failure("bridge_args", "relay pin must be hex encoded".into()))?;
            let device_bytes = decode_hex(&device_id, 32)
                .filter(|bytes| bytes.len() == 32)
                .ok_or_else(|| {
                    Failure(
                        "bridge_args",
                        "device id must be 64 hexadecimal characters".into(),
                    )
                })?;
            let device_bytes: [u8; 32] = device_bytes.try_into().unwrap();
            let device_id = adbwire_registry::DeviceId::from_bytes(device_bytes)
                .map_err(|_| Failure("bridge_args", "device id must not be all zero".into()))?;
            let certificate = CertificateDer::from(read_der(&certificate)?);
            let root = CertificateDer::from(read_der(&root)?);
            let relay_endpoint = Endpoint::new(
                identity::Role::Bridge,
                &identity_dir,
                vec![certificate.clone()],
                vec![root.clone()],
                &relay_server_name,
                &relay_pin,
            )
            .map_err(|error| Failure("bridge", error.to_string()))?;
            let relay_address = bridge_config
                .relay
                .to_socket_addrs()
                .map_err(|e| Failure("bridge", e.to_string()))?
                .next()
                .ok_or_else(|| Failure("bridge", "relay address did not resolve".into()))?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| Failure("bridge", e.to_string()))?;
            let device_pin = match device_pin {
                Some(pin) => decode_hex(&pin, 4096)
                    .filter(|bytes| !bytes.is_empty())
                    .ok_or_else(|| {
                        Failure("bridge_args", "device pin must be hex encoded".into())
                    })?,
                None => runtime
                    .block_on(resolve_device_pin(
                        relay_address,
                        &relay_endpoint,
                        device_id,
                    ))
                    .map_err(|error| Failure(error.code(), error.to_string()))?,
            };
            let device_endpoint = Endpoint::new(
                identity::Role::Bridge,
                &identity_dir,
                vec![certificate],
                vec![root],
                &device_server_name,
                &device_pin,
            )
            .map_err(|error| Failure("bridge", error.to_string()))?;
            let mut store = BridgeStore::open(&data_dir)
                .map_err(|error| Failure(error.code(), error.to_string()))?;
            let mapped = store
                .endpoint(
                    device_id,
                    &alias,
                    port,
                    bridge_config.bind,
                    bridge_config.first_port.get(),
                )
                .map_err(|error| Failure(error.code(), error.to_string()))?;
            let local = mapped
                .local_addr()
                .map_err(|e| Failure("bridge", e.to_string()))?;
            let bridge_runtime = BridgeRuntime::from_endpoint(
                mapped,
                relay_address,
                relay_endpoint,
                device_endpoint,
            );
            eprintln!(
                "{}",
                json!({"event":"bridge_ready","listen":local.to_string(),
                    "alias":alias,"device_id":encode_hex(device_id.as_bytes())})
            );
            runtime
                .block_on(bridge_runtime.serve())
                .map_err(|e| Failure("bridge", e.to_string()))
        }
        Command::Config(ConfigCommand::Example { role }) => {
            print!(
                "{}",
                match role {
                    Role::Server => config::SERVER_EXAMPLE,
                    Role::Bridge => config::BRIDGE_EXAMPLE,
                }
            );
            Ok(())
        }
        Command::Config(ConfigCommand::Check { file, role, json }) => {
            let cfg = if file.as_os_str() == "-" {
                validate(io::stdin().lock(), role)?
            } else {
                let file = File::open(file).map_err(|e| Failure("io", e.to_string()))?;
                validate(file, role)?
            };
            if json {
                println!(
                    "{}",
                    json!({"ok":true, "version":config::VERSION, "role":cfg.role_name(), "mode":cfg.mode})
                );
            } else {
                println!(
                    "Valid {} configuration (v{}).",
                    cfg.role_name(),
                    config::VERSION
                );
            }
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    let cmd = Cli::parse().command;
    let json_output = matches!(
        &cmd,
        Command::Identity { json: true, .. }
            | Command::Admin(AdminCommand::Status { json: true, .. })
            | Command::Admin(AdminCommand::Invite { json: true, .. })
            | Command::Admin(AdminCommand::List { json: true, .. })
            | Command::Admin(AdminCommand::Revoke { json: true, .. })
            | Command::Config(ConfigCommand::Check { json: true, .. })
            | Command::Registry(RegistryCommand::Invite { json: true, .. })
            | Command::Registry(RegistryCommand::List { json: true, .. })
            | Command::Registry(RegistryCommand::Revoke { json: true, .. })
            | Command::Pki(PkiCommand::Init { json: true, .. })
            | Command::Pki(PkiCommand::Issue { json: true, .. })
            | Command::DeviceEnroll { json: true, .. }
            | Command::DeviceBootstrap { json: true, .. }
            | Command::Devices { json: true, .. }
            | Command::Endpoint { json: true, .. }
            | Command::Tcpip { json: true, .. }
    );
    let server = matches!(cmd, Command::Server { .. });
    match run(cmd) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure(code, message)) => {
            let error = json!({"ok":false,"error":code,"message":message});
            if json_output {
                println!("{error}");
            } else if server {
                eprintln!("{error}");
            } else {
                eprintln!("adbwire: {code}: {message}");
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enrollment_link_round_trips_bootstrap() {
        let document = json!({"enroll":"host:17444","relay":"host:443","token":"abc"});
        let link = enrollment_link(&document).unwrap();
        let encoded = link.strip_prefix("adbwire://enroll?d=").unwrap();
        let compressed = URL_SAFE_NO_PAD.decode(encoded).unwrap();
        let mut decoder = flate2::read::GzDecoder::new(&compressed[..]);
        let mut text = String::new();
        decoder.read_to_string(&mut text).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            document
        );
    }
}
