//! Addresses, prefixes and interface names accepted from configuration and peers.
use crate::error::BackendError;
use iroha_data_model::soranet::vpn_packet::{
    VPN_PROTECTED_IPV4_DESTINATIONS_V1, VPN_PROTECTED_IPV6_DESTINATIONS_V1,
};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Linux interface names include a trailing NUL. The same limit applies when
/// wire inputs are checked on a host with another network interface ABI.
pub(crate) const LINUX_IFNAMSIZ: usize = 16;
#[cfg(target_os = "linux")]
const _: () = assert!(LINUX_IFNAMSIZ == nix::libc::IFNAMSIZ);
/// An IP address family with its command-line and kernel names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IpFamily {
    V4,
    V6,
}
impl IpFamily {
    pub(crate) const ALL: [Self; 2] = [Self::V4, Self::V6];
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::V4 => "IPv4",
            Self::V6 => "IPv6",
        }
    }
    pub(crate) const fn flag(self) -> &'static str {
        match self {
            Self::V4 => "-4",
            Self::V6 => "-6",
        }
    }
    pub(crate) const fn max_prefix(self) -> u8 {
        match self {
            Self::V4 => 32,
            Self::V6 => 128,
        }
    }
    pub(crate) const fn forwarding_key(self) -> &'static str {
        match self {
            Self::V4 => "net.ipv4.ip_forward",
            Self::V6 => "net.ipv6.conf.all.forwarding",
        }
    }
    pub(crate) const fn firewall_program(self) -> &'static str {
        match self {
            Self::V4 => "iptables",
            Self::V6 => "ip6tables",
        }
    }
    /// Name of the family in `conntrack` arguments.
    pub(crate) const fn conntrack_name(self) -> &'static str {
        match self {
            Self::V4 => "ipv4",
            Self::V6 => "ipv6",
        }
    }
    /// Documentation address, which no real connection uses.
    pub(crate) const fn unused_address(self) -> IpAddr {
        match self {
            Self::V4 => IpAddr::V4(Ipv4Addr::new(192, 0, 2, 0)),
            Self::V6 => IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0)),
        }
    }
    pub(crate) const fn protected_destination_cidrs(self) -> &'static [&'static str] {
        match self {
            Self::V4 => VPN_PROTECTED_IPV4_DESTINATIONS_V1,
            Self::V6 => VPN_PROTECTED_IPV6_DESTINATIONS_V1,
        }
    }
}
/// An address with its prefix length, as sent in the bootstrap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCidr {
    pub(crate) address: IpAddr,
    pub(crate) prefix: u8,
}
impl ParsedCidr {
    pub(crate) const fn family(&self) -> IpFamily {
        match self.address {
            IpAddr::V4(_) => IpFamily::V4,
            IpAddr::V6(_) => IpFamily::V6,
        }
    }
    pub(crate) fn render(&self) -> String {
        format!("{}/{}", self.address, self.prefix)
    }
}
pub(crate) fn normalize_mtu(value: u64) -> Result<u16, BackendError> {
    if value == 0 || value > u64::from(u16::MAX) {
        return Err(BackendError::InvalidConfig(format!(
            "mtu must be within 1..={}",
            u16::MAX
        )));
    }
    u16::try_from(value)
        .map_err(|_| BackendError::InvalidConfig(format!("mtu {value} does not fit into u16")))
}
pub(crate) fn derive_interface_name(
    prefix: &str,
    session_id_hex: &str,
) -> Result<String, BackendError> {
    let normalized_prefix = validate_linux_interface_name(prefix, "interface prefix")?;
    let suffix_source = session_id_hex
        .chars()
        .filter(|ch| ch.is_ascii_hexdigit())
        .collect::<String>()
        .to_ascii_lowercase();
    let remaining = (LINUX_IFNAMSIZ - 1).saturating_sub(normalized_prefix.len());
    if remaining == 0 {
        return Err(BackendError::InvalidConfig(format!(
            "interface prefix `{normalized_prefix}` leaves no room for a session suffix"
        )));
    }
    let suffix = if suffix_source.is_empty() {
        "0".repeat(remaining.min(1))
    } else {
        suffix_source.chars().take(remaining).collect::<String>()
    };
    Ok(format!("{normalized_prefix}{suffix}"))
}
pub(crate) fn validate_linux_interface_name(
    value: &str,
    label: &str,
) -> Result<String, BackendError> {
    let bytes = value.as_bytes();
    if bytes.is_empty()
        || bytes.len() >= LINUX_IFNAMSIZ
        || bytes[0] == b'-'
        || bytes
            .iter()
            .any(|byte| !byte.is_ascii_graphic() || matches!(byte, b'/' | b':'))
    {
        return Err(BackendError::InvalidConfig(format!(
            "{label} must be a nonempty canonical Linux interface name shorter than IFNAMSIZ, using ASCII graphic bytes without a leading '-', '/', ':', whitespace, control bytes, or NUL"
        )));
    }
    Ok(value.to_owned())
}
pub(crate) fn parse_cidr_list(values: &[String]) -> Result<Vec<ParsedCidr>, BackendError> {
    values.iter().map(|value| parse_cidr(value)).collect()
}
pub(crate) fn parse_cidr(value: &str) -> Result<ParsedCidr, BackendError> {
    let trimmed = value.trim();
    let Some((address, prefix)) = trimmed.split_once('/') else {
        return Err(BackendError::InvalidCidr(trimmed.to_owned()));
    };
    let address = address
        .parse::<IpAddr>()
        .map_err(|_| BackendError::InvalidCidr(trimmed.to_owned()))?;
    let prefix = prefix
        .parse::<u8>()
        .map_err(|_| BackendError::InvalidCidr(trimmed.to_owned()))?;
    let family = match address {
        IpAddr::V4(_) => IpFamily::V4,
        IpAddr::V6(_) => IpFamily::V6,
    };
    if prefix > family.max_prefix() {
        return Err(BackendError::InvalidCidr(trimmed.to_owned()));
    }
    Ok(ParsedCidr { address, prefix })
}
pub(crate) fn cidr_contains_ip(cidr: &ParsedCidr, address: IpAddr) -> bool {
    match (cidr.address, address) {
        (IpAddr::V4(network), IpAddr::V4(address)) => {
            let mask = if cidr.prefix == 0 {
                0
            } else {
                u32::MAX << (32 - u32::from(cidr.prefix))
            };
            u32::from(network) & mask == u32::from(address) & mask
        }
        (IpAddr::V6(network), IpAddr::V6(address)) => {
            let mask = if cidr.prefix == 0 {
                0
            } else {
                u128::MAX << (128 - u32::from(cidr.prefix))
            };
            u128::from(network) & mask == u128::from(address) & mask
        }
        _ => false,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};
    #[test]
    fn parse_cidr_accepts_ipv4() {
        let parsed = parse_cidr("10.208.0.1/32").expect("cidr");
        assert_eq!(
            parsed,
            ParsedCidr {
                address: IpAddr::V4(Ipv4Addr::new(10, 208, 0, 1)),
                prefix: 32,
            }
        );
    }
    #[test]
    fn parse_cidr_accepts_ipv6() {
        let parsed = parse_cidr("fd53:7261:6574::1/128").expect("cidr");
        assert_eq!(
            parsed,
            ParsedCidr {
                address: IpAddr::V6(
                    "fd53:7261:6574::1"
                        .parse::<Ipv6Addr>()
                        .expect("ipv6 address")
                ),
                prefix: 128,
            }
        );
    }
    #[test]
    fn linux_interface_names_reject_command_and_kernel_metacharacters() {
        for invalid in [
            "",
            "-eth0",
            "eth 0",
            "eth/0",
            "eth:0",
            "eth\0",
            "éth0",
            "abcdefghijklmnop",
        ] {
            assert!(
                validate_linux_interface_name(invalid, "fixture interface").is_err(),
                "hostile interface name {invalid:?} must fail closed"
            );
        }
        for valid in ["eth0", "veth-1", "wg.test"] {
            assert_eq!(
                validate_linux_interface_name(valid, "fixture interface")
                    .expect("canonical interface"),
                valid
            );
        }
    }
    #[test]
    fn derive_interface_name_appends_session_suffix() {
        let name = derive_interface_name("svpn", "deadbeefcafebabe").expect("name");
        assert!(name.starts_with("svpn"));
        assert!(name.len() < LINUX_IFNAMSIZ);
        assert_ne!(name, "svpn");
    }
}
