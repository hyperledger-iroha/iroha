//! Convert the authenticated NPoS preparation into the exact native World keys.
//!
//! The schedule is the canonical DTO admitted by Core into its execution pool.
//! This importer neither owns the running schedule nor certifies a transaction.
//! Full election progress, key sessions, active DKG and the beacon cursor must
//! be taken from the authenticated source and checked by Core separately.

use super::{
    AccountId, AssetId, BTreeMap, BeaconSessionId, GenesisSelfStakeV1, PublicLaneStakeShare,
    PublicLaneValidatorRecord, Quantity, StakeBindingsV1, StakeStoreV1, TairaNposProjectionV1,
    TransitionError, TransitionRecordsV1,
};
use iroha_data_model::{
    consensus::FinalizedGlobalThresholdBeaconPulseV1,
    nexus::ValidatorCommitteeTransitionV1,
    parameter::system::ConsensusMode,
    sumeragi_finality::{ConsensusSchedule, pq::TAIRA_NETWORK_ID_V1, validate_beacon_pulse_shape},
};
use iroha_model_base::topology::LaneId;

/// Current keyed staking and beacon rows at the source tip, before executing
/// its first successor. This is a subset of World and confers no startup authority.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::NativeNposRowsV1")]
pub struct NativeNposRowsV1 {
    /// Original three-slot window with the authenticated ready and pending slots.
    pub consensus_schedule: ConsensusSchedule,
    /// Complete pulse history at the source tip.
    pub global_beacon_pulses: BTreeMap<[u8; 32], FinalizedGlobalThresholdBeaconPulseV1>,
    /// Expected derived index for comparison after Core rebuilds it.
    pub global_beacon_pulse_slots: BTreeMap<(BeaconSessionId, u64), [u8; 32]>,
    /// Registration metadata and the original activation height for each lane.
    pub public_lane_validators: BTreeMap<(LaneId, AccountId), PublicLaneValidatorRecord>,
    /// Liability lots keyed by lane, validator and staker.
    pub public_lane_stake_shares: BTreeMap<(LaneId, AccountId, AccountId), PublicLaneStakeShare>,
    /// Exact escrow destination and held amount per registration.
    pub public_lane_stake_custody: BTreeMap<(LaneId, AccountId), (AssetId, Quantity)>,
    /// Summed liabilities at each real escrow destination.
    pub public_lane_stake_reserves: BTreeMap<AssetId, Quantity>,
    /// Full balance already in the asset table. Do not credit this amount again.
    pub escrow_holdings: BTreeMap<AssetId, Quantity>,
}

// Check the public envelope again after the offline generation crossed a
// process boundary. Only the original proof walk authenticates its contents.
fn validate_projection(source: &TairaNposProjectionV1) -> Result<(), TransitionError> {
    let schedule = &source.schedule;
    let height = source.tip.0;
    if schedule.tip() != Some(height) || !schedule.is_well_formed() {
        return Err(TransitionError::Schedule);
    }
    let next = schedule
        .ready(height.checked_add(1).ok_or(TransitionError::Schedule)?)
        .map_err(|_| TransitionError::Schedule)?;
    if next.epoch.network_id.as_bytes() != &TAIRA_NETWORK_ID_V1
        || next.epoch.mode != ConsensusMode::Npos
    {
        return Err(TransitionError::Schedule);
    }
    for pulse in source.pulses.values() {
        validate_beacon_pulse_shape(pulse).map_err(|_| TransitionError::Beacon)?;
    }
    let mut live = BTreeMap::new();
    super::super::include(
        &mut live,
        &next.epoch.committee,
        next.epoch.authorization.last_height,
    );
    for (epoch, row) in &source.preparations {
        let frozen = &row.preparation;
        if *epoch != frozen.target_epoch
            || frozen.network_id != next.epoch.network_id
            || frozen.selection_height > height
        {
            return Err(TransitionError::Election);
        }
        if let Some(outcome) = &row.outcome {
            outcome.validate().map_err(|_| TransitionError::Election)?;
            if outcome.epoch != *epoch
                || outcome.network_id != frozen.network_id
                || outcome.first_height != frozen.first_height
                || outcome.last_height != frozen.last_height
                || outcome.first_height > next.height
                || outcome.previous_authorization_id != frozen.preparing_authorization_id
                || outcome.transition_id
                    != frozen
                        .transition_id()
                        .map_err(|_| TransitionError::Election)?
            {
                return Err(TransitionError::Election);
            }
        } else {
            next.epoch
                .validate_preparation(frozen)
                .map_err(|_| TransitionError::Election)?;
            super::super::include(&mut live, &frozen.committee, frozen.last_height);
        }
    }
    if live != source.obligations.live {
        return Err(TransitionError::Election);
    }
    Ok(())
}

