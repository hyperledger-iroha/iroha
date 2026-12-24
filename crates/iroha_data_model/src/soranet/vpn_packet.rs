//! IP packets inside a paid VPN tunnel: which ones may cross it, and their framing.
//!
//! The exit drops every packet outside the corridor. The client helper applies the same rules
//! before it sends and pays for a packet. The tunnel stream and the stream between relay and exit
//! carry each packet behind a big-endian `u16` length.
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::OnceLock,
};

use thiserror::Error;

/// IPv4 ranges that no client may reach through an exit.
///
/// The exit serves the public Internet. It is no route into its own control plane or its
/// neighbour networks, even where those are reachable through the default route.
pub const VPN_PROTECTED_IPV4_DESTINATIONS_V1: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.0.0.0/24",
    "192.0.2.0/24",
    "192.88.99.0/24",
    "192.168.0.0/16",
    "198.18.0.0/15",
    "198.51.100.0/24",
    "203.0.113.0/24",
    "224.0.0.0/4",
    "240.0.0.0/4",
];
/// IPv6 ranges that no client may reach through an exit.
///
/// Only `2000::/3` is allocated for global unicast. Everything outside it is refused, which covers
/// the local, multicast and NAT64 ranges and each range that embeds an IPv4 destination.
pub const VPN_PROTECTED_IPV6_DESTINATIONS_V1: &[&str] = &[
    "::/3",
    // IETF protocol assignments. Teredo (2001::/32) embeds an IPv4 destination.
    "2001::/23",
    "2001:db8::/32",
    "2002::/16",
    "3fff::/20",
    "4000::/2",
    "8000::/1",
];
/// Why one packet may not cross the tunnel boundary.
///
/// The reason never contains an address: rejected packets are client traffic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("VPN packet refused: {0}")]
pub struct VpnPacketRejection(&'static str);

/// The only tunnel addresses one client may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VpnClientAddressesV1 {
    /// Assigned IPv4 address.
    pub ipv4: Ipv4Addr,
    /// Assigned IPv6 address.
    pub ipv6: Ipv6Addr,
}
/// Direction of a packet across the tunnel boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VpnPacketDirectionV1 {
    /// From the client towards the Internet.
    FromClient,
    /// From the Internet towards the client.
    ToClient,
}
/// Checks that a packet is well formed and uses the client's assigned address.
///
/// # Errors
///
/// Returns why the packet is outside the first-release corridor.
pub fn validate_vpn_packet_v1(
    packet: &[u8],
    client_addresses: VpnClientAddressesV1,
    direction: VpnPacketDirectionV1,
) -> Result<(), VpnPacketRejection> {
    let Some(version) = packet.first().map(|byte| byte >> 4) else {
        return Err(VpnPacketRejection("packet is empty"));
    };
    match version {
        4 => validate_ipv4_packet(packet, client_addresses.ipv4, direction),
        6 => validate_ipv6_packet(packet, client_addresses.ipv6, direction),
        _ => Err(VpnPacketRejection("IP version is unsupported")),
    }
}
const IPV4_HEADER_BYTES: usize = 20;

