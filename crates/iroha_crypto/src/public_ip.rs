//! The public-address check for outbound connections and advertised endpoints.
use std::net::IpAddr;

/// Return whether `ip` is an ordinary public unicast address.
///
/// Private, local, shared, documentation, benchmarking, multicast and reserved
/// ranges are refused. So is every IPv6 range that stands for an IPv4
/// destination (IPv4-mapped, NAT64, 6to4 and Teredo): the packet would go to an
/// address this function did not see. A caller that accepts IPv4-mapped
/// addresses passes [`IpAddr::to_canonical`], so the embedded address is the
/// one checked.
///
/// For a name, check every resolved address and connect only to a checked one.
#[must_use]
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(
                (a, b, c),
                (0 | 10 | 127 | 224..=255, _, _)
                    | (100, 64..=127, _)
                    | (169, 254, _)
                    | (172, 16..=31, _)
                    | (192, 0, 0 | 2)
                    | (192, 88, 99)
                    | (192, 168, _)
                    | (198, 18 | 19, _)
                    | (198, 51, 100)
                    | (203, 0, 113)
            )
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            // 2000::/3 is the only block allocated for global unicast.
            a & 0xe000 == 0x2000
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x01ff | 0x0db8) | (0x2002, _) | (0x3fff, 0..=0x0fff)
                )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(address: &str) -> bool {
        is_public_ip(address.parse().expect("address literal"))
    }

    /// The IANA special-purpose registries, by first and last address.
    const REFUSED: &[(&str, &str, &str)] = &[
        ("this network", "0.0.0.0", "0.255.255.255"),
        ("private", "10.0.0.0", "10.255.255.255"),
        ("shared", "100.64.0.0", "100.127.255.255"),
        ("loopback", "127.0.0.0", "127.255.255.255"),
        ("link local", "169.254.0.0", "169.254.255.255"),
        ("private", "172.16.0.0", "172.31.255.255"),
        ("IETF protocol assignments", "192.0.0.0", "192.0.0.255"),
        ("documentation", "192.0.2.0", "192.0.2.255"),
        ("6to4 relay anycast", "192.88.99.0", "192.88.99.255"),
        ("private", "192.168.0.0", "192.168.255.255"),
        ("benchmarking", "198.18.0.0", "198.19.255.255"),
        ("documentation", "198.51.100.0", "198.51.100.255"),
        ("documentation", "203.0.113.0", "203.0.113.255"),
        ("multicast", "224.0.0.0", "239.255.255.255"),
        ("reserved and broadcast", "240.0.0.0", "255.255.255.255"),
        ("unspecified", "::", "::"),
        ("loopback", "::1", "::1"),
        ("IPv4-compatible", "::2", "::ffff:ffff"),
        ("IPv4-mapped", "::ffff:0:0", "::ffff:ffff:ffff"),
        ("NAT64", "64:ff9b::", "64:ff9b::ffff:ffff"),
        (
            "local NAT64",
            "64:ff9b:1::",
            "64:ff9b:1:ffff:ffff:ffff:ffff:ffff",
        ),
        ("discard", "100::", "100::ffff:ffff:ffff:ffff"),
        ("dummy", "100:0:0:1::", "100:0:0:1:ffff:ffff:ffff:ffff"),
        ("Teredo", "2001::", "2001:0:ffff:ffff:ffff:ffff:ffff:ffff"),
        (
            "benchmarking",
            "2001:2::",
            "2001:2:0:ffff:ffff:ffff:ffff:ffff",
        ),
        (
            "ORCHID",
            "2001:10::",
            "2001:1f:ffff:ffff:ffff:ffff:ffff:ffff",
        ),
        (
            "ORCHIDv2",
            "2001:20::",
            "2001:2f:ffff:ffff:ffff:ffff:ffff:ffff",
        ),
        (
            "IETF protocol assignments",
            "2001::",
            "2001:1ff:ffff:ffff:ffff:ffff:ffff:ffff",
        ),
        (
            "documentation",
            "2001:db8::",
            "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff",
        ),
        ("6to4", "2002::", "2002:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
        (
            "documentation",
            "3fff::",
            "3fff:fff:ffff:ffff:ffff:ffff:ffff:ffff",
        ),
        (
            "segment routing",
            "5f00::",
            "5f00:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        ),
        (
            "unallocated",
            "4000::",
            "fbff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        ),
        (
            "unique local",
            "fc00::",
            "fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        ),
        (
            "link local",
            "fe80::",
            "febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        ),
        (
            "site local",
            "fec0::",
            "feff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        ),
        (
            "multicast",
            "ff00::",
            "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        ),
    ];

    /// The addresses on either side of each refused range, and the AS112 and AMT
    /// blocks that the registries list as globally reachable.
    const PUBLIC: &[&str] = &[
        "1.0.0.0",
        "9.255.255.255",
        "11.0.0.0",
        "100.63.255.255",
        "100.128.0.0",
        "126.255.255.255",
        "128.0.0.0",
        "169.253.255.255",
        "169.255.0.0",
        "172.15.255.255",
        "172.32.0.0",
        "191.255.255.255",
        "192.0.1.0",
        "192.0.3.0",
        "192.31.196.0",
        "192.52.193.0",
        "192.88.98.255",
        "192.88.100.0",
        "192.167.255.255",
        "192.169.0.0",
        "192.175.48.0",
        "198.17.255.255",
        "198.20.0.0",
        "198.51.99.255",
        "198.51.101.0",
        "203.0.112.255",
        "203.0.114.0",
        "223.255.255.255",
        "2000::",
        "2000:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        "2001:200::",
        "2001:db7:ffff:ffff:ffff:ffff:ffff:ffff",
        "2001:db9::",
        "2001:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        "2003::",
        "2606:4700:4700::1111",
        "2620:4f:8000::",
        "3ffe:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
        "3fff:1000::",
    ];

    #[test]
    fn every_special_purpose_range_is_refused_to_its_edges() {
        for (name, first, last) in REFUSED {
            assert!(!verdict(first), "{name}: {first}");
            assert!(!verdict(last), "{name}: {last}");
        }
        for address in PUBLIC {
            assert!(verdict(address), "{address}");
        }
    }

    #[test]
    fn a_mapped_address_is_public_only_through_its_canonical_form() {
        for (mapped, expected) in [
            ("::ffff:8.8.8.8", true),
            ("::ffff:10.0.0.1", false),
            ("::ffff:127.0.0.1", false),
            ("::ffff:192.88.99.1", false),
        ] {
            let mapped: IpAddr = mapped.parse().expect("mapped literal");
            assert!(!is_public_ip(mapped), "{mapped}");
            assert_eq!(is_public_ip(mapped.to_canonical()), expected, "{mapped}");
        }
        // NAT64 and IPv4-compatible forms have no canonical IPv4 address.
        for embedded in ["64:ff9b::808:808", "::8.8.8.8"] {
            let embedded: IpAddr = embedded.parse().expect("embedded literal");
            assert!(!is_public_ip(embedded.to_canonical()), "{embedded}");
        }
    }
}
