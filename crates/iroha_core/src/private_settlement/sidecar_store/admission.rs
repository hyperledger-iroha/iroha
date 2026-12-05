//! Committed-state entitlement for new restricted-sidecar uploads.
//!
//! A node signs an availability share only after durably storing the upload,
//! so an upload costs local custody before any Prepare exists. This module
//! decides, before that write, whether committed state entitles the upload to
//! custody at all. The rule is the public part of the Prepare check: the leg
//! must extend the current committed head of a governed pool with a fresh,
//! non-finalized spend whose successor frontier is the one committed state
//! derives. Every gate reads only committed state and the upload's own bytes;
//! the sponsor quota precheck follows, and the native proof verifier runs
//! last. Nothing is written here; `store_provisional` repeats the binding
//! quota and capacity checks under the store lock.

use super::{PrivateSettlementFileSidecarStoreV1, PrivateSettlementSidecarStoreErrorV1};
use crate::{
    privacy_engines::atomic_private_settlement::verify_atomic_private_settlement_intent_v1,
    private_settlement::{
        global_state::PrivateSettlementPoolKeyExtV1 as _,
        state::{PrivateSettlementPoolGovernanceExtV1 as _, PrivateSettlementPoolStateExtV1 as _},
    },
    state::{StateView, WorldView},
};
use iroha_crypto::Hash;
use iroha_data_model::nexus::{
    PrivateSettlementNullifierKeyV1, PrivateSettlementOutputKeyV1, PrivateSettlementPoolKeyV1,
    PrivateSettlementProvisionalLegMaterialV1,
};

/// Decide whether committed state entitles one provisional upload to custody.
///
/// Runs, in order: the material's shape check, the committed-state gates of
/// the Prepare check against the current head, the sponsor quota and store
/// capacity precheck, and finally native proof verification at
/// `authoritative_height`. The caller persists the upload only after this
/// returns `Ok`.
///
/// # Errors
///
/// - [`PrivateSettlementSidecarStoreErrorV1::InvalidSidecar`] for malformed
///   material or a proof that does not verify;
/// - [`PrivateSettlementSidecarStoreErrorV1::NotAdmissible`] when committed
///   state does not entitle the upload;
/// - [`PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded`] or
///   [`PrivateSettlementSidecarStoreErrorV1::CapacityExceeded`] when the
///   store could not admit it;
/// - [`PrivateSettlementSidecarStoreErrorV1::Backend`] for a poisoned store.
pub fn admit_private_settlement_provisional_upload_v1(
    state: &StateView<'_>,
    store: &PrivateSettlementFileSidecarStoreV1,
    material: &PrivateSettlementProvisionalLegMaterialV1,
    authoritative_height: u64,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    if material.manifest.network_id != state.network_id {
        return Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible);
    }
    let canonical_genesis_hash = *state.network_id.as_bytes();
    admit_provisional_upload_with_v1(
        state.world(),
        material,
        || store.precheck_provisional_admission_v1(material, authoritative_height),
        || {
            verify_atomic_private_settlement_intent_v1(
                &material.manifest.proof_intent(),
                &material.statement,
                canonical_genesis_hash,
                authoritative_height,
                &material.proof,
            )
            .is_ok()
        },
    )
}

fn admit_provisional_upload_with_v1<P, V>(
    world: &WorldView<'_>,
    material: &PrivateSettlementProvisionalLegMaterialV1,
    precheck: P,
    verify_proof: V,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1>
where
    P: FnOnce() -> Result<(), PrivateSettlementSidecarStoreErrorV1>,
    V: FnOnce() -> bool,
{
    material
        .validate()
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
    if !committed_state_entitles_upload_v1(world, material) {
        return Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible);
    }
    precheck()?;
    if !verify_proof() {
        return Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar);
    }
    Ok(())
}

