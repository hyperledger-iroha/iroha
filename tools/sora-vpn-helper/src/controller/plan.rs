//! Session parameters on their way from the network worker to the supervisor.
//!
//! The worker has parsed them from the connect payload, but the supervisor does not trust it. The
//! frame therefore has one simple layout that this module reads itself: fields in a fixed order,
//! lists with a count, texts with a length, and zeros up to the fixed size.

use std::net::IpAddr;

use iroha_data_model::soranet::vpn::{
    VPN_HELPER_TICKET_LEN, VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1,
};
use sora_vpn_helper::{quic::RelayPins, routes::Network};
use zeroize::Zeroizing;

use crate::controller::{
    error::{ControllerError, refused},
    policy::{MAX_DNS_SERVERS, MAX_ROUTES, SessionPolicy},
};

pub(crate) const PLAN_BYTES: usize = 8 * 1024;
const MAGIC: &[u8; 8] = b"SVPNPLN1";

/// Encode the parameters. The frame contains the ticket.
pub(crate) fn encode(policy: &SessionPolicy) -> Result<Zeroizing<Vec<u8>>, ControllerError> {
    // Reserving the whole frame first keeps the ticket out of abandoned buffers.
    let mut frame = Zeroizing::new(Vec::with_capacity(PLAN_BYTES));
    let pins = &policy.pins;
    let text = |frame: &mut Vec<u8>, text: &str| {
        let length = u16::try_from(text.len()).ok()?;
        frame.extend_from_slice(&length.to_be_bytes());
        frame.extend_from_slice(text.as_bytes());
        Some(())
    };
    let networks = |frame: &mut Vec<u8>, networks: &[Network]| {
        frame.push(u8::try_from(networks.len()).ok()?);
        for network in networks {
            put_address(frame, network.address());
            frame.push(network.prefix());
        }
        Some(())
    };
    let fill = |frame: &mut Vec<u8>| {
        for bytes in [
            &MAGIC[..],
            &policy.session_id,
            &policy.padding_budget_ms.to_be_bytes(),
            &pins.relay_id,
            &pins.mldsa65_public_key,
            &pins.descriptor_commit,
            &pins.tls_spki_sha256,
            &pins.certificate_sha256,
            &pins.directory_snapshot_digest,
            &policy.ticket_frame,
        ] {
            frame.extend_from_slice(bytes);
        }
        text(frame, &pins.endpoint)?;
        text(frame, &pins.tls_server_name)?;
        networks(frame, &policy.pushed_routes)?;
        networks(frame, &policy.excluded_routes)?;
        frame.push(u8::try_from(policy.dns_servers.len()).ok()?);
        for server in &policy.dns_servers {
            put_address(frame, *server);
        }
        Some(())
    };
    if fill(&mut frame).is_none() || frame.len() > PLAN_BYTES {
        return refused("the session parameters are too large");
    }
    frame.resize(PLAN_BYTES, 0);
    Ok(frame)
}

fn put_address(frame: &mut Vec<u8>, address: IpAddr) {
    match address {
        IpAddr::V4(address) => {
            frame.push(4);
            frame.extend_from_slice(&address.octets());
        }
        IpAddr::V6(address) => {
            frame.push(6);
            frame.extend_from_slice(&address.octets());
        }
    }
}

