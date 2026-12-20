//! Complete native validator epochs and the boundary results authorized by their incumbents.
//!
//! A generation owns the ordered consensus roster; a scheduling authorization owns an epoch and its
//! bounds. These bodies contain no certificate and therefore cannot authenticate themselves.

mod authorization;
mod generation;
mod voting_upgrade;

pub use voting_upgrade::{VOTING_UPGRADE_VERSION, ValidatorVotingUpgradeV1};

pub use authorization::{
    BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, ValidatorEpochAuthorizationErrorV1,
    ValidatorEpochAuthorizationV1, ValidatorEpochDecisionV1,
};
pub use generation::ValidatorGenerationV1;

use iroha_crypto::{Algorithm, Hash, HashOf};
use iroha_model_base::peer::PeerId;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use crate::{
    DeriveJsonDeserialize, DeriveJsonSerialize, NetworkId, block::BlockHeader,
    nexus::ValidatorCommitteePreparationV1, parameter::system::ConsensusMode,
};

/// Largest first-release native voting committee.
pub const MAX_VALIDATORS: usize = 31;
const EPOCH_DOMAIN: &[u8] = b"iroha:native-validator-epoch:v1";
const SEAT_DOMAIN: &[u8] = b"iroha:validator-seat:v1";

/// One equal-vote consensus member and its original proof of possession.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::sumeragi::epoch::ValidatorCommitteeMemberV1")]
pub struct ValidatorCommitteeMemberV1 {
    /// Canonical validator peer identity.
    pub validator: PeerId,
    /// Original consensus proof for this exact peer, retained across scheduling epochs.
    pub proof_of_possession: Vec<u8>,
}

/// Complete context whose identity every native signature binds.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::sumeragi::epoch::ValidatorEpochContextV1")]
pub struct ValidatorEpochContextV1 {
    /// Exact signed genesis availability layout, immutable across epoch transitions.
    pub da_layout: iroha_sumeragi::availability::DataAvailabilityLayout,
    /// Sole first-release layout version, 1.
    pub version: u16,
    /// Exact genesis-derived network.
    pub network_id: NetworkId,
    /// Authenticated committee-selection policy.
    pub mode: ConsensusMode,
    /// Exact scheduling epoch, bounds, validator generation, predecessor and beacon binding.
    pub authorization: ValidatorEpochAuthorizationV1,
    /// Canonically ordered, equal-vote committee and original consensus proofs.
    pub committee: Vec<ValidatorCommitteeMemberV1>,
    /// Fresh boundary-derived leader randomness; genesis uses its signed initial seed.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub leader_seed: [u8; 32],
}

impl ValidatorEpochContextV1 {
    /// Validate the complete roster, every ordered consensus proof and its authorized generation.
    ///
    /// This does not establish finality. The caller must authenticate signed genesis or the
    /// exact predecessor boundary's native certificate before accepting the context.
    ///
    /// # Errors
    /// Rejects identity, ordering, key, proof, geometry, seed, and epoch-bound mismatches.
    pub fn validate(&self) -> Result<(), String> {
        #[cfg(test)]
        validation_counts::note();
        self.da_layout
            .validate()
            .map_err(|error| error.to_string())?;
        if self.version != 1 || self.leader_seed == [0; 32] {
            return Err("invalid native epoch version or leader seed".into());
        }
        validate_committee(&self.committee)?;
        #[cfg(not(all(test, sumeragi_model_mutation = "DM16")))]
        self.authorization
            .validate_against_committee(
                self.network_id,
                self.authorization.authority_generation,
                &self.committee,
            )
            .map_err(|error| error.to_string())?;
        // DM16 restores only the former owning projection for this exact relation.
        #[cfg(all(test, sumeragi_model_mutation = "DM16"))]
        self.authorization
            .validate_against_generation(&self.generation())
            .map_err(|error| error.to_string())?;
        if self.authorization.version == VOTING_UPGRADE_VERSION
            && (self.mode != ConsensusMode::Npos || self.validator_algorithm()? != Algorithm::MlDsa)
        {
            return Err("voting upgrade requires an NPoS ML-DSA committee".into());
        }
        let length = self
            .authorization
            .last_height
            .checked_sub(self.authorization.first_height)
            .and_then(|length| length.checked_add(1))
            .ok_or("native epoch interval overflows")?;
        if self.mode == ConsensusMode::Npos && length < 3 {
            return Err("native NPoS epoch must leave a real preboundary pulse and parent".into());
        }
        // The first B−2 freeze requires a certified successor of genesis.
        // Later epochs can place the freeze in their first height.
        if self.authorization.beacon == BeaconEpochBindingV1::PqV1
            && (self.mode != ConsensusMode::Npos
                || self.validator_algorithm()? != Algorithm::MlDsa
                || (self.authorization.decision == ValidatorEpochDecisionV1::Genesis && length < 4))
        {
            return Err(
                "PQ beacon requires NPoS, ML-DSA and a certified first freeze height".into(),
            );
        }
        Ok(())
    }

