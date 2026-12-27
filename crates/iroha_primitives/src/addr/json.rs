//! Bare IP strings and canonical checksummed socket literals.

use norito::{
    json::{self, BoundedJsonError, FastJsonWrite, JsonDeserialize, JsonWriteSink},
    literal,
};

use super::{
    IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrHost, SocketAddrV4, SocketAddrV6,
    canonical_addr_body, format_addr_literal,
};

macro_rules! impl_address_writer {
    ($ty:ty, $write:path) => {
        impl FastJsonWrite for $ty {
            fn write_json(&self, out: &mut String) {
                json::write_json_unbounded(self, out);
            }

            fn write_json_to(&self, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
                $write(self, out)
            }
        }
    };
}

impl_address_writer!(Ipv4Addr, json::write_json_display_to);
impl_address_writer!(Ipv6Addr, json::write_json_display_to);
impl_address_writer!(IpAddr, write_ip);

fn write_ip(addr: &IpAddr, out: &mut dyn JsonWriteSink) -> Result<(), BoundedJsonError> {
    match addr {
        IpAddr::V4(ip) => ip.write_json_to(out),
        IpAddr::V6(ip) => ip.write_json_to(out),
    }
}

impl JsonDeserialize for Ipv4Addr {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        let value = parser.parse_string()?;
        value.parse().map_err(|err| json::Error::InvalidField {
            field: "ipv4_addr".into(),
            message: format!("invalid IPv4 address `{value}`: {err}"),
        })
    }
}

impl JsonDeserialize for Ipv6Addr {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        let value = parser.parse_string()?;
        value.parse().map_err(|err| json::Error::InvalidField {
            field: "ipv6_addr".into(),
            message: format!("invalid IPv6 address `{value}`: {err}"),
        })
    }
}

impl JsonDeserialize for IpAddr {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        let value = parser.parse_string()?;
        let v4_err = match value.parse() {
            Ok(addr) => return Ok(Self::V4(addr)),
            Err(err) => err,
        };
        value
            .parse()
            .map(Self::V6)
            .map_err(|v6_err| json::Error::InvalidField {
                field: "ip_addr".into(),
                message: format!(
                    "invalid IP address `{value}` (IPv4 error: {v4_err}; IPv6 error: {v6_err})"
                ),
            })
    }
}

fn write_socket(
    addr: &impl core::fmt::Display,
    out: &mut dyn JsonWriteSink,
) -> Result<(), BoundedJsonError> {
    json::write_json_string_to(&format_addr_literal(addr), out)
}

fn parse_addr_literal(value: &str, field: &str) -> Result<SocketAddr, json::Error> {
    let body = literal::parse("addr", value)?;
    let addr: SocketAddr = body.parse().map_err(|_| json::Error::InvalidField {
        field: field.into(),
        message: format!("invalid {field} literal body `{body}`"),
    })?;
    let expected_body = canonical_addr_body(&addr);
    if expected_body != body {
        let expected_literal = literal::format("addr", &expected_body);
        return Err(json::Error::InvalidField {
            field: field.into(),
            message: format!(
                "addr literal `{value}` is not canonical (expected `{expected_literal}`)"
            ),
        });
    }
    Ok(addr)
}

impl_address_writer!(SocketAddr, write_socket);

impl JsonDeserialize for SocketAddr {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        parse_addr_literal(&parser.parse_string()?, "socket_addr")
    }
}

// Validate the entire literal before checking the requested socket variant.
macro_rules! impl_socket_variant {
    ($ty:ty, $variant:ident, $field:literal, $kind:literal) => {
        impl_address_writer!($ty, write_socket);

        impl JsonDeserialize for $ty {
            fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
                let value = parser.parse_string()?;
                match parse_addr_literal(&value, $field)? {
                    SocketAddr::$variant(addr) => Ok(addr),
                    _ => Err(json::Error::InvalidField {
                        field: $field.into(),
                        message: format!(
                            "expected {} socket address literal, got `{value}`",
                            $kind
                        ),
                    }),
                }
            }
        }
    };
}

impl_socket_variant!(SocketAddrV4, Ipv4, "socket_addr_v4", "IPv4");
impl_socket_variant!(SocketAddrV6, Ipv6, "socket_addr_v6", "IPv6");
impl_socket_variant!(SocketAddrHost, Host, "socket_addr_host", "hostname");

