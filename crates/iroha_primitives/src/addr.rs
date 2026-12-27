//! Network address types used by Iroha with deterministic serialization and schema support.
//!
//! The standard library's [`std::net`] types carry platform-specific behaviour and serde impls
//! we do not control, so lightweight wrappers are provided here and shared across the
//! Iroha data model. A companion [`socket_addr!`] macro parses address literals at compile
//! time for convenience while keeping the canonical Norito codecs.
use crate::conststr::ConstString;
use iroha_macro::FromVariant;
/// Parses an IPv4 or IPv6 socket address literal at compile time.
pub use iroha_primitives_derive::socket_addr;
use iroha_schema::IntoSchema;
use norito::{Decode, Encode, literal};
use std::borrow::Cow;

#[cfg(feature = "json")]
mod json;

/// Error when parsing an address
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    /// Not enough segments in IP address
    #[error("Not enough segments in IP address")]
    NotEnoughSegments,
    /// Too many segments in IP address
    #[error("Too many segments in IP address")]
    TooManySegments,
    /// Failed to parse segment in IP address
    #[error("Failed to parse segment in IP address")]
    InvalidSegment,
    /// Failed to parse port number in socket address
    #[error("Failed to parse port number in socket address")]
    InvalidPort,
    /// Failed to find port number in socket address
    #[error("Failed to find port number in socket address")]
    NoPort,
    /// Ipv6 address contains more than one '::' abbreviation
    #[error("Ipv6 address contains more than one '::' abbreviation")]
    UnexpectedAbbreviation,
}
/// An Iroha-native version of [`std::net::Ipv4Addr`] that integrates with Norito and schema tooling.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, IntoSchema)]
#[repr(transparent)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_primitives::addr::Ipv4Addr")]
#[norito(decode_from_slice)]
pub struct Ipv4Addr([u8; 4]);
impl core::fmt::Display for Ipv4Addr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}.{}.{}.{}", self.0[0], self.0[1], self.0[2], self.0[3])
    }
}
impl core::fmt::Debug for Ipv4Addr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Display::fmt(self, f)
    }
}
impl AsRef<[u8; 4]> for Ipv4Addr {
    #[inline]
    fn as_ref(&self) -> &[u8; 4] {
        &self.0
    }
}
impl From<[u8; 4]> for Ipv4Addr {
    #[inline]
    fn from(value: [u8; 4]) -> Self {
        Self(value)
    }
}
impl IntoIterator for Ipv4Addr {
    type Item = u8;
    type IntoIter = core::array::IntoIter<u8, 4>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}
impl Ipv4Addr {
    /// Construct new [`Ipv4Addr`] from given octets
    pub const fn new(octets: [u8; 4]) -> Self {
        Self(octets)
    }
}
impl core::ops::Index<usize> for Ipv4Addr {
    type Output = u8;
    #[inline]
    fn index(&self, index: usize) -> &Self::Output {
        &self.0[index]
    }
}
impl core::str::FromStr for Ipv4Addr {
    type Err = ParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut bytes = [0u8; 4];
        let mut iter = s.split('.');
        for byte in &mut bytes {
            *byte = iter
                .next()
                .ok_or(Self::Err::NotEnoughSegments)?
                .parse()
                .map_err(|_| ParseError::InvalidSegment)?;
        }
        if iter.next().is_some() {
            Err(ParseError::TooManySegments)
        } else {
            Ok(Self(bytes))
        }
    }
}
impl Ipv4Addr {
    /// The address normally associated with the local machine.
    pub const LOCALHOST: Self = Self([127, 0, 0, 1]);
    /// An unspecified address. Normally resolves to [`Self::LOCALHOST`] but might be configured to
    /// resolve to something else.
    pub const UNSPECIFIED: Self = Self([0, 0, 0, 0]);
}
/// An Iroha-native version of [`std::net::Ipv6Addr`] that integrates with Norito and schema tooling.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode, IntoSchema)]
#[repr(transparent)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_primitives::addr::Ipv6Addr")]
#[norito(decode_from_slice)]
pub struct Ipv6Addr([u16; 8]);
impl core::fmt::Debug for Ipv6Addr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        fmt_debug_tuple(f, "Ipv6Addr", &self.0)
    }
}
impl AsRef<[u16; 8]> for Ipv6Addr {
    #[inline]
    fn as_ref(&self) -> &[u16; 8] {
        &self.0
    }
}
impl From<[u16; 8]> for Ipv6Addr {
    #[inline]
    fn from(value: [u16; 8]) -> Self {
        Self(value)
    }
}
impl IntoIterator for Ipv6Addr {
    type Item = u16;
    type IntoIter = core::array::IntoIter<u16, 8>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}
