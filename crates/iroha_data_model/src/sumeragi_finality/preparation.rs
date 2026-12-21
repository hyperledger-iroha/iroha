//! Join E's quorum-frozen election to E+1's outcome. Neither the activating
//! committee's own keys nor the simultaneous E+3 selection prove this relation.

use super::{Decision, FinalityError, SumeragiFinalityVerifier, malformed, need};
use crate::{
    nexus::ValidatorCommitteePreparationV1,
    sumeragi::epoch::{BeaconEpochBindingV1, ValidatorEpochContextV1, ValidatorEpochDecisionV1},
};

impl SumeragiFinalityVerifier {
    pub(super) fn selection_for(&self, current: &ValidatorEpochContextV1) -> Option<&Decision> {
        let height = current.authorization.first_height.checked_sub(1)?;
        self.decisions.get(&height).or_else(|| {
            self.prior_selection
                .as_deref()
                .filter(|decision| decision.schedule.height == height)
        })
    }
}

// Both contexts and their immediate successor relationship have already been
// checked by the schedule reader. A partial history with no selecting evidence
// cannot install a new authority or attest the cancellation of an election.
pub(super) fn validate_outcome(
    current: &ValidatorEpochContextV1,
    next: &ValidatorEpochContextV1,
    preparation: Option<&ValidatorCommitteePreparationV1>,
) -> Result<(), FinalityError> {
    let outcome = &next.authorization;
    let pq = current.authorization.beacon == BeaconEpochBindingV1::PqV1;
    need(
        pq == (outcome.beacon == BeaconEpochBindingV1::PqV1),
        "epoch outcome changes the genesis beacon policy",
    )?;
    let Some(frozen) = preparation else {
        return need(
            cfg!(all(test, sumeragi_model_mutation = "DM66"))
                || outcome.decision == ValidatorEpochDecisionV1::Retain,
            "epoch transition lacks an incumbent-certified preparation",
        );
    };
    current.validate_preparation(frozen).map_err(malformed)?;
    let epoch_range = (outcome.epoch, outcome.first_height, outcome.last_height);
    need(
        epoch_range == (frozen.target_epoch, frozen.first_height, frozen.last_height)
            && outcome.previous_authorization_id == frozen.preparing_authorization_id
            && outcome.transition_id == frozen.transition_id().map_err(malformed)?,
        "epoch outcome differs from the frozen transition",
    )?;
    match outcome.decision {
        ValidatorEpochDecisionV1::Activate => {
            // The threshold suite installs the exact session prepared in E+1.
            // PQ epochs retain their signed policy through complete replacements.
            let beacon_matches = if pq {
                outcome.version == 1
            } else {
                let session = frozen.beacon_session_id().map_err(malformed)?;
                matches!(outcome.beacon, BeaconEpochBindingV1::Installed(binding)
                    if binding.session_id == session)
            };
            need(
                outcome.version == frozen.version
                    && outcome.authority_generation == frozen.authority_generation
                    && next.committee == frozen.committee
                    && beacon_matches,
                "activation changes the frozen version, generation, credentials or beacon session",
            )
        }
        ValidatorEpochDecisionV1::RetainAndCancel => need(
            outcome.authority_generation.checked_add(1) == Some(frozen.authority_generation)
                && next.committee == current.committee
                && outcome.beacon == current.authorization.beacon,
            "cancellation changes the incumbent authority or beacon",
        ),
        _ => Err(FinalityError(
            "frozen election was neither activated nor cancelled".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sumeragi_finality::test_fixtures::NativeFinalityFixture;

    #[cfg(feature = "pqc")]
    #[test]
    fn pq_rotation_requires_exact_preparation_and_preserves_the_genesis_policy() {
        use crate::{
            nexus::ValidatorElectionPolicyV1, parameter::system::SumeragiNposParameters,
            sumeragi::epoch::InstalledBeaconEpochBindingV1,
        };
        let root = NativeFinalityFixture::start_pq_beacon("pq-rotation");
        let initial = root.verifier().initial_epoch().clone();
        let mut current = initial.clone();
        current.authorization.epoch = 1;
        current.authorization.first_height = 5;
        current.authorization.last_height = 8;
        current.authorization.previous_authorization_id =
            initial.authorization.authorization_id().unwrap();
        current.authorization.decision = ValidatorEpochDecisionV1::Retain;
        current.leader_seed = [1; 32];
        current.validate_successor(&initial).unwrap();
        validate_outcome(&initial, &current, None).unwrap();

        let replacement = NativeFinalityFixture::start_pq_beacon_with_seats("pq-rotation", 7);
        let mut eligibility =
            ValidatorElectionPolicyV1::from_npos_parameters(&SumeragiNposParameters::default())
                .unwrap();
        eligibility.max_validators = 7;
        eligibility.epoch_length_blocks = 4;
        let preparation = ValidatorCommitteePreparationV1 {
            version: 1,
            network_id: root.network_id(),
            selection_epoch: 0,
            selection_height: 4,
            selection_anchor: root.genesis().hash(),
            target_epoch: 2,
            first_height: 9,
            last_height: 12,
            authority_generation: 1,
            preparing_authorization_id: current.authorization.authorization_id().unwrap(),
            election_seed: [2; 32],
            eligibility,
            committee: replacement.verifier().initial_epoch().committee.clone(),
        };
        let mut next = current.clone();
        next.committee.clone_from(&preparation.committee);
        next.authorization.epoch = 2;
        next.authorization.first_height = preparation.first_height;
        next.authorization.last_height = preparation.last_height;
        next.authorization.authority_generation = preparation.authority_generation;
        next.authorization.authority_id = next.generation().generation_id().unwrap();
        next.authorization.previous_authorization_id = preparation.preparing_authorization_id;
        next.authorization.transition_id = preparation.transition_id().unwrap();
        next.authorization.decision = ValidatorEpochDecisionV1::Activate;
        next.leader_seed = [3; 32];
        next.validate_successor(&current).unwrap();
        validate_outcome(&current, &next, Some(&preparation)).unwrap();
        assert!(validate_outcome(&current, &next, None).is_err());
        next.authorization.beacon =
            BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
                session_id: preparation.beacon_session_id().unwrap(),
                transcript_hash: [4; 32],
            });
        assert!(next.validate_successor(&current).is_err());
        assert!(validate_outcome(&current, &next, Some(&preparation)).is_err());
    }

    #[test]
    fn activation_and_cancellation_settle_the_exact_frozen_election() {
        let (fixture, _) = NativeFinalityFixture::short_npos_activation_chain(4, 7);
        let verifier = fixture.verifier();
        let schedule = &verifier.decisions[&6].schedule;
        let current = &schedule.current;
        let next = &schedule.boundary.as_ref().unwrap().next;
        let preparation = verifier
            .selection_for(current)
            .unwrap()
            .schedule
            .boundary
            .as_ref()
            .unwrap()
            .preparation
            .as_ref()
            .unwrap();
        validate_outcome(current, next, Some(preparation)).unwrap();
        assert!(
            validate_outcome(current, next, None).is_err(),
            "activation requires the exact certified preparation"
        );
        for change in 0..9 {
            let mut wrong = next.clone();
            match change {
                0 => wrong.authorization.transition_id[0] ^= 1,
                1 => wrong.authorization.last_height += 1,
                2 => wrong.authorization.authority_generation += 1,
                3 => wrong.committee[0].proof_of_possession[0] ^= 1,
                4 => wrong.authorization.version += 1,
                5 => wrong.authorization.epoch += 1,
                6 => wrong.authorization.first_height += 1,
                7 => wrong.authorization.previous_authorization_id[0] ^= 1,
                _ => wrong.authorization.beacon = current.authorization.beacon,
            }
            assert!(validate_outcome(current, &wrong, Some(preparation)).is_err());
        }
        let mut cancel = next.clone();
        cancel.committee.clone_from(&current.committee);
        cancel.authorization.decision = ValidatorEpochDecisionV1::RetainAndCancel;
        cancel.authorization.authority_id = current.authorization.authority_id;
        cancel.authorization.authority_generation = current.authorization.authority_generation;
        cancel.authorization.beacon = current.authorization.beacon;
        cancel.validate_successor(current).unwrap();
        validate_outcome(current, &cancel, Some(preparation)).unwrap();
        assert!(validate_outcome(current, &cancel, None).is_err());
        cancel.authorization.decision = ValidatorEpochDecisionV1::Retain;
        cancel.authorization.transition_id = [0; 32];
        cancel.validate_successor(current).unwrap();
        assert!(validate_outcome(current, &cancel, Some(preparation)).is_err());
        validate_outcome(current, &cancel, None).unwrap();
    }

    #[cfg(feature = "transparent_api")]
    #[test]
    fn full_checkpoint_preserves_elections_across_pruning_and_alternate_witnesses() {
        use crate::sumeragi_finality::SumeragiFinalityCheckpoint;
        let (fixture, proofs) = NativeFinalityFixture::short_npos_four_seven_four_chain();
        let mut reader = fixture.verifier().into_genesis_verifier();
        for proof in &proofs {
            reader.verify(proof).unwrap();
            reader.retain_recent_decisions(3);
            let bytes = reader
                .export_checkpoint(proof)
                .unwrap()
                .encode_canonical()
                .unwrap();
            let checkpoint = SumeragiFinalityCheckpoint::decode_canonical(&bytes).unwrap();
            reader = SumeragiFinalityVerifier::from_trusted_checkpoint(
                &checkpoint,
                &fixture.network_id(),
                fixture.chain_id(),
            )
            .unwrap();
            assert_eq!(
                reader.oldest_authenticated_height(),
                Some(proof.height().saturating_sub(2).max(1))
            );
            if matches!(proof.height(), 7 | 10) {
                reader
                    .verify_retained_decision(&proofs[proof.height() as usize - 2])
                    .unwrap();
            }
            if matches!(proof.height(), 5 | 8) {
                let mut incomplete = reader.clone();
                incomplete.decisions.remove(&(proof.height() - 2)).unwrap();
                assert!(incomplete.verify(&proofs[proof.height() as usize]).is_err());
                assert_eq!(incomplete.authenticated_height(), Some(proof.height()));
            }
        }
    }
}
