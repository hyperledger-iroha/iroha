//! Committee-side verification and durable Prepare staging.
//!
//! This boundary joins one consistent committed WSV snapshot with one
//! immutable restricted sidecar. It never returns proof bytes, encrypted audit
//! capsules, approvals, or auditor material: successful callers receive only
//! the exact purpose-separated Prepare body that their consensus key may sign.

use super::{
    protocol::{
        private_settlement_phase_body_v1, private_settlement_reserved_prepared_bundle_digest_v1,
        validate_private_settlement_committee_authority_v1,
    },
    sidecar_store::{
        PrivateSettlementCommitteeValidationMaterialV1, PrivateSettlementFileSidecarStoreV1,
    },
    state::{
        PrivateSettlementStateErrorV1, ValidatedPrivateSettlementLegV1,
        validate_private_settlement_leg_v1,
    },
};
use crate::private_settlement::global_state::{
    PrivateSettlementPoolKeyExtV1 as _, PrivateSettlementRootKeyV1,
};
#[cfg(test)]
use crate::private_settlement::state::{
    PrivateSettlementPoolGovernanceExtV1 as _, PrivateSettlementPoolStateExtV1 as _,
};
use crate::state::{StateView, WorldView};
use iroha_crypto::Hash;
use iroha_data_model::nexus::{
    AtomicPrivateSettlementV1, PrivateSettlementNullifierKeyV1, PrivateSettlementOutputKeyV1,
    PrivateSettlementPoolGovernanceProjectionV1, PrivateSettlementPoolKeyV1,
    PrivateSettlementPoolStateV1, PrivateSettlementProofStatementV1,
};
use iroha_data_model::{
    nexus::{PrivateSettlementPhaseBodyV1, PrivateSettlementPhaseV1},
    privacy::{PrivacyCommitmentV1, PrivacyNullifierV1},
};
use iroha_model_base::peer::PeerId;
use std::collections::BTreeSet;
use thiserror::Error;

struct PrivateSettlementCommitteeValidationInputsV1 {
    material: PrivateSettlementCommitteeValidationMaterialV1,
    pool_state: PrivateSettlementPoolStateV1,
    pool_governance: PrivateSettlementPoolGovernanceProjectionV1,
    /// Whether the statement's exact `(pool, anchor_epoch, anchor_root)` is a retained root.
    anchor_retained: bool,
    /// Those of the leg's own nullifiers that its pool has already finalized.
    existing_nullifiers: BTreeSet<PrivacyNullifierV1>,
    /// Those of the leg's own output commitments that its pool has already finalized.
    existing_commitments: BTreeSet<PrivacyCommitmentV1>,
    canonical_genesis_hash: [u8; 32],
    current_height: u64,
}

impl PrivateSettlementCommitteeValidationInputsV1 {
    fn validate(
        &self,
        store: &PrivateSettlementFileSidecarStoreV1,
    ) -> Result<ValidatedPrivateSettlementLegV1, PrivateSettlementStateErrorV1> {
        validate_private_settlement_leg_v1(
            store,
            &self.material.manifest,
            &self.material.payload,
            &self.material.policy,
            &self.material.audit_approvals,
            &self.material.availability,
            &self.pool_state,
            &self.pool_governance,
            self.anchor_retained,
            &self.existing_nullifiers,
            &self.existing_commitments,
            self.canonical_genesis_hash,
            self.current_height,
        )
    }
}

/// Verify and durably reserve one private-settlement leg before a Prepare vote.
///
/// `state` must be one consistent committed snapshot. The exact committee peer
/// is authenticated again by the restricted store, and every refusal maps to
/// one public-safe error without revealing whether material was missing,
/// unauthorized, stale, replayed, or cryptographically invalid.
///
/// # Errors
///
/// Returns a uniformly redacted rejection without returning restricted bytes,
/// or, when the native proof verifier stopped on a local resource limit or a
/// local fault before it judged the proof, that class; nothing is staged then.
pub fn prepare_private_settlement_leg_v1(
    state: &StateView<'_>,
    store: &PrivateSettlementFileSidecarStoreV1,
    payload_digest: Hash,
    committee_validator: &PeerId,
    manifest: &AtomicPrivateSettlementV1,
    current_height: u64,
) -> Result<PrivateSettlementPhaseBodyV1, PrivateSettlementCommitteeErrorV1> {
    if state.network_id != manifest.network_id {
        return Err(PrivateSettlementCommitteeErrorV1::Rejected);
    }
    // Use a single authenticated read for this vote. Staging independently
    // reloads and rechecks the record under the store's mutation lock.
    let material = store
        .fetch_for_committee_validation(
            payload_digest,
            committee_validator,
            manifest,
            current_height,
        )
        .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)?;
    validate_private_settlement_committee_authority_v1(
        state,
        manifest.authority_context_height,
        &material.authority,
    )
    .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)?;
    prepare_private_settlement_leg_from_world_v1(
        state.world(),
        store,
        payload_digest,
        material,
        *state.network_id.as_bytes(),
        current_height,
        |inputs| inputs.validate(store),
    )
}

#[allow(clippy::too_many_arguments)]
fn prepare_private_settlement_leg_from_world_v1<F>(
    world: &WorldView<'_>,
    store: &PrivateSettlementFileSidecarStoreV1,
    payload_digest: Hash,
    material: PrivateSettlementCommitteeValidationMaterialV1,
    canonical_genesis_hash: [u8; 32],
    current_height: u64,
    validate: F,
) -> Result<PrivateSettlementPhaseBodyV1, PrivateSettlementCommitteeErrorV1>
where
    F: FnOnce(
        &PrivateSettlementCommitteeValidationInputsV1,
    ) -> Result<ValidatedPrivateSettlementLegV1, PrivateSettlementStateErrorV1>,
{
    let pool_key = PrivateSettlementPoolKeyV1::new(
        material.payload.statement.route,
        material.payload.statement.pool_id,
    )
    .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)?;
    let pool_state = world
        .private_settlement_pools
        .get(&pool_key)
        .cloned()
        .ok_or(PrivateSettlementCommitteeErrorV1::Rejected)?;
    let pool_governance = world
        .private_settlement_governance
        .get(&pool_key)
        .cloned()
        .ok_or(PrivateSettlementCommitteeErrorV1::Rejected)?;
    if !world.private_settlement_padding_matches(
        pool_key,
        pool_governance.current_public_revision(),
        material.policy.body.capsule_padding,
    ) {
        return Err(PrivateSettlementCommitteeErrorV1::Rejected);
    }
    if material
        .payload
        .delta
        .encrypted_outputs
        .iter()
        .any(|output| {
            world
                .private_settlement_recipient_index
                .get(&output.recipient)
                .is_some()
        })
    {
        return Err(PrivateSettlementCommitteeErrorV1::Rejected);
    }
    // Validation asks only whether this leg's own nullifiers and output
    // commitments are already finalized in its pool, and whether its anchor is
    // a retained root of that pool. Read exactly those keys; the tables grow
    // with every settlement in every pool.
    let statement = &material.payload.statement;
    let anchor_retained = world
        .private_settlement_roots
        .get(&PrivateSettlementRootKeyV1 {
            pool: pool_key,
            epoch: statement.anchor_epoch,
            root: statement.anchor_root,
        })
        .is_some();
    let existing_nullifiers = statement
        .nullifiers
        .iter()
        .copied()
        .filter(|nullifier| {
            world
                .private_settlement_nullifiers
                .get(&PrivateSettlementNullifierKeyV1 {
                    pool: pool_key,
                    nullifier: *nullifier,
                })
                .is_some()
        })
        .collect::<BTreeSet<_>>();
    let existing_commitments = finalized_leg_commitments(world, pool_key, statement);
    let inputs = PrivateSettlementCommitteeValidationInputsV1 {
        material,
        pool_state,
        pool_governance,
        anchor_retained,
        existing_nullifiers,
        existing_commitments,
        canonical_genesis_hash,
        current_height,
    };
    let verified = validate(&inputs).map_err(committee_validation_error_v1)?;
    let prepare_body = private_settlement_phase_body_v1(
        &inputs.material.manifest,
        verified.delta(),
        &inputs.material.authority,
        PrivateSettlementPhaseV1::Prepare,
        private_settlement_reserved_prepared_bundle_digest_v1(),
    )
    .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)?;
    store
        .stage_verified(payload_digest, verified, current_height)
        .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)?;
    Ok(prepare_body)
}