#[cfg(test)]
mod tests {
    use super::*;

    fn check_json<T>(value: T, expected: &str)
    where
        T: FastJsonWrite + JsonDeserialize + core::fmt::Debug + Eq,
    {
        let mut output = String::new();
        value.write_json(&mut output);
        assert_eq!(output, expected);
        assert_eq!(json::to_json(&value).unwrap(), expected);
        assert_eq!(
            json::to_json_bounded(&value, expected.len()).unwrap(),
            expected
        );
        assert_eq!(
            json::to_json_bounded(&value, expected.len() - 1),
            Err(BoundedJsonError::BodyTooLarge)
        );
        assert_eq!(json::from_json::<T>(expected).unwrap(), value);
    }

    fn quoted_literal(body: &str) -> String {
        json::to_json(&literal::format("addr", body)).unwrap()
    }

    #[test]
    fn json_roundtrip() {
        let v4 = Ipv4Addr::new([192, 168, 1, 0]);
        let v6 = Ipv6Addr::new([0x2001, 0xdb8, 0, 0, 0, 0, 0, 0]);
        check_json(v4, r#""192.168.1.0""#);
        check_json(IpAddr::V4(v4), r#""192.168.1.0""#);
        check_json(v6, r#""2001:db8::""#);
        check_json(IpAddr::V6(v6), r#""2001:db8::""#);
        assert!(json::from_json::<Ipv4Addr>(r#""::1""#).is_err());
        assert!(json::from_json::<Ipv6Addr>(r#""127.0.0.1""#).is_err());
        let error = json::from_json::<IpAddr>(r#""oops""#)
            .unwrap_err()
            .to_string();
        assert!(error.contains("IPv4 error") && error.contains("IPv6 error"));
    }

    #[test]
    fn socket_addr_json_roundtrip() {
        for body in [
            "127.0.0.1:8080",
            "192.168.1.0:9019",
            "[2001:db8::]:9019",
            "localhost:9019",
            "quoted\"host:0",
        ] {
            let addr = body.parse::<SocketAddr>().unwrap();
            let expected = quoted_literal(body);
            match &addr {
                SocketAddr::Ipv4(v4) => check_json(*v4, &expected),
                SocketAddr::Ipv6(v6) => check_json(*v6, &expected),
                SocketAddr::Host(host) => check_json(host.clone(), &expected),
            }
            check_json(addr, &expected);
        }
    }

    #[test]
    fn socket_variants_require_the_requested_address_kind() {
        let host = quoted_literal("example.org:80");
        let v4 = quoted_literal("127.0.0.1:80");
        for (error, field) in [
            (
                json::from_json::<SocketAddrV4>(&host).unwrap_err(),
                "socket_addr_v4",
            ),
            (
                json::from_json::<SocketAddrV6>(&host).unwrap_err(),
                "socket_addr_v6",
            ),
            (
                json::from_json::<SocketAddrHost>(&v4).unwrap_err(),
                "socket_addr_host",
            ),
        ] {
            assert!(
                matches!(error, json::Error::InvalidField { field: name, .. } if name == field)
            );
        }
    }

    #[test]
    fn socket_addr_literal_requires_lowercase_host() {
        let mixed = "Example.COM:8080";
        let addr: SocketAddrHost = mixed.parse().unwrap();
        let expected = quoted_literal("example.com:8080");
        assert_eq!(json::to_json(&addr).unwrap(), expected);
        assert_eq!(
            json::to_json(&SocketAddr::Host(addr.clone())).unwrap(),
            expected
        );
        assert_eq!(addr.to_string(), mixed);
        let err = json::from_json::<SocketAddr>(&quoted_literal(mixed)).unwrap_err();
        assert!(err.to_string().contains("example.com:8080"));
    }

    #[test]
    fn socket_addr_rejects_bad_checksum_raw_addresses_and_malformed_bodies() {
        for input in [
            r#""addr:127.0.0.1:8080#0000""#.to_owned(),
            r#""127.0.0.1:8080""#.to_owned(),
            quoted_literal("no-port"),
        ] {
            let err = json::from_json::<SocketAddr>(&input).unwrap_err();
            assert!(matches!(
                err,
                json::Error::InvalidField { .. } | json::Error::Message(_)
            ));
        }
    }
}
