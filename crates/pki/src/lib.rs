//! Local development CA and member certificate issuance.
//! Not a production PKI, enrollment protocol or Android provisioning flow.
use adbwire_identity::Role;
use rcgen::{
    BasicConstraints, CertificateParams, CertificateSigningRequestParams, CertifiedIssuer, DnType,
    ExtendedKeyUsagePurpose as Usage, IsCa, KeyPair, PKCS_ED25519, PublicKeyData, SanType,
};
use ring::rand::{SecureRandom, SystemRandom};
use rustix::{
    fs::{self, Mode, OFlags},
    process::geteuid,
};
use rustls_pki_types::{CertificateDer, CertificateSigningRequestDer, PrivatePkcs8KeyDer};
use std::{
    fs::{DirBuilder, File},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::Path,
};
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("CA already exists")]
    Exists,
    #[error("CA directory or files are unsafe or missing")]
    Unsafe,
    #[error("CA key or certificate is invalid")]
    Invalid,
    #[error("certificate issuance failed")]
    Issue,
    #[error("CA storage operation failed")]
    Storage,
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Exists => "pki_exists",
            Self::Unsafe => "pki_unsafe",
            Self::Invalid => "pki_invalid",
            Self::Issue => "pki_issue",
            Self::Storage => "pki_storage",
        }
    }
}

#[derive(Clone, Copy)]
pub enum UsageKind {
    Client,
    Server,
    Both,
}

pub struct Issued {
    pub certificate: CertificateDer<'static>,
    pub spki: Vec<u8>,
}

pub struct Pki {
    issuer: CertifiedIssuer<'static, KeyPair>,
    ca_der: CertificateDer<'static>,
}

fn ca_params() -> CertificateParams {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(DnType::CommonName, "adbwire development root");
    params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    params.not_after = rcgen::date_time_ymd(2120, 1, 1);
    params.serial_number = Some(1.into());
    params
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
    let meta = std::fs::symlink_metadata(path).map_err(|_| Error::Unsafe)?;
    if !meta.is_dir() || meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err(Error::Unsafe);
    }
    Ok(())
}

