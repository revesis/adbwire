//! Local control plane only. No relay transport is started here.
use adbwire_config::{Mode, Server};
use adbwire_identity::Role;
use adbwire_pki::{Pki, UsageKind};
use adbwire_registry::{DeviceId, Enrollment, EnrollmentToken, MemberKind, Registry};
use adbwire_relay::Relay;
use adbwire_transport::{Endpoint, EnrollmentServerEndpoint};
use rusqlite::{Connection, OpenFlags};
use rustls_pki_types::CertificateDer;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs::{self, DirBuilder, File, Permissions},
    io::{self, Read},
    net::SocketAddr,
    num::NonZeroUsize,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UnixListener, UnixStream},
    runtime::Builder,
    signal::unix::{SignalKind, signal},
    time::timeout,
};

const REQUEST: &[u8] = b"status/1\n";
const DEADLINE: Duration = Duration::from_secs(2);
const MAX_REQUEST: usize = 16 * 1024;
const SOCKET: &str = "admin.sock";

#[derive(Debug, Deserialize)]
#[serde(tag = "op", deny_unknown_fields)]
enum RegistryRequest {
    #[serde(rename = "registry_invite")]
    Invite {
        role: RegistryRole,
        #[serde(default)]
        device_id: Option<String>,
        ttl: u64,
    },
    #[serde(rename = "registry_list")]
    List,
    #[serde(rename = "registry_revoke")]
    Revoke { peer_spki: String },
    #[serde(rename = "registry_enroll")]
    Enroll {
        token: String,
        device_id: String,
        device_name: String,
        membership_csr: String,
        inner_csr: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum RegistryRole {
    Bridge,
    Device,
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

fn registry_error(error: adbwire_registry::Error) -> serde_json::Value {
    json!({"ok":false,"error":error.code(),"message":error.to_string()})
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Status {
    pub api_version: u32,
    pub version: String,
    pub pid: u32,
    pub uptime_secs: u64,
    pub starts: i64,
    pub relay_active: bool,
    pub relay_address: Option<String>,
    pub configured_mode: Mode,
    pub max_sessions: u16,
    pub max_devices: u16,
}

fn private_dir(path: &Path, create: bool) -> io::Result<File> {
    if create {
        DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected an owner-only directory (0700), not a symlink",
        ));
    }
    File::open(path)
}

struct AdminSocket {
    listener: UnixListener,
    path: PathBuf,
    inode: u64,
    _lock: File,
}

impl AdminSocket {
    async fn bind(directory: &Path) -> io::Result<Self> {
        let lock = private_dir(directory, true)?;
        lock.try_lock().map_err(|_| {
            io::Error::new(
                io::ErrorKind::AddrInUse,
                "cannot lock runtime directory; another instance may be running",
            )
        })?;
        let path = directory.join(SOCKET);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_socket() => {
                // Only reclaim a refused socket under our exclusive directory lock.
                match timeout(DEADLINE, UnixStream::connect(&path)).await {
                    Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionRefused => {
                        fs::remove_file(&path)?
                    }
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::AddrInUse,
                            "admin socket in use",
                        ));
                    }
                }
            }
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "unexpected admin socket path",
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let listener = UnixListener::bind(&path)?;
        let inode = fs::symlink_metadata(&path)?.ino();
        let bound = Self {
            listener,
            path,
            inode,
            _lock: lock,
        };
        fs::set_permissions(&bound.path, Permissions::from_mode(0o600))?;
        Ok(bound)
    }
}

