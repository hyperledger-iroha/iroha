//! Bounded operational Prepare/Commit voting for private settlement.
//!
//! The retained consensus key can sign only a phase body produced by the
//! committee verifier or by the read-only complete-barrier check. Prepare
//! returns only after the exact transition is durably staged. Commit requires
//! a locally durable Prepare QC and never writes world state.
//!
//! The same key signs a priced Prepare body only after the priced committee
//! check (`crate::private_swap::committee`) passed and the store staged its
//! result with the shared evidence. For priced Commit the committed
//! registration supplies both Prepare certificates. A member without
//! matching local custody refuses to vote.
//! TODO: peer repair for missing priced custody.

use super::{
    committee::{PrivateSettlementCommitteeErrorV1, prepare_private_settlement_leg_v1},
    global_state::{
        PrivateSettlementLockLookupV1, PrivateSettlementStagedLockKeyV1,
        PrivateSettlementStagedLockRecordV1,
        validate_private_settlement_prepare_lock_registration_v1,
    },
    protocol::{
        sign_private_settlement_phase_vote_v1, validate_private_settlement_prepare_barrier_v1,
    },
    sidecar_store::PrivateSettlementFileSidecarStoreV1,
};
use crate::{
    private_swap::{
        availability::{
            PricedAvailabilityRequestV1, PricedAvailabilityShareV1, PricedPrepareEvidenceV1,
        },
        committee::{
            PricedCommitteeRefusalV1, PricedPrepareRequestV1, PricedVerifiedLegKeysV1,
            verify_stored_priced_prepare_v1,
        },
        planner::{PrivateSwapLedgerReadV1, exact_priced_lock_keys_v1},
        protocol::{sign_priced_phase_vote_v1, verify_priced_prepare_barrier_v1},
        transport::PricedPrepareV1,
    },
    state::{
        State, StateView,
        private_swap_execution::{PricedCommitteeViewV1, ViewPrivateSwapLedgerV1},
    },
};
use iroha_crypto::{Hash, KeyPair};
use iroha_data_model::nexus::{
    AtomicPrivateSettlementV1, PricedBundleIdV1, PricedBundleStateV1, PricedPhaseVoteV1,
    PrivateSettlementPhaseBodyV1, PrivateSettlementPhaseCertificateV1, PrivateSettlementPhaseV1,
    PrivateSettlementPhaseVoteV1, PrivateSettlementPrepareBarrierV1,
};
use iroha_model_base::peer::PeerId;
use std::fmt;
use thiserror::Error;

/// Uniform redacted failure for operational participant-phase requests.
///
/// The Prepare vote returns [`PrivateSettlementCommitteeErrorV1`] instead,
/// which keeps the class of a proof verifier that stopped before judging.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("private-settlement phase request rejected")]
pub struct PrivateSettlementPhaseErrorV1;

/// Runtime-only bounded signer for participant Prepare and Commit votes.
#[derive(Clone)]
pub struct PrivateSettlementPhaseSignerV1 {
    key_pair: KeyPair,
    peer_id: PeerId,
}

impl fmt::Debug for PrivateSettlementPhaseSignerV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateSettlementPhaseSignerV1")
            .field("peer_id", &self.peer_id)
            .finish_non_exhaustive()
    }
}

impl PrivateSettlementPhaseSignerV1 {
    /// Retain one node-owned committee key behind the bounded capability.
    ///
    /// The key votes in its own suite: BLS-normal, or deterministic ML-DSA-65.
    ///
    /// # Errors
    ///
    /// Rejects a key outside the committee suites.
    pub fn new(key_pair: KeyPair) -> Result<Self, PrivateSettlementPhaseErrorV1> {
        if iroha_data_model::nexus::PrivateSettlementCommitteeSuiteV1::of_key(key_pair.public_key())
            .is_none()
        {
            return Err(PrivateSettlementPhaseErrorV1);
        }
        let peer_id = PeerId::from(key_pair.public_key().clone());
        Ok(Self { key_pair, peer_id })
    }

