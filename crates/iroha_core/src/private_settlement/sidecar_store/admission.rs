//! Committed-state entitlement for new restricted-sidecar uploads.
//!
//! A node signs an availability share only after durably storing the upload,
//! so an upload costs local custody before any Prepare exists. This module
//! decides, before that write, whether committed state entitles the upload to
//! custody at all. The rule is the public part of the Prepare check: the leg
//! must prove membership under a retained root of a governed pool that is
//! inside the anchor window of its committed head, with a fresh,
//! non-finalized spend, for a bundle with no committed receipt or abort. The
//! leg names no successor: finalization appends its outputs to the head
//! current at its block. Every gate reads
//! only committed state and the upload's own bytes; the store precheck follows
//! (identity, conflict, quota and capacity, with a reservation held while the
//! proof verifies), and the native proof verifier runs last, also for material
//! already durable here. The store bounds that verification work per exact
//! verifier input: at most one verification of an input runs concurrently,
//! and its definitive verdict is remembered in memory only
//! ([`ProvisionalProofVerificationsV1`]). The committed height is not part of
//! that input: every request first decides the intent's live window at its own
//! height ([`proof_intent_live_at_v1`]). Prepare can use a positive verdict
//! for exactly that input after its own checks on the certified leg and
//! committed state. Only a successful verification
//! mints the [`PrivateSettlementVerifiedProvisionalUploadV1`] that the write
//! consumes; the write repeats the binding checks under the store lock and
//! takes over exactly that admission's reservation.
//!
//! The entitlement also requires the network mask in force to permit the
//! padding class of the upload's audit policy, which committed governance
//! authenticates by digest.

use super::{
    PrivateSettlementFileSidecarStoreV1, PrivateSettlementSidecarStoreErrorV1,
    PrivateSettlementVerifiedProvisionalUploadV1,
};
use crate::{
    privacy_engines::atomic_private_settlement::{
        AtomicPrivateSettlementProofErrorV1, verify_atomic_private_settlement_intent_v1,
    },
    private_settlement::{
        global_state::{PrivateSettlementPoolKeyExtV1 as _, PrivateSettlementRootKeyV1},
        state::{PrivateSettlementPoolGovernanceExtV1 as _, PrivateSettlementPoolStateExtV1 as _},
    },
    state::{StateView, WorldView},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    nexus::{
        AtomicPrivateSettlementV1, PrivateSettlementLegPayloadV1, PrivateSettlementNullifierKeyV1,
        PrivateSettlementOutputKeyV1, PrivateSettlementPoolKeyV1,
        PrivateSettlementProofStatementV1, PrivateSettlementProvisionalLegMaterialV1,
        private_settlement_anchor_in_window_v1,
    },
    privacy::PrivateSettlementPolicyV1,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Mutex,
};

/// Decide whether committed state entitles one provisional upload to custody.
///
/// Runs, in order: the material's shape check, the committed-state gates of
/// the Prepare check against the current head, the store precheck, and
/// finally native proof verification at `authoritative_height`. The caller
/// passes a `state` view at `authoritative_height`, so the World gates, the
/// verifier and the stored height describe the same committed block. An
/// exact upload already durable here is verified again: a record on disk is
/// evidence of its bytes, not of a verified proof. Only the store's in-memory
/// verdict for the exact verifier input stands in for a run of the verifier,
/// and only while the intent is live at `authoritative_height`. The returned
/// upload is the only way to write the material, and it holds the precheck's
/// reservation until the write takes it over or the upload is dropped.
///
/// # Errors
///
/// - [`PrivateSettlementSidecarStoreErrorV1::InvalidSidecar`] for malformed
///   material, an intent that is not live at `authoritative_height`, or a
///   proof that does not verify;
/// - [`PrivateSettlementSidecarStoreErrorV1::VerificationResourceExhausted`]
///   when the native verifier stopped on a local resource limit, such as a
///   failed allocation, and
///   [`PrivateSettlementSidecarStoreErrorV1::VerificationFault`] when it
///   stopped on a local invariant fault; neither judges the upload;
/// - [`PrivateSettlementSidecarStoreErrorV1::NotAdmissible`] when committed
///   state does not entitle the upload, including a bundle that already has
///   a committed receipt or abort;
/// - [`PrivateSettlementSidecarStoreErrorV1::Conflict`] when the digest or
///   bundle leg is durable here with different material;
/// - [`PrivateSettlementSidecarStoreErrorV1::AdmissionPending`] while the same
///   digest or bundle leg is being admitted by another request, or the same
///   verifier input is being verified for another request;
/// - [`PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded`] or
///   [`PrivateSettlementSidecarStoreErrorV1::CapacityExceeded`] when the
///   store could not admit it;
/// - [`PrivateSettlementSidecarStoreErrorV1::Backend`] for a poisoned store.
pub fn admit_private_settlement_provisional_upload_v1<'store>(
    state: &StateView<'_>,
    store: &'store PrivateSettlementFileSidecarStoreV1,
    material: PrivateSettlementProvisionalLegMaterialV1,
    authoritative_height: u64,
) -> Result<
    PrivateSettlementVerifiedProvisionalUploadV1<'store>,
    PrivateSettlementSidecarStoreErrorV1,
> {
    if material.manifest.network_id != state.network_id {
        return Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible);
    }
    let canonical_genesis_hash = *state.network_id.as_bytes();
    let admission = admit_provisional_upload_with_v1(
        state.world(),
        &material,
        || store.precheck_provisional_admission_v1(&material, authoritative_height),
        || {
            store.verify_live_provisional_proof_v1(
                &material,
                canonical_genesis_hash,
                authoritative_height,
                || {
                    provisional_proof_verdict_v1(verify_atomic_private_settlement_intent_v1(
                        &material.manifest.proof_intent(),
                        &material.statement,
                        canonical_genesis_hash,
                        authoritative_height,
                        &material.proof,
                    ))
                },
            )
        },
    )?;
    Ok(PrivateSettlementVerifiedProvisionalUploadV1 {
        admission,
        material,
        verified_at_height: authoritative_height,
    })
}

/// Re-read committed state for an admitted upload right before its write.
///
/// Admission reads one committed view and releases it before the durable
/// write. A block that commits meanwhile can finalize or abort the bundle,
/// advance the head beyond the leg's anchor window, consume a required
/// resource, or exclude the upload's audit class through the network mask.
/// This final check repeats admission's network and entitlement checks on
/// a fresh view before writing or signing. It verifies no proof.
///
/// A block that commits after this view and before the signature is not
/// seen: committed state is read without being ordered against block
/// commit. Class membership is decided at the last committed view used by
/// the check. A terminal receipt or Abort defeats subsequent use of that
/// bundle. Prepare accepts a head advance while the anchor remains in
/// the window and the spend resources remain available. A later mask
/// change does not invalidate the signature or release retained custody.
/// Fresh promotion still checks the current mask. Registration, Prepare and
/// finalization retain their own height and state checks. A share signed
/// in this window leaves its record charged to its own sponsor until a
/// committed receipt that binds its exact material releases the charge or
/// the record is pruned after its signed retention height. An abort alone
/// does not release it.
///
/// # Errors
///
/// [`PrivateSettlementSidecarStoreErrorV1::NotAdmissible`] when committed
/// state no longer entitles the upload to custody.
pub fn recheck_private_settlement_provisional_upload_v1(
    state: &StateView<'_>,
    material: &PrivateSettlementProvisionalLegMaterialV1,
) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
    if material.manifest.network_id != state.network_id
        || !committed_state_entitles_upload_v1(state.world(), material)
    {
        return Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible);
    }
    Ok(())
}

/// The admission order, with the store precheck and verifier injected.
///
/// The verification step runs for every admission the precheck grants, an
/// exact durable retry included. A refusal there drops the admission, which
/// releases its reservation.
fn admit_provisional_upload_with_v1<A, P, V>(
    world: &WorldView<'_>,
    material: &PrivateSettlementProvisionalLegMaterialV1,
    precheck: P,
    verify_proof: V,
) -> Result<A, PrivateSettlementSidecarStoreErrorV1>
where
    P: FnOnce() -> Result<A, PrivateSettlementSidecarStoreErrorV1>,
    V: FnOnce() -> Result<(), PrivateSettlementSidecarStoreErrorV1>,
{
    material
        .validate()
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
    if !committed_state_entitles_upload_v1(world, material) {
        return Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible);
    }
    let admission = precheck()?;
    verify_proof()?;
    Ok(admission)
}

/// The outcome of one native verification of a provisional upload's proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProvisionalProofVerdictV1 {
    /// The proof verifies for exactly this verifier input.
    Verified,
    /// The input fails the public binding or the proof; it always will.
    Refused,
    /// The verifier stopped on a local resource limit, such as a failed
    /// allocation. The upload is not judged, nothing is remembered, and an
    /// identical retry may verify.
    ResourceExhausted,
    /// The verifier stopped on a local invariant fault. The upload is not
    /// judged and nothing is remembered.
    Faulted,
}

/// Classify a native verifier result for the verification memory.
///
/// Relation and proof failures are functions of the verifier input alone;
/// every other failure is a local fault that a retry may not repeat. A
/// resource limit is kept apart from an invariant fault so that the caller
/// can be told to retry.
fn provisional_proof_verdict_v1(
    result: Result<(), AtomicPrivateSettlementProofErrorV1>,
) -> ProvisionalProofVerdictV1 {
    match result {
        Ok(()) => ProvisionalProofVerdictV1::Verified,
        Err(
            AtomicPrivateSettlementProofErrorV1::Relation(_)
            | AtomicPrivateSettlementProofErrorV1::InvalidProof,
        ) => ProvisionalProofVerdictV1::Refused,
        Err(AtomicPrivateSettlementProofErrorV1::ResourceLimit) => {
            ProvisionalProofVerdictV1::ResourceExhausted
        }
        // The verifier draws no entropy and never self-verifies; these come
        // only from proving and would be local faults here.
        Err(
            AtomicPrivateSettlementProofErrorV1::ProverInvariant
            | AtomicPrivateSettlementProofErrorV1::SelfVerification
            | AtomicPrivateSettlementProofErrorV1::RandomnessUnavailable
            | AtomicPrivateSettlementProofErrorV1::UnhealthyRandomness,
        ) => ProvisionalProofVerdictV1::Faulted,
    }
}