impl Drop for AdminSocket {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.file_type().is_socket() && m.ino() == self.inode)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn handle_registry_request(
    line: &[u8],
    registry: &StdMutex<Registry>,
    pki: &Option<Arc<StdMutex<Pki>>>,
) -> io::Result<Vec<u8>> {
    let request: RegistryRequest = serde_json::from_slice(line)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid request"))?;
    let response = match request {
        RegistryRequest::Invite {
            role,
            device_id,
            ttl,
        } => {
            let enrollment = match (role, device_id) {
                (RegistryRole::Bridge, None) => Ok(Enrollment::Bridge),
                (RegistryRole::Bridge, Some(_)) => Err((
                    "registry_args",
                    "bridge invitations must not include device_id",
                )),
                (RegistryRole::Device, None) => {
                    Err(("registry_args", "device invitations require device_id"))
                }
                (RegistryRole::Device, Some(value)) => decode_hex(&value, 32)
                    .filter(|bytes| bytes.len() == 32)
                    .ok_or((
                        "registry_args",
                        "device id must be 64 hexadecimal characters",
                    ))
                    .and_then(|bytes| {
                        let bytes: [u8; 32] = bytes.try_into().unwrap();
                        DeviceId::from_bytes(bytes)
                            .map(Enrollment::Device)
                            .map_err(|_| ("registry_args", "device id must not be all zero"))
                    }),
            };
            match enrollment {
                Ok(enrollment) => {
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_err(|_| io::Error::other("clock"))?
                        .as_secs();
                    let mut registry = registry
                        .lock()
                        .map_err(|_| io::Error::other("registry state"))?;
                    match registry.create_invite(enrollment, now, ttl) {
                        Ok(token) => {
                            let role = match enrollment {
                                Enrollment::Bridge => "bridge",
                                Enrollment::Device(_) => "device",
                            };
                            let device = match enrollment {
                                Enrollment::Bridge => None,
                                Enrollment::Device(device) => Some(encode_hex(device.as_bytes())),
                            };
                            json!({
                                "ok":true,"role":role,
                                "token":encode_hex(token.as_bytes()),
                                "device_id":device,"ttl":ttl,
                                "expires":now.saturating_add(ttl)
                            })
                        }
                        Err(error) => registry_error(error),
                    }
                }
                Err((code, message)) => json!({"ok":false,"error":code,"message":message}),
            }
        }
        RegistryRequest::List => {
            let registry = registry
                .lock()
                .map_err(|_| io::Error::other("registry state"))?;
            match registry.members() {
                Ok(members) => {
                    let entries: Vec<_> = members
                        .iter()
                        .map(|member| {
                            let device = match member.kind {
                                MemberKind::Bridge => None,
                                MemberKind::Device(device) => Some(encode_hex(device.as_bytes())),
                            };
                            let role = match member.kind {
                                MemberKind::Bridge => "bridge",
                                MemberKind::Device(_) => "device",
                            };
                            json!({"peer_spki":encode_hex(&member.peer_spki),
                                "inner_spki":member.inner_spki.as_ref().map(|pin| encode_hex(pin)),
                                "role":role,"device_id":device,"revoked":member.revoked})
                        })
                        .collect();
                    json!({"ok":true,"members":entries})
                }
                Err(error) => registry_error(error),
            }
        }
        RegistryRequest::Enroll {
            token,
            device_id,
            device_name,
            membership_csr,
            inner_csr,
        } => {
            let Some(pki) = pki else {
                return serde_json::to_vec(&json!({
                    "ok":false,"error":"pki_unavailable",
                    "message":"server started without --pki-dir"
                }))
                .map_err(io::Error::other);
            };
            let parse =
                || -> Result<(EnrollmentToken, DeviceId, Vec<u8>, Vec<u8>), serde_json::Value> {
                    let token_bytes = decode_hex(&token, 32)
                    .filter(|bytes| bytes.len() == 32)
                    .ok_or_else(|| json!({"ok":false,"error":"registry_args","message":"invalid token"}))?;
                    let device_bytes: [u8; 32] = decode_hex(&device_id, 32)
                    .and_then(|bytes| bytes.try_into().ok())
                    .ok_or_else(|| json!({"ok":false,"error":"registry_args","message":"invalid device id"}))?;
                    let device = DeviceId::from_bytes(device_bytes)
                    .map_err(|_| json!({"ok":false,"error":"registry_args","message":"invalid device id"}))?;
                    let membership_csr = decode_hex(&membership_csr, 16 * 1024)
                    .filter(|bytes| !bytes.is_empty())
                    .ok_or_else(|| json!({"ok":false,"error":"registry_args","message":"invalid membership CSR"}))?;
                    let inner_csr = decode_hex(&inner_csr, 16 * 1024)
                    .filter(|bytes| !bytes.is_empty())
                    .ok_or_else(|| json!({"ok":false,"error":"registry_args","message":"invalid inner CSR"}))?;
                    let token = EnrollmentToken::from_bytes(token_bytes.try_into().unwrap());
                    Ok((token, device, membership_csr, inner_csr))
                };
            let (token, device, membership_csr, inner_csr) = match parse() {
                Ok(value) => value,
                Err(value) => return serde_json::to_vec(&value).map_err(io::Error::other),
            };
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| io::Error::other("clock"))?
                .as_secs();
            let invite = {
                let registry = registry
                    .lock()
                    .map_err(|_| io::Error::other("registry state"))?;
                registry.invite_role(&token, now)
            };
            match invite {
                Ok(Enrollment::Device(expected)) if expected == device => {}
                Ok(_) => {
                    return serde_json::to_vec(&json!({
                        "ok":false,"error":"registry_mismatch",
                        "message":"invitation does not match this device"
                    }))
                    .map_err(io::Error::other);
                }
                Err(error) => {
                    return serde_json::to_vec(&registry_error(error)).map_err(io::Error::other);
                }
            }
            let (membership, inner, ca_der) = {
                let pki = pki.lock().map_err(|_| io::Error::other("pki state"))?;
                let membership =
                    match pki.issue_request(&membership_csr, &device_name, UsageKind::Client) {
                        Ok(value) => value,
                        Err(error) => {
                            return serde_json::to_vec(&json!({
                                "ok":false,"error":error.code(),"message":error.to_string()
                            }))
                            .map_err(io::Error::other);
                        }
                    };
                let inner = match pki.issue_request(&inner_csr, &device_name, UsageKind::Server) {
                    Ok(value) => value,
                    Err(error) => {
                        return serde_json::to_vec(&json!({
                            "ok":false,"error":error.code(),"message":error.to_string()
                        }))
                        .map_err(io::Error::other);
                    }
                };
                (membership, inner, pki.ca_der().clone())
            };
            let redeemed = {
                let mut registry = registry
                    .lock()
                    .map_err(|_| io::Error::other("registry state"))?;
                registry.redeem_with_inner(&token, &membership.spki, Some(&inner.spki), now)
            };
            if let Err(error) = redeemed {
                return serde_json::to_vec(&registry_error(error)).map_err(io::Error::other);
            }
            json!({
                "ok":true,
                "membership_spki":encode_hex(&membership.spki),
                "inner_spki":encode_hex(&inner.spki),
                "membership_certificate":encode_hex(membership.certificate.as_ref()),
                "inner_certificate":encode_hex(inner.certificate.as_ref()),
                "ca_certificate":encode_hex(ca_der.as_ref())
            })
        }
        RegistryRequest::Revoke { peer_spki } => {
            let peer_spki = decode_hex(&peer_spki, 4096)
                .filter(|bytes| !bytes.is_empty())
                .ok_or((
                    "registry_args",
                    "peer SPKI must be hex encoded and at most 4096 bytes",
                ));
            match peer_spki {
                Ok(peer_spki) => {
                    let mut registry = registry
                        .lock()
                        .map_err(|_| io::Error::other("registry state"))?;
                    match registry.revoke(&peer_spki) {
                        Ok(()) => json!({"ok":true,"revoked":true,
                            "peer_spki":encode_hex(&peer_spki)}),
                        Err(error) => registry_error(error),
                    }
                }
                Err((code, message)) => json!({"ok":false,"error":code,"message":message}),
            }
        }
    };
    serde_json::to_vec(&response).map_err(io::Error::other)
}