    /// Public identity of the retained node key.
    #[must_use]
    pub fn peer_id(&self) -> &PeerId {
        &self.peer_id
    }

    /// Independently verify the current WSV and fsync-stage before signing Prepare.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSettlementCommitteeErrorV1::Rejected`], one redacted
    /// rejection, for any request, WSV, proof, audit, availability,
    /// committee-membership, or persistence failure. A native proof verifier
    /// that stopped on a local resource limit or a local invariant or profile
    /// fault before it judged the proof returns
    /// [`PrivateSettlementCommitteeErrorV1::VerifierResourceLimit`] or
    /// [`PrivateSettlementCommitteeErrorV1::VerifierFault`]. No vote is signed
    /// on any error, and a verifier stop stages nothing, so a later request
    /// for the same leg verifies again.
    pub fn prepare_vote(
        &self,
        state: &StateView<'_>,
        store: &PrivateSettlementFileSidecarStoreV1,
        manifest: &AtomicPrivateSettlementV1,
        payload_digest: Hash,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementPhaseVoteV1, PrivateSettlementCommitteeErrorV1> {
        manifest
            .validate()
            .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)?;
        let state_height = u64::try_from(state.height())
            .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)?;
        if state_height != authoritative_height
            || manifest.network_id != state.network_id
            || authoritative_height < manifest.authority_context_height
            || authoritative_height > manifest.expiry_height
        {
            return Err(PrivateSettlementCommitteeErrorV1::Rejected);
        }
        // The committee authenticates the manifest and the live committee
        // against the same sidecar it uses for verification.
        let body = prepare_private_settlement_leg_v1(
            state,
            store,
            payload_digest,
            &self.peer_id,
            manifest,
            authoritative_height,
        )?;
        let manifest_digest = manifest
            .manifest_digest()
            .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)?;
        if body.phase != PrivateSettlementPhaseV1::Prepare
            || body.bundle_id != manifest.bundle_id
            || body.manifest_digest != manifest_digest
        {
            return Err(PrivateSettlementCommitteeErrorV1::Rejected);
        }
        self.sign(body)
            .map_err(|_| PrivateSettlementCommitteeErrorV1::Rejected)
    }

    /// Verify the two proofs, reread the live heads and policy, persist both
    /// objects and only then promise their joint availability. The request
    /// contains no final certificate digests.
    ///
    /// The proofs are checked on the committed view at `authoritative_height`
    /// without holding it. The second view is the one committed when the
    /// check ends, at that height or a later one. Every predicate that reads
    /// State or the committed height runs again on it, so a block that lands
    /// during verification does not refuse a request that is still valid.
    ///
    /// # Errors
    ///
    /// Refuses stale, unauthorized, malformed or unavailable material. A
    /// verifier stop retains its resource or fault classification.
    pub fn priced_availability_share(
        &self,
        state: &State,
        store: &PrivateSettlementFileSidecarStoreV1,
        upload: &PricedAvailabilityRequestV1<'_>,
        authoritative_height: u64,
    ) -> Result<PricedAvailabilityShareV1, PrivateSettlementCommitteeErrorV1> {
        self.priced_availability_share_between(state, store, upload, authoritative_height, || {})
    }

    /// [`Self::priced_availability_share`] with an observation point between
    /// the two committed views. Production passes no work here.
    pub(crate) fn priced_availability_share_between(
        &self,
        state: &State,
        store: &PrivateSettlementFileSidecarStoreV1,
        upload: &PricedAvailabilityRequestV1<'_>,
        authoritative_height: u64,
        between: impl FnOnce(),
    ) -> Result<PricedAvailabilityShareV1, PrivateSettlementCommitteeErrorV1> {
        let refused = PrivateSettlementCommitteeErrorV1::Rejected;
        let (checked, admission, verified) = {
            let snapshot = state.view();
            if u64::try_from(snapshot.height()).ok() != Some(authoritative_height) {
                return Err(refused);
            }
            let view =
                PricedCommitteeViewV1::read(&snapshot, authoritative_height).ok_or(refused)?;
            let checked = upload.checked_body(&view, &self.peer_id)?;
            upload.check_head(&view)?;
            let admission = store
                .admit_priced_material_v1(upload, checked.body())
                .map_err(|_| refused)?;
            let verified = checked.verify_proofs(&view)?;
            (checked, admission, verified)
        };
        between();
        let snapshot = state.view();
        let committed = u64::try_from(snapshot.height())
            .ok()
            .filter(|height| *height >= authoritative_height)
            .ok_or(refused)?;
        let view = PricedCommitteeViewV1::read(&snapshot, committed).ok_or(refused)?;
        checked.recheck(&view)?;
        admission.persist().map_err(|_| refused)?;
        let share = checked.body().sign_after_custody(&self.key_pair)?;
        if let Some(verified) = verified {
            store.remember_priced_proofs_v1(verified);
        }
        Ok(share)
    }

    /// Verify the final priced availability certificate and local approvals
    /// against a committed view. Resolve the policy, capsule and both proofs
    /// exclusively from custody, then stage the exact transition before signing.
    ///
    /// # Errors
    ///
    /// Refuses any missing or mismatched evidence. A verifier stop retains
    /// its resource or fault classification. No error produces a vote.
    pub fn priced_prepare_vote(
        &self,
        state: &StateView<'_>,
        store: &PrivateSettlementFileSidecarStoreV1,
        prepare: PricedPrepareV1,
        authoritative_height: u64,
    ) -> Result<PricedPhaseVoteV1, PrivateSettlementCommitteeErrorV1> {
        let refused = PrivateSettlementCommitteeErrorV1::Rejected;
        if u64::try_from(state.height()).ok() != Some(authoritative_height) {
            return Err(refused);
        }
        let view = PricedCommitteeViewV1::read(state, authoritative_height).ok_or(refused)?;
        // Validate the sponsor-bound intent before any lookup. Never let a
        // caller select a shared file independently of its own payment.
        let PricedPrepareV1 {
            manifest,
            authorities,
            leg_ordinal: ordinal,
            approvals,
            availability,
        } = prepare;
        manifest.validate().map_err(|_| refused)?;
        let bundle = manifest.intent.bundle_id.0;
        let body = &availability.body;
        let leg = manifest.legs.get(usize::from(ordinal)).ok_or(refused)?;
        if body.local.bundle_id != bundle
            || body.local.leg_ordinal != ordinal
            || body.local.payload_digest != leg.payload_digest
            || body.shared_evidence_digest != manifest.shared_evidence_digest
            || approvals.is_empty()
            || approvals.len() > iroha_data_model::nexus::PRIVATE_SETTLEMENT_MAX_AUDITORS_V1
        {
            return Err(refused);
        }
        let (local, capsule, policy) = store
            .priced_local_for_prepare_v1(&manifest.intent, body)
            .map_err(|_| refused)?;
        let shared = store
            .priced_shared_evidence_v1(body.shared_evidence_digest)
            .map_err(|_| refused)?
            .ok_or(refused)?;
        let request = PricedPrepareRequestV1 {
            manifest,
            authorities,
            leg_ordinal: ordinal,
            shared,
            local,
        };
        let evidence = PricedPrepareEvidenceV1 {
            policy,
            capsule,
            approvals,
            availability,
        };
        evidence.verify_for(&view, &self.peer_id, &request)?;
        let verified = verify_stored_priced_prepare_v1(&view, store, &self.peer_id, &request)
            .map_err(PricedCommitteeRefusalV1::redact)?;
        store
            .stage_priced_prepare_v1(&request.shared, &verified)
            .map_err(|_| refused)?;
        // This also covers retries after a previous vote and a stale index.
        let staged = store
            .staged_priced_prepare_v1(bundle, ordinal)
            .map_err(|_| refused)?
            .ok_or(refused)?;
        if !staged.same_result_as(&verified) {
            return Err(refused);
        }
        sign_priced_phase_vote_v1(*verified.prepare_body(), &self.key_pair).map_err(|_| refused)
    }

    /// Sign the outstanding Commit for a locally prepared leg of a live registration.
    ///
    /// The committed registration supplies the barrier and pinned authorities.
    /// No caller-supplied certificate or fresh admission policy can replace them.
    /// Both Prepare certificates and all locks must still match. State is read-only.
    /// Before signing, the signer marks the certified Prepare body as registered
    /// in the restricted journal and its inventory. This releases the sponsor's
    /// unbound quota for the leg once, without shortening retention.
    ///
    /// # Errors
    ///
    /// Returns a uniform refusal for a wrong height, absent or expired registration,
    /// invalid authority or barrier, recorded leg, or missing or changed custody.
    pub fn priced_commit_vote(
        &self,
        state: &StateView<'_>,
        store: &PrivateSettlementFileSidecarStoreV1,
        bundle_id: PricedBundleIdV1,
        leg_ordinal: u8,
        authoritative_height: u64,
    ) -> Result<PricedPhaseVoteV1, PrivateSettlementPhaseErrorV1> {
        let refused = PrivateSettlementPhaseErrorV1;
        if u64::try_from(state.height()).ok() != Some(authoritative_height) {
            return Err(refused);
        }
        let ledger = ViewPrivateSwapLedgerV1(state);
        let Some(PricedBundleStateV1::Registered(registration)) = ledger.priced_bundle(&bundle_id)
        else {
            return Err(refused);
        };
        let barrier = &registration.barrier;
        let intent = &barrier.manifest.intent;
        let slot = usize::from(leg_ordinal);
        if intent.bundle_id != bundle_id
            || intent.material.network_id != state.network_id
            || authoritative_height < registration.registered_at.height
            || authoritative_height > intent.material.expiry_height
            || !matches!(registration.recorded.get(slot), Some(None))
        {
            return Err(refused);
        }
        let authority = barrier.authority_for_leg(slot).map_err(|_| refused)?;
        if !authority.validators.contains(&self.peer_id) {
            return Err(refused);
        }
        verify_priced_prepare_barrier_v1(barrier).map_err(|_| refused)?;
        exact_priced_lock_keys_v1(&ledger, barrier).map_err(|_| refused)?;
        let staged = store
            .staged_priced_prepare_v1(bundle_id.0, leg_ordinal)
            .map_err(|_| refused)?
            .ok_or(refused)?;
        let address = barrier.manifest.shared_evidence_digest;
        let (held, digest) = store
            .priced_material_v1(bundle_id.0, leg_ordinal)
            .map_err(|_| refused)?;
        let shared = store
            .priced_shared_evidence_v1(address)
            .map_err(|_| refused)?
            .ok_or(refused)?;
        if staged.verified_at_height() > registration.registered_at.height
            || staged.prepare_body() != &barrier.prepares[slot].body
            || staged.keys() != &PricedVerifiedLegKeysV1::from(&barrier.deltas[slot])
            || staged.shared_evidence_digest() != address
            || staged.local_leg_digest() != digest
            || held.shared_evidence_digest != address
            || usize::try_from(held.shared_bytes).ok()
                != Some(norito::canonical_frame_len(&shared).map_err(|_| refused)?)
            || held.local.payload_digest != barrier.manifest.legs[slot].payload_digest
            || held.local.authority_digest != staged.prepare_body().authority_digest
            // The signed custody horizon extends beyond the settlement window.
            // A later admission policy cannot change an outstanding obligation.
            || held.local.retention_until_height <= intent.material.expiry_height
        {
            return Err(refused);
        }
        let body = barrier
            .expected_phase_body(slot, PrivateSettlementPhaseV1::Commit)
            .map_err(|_| refused)?;
        store
            .record_priced_registration_v1(&staged, &barrier.prepares[slot])
            .map_err(|_| refused)?;
        sign_priced_phase_vote_v1(body, &self.key_pair).map_err(|_| refused)
    }

    /// Verify the all-Prepare certified-body identity and local durable Prepare QC before Commit.
    ///
    /// This method only reads the restricted journal and cannot mutate the WSV.
    ///
    /// # Errors
    ///
    /// Returns one redacted rejection for incomplete, substituted, stale, or
    /// locally unprepared material.
    pub fn commit_vote(
        &self,
        state: &StateView<'_>,
        store: &PrivateSettlementFileSidecarStoreV1,
        payload_digest: Hash,
        barrier: &PrivateSettlementPrepareBarrierV1,
        authoritative_height: u64,
    ) -> Result<PrivateSettlementPhaseVoteV1, PrivateSettlementPhaseErrorV1> {
        validate_private_settlement_prepare_barrier_v1(barrier)
            .map_err(|_| PrivateSettlementPhaseErrorV1)?;
        let state_height =
            u64::try_from(state.height()).map_err(|_| PrivateSettlementPhaseErrorV1)?;
        if state_height != authoritative_height || barrier.manifest.network_id != state.network_id {
            return Err(PrivateSettlementPhaseErrorV1);
        }
        validate_private_settlement_prepare_lock_registration_v1(
            &state.world.private_settlement_staged_locks,
            &state.world.private_settlement_lock_counts,
            barrier,
            authoritative_height,
        )
        .map_err(|_| PrivateSettlementPhaseErrorV1)?;
        let body = store
            .commit_phase_body(payload_digest, &self.peer_id, barrier, authoritative_height)
            .map_err(|_| PrivateSettlementPhaseErrorV1)?;
        self.sign(body)
    }

    #[expect(
        clippy::large_types_passed_by_value,
        reason = "the complete phase body is transferred into the signed vote"
    )]
    fn sign(
        &self,
        body: PrivateSettlementPhaseBodyV1,
    ) -> Result<PrivateSettlementPhaseVoteV1, PrivateSettlementPhaseErrorV1> {
        sign_private_settlement_phase_vote_v1(body, &self.key_pair)
            .map_err(|_| PrivateSettlementPhaseErrorV1)
    }

    /// Verify and fsync one locally relevant aggregate phase certificate.
    ///
    /// Persisting the Prepare QC is a mandatory boundary before Commit signing.
    /// Persisting Commit evidence changes only the restricted journal and never WSV.
    ///
    /// # Errors
    ///
    /// Returns one redacted rejection for a substituted manifest, body, signer
    /// set, phase transition, or durable-store failure.
    pub fn persist_certificate(
        &self,
        store: &PrivateSettlementFileSidecarStoreV1,
        manifest: &AtomicPrivateSettlementV1,
        payload_digest: Hash,
        certificate: PrivateSettlementPhaseCertificateV1,
        authoritative_height: u64,
    ) -> Result<(), PrivateSettlementPhaseErrorV1> {
        store
            .validate_phase_manifest(
                payload_digest,
                &self.peer_id,
                manifest,
                authoritative_height,
            )
            .map_err(|_| PrivateSettlementPhaseErrorV1)?;
        match certificate.body.phase {
            PrivateSettlementPhaseV1::Prepare => {
                store.record_prepare_certificate(payload_digest, certificate, authoritative_height)
            }
            PrivateSettlementPhaseV1::Commit => {
                let prepared_bundle_digest = certificate.body.prepared_bundle_digest;
                store.record_commit_certificate(
                    payload_digest,
                    certificate,
                    prepared_bundle_digest,
                    authoritative_height,
                )
            }
        }
        .map_err(|_| PrivateSettlementPhaseErrorV1)
    }

    /// Persist the registered Prepare QC for this member's already-staged leg.
    ///
    /// Torii uses this for a Prepare QC handoff past the Prepare deadline and
    /// inside the Commit window: Commit votes are still collected there, and a
    /// Commit vote needs the member's own durable Prepare QC. A certificate is
    /// accepted only with the same certified body and authority catalog index
    /// as this leg's certificate in the live registered all-Prepare barrier,
    /// from any genuine signer subset or valid alternate encoding, and only
    /// while that barrier's complete lock set is live at this exact
    /// authenticated height. [`Self::persist_certificate`] then applies the
    /// ordinary checks: this member's own staged record and manifest, the
    /// expected body, the aggregate signature, expiry, and no conflicting
    /// certificate. No vote is produced.
    ///
    /// # Errors
    ///
    /// Returns the same redacted rejection as [`Self::persist_certificate`],
    /// also for an unregistered bundle, a manifest other than the registered
    /// one, a certificate whose body or authority catalog index differs from
    /// the registered certificate's, or a height other than the State height.
    pub fn persist_registered_prepare_certificate(
        &self,
        state: &StateView<'_>,
        store: &PrivateSettlementFileSidecarStoreV1,
        manifest: &AtomicPrivateSettlementV1,
        payload_digest: Hash,
        certificate: PrivateSettlementPhaseCertificateV1,
        authoritative_height: u64,
    ) -> Result<(), PrivateSettlementPhaseErrorV1> {
        let state_height =
            u64::try_from(state.height()).map_err(|_| PrivateSettlementPhaseErrorV1)?;
        if state_height != authoritative_height
            || manifest.network_id != state.network_id
            || certificate.body.phase != PrivateSettlementPhaseV1::Prepare
        {
            return Err(PrivateSettlementPhaseErrorV1);
        }
        let Some(PrivateSettlementStagedLockRecordV1::Bundle { barrier, .. }) =
            PrivateSettlementLockLookupV1::lock(
                &state.world.private_settlement_staged_locks,
                &PrivateSettlementStagedLockKeyV1::Bundle(manifest.bundle_id),
            )
        else {
            return Err(PrivateSettlementPhaseErrorV1);
        };
        // The request's own fields are compared with the typed row first, so a
        // mismatching submission costs no registration walk over the lock set.
        let registered = manifest
            .legs
            .iter()
            .position(|leg| leg.payload_digest == payload_digest)
            .and_then(|ordinal| barrier.prepare_certificates.get(ordinal))
            .ok_or(PrivateSettlementPhaseErrorV1)?;
        // Quorum-equivalent: the same certified body and authority index, from any
        // genuine signer subset. The store re-verifies the aggregate signature.
        if &barrier.manifest != manifest
            || registered.body != certificate.body
            || registered.authority_catalog_index != certificate.authority_catalog_index
        {
            return Err(PrivateSettlementPhaseErrorV1);
        }
        validate_private_settlement_prepare_lock_registration_v1(
            &state.world.private_settlement_staged_locks,
            &state.world.private_settlement_lock_counts,
            barrier,
            authoritative_height,
        )
        .map_err(|_| PrivateSettlementPhaseErrorV1)?;
        self.persist_certificate(
            store,
            manifest,
            payload_digest,
            certificate,
            authoritative_height,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::Algorithm;

    #[test]
    fn bounded_phase_signer_accepts_committee_suites_and_redacts_key_material() {
        for algorithm in [Algorithm::Ed25519, Algorithm::MlDsa87] {
            let other = KeyPair::from_seed(vec![0x41; 32], algorithm);
            assert!(
                matches!(
                    PrivateSettlementPhaseSignerV1::new(other),
                    Err(PrivateSettlementPhaseErrorV1)
                ),
                "{algorithm:?}"
            );
        }

        for algorithm in [Algorithm::BlsNormal, Algorithm::MlDsa] {
            let key = KeyPair::from_seed(vec![0x42; 32], algorithm);
            let peer_id = PeerId::from(key.public_key().clone());
            let signer = PrivateSettlementPhaseSignerV1::new(key).expect("committee signer");
            assert_eq!(signer.peer_id(), &peer_id);
            let debug = format!("{signer:?}");
            assert!(debug.contains("peer_id"));
            assert!(!debug.contains("private_key"));
        }
    }
}
