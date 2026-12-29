//! Prepare and compare the current-format portion of the NPoS state that can be
//! reconstructed from certified history and independently authenticated original
//! self-stakes. These records are neither a validator registry nor an authority
//! to start consensus. Custody links specify liabilities, not evidence of funds.
//! Registration, escrow, session transcripts and readiness require their own
//! authenticated source rows.

pub mod native;

use super::{TairaNposProjectionV1, TransitionConsensus, TransitionError};
use crate::genesis_stakes::{
    BondedPrincipalV1, GenesisSelfStakeV1, reconcile_genesis_stakes, stage_genesis_stakes,
};
use iroha_crypto::PublicKey;
use iroha_data_model::{
    account::AccountId,
    asset::{AssetBalancePolicy, AssetBalanceScope, AssetDefinitionId, AssetId},
    governance::types::BeaconSessionId,
    nexus::{
        DelegationContract, PublicLaneStakeShare, PublicLaneValidatorRecord,
        PublicLaneValidatorStatus,
    },
};
use iroha_primitives::numeric::{NumericSpec, Quantity, XorQuantity};
use std::collections::BTreeMap;

/// Exact link from a scheduled global voting seat to its liable principal.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaSeatCustodyV1")]
pub struct SeatCustodyV1 {
    /// Zero-based index in the already authorized H + 1 committee.
    pub seat: u32,
    /// Original voting public key.
    pub peer: PublicKey,
    /// Current controller of the original lane-zero self-stake.
    pub owner: AccountId,
    /// Index in the complete ordered stake table, including non-voting lanes.
    pub share_index: u32,
    /// Exact bonded principal, counted once in the stake table.
    pub principal: Quantity,
    /// Inclusive liability for active and pending elections.
    pub live_through: u64,
    /// Maximum inclusive liability across all retained elections.
    pub historical_through: u64,
}

/// Deterministic preparation image for the selected source cut. Decoding an
/// asserted image conveys no trust. Use [Self::reconstruct] for independent
/// readback against the original evidence.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaTransitionRecordsV1")]
pub struct TransitionRecordsV1 {
    /// Source tip, schedule, pulses, certified elections and obligations.
    pub consensus: TairaNposProjectionV1,
    /// Derived logical session and height lookup used by the native World.
    pub pulse_slots: BTreeMap<(BeaconSessionId, u64), [u8; 32]>,
    /// Every original self-stake in current lane and controller order.
    pub stakes: Vec<BondedPrincipalV1>,
    /// Lane-zero principal obligations in the actual H + 1 committee order.
    pub custody: Vec<SeatCustodyV1>,
}

impl TransitionRecordsV1 {
    /// Prepare target rows from a verified archive and the unchanged genesis
    /// registrations authenticated separately at the same source cut.
    ///
    /// # Errors
    /// Refuses missing, extra or ambiguous voting identities, invalid holdings,
    /// changed seat obligations and inconsistent pulse slots.
    pub fn prepare(
        verified: &TransitionConsensus,
        source: &[GenesisSelfStakeV1],
    ) -> Result<Self, TransitionError> {
        let consensus = TairaNposProjectionV1 {
            tip: verified.history.tip(),
            schedule: verified.schedule().clone(),
            pulses: verified.pulses().clone(),
            preparations: verified.preparations().clone(),
            obligations: verified.obligations()?,
        };
        Self::from_projection(consensus, source)
    }

