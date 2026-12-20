//! Validator-derived private-settlement pool transitions and staging evidence.
//!
//! No successor root crosses this module from a caller: a leg names only the
//! retained root it proves membership under (its anchor), and validators append
//! its outputs to the frontier current when the bundle finalizes. A verified
//! leg is minted only after the exact proof, approvals, durable sidecar
//! evidence, retained anchor inside the anchor window, and replay sets all
//! agree.

use super::sidecar_store::{
    PrivateSettlementAuditorSidecarViewV1, PrivateSettlementAuthenticatedAuditorViewV1,
    PrivateSettlementAuthenticatedRetainedAuditorViewV1, PrivateSettlementFileSidecarStoreV1,
    PrivateSettlementRetainedCommitteeViewV1, PrivateSettlementRetainedReaderV1,
    PrivateSettlementSidecarStoreErrorV1,
};
use crate::private_settlement::global_state::PrivateSettlementPoolKeyExtV1 as _;
use crate::{
    privacy_engines::{
        atomic_private_settlement::{
            AtomicPrivateSettlementProofErrorV1, atomic_private_settlement_program_id_v1,
            verify_atomic_private_settlement_v1,
        },
        proof_managed_accumulator::{
            append_proof_managed_commitments_v1, build_proof_managed_frontier_v1,
            validate_proof_managed_frontier_v1,
        },
    },
    state::StateView,
};
use iroha_crypto::{Hash, PublicKey};
#[cfg(any(test, feature = "iroha-core-tests"))]
use iroha_data_model::nexus::PrivateSettlementPoolGovernanceV1;
use iroha_data_model::nexus::{
    PrivateSettlementPoolGovernanceProjectionV1, PrivateSettlementPoolGovernanceRevisionV1,
    PrivateSettlementPoolKeyV1, PrivateSettlementPoolStateV1,
};
use iroha_data_model::{
    nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, AtomicPrivateSettlementV1,
        PRIVATE_SETTLEMENT_INPUT_SLOTS_V1, PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1,
        PrivateSettlementAuditApprovalV1, PrivateSettlementAuditCapsuleV1,
        PrivateSettlementAuditPolicyV1, PrivateSettlementCommitteeAuthorityV1,
        PrivateSettlementDeltaV1, PrivateSettlementLegPayloadV1, PrivateSettlementProofStatementV1,
        PrivateSettlementRouteV1, PrivateSettlementSidecarAvailabilityV1,
        validate_private_settlement_audit_approvals_v1,
    },
    privacy::{
        PRIVACY_IVM_PRIVATE_ENCRYPTED_OUTPUT_BYTES_V1, PrivacyCommitmentV1,
        PrivacyNamespaceScopeV1, PrivacyNullifierV1, PrivacyPoolIdV1,
        PrivacyPoolProgramNamespaceV1, PrivacyRootV1, PrivacyRuntimeNamespaceV1,
        PrivacyRuntimeProtocolIdV1,
    },
};
use norito::codec::{Decode, Encode};
use std::{collections::BTreeSet, convert::TryFrom as _};
use thiserror::Error;

const VERIFIED_LEG_DIGEST_DOMAIN_V1: &[u8] = b"iroha:nexus:private-settlement:verified-leg:v1\0";
const APPROVALS_DIGEST_DOMAIN_V1: &[u8] = b"iroha:nexus:private-settlement:approvals:v1\0";
const DURABLE_AVAILABILITY_DIGEST_DOMAIN_V1: &[u8] =
    b"iroha:nexus:private-settlement:durable-availability:v1\0";

fn zero_hash_v1() -> Hash {
    Hash::prehashed([0; Hash::LENGTH])
}

fn canonical_digest_v1<T: norito::NoritoSerialize>(
    domain: &[u8],
    value: &T,
) -> Result<Hash, norito::Error> {
    let encoded = norito::encode_canonical(value)?;
    let encoded_len = u64::try_from(encoded.len())
        .map_err(|_| norito::Error::Io(std::io::Error::other("canonical value is too large")))?;
    Ok(Hash::new_from_chunks(&[
        domain,
        &encoded_len.to_le_bytes(),
        encoded.as_slice(),
    ]))
}

pub(super) fn private_settlement_approvals_digest_v1(
    approvals: &[PrivateSettlementAuditApprovalV1],
) -> Result<Hash, PrivateSettlementStateErrorV1> {
    canonical_digest_v1(APPROVALS_DIGEST_DOMAIN_V1, &approvals.to_vec())
        .map_err(|_| PrivateSettlementStateErrorV1::CanonicalEncoding)
}

pub(super) fn settlement_namespace_v1(
    pool_id: PrivacyPoolIdV1,
) -> Result<PrivacyRuntimeNamespaceV1, PrivateSettlementStateErrorV1> {
    let program_id = atomic_private_settlement_program_id_v1()
        .map_err(|_| PrivateSettlementStateErrorV1::PoolInvariant)?;
    Ok(PrivacyRuntimeNamespaceV1::new(
        PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        PrivacyNamespaceScopeV1::PoolProgram(PrivacyPoolProgramNamespaceV1 {
            pool_id,
            program_id,
        }),
    ))
}

/// Native state validation/mutation for the single Model-owned canonical record.
pub trait PrivateSettlementPoolGovernanceExtV1: Sized {
    #[cfg(any(test, feature = "iroha-core-tests"))]
    fn from_restricted(
        governance: &PrivateSettlementPoolGovernanceV1,
    ) -> Result<Self, PrivateSettlementStateErrorV1>;
    fn validate_current_fields(&self) -> Result<(), PrivateSettlementStateErrorV1>;
    fn validate(&self) -> Result<(), PrivateSettlementStateErrorV1>;
    fn current_revision(&self) -> PrivateSettlementPoolGovernanceRevisionV1;
    fn revision_at(&self, height: u64) -> Option<PrivateSettlementPoolGovernanceRevisionV1>;
    fn policy_revision_at(
        &self,
        policy: &PrivateSettlementAuditPolicyV1,
        height: u64,
    ) -> Result<PrivateSettlementPoolGovernanceRevisionV1, PrivateSettlementStateErrorV1>;
    fn with_replacement(&self, replacement: Self) -> Result<Self, PrivateSettlementStateErrorV1>;
    fn current_fields_equal(&self, other: &Self) -> bool;
    fn validate_against_policy_at(
        &self,
        policy: &PrivateSettlementAuditPolicyV1,
        height: u64,
    ) -> Result<(), PrivateSettlementStateErrorV1>;
}

impl PrivateSettlementPoolGovernanceExtV1 for PrivateSettlementPoolGovernanceProjectionV1 {
    /// Derive the public projection only after validating the complete restricted record.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    fn from_restricted(
        governance: &PrivateSettlementPoolGovernanceV1,
    ) -> Result<Self, PrivateSettlementStateErrorV1> {
        governance
            .validate()
            .map_err(|_| PrivateSettlementStateErrorV1::PoolGovernance)?;
        let projection = Self {
            version: governance.body.version,
            route: governance.body.route,
            pool_id: governance.body.pool_id,
            asset_binding_commitment: governance.body.asset_binding_commitment,
            audit_policy_digest: governance.body.audit_policy_digest,
            audit_key_epoch: governance.body.audit_key_epoch,
            lifecycle: governance.body.lifecycle,
            governance_digest: governance.governance_digest,
            prior_revisions: Vec::new(),
        };
        projection.validate()?;
        Ok(projection)
    }

    /// Validate the complete public projection after snapshot recovery.
    fn validate_current_fields(&self) -> Result<(), PrivateSettlementStateErrorV1> {
        self.validate_public_fields()
            .map_err(|_| PrivateSettlementStateErrorV1::PoolGovernance)
    }

    /// Validate the current projection and its complete, gap-free revision lineage.
    fn validate(&self) -> Result<(), PrivateSettlementStateErrorV1> {
        self.validate_public_lineage()
            .map_err(|_| PrivateSettlementStateErrorV1::PoolGovernance)
    }

    /// Return the compact current revision without duplicating immutable pool fields.
    fn current_revision(&self) -> PrivateSettlementPoolGovernanceRevisionV1 {
        self.current_public_revision()
    }

    /// Return the exact effective revision at a height, respecting later activations.
    fn revision_at(&self, height: u64) -> Option<PrivateSettlementPoolGovernanceRevisionV1> {
        self.effective_revision_at(height)
    }

    /// Bind one complete restricted policy to the exact governance revision
    /// effective at `height`.
    ///
    /// Unlike [`Self::validate_against_policy_at`], this also accepts a
    /// superseded revision retained in the public lineage. It is used only for
    /// authorized retention reads, where the historical sidecar policy must be
    /// proven against the revision that governed its authority context while a
    /// separately supplied current policy controls present-day access.
    fn policy_revision_at(
        &self,
        policy: &PrivateSettlementAuditPolicyV1,
        height: u64,
    ) -> Result<PrivateSettlementPoolGovernanceRevisionV1, PrivateSettlementStateErrorV1> {
        policy
            .validate()
            .map_err(|_| PrivateSettlementStateErrorV1::PoolGovernance)?;
        let policy_digest = policy
            .computed_policy_digest()
            .map_err(|_| PrivateSettlementStateErrorV1::CanonicalEncoding)?;
        let revision = self
            .revision_at(height)
            .ok_or(PrivateSettlementStateErrorV1::PoolGovernance)?;
        if self.route.dataspace_id != policy.body.dataspace_id
            || revision.audit_policy_digest != policy.policy_digest
            || revision.audit_policy_digest != policy_digest
            || revision.audit_key_epoch != policy.body.key_epoch
            || revision.lifecycle.activation_height < policy.body.activation_height
            || !policy.is_active_at(height)
        {
            return Err(PrivateSettlementStateErrorV1::PoolGovernance);
        }
        Ok(revision)
    }

    /// Materialize a replacement while preserving the complete prior lineage.
    fn with_replacement(
        &self,
        mut replacement: Self,
    ) -> Result<Self, PrivateSettlementStateErrorV1> {
        self.validate()?;
        replacement.validate_current_fields()?;
        if !replacement.prior_revisions.is_empty() {
            return Err(PrivateSettlementStateErrorV1::PoolGovernance);
        }
        replacement
            .prior_revisions
            .clone_from(&self.prior_revisions);
        replacement.prior_revisions.push(self.current_revision());
        replacement.validate()?;
        Ok(replacement)
    }

    /// Compare only the externally supplied current revision fields.
    fn current_fields_equal(&self, other: &Self) -> bool {
        self.version == other.version
            && self.route == other.route
            && self.pool_id == other.pool_id
            && self.asset_binding_commitment == other.asset_binding_commitment
            && self.audit_policy_digest == other.audit_policy_digest
            && self.audit_key_epoch == other.audit_key_epoch
            && self.lifecycle == other.lifecycle
            && self.governance_digest == other.governance_digest
    }

    /// Validate the public projection against the exact restricted auditor policy.
    ///
    /// Committee validators need policy signing keys to verify approvals, but
    /// must never receive the literal asset mapping or its opening salt. This
    /// check therefore enforces every policy/lifecycle binding using only the
    /// globally replicated projection.
    fn validate_against_policy_at(
        &self,
        policy: &PrivateSettlementAuditPolicyV1,
        height: u64,
    ) -> Result<(), PrivateSettlementStateErrorV1> {
        self.validate()?;
        policy
            .validate()
            .map_err(|_| PrivateSettlementStateErrorV1::PoolGovernance)?;
        let policy_digest = policy
            .computed_policy_digest()
            .map_err(|_| PrivateSettlementStateErrorV1::CanonicalEncoding)?;
        if self.route.dataspace_id != policy.body.dataspace_id
            || self.audit_policy_digest != policy.policy_digest
            || self.audit_policy_digest != policy_digest
            || self.audit_key_epoch != policy.body.key_epoch
            || self.lifecycle.activation_height < policy.body.activation_height
            || policy
                .body
                .retirement_height
                .is_some_and(|policy_retirement| {
                    self.lifecycle
                        .retirement_height
                        .is_none_or(|retirement| retirement > policy_retirement)
                })
            || !self.lifecycle.is_active_at(height)
            || !policy.is_active_at(height)
        {
            return Err(PrivateSettlementStateErrorV1::PoolGovernance);
        }
        Ok(())
    }
}

