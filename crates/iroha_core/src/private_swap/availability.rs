//! Restricted custody for a priced payment. A share promises the local
//! payment and the shared price evidence through the governed retention height.
//! No availability certificate is an input to either content address.

use iroha_crypto::{Hash, KeyPair};
use iroha_data_model::nexus::{
    ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PRICED_PRIVATE_SETTLEMENT_LEGS_V1,
    PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1, PRIVATE_SETTLEMENT_MAX_PROOF_BYTES_V1,
    PRIVATE_SWAP_MAX_PROOF_BYTES_V1, PricedSettlementIntentV1,
    PrivateSettlementAuditApprovalBodyV1, PrivateSettlementAuditApprovalV1,
    PrivateSettlementAuditCapsuleV1, PrivateSettlementAuditPolicyV1,
    PrivateSettlementAuthorityCatalogV1, PrivateSettlementCommitteeAuthorityV1,
    PrivateSettlementMemberSignatureV1, PrivateSettlementPoolKeyV1,
    PrivateSettlementQuorumSignatureV1, PrivateSettlementSidecarAvailabilityBodyV1,
    SwapPoolConfigV1, priced_authority_for_leg_v1,
    private_settlement_sidecar_material_bytes_len_v1,
    private_settlement_sidecar_material_digest_v1, validate_priced_authority_catalog_v1,
    validate_private_settlement_authority_cryptography_v1,
};
use iroha_data_model::{NetworkId, privacy::PrivateSettlementValidityLimitsV1};
use iroha_model_base::peer::PeerId;
use norito::codec::{Decode, Encode};

use super::{
    auditor::priced_approval_body_v1,
    committee::{
        PricedCommitteeRefusalV1, PricedLocalLegV1, PricedPrepareRequestV1, PricedSharedEvidenceV1,
        check_priced_note_for_vote_v1, check_shared_terms_v1, framed_hash_v1, slot_zero_of_v1,
    },
    planner::PrivateSwapLedgerReadV1,
    protocol::{Apx1PrivateSwapProofSystemV1, verify_private_swap_proof_v1},
};
use crate::{
    privacy_engines::atomic_private_settlement::verify_priced_private_settlement_intent_v1,
    private_settlement::{
        PrivateSettlementCommitteeErrorV1 as Error,
        state::PrivateSettlementPoolGovernanceExtV1 as _,
    },
    state::private_swap_execution::PricedCommitteeViewV1,
};

const SIGNATURE_DOMAIN: &[u8] =
    b"iroha:nexus:priced-private-settlement:availability-signature:v1\0";
const CERTIFICATE_DOMAIN: &[u8] =
    b"iroha:nexus:priced-private-settlement:availability-certificate:v1\0";

/// Only the native availability check below can mint this local verification.
pub(crate) struct VerifiedPricedProofsV1(Hash);

impl VerifiedPricedProofsV1 {
    /// Consume a successful check after the second live view and durable admission.
    pub(crate) fn into_key(self) -> Hash {
        self.0
    }
}

/// The two addresses cover every byte of both wires, their public statements
/// and the restricted delta. They must be computed from the actual objects,
/// never copied from a certificate or a manifest. The remaining arguments
/// bind the validator's identity and the exact native verifier inputs.
///
/// The committed height is not an input. APX1 compares no heights, and APZ1
/// reads the height only for the live window `context <= H <= expiry` of the
/// intent, which is not part of either transcript. Availability and Prepare
/// both check that window against their own committed view before the
/// verification memory is consulted, so a verdict recorded at one height stays
/// exact at every later height of the same window.
pub(super) fn priced_proof_key_v1(
    member: &PeerId,
    network_id: &NetworkId,
    intent: &PricedSettlementIntentV1,
    config: &SwapPoolConfigV1,
    shared: Hash,
    local: Hash,
) -> Option<Hash> {
    // Fixed-width fields only. Encoding failure disables reuse.
    let member = Hash::new(norito::encode_canonical(member).ok()?);
    let intent = Hash::new(norito::encode_canonical(intent).ok()?);
    let config = Hash::new(norito::encode_canonical(config).ok()?);
    Some(Hash::new_from_chunks(&[
        b"iroha:nexus:priced-private-settlement:verified-apx1-apz1:v1\0".as_slice(),
        member.as_ref(),
        network_id.as_bytes(),
        intent.as_ref(),
        config.as_ref(),
        shared.as_ref(),
        local.as_ref(),
    ]))
}

