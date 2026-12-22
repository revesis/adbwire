//! Offline interoperability lab. The ephemeral CA is test infrastructure only.
//! No network, system roots, verifier overrides or production trust decisions.
use super::{Role, init, public_identity, read_key};
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose as Usage,
    IsCa, KeyPair, PKCS_ED25519, PublicKeyData,
};
use rustls::{
    ClientConfig, ClientConnection, Connection, Error, ProtocolVersion, RootCertStore,
    ServerConfig, ServerConnection, SupportedProtocolVersion,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
    server::{ParsedCertificate, WebPkiClientVerifier},
    version::{TLS12, TLS13},
};
use std::{
    io::{Read, Write},
    sync::Arc,
};

const NAME: &str = "relay.test";
type Authority = CertifiedIssuer<'static, KeyPair>;

fn authority() -> Authority {
    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(DnType::CommonName, "Ephemeral test root");
    CertifiedIssuer::self_signed(params, KeyPair::generate_for(&PKCS_ED25519).unwrap()).unwrap()
}

struct Node {
    key: KeyPair,
    cert: CertificateDer<'static>,
}

impl Node {
    fn new(ca: &Authority, role: Role) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("keys");
        let original = init(&path, role).unwrap();
        let der = read_key(&path, role).unwrap();
        let key = KeyPair::from_pkcs8_der_and_sign_algo(
            &PrivatePkcs8KeyDer::from(der.as_slice()),
            &PKCS_ED25519,
        )
        .unwrap();
        assert_eq!(
            public_identity(key.public_key_raw()).node_id,
            original.node_id
        );
        let params = params(role, 1);
        let cert = params.signed_by(&key, ca).unwrap().der().clone();
        Self { key, cert }
    }

    fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivatePkcs8KeyDer::from(self.key.serialize_der()).into()
    }
}

fn params(role: Role, serial: u64) -> CertificateParams {
    let (name, usage) = match role {
        Role::Server => (NAME, Usage::ServerAuth),
        Role::Bridge => ("bridge.test", Usage::ClientAuth),
    };
    let mut params = CertificateParams::new(vec![name.into()]).unwrap();
    params.distinguished_name.push(DnType::CommonName, name);
    params.extended_key_usages = vec![usage];
    params.serial_number = Some((serial * 2 + u64::from(matches!(role, Role::Bridge))).into());
    params
}

fn roots(ca: &Authority) -> RootCertStore {
    let mut store = RootCertStore::empty();
    store.add(ca.der().clone()).unwrap();
    store
}

fn client(
    ca: &Authority,
    node: Option<&Node>,
    version: &'static SupportedProtocolVersion,
) -> Connection {
    let builder =
        ClientConfig::builder_with_protocol_versions(&[version]).with_root_certificates(roots(ca));
    let config = match node {
        Some(node) => builder
            .with_client_auth_cert(vec![node.cert.clone()], node.private_key())
            .unwrap(),
        None => builder.with_no_client_auth(),
    };
    ClientConnection::new(Arc::new(config), NAME.try_into().unwrap())
        .unwrap()
        .into()
}

fn server(ca: &Authority, node: &Node) -> Connection {
    let verifier = WebPkiClientVerifier::builder(Arc::new(roots(ca)))
        .build()
        .unwrap();
    let config = ServerConfig::builder_with_protocol_versions(&[&TLS13])
        .with_client_cert_verifier(verifier)
        .with_single_cert(vec![node.cert.clone()], node.private_key())
        .unwrap();
    ServerConnection::new(Arc::new(config)).unwrap().into()
}

// Transport only TLS records. Propagate the first protocol error; no retry.
fn transfer(sender: &mut Connection, receiver: &mut Connection) -> Result<(), Error> {
    let mut records = Vec::new();
    while sender.wants_write() {
        assert!(sender.write_tls(&mut records).unwrap() > 0);
    }
    let mut input = records.as_slice();
    while !input.is_empty() {
        assert!(receiver.read_tls(&mut input).unwrap() > 0);
        receiver.process_new_packets()?;
    }
    Ok(())
}

fn check_peer(conn: &Connection, expected: &[u8]) -> Result<(), Error> {
    assert!(!conn.is_handshaking());
    assert_eq!(conn.protocol_version(), Some(ProtocolVersion::TLSv1_3));
    let cert = conn.peer_certificates().unwrap().first().unwrap();
    let spki = ParsedCertificate::try_from(cert)?.subject_public_key_info();
    if spki.as_ref() != expected {
        return Err(Error::InvalidCertificate(
            rustls::CertificateError::ApplicationVerificationFailure,
        ));
    }
    Ok(())
}

// Do not expose an application stream until BOTH endpoints accept their peers.
fn authenticate(
    mut client: Connection,
    mut server: Connection,
    expected_server: &[u8],
    expected_client: &[u8],
) -> Result<(Connection, Connection), Error> {
    for _ in 0..8 {
        transfer(&mut client, &mut server)?;
        transfer(&mut server, &mut client)?;
        if !client.is_handshaking() && !server.is_handshaking() {
            check_peer(&client, expected_server)?;
            check_peer(&server, expected_client)?;
            return Ok((client, server));
        }
    }
    panic!("handshake stalled")
}

