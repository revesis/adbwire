//! Private Android host-trust records for the enrolled bridge SPKI.
//!
//! The device configuration pins one bridge SPKI; only that identity may be
//! listed or authorized. Policy changes are serialized atomically to a 0600
//! JSON file beside the agent configuration. A missing file means default
//! "ask"; a corrupt or unsafe file fails closed.
use adbwire_identity::spki_fingerprint;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub const POLICY_ASK: i32 = 0;
pub const POLICY_ALLOW_WHILE_RUNNING: i32 = 1;
pub const POLICY_BLOCKED: i32 = 2;

const STORE_FILE: &str = "device-hosts.json";
const MAX_STORE_BYTES: u64 = 64 * 1024;
const MAX_HOSTS: usize = 16;
const MAX_PIN_BYTES: usize = 4096;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Store {
    version: u8,
    hosts: BTreeMap<String, HostRecord>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HostRecord {
    blocked: bool,
    last_approved_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestDecision {
    Deny,
    Ask,
    Allow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostInfo {
    pub pin_hex: String,
    pub fingerprint: String,
    pub policy: i32,
    pub last_approved_at: u64,
}

#[derive(Debug, Clone)]
pub struct HostTrust {
    store_path: PathBuf,
    pin_hex: String,
}

fn hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        write!(output, "{byte:02x}").unwrap();
    }
    output
}

fn decode_hex(value: &str) -> Result<Vec<u8>, &'static str> {
    if value.is_empty() || !value.len().is_multiple_of(2) || value.len() / 2 > MAX_PIN_BYTES {
        return Err("host_pin");
    }
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let high = (pair[0] as char).to_digit(16).ok_or("host_pin")?;
        let low = (pair[1] as char).to_digit(16).ok_or("host_pin")?;
        output.push(((high << 4) | low) as u8);
    }
    Ok(output)
}

fn canonical_pin(value: &str) -> Result<(String, Vec<u8>), &'static str> {
    let bytes = decode_hex(value)?;
    let hex = hex(&bytes);
    Ok((hex, bytes))
}