    // Internal derivation only. The original archive walk supplies provenance.
    fn from_projection(
        consensus: TairaNposProjectionV1,
        source: &[GenesisSelfStakeV1],
    ) -> Result<Self, TransitionError> {
        let tip = consensus.tip;
        let next = consensus
            .schedule
            .ready(tip.0.checked_add(1).ok_or(TransitionError::Schedule)?)
            .map_err(|_| TransitionError::Schedule)?;
        let obligations = &consensus.obligations;
        let stakes = stage_genesis_stakes(source, obligations)?;
        let reject = TransitionError::Election;
        let mut unassigned = BTreeMap::new();
        for (index, row) in stakes.iter().enumerate() {
            if row.share.lane_id.as_u32() == 0
                && unassigned.insert(&row.peer, (index, &row.share)).is_some()
            {
                return Err(reject);
            }
        }
        let mut custody = Vec::with_capacity(next.epoch.committee.len());
        for (seat, member) in next.epoch.committee.iter().enumerate() {
            let peer = member.validator.public_key();
            let (index, share) = unassigned.remove(peer).ok_or(reject)?;
            let live_through = *obligations.live.get(peer).ok_or(reject)?;
            let historical_through = *obligations.historical.get(peer).ok_or(reject)?;
            if live_through < next.epoch.authorization.last_height
                || live_through < next.height
                || historical_through < live_through
            {
                return Err(reject);
            }
            custody.push(SeatCustodyV1 {
                seat: u32::try_from(seat).map_err(|_| reject)?,
                peer: peer.clone(),
                owner: share.validator.clone(),
                share_index: u32::try_from(index).map_err(|_| reject)?,
                principal: share.bonded.clone(),
                live_through,
                historical_through,
            });
        }
        if !unassigned.is_empty()
            || custody.len() != obligations.live.len()
            || custody.len() != obligations.historical.len()
        {
            return Err(reject);
        }

        let network = &next.epoch.network_id;
        let session = BeaconSessionId::for_network_checked_v1(network)
            .map_err(|_| TransitionError::Beacon)?;
        let mut pulse_slots = BTreeMap::new();
        for (id, pulse) in &consensus.pulses {
            if pulse.pulse_id != *id
                || &pulse.network_id != network
                || pulse.height == 0
                || pulse.height > tip.0
                || pulse_slots.insert((session, pulse.height), *id).is_some()
            {
                return Err(TransitionError::Beacon);
            }
        }

        Ok(Self {
            consensus,
            pulse_slots,
            stakes,
            custody,
        })
    }

    /// Return the canonical Norito bytes of these records.
    ///
    /// # Errors
    /// Refuses an unencodable image.
    pub fn to_bytes(&self) -> Result<Vec<u8>, TransitionError> {
        norito::encode_canonical(self).map_err(|_| TransitionError::Schedule)
    }