/// The certificate-free request for a single committee. It contains no other
/// leg's ciphertext capsule, proof, audit policy or approvals.
#[derive(Clone, Copy)]
pub struct PricedAvailabilityRequestV1<'a> {
    /// Terms fixed before the two payments are proved.
    pub intent: &'a PricedSettlementIntentV1,
    /// Both routes' authority declarations.
    pub authorities: &'a PrivateSettlementAuthorityCatalogV1,
    /// Price proof and the two public payment statements.
    pub shared: &'a PricedSharedEvidenceV1,
    /// This committee's payment statement, proof and delta.
    pub local: &'a PricedLocalLegV1,
    /// This committee's encrypted capsule.
    pub capsule: &'a PrivateSettlementAuditCapsuleV1,
    /// Restricted policy committed by this note pool.
    pub policy: &'a PrivateSettlementAuditPolicyV1,
}

/// Both addresses and exact canonical lengths under one retention promise.
/// The embedded local fields are never independently signed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::PricedAvailabilityBodyV1")]
pub struct PricedAvailabilityBodyV1 {
    /// Payment metadata, including the inclusive retention height for both objects.
    pub local: PrivateSettlementSidecarAvailabilityBodyV1,
    /// Address of the common APX1 evidence.
    pub shared_evidence_digest: Hash,
    /// Exact canonical length of the common evidence.
    pub shared_bytes: u32,
}

/// One member's signature, issued after persisting both objects.
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::PricedAvailabilityShareV1")]
pub struct PricedAvailabilityShareV1 {
    /// Signed body.
    pub body: PricedAvailabilityBodyV1,
    /// Committee member.
    pub signer: PeerId,
    /// Signature over the priced custody preimage in the committee's suite.
    pub signature: PrivateSettlementMemberSignatureV1,
}

/// What one custody share of an upload must certify, derived from the
/// sponsor's own request ([`PricedAvailabilityRequestV1::share_terms`]).
///
/// Every signed field is fixed except `retention_until_height`. A member adds
/// the governed retention period in its committed state to the signed expiry,
/// and the request does not carry that period. The terms require a height past
/// the expiry, as Commit does. Verified shares of one upload can therefore still
/// disagree on that one field. A collector must count only shares with equal
/// bodies towards one quorum, as
/// [`iroha_torii_shared::private_swap::PrivateSwapTallyV1`] does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PricedAvailabilityTermsV1 {
    // `retention_until_height` holds the settlement expiry, an exclusive lower bound.
    body: PricedAvailabilityBodyV1,
    authority: PrivateSettlementCommitteeAuthorityV1,
}

/// Three different members' signatures on one pair of objects.
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_swap::PricedAvailabilityCertificateV1")]
pub struct PricedAvailabilityCertificateV1 {
    /// Common body.
    pub body: PricedAvailabilityBodyV1,
    /// Exact quorum in the committed four-member roster.
    pub signers_bitmap: u8,
    /// Quorum signature in the committee's suite.
    pub quorum_signature: PrivateSettlementQuorumSignatureV1,
}

/// Approvals and availability paired with the signer's retained policy and capsule.
#[derive(Clone)]
pub struct PricedPrepareEvidenceV1 {
    /// Governed audit policy.
    pub policy: PrivateSettlementAuditPolicyV1,
    /// Padded ciphertext with its authenticated header.
    pub capsule: PrivateSettlementAuditCapsuleV1,
    /// Signed approvals ordered by auditor.
    pub approvals: Vec<PrivateSettlementAuditApprovalV1>,
    /// Quorum commitment to both objects.
    pub availability: PricedAvailabilityCertificateV1,
}

impl PricedAvailabilityBodyV1 {
    fn preimage(&self) -> Result<Vec<u8>, Error> {
        let bytes = norito::encode_canonical(self).map_err(|_| Error::Rejected)?;
        let len = u64::try_from(bytes.len()).map_err(|_| Error::Rejected)?;
        Ok([SIGNATURE_DOMAIN, &len.to_le_bytes(), &bytes].concat())
    }

