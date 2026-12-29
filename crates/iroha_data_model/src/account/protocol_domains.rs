//! Registry of protocol-account domains (`specs/account_id_commitment.md`
//! section 2.2).
//!
//! A protocol account is a deterministic identity owned by protocol logic:
//! custody, vaults, escrow and keyless roles. Its ID commits to one of these
//! domains and to its owner's derivation fields, and it has no controller, so
//! it never signs. Every domain is a constant of this module that names its
//! owner, and only this module can construct a [`ProtocolDomain`], so a
//! protocol account cannot be derived from an unregistered domain.
//!
//! Use the registry constants in every owner. Domain strings are part of the
//! commitment preimage, so changing one changes the derived account ID.

/// A registered protocol-account domain and the owner that derives accounts
/// from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProtocolDomain {
    bytes: &'static [u8],
    owner: &'static str,
}

impl ProtocolDomain {
    /// Only this module registers domains.
    const fn new(bytes: &'static [u8], owner: &'static str) -> Self {
        Self { bytes, owner }
    }

    /// The domain bytes framed into the protocol preimage.
    pub const fn as_bytes(self) -> &'static [u8] {
        self.bytes
    }

    /// The crate and module that derive accounts from this domain.
    pub const fn owner(self) -> &'static str {
        self.owner
    }
}

/// Native asset escrow custody.
pub const ESCROW_CUSTODY: ProtocolDomain = ProtocolDomain::new(
    b"iroha-native-asset-escrow-v1",
    "iroha_core smartcontracts/isi/escrow.rs",
);
/// Existing funds and protection committed to a single economic facility.
pub const PRODUCER_FINANCE: ProtocolDomain = ProtocolDomain::new(
    b"iroha:parliament:producer-finance:v1",
    "iroha_data_model governance/economics.rs",
);
/// VPN lease custody.
pub const VPN_LEASE_CUSTODY: ProtocolDomain = ProtocolDomain::new(
    b"iroha-soranet-vpn-lease-v1",
    "iroha_core smartcontracts/isi/vpn.rs",
);
/// Deposits that Kaigi members made for metered service, one account per network.
pub const KAIGI_USAGE_CUSTODY: ProtocolDomain = ProtocolDomain::new(
    b"iroha:kaigi:usage-custody:v1",
    "iroha_core smartcontracts/isi/kaigi/settlement.rs",
);
/// Bond vaults holding funded payment assets.
pub const BOND_VAULT: ProtocolDomain =
    ProtocolDomain::new(b"iroha:bond:vault:v1", "iroha_data_model bond.rs");
/// Protocol custody of a configuration profile.
pub const PROFILE_PROTOCOL_CUSTODY: ProtocolDomain = ProtocolDomain::new(
    b"iroha:config:profile:protocol-custody:v1",
    "iroha_config profile.rs",
);
/// Keyless role accounts of a configuration profile.
pub const PROFILE_KEYLESS_ROLE: ProtocolDomain = ProtocolDomain::new(
    b"iroha:config:profile:keyless-role:v1",
    "iroha_config profile.rs",
);
/// Game custody.
pub const GAME_CUSTODY: ProtocolDomain = ProtocolDomain::new(
    b"iroha:game:custody:v1",
    "iroha_core smartcontracts/isi/game.rs",
);
/// NFT custody.
pub const NFT_CUSTODY: ProtocolDomain = ProtocolDomain::new(
    b"iroha:nft:custody:v1",
    "iroha_core smartcontracts/isi/nft_custody.rs",
);
/// Native AMX custody.
pub const NATIVE_AMX_CUSTODY: ProtocolDomain = ProtocolDomain::new(
    b"iroha-native-amx-custody-v1",
    "iroha_core sumeragi/amx/native.rs",
);
/// FX corridor escrow.
pub const FX_CORRIDOR_ESCROW: ProtocolDomain = ProtocolDomain::new(
    b"iroha:fx-corridor:escrow-account:v1",
    "iroha_data_model isi/settlement.rs",
);
/// SCCP route escrow. Its version segment precedes its last label.
pub const SCCP_ROUTE_ESCROW: ProtocolDomain = ProtocolDomain::new(
    b"iroha:sccp:v1:route-escrow",
    "iroha_data_model sccp/escrow.rs",
);
/// Deployment gas custody, shared by the localnet and SORA network genesis
/// builders, which derive the same account from the same fields.
pub const LOCALNET_GAS_CUSTODY: ProtocolDomain = ProtocolDomain::new(
    b"iroha:localnet:gas-custody:v1",
    "iroha_deploy localnet/genesis.rs and sora_network.rs",
);
/// Localnet stream-token reserve custody.
pub const LOCALNET_STREAM_TOKEN_RESERVE_CUSTODY: ProtocolDomain = ProtocolDomain::new(
    b"iroha:localnet:stream-token-reserve-custody:v1",
    "iroha_deploy localnet/service_authorities.rs",
);
/// Localnet stream-token reserve treasury.
pub const LOCALNET_STREAM_TOKEN_RESERVE_TREASURY: ProtocolDomain = ProtocolDomain::new(
    b"iroha:localnet:stream-token-reserve-treasury:v1",
    "iroha_deploy localnet/service_authorities.rs",
);
/// Contract subjects (`ContractAddress::subject_id`, section 6.10).
///
pub const CONTRACT_SUBJECT: ProtocolDomain = ProtocolDomain::new(
    b"iroha:contract-subject:v1",
    "iroha_data_model smart_contract.rs",
);

/// Every production domain.
pub const ALL: &[ProtocolDomain] = &[
    ESCROW_CUSTODY,
    VPN_LEASE_CUSTODY,
    KAIGI_USAGE_CUSTODY,
    PRODUCER_FINANCE,
    BOND_VAULT,
    PROFILE_PROTOCOL_CUSTODY,
    PROFILE_KEYLESS_ROLE,
    GAME_CUSTODY,
    NFT_CUSTODY,
    NATIVE_AMX_CUSTODY,
    FX_CORRIDOR_ESCROW,
    SCCP_ROUTE_ESCROW,
    LOCALNET_GAS_CUSTODY,
    LOCALNET_STREAM_TOKEN_RESERVE_CUSTODY,
    LOCALNET_STREAM_TOKEN_RESERVE_TREASURY,
    CONTRACT_SUBJECT,
];

#[cfg(any(test, feature = "test-fixtures"))]
#[path = "protocol_domains/test_fixtures.rs"]
pub mod test_only;

#[cfg(test)]
mod tests;