// Check every candidate commitment against its exact authoritative pool, including
// the account-funded input that the verifier will append to its temporary frontier.
fn finalized_leg_commitments(
    world: &WorldView<'_>,
    pool_key: PrivateSettlementPoolKeyV1,
    statement: &PrivateSettlementProofStatementV1,
) -> BTreeSet<PrivacyCommitmentV1> {
    statement
        .output_commitments
        .iter()
        .copied()
        .chain(statement.account_funding.map(|funding| funding.commitment))
        .filter(|commitment| {
            world
                .private_settlement_outputs
                .get(&PrivateSettlementOutputKeyV1 {
                    pool: pool_key,
                    commitment: *commitment,
                })
                .is_some()
        })
        .collect()
}

/// Public-safe committee preparation failure.
///
/// Every refusal is the uniform [`Self::Rejected`], which does not reveal
/// whether material was missing, unauthorized, stale, replayed or
/// cryptographically invalid. Only a native proof verifier that stopped before
/// it judged the proof keeps its class. The verifier runs after every other
/// gate, so that class says only that the request reached it, and nothing is
/// staged then. No Prepare vote is signed on any of these errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSettlementCommitteeErrorV1 {
    /// The uniform redacted refusal.
    #[error("private-settlement committee preparation failed")]
    Rejected,
    /// The native proof verifier ran out of a local resource before it
    /// judged the proof.
    #[error("private-settlement committee proof verification ran out of a local resource")]
    VerifierResourceLimit,
    /// The native proof verifier stopped on a local invariant or profile fault
    /// before it judged the proof.
    #[error("private-settlement committee proof verification stopped on a local fault")]
    VerifierFault,
}

