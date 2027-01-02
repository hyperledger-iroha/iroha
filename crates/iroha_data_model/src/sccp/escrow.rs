//! SCCP v1 route escrow identity (`specs/sccp.md` §4.15).
//!
//! One escrow account per route holds everything the route has locked: Taira XOR, or Taira KUSD
//! on the KUSD route ([`sccp_route_asset_definition_id`]). Its id is derived from
//! the live Taira `NetworkId`, the route id and the asset id — never from a revision — as a
//! hash-to-point Ed25519 public key with no known scalar, so nobody can sign for it.
//! `InitializeSccpV1` creates the route escrows in genesis.

use super::registry::route_id_for;
use crate::{
    NetworkId,
    account::{AccountId, protocol_domains},
    asset::AssetDefinitionId,
    bridge::SccpNetworkV1,
};

/// SCCP `asset_id` text of Taira XOR (§3.2).
pub const SCCP_XOR_ASSET_ID_TEXT: &str = "xor";
/// SCCP `asset_id` text of Taira KUSD (§3.2).
pub const SCCP_KUSD_ASSET_ID_TEXT: &str = "kusd";
/// Canonical address literal of the Taira XOR asset definition.
pub const SCCP_TAIRA_XOR_ASSET_DEFINITION_ID_V1: &str = "6TEAJqbb8oEPmLncoNiMRbLEK6tw";
/// Canonical address literal of the Taira KUSD asset definition.
///
/// Its `UUIDv4` is the first 16 bytes of
/// `SHA-256("iroha:taira:asset-definition:kusd:v1")` with the version and variant bits set.
pub const SCCP_TAIRA_KUSD_ASSET_DEFINITION_ID_V1: &str = "4wunkFvKZdcBcHKFCQ9QHfAMy3p4";

/// Derive the non-signable escrow account of one route (§4.15).
///
/// The escrow is the protocol account of [`protocol_domains::SCCP_ROUTE_ESCROW`]
/// (`iroha:sccp:v1:route-escrow`). The derivation is revision-free: every revision of a route
/// shares the escrow. Each input is length-framed by [`AccountId::protocol`], so distinct
/// `(network_id, route_id, asset_id)` triples never collide by concatenation.
#[must_use]
pub fn sccp_route_escrow_account_id_v1(
    network_id: &NetworkId,
    route_id: &str,
    asset_id: &str,
) -> AccountId {
    AccountId::protocol(
        protocol_domains::SCCP_ROUTE_ESCROW,
        &[
            network_id.as_bytes(),
            route_id.as_bytes(),
            asset_id.as_bytes(),
        ],
    )
}

/// Return the SCCP `asset_id` text of `network`'s route, or `None` for `sora-taira` (§2.3).
#[must_use]
pub const fn sccp_route_asset_id_text(network: SccpNetworkV1) -> Option<&'static str> {
    match network {
        SccpNetworkV1::SoraTaira => None,
        SccpNetworkV1::EthereumMainnet
        | SccpNetworkV1::BscMainnet
        | SccpNetworkV1::TonMainnet
        | SccpNetworkV1::TonTestnet
        | SccpNetworkV1::SolanaTestnet
        | SccpNetworkV1::EthereumSepolia => Some(SCCP_XOR_ASSET_ID_TEXT),
        SccpNetworkV1::TonTestnetKusd => Some(SCCP_KUSD_ASSET_ID_TEXT),
    }
}

/// Return the Taira asset definition that `network`'s route locks and releases, or `None` for
/// `sora-taira`.
#[must_use]
pub fn sccp_route_asset_definition_id(network: SccpNetworkV1) -> Option<AssetDefinitionId> {
    match network {
        SccpNetworkV1::SoraTaira => None,
        SccpNetworkV1::EthereumMainnet
        | SccpNetworkV1::BscMainnet
        | SccpNetworkV1::TonMainnet
        | SccpNetworkV1::TonTestnet
        | SccpNetworkV1::SolanaTestnet
        | SccpNetworkV1::EthereumSepolia => Some(sccp_taira_xor_asset_definition_id()),
        SccpNetworkV1::TonTestnetKusd => Some(sccp_taira_kusd_asset_definition_id()),
    }
}

