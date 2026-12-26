//! Network address of the relay.

use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use iroha_crypto::soranet::certificate::{is_public_relay_ip, validate_quic_multiaddr};
use sora_vpn_helper::routes::AddressFamily;

use crate::controller::error::{ControllerError, refused};

const RESOLUTION_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ANSWERS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
enum RelayHost {
    Address(IpAddr),
    /// Name with the only address family that the endpoint allows, if it names one.
    Name(String, Option<AddressFamily>),
}

/// Endpoint of a relay, parsed from its signed multiaddress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RelayAddress {
    host: RelayHost,
    port: u16,
}

impl RelayAddress {
    pub(crate) fn parse(endpoint: &str) -> Result<Self, ControllerError> {
        validate_quic_multiaddr(endpoint)
            .map_err(|error| ControllerError::InvalidMultiaddr(error.to_string()))?;
        // The check above accepts only `/KIND/HOST/udp/PORT/quic`.
        let parsed = match endpoint.split('/').collect::<Vec<_>>().as_slice() {
            ["", kind, host, "udp", port, "quic"] => {
                let host = match *kind {
                    "ip4" | "ip6" => host.parse().ok().map(RelayHost::Address),
                    "dns" => Some(RelayHost::Name((*host).to_owned(), None)),
                    "dns4" => Some(RelayHost::Name(
                        (*host).to_owned(),
                        Some(AddressFamily::Ipv4),
                    )),
                    "dns6" => Some(RelayHost::Name(
                        (*host).to_owned(),
                        Some(AddressFamily::Ipv6),
                    )),
                    _ => None,
                };
                host.zip(port.parse().ok())
            }
            _ => None,
        };
        parsed
            .map(|(host, port)| Self { host, port })
            .ok_or_else(|| ControllerError::InvalidMultiaddr(endpoint.to_owned()))
    }

    /// Whether the endpoint can stand for this address. The supervisor checks the answer of the
    /// network worker with it, because it adds a host route for the address.
    pub(crate) fn allows(&self, address: IpAddr) -> bool {
        is_public_relay_ip(address)
            && match &self.host {
                RelayHost::Address(relay) => *relay == address,
                RelayHost::Name(_, None) => true,
                RelayHost::Name(_, Some(family)) => {
                    address.is_ipv4() == (*family == AddressFamily::Ipv4)
                }
            }
    }

    /// Look up the address once for the whole session.
    pub(crate) async fn resolve(&self) -> Result<SocketAddr, ControllerError> {
        let name = match &self.host {
            RelayHost::Address(address) => return self.select([*address]),
            RelayHost::Name(name, _) => name,
        };
        let lookup = tokio::net::lookup_host((name.as_str(), self.port));
        match tokio::time::timeout(RESOLUTION_TIMEOUT, lookup).await {
            Ok(answers) => self.select(answers?.map(|answer| answer.ip())),
            Err(_) => refused(format!("timed out while looking up the relay {name}")),
        }
    }