    /// Native voting algorithm of this epoch. Ordinary rotations preserve it.
    ///
    /// # Errors
    /// Rejects an empty committee or an unreadable identity. Call [`Self::validate`]
    /// first to check homogeneity, key widths and possession of every seat.
    pub fn validator_algorithm(&self) -> Result<Algorithm, String> {
        committee_algorithm(&self.committee)
    }

    /// Bind a complete frozen target to this validated E+1 context.
    ///
    /// # Errors
    /// Rejects a foreign voting suite outside an explicit, one-way NPoS preparation.
    pub fn validate_preparation(
        &self,
        preparation: &ValidatorCommitteePreparationV1,
    ) -> Result<(), String> {
        preparation.validate_against_preparing_authorization(&self.authorization)?;
        if !cfg!(all(test, sumeragi_model_mutation = "DM64"))
            && !self.permits_voting_transition(
                preparation.version,
                committee_algorithm(&preparation.committee)?,
            )?
        {
            return Err("native preparation changes validator signature suite".into());
        }
        Ok(())
    }

    // These are structural checks. The signed selecting boundary commits the version
    // and transition ID. Execution additionally requires the governed prestate order.
    fn permits_voting_transition(&self, version: u16, target: Algorithm) -> Result<bool, String> {
        let source = self.validator_algorithm()?;
        Ok(match version {
            1 => source == target,
            VOTING_UPGRADE_VERSION => {
                self.mode == ConsensusMode::Npos
                    && source == Algorithm::BlsNormal
                    && target == Algorithm::MlDsa
            }
            _ => false,
        })
    }

    /// Project this context's network, authorized generation number and ordered roster.
    ///
    /// The projection is authority only after [`Self::validate`] and the caller's separate
    /// authentication of this context.
    #[must_use]
    pub fn generation(&self) -> ValidatorGenerationV1 {
        ValidatorGenerationV1::from_committee(
            self.network_id,
            self.authorization.authority_generation,
            &self.committee,
        )
    }

    /// Hash the complete canonical body, independently of any certificate or signer subset.
    ///
    /// # Errors
    /// Rejects an invalid context or a canonical encoding failure.
    pub fn context_id(&self) -> Result<[u8; 32], String> {
        self.validate()?;
        Hash::new_from_writer(|out| {
            out.write_all(EPOCH_DOMAIN)?;
            out.write_all(&[0])?;
            norito::core::write_canonical_to_writer(self, out).map_err(std::io::Error::other)
        })
        .map(Into::into)
        .map_err(|error| error.to_string())
    }