fn read_file(path: &Path, max: usize) -> Result<Zeroizing<Vec<u8>>, Error> {
    let flags =
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY;
    let mut file = File::from(fs::open(path, flags, Mode::empty()).map_err(|_| Error::Unsafe)?);
    let meta = file.metadata().map_err(|_| Error::Unsafe)?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != geteuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
        return Err(Error::Unsafe);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    std::io::Read::by_ref(&mut file)
        .take((max + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Storage)?;
    if bytes.is_empty() || bytes.len() > max {
        return Err(Error::Invalid);
    }
    Ok(bytes)
}

fn write_new(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), Error> {
    let dir_file = File::open(dir).map_err(|_| Error::Storage)?;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut file = File::from(
        fs::openat(&dir_file, name, flags, Mode::from_raw_mode(0o600))
            .map_err(|_| Error::Storage)?,
    );
    file.write_all(bytes).map_err(|_| Error::Storage)?;
    file.sync_all().map_err(|_| Error::Storage)?;
    Ok(())
}

fn certificate_params(name: &str, usage: UsageKind) -> Result<CertificateParams, Error> {
    let mut params = CertificateParams::new(vec![name.to_string()]).map_err(|_| Error::Issue)?;
    params.distinguished_name.push(DnType::CommonName, name);
    params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    params.not_after = rcgen::date_time_ymd(2120, 1, 1);
    params.extended_key_usages = match usage {
        UsageKind::Client => vec![Usage::ClientAuth],
        UsageKind::Server => vec![Usage::ServerAuth],
        UsageKind::Both => vec![Usage::ClientAuth, Usage::ServerAuth],
    };
    let mut serial_bytes = [0u8; 8];
    SystemRandom::new()
        .fill(&mut serial_bytes)
        .map_err(|_| Error::Issue)?;
    params.serial_number = Some(u64::from_be_bytes(serial_bytes).max(2).into());
    Ok(params)
}

pub fn make_request(
    identity_dir: &Path,
    role: Role,
    name: &str,
    usage: UsageKind,
) -> Result<Vec<u8>, Error> {
    let der = adbwire_identity::load_pkcs8(identity_dir, role).map_err(|_| Error::Invalid)?;
    let key = KeyPair::from_pkcs8_der_and_sign_algo(
        &PrivatePkcs8KeyDer::from(der.as_slice()),
        &PKCS_ED25519,
    )
    .map_err(|_| Error::Invalid)?;
    let mut params = certificate_params(name, usage)?;
    params.serial_number = None;
    let request = params.serialize_request(&key).map_err(|_| Error::Issue)?;
    Ok(request.der().as_ref().to_vec())
}

impl Pki {
    pub fn init(dir: &Path) -> Result<Self, Error> {
        private_dir(dir)?;
        if dir.join("ca.key").exists() || dir.join("ca.der").exists() {
            return Err(Error::Exists);
        }
        let key = KeyPair::generate_for(&PKCS_ED25519).map_err(|_| Error::Issue)?;
        let key_der = Zeroizing::new(key.serialize_der());
        let issuer = CertifiedIssuer::self_signed(ca_params(), key).map_err(|_| Error::Issue)?;
        let ca_der = issuer.der().clone();
        write_new(dir, "ca.key", key_der.as_slice())?;
        write_new(dir, "ca.der", ca_der.as_ref())?;
        File::open(dir)
            .and_then(|handle| handle.sync_all())
            .map_err(|_| Error::Storage)?;
        Ok(Self { issuer, ca_der })
    }

    pub fn open(dir: &Path) -> Result<Self, Error> {
        private_dir(dir)?;
        let key_der = read_file(&dir.join("ca.key"), 1024)?;
        let key = KeyPair::from_pkcs8_der_and_sign_algo(
            &PrivatePkcs8KeyDer::from(key_der.as_slice()),
            &PKCS_ED25519,
        )
        .map_err(|_| Error::Invalid)?;
        let issuer = CertifiedIssuer::self_signed(ca_params(), key).map_err(|_| Error::Invalid)?;
        let stored = read_file(&dir.join("ca.der"), 4096)?;
        if stored.as_slice() != issuer.der().as_ref() {
            return Err(Error::Invalid);
        }
        let ca_der = issuer.der().clone();
        Ok(Self { issuer, ca_der })
    }

    pub fn ca_der(&self) -> &CertificateDer<'static> {
        &self.ca_der
    }

    pub fn issue(
        &self,
        identity_dir: &Path,
        role: Role,
        name: &str,
        usage: UsageKind,
    ) -> Result<Issued, Error> {
        let der = adbwire_identity::load_pkcs8(identity_dir, role).map_err(|_| Error::Invalid)?;
        let key = KeyPair::from_pkcs8_der_and_sign_algo(
            &PrivatePkcs8KeyDer::from(der.as_slice()),
            &PKCS_ED25519,
        )
        .map_err(|_| Error::Invalid)?;
        let spki = key.subject_public_key_info();
        let params = certificate_params(name, usage)?;
        let certificate = params
            .signed_by(&key, &self.issuer)
            .map_err(|_| Error::Issue)?
            .der()
            .clone();
        Ok(Issued { certificate, spki })
    }

    pub fn issue_request(
        &self,
        request: &[u8],
        name: &str,
        usage: UsageKind,
    ) -> Result<Issued, Error> {
        if request.is_empty() || request.len() > 16 * 1024 {
            return Err(Error::Issue);
        }
        let csr_der = CertificateSigningRequestDer::from(request.to_vec());
        let mut csr =
            CertificateSigningRequestParams::from_der(&csr_der).map_err(|_| Error::Issue)?;
        let spki = csr.public_key.subject_public_key_info();
        let mut params = certificate_params(name, usage)?;
        params.is_ca = IsCa::NoCa;
        params.subject_alt_names = vec![SanType::DnsName(
            name.to_string().try_into().map_err(|_| Error::Issue)?,
        )];
        params.key_usages.clear();
        csr.params = params;
        let certificate = csr
            .signed_by(&self.issuer)
            .map_err(|_| Error::Issue)?
            .der()
            .clone();
        Ok(Issued { certificate, spki })
    }
}
