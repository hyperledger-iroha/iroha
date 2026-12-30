//! Restore the monetary fields committed in Taira's original Nexus/AMX
//! preimage. The genesis digest authenticates the layout and the whole tail.
//! No node configuration, suggested policy or external address is accepted.
use super::{ChainDiscriminantGuard, Checked, TAIRA_DISCRIMINANT};
use crate::migration::producer::hash;
use iroha_adoption_import::{PredecessorDerivation, retired_literal};
use iroha_crypto::{Hash, PublicKey};
use iroha_data_model::{
    account::{AccountId, protocol_domains::LOCALNET_GAS_CUSTODY},
    block::consensus::PublicLaneStakingPolicy,
    nexus::{NEXUS_AMX_CONTEXT_DOMAIN_V1, tag},
    sccp::escrow::sccp_taira_xor_asset_definition_id,
    sumeragi_finality::taira_history::TairaOriginV1,
};
use iroha_fs::PrivateDirectory;
use norito::codec::{Decode, decode_adaptive, verify_exact_payload};
use std::collections::BTreeMap;

// Both the genesis proof and its preimage belong to the operator's private
// archive. Neither is a source fixture or a release package input.
const CONTEXT_FILE: &str = "source-nexus-amx-context.bin";
const CONTEXT_BYTES: usize = 11_617;
const CONTEXT_SHA256: &str = "920ae00e40c01d264ab299b39afcb3838dbac1d6ba8caeaaaf777544013b2e7a";

pub(in super::super) struct Original {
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

fn authenticated(raw: &[u8], authority: &PublicKey, context: [u8; 32]) -> Checked<Original> {
    if raw.len() != CONTEXT_BYTES || hex::encode(hash(raw)) != CONTEXT_SHA256 {
        return Err(1314);
    }
    // The signed context authenticates the complete input, including opaque
    // fields. Only after both independent checks may we interpret any terms.
    if Hash::new(raw).as_ref() != &context {
        return Err(1314);
    }
    decode_terms(authority, context, raw)
}

fn decode_terms(authority: &PublicKey, context: [u8; 32], raw: &[u8]) -> Checked<Original> {
    let mut terms = Terms::read(raw)?;
    // Validator modes and committee size stay with their original owners.
    if terms.decode::<u8>(tag::STAKING_PUBLIC_VALIDATOR_MODE)? != 0
        || terms.decode::<u8>(tag::STAKING_RESTRICTED_VALIDATOR_MODE)? != 1
        || terms.decode::<u32>(tag::STAKING_MAX_VALIDATORS)? != 32
    {
        return Err(1315);
    }
    let seed = authority.to_string().into_bytes();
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

pub(in super::super) fn recover(
    inputs: &PrivateDirectory,
    origin: &TairaOriginV1,
) -> Checked<Original> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let context = origin
        .handshake()
        .map_err(|_| 1313u32)?
        .sumeragi_context
        .nexus_amx_context_hash;
    read_context(inputs, origin.authority(), context)
}

fn read_context(
    inputs: &PrivateDirectory,
    authority: &PublicKey,
    context: [u8; 32],
) -> Checked<Original> {
    let bytes = inputs
        .read(CONTEXT_FILE, CONTEXT_BYTES)
        .map_err(|_| 1314u32)?;
    authenticated(&bytes, authority, context)
}

#[cfg(test)]
pub(super) fn synthetic() -> Original {
    let authority = super::super::synthetic_authority();
    let raw = tests::staking_fields(&authority);
    let context = [0x83; 32];
    assert!(matches!(
        authenticated(&raw, &authority, context),
        Err(1314)
    ));
    decode_terms(&authority, context, &raw).unwrap()
}

#[cfg(test)]
mod tests {
    use super::super::super::{authenticated_origin, synthetic_authority};
    use super::*;
    use iroha_data_model::nexus::NexusAmxContextWriterV1;
    use iroha_fs::{OwnerDirectory, PublishMode};
    use iroha_primitives::numeric::Quantity;
    use std::num::NonZeroU32;

    // Exercise the exact monetary grammar without any unrelated archive fields.
    pub(super) fn staking_fields(authority: &PublicKey) -> Vec<u8> {
        let seed = authority.to_string().into_bytes();
        let retired =
            PredecessorDerivation::NonSigningKey(vec![seed]).retired_id(LOCALNET_GAS_CUSTODY);
        let owner = retired_literal(&retired, TAIRA_DISCRIMINANT).unwrap();
        let mut writer = NexusAmxContextWriterV1::new();
        writer.field(tag::STAKING_PUBLIC_VALIDATOR_MODE, &0u8);
        writer.field(tag::STAKING_RESTRICTED_VALIDATOR_MODE, &1u8);
        writer.field(original::STAKING_MIN_VALIDATOR_STAKE, &Quantity::from(1u64));
        writer.field(tag::STAKING_MAX_VALIDATORS, &32u32);
        writer.field(
            original::STAKING_MAX_STAKE_SHARES_PER_VALIDATOR,
            &NonZeroU32::new(256).unwrap(),
        );
        writer.field(
            original::STAKING_MAX_PENDING_UNBONDS_PER_SHARE,
            &NonZeroU32::new(8).unwrap(),
        );
        writer.field(
            original::STAKING_UNBONDING_DELAY_NS,
            &1_814_400_000_000_000u128,
        );
        writer.field(original::STAKING_MAX_SLASH_BPS, &10_000u16);
        writer.field(
            original::STAKING_STAKE_ASSET_ID,
            &sccp_taira_xor_asset_definition_id().to_string(),
        );
        writer.field(original::STAKING_STAKE_ESCROW_ACCOUNT_ID, &owner);
        writer.field(original::STAKING_SLASH_SINK_ACCOUNT_ID, &owner);
        writer.finish()
    }