/// Whether the manifest's proof intent is live at `height`.
///
/// The ordinary APZ1 verifier reads the height only for this window. Neither
/// its relation nor its transcript contains the height, so its verdict on one
/// input is the same at every live height. Every caller decides the window at
/// its own committed height before it consults the verification memory, as the
/// priced path does.
fn proof_intent_live_at_v1(manifest: &AtomicPrivateSettlementV1, height: u64) -> bool {
    (manifest.authority_context_height..=manifest.expiry_height).contains(&height)
}

/// The ordinary verifier input for a provisional upload.
fn provisional_proof_verifier_input_v1(
    material: &PrivateSettlementProvisionalLegMaterialV1,
    canonical_genesis_hash: [u8; 32],
) -> Result<Hash, PrivateSettlementSidecarStoreErrorV1> {
    ordinary_proof_verifier_input_v1(
        &material.manifest,
        &material.statement,
        &material.proof,
        canonical_genesis_hash,
    )
}

/// Digest of every argument to the ordinary APZ1 intent verifier except the
/// height, which [`proof_intent_live_at_v1`] decides separately.
///
/// The provisional and certified manifests project to the same proof intent.
/// Their artifact digests and availability certificates are checked separately.
fn ordinary_proof_verifier_input_v1(
    manifest: &AtomicPrivateSettlementV1,
    statement: &PrivateSettlementProofStatementV1,
    proof: &[u8],
    canonical_genesis_hash: [u8; 32],
) -> Result<Hash, PrivateSettlementSidecarStoreErrorV1> {
    let intent = norito::encode_canonical(&manifest.proof_intent())
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
    let statement = norito::encode_canonical(statement)
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?;
    let mut lengths = [[0_u8; 8]; 3];
    for (length, field) in lengths
        .iter_mut()
        .zip([intent.len(), statement.len(), proof.len()])
    {
        *length = u64::try_from(field)
            .map_err(|_| PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)?
            .to_le_bytes();
    }
    Ok(Hash::new_from_chunks(&[
        b"iroha:private-settlement:provisional-proof-verification:v1".as_slice(),
        canonical_genesis_hash.as_slice(),
        lengths[0].as_slice(),
        intent.as_slice(),
        lengths[1].as_slice(),
        statement.as_slice(),
        lengths[2].as_slice(),
        proof,
    ]))
}

/// Bounded in-memory record of native verifications of provisional proofs.
/// Priced availability shares the bound for successful pairs in a separate
/// digest domain. It never reuses a verdict during upload itself.
///
/// Admission needs a verified proof for every upload, an exact durable retry
/// included, because a record on disk is evidence of its bytes, not of a
/// verified proof. This record bounds that work per exact verifier input
/// ([`provisional_proof_verifier_input_v1`]): at most one verification of an
/// input runs concurrently, and a definitive verdict is remembered for later
/// identical requests, which then do not run the verifier. A resource limit
/// or invariant fault is not remembered. It is keyed only by the verifier
/// input, never derived from a record's existence and never persisted: a
/// restart forgets it. It holds no height: a verdict answers only a request
/// that already found the intent live at its own. It holds at most the
/// store's configured record count of verdicts, forgetting the oldest first,
/// and of running verifications.
#[derive(Debug, Default)]
pub(super) struct ProvisionalProofVerificationsV1 {
    /// Inputs being verified now.
    running: BTreeSet<Hash>,
    /// Definitive verdicts: `true` verified, `false` refused.
    verdicts: BTreeMap<Hash, bool>,
    /// The remembered inputs, oldest first.
    order: VecDeque<Hash>,
    /// Successful native priced Prepare lookups on this store since it was opened.
    #[cfg(test)]
    priced_hits: std::cell::Cell<usize>,
}

impl ProvisionalProofVerificationsV1 {
    fn remember(&mut self, input: Hash, verified: bool, bound: usize) {
        if self.verdicts.insert(input, verified).is_none() {
            self.order.push_back(input);
        }
        while self.order.len() > bound {
            if let Some(oldest) = self.order.pop_front() {
                self.verdicts.remove(&oldest);
            }
        }
    }
}

/// One running verification. Dropping it, also on unwind, ends the run and
/// records its verdict if one was reached.
struct ProvisionalProofVerificationRunV1<'store> {
    memory: &'store Mutex<ProvisionalProofVerificationsV1>,
    input: Hash,
    bound: usize,
    verdict: Option<bool>,
}

impl Drop for ProvisionalProofVerificationRunV1<'_> {
    fn drop(&mut self) {
        // A poisoned memory refuses every later request with `Backend`, so
        // nothing waits on this entry.
        if let Ok(mut memory) = self.memory.lock() {
            if let Some(verified) = self.verdict {
                memory.remember(self.input, verified, self.bound);
            }
            memory.running.remove(&self.input);
        }
    }
}

impl PrivateSettlementFileSidecarStoreV1 {
    /// Share the ordinary store's bounded FIFO. Only a native, successful pair
    /// can be recorded. This memory holds no statements or proof bytes.
    pub(in crate::private_settlement) fn remember_priced_proofs_v1(
        &self,
        verified: crate::private_swap::availability::VerifiedPricedProofsV1,
    ) {
        if let Ok(mut memory) = self.proof_verifications.lock() {
            memory.remember(verified.into_key(), true, self.config.max_records);
        }
    }

    /// A miss, evicted entry or unavailable memory always requires verification.
    pub(crate) fn has_verified_priced_proofs_v1(&self, input: Hash) -> bool {
        self.proof_verifications.lock().is_ok_and(|memory| {
            let found = memory.verdicts.get(&input) == Some(&true);
            #[cfg(test)]
            if found {
                memory.priced_hits.set(memory.priced_hits.get() + 1);
            }
            found
        })
    }

    /// Test-only observation of native Prepare reuse, without recording any inputs.
    #[cfg(test)]
    pub(crate) fn priced_prepare_proof_hits_v1(&self) -> usize {
        self.proof_verifications.lock().unwrap().priced_hits.get()
    }

    /// Check this validator's own successful admission verification for Prepare.
    ///
    /// The full proof verifier validates the final manifest and then calls the
    /// ordinary intent verifier used by admission. Only that second step can
    /// be reused, at any height where the intent is live. An intent that is
    /// not live, a miss, an unfinished check, or an unavailable cache leaves
    /// the caller to run the full verifier. Prepare never occupies an upload
    /// slot or waits for an in-flight verification.
    pub(in crate::private_settlement) fn admission_verified_proof_v1(
        &self,
        manifest: &AtomicPrivateSettlementV1,
        payload: &PrivateSettlementLegPayloadV1,
        canonical_genesis_hash: [u8; 32],
        current_height: u64,
    ) -> bool {
        if !proof_intent_live_at_v1(manifest, current_height) {
            return false;
        }
        let Ok(input) = ordinary_proof_verifier_input_v1(
            manifest,
            &payload.statement,
            &payload.proof,
            canonical_genesis_hash,
        ) else {
            return false;
        };
        let verified = self
            .proof_verifications
            .lock()
            .is_ok_and(|memory| memory.verdicts.get(&input) == Some(&true));
        verified && manifest.validate().is_ok()
    }

    /// Decide an upload's proof at `authoritative_height`.
    ///
    /// The live window is decided for every request and never remembered: a
    /// verdict outlives this height, the window does not. An intent that is
    /// not live is refused like any other relation failure, without a lookup
    /// and without a run. Remembering that refusal would refuse the same
    /// upload after a lagging member caught up.
    fn verify_live_provisional_proof_v1(
        &self,
        material: &PrivateSettlementProvisionalLegMaterialV1,
        canonical_genesis_hash: [u8; 32],
        authoritative_height: u64,
        verify: impl FnOnce() -> ProvisionalProofVerdictV1,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        if !proof_intent_live_at_v1(&material.manifest, authoritative_height) {
            return Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar);
        }
        let input = provisional_proof_verifier_input_v1(material, canonical_genesis_hash)?;
        self.verify_provisional_proof_once_v1(input, verify)
    }

    /// Verify one exact verifier input, never twice concurrently.
    ///
    /// A remembered verdict answers without running `verify`. While another
    /// request verifies the same input, or while as many verifications run as
    /// the store holds records, this request is refused with
    /// [`PrivateSettlementSidecarStoreErrorV1::AdmissionPending`], as for a
    /// digest whose admission is pending; its retry shares the verdict. No
    /// request blocks here waiting for another. A refused proof returns
    /// [`PrivateSettlementSidecarStoreErrorV1::InvalidSidecar`]; a resource
    /// limit and an invariant fault return their own errors and are not
    /// remembered.
    fn verify_provisional_proof_once_v1(
        &self,
        input: Hash,
        verify: impl FnOnce() -> ProvisionalProofVerdictV1,
    ) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        let bound = self.config.max_records;
        {
            let mut memory = self
                .proof_verifications
                .lock()
                .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Backend)?;
            if let Some(&verified) = memory.verdicts.get(&input) {
                return if verified {
                    Ok(())
                } else {
                    Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
                };
            }
            if memory.running.contains(&input) || memory.running.len() >= bound {
                return Err(PrivateSettlementSidecarStoreErrorV1::AdmissionPending);
            }
            memory.running.insert(input);
        }
        let mut run = ProvisionalProofVerificationRunV1 {
            memory: &self.proof_verifications,
            input,
            bound,
            verdict: None,
        };
        let started = std::time::Instant::now();
        let verdict = verify();
        // Only the duration and the closed verdict. Nothing here names the bundle or leg.
        iroha_logger::debug!(
            elapsed_us = started.elapsed().as_micros(),
            ?verdict,
            "private settlement: leg proof verified"
        );
        run.verdict = match verdict {
            ProvisionalProofVerdictV1::Verified => Some(true),
            ProvisionalProofVerdictV1::Refused => Some(false),
            ProvisionalProofVerdictV1::ResourceExhausted | ProvisionalProofVerdictV1::Faulted => {
                None
            }
        };
        drop(run);
        match verdict {
            ProvisionalProofVerdictV1::Verified => Ok(()),
            ProvisionalProofVerdictV1::Refused => {
                Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
            }
            ProvisionalProofVerdictV1::ResourceExhausted => {
                Err(PrivateSettlementSidecarStoreErrorV1::VerificationResourceExhausted)
            }
            ProvisionalProofVerdictV1::Faulted => {
                Err(PrivateSettlementSidecarStoreErrorV1::VerificationFault)
            }
        }
    }
}