    fn check_authority(
        &self,
        authority: &PrivateSettlementCommitteeAuthorityV1,
    ) -> Result<(), Error> {
        self.local.validate_shape().map_err(|_| Error::Rejected)?;
        validate_private_settlement_authority_cryptography_v1(authority)
            .map_err(|_| Error::Rejected)?;
        if usize::from(self.local.leg_ordinal) >= PRICED_PRIVATE_SETTLEMENT_LEGS_V1
            || self.local.route != authority.route
            || self.local.authority_digest != authority.digest().map_err(|_| Error::Rejected)?
            || self.shared_evidence_digest == Hash::prehashed([0; Hash::LENGTH])
            || self.shared_bytes == 0
        {
            return Err(Error::Rejected);
        }
        Ok(())
    }

    pub(crate) fn sign_after_custody(
        &self,
        key: &KeyPair,
    ) -> Result<PricedAvailabilityShareV1, Error> {
        let signature = PrivateSettlementMemberSignatureV1::sign(key, &self.preimage()?)
            .map_err(|_| Error::Rejected)?;
        Ok(PricedAvailabilityShareV1 {
            body: *self,
            signer: PeerId::from(key.public_key().clone()),
            signature,
        })
    }
}

impl PricedAvailabilityTermsV1 {
    /// Committee of this leg, resolved from the request's own catalog.
    #[must_use]
    pub fn authority(&self) -> &PrivateSettlementCommitteeAuthorityV1 {
        &self.authority
    }

    fn admit(&self, body: &PricedAvailabilityBodyV1) -> bool {
        let retention = body.local.retention_until_height;
        let mut expected = self.body;
        expected.local.retention_until_height = retention;
        *body == expected && retention > self.body.local.retention_until_height
    }
}

impl PricedAvailabilityShareV1 {
    /// Verify one member's custody share before a collector counts it.
    ///
    /// The body must be the one `terms` describe, so a member's genuine share for another
    /// upload on the same committee is refused, and the signature must be that of the roster
    /// member at `index` in the roster's suite. The body's retention height is the member's
    /// own, bounded only below: see [`PricedAvailabilityTermsV1`]. Shares of three different
    /// members that verify and have equal bodies form a certificate.
    ///
    /// # Errors
    /// Returns a redacted refusal for any mismatch.
    pub fn verify_member(
        &self,
        terms: &PricedAvailabilityTermsV1,
        index: usize,
    ) -> Result<(), Error> {
        let authority = &terms.authority;
        if !terms.admit(&self.body) {
            return Err(Error::Rejected);
        }
        self.body.check_authority(authority)?;
        if self.verify_signature(authority, &self.body.preimage()?)? != index {
            return Err(Error::Rejected);
        }
        Ok(())
    }

    // The member signature over a body the caller has bound; the signer's roster index.
    fn verify_signature(
        &self,
        authority: &PrivateSettlementCommitteeAuthorityV1,
        preimage: &[u8],
    ) -> Result<usize, Error> {
        authority
            .verify_member_signature(&self.signer, &self.signature, preimage)
            .map_err(|_| Error::Rejected)
    }
}

impl PricedAvailabilityCertificateV1 {
    /// Form a certificate from exactly three distinct authorized shares.
    ///
    /// # Errors
    /// Rejects substitutions, duplicates, bad signatures and wrong rosters.
    pub fn aggregate(
        authority: &PrivateSettlementCommitteeAuthorityV1,
        shares: &[PricedAvailabilityShareV1],
    ) -> Result<Self, Error> {
        if shares.len() != usize::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1) {
            return Err(Error::Rejected);
        }
        let body = shares[0].body;
        body.check_authority(authority)?;
        let preimage = body.preimage()?;
        let mut signatures = std::collections::BTreeMap::new();
        for share in shares {
            if share.body != body {
                return Err(Error::Rejected);
            }
            let index = share.verify_signature(authority, &preimage)?;
            if signatures.insert(index, share.signature.clone()).is_some() {
                return Err(Error::Rejected);
            }
        }
        let (signers_bitmap, quorum_signature) =
            PrivateSettlementQuorumSignatureV1::from_indexed_members(&signatures)
                .map_err(|_| Error::Rejected)?;
        let certificate = Self {
            body,
            signers_bitmap,
            quorum_signature,
        };
        certificate.verify(authority)?;
        Ok(certificate)
    }

    /// Canonical commitment carried by the final manifest leg.
    ///
    /// # Errors
    /// Returns the encoding error if the certificate cannot be encoded.
    pub fn digest(&self) -> Result<Hash, norito::Error> {
        framed_hash_v1(CERTIFICATE_DOMAIN, self)
    }

    /// Verify the quorum and signatures. The signer separately reconstructs
    /// the exact expected body from its own custody.
    ///
    /// # Errors
    /// Returns a redacted refusal on malformed or unauthorized evidence.
    pub fn verify(&self, authority: &PrivateSettlementCommitteeAuthorityV1) -> Result<(), Error> {
        self.body.check_authority(authority)?;
        if self.signers_bitmap.count_ones() != u32::from(PRIVATE_SETTLEMENT_COMMITTEE_QUORUM_V1) {
            return Err(Error::Rejected);
        }
        authority
            .verify_quorum_signature(
                &self.quorum_signature,
                self.signers_bitmap,
                &self.body.preimage()?,
            )
            .map_err(|_| Error::Rejected)
    }
}