/// Authorize one retained capsule against an exact governance projection.
///
/// Precondition: `view` comes from the validated durable read,
/// `PrivateSettlementFileSidecarStoreV1::auditor_material_v1`. That read decodes the
/// canonical record and validates its payload against the stored policy, capsule class
/// included, before it constructs the view, and refuses a record whose capsule does not
/// match that policy as corrupt. This function then authenticates the stored policy
/// against the governance lineage at the original authority height, and the access policy
/// and signer at `authoritative_height`; it does not validate the record again. A caller
/// holding a view from any other source must validate it against the authenticated
/// original policy before calling this.
pub(super) fn authorize_private_settlement_auditor_view_against_governance_v1(
    governance: &PrivateSettlementPoolGovernanceProjectionV1,
    network_id: &iroha_data_model::NetworkId,
    access_policy: &PrivateSettlementAuditPolicyV1,
    signing_key: &PublicKey,
    authoritative_height: u64,
    view: PrivateSettlementAuditorSidecarViewV1,
) -> Result<PrivateSettlementAuthenticatedAuditorViewV1, PrivateSettlementSidecarStoreErrorV1> {
    let auditor_id = authorize_private_settlement_auditor_v1(
        governance,
        network_id,
        access_policy,
        signing_key,
        authoritative_height,
        PrivateSettlementAuditedLegV1 {
            manifest: &view.manifest,
            policy: &view.policy,
            authority: &view.authority,
            statement: &view.statement,
            audit_capsule: &view.audit_capsule,
        },
    )?;
    Ok(PrivateSettlementAuthenticatedAuditorViewV1 {
        auditor_id,
        access_policy: access_policy.clone(),
        view,
    })
}

/// The parts of a validated durable leg that auditor authorization reads.
struct PrivateSettlementAuditedLegV1<'a> {
    manifest: &'a AtomicPrivateSettlementV1,
    policy: &'a PrivateSettlementAuditPolicyV1,
    authority: &'a PrivateSettlementCommitteeAuthorityV1,
    statement: &'a PrivateSettlementProofStatementV1,
    audit_capsule: &'a PrivateSettlementAuditCapsuleV1,
}

/// The governed auditor `signing_key` authenticates for one validated durable leg.
///
/// The leg's stored policy must belong to the pool's governance lineage at the
/// original authority height, and the access policy at `authoritative_height`
/// must be that revision or a successor of it. The key must name an auditor of
/// the access policy who is no committee validator, who was an auditor of the
/// stored policy and whose key the capsule wraps a DEK for.
fn authorize_private_settlement_auditor_v1(
    governance: &PrivateSettlementPoolGovernanceProjectionV1,
    network_id: &iroha_data_model::NetworkId,
    access_policy: &PrivateSettlementAuditPolicyV1,
    signing_key: &PublicKey,
    authoritative_height: u64,
    leg: PrivateSettlementAuditedLegV1<'_>,
) -> Result<iroha_data_model::account::AccountId, PrivateSettlementSidecarStoreErrorV1> {
    let unavailable = || PrivateSettlementSidecarStoreErrorV1::Unavailable;
    if &leg.manifest.network_id != network_id
        || leg.statement.network_id != *network_id
        || governance.route != leg.statement.route
        || governance.pool_id != leg.statement.pool_id
    {
        return Err(unavailable());
    }
    let historical_revision = governance
        .policy_revision_at(leg.policy, leg.manifest.authority_context_height)
        .map_err(|_| unavailable())?;
    let access_revision = governance
        .policy_revision_at(access_policy, authoritative_height)
        .map_err(|_| unavailable())?;
    let same_revision = access_revision.lifecycle.governance_revision
        == historical_revision.lifecycle.governance_revision
        && access_policy == leg.policy;
    let successor_revision = access_revision.lifecycle.governance_revision
        > historical_revision.lifecycle.governance_revision
        && access_policy.body.policy_id == leg.policy.body.policy_id
        && access_policy.body.revision > leg.policy.body.revision
        && access_policy.body.key_epoch > leg.policy.body.key_epoch;
    if !same_revision && !successor_revision {
        return Err(unavailable());
    }
    let auditor = access_policy
        .body
        .auditors
        .iter()
        .find(|auditor| &auditor.signing_key == signing_key)
        .ok_or_else(unavailable)?;
    if leg
        .authority
        .validators
        .iter()
        .any(|validator| validator.public_key() == signing_key)
        || !leg
            .policy
            .body
            .auditors
            .iter()
            .any(|historical| historical.auditor_id == auditor.auditor_id)
        || !leg
            .audit_capsule
            .wrapped_deks
            .iter()
            .any(|wrapped| wrapped.auditor_id == auditor.auditor_id)
    {
        return Err(unavailable());
    }
    Ok(auditor.auditor_id.clone())
}

/// Both auditor read paths require the class committed at each policy's
/// own revision. Today's admission mask does not govern historical access.
fn auditor_governance_v1<'a>(
    state: &'a StateView<'_>,
    statement: &PrivateSettlementProofStatementV1,
    manifest: &AtomicPrivateSettlementV1,
    stored_policy: &PrivateSettlementAuditPolicyV1,
    authoritative_height: u64,
    access_policy: &PrivateSettlementAuditPolicyV1,
) -> Result<&'a PrivateSettlementPoolGovernanceProjectionV1, PrivateSettlementSidecarStoreErrorV1> {
    let unavailable = || PrivateSettlementSidecarStoreErrorV1::Unavailable;
    let key = PrivateSettlementPoolKeyV1::new(statement.route, statement.pool_id)
        .map_err(|_| unavailable())?;
    let governance = state
        .world
        .private_settlement_governance
        .get(&key)
        .ok_or_else(unavailable)?;
    for (height, policy) in [
        (manifest.authority_context_height, stored_policy),
        (authoritative_height, access_policy),
    ] {
        let revision = governance.revision_at(height).ok_or_else(unavailable)?;
        if !state.world.private_settlement_padding_matches(
            key,
            revision,
            policy.body.capsule_padding,
        ) {
            return Err(unavailable());
        }
    }
    Ok(governance)
}

/// Fetch one encrypted auditor capsule using only state-bound authorization.
///
/// The caller supplies the complete restricted policy as evidence, never as
/// authority. This operation derives height and network from one committed
/// [`StateView`], reads exactly one content-addressed sidecar, binds both its
/// historical policy and the supplied current policy to the same WSV
/// governance lineage, and maps the authenticated signing key to one stable
/// auditor identity. Missing and unauthorized records intentionally share the
/// same unavailable result.
///
/// # Errors
///
/// Returns unavailable for every authorization denial, or a redacted local
/// sidecar corruption/backend error.
pub fn fetch_private_settlement_auditor_view_v1(
    state: &StateView<'_>,
    store: &PrivateSettlementFileSidecarStoreV1,
    digest: Hash,
    access_policy: &PrivateSettlementAuditPolicyV1,
    signing_key: &PublicKey,
) -> Result<PrivateSettlementAuthenticatedAuditorViewV1, PrivateSettlementSidecarStoreErrorV1> {
    let authoritative_height = u64::try_from(state.block_hashes.len())
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Unavailable)?;
    let view = store.auditor_material_v1(digest, authoritative_height)?;
    let governance = auditor_governance_v1(
        state,
        &view.statement,
        &view.manifest,
        &view.policy,
        authoritative_height,
        access_policy,
    )?;
    authorize_private_settlement_auditor_view_against_governance_v1(
        governance,
        &state.network_id,
        access_policy,
        signing_key,
        authoritative_height,
        view,
    )
}