impl Ipv6Addr {
    /// The analogue of [`std::net::Ipv6Addr::LOCALHOST`], an address associated
    /// with the local machine.
    pub const LOOPBACK: Self = Self([0, 0, 0, 0_u16, 0, 0, 0, 1]);
    /// The analogue of [`std::net::Ipv6Addr::UNSPECIFIED`], an address that usually resolves to the
    /// `LOCALHOST`, but might be configured to resolve to something else.
    pub const UNSPECIFIED: Self = Self([0, 0, 0, 0_u16, 0, 0, 0, 0]);
    /// Construct new [`Ipv6Addr`] from given segments
    pub const fn new(segments: [u16; 8]) -> Self {
        Self(segments)
    }
}
impl core::ops::Index<usize> for Ipv6Addr {
    type Output = u16;
    #[inline]
    fn index(&self, index: usize) -> &Self::Output {
        &self.0[index]
    }
}
impl core::str::FromStr for Ipv6Addr {
    type Err = ParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut words = [0u16; 8];
        let shorthand_pos = s.find("::");
        if s.rfind("::") != shorthand_pos {
            return Err(ParseError::UnexpectedAbbreviation);
        }

        if let Some(pos) = shorthand_pos {
            let head_len = parse_ipv6_groups(&s[..pos], &mut words)?;
            let mut tail = [0; 8];
            let tail_len = parse_ipv6_groups(&s[pos + 2..], &mut tail)?;
            // Both lengths are bounded by eight and `::` must replace at least one word.
            if head_len + tail_len >= words.len() {
                return Err(ParseError::TooManySegments);
            }
            let tail_start = words.len() - tail_len;
            words[tail_start..].copy_from_slice(&tail[..tail_len]);
        } else if parse_ipv6_groups(s, &mut words)? < words.len() {
            return Err(ParseError::NotEnoughSegments);
        }
        Ok(Self(words))
    }
}

fn parse_ipv6_groups(input: &str, output: &mut [u16; 8]) -> Result<usize, ParseError> {
    if input.is_empty() {
        return Ok(0);
    }

    let mut len = 0;
    for group in input.split(':') {
        // Integer parsing also accepts a leading `+` and arbitrarily many
        // leading zeroes, neither of which is valid IPv6 segment syntax.
        if group.is_empty()
            || group.len() > 4
            || !group.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(ParseError::InvalidSegment);
        }
        let word = output.get_mut(len).ok_or(ParseError::TooManySegments)?;
        *word = u16::from_str_radix(group, 16).map_err(|_| ParseError::InvalidSegment)?;
        len += 1;
    }
    Ok(len)
}
impl core::fmt::Display for Ipv6Addr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        fn write_groups(f: &mut core::fmt::Formatter<'_>, groups: &[u16]) -> core::fmt::Result {
            for (index, group) in groups.iter().enumerate() {
                if index != 0 {
                    f.write_str(":")?;
                }
                write!(f, "{group:x}")?;
            }
            Ok(())
        }

        // Grow the current run a word at a time. A tie keeps the leftmost run.
        let mut longest = 0..0;
        let mut start = 0;
        for (index, &word) in self.0.iter().enumerate() {
            if word != 0 {
                start = index + 1;
            } else if index + 1 - start > longest.len() {
                longest = start..index + 1;
            }
        }
        if longest.len() < 2 {
            return write_groups(f, &self.0);
        }
        write_groups(f, &self.0[..longest.start])?;
        f.write_str("::")?;
        write_groups(f, &self.0[longest.end..])
    }
}