/// Return the escrow of `network`'s route, or `None` for `sora-taira`.
#[must_use]
pub fn sccp_network_escrow_account_id_v1(
    network_id: &NetworkId,
    network: SccpNetworkV1,
) -> Option<AccountId> {
    let route_id = route_id_for(network)?;
    let asset_id = sccp_route_asset_id_text(network)?;
    Some(sccp_route_escrow_account_id_v1(
        network_id, route_id, asset_id,
    ))
}

/// Return the canonical Taira XOR asset definition id.
///
/// The literal is release protocol state covered by tests, so a parse failure is a programmer
/// error.
#[must_use]
pub fn sccp_taira_xor_asset_definition_id() -> AssetDefinitionId {
    AssetDefinitionId::parse_address_literal(SCCP_TAIRA_XOR_ASSET_DEFINITION_ID_V1)
        .expect("built-in SCCP Taira XOR asset definition id must remain valid")
}

/// Return the canonical Taira KUSD asset definition id.
///
/// The literal is release protocol state covered by tests, so a parse failure is a programmer
/// error.
#[must_use]
pub fn sccp_taira_kusd_asset_definition_id() -> AssetDefinitionId {
    AssetDefinitionId::parse_address_literal(SCCP_TAIRA_KUSD_ASSET_DEFINITION_ID_V1)
        .expect("built-in SCCP Taira KUSD asset definition id must remain valid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sccp::registry::{
        SCCP_ROUTE_ID_TAIRA_BSC_XOR_V1, SCCP_ROUTE_ID_TAIRA_ETH_SEPOLIA_XOR_V1,
        SCCP_ROUTE_ID_TAIRA_ETH_XOR_V1, SCCP_ROUTE_ID_TAIRA_SOLANA_TESTNET_XOR_V1,
        SCCP_ROUTE_ID_TAIRA_TON_TESTNET_KUSD_V1, SCCP_ROUTE_ID_TAIRA_TON_TESTNET_XOR_V1,
        SCCP_ROUTE_ID_TAIRA_TON_XOR_V1, SCCP_ROUTE_NETWORKS_V1,
    };
    use iroha_crypto::{Hash, HashOf};
    use std::collections::BTreeSet;

    fn network_id(seed: u8) -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::<crate::block::BlockHeader>::from_untyped_unchecked(
            Hash::new([seed; Hash::LENGTH]),
        ))
    }

    const ROUTES: [&str; 6] = [
        SCCP_ROUTE_ID_TAIRA_ETH_XOR_V1,
        SCCP_ROUTE_ID_TAIRA_BSC_XOR_V1,
        SCCP_ROUTE_ID_TAIRA_TON_XOR_V1,
        SCCP_ROUTE_ID_TAIRA_TON_TESTNET_XOR_V1,
        SCCP_ROUTE_ID_TAIRA_SOLANA_TESTNET_XOR_V1,
        SCCP_ROUTE_ID_TAIRA_ETH_SEPOLIA_XOR_V1,
    ];

    #[test]
    fn constants_match_the_spec() {
        assert_eq!(
            protocol_domains::SCCP_ROUTE_ESCROW.as_bytes(),
            b"iroha:sccp:v1:route-escrow"
        );
        assert_eq!(SCCP_XOR_ASSET_ID_TEXT, "xor");
        assert_eq!(SCCP_KUSD_ASSET_ID_TEXT, "kusd");
    }

    #[test]
    fn escrow_ids_are_deterministic_and_distinct() {
        let mut seen = BTreeSet::new();
        for seed in [1_u8, 2] {
            let id = network_id(seed);
            for route in ROUTES {
                let escrow = sccp_route_escrow_account_id_v1(&id, route, SCCP_XOR_ASSET_ID_TEXT);
                assert_eq!(
                    escrow,
                    sccp_route_escrow_account_id_v1(&id, route, SCCP_XOR_ASSET_ID_TEXT),
                    "deterministic"
                );
                assert!(seen.insert(escrow), "distinct per route and NetworkId");
            }
        }
        assert_eq!(seen.len(), 12);
        let id = network_id(1);
        assert_ne!(
            sccp_route_escrow_account_id_v1(&id, SCCP_ROUTE_ID_TAIRA_ETH_XOR_V1, "xor"),
            sccp_route_escrow_account_id_v1(&id, SCCP_ROUTE_ID_TAIRA_ETH_XOR_V1, "val"),
            "distinct per asset"
        );
        assert_ne!(
            sccp_route_escrow_account_id_v1(&id, "ab", "c"),
            sccp_route_escrow_account_id_v1(&id, "a", "bc"),
            "inputs are length-framed"
        );
    }

    #[test]
    fn escrow_is_a_protocol_account_and_network_helper_matches() {
        let id = network_id(3);
        let escrow = sccp_route_escrow_account_id_v1(&id, SCCP_ROUTE_ID_TAIRA_TON_XOR_V1, "xor");
        // Section 3: a route escrow is a protocol account; no key controls it.
        assert_eq!(escrow.class(), crate::account::AccountClass::Protocol);
        assert_eq!(
            escrow.single_key_algorithm(),
            Err(crate::account::AccountAlgorithmError::NotSingleKey)
        );
        assert_eq!(
            sccp_network_escrow_account_id_v1(&id, SccpNetworkV1::TonMainnet),
            Some(escrow)
        );
        assert_eq!(
            sccp_network_escrow_account_id_v1(&id, SccpNetworkV1::SoraTaira),
            None
        );
        for (network, route, asset) in [
            (
                SccpNetworkV1::EthereumMainnet,
                SCCP_ROUTE_ID_TAIRA_ETH_XOR_V1,
                "xor",
            ),
            (
                SccpNetworkV1::BscMainnet,
                SCCP_ROUTE_ID_TAIRA_BSC_XOR_V1,
                "xor",
            ),
            (
                SccpNetworkV1::TonTestnet,
                SCCP_ROUTE_ID_TAIRA_TON_TESTNET_XOR_V1,
                "xor",
            ),
            (
                SccpNetworkV1::TonTestnetKusd,
                SCCP_ROUTE_ID_TAIRA_TON_TESTNET_KUSD_V1,
                "kusd",
            ),
            (
                SccpNetworkV1::SolanaTestnet,
                SCCP_ROUTE_ID_TAIRA_SOLANA_TESTNET_XOR_V1,
                "xor",
            ),
            (
                SccpNetworkV1::EthereumSepolia,
                SCCP_ROUTE_ID_TAIRA_ETH_SEPOLIA_XOR_V1,
                "xor",
            ),
        ] {
            assert_eq!(
                sccp_network_escrow_account_id_v1(&id, network),
                Some(sccp_route_escrow_account_id_v1(&id, route, asset))
            );
        }
    }

    #[test]
    fn every_route_names_one_asset_and_only_the_kusd_route_carries_kusd() {
        assert_eq!(sccp_route_asset_id_text(SccpNetworkV1::SoraTaira), None);
        assert_eq!(
            sccp_route_asset_definition_id(SccpNetworkV1::SoraTaira),
            None
        );
        for network in SCCP_ROUTE_NETWORKS_V1 {
            let (text, definition) = if network == SccpNetworkV1::TonTestnetKusd {
                ("kusd", sccp_taira_kusd_asset_definition_id())
            } else {
                ("xor", sccp_taira_xor_asset_definition_id())
            };
            assert_eq!(sccp_route_asset_id_text(network), Some(text));
            assert_eq!(sccp_route_asset_definition_id(network), Some(definition));
        }
    }

    #[test]
    fn taira_kusd_definition_literal_parses_and_is_not_xor() {
        let definition = sccp_taira_kusd_asset_definition_id();
        assert_eq!(
            definition.to_string(),
            SCCP_TAIRA_KUSD_ASSET_DEFINITION_ID_V1
        );
        assert_ne!(definition, sccp_taira_xor_asset_definition_id());
    }

    #[test]
    fn taira_xor_definition_literal_parses_and_roundtrips() {
        let definition = sccp_taira_xor_asset_definition_id();
        assert_eq!(
            definition,
            AssetDefinitionId::parse_address_literal(SCCP_TAIRA_XOR_ASSET_DEFINITION_ID_V1)
                .expect("valid literal")
        );
        assert_eq!(
            definition.to_string(),
            SCCP_TAIRA_XOR_ASSET_DEFINITION_ID_V1
        );
    }
}