fn validate_ipv4_packet(
    packet: &[u8],
    client_address: Ipv4Addr,
    direction: VpnPacketDirectionV1,
) -> Result<(), VpnPacketRejection> {
    let Some(header) = packet.first_chunk::<IPV4_HEADER_BYTES>() else {
        return Err(VpnPacketRejection(
            "IPv4 packet is shorter than its minimum header",
        ));
    };
    let header_bytes = usize::from(header[0] & 0x0f) * 4;
    if header_bytes != IPV4_HEADER_BYTES {
        return Err(VpnPacketRejection(
            "IPv4 options are outside the V1 corridor",
        ));
    }
    let total_length = usize::from(u16::from_be_bytes([header[2], header[3]]));
    if total_length != packet.len() {
        return Err(VpnPacketRejection(
            "IPv4 total length does not match the packet length",
        ));
    }
    let fragment = u16::from_be_bytes([header[6], header[7]]);
    if fragment & 0x8000 != 0 {
        return Err(VpnPacketRejection("IPv4 reserved fragment flag is set"));
    }
    if fragment & 0x3fff != 0 {
        return Err(VpnPacketRejection(
            "fragmented IPv4 packets are outside the V1 anti-spoof corridor",
        ));
    }
    if !ipv4_header_checksum_valid(header) {
        return Err(VpnPacketRejection("IPv4 header checksum is invalid"));
    }
    let source = Ipv4Addr::new(header[12], header[13], header[14], header[15]);
    let destination = Ipv4Addr::new(header[16], header[17], header[18], header[19]);
    validate_packet_endpoint(
        IpAddr::V4(source),
        IpAddr::V4(destination),
        IpAddr::V4(client_address),
        direction,
    )
}
fn ipv4_header_checksum_valid(header: &[u8; IPV4_HEADER_BYTES]) -> bool {
    // End-around carry is addition modulo 65535. Since 2^16 ≡ 1, each
    // 32-bit word contributes the same residue as its two 16-bit halves.
    let (words, _) = header.as_chunks::<4>();
    let sum: u64 = words
        .iter()
        .map(|word| u64::from(u32::from_be_bytes(*word)))
        .sum();
    // A positive multiple folds to 0xffff. An all-zero header folds to 0.
    sum != 0 && sum.is_multiple_of(u64::from(u16::MAX))
}
fn validate_ipv6_packet(
    packet: &[u8],
    client_address: Ipv6Addr,
    direction: VpnPacketDirectionV1,
) -> Result<(), VpnPacketRejection> {
    const IPV6_HEADER_BYTES: usize = 40;
    if packet.len() < IPV6_HEADER_BYTES {
        return Err(VpnPacketRejection(
            "IPv6 packet is shorter than its fixed header",
        ));
    }
    let payload_length = usize::from(u16::from_be_bytes([packet[4], packet[5]]));
    let total_length = IPV6_HEADER_BYTES
        .checked_add(payload_length)
        .ok_or_else(|| VpnPacketRejection("IPv6 payload length overflowed packet size"))?;
    if total_length != packet.len() {
        return Err(VpnPacketRejection(
            "IPv6 payload length does not match the packet length",
        ));
    }
    validate_ipv6_extension_chain(packet, packet[6])?;
    let mut source = [0u8; 16];
    source.copy_from_slice(&packet[8..24]);
    let mut destination = [0u8; 16];
    destination.copy_from_slice(&packet[24..40]);
    validate_packet_endpoint(
        IpAddr::V6(Ipv6Addr::from(source)),
        IpAddr::V6(Ipv6Addr::from(destination)),
        IpAddr::V6(client_address),
        direction,
    )
}
fn validate_ipv6_extension_chain(
    packet: &[u8],
    mut next_header: u8,
) -> Result<(), VpnPacketRejection> {
    let mut offset = 40usize;
    for _ in 0..8 {
        match next_header {
            44 => {
                return Err(VpnPacketRejection(
                    "IPv6 fragment headers are outside the V1 anti-spoof corridor",
                ));
            }
            43 => {
                return Err(VpnPacketRejection(
                    "IPv6 routing headers are outside the V1 packet corridor",
                ));
            }
            0 | 60 | 135 | 139 | 140 => {
                if packet.len().saturating_sub(offset) < 2 {
                    return Err(VpnPacketRejection("IPv6 extension header is truncated"));
                }
                let extension_length = (usize::from(packet[offset + 1]) + 1)
                    .checked_mul(8)
                    .ok_or_else(|| VpnPacketRejection("IPv6 extension header length overflowed"))?;
                next_header = packet[offset];
                offset = offset
                    .checked_add(extension_length)
                    .ok_or_else(|| VpnPacketRejection("IPv6 extension chain overflowed"))?;
                if offset > packet.len() {
                    return Err(VpnPacketRejection(
                        "IPv6 extension header exceeds packet length",
                    ));
                }
            }
            51 => {
                if packet.len().saturating_sub(offset) < 2 {
                    return Err(VpnPacketRejection(
                        "IPv6 authentication header is truncated",
                    ));
                }
                let extension_length = (usize::from(packet[offset + 1]) + 2)
                    .checked_mul(4)
                    .ok_or_else(|| {
                        VpnPacketRejection("IPv6 authentication header length overflowed")
                    })?;
                next_header = packet[offset];
                offset = offset
                    .checked_add(extension_length)
                    .ok_or_else(|| VpnPacketRejection("IPv6 extension chain overflowed"))?;
                if offset > packet.len() {
                    return Err(VpnPacketRejection(
                        "IPv6 authentication header exceeds packet length",
                    ));
                }
            }
            59 if offset != packet.len() => {
                return Err(VpnPacketRejection(
                    "IPv6 no-next-header packet carries trailing payload",
                ));
            }
            _ => return Ok(()),
        }
    }
    Err(VpnPacketRejection(
        "IPv6 extension chain exceeds the V1 depth limit",
    ))
}
fn validate_packet_endpoint(
    source: IpAddr,
    destination: IpAddr,
    client_address: IpAddr,
    direction: VpnPacketDirectionV1,
) -> Result<(), VpnPacketRejection> {
    let (observed, mismatch) = match direction {
        VpnPacketDirectionV1::FromClient => (source, "source is not the assigned client address"),
        VpnPacketDirectionV1::ToClient => (
            destination,
            "destination is not the assigned client address",
        ),
    };
    if observed != client_address {
        return Err(VpnPacketRejection(mismatch));
    }
    if direction == VpnPacketDirectionV1::FromClient
        && is_protected_public_exit_destination(destination)
    {
        return Err(VpnPacketRejection(
            "destination is a protected local, private, special-use or non-unicast range",
        ));
    }
    Ok(())
}

