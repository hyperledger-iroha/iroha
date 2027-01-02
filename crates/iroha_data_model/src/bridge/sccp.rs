//! SCCP network profile wire type.
//!
//! `SccpNetworkV1` models only the first-release network inventory (`specs/sccp.md` preamble and
//! §2). There is no catch-all network or arbitrary network identifier: unsupported profiles must
//! fail decoding instead of being interpreted by node-local policy. Every other SCCP v1 type lives
//! in [`crate::sccp`].

use crate::{DeriveJsonDeserialize, DeriveJsonSerialize};
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};
/// A supported SCCP network profile for the V1 wire format.
///
/// Tag `0x43` and SCCP domain 5 belonged to the removed TRON profile. Both stay unassigned and
/// fail decoding (`specs/sccp.md` preamble and §2.1).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Decode,
    Encode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(no_fast_from_json)]
#[norito(decode_from_slice)]
#[norito(deny_unknown_fields)]
#[norito(tag = "network", content = "profile")]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::bridge::sccp::SccpNetworkV1")]
pub enum SccpNetworkV1 {
    /// The SORA Taira endpoint.
    #[codec(index = 64)]
    #[norito(rename = "sora_taira")]
    SoraTaira,
    /// Ethereum mainnet.
    #[codec(index = 65)]
    #[norito(rename = "ethereum_mainnet")]
    EthereumMainnet,
    /// BNB Smart Chain mainnet.
    #[codec(index = 66)]
    #[norito(rename = "bsc_mainnet")]
    BscMainnet,
    /// TON mainnet (global id −239).
    #[codec(index = 68)]
    #[norito(rename = "ton_mainnet")]
    TonMainnet,
    /// TON testnet (global id −3).
    #[codec(index = 69)]
    #[norito(rename = "ton_testnet")]
    TonTestnet,
    /// Taira KUSD on TON testnet (global id −3). It is a route of its own on the chain of
    /// [`Self::TonTestnet`] and shares that chain's light client ([`Self::source_chain`]).
    #[codec(index = 70)]
    #[norito(rename = "ton_testnet_kusd")]
    TonTestnetKusd,
    /// Taira XOR on Solana testnet (`specs/sccp_solana.md`).
    #[codec(index = 71)]
    #[norito(rename = "solana_testnet")]
    SolanaTestnet,
    /// Taira XOR on the Ethereum test network Sepolia (chain id 11155111).
    #[codec(index = 72)]
    #[norito(rename = "ethereum_sepolia")]
    EthereumSepolia,
}
impl SccpNetworkV1 {
    /// Return the SCCP protocol domain carried by messages for this profile.
    #[must_use]
    pub const fn domain_id(self) -> u32 {
        match self {
            Self::SoraTaira => 0,
            Self::EthereumMainnet => 1,
            Self::BscMainnet => 2,
            Self::TonMainnet => 4,
            Self::TonTestnet => 6,
            Self::TonTestnetKusd => 7,
            Self::SolanaTestnet => 8,
            Self::EthereumSepolia => 9,
        }
    }
    /// Return the canonical, stable textual key for this exact profile.
    #[must_use]
    pub const fn profile_key(self) -> &'static str {
        match self {
            Self::SoraTaira => "sora-taira",
            Self::EthereumMainnet => "ethereum-mainnet",
            Self::BscMainnet => "bsc-mainnet",
            Self::TonMainnet => "ton-mainnet",
            Self::TonTestnet => "ton-testnet",
            Self::TonTestnetKusd => "ton-testnet-kusd",
            Self::SolanaTestnet => "solana-testnet",
            Self::EthereumSepolia => "ethereum-sepolia",
        }
    }
    /// Parse an exact canonical profile key.
    ///
    /// Parsing is deliberately case-sensitive and accepts neither domain-wide
    /// aliases nor abbreviated chain names. This makes textual storage keys a
    /// one-to-one representation of the closed V1 network inventory.
    #[must_use]
    pub fn from_profile_key(profile: &str) -> Option<Self> {
        match profile {
            "sora-taira" => Some(Self::SoraTaira),
            "ethereum-mainnet" => Some(Self::EthereumMainnet),
            "bsc-mainnet" => Some(Self::BscMainnet),
            "ton-mainnet" => Some(Self::TonMainnet),
            "ton-testnet" => Some(Self::TonTestnet),
            "ton-testnet-kusd" => Some(Self::TonTestnetKusd),
            "solana-testnet" => Some(Self::SolanaTestnet),
            "ethereum-sepolia" => Some(Self::EthereumSepolia),
            _ => None,
        }
    }
    /// Return the signed TON global id committed by this profile.
    #[must_use]
    pub const fn ton_global_id(self) -> Option<i32> {
        match self {
            Self::TonMainnet => Some(-239),
            Self::TonTestnet | Self::TonTestnetKusd => Some(-3),
            Self::EthereumMainnet
            | Self::EthereumSepolia
            | Self::BscMainnet
            | Self::SolanaTestnet
            | Self::SoraTaira => None,
        }
    }
    /// Return the profile that names this profile's chain.
    ///
    /// A route is one asset on one external chain. Everything about the chain itself (its light
    /// client, compiled chain profile, endpoints and native proof frames) is stored and selected
    /// under this profile. Everything about the route (escrow, revisions, nonces, holds, pauses
    /// and messages) stays under the route's own profile.
    #[must_use]
    pub const fn source_chain(self) -> Self {
        match self {
            Self::TonTestnetKusd => Self::TonTestnet,
            Self::SoraTaira
            | Self::EthereumMainnet
            | Self::BscMainnet
            | Self::TonMainnet
            | Self::TonTestnet
            | Self::SolanaTestnet
            | Self::EthereumSepolia => self,
        }
    }
    /// Return whether this external profile names a chain, so a light client can exist for it.
    #[must_use]
    pub const fn is_source_chain(self) -> bool {
        match self {
            Self::EthereumMainnet
            | Self::BscMainnet
            | Self::TonMainnet
            | Self::TonTestnet
            | Self::SolanaTestnet
            | Self::EthereumSepolia => true,
            Self::SoraTaira | Self::TonTestnetKusd => false,
        }
    }
    /// Return whether this profile uses TON contracts and finality.
    #[must_use]
    pub const fn is_ton(self) -> bool {
        self.ton_global_id().is_some()
    }
    /// Return whether this profile uses a Solana program and Solana finality.
    #[must_use]
    pub const fn is_solana(self) -> bool {
        matches!(self, Self::SolanaTestnet)
    }
    /// Return whether this profile uses an EVM contract, whose identities are 20-byte addresses.
    #[must_use]
    pub const fn is_evm(self) -> bool {
        self.is_ethereum() || matches!(self, Self::BscMainnet)
    }
    /// Return whether this profile's chain is finalized by the Ethereum beacon chain protocol.
    #[must_use]
    pub const fn is_ethereum(self) -> bool {
        matches!(self, Self::EthereumMainnet | Self::EthereumSepolia)
    }
    /// Return the exclusive upper bound of token amounts on this profile's chain, or `None` where
    /// every `u128` fits.
    ///
    /// A TON Jetton amount is bounded by `2^96` and the supply of a Solana SPL token is a `u64`.
    #[must_use]
    pub const fn amount_bound(self) -> Option<u128> {
        match self {
            Self::TonMainnet | Self::TonTestnet | Self::TonTestnetKusd => Some(1 << 96),
            Self::SolanaTestnet => Some(1 << 64),
            Self::EthereumMainnet | Self::EthereumSepolia | Self::BscMainnet | Self::SoraTaira => {
                None
            }
        }
    }
    /// Return whether this profile belongs to the SORA domain.
    #[must_use]
    pub const fn is_sora(self) -> bool {
        matches!(self, Self::SoraTaira)
    }
    /// Return whether this profile is a supported external SCCP endpoint.
    #[must_use]
    pub const fn is_external(self) -> bool {
        !self.is_sora()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use norito::codec::DecodeAll as _;
    const NETWORKS: [SccpNetworkV1; 8] = [
        SccpNetworkV1::SoraTaira,
        SccpNetworkV1::EthereumMainnet,
        SccpNetworkV1::BscMainnet,
        SccpNetworkV1::TonMainnet,
        SccpNetworkV1::TonTestnet,
        SccpNetworkV1::TonTestnetKusd,
        SccpNetworkV1::SolanaTestnet,
        SccpNetworkV1::EthereumSepolia,
    ];
    #[test]
    fn network_inventory_and_profile_keys_are_exact() {
        assert_eq!(NETWORKS.len(), 8);
        for network in NETWORKS {
            assert_eq!(
                SccpNetworkV1::from_profile_key(network.profile_key()),
                Some(network)
            );
        }
        for unsupported in [
            "",
            "sora-nexus",
            "sora_nexus",
            "ethereum",
            "ethereum_sepolia",
            "ethereum-holesky",
            "ethereum-hoodi",
            "sepolia",
            "ETHEREUM-MAINNET",
            "bsc-testnet",
            "tron-mainnet",
            "tron_mainnet",
            "tron-nile",
            "tron-shasta",
            "solana-mainnet-beta",
            "solana-devnet",
            "solana_testnet",
            "ton",
            "ton_testnet",
            "TON-MAINNET",
            "ton_mainnet",
        ] {
            assert_eq!(SccpNetworkV1::from_profile_key(unsupported), None);
        }
        assert_eq!(SccpNetworkV1::SoraTaira.domain_id(), 0);
        assert_eq!(SccpNetworkV1::EthereumMainnet.domain_id(), 1);
        assert_eq!(SccpNetworkV1::BscMainnet.domain_id(), 2);
        assert_eq!(SccpNetworkV1::TonMainnet.domain_id(), 4);
        assert_eq!(SccpNetworkV1::TonTestnet.domain_id(), 6);
        assert_eq!(SccpNetworkV1::TonTestnetKusd.domain_id(), 7);
        assert_eq!(SccpNetworkV1::SolanaTestnet.domain_id(), 8);
        assert_eq!(SccpNetworkV1::EthereumSepolia.domain_id(), 9);
        assert_eq!(SccpNetworkV1::EthereumSepolia.ton_global_id(), None);
        assert_eq!(SccpNetworkV1::SolanaTestnet.ton_global_id(), None);
        assert_eq!(SccpNetworkV1::TonTestnetKusd.ton_global_id(), Some(-3));
        assert_eq!(SccpNetworkV1::TonTestnet.ton_global_id(), Some(-3));
        assert_eq!(SccpNetworkV1::TonMainnet.ton_global_id(), Some(-239));
    }
    #[test]
    fn retired_tron_tag_0x43_and_profile_keys_do_not_decode() {
        let retired_tag = 0x43_u32.encode();
        assert!(SccpNetworkV1::decode_all(&mut retired_tag.as_slice()).is_err());
        for profile in ["tron-mainnet", "tron_mainnet"] {
            assert_eq!(SccpNetworkV1::from_profile_key(profile), None);
        }
        let json = r#"{"network":"tron_mainnet","profile":null}"#;
        assert!(norito::json::from_json::<SccpNetworkV1>(json).is_err());
        assert!(NETWORKS.iter().all(|network| network.domain_id() != 5));
    }
    #[test]
    fn network_binary_roundtrips_cover_the_closed_inventory() {
        for network in NETWORKS {
            let encoded = network.encode();
            assert_eq!(
                SccpNetworkV1::decode_all(&mut encoded.as_slice()).expect("network decodes"),
                network
            );
        }
    }
    #[test]
    fn unknown_binary_network_tags_are_rejected() {
        for unsupported_tag in [
            0_u32,
            1,
            2,
            3,
            4,
            5,
            10,
            11,
            12,
            13,
            14,
            15,
            63,
            0x43,
            73,
            u32::MAX,
        ] {
            let encoded = unsupported_tag.encode();
            assert!(
                SccpNetworkV1::decode_all(&mut encoded.as_slice()).is_err(),
                "network tag {unsupported_tag} unexpectedly decoded"
            );
        }
    }
    #[test]
    fn binary_tags_use_the_fresh_final_v1_block() {
        let expected = [
            (SccpNetworkV1::SoraTaira, 0x40_u32),
            (SccpNetworkV1::EthereumMainnet, 0x41),
            (SccpNetworkV1::BscMainnet, 0x42),
            (SccpNetworkV1::TonMainnet, 0x44),
            (SccpNetworkV1::TonTestnet, 0x45),
            (SccpNetworkV1::TonTestnetKusd, 0x46),
            (SccpNetworkV1::SolanaTestnet, 0x47),
            (SccpNetworkV1::EthereumSepolia, 0x48),
        ];
        for (network, tag) in expected {
            assert_eq!(
                network.encode().get(..4),
                Some(tag.to_le_bytes().as_slice()),
                "wrong Norito tag for {network:?}"
            );
        }
    }
    #[test]
    fn unsupported_networks_are_not_json_decodable() {
        for profile in [
            "sora_nexus",
            "ethereum_holesky",
            "ethereum_hoodi",
            "bsc_testnet",
            "tron_mainnet",
            "tron_nile",
            "tron_shasta",
            "solana_mainnet_beta",
            "unknown_network",
        ] {
            let json = format!(r#"{{"network":"{profile}","profile":null}}"#);
            assert!(
                norito::json::from_json::<SccpNetworkV1>(&json).is_err(),
                "unsupported profile {profile} unexpectedly decoded"
            );
        }
    }
    #[test]
    fn json_roundtrips_advertise_only_first_release_profiles() {
        for network in NETWORKS {
            let json = norito::json::to_json(&network).expect("network serializes");
            assert_eq!(
                norito::json::from_json::<SccpNetworkV1>(&json).expect("network decodes"),
                network
            );
        }
    }
    #[test]
    fn sora_and_external_partition_the_inventory() {
        for network in NETWORKS {
            assert_eq!(
                network.is_ton(),
                matches!(
                    network,
                    SccpNetworkV1::TonMainnet
                        | SccpNetworkV1::TonTestnet
                        | SccpNetworkV1::TonTestnetKusd
                )
            );
            assert_eq!(network.is_solana(), network == SccpNetworkV1::SolanaTestnet);
            assert_eq!(
                network.is_evm(),
                matches!(
                    network,
                    SccpNetworkV1::EthereumMainnet
                        | SccpNetworkV1::EthereumSepolia
                        | SccpNetworkV1::BscMainnet
                )
            );
            assert_eq!(
                network.is_ethereum(),
                network.is_evm() && network != SccpNetworkV1::BscMainnet
            );
            let families = [
                network.is_evm(),
                network.is_ton(),
                network.is_solana(),
                network.is_sora(),
            ];
            assert_eq!(families.into_iter().filter(|family| *family).count(), 1);
            assert_eq!(
                network.amount_bound(),
                match (network.is_ton(), network.is_solana()) {
                    (true, _) => Some(1 << 96),
                    (_, true) => Some(1 << 64),
                    _ => None,
                }
            );
            assert_eq!(network.is_external(), !network.is_sora());
            assert_eq!(network.is_sora(), network == SccpNetworkV1::SoraTaira);
        }
    }
}
#[cfg(test)]
mod captured_sccp_schema_tests;