pub struct RelayOptions {
    pub bind: SocketAddr,
    pub identity_dir: PathBuf,
    pub certificate: PathBuf,
    pub root: PathBuf,
    pub server_name: String,
    pub allow_public: bool,
    pub enroll_bind: Option<SocketAddr>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NetworkEnroll {
    token: String,
    device_id: String,
    device_name: String,
    membership_csr: String,
    inner_csr: String,
}

async fn handle_enrollment_connection(
    stream: tokio::net::TcpStream,
    endpoint: Arc<EnrollmentServerEndpoint>,
    registry: Arc<StdMutex<Registry>>,
    pki: Option<Arc<StdMutex<Pki>>>,
) -> io::Result<()> {
    let mut channel = endpoint
        .accept_async(stream)
        .await
        .map_err(|error| io::Error::other(error.to_string()))?;
    let mut request = Vec::new();
    let mut chunk = [0u8; 4096];
    while request.len() < MAX_REQUEST && !request.contains(&b'\n') {
        let read = channel.read(&mut chunk).await?;
        if read == 0 {
            return Ok(());
        }
        request.extend_from_slice(&chunk[..read]);
    }
    if request.len() > MAX_REQUEST || !request.ends_with(b"\n") {
        return Ok(());
    }
    let enroll: NetworkEnroll =
        serde_json::from_slice(&request[..request.len() - 1]).map_err(io::Error::other)?;
    let line = serde_json::to_vec(&json!({
        "op":"registry_enroll",
        "token":enroll.token,
        "device_id":enroll.device_id,
        "device_name":enroll.device_name,
        "membership_csr":enroll.membership_csr,
        "inner_csr":enroll.inner_csr
    }))
    .map_err(io::Error::other)?;
    let mut response = handle_registry_request(&line, &registry, &pki)?;
    response.push(b'\n');
    channel.write_all(&response).await?;
    channel.flush().await?;
    Ok(())
}

fn read_der(path: &Path) -> io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    file.take(65 * 1024).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > 64 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "certificate file must be 1 through 65536 DER bytes",
        ));
    }
    Ok(bytes)
}