    fn read_target(&self, bytes: &[u8]) -> Result<Self, TransitionError> {
        // Bound decoding by the size of independently derived records. Never
        // size an allocation budget from an attacker-controlled length field.
        if self.to_bytes()?.as_slice() != bytes {
            return Err(TransitionError::Election);
        }
        let read: Self = norito::decode_canonical_with_limits(
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(|_| TransitionError::Schedule)?;
        if &read != self {
            return Err(TransitionError::Election);
        }
        Ok(read)
    }

    /// Verify an independently read target image against a prepared image.
    /// This compares images only. It cannot authenticate the source of either.
    ///
    /// # Errors
    /// Refuses differences in any row, ordering, wire encoding or framing.
    pub fn verify_readback(&self, bytes: &[u8]) -> Result<(), TransitionError> {
        self.read_target(bytes).map(|_| ())
    }

    /// Rebuild the expected image from the certified archive and independently
    /// authenticated stakes, then return only the checked target records.
    ///
    /// # Errors
    /// Refuses any unpreparable source or mismatch in the target image.
    pub fn reconstruct(
        verified: &TransitionConsensus,
        source: &[GenesisSelfStakeV1],
        bytes: &[u8],
    ) -> Result<Self, TransitionError> {
        let expected = Self::prepare(verified, source)?;
        let target = expected.read_target(bytes)?;
        reconcile_genesis_stakes(source, &expected.consensus.obligations, &target.stakes)?;
        Ok(target)
    }
}

/// Independently authenticated source rows *after* account rekeying. All
/// balances refer to the original exact global buckets, including any funds
/// in excess of the staking liability. The holdings map is restricted to the
/// escrow keys in this inventory. The complete currency inventory and any
/// additional non-staking encumbrances require separate reconciliation.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaStakeBindingsV1")]
pub struct StakeBindingsV1 {
    /// Independently authenticated height, Sumeragi core hash and execution result.
    pub tip: (u64, [u8; 32], [u8; 32]),
    /// Original network currency identity from the committed NPoS parameters.
    pub xor_definition: AssetDefinitionId,
    /// Authenticated currency precision.
    pub xor_spec: NumericSpec,
    /// Authenticated currency balance partitioning.
    pub xor_policy: AssetBalancePolicy,
    /// Full registrations including original metadata and tenure bounds.
    pub validators: BTreeMap<(u32, AccountId), PublicLaneValidatorRecord>,
    /// Exact predecessor asset binding and positive liability per registration.
    pub custody: BTreeMap<(u32, AccountId), (AssetId, Quantity)>,
    /// Independently inventoried predecessor stake reserves by pinned asset.
    pub reserves: BTreeMap<AssetId, Quantity>,
    /// Full balances of the concrete assets backing these reserves.
    pub holdings: BTreeMap<AssetId, Quantity>,
}

/// Target staking tables for unchanged, active genesis registrations only.
/// The lane in a storage key is the raw u32 of the typed lane in the row.
/// Includes the exact escrow balances for comparison with the currency
/// producer. They are references into its assets table, never new credits.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaStakeStoreV1")]
pub struct StakeStoreV1 {
    /// Original height, Sumeragi core hash and execution result for these rows.
    pub tip: (u64, [u8; 32], [u8; 32]),
    /// Original registration rows with the remapped controllers.
    pub validators: BTreeMap<(u32, AccountId), PublicLaneValidatorRecord>,
    /// Current stake lots, keyed by lane, validator and staker.
    pub shares: BTreeMap<(u32, AccountId, AccountId), PublicLaneStakeShare>,
    /// Per-registration custody from the explicitly supplied asset bindings.
    pub custody: BTreeMap<(u32, AccountId), (AssetId, Quantity)>,
    /// Exact checked sum of held principal per escrow asset.
    pub reserves: BTreeMap<AssetId, Quantity>,
    /// Complete independently checked balances at the escrow keys.
    pub holdings: BTreeMap<AssetId, Quantity>,
}

impl StakeStoreV1 {
    /// Join all unchanged self-stakes to explicit registrations and custody
    /// from the same cut. The caller authenticates the binding source, including
    /// the network currency, original registration metadata and all key maps.
    ///
    /// # Errors
    /// Refuses incomplete bindings, non-active or altered tenures, partial
    /// delegation terms, wrong currency or scope, changed liabilities,
    /// insufficient principal backing, and all orphan entries.
    pub fn prepare(
        verified: &TransitionConsensus,
        source: &[GenesisSelfStakeV1],
        bindings: &StakeBindingsV1,
    ) -> Result<Self, TransitionError> {
        let records = TransitionRecordsV1::prepare(verified, source)?;
        Self::from_records(records, bindings)
    }

    fn from_records(
        records: TransitionRecordsV1,
        bindings: &StakeBindingsV1,
    ) -> Result<Self, TransitionError> {
        let reject = TransitionError::Election;
        if bindings.tip != records.consensus.tip
            || bindings.xor_spec.scale() != Some(9)
            || bindings.xor_policy != AssetBalancePolicy::Global
            || bindings.validators.len() != records.stakes.len()
            || bindings.custody.len() != records.stakes.len()
        {
            return Err(reject);
        }
        let mut shares = BTreeMap::new();
        let mut custody = BTreeMap::new();
        let mut reserves = BTreeMap::<AssetId, Quantity>::new();
        for row in records.stakes {
            let share = row.share;
            let key = (share.lane_id.as_u32(), share.validator.clone());
            let registration = bindings.validators.get(&key).ok_or(reject)?;
            let staker = &share.staker;
            if registration.lane_id != share.lane_id
                || registration.validator != share.validator
                || &registration.stake_account != staker
                || registration.peer_id.public_key() != &row.peer
                || registration.self_stake != share.bonded
                || registration.total_stake != share.bonded
                || registration.activation_height != 1
                || registration.status != PublicLaneValidatorStatus::Active
                || registration.election_exit_height.is_some()
                || registration.deactivation_height.is_some()
            {
                return Err(reject);
            }
            DelegationContract::read(&registration.metadata).map_err(|_| reject)?;
            let (asset, held) = bindings.custody.get(&key).ok_or(reject)?;
            if asset.definition() != &bindings.xor_definition
                || asset.scope() != &AssetBalanceScope::Global
                || held != &share.bonded
            {
                return Err(reject);
            }
            XorQuantity::try_from_quantity(held.clone()).map_err(|_| reject)?;
            let reserved = reserves.entry(asset.clone()).or_insert_with(Quantity::zero);
            *reserved = reserved.checked_add(&share.bonded).map_err(|_| reject)?;
            let stake_key = (key.0, key.1.clone(), share.staker.clone());
            if custody
                .insert(key, (asset.clone(), share.bonded.clone()))
                .is_some()
                || shares.insert(stake_key, share).is_some()
            {
                return Err(reject);
            }
        }
        if reserves != bindings.reserves || reserves.len() != bindings.holdings.len() {
            return Err(reject);
        }
        for (asset, reserved) in &reserves {
            let balance = bindings.holdings.get(asset).ok_or(reject)?;
            XorQuantity::try_from_quantity(balance.clone()).map_err(|_| reject)?;
            if balance < reserved {
                return Err(reject);
            }
        }
        Ok(Self {
            tip: records.consensus.tip,
            validators: bindings.validators.clone(),
            shares,
            custody,
            reserves,
            holdings: bindings.holdings.clone(),
        })
    }