/// The committed-state gates of the Prepare check, evaluated at the current head.
///
/// Mirrors `validate_private_settlement_leg_with_proof_verifier_v1` and the
/// recipient-index refusal of the committee Prepare path. Approvals and
/// durable availability do not exist yet at upload time and are checked at
/// Prepare. A bundle with a committed receipt or abort is refused first:
/// an abort can leave the anchor and all spend resources available, even
/// though global registration and finalization reject the bundle.
/// The refusal covers new custody only; reads of custody already held use
/// other paths.
///
/// The padding class of the upload's audit policy must be one the network
/// mask in force at this view permits. Check any selected public class
/// alongside the policy digest after `validate_against_policy_at`
/// has matched the material's policy body to the committed digest, which
/// covers the class. The material's own check, run first, makes the capsule's
/// class equal to the policy's. Governance may install a revision whose class
/// the mask excludes; that revision entitles no new custody while the mask
/// excludes it, and custody already held stays readable.
fn committed_state_entitles_upload_v1(
    world: &WorldView<'_>,
    material: &PrivateSettlementProvisionalLegMaterialV1,
) -> bool {
    let manifest = &material.manifest;
    let statement = &material.statement;
    let delta = &material.delta;
    if world
        .private_settlement_receipt_v1(&manifest.bundle_id)
        .is_some()
        || world
            .private_settlement_abort_v1(&manifest.bundle_id)
            .is_some()
    {
        return false;
    }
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
        || !world.private_settlement_padding_matches(
            pool_key,
            governance.current_public_revision(),
            material.audit_policy.body.capsule_padding,
        )
        || !PrivateSettlementPolicyV1::from_parameters(world.parameters.get()).is_ok_and(|policy| {
            policy
                .current_limits
                .permits_padding(material.audit_policy.body.capsule_padding)
        })
    {
        return false;
    }
    if governance.governance_digest == Hash::prehashed([0; Hash::LENGTH])
        || governance.governance_digest != pool_state.restricted_pool_policy_digest()
        || governance.route != statement.route
        || governance.pool_id != statement.pool_id
        || governance.asset_binding_commitment != statement.asset_binding_commitment
        || governance
            .lifecycle
            .retirement_height
            .is_some_and(|retirement| manifest.expiry_height >= retirement)
        || statement.route != pool_state.route()
        || statement.pool_id != pool_state.pool_id()
        || !private_settlement_anchor_in_window_v1(pool_state.epoch(), statement.anchor_epoch)
        || (statement.anchor_epoch == pool_state.epoch()
            && statement.anchor_root != pool_state.root())
        || world
            .private_settlement_roots
            .get(&PrivateSettlementRootKeyV1 {
                pool: pool_key,
                epoch: statement.anchor_epoch,
                root: statement.anchor_root,
            })
            .is_none()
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
    if let Some(funding) = &statement.account_funding {
        let used = world
            .private_settlement_outputs
            .get(&PrivateSettlementOutputKeyV1 {
                pool: pool_key,
                commitment: funding.commitment,
            })
            .is_some();
        if crate::private_settlement::state::validate_private_settlement_funding_root_v1(
            pool_state,
            statement.anchor_epoch,
            statement.anchor_root,
            funding,
            used,
        )
        .is_err()
        {
            return false;
        }
    }
    // The committed head can take this leg's outputs now; registration bounds
    // the outputs of every registered leg against the tree's capacity.
    pool_state.successor(&statement.output_commitments).is_ok()
}

