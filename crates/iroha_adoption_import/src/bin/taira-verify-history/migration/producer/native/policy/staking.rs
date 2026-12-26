//! Restore the monetary fields committed in Taira's original Nexus/AMX
//! preimage. The genesis digest authenticates the layout and the whole tail.
//! No node configuration, suggested policy or external address is accepted.
use super::{Checked, TAIRA_DISCRIMINANT};
use iroha_adoption_import::{PredecessorDerivation, retired_literal};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::{AccountId, protocol_domains::LOCALNET_GAS_CUSTODY},
    block::consensus::PublicLaneStakingPolicy,
    nexus::{NEXUS_AMX_CONTEXT_DOMAIN_V1, tag},
    sccp::escrow::sccp_taira_xor_asset_definition_id,
    sumeragi_finality::{SumeragiFinalityProof, taira_history::TairaOriginV1},
};
use norito::codec::{Decode, decode_adaptive, verify_exact_payload};
use std::collections::BTreeMap;

const GENESIS: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/sumeragi/taira-adoption/1.norito"
));
const CONTEXT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../iroha_data_model/tests/fixtures/taira_20261022_nexus_amx_context_v1.bin"
));

pub(super) struct Original {
    pub(super) context: [u8; 32],
    pub(super) policy: PublicLaneStakingPolicy,
}

fn take<'a>(rest: &mut &'a [u8], count: usize) -> Checked<&'a [u8]> {
    let (value, tail) = rest.split_at_checked(count).ok_or(1310u32)?;
    *rest = tail;
    Ok(value)
}

// Only the exact authenticated Taira archive uses these eight monetary tags.
// The current Nexus context has a single grammar shared by nodes and clients.
mod original {
    /// Minimum validator stake.
    pub const STAKING_MIN_VALIDATOR_STAKE: &str = "nexus.staking.min_validator_stake";
    /// Maximum stake shares per validator.
    pub const STAKING_MAX_STAKE_SHARES_PER_VALIDATOR: &str =
        "nexus.staking.max_stake_shares_per_validator";
    /// Maximum pending unbonds per share.
    pub const STAKING_MAX_PENDING_UNBONDS_PER_SHARE: &str =
        "nexus.staking.max_pending_unbonds_per_share";
    /// Unbonding delay.
    pub const STAKING_UNBONDING_DELAY_NS: &str = "nexus.staking.unbonding_delay_ns";
    /// Maximum slash basis points.
    pub const STAKING_MAX_SLASH_BPS: &str = "nexus.staking.max_slash_bps";
    /// Stake asset.
    pub const STAKING_STAKE_ASSET_ID: &str = "nexus.staking.stake_asset_id";
    /// Stake escrow account.
    pub const STAKING_STAKE_ESCROW_ACCOUNT_ID: &str = "nexus.staking.stake_escrow_account_id";
    /// Slash sink account.
    pub const STAKING_SLASH_SINK_ACCOUNT_ID: &str = "nexus.staking.slash_sink_account_id";
}

// Extract the eleven staking fields from the authenticated archive.
struct Terms<'a>(BTreeMap<&'a str, &'a [u8]>);
impl<'a> Terms<'a> {
    fn read(raw: &'a [u8]) -> Checked<Self> {
        let mut rest = raw
            .strip_prefix(NEXUS_AMX_CONTEXT_DOMAIN_V1)
            .ok_or(1310u32)?;
        let mut result = BTreeMap::new();
        while !rest.is_empty() {
            let n =
                u32::from_le_bytes(take(&mut rest, 4)?.try_into().map_err(|_| 1310u32)?) as usize;
            let key = std::str::from_utf8(take(&mut rest, n)?).map_err(|_| 1310u32)?;
            let n = u64::from_le_bytes(take(&mut rest, 8)?.try_into().map_err(|_| 1310u32)?);
            let value = take(&mut rest, usize::try_from(n).map_err(|_| 1310u32)?)?;
            if key.starts_with("nexus.staking.") && result.insert(key, value).is_some() {
                return Err(1311);
            }
        }
        if result.len() != 11 {
            return Err(1311);
        }
        Ok(Self(result))
    }
    fn decode<T: Decode>(&mut self, name: &str) -> Checked<T> {
        let raw = self.0.remove(name).ok_or(1311u32)?;
        let value = decode_adaptive::<T>(raw).map_err(|_| 1312u32)?;
        verify_exact_payload(&value, raw).map_err(|_| 1312u32)?;
        Ok(value)
    }
}

