use adbwire_bridge::{BridgeStore, Error};
use adbwire_route::DeviceId;
use std::{
    net::{IpAddr, Ipv4Addr, TcpListener},
    os::unix::fs::PermissionsExt,
};

fn loopback() -> IpAddr {
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}

fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn persistent_mapping_alias_uniqueness_and_port_conflicts() {
    let temporary = tempfile::tempdir().unwrap();
    let data = temporary.path().join("bridge");
    let device_a = DeviceId::from_bytes([1; 32]).unwrap();
    let device_b = DeviceId::from_bytes([2; 32]).unwrap();
    let device_c = DeviceId::from_bytes([3; 32]).unwrap();
    let first_port = free_port();

    let mut store = BridgeStore::open(&data).unwrap();
    assert_eq!(
        std::fs::metadata(data.join("bridge.db"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let endpoint_a = store
        .endpoint(device_a, "phone", None, loopback(), first_port)
        .unwrap();
    let port_a = endpoint_a.mapping().port;
    assert_eq!(endpoint_a.local_addr().unwrap().port(), port_a);
    assert_eq!(store.mapping(device_a).unwrap().unwrap().alias, "phone");

    assert!(matches!(
        store.endpoint(device_b, "phone", None, loopback(), first_port),
        Err(Error::AliasTaken)
    ));
    let endpoint_b = store
        .endpoint(device_b, "tablet", None, loopback(), first_port)
        .unwrap();
    assert_ne!(endpoint_b.mapping().port, port_a);
    assert!(matches!(
        store.endpoint(device_c, "other", Some(port_a), loopback(), first_port),
        Err(Error::PortAssigned)
    ));
    let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let occupied_port = occupied.local_addr().unwrap().port();
    assert!(matches!(
        store.endpoint(
            device_c,
            "other",
            Some(occupied_port),
            loopback(),
            first_port
        ),
        Err(Error::PortInUse)
    ));
    assert!(store.mapping(device_c).unwrap().is_none());

    store.rename(device_b, "tablet-renamed").unwrap();
    assert!(matches!(
        store.rename(device_b, "phone"),
        Err(Error::AliasTaken)
    ));
    assert!(matches!(
        store.rename(device_c, "missing"),
        Err(Error::NotFound)
    ));
    assert_eq!(
        store.mapping(device_b).unwrap().unwrap().alias,
        "tablet-renamed"
    );

    drop(endpoint_a);
    let blocker = TcpListener::bind((Ipv4Addr::LOCALHOST, port_a)).unwrap();
    assert!(matches!(
        store.endpoint(device_a, "phone", None, loopback(), first_port),
        Err(Error::PortInUse)
    ));
    assert_eq!(store.mapping(device_a).unwrap().unwrap().port, port_a);
    drop(blocker);
    drop(endpoint_b);
    drop(store);

    let mut reopened = BridgeStore::open(&data).unwrap();
    let endpoint_a = reopened
        .endpoint(device_a, "ignored", None, loopback(), first_port)
        .unwrap();
    assert_eq!(endpoint_a.mapping().port, port_a);
    assert_eq!(endpoint_a.mapping().alias, "phone");
    assert_eq!(
        reopened.mapping(device_b).unwrap().unwrap().alias,
        "tablet-renamed"
    );
    assert_eq!(reopened.mappings().unwrap().len(), 2);
}

#[test]
fn rejects_unsafe_storage_invalid_inputs_and_non_loopback_bind() {
    let temporary = tempfile::tempdir().unwrap();
    let data = temporary.path().join("bridge");
    let device = DeviceId::from_bytes([4; 32]).unwrap();
    let mut store = BridgeStore::open(&data).unwrap();
    assert!(matches!(
        store.endpoint(device, "", None, loopback(), 10_000),
        Err(Error::InvalidAlias)
    ));
    assert!(matches!(
        store.endpoint(device, "phone", Some(0), loopback(), 10_000),
        Err(Error::InvalidPort)
    ));
    assert!(matches!(
        store.endpoint(device, "phone", None, loopback(), 0),
        Err(Error::InvalidPort)
    ));
    assert!(matches!(
        store.endpoint(
            device,
            "phone",
            None,
            IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            10_000
        ),
        Err(Error::NotLoopback)
    ));
    drop(store);
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(BridgeStore::open(&data), Err(Error::Unsafe)));
}