impl HostTrust {
    pub fn new(config_path: &Path, bridge_pin_hex: &str) -> Result<Self, &'static str> {
        let (pin_hex, _) = canonical_pin(bridge_pin_hex)?;
        let directory = config_path.parent().unwrap_or_else(|| Path::new("."));
        Ok(Self {
            store_path: directory.join(STORE_FILE),
            pin_hex,
        })
    }

    pub fn pin_hex(&self) -> &str {
        &self.pin_hex
    }

    fn read_store(&self) -> Result<Store, &'static str> {
        let meta = match fs::symlink_metadata(&self.store_path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Store {
                    version: 1,
                    hosts: BTreeMap::new(),
                });
            }
            Err(_) => return Err("host_store_io"),
        };
        if !meta.file_type().is_file()
            || meta.len() > MAX_STORE_BYTES
            || meta.permissions().mode() & 0o777 != 0o600
        {
            return Err("host_store_invalid");
        }
        let file = fs::File::open(&self.store_path).map_err(|_| "host_store_io")?;
        let mut bytes = Vec::new();
        file.take(MAX_STORE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "host_store_io")?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_STORE_BYTES {
            return Err("host_store_invalid");
        }
        let mut store: Store = serde_json::from_slice(&bytes).map_err(|_| "host_store_invalid")?;
        if store.version != 1 || store.hosts.len() > MAX_HOSTS {
            return Err("host_store_invalid");
        }
        let mut normalized = BTreeMap::new();
        for (pin, record) in store.hosts {
            let (canonical, _) = canonical_pin(&pin)?;
            if normalized.insert(canonical, record).is_some() {
                return Err("host_store_invalid");
            }
        }
        store.hosts = normalized;
        Ok(store)
    }

    fn write_store(&self, store: &Store) -> Result<(), &'static str> {
        let bytes = serde_json::to_vec(store).map_err(|_| "host_store_write")?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_STORE_BYTES {
            return Err("host_store_write");
        }
        let directory = self.store_path.parent().ok_or("host_store_write")?;
        let temp = directory.join(format!(
            ".device-hosts-{}-{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| -> Result<(), &'static str> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temp)
                .map_err(|_| "host_store_write")?;
            file.write_all(&bytes).map_err(|_| "host_store_write")?;
            file.sync_all().map_err(|_| "host_store_write")?;
            fs::set_permissions(&temp, fs::Permissions::from_mode(0o600))
                .map_err(|_| "host_store_write")?;
            drop(file);
            fs::rename(&temp, &self.store_path).map_err(|_| "host_store_write")?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    fn record<'a>(&self, store: &'a Store) -> Option<&'a HostRecord> {
        store.hosts.get(&self.pin_hex)
    }

    pub fn list(&self, allowed_while_running: bool) -> Result<Vec<HostInfo>, &'static str> {
        let store = self.read_store()?;
        let record = self.record(&store).cloned().unwrap_or_default();
        let (_, pin_bytes) = canonical_pin(&self.pin_hex)?;
        let policy = if record.blocked {
            POLICY_BLOCKED
        } else if allowed_while_running {
            POLICY_ALLOW_WHILE_RUNNING
        } else {
            POLICY_ASK
        };
        Ok(vec![HostInfo {
            pin_hex: self.pin_hex.clone(),
            fingerprint: spki_fingerprint(&pin_bytes),
            policy,
            last_approved_at: record.last_approved_at,
        }])
    }

    pub fn decision(
        &self,
        requested_pin_hex: &str,
        allowed_while_running: bool,
    ) -> Result<RequestDecision, &'static str> {
        let (requested, _) = canonical_pin(requested_pin_hex)?;
        if requested != self.pin_hex {
            return Ok(RequestDecision::Deny);
        }
        let store = self.read_store()?;
        if self.record(&store).is_some_and(|record| record.blocked) {
            return Ok(RequestDecision::Deny);
        }
        if allowed_while_running {
            return Ok(RequestDecision::Allow);
        }
        Ok(RequestDecision::Ask)
    }

    pub fn record_approval(&self, requested_pin_hex: &str, now: u64) -> Result<bool, &'static str> {
        let (requested, _) = canonical_pin(requested_pin_hex)?;
        if requested != self.pin_hex {
            return Ok(false);
        }
        let mut store = self.read_store()?;
        let record = store.hosts.entry(self.pin_hex.clone()).or_default();
        if record.blocked {
            return Ok(false);
        }
        record.last_approved_at = now;
        self.write_store(&store)?;
        Ok(true)
    }

    pub fn set_blocked(&self, blocked: bool) -> Result<(), &'static str> {
        let mut store = self.read_store()?;
        let record = store.hosts.entry(self.pin_hex.clone()).or_default();
        record.blocked = blocked;
        self.write_store(&store)
    }

    pub fn matches_pin(&self, pin_hex: &str) -> bool {
        canonical_pin(pin_hex)
            .map(|(pin, _)| pin == self.pin_hex)
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("adbwire-hosts-{name}-{nonce}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn default_host_is_listed_as_ask_and_matches_spki_fingerprint() {
        let dir = temp_dir("default");
        let config = dir.join("device-agent.json");
        let pin = "ab".repeat(44);
        let trust = HostTrust::new(&config, &pin).unwrap();
        let listed = trust.list(false).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].pin_hex, pin);
        assert_eq!(listed[0].policy, POLICY_ASK);
        assert_eq!(listed[0].last_approved_at, 0);
        let bytes = vec![0xab; 44];
        assert_eq!(listed[0].fingerprint, spki_fingerprint(&bytes));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn wrong_pin_is_denied_and_approval_persists_privately() {
        let dir = temp_dir("approval");
        let config = dir.join("device-agent.json");
        let pin = "cd".repeat(44);
        let other = "ef".repeat(44);
        let trust = HostTrust::new(&config, &pin).unwrap();
        assert_eq!(
            trust.decision(&other, false).unwrap(),
            RequestDecision::Deny
        );
        assert_eq!(trust.decision(&pin, false).unwrap(), RequestDecision::Ask);
        assert_eq!(trust.decision(&pin, true).unwrap(), RequestDecision::Allow);
        assert!(!trust.record_approval(&other, 42).unwrap());
        assert!(trust.record_approval(&pin, 42).unwrap());
        let store_path = dir.join(STORE_FILE);
        let meta = fs::metadata(&store_path).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let reopened = HostTrust::new(&config, &pin).unwrap();
        let listed = reopened.list(false).unwrap();
        assert_eq!(listed[0].last_approved_at, 42);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn blocked_denies_and_corrupt_store_fails_closed() {
        let dir = temp_dir("blocked");
        let config = dir.join("device-agent.json");
        let pin = "12".repeat(44);
        let trust = HostTrust::new(&config, &pin).unwrap();
        trust.set_blocked(true).unwrap();
        assert_eq!(trust.decision(&pin, true).unwrap(), RequestDecision::Deny);
        assert!(!trust.record_approval(&pin, 77).unwrap());
        assert_eq!(trust.list(true).unwrap()[0].policy, POLICY_BLOCKED);
        trust.set_blocked(false).unwrap();
        assert_eq!(trust.decision(&pin, false).unwrap(), RequestDecision::Ask);
        fs::write(dir.join(STORE_FILE), b"not-json").unwrap();
        assert!(trust.decision(&pin, false).is_err());
        assert!(trust.list(false).is_err());
        fs::write(dir.join(STORE_FILE), b"{}").unwrap();
        fs::set_permissions(dir.join(STORE_FILE), fs::Permissions::from_mode(0o644)).unwrap();
        assert!(trust.decision(&pin, false).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