#[cfg(test)]
#[path = "admission_padding_mask_tests.rs"]
mod padding_mask_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        private_settlement::{
            global_state::{
                PrivateSettlementFinalizationReferenceV1, PrivateSettlementOutputRecordV1,
                PrivateSettlementRootKeyV1, PrivateSettlementRootProvenanceV1,
            },
            sidecar_store::{
                PrivateSettlementProvisionalAdmissionV1, PrivateSettlementSidecarStoreConfigV1,
                PrivateSettlementSidecarStoreOutcomeV1,
                tests::{
                    SidecarFixtureV1, provisional_material_fixture, sidecar_fixture,
                    sidecar_fixture_with_threshold_and_ordinal,
                },
            },
        },
        state::World,
    };
    use iroha_crypto::{Algorithm, KeyPair, Signature};
    use iroha_data_model::account::AccountId;
    use iroha_data_model::nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PrivateSettlementAbortReasonV1,
        PrivateSettlementAbortReceiptV1, PrivateSettlementPoolGovernanceProjectionV1,
        PrivateSettlementPoolStateV1,
    };
    use std::cell::Cell;

    impl PrivateSettlementFileSidecarStoreV1 {
        /// Model the successful verification of a synthetic provisional fixture.
        /// Only the verifier's result is supplied. Admission still constructs
        /// the key and records the verdict through its ordinary bounded memory.
        pub(in crate::private_settlement) fn assume_admission_verified_for_prepare_test(
            &self,
            material: &PrivateSettlementProvisionalLegMaterialV1,
            height: u64,
        ) {
            self.verify_live_provisional_proof_v1(
                material,
                *material.manifest.network_id.as_bytes(),
                height,
                || ProvisionalProofVerdictV1::Verified,
            )
            .expect("successful synthetic verification");
        }
    }

    /// Distinct verifier inputs of one upload, one per `number`.
    fn numbered_input(
        material: &PrivateSettlementProvisionalLegMaterialV1,
        genesis: [u8; 32],
        number: u64,
    ) -> Hash {
        let mut material = material.clone();
        material.statement.anchor_epoch = number;
        provisional_proof_verifier_input_v1(&material, genesis).expect("verifier input")
    }

    /// Publish a precheck's admission as if its proof had verified; the
    /// fixture proofs are synthetic.
    fn publish_assumed_verified(
        admission: PrivateSettlementProvisionalAdmissionV1<'_>,
        material: &PrivateSettlementProvisionalLegMaterialV1,
    ) -> Result<PrivateSettlementSidecarStoreOutcomeV1, PrivateSettlementSidecarStoreErrorV1> {
        PrivateSettlementVerifiedProvisionalUploadV1::assume_verified_for_store_tests(
            admission,
            material.clone(),
            11,
        )
        .publish()
    }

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
        aligned_upload_anchored(false)
    }

    /// As [`aligned_upload`], but with `unretained_anchor` the statement and
    /// delta anchor at `other_head`'s root, at the head's epoch, which
    /// committed state does not retain. Every digest, byte count and
    /// certificate is rebound to it, so the material stays structurally valid
    /// and only the anchor gate refuses it.
    fn aligned_upload_anchored(unretained_anchor: bool) -> AlignedUploadV1 {
        aligned_upload_from(sidecar_fixture(), unretained_anchor)
    }

    /// As [`aligned_upload_anchored`], aligning `restricted` itself.
    ///
    /// Use it to build another upload of the same bundle: each fixture call
    /// draws a fresh auditor encryption key (ML-KEM key generation hedges with
    /// OS entropy), so the audit policy digest, and with it the bundle id,
    /// differ between calls. Alignment keeps the bundle id.
    fn aligned_upload_from(
        restricted: SidecarFixtureV1,
        unretained_anchor: bool,
    ) -> AlignedUploadV1 {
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
        align_restricted_to_head(restricted, governance, pool, other_head, unretained_anchor)
    }

    /// As [`aligned_upload_from`], but extending the head of `committed`'s pool instead of a
    /// head bootstrapped under `restricted`'s own governance. The upload's pool, head and pool
    /// governance digest are then `committed`'s; `governance` keeps the projection of
    /// `restricted`'s own governance.
    fn aligned_upload_extending(
        restricted: SidecarFixtureV1,
        committed: &AlignedUploadV1,
    ) -> AlignedUploadV1 {
        let governance = PrivateSettlementPoolGovernanceProjectionV1::from_restricted(
            &restricted.pool_governance,
        )
        .expect("fixture governance projection");
        align_restricted_to_head(
            restricted,
            governance,
            committed.pool.clone(),
            committed.other_head.clone(),
            false,
        )
    }

    /// Rebind `restricted` to anchor at `pool`'s head, or at `other_head`'s root when
    /// `unretained_anchor`, and re-sign its availability certificate.
    fn align_restricted_to_head(
        mut restricted: SidecarFixtureV1,
        governance: PrivateSettlementPoolGovernanceProjectionV1,
        pool: PrivateSettlementPoolStateV1,
        other_head: PrivateSettlementPoolStateV1,
        unretained_anchor: bool,
    ) -> AlignedUploadV1 {
        let anchor_root = if unretained_anchor {
            other_head.root()
        } else {
            pool.root()
        };
        let payload = &mut restricted.sidecar.payload;
        payload.statement.anchor_epoch = pool.epoch();
        payload.statement.anchor_root = anchor_root;
        payload.delta.anchor_epoch = pool.epoch();
        payload.delta.anchor_root = anchor_root;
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

    /// A World holding `pool` under the upload's governance, with the epoch-1
    /// governance origin root that State startup requires of every governed
    /// pool, so a `State` opened on it validates.
    fn world_with_pool(
        upload: &AlignedUploadV1,
        pool: PrivateSettlementPoolStateV1,
    ) -> (World, PrivateSettlementPoolKeyV1) {
        let retained = [(pool.epoch(), pool.root())];
        world_with_head_and_roots(upload, pool, &retained)
    }

    /// A World holding `head` under the upload's governance and retaining exactly `retained`.
    fn world_with_head_and_roots(
        upload: &AlignedUploadV1,
        pool: PrivateSettlementPoolStateV1,
        retained: &[(u64, iroha_data_model::privacy::PrivacyRootV1)],
    ) -> (World, PrivateSettlementPoolKeyV1) {
        let mut world = World::default();
        let key = PrivateSettlementPoolKeyV1::new(pool.route(), pool.pool_id())
            .expect("fixture pool key");
        for &(epoch, root) in retained {
            world.private_settlement_roots.insert(
                PrivateSettlementRootKeyV1 {
                    pool: key,
                    epoch,
                    root,
                },
                PrivateSettlementRootProvenanceV1::Governance {
                    governance_digest: upload.governance.governance_digest,
                    admitted_at_height: upload.governance.lifecycle.activation_height,
                },
            );
        }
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

    /// The verification step's answer for a stand-in verifier.
    fn verdict(proof_verifies: bool) -> Result<(), PrivateSettlementSidecarStoreErrorV1> {
        if proof_verifies {
            Ok(())
        } else {
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        }
    }

    /// Run admission with counting stand-ins for the precheck and the verifier.
    ///
    /// `precheck` is `Ok(())` or the precheck's refusal.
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
                verdict(proof_verifies)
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

    /// `upload`'s pool after one foreign three-output append, labelled `epochs`
    /// epochs past the upload's anchor. Only the epoch distance matters to the window.
    fn head_past_the_anchor(upload: &AlignedUploadV1, epochs: u64) -> PrivateSettlementPoolStateV1 {
        let successor = upload
            .pool
            .successor(&[
                iroha_data_model::privacy::PrivacyCommitmentV1::new([0xA1; 32]),
                iroha_data_model::privacy::PrivacyCommitmentV1::new([0xA2; 32]),
                iroha_data_model::privacy::PrivacyCommitmentV1::new([0xA3; 32]),
            ])
            .expect("foreign append");
        PrivateSettlementPoolStateV1 {
            epoch: upload.pool.epoch() + epochs,
            root: successor.root,
            tree_size: successor.tree_size,
            leaf: successor.leaf,
            ommers: successor.ommers,
            ..upload.pool.clone()
        }
    }

    #[test]
    fn upload_anchored_behind_the_head_is_admitted_only_inside_the_window() {
        use iroha_data_model::nexus::PRIVATE_SETTLEMENT_ANCHOR_WINDOW_EPOCHS_V1 as W;

        let upload = aligned_upload();
        let anchor = (upload.pool.epoch(), upload.pool.root());
        for epochs in [1, W] {
            let head = head_past_the_anchor(&upload, epochs);
            let retained = [anchor, (head.epoch(), head.root())];
            let (world, _) = world_with_head_and_roots(&upload, head, &retained);
            assert_eq!(
                admit_counting(&world, &upload.material, Ok(()), true),
                (Ok(()), 1, 1),
                "an anchor {epochs} epochs behind the head is inside the window"
            );
        }
        let head = head_past_the_anchor(&upload, W + 1);
        let retained = [anchor, (head.epoch(), head.root())];
        let (world, _) = world_with_head_and_roots(&upload, head, &retained);
        assert_eq!(
            admit_counting(&world, &upload.material, Ok(()), true),
            (
                Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                0,
                0
            ),
            "an anchor more than the window behind the head is refused"
        );
        let head = head_past_the_anchor(&upload, 1);
        let retained = [(head.epoch(), head.root())];
        let (world, _) = world_with_head_and_roots(&upload, head, &retained);
        assert_eq!(
            admit_counting(&world, &upload.material, Ok(()), true),
            (
                Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                0,
                0
            ),
            "an anchor the pool does not retain is refused inside the window"
        );
    }

    #[test]
    fn account_upload_authenticates_the_funding_path_even_after_an_append() {
        use crate::private_settlement::state::settlement_namespace_v1;
        use iroha_core_privacy::privacy_engines::proof_managed_accumulator::private_settlement_funding_path_v1;
        use iroha_data_model::{
            nexus::account_bridge::PrivateSettlementFundingRootV1, privacy::PrivacyCommitmentV1,
        };

        // Isolate the World gate. The restricted statement and its proof
        // are checked separately at admission.
        let upload = aligned_upload();
        let pool = &upload.pool;
        let commitment = PrivacyCommitmentV1::new([0x31; 32]);
        let append = private_settlement_funding_path_v1(
            settlement_namespace_v1(pool.pool_id()).unwrap(),
            pool.tree_size,
            pool.leaf,
            &pool.ommers,
            pool.root(),
            commitment,
        )
        .expect("append at the original cut");
        let mut material = upload.material.clone();
        let funding = PrivateSettlementFundingRootV1 {
            batch_digest: Hash::new([0x41]),
            commitment,
            retirement_nonce: [0x42; 32],
            position: append.position,
            path: append.path,
            root: append.root,
        };
        material.statement.account_funding = Some(funding);
        material.delta.account_batch_digest = Some(funding.batch_digest);
        let head = head_past_the_anchor(&upload, 1);
        let retained = [(pool.epoch(), pool.root()), (head.epoch(), head.root())];
        let (mut world, key) = world_with_head_and_roots(&upload, head, &retained);
        assert!(committed_state_entitles_upload_v1(&world.view(), &material));
        let mut changed = material.clone();
        changed.statement.account_funding.as_mut().unwrap().path[0][0] ^= 1;
        assert!(!committed_state_entitles_upload_v1(&world.view(), &changed));
        world.private_settlement_outputs.insert(
            PrivateSettlementOutputKeyV1 {
                pool: key,
                commitment,
            },
            PrivateSettlementOutputRecordV1 {
                reference: prior_reference(b"prior funding commitment"),
                encrypted_output: material.delta.encrypted_outputs[0].clone(),
            },
        );
        assert!(!committed_state_entitles_upload_v1(
            &world.view(),
            &material
        ));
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
            "a leg must anchor at a retained root of its pool"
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

        let mut future_anchor = upload.material.clone();
        future_anchor.statement.anchor_epoch = future_anchor.statement.anchor_epoch.wrapping_add(1);
        let (world, _) = world_with_pool(&upload, upload.pool.clone());
        let (result, prechecks, verifications) =
            admit_counting(&world, &future_anchor, Ok(()), true);
        assert!(result.is_err(), "an anchor past the head is refused");
        assert_eq!((prechecks, verifications), (0, 0));

        // The same refusal with every digest rebound to an unretained root at
        // the head's epoch: shape validation passes, so only the anchor gate refuses.
        let bound = aligned_upload_anchored(true);
        bound
            .material
            .validate()
            .expect("a rebound unretained anchor is well formed");
        assert_ne!(
            bound.material.statement.anchor_root,
            upload.material.statement.anchor_root
        );
        let (bound_world, _) = world_with_pool(&bound, bound.pool.clone());
        assert_eq!(
            admit_counting(&bound_world, &bound.material, Ok(()), true),
            (
                Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                0,
                0
            ),
            "only a retained root of the pool anchors a spend"
        );

        let (mut output_world, key) = world_with_pool(&upload, upload.pool.clone());
        output_world.private_settlement_outputs.insert(
            PrivateSettlementOutputKeyV1 {
                pool: key,
                commitment: upload.material.statement.output_commitments[0],
            },
            PrivateSettlementOutputRecordV1 {
                reference: prior_reference(b"prior output bundle"),
                encrypted_output: upload.material.delta.encrypted_outputs[0].clone(),
            },
        );
        assert_eq!(
            admit_counting(&output_world, &upload.material, Ok(()), true),
            (
                Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                0,
                0
            ),
            "a finalized output commitment cannot be created again"
        );
    }

    #[test]
    fn exact_durable_retry_is_verified_again_and_refused_when_its_proof_fails() {
        let upload = aligned_upload();
        let (world, _) = world_with_pool(&upload, upload.pool.clone());
        let temp = tempfile::tempdir().expect("temporary parent");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("durable-retry"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("store");
        // A record whose proof was never verified here: on disk it is
        // indistinguishable from one that was.
        assert_eq!(
            store.store_provisional_unverified_for_tests(upload.material.clone(), 11),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        for proof_verifies in [false, true] {
            let verifications = Cell::new(0_usize);
            let admission = admit_provisional_upload_with_v1(
                &world.view(),
                &upload.material,
                || store.precheck_provisional_admission_v1(&upload.material, 11),
                || {
                    verifications.set(verifications.get() + 1);
                    verdict(proof_verifies)
                },
            );
            assert_eq!(
                verifications.get(),
                1,
                "an exact durable retry runs the verifier"
            );
            match admission {
                Ok(admission) => {
                    assert!(proof_verifies);
                    assert!(admission.already_durable());
                    assert_eq!(
                        publish_assumed_verified(admission, &upload.material),
                        Ok(PrivateSettlementSidecarStoreOutcomeV1::AlreadyStored)
                    );
                }
                Err(error) => {
                    assert!(!proof_verifies);
                    assert_eq!(error, PrivateSettlementSidecarStoreErrorV1::InvalidSidecar);
                }
            }
        }
    }

    #[test]
    fn exact_durable_retries_share_one_verification_per_verifier_input() {
        let upload = aligned_upload();
        let (world, _) = world_with_pool(&upload, upload.pool.clone());
        let temp = tempfile::tempdir().expect("temporary parent");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("shared-verification"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("store");
        assert_eq!(
            store.store_provisional_unverified_for_tests(upload.material.clone(), 11),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        let runs = Cell::new(0_usize);
        let admit = |store: &PrivateSettlementFileSidecarStoreV1, height| {
            admit_provisional_upload_with_v1(
                &world.view(),
                &upload.material,
                || {
                    store
                        .precheck_provisional_admission_v1(&upload.material, height)
                        .map(|admission| admission.already_durable())
                },
                || {
                    store.verify_live_provisional_proof_v1(
                        &upload.material,
                        [7; 32],
                        height,
                        || {
                            runs.set(runs.get() + 1);
                            ProvisionalProofVerdictV1::Verified
                        },
                    )
                },
            )
        };
        for height in [11, 11, 11, 12, 12] {
            assert_eq!(
                admit(&store, height),
                Ok(true),
                "an exact durable retry is admitted"
            );
        }
        // A committed block between two retries changes no verifier input.
        assert_eq!(runs.get(), 1);
        drop(store);
        // The record on disk never stands in for a verification: the reopened
        // store has the record but no verdict, so it runs the verifier again.
        let reopened = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("shared-verification"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("reopened store");
        assert_eq!(admit(&reopened, 12), Ok(true));
        assert_eq!(runs.get(), 2);
    }

    /// The window is decided at every request, so a remembered verdict never
    /// admits an intent that is no longer live, and a request that was too
    /// early leaves nothing behind that could refuse the live one.
    #[test]
    fn a_verdict_answers_every_live_height_and_no_other() {
        let upload = aligned_upload();
        let manifest = &upload.material.manifest;
        let (first, last) = (manifest.authority_context_height, manifest.expiry_height);
        assert!(first > 0 && first < last);
        let temp = tempfile::tempdir().expect("temporary parent");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("live-window"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("store");
        let runs = Cell::new(0_usize);
        let verify = |height, verdict| {
            store.verify_live_provisional_proof_v1(&upload.material, [7; 32], height, || {
                runs.set(runs.get() + 1);
                verdict
            })
        };
        let refused = Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar);
        // A member behind the context height refuses, runs nothing and
        // remembers nothing.
        assert_eq!(
            verify(first - 1, ProvisionalProofVerdictV1::Verified),
            refused
        );
        assert_eq!(runs.get(), 0);
        for height in [first, first + 1, last] {
            assert_eq!(verify(height, ProvisionalProofVerdictV1::Verified), Ok(()));
        }
        assert_eq!(runs.get(), 1, "one run answers every live height");
        assert_eq!(
            verify(last + 1, ProvisionalProofVerdictV1::Verified),
            refused,
            "a remembered verdict does not extend the window"
        );
        assert_eq!(runs.get(), 1);
    }

    #[test]
    fn a_proof_refusal_holds_at_every_live_height() {
        let upload = aligned_upload();
        let first = upload.material.manifest.authority_context_height;
        let temp = tempfile::tempdir().expect("temporary parent");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("refused-proof"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("store");
        let runs = Cell::new(0_usize);
        for height in [first, first + 1] {
            assert_eq!(
                store.verify_live_provisional_proof_v1(&upload.material, [7; 32], height, || {
                    runs.set(runs.get() + 1);
                    ProvisionalProofVerdictV1::Refused
                }),
                Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
            );
        }
        assert_eq!(runs.get(), 1);
    }

    #[test]
    fn concurrent_identical_verifications_run_the_verifier_once_and_share_its_verdict() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        };
        let upload = aligned_upload();
        let temp = tempfile::tempdir().expect("temporary parent");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("concurrent-verification"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("store");
        let input =
            provisional_proof_verifier_input_v1(&upload.material, [7; 32]).expect("verifier input");
        let runs = AtomicUsize::new(0);
        let (store, runs) = (&store, &runs);
        let (started, started_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let first = scope.spawn(move || {
                store.verify_provisional_proof_once_v1(input, || {
                    runs.fetch_add(1, Ordering::SeqCst);
                    started.send(()).expect("report the running verification");
                    release_rx.recv().expect("release the verification");
                    ProvisionalProofVerdictV1::Verified
                })
            });
            started_rx.recv().expect("the first verification runs");
            // Seven identical requests arrive while it runs; none reaches
            // the verifier and none waits for it.
            let retries = (0..7)
                .map(|_| {
                    scope.spawn(move || {
                        store.verify_provisional_proof_once_v1(input, || {
                            runs.fetch_add(1, Ordering::SeqCst);
                            ProvisionalProofVerdictV1::Verified
                        })
                    })
                })
                .collect::<Vec<_>>();
            for retry in retries {
                assert_eq!(
                    retry.join().expect("identical request"),
                    Err(PrivateSettlementSidecarStoreErrorV1::AdmissionPending)
                );
            }
            release.send(()).expect("finish the verification");
            assert_eq!(first.join().expect("first verification"), Ok(()));
        });
        // Their retries share the remembered verdict without running the
        // stand-in, which would refuse.
        for _ in 0..7 {
            assert_eq!(
                store.verify_provisional_proof_once_v1(input, || {
                    runs.fetch_add(1, Ordering::SeqCst);
                    ProvisionalProofVerdictV1::Refused
                }),
                Ok(())
            );
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn priced_prepare_memory_accepts_only_complete_positive_verdicts_within_the_store_bound() {
        let temp = tempfile::tempdir().unwrap();
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("priced-memory"),
            PrivateSettlementSidecarStoreConfigV1::new(1, 1 << 30).unwrap(),
        )
        .unwrap();
        let first = Hash::new(b"first");
        let second = Hash::new(b"second");
        assert!(!store.has_verified_priced_proofs_v1(first));
        for verdict in [
            ProvisionalProofVerdictV1::Faulted,
            ProvisionalProofVerdictV1::Refused,
        ] {
            assert!(
                store
                    .verify_provisional_proof_once_v1(first, || {
                        assert!(!store.has_verified_priced_proofs_v1(first));
                        verdict
                    })
                    .is_err()
            );
            assert!(!store.has_verified_priced_proofs_v1(first));
        }
        assert_eq!(store.priced_prepare_proof_hits_v1(), 0);
        store
            .verify_provisional_proof_once_v1(second, || ProvisionalProofVerdictV1::Verified)
            .unwrap();
        assert!(store.has_verified_priced_proofs_v1(second));
        store
            .verify_provisional_proof_once_v1(first, || ProvisionalProofVerdictV1::Verified)
            .unwrap();
        assert!(!store.has_verified_priced_proofs_v1(second));
        assert!(store.has_verified_priced_proofs_v1(first));
        assert_eq!(store.priced_prepare_proof_hits_v1(), 2);
    }

    #[test]
    fn verification_memory_keeps_definitive_verdicts_within_its_bound_and_forgets_faults() {
        let upload = aligned_upload();
        let temp = tempfile::tempdir().expect("temporary parent");
        let config = PrivateSettlementSidecarStoreConfigV1::new(1, 1 << 30)
            .expect("one-record store configuration");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("verification-bound"),
            config,
        )
        .expect("store");
        let input = |number: u64| numbered_input(&upload.material, [7; 32], number);
        let runs = Cell::new(0_usize);
        let verify = |number: u64, verdict: ProvisionalProofVerdictV1| {
            store.verify_provisional_proof_once_v1(input(number), || {
                runs.set(runs.get() + 1);
                verdict
            })
        };
        let refused = Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar);

        // A refusal is remembered as a refusal.
        assert_eq!(verify(11, ProvisionalProofVerdictV1::Refused), refused);
        assert_eq!(verify(11, ProvisionalProofVerdictV1::Verified), refused);
        assert_eq!(runs.get(), 1);
        // A local resource limit or invariant fault refuses once, each with
        // its own error, and is not remembered.
        assert_eq!(
            verify(12, ProvisionalProofVerdictV1::ResourceExhausted),
            Err(PrivateSettlementSidecarStoreErrorV1::VerificationResourceExhausted)
        );
        assert_eq!(
            verify(12, ProvisionalProofVerdictV1::Faulted),
            Err(PrivateSettlementSidecarStoreErrorV1::VerificationFault)
        );
        assert_eq!(verify(12, ProvisionalProofVerdictV1::Verified), Ok(()));
        assert_eq!(runs.get(), 4);
        // One record's worth of verdicts: input 12 displaced input 11.
        assert_eq!(verify(11, ProvisionalProofVerdictV1::Verified), Ok(()));
        assert_eq!(runs.get(), 5);
        // At most one record's worth of verifications run at once.
        assert_eq!(
            store.verify_provisional_proof_once_v1(input(13), || {
                assert_eq!(
                    verify(14, ProvisionalProofVerdictV1::Verified),
                    Err(PrivateSettlementSidecarStoreErrorV1::AdmissionPending)
                );
                ProvisionalProofVerdictV1::Verified
            }),
            Ok(())
        );
        assert_eq!(runs.get(), 5);
        // A verifier that unwinds leaves no running entry behind.
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            store.verify_provisional_proof_once_v1(input(15), || panic!("verifier fault"))
        }));
        assert!(unwound.is_err());
        assert_eq!(verify(15, ProvisionalProofVerdictV1::Verified), Ok(()));
        assert_eq!(runs.get(), 6);
    }

    /// A remembered verdict is looked up before the running limit: with every
    /// verification slot busy, a remembered positive verdict still admits and
    /// a remembered refusal still refuses, while only an input with no
    /// remembered verdict is pending. Once a slot is free, that input is
    /// verified afresh.
    #[test]
    fn remembered_verdicts_answer_while_every_verification_slot_is_busy() {
        let upload = aligned_upload();
        let temp = tempfile::tempdir().expect("temporary parent");
        let config = PrivateSettlementSidecarStoreConfigV1::new(2, 1 << 30)
            .expect("two-record store configuration");
        let store =
            PrivateSettlementFileSidecarStoreV1::open(temp.path().join("busy-slots"), config)
                .expect("store");
        let input = |number: u64| numbered_input(&upload.material, [7; 32], number);
        let runs = Cell::new(0_usize);
        let verify = |number: u64, verdict: ProvisionalProofVerdictV1| {
            store.verify_provisional_proof_once_v1(input(number), || {
                runs.set(runs.get() + 1);
                verdict
            })
        };
        let refused = Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar);

        assert_eq!(verify(11, ProvisionalProofVerdictV1::Verified), Ok(()));
        assert_eq!(verify(12, ProvisionalProofVerdictV1::Refused), refused);
        assert_eq!(runs.get(), 2);
        // Inputs 13 and 14 occupy both slots while the inner requests run.
        let outer = store.verify_provisional_proof_once_v1(input(13), || {
            let inner = store.verify_provisional_proof_once_v1(input(14), || {
                // The stand-ins would answer the other way if they ran.
                assert_eq!(verify(11, ProvisionalProofVerdictV1::Refused), Ok(()));
                assert_eq!(verify(12, ProvisionalProofVerdictV1::Verified), refused);
                assert_eq!(
                    verify(15, ProvisionalProofVerdictV1::Verified),
                    Err(PrivateSettlementSidecarStoreErrorV1::AdmissionPending)
                );
                ProvisionalProofVerdictV1::Verified
            });
            assert_eq!(inner, Ok(()));
            ProvisionalProofVerdictV1::Verified
        });
        assert_eq!(outer, Ok(()));
        assert_eq!(runs.get(), 2, "no stand-in ran while every slot was busy");
        // The pending input was not remembered and now verifies afresh.
        assert_eq!(verify(15, ProvisionalProofVerdictV1::Verified), Ok(()));
        assert_eq!(runs.get(), 3);
    }

    /// From the native verifier's result to the store's error. An invalid
    /// proof is the remembered deterministic refusal; a resource limit and an
    /// invariant fault each keep their own error and are not remembered, so
    /// the same verifier input verifies on a retry. The settlement results
    /// fed in here are those that `iroha_core_privacy`'s
    /// `opened_row_faults_keep_their_class_and_the_same_proof_verifies_after_them`
    /// and `opened_row_results_map_to_a_resource_limit_a_local_fault_or_an_invalid_proof`
    /// produce from faults raised inside the verifier's opened-row callback.
    #[test]
    fn verifier_results_reach_the_store_as_refusal_resource_limit_or_fault() {
        let upload = aligned_upload();
        let temp = tempfile::tempdir().expect("temporary parent");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("verifier-results"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("store");
        let verify = |number: u64, result: Result<(), AtomicPrivateSettlementProofErrorV1>| {
            let input = numbered_input(&upload.material, [7; 32], number);
            store.verify_provisional_proof_once_v1(input, || provisional_proof_verdict_v1(result))
        };

        assert_eq!(
            verify(11, Err(AtomicPrivateSettlementProofErrorV1::ResourceLimit)),
            Err(PrivateSettlementSidecarStoreErrorV1::VerificationResourceExhausted)
        );
        assert_eq!(verify(11, Ok(())), Ok(()));
        assert_eq!(
            verify(
                12,
                Err(AtomicPrivateSettlementProofErrorV1::ProverInvariant)
            ),
            Err(PrivateSettlementSidecarStoreErrorV1::VerificationFault)
        );
        assert_eq!(verify(12, Ok(())), Ok(()));
        assert_eq!(
            verify(13, Err(AtomicPrivateSettlementProofErrorV1::InvalidProof)),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        assert_eq!(
            verify(13, Ok(())),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar),
            "an invalid proof stays refused for its verifier input"
        );
    }

    #[test]
    fn prepare_recognizes_only_a_completed_positive_verdict_for_the_exact_input() {
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let manifest = &fixture.sidecar.manifest;
        let payload = &fixture.sidecar.payload;
        let genesis = *manifest.network_id.as_bytes();
        let temp = tempfile::tempdir().expect("temporary parent");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("prepare-verification"),
            PrivateSettlementSidecarStoreConfigV1::new(1, 1 << 30).expect("one remembered verdict"),
        )
        .expect("store");
        let seen = |height| store.admission_verified_proof_v1(manifest, payload, genesis, height);
        let input = provisional_proof_verifier_input_v1(&material, genesis).expect("proof input");
        let other_input = numbered_input(&material, genesis, u64::MAX);

        for stop in [
            ProvisionalProofVerdictV1::ResourceExhausted,
            ProvisionalProofVerdictV1::Faulted,
        ] {
            assert!(
                store
                    .verify_provisional_proof_once_v1(input, || stop)
                    .is_err()
            );
            assert!(!seen(12));
        }
        assert_eq!(
            store.verify_provisional_proof_once_v1(input, || ProvisionalProofVerdictV1::Refused),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        assert!(!seen(12), "a remembered refusal is not a verification");
        // The bound of one verdict forgets that refusal.
        store
            .verify_provisional_proof_once_v1(other_input, || ProvisionalProofVerdictV1::Verified)
            .expect("another input");
        assert!(!seen(12), "another input's verdict is not this one's");
        store
            .verify_provisional_proof_once_v1(input, || {
                assert!(!seen(12), "in-flight verification has no verdict");
                ProvisionalProofVerdictV1::Verified
            })
            .expect("positive admission verdict");
        assert!(seen(12), "certification preserves the exact proof input");
        // Blocks committed between the share and the vote change no input.
        let (first, last) = (manifest.authority_context_height, manifest.expiry_height);
        assert!(first < last);
        assert!([first, first + 1, last].into_iter().all(seen));
        assert!(!seen(first - 1), "before the authority context");
        assert!(!seen(last + 1), "after expiry");
        let mut other_genesis = genesis;
        other_genesis[0] ^= 1;
        assert!(!store.admission_verified_proof_v1(manifest, payload, other_genesis, 12));
        let mut other = payload.clone();
        other.proof[0] ^= 1;
        assert!(!store.admission_verified_proof_v1(manifest, &other, genesis, 12));
        other.proof[0] ^= 1;
        other.statement.anchor_epoch ^= 1;
        assert!(!store.admission_verified_proof_v1(manifest, &other, genesis, 12));
        assert_eq!(manifest.proof_intent(), material.manifest.proof_intent());
        assert!(
            !store.admission_verified_proof_v1(&material.manifest, payload, genesis, 12),
            "an equal intent never replaces validation of the certified manifest"
        );
        store
            .verify_provisional_proof_once_v1(other_input, || ProvisionalProofVerdictV1::Verified)
            .expect("another input");
        assert!(!seen(12), "eviction also applies to Prepare");
    }

    #[test]
    fn verifier_input_covers_every_verifier_argument_except_the_height() {
        let material = aligned_upload().material;
        let base = provisional_proof_verifier_input_v1(&material, [7; 32]).expect("input");
        assert_eq!(
            provisional_proof_verifier_input_v1(&material, [7; 32]),
            Ok(base)
        );
        let mut other_proof = material.clone();
        other_proof.proof[0] ^= 1;
        let mut other_statement = material.clone();
        other_statement.statement.anchor_epoch =
            other_statement.statement.anchor_epoch.wrapping_add(1);
        let mut other_intent = material.clone();
        other_intent.manifest.bundle_id = Hash::new(b"another bundle");
        for (label, other) in [
            (
                "genesis",
                provisional_proof_verifier_input_v1(&material, [8; 32]),
            ),
            (
                "proof",
                provisional_proof_verifier_input_v1(&other_proof, [7; 32]),
            ),
            (
                "statement",
                provisional_proof_verifier_input_v1(&other_statement, [7; 32]),
            ),
            (
                "intent",
                provisional_proof_verifier_input_v1(&other_intent, [7; 32]),
            ),
        ] {
            assert_ne!(other.expect("input"), base, "{label}");
        }
    }

    #[test]
    fn only_relation_and_proof_failures_are_definitive_refusals() {
        use crate::privacy_engines::atomic_private_settlement::AtomicPrivateSettlementRelationErrorV1;
        assert_eq!(
            provisional_proof_verdict_v1(Ok(())),
            ProvisionalProofVerdictV1::Verified
        );
        for error in [
            AtomicPrivateSettlementProofErrorV1::Relation(
                AtomicPrivateSettlementRelationErrorV1::NotLive,
            ),
            AtomicPrivateSettlementProofErrorV1::InvalidProof,
        ] {
            assert_eq!(
                provisional_proof_verdict_v1(Err(error)),
                ProvisionalProofVerdictV1::Refused
            );
        }
        assert_eq!(
            provisional_proof_verdict_v1(Err(AtomicPrivateSettlementProofErrorV1::ResourceLimit)),
            ProvisionalProofVerdictV1::ResourceExhausted
        );
        for error in [
            AtomicPrivateSettlementProofErrorV1::ProverInvariant,
            AtomicPrivateSettlementProofErrorV1::SelfVerification,
            AtomicPrivateSettlementProofErrorV1::RandomnessUnavailable,
            AtomicPrivateSettlementProofErrorV1::UnhealthyRandomness,
        ] {
            assert_eq!(
                provisional_proof_verdict_v1(Err(error)),
                ProvisionalProofVerdictV1::Faulted
            );
        }
    }

    #[test]
    fn publication_takes_only_its_own_reservation() {
        let upload = aligned_upload();
        let retention = upload.material.availability_body.retention_until_height;
        let temp = tempfile::tempdir().expect("temporary parent");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            temp.path().join("reservation-owner"),
            PrivateSettlementSidecarStoreConfigV1::default(),
        )
        .expect("store");
        assert_eq!(
            store.store_provisional_unverified_for_tests(upload.material.clone(), 11),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        // An admission granted while the record was durable holds nothing.
        let durable = store
            .precheck_provisional_admission_v1(&upload.material, 11)
            .expect("exact durable retry");
        assert!(durable.already_durable());
        let concurrent_retry = store
            .precheck_provisional_admission_v1(&upload.material, 11)
            .expect("second durable retry");
        // A retry had no growth or sponsor reservation. It cannot resurrect
        // the record after retention, even if the store has room.
        assert_eq!(store.prune(retention + 1).expect("prune past retention"), 1);
        assert_eq!(
            publish_assumed_verified(concurrent_retry, &upload.material),
            Err(PrivateSettlementSidecarStoreErrorV1::Unavailable)
        );
        let reserved = store
            .precheck_provisional_admission_v1(&upload.material, 11)
            .expect("new admission after removal");
        assert!(!reserved.already_durable());
        // The stale admission cannot write over the other one's reservation.
        assert_eq!(
            publish_assumed_verified(durable, &upload.material),
            Err(PrivateSettlementSidecarStoreErrorV1::AdmissionPending)
        );
        assert_eq!(
            publish_assumed_verified(reserved, &upload.material),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
    }

    #[test]
    fn committed_abort_refuses_new_custody_for_its_bundle_before_any_work() {
        let upload = aligned_upload();
        let (open_world, _) = world_with_pool(&upload, upload.pool.clone());
        assert_eq!(
            admit_counting(&open_world, &upload.material, Ok(()), true),
            (Ok(()), 1, 1),
            "the same head admits the leg while the bundle has no terminal row"
        );
        let manifest_digest = upload
            .material
            .manifest
            .manifest_digest()
            .expect("provisional manifest digest");
        // An early abort leaves the pool head unchanged; one naming another
        // final manifest of the same bundle refuses this variant too.
        for (label, named_manifest) in [
            ("this manifest", manifest_digest),
            ("another variant", Hash::new(b"another final manifest")),
        ] {
            let (mut world, _) = world_with_pool(&upload, upload.pool.clone());
            world.private_settlement_aborts.insert(
                upload.material.manifest.bundle_id,
                PrivateSettlementAbortReceiptV1 {
                    version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                    network_id: upload.material.manifest.network_id,
                    bundle_id: upload.material.manifest.bundle_id,
                    manifest_digest: named_manifest,
                    finalized_height: 11,
                    reason: PrivateSettlementAbortReasonV1::ParticipantRejected,
                },
            );
            assert_eq!(
                admit_counting(&world, &upload.material, Ok(()), true),
                (
                    Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                    0,
                    0
                ),
                "an abort naming {label}"
            );
        }
    }

    #[test]
    fn the_write_recheck_refuses_a_bundle_aborted_after_admission() {
        use crate::{kura::Kura, query::store::LiveQueryStore, state::State};
        use iroha_model_base::chain::ChainId;
        let upload = aligned_upload();
        let material = &upload.material;
        let state_at = |world, network_id| {
            State::new_with_chain_and_network_id_for_testing(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
                ChainId::from("private-settlement-upload-recheck"),
                network_id,
            )
        };
        let (open_world, _) = world_with_pool(&upload, upload.pool.clone());
        let open = state_at(open_world, material.manifest.network_id);
        assert_eq!(
            recheck_private_settlement_provisional_upload_v1(&open.view(), material),
            Ok(())
        );

        // The abort commits after admission released its view: the fresh
        // view at the write refuses the upload.
        let (mut aborted_world, _) = world_with_pool(&upload, upload.pool.clone());
        aborted_world.private_settlement_aborts.insert(
            material.manifest.bundle_id,
            PrivateSettlementAbortReceiptV1 {
                version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                network_id: material.manifest.network_id,
                bundle_id: material.manifest.bundle_id,
                manifest_digest: material
                    .manifest
                    .manifest_digest()
                    .expect("provisional manifest digest"),
                finalized_height: 12,
                reason: PrivateSettlementAbortReasonV1::ParticipantRejected,
            },
        );
        let aborted = state_at(aborted_world, material.manifest.network_id);
        assert_eq!(
            recheck_private_settlement_provisional_upload_v1(&aborted.view(), material),
            Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible)
        );

        // A view of another network refuses as admission does.
        let other_network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(Hash::prehashed([0x5A; 32])),
        );
        assert_ne!(other_network, material.manifest.network_id);
        let (world, _) = world_with_pool(&upload, upload.pool.clone());
        let foreign = state_at(world, other_network);
        assert_eq!(
            recheck_private_settlement_provisional_upload_v1(&foreign.view(), material),
            Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible)
        );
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

    fn other_leg_material() -> PrivateSettlementProvisionalLegMaterialV1 {
        provisional_material_fixture(&sidecar_fixture_with_threshold_and_ordinal(1, 1))
    }

    #[test]
    fn store_precheck_passes_only_exact_durable_retries_and_refuses_conflicts() {
        // One fixture yields both the aligned upload and, unaligned, another
        // upload of the same bundle leg (see `aligned_upload_from`).
        let fixture = sidecar_fixture();
        let same_leg = provisional_material_fixture(&fixture);
        let upload = aligned_upload_from(fixture, false);
        let config = PrivateSettlementSidecarStoreConfigV1::default()
            .with_sponsor_quota(1, 1 << 30)
            .expect("one-record sponsor quota");
        let temp = tempfile::tempdir().expect("temporary parent");
        let store = PrivateSettlementFileSidecarStoreV1::open(temp.path().join("precheck"), config)
            .expect("store");
        let admission = store
            .precheck_provisional_admission_v1(&upload.material, 11)
            .expect("empty store admits");
        assert!(!admission.already_durable());
        // The write takes over the reservation its own admission holds.
        assert_eq!(
            publish_assumed_verified(admission, &upload.material),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        for height in [11, 12] {
            assert!(
                store
                    .precheck_provisional_admission_v1(&upload.material, height)
                    .expect("an exact retry passes the precheck")
                    .already_durable(),
                "an exact retry at height {height} holds no reservation"
            );
        }
        // Same digest, different material outside the digest.
        let mut substituted = upload.material.clone();
        substituted.manifest.expiry_height += 1;
        assert_eq!(
            substituted.availability_body.payload_digest,
            upload.material.availability_body.payload_digest
        );
        assert_eq!(
            store
                .precheck_provisional_admission_v1(&substituted, 11)
                .err(),
            Some(PrivateSettlementSidecarStoreErrorV1::Conflict)
        );
        // A different upload for the same bundle leg, from a sponsor at its
        // quota: identity is decided before capacity.
        assert_eq!(
            (same_leg.manifest.bundle_id, same_leg.statement.leg_ordinal),
            (
                upload.material.manifest.bundle_id,
                upload.material.statement.leg_ordinal
            ),
            "the variant names the stored bundle leg"
        );
        assert_ne!(
            same_leg.availability_body.payload_digest,
            upload.material.availability_body.payload_digest
        );
        assert_eq!(
            store.precheck_provisional_admission_v1(&same_leg, 11).err(),
            Some(PrivateSettlementSidecarStoreErrorV1::Conflict)
        );
        // Another leg by the same sponsor meets its one-record quota.
        let other_leg = other_leg_material();
        assert_eq!(
            other_leg.manifest.sponsor(),
            upload.material.manifest.sponsor()
        );
        assert_eq!(
            store
                .precheck_provisional_admission_v1(&other_leg, 11)
                .err(),
            Some(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded)
        );
    }

    #[test]
    fn store_precheck_reserves_quota_and_the_last_slot_while_a_proof_verifies() {
        let upload = aligned_upload();
        let other_leg = other_leg_material();
        let mut other_sponsor = other_leg.clone();
        // `AtomicPrivateSettlementV1::new` sets the sponsor and its carried policy together
        // (`specs/account_id_commitment.md` section 6.2).
        other_sponsor.manifest = iroha_data_model::nexus::AtomicPrivateSettlementV1::new(
            other_leg.manifest.version,
            other_leg.manifest.network_id,
            other_leg.manifest.bundle_id,
            other_leg.manifest.authority_context_height,
            other_leg.manifest.expiry_height,
            AccountId::new(
                KeyPair::from_seed(vec![0xEE; 32], Algorithm::Ed25519)
                    .public_key()
                    .clone(),
            ),
            None,
            other_leg.manifest.public_fee_intent.clone(),
            other_leg.manifest.fee_intent_digest,
            other_leg.manifest.reimbursement_terms_commitment,
            other_leg.manifest.reimbursement_leg_ordinal,
            other_leg.manifest.legs.clone(),
        );
        assert_ne!(
            other_sponsor.manifest.sponsor(),
            upload.material.manifest.sponsor()
        );
        let temp = tempfile::tempdir().expect("temporary parent");

        let config = PrivateSettlementSidecarStoreConfigV1::default()
            .with_sponsor_quota(1, 1 << 30)
            .expect("one-record sponsor quota");
        let store = PrivateSettlementFileSidecarStoreV1::open(temp.path().join("sponsor"), config)
            .expect("store");
        let held = store
            .precheck_provisional_admission_v1(&upload.material, 11)
            .expect("first admission reserves");
        // A concurrent identical request is not verified a second time.
        assert_eq!(
            store
                .precheck_provisional_admission_v1(&upload.material, 11)
                .err(),
            Some(PrivateSettlementSidecarStoreErrorV1::AdmissionPending)
        );
        // The reservation counts against the sponsor's one-record quota.
        assert_eq!(
            store
                .precheck_provisional_admission_v1(&other_leg, 11)
                .err(),
            Some(PrivateSettlementSidecarStoreErrorV1::SponsorQuotaExceeded)
        );
        // A refused verification drops the admission and frees the slot.
        drop(held);
        let released = store
            .precheck_provisional_admission_v1(&other_leg, 11)
            .expect("released reservation");
        assert!(!released.already_durable());
        drop(released);

        // Two sponsors racing for the last global slot: only one reserves it.
        let config =
            PrivateSettlementSidecarStoreConfigV1::new(1, 1 << 30).expect("one-record store");
        let store = PrivateSettlementFileSidecarStoreV1::open(temp.path().join("global"), config)
            .expect("store");
        let held = store
            .precheck_provisional_admission_v1(&upload.material, 11)
            .expect("first admission reserves the last slot");
        assert_eq!(
            store
                .precheck_provisional_admission_v1(&other_sponsor, 11)
                .err(),
            Some(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded)
        );
        assert_eq!(
            publish_assumed_verified(held, &upload.material),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
        assert_eq!(
            store
                .precheck_provisional_admission_v1(&other_sponsor, 11)
                .err(),
            Some(PrivateSettlementSidecarStoreErrorV1::CapacityExceeded),
            "the slot is now held by the durable record, counted once"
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
            let admission = store.precheck_provisional_admission_v1(&upload.material, 11);
            assert_eq!(
                admission.as_ref().map(|_| ()).map_err(|error| *error),
                expected,
                "{label} byte budget"
            );
            // The write applies the identical bound under the admission's own
            // reservation, counting the record once, so the two never disagree.
            let written = match admission {
                Ok(admission) => publish_assumed_verified(admission, &upload.material),
                Err(_) => store.store_provisional_unverified_for_tests(upload.material.clone(), 11),
            };
            assert_eq!(
                written.map(|_| ()),
                expected,
                "{label} byte budget at write"
            );
        }
    }

    /// A provisional share whose capsule is falsely labelled with another class than its
    /// policy revision fixes is refused by the shared material check before the committed-state
    /// entitlement, the store precheck and the proof, so no quota or capacity is reserved, no
    /// record is written and no verdict is recorded. The capsule's ciphertext is sized for the
    /// false class and every dependent digest and byte count is rebound, so only the class
    /// differs. The same rebinding with the policy's own class is admitted after one precheck
    /// and one verification, and a capsule of the policy's class sized for another class is
    /// refused at the same boundary for its ciphertext.
    #[test]
    fn provisional_share_of_a_relabelled_capsule_class_reserves_and_verifies_nothing() {
        use crate::{
            kura::Kura,
            private_settlement::sidecar_store::tests::{
                other_capsule_padding, provisional_record_len, rebind_provisional_capsule,
                relabel_capsule,
            },
            query::store::LiveQueryStore,
            state::State,
        };
        use iroha_data_model::nexus::{
            PrivateSettlementCapsulePaddingV1, PrivateSettlementValidationError,
        };
        use iroha_model_base::chain::ChainId;

        let upload = aligned_upload();
        let (world, _) = world_with_pool(&upload, upload.pool.clone());
        let class = upload.material.audit_policy.body.capsule_padding;
        let other = other_capsule_padding(class);
        let rebound = |label, ciphertext_class: PrivateSettlementCapsulePaddingV1| {
            let mut material = upload.material.clone();
            relabel_capsule(&mut material.audit_capsule, ciphertext_class);
            material.audit_capsule.padding = label;
            rebind_provisional_capsule(&mut material);
            material
        };

        // Accepted edge: the rebinding with the policy's class reproduces the upload.
        let same = rebound(class, class);
        assert_eq!(same, upload.material);
        assert_eq!(admit_counting(&world, &same, Ok(()), true), (Ok(()), 1, 1));

        let refused = (
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar),
            0,
            0,
        );
        let relabelled = rebound(other, other);
        assert_eq!(
            relabelled.audit_capsule.ciphertext.len(),
            other.ciphertext_bytes()
        );
        assert_eq!(
            relabelled.validate(),
            Err(PrivateSettlementValidationError::AuditCapsulePaddingPolicyMismatch)
        );
        assert_eq!(
            admit_counting(&world, &relabelled, Ok(()), true),
            refused,
            "a relabelled class is refused before the precheck and the proof"
        );
        let oversized = rebound(class, other);
        assert_eq!(
            oversized.validate(),
            Err(PrivateSettlementValidationError::InvalidAuditCapsuleCiphertext)
        );
        assert_eq!(admit_counting(&world, &oversized, Ok(()), true), refused);

        // Against a store whose byte budget admits exactly one record of the upload: the
        // refusal writes nothing and reserves nothing, so the upload still fits afterwards.
        let total = provisional_record_len(&upload.material, 11)
            + super::super::PRIVATE_SETTLEMENT_SIDECAR_GROWTH_RESERVE_BYTES_V1;
        let temp = tempfile::tempdir().expect("temporary parent");
        let root = temp.path().join("relabelled-share");
        let store = PrivateSettlementFileSidecarStoreV1::open(
            &root,
            PrivateSettlementSidecarStoreConfigV1::new(4, total).expect("bounded store config"),
        )
        .expect("store");
        let files = || {
            let mut names = std::fs::read_dir(&root)
                .expect("store directory")
                .map(|entry| entry.expect("entry").file_name())
                .collect::<Vec<_>>();
            names.sort();
            names
        };
        let empty = files();
        let state = State::new_with_chain_and_network_id_for_testing(
            world_with_pool(&upload, upload.pool.clone()).0,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from("private-settlement-relabelled-share"),
            upload.material.manifest.network_id,
        );
        assert_eq!(
            admit_private_settlement_provisional_upload_v1(
                &state.view(),
                &store,
                relabelled.clone(),
                11
            )
            .map(|_| ()),
            Err(PrivateSettlementSidecarStoreErrorV1::InvalidSidecar)
        );
        assert_eq!(files(), empty, "a refused share writes nothing");
        let admission = store
            .precheck_provisional_admission_v1(&upload.material, 11)
            .expect("the refusal reserved nothing");
        assert_eq!(
            publish_assumed_verified(admission, &upload.material),
            Ok(PrivateSettlementSidecarStoreOutcomeV1::Stored)
        );
    }

    /// Fresh admission refuses a self-consistent audit policy whose digest differs from the
    /// committed governance revision of the pool, before the store precheck and the proof.
    /// Both substitutes share the committed revision's lineage (data space, policy id, revision
    /// and key epoch): one fixes another class, the other the same class under a fresh auditor
    /// encryption key. Each is admitted under its own committed governance.
    #[test]
    fn substituted_policy_body_is_refused_before_precheck_and_proof() {
        use crate::private_settlement::sidecar_store::tests::{
            other_capsule_padding, sidecar_fixture_with_padding,
        };
        use iroha_data_model::nexus::PrivateSettlementAuditPolicyV1;

        let committed = aligned_upload();
        let (_, committed_key) = world_with_pool(&committed, committed.pool.clone());
        let committed_policy = &committed.material.audit_policy;
        let class = committed_policy.body.capsule_padding;
        let lineage = |policy: &PrivateSettlementAuditPolicyV1| {
            (
                policy.body.dataspace_id,
                policy.body.policy_id,
                policy.body.revision,
                policy.body.key_epoch,
            )
        };
        for (label, substitute) in [
            (
                "another class",
                aligned_upload_from(
                    sidecar_fixture_with_padding(other_capsule_padding(class)),
                    false,
                ),
            ),
            ("the same class", aligned_upload()),
        ] {
            let policy = &substitute.material.audit_policy;
            assert_eq!(lineage(policy), lineage(committed_policy), "{label}");
            assert_ne!(
                policy.policy_digest, committed_policy.policy_digest,
                "{label}"
            );
            substitute
                .material
                .validate()
                .expect("a self-consistent substitute");
            let (mut world, key) = world_with_pool(&substitute, substitute.pool.clone());
            assert_eq!(key, committed_key, "{label}");
            assert_eq!(
                admit_counting(&world, &substitute.material, Ok(()), true),
                (Ok(()), 1, 1),
                "{label}: admitted under its own governance"
            );
            world
                .private_settlement_governance
                .insert(key, committed.governance.clone());
            assert_eq!(
                admit_counting(&world, &substitute.material, Ok(()), true),
                (
                    Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                    0,
                    0
                ),
                "{label}: refused under the committed revision"
            );
        }
    }

    /// Fresh admission refuses, at the audit policy digest binding of the committed governance,
    /// a self-consistent substitute policy on an upload that extends the committed head of the
    /// pool. The World is the committed upload's, unlike the substitute's own pool in
    /// `substituted_policy_body_is_refused_before_precheck_and_proof`, so the pool's governance
    /// digest and every head, replay and asset binding gate admit the substitute. Admission
    /// reports every refusal as `NotAdmissible`. A control pins this refusal to the binding: it
    /// changes only the projection's audit policy digest to the substitute's, which entitles the
    /// same upload in the same World. No chain holds that control projection, whose governance
    /// digest commits to the committed policy; it only isolates the field.
    #[test]
    fn substitute_extending_the_committed_head_is_refused_at_the_policy_digest_binding() {
        use crate::private_settlement::{
            sidecar_store::tests::{other_capsule_padding, sidecar_fixture_with_padding},
            state::PrivateSettlementStateErrorV1,
        };

        let committed = aligned_upload();
        let (world, key) = world_with_pool(&committed, committed.pool.clone());
        assert_eq!(
            admit_counting(&world, &committed.material, Ok(()), true),
            (Ok(()), 1, 1),
            "the committed upload is admitted"
        );
        let committed_policy = &committed.material.audit_policy;
        let committed_statement = &committed.material.statement;
        let class = committed_policy.body.capsule_padding;
        let other = other_capsule_padding(class);
        assert_ne!(other, class);
        for (label, padding) in [("another class", other), ("the same class", class)] {
            let fixture = sidecar_fixture_with_padding(padding);
            let substitute = aligned_upload_extending(fixture, &committed);
            let material = &substitute.material;
            let policy = &material.audit_policy;
            assert_eq!(policy.body.capsule_padding, padding, "{label}");
            material.validate().expect("a self-consistent substitute");
            assert_ne!(
                policy.policy_digest, committed_policy.policy_digest,
                "{label}"
            );
            assert_eq!(
                (
                    &policy.body.dataspace_id,
                    &policy.body.policy_id,
                    &policy.body.revision,
                    &policy.body.key_epoch,
                    &policy.body.activation_height,
                    &policy.body.retirement_height,
                ),
                (
                    &committed_policy.body.dataspace_id,
                    &committed_policy.body.policy_id,
                    &committed_policy.body.revision,
                    &committed_policy.body.key_epoch,
                    &committed_policy.body.activation_height,
                    &committed_policy.body.retirement_height,
                ),
                "{label}: the committed revision's lineage and lifetime"
            );
            let statement = &material.statement;
            assert_eq!(
                (
                    &statement.route,
                    &statement.pool_id,
                    &statement.asset_binding_commitment,
                    &statement.anchor_epoch,
                    &statement.anchor_root,
                    &material.manifest.authority_context_height,
                ),
                (
                    &committed_statement.route,
                    &committed_statement.pool_id,
                    &committed_statement.asset_binding_commitment,
                    &committed_statement.anchor_epoch,
                    &committed_statement.anchor_root,
                    &committed.material.manifest.authority_context_height,
                ),
                "{label}: anchored at the committed head of the same pool"
            );
            assert_eq!(
                admit_counting(&world, material, Ok(()), true),
                (
                    Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                    0,
                    0
                ),
                "{label}: refused under the committed governance"
            );
            let height = material.manifest.authority_context_height;
            assert_eq!(
                committed
                    .governance
                    .validate_against_policy_at(policy, height),
                Err(PrivateSettlementStateErrorV1::PoolGovernance),
                "{label}"
            );
            let mut naming_substitute = committed.governance.clone();
            naming_substitute.audit_policy_digest = policy.policy_digest;
            assert_eq!(
                naming_substitute.validate_against_policy_at(policy, height),
                Ok(()),
                "{label}: only the audit policy digest differs"
            );
            let (mut control, _) = world_with_pool(&committed, committed.pool.clone());
            control
                .private_settlement_governance
                .insert(key, naming_substitute);
            assert_eq!(
                admit_counting(&control, material, Ok(()), true),
                (Ok(()), 1, 1),
                "{label}: entitled once the projection names its policy digest"
            );
        }
    }

    /// A World holding the upload's pool whose network mask in force permits only the class
    /// of the upload's audit policy (`permitted`), or every class but it.
    fn world_with_class_mask(upload: &AlignedUploadV1, permitted: bool) -> World {
        use iroha_data_model::parameter::Parameter;
        let (mut world, _) = world_with_pool(upload, upload.pool.clone());
        let mut policy = PrivateSettlementPolicyV1::protocol_default();
        let all = policy.current_limits.capsule_padding_classes;
        let class = upload.material.audit_policy.body.capsule_padding;
        let bit = (0..4_u8)
            .map(|bit| 1_u8 << bit)
            .find(|bit| {
                let mut probe = policy.current_limits;
                probe.capsule_padding_classes = *bit;
                probe.permits_padding(class)
            })
            .expect("every class has one mask bit");
        policy.current_limits.capsule_padding_classes = if permitted { bit } else { all & !bit };
        assert_eq!(policy.current_limits.permits_padding(class), permitted);
        world
            .set_parameter_for_testing(Parameter::Custom(
                policy.to_custom_parameter().expect("policy parameter"),
            ))
            .expect("install the network mask");
        world
    }

    /// The class of the upload's audit policy, which committed governance authenticates by
    /// digest, entitles no new custody while the network mask in force excludes it: fresh
    /// admission refuses before the store precheck and the proof, and the pre-write recheck
    /// refuses at its own view. The same material on a World whose mask permits only that
    /// class is admitted after one precheck and one verification. Only the mask differs.
    #[test]
    fn policy_class_outside_the_mask_in_force_entitles_no_new_custody() {
        use crate::{kura::Kura, query::store::LiveQueryStore, state::State};
        use iroha_model_base::chain::ChainId;
        let upload = aligned_upload();
        let material = &upload.material;
        assert_eq!(
            material.audit_capsule.padding,
            material.audit_policy.body.capsule_padding
        );
        assert_eq!(
            admit_counting(
                &world_with_class_mask(&upload, true),
                material,
                Ok(()),
                true
            ),
            (Ok(()), 1, 1)
        );
        assert_eq!(
            admit_counting(
                &world_with_class_mask(&upload, false),
                material,
                Ok(()),
                true
            ),
            (
                Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible),
                0,
                0
            ),
            "an excluded policy class is refused before the store precheck and the proof"
        );

        // The write recheck reads the mask at its own fresh view.
        let state_at = |world| {
            State::new_with_chain_and_network_id_for_testing(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
                ChainId::from("private-settlement-upload-class-mask"),
                material.manifest.network_id,
            )
        };
        assert_eq!(
            recheck_private_settlement_provisional_upload_v1(
                &state_at(world_with_class_mask(&upload, true)).view(),
                material
            ),
            Ok(())
        );
        assert_eq!(
            recheck_private_settlement_provisional_upload_v1(
                &state_at(world_with_class_mask(&upload, false)).view(),
                material
            ),
            Err(PrivateSettlementSidecarStoreErrorV1::NotAdmissible)
        );
    }
}