/// The committed-state gates of the Prepare check, evaluated at the current head.
///
/// Mirrors `validate_private_settlement_leg_with_proof_verifier_v1` and the
/// recipient-index refusal of the committee Prepare path. Approvals and
/// durable availability do not exist yet at upload time and are checked at
/// Prepare.
fn committed_state_entitles_upload_v1(
    world: &WorldView<'_>,
    material: &PrivateSettlementProvisionalLegMaterialV1,
) -> bool {
    let manifest = &material.manifest;
    let statement = &material.statement;
    let delta = &material.delta;
    let Ok(pool_key) = PrivateSettlementPoolKeyV1::new(statement.route, statement.pool_id) else {
        return false;
    };
    let (Some(pool_state), Some(governance)) = (
        world.private_settlement_pools.get(&pool_key),
        world.private_settlement_governance.get(&pool_key),
    ) else {
        return false;
    };
    if pool_state.validate().is_err()
        || governance
            .validate_against_policy_at(&material.audit_policy, manifest.authority_context_height)
            .is_err()
    {
        return false;
    }
    if governance.governance_digest == Hash::prehashed([0; Hash::LENGTH])
        || governance.governance_digest != pool_state.restricted_pool_policy_digest
        || governance.route != statement.route
        || governance.pool_id != statement.pool_id
        || governance.asset_binding_commitment != statement.asset_binding_commitment
        || governance
            .lifecycle
            .retirement_height
            .is_some_and(|retirement| manifest.expiry_height >= retirement)
        || statement.route != pool_state.route
        || statement.pool_id != pool_state.pool_id
        || statement.old_epoch != pool_state.epoch
        || statement.old_root != pool_state.root
    {
        return false;
    }
    let replayed = statement.nullifiers.iter().any(|nullifier| {
        world
            .private_settlement_nullifiers
            .get(&PrivateSettlementNullifierKeyV1 {
                pool: pool_key,
                nullifier: *nullifier,
            })
            .is_some()
    }) || statement.output_commitments.iter().any(|commitment| {
        world
            .private_settlement_outputs
            .get(&PrivateSettlementOutputKeyV1 {
                pool: pool_key,
                commitment: *commitment,
            })
            .is_some()
    }) || delta.encrypted_outputs.iter().any(|output| {
        world
            .private_settlement_recipient_index
            .get(&output.recipient)
            .is_some()
    });
    if replayed {
        return false;
    }
    pool_state
        .successor(&statement.output_commitments)
        .is_ok_and(|successor| {
            statement.new_root == successor.root
                && statement.new_epoch == successor.epoch
                && delta.new_root == successor.root
                && delta.new_epoch == successor.epoch
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        private_settlement::{
            global_state::PrivateSettlementFinalizationReferenceV1,
            sidecar_store::{
                PrivateSettlementSidecarStoreConfigV1, PrivateSettlementSidecarStoreOutcomeV1,
                tests::{provisional_material_fixture, sidecar_fixture},
            },
        },
        state::World,
    };
    use iroha_crypto::Signature;
    use iroha_data_model::nexus::{
        PrivateSettlementPoolGovernanceProjectionV1, PrivateSettlementPoolStateV1,
    };
    use std::cell::Cell;

    struct AlignedUploadV1 {
        material: PrivateSettlementProvisionalLegMaterialV1,
        pool: PrivateSettlementPoolStateV1,
        /// A valid governed pool whose head the upload does not extend.
        other_head: PrivateSettlementPoolStateV1,
        governance: PrivateSettlementPoolGovernanceProjectionV1,
    }

    /// Align the restricted fixture with a bootstrapped governed pool head.
    ///
    /// Same construction as the committee Prepare tests, so an aligned upload
    /// here is one the committee would accept at Prepare.
    fn aligned_upload() -> AlignedUploadV1 {
        let mut restricted = sidecar_fixture();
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
        let other_head = PrivateSettlementPoolStateV1::bootstrap(
            restricted.sidecar.payload.statement.route,
            restricted.sidecar.payload.statement.pool_id,
            governance.governance_digest,
            &initial_commitments[..1],
        )
        .expect("other valid pool frontier");
        assert_ne!(other_head.root(), pool.root());
        let successor = pool
            .successor(&restricted.sidecar.payload.statement.output_commitments)
            .expect("fixture successor frontier");
        let payload = &mut restricted.sidecar.payload;
        payload.statement.old_epoch = pool.epoch();
        payload.statement.old_root = pool.root();
        payload.statement.new_epoch = successor.epoch;
        payload.statement.new_root = successor.root;
        payload.delta.old_epoch = pool.epoch();
        payload.delta.old_root = pool.root();
        payload.delta.new_epoch = successor.epoch;
        payload.delta.new_root = successor.root;
        payload.delta.statement_digest = payload.statement.digest().expect("statement digest");
        payload.delta.proof_digest = payload.proof_digest();
        restricted.sidecar.manifest.legs[0].delta_digest =
            payload.delta.digest().expect("aligned delta digest");
        let payload_digest = payload.payload_digest().expect("aligned payload digest");
        restricted.sidecar.manifest.legs[0].payload_digest = payload_digest;
        let payload = &mut restricted.sidecar.payload;
        payload.availability.body.payload_digest = payload_digest;
        payload.availability.body.payload_bytes = u32::try_from(
            payload
                .sidecar_material_bytes_len()
                .expect("aligned sidecar bytes"),
        )
        .expect("fixture sidecar byte bound");
        let preimage = payload
            .availability
            .signature_preimage()
            .expect("availability preimage");
        let signatures = restricted.validator_keys[..3]
            .iter()
            .map(|key| {
                Signature::try_new(key.private_key(), &preimage)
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
        let material = provisional_material_fixture(&restricted);
        AlignedUploadV1 {
            material,
            pool,
            other_head,
            governance,
        }
    }

    fn world_with_pool(
        upload: &AlignedUploadV1,
        pool: PrivateSettlementPoolStateV1,
    ) -> (World, PrivateSettlementPoolKeyV1) {
        let mut world = World::default();
        let key = PrivateSettlementPoolKeyV1::new(pool.route(), pool.pool_id())
            .expect("fixture pool key");
        world
            .private_settlement_governance
            .insert(key, upload.governance.clone());
        world.private_settlement_pools.insert(key, pool);
        (world, key)
    }

    fn prior_reference(label: &[u8]) -> PrivateSettlementFinalizationReferenceV1 {
        PrivateSettlementFinalizationReferenceV1 {
            bundle_id: Hash::new(label),
            receipt_digest: Hash::new(b"prior receipt"),
            leg_ordinal: 0,
            finalized_height: 11,
        }
    }

    /// Run admission with counting stand-ins for the precheck and the verifier.
    fn admit_counting(
        world: &World,
        material: &PrivateSettlementProvisionalLegMaterialV1,
        precheck: Result<(), PrivateSettlementSidecarStoreErrorV1>,
        proof_verifies: bool,
    ) -> (
        Result<(), PrivateSettlementSidecarStoreErrorV1>,
        usize,
        usize,
    ) {
        let prechecks = Cell::new(0_usize);
        let verifications = Cell::new(0_usize);
        let result = admit_provisional_upload_with_v1(
            &world.view(),
            material,
            || {
                prechecks.set(prechecks.get() + 1);
                precheck
            },
            || {
                verifications.set(verifications.get() + 1);
                proof_verifies
            },
        );
        (result, prechecks.get(), verifications.get())
    }

    #[test]
    fn aligned_upload_is_admitted_after_one_precheck_and_one_verification() {
        let upload = aligned_upload();
        let (world, _) = world_with_pool(&upload, upload.pool.clone());
        assert_eq!(
            admit_counting(&world, &upload.material, Ok(()), true),
            (Ok(()), 1, 1)
        );
    }

    #[test]
    fn upload_without_a_governed_pool_is_refused_before_proof_verification() {
        let upload = aligned_upload();
        assert_eq!(
            admit_counting(&World::default(), &upload.material, Ok(()), true),
            (
                Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                0,
                0
            )
        );
    }

    #[test]
    fn stale_head_replay_and_used_recipient_are_refused_before_proof_verification() {
        let upload = aligned_upload();
        let (stale_world, _) = world_with_pool(&upload, upload.other_head.clone());
        assert_eq!(
            admit_counting(&stale_world, &upload.material, Ok(()), true),
            (
                Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                0,
                0
            ),
            "a leg must extend the current committed head"
        );

        let (mut nullifier_world, key) = world_with_pool(&upload, upload.pool.clone());
        nullifier_world.private_settlement_nullifiers.insert(
            PrivateSettlementNullifierKeyV1 {
                pool: key,
                nullifier: upload.material.statement.nullifiers[0],
            },
            prior_reference(b"prior nullifier bundle"),
        );
        assert_eq!(
            admit_counting(&nullifier_world, &upload.material, Ok(()), true),
            (
                Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                0,
                0
            ),
            "a finalized nullifier cannot be spent again"
        );

        let (mut recipient_world, _) = world_with_pool(&upload, upload.pool.clone());
        recipient_world.private_settlement_recipient_index.insert(
            upload.material.delta.encrypted_outputs[0].recipient,
            prior_reference(b"prior recipient bundle"),
        );
        assert_eq!(
            admit_counting(&recipient_world, &upload.material, Ok(()), true),
            (
                Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                0,
                0
            ),
            "a used recipient identifier cannot be reused"
        );

        let mut caller_selected = upload.material.clone();
        caller_selected.statement.new_epoch = caller_selected.statement.new_epoch.wrapping_add(1);
        let (world, _) = world_with_pool(&upload, upload.pool.clone());
        let (result, prechecks, verifications) =
            admit_counting(&world, &caller_selected, Ok(()), true);
        assert!(result.is_err(), "a caller-selected successor is refused");
        assert_eq!((prechecks, verifications), (0, 0));
    }

    #[test]
    fn quota_refusal_precedes_and_proof_failure_follows_the_state_gates() {
        let upload = aligned_upload();
        let (world, _) = world_with_pool(&upload, upload.pool.clone());
        assert_eq!(
            admit_counting(
                &world,
                &upload.material,
                Err(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded),
                true,
            ),
            (
                Err(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded),
                1,
                0
            )
        );
        assert_eq!(
            admit_counting(&world, &upload.material, Ok(()), false),
            (
                Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar),
                1,
                1
            )
        );
    }

    #[test]
    fn store_precheck_refuses_over_quota_uploads_but_passes_exact_retries() {
        let upload = aligned_upload();
        let config = PrivateSettlementSidecarStoreConfigV1::default()
            .with_sponsor_quota(1, 1 << 30)
            .expect("one-record sponsor quota");
        let temp = tempfile::tempdir().expect("temporary parent");
        let store = PrivateSettlementFileSidecarStoreV1::open(temp.path().join("precheck"), config)
            .expect("store");
        store
            .precheck_provisional_admission_v1(&upload.material, 11)
            .expect("empty store admits");
        assert_eq!(
            store.store_provisional(upload.material.clone(), 11),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        store
            .precheck_provisional_admission_v1(&upload.material, 11)
            .expect("an exact retry passes the precheck");
        // The unaligned fixture is a different upload by the same sponsor.
        let other = provisional_material_fixture(&sidecar_fixture());
        assert_ne!(
            other.availability_body.payload_digest,
            upload.material.availability_body.payload_digest
        );
        assert_eq!(
            store.precheck_provisional_admission_v1(&other, 11),
            Err(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded)
        );
    }

    #[test]
    fn store_precheck_measures_the_exact_record_before_proof_verification() {
        let upload = aligned_upload();
        let encoded_len = u64::try_from(
            norito::canonical_frame_len(
                &super::super::DurablePrivateSettlementProvisionalSidecarV1::new(
                    upload.material.clone(),
                    11,
                ),
            )
            .expect("provisional record length"),
        )
        .expect("record length fits u64");
        let exact_total =
            encoded_len + super::super::PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1;
        let temp = tempfile::tempdir().expect("temporary parent");
        for (label, total, expected) in [
            (
                "short",
                exact_total - 1,
                Err(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded),
            ),
            ("exact", exact_total, Ok(())),
        ] {
            let config =
                PrivateSettlementSidecarStoreConfigV1::new(4, total).expect("bounded store config");
            let store = PrivateSettlementFileSidecarStoreV1::open(temp.path().join(label), config)
                .expect("store");
            assert_eq!(
                store.precheck_provisional_admission_v1(&upload.material, 11),
                expected,
                "{label} byte budget"
            );
            // The write applies the identical bound, so the two never disagree.
            assert_eq!(
                store
                    .store_provisional(upload.material.clone(), 11)
                    .map(|_| ()),
                expected,
                "{label} byte budget at write"
            );
        }
    }
}