/// Both committees derive one deadline from the signed expiry, independent of
/// the height when a particular member receives its material.
fn governed_retention_v1(
    limits: &PrivateSettlementValidityLimitsV1,
    expiry: u64,
    apz_proof: &[u8],
    capsule: &PrivateSettlementAuditCapsuleV1,
    policy: &PrivateSettlementAuditPolicyV1,
) -> Result<u64, Error> {
    let refused = Error::Rejected;
    if apz_proof.is_empty()
        || apz_proof.len() > PRIVATE_SETTLEMENT_MAX_PROOF_BYTES_V1
        || u64::try_from(apz_proof.len()).map_err(|_| refused)? > limits.max_proof_bytes
        || !limits.permits_padding(policy.body.capsule_padding)
        || u16::from(policy.body.min_approvals) < limits.min_auditor_approvals
        || u64::try_from(norito::canonical_frame_len(capsule).map_err(|_| refused)?)
            .map_err(|_| refused)?
            > limits.max_capsule_bytes
    {
        return Err(refused);
    }
    expiry
        .checked_add(limits.sidecar_retention_blocks)
        .ok_or(refused)
}

/// Exact addresses derived here from a borrowed immutable request. Neither
/// the caller nor a certificate can inject a digest into the proof cache.
pub(crate) struct CheckedPricedUploadV1<'a> {
    upload: PricedAvailabilityRequestV1<'a>,
    member: &'a PeerId,
    body: PricedAvailabilityBodyV1,
    authority: PrivateSettlementCommitteeAuthorityV1,
    binding: PrivateSettlementAuditApprovalBodyV1,
}

impl<'a> PricedAvailabilityRequestV1<'a> {
    /// The terms every custody share of this upload must meet.
    ///
    /// The sponsor computes them once per committee, because both addresses hash the
    /// complete evidence. They check the replies, not the upload: each member verifies the
    /// upload itself before it signs.
    ///
    /// # Errors
    /// Refuses an upload whose local leg or committee is not part of the request.
    pub fn share_terms(&self) -> Result<PricedAvailabilityTermsV1, Error> {
        let refused = Error::Rejected;
        let slot = usize::from(self.local.statement.leg_ordinal);
        if self.shared.leg_statements.get(slot) != Some(&self.local.statement) {
            return Err(refused);
        }
        let routes = self.shared.leg_statements.each_ref().map(|s| s.route);
        let authority =
            priced_authority_for_leg_v1(self.authorities, &routes, slot).map_err(|_| refused)?;
        let body = self.body(
            authority.digest().map_err(|_| refused)?,
            self.intent.material.expiry_height,
        )?;
        Ok(PricedAvailabilityTermsV1 { body, authority })
    }