/// An Iroha-native version of [`std::net::IpAddr`] used for deterministic serialization.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Encode, Decode, IntoSchema, FromVariant, Hash,
)]
#[allow(variant_size_differences)] // Boxing 16 bytes probably doesn't make sense
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_primitives::addr::IpAddr")]
pub enum IpAddr {
    /// Ipv4 variant
    V4(Ipv4Addr),
    /// Ipv6 variant
    V6(Ipv6Addr),
}
impl core::fmt::Debug for IpAddr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::V4(addr) => fmt_debug_tuple(f, "V4", addr),
            Self::V6(addr) => fmt_debug_tuple(f, "V6", addr),
        }
    }
}
/// This struct provides an Iroha-native version of [`std::net::SocketAddrV4`] used for deterministic serialization.
#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    IntoSchema,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_primitives::addr::SocketAddrV4")]
pub struct SocketAddrV4 {
    /// The Ipv4 address.
    pub ip: Ipv4Addr,
    /// The port number.
    pub port: u16,
}
impl core::fmt::Display for SocketAddrV4 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}:{}", self.ip, self.port)
    }
}
impl core::fmt::Debug for SocketAddrV4 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Display::fmt(self, f)
    }
}
impl From<([u8; 4], u16)> for SocketAddrV4 {
    fn from(value: ([u8; 4], u16)) -> Self {
        Self {
            ip: value.0.into(),
            port: value.1,
        }
    }
}
impl core::str::FromStr for SocketAddrV4 {
    type Err = ParseError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (ip, port) = value.split_once(':').ok_or(ParseError::NoPort)?;
        Ok(Self {
            ip: ip.parse()?,
            port: port.parse().map_err(|_| ParseError::InvalidPort)?,
        })
    }
}
/// This struct provides an Iroha-native version of [`std::net::SocketAddrV6`] used for deterministic serialization.
#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    IntoSchema,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_primitives::addr::SocketAddrV6")]
pub struct SocketAddrV6 {
    /// The Ipv6 address.
    pub ip: Ipv6Addr,
    /// The port number.
    pub port: u16,
}
impl core::fmt::Display for SocketAddrV6 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "[{}]:{}", self.ip, self.port)
    }
}
impl core::fmt::Debug for SocketAddrV6 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Display::fmt(self, f)
    }
}
impl From<([u16; 8], u16)> for SocketAddrV6 {
    fn from(value: ([u16; 8], u16)) -> Self {
        Self {
            ip: value.0.into(),
            port: value.1,
        }
    }
}
impl core::str::FromStr for SocketAddrV6 {
    type Err = ParseError;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.strip_prefix('[').ok_or(ParseError::NoPort)?;
        let (ip, port) = value.split_once("]:").ok_or(ParseError::NoPort)?;
        Ok(Self {
            ip: ip.parse()?,
            port: port.parse().map_err(|_| ParseError::InvalidPort)?,
        })
    }
}
/// Socket address defined by hostname and port
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    IntoSchema,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_primitives::addr::SocketAddrHost")]
pub struct SocketAddrHost {
    /// The hostname
    pub host: ConstString,
    /// The port number
    pub port: u16,
}
impl core::fmt::Display for SocketAddrHost {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}:{}", self.host, self.port)
    }
}
impl core::str::FromStr for SocketAddrHost {
    type Err = ParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (host, port) = parse_host_port(s)?;
        Ok(Self {
            host: host.into(),
            port,
        })
    }
}

fn parse_host_port(value: &str) -> Result<(&str, u16), ParseError> {
    let (host, port) = value.split_once(':').ok_or(ParseError::NoPort)?;
    let port = port.parse().map_err(|_| ParseError::InvalidPort)?;
    Ok((host, port))
}

/// This enum provides an Iroha-native version of [`std::net::SocketAddr`] used for deterministic serialization.
#[derive(
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    IntoSchema,
    FromVariant,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_primitives::addr::SocketAddr")]
pub enum SocketAddr {
    /// An Ipv4 socket address.
    Ipv4(SocketAddrV4),
    /// An Ipv6 socket address.
    Ipv6(SocketAddrV6),
    /// A socket address identified by hostname
    Host(SocketAddrHost),
}
impl core::fmt::Debug for SocketAddr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Ipv4(addr) => fmt_debug_tuple(f, "Ipv4", addr),
            Self::Ipv6(addr) => fmt_debug_tuple(f, "Ipv6", addr),
            Self::Host(addr) => fmt_debug_tuple(f, "Host", addr),
        }
    }
}