fn record_start(data: &Path) -> io::Result<i64> {
    private_dir(data, true)?;
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let path = data.join("adbwire.db");
    let db = Connection::open_with_flags(&path, flags).map_err(io::Error::other)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS counters (name TEXT PRIMARY KEY, value INTEGER NOT NULL);",
    )
    .map_err(io::Error::other)?;
    db.query_row(
        "INSERT INTO counters VALUES ('starts', 1)
        ON CONFLICT(name) DO UPDATE SET value = value + 1 RETURNING value",
        [],
        |row| row.get(0),
    )
    .map_err(io::Error::other)
}

pub fn serve(
    server: Server,
    mode: Mode,
    runtime: &Path,
    data: &Path,
    relay_options: Option<RelayOptions>,
    pki_dir: Option<PathBuf>,
) -> io::Result<()> {
    Builder::new_current_thread().enable_all().build()?.block_on(async {
        let mut term = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        let socket = AdminSocket::bind(runtime).await?;
        let starts = record_start(data)?;
        let registry = Arc::new(StdMutex::new(
            Registry::open(&data.join("registry")).map_err(io::Error::other)?,
        ));
        let pki = pki_dir
            .map(|dir| Pki::open(&dir).map(|value| Arc::new(StdMutex::new(value))))
            .transpose()
            .map_err(io::Error::other)?;
        let (relay_address, relay_task, enroll_task) = if let Some(options) = relay_options {
            let certificate_bytes = read_der(&options.certificate)?;
            let certificate = CertificateDer::from(certificate_bytes.clone());
            let root = CertificateDer::from(read_der(&options.root)?);
            let endpoint = Endpoint::new_with_peers(
                Role::Server,
                &options.identity_dir,
                vec![certificate],
                vec![root],
                &options.server_name,
                Vec::new(),
            )
            .map_err(|error| io::Error::other(error.to_string()))?;
            let max_routes = NonZeroUsize::new(usize::from(server.max_sessions.get())).unwrap();
            let relay = if options.allow_public {
                Relay::bind_public(
                    options.bind,
                    endpoint,
                    Arc::clone(&registry),
                    max_routes,
                )
                .await
            } else {
                Relay::bind(options.bind, endpoint, Arc::clone(&registry), max_routes).await
            }
            .map_err(|error| io::Error::other(error.to_string()))?;
            let address = relay.local_addr()?.to_string();
            let task = tokio::spawn(relay.serve());
            let enroll_task = if let Some(bind) = options.enroll_bind {
                if !bind.ip().is_loopback() && !options.allow_public {
                    return Err(io::Error::other("enrollment bind requires --relay-allow-public"));
                }
                let endpoint = EnrollmentServerEndpoint::new(
                    Role::Server,
                    &options.identity_dir,
                    vec![CertificateDer::from(certificate_bytes)],
                )
                .map_err(|error| io::Error::other(error.to_string()))?;
                let endpoint = Arc::new(endpoint);
                let listener = TcpListener::bind(bind).await?;
                let registry = Arc::clone(&registry);
                let pki = pki.clone();
                Some(tokio::spawn(async move {
                    loop {
                        let Ok((stream, _)) = listener.accept().await else {
                            break;
                        };
                        let endpoint = Arc::clone(&endpoint);
                        let registry = Arc::clone(&registry);
                        let pki = pki.clone();
                        tokio::spawn(async move {
                            let _ = handle_enrollment_connection(stream, endpoint, registry, pki)
                                .await;
                        });
                    }
                }))
            } else {
                None
            };
            (Some(address), Some(task), enroll_task)
        } else {
            (None, None, None)
        };
        let started = Instant::now();
        let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(16));
        eprintln!("{}", json!({"event":"ready","relay_active":false,"starts":starts}));
        loop {
            tokio::select! {
                _ = term.recv() => break,
                _ = interrupt.recv() => break,
                incoming = socket.listener.accept() => {
                    let (mut peer, _) = incoming?;
                    let Ok(permit) = slots.clone().try_acquire_owned() else { continue };
                    let registry = Arc::clone(&registry);
                    let pki = pki.clone();
                    let relay_address = relay_address.clone();
                    tokio::spawn(async move {
                        let _permit = permit;
                        let _ = timeout(DEADLINE, async {
                            let mut request = Vec::with_capacity(MAX_REQUEST);
                            let mut chunk = [0u8; 1024];
                            while request.len() < MAX_REQUEST && !request.contains(&b'\n') {
                                let read = peer.read(&mut chunk).await?;
                                if read == 0 {
                                    break;
                                }
                                request.extend_from_slice(&chunk[..read]);
                            }
                            if request == REQUEST {
                                let status = Status {
                                    api_version: 1, version: env!("CARGO_PKG_VERSION").into(),
                                    pid: std::process::id(), uptime_secs: started.elapsed().as_secs(),
                                    starts,
                                    relay_active: relay_address.is_some(),
                                    relay_address: relay_address.clone(),
                                    configured_mode: mode,
                                    max_sessions: server.max_sessions.get(), max_devices: server.max_devices.get(),
                                };
                                return peer.write_all(&serde_json::to_vec(&status)?).await;
                            }
                            if request.len() > MAX_REQUEST || !request.ends_with(b"\n") {
                                return Ok(());
                            }
                            let line = &request[..request.len() - 1];
                            let response = handle_registry_request(line, &registry, &pki)?;
                            peer.write_all(&response).await
                        }).await;
                    });
                }
            }
        }
        if let Some(task) = relay_task {
            task.abort();
            let _ = task.await;
        }
        if let Some(task) = enroll_task {
            task.abort();
            let _ = task.await;
        }
        drop(socket);
        eprintln!("{}", json!({"event":"stopped"}));
        Ok(())
    })
}

pub fn admin_request(directory: &Path, request: &[u8], limit: u64) -> io::Result<Vec<u8>> {
    private_dir(directory, false)?;
    let path = directory.join(SOCKET);
    if !fs::symlink_metadata(&path)?.file_type().is_socket() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected admin socket",
        ));
    }
    Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            timeout(DEADLINE, async {
                let mut peer = UnixStream::connect(path).await?;
                if peer.peer_cred()?.uid() != rustix::process::geteuid().as_raw() {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "unexpected server owner",
                    ));
                }
                peer.write_all(request).await?;
                let mut buf = Vec::new();
                peer.take(limit + 1).read_to_end(&mut buf).await?;
                if buf.len() as u64 > limit {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid admin response",
                    ));
                }
                Ok(buf)
            })
            .await?
        })
}

pub fn status(directory: &Path) -> io::Result<Status> {
    let buf = admin_request(directory, REQUEST, 4096)?;
    let status: Status = serde_json::from_slice(&buf).map_err(io::Error::other)?;
    if status.api_version != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid admin response",
        ));
    }
    Ok(status)
}