/// Committee answer to a failed leg validation. Classification only: every
/// failure stays a failure, and all but the two unjudged verifier stops are
/// the uniform refusal.
fn committee_validation_error_v1(
    error: PrivateSettlementStateErrorV1,
) -> PrivateSettlementCommitteeErrorV1 {
    match error {
        PrivateSettlementStateErrorV1::ProofResourceLimit => {
            PrivateSettlementCommitteeErrorV1::VerifierResourceLimit
        }
        PrivateSettlementStateErrorV1::ProofFault => {
            PrivateSettlementCommitteeErrorV1::VerifierFault
        }
        PrivateSettlementStateErrorV1::PoolInvariant
        | PrivateSettlementStateErrorV1::PoolGovernance
        | PrivateSettlementStateErrorV1::Payload
        | PrivateSettlementStateErrorV1::Availability
        | PrivateSettlementStateErrorV1::Approvals
        | PrivateSettlementStateErrorV1::Proof
        | PrivateSettlementStateErrorV1::PoolBinding
        | PrivateSettlementStateErrorV1::Anchor
        | PrivateSettlementStateErrorV1::ReplayConflict
        | PrivateSettlementStateErrorV1::SuccessorDerivation
        | PrivateSettlementStateErrorV1::VerifiedToken
        | PrivateSettlementStateErrorV1::CanonicalEncoding => {
            PrivateSettlementCommitteeErrorV1::Rejected
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        private_settlement::{
            global_state::{
                PrivateSettlementFinalizationReferenceV1, PrivateSettlementOutputRecordV1,
            },
            sidecar_store::{
                PrivateSettlementSidecarLifecycleV1, PrivateSettlementSidecarStoreConfigV1,
                tests::{
                    SidecarFixtureV1, audit_approval, sidecar_fixture,
                    sidecar_fixture_with_threshold,
                },
            },
            state::validate_private_settlement_leg_without_proof_for_test_v1,
        },
        state::World,
    };
    use iroha_crypto::{Algorithm, KeyPair, Signature};
    use iroha_data_model::privacy::PrivacyCommitmentV1;
    use iroha_model_base::peer::PeerId;

    struct CommitteeFixtureV1 {
        restricted: SidecarFixtureV1,
        pool: PrivateSettlementPoolStateV1,
        governance: PrivateSettlementPoolGovernanceProjectionV1,
    }

    fn align_fixture_with_governed_pool(mut restricted: SidecarFixtureV1) -> CommitteeFixtureV1 {
        let initial_commitments = restricted
            .plaintext
            .inputs
            .iter()
            .map(|input| input.commitment)
            .collect::<Vec<_>>();
        let governance = PrivateSettlementPoolGovernanceProjectionV1::from_restricted(
            &restricted.pool_governance,
        )
        .expect("fixture governance projection");
        let pool = PrivateSettlementPoolStateV1::bootstrap(
            restricted.sidecar.payload.statement.route,
            restricted.sidecar.payload.statement.pool_id,
            governance.governance_digest,
            &initial_commitments,
        )
        .expect("fixture pool frontier");

        restricted.sidecar.payload.statement.anchor_epoch = pool.epoch();
        restricted.sidecar.payload.statement.anchor_root = pool.root();
        restricted.sidecar.payload.delta.anchor_epoch = pool.epoch();
        restricted.sidecar.payload.delta.anchor_root = pool.root();
        restricted.sidecar.payload.delta.statement_digest = restricted
            .sidecar
            .payload
            .statement
            .digest()
            .expect("aligned statement digest");
        restricted.sidecar.payload.delta.proof_digest = restricted.sidecar.payload.proof_digest();
        restricted.sidecar.manifest.legs[0].delta_digest = restricted
            .sidecar
            .payload
            .delta
            .digest()
            .expect("aligned delta digest");
        let payload_digest = restricted
            .sidecar
            .payload
            .payload_digest()
            .expect("aligned payload digest");
        restricted.sidecar.manifest.legs[0].payload_digest = payload_digest;
        restricted.sidecar.payload.availability.body.payload_digest = payload_digest;
        restricted.sidecar.payload.availability.body.payload_bytes = u32::try_from(
            restricted
                .sidecar
                .payload
                .sidecar_material_bytes_len()
                .expect("aligned sidecar bytes"),
        )
        .expect("fixture sidecar byte bound");
        let availability_preimage = restricted
            .sidecar
            .payload
            .availability
            .signature_preimage()
            .expect("availability preimage");
        let signatures = restricted.validator_keys[..3]
            .iter()
            .map(|key| {
                Signature::try_new(key.private_key(), &availability_preimage)
                    .expect("availability signature")
                    .payload()
                    .to_vec()
            })
            .collect::<Vec<_>>();
        let signature_refs = signatures.iter().map(Vec::as_slice).collect::<Vec<_>>();
        restricted.sidecar.payload.availability.aggregate_signature =
            iroha_crypto::bls_normal_aggregate_signatures(&signature_refs)
                .expect("availability aggregate");
        restricted.sidecar.manifest.legs[0].availability_certificate_digest = restricted
            .sidecar
            .payload
            .availability
            .digest()
            .expect("availability digest");
        restricted
            .sidecar
            .validate()
            .expect("WSV-aligned restricted sidecar");
        CommitteeFixtureV1 {
            restricted,
            pool,
            governance,
        }
    }

    /// A World whose pool head is `pool` and whose retained roots are the head
    /// and the fixture's governed origin, which the fixture leg anchors at.
    fn world_with_pool(fixture: &CommitteeFixtureV1, pool: PrivateSettlementPoolStateV1) -> World {
        let retained = [
            (pool.epoch(), pool.root()),
            (fixture.pool.epoch(), fixture.pool.root()),
        ];
        world_with_pool_and_roots(fixture, pool, &retained)
    }

    /// A World whose pool head is `pool` and whose retained roots are exactly `retained`.
    fn world_with_pool_and_roots(
        fixture: &CommitteeFixtureV1,
        pool: PrivateSettlementPoolStateV1,
        retained: &[(u64, iroha_data_model::privacy::PrivacyRootV1)],
    ) -> World {
        let mut world = World::default();
        let key = PrivateSettlementPoolKeyV1::new(pool.route(), pool.pool_id())
            .expect("fixture pool key");
        world
            .private_settlement_governance
            .insert(key, fixture.governance.clone());
        for &(epoch, root) in retained {
            world.private_settlement_roots.insert(
                PrivateSettlementRootKeyV1 {
                    pool: key,
                    epoch,
                    root,
                },
                crate::private_settlement::global_state::PrivateSettlementRootProvenanceV1::Governance {
                    governance_digest: fixture.governance.governance_digest,
                    admitted_at_height: fixture.governance.lifecycle.activation_height,
                },
            );
        }
        world.private_settlement_pools.insert(key, pool);
        world
    }

    /// The fixture pool after one foreign three-output append, labelled `epochs`
    /// epochs past the origin. Only the epoch distance matters to the window.
    fn advanced_pool(fixture: &CommitteeFixtureV1, epochs: u64) -> PrivateSettlementPoolStateV1 {
        let successor = fixture
            .pool
            .successor(&[
                PrivacyCommitmentV1::new([0xA1; 32]),
                PrivacyCommitmentV1::new([0xA2; 32]),
                PrivacyCommitmentV1::new([0xA3; 32]),
            ])
            .expect("foreign append");
        PrivateSettlementPoolStateV1 {
            epoch: fixture.pool.epoch() + epochs,
            root: successor.root,
            tree_size: successor.tree_size,
            leaf: successor.leaf,
            ommers: successor.ommers,
            ..fixture.pool.clone()
        }
    }

    fn validate_without_proof(
        inputs: &PrivateSettlementCommitteeValidationInputsV1,
    ) -> Result<ValidatedPrivateSettlementLegV1, PrivateSettlementStateErrorV1> {
        validate_private_settlement_leg_without_proof_for_test_v1(
            &inputs.material.manifest,
            &inputs.material.payload,
            &inputs.material.policy,
            &inputs.material.audit_approvals,
            &inputs.material.availability,
            &inputs.pool_state,
            &inputs.pool_governance,
            inputs.anchor_retained,
            &inputs.existing_nullifiers,
            &inputs.existing_commitments,
            inputs.current_height,
        )
    }

    fn open_and_audit(
        fixture: &CommitteeFixtureV1,
        root: &std::path::Path,
    ) -> (PrivateSettlementFileSidecarStoreV1, Hash) {
        let store = PrivateSettlementFileSidecarStoreV1::open(
            root.join("restricted-sidecars"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open committee store");
        store
            .store(fixture.restricted.sidecar.clone())
            .expect("store restricted sidecar");
        let digest = fixture.restricted.sidecar.payload_digest();
        let approval = audit_approval(&store, &fixture.restricted, digest, 12);
        store
            .record_audited(digest, vec![approval], 12)
            .expect("threshold approval is durable");
        (store, digest)
    }

    fn prepare_from_world(
        fixture: &CommitteeFixtureV1,
        world: &World,
        store: &PrivateSettlementFileSidecarStoreV1,
        digest: Hash,
        validator: &PeerId,
        current_height: u64,
    ) -> Result<PrivateSettlementPhaseBodyV1, PrivateSettlementCommitteeErrorV1> {
        prepare_fixture_with(
            fixture,
            world,
            store,
            digest,
            validator,
            current_height,
            validate_without_proof,
        )
    }

    fn prepare_fixture_with(
        fixture: &CommitteeFixtureV1,
        world: &World,
        store: &PrivateSettlementFileSidecarStoreV1,
        digest: Hash,
        validator: &PeerId,
        current_height: u64,
        validate: impl FnOnce(
            &PrivateSettlementCommitteeValidationInputsV1,
        )
            -> Result<ValidatedPrivateSettlementLegV1, PrivateSettlementStateErrorV1>,
    ) -> Result<PrivateSettlementPhaseBodyV1, PrivateSettlementCommitteeErrorV1> {
        let material = store
            .fetch_for_committee_validation(
                digest,
                validator,
                &fixture.restricted.sidecar.manifest,
                current_height,
            )
            .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)?;
        prepare_private_settlement_leg_from_world_v1(
            &world.view(),
            store,
            digest,
            material,
            *fixture.restricted.sidecar.manifest.network_id.as_bytes(),
            current_height,
            validate,
        )
    }

    #[test]
    fn audited_committee_leg_is_staged_before_prepare_candidate_is_returned() {
        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let world = world_with_pool(&fixture, fixture.pool.clone());
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, digest) = open_and_audit(&fixture, temp.path());

        let candidate = prepare_from_world(
            &fixture,
            &world,
            &store,
            digest,
            &fixture.restricted.validator,
            12,
        )
        .expect("committee Prepare candidate");
        assert_eq!(candidate.phase, PrivateSettlementPhaseV1::Prepare);
        assert_eq!(
            candidate.prepared_bundle_digest,
            private_settlement_reserved_prepared_bundle_digest_v1()
        );
        assert_eq!(
            candidate.delta_digest,
            fixture.restricted.sidecar.manifest.legs[0].delta_digest
        );
        assert_eq!(
            store
                .fetch_for_committee(digest, &fixture.restricted.validator, 12)
                .expect("prepared committee view")
                .lifecycle,
            PrivateSettlementSidecarLifecycleV1::Prepared
        );
    }

    #[test]
    fn private_settlement_padding_must_match_before_prepare_stages_any_lock() {
        use crate::{
            private_settlement::sidecar_store::tests::other_capsule_padding,
            runtime::{
                activate_additions_for_testing, catalog::additions::PRIVATE_SETTLEMENT_PADDING,
            },
        };
        use iroha_data_model::nexus::{
            PrivateSettlementPaddingKeyV1, PrivateSettlementPaddingRevisionV1,
        };
        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let temp = tempfile::tempdir().unwrap();
        let (store, digest) = open_and_audit(&fixture, temp.path());
        let validator = &fixture.restricted.validator;
        let world = World::default();
        activate_additions_for_testing(&world, PRIVATE_SETTLEMENT_PADDING.module).unwrap();
        let pool =
            PrivateSettlementPoolKeyV1::new(fixture.pool.route(), fixture.pool.pool_id()).unwrap();
        let governance = fixture.governance.current_public_revision();
        let key = PrivateSettlementPaddingKeyV1 {
            pool,
            revision: governance.lifecycle.governance_revision,
        };
        let mut block = world.block();
        block
            .private_settlement_pools
            .insert(pool, fixture.pool.clone());
        block
            .private_settlement_governance
            .insert(pool, fixture.governance.clone());
        // Keep the funded anchor valid in all three cases so only the
        // declaration changes between refusal and successful Prepare.
        block.private_settlement_roots.insert(
            PrivateSettlementRootKeyV1 {
                pool,
                epoch: fixture.pool.epoch(),
                root: fixture.pool.root(),
            },
            crate::private_settlement::global_state::PrivateSettlementRootProvenanceV1::Governance {
                governance_digest: fixture.governance.governance_digest,
                admitted_at_height: fixture.governance.lifecycle.activation_height,
            },
        );
        block.commit();
        let class = fixture.restricted.sidecar.policy.body.capsule_padding;
        let before = store
            .fetch_for_committee(digest, validator, 12)
            .unwrap()
            .lifecycle;
        for declared in [None, Some(other_capsule_padding(class)), Some(class)] {
            if let Some(capsule_padding) = declared {
                let mut block = world.private_settlement_padding.block();
                block.insert(
                    key,
                    PrivateSettlementPaddingRevisionV1 {
                        governance,
                        capsule_padding,
                    },
                );
                block.commit();
            }
            let result = prepare_from_world(&fixture, &world, &store, digest, validator, 12);
            let locks = store.staged_lock_evidence_v1().unwrap().counts.total;
            let lifecycle = store
                .fetch_for_committee(digest, validator, 12)
                .unwrap()
                .lifecycle;
            if declared == Some(class) {
                assert_eq!(result.unwrap().phase, PrivateSettlementPhaseV1::Prepare);
                assert!(locks > 0);
                assert_eq!(lifecycle, PrivateSettlementSidecarLifecycleV1::Prepared);
            } else {
                assert_eq!(result, Err(PrivateSettlementCommitteeErrorV1::Rejected));
                assert_eq!(locks, 0);
                assert_eq!(lifecycle, before);
            }
        }
    }

    #[test]
    fn prepare_reuses_admission_only_after_rechecking_the_live_leg() {
        use crate::private_settlement::sidecar_store::tests::provisional_material_fixture;

        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let world = world_with_pool(&fixture, fixture.pool.clone());
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, digest) = open_and_audit(&fixture, temp.path());
        let prepare = |store: &PrivateSettlementFileSidecarStoreV1, world: &World, height| {
            prepare_fixture_with(
                &fixture,
                world,
                store,
                digest,
                &fixture.restricted.validator,
                height,
                |inputs| inputs.validate(store),
            )
        };
        let rejected = Err(PrivateSettlementCommitteeErrorV1::Rejected);
        // This fixture's proof bytes always fail native verification. Only an
        // exact hit on the synthetic admission result can make it through.
        assert_eq!(prepare(&store, &world, 12), rejected);
        let upload = provisional_material_fixture(&fixture.restricted);
        store.assume_admission_verified_for_prepare_test(&upload, 12);
        // Prepare runs at a later height than the share it reuses, and only
        // while the intent is live.
        let expiry = upload.manifest.expiry_height;
        assert!(expiry > 13);
        assert_eq!(prepare(&store, &world, expiry + 1), rejected, "expired");

        let mut spent = world_with_pool(&fixture, fixture.pool.clone());
        spent.private_settlement_nullifiers.insert(
            PrivateSettlementNullifierKeyV1 {
                pool: PrivateSettlementPoolKeyV1::new(fixture.pool.route(), fixture.pool.pool_id())
                    .expect("pool key"),
                nullifier: upload.statement.nullifiers[0],
            },
            prior_output_record(&fixture).reference,
        );
        assert_eq!(prepare(&store, &spent, 13), rejected, "spent at this head");
        assert_eq!(
            store.staged_lock_evidence_v1().expect("locks").counts.total,
            0
        );

        let body = prepare(&store, &world, 13).expect("positive verdict for the exact input");
        assert_eq!(body.phase, PrivateSettlementPhaseV1::Prepare);
        assert!(store.staged_lock_evidence_v1().expect("locks").counts.total > 0);
        assert_eq!(prepare(&store, &world, 13), Ok(body), "idempotent retry");
        drop(store);

        let reopened = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("restricted-sidecars"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("reopen staged leg");
        assert_eq!(
            prepare(&reopened, &world, 13),
            rejected,
            "durable staging alone cannot supply a proof verdict"
        );
    }

    #[test]
    fn exact_prepare_retry_is_idempotent_across_store_restart() {
        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let world = world_with_pool(&fixture, fixture.pool.clone());
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, digest) = open_and_audit(&fixture, temp.path());
        let first = prepare_from_world(
            &fixture,
            &world,
            &store,
            digest,
            &fixture.restricted.validator,
            12,
        )
        .expect("first Prepare candidate");
        drop(store);

        let reopened = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("restricted-sidecars"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("reopen staged committee store");
        let replay = prepare_from_world(
            &fixture,
            &world,
            &reopened,
            digest,
            &fixture.restricted.validator,
            13,
        )
        .expect("idempotent Prepare candidate after restart");
        assert_eq!(first, replay);
    }

    #[test]
    fn unauthorized_committee_fetch_is_uniformly_rejected() {
        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let world = world_with_pool(&fixture, fixture.pool.clone());
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, digest) = open_and_audit(&fixture, temp.path());
        let outsider = PeerId::from(
            KeyPair::from_seed(vec![0xFA; 32], Algorithm::BlsNormal)
                .public_key()
                .clone(),
        );

        assert_eq!(
            prepare_from_world(&fixture, &world, &store, digest, &outsider, 12),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );
    }

    #[test]
    fn substituted_head_at_the_anchor_epoch_and_wsv_replays_are_uniformly_rejected() {
        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, digest) = open_and_audit(&fixture, temp.path());
        // The anchor row is retained, but the head at the anchor's own epoch has another root.
        let stale_pool = PrivateSettlementPoolStateV1::bootstrap(
            fixture.pool.route(),
            fixture.pool.pool_id(),
            fixture.governance.governance_digest,
            &[PrivacyCommitmentV1::new([0xEE; 32])],
        )
        .expect("different authoritative pool head");
        let stale_world = world_with_pool(&fixture, stale_pool);
        assert_eq!(
            prepare_from_world(
                &fixture,
                &stale_world,
                &store,
                digest,
                &fixture.restricted.validator,
                12,
            ),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );

        let mut replay_world = world_with_pool(&fixture, fixture.pool.clone());
        let pool_key =
            PrivateSettlementPoolKeyV1::new(fixture.pool.route(), fixture.pool.pool_id())
                .expect("fixture pool key");
        replay_world.private_settlement_nullifiers.insert(
            PrivateSettlementNullifierKeyV1 {
                pool: pool_key,
                nullifier: fixture.restricted.sidecar.payload.delta.nullifiers[0],
            },
            PrivateSettlementFinalizationReferenceV1 {
                bundle_id: Hash::new(b"prior bundle"),
                receipt_digest: Hash::new(b"prior receipt"),
                leg_ordinal: 0,
                finalized_height: 11,
            },
        );
        assert_eq!(
            prepare_from_world(
                &fixture,
                &replay_world,
                &store,
                digest,
                &fixture.restricted.validator,
                12,
            ),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );

        let mut output_replay_world = world_with_pool(&fixture, fixture.pool.clone());
        output_replay_world.private_settlement_outputs.insert(
            PrivateSettlementOutputKeyV1 {
                pool: pool_key,
                commitment: fixture
                    .restricted
                    .sidecar
                    .payload
                    .statement
                    .output_commitments[2],
            },
            prior_output_record(&fixture),
        );
        assert_eq!(
            prepare_from_world(
                &fixture,
                &output_replay_world,
                &store,
                digest,
                &fixture.restricted.validator,
                12,
            ),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );

        let mut recipient_replay_world = world_with_pool(&fixture, fixture.pool.clone());
        recipient_replay_world
            .private_settlement_recipient_index
            .insert(
                fixture.restricted.sidecar.payload.delta.encrypted_outputs[0].recipient,
                PrivateSettlementFinalizationReferenceV1 {
                    bundle_id: Hash::new(b"prior recipient bundle"),
                    receipt_digest: Hash::new(b"prior recipient receipt"),
                    leg_ordinal: 0,
                    finalized_height: 11,
                },
            );
        assert_eq!(
            prepare_from_world(
                &fixture,
                &recipient_replay_world,
                &store,
                digest,
                &fixture.restricted.validator,
                12,
            ),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );
    }

    #[test]
    fn prepare_admits_a_retained_anchor_behind_the_head_up_to_the_window() {
        use iroha_data_model::nexus::PRIVATE_SETTLEMENT_ANCHOR_WINDOW_EPOCHS_V1 as W;

        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        for epochs in [1, W] {
            let world = world_with_pool(&fixture, advanced_pool(&fixture, epochs));
            let temp = tempfile::tempdir().expect("tempdir");
            let (store, digest) = open_and_audit(&fixture, temp.path());
            let candidate = prepare_from_world(
                &fixture,
                &world,
                &store,
                digest,
                &fixture.restricted.validator,
                12,
            )
            .unwrap_or_else(|error| {
                panic!("anchor {epochs} epochs behind the head must be admitted: {error:?}")
            });
            assert_eq!(candidate.phase, PrivateSettlementPhaseV1::Prepare);
        }
    }

    #[test]
    fn prepare_rejects_an_anchor_outside_the_window_or_absent_from_retained_roots() {
        use iroha_data_model::nexus::PRIVATE_SETTLEMENT_ANCHOR_WINDOW_EPOCHS_V1 as W;

        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, digest) = open_and_audit(&fixture, temp.path());
        let outside = world_with_pool(&fixture, advanced_pool(&fixture, W + 1));
        assert_eq!(
            prepare_from_world(
                &fixture,
                &outside,
                &store,
                digest,
                &fixture.restricted.validator,
                12,
            ),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );

        // The head is one epoch past the anchor, but the anchor row is not retained.
        let head = advanced_pool(&fixture, 1);
        let unretained =
            world_with_pool_and_roots(&fixture, head.clone(), &[(head.epoch(), head.root())]);
        assert_eq!(
            prepare_from_world(
                &fixture,
                &unretained,
                &store,
                digest,
                &fixture.restricted.validator,
                12,
            ),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );
    }

    /// A finalized output record owned by an earlier bundle.
    fn prior_output_record(fixture: &CommitteeFixtureV1) -> PrivateSettlementOutputRecordV1 {
        PrivateSettlementOutputRecordV1 {
            reference: PrivateSettlementFinalizationReferenceV1 {
                bundle_id: Hash::new(b"prior output bundle"),
                receipt_digest: Hash::new(b"prior output receipt"),
                leg_ordinal: 0,
                finalized_height: 11,
            },
            encrypted_output: fixture.restricted.sidecar.payload.delta.encrypted_outputs[0].clone(),
        }
    }

    #[test]
    fn account_funded_input_is_checked_against_already_finalized_commitments() {
        use iroha_data_model::nexus::account_bridge::PrivateSettlementFundingRootV1;
        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let mut statement = fixture.restricted.sidecar.payload.statement.clone();
        let pool = PrivateSettlementPoolKeyV1::new(statement.route, statement.pool_id).unwrap();
        let commitment = PrivacyCommitmentV1::new([0xA5; 32]);
        assert!(!statement.output_commitments.contains(&commitment));
        let mut world = world_with_pool(&fixture, fixture.pool.clone());
        world.private_settlement_outputs.insert(
            PrivateSettlementOutputKeyV1 { pool, commitment },
            prior_output_record(&fixture),
        );
        assert!(finalized_leg_commitments(&world.view(), pool, &statement).is_empty());
        statement.account_funding = Some(PrivateSettlementFundingRootV1 {
            commitment,
            batch_digest: Hash::new(b"batch"),
            root: statement.anchor_root,
            position: 0,
            path: [[0; 32]; 32],
            retirement_nonce: [1; 32],
        });
        assert_eq!(
            finalized_leg_commitments(&world.view(), pool, &statement),
            BTreeSet::from([commitment])
        );
    }

    #[test]
    fn finalized_identifiers_outside_the_leg_or_its_pool_do_not_block_prepare() {
        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, digest) = open_and_audit(&fixture, temp.path());
        let statement = &fixture.restricted.sidecar.payload.statement;
        let pool_key =
            PrivateSettlementPoolKeyV1::new(fixture.pool.route(), fixture.pool.pool_id())
                .expect("fixture pool key");
        let other_pool = PrivateSettlementPoolKeyV1 {
            route: pool_key.route,
            pool_id: iroha_data_model::privacy::PrivacyPoolIdV1::new([0xD7; 32]),
        };
        assert_ne!(other_pool, pool_key);
        let reference = prior_output_record(&fixture).reference;

        let mut world = world_with_pool(&fixture, fixture.pool.clone());
        // The leg's own identifiers, finalized in a different pool of the same route.
        for nullifier in &statement.nullifiers {
            world.private_settlement_nullifiers.insert(
                PrivateSettlementNullifierKeyV1 {
                    pool: other_pool,
                    nullifier: *nullifier,
                },
                reference,
            );
        }
        for commitment in &statement.output_commitments {
            world.private_settlement_outputs.insert(
                PrivateSettlementOutputKeyV1 {
                    pool: other_pool,
                    commitment: *commitment,
                },
                prior_output_record(&fixture),
            );
        }
        // Unrelated identifiers finalized in the leg's own pool.
        let unrelated_nullifier = PrivacyNullifierV1::new([0xC3; 32]);
        let unrelated_commitment = PrivacyCommitmentV1::new([0xC4; 32]);
        assert!(!statement.nullifiers.contains(&unrelated_nullifier));
        assert!(!statement.output_commitments.contains(&unrelated_commitment));
        world.private_settlement_nullifiers.insert(
            PrivateSettlementNullifierKeyV1 {
                pool: pool_key,
                nullifier: unrelated_nullifier,
            },
            reference,
        );
        world.private_settlement_outputs.insert(
            PrivateSettlementOutputKeyV1 {
                pool: pool_key,
                commitment: unrelated_commitment,
            },
            prior_output_record(&fixture),
        );

        let candidate = prepare_from_world(
            &fixture,
            &world,
            &store,
            digest,
            &fixture.restricted.validator,
            12,
        )
        .expect("only the leg's own identifiers in its own pool can conflict");
        assert_eq!(candidate.phase, PrivateSettlementPhaseV1::Prepare);
    }

    #[test]
    fn proof_verification_runs_last_and_only_for_an_admissible_leg() {
        use crate::{
            privacy_engines::atomic_private_settlement::AtomicPrivateSettlementProofErrorV1,
            private_settlement::state::validate_private_settlement_leg_with_proof_probe_for_test_v1,
        };

        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, digest) = open_and_audit(&fixture, temp.path());
        let proof_checks = std::cell::Cell::new(0_u32);
        // The stand-in verifier counts its calls and then refuses, so no leg is staged.
        let prepare = |world: &World| {
            prepare_fixture_with(
                &fixture,
                world,
                &store,
                digest,
                &fixture.restricted.validator,
                12,
                |inputs: &PrivateSettlementCommitteeValidationInputsV1| {
                    validate_private_settlement_leg_with_proof_probe_for_test_v1(
                        &inputs.material.manifest,
                        &inputs.material.payload,
                        &inputs.material.policy,
                        &inputs.material.audit_approvals,
                        &inputs.material.availability,
                        &inputs.pool_state,
                        &inputs.pool_governance,
                        inputs.anchor_retained,
                        &inputs.existing_nullifiers,
                        &inputs.existing_commitments,
                        inputs.current_height,
                        || {
                            proof_checks.set(proof_checks.get() + 1);
                            Err(AtomicPrivateSettlementProofErrorV1::InvalidProof)
                        },
                    )
                },
            )
        };

        let stale_pool = PrivateSettlementPoolStateV1::bootstrap(
            fixture.pool.route(),
            fixture.pool.pool_id(),
            fixture.governance.governance_digest,
            &[PrivacyCommitmentV1::new([0xEE; 32])],
        )
        .expect("different authoritative pool head");
        assert_eq!(
            prepare(&world_with_pool(&fixture, stale_pool)),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );
        assert_eq!(
            proof_checks.get(),
            0,
            "a stale pool head needs no proof check"
        );

        let mut replay_world = world_with_pool(&fixture, fixture.pool.clone());
        replay_world.private_settlement_nullifiers.insert(
            PrivateSettlementNullifierKeyV1 {
                pool: PrivateSettlementPoolKeyV1::new(fixture.pool.route(), fixture.pool.pool_id())
                    .expect("fixture pool key"),
                nullifier: fixture.restricted.sidecar.payload.statement.nullifiers[1],
            },
            prior_output_record(&fixture).reference,
        );
        assert_eq!(
            prepare(&replay_world),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );
        assert_eq!(
            proof_checks.get(),
            0,
            "a spent nullifier needs no proof check"
        );

        assert_eq!(
            prepare(&world_with_pool(&fixture, fixture.pool.clone())),
            Err(PrivateSettlementCommitteeErrorV1::Rejected),
            "the refusing stand-in verifier decides an otherwise admissible leg"
        );
        assert_eq!(proof_checks.get(), 1);
    }

    /// A native verifier that stops on a local resource limit or a local
    /// fault has not judged the leg. The stand-in returns the verifier's own
    /// result, so it enters above the state classification and the committee
    /// conversion, which run as in production. Each class survives both,
    /// nothing is staged, and the same leg prepares once the verifier reaches
    /// a verdict, because nothing about the failure was recorded. A relation
    /// failure or a proof that does not verify stays the uniform refusal.
    /// `prepare_vote` returns this error unchanged; the Torii test
    /// `prepare_vote_verifier_stops_are_answered_as_on_the_share_route` pins
    /// its HTTP answer.
    #[test]
    fn unjudged_verifier_stops_keep_their_class_and_stage_nothing() {
        use crate::{
            privacy_engines::atomic_private_settlement::{
                AtomicPrivateSettlementProofErrorV1, AtomicPrivateSettlementRelationErrorV1,
            },
            private_settlement::state::validate_private_settlement_leg_with_proof_probe_for_test_v1,
        };

        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let world = world_with_pool(&fixture, fixture.pool.clone());
        let temp = tempfile::tempdir().expect("tempdir");
        let (store, digest) = open_and_audit(&fixture, temp.path());
        let proof_checks = std::cell::Cell::new(0_u32);
        let prepare = |verdict: Result<(), AtomicPrivateSettlementProofErrorV1>| {
            prepare_fixture_with(
                &fixture,
                &world,
                &store,
                digest,
                &fixture.restricted.validator,
                12,
                |inputs: &PrivateSettlementCommitteeValidationInputsV1| {
                    validate_private_settlement_leg_with_proof_probe_for_test_v1(
                        &inputs.material.manifest,
                        &inputs.material.payload,
                        &inputs.material.policy,
                        &inputs.material.audit_approvals,
                        &inputs.material.availability,
                        &inputs.pool_state,
                        &inputs.pool_governance,
                        inputs.anchor_retained,
                        &inputs.existing_nullifiers,
                        &inputs.existing_commitments,
                        inputs.current_height,
                        || {
                            proof_checks.set(proof_checks.get() + 1);
                            verdict
                        },
                    )
                },
            )
        };
        let lifecycle = || {
            store
                .fetch_for_committee(digest, &fixture.restricted.validator, 12)
                .expect("committee view")
                .lifecycle
        };

        let outcomes = [
            (
                AtomicPrivateSettlementProofErrorV1::ResourceLimit,
                PrivateSettlementCommitteeErrorV1::VerifierResourceLimit,
            ),
            (
                AtomicPrivateSettlementProofErrorV1::ProverInvariant,
                PrivateSettlementCommitteeErrorV1::VerifierFault,
            ),
            (
                AtomicPrivateSettlementProofErrorV1::SelfVerification,
                PrivateSettlementCommitteeErrorV1::VerifierFault,
            ),
            (
                AtomicPrivateSettlementProofErrorV1::RandomnessUnavailable,
                PrivateSettlementCommitteeErrorV1::VerifierFault,
            ),
            (
                AtomicPrivateSettlementProofErrorV1::UnhealthyRandomness,
                PrivateSettlementCommitteeErrorV1::VerifierFault,
            ),
            (
                AtomicPrivateSettlementProofErrorV1::InvalidProof,
                PrivateSettlementCommitteeErrorV1::Rejected,
            ),
            (
                AtomicPrivateSettlementProofErrorV1::Relation(
                    AtomicPrivateSettlementRelationErrorV1::InvalidStatement,
                ),
                PrivateSettlementCommitteeErrorV1::Rejected,
            ),
        ];
        for (calls, (verdict, expected)) in (1_u32..).zip(outcomes) {
            assert_eq!(prepare(Err(verdict)), Err(expected), "{verdict:?}");
            assert_eq!(
                proof_checks.get(),
                calls,
                "{verdict:?} reached the verifier"
            );
            assert_eq!(
                lifecycle(),
                PrivateSettlementSidecarLifecycleV1::Audited,
                "{verdict:?} stages nothing"
            );
        }

        let body = prepare(Ok(())).expect("the same leg prepares once the verifier judges it");
        assert_eq!(body.phase, PrivateSettlementPhaseV1::Prepare);
        assert_eq!(lifecycle(), PrivateSettlementSidecarLifecycleV1::Prepared);
    }

    #[test]
    fn insufficient_auditor_threshold_never_reaches_validation_or_staging() {
        let fixture = align_fixture_with_governed_pool(sidecar_fixture_with_threshold(2));
        let world = world_with_pool(&fixture, fixture.pool.clone());
        let temp = tempfile::tempdir().expect("tempdir");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("restricted-sidecars"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("open threshold store");
        store
            .store(fixture.restricted.sidecar.clone())
            .expect("store threshold sidecar");
        let digest = fixture.restricted.sidecar.payload_digest();
        let first = audit_approval(&store, &fixture.restricted, digest, 12);
        let outcome = store
            .record_audit_approval(digest, first, 12)
            .expect("first approval is durable");
        assert!(!outcome.audited);

        assert_eq!(
            prepare_from_world(
                &fixture,
                &world,
                &store,
                digest,
                &fixture.restricted.validator,
                12,
            ),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );
    }

    /// Committee Prepare stages nothing for an audited leg whose self-consistent audit policy
    /// is not the committed revision of its pool: the substitute fixes another class under the
    /// committed revision's lineage. The same leg prepares under its own committed governance.
    #[test]
    fn substituted_policy_of_another_class_prepares_nothing() {
        use crate::private_settlement::sidecar_store::tests::{
            other_capsule_padding, sidecar_fixture_with_padding,
        };

        let committed = align_fixture_with_governed_pool(sidecar_fixture());
        let committed_policy = &committed.restricted.sidecar.policy;
        let substitute = align_fixture_with_governed_pool(sidecar_fixture_with_padding(
            other_capsule_padding(committed_policy.body.capsule_padding),
        ));
        let policy = &substitute.restricted.sidecar.policy;
        assert_eq!(
            (
                policy.body.dataspace_id,
                policy.body.policy_id,
                policy.body.revision,
                policy.body.key_epoch
            ),
            (
                committed_policy.body.dataspace_id,
                committed_policy.body.policy_id,
                committed_policy.body.revision,
                committed_policy.body.key_epoch
            )
        );
        assert_ne!(
            policy.body.capsule_padding,
            committed_policy.body.capsule_padding
        );
        assert_ne!(policy.policy_digest, committed_policy.policy_digest);
        assert_eq!(
            committed.governance.validate_against_policy_at(
                policy,
                substitute
                    .restricted
                    .sidecar
                    .manifest
                    .authority_context_height,
            ),
            Err(PrivateSettlementStateErrorV1::PoolGovernance)
        );
        let key =
            PrivateSettlementPoolKeyV1::new(substitute.pool.route(), substitute.pool.pool_id())
                .expect("fixture pool key");
        assert_eq!(
            key,
            PrivateSettlementPoolKeyV1::new(committed.pool.route(), committed.pool.pool_id())
                .expect("fixture pool key")
        );

        let temp = tempfile::tempdir().expect("tempdir");
        let (store, digest) = open_and_audit(&substitute, temp.path());
        let validator = &substitute.restricted.validator;
        let lifecycle = |store: &PrivateSettlementFileSidecarStoreV1| {
            store
                .fetch_for_committee(digest, validator, 12)
                .expect("committee view")
                .lifecycle
        };
        let staged = |store: &PrivateSettlementFileSidecarStoreV1| {
            store
                .staged_lock_evidence_v1()
                .expect("staged-lock evidence")
                .counts
                .total
        };
        let before = lifecycle(&store);
        let mut world = world_with_pool(&substitute, substitute.pool.clone());
        world
            .private_settlement_governance
            .insert(key, committed.governance.clone());
        assert_eq!(
            prepare_from_world(&substitute, &world, &store, digest, validator, 12),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );
        assert_eq!(lifecycle(&store), before, "a refused leg stages nothing");
        assert_eq!(staged(&store), 0);

        // Control: under its own committed governance the leg prepares.
        let world = world_with_pool(&substitute, substitute.pool.clone());
        prepare_from_world(&substitute, &world, &store, digest, validator, 12)
            .expect("the leg prepares under its own governance");
        assert_eq!(
            lifecycle(&store),
            PrivateSettlementSidecarLifecycleV1::Prepared
        );
        assert!(staged(&store) > 0);
    }

    /// Committee Prepare refuses an audited record rewritten on disk with its capsule
    /// relabelled to another class and every dependent digest and the availability certificate
    /// rebound: the store's read refuses the record, and nothing is staged. A record rewritten
    /// with its policy's own class is unchanged and prepares.
    #[test]
    fn rewritten_capsule_class_in_an_audited_record_prepares_nothing() {
        use crate::private_settlement::sidecar_store::tests::{
            other_capsule_padding, rewrite_stored_capsule_class,
        };
        use iroha_data_model::nexus::PrivateSettlementValidationError;

        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let world = world_with_pool(&fixture, fixture.pool.clone());
        let class = fixture.restricted.sidecar.policy.body.capsule_padding;
        let validator = &fixture.restricted.validator;
        let keys = &fixture.restricted.validator_keys;
        let staged = |store: &PrivateSettlementFileSidecarStoreV1| {
            store
                .staged_lock_evidence_v1()
                .expect("staged-lock evidence")
                .counts
                .total
        };

        let unchanged = tempfile::tempdir().expect("tempdir");
        let (store, digest) = open_and_audit(&fixture, unchanged.path());
        assert_eq!(
            rewrite_stored_capsule_class(
                &unchanged.path().join("restricted-sidecars"),
                digest,
                keys,
                class
            ),
            Ok(())
        );
        prepare_from_world(&fixture, &world, &store, digest, validator, 12)
            .expect("a record rewritten with its own class prepares");
        assert!(staged(&store) > 0);

        let rewritten = tempfile::tempdir().expect("tempdir");
        let (store, digest) = open_and_audit(&fixture, rewritten.path());
        assert_eq!(
            rewrite_stored_capsule_class(
                &rewritten.path().join("restricted-sidecars"),
                digest,
                keys,
                other_capsule_padding(class)
            ),
            Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
        );
        assert_eq!(
            prepare_from_world(&fixture, &world, &store, digest, validator, 12),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );
        assert_eq!(staged(&store), 0, "a refused leg stages nothing");
    }

    /// The committee's production Prepare entry point, `PrivateSettlementPhaseSignerV1::prepare_vote`,
    /// signs no vote and stages nothing for an otherwise eligible audited leg whose stored record
    /// is rewritten with its capsule relabelled to another class, every dependent binding and the
    /// availability certificate rebound. The class is the cause at the inner boundary: the
    /// store's committee read, the first gate after the request checks, refuses the record
    /// as corrupt, and the outward error is the redacted `Rejected`. The correct-class twin,
    /// rewritten with its policy's own class, passes that read and the committee-authority gate
    /// and goes on to the native proof verifier, which refuses the fixture's opaque proof without
    /// staging or signing. With a synthetic positive admission verdict the twin can vote,
    /// but changing a final certificate digest still prevents both staging and signing.
    #[test]
    fn production_prepare_vote_signs_nothing_for_a_relabelled_capsule_class() {
        use crate::{
            kura::Kura,
            private_settlement::{
                phase::PrivateSettlementPhaseSignerV1,
                protocol::validate_private_settlement_committee_authority_v1,
                sidecar_store::{
                    PrivateSettlementSidecarStoreErrorV1,
                    tests::{
                        other_capsule_padding, provisional_material_fixture, relabelled_sidecar,
                        rewrite_stored_capsule_class,
                    },
                },
            },
            query::store::LiveQueryStore,
            state::State,
            sumeragi::test_chain::install_private_settlement_committee_lane_v1,
        };
        use iroha_crypto::HashOf;
        use iroha_data_model::nexus::PrivateSettlementValidationError;
        use iroha_model_base::chain::ChainId;

        const HEIGHT: u64 = 12;
        let fixture = align_fixture_with_governed_pool(sidecar_fixture());
        let sidecar = &fixture.restricted.sidecar;
        let manifest = &sidecar.manifest;
        let class = sidecar.policy.body.capsule_padding;
        let keys = &fixture.restricted.validator_keys;

        // State startup requires the governance origin root of every governed pool;
        // `world_with_pool` retains it.
        let mut world = world_with_pool(&fixture, fixture.pool.clone());
        install_private_settlement_committee_lane_v1(&mut world, &sidecar.authority);
        let mut state = State::new_with_chain_and_network_id_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from("private-settlement-prepare-vote-class"),
            manifest.network_id,
        );
        for height in 1..=HEIGHT {
            state.push_block_hash_for_testing(HashOf::from_untyped_unchecked(Hash::new(
                height.to_be_bytes(),
            )));
        }
        let view = state.view();
        assert_eq!(u64::try_from(view.height()).expect("height"), HEIGHT);
        validate_private_settlement_committee_authority_v1(
            &view,
            manifest.authority_context_height,
            &sidecar.authority,
        )
        .expect("the leg's committee is live at its authority context");
        let signer = PrivateSettlementPhaseSignerV1::new(
            keys.iter()
                .find(|key| PeerId::from(key.public_key().clone()) == fixture.restricted.validator)
                .expect("the fixture validator's committee key")
                .clone(),
        )
        .expect("BLS committee key");
        let staged = |store: &PrivateSettlementFileSidecarStoreV1| {
            store
                .staged_lock_evidence_v1()
                .expect("staged-lock evidence")
                .counts
                .total
        };
        let rewritten_store = |rewrite_class| {
            let temp = tempfile::tempdir().expect("tempdir");
            let (store, digest) = open_and_audit(&fixture, temp.path());
            let rewritten = rewrite_stored_capsule_class(
                &temp.path().join("restricted-sidecars"),
                digest,
                keys,
                rewrite_class,
            );
            (temp, store, digest, rewritten)
        };

        // The wrong class: refused at the store read, redacted outward, nothing signed or staged.
        // The request carries the manifest the rewritten record now holds.
        let other = other_capsule_padding(class);
        let (_wrong_root, store, digest, rewritten) = rewritten_store(other);
        assert_eq!(
            rewritten,
            Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
        );
        let relabelled_manifest = relabelled_sidecar(sidecar, keys, other).manifest;
        relabelled_manifest
            .validate()
            .expect("the relabelled manifest is well formed");
        assert_eq!(
            store
                .validate_phase_manifest(digest, signer.peer_id(), &relabelled_manifest, HEIGHT)
                .map(|_| ()),
            Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
        );
        assert_eq!(
            store
                .fetch_for_committee_validation(
                    digest,
                    signer.peer_id(),
                    &relabelled_manifest,
                    HEIGHT
                )
                .map(|_| ()),
            Err(PrivateSettlementSidecarStoreErrorV1::Corrupt)
        );
        assert_eq!(
            signer
                .prepare_vote(&view, &store, &relabelled_manifest, digest, HEIGHT)
                .map(|_| ()),
            Err(PrivateSettlementCommitteeErrorV1::Rejected),
            "no vote is signed"
        );
        assert_eq!(staged(&store), 0, "nothing is staged");

        // The twin: past the read and the committee gate to the proof verifier.
        let (_twin_root, store, digest, rewritten) = rewritten_store(class);
        assert_eq!(rewritten, Ok(()));
        let lifecycle = |store: &PrivateSettlementFileSidecarStoreV1| {
            store
                .fetch_for_committee(digest, &fixture.restricted.validator, HEIGHT)
                .expect("committee view")
                .lifecycle
        };
        assert_eq!(
            store
                .validate_phase_manifest(digest, signer.peer_id(), manifest, HEIGHT)
                .map(|(_, authority)| authority),
            Ok(sidecar.authority.clone())
        );
        assert_eq!(
            signer
                .prepare_vote(&view, &store, manifest, digest, HEIGHT)
                .map(|_| ()),
            Err(PrivateSettlementCommitteeErrorV1::Rejected),
            "the native verifier refuses the fixture's opaque proof"
        );
        assert_eq!(staged(&store), 0);
        assert_eq!(
            lifecycle(&store),
            PrivateSettlementSidecarLifecycleV1::Audited
        );
        let upload = provisional_material_fixture(&fixture.restricted);
        store.assume_admission_verified_for_prepare_test(&upload, HEIGHT);
        let mut substituted = manifest.clone();
        substituted.legs[0].availability_certificate_digest =
            Hash::new(b"substituted DA certificate");
        substituted
            .validate()
            .expect("well-formed alternate manifest");
        assert_eq!(substituted.proof_intent(), manifest.proof_intent());
        assert_eq!(
            signer
                .prepare_vote(&view, &store, &substituted, digest, HEIGHT)
                .map(|_| ()),
            Err(PrivateSettlementCommitteeErrorV1::Rejected)
        );
        assert_eq!(
            staged(&store),
            0,
            "manifest mismatch must fail before staging"
        );
        let vote = signer
            .prepare_vote(&view, &store, manifest, digest, HEIGHT)
            .expect("only the exact audited twin can sign");
        assert_eq!(vote.body.phase, PrivateSettlementPhaseV1::Prepare);
        assert!(staged(&store) > 0);
        assert_eq!(
            lifecycle(&store),
            PrivateSettlementSidecarLifecycleV1::Prepared
        );
    }
}