fn is_protected_public_exit_destination(address: IpAddr) -> bool {
    static IPV4: OnceLock<Vec<(u128, u128)>> = OnceLock::new();
    static IPV6: OnceLock<Vec<(u128, u128)>> = OnceLock::new();
    let (ranges, value) = match address {
        IpAddr::V4(ip) => (
            IPV4.get_or_init(|| protected_destination_ranges(VPN_PROTECTED_IPV4_DESTINATIONS_V1)),
            u128::from(ip.to_bits()),
        ),
        IpAddr::V6(ip) => (
            IPV6.get_or_init(|| protected_destination_ranges(VPN_PROTECTED_IPV6_DESTINATIONS_V1)),
            ip.to_bits(),
        ),
    };
    let index = ranges.partition_point(|&(_, end)| end < value);
    ranges.get(index).is_some_and(|&(start, _)| start <= value)
}

fn protected_destination_ranges(cidrs: &[&str]) -> Vec<(u128, u128)> {
    let mut ranges: Vec<_> = cidrs
        .iter()
        .map(|value| {
            let (address, prefix) = parse_static_cidr(value);
            let (address, width_mask) = match address {
                IpAddr::V4(ip) => (u128::from(ip.to_bits()), u128::from(u32::MAX)),
                IpAddr::V6(ip) => (ip.to_bits(), u128::MAX),
            };
            let hosts = width_mask.checked_shr(prefix).unwrap_or(0);
            (address & !hosts, address | hosts)
        })
        .collect();
    ranges.sort_unstable();
    // Keep the ends monotone even when a later CIDR is nested inside an earlier
    // one. Extending that later range to the earlier end preserves their union.
    let mut previous_end = 0;
    for (_, end) in &mut ranges {
        previous_end = previous_end.max(*end);
        *end = previous_end;
    }
    ranges
}

fn parse_static_cidr(value: &str) -> (IpAddr, u32) {
    let (address, prefix) = value.split_once('/').expect("static CIDR has a prefix");
    (
        address.parse().expect("static CIDR address"),
        prefix.parse().expect("static CIDR prefix"),
    )
}

/// Length prefix of a packet on the tunnel stream and on the backend stream.
pub const VPN_PACKET_PREFIX_LEN: usize = size_of::<u16>();
/// Smallest packet: an IPv4 header.
const MIN_PACKET_LEN: usize = IPV4_HEADER_BYTES;