fn fmt_debug_tuple(
    f: &mut core::fmt::Formatter<'_>,
    name: &str,
    value: &impl core::fmt::Debug,
) -> core::fmt::Result {
    if f.alternate() {
        // Pretty tuple fields use their own formatter, without outer width or numeric flags.
        f.debug_tuple(name)
            .field(&format_args!("{value:#?}"))
            .finish()
    } else {
        f.debug_tuple(name).field(value).finish()
    }
}
impl core::fmt::Display for SocketAddr {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Ipv4(addr) => core::fmt::Display::fmt(addr, f),
            Self::Ipv6(addr) => core::fmt::Display::fmt(addr, f),
            Self::Host(addr) => core::fmt::Display::fmt(addr, f),
        }
    }
}

fn canonical_addr_body(addr: &impl core::fmt::Display) -> String {
    // Numeric addresses and ports already use lowercase ASCII. Only hostnames can change.
    let mut body = addr.to_string();
    body.make_ascii_lowercase();
    body
}

fn format_addr_literal(addr: &impl core::fmt::Display) -> String {
    literal::format("addr", &canonical_addr_body(addr))
}

impl SocketAddr {
    fn parse_numeric(value: &str) -> Option<Self> {
        if let Ok(addr) = value.parse() {
            return Some(Self::Ipv4(addr));
        }
        value.parse().ok().map(Self::Ipv6)
    }

    /// Parse an address while charging an exact retained hostname allocation.
    ///
    /// Numeric IPv4 and IPv6 addresses remain allocation-free. Host addresses
    /// use [`ConstString::try_from_str_for_decode`] so a source-controlled host
    /// cannot allocate outside the active decode budget.
    ///
    /// # Errors
    ///
    /// Returns a fixed parse error for malformed addresses or the underlying
    /// decode resource error for a retained hostname.
    #[doc(hidden)]
    pub fn from_str_for_decode(value: &str) -> Result<Self, norito::core::Error> {
        if let Some(address) = Self::parse_numeric(value) {
            return Ok(address);
        }
        let (host, port) =
            parse_host_port(value).map_err(|_| norito::core::Error::LengthMismatch)?;
        let host = ConstString::try_from_str_for_decode(host)?;
        Ok(Self::Host(SocketAddrHost { host, port }))
    }

    /// Extracts [`IpAddr`] from [`Self::Ipv4`] and [`Self::Ipv6`] variants
    pub fn ip(&self) -> Option<IpAddr> {
        match self {
            SocketAddr::Ipv4(addr) => Some(addr.ip.into()),
            SocketAddr::Ipv6(addr) => Some(addr.ip.into()),
            SocketAddr::Host(_) => None,
        }
    }
    /// Extracts port from [`Self`]
    pub fn port(&self) -> u16 {
        match self {
            SocketAddr::Ipv4(addr) => addr.port,
            SocketAddr::Ipv6(addr) => addr.port,
            SocketAddr::Host(addr) => addr.port,
        }
    }
    /// Serialize the data contained in this [`SocketAddr`] for use in hashing.
    pub fn payload(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        match self {
            SocketAddr::Ipv4(addr) => bytes.extend(addr.ip),
            SocketAddr::Ipv6(addr) => {
                bytes.extend(addr.ip.0.into_iter().flat_map(u16::to_be_bytes))
            }
            SocketAddr::Host(addr) => bytes.extend_from_slice(addr.host.as_bytes()),
        }
        bytes.extend(self.port().to_le_bytes());
        bytes
    }
    /// Returns the canonical Norito literal form of this socket address (`addr:<body>#<crc16>`).
    #[must_use]
    pub fn to_literal(&self) -> String {
        format_addr_literal(self)
    }
    /// Returns the host portion of the socket address.
    ///
    /// Hostname-based addresses borrow their host string, while IP variants return
    /// an owned textual representation of the address.
    #[must_use]
    pub fn host_str(&self) -> Cow<'_, str> {
        match self {
            SocketAddr::Ipv4(addr) => Cow::Owned(addr.ip.to_string()),
            SocketAddr::Ipv6(addr) => Cow::Owned(addr.ip.to_string()),
            SocketAddr::Host(addr) => Cow::Borrowed(addr.host.as_ref()),
        }
    }
}