/// The committed height a retained-leg read of `manifest` runs at.
///
/// A committed receipt resolves a bundle for good, so a leg whose bundle was
/// finalized under another manifest is unavailable: its material can never be
/// used. Reconciliation marks such a record set aside only in memory, so this
/// read-time check also covers the window after a restart.
pub(super) fn retained_read_height_v1(
    state: &StateView<'_>,
    manifest: &AtomicPrivateSettlementV1,
) -> Result<u64, PrivateSettlementSidecarStoreErrorV1> {
    if state
        .world
        .private_settlement_receipts
        .get(&manifest.bundle_id)
        .is_some_and(|receipt| &receipt.manifest != manifest)
    {
        return Err(PrivateSettlementSidecarStoreErrorV1::Unavailable);
    }
    u64::try_from(state.block_hashes.len())
        .map_err(|_| PrivateSettlementSidecarStoreErrorV1::Unavailable)
}

/// Fetch the retained proof view of one leg for one committee validator.
///
/// The leg may be certified or still provisional: the store serves what
/// `responder`'s availability share covers, keyed by the final `manifest` and
/// the `availability` certificate that manifest names, to a `validator` of the
/// leg committee only, and this read refuses a leg whose committed receipt
/// finalized another manifest. The capsule bytes are never returned. Every
/// refusal is unavailable.
///
/// # Errors
///
/// Returns unavailable for every refusal, or a redacted local sidecar
/// corruption/backend error.
pub fn fetch_private_settlement_retained_committee_view_v1(
    state: &StateView<'_>,
    store: &PrivateSettlementFileSidecarStoreV1,
    digest: Hash,
    responder: &iroha_model_base::peer::PeerId,
    validator: &iroha_model_base::peer::PeerId,
    manifest: &AtomicPrivateSettlementV1,
    availability: &PrivateSettlementSidecarAvailabilityV1,
) -> Result<PrivateSettlementRetainedCommitteeViewV1, PrivateSettlementSidecarStoreErrorV1> {
    let authoritative_height = retained_read_height_v1(state, manifest)?;
    store.fetch_retained_for_committee(
        digest,
        responder,
        validator,
        manifest,
        availability,
        authoritative_height,
    )
}

/// Fetch the retained capsule of one leg for one governed auditor.
///
/// The leg may be certified or still provisional: the store serves what
/// `responder`'s availability share covers, keyed by the final `manifest` and
/// the `availability` certificate that manifest names, and refuses a leg whose
/// committed receipt finalized another manifest. The auditor is then
/// authorized exactly as [`fetch_private_settlement_auditor_view_v1`] does,
/// against the committed governance of one [`StateView`]. Every refusal is
/// unavailable.
///
/// # Errors
///
/// Returns unavailable for every authorization denial, or a redacted local
/// sidecar corruption/backend error.
#[allow(clippy::too_many_arguments)]
pub fn fetch_private_settlement_retained_auditor_view_v1(
    state: &StateView<'_>,
    store: &PrivateSettlementFileSidecarStoreV1,
    digest: Hash,
    responder: &iroha_model_base::peer::PeerId,
    manifest: &AtomicPrivateSettlementV1,
    availability: &PrivateSettlementSidecarAvailabilityV1,
    access_policy: &PrivateSettlementAuditPolicyV1,
    signing_key: &PublicKey,
) -> Result<PrivateSettlementAuthenticatedRetainedAuditorViewV1, PrivateSettlementSidecarStoreErrorV1>
{
    let authoritative_height = retained_read_height_v1(state, manifest)?;
    let material = store.retained_material_v1(
        digest,
        responder,
        PrivateSettlementRetainedReaderV1::Auditor,
        manifest,
        availability,
        authoritative_height,
    )?;
    let governance = auditor_governance_v1(
        state,
        &material.statement,
        &material.manifest,
        &material.audit_policy,
        authoritative_height,
        access_policy,
    )?;
    let auditor_id = authorize_private_settlement_auditor_v1(
        governance,
        &state.network_id,
        access_policy,
        signing_key,
        authoritative_height,
        PrivateSettlementAuditedLegV1 {
            manifest: &material.manifest,
            policy: &material.audit_policy,
            authority: &material.committee_authority,
            statement: &material.statement,
            audit_capsule: &material.audit_capsule,
        },
    )?;
    Ok(PrivateSettlementAuthenticatedRetainedAuditorViewV1 {
        authoritative_height,
        auditor_id,
        access_policy: access_policy.clone(),
        material,
    })
}

/// Native state validation/mutation for the single Model-owned canonical record.
pub trait PrivateSettlementPoolStateExtV1: Sized {
    fn bootstrap(
        route: PrivateSettlementRouteV1,
        pool_id: PrivacyPoolIdV1,
        restricted_pool_policy_digest: Hash,
        initial_commitments: &[PrivacyCommitmentV1],
    ) -> Result<Self, PrivateSettlementStateErrorV1>;
    fn validate(&self) -> Result<(), PrivateSettlementStateErrorV1>;
    fn rotate_governance_digest(
        &self,
        expected_current_digest: Hash,
        replacement_digest: Hash,
    ) -> Result<Self, PrivateSettlementStateErrorV1>;
    fn successor(
        &self,
        output_commitments: &[PrivacyCommitmentV1],
    ) -> Result<PrivateSettlementSuccessorFrontierV1, PrivateSettlementStateErrorV1>;
    fn validate_certified_delta(
        &self,
        delta: &PrivateSettlementDeltaV1,
        governance: &PrivateSettlementPoolGovernanceProjectionV1,
        authority_context_height: u64,
        expiry_height: u64,
        at_height: u64,
    ) -> Result<(), PrivateSettlementStateErrorV1>;
    fn apply_certified_delta(
        &self,
        delta: &PrivateSettlementDeltaV1,
        governance: &PrivateSettlementPoolGovernanceProjectionV1,
        authority_context_height: u64,
        expiry_height: u64,
        finalized_height: u64,
    ) -> Result<Self, PrivateSettlementStateErrorV1>;
    #[cfg(test)]
    fn apply_verified(
        &self,
        verified: &ValidatedPrivateSettlementLegV1,
    ) -> Result<Self, PrivateSettlementStateErrorV1>;
}

impl PrivateSettlementPoolStateExtV1 for PrivateSettlementPoolStateV1 {
    /// Bootstrap one pool from the exact governed origin commitments.
    fn bootstrap(
        route: PrivateSettlementRouteV1,
        pool_id: PrivacyPoolIdV1,
        restricted_pool_policy_digest: Hash,
        initial_commitments: &[PrivacyCommitmentV1],
    ) -> Result<Self, PrivateSettlementStateErrorV1> {
        if pool_id.is_zero()
            || route.lane_incarnation == zero_hash_v1()
            || restricted_pool_policy_digest == zero_hash_v1()
        {
            return Err(PrivateSettlementStateErrorV1::PoolInvariant);
        }
        let namespace = settlement_namespace_v1(pool_id)?;
        let frontier = build_proof_managed_frontier_v1(namespace, initial_commitments)
            .map_err(|_| PrivateSettlementStateErrorV1::PoolInvariant)?;
        let state = Self {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            route,
            pool_id,
            restricted_pool_policy_digest,
            epoch: 1,
            root: frontier.root,
            tree_size: frontier.tree_size,
            leaf: frontier.leaf,
            ommers: frontier.ommers,
        };
        state.validate()?;
        Ok(state)
    }

    /// Validate the complete persisted frontier after load or restart.
    fn validate(&self) -> Result<(), PrivateSettlementStateErrorV1> {
        if self.version != ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
            || self.pool_id.is_zero()
            || self.route.lane_incarnation == zero_hash_v1()
            || self.restricted_pool_policy_digest == zero_hash_v1()
            || self.epoch == 0
            || self.root.is_zero()
            || self.tree_size == 0
        {
            return Err(PrivateSettlementStateErrorV1::PoolInvariant);
        }
        validate_proof_managed_frontier_v1(
            settlement_namespace_v1(self.pool_id)?,
            self.tree_size,
            self.leaf,
            &self.ommers,
            self.root,
        )
        .map_err(|_| PrivateSettlementStateErrorV1::PoolInvariant)
    }

    /// Rebind this unchanged frontier to an exact replacement governance record.
    fn rotate_governance_digest(
        &self,
        expected_current_digest: Hash,
        replacement_digest: Hash,
    ) -> Result<Self, PrivateSettlementStateErrorV1> {
        self.validate()?;
        if self.restricted_pool_policy_digest != expected_current_digest
            || replacement_digest == zero_hash_v1()
            || replacement_digest == expected_current_digest
        {
            return Err(PrivateSettlementStateErrorV1::PoolGovernance);
        }
        let mut rotated = self.clone();
        rotated.restricted_pool_policy_digest = replacement_digest;
        rotated.validate()?;
        Ok(rotated)
    }