#[test]
fn persisted_keys_and_renewed_certificates_support_mutual_tls13() {
    let ca = authority();
    let bridge = Node::new(&ca, Role::Bridge);
    let mut relay = Node::new(&ca, Role::Server);
    let server_pin = relay.key.subject_public_key_info();
    let client_pin = bridge.key.subject_public_key_info();
    for serial in [1, 2] {
        if serial == 2 {
            let renewed = params(Role::Server, serial)
                .signed_by(&relay.key, &ca)
                .unwrap();
            assert_ne!(&relay.cert, renewed.der());
            relay.cert = renewed.der().clone();
        }
        let (mut c, mut s) = authenticate(
            client(&ca, Some(&bridge), &TLS13),
            server(&ca, &relay),
            &server_pin,
            &client_pin,
        )
        .unwrap();
        c.writer().write_all(b"ping").unwrap();
        transfer(&mut c, &mut s).unwrap();
        let mut bytes = [0; 4];
        s.reader().read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"ping");
        s.writer().write_all(b"pong").unwrap();
        transfer(&mut s, &mut c).unwrap();
        c.reader().read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"pong");
    }
}

#[test]
fn ca_valid_but_unexpected_keys_fail_on_either_side() {
    let ca = authority();
    let bridge = Node::new(&ca, Role::Bridge);
    let relay = Node::new(&ca, Role::Server);
    let other = KeyPair::generate_for(&PKCS_ED25519)
        .unwrap()
        .subject_public_key_info();
    let server_pin = relay.key.subject_public_key_info();
    let client_pin = bridge.key.subject_public_key_info();
    for (server_pin, client_pin) in [(&other, &client_pin), (&server_pin, &other)] {
        let result = authenticate(
            client(&ca, Some(&bridge), &TLS13),
            server(&ca, &relay),
            server_pin,
            client_pin,
        );
        assert!(matches!(
            result,
            Err(Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure
            ))
        ));
    }
}

#[test]
fn unrelated_authority_rejected_even_with_correct_pin() {
    let ca = authority();
    let foreign = authority();
    let bridge = Node::new(&ca, Role::Bridge);
    let relay = Node::new(&ca, Role::Server);
    for (client_root, server_root) in [(&ca, &foreign), (&foreign, &ca)] {
        let result = authenticate(
            client(client_root, Some(&bridge), &TLS13),
            server(server_root, &relay),
            &relay.key.subject_public_key_info(),
            &bridge.key.subject_public_key_info(),
        );
        assert!(matches!(result, Err(Error::InvalidCertificate(_))));
    }
}

#[test]
fn matching_key_cannot_override_name_validity_or_usage() {
    use rustls::CertificateError as Invalid;

    let ca = authority();
    let bridge = Node::new(&ca, Role::Bridge);
    let mut relay = Node::new(&ca, Role::Server);
    let server_pin = relay.key.subject_public_key_info();
    let client_pin = bridge.key.subject_public_key_info();
    let mut other_name = params(Role::Server, 2);
    other_name.subject_alt_names = CertificateParams::new(vec!["other.test".into()])
        .unwrap()
        .subject_alt_names;
    let mut expired = params(Role::Server, 3);
    expired.not_before = rcgen::date_time_ymd(2000, 1, 1);
    expired.not_after = rcgen::date_time_ymd(2001, 1, 1);
    let mut wrong_usage = params(Role::Server, 4);
    wrong_usage.extended_key_usages = vec![Usage::ClientAuth];
    for (params, expected) in [
        (other_name, Invalid::NotValidForName),
        (expired, Invalid::Expired),
        (wrong_usage, Invalid::InvalidPurpose),
    ] {
        relay.cert = params.signed_by(&relay.key, &ca).unwrap().der().clone();
        let result = authenticate(
            client(&ca, Some(&bridge), &TLS13),
            server(&ca, &relay),
            &server_pin,
            &client_pin,
        );
        let Err(Error::InvalidCertificate(reason)) = result else {
            panic!("expected certificate error")
        };
        let category = match reason {
            Invalid::NotValidForNameContext { .. } => Invalid::NotValidForName,
            Invalid::ExpiredContext { .. } => Invalid::Expired,
            Invalid::InvalidPurposeContext { .. } => Invalid::InvalidPurpose,
            other => other,
        };
        assert_eq!(category, expected);
    }
}

#[test]
fn missing_client_certificate_is_not_anonymous_access() {
    let ca = authority();
    let relay = Node::new(&ca, Role::Server);
    let result = authenticate(
        client(&ca, None, &TLS13),
        server(&ca, &relay),
        &relay.key.subject_public_key_info(),
        &[],
    );
    assert!(matches!(result, Err(Error::NoCertificatesPresented)));
}

#[test]
fn tls12_only_client_cannot_negotiate() {
    let ca = authority();
    let relay = Node::new(&ca, Role::Server);
    let bridge = Node::new(&ca, Role::Bridge);
    let result = authenticate(
        client(&ca, Some(&bridge), &TLS12),
        server(&ca, &relay),
        &relay.key.subject_public_key_info(),
        &bridge.key.subject_public_key_info(),
    );
    assert!(matches!(result, Err(Error::PeerIncompatible(_))));
}