/// A length outside the tunnel corridor. The position in the stream is then unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("VPN packet length {length} is outside {MIN_PACKET_LEN}..={maximum} bytes")]
pub struct VpnPacketFramingError {
    length: usize,
    maximum: usize,
}

/// One packet together with its length prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VpnFramedPacket<'a>(&'a [u8]);

impl<'a> VpnFramedPacket<'a> {
    /// The packet behind its prefix, as it is written to a stream.
    #[must_use]
    pub const fn framed(self) -> &'a [u8] {
        self.0
    }

    /// The IP packet.
    #[must_use]
    pub fn packet(self) -> &'a [u8] {
        &self.0[VPN_PACKET_PREFIX_LEN..]
    }

    /// Payload bytes that this packet costs.
    #[must_use]
    pub fn billed_bytes(self) -> u64 {
        u64::try_from(self.packet().len()).expect("a packet length fits its u16 prefix")
    }
}

/// Write the length of the packet that follows the prefix in `frame`.
///
/// # Errors
/// Returns an error when `frame` holds no packet of `1..=maximum` bytes with an IP header.
pub fn frame_vpn_packet(
    frame: &mut [u8],
    maximum: usize,
) -> Result<VpnFramedPacket<'_>, VpnPacketFramingError> {
    let length = frame.len().saturating_sub(VPN_PACKET_PREFIX_LEN);
    let prefix = u16::try_from(length)
        .ok()
        .filter(|_| (MIN_PACKET_LEN..=maximum).contains(&length))
        .ok_or(VpnPacketFramingError { length, maximum })?;
    frame[..VPN_PACKET_PREFIX_LEN].copy_from_slice(&prefix.to_be_bytes());
    Ok(VpnFramedPacket(frame))
}

/// Reassembles length-prefixed packets from chunks of any size.
#[derive(Debug)]
pub struct VpnPacketStreamDecoder {
    maximum: usize,
    buffer: Vec<u8>,
    /// Bytes at the front of the buffer that were returned already.
    consumed: usize,
}

impl VpnPacketStreamDecoder {
    /// Create a decoder for packets of at most `maximum` bytes.
    #[must_use]
    pub fn new(maximum: usize) -> Self {
        Self {
            maximum,
            buffer: Vec::with_capacity(VPN_PACKET_PREFIX_LEN + maximum),
            consumed: 0,
        }
    }

    /// Add received bytes. Call [`Self::next_packet`] until it returns `None` before the next one,
    /// so that the buffer never holds more than this chunk and one packet.
    pub fn push(&mut self, chunk: &[u8]) {
        self.buffer.drain(..self.consumed);
        self.consumed = 0;
        self.buffer.extend_from_slice(chunk);
    }