    fn successor(
        &self,
        output_commitments: &[PrivacyCommitmentV1],
    ) -> Result<PrivateSettlementSuccessorFrontierV1, PrivateSettlementStateErrorV1> {
        self.validate()?;
        let frontier = append_proof_managed_commitments_v1(
            settlement_namespace_v1(self.pool_id)?,
            self.tree_size,
            self.leaf,
            &self.ommers,
            self.root,
            output_commitments,
        )
        .map_err(|_| PrivateSettlementStateErrorV1::SuccessorDerivation)?;
        let epoch = self
            .epoch
            .checked_add(1)
            .ok_or(PrivateSettlementStateErrorV1::SuccessorDerivation)?;
        if frontier.root == self.root {
            return Err(PrivateSettlementStateErrorV1::SuccessorDerivation);
        }
        Ok(PrivateSettlementSuccessorFrontierV1 {
            epoch,
            root: frontier.root,
            tree_size: frontier.tree_size,
            leaf: frontier.leaf,
            ommers: frontier.ommers,
        })
    }

    /// Check a globally certified delta against this pool and its governance.
    ///
    /// The global carrier deliberately omits proofs and audit plaintext. This
    /// method therefore rechecks every public binding. The anchor must name an
    /// epoch no later than this head, and the head itself when it names the
    /// head's epoch; whether an earlier anchor is a retained root, and whether
    /// it is inside the anchor window, is the caller's lookup in the retained-
    /// root table. Nothing here depends on the delta's successor: there is none.
    fn validate_certified_delta(
        &self,
        delta: &PrivateSettlementDeltaV1,
        governance: &PrivateSettlementPoolGovernanceProjectionV1,
        authority_context_height: u64,
        expiry_height: u64,
        at_height: u64,
    ) -> Result<(), PrivateSettlementStateErrorV1> {
        self.validate()?;
        governance.validate()?;
        if !governance.lifecycle.is_active_at(authority_context_height)
            || !governance.lifecycle.is_active_at(at_height)
            || governance
                .lifecycle
                .retirement_height
                .is_some_and(|retirement| expiry_height >= retirement)
            || (
                &governance.governance_digest,
                &governance.route,
                &governance.pool_id,
            ) != (
                &self.restricted_pool_policy_digest,
                &self.route,
                &self.pool_id,
            )
            || delta.version != ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1
            || delta.route != self.route
            || delta.pool_id != self.pool_id
            || delta.asset_binding_commitment != governance.asset_binding_commitment
            || delta.audit_policy_digest != governance.audit_policy_digest
            || delta.audit_key_epoch != governance.audit_key_epoch
            || delta.nullifiers.len() != PRIVATE_SETTLEMENT_INPUT_SLOTS_V1
            || delta.output_commitments.len() != PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1
            || delta.encrypted_outputs.len() != PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1
            || delta.nullifiers.iter().any(PrivacyNullifierV1::is_zero)
            || delta
                .output_commitments
                .iter()
                .any(PrivacyCommitmentV1::is_zero)
            || delta
                .nullifiers
                .iter()
                .copied()
                .collect::<BTreeSet<_>>()
                .len()
                != delta.nullifiers.len()
            || delta
                .output_commitments
                .iter()
                .copied()
                .collect::<BTreeSet<_>>()
                .len()
                != delta.output_commitments.len()
        {
            return Err(PrivateSettlementStateErrorV1::PoolBinding);
        }
        for (index, encrypted) in delta.encrypted_outputs.iter().enumerate() {
            if encrypted.recipient.is_zero()
                || encrypted.ephemeral_public_key.is_zero()
                || encrypted.commitment != delta.output_commitments[index]
                || encrypted.ciphertext.len() != PRIVACY_IVM_PRIVATE_ENCRYPTED_OUTPUT_BYTES_V1
                || encrypted.ciphertext.get(..4) != Some(b"IPNE".as_slice())
                || encrypted.ciphertext[4..].iter().all(|byte| *byte == 0)
            {
                return Err(PrivateSettlementStateErrorV1::PoolBinding);
            }
        }
        if delta.anchor_epoch == 0
            || delta.anchor_root.is_zero()
            || delta.anchor_epoch > self.epoch
            || (delta.anchor_epoch == self.epoch && delta.anchor_root != self.root)
        {
            return Err(PrivateSettlementStateErrorV1::Anchor);
        }
        Ok(())
    }

    /// Append a globally certified delta's outputs to this head.
    ///
    /// Runs [`Self::validate_certified_delta`] at `finalized_height` and then
    /// derives the only successor: the three outputs appended in statement
    /// order to this frontier, at the next epoch. Two legs anchored at the same
    /// root apply one after the other in block order.
    fn apply_certified_delta(
        &self,
        delta: &PrivateSettlementDeltaV1,
        governance: &PrivateSettlementPoolGovernanceProjectionV1,
        authority_context_height: u64,
        expiry_height: u64,
        finalized_height: u64,
    ) -> Result<Self, PrivateSettlementStateErrorV1> {
        self.validate_certified_delta(
            delta,
            governance,
            authority_context_height,
            expiry_height,
            finalized_height,
        )?;
        let successor = self.successor(&delta.output_commitments)?;
        let next = Self {
            version: self.version,
            route: self.route,
            pool_id: self.pool_id,
            restricted_pool_policy_digest: self.restricted_pool_policy_digest,
            epoch: successor.epoch,
            root: successor.root,
            tree_size: successor.tree_size,
            leaf: successor.leaf,
            ommers: successor.ommers,
        };
        next.validate()?;
        Ok(next)
    }

    /// Append one previously verified token's outputs to this head.
    #[cfg(test)]
    fn apply_verified(
        &self,
        verified: &ValidatedPrivateSettlementLegV1,
    ) -> Result<Self, PrivateSettlementStateErrorV1> {
        self.validate()?;
        verified.validate_digest()?;
        if verified.route != self.route
            || verified.pool_id != self.pool_id
            || verified.restricted_pool_policy_digest != self.restricted_pool_policy_digest
        {
            return Err(PrivateSettlementStateErrorV1::PoolBinding);
        }
        let (anchor_epoch, anchor_root) = verified.anchor();
        if anchor_epoch == 0
            || anchor_epoch > self.epoch
            || (anchor_epoch == self.epoch && anchor_root != self.root)
        {
            return Err(PrivateSettlementStateErrorV1::Anchor);
        }
        let successor = self.successor(verified.output_commitments())?;
        let next = Self {
            version: self.version,
            route: self.route,
            pool_id: self.pool_id,
            restricted_pool_policy_digest: self.restricted_pool_policy_digest,
            epoch: successor.epoch,
            root: successor.root,
            tree_size: successor.tree_size,
            leaf: successor.leaf,
            ommers: successor.ommers,
        };
        next.validate()?;
        Ok(next)
    }
}

/// Fsync-backed availability evidence minted by the restricted sidecar store.
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_core::private_settlement::state::PrivateSettlementDurableAvailabilityV1"
)]
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode)]
pub struct PrivateSettlementDurableAvailabilityV1 {
    payload_digest: Hash,
    persisted_record_digest: Hash,
    payload_bytes: u64,
    fsync_generation: u64,
    evidence_digest: Hash,
}

impl PrivateSettlementDurableAvailabilityV1 {
    /// Mint evidence only after the sidecar record and parent directory are durable.
    pub(super) fn new(
        payload_digest: Hash,
        persisted_record_digest: Hash,
        payload_bytes: u64,
        fsync_generation: u64,
    ) -> Result<Self, PrivateSettlementStateErrorV1> {
        if payload_digest == zero_hash_v1()
            || persisted_record_digest == zero_hash_v1()
            || payload_bytes == 0
            || fsync_generation == 0
        {
            return Err(PrivateSettlementStateErrorV1::Availability);
        }
        let mut evidence = Self {
            payload_digest,
            persisted_record_digest,
            payload_bytes,
            fsync_generation,
            evidence_digest: zero_hash_v1(),
        };
        evidence.evidence_digest = evidence.computed_digest()?;
        Ok(evidence)
    }

    fn computed_digest(&self) -> Result<Hash, PrivateSettlementStateErrorV1> {
        canonical_digest_v1(
            DURABLE_AVAILABILITY_DIGEST_DOMAIN_V1,
            &(
                self.payload_digest,
                self.persisted_record_digest,
                self.payload_bytes,
                self.fsync_generation,
            ),
        )
        .map_err(|_| PrivateSettlementStateErrorV1::CanonicalEncoding)
    }

    fn validate_for(
        &self,
        payload: &PrivateSettlementLegPayloadV1,
    ) -> Result<(), PrivateSettlementStateErrorV1> {
        let expected_payload_digest = payload
            .payload_digest()
            .map_err(|_| PrivateSettlementStateErrorV1::CanonicalEncoding)?;
        let expected_bytes = u64::try_from(
            payload
                .canonical_bytes_len()
                .map_err(|_| PrivateSettlementStateErrorV1::CanonicalEncoding)?,
        )
        .map_err(|_| PrivateSettlementStateErrorV1::Availability)?;
        if self.payload_digest != expected_payload_digest
            || self.payload_bytes != expected_bytes
            || self.persisted_record_digest == zero_hash_v1()
            || self.fsync_generation == 0
            || self.evidence_digest != self.computed_digest()?
        {
            return Err(PrivateSettlementStateErrorV1::Availability);
        }
        Ok(())
    }

    /// Self-authenticating digest persisted in verified-leg tokens.
    #[must_use]
    pub(super) const fn evidence_digest(&self) -> Hash {
        self.evidence_digest
    }
}

/// The frontier one append derives from a pool head; never persisted or signed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateSettlementSuccessorFrontierV1 {
    pub(crate) epoch: u64,
    pub(crate) root: PrivacyRootV1,
    pub(super) tree_size: u64,
    pub(super) leaf: Option<[u8; 32]>,
    pub(super) ommers: Vec<[u8; 32]>,
}

