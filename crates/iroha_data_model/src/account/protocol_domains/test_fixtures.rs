//! Domains that only tests derive accounts from.
//!
//! Compiled for this crate's tests and for the `test-fixtures` feature, which
//! other crates enable for their tests. The file name keeps these test strings
//! out of the State inventory's domain-literal scan, as for every test source.

use super::ProtocolDomain;

/// The protocol vector of `specs/account_id_commitment.md` section 10 (V7).
pub const PROTOCOL_ACCOUNT: ProtocolDomain = ProtocolDomain::new(
    b"iroha:test:protocol-account:v1",
    "specs/account_id_commitment.md section 10",
);
/// Client reserve custody in the client SDK tests.
pub const CLIENT_RESERVE_CUSTODY: ProtocolDomain = ProtocolDomain::new(
    b"iroha:sorafs:client-reserve-custody-test:v1",
    "iroha client/reserve.rs tests",
);
/// Reserve custody in the Core SoraFS reserve tests.
pub const CORE_RESERVE_CUSTODY: ProtocolDomain = ProtocolDomain::new(
    b"iroha:sorafs:test-reserve-custody:v1",
    "iroha_core smartcontracts/isi/sorafs_reserve.rs tests",
);
/// Service-manifest codec tests of the localnet deployment.
pub const SERVICE_MANIFEST_CODEC: ProtocolDomain = ProtocolDomain::new(
    b"iroha:localnet:service-manifest-codec-test:v1",
    "iroha_deploy localnet/service_authorities.rs tests",
);

/// Every test-only domain.
pub const ALL: &[ProtocolDomain] = &[
    PROTOCOL_ACCOUNT,
    CLIENT_RESERVE_CUSTODY,
    CORE_RESERVE_CUSTODY,
    SERVICE_MANIFEST_CODEC,
];