#[cfg(test)]
mod literal_tests {
    use super::*;
    #[test]
    fn socket_addr_literal_roundtrip_ipv4() {
        let addr = SocketAddr::from(([127, 0, 0, 1], 8080));
        let literal = addr.to_literal();
        assert!(
            literal.starts_with("addr:127.0.0.1:8080#"),
            "unexpected literal: {literal}"
        );
        let body = literal::parse("addr", &literal).expect("parse addr literal");
        assert_eq!(body, "127.0.0.1:8080");
    }
    #[test]
    fn socket_addr_literal_canonicalizes_host_case() {
        let addr: SocketAddr = "Example.COM:3030".parse().expect("host socket addr");
        let literal = addr.to_literal();
        assert!(
            literal.starts_with("addr:example.com:3030#"),
            "unexpected literal: {literal}"
        );
        let body = literal::parse("addr", &literal).expect("parse addr literal");
        assert_eq!(body, "example.com:3030");
    }
    #[test]
    fn socket_addr_literal_formats_ipv6() {
        let addr = SocketAddr::from(([0x2001, 0x0db8, 0, 0, 0, 0, 0, 1], 4040));
        let literal = addr.to_literal();
        assert!(
            literal.starts_with("addr:[2001:db8::1]:4040#"),
            "unexpected literal: {literal}"
        );
        let body = literal::parse("addr", &literal).expect("parse addr literal");
        assert_eq!(body, "[2001:db8::1]:4040");
    }
    #[test]
    fn host_str_reports_host_component() {
        let v4 = SocketAddr::from(([10, 0, 0, 1], 3030));
        assert_eq!(v4.host_str(), "10.0.0.1");
        let v6 = SocketAddr::from(([0u16; 8], 4040));
        assert_eq!(v6.host_str(), "::");
        let host = SocketAddr::Host(SocketAddrHost {
            host: "example.com".into(),
            port: 5050,
        });
        assert_eq!(host.host_str(), "example.com");
    }
}
impl From<([u8; 4], u16)> for SocketAddr {
    fn from(value: ([u8; 4], u16)) -> Self {
        Self::Ipv4(value.into())
    }
}
impl From<([u16; 8], u16)> for SocketAddr {
    fn from(value: ([u16; 8], u16)) -> Self {
        Self::Ipv6(value.into())
    }
}
impl core::str::FromStr for SocketAddr {
    type Err = ParseError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match Self::parse_numeric(s) {
            Some(address) => Ok(address),
            None => s.parse().map(Self::Host),
        }
    }
}
mod std_compat {
    use super::*;
    use std::net::ToSocketAddrs;
    impl From<Ipv4Addr> for std::net::Ipv4Addr {
        #[inline]
        fn from(other: Ipv4Addr) -> Self {
            Self::from(other.0)
        }
    }
    impl From<std::net::Ipv4Addr> for Ipv4Addr {
        #[inline]
        fn from(other: std::net::Ipv4Addr) -> Self {
            Self(other.octets())
        }
    }
    impl From<Ipv6Addr> for std::net::Ipv6Addr {
        #[inline]
        fn from(other: Ipv6Addr) -> Self {
            Self::from(other.0)
        }
    }
    impl From<std::net::Ipv6Addr> for Ipv6Addr {
        #[inline]
        fn from(other: std::net::Ipv6Addr) -> Self {
            Self(other.segments())
        }
    }
    impl From<std::net::IpAddr> for IpAddr {
        fn from(value: std::net::IpAddr) -> Self {
            match value {
                std::net::IpAddr::V4(addr) => Self::V4(addr.into()),
                std::net::IpAddr::V6(addr) => Self::V6(addr.into()),
            }
        }
    }
    impl From<IpAddr> for std::net::IpAddr {
        fn from(value: IpAddr) -> Self {
            match value {
                IpAddr::V4(addr) => Self::V4(addr.into()),
                IpAddr::V6(addr) => Self::V6(addr.into()),
            }
        }
    }
    impl From<std::net::SocketAddrV4> for SocketAddrV4 {
        #[inline]
        fn from(other: std::net::SocketAddrV4) -> Self {
            Self {
                ip: (*other.ip()).into(),
                port: other.port(),
            }
        }
    }
    impl From<std::net::SocketAddrV6> for SocketAddrV6 {
        #[inline]
        fn from(other: std::net::SocketAddrV6) -> Self {
            Self {
                ip: (*other.ip()).into(),
                port: other.port(),
            }
        }
    }
    impl From<std::net::SocketAddr> for SocketAddr {
        #[inline]
        fn from(other: std::net::SocketAddr) -> Self {
            match other {
                std::net::SocketAddr::V4(addr) => Self::Ipv4(addr.into()),
                std::net::SocketAddr::V6(addr) => Self::Ipv6(addr.into()),
            }
        }
    }
    impl From<SocketAddrV4> for std::net::SocketAddrV4 {
        #[inline]
        fn from(other: SocketAddrV4) -> Self {
            Self::new(other.ip.into(), other.port)
        }
    }
    impl From<SocketAddrV6> for std::net::SocketAddrV6 {
        #[inline]
        fn from(other: SocketAddrV6) -> Self {
            Self::new(other.ip.into(), other.port, 0, 0)
        }
    }
    impl ToSocketAddrs for SocketAddr {
        type Iter = std::vec::IntoIter<std::net::SocketAddr>;
        fn to_socket_addrs(&self) -> std::io::Result<Self::Iter> {
            match self {
                SocketAddr::Ipv4(addr) => {
                    Ok(vec![std::net::SocketAddr::V4((*addr).into())].into_iter())
                }
                SocketAddr::Ipv6(addr) => {
                    Ok(vec![std::net::SocketAddr::V6((*addr).into())].into_iter())
                }
                SocketAddr::Host(addr) => (addr.host.as_ref(), addr.port).to_socket_addrs(),
            }
        }
    }
}
#[cfg(test)]
mod test {
    use super::*;