#[cfg(any(test, feature = "iroha-core-tests"))]
impl PrivateSettlementSuccessorFrontierV1 {
    /// The epoch and root this frontier commits, for fixtures outside this
    /// module that bind a statement to a governed pool head.
    pub(crate) const fn epoch_and_root_for_tests_v1(&self) -> (u64, PrivacyRootV1) {
        (self.epoch, self.root)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_core::private_settlement::state::PrivateSettlementVerifiedLegDigestMaterialV1"
)]
struct PrivateSettlementVerifiedLegDigestMaterialV1 {
    manifest_digest: Hash,
    statement_digest: Hash,
    approvals_digest: Hash,
    durable_availability_digest: Hash,
    restricted_pool_policy_digest: Hash,
    verified_at_height: u64,
    delta: PrivateSettlementDeltaV1,
}

/// Unforgeable-in-API token proving that one leg passed every Prepare gate.
///
/// The fields remain private and the token is revalidated after decode.  It is
/// deliberately persisted with staged locks so a restart can reconstruct and
/// reject conflicting nullifier/output reservations. It carries no successor:
/// finalization derives that from the head current at its block.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_settlement::state::ValidatedPrivateSettlementLegV1")]
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode)]
pub struct ValidatedPrivateSettlementLegV1 {
    route: PrivateSettlementRouteV1,
    pool_id: PrivacyPoolIdV1,
    restricted_pool_policy_digest: Hash,
    manifest_digest: Hash,
    statement_digest: Hash,
    approvals_digest: Hash,
    durable_availability_digest: Hash,
    verified_at_height: u64,
    delta: PrivateSettlementDeltaV1,
    verification_digest: Hash,
}

impl ValidatedPrivateSettlementLegV1 {
    fn digest_material(&self) -> PrivateSettlementVerifiedLegDigestMaterialV1 {
        PrivateSettlementVerifiedLegDigestMaterialV1 {
            manifest_digest: self.manifest_digest,
            statement_digest: self.statement_digest,
            approvals_digest: self.approvals_digest,
            durable_availability_digest: self.durable_availability_digest,
            restricted_pool_policy_digest: self.restricted_pool_policy_digest,
            verified_at_height: self.verified_at_height,
            delta: self.delta.clone(),
        }
    }

    pub(super) fn validate_digest(&self) -> Result<(), PrivateSettlementStateErrorV1> {
        if self.route != self.delta.route
            || self.pool_id != self.delta.pool_id
            || self.restricted_pool_policy_digest == zero_hash_v1()
            || self.manifest_digest == zero_hash_v1()
            || self.statement_digest == zero_hash_v1()
            || self.approvals_digest == zero_hash_v1()
            || self.durable_availability_digest == zero_hash_v1()
            || self.verified_at_height == 0
            || self.verification_digest
                != canonical_digest_v1(VERIFIED_LEG_DIGEST_DOMAIN_V1, &self.digest_material())
                    .map_err(|_| PrivateSettlementStateErrorV1::CanonicalEncoding)?
        {
            return Err(PrivateSettlementStateErrorV1::VerifiedToken);
        }
        Ok(())
    }

    /// Rebind a decoded token to the exact immutable sidecar material.
    pub(super) fn validate_against_payload(
        &self,
        manifest: &AtomicPrivateSettlementV1,
        payload: &PrivateSettlementLegPayloadV1,
        durable_availability_digest: Hash,
    ) -> Result<(), PrivateSettlementStateErrorV1> {
        self.validate_digest()?;
        let manifest_digest = manifest
            .manifest_digest()
            .map_err(|_| PrivateSettlementStateErrorV1::CanonicalEncoding)?;
        let statement_digest = payload
            .statement
            .digest()
            .map_err(|_| PrivateSettlementStateErrorV1::CanonicalEncoding)?;
        if self.manifest_digest != manifest_digest
            || self.statement_digest != statement_digest
            || self.durable_availability_digest != durable_availability_digest
            || self.delta != payload.delta
            || self.route != payload.statement.route
            || self.pool_id != payload.statement.pool_id
        {
            return Err(PrivateSettlementStateErrorV1::VerifiedToken);
        }
        Ok(())
    }

    /// Rebind a decoded token to the exact canonical approval set.
    pub(super) fn validate_against_approvals(
        &self,
        approvals: &[PrivateSettlementAuditApprovalV1],
    ) -> Result<(), PrivateSettlementStateErrorV1> {
        self.validate_digest()?;
        if self.approvals_digest != private_settlement_approvals_digest_v1(approvals)? {
            return Err(PrivateSettlementStateErrorV1::VerifiedToken);
        }
        Ok(())
    }

    /// Fixed validator-derived delta authorized for global atomic application.
    #[must_use]
    pub(crate) const fn delta(&self) -> &PrivateSettlementDeltaV1 {
        &self.delta
    }

    /// Digest persisted in the sidecar journal and Prepare vote.
    #[must_use]
    pub(crate) const fn verification_digest(&self) -> Hash {
        self.verification_digest
    }

    /// Pool whose nullifiers and outputs this leg reserves.
    #[must_use]
    pub(super) const fn pool_id(&self) -> PrivacyPoolIdV1 {
        self.pool_id
    }

    /// Retained root this verified leg proves membership under, with its epoch.
    #[cfg(test)]
    #[must_use]
    pub(super) const fn anchor(&self) -> (u64, PrivacyRootV1) {
        (self.delta.anchor_epoch, self.delta.anchor_root)
    }

    /// Fixed nullifiers reserved until global commit or terminal release.
    #[must_use]
    pub(super) fn nullifiers(&self) -> &[PrivacyNullifierV1] {
        &self.delta.nullifiers
    }

    /// Fixed output commitments reserved until global commit or terminal release.
    #[must_use]
    pub(super) fn output_commitments(&self) -> &[PrivacyCommitmentV1] {
        &self.delta.output_commitments
    }

    /// Authoritative height at which the complete verification finished.
    #[must_use]
    pub(super) const fn verified_at_height(&self) -> u64 {
        self.verified_at_height
    }

    /// Compare the immutable transition evidence while ignoring retry height.
    ///
    /// A committee may re-run verification after restart at a later height.
    /// The freshly minted token then has a different verification digest only
    /// because `verified_at_height` changed. Durable staging is idempotent when
    /// every semantic input and reserved state transition is otherwise exact.
    pub(super) fn same_transition_as(
        &self,
        other: &Self,
    ) -> Result<bool, PrivateSettlementStateErrorV1> {
        self.validate_digest()?;
        other.validate_digest()?;
        Ok(self.route == other.route
            && self.pool_id == other.pool_id
            && self.restricted_pool_policy_digest == other.restricted_pool_policy_digest
            && self.manifest_digest == other.manifest_digest
            && self.statement_digest == other.statement_digest
            && self.approvals_digest == other.approvals_digest
            && self.durable_availability_digest == other.durable_availability_digest
            && self.delta == other.delta)
    }
}

/// Verify one complete leg anchored at a retained root and mint its token.
///
/// `anchor_retained` is the caller's lookup of the statement's exact
/// `(pool, anchor_epoch, anchor_root)` row in the committed retained-root table.
/// The sidecar store may supply an exact prior verification of the ordinary
/// proof. No committed-state or final artifact check is cached.
#[allow(clippy::too_many_arguments)]
pub fn validate_private_settlement_leg_v1(
    store: &PrivateSettlementFileSidecarStoreV1,
    manifest: &AtomicPrivateSettlementV1,
    payload: &PrivateSettlementLegPayloadV1,
    policy: &PrivateSettlementAuditPolicyV1,
    approvals: &[PrivateSettlementAuditApprovalV1],
    availability: &PrivateSettlementDurableAvailabilityV1,
    pool_state: &PrivateSettlementPoolStateV1,
    pool_governance: &PrivateSettlementPoolGovernanceProjectionV1,
    anchor_retained: bool,
    existing_nullifiers: &BTreeSet<PrivacyNullifierV1>,
    existing_commitments: &BTreeSet<PrivacyCommitmentV1>,
    canonical_genesis_hash: [u8; 32],
    current_height: u64,
) -> Result<ValidatedPrivateSettlementLegV1, PrivateSettlementStateErrorV1> {
    validate_private_settlement_leg_with_proof_verifier_v1(
        manifest,
        payload,
        policy,
        approvals,
        availability,
        pool_state,
        pool_governance,
        anchor_retained,
        existing_nullifiers,
        existing_commitments,
        current_height,
        || {
            if store.admission_verified_proof_v1(
                manifest,
                payload,
                canonical_genesis_hash,
                current_height,
            ) {
                return Ok(());
            }
            verify_atomic_private_settlement_v1(
                manifest,
                &payload.statement,
                canonical_genesis_hash,
                current_height,
                &payload.proof,
            )
        },
    )
}

/// Class of a native verifier failure on the committee path.
///
/// Classification only: every failure stays a failure. A public relation
/// failure and a proof that does not verify are the proof refusal. A local
/// resource limit and a local invariant or profile fault have not judged the
/// proof and keep their own classes, as on the share-admission route, so the
/// committee does not answer them as a refusal of the leg.
fn private_settlement_proof_error_v1(
    error: AtomicPrivateSettlementProofErrorV1,
) -> PrivateSettlementStateErrorV1 {
    match error {
        AtomicPrivateSettlementProofErrorV1::Relation(_)
        | AtomicPrivateSettlementProofErrorV1::InvalidProof => PrivateSettlementStateErrorV1::Proof,
        AtomicPrivateSettlementProofErrorV1::ResourceLimit => {
            PrivateSettlementStateErrorV1::ProofResourceLimit
        }
        // The verifier draws no entropy and never self-verifies; these come
        // only from proving and would be local faults here.
        AtomicPrivateSettlementProofErrorV1::ProverInvariant
        | AtomicPrivateSettlementProofErrorV1::SelfVerification
        | AtomicPrivateSettlementProofErrorV1::RandomnessUnavailable
        | AtomicPrivateSettlementProofErrorV1::UnhealthyRandomness => {
            PrivateSettlementStateErrorV1::ProofFault
        }
    }
}

