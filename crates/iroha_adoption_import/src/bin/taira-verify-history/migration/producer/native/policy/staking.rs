//! Restore the monetary fields committed in Taira's original Nexus/AMX
//! preimage. The genesis digest authenticates the layout and the whole tail.
//! No node configuration, suggested policy or external address is accepted.
use super::{ChainDiscriminantGuard, Checked, TAIRA_DISCRIMINANT};
use crate::migration::producer::hash;
use iroha_adoption_import::{PredecessorDerivation, retired_literal};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::{AccountId, protocol_domains::LOCALNET_GAS_CUSTODY},
    block::consensus::PublicLaneStakingPolicy,
    nexus::{
        NEXUS_AMX_CONTEXT_DOMAIN_V1, NexusAmxContextLayoutV1,
        decode_nexus_amx_context_any_layout_v1,
        tag::{self, pre_policy as old},
    },
    sccp::escrow::sccp_taira_xor_asset_definition_id,
    sumeragi_finality::{SumeragiFinalityProof, taira_history::TairaOriginV1},
};
use iroha_fs::PrivateDirectory;
use norito::codec::{Decode, decode_adaptive, verify_exact_payload};
use std::collections::BTreeMap;

const GENESIS: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/sumeragi/taira-adoption/1.norito"
));
// This one historical input belongs to the operator's private archive. It is
// never part of the source tree, a generated record set or a release package.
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

// The catalog decoder validates the order, count and field envelopes, but
// leaves monetary fields opaque. Consume precisely those original values.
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

fn genesis() -> Checked<(TairaOriginV1, [u8; 32])> {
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
    Ok((origin, context))
}

fn authenticated(raw: &[u8]) -> Checked<Original> {
    if raw.len() != CONTEXT_BYTES || hex::encode(hash(raw)) != CONTEXT_SHA256 {
        return Err(1314);
    }
    let (origin, context) = genesis()?;
    // The signed context authenticates the complete input, including opaque
    // fields. Only after both independent checks may we interpret any terms.
    if Hash::new(raw).as_ref() != &context
        || decode_nexus_amx_context_any_layout_v1(raw)
            .map_err(|_| 1314u32)?
            .0
            != NexusAmxContextLayoutV1::PrePolicy
    {
        return Err(1314);
    }
    decode_terms(&origin, context, raw)
}