fn authenticated(raw: &[u8]) -> Checked<Original> {
    let proof: SumeragiFinalityProof = norito::decode_canonical_with_limits(
        GENESIS,
        norito::canonical_decode_limits(GENESIS.len()),
    )
    .map_err(|_| 1313u32)?;
    let origin = TairaOriginV1::authenticate(&proof).map_err(|_| 1313u32)?;
    let context = origin
        .handshake()
        .map_err(|_| 1313u32)?
        .sumeragi_context
        .nexus_amx_context_hash;
    // Only this specific artifact may supply the archived terms. The signed
    // context digest authenticates the complete input, including the opaque fields.
    if raw != CONTEXT || Hash::new(raw).as_ref() != &context {
        return Err(1314);
    }
    let mut terms = Terms::read(raw)?;
    // Validator modes and committee size stay with their original owners.
    if terms.decode::<u8>(tag::STAKING_PUBLIC_VALIDATOR_MODE)? != 0
        || terms.decode::<u8>(tag::STAKING_RESTRICTED_VALIDATOR_MODE)? != 1
        || terms.decode::<u32>(tag::STAKING_MAX_VALIDATORS)? != 32
    {
        return Err(1315);
    }
    let seed = origin.authority().to_string().into_bytes();
    let custody = AccountId::protocol(LOCALNET_GAS_CUSTODY, &[&seed]);
    let retired = PredecessorDerivation::NonSigningKey(vec![seed]).retired_id(LOCALNET_GAS_CUSTODY);
    let owner = retired_literal(&retired, TAIRA_DISCRIMINANT).map_err(|_| 1316u32)?;
    let asset = sccp_taira_xor_asset_definition_id();
    if terms.decode::<String>(original::STAKING_STAKE_ASSET_ID)? != asset.to_string()
        || terms.decode::<String>(original::STAKING_STAKE_ESCROW_ACCOUNT_ID)? != owner
        || terms.decode::<String>(original::STAKING_SLASH_SINK_ACCOUNT_ID)? != owner
    {
        return Err(1316);
    }
    let nanos = terms.decode::<u128>(original::STAKING_UNBONDING_DELAY_NS)?;
    if !nanos.is_multiple_of(1_000_000) {
        return Err(1317);
    }
    let policy = PublicLaneStakingPolicy {
        min_validator_stake: terms.decode(original::STAKING_MIN_VALIDATOR_STAKE)?,
        max_stake_shares_per_validator: terms
            .decode(original::STAKING_MAX_STAKE_SHARES_PER_VALIDATOR)?,
        max_pending_unbonds_per_share: terms
            .decode(original::STAKING_MAX_PENDING_UNBONDS_PER_SHARE)?,
        unbonding_delay_ms: u64::try_from(nanos / 1_000_000).map_err(|_| 1317u32)?,
        max_slash_bps: terms.decode(original::STAKING_MAX_SLASH_BPS)?,
        stake_asset_id: asset,
        stake_escrow_account_id: custody.clone(),
        slash_sink_account_id: custody,
    };
    if !terms.0.is_empty() {
        return Err(1311);
    }
    policy.validate().map_err(|_| 1318u32)?;
    Ok(Original { context, policy })
}

pub(super) fn recover() -> Checked<Original> {
    authenticated(CONTEXT)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_context_binds_the_complete_tail_and_only_the_original_staking_profile() {
        let actual = recover().unwrap();
        assert_eq!(
            actual.policy.min_validator_stake,
            iroha_primitives::numeric::Quantity::from(1u64)
        );
        assert_eq!(actual.policy.max_stake_shares_per_validator.get(), 256);
        assert_eq!(actual.policy.max_pending_unbonds_per_share.get(), 8);
        assert_eq!(actual.policy.max_slash_bps, 10_000);
        assert_eq!(actual.policy.unbonding_delay_ms, 1_814_400_000);
        for index in [0, 4815, 5033, 5208, 5346, CONTEXT.len() - 1] {
            let mut bad = CONTEXT.to_vec();
            bad[index] ^= 1;
            assert!(matches!(authenticated(&bad), Err(1314)));
        }
        assert!(matches!(authenticated(&CONTEXT[1..]), Err(1314)));
    }
    #[test]
    fn original_terms_refuse_missing_duplicate_truncated_or_trailing_bytes() {
        for n in [0, 30, 4717, 5436, CONTEXT.len() - 1] {
            assert!(Terms::read(&CONTEXT[..n]).is_err())
        }
        let mut duplicate = CONTEXT.to_vec();
        duplicate.extend_from_slice(&CONTEXT[4670..5437]);
        assert!(Terms::read(&duplicate).is_err());
        let mut fields = Terms::read(CONTEXT).unwrap();
        fields
            .0
            .insert(tag::STAKING_MAX_VALIDATORS, &[32, 0, 0, 0, 0]);
        assert!(fields.decode::<u32>(tag::STAKING_MAX_VALIDATORS).is_err());
    }
}