    /// Encode all target rows in canonical key order.
    ///
    /// # Errors
    /// Refuses an unencodable image.
    pub fn to_bytes(&self) -> Result<Vec<u8>, TransitionError> {
        norito::encode_canonical(self).map_err(|_| TransitionError::Schedule)
    }

    /// Recompute the staking store from independent evidence and read back
    /// the exact target rows, including original metadata and excess balances.
    ///
    /// # Errors
    /// Refuses any invalid source or changed, missing or extra target row.
    pub fn reconstruct(
        verified: &TransitionConsensus,
        source: &[GenesisSelfStakeV1],
        bindings: &StakeBindingsV1,
        bytes: &[u8],
    ) -> Result<Self, TransitionError> {
        let expected = Self::prepare(verified, source, bindings)?;
        if expected.to_bytes()?.as_slice() != bytes {
            return Err(TransitionError::Election);
        }
        let read: Self = norito::decode_canonical_with_limits(
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(|_| TransitionError::Schedule)?;
        if read != expected {
            return Err(TransitionError::Election);
        }
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Progress;
    use super::*;
    use crate::tests::{bytes, list, vectors};
    use iroha_data_model::sumeragi_finality::{
        SumeragiFinalityProof, taira_history::TairaOriginV1,
    };

    fn parse(raw: &[u8]) -> SumeragiFinalityProof {
        norito::decode_canonical_with_limits(raw, norito::canonical_decode_limits(raw.len()))
            .unwrap()
    }

    pub(super) fn inputs() -> (TransitionConsensus, Vec<GenesisSelfStakeV1>) {
        let first = parse(crate::archive_fixture::proof(1));
        let second = parse(crate::archive_fixture::proof(2));
        let origin = TairaOriginV1::authenticate(&first).unwrap();
        let mut progress = Progress::begin(&origin).unwrap();
        let mut history = origin.into_history();
        let anchor = history.advance_with_source_anchor(&second).unwrap();
        progress.advance(&anchor).unwrap();
        let verified = progress.finish(history, &anchor).unwrap();

        // Public account-format test vectors exercise rekeying, while the
        // actual committee comes from the two original signed proof fixtures.
        let data = vectors();
        let mut stakes = Vec::new();
        let committee = &verified.next().unwrap().epoch.committee;
        for (record, member) in list(&data, "positive").iter().zip(committee) {
            for lane in [0, 2] {
                stakes.push(GenesisSelfStakeV1 {
                    lane,
                    retired: bytes(record, "retired_id_hex"),
                    peer: member.validator.public_key().clone(),
                    principal: Quantity::one(),
                });
            }
        }
        (verified, stakes)
    }

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn deterministic_records_preserve_original_seats_and_every_lane() {
        let (cut, mut source) = inputs();
        let target = TransitionRecordsV1::prepare(&cut, &source).unwrap();
        let bytes = target.to_bytes().unwrap();
        source.reverse();
        assert_eq!(
            TransitionRecordsV1::reconstruct(&cut, &source, &bytes).unwrap(),
            target
        );
        target.verify_readback(&bytes).unwrap();
        assert_eq!(
            norito::encode_canonical(&target.consensus).unwrap(),
            cut.projection_bytes().unwrap()
        );
        assert_eq!(target.pulse_slots.len(), cut.pulses().len());
        assert_eq!(target.stakes.len(), 8);
        assert_eq!(target.custody.len(), 4);
        let next = cut.next().unwrap();
        for (index, link) in target.custody.iter().enumerate() {
            assert_eq!(link.seat as usize, index);
            assert_eq!(
                &link.peer,
                next.epoch.committee[index].validator.public_key()
            );
            let stake = &target.stakes[link.share_index as usize];
            assert_eq!(stake.peer, link.peer);
            assert_eq!(stake.share.lane_id.as_u32(), 0);
            assert_eq!(stake.share.staker, link.owner);
            assert_eq!(stake.share.lots.get(&1), Some(&link.principal));
            assert_eq!(link.live_through, next.epoch.authorization.last_height);
            assert_eq!(link.historical_through, link.live_through);
        }
    }

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn independently_checked_target_rejects_validly_encoded_substitutions() {
        let (cut, source) = inputs();
        let target = TransitionRecordsV1::prepare(&cut, &source).unwrap();
        let refuse = |mutate: fn(&mut TransitionRecordsV1)| {
            let mut changed = target.clone();
            mutate(&mut changed);
            let bytes = changed.to_bytes().unwrap();
            assert!(TransitionRecordsV1::reconstruct(&cut, &source, &bytes).is_err());
        };
        refuse(|r| r.consensus.tip.2[0] ^= 1);
        refuse(|r| r.consensus.obligations.live.clear());
        refuse(|r| r.custody.swap(0, 1));
        refuse(|r| r.custody.truncate(3));
        refuse(|r| r.custody[0].live_through -= 1);
        refuse(|r| r.custody[0].historical_through += 1);
        refuse(|r| r.custody[0].share_index = r.custody[1].share_index);
        refuse(|r| r.stakes[0].share.lots.clear());
        refuse(|r| r.stakes[7].share.staker = r.stakes[6].share.staker.clone());
        refuse(|r| r.stakes.truncate(7));
        let mut bytes = target.to_bytes().unwrap();
        assert!(target.verify_readback(&bytes[1..]).is_err());
        bytes.push(0);
        assert!(target.verify_readback(&bytes).is_err());
    }

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn reassigned_controllers_require_original_source_comparison() {
        let (cut, source) = inputs();
        let target = TransitionRecordsV1::prepare(&cut, &source).unwrap();
        let bytes = target.to_bytes().unwrap();
        let mut changed = source.clone();
        changed[0].retired = source[2].retired.clone();
        changed[2].retired = source[0].retired.clone();
        assert!(TransitionRecordsV1::reconstruct(&cut, &changed, &bytes).is_err());
        assert!(TransitionRecordsV1::prepare(&cut, &source[..7]).is_err());
        changed[0].peer = changed[2].peer.clone();
        assert!(TransitionRecordsV1::prepare(&cut, &changed).is_err());
    }

    // Join public test controllers to the exact signed genesis committee. The
    // shared escrow tests aggregate custody independently from the holder's
    // excess balance without assuming a distinct escrow account per seat.
    pub(super) fn bindings(
        cut: &TransitionConsensus,
        source: &[GenesisSelfStakeV1],
    ) -> StakeBindingsV1 {
        let mut uuid = [0; 16];
        uuid[6] = 0x40;
        uuid[8] = 0x80;
        uuid[15] = 1;
        let xor_definition = AssetDefinitionId::from_uuid_bytes(uuid).unwrap();
        let mut validators = BTreeMap::new();
        let mut custody = BTreeMap::new();
        let records = TransitionRecordsV1::prepare(cut, source).unwrap();
        let escrow = AssetId::new(xor_definition.clone(), records.custody[0].owner.clone());
        for row in records.stakes {
            let share = row.share;
            let key = (share.lane_id.as_u32(), share.validator.clone());
            let member = cut
                .next()
                .unwrap()
                .epoch
                .committee
                .iter()
                .find(|member| member.validator.public_key() == &row.peer)
                .unwrap();
            validators.insert(
                key.clone(),
                PublicLaneValidatorRecord {
                    lane_id: share.lane_id,
                    validator: share.validator,
                    stake_account: share.staker,
                    peer_id: member.validator.clone(),
                    metadata: share.metadata,
                    status: PublicLaneValidatorStatus::Active,
                    activation_height: 1,
                    election_exit_height: None,
                    deactivation_height: None,
                    total_stake: share.bonded.clone(),
                    self_stake: share.bonded.clone(),
                },
            );
            custody.insert(key, (escrow.clone(), share.bonded));
        }
        StakeBindingsV1 {
            tip: cut.history.tip(),
            xor_definition,
            xor_spec: NumericSpec::fractional(9),
            xor_policy: AssetBalancePolicy::Global,
            validators,
            custody,
            reserves: BTreeMap::from([(escrow.clone(), Quantity::from(8u64))]),
            holdings: BTreeMap::from([(escrow, Quantity::from(9u64))]),
        }
    }

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn pinned_stake_tables_preserve_aggregate_custody_and_excess_balance() {
        let (cut, source) = inputs();
        let rows = bindings(&cut, &source);
        let target = StakeStoreV1::prepare(&cut, &source, &rows).unwrap();
        assert_eq!(target.validators.len(), 8);
        assert_eq!(target.shares.len(), 8);
        assert_eq!(target.custody, rows.custody);
        assert_eq!(target.reserves, rows.reserves);
        assert_eq!(target.holdings, rows.holdings);
        let bytes = target.to_bytes().unwrap();
        assert_eq!(
            StakeStoreV1::reconstruct(&cut, &source, &rows, &bytes).unwrap(),
            target
        );
        let refuse = |mutate: fn(&mut StakeStoreV1)| {
            let mut changed = target.clone();
            mutate(&mut changed);
            let bytes = changed.to_bytes().unwrap();
            assert!(StakeStoreV1::reconstruct(&cut, &source, &rows, &bytes).is_err());
        };
        refuse(|r| {
            r.shares.pop_last();
        });
        refuse(|r| {
            r.validators.pop_first();
        });
        refuse(|r| {
            r.custody.clear();
        });
        refuse(|r| {
            r.reserves.clear();
        });
        refuse(|r| *r.holdings.values_mut().next().unwrap() = Quantity::from(8u64));
    }

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn active_original_tenure_and_explicit_escrow_are_mandatory() {
        let (cut, source) = inputs();
        let rows = bindings(&cut, &source);
        let refuse = |mutate: fn(&mut StakeBindingsV1)| {
            let mut changed = rows.clone();
            mutate(&mut changed);
            assert!(StakeStoreV1::prepare(&cut, &source, &changed).is_err());
        };
        refuse(|r| r.tip.1[0] ^= 1);
        refuse(|r| r.xor_policy = AssetBalancePolicy::DataspaceRestricted);
        refuse(|r| r.xor_spec = NumericSpec::fractional(8));
        refuse(|r| {
            let mut other = r.xor_definition.aid_bytes();
            other[15] ^= 1;
            r.xor_definition = AssetDefinitionId::from_uuid_bytes(other).unwrap();
        });
        refuse(|r| r.validators.values_mut().next().unwrap().activation_height = 2);
        refuse(|r| {
            r.validators
                .values_mut()
                .next()
                .unwrap()
                .election_exit_height = Some(3)
        });
        refuse(|r| {
            r.validators
                .values_mut()
                .next()
                .unwrap()
                .deactivation_height = Some(4)
        });
        refuse(|r| {
            r.validators.values_mut().next().unwrap().status = PublicLaneValidatorStatus::Exited
        });
        refuse(|r| r.validators.values_mut().next().unwrap().total_stake = Quantity::from(2u64));
        refuse(|r| {
            let other = r.validators.values().nth(1).unwrap().peer_id.clone();
            r.validators.values_mut().next().unwrap().peer_id = other;
        });
        refuse(|r| r.custody.values_mut().next().unwrap().1 = Quantity::from(2u64));
        refuse(|r| {
            r.custody.pop_first();
        });
        refuse(|r| *r.reserves.values_mut().next().unwrap() = Quantity::from(7u64));
        refuse(|r| *r.holdings.values_mut().next().unwrap() = Quantity::from(7u64));
        refuse(|r| r.holdings.clear());
    }
}