fn decode_terms(origin: &TairaOriginV1, context: [u8; 32], raw: &[u8]) -> Checked<Original> {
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
    if terms.decode::<String>(old::STAKING_STAKE_ASSET_ID)? != asset.to_string()
        || terms.decode::<String>(old::STAKING_STAKE_ESCROW_ACCOUNT_ID)? != owner
        || terms.decode::<String>(old::STAKING_SLASH_SINK_ACCOUNT_ID)? != owner
    {
        return Err(1316);
    }
    let nanos = terms.decode::<u128>(old::STAKING_UNBONDING_DELAY_NS)?;
    if !nanos.is_multiple_of(1_000_000) {
        return Err(1317);
    }
    let policy = PublicLaneStakingPolicy {
        min_validator_stake: terms.decode(old::STAKING_MIN_VALIDATOR_STAKE)?,
        max_stake_shares_per_validator: terms
            .decode(old::STAKING_MAX_STAKE_SHARES_PER_VALIDATOR)?,
        max_pending_unbonds_per_share: terms.decode(old::STAKING_MAX_PENDING_UNBONDS_PER_SHARE)?,
        unbonding_delay_ms: u64::try_from(nanos / 1_000_000).map_err(|_| 1317u32)?,
        max_slash_bps: terms.decode(old::STAKING_MAX_SLASH_BPS)?,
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

pub(in super::super) fn recover(inputs: &PrivateDirectory) -> Checked<Original> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let bytes = inputs
        .read(CONTEXT_FILE, CONTEXT_BYTES)
        .map_err(|_| 1314u32)?;
    authenticated(&bytes)
}

#[cfg(test)]
pub(super) fn synthetic() -> Original {
    let (origin, context) = genesis().unwrap();
    let raw = tests::staking_fields(&origin);
    assert!(matches!(authenticated(&raw), Err(1314)));
    decode_terms(&origin, context, &raw).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::nexus::{
        LaneVisibility, NexusAmxContextError, NexusAmxContextWriterV1, decode_nexus_amx_context_v1,
    };
    use iroha_fs::{OwnerDirectory, PublishMode};
    use iroha_model_base::topology::{DataSpaceId, LaneId};
    use iroha_primitives::numeric::Quantity;
    use std::num::NonZeroU32;

    // Exercise the exact monetary grammar without any unrelated archive fields.
    pub(super) fn staking_fields(origin: &TairaOriginV1) -> Vec<u8> {
        let seed = origin.authority().to_string().into_bytes();
        let retired =
            PredecessorDerivation::NonSigningKey(vec![seed]).retired_id(LOCALNET_GAS_CUSTODY);
        let owner = retired_literal(&retired, TAIRA_DISCRIMINANT).unwrap();
        let mut writer = NexusAmxContextWriterV1::new();
        writer.field(tag::STAKING_PUBLIC_VALIDATOR_MODE, &0u8);
        writer.field(tag::STAKING_RESTRICTED_VALIDATOR_MODE, &1u8);
        writer.field(old::STAKING_MIN_VALIDATOR_STAKE, &Quantity::from(1u64));
        writer.field(tag::STAKING_MAX_VALIDATORS, &32u32);
        writer.field(
            old::STAKING_MAX_STAKE_SHARES_PER_VALIDATOR,
            &NonZeroU32::new(256).unwrap(),
        );
        writer.field(
            old::STAKING_MAX_PENDING_UNBONDS_PER_SHARE,
            &NonZeroU32::new(8).unwrap(),
        );
        writer.field(old::STAKING_UNBONDING_DELAY_NS, &1_814_400_000_000_000u128);
        writer.field(old::STAKING_MAX_SLASH_BPS, &10_000u16);
        writer.field(
            old::STAKING_STAKE_ASSET_ID,
            &sccp_taira_xor_asset_definition_id().to_string(),
        );
        writer.field(old::STAKING_STAKE_ESCROW_ACCOUNT_ID, &owner);
        writer.field(old::STAKING_SLASH_SINK_ACCOUNT_ID, &owner);
        writer.finish()
    }

    #[test]
    fn recovery_requires_the_exact_private_archive_file() {
        let temp = tempfile::tempdir().unwrap();
        let inputs = OwnerDirectory::open(temp.path())
            .unwrap()
            .create_private_child("inputs")
            .unwrap();
        assert!(matches!(recover(&inputs), Err(1314)));
        inputs
            .write_atomic("other.bin", &[0; CONTEXT_BYTES], PublishMode::CreateNew)
            .unwrap();
        assert!(matches!(recover(&inputs), Err(1314)));
        for size in [0, CONTEXT_BYTES - 1, CONTEXT_BYTES, CONTEXT_BYTES + 1] {
            inputs
                .write_atomic(CONTEXT_FILE, &vec![0; size], PublishMode::Replace)
                .unwrap();
            assert!(matches!(recover(&inputs), Err(1314)));
        }
        #[cfg(unix)]
        {
            std::fs::remove_file(inputs.path().join(CONTEXT_FILE)).unwrap();
            std::os::unix::fs::symlink("other.bin", inputs.path().join(CONTEXT_FILE)).unwrap();
            assert!(matches!(recover(&inputs), Err(1314)));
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
        let (origin, _) = genesis().unwrap();
        let mut raw = staking_fields(&origin);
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
    #[ignore = "requires the original preimage in the private TAIRA_MIGRATION_INPUT_DIR"]
    fn original_context_binds_the_complete_tail_and_only_the_original_staking_profile() {
        let directory =
            std::env::var_os("TAIRA_MIGRATION_INPUT_DIR").expect("private archive directory");
        let inputs = PrivateDirectory::open(directory).unwrap();
        let actual = recover(&inputs).unwrap();
        let archive = inputs.read(CONTEXT_FILE, CONTEXT_BYTES).unwrap();
        assert_eq!(archive.len(), CONTEXT_BYTES);
        assert_eq!(hex::encode(hash(&archive)), CONTEXT_SHA256);
        assert_eq!(Hash::new(archive.as_slice()).as_ref(), &actual.context);
        assert_eq!(
            hex::encode(actual.context),
            "0ece466e5e51a311ad24b95c28be07b7f6a448dc9a3294600cdfe46d6add0103"
        );
        let (layout, catalog) = decode_nexus_amx_context_any_layout_v1(&archive).unwrap();
        assert_eq!(layout, NexusAmxContextLayoutV1::PrePolicy);
        let original = catalog.lane(LaneId::new(5)).unwrap();
        assert_eq!(original.id(), LaneId::new(5));
        assert!(!original.alias().is_empty());
        assert_ne!(original.dataspace_id(), DataSpaceId::UNIVERSAL);
        assert_eq!(original.visibility(), LaneVisibility::Public);
        assert_eq!(
            (catalog.default_lane(), catalog.default_dataspace()),
            (LaneId::new(0), DataSpaceId::UNIVERSAL)
        );
        assert_eq!(catalog.rules().len(), 6);
        for rule in catalog.rules() {
            let lane = catalog.lane(rule.lane()).unwrap();
            assert_ne!(lane.id(), original.id());
            assert_eq!(rule.dataspace(), Some(lane.dataspace_id()));
        }
        assert!(matches!(
            decode_nexus_amx_context_v1(&archive),
            Err(NexusAmxContextError::UnexpectedTag {
                expected: tag::STAKING_MAX_VALIDATORS,
                ..
            })
        ));
        assert_eq!(actual.policy.min_validator_stake, Quantity::from(1u64));
        assert_eq!(actual.policy.max_stake_shares_per_validator.get(), 256);
        assert_eq!(actual.policy.max_pending_unbonds_per_share.get(), 8);
        assert_eq!(actual.policy.max_slash_bps, 10_000);
        assert_eq!(actual.policy.unbonding_delay_ms, 1_814_400_000);
        for index in [0, 4815, 5033, 5208, 5346, archive.len() - 1] {
            let mut bad = archive.to_vec();
            bad[index] ^= 1;
            assert!(matches!(authenticated(&bad), Err(1314)));
        }
        assert!(matches!(authenticated(&archive[1..]), Err(1314)));
        for n in [0, 30, 4717, 5436, archive.len() - 1] {
            assert!(Terms::read(&archive[..n]).is_err());
        }
        let mut duplicate = archive.to_vec();
        duplicate.extend_from_slice(&archive[4670..5437]);
        assert!(Terms::read(&duplicate).is_err());
        reject_trailing_bytes(&archive);
    }
}