    /// Choose one answer. The choice does not depend on the order of the answers.
    fn select(
        &self,
        answers: impl IntoIterator<Item = IpAddr>,
    ) -> Result<SocketAddr, ControllerError> {
        let answers: Vec<_> = answers.into_iter().take(MAX_ANSWERS + 1).collect();
        if answers.len() > MAX_ANSWERS {
            return Err(ControllerError::InvalidMultiaddr(format!(
                "its name has more than {MAX_ANSWERS} addresses"
            )));
        }
        // One private address means that the name server cannot be trusted with the others either.
        if !answers.iter().copied().all(is_public_relay_ip) {
            return Err(ControllerError::InvalidMultiaddr(
                "its name has a private, local or reserved address".to_owned(),
            ));
        }
        answers
            .into_iter()
            .filter(|address| self.allows(*address))
            .min()
            .map(|address| SocketAddr::new(address, self.port))
            .ok_or_else(|| {
                ControllerError::InvalidMultiaddr(
                    "its name has no address of the signed family".to_owned(),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> IpAddr {
        text.parse().expect("address")
    }

    #[test]
    fn an_endpoint_has_one_form() {
        for (endpoint, host) in [
            (
                "/ip4/93.184.216.34/udp/7777/quic",
                RelayHost::Address(address("93.184.216.34")),
            ),
            (
                "/ip6/2606:4700:4700::1111/udp/7777/quic",
                RelayHost::Address(address("2606:4700:4700::1111")),
            ),
            (
                "/dns/relay.example/udp/7777/quic",
                RelayHost::Name("relay.example".to_owned(), None),
            ),
            (
                "/dns4/relay.example/udp/7777/quic",
                RelayHost::Name("relay.example".to_owned(), Some(AddressFamily::Ipv4)),
            ),
            (
                "/dns6/relay.example/udp/7777/quic",
                RelayHost::Name("relay.example".to_owned(), Some(AddressFamily::Ipv6)),
            ),
        ] {
            let relay = RelayAddress::parse(endpoint).expect("endpoint");
            assert_eq!(relay, RelayAddress { host, port: 7_777 }, "{endpoint}");
        }
        for endpoint in [
            "",
            "93.184.216.34:7777",
            "/ip4/93.184.216.34/tcp/7777/quic",
            "/ip4/93.184.216.34/udp/7777",
            "/ip4/93.184.216.34/udp/7777/quic/p2p",
            "/ip4/093.184.216.34/udp/7777/quic",
            "/ip4/93.184.216.34/udp/70000/quic",
            "/ip4/127.0.0.1/udp/7777/quic",
            "/ip6/fe80::1/udp/7777/quic",
            "/dns/relay..example/udp/7777/quic",
        ] {
            assert!(RelayAddress::parse(endpoint).is_err(), "{endpoint}");
        }
    }

    #[test]
    fn only_public_answers_of_the_signed_family_are_used() {
        let relay = |kind: &str| {
            RelayAddress::parse(&format!("/{kind}/relay.example/udp/7777/quic")).expect("endpoint")
        };
        let answers = ["2606:4700:4700::1111", "93.184.216.34", "8.8.8.8"].map(address);
        for (kind, expected) in [
            ("dns", "8.8.8.8:7777"),
            ("dns4", "8.8.8.8:7777"),
            ("dns6", "[2606:4700:4700::1111]:7777"),
        ] {
            let mut answers = answers;
            for _ in 0..2 {
                let selected = relay(kind).select(answers).expect("address");
                assert_eq!(selected.to_string(), expected, "{kind}");
                assert!(relay(kind).allows(selected.ip()));
                answers.reverse();
            }
        }
        assert!(!relay("dns4").allows(answers[0]));
        assert!(!relay("dns6").allows(answers[1]));
        assert!(relay("dns6").select([answers[1]]).is_err());
        assert!(relay("dns").select([]).is_err());
        for private in ["127.0.0.1", "10.0.0.1", "169.254.1.1", "::1", "fd00::1"] {
            assert!(!relay("dns").allows(address(private)), "{private}");
            assert!(
                relay("dns").select([answers[1], address(private)]).is_err(),
                "{private}"
            );
        }
        let limit = std::iter::repeat_n(answers[1], MAX_ANSWERS);
        relay("dns").select(limit.clone()).expect("limit");
        assert!(relay("dns").select(limit.chain([answers[1]])).is_err());
    }

    #[tokio::test]
    async fn a_literal_address_needs_no_name_server() {
        let relay = RelayAddress::parse("/ip4/93.184.216.34/udp/7777/quic").expect("endpoint");
        assert_eq!(
            relay.resolve().await.expect("address").to_string(),
            "93.184.216.34:7777"
        );
        assert!(relay.allows(address("93.184.216.34")));
        assert!(!relay.allows(address("93.184.216.35")));
    }
}