    /// Return the next complete packet.
    ///
    /// # Errors
    /// Returns an error as soon as a length prefix is outside the corridor, and again on every
    /// later call.
    pub fn next_packet(&mut self) -> Result<Option<VpnFramedPacket<'_>>, VpnPacketFramingError> {
        let remaining = &self.buffer[self.consumed..];
        let Some(prefix) = remaining.first_chunk::<VPN_PACKET_PREFIX_LEN>() else {
            return Ok(None);
        };
        let length = usize::from(u16::from_be_bytes(*prefix));
        if !(MIN_PACKET_LEN..=self.maximum).contains(&length) {
            return Err(VpnPacketFramingError {
                length,
                maximum: self.maximum,
            });
        }
        let end = VPN_PACKET_PREFIX_LEN + length;
        if remaining.len() < end {
            return Ok(None);
        }
        let start = self.consumed;
        self.consumed += end;
        Ok(Some(VpnFramedPacket(&self.buffer[start..start + end])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MTU: usize = super::super::vpn::VPN_DEFAULT_TUNNEL_MTU_BYTES as usize;

    fn framed(length: usize, fill: u8) -> Vec<u8> {
        let mut frame = vec![fill; VPN_PACKET_PREFIX_LEN + length];
        frame_vpn_packet(&mut frame, MTU).expect("valid length");
        frame
    }

    fn drain(decoder: &mut VpnPacketStreamDecoder) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        while let Some(packet) = decoder.next_packet().expect("valid stream") {
            packets.push(packet.framed().to_vec());
        }
        packets
    }

    #[test]
    fn packets_up_to_the_tunnel_mtu_are_reassembled_at_every_split() {
        let packets = [framed(20, 1), framed(983, 2), framed(MTU, 3), framed(60, 4)];
        let stream = packets.concat();
        for split in 0..=stream.len() {
            let mut decoder = VpnPacketStreamDecoder::new(MTU);
            decoder.push(&stream[..split]);
            let mut decoded = drain(&mut decoder);
            decoder.push(&stream[split..]);
            decoded.extend(drain(&mut decoder));
            assert_eq!(decoded, packets, "split at {split}");
        }
        for size in [1, 2, 3] {
            let mut decoder = VpnPacketStreamDecoder::new(MTU);
            let mut decoded = Vec::new();
            for chunk in stream.chunks(size) {
                decoder.push(chunk);
                decoded.extend(drain(&mut decoder));
            }
            assert_eq!(decoded, packets, "chunks of {size}");
        }
    }

    #[test]
    fn lengths_outside_the_mtu_are_refused_before_their_body_and_forever() {
        for length in [0, 19, MTU + 1, usize::from(u16::MAX)] {
            let mut decoder = VpnPacketStreamDecoder::new(MTU);
            decoder.push(&framed(20, 1));
            decoder.push(&u16::try_from(length).expect("length").to_be_bytes());
            assert!(decoder.next_packet().expect("valid packet").is_some());
            assert!(decoder.next_packet().is_err(), "{length}");
            decoder.push(&framed(20, 1));
            assert!(decoder.next_packet().is_err(), "{length}");
            let mut frame = vec![7; VPN_PACKET_PREFIX_LEN + length];
            assert!(frame_vpn_packet(&mut frame, MTU).is_err());
            assert!(
                frame.iter().all(|byte| *byte == 7),
                "a refusal writes nothing"
            );
        }
        assert!(frame_vpn_packet(&mut [], MTU).is_err());
    }

    #[test]
    fn a_framed_packet_is_its_length_and_its_bytes() {
        let mut frame = framed(983, 9);
        let packet = frame_vpn_packet(&mut frame, MTU).expect("packet");
        assert_eq!(packet.framed()[..2], 983_u16.to_be_bytes());
        assert_eq!(packet.packet(), [9; 983]);
        assert_eq!(packet.billed_bytes(), 983);
    }

    fn client_addresses() -> VpnClientAddressesV1 {
        VpnClientAddressesV1 {
            ipv4: Ipv4Addr::new(10, 208, 0, 2),
            ipv6: "fd53:7261:6574::2".parse().expect("canonical client IPv6"),
        }
    }
    fn ipv4_packet(source: Ipv4Addr, destination: Ipv4Addr) -> Vec<u8> {
        let mut packet = vec![0u8; 24];
        packet[0] = 0x45;
        let packet_len = u16::try_from(packet.len()).expect("test IPv4 packet length");
        packet[2..4].copy_from_slice(&packet_len.to_be_bytes());
        packet[6..8].copy_from_slice(&0x4000u16.to_be_bytes());
        packet[8] = 64;
        packet[9] = 17;
        packet[12..16].copy_from_slice(&source.octets());
        packet[16..20].copy_from_slice(&destination.octets());
        packet[20..].copy_from_slice(b"test");
        set_ipv4_checksum(&mut packet);
        packet
    }
    fn set_ipv4_checksum(packet: &mut [u8]) {
        packet[10..12].fill(0);
        let mut sum = 0u32;
        for word in packet[..20].as_chunks::<2>().0 {
            sum += u32::from(u16::from_be_bytes([word[0], word[1]]));
        }
        while sum >> 16 != 0 {
            sum = (sum & 0xffff) + (sum >> 16);
        }
        packet[10..12].copy_from_slice(&(!(sum as u16)).to_be_bytes());
    }
    fn ipv6_packet(source: Ipv6Addr, destination: Ipv6Addr) -> Vec<u8> {
        let mut packet = vec![0u8; 44];
        packet[0] = 0x60;
        packet[4..6].copy_from_slice(&4u16.to_be_bytes());
        packet[6] = 17;
        packet[7] = 64;
        packet[8..24].copy_from_slice(&source.octets());
        packet[24..40].copy_from_slice(&destination.octets());
        packet[40..].copy_from_slice(b"test");
        packet
    }

    #[test]
    fn packet_boundary_accepts_only_the_assigned_endpoint_in_each_direction() {
        let assigned = client_addresses();
        let remote_v4 = Ipv4Addr::new(1, 1, 1, 1);
        let remote_v6 = "2606:4700:4700::1111"
            .parse::<Ipv6Addr>()
            .expect("remote IPv6");
        let client_v4 = ipv4_packet(assigned.ipv4, remote_v4);
        validate_vpn_packet_v1(&client_v4, assigned, VpnPacketDirectionV1::FromClient)
            .expect("assigned IPv4 source");
        let server_v4 = ipv4_packet(remote_v4, assigned.ipv4);
        validate_vpn_packet_v1(&server_v4, assigned, VpnPacketDirectionV1::ToClient)
            .expect("assigned IPv4 destination");
        let client_v6 = ipv6_packet(assigned.ipv6, remote_v6);
        validate_vpn_packet_v1(&client_v6, assigned, VpnPacketDirectionV1::FromClient)
            .expect("assigned IPv6 source");
        let server_v6 = ipv6_packet(remote_v6, assigned.ipv6);
        validate_vpn_packet_v1(&server_v6, assigned, VpnPacketDirectionV1::ToClient)
            .expect("assigned IPv6 destination");

        let spoofed_v4 = ipv4_packet(Ipv4Addr::new(10, 208, 0, 3), remote_v4);
        assert!(
            validate_vpn_packet_v1(&spoofed_v4, assigned, VpnPacketDirectionV1::FromClient)
                .is_err()
        );
        let leaked_v4 = ipv4_packet(remote_v4, Ipv4Addr::new(10, 208, 0, 3));
        assert!(
            validate_vpn_packet_v1(&leaked_v4, assigned, VpnPacketDirectionV1::ToClient).is_err()
        );
        let spoofed_v6 = ipv6_packet(
            "fd53:7261:6574::3".parse().expect("spoofed IPv6"),
            remote_v6,
        );
        assert!(
            validate_vpn_packet_v1(&spoofed_v6, assigned, VpnPacketDirectionV1::FromClient)
                .is_err()
        );
        let leaked_v6 = ipv6_packet(remote_v6, "fd53:7261:6574::3".parse().expect("leaked IPv6"));
        assert!(
            validate_vpn_packet_v1(&leaked_v6, assigned, VpnPacketDirectionV1::ToClient).is_err()
        );
    }
    #[test]
    fn public_exit_rejects_same_egress_private_special_and_mapped_destinations() {
        let assigned = client_addresses();
        for destination in [
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::new(10, 1, 2, 3),
            Ipv4Addr::new(100, 64, 0, 1),
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::new(169, 254, 169, 254),
            Ipv4Addr::new(172, 31, 0, 1),
            Ipv4Addr::new(192, 0, 2, 1),
            Ipv4Addr::new(192, 168, 1, 1),
            Ipv4Addr::new(198, 18, 0, 1),
            Ipv4Addr::new(198, 51, 100, 1),
            Ipv4Addr::new(203, 0, 113, 1),
            Ipv4Addr::new(224, 0, 0, 1),
            Ipv4Addr::BROADCAST,
        ] {
            let packet = ipv4_packet(assigned.ipv4, destination);
            let error = validate_vpn_packet_v1(&packet, assigned, VpnPacketDirectionV1::FromClient)
                .expect_err("protected IPv4 destination must not leave the public exit");
            assert!(error.to_string().contains("protected"));
        }

        for destination in [
            Ipv6Addr::UNSPECIFIED,
            Ipv6Addr::LOCALHOST,
            "::ffff:10.1.2.3".parse().expect("mapped private IPv4"),
            "::ffff:0:a01:203".parse().expect("translated IPv4"),
            "64:ff9b::a01:203".parse().expect("well-known NAT64"),
            "64:ff9b:1::1".parse().expect("local-use NAT64"),
            "100::1".parse().expect("discard-only IPv6"),
            "2001:0:a01:203::1".parse().expect("Teredo server"),
            "2001::ffff:a01:203".parse().expect("Teredo client"),
            "2001:2::1".parse().expect("benchmark IPv6"),
            "2001:10::1".parse().expect("ORCHID"),
            "2001:2f::1".parse().expect("ORCHIDv2"),
            "2001:db8::1".parse().expect("documentation IPv6"),
            "3fff::1".parse().expect("documentation IPv6"),
            "5f00::1".parse().expect("segment routing"),
            "4000::1".parse().expect("unallocated IPv6"),
            "fc00::1".parse().expect("unique-local IPv6"),
            "fec0::1".parse().expect("deprecated site-local IPv6"),
            "fe80::1".parse().expect("link-local IPv6"),
            "ff02::1".parse().expect("multicast IPv6"),
        ] {
            let packet = ipv6_packet(assigned.ipv6, destination);
            let error = validate_vpn_packet_v1(&packet, assigned, VpnPacketDirectionV1::FromClient)
                .expect_err("protected IPv6 destination must not leave the public exit");
            assert!(error.to_string().contains("protected"));
        }

        validate_vpn_packet_v1(
            &ipv4_packet(assigned.ipv4, Ipv4Addr::new(1, 1, 1, 1)),
            assigned,
            VpnPacketDirectionV1::FromClient,
        )
        .expect("globally routed IPv4 destination");
        for destination in ["2606:4700:4700::1111", "2001:200::1"] {
            validate_vpn_packet_v1(
                &ipv6_packet(
                    assigned.ipv6,
                    destination.parse().expect("globally routed IPv6"),
                ),
                assigned,
                VpnPacketDirectionV1::FromClient,
            )
            .expect("globally routed IPv6 destination");
        }
    }
    #[test]
    fn protected_destination_lookup_matches_cidr_membership_at_every_boundary() {
        for (list, width) in [
            (VPN_PROTECTED_IPV4_DESTINATIONS_V1, 32),
            (VPN_PROTECTED_IPV6_DESTINATIONS_V1, 128),
        ] {
            let bits = |address| match address {
                IpAddr::V4(ip) => u128::from(ip.to_bits()),
                IpAddr::V6(ip) => ip.to_bits(),
            };
            let max = u128::MAX >> (128 - width);
            let cidrs: Vec<_> = list
                .iter()
                .map(|cidr| {
                    let (address, prefix) = parse_static_cidr(cidr);
                    assert_eq!(address.is_ipv4(), width == 32);
                    (bits(address), width - prefix)
                })
                .collect();
            for &(start, host_bits) in &cidrs {
                // Each listed CIDR starts at its network address.
                let host_mask = !u128::MAX.checked_shl(host_bits).unwrap_or(0);
                let end = start | host_mask;
                for value in [
                    start.saturating_sub(1),
                    start,
                    start + (end - start) / 2,
                    end,
                    end.saturating_add(1).min(max),
                ] {
                    let address = if width == 32 {
                        IpAddr::V4(Ipv4Addr::from_bits(u32::try_from(value).unwrap()))
                    } else {
                        IpAddr::V6(Ipv6Addr::from_bits(value))
                    };
                    let expected = cidrs
                        .iter()
                        .any(|&(network, host_bits)| value >> host_bits == network >> host_bits);
                    assert_eq!(
                        is_protected_public_exit_destination(address),
                        expected,
                        "{address}"
                    );
                    // The exit serves exactly what the shared check calls public.
                    assert_eq!(expected, !iroha_crypto::is_public_ip(address), "{address}");
                }
            }
        }
    }
    #[test]
    fn protected_destination_ranges_handle_nested_prefixes_and_extreme_masks() {
        // The /128 lies inside the /120. The input is unordered and the /120
        // has host bits set, which CIDR membership ignores.
        let ranges = protected_destination_ranges(&["::7/128", "ffff::/16", "::3/120"]);
        assert_eq!(ranges, [(0, 255), (7, 255), (0xffff << 112, u128::MAX)]);
        assert_eq!(protected_destination_ranges(&["::/0"]), [(0, u128::MAX)]);
        assert_eq!(
            protected_destination_ranges(&["0.0.0.0/0"]),
            [(0, u128::from(u32::MAX))]
        );
    }
    #[test]
    fn ipv4_checksum_accepts_only_positive_multiples_of_65535() {
        assert!(!ipv4_header_checksum_valid(&[0; IPV4_HEADER_BYTES]));
        assert!(ipv4_header_checksum_valid(&[0xff; IPV4_HEADER_BYTES]));

        // This pair sums to 65535. Both representations of zero in the
        // checksum field preserve that residue, and every other value changes it.
        let mut header = [0u8; IPV4_HEADER_BYTES];
        header[..2].copy_from_slice(&0x1234u16.to_be_bytes());
        header[18..].copy_from_slice(&0xedcbu16.to_be_bytes());
        for checksum in 0..=u16::MAX {
            header[10..12].copy_from_slice(&checksum.to_be_bytes());
            assert_eq!(
                ipv4_header_checksum_valid(&header),
                checksum == 0 || checksum == u16::MAX,
                "checksum field {checksum:#06x}"
            );
        }
    }
    #[test]
    fn ipv4_packet_boundary_rejects_malformed_lengths_checksum_and_fragments() {
        let assigned = client_addresses();
        let mut bad_ihl = ipv4_packet(assigned.ipv4, Ipv4Addr::new(1, 1, 1, 1));
        bad_ihl[0] = 0x44;
        assert!(
            validate_vpn_packet_v1(&bad_ihl, assigned, VpnPacketDirectionV1::FromClient).is_err()
        );

        let mut bad_length = ipv4_packet(assigned.ipv4, Ipv4Addr::new(1, 1, 1, 1));
        bad_length[2..4].copy_from_slice(&20u16.to_be_bytes());
        assert!(
            validate_vpn_packet_v1(&bad_length, assigned, VpnPacketDirectionV1::FromClient)
                .is_err()
        );

        let mut bad_checksum = ipv4_packet(assigned.ipv4, Ipv4Addr::new(1, 1, 1, 1));
        bad_checksum[8] ^= 1;
        assert!(
            validate_vpn_packet_v1(&bad_checksum, assigned, VpnPacketDirectionV1::FromClient)
                .is_err()
        );

        let mut fragment = ipv4_packet(assigned.ipv4, Ipv4Addr::new(1, 1, 1, 1));
        fragment[6..8].copy_from_slice(&0x2000u16.to_be_bytes());
        set_ipv4_checksum(&mut fragment);
        assert!(
            validate_vpn_packet_v1(&fragment, assigned, VpnPacketDirectionV1::FromClient).is_err()
        );
    }
    #[test]
    fn ipv6_packet_boundary_rejects_malformed_payload_lengths_and_fragments() {
        let assigned = client_addresses();
        let remote = "2606:4700:4700::1111"
            .parse::<Ipv6Addr>()
            .expect("remote IPv6");
        let mut bad_length = ipv6_packet(assigned.ipv6, remote);
        bad_length[4..6].copy_from_slice(&3u16.to_be_bytes());
        assert!(
            validate_vpn_packet_v1(&bad_length, assigned, VpnPacketDirectionV1::FromClient)
                .is_err()
        );

        let mut fragment = vec![0u8; 48];
        fragment[0] = 0x60;
        fragment[4..6].copy_from_slice(&8u16.to_be_bytes());
        fragment[6] = 44;
        fragment[7] = 64;
        fragment[8..24].copy_from_slice(&assigned.ipv6.octets());
        fragment[24..40].copy_from_slice(&remote.octets());
        fragment[40] = 17;
        assert!(
            validate_vpn_packet_v1(&fragment, assigned, VpnPacketDirectionV1::FromClient).is_err()
        );
    }
}