    /// The custody body of this upload under one authority and retention height.
    fn body(
        &self,
        authority_digest: Hash,
        retention_until_height: u64,
    ) -> Result<PricedAvailabilityBodyV1, Error> {
        let refused = Error::Rejected;
        let statement = &self.local.statement;
        let payload_digest = private_settlement_sidecar_material_digest_v1(
            statement,
            &self.local.apz_proof,
            &self.local.delta,
            self.capsule,
        )
        .map_err(|_| refused)?;
        let bytes = private_settlement_sidecar_material_bytes_len_v1(
            statement,
            &self.local.apz_proof,
            &self.local.delta,
            self.capsule,
        )
        .map_err(|_| refused)?;
        Ok(PricedAvailabilityBodyV1 {
            local: PrivateSettlementSidecarAvailabilityBodyV1 {
                version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                network_id: statement.network_id,
                bundle_id: statement.bundle_id,
                leg_ordinal: statement.leg_ordinal,
                route: statement.route,
                authority_digest,
                authority_context_height: statement.authority_context_height,
                payload_digest,
                payload_bytes: u32::try_from(bytes).map_err(|_| refused)?,
                retention_until_height,
            },
            shared_evidence_digest: self.shared.digest().map_err(|_| refused)?,
            shared_bytes: u32::try_from(
                norito::canonical_frame_len(self.shared).map_err(|_| refused)?,
            )
            .map_err(|_| refused)?,
        })
    }

    /// Repeat every state-dependent check on each committed view. No proof
    /// bytes need to be copied, serialized or hashed to recheck that view.
    fn check_view(
        &self,
        view: &PricedCommitteeViewV1<'_, '_>,
        member: &PeerId,
    ) -> Result<(u64, PrivateSettlementCommitteeAuthorityV1), Error> {
        let refused = Error::Rejected;
        let height = view.context.position.height;
        let material = &self.intent.material;
        let slot = usize::from(self.local.statement.leg_ordinal);
        let retention_until_height = governed_retention_v1(
            view.admission().limits,
            material.expiry_height,
            &self.local.apz_proof,
            self.capsule,
            self.policy,
        )?;
        if self.shared.apx_proof.is_empty()
            || self.shared.apx_proof.len() > PRIVATE_SWAP_MAX_PROOF_BYTES_V1
            || self.shared.leg_statements.get(slot) != Some(&self.local.statement)
            || material.network_id != view.context.network_id
        {
            return Err(refused);
        }
        self.intent.validate().map_err(|_| refused)?;
        self.shared
            .swap_statement
            .validate_against_intent(self.intent)
            .map_err(|_| refused)?;
        let routes = self.shared.leg_statements.each_ref().map(|s| s.route);
        validate_priced_authority_catalog_v1(self.authorities).map_err(|_| refused)?;
        let next_height = height.checked_add(1).ok_or(refused)?;
        for (i, statement) in self.shared.leg_statements.iter().enumerate() {
            check_shared_terms_v1(self.intent, i, statement).map_err(|_| refused)?;
            let authority =
                priced_authority_for_leg_v1(self.authorities, &routes, i).map_err(|_| refused)?;
            let role = if statement.leg_ordinal == self.intent.swap.paying_ordinal {
                self.shared.swap_statement.paying
            } else {
                self.shared.swap_statement.delivering
            };
            if slot_zero_of_v1(statement) != Some(role)
                || !view.ledger.route_is_native(statement.route, next_height)
                || !view
                    .ledger
                    .committee_is_authoritative(&authority, material.authority_context_height)
            {
                return Err(refused);
            }
        }
        let authority =
            priced_authority_for_leg_v1(self.authorities, &routes, slot).map_err(|_| refused)?;
        let statement = &self.local.statement;
        let pool = PrivateSettlementPoolKeyV1 {
            route: statement.route,
            pool_id: statement.pool_id,
        };
        let governance = view.ledger.note_governance(&pool).ok_or(refused)?;
        governance
            .validate_against_policy_at(self.policy, material.authority_context_height)
            .map_err(|_| refused)?;
        self.capsule
            .validate_against(self.policy)
            .map_err(|_| refused)?;
        // A class permitted by the network mask must also match this pool's
        // declaration when the root selects public padding.
        if !view.ledger.0.world().private_settlement_padding_matches(
            pool,
            governance.current_public_revision(),
            self.policy.body.capsule_padding,
        ) || !authority.validators.contains(member)
            || !self.policy.signing_keys_are_disjoint_from(&authority)
            || !self.policy.is_active_at(height)
            || !self.policy.is_active_at(material.expiry_height)
            || !governance.lifecycle.is_active_at(material.expiry_height)
            || governance.asset_binding_commitment != statement.asset_binding_commitment
        {
            return Err(refused);
        }
        Ok((retention_until_height, authority))
    }

