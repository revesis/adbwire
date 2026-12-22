use adbwire_config::{BRIDGE_EXAMPLE, Mode, Role, SERVER_EXAMPLE, parse};

fn bridge(endpoint: &str) -> String {
    format!("version=1\n[bridge]\nrelay='{endpoint}'\n")
}

#[test]
fn templates_and_defaults_are_consistent() {
    assert_eq!(parse(SERVER_EXAMPLE).unwrap().role_name(), "server");
    assert_eq!(parse(BRIDGE_EXAMPLE).unwrap().role_name(), "bridge");
    let config = parse(&bridge("localhost:7443")).unwrap();
    assert!(matches!(config.mode, Mode::Auto));
    let Role::Bridge(b) = config.role else {
        panic!("wrong role")
    };
    assert!(b.bind.is_loopback());
    assert_eq!(b.first_port.get(), 15555);
}

#[test]
fn supports_numeric_and_dns_endpoints_without_resolving_them() {
    for endpoint in [
        "wire.example.invalid:443",
        "192.0.2.10:7443",
        "[2001:db8::2]:443",
    ] {
        assert!(parse(&bridge(endpoint)).is_ok(), "{endpoint}");
    }
}

#[test]
fn rejects_ambiguous_or_invalid_endpoints() {
    for endpoint in [
        "",
        "host",
        "https://example.com:443",
        "user@domain:443",
        "a..b:1",
        "host:0",
        "host:65536",
        "host:+42",
        "host:443/path",
        "0.0.0.0:1",
        "999.0.0.1:2",
        "2001:db8::2:443",
        "[::]:443",
        "[ff02::1]:443",
        "[::ffff:0.0.0.0]:1",
    ] {
        assert_eq!(
            parse(&bridge(endpoint)).unwrap_err().code(),
            "endpoint",
            "{endpoint}"
        );
    }
}

#[test]
fn bridge_listeners_are_loopback_only() {
    for (bind, valid) in [
        ("127.0.0.1", true),
        ("::1", true),
        ("::", false),
        ("0.0.0.0", false),
        ("192.0.2.1", false),
        ("::ffff:192.0.2.1", false),
    ] {
        let input = bridge("relay:443") + &format!("bind='{bind}'");
        assert_eq!(parse(&input).is_ok(), valid, "{bind}");
    }
}

#[test]
fn server_addresses_must_not_overlap() {
    for values in [
        "",
        "'127.0.0.1:0'",
        "'[ff02::1]:1'",
        "'[::]:443','[::1]:443'",
        "'127.0.0.1:44','127.0.0.1:44'",
        "'0.0.0.0:443','192.0.2.1:443'",
    ] {
        let input = format!("version=1\n[server]\npublic_endpoint='relay:443'\nlisten=[{values}]");
        assert_eq!(parse(&input).unwrap_err().code(), "listen");
    }
}

#[test]
fn schema_is_strict() {
    let base = bridge("relay:443");
    for extra in [
        "first_port=0",
        "first_port=65536",
        "unknown=true",
        "[transport]\nmode='plain'",
        "[transport]\nallow_plaintext=true",
        "relay='duplicate:123'",
    ] {
        assert_eq!(parse(&(base.clone() + extra)).unwrap_err().code(), "schema");
    }
    assert_eq!(parse("version=1").unwrap_err().code(), "role");
    assert_eq!(parse("version=2").unwrap_err().code(), "version");
    assert_eq!(
        parse(&(SERVER_EXAMPLE.to_owned() + "[bridge]\nrelay='relay:443'"))
            .unwrap_err()
            .code(),
        "role"
    );
    for mode in ["auto", "tcp", "quic"] {
        assert!(parse(&BRIDGE_EXAMPLE.replace("auto", mode)).is_ok());
    }
}