/// Verify the temporary funding append at the leg's retained anchor.
///
/// Each intervening settlement has appended exactly the fixed output slots.
/// The proof authenticates both the first empty leaf there and its replacement
/// by the funded commitment. Neither becomes a leaf of the committed tree.
pub(super) fn validate_private_settlement_funding_root_v1(
    pool_state: &PrivateSettlementPoolStateV1,
    anchor_epoch: u64,
    anchor_root: PrivacyRootV1,
    funding: &iroha_data_model::nexus::account_bridge::PrivateSettlementFundingRootV1,
    already_finalized: bool,
) -> Result<(), PrivateSettlementStateErrorV1> {
    use iroha_core_privacy::privacy_engines::proof_managed_accumulator::verify_private_settlement_funding_path_v1;
    if already_finalized {
        return Err(PrivateSettlementStateErrorV1::ReplayConflict);
    }
    let advanced = pool_state
        .epoch
        .checked_sub(anchor_epoch)
        .and_then(|legs| legs.checked_mul(PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1 as u64));
    if advanced.and_then(|n| pool_state.tree_size.checked_sub(n))
        != Some(u64::from(funding.position))
    {
        return Err(PrivateSettlementStateErrorV1::PoolInvariant);
    }
    verify_private_settlement_funding_path_v1(
        settlement_namespace_v1(pool_state.pool_id)?,
        anchor_root,
        funding,
    )
    .map_err(|_| PrivateSettlementStateErrorV1::PoolInvariant)
}

