use adbwire_identity::{self, Role};
use adbwire_pki::{Pki, UsageKind};
use adbwire_transport::Endpoint;
use std::{
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    os::unix::net::UnixStream,
};

#[test]
fn ca_and_member_certificates_complete_real_mutual_tls() {
    let temporary = tempfile::tempdir().unwrap();
    let pki_dir = temporary.path().join("pki");
    let pki = Pki::init(&pki_dir).unwrap();
    assert_eq!(
        std::fs::metadata(pki_dir.join("ca.key"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(matches!(
        Pki::init(&pki_dir),
        Err(adbwire_pki::Error::Exists)
    ));
    let reopened = Pki::open(&pki_dir).unwrap();
    assert_eq!(pki.ca_der().as_ref(), reopened.ca_der().as_ref());

    let bridge_dir = temporary.path().join("bridge");
    let relay_dir = temporary.path().join("relay");
    adbwire_identity::init(&bridge_dir, Role::Bridge).unwrap();
    adbwire_identity::init(&relay_dir, Role::Server).unwrap();
    let bridge_cert = reopened
        .issue(&bridge_dir, Role::Bridge, "bridge.test", UsageKind::Client)
        .unwrap();
    let relay_cert = reopened
        .issue(&relay_dir, Role::Server, "relay.test", UsageKind::Server)
        .unwrap();
    let csr =
        adbwire_pki::make_request(&bridge_dir, Role::Bridge, "bridge.test", UsageKind::Client)
            .unwrap();
    let csr_cert = reopened
        .issue_request(&csr, "bridge.test", UsageKind::Client)
        .unwrap();
    assert_eq!(csr_cert.spki, bridge_cert.spki);

    let client = Endpoint::new(
        Role::Bridge,
        &bridge_dir,
        vec![bridge_cert.certificate],
        vec![reopened.ca_der().clone()],
        "relay.test",
        &relay_cert.spki,
    )
    .unwrap();
    let server = Endpoint::new(
        Role::Server,
        &relay_dir,
        vec![relay_cert.certificate],
        vec![reopened.ca_der().clone()],
        "relay.test",
        &bridge_cert.spki,
    )
    .unwrap();
    let (client_stream, server_stream) = UnixStream::pair().unwrap();
    for stream in [&client_stream, &server_stream] {
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
    }
    let (mut client_channel, mut server_channel) = std::thread::scope(|scope| {
        let task = scope.spawn(|| server.accept(server_stream));
        let client = client.connect(client_stream).unwrap();
        let server = task.join().unwrap().unwrap();
        (client, server)
    });
    assert_eq!(client_channel.peer_spki(), relay_cert.spki.as_slice());
    assert_eq!(server_channel.peer_spki(), bridge_cert.spki.as_slice());
    client_channel.write_all(b"ping").unwrap();
    client_channel.flush().unwrap();
    let mut bytes = [0u8; 4];
    server_channel.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"ping");
    server_channel.write_all(b"pong").unwrap();
    server_channel.flush().unwrap();
    client_channel.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"pong");
    let _ = client_channel.close();
    let _ = server_channel.close();
}