/// Match full, independently retained progress rows to every certified preparation
/// and disposition. This also runs the native structural readiness checks. The
/// input source must authenticate the credentials and threshold proofs.
///
/// # Errors
/// Rejects malformed, missing, additional or reassigned election records.
pub fn verify_transitions(
    records: &TransitionRecordsV1,
    transitions: &BTreeMap<u64, ValidatorCommitteeTransitionV1>,
) -> Result<(), TransitionError> {
    let expected = &records.consensus.preparations;
    if transitions.len() != expected.len() {
        return Err(TransitionError::Election);
    }
    for (epoch, actual) in transitions {
        let row = expected.get(epoch).ok_or(TransitionError::Election)?;
        if *epoch != actual.preparation.target_epoch
            || actual.preparation != row.preparation
            || actual.outcome != row.outcome
        {
            return Err(TransitionError::Election);
        }
        actual.validate().map_err(|_| TransitionError::Election)?;
    }
    Ok(())
}

impl NativeNposRowsV1 {
    /// Re-derive the custody links, shares, pulse slots and aggregate reserves
    /// from the supplied source records before converting to native typed keys.
    /// Callers must pin the inputs to the same verified archive and snapshot.
    ///
    /// # Errors
    /// Rejects mixed cuts, invalid schedules, missing or altered obligations,
    /// malformed pulse rows, changed tenure or insufficient escrow backing.
    pub fn prepare(
        records: &TransitionRecordsV1,
        store: &StakeStoreV1,
        principals: &[GenesisSelfStakeV1],
        bindings: &StakeBindingsV1,
    ) -> Result<Self, TransitionError> {
        validate_projection(&records.consensus)?;
        let expected = TransitionRecordsV1::from_projection(records.consensus.clone(), principals)?;
        if expected.to_bytes()? != records.to_bytes()? {
            return Err(TransitionError::Election);
        }
        let stake = StakeStoreV1::from_records(expected, bindings)?;
        if stake.to_bytes()? != store.to_bytes()? {
            return Err(TransitionError::Election);
        }
        // LaneId::new is injective over u32. Retain both account coordinates
        // and every exact AssetId, including shared escrow on multiple lanes.
        Ok(Self {
            consensus_schedule: records.consensus.schedule.clone(),
            global_beacon_pulses: records.consensus.pulses.clone(),
            global_beacon_pulse_slots: records.pulse_slots.clone(),
            public_lane_validators: stake
                .validators
                .into_iter()
                .map(|((lane, owner), row)| ((LaneId::new(lane), owner), row))
                .collect(),
            public_lane_stake_shares: stake
                .shares
                .into_iter()
                .map(|((lane, owner, staker), row)| ((LaneId::new(lane), owner, staker), row))
                .collect(),
            public_lane_stake_custody: stake
                .custody
                .into_iter()
                .map(|((lane, owner), row)| ((LaneId::new(lane), owner), row))
                .collect(),
            public_lane_stake_reserves: stake.reserves,
            escrow_holdings: stake.holdings,
        })
    }

    /// Encode the current typed rows in canonical key order.
    ///
    /// # Errors
    /// Refuses unencodable fields.
    pub fn to_bytes(&self) -> Result<Vec<u8>, TransitionError> {
        norito::encode_canonical(self).map_err(|_| TransitionError::Schedule)
    }