/// Check a participant's spend and output keys against the selected pool's replay sets.
///
/// # Errors
/// Returns [`PrivateSettlementStateErrorV1::ReplayConflict`] if any key was already used.
pub fn check_private_settlement_replay_v1(
    statement: &PrivateSettlementProofStatementV1,
    existing_nullifiers: &BTreeSet<PrivacyNullifierV1>,
    existing_commitments: &BTreeSet<PrivacyCommitmentV1>,
) -> Result<(), PrivateSettlementStateErrorV1> {
    if statement
        .nullifiers
        .iter()
        .any(|nullifier| existing_nullifiers.contains(nullifier))
        || statement
            .output_commitments
            .iter()
            .any(|commitment| existing_commitments.contains(commitment))
    {
        return Err(PrivateSettlementStateErrorV1::ReplayConflict);
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_private_settlement_leg_with_proof_verifier_v1<F>(
    manifest: &AtomicPrivateSettlementV1,
    payload: &PrivateSettlementLegPayloadV1,
    policy: &PrivateSettlementAuditPolicyV1,
    approvals: &[PrivateSettlementAuditApprovalV1],
    availability: &PrivateSettlementDurableAvailabilityV1,
    pool_state: &PrivateSettlementPoolStateV1,
    pool_governance: &PrivateSettlementPoolGovernanceProjectionV1,
    anchor_retained: bool,
    existing_nullifiers: &BTreeSet<PrivacyNullifierV1>,
    existing_commitments: &BTreeSet<PrivacyCommitmentV1>,
    current_height: u64,
    verify_proof: F,
) -> Result<ValidatedPrivateSettlementLegV1, PrivateSettlementStateErrorV1>
where
    F: FnOnce() -> Result<(), AtomicPrivateSettlementProofErrorV1>,
{
    pool_state.validate()?;
    pool_governance.validate_against_policy_at(policy, manifest.authority_context_height)?;
    payload
        .validate_against(manifest, policy)
        .map_err(|_| PrivateSettlementStateErrorV1::Payload)?;
    availability.validate_for(payload)?;
    validate_private_settlement_audit_approvals_v1(approvals, policy, payload, current_height)
        .map_err(|_| PrivateSettlementStateErrorV1::Approvals)?;

    if pool_governance.governance_digest == zero_hash_v1()
        || pool_governance.governance_digest != pool_state.restricted_pool_policy_digest
        || pool_governance.route != payload.statement.route
        || pool_governance.pool_id != payload.statement.pool_id
        || pool_governance.asset_binding_commitment != payload.statement.asset_binding_commitment
        || pool_governance
            .lifecycle
            .retirement_height
            .is_some_and(|retirement| manifest.expiry_height >= retirement)
        || payload.statement.route != pool_state.route
        || payload.statement.pool_id != pool_state.pool_id
    {
        return Err(PrivateSettlementStateErrorV1::PoolBinding);
    }
    let anchor_epoch = payload.statement.anchor_epoch;
    if !anchor_retained
        || !iroha_data_model::nexus::private_settlement_anchor_in_window_v1(
            pool_state.epoch,
            anchor_epoch,
        )
        || (anchor_epoch == pool_state.epoch && payload.statement.anchor_root != pool_state.root)
    {
        return Err(PrivateSettlementStateErrorV1::Anchor);
    }
    check_private_settlement_replay_v1(
        &payload.statement,
        existing_nullifiers,
        existing_commitments,
    )?;

    if let Some(funding) = &payload.statement.account_funding {
        validate_private_settlement_funding_root_v1(
            pool_state,
            anchor_epoch,
            payload.statement.anchor_root,
            funding,
            existing_commitments.contains(&funding.commitment),
        )?;
    }
    // Every gate above reads only public state and the leg's own bytes. Even
    // an exact admission verdict is consulted only after these gates pass.
    verify_proof().map_err(private_settlement_proof_error_v1)?;
    let manifest_digest = manifest
        .manifest_digest()
        .map_err(|_| PrivateSettlementStateErrorV1::CanonicalEncoding)?;
    let statement_digest = payload
        .statement
        .digest()
        .map_err(|_| PrivateSettlementStateErrorV1::CanonicalEncoding)?;
    let approvals_digest = private_settlement_approvals_digest_v1(approvals)?;
    let mut verified = ValidatedPrivateSettlementLegV1 {
        route: pool_state.route,
        pool_id: pool_state.pool_id,
        restricted_pool_policy_digest: pool_governance.governance_digest,
        manifest_digest,
        statement_digest,
        approvals_digest,
        durable_availability_digest: availability.evidence_digest,
        verified_at_height: current_height,
        delta: payload.delta.clone(),
        verification_digest: zero_hash_v1(),
    };
    verified.verification_digest =
        canonical_digest_v1(VERIFIED_LEG_DIGEST_DOMAIN_V1, &verified.digest_material())
            .map_err(|_| PrivateSettlementStateErrorV1::CanonicalEncoding)?;
    verified.validate_digest()?;
    Ok(verified)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
/// Run every committee state gate with a caller-observed stand-in for the STARK verifier.
///
/// This test-only seam lets a test see whether, and how often, a leg reaches
/// proof verification. The stand-in returns what the native verifier returns,
/// and its result takes the same classification as the real verifier's.
pub fn validate_private_settlement_leg_with_proof_probe_for_test_v1<F>(
    manifest: &AtomicPrivateSettlementV1,
    payload: &PrivateSettlementLegPayloadV1,
    policy: &PrivateSettlementAuditPolicyV1,
    approvals: &[PrivateSettlementAuditApprovalV1],
    availability: &PrivateSettlementDurableAvailabilityV1,
    pool_state: &PrivateSettlementPoolStateV1,
    pool_governance: &PrivateSettlementPoolGovernanceProjectionV1,
    anchor_retained: bool,
    existing_nullifiers: &BTreeSet<PrivacyNullifierV1>,
    existing_commitments: &BTreeSet<PrivacyCommitmentV1>,
    current_height: u64,
    verify_proof: F,
) -> Result<ValidatedPrivateSettlementLegV1, PrivateSettlementStateErrorV1>
where
    F: FnOnce() -> Result<(), AtomicPrivateSettlementProofErrorV1>,
{
    validate_private_settlement_leg_with_proof_verifier_v1(
        manifest,
        payload,
        policy,
        approvals,
        availability,
        pool_state,
        pool_governance,
        anchor_retained,
        existing_nullifiers,
        existing_commitments,
        current_height,
        verify_proof,
    )
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
/// Exercise every committee state gate except the independently tested STARK verifier.
///
/// This test-only seam keeps the large state-gate matrix fast and diagnostic;
/// the real proof-bearing owner bundle and committee path are covered by the
/// private-settlement proof and sidecar integration tests.
pub fn validate_private_settlement_leg_without_proof_for_test_v1(
    manifest: &AtomicPrivateSettlementV1,
    payload: &PrivateSettlementLegPayloadV1,
    policy: &PrivateSettlementAuditPolicyV1,
    approvals: &[PrivateSettlementAuditApprovalV1],
    availability: &PrivateSettlementDurableAvailabilityV1,
    pool_state: &PrivateSettlementPoolStateV1,
    pool_governance: &PrivateSettlementPoolGovernanceProjectionV1,
    anchor_retained: bool,
    existing_nullifiers: &BTreeSet<PrivacyNullifierV1>,
    existing_commitments: &BTreeSet<PrivacyCommitmentV1>,
    current_height: u64,
) -> Result<ValidatedPrivateSettlementLegV1, PrivateSettlementStateErrorV1> {
    validate_private_settlement_leg_with_proof_verifier_v1(
        manifest,
        payload,
        policy,
        approvals,
        availability,
        pool_state,
        pool_governance,
        anchor_retained,
        existing_nullifiers,
        existing_commitments,
        current_height,
        || Ok(()),
    )
}

#[cfg(test)]
pub fn validated_private_settlement_leg_for_sidecar_test_v1(
    manifest: &AtomicPrivateSettlementV1,
    payload: &PrivateSettlementLegPayloadV1,
    approvals: &[PrivateSettlementAuditApprovalV1],
    durable_availability_digest: Hash,
    verified_at_height: u64,
) -> ValidatedPrivateSettlementLegV1 {
    let restricted_pool_policy_digest = Hash::new(b"private-settlement-test-pool-policy");
    let mut verified = ValidatedPrivateSettlementLegV1 {
        route: payload.statement.route,
        pool_id: payload.statement.pool_id,
        restricted_pool_policy_digest,
        manifest_digest: manifest.manifest_digest().expect("test manifest digest"),
        statement_digest: payload.statement.digest().expect("test statement digest"),
        approvals_digest: private_settlement_approvals_digest_v1(approvals)
            .expect("test approvals digest"),
        durable_availability_digest,
        verified_at_height,
        delta: payload.delta.clone(),
        verification_digest: zero_hash_v1(),
    };
    verified.verification_digest =
        canonical_digest_v1(VERIFIED_LEG_DIGEST_DOMAIN_V1, &verified.digest_material())
            .expect("test verified-leg digest");
    verified.validate_digest().expect("test verified-leg token");
    verified
}

/// Redacted state-validation failure before Prepare or atomic application.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSettlementStateErrorV1 {
    /// Persisted pool governance or compact frontier is invalid.
    #[error("private-settlement pool state is invalid")]
    PoolInvariant,
    /// Restricted one-pool-to-one-asset governance is invalid or stale.
    #[error("private-settlement restricted pool governance is invalid")]
    PoolGovernance,
    /// Public payload objects or availability metadata are invalid.
    #[error("private-settlement leg payload is invalid")]
    Payload,
    /// Sidecar bytes are not proven durable and exact.
    #[error("private-settlement durable availability evidence is invalid")]
    Availability,
    /// Auditor approvals are insufficient, invalid, or mismatched.
    #[error("private-settlement auditor approvals are invalid")]
    Approvals,
    /// Settlement-only proof verification failed.
    #[error("private-settlement proof verification failed")]
    Proof,
    /// The native proof verifier ran out of a local resource, such as a
    /// failed allocation, before it judged the proof.
    #[error("private-settlement proof verification ran out of a local resource")]
    ProofResourceLimit,
    /// The native proof verifier stopped on a local invariant or profile fault
    /// before it judged the proof.
    #[error("private-settlement proof verification stopped on a local fault")]
    ProofFault,
    /// The leg's route, pool, governance or fixed public shape differs from authoritative state.
    #[error("private-settlement leg does not bind its governed pool")]
    PoolBinding,
    /// The leg's anchor is not a retained root of its pool inside the anchor window.
    #[error("private-settlement anchor is not a retained root inside the anchor window")]
    Anchor,
    /// A nullifier or output commitment is already visible or reserved.
    #[error("private-settlement state item conflicts with an existing reservation")]
    ReplayConflict,
    /// The compact successor frontier could not be derived, including a full tree.
    #[error("private-settlement successor frontier derivation failed")]
    SuccessorDerivation,
    /// Persisted verified-leg evidence was malformed or substituted.
    #[error("private-settlement verified-leg token is invalid")]
    VerifiedToken,
    /// Canonical Norito encoding unexpectedly failed.
    #[error("private-settlement canonical encoding failed")]
    CanonicalEncoding,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::private_settlement::sidecar_store::tests::sidecar_fixture;
    use iroha_model_base::{topology::DataSpaceId, topology::LaneId};

    #[test]
    fn replay_check_distinguishes_fresh_legs_from_used_inputs_and_outputs() {
        let statement = sidecar_fixture().sidecar.payload.statement;
        let unused = BTreeSet::new();
        assert_eq!(
            check_private_settlement_replay_v1(&statement, &unused, &BTreeSet::new()),
            Ok(())
        );
        for n in &statement.nullifiers {
            assert_eq!(
                check_private_settlement_replay_v1(
                    &statement,
                    &BTreeSet::from([*n]),
                    &BTreeSet::new()
                ),
                Err(PrivateSettlementStateErrorV1::ReplayConflict)
            );
        }
        for cm in &statement.output_commitments {
            assert_eq!(
                check_private_settlement_replay_v1(&statement, &unused, &BTreeSet::from([*cm])),
                Err(PrivateSettlementStateErrorV1::ReplayConflict)
            );
        }
    }

    #[test]
    fn successor_epoch_and_root_for_tests_are_the_frontier_fields() {
        let pool = PrivateSettlementPoolStateV1::bootstrap(
            route(1),
            PrivacyPoolIdV1::new([0x11; 32]),
            Hash::new(b"restricted pool policy"),
            &[commitment(0x21)],
        )
        .expect("governed pool");
        let successor = pool
            .successor(&[commitment(0x41), commitment(0x42), commitment(0x43)])
            .expect("successor frontier");
        assert_eq!(
            successor.epoch_and_root_for_tests_v1(),
            (successor.epoch, successor.root)
        );
        assert_eq!(successor.epoch, pool.epoch() + 1);
        assert_ne!(successor.root, pool.root());
    }

    #[test]
    fn account_funding_root_extends_the_committed_frontier_by_one_new_commitment() {
        use iroha_core_privacy::privacy_engines::proof_managed_accumulator::private_settlement_funding_path_v1;
        use iroha_data_model::nexus::account_bridge::PrivateSettlementFundingRootV1;
        let fixture = sidecar_fixture();
        let projection =
            PrivateSettlementPoolGovernanceProjectionV1::from_restricted(&fixture.pool_governance)
                .expect("governance projection");
        let pool = PrivateSettlementPoolStateV1::bootstrap(
            projection.route,
            projection.pool_id,
            projection.governance_digest,
            &[commitment(0x21), commitment(0x22)],
        )
        .expect("governed pool");
        let funded = commitment(0x31);
        let path = private_settlement_funding_path_v1(
            settlement_namespace_v1(pool.pool_id).unwrap(),
            pool.tree_size,
            pool.leaf,
            &pool.ommers,
            pool.root,
            funded,
        )
        .expect("extended frontier");
        let root = path.root;
        let funding = PrivateSettlementFundingRootV1 {
            batch_digest: iroha_crypto::Hash::new([0x41]),
            commitment: funded,
            retirement_nonce: [0x42; 32],
            root,
            position: path.position,
            path: path.path,
        };
        let check = |head: &PrivateSettlementPoolStateV1,
                     evidence: &PrivateSettlementFundingRootV1,
                     used| {
            validate_private_settlement_funding_root_v1(head, pool.epoch, pool.root, evidence, used)
        };
        let other = verified_for(
            &pool,
            vec![commitment(0x44), commitment(0x45), commitment(0x46)],
        );
        let advanced = pool.apply_verified(&other).expect("disjoint append");
        assert_ne!(pool.root, advanced.root);
        assert_eq!(check(&advanced, &funding, false), Ok(()));
        assert_eq!(
            validate_private_settlement_funding_root_v1(
                &advanced,
                advanced.epoch,
                advanced.root,
                &funding,
                false,
            ),
            Err(PrivateSettlementStateErrorV1::PoolInvariant),
            "the same witness cannot be moved to the new head"
        );
        assert_eq!(check(&pool, &funding, false), Ok(()));
        assert_ne!(
            root, pool.root,
            "the funding root is not the committed root"
        );
        for (case, substituted) in [
            (
                "committed root",
                PrivateSettlementFundingRootV1 {
                    root: pool.root,
                    ..funding
                },
            ),
            (
                "root of another commitment",
                PrivateSettlementFundingRootV1 {
                    commitment: commitment(0x32),
                    ..funding
                },
            ),
        ] {
            assert_eq!(
                check(&pool, &substituted, false),
                Err(PrivateSettlementStateErrorV1::PoolInvariant),
                "{case}"
            );
        }
        assert_eq!(
            check(&advanced, &funding, true),
            Err(PrivateSettlementStateErrorV1::ReplayConflict),
            "a funded commitment already in the pool cannot fund a second bundle"
        );
    }

    #[test]
    fn pool_state_and_governance_frames_keep_their_declared_owner_roots() {
        use crate::private_settlement::global_state::tests::assert_private_settlement_frame_v1;

        let fixture = sidecar_fixture();
        let projection =
            PrivateSettlementPoolGovernanceProjectionV1::from_restricted(&fixture.pool_governance)
                .expect("governance projection");
        assert_private_settlement_frame_v1(
            &projection,
            "iroha_data_model::nexus::PrivateSettlementPoolGovernanceProjectionV1",
        );
        let pool = PrivateSettlementPoolStateV1::bootstrap(
            projection.route,
            projection.pool_id,
            projection.governance_digest,
            &[commitment(0x21)],
        )
        .expect("governed pool");
        assert_private_settlement_frame_v1(
            &pool,
            "iroha_data_model::nexus::PrivateSettlementPoolStateV1",
        );
    }

    #[test]
    fn verified_leg_digest_material_retains_its_encode_only_frame_root() {
        use norito::NoritoSchema as _;

        let pool = PrivateSettlementPoolStateV1::bootstrap(
            route(1),
            PrivacyPoolIdV1::new([0x11; 32]),
            Hash::new(b"restricted pool policy"),
            &[commitment(0x21)],
        )
        .expect("governed pool");
        let verified = verified_for(
            &pool,
            vec![commitment(0x41), commitment(0x42), commitment(0x43)],
        );
        let material = verified.digest_material();
        let expected =
            "iroha_core::private_settlement::state::PrivateSettlementVerifiedLegDigestMaterialV1";
        assert_eq!(
            PrivateSettlementVerifiedLegDigestMaterialV1::nominal_name(),
            expected
        );
        assert_eq!(
            PrivateSettlementVerifiedLegDigestMaterialV1::frame_name(),
            expected
        );
        let frame = norito::encode_canonical(&material).expect("encode-only digest frame");
        assert_eq!(
            frame[6..22],
            norito::schema::identity::frame_hash::<PrivateSettlementVerifiedLegDigestMaterialV1>()
        );
        assert_ne!(
            frame[6..22],
            norito::schema::identity::frame_hash::<PrivateSettlementPoolStateV1>()
        );
        let mut changed = material.clone();
        changed.verified_at_height += 1;
        assert_ne!(
            canonical_digest_v1(VERIFIED_LEG_DIGEST_DOMAIN_V1, &material).expect("digest"),
            canonical_digest_v1(VERIFIED_LEG_DIGEST_DOMAIN_V1, &changed).expect("changed digest"),
        );
        // This signing/digest carrier intentionally has no decoding or typed-frame reader.
    }

    fn route(byte: u8) -> PrivateSettlementRouteV1 {
        PrivateSettlementRouteV1 {
            dataspace_id: DataSpaceId::new(u64::from(byte)),
            lane_id: LaneId::new(u32::from(byte)),
            lane_incarnation: Hash::new([byte]),
        }
    }

    fn commitment(byte: u8) -> PrivacyCommitmentV1 {
        PrivacyCommitmentV1::new([byte; 32])
    }

    fn nullifier(byte: u8) -> PrivacyNullifierV1 {
        PrivacyNullifierV1::new([byte; 32])
    }

    #[test]
    fn committee_governance_projection_binds_policy_without_restricted_asset_opening() {
        let fixture = sidecar_fixture();
        let projection =
            PrivateSettlementPoolGovernanceProjectionV1::from_restricted(&fixture.pool_governance)
                .expect("restricted governance projects");
        projection
            .validate_against_policy_at(
                &fixture.sidecar.policy,
                fixture.sidecar.manifest.authority_context_height,
            )
            .expect("public projection binds the governed auditor policy");

        let encoded = norito::encode_canonical(&projection).expect("projection encodes");
        let literal_asset = fixture.pool_governance.body.asset_definition_id.to_string();
        assert!(
            !encoded
                .windows(literal_asset.len())
                .any(|window| window == literal_asset.as_bytes()),
            "committee projection must not contain the literal asset identifier"
        );
        assert!(
            !encoded.windows(32).any(|window| {
                window == fixture.pool_governance.body.asset_binding_salt.as_slice()
            }),
            "committee projection must not contain the asset-binding salt"
        );

        let mut substituted_policy = fixture.sidecar.policy;
        substituted_policy.body.key_epoch += 1;
        substituted_policy.policy_digest = substituted_policy
            .body
            .computed_policy_digest()
            .expect("substituted policy hashes");
        assert_eq!(
            projection.validate_against_policy_at(
                &substituted_policy,
                fixture.sidecar.manifest.authority_context_height,
            ),
            Err(PrivateSettlementStateErrorV1::PoolGovernance)
        );
    }

    fn verified_for(
        state: &PrivateSettlementPoolStateV1,
        outputs: Vec<PrivacyCommitmentV1>,
    ) -> ValidatedPrivateSettlementLegV1 {
        let mut verified = ValidatedPrivateSettlementLegV1 {
            route: state.route,
            pool_id: state.pool_id,
            restricted_pool_policy_digest: state.restricted_pool_policy_digest,
            manifest_digest: Hash::new(b"manifest"),
            statement_digest: Hash::new(b"statement"),
            approvals_digest: Hash::new(b"approvals"),
            durable_availability_digest: Hash::new(b"availability"),
            verified_at_height: 10,
            delta: PrivateSettlementDeltaV1 {
                account_batch_digest: None,
                version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                bundle_id: Hash::new(b"bundle"),
                leg_ordinal: 0,
                route: state.route,
                pool_id: state.pool_id,
                asset_binding_commitment: Hash::new(b"asset binding"),
                anchor_root: state.root,
                anchor_epoch: state.epoch,
                nullifiers: vec![nullifier(0x31), nullifier(0x32)],
                output_commitments: outputs,
                encrypted_outputs: Vec::new(),
                statement_digest: Hash::new(b"statement"),
                proof_digest: Hash::new(b"proof"),
                capsule_digest: Hash::new(b"capsule"),
                audit_policy_digest: Hash::new(b"audit policy"),
                audit_key_epoch: 1,
            },
            verification_digest: zero_hash_v1(),
        };
        verified.verification_digest =
            canonical_digest_v1(VERIFIED_LEG_DIGEST_DOMAIN_V1, &verified.digest_material())
                .expect("verified-leg digest");
        verified.validate_digest().expect("verified-leg token");
        verified
    }

    #[test]
    fn pool_bootstrap_and_verified_application_derive_the_only_successor() {
        let origin = PrivateSettlementPoolStateV1::bootstrap(
            route(1),
            PrivacyPoolIdV1::new([0x11; 32]),
            Hash::new(b"restricted pool policy"),
            &[commitment(0x21)],
        )
        .expect("pool bootstrap");
        let outputs = vec![commitment(0x41), commitment(0x42), commitment(0x43)];
        let verified = verified_for(&origin, outputs.clone());

        let successor = origin.apply_verified(&verified).expect("atomic apply");
        assert_eq!(successor.epoch(), origin.epoch() + 1);
        assert_eq!(
            (successor.epoch(), successor.root()),
            origin
                .successor(&outputs)
                .expect("append")
                .epoch_and_root_for_tests_v1()
        );
        assert_ne!(successor.root(), origin.root());
        assert_eq!(successor.tree_size, origin.tree_size + 3);
        // The anchor stays a valid membership root after the pool moves on: a second
        // leg anchored at the origin appends to the new head.
        let second = verified_for(
            &origin,
            vec![commitment(0x44), commitment(0x45), commitment(0x46)],
        );
        let after_both = successor
            .apply_verified(&second)
            .expect("anchored behind the head");
        assert_eq!(after_both.epoch(), origin.epoch() + 2);
        assert_eq!(after_both.tree_size, origin.tree_size + 6);
    }

    #[test]
    fn application_rejects_an_anchor_the_pool_has_not_reached_or_a_substituted_head_root() {
        let origin = PrivateSettlementPoolStateV1::bootstrap(
            route(2),
            PrivacyPoolIdV1::new([0x12; 32]),
            Hash::new(b"restricted pool policy"),
            &[commitment(0x22)],
        )
        .expect("pool bootstrap");
        let resign = |mut verified: ValidatedPrivateSettlementLegV1| {
            verified.verification_digest =
                canonical_digest_v1(VERIFIED_LEG_DIGEST_DOMAIN_V1, &verified.digest_material())
                    .expect("substituted token digest");
            verified
                .validate_digest()
                .expect("digest is internally consistent");
            verified
        };
        let mut future = verified_for(
            &origin,
            vec![commitment(0x51), commitment(0x52), commitment(0x53)],
        );
        future.delta.anchor_epoch = origin.epoch() + 1;
        assert_eq!(
            origin.apply_verified(&resign(future)),
            Err(PrivateSettlementStateErrorV1::Anchor)
        );
        let mut substituted = verified_for(
            &origin,
            vec![commitment(0x54), commitment(0x55), commitment(0x56)],
        );
        substituted.delta.anchor_root = PrivacyRootV1::new([0x99; 32]);
        assert_eq!(
            origin.apply_verified(&resign(substituted)),
            Err(PrivateSettlementStateErrorV1::Anchor)
        );
    }

    #[test]
    fn verified_transition_identity_ignores_only_retry_height() {
        let origin = PrivateSettlementPoolStateV1::bootstrap(
            route(4),
            PrivacyPoolIdV1::new([0x14; 32]),
            Hash::new(b"restricted pool policy"),
            &[commitment(0x24)],
        )
        .expect("pool bootstrap");
        let first = verified_for(
            &origin,
            vec![commitment(0x61), commitment(0x62), commitment(0x63)],
        );
        let mut retry = first.clone();
        retry.verified_at_height += 1;
        retry.verification_digest =
            canonical_digest_v1(VERIFIED_LEG_DIGEST_DOMAIN_V1, &retry.digest_material())
                .expect("retry token digest");
        assert!(
            first
                .same_transition_as(&retry)
                .expect("valid retry tokens compare")
        );

        retry.delta.nullifiers[0] = nullifier(0x64);
        retry.verification_digest =
            canonical_digest_v1(VERIFIED_LEG_DIGEST_DOMAIN_V1, &retry.digest_material())
                .expect("substituted token digest");
        assert!(
            !first
                .same_transition_as(&retry)
                .expect("digest-valid substitution compares")
        );
    }

    #[test]
    fn pool_bootstrap_rejects_ungoverned_or_zero_origins() {
        let pool_id = PrivacyPoolIdV1::new([0x13; 32]);
        assert_eq!(
            PrivateSettlementPoolStateV1::bootstrap(
                route(3),
                pool_id,
                zero_hash_v1(),
                &[commitment(0x23)],
            ),
            Err(PrivateSettlementStateErrorV1::PoolInvariant)
        );
        assert_eq!(
            PrivateSettlementPoolStateV1::bootstrap(
                route(3),
                pool_id,
                Hash::new(b"restricted pool policy"),
                &[PrivacyCommitmentV1::new([0; 32])],
            ),
            Err(PrivateSettlementStateErrorV1::PoolInvariant)
        );
    }
}
