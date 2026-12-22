use adbwire_registry::{Enrollment, EnrollmentToken, Error, Registry};
use adbwire_route::{DeviceId, MemberKind, RouteRequest, StreamId};
use std::os::unix::fs::PermissionsExt;

fn pin(byte: u8) -> Vec<u8> {
    vec![byte; 44]
}

#[test]
fn single_use_invites_register_members_and_allowlist_requests() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path().join("data");
    let mut registry = Registry::open(&data).unwrap();
    let bridge_pin = pin(1);
    let device_pin = pin(2);
    let device = DeviceId::from_bytes([9; 32]).unwrap();

    let bridge_token = registry
        .create_invite(Enrollment::Bridge, 1_000, 60)
        .unwrap();
    assert_eq!(bridge_token.as_bytes().len(), 32);
    let raw_token = bridge_token.as_bytes().to_vec();
    let database = std::fs::read(data.join("registry.db")).unwrap();
    assert!(
        database
            .windows(raw_token.len())
            .all(|window| window != raw_token.as_slice())
    );
    let mode = std::fs::metadata(data.join("registry.db"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    let member = registry.redeem(&bridge_token, &bridge_pin, 1_001).unwrap();
    assert_eq!(member.peer_spki, bridge_pin);
    assert_eq!(member.kind, MemberKind::Bridge);
    assert!(matches!(
        registry.redeem(&bridge_token, &pin(3), 1_002),
        Err(Error::InviteNotFound)
    ));

    let device_token = registry
        .create_invite(Enrollment::Device(device), 1_003, 60)
        .unwrap();
    let member = registry.redeem(&device_token, &device_pin, 1_004).unwrap();
    assert_eq!(member.kind, MemberKind::Device(device));

    let membership = registry.membership().unwrap();
    assert_eq!(
        membership.peer_spkis(),
        vec![bridge_pin.clone(), device_pin.clone()]
    );
    let stream = StreamId::new(1).unwrap();
    membership
        .admit(&bridge_pin, RouteRequest::bridge(device, stream))
        .unwrap();
    membership
        .admit(&device_pin, RouteRequest::device(device, stream))
        .unwrap();
    assert!(
        membership
            .admit(&bridge_pin, RouteRequest::device(device, stream))
            .is_err()
    );
    assert!(
        membership
            .admit(
                &device_pin,
                RouteRequest::device(DeviceId::from_bytes([8; 32]).unwrap(), stream)
            )
            .is_err()
    );
    assert!(
        membership
            .admit(&pin(9), RouteRequest::bridge(device, stream))
            .is_err()
    );
}

#[test]
fn expired_and_unused_invites_obey_limits_and_boundaries() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path().join("data");
    let mut registry = Registry::open(&data).unwrap();
    assert!(matches!(
        registry.create_invite(Enrollment::Bridge, 100, 0),
        Err(Error::Ttl)
    ));
    assert!(matches!(
        registry.create_invite(Enrollment::Bridge, 100, 601),
        Err(Error::Ttl)
    ));
    let expired = registry.create_invite(Enrollment::Bridge, 100, 10).unwrap();
    assert!(matches!(
        registry.redeem(&expired, &pin(1), 110),
        Err(Error::InviteExpired)
    ));
    let valid = registry.create_invite(Enrollment::Bridge, 100, 10).unwrap();
    assert!(registry.redeem(&valid, &pin(2), 109).is_ok());
    assert_eq!(registry.prune_expired(110).unwrap(), 1);
    let constructed = EnrollmentToken::from_bytes([7u8; 32]);
    assert!(matches!(
        registry.redeem(&constructed, &pin(3), 120),
        Err(Error::InviteNotFound)
    ));
}

#[test]
fn revocation_updates_allowlist_and_persists_after_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let data = directory.path().join("data");
    let bridge_pin = pin(4);
    let device_pin = pin(5);
    let device = DeviceId::from_bytes([6; 32]).unwrap();
    {
        let mut registry = Registry::open(&data).unwrap();
        let bridge_token = registry.create_invite(Enrollment::Bridge, 100, 60).unwrap();
        registry.redeem(&bridge_token, &bridge_pin, 101).unwrap();
        let device_token = registry
            .create_invite(Enrollment::Device(device), 100, 60)
            .unwrap();
        registry.redeem(&device_token, &device_pin, 101).unwrap();

        registry.revoke(&bridge_pin).unwrap();
        assert_eq!(
            registry.membership().unwrap().peer_spkis(),
            vec![device_pin.clone()]
        );
        assert!(matches!(registry.revoke(&pin(99)), Err(Error::NotFound)));
        registry.revoke(&bridge_pin).unwrap();

        let repeat = registry.create_invite(Enrollment::Bridge, 200, 60).unwrap();
        assert!(matches!(
            registry.redeem(&repeat, &device_pin, 201),
            Err(Error::AlreadyRegistered)
        ));
        let revoked = registry.create_invite(Enrollment::Bridge, 200, 60).unwrap();
        assert!(matches!(
            registry.redeem(&revoked, &bridge_pin, 201),
            Err(Error::Revoked)
        ));
        let duplicate_device = registry
            .create_invite(Enrollment::Device(device), 200, 60)
            .unwrap();
        assert!(matches!(
            registry.redeem(&duplicate_device, &pin(7), 201),
            Err(Error::DeviceRegistered)
        ));
    }
    let reopened = Registry::open(&data).unwrap();
    assert_eq!(
        reopened.membership().unwrap().peer_spkis(),
        vec![device_pin]
    );
}

#[test]
fn unsafe_storage_permissions_are_rejected() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        Registry::open(directory.path()),
        Err(Error::Unsafe)
    ));
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let registry = Registry::open(directory.path());
    assert!(registry.is_ok());
}