    fn canonical_address_field(body: &[u8], flags: u8) -> Vec<u8> {
        let mut wire = Vec::new();
        norito::core::write_len_to_vec_with_flags(&mut wire, body.len() as u64, flags);
        wire.extend_from_slice(body);
        wire
    }

    #[test]
    fn ipv4_slice_decoder_preserves_declared_raw_field_framing() {
        use norito::core::{DecodeFlagsGuard, DecodeFromSlice, header_flags};

        let octets = [192, 168, 1, 7];
        let value = Ipv4Addr::new(octets);
        for flags in [0, header_flags::COMPACT_LEN] {
            let _flags = DecodeFlagsGuard::enter(flags);
            let mut wire = Vec::new();
            norito::core::serialize_to_buffer(&value, &mut wire).unwrap();
            assert_eq!(wire, canonical_address_field(&octets, flags));
            assert_eq!(
                Ipv4Addr::decode_from_slice(&wire).unwrap(),
                (value, wire.len())
            );
            for end in 0..wire.len() {
                assert!(Ipv4Addr::decode_from_slice(&wire[..end]).is_err());
            }
            let mut trailing = wire.clone();
            trailing.push(9);
            assert!(Ipv4Addr::decode_from_slice(&trailing).is_err());
            for body in [vec![192, 168, 1], vec![192, 168, 1, 7, 9]] {
                assert!(
                    Ipv4Addr::decode_from_slice(&canonical_address_field(&body, flags)).is_err()
                );
            }
            let mut generic_array = Vec::new();
            norito::core::serialize_to_buffer(&octets, &mut generic_array).unwrap();
            assert!(
                Ipv4Addr::decode_from_slice(&canonical_address_field(&generic_array, flags))
                    .is_err()
            );
        }
    }