    /// Bind the content addresses and auditor preimage to the same upload.
    pub(crate) fn checked_body(
        &self,
        view: &PricedCommitteeViewV1<'_, '_>,
        member: &'a PeerId,
    ) -> Result<CheckedPricedUploadV1<'a>, Error> {
        let refused = Error::Rejected;
        let (retention_until_height, authority) = self.check_view(view, member)?;
        // Reuse the auditor's binding check, including the plaintext commitment,
        // before offering any signature on the ciphertext.
        let auditor = self.policy.body.auditors.first().ok_or(refused)?;
        let binding =
            priced_approval_body_v1(self.local, self.capsule, &authority, &auditor.auditor_id)
                .map_err(|_| refused)?;
        let body = self.body(binding.authority_digest, retention_until_height)?;
        body.check_authority(&authority)?;
        Ok(CheckedPricedUploadV1 {
            upload: *self,
            member,
            body,
            authority,
            binding,
        })
    }

    /// Require a live book predecessor, a fresh retained anchor and unspent inputs.
    pub(crate) fn check_head(&self, view: &PricedCommitteeViewV1<'_, '_>) -> Result<(), Error> {
        let refused = Error::Rejected;
        let material = &self.intent.material;
        let ledger = &view.ledger;
        let height = view.context.position.height;
        let admission = view.admission();
        // A sponsor unable to sign a registration within the carrier bound
        // must not consume a retention slot, even for an otherwise valid leg.
        material.validate_sponsor().map_err(|_| refused)?;
        admission
            .limits
            .validate_admission(
                PRICED_PRIVATE_SETTLEMENT_LEGS_V1,
                material.authority_context_height,
                material.expiry_height,
                height,
                admission.exclusive_deadline,
            )
            .map_err(|_| refused)?;
        let swap = &self.intent.swap;
        let pool = ledger.swap_pool(&swap.pool_id).ok_or(refused)?;
        self.intent
            .validate_against_config(&pool.config)
            .map_err(|_| refused)?;
        if (pool.head, pool.config_digest) != (swap.predecessor, swap.config_digest)
            || ledger.swap_head_lock(&swap.pool_id).is_some()
            || ledger.priced_bundle(&self.intent.bundle_id).is_some()
            || ledger.ordinary_terminal_exists(&self.intent.bundle_id.0)
            || ledger.swap_transition_exists(&iroha_data_model::nexus::SwapTransitionKeyV1 {
                pool_id: swap.pool_id,
                old_epoch: swap.predecessor.epoch,
            })
        {
            return Err(refused);
        }
        check_priced_note_for_vote_v1(ledger, self.intent, &self.local.delta, height)
            .map_err(|_| refused)
    }
}

impl CheckedPricedUploadV1<'_> {
    pub(crate) fn body(&self) -> PricedAvailabilityBodyV1 {
        self.body
    }

    /// Recheck the committed policy, routes, membership, limits, live book
    /// and payment inputs immediately before persistence. The promise may
    /// not differ from the one reserved before verification. The view may be
    /// later than the one the proofs were checked on: every predicate that
    /// reads State or the committed height runs again here.
    pub(crate) fn recheck(&self, view: &PricedCommitteeViewV1<'_, '_>) -> Result<(), Error> {
        let (retention, authority) = self.upload.check_view(view, self.member)?;
        if retention != self.body.local.retention_until_height || authority != self.authority {
            return Err(Error::Rejected);
        }
        self.upload.check_head(view)
    }

    pub(crate) fn verify_proofs(
        &self,
        view: &PricedCommitteeViewV1<'_, '_>,
    ) -> Result<Option<VerifiedPricedProofsV1>, Error> {
        let upload = self.upload;
        let pool = view
            .ledger
            .swap_pool(&upload.intent.swap.pool_id)
            .ok_or(Error::Rejected)?;
        verify_private_swap_proof_v1(
            &Apx1PrivateSwapProofSystemV1,
            &upload.shared.swap_statement,
            &pool.config,
            &upload.shared.apx_proof,
        )
        .map_err(|e| PricedCommitteeRefusalV1::SwapProof(e).redact())?;
        verify_priced_private_settlement_intent_v1(
            upload.intent,
            &upload.local.statement,
            *view.context.network_id.as_bytes(),
            view.context.position.height,
            &upload.local.apz_proof,
        )
        .map_err(|e| PricedCommitteeRefusalV1::LegProof(e).redact())?;
        // The shared address already covers the exact borrowed APX1 bytes.
        // The local cache key covers the leg alone, unlike the custody address.
        let Ok(local) = upload.local.digest() else {
            return Ok(None);
        };
        Ok(priced_proof_key_v1(
            self.member,
            &view.context.network_id,
            upload.intent,
            &pool.config,
            self.body.shared_evidence_digest,
            local,
        )
        .map(VerifiedPricedProofsV1))
    }
}

