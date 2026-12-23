//! What the issuer of a helper ticket signed for one session.

use std::net::{IpAddr, Ipv4Addr};

use iroha_data_model::soranet::vpn::{
    VPN_DEFAULT_TUNNEL_MTU_BYTES, VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1, VpnHelperTicketV1,
    derive_vpn_session_address_plan_v1, vpn_helper_network_policy_hash_v1,
};
use sora_vpn_helper::{quic::RelayPins, routes::Network};
use zeroize::Zeroizing;

use crate::controller::{
    error::{ControllerError, invalid},
    issuer::IssuerKey,
};

/// Largest number of pushed prefixes, and of excluded ones.
pub(crate) const MAX_ROUTES: usize = 64;
/// Largest number of name servers.
pub(crate) const MAX_DNS_SERVERS: usize = 8;

/// Parameters of one session.
///
/// The network worker reads them from the connect payload. The supervisor receives them from the
/// worker, which it does not trust. Both therefore call [`Self::authenticate`].
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct SessionPolicy {
    pub(crate) session_id: [u8; 16],
    pub(crate) pins: RelayPins,
    pub(crate) padding_budget_ms: u16,
    /// Prefixes that enter the tunnel.
    pub(crate) pushed_routes: Vec<Network>,
    /// Prefixes that stay outside.
    pub(crate) excluded_routes: Vec<Network>,
    pub(crate) dns_servers: Vec<IpAddr>,
    /// Signed ticket. Whoever has it can spend the session.
    pub(crate) ticket_frame: Zeroizing<Vec<u8>>,
}

impl SessionPolicy {
    /// Tunnel addresses of this host. They follow from the session identifier.
    pub(crate) fn tunnel_addresses(&self) -> Vec<String> {
        derive_vpn_session_address_plan_v1(self.session_id).client_tunnel_addresses
    }

    /// Check the signature of the ticket and that the ticket covers every parameter.
    pub(crate) fn authenticate(
        &self,
        issuer: &IssuerKey,
        now_ms: u64,
    ) -> Result<VpnHelperTicketV1, ControllerError> {
        let ticket = VpnHelperTicketV1::parse(&self.ticket_frame, issuer.key(), now_ms).map_err(
            |error| {
                ControllerError::InvalidPayload(format!("the helper ticket is invalid: {error}"))
            },
        )?;
        if ticket.session_id != self.session_id {
            return invalid("the helper ticket belongs to another session");
        }
        if ticket.relay_id != self.pins.relay_id {
            return invalid("the helper ticket belongs to another relay");
        }
        if ticket.network_policy_hash != self.hash()? {
            return invalid(
                "the helper ticket does not cover these relay pins, routes and name servers",
            );
        }
        self.check()?;
        Ok(ticket)
    }

    /// Hash of all parameters as the ticket carries it.
    pub(crate) fn hash(&self) -> Result<[u8; 32], ControllerError> {
        let texts = |networks: &[Network]| networks.iter().map(ToString::to_string).collect();
        let pushed: Vec<String> = texts(&self.pushed_routes);
        let excluded: Vec<String> = texts(&self.excluded_routes);
        let dns_servers: Vec<_> = self.dns_servers.iter().map(ToString::to_string).collect();
        let Ok(mldsa65_public_key) = <&[u8; VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1]>::try_from(
            self.pins.mldsa65_public_key.as_slice(),
        ) else {
            return invalid("the ML-DSA-65 key of the relay has a wrong length");
        };
        Ok(vpn_helper_network_policy_hash_v1(
            &self.pins.endpoint,
            &self.pins.relay_id,
            mldsa65_public_key,
            &self.pins.descriptor_commit,
            &self.pins.tls_server_name,
            &self.pins.tls_spki_sha256,
            &self.pins.certificate_sha256,
            &self.pins.directory_snapshot_digest,
            self.padding_budget_ms,
            &pushed,
            &excluded,
            &dns_servers,
            &self.tunnel_addresses(),
            VPN_DEFAULT_TUNNEL_MTU_BYTES.into(),
        ))
    }

