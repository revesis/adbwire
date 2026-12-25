//! Explicit local identity provisioning. Only public metadata leaves this API.
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
    signature::{Ed25519KeyPair, KeyPair},
};
use rustix::{
    fs::{self, AtFlags, Mode, OFlags, RenameFlags},
    io::Errno,
    process::geteuid,
};
#[cfg(target_os = "android")]
use std::os::unix::fs::PermissionsExt;
use std::{
    fmt::Write as _,
    fs::File,
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
pub enum Role {
    Server,
    Bridge,
}

impl Role {
    fn filename(self) -> &'static str {
        match self {
            Self::Server => "server.key",
            Self::Bridge => "bridge.key",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("identity already exists; use identity show")]
    Exists,
    #[error("identity directory or key not found")]
    Missing,
    #[error("expected an owned 0700 directory and a single-link 0600 regular key file")]
    Unsafe,
    #[error("invalid Ed25519 PKCS#8 identity")]
    Invalid,
    #[error("could not generate identity material")]
    Generate,
    #[error("identity storage operation failed")]
    Storage,
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Exists => "identity_exists",
            Self::Missing => "identity_missing",
            Self::Unsafe => "identity_unsafe",
            Self::Invalid => "identity_invalid",
            Self::Generate => "identity_generate",
            Self::Storage => "identity_storage",
        }
    }
}

impl From<Errno> for Error {
    fn from(e: Errno) -> Self {
        match e {
            Errno::EXIST => Self::Exists,
            Errno::NOENT => Self::Missing,
            Errno::LOOP | Errno::NOTDIR | Errno::ACCESS => Self::Unsafe,
            _ => Self::Storage,
        }
    }
}

impl From<io::Error> for Error {
    fn from(_: io::Error) -> Self {
        Self::Storage
    }
}

pub struct PublicIdentity {
    pub node_id: String,
    pub fingerprint: String,
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(s, "{byte:02x}").unwrap();
    }
    s
}

fn describe(der: &[u8]) -> Result<PublicIdentity, Error> {
    let pair = Ed25519KeyPair::from_pkcs8(der).map_err(|_| Error::Invalid)?;
    Ok(public_identity(pair.public_key().as_ref()))
}

/// SHA-256 fingerprint of a complete DER SubjectPublicKeyInfo. Unlike the raw
/// Ed25519 node fingerprint this hashes the SPKI wrapper received on routes.
pub fn spki_fingerprint(spki: &[u8]) -> String {
    format!("sha256:{}", hex(digest(&SHA256, spki).as_ref()))
}

fn public_identity(raw_ed25519: &[u8]) -> PublicIdentity {
    let hash = hex(digest(&SHA256, raw_ed25519).as_ref());
    PublicIdentity {
        node_id: format!("ed25519:{hash}"),
        fingerprint: format!("sha256:{hash}"),
    }
}

#[cfg(not(target_os = "android"))]
fn directory(path: &Path, create: bool) -> Result<File, Error> {
    let flags = OFlags::DIRECTORY | OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    if path.as_os_str().is_empty() {
        return Err(Error::Unsafe);
    }
    // Open each component separately: O_NOFOLLOW alone follows intermediate
    // links and even a leaf symlink when the supplied path ends in a slash.
    let base = if path.is_absolute() { "/" } else { "." };
    let mut dir = File::from(fs::open(base, flags, Mode::empty())?);
    for component in path.components() {
        use std::path::Component;
        let name = match component {
            Component::RootDir | Component::CurDir => continue,
            Component::Normal(name) => name,
            _ => return Err(Error::Unsafe),
        };
        let fd = match fs::openat(&dir, name, flags, Mode::empty()) {
            Err(Errno::NOENT) if create => {
                match fs::mkdirat(&dir, name, Mode::from_raw_mode(0o700)) {
                    Ok(()) | Err(Errno::EXIST) => (),
                    Err(e) => return Err(e.into()),
                }
                fs::openat(&dir, name, flags, Mode::empty())?
            }
            result => result?,
        };
        dir = File::from(fd);
    }
    check_owner(&dir, 0o700)?;
    Ok(dir)
}

// Android SELinux denies untrusted_app opening "/" and system paths such as
// /data/user/0 contain platform symlinks. Resolve the final path and enforce
// owner-only permissions on the opened directory; Linux keeps the openat walk.
#[cfg(target_os = "android")]
fn directory(path: &Path, create: bool) -> Result<File, Error> {
    if path.as_os_str().is_empty() {
        return Err(Error::Unsafe);
    }
    if create {
        std::fs::create_dir_all(path).map_err(|_| Error::Storage)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|_| Error::Storage)?;
    }
    let canonical = std::fs::canonicalize(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            Error::Missing
        } else {
            Error::Unsafe
        }
    })?;
    let flags = OFlags::DIRECTORY | OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let dir = File::from(fs::open(&canonical, flags, Mode::empty())?);
    check_owner(&dir, 0o700)?;
    Ok(dir)
}

fn check_owner(file: &File, mode: u32) -> Result<(), Error> {
    let meta = file.metadata()?;
    if meta.uid() != geteuid().as_raw() || meta.mode() & 0o7777 != mode {
        return Err(Error::Unsafe);
    }
    Ok(())
}

/// Load a validated PKCS#8 key for in-process TLS use.
/// Never log, serialize or expose this value through a CLI command.
pub fn load_pkcs8(path: &Path, role: Role) -> Result<Zeroizing<Vec<u8>>, Error> {
    read_key(path, role)
}

pub fn show(path: &Path, role: Role) -> Result<PublicIdentity, Error> {
    describe(&read_key(path, role)?)
}

fn read_key(path: &Path, role: Role) -> Result<Zeroizing<Vec<u8>>, Error> {
    let dir = directory(path, false)?;
    let flags =
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY;
    let key = File::from(fs::openat(&dir, role.filename(), flags, Mode::empty())?);
    check_owner(&key, 0o600)?;
    let meta = key.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(Error::Unsafe);
    }
    let mut der = Zeroizing::new(Vec::with_capacity(1025));
    key.take(1025).read_to_end(&mut der)?;
    if der.len() > 1024 {
        return Err(Error::Invalid);
    }
    Ok(der)
}

#[cfg(test)]
mod tls_tests;

pub fn init(path: &Path, role: Role) -> Result<PublicIdentity, Error> {
    let dir = directory(path, true)?;
    let rng = SystemRandom::new();
    let der = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| Error::Generate)?;
    let public = describe(der.as_ref())?;
    let mut nonce = [0; 16];
    rng.fill(&mut nonce).map_err(|_| Error::Generate)?;
    let temp = format!(".pending-{}.key", hex(&nonce));
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut file = File::from(fs::openat(
        &dir,
        temp.as_str(),
        flags,
        Mode::from_raw_mode(0o600),
    )?);

    // Publish only a complete, synced file. Never fall back to a replacing rename.
    let mut publish = || -> Result<(), Error> {
        check_owner(&file, 0o600)?;
        file.write_all(der.as_ref())?;
        file.sync_all()?;
        fs::renameat_with(
            &dir,
            temp.as_str(),
            &dir,
            role.filename(),
            RenameFlags::NOREPLACE,
        )?;
        Ok(())
    };
    if let Err(err) = publish() {
        let _ = fs::unlinkat(&dir, temp.as_str(), AtFlags::empty());
        return Err(err);
    }
    dir.sync_all()?;
    Ok(public)
}