    #[test]
    fn recovery_requires_the_exact_private_archive_file() {
        let authority = synthetic_authority();
        let temp = tempfile::tempdir().unwrap();
        let inputs = OwnerDirectory::open(temp.path())
            .unwrap()
            .create_private_child("inputs")
            .unwrap();
        assert!(matches!(
            read_context(&inputs, &authority, [0x83; 32]),
            Err(1314)
        ));
        inputs
            .write_atomic("other.bin", &[0; CONTEXT_BYTES], PublishMode::CreateNew)
            .unwrap();
        assert!(matches!(
            read_context(&inputs, &authority, [0x83; 32]),
            Err(1314)
        ));
        for size in [0, CONTEXT_BYTES - 1, CONTEXT_BYTES, CONTEXT_BYTES + 1] {
            inputs
                .write_atomic(CONTEXT_FILE, &vec![0; size], PublishMode::Replace)
                .unwrap();
            assert!(matches!(
                read_context(&inputs, &authority, [0x83; 32]),
                Err(1314)
            ));
        }
        #[cfg(unix)]
        {
            std::fs::remove_file(inputs.path().join(CONTEXT_FILE)).unwrap();
            std::os::unix::fs::symlink("other.bin", inputs.path().join(CONTEXT_FILE)).unwrap();
            assert!(matches!(
                read_context(&inputs, &authority, [0x83; 32]),
                Err(1314)
            ));
        }
    }

    fn reject_trailing_bytes(raw: &[u8]) {
        let mut fields = Terms::read(raw).unwrap();
        fields
            .0
            .insert(tag::STAKING_MAX_VALIDATORS, &[32, 0, 0, 0, 0]);
        assert!(fields.decode::<u32>(tag::STAKING_MAX_VALIDATORS).is_err());
    }

    #[test]
    fn original_terms_refuse_missing_duplicate_truncated_or_trailing_bytes() {
        let mut raw = staking_fields(&synthetic_authority());
        for n in [
            0,
            NEXUS_AMX_CONTEXT_DOMAIN_V1.len(),
            raw.len() / 2,
            raw.len() - 1,
        ] {
            assert!(Terms::read(&raw[..n]).is_err());
        }
        reject_trailing_bytes(&raw);
        raw.extend_from_within(NEXUS_AMX_CONTEXT_DOMAIN_V1.len()..);
        assert!(Terms::read(&raw).is_err());
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn original_context_binds_the_complete_tail_and_only_the_original_staking_profile() {
        let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let directory =
            std::env::var_os("TAIRA_MIGRATION_INPUT_DIR").expect("private archive directory");
        let inputs = PrivateDirectory::open(directory).unwrap();
        let origin = authenticated_origin(&inputs).unwrap();
        let actual = recover(&inputs, &origin).unwrap();
        let archive = inputs.read(CONTEXT_FILE, CONTEXT_BYTES).unwrap();
        assert_eq!(archive.len(), CONTEXT_BYTES);
        assert_eq!(hex::encode(hash(&archive)), CONTEXT_SHA256);
        assert_eq!(Hash::new(archive.as_slice()).as_ref(), &actual.context);
        assert_eq!(actual.policy.min_validator_stake, Quantity::from(1u64));
        assert_eq!(actual.policy.max_stake_shares_per_validator.get(), 256);
        assert_eq!(actual.policy.max_pending_unbonds_per_share.get(), 8);
        assert_eq!(actual.policy.max_slash_bps, 10_000);
        assert_eq!(actual.policy.unbonding_delay_ms, 1_814_400_000);
        let mut wrong_context = actual.context;
        wrong_context[0] ^= 1;
        assert!(matches!(
            authenticated(&archive, origin.authority(), wrong_context),
            Err(1314)
        ));
        assert!(matches!(
            authenticated(&archive, &synthetic_authority(), actual.context),
            Err(1316)
        ));
        for index in [0, 4815, 5033, 5208, 5346, archive.len() - 1] {
            let mut bad = archive.to_vec();
            bad[index] ^= 1;
            assert!(matches!(
                authenticated(&bad, origin.authority(), actual.context),
                Err(1314)
            ));
        }
        assert!(matches!(
            authenticated(&archive[1..], origin.authority(), actual.context),
            Err(1314)
        ));
        for n in [0, 30, 4717, 5436, archive.len() - 1] {
            assert!(Terms::read(&archive[..n]).is_err());
        }
        let mut duplicate = archive.to_vec();
        duplicate.extend_from_slice(&archive[4670..5437]);
        assert!(Terms::read(&duplicate).is_err());
        reject_trailing_bytes(&archive);
    }
}
