//! Persistent relay membership registry. No network listener, enrollment
//! transport, Android authorization or production certificate issuance.
use adbwire_route::Membership;
pub use adbwire_route::{DeviceId, MemberKind};
use ring::{
    digest::{SHA256, digest},
    rand::{SecureRandom, SystemRandom},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use rustix::process::geteuid;
use std::{
    fs::{self, DirBuilder, Permissions},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::Path,
};
use zeroize::Zeroizing;

pub const TOKEN_BYTES: usize = 32;
pub const MAX_INVITE_TTL_SECS: u64 = 600;
const MAX_SPKI_BYTES: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("registry data directory or database is unsafe")]
    Unsafe,
    #[error("registry storage operation failed")]
    Storage,
    #[error("could not generate enrollment token")]
    Generate,
    #[error("invalid enrollment lifetime")]
    Ttl,
    #[error("time value is out of range")]
    Time,
    #[error("invalid peer public key")]
    Peer,
    #[error("enrollment invitation was not found")]
    InviteNotFound,
    #[error("enrollment invitation has expired")]
    InviteExpired,
    #[error("peer identity is revoked")]
    Revoked,
    #[error("peer identity is already registered")]
    AlreadyRegistered,
    #[error("device identifier is already registered")]
    DeviceRegistered,
    #[error("member was not found")]
    NotFound,
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unsafe => "registry_unsafe",
            Self::Storage => "registry_storage",
            Self::Generate => "registry_generate",
            Self::Ttl => "registry_ttl",
            Self::Time => "registry_time",
            Self::Peer => "registry_peer",
            Self::InviteNotFound => "registry_invite_not_found",
            Self::InviteExpired => "registry_invite_expired",
            Self::Revoked => "registry_revoked",
            Self::AlreadyRegistered => "registry_already_registered",
            Self::DeviceRegistered => "registry_device_registered",
            Self::NotFound => "registry_not_found",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Enrollment {
    Bridge,
    Device(DeviceId),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Member {
    pub peer_spki: Vec<u8>,
    pub kind: MemberKind,
    pub revoked: bool,
    pub inner_spki: Option<Vec<u8>>,
}

/// Short-lived bearer credential. It is returned once and stored only as a hash.
pub struct EnrollmentToken(Zeroizing<Vec<u8>>);

impl EnrollmentToken {
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn from_bytes(bytes: [u8; TOKEN_BYTES]) -> Self {
        Self(Zeroizing::new(bytes.to_vec()))
    }
}

pub struct Registry {
    db: Connection,
}

fn private_dir(path: &Path) -> Result<(), Error> {
    if path.as_os_str().is_empty() {
        return Err(Error::Unsafe);
    }
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(|_| Error::Unsafe)?;
    let meta = fs::symlink_metadata(path).map_err(|_| Error::Unsafe)?;
    if !meta.is_dir() || meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err(Error::Unsafe);
    }
    Ok(())
}

fn check_database(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_file()
                || meta.nlink() != 1
                || meta.uid() != geteuid().as_raw()
                || meta.mode() & 0o077 != 0
            {
                return Err(Error::Unsafe);
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Error::Unsafe),
    }
}