    /// Compare independently exported native rows to the prepared image. Check
    /// every encoded byte, including quantities, before bounded typed decoding.
    ///
    /// # Errors
    /// Refuses any mismatched field, encoding, order or length.
    pub fn verify_readback(&self, bytes: &[u8]) -> Result<(), TransitionError> {
        if self.to_bytes()?.as_slice() != bytes {
            return Err(TransitionError::Election);
        }
        let actual: Self = norito::decode_canonical_with_limits(
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(|_| TransitionError::Schedule)?;
        if self != &actual {
            return Err(TransitionError::Election);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{bindings, inputs};
    use super::*;
    use crate::transition_consensus::CertifiedPreparation;
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{
        nexus::{ValidatorCommitteePreparationV1, ValidatorElectionPolicyV1},
        parameter::system::SumeragiNposParameters,
    };

    fn fixture() -> (
        TransitionRecordsV1,
        StakeStoreV1,
        Vec<GenesisSelfStakeV1>,
        StakeBindingsV1,
    ) {
        let (cut, principals) = inputs();
        let source = bindings(&cut, &principals);
        let records = TransitionRecordsV1::prepare(&cut, &principals).unwrap();
        let store = StakeStoreV1::prepare(&cut, &principals, &source).unwrap();
        (records, store, principals, source)
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn native_tables_retain_both_lanes_and_the_entire_escrow_holding() {
        let (records, store, principals, source) = fixture();
        let rows = NativeNposRowsV1::prepare(&records, &store, &principals, &source).unwrap();
        assert_eq!(rows.consensus_schedule, records.consensus.schedule);
        assert_eq!(rows.global_beacon_pulses, records.consensus.pulses);
        assert_eq!(rows.global_beacon_pulse_slots, records.pulse_slots);
        assert_eq!(rows.public_lane_validators.len(), 8);
        assert_eq!(rows.public_lane_stake_shares.len(), 8);
        assert_eq!(rows.public_lane_stake_custody.len(), 8);
        for ((lane, owner), validator) in &rows.public_lane_validators {
            let key = (lane.as_u32(), owner.clone());
            assert_eq!(&source.validators[&key], validator);
            assert_eq!(
                rows.public_lane_stake_custody[&(*lane, owner.clone())],
                source.custody[&key]
            );
            let share = &rows.public_lane_stake_shares[&(*lane, owner.clone(), owner.clone())];
            assert_eq!(share.lots.get(&1), Some(&validator.self_stake));
        }
        let asset = source.reserves.keys().next().unwrap();
        assert_eq!(rows.public_lane_stake_reserves[asset], Quantity::from(8u64));
        assert_eq!(rows.escrow_holdings[asset], Quantity::from(9u64));
        let bytes = rows.to_bytes().unwrap();
        rows.verify_readback(&bytes).unwrap();
        assert!(rows.verify_readback(&bytes[1..]).is_err());
        let refuse = |modify: fn(&mut NativeNposRowsV1)| {
            let mut changed = rows.clone();
            modify(&mut changed);
            assert!(rows.verify_readback(&changed.to_bytes().unwrap()).is_err());
        };
        refuse(|r| r.consensus_schedule = ConsensusSchedule::empty());
        refuse(|r| r.public_lane_validators.clear());
        refuse(|r| {
            r.public_lane_stake_shares
                .values_mut()
                .next()
                .unwrap()
                .lots
                .clear()
        });
        refuse(|r| r.public_lane_stake_custody.clear());
        refuse(|r| r.public_lane_stake_reserves.clear());
        refuse(|r| r.escrow_holdings = r.public_lane_stake_reserves.clone());
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn source_files_must_describe_the_same_verified_generation() {
        let (records, store, principals, source) = fixture();
        let refuse =
            |modify: fn(&mut TransitionRecordsV1, &mut StakeStoreV1, &mut StakeBindingsV1)| {
                let (mut r, mut s, mut b) = (records.clone(), store.clone(), source.clone());
                modify(&mut r, &mut s, &mut b);
                assert!(NativeNposRowsV1::prepare(&r, &s, &principals, &b).is_err());
            };
        refuse(|r, _, _| r.consensus.schedule = ConsensusSchedule::empty());
        refuse(|r, _, _| r.consensus.tip.0 += 1);
        refuse(|r, _, _| r.consensus.obligations.live.clear());
        refuse(|r, _, _| r.custody.swap(0, 1));
        refuse(|r, _, _| r.stakes[0].share.lots.clear());
        refuse(|_, s, _| s.tip.1[0] ^= 1);
        refuse(|_, s, _| s.holdings = s.reserves.clone());
        refuse(|_, _, b| b.tip.2[0] ^= 1);
        refuse(|_, s, b| {
            s.custody.clear();
            b.custody.clear();
        });
        assert!(NativeNposRowsV1::prepare(&records, &store, &principals[1..], &source).is_err());
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn services_must_match_the_exact_frozen_election_and_retained_outcome() {
        let (mut records, ..) = fixture();
        let epoch = &records.consensus.schedule.ready(3).unwrap().epoch;
        let preparation = ValidatorCommitteePreparationV1 {
            version: 1,
            network_id: epoch.network_id,
            selection_epoch: 0,
            selection_height: 10,
            selection_anchor: HashOf::from_untyped_unchecked(Hash::new(b"selection-anchor")),
            target_epoch: 2,
            first_height: 21,
            last_height: 30,
            authority_generation: 1,
            preparing_authorization_id: [9; 32],
            election_seed: [4; 32],
            eligibility:
                ValidatorElectionPolicyV1 {
                    epoch_length_blocks: 10,
                    ..ValidatorElectionPolicyV1::from_npos_parameters(
                        &SumeragiNposParameters::default(),
                    )
                    .unwrap()
                },
            committee: epoch.committee.clone(),
        };
        let transition = ValidatorCommitteeTransitionV1 {
            preparation: preparation.clone(),
            credentials: None,
            readiness: Vec::new(),
            pq_readiness: Vec::new(),
            outcome: None,
        };
        let mut progress = BTreeMap::from([(2, transition)]);
        assert!(verify_transitions(&records, &progress).is_err());
        records.consensus.preparations.insert(
            2,
            CertifiedPreparation {
                preparation,
                outcome: None,
            },
        );
        verify_transitions(&records, &progress).unwrap();
        assert!(verify_transitions(&records, &BTreeMap::new()).is_err());
        progress.get_mut(&2).unwrap().preparation.election_seed[0] ^= 1;
        assert!(verify_transitions(&records, &progress).is_err());
        progress.get_mut(&2).unwrap().preparation.election_seed[0] ^= 1;
        // A matching, but internally inconsistent, progress row is invalid too.
        let outcome = Some(epoch.authorization);
        records.consensus.preparations.get_mut(&2).unwrap().outcome = outcome;
        assert!(verify_transitions(&records, &progress).is_err());
        progress.get_mut(&2).unwrap().outcome = outcome;
        assert!(verify_transitions(&records, &progress).is_err());
    }
}