impl PricedPrepareEvidenceV1 {
    /// Check every approval against the reconstructed local objects. Canonical
    /// auditor order rules out counting any signer twice.
    pub(crate) fn verify_for(
        &self,
        view: &PricedCommitteeViewV1<'_, '_>,
        member: &PeerId,
        request: &PricedPrepareRequestV1,
    ) -> Result<PricedAvailabilityBodyV1, Error> {
        let refused = Error::Rejected;
        let leg = request
            .manifest
            .legs
            .get(usize::from(request.leg_ordinal))
            .ok_or(refused)?;
        if request.local.statement.leg_ordinal != request.leg_ordinal
            || self.approvals.len() < usize::from(self.policy.body.min_approvals)
            || self.approvals.len() > self.policy.body.auditors.len()
            || self
                .approvals
                .windows(2)
                .any(|p| p[0].body.auditor_id >= p[1].body.auditor_id)
        {
            return Err(refused);
        }
        let upload = PricedAvailabilityRequestV1 {
            intent: &request.manifest.intent,
            authorities: &request.authorities,
            local: &request.local,
            shared: &request.shared,
            policy: &self.policy,
            capsule: &self.capsule,
        };
        let checked = upload.checked_body(view, member)?;
        let expected = checked.body;
        if expected != self.availability.body
            || leg.payload_digest != expected.local.payload_digest
            || request.manifest.shared_evidence_digest != expected.shared_evidence_digest
            || leg.availability_certificate_digest
                != self.availability.digest().map_err(|_| refused)?
        {
            return Err(refused);
        }
        self.availability.verify(&checked.authority)?;
        let mut body = checked.binding;
        for approval in &self.approvals {
            body.auditor_id.clone_from(&approval.body.auditor_id);
            if approval.body != body {
                return Err(refused);
            }
            approval
                .verify(&self.policy, view.context.position.height)
                .map_err(|_| refused)?;
        }
        Ok(expected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::privacy_engines::atomic_private_settlement::test_fixtures::aps_sidecar_material_fixture_v1;

    #[test]
    fn priced_retention_checks_local_material_bounds_and_height_overflow() {
        let material = aps_sidecar_material_fixture_v1().sidecar;
        let proof = &material.payload.proof;
        let capsule = &material.payload.audit_capsule;
        let expiry = material.manifest.expiry_height;
        let check = |limits: &PrivateSettlementValidityLimitsV1| {
            governed_retention_v1(limits, expiry, proof, capsule, &material.policy)
        };
        let mut limits = PrivateSettlementValidityLimitsV1::protocol_default();
        let deadline = expiry + limits.sidecar_retention_blocks;
        assert_eq!(check(&limits), Ok(deadline));
        limits.min_auditor_approvals = 2;
        assert_eq!(check(&limits), Err(Error::Rejected));
        limits.min_auditor_approvals = 1;
        limits.max_proof_bytes = u64::try_from(proof.len()).unwrap() - 1;
        assert_eq!(check(&limits), Err(Error::Rejected));
        limits.max_proof_bytes += 1;
        assert_eq!(check(&limits), Ok(deadline));
        // The complete frame includes the authenticated header and wrapped keys.
        limits.max_capsule_bytes =
            u64::try_from(norito::canonical_frame_len(capsule).unwrap()).unwrap() - 1;
        assert_eq!(check(&limits), Err(Error::Rejected));
        limits.max_capsule_bytes += 1;
        assert_eq!(check(&limits), Ok(deadline));
        limits.sidecar_retention_blocks = u64::MAX - expiry;
        assert_eq!(check(&limits), Ok(u64::MAX));
        limits.sidecar_retention_blocks += 1;
        assert_eq!(check(&limits), Err(Error::Rejected));
    }
}