    /// Validate one contiguous successor, preserving exact original credentials on retention.
    ///
    /// # Errors
    /// Rejects epoch/height gaps, changed mode/network, unscheduled suite changes, or relabeled retained credentials.
    pub fn validate_successor(&self, previous: &Self) -> Result<(), String> {
        self.validate_successor_with_context_validation(previous, &mut |context| context.validate())
    }
    // The callback must validate each complete exact context; only model-owned operation
    // workspaces may reuse successful validation. The relationship checks always run.
    pub(crate) fn validate_successor_with_context_validation(
        &self,
        previous: &Self,
        validate: &mut impl FnMut(&Self) -> Result<(), String>,
    ) -> Result<(), String> {
        validate(self)?;
        validate(previous)?;
        self.validate_successor_relationship(previous)
    }
    // Pure relationships shared by fully checked epoch owners. Every caller must first
    // validate both exact contexts; this helper carries no source or finality authority.
    fn validate_successor_relationship(&self, previous: &Self) -> Result<(), String> {
        self.authorization
            .validate_successor(&previous.authorization)
            .map_err(|error| error.to_string())?;
        if self.mode != previous.mode
            || self.network_id != previous.network_id
            || self.da_layout != previous.da_layout
        {
            return Err("native epoch successor changes network or consensus policy".into());
        }
        if !cfg!(all(test, sumeragi_model_mutation = "DM63"))
            && !previous.permits_voting_transition(
                self.authorization.version,
                self.validator_algorithm()?,
            )?
        {
            return Err("native successor changes validator signature suite".into());
        }
        if matches!(
            self.authorization.decision,
            ValidatorEpochDecisionV1::Retain | ValidatorEpochDecisionV1::RetainAndCancel
        ) && self.committee != previous.committee
        {
            return Err("native epoch retention substitutes original credentials".into());
        }
        Ok(())
    }
}

/// An atomic boundary result certified by the previous exact native quorum.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::sumeragi::epoch::ValidatorEpochBoundaryV1")]
pub struct ValidatorEpochBoundaryV1 {
    /// Sole first-release layout version, 1.
    pub version: u16,
    /// Final height B of the current epoch.
    pub height: u64,
    /// Complete context of the incumbent that authorizes this result.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub predecessor_context_id: [u8; 32],
    /// Exact committed B-1 block whose prestate supplies the selection and readiness cut.
    pub selection_anchor: HashOf<BlockHeader>,
    /// Activated or retained authority beginning exactly at B+1.
    pub next: ValidatorEpochContextV1,
    /// Immutable E+2 selection, first frozen by this boundary; absent for an insufficient pool.
    pub preparation: Option<ValidatorCommitteePreparationV1>,
}

impl ValidatorEpochBoundaryV1 {
    /// Validate this result's geometry and exact predecessor without treating it as a proof.
    ///
    /// # Errors
    /// Rejects early/late boundaries, substituted parent, noncontiguous authority or preparation.
    pub fn validate_against(&self, current: &ValidatorEpochContextV1) -> Result<(), String> {
        self.validate_against_with_context_validation(current, &mut |context| context.context_id())
    }
    // The callback must validate the full exact body and derive its canonical identity.
    // Only the model-owned bounded workspace supplies a reused successful validation.
    pub(crate) fn validate_against_with_context_validation(
        &self,
        current: &ValidatorEpochContextV1,
        validate: &mut impl FnMut(&ValidatorEpochContextV1) -> Result<[u8; 32], String>,
    ) -> Result<(), String> {
        let current_id = validate(current)?;
        if self.version != 1
            || self.height != current.authorization.last_height
            || self.predecessor_context_id != current_id
            || self.selection_anchor.as_ref() == &[0; 32]
            || current.mode != ConsensusMode::Npos
        {
            return Err("native boundary differs from its exact current epoch".into());
        }
        validate(&self.next)?;
        self.next.validate_successor_relationship(current)?;
        if let Some(preparation) = &self.preparation {
            self.next.validate_preparation(preparation)?;
            if preparation.selection_epoch != current.authorization.epoch
                || preparation.selection_height != self.height
                || preparation.selection_anchor != self.selection_anchor
            {
                return Err("native boundary preparation changes its frozen input cut".into());
            }
        }
        Ok(())
    }
}

// validate_committee proves the exact widths, uniform suite and all original PoPs.
// Compare the first key after those checks, without cloning a generation.
fn committee_algorithm(members: &[ValidatorCommitteeMemberV1]) -> Result<Algorithm, String> {
    members
        .first()
        .ok_or("missing native committee")?
        .validator
        .public_key()
        .try_algorithm()
        .map_err(|error| error.to_string())
}