    #[test]
    fn ipv6_slice_decoder_preserves_generic_array_field_framing() {
        use norito::core::{DecodeFlagsGuard, DecodeFromSlice, header_flags};

        let segments = [0x2001_u16, 0x0db8, 0x1234, 0x5678, 0, 1, 2, 3];
        let value = Ipv6Addr::new(segments);
        for flags in [0, header_flags::COMPACT_LEN] {
            let _flags = DecodeFlagsGuard::enter(flags);
            let mut wire = Vec::new();
            norito::core::serialize_to_buffer(&value, &mut wire).unwrap();
            let mut array_payload = Vec::new();
            for segment in segments {
                array_payload
                    .extend_from_slice(&canonical_address_field(&segment.to_le_bytes(), flags));
            }
            assert_eq!(wire, canonical_address_field(&array_payload, flags));
            assert_eq!(
                Ipv6Addr::decode_from_slice(&wire).unwrap(),
                (value, wire.len())
            );
            for end in 0..wire.len() {
                assert!(Ipv6Addr::decode_from_slice(&wire[..end]).is_err());
            }
            let mut trailing = wire.clone();
            trailing.push(9);
            assert!(Ipv6Addr::decode_from_slice(&trailing).is_err());
            let mut short_array = array_payload.clone();
            short_array.pop();
            let mut long_array = array_payload.clone();
            long_array.extend_from_slice(&canonical_address_field(&4_u16.to_le_bytes(), flags));
            let raw_segments: Vec<_> = segments.into_iter().flat_map(u16::to_le_bytes).collect();
            for body in [short_array, long_array, raw_segments] {
                assert!(
                    Ipv6Addr::decode_from_slice(&canonical_address_field(&body, flags)).is_err()
                );
            }
            let mut wrong_element_width = canonical_address_field(&[1], flags);
            wrong_element_width.extend_from_slice(
                &array_payload[canonical_address_field(&segments[0].to_le_bytes(), flags).len()..],
            );
            assert!(
                Ipv6Addr::decode_from_slice(&canonical_address_field(&wrong_element_width, flags))
                    .is_err()
            );
        }
    }
    // Parsing IPv4 strings should yield the correct address or errors for invalid input.
    #[test]
    fn ipv4() {
        assert_eq!(
            "0.0.0.0".parse::<Ipv4Addr>().unwrap(),
            Ipv4Addr([0, 0, 0, 0])
        );
        assert_eq!(
            "127.0.0.1".parse::<Ipv4Addr>().unwrap(),
            Ipv4Addr([127, 0, 0, 1])
        );
        assert_eq!(
            "192.168.1.256".parse::<Ipv4Addr>().unwrap_err(),
            ParseError::InvalidSegment
        );
        assert_eq!(
            "192.168.1".parse::<Ipv4Addr>().unwrap_err(),
            ParseError::NotEnoughSegments
        );
        assert_eq!(
            "192.168.1.2.3".parse::<Ipv4Addr>().unwrap_err(),
            ParseError::TooManySegments
        );
    }
    // Parsing IPv6 strings should handle compressed and full forms as well as error cases.
    #[test]
    fn ipv6() {
        assert_eq!(
            "::1".parse::<Ipv6Addr>().unwrap(),
            Ipv6Addr([0, 0, 0, 0, 0, 0, 0, 1])
        );
        assert_eq!(
            "ff02::1".parse::<Ipv6Addr>().unwrap(),
            Ipv6Addr([0xff02, 0, 0, 0, 0, 0, 0, 1])
        );
        assert_eq!(
            "2001:0db8::".parse::<Ipv6Addr>().unwrap(),
            Ipv6Addr([0x2001, 0xdb8, 0, 0, 0, 0, 0, 0])
        );
        assert_eq!(
            "2001:0db8:0000:0000:0000:0000:0000:0001"
                .parse::<Ipv6Addr>()
                .unwrap(),
            Ipv6Addr([0x2001, 0xdb8, 0, 0, 0, 0, 0, 1])
        );
        assert_eq!(
            "2001:0db8::0001".parse::<Ipv6Addr>().unwrap(),
            Ipv6Addr([0x2001, 0xdb8, 0, 0, 0, 0, 0, 1])
        );
        assert_eq!(
            "2001:db8:0:1:2:3:4".parse::<Ipv6Addr>().unwrap_err(),
            ParseError::NotEnoughSegments
        );
        assert_eq!(
            "2001:db8:0:1:2:3:4:5:6".parse::<Ipv6Addr>().unwrap_err(),
            ParseError::TooManySegments
        );
    }
    #[test]
    fn ipv6_compression_uses_the_first_longest_run_and_keeps_mapped_addresses_hex() {
        for mask in 0..256 {
            let words = core::array::from_fn(|i| if mask & (1 << i) == 0 { 0 } else { 0xabcd });
            let addr = Ipv6Addr::new(words);
            let text = addr.to_string();
            assert_eq!(text, std::net::Ipv6Addr::from(words).to_string());
            assert_eq!(text.parse::<Ipv6Addr>().unwrap(), addr);
        }
        let mapped = Ipv6Addr::new([0, 0, 0, 0, 0, 0xffff, 0xc000, 0x201]);
        assert_eq!(mapped.to_string(), "::ffff:c000:201");
    }