impl Registry {
    pub fn open(data_dir: &Path) -> Result<Self, Error> {
        private_dir(data_dir)?;
        let path = data_dir.join("registry.db");
        check_database(&path)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let db = Connection::open_with_flags(&path, flags).map_err(|_| Error::Storage)?;
        fs::set_permissions(&path, Permissions::from_mode(0o600)).map_err(|_| Error::Storage)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS members (
                peer_spki BLOB PRIMARY KEY NOT NULL,
                kind TEXT NOT NULL CHECK (kind IN ('bridge', 'device')),
                device_id BLOB UNIQUE,
                revoked INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1)),
                inner_spki BLOB,
                CHECK ((kind = 'bridge' AND device_id IS NULL)
                    OR (kind = 'device' AND device_id IS NOT NULL))
            );
            CREATE TABLE IF NOT EXISTS invites (
                token_hash BLOB PRIMARY KEY NOT NULL,
                kind TEXT NOT NULL CHECK (kind IN ('bridge', 'device')),
                device_id BLOB,
                expires_at INTEGER NOT NULL,
                CHECK ((kind = 'bridge' AND device_id IS NULL)
                    OR (kind = 'device' AND device_id IS NOT NULL))
            );
            CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY NOT NULL,
                value INTEGER NOT NULL
            );
            INSERT OR IGNORE INTO meta (key, value) VALUES ('revision', 0);",
        )
        .map_err(|_| Error::Storage)?;
        let has_inner_spki = {
            let mut statement = db
                .prepare("PRAGMA table_info(members)")
                .map_err(|_| Error::Storage)?;
            let columns = statement
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(|_| Error::Storage)?;
            let mut found = false;
            for column in columns {
                if column.map_err(|_| Error::Storage)? == "inner_spki" {
                    found = true;
                    break;
                }
            }
            found
        };
        if !has_inner_spki {
            db.execute("ALTER TABLE members ADD COLUMN inner_spki BLOB", [])
                .map_err(|_| Error::Storage)?;
        }
        Ok(Self { db })
    }

    pub fn create_invite(
        &mut self,
        role: Enrollment,
        now_unix_secs: u64,
        ttl_secs: u64,
    ) -> Result<EnrollmentToken, Error> {
        if ttl_secs == 0 || ttl_secs > MAX_INVITE_TTL_SECS {
            return Err(Error::Ttl);
        }
        let expires = now_unix_secs.checked_add(ttl_secs).ok_or(Error::Time)?;
        let expires_at = i64::try_from(expires).map_err(|_| Error::Time)?;
        let mut raw = Zeroizing::new(vec![0u8; TOKEN_BYTES]);
        SystemRandom::new()
            .fill(&mut raw[..])
            .map_err(|_| Error::Generate)?;
        let token_hash = digest(&SHA256, &raw);
        let (kind, device_id) = match role {
            Enrollment::Bridge => ("bridge", None),
            Enrollment::Device(device) => ("device", Some(device.as_bytes().to_vec())),
        };
        self.db
            .execute(
                "INSERT INTO invites (token_hash, kind, device_id, expires_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![token_hash.as_ref(), kind, device_id, expires_at],
            )
            .map_err(|_| Error::Storage)?;
        Ok(EnrollmentToken(raw))
    }

    pub fn redeem(
        &mut self,
        token: &EnrollmentToken,
        peer_spki: &[u8],
        now_unix_secs: u64,
    ) -> Result<Member, Error> {
        self.redeem_with_inner(token, peer_spki, None, now_unix_secs)
    }

    pub fn redeem_with_inner(
        &mut self,
        token: &EnrollmentToken,
        peer_spki: &[u8],
        inner_spki: Option<&[u8]>,
        now_unix_secs: u64,
    ) -> Result<Member, Error> {
        if peer_spki.is_empty() || peer_spki.len() > MAX_SPKI_BYTES {
            return Err(Error::Peer);
        }
        if inner_spki.is_some_and(|pin| pin.is_empty() || pin.len() > MAX_SPKI_BYTES) {
            return Err(Error::Peer);
        }
        let now = i64::try_from(now_unix_secs).map_err(|_| Error::Time)?;
        let token_hash = digest(&SHA256, token.as_bytes());
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Storage)?;
        let invite: Option<(String, Option<Vec<u8>>, i64)> = tx
            .query_row(
                "SELECT kind, device_id, expires_at FROM invites WHERE token_hash = ?1",
                params![token_hash.as_ref()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|_| Error::Storage)?;
        let Some((kind, device_id, expires_at)) = invite else {
            return Err(Error::InviteNotFound);
        };
        if now >= expires_at {
            return Err(Error::InviteExpired);
        }
        let existing: Option<i64> = tx
            .query_row(
                "SELECT revoked FROM members WHERE peer_spki = ?1",
                params![peer_spki],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| Error::Storage)?;
        if let Some(revoked) = existing {
            return Err(if revoked != 0 {
                Error::Revoked
            } else {
                Error::AlreadyRegistered
            });
        }
        let member_kind = match kind.as_str() {
            "bridge" => MemberKind::Bridge,
            "device" => {
                let raw = device_id.as_deref().ok_or(Error::Storage)?;
                let bytes: [u8; 32] = raw.try_into().map_err(|_| Error::Storage)?;
                let device = DeviceId::from_bytes(bytes).map_err(|_| Error::Storage)?;
                let exists: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM members WHERE device_id = ?1",
                        params![raw],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|_| Error::Storage)?;
                if exists.is_some() {
                    return Err(Error::DeviceRegistered);
                }
                MemberKind::Device(device)
            }
            _ => return Err(Error::Storage),
        };
        if matches!(member_kind, MemberKind::Bridge) && inner_spki.is_some() {
            return Err(Error::Peer);
        }
        tx.execute(
            "INSERT INTO members (peer_spki, kind, device_id, revoked, inner_spki)
             VALUES (?1, ?2, ?3, 0, ?4)",
            params![peer_spki, kind, device_id, inner_spki],
        )
        .map_err(|_| Error::Storage)?;
        tx.execute(
            "DELETE FROM invites WHERE token_hash = ?1",
            params![token_hash.as_ref()],
        )
        .map_err(|_| Error::Storage)?;
        tx.execute(
            "UPDATE meta SET value = value + 1 WHERE key = 'revision'",
            [],
        )
        .map_err(|_| Error::Storage)?;
        tx.commit().map_err(|_| Error::Storage)?;
        Ok(Member {
            peer_spki: peer_spki.to_vec(),
            kind: member_kind,
            revoked: false,
            inner_spki: inner_spki.map(ToOwned::to_owned),
        })
    }

    pub fn invite_role(
        &self,
        token: &EnrollmentToken,
        now_unix_secs: u64,
    ) -> Result<Enrollment, Error> {
        let now = i64::try_from(now_unix_secs).map_err(|_| Error::Time)?;
        let token_hash = digest(&SHA256, token.as_bytes());
        let row: Option<(String, Option<Vec<u8>>, i64)> = self
            .db
            .query_row(
                "SELECT kind, device_id, expires_at FROM invites WHERE token_hash = ?1",
                params![token_hash.as_ref()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|_| Error::Storage)?;
        let Some((kind, device_id, expires_at)) = row else {
            return Err(Error::InviteNotFound);
        };
        if now >= expires_at {
            return Err(Error::InviteExpired);
        }
        match kind.as_str() {
            "bridge" => Ok(Enrollment::Bridge),
            "device" => {
                let raw = device_id.ok_or(Error::Storage)?;
                let bytes: [u8; 32] = raw.as_slice().try_into().map_err(|_| Error::Storage)?;
                let device = DeviceId::from_bytes(bytes).map_err(|_| Error::Storage)?;
                Ok(Enrollment::Device(device))
            }
            _ => Err(Error::Storage),
        }
    }

    pub fn revoke(&mut self, peer_spki: &[u8]) -> Result<(), Error> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| Error::Storage)?;
        let existing: Option<i64> = tx
            .query_row(
                "SELECT revoked FROM members WHERE peer_spki = ?1",
                params![peer_spki],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| Error::Storage)?;
        let Some(revoked) = existing else {
            return Err(Error::NotFound);
        };
        if revoked == 0 {
            tx.execute(
                "UPDATE members SET revoked = 1 WHERE peer_spki = ?1",
                params![peer_spki],
            )
            .map_err(|_| Error::Storage)?;
            tx.execute(
                "UPDATE meta SET value = value + 1 WHERE key = 'revision'",
                [],
            )
            .map_err(|_| Error::Storage)?;
        }
        tx.commit().map_err(|_| Error::Storage)?;
        Ok(())
    }

    pub fn prune_expired(&mut self, now_unix_secs: u64) -> Result<usize, Error> {
        let now = i64::try_from(now_unix_secs).map_err(|_| Error::Time)?;
        self.db
            .execute("DELETE FROM invites WHERE expires_at <= ?1", params![now])
            .map_err(|_| Error::Storage)
    }

    pub fn revision(&self) -> Result<u64, Error> {
        let value: i64 = self
            .db
            .query_row("SELECT value FROM meta WHERE key = 'revision'", [], |row| {
                row.get(0)
            })
            .map_err(|_| Error::Storage)?;
        u64::try_from(value).map_err(|_| Error::Storage)
    }

    pub fn members(&self) -> Result<Vec<Member>, Error> {
        let mut statement = self
            .db
            .prepare(
                "SELECT peer_spki, kind, device_id, revoked, inner_spki FROM members
                 ORDER BY rowid",
            )
            .map_err(|_| Error::Storage)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<Vec<u8>>>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<Vec<u8>>>(4)?,
                ))
            })
            .map_err(|_| Error::Storage)?;
        let mut members = Vec::new();
        for row in rows {
            let (peer_spki, kind, device_id, revoked, inner_spki) =
                row.map_err(|_| Error::Storage)?;
            let kind = match kind.as_str() {
                "bridge" => MemberKind::Bridge,
                "device" => {
                    let raw = device_id.ok_or(Error::Storage)?;
                    let bytes: [u8; 32] = raw.as_slice().try_into().map_err(|_| Error::Storage)?;
                    let device = DeviceId::from_bytes(bytes).map_err(|_| Error::Storage)?;
                    MemberKind::Device(device)
                }
                _ => return Err(Error::Storage),
            };
            members.push(Member {
                peer_spki,
                kind,
                revoked: revoked != 0,
                inner_spki,
            });
        }
        Ok(members)
    }

    pub fn device_inner_spki(&self, device: DeviceId) -> Result<Option<Vec<u8>>, Error> {
        let value: Option<Option<Vec<u8>>> = self
            .db
            .query_row(
                "SELECT inner_spki FROM members
                 WHERE kind = 'device' AND device_id = ?1 AND revoked = 0",
                params![device.as_bytes()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| Error::Storage)?;
        Ok(value.flatten())
    }

    /// Build the current active allowlist. Revoked members are excluded and
    /// the result can be supplied directly to the transport endpoint.
    pub fn membership(&self) -> Result<Membership, Error> {
        let mut statement = self
            .db
            .prepare(
                "SELECT peer_spki, kind, device_id FROM members
                 WHERE revoked = 0 ORDER BY rowid",
            )
            .map_err(|_| Error::Storage)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<Vec<u8>>>(2)?,
                ))
            })
            .map_err(|_| Error::Storage)?;
        let mut membership = Membership::new();
        for row in rows {
            let (peer_spki, kind, device_id) = row.map_err(|_| Error::Storage)?;
            match kind.as_str() {
                "bridge" => membership
                    .add_bridge(peer_spki)
                    .map_err(|_| Error::Storage)?,
                "device" => {
                    let raw = device_id.ok_or(Error::Storage)?;
                    let bytes: [u8; 32] = raw.as_slice().try_into().map_err(|_| Error::Storage)?;
                    let device = DeviceId::from_bytes(bytes).map_err(|_| Error::Storage)?;
                    membership
                        .add_device(peer_spki, device)
                        .map_err(|_| Error::Storage)?;
                }
                _ => return Err(Error::Storage),
            }
        }
        Ok(membership)
    }
}