/// Validate the exact bounded equal-vote roster and every original proof.
///
/// A proof of possession depends only on its exact key and proof bytes, so a verified pair
/// stays verified. Every epoch-context check re-presents the same committee, several times per
/// block; a bounded process-wide record of verified pairs spares those repeated pairings.
/// Failures are never recorded.
///
/// # Errors
/// Rejects invalid committee size, unsupported identities, duplicates/order, or invalid proofs.
pub fn validate_committee(members: &[ValidatorCommitteeMemberV1]) -> Result<(), String> {
    let n = members.len();
    if !(4..=MAX_VALIDATORS).contains(&n) || !(n - 1).is_multiple_of(3) {
        return Err("native committee must contain exact 3f+1 seats in 4..31".into());
    }
    let mut previous: Option<&[u8]> = None;
    for member in members {
        let (algorithm, key) = member
            .validator
            .public_key()
            .try_to_bytes()
            .map_err(|error| error.to_string())?;
        if !matches!(
            (algorithm, key.len()),
            (Algorithm::BlsNormal, 48) | (Algorithm::MlDsa, 1952)
        ) || previous.is_some_and(|previous| previous.len() != key.len() || previous >= key)
            || member.proof_of_possession.len() != algorithm.signature_payload_len()
        {
            return Err("native committee suite, order or proof shape is invalid".into());
        }
        let proof = &member.proof_of_possession;
        if !verified_pops::contains(key, proof) {
            iroha_crypto::consensus_pop_verify(member.validator.public_key(), proof)
                .map_err(|error| error.to_string())?;
            verified_pops::insert(key, proof);
        }
        previous = Some(key);
    }
    Ok(())
}

mod verified_pops {
    //! Exact successful key/proof pairs only. Suite widths are checked before lookup.
    use std::sync::{Mutex, PoisonError};
    const CAPACITY: usize = 128;
    struct Entry {
        key: [u8; 1952],
        proof: [u8; 3309],
        key_len: usize,
    }
    static VERIFIED: Mutex<([Entry; CAPACITY], usize)> = Mutex::new((
        [const {
            Entry {
                key: [0; 1952],
                proof: [0; 3309],
                key_len: 0,
            }
        }; CAPACITY],
        0,
    ));
    pub(super) fn contains(key: &[u8], proof: &[u8]) -> bool {
        VERIFIED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .iter()
            .any(|p| {
                p.key_len == key.len()
                    && p.key[..key.len()] == *key
                    && p.proof[..proof.len()] == *proof
            })
    }
    pub(super) fn insert(key: &[u8], proof: &[u8]) {
        let mut ring = VERIFIED.lock().unwrap_or_else(PoisonError::into_inner);
        let index = ring.1;
        let pair = &mut ring.0[index];
        pair.key_len = key.len();
        pair.key[..key.len()].copy_from_slice(key);
        pair.proof[..proof.len()].copy_from_slice(proof);
        ring.1 = (index + 1) % CAPACITY;
    }
}

/// Rank one already custody-eligible candidate for one exact E-to-E+2 election.
///
/// Stake gates eligibility and does not multiply votes. Rank collisions are broken by the
/// canonical peer identity by the selector; changing network, epoch, seed or peer changes the
/// domain-separated input. The caller authenticates all supplied inputs from the B prestate.
///
/// # Errors
/// Rejects a zero network/seed, invalid scheduling arithmetic or a unsupported peer.
pub fn validator_seat_rank(
    network: NetworkId,
    selection_epoch: u64,
    target_epoch: u64,
    seed: [u8; 32],
    peer: &PeerId,
) -> Result<[u8; 32], String> {
    if network.as_bytes() == &[0; 32]
        || seed == [0; 32]
        || selection_epoch.checked_add(2) != Some(target_epoch)
        || !matches!(
            peer.public_key().try_algorithm(),
            Ok(Algorithm::BlsNormal | Algorithm::MlDsa)
        )
    {
        return Err("invalid native validator election rank context".into());
    }
    let identity = norito::encode_canonical(peer).map_err(|error| error.to_string())?;
    Ok(Hash::new_from_chunks(&[
        SEAT_DOMAIN,
        &[0],
        network.as_bytes(),
        &selection_epoch.to_le_bytes(),
        &target_epoch.to_le_bytes(),
        &seed,
        &identity,
    ])
    .into())
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
pub(crate) mod validation_counts {
    std::thread_local! {
        static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    pub(super) fn note() {
        CALLS.with(|calls| calls.set(calls.get() + 1));
    }
    pub fn calls() -> usize {
        CALLS.with(std::cell::Cell::get)
    }
}