    #[test]
    fn socket_payload_keeps_network_octets_and_little_endian_port() {
        for (text, mut expected) in [
            ("192.0.2.1:4660", vec![192, 0, 2, 1]),
            (
                "[2001:db8::1]:4660",
                "2001:db8::1"
                    .parse::<std::net::Ipv6Addr>()
                    .unwrap()
                    .octets()
                    .to_vec(),
            ),
            ("Example.COM:4660", b"Example.COM".to_vec()),
        ] {
            let addr: SocketAddr = text.parse().unwrap();
            assert_eq!(addr, SocketAddr::from_str_for_decode(text).unwrap());
            expected.extend([0x34, 0x12]);
            assert_eq!(addr.payload(), expected);
            if let Some(ip) = addr.ip() {
                assert_eq!(IpAddr::from(std::net::IpAddr::from(ip)), ip);
            }
        }
    }

    // Formatting should compress leading, trailing and internal zero groups.
    #[test]
    fn ipv6_display_leading_zero_compression() {
        let addr = Ipv6Addr([0, 0, 0, 1, 2, 3, 4, 5]);
        assert_eq!(addr.to_string(), "::1:2:3:4:5");
    }
    #[test]
    fn ipv6_display_trailing_zero_compression() {
        let addr = Ipv6Addr([1, 2, 3, 4, 0, 0, 0, 0]);
        assert_eq!(addr.to_string(), "1:2:3:4::");
    }
    #[test]
    fn ipv6_display_internal_zero_compression() {
        let addr = Ipv6Addr([1, 2, 0, 0, 0, 3, 4, 5]);
        assert_eq!(addr.to_string(), "1:2::3:4:5");
    }
    // Ensure `SocketAddrV4` parsing succeeds with a port and reports errors otherwise.
    #[test]
    fn socket_v4() {
        assert_eq!(
            "192.168.1.0:9019".parse::<SocketAddrV4>().unwrap(),
            SocketAddrV4 {
                ip: Ipv4Addr([192, 168, 1, 0]),
                port: 9019
            }
        );
        assert_eq!(
            "192.168.1.1".parse::<SocketAddrV4>().unwrap_err(),
            ParseError::NoPort
        );
        assert_eq!(
            "192.168.1.1:FOO".parse::<SocketAddrV4>().unwrap_err(),
            ParseError::InvalidPort
        );
    }
    // Ensure `SocketAddrV6` parsing succeeds with a port and reports errors otherwise.
    #[test]
    fn socket_v6() {
        assert_eq!(
            "[2001:0db8::]:9019".parse::<SocketAddrV6>().unwrap(),
            SocketAddrV6 {
                ip: Ipv6Addr([0x2001, 0xdb8, 0, 0, 0, 0, 0, 0]),
                port: 9019
            }
        );
        assert_eq!(
            "[2001:0db8::]".parse::<SocketAddrV6>().unwrap_err(),
            ParseError::NoPort
        );
        assert_eq!(
            "[2001:0db8::]:FOO".parse::<SocketAddrV6>().unwrap_err(),
            ParseError::InvalidPort
        );
    }
    // Host-style addresses should parse into `SocketAddrHost` correctly.
    #[test]
    fn host() {
        assert_eq!(
            "localhost:9019".parse::<SocketAddrHost>().unwrap(),
            SocketAddrHost {
                host: "localhost".into(),
                port: 9019
            }
        );
    }

    #[test]
    fn bounded_socket_parser_charges_only_retained_host_bytes() {
        fn limits(bytes: usize) -> norito::core::DecodeLimits {
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX)
        }

        let numeric = "127.0.0.1:9019";
        let (decoded, usage) = norito::core::with_decode_limits_measured(limits(0), || {
            SocketAddr::from_str_for_decode(numeric)
        });
        assert_eq!(decoded.expect("numeric address"), numeric.parse().unwrap());
        assert_eq!(usage.total_allocated_bytes(), 0);

        let host = "source-controlled-hostname.example";
        let candidate = format!("{host}:9019");
        let (decoded, usage) =
            norito::core::with_decode_limits_measured(limits(host.len()), || {
                SocketAddr::from_str_for_decode(&candidate)
            });
        assert_eq!(
            decoded.expect("exact host address"),
            candidate.parse().unwrap()
        );
        assert_eq!(usage.total_allocated_bytes(), host.len());

        let (rejected, usage) =
            norito::core::with_decode_limits_measured(limits(host.len() - 1), || {
                SocketAddr::from_str_for_decode(&candidate)
            });
        assert!(matches!(
            rejected,
            Err(norito::core::Error::TotalAllocationExceeded { .. })
        ));
        assert_eq!(usage.total_allocated_bytes(), 0);
    }
}