    /// Check the limits of this program, which the signature does not cover.
    pub(crate) fn check(&self) -> Result<(), ControllerError> {
        if self.pushed_routes.is_empty() || self.pushed_routes.len() > MAX_ROUTES {
            return invalid(format!("a session needs 1 to {MAX_ROUTES} pushed routes"));
        }
        if self.excluded_routes.len() > MAX_ROUTES {
            return invalid(format!(
                "a session has at most {MAX_ROUTES} excluded routes"
            ));
        }
        if self.dns_servers.is_empty() || self.dns_servers.len() > MAX_DNS_SERVERS {
            return invalid(format!(
                "a session needs 1 to {MAX_DNS_SERVERS} name servers"
            ));
        }
        for server in &self.dns_servers {
            let server = server.to_canonical();
            if server.is_unspecified()
                || server.is_multicast()
                || server == IpAddr::V4(Ipv4Addr::BROADCAST)
            {
                return invalid(format!("{server} cannot be a name server"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::test_policy::{NOW_MS, issuer, policy, sign};

    #[test]
    fn the_ticket_covers_every_parameter() {
        let signed = policy();
        let ticket = signed.authenticate(&issuer(), NOW_MS).expect("policy");
        assert_eq!(ticket.session_id, signed.session_id);
        assert_eq!(signed.tunnel_addresses().len(), 2);

        type Change = fn(&mut SessionPolicy);
        let changes: [(&str, Change); 15] = [
            ("session", |policy| policy.session_id[0] ^= 1),
            ("endpoint", |policy| {
                policy.pins.endpoint = "/ip4/8.8.8.8/udp/7777/quic".to_owned();
            }),
            ("relay", |policy| policy.pins.relay_id[0] ^= 1),
            ("ML-DSA key", |policy| {
                policy.pins.mldsa65_public_key[0] ^= 1;
            }),
            ("ML-DSA key length", |policy| {
                policy.pins.mldsa65_public_key.pop();
            }),
            ("descriptor", |policy| policy.pins.descriptor_commit[0] ^= 1),
            ("TLS key", |policy| policy.pins.tls_spki_sha256[0] ^= 1),
            ("certificate", |policy| {
                policy.pins.certificate_sha256[0] ^= 1;
            }),
            ("directory", |policy| {
                policy.pins.directory_snapshot_digest[0] ^= 1;
            }),
            ("TLS name", |policy| {
                policy.pins.tls_server_name = "other.example".to_owned();
            }),
            ("padding", |policy| policy.padding_budget_ms += 1),
            ("pushed routes", |policy| {
                policy.pushed_routes[0] = "0.0.0.0/1".parse().expect("network");
            }),
            ("excluded routes", |policy| policy.excluded_routes.clear()),
            ("name servers", |policy| {
                policy.dns_servers.push([9, 9, 9, 9].into());
            }),
            ("ticket", |policy| policy.ticket_frame[100] ^= 1),
        ];
        for (name, change) in changes {
            let mut changed = signed.clone();
            change(&mut changed);
            assert!(changed.authenticate(&issuer(), NOW_MS).is_err(), "{name}");
        }
    }

    #[test]
    fn a_ticket_is_valid_only_in_its_time_and_from_its_issuer() {
        let signed = policy();
        let ticket = signed.authenticate(&issuer(), NOW_MS).expect("policy");
        for outside in [ticket.valid_after_ms - 1, ticket.expires_at_ms] {
            assert!(signed.authenticate(&issuer(), outside).is_err());
        }
        let other = IssuerKey::parse(&hex::encode(signed.pins.relay_id)).expect("key");
        assert!(signed.authenticate(&other, NOW_MS).is_err());
    }

    #[test]
    fn signed_policies_still_have_limits() {
        type Change = fn(&mut SessionPolicy);
        let route = |index: usize| {
            Network::new([10, 0, u8::try_from(index).expect("index"), 0].into(), 24)
                .expect("network")
        };
        let mut largest = policy();
        largest.pushed_routes = (0..MAX_ROUTES).map(route).collect();
        largest.excluded_routes = (MAX_ROUTES..2 * MAX_ROUTES).map(route).collect();
        largest.dns_servers = vec![[1, 1, 1, 1].into(); MAX_DNS_SERVERS];
        sign(&mut largest);
        largest
            .authenticate(&issuer(), NOW_MS)
            .expect("largest policy");
        let changes: [Change; 9] = [
            |policy| policy.pushed_routes.clear(),
            |policy| policy.pushed_routes.push(policy.pushed_routes[0]),
            |policy| policy.excluded_routes.push(policy.excluded_routes[0]),
            |policy| policy.dns_servers.clear(),
            |policy| policy.dns_servers.push(policy.dns_servers[0]),
            |policy| policy.dns_servers[0] = [0, 0, 0, 0].into(),
            |policy| policy.dns_servers[0] = [224, 0, 0, 1].into(),
            |policy| policy.dns_servers[0] = [255; 4].into(),
            |policy| policy.dns_servers[0] = "::ffff:0.0.0.0".parse().expect("address"),
        ];
        for (index, change) in changes.into_iter().enumerate() {
            let mut changed = largest.clone();
            change(&mut changed);
            sign(&mut changed);
            assert!(
                changed.authenticate(&issuer(), NOW_MS).is_err(),
                "change {index}"
            );
        }
    }
}
