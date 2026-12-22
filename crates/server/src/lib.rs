//! Local control plane only. No relay transport is started here.
use adbwire_config::{Mode, Server};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    fs::{self, DirBuilder, File, Permissions},
    io,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    runtime::Builder,
    signal::unix::{SignalKind, signal},
    time::timeout,
};

const REQUEST: &[u8] = b"status/1\n";
const DEADLINE: Duration = Duration::from_secs(2);
const SOCKET: &str = "admin.sock";

#[derive(Debug, Serialize, Deserialize)]
pub struct Status {
    pub api_version: u32,
    pub version: String,
    pub pid: u32,
    pub uptime_secs: u64,
    pub starts: i64,
    pub relay_active: bool,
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

pub fn serve(server: Server, mode: Mode, runtime: &Path, data: &Path) -> io::Result<()> {
    Builder::new_current_thread().enable_all().build()?.block_on(async {
        let mut term = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        let socket = AdminSocket::bind(runtime).await?;
        let starts = record_start(data)?;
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
                    tokio::spawn(async move {
                        let _permit = permit;
                        let _ = timeout(DEADLINE, async {
                            let mut request = [0; REQUEST.len()];
                            peer.read_exact(&mut request).await?;
                            if request != REQUEST { return Ok(()); }
                            let status = Status {
                                api_version: 1, version: env!("CARGO_PKG_VERSION").into(),
                                pid: std::process::id(), uptime_secs: started.elapsed().as_secs(),
                                starts, relay_active: false, configured_mode: mode,
                                max_sessions: server.max_sessions.get(), max_devices: server.max_devices.get(),
                            };
                            peer.write_all(&serde_json::to_vec(&status)?).await
                        }).await;
                    });
                }
            }
        }
        drop(socket);
        eprintln!("{}", json!({"event":"stopped"}));
        Ok(())
    })
}

pub fn status(directory: &Path) -> io::Result<Status> {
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
                peer.write_all(REQUEST).await?;
                let mut buf = Vec::new();
                peer.take(4097).read_to_end(&mut buf).await?;
                let status: Status = serde_json::from_slice(&buf).map_err(io::Error::other)?;
                if buf.len() > 4096 || status.api_version != 1 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "invalid admin response",
                    ));
                }
                Ok(status)
            })
            .await?
        })
}