/// Decode a frame of the worker. The result still has to be authenticated.
pub(crate) fn decode(frame: &[u8]) -> Result<SessionPolicy, ControllerError> {
    if frame.len() != PLAN_BYTES {
        return refused("the network worker sent session parameters of a wrong size");
    }
    let mut reader = Reader(frame);
    match reader.policy() {
        Some(policy) if reader.0.iter().all(|byte| *byte == 0) => Ok(policy),
        _ => refused("the network worker sent malformed session parameters"),
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn policy(&mut self) -> Option<SessionPolicy> {
        if self.take::<8>()? != *MAGIC {
            return None;
        }
        let session_id = self.take()?;
        let padding_budget_ms = u16::from_be_bytes(self.take()?);
        let relay_id = self.take()?;
        let mldsa65_public_key = self
            .take::<VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1>()?
            .to_vec();
        let descriptor_commit = self.take()?;
        let tls_spki_sha256 = self.take()?;
        let certificate_sha256 = self.take()?;
        let directory_snapshot_digest = self.take()?;
        let ticket_frame = Zeroizing::new(self.take::<VPN_HELPER_TICKET_LEN>()?.to_vec());
        let endpoint = self.text()?;
        let tls_server_name = self.text()?;
        Some(SessionPolicy {
            session_id,
            pins: RelayPins {
                endpoint,
                relay_id,
                mldsa65_public_key,
                descriptor_commit,
                tls_spki_sha256,
                certificate_sha256,
                directory_snapshot_digest,
                tls_server_name,
            },
            padding_budget_ms,
            pushed_routes: self.list(MAX_ROUTES, Self::network)?,
            excluded_routes: self.list(MAX_ROUTES, Self::network)?,
            dns_servers: self.list(MAX_DNS_SERVERS, Self::address)?,
            ticket_frame,
        })
    }

    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (value, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*value)
    }

    fn text(&mut self) -> Option<String> {
        let length = u16::from_be_bytes(self.take()?);
        let (text, rest) = self.0.split_at_checked(length.into())?;
        self.0 = rest;
        String::from_utf8(text.to_vec()).ok()
    }

    fn address(&mut self) -> Option<IpAddr> {
        match self.take::<1>()? {
            [4] => Some(self.take::<4>()?.into()),
            [6] => Some(self.take::<16>()?.into()),
            _ => None,
        }
    }

    fn network(&mut self) -> Option<Network> {
        let address = self.address()?;
        let [prefix] = self.take::<1>()?;
        Network::new(address, prefix)
    }

    fn list<T>(&mut self, limit: usize, read: fn(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        let [count] = self.take::<1>()?;
        if usize::from(count) > limit {
            return None;
        }
        (0..count).map(|_| read(self)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::test_policy::{NOW_MS, issuer, policy, sign};

    /// The largest session that the limits of the payload allow.
    fn largest_policy() -> SessionPolicy {
        let mut policy = policy();
        let network = |index: usize| -> Network {
            format!("2001:db8:{index:x}::/48").parse().expect("network")
        };
        policy.pushed_routes = (1..=MAX_ROUTES).map(network).collect();
        policy.excluded_routes = (100..100 + MAX_ROUTES).map(network).collect();
        policy.dns_servers =
            vec!["2606:4700:4700::1111".parse().expect("address"); MAX_DNS_SERVERS];
        // The longest name that the certificate rules allow has 253 bytes.
        let name = [["a".repeat(63).as_str(); 3].join("."), "b".repeat(61)].join(".");
        assert_eq!(name.len(), 253);
        policy.pins.endpoint = format!("/dns4/{name}/udp/65535/quic");
        policy.pins.tls_server_name = name;
        sign(&mut policy);
        policy
    }

    #[test]
    fn every_session_arrives_as_the_issuer_signed_it() {
        let mut plain = policy();
        plain.excluded_routes.clear();
        sign(&mut plain);
        for policy in [policy(), plain, largest_policy()] {
            let frame = encode(&policy).expect("frame");
            assert_eq!(frame.len(), PLAN_BYTES);
            assert_eq!(frame.capacity(), PLAN_BYTES, "a second buffer keeps a copy");
            let decoded = decode(&frame).expect("plan");
            assert_eq!(decoded, policy);
            decoded.authenticate(&issuer(), NOW_MS).expect("signed");
            crate::controller::relay_address::RelayAddress::parse(&decoded.pins.endpoint)
                .expect("endpoint");
        }
    }

    #[test]
    fn a_frame_has_one_form() {
        let policy = policy();
        let frame = encode(&policy).expect("frame");
        let used = frame.iter().rposition(|byte| *byte != 0).expect("content") + 1;
        // One pushed and one excluded IPv4 network, and one IPv4 name server.
        let pushed = used - (1 + 5) - (1 + 6) - (1 + 6);
        assert_eq!(frame[pushed..pushed + 7], [1, 4, 0, 0, 0, 0, 0]);
        let change = |position: usize, value: u8| {
            let mut changed = frame.to_vec();
            assert_ne!(changed[position], value);
            changed[position] = value;
            decode(&changed)
        };
        for (reason, position, value) in [
            ("magic", 0, 0),
            ("padding after the end", used, 1),
            ("padding at the end", PLAN_BYTES - 1, 1),
            ("too many networks", pushed, 65),
            ("more networks than written", pushed, 2),
            ("address family", pushed + 1, 5),
            ("host bits", pushed + 2, 10),
            ("prefix", pushed + 6, 33),
        ] {
            assert!(change(position, value).is_err(), "{reason}");
        }
        assert!(decode(&frame[..PLAN_BYTES - 1]).is_err());
        assert!(decode(&[frame.as_slice(), &[0]].concat()).is_err());
        // A changed value that still parses does not survive the signature.
        let changed = change(8, 0xff).expect("another session identifier");
        assert!(changed.authenticate(&issuer(), NOW_MS).is_err());
    }

    #[test]
    fn a_session_that_does_not_fit_is_refused() {
        let mut policy = policy();
        policy.pins.endpoint = "x".repeat(PLAN_BYTES);
        assert!(encode(&policy).is_err());
        policy.pins.endpoint = "x".repeat(1 << 16);
        assert!(encode(&policy).is_err());
    }
}
