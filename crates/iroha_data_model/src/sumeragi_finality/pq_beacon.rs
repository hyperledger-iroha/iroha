//! Public evidence for one Sumeragi hash-commitment beacon slot.
//!
//! The freeze and openings are separate bounded Norito frames. The digest of
//! the entire qualified table belongs in the *previous* native decision.
//! Receipts establish row availability only. A receipt quorum cannot order a
//! freeze or authorize release. The verifier needs an independently certified
//! parent and derives both seeds locally, without selecting a signer subset.
//!
//! These types do not change the installed threshold session or authorize an
//! existing network to switch election rules.

use super::VerifiedSumeragiBlock;
use crate::{
    NetworkId,
    block::consensus::SumeragiRootScope,
    parameter::system::ConsensusMode,
    sumeragi::epoch::{BeaconEpochBindingV1, ValidatorEpochContextV1},
};
use iroha_crypto::{Algorithm, ML_DSA_65_SIGNATURE_BYTES, PublicKey, Signature};
use sha3::{Digest, Sha3_384};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

#[cfg(any(test, all(feature = "test-fixtures", feature = "transparent_api")))]
pub mod fixture;
mod sharing;

/// SHA3-384 digest or 48 parallel field elements, depending on the domain.
pub type Word = [u8; 48];
/// Bound on the public table and its signatures, including canonical framing.
pub const MAX_FREEZE_BYTES: usize = 6 * 1024 * 1024;
/// Bound on all public reconstruction rows for one frozen slot.
pub const MAX_OPENING_BYTES: usize = 512 * 1024;

/// Deterministic rejection of untrusted public evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BeaconError {
    /// Wrong phase, epoch, suite, committee, slot, or protocol.
    #[error("wrong post-quantum beacon authority or slot")]
    Authority,
    /// Noncanonical, invalid or excessive public frame.
    #[error("invalid or oversized post-quantum beacon frame")]
    Frame,
    /// Invalid count, duplicate, missing, reordered or out-of-range index.
    #[error("invalid post-quantum beacon dimensions or ordering")]
    Shape,
    /// A signature does not authenticate the exact typed role and slot.
    #[error("invalid post-quantum beacon signature")]
    Signature,
    /// The row does not open the authenticated symmetric table.
    #[error("post-quantum beacon commitment mismatch")]
    Commitment,
    /// The public frame does not match the exact native freeze decision.
    #[error("post-quantum beacon evidence is not bound to the certified parent")]
    Parent,
    /// The certified seed or its use differs from the independently derived output.
    #[error("post-quantum beacon output mismatch")]
    Output,
}

/// One private degree-f row. Publish only in the opening phase.
/// Secret values have no Debug representation and are wiped on drop.
#[derive(norito::Encode, norito::Decode)]
#[norito(deny_unknown_fields)]
pub struct RowV1 {
    /// Zero-based recipient in authenticated voting order.
    pub seat: u8,
    /// Coefficients in ascending order, including the constant.
    pub coefficients: Vec<Word>,
}
impl Zeroize for RowV1 {
    fn zeroize(&mut self) {
        self.coefficients.zeroize();
    }
}
impl Drop for RowV1 {
    fn drop(&mut self) {
        self.zeroize();
    }
}
impl ZeroizeOnDrop for RowV1 {}

/// Public table held in common by all recipients of one dealer.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
#[norito(deny_unknown_fields)]
pub struct CommitmentV1 {
    /// Zero-based originating validator.
    pub dealer: u8,
    /// Ordered upper triangle, including diagonal, of cross-point hashes.
    pub tags: Vec<Word>,
}

/// A recipient has verified its entire row and retained the private original.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
#[norito(deny_unknown_fields)]
pub struct ReceiptV1 {
    /// Recipient slot in the signed incumbent roster.
    pub seat: u8,
    /// ML-DSA-65 signature of the receipt challenge.
    pub signature: Vec<u8>,
}

/// A dealer's signed table with an exact availability quorum.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode)]
#[norito(deny_unknown_fields)]
pub struct DealV1 {
    /// The identical table checked by all receipt signers.
    pub commitment: CommitmentV1,
    /// Dealer's ML-DSA-65 signature, distinct from any recipient role.
    pub signature: Vec<u8>,
    /// Exactly 2f+1 distinct signers in increasing order.
    pub receipts: Vec<ReceiptV1>,
}

/// The public evidence committed before any honest opening.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha.sumeragi.PqBeaconFreezeV1")]
#[norito(deny_unknown_fields)]
pub struct FreezeV1 {
    /// The verifier computes this identifier from its own epoch.
    pub slot: Word,
    /// Exactly 2f+1 signed contributions in increasing dealer order.
    pub deals: Vec<DealV1>,
}

/// A threshold of verified openings for a single dealer.
#[derive(norito::Encode, norito::Decode)]
#[norito(deny_unknown_fields)]
pub struct RevealV1 {
    /// Dealer from the frozen ordered table.
    pub dealer: u8,
    /// Exactly f+1 available authenticated rows in increasing seat order.
    pub rows: Vec<RowV1>,
}

/// Complete reconstruction evidence. Different valid subsets give the same output.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha.sumeragi.PqBeaconOpeningV1")]
#[norito(deny_unknown_fields)]
pub struct OpeningV1 {
    /// Digest of the certified native freeze, including its core and result.
    pub parent: Word,
    /// Every frozen dealer is mandatory, including any faulty dealers.
    pub reveals: Vec<RevealV1>,
}

/// The result of complete public verification, independent of which rows arrived first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutcomeV1 {
    parent: Word,
    entropy: Word,
    leader_seed: [u8; 32],
    election_seed: [u8; 32],
}

impl OutcomeV1 {
    /// Exact freeze and parent to which the result belongs.
    pub const fn parent(&self) -> &Word {
        &self.parent
    }
    /// Domain-separated E+1 leader scheduling seed.
    pub const fn leader_seed(&self) -> [u8; 32] {
        self.leader_seed
    }
    /// Domain-separated E+2 committee selection seed.
    pub const fn election_seed(&self) -> [u8; 32] {
        self.election_seed
    }
    /// Canonical compact pulse commitment, independent of reconstruction subset.
    pub fn pulse(&self) -> Word {
        digest(
            b"pulse",
            &[
                &self.parent,
                &self.entropy,
                &self.leader_seed,
                &self.election_seed,
            ],
        )
    }
}

/// Pinned public verifier inputs for one epoch. Values received from a
/// dealer cannot alter this roster or select a different threshold.
#[derive(Clone, Debug)]
pub struct RoundV1 {
    slot: Word,
    instance: [u8; 32],
    context: [u8; 32],
    network: NetworkId,
    epoch: u64,
    boundary: u64,
    keys: Vec<PublicKey>,
}

fn digest(role: &[u8], parts: &[&[u8]]) -> Word {
    let mut hash = Sha3_384::new();
    hash.update(b"iroha:sumeragi-pq-beacon:v1\0");
    hash.update(role);
    hash.update([0]);
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    hash.finalize().into()
}

fn limits(len: usize, cap: usize) -> Result<norito::DecodeLimits, BeaconError> {
    if len == 0 || len > cap {
        return Err(BeaconError::Frame);
    }
    // Largest variable sequence is a single signature. Bound nested allocation
    // and element counts independently of the declared collection lengths.
    Ok(norito::DecodeLimits::new(
        ML_DSA_65_SIGNATURE_BYTES,
        len,
        len.saturating_mul(4),
        len.saturating_mul(8).saturating_add(64 * 1024),
        16,
    ))
}

impl RoundV1 {
    /// Construct from an independently authenticated incumbent and native instance.
    /// This does not establish network policy or grant release authority.
    ///
    /// # Errors
    /// Rejects non-NPoS, non-ML-DSA, invalid geometry, short epochs or invalid context.
    pub fn new(instance: [u8; 32], current: &ValidatorEpochContextV1) -> Result<Self, BeaconError> {
        let auth = &current.authorization;
        let n = current.committee.len();
        if current.mode != ConsensusMode::Npos
            || auth.beacon != BeaconEpochBindingV1::PqV1
            || instance == [0; 32]
            || !iroha_model_base::topology::is_valid_committee_size(n)
            || auth
                .last_height
                .checked_sub(2)
                .is_none_or(|freeze| freeze <= 1 || freeze < auth.first_height)
            || auth.epoch.checked_add(2).is_none()
            || current
                .committee
                .iter()
                .any(|seat| seat.validator.public_key().try_algorithm() != Ok(Algorithm::MlDsa))
        {
            return Err(BeaconError::Authority);
        }
        let context = current.context_id().map_err(|_| BeaconError::Authority)?;
        let slot = digest(
            b"slot",
            &[
                current.network_id.as_bytes(),
                &instance,
                &context,
                &auth.authority_id,
                &auth.authority_generation.to_be_bytes(),
                &auth.epoch.to_be_bytes(),
                &auth.last_height.to_be_bytes(),
            ],
        );
        Ok(Self {
            slot,
            instance,
            context,
            network: current.network_id,
            epoch: auth.epoch,
            boundary: auth.last_height,
            keys: current
                .committee
                .iter()
                .map(|s| s.validator.public_key().clone())
                .collect(),
        })
    }

    /// Derive the round from the original native Global freeze decision.
    /// Consumers still need [`Self::freeze`] to check its actual table.
    ///
    /// # Errors
    /// Rejects genesis, wrong phase, wrong root scope or ineligible committees.
    pub fn from_parent(parent: &VerifiedSumeragiBlock) -> Result<Self, BeaconError> {
        let instance = parent.native_instance_id().ok_or(BeaconError::Parent)?;
        let current = &parent.commitment().schedule.current;
        if parent.root_scope() != SumeragiRootScope::Global
            || parent.height().checked_add(2) != Some(current.authorization.last_height)
            || parent.commitment().beacon.is_some()
        {
            return Err(BeaconError::Parent);
        }
        Self::new(instance, current)
    }

    /// Immutable ceremony identifier, excluding views and signer subsets.
    pub const fn slot(&self) -> &Word {
        &self.slot
    }
    /// Boundary height B. The freeze and release occur at B−2 and B−1 respectively.
    pub const fn boundary(&self) -> u64 {
        self.boundary
    }
    /// The canonical authenticated public keys, in incumbent seat order.
    pub fn keys(&self) -> &[PublicKey] {
        &self.keys
    }
    /// Minimum number of distinct valid rows needed to reconstruct each contribution.
    pub fn threshold(&self) -> usize {
        (self.keys.len() - 1) / 3 + 1
    }
    /// Exact availability quorum and number of frozen dealers.
    pub fn quorum(&self) -> usize {
        self.keys.len() + 1 - self.threshold()
    }
    /// Number of fresh independent uniform 48-byte words per private deal.
    pub fn entropy_words(&self) -> usize {
        self.threshold() * (self.threshold() + 1) / 2
    }

    fn dealer_domain(&self, dealer: u8) -> Result<Word, BeaconError> {
        self.key(dealer)?;
        Ok(digest(b"dealer", &[&self.slot, &[dealer]]))
    }
    fn key(&self, index: u8) -> Result<&PublicKey, BeaconError> {
        self.keys.get(usize::from(index)).ok_or(BeaconError::Shape)
    }

    /// Derive a dealer's original table and private rows. The caller supplies
    /// fresh secret randomness and owns one-use encrypted custody.
    ///
    /// # Errors
    /// Rejects a foreign seat or wrong amount of entropy.
    pub fn distribute(
        &self,
        dealer: u8,
        entropy: &[Word],
    ) -> Result<(CommitmentV1, Vec<RowV1>), BeaconError> {
        let domain = self.dealer_domain(dealer)?;
        let (tags, rows) = sharing::distribute(self.keys.len() as u8, &domain, entropy)?;
        Ok((CommitmentV1 { dealer, tags }, rows))
    }

    /// Domain-separated dealer authorization.
    ///
    /// # Errors
    /// Rejects a foreign index or a truncated or padded triangle.
    pub fn deal_message(&self, table: &CommitmentV1) -> Result<Word, BeaconError> {
        let n = self.keys.len();
        if table.tags.len() != n * (n + 1) / 2 {
            return Err(BeaconError::Shape);
        }
        Ok(digest(
            b"authorize",
            &[
                &self.dealer_domain(table.dealer)?,
                table.tags.as_flattened(),
            ],
        ))
    }

    /// Authenticate a dealer before processing any private row.
    ///
    /// # Errors
    /// Rejects malformed tables, wrong-suite signatures and foreign dealers.
    pub fn verify_dealer(&self, table: &CommitmentV1, signature: &[u8]) -> Result<(), BeaconError> {
        self.verify_signature(table.dealer, &self.deal_message(table)?, signature)
    }

    /// Verify every cross point before signing a custody receipt.
    ///
    /// # Errors
    /// Rejects wrong row length, seat, dealer or a single inconsistent value.
    pub fn check_row(&self, table: &CommitmentV1, row: &RowV1) -> Result<(), BeaconError> {
        sharing::check(
            self.keys.len() as u8,
            &self.dealer_domain(table.dealer)?,
            &table.tags,
            row,
        )
    }

    /// Receipt signers must retain their complete validated row before signing.
    ///
    /// # Errors
    /// Refuses rows that do not open the table.
    pub fn receipt_message(&self, table: &CommitmentV1, row: &RowV1) -> Result<Word, BeaconError> {
        self.check_row(table, row)?;
        self.receipt_challenge(table, row.seat)
    }

    fn receipt_challenge(&self, table: &CommitmentV1, seat: u8) -> Result<Word, BeaconError> {
        self.key(seat)?;
        Ok(digest(b"receipt", &[&self.deal_message(table)?, &[seat]]))
    }

    /// Check one custody acknowledgement before counting a recipient.
    ///
    /// # Errors
    /// Rejects a foreign seat, table, slot or signature.
    pub fn verify_receipt(
        &self,
        table: &CommitmentV1,
        receipt: &ReceiptV1,
    ) -> Result<(), BeaconError> {
        let challenge = self.receipt_challenge(table, receipt.seat)?;
        self.verify_signature(receipt.seat, &challenge, &receipt.signature)
    }

    /// Check one independently available dealer package before proposal assembly.
    ///
    /// # Errors
    /// Requires a signed table and exactly one ordered quorum of distinct recipients.
    pub fn verify_deal(&self, deal: &DealV1) -> Result<(), BeaconError> {
        if deal.receipts.len() != self.quorum()
            || deal.receipts.windows(2).any(|p| p[0].seat >= p[1].seat)
        {
            return Err(BeaconError::Shape);
        }
        let challenge = self.deal_message(&deal.commitment)?;
        self.verify_signature(deal.commitment.dealer, &challenge, &deal.signature)?;
        for receipt in &deal.receipts {
            let message = digest(b"receipt", &[&challenge, &[receipt.seat]]);
            self.verify_signature(receipt.seat, &message, &receipt.signature)?;
        }
        Ok(())
    }

    /// Recipient key possession must be authenticated independently of the envelope.
    ///
    /// # Errors
    /// Rejects a foreign recipient or a malformed table.
    pub fn delivery_binding(
        &self,
        table: &CommitmentV1,
        seat: u8,
        public_key: &[u8],
    ) -> Result<Word, BeaconError> {
        self.key(seat)?;
        Ok(digest(
            b"delivery",
            &[&self.deal_message(table)?, &[seat], public_key],
        ))
    }

    /// Authenticate a recipient's encryption key before distributing secrets.
    ///
    /// # Errors
    /// The named seat does not belong to this round.
    pub fn recipient_message(&self, seat: u8, public_key: &[u8]) -> Result<Word, BeaconError> {
        self.key(seat)?;
        Ok(digest(b"recipient", &[&self.slot, &[seat], public_key]))
    }

    /// Check an incumbent signature over one typed challenge.
    ///
    /// # Errors
    /// Returns an error for a foreign seat, malformed signature or failed verification.
    pub fn verify_signature(
        &self,
        seat: u8,
        challenge: &Word,
        bytes: &[u8],
    ) -> Result<(), BeaconError> {
        if bytes.len() != ML_DSA_65_SIGNATURE_BYTES {
            return Err(BeaconError::Signature);
        }
        let key = self.key(seat)?;
        Signature::try_from_bytes(bytes)
            .map_err(|_| BeaconError::Signature)?
            .verify(key, challenge)
            .map_err(|_| BeaconError::Signature)
    }

    /// Validate a proposed freeze before it is ordered. This is the fixed-width
    /// value the B−2 proposer must include in its signed native control witness.
    /// It is never permission to disclose a row.
    ///
    /// # Errors
    /// Rejects oversized, ambiguous, foreign or insufficiently acknowledged deals.
    pub fn freeze_marker(&self, bytes: &[u8]) -> Result<Word, BeaconError> {
        self.validate_freeze(bytes)?;
        Ok(digest(b"freeze", &[&self.slot, bytes]))
    }

    fn validate_freeze(&self, bytes: &[u8]) -> Result<FreezeV1, BeaconError> {
        let freeze: FreezeV1 =
            norito::decode_canonical_with_limits(bytes, limits(bytes.len(), MAX_FREEZE_BYTES)?)
                .map_err(|_| BeaconError::Frame)?;
        if freeze.slot != self.slot {
            return Err(BeaconError::Authority);
        }
        let q = self.quorum();
        if freeze.deals.len() != q
            || freeze
                .deals
                .windows(2)
                .any(|p| p[0].commitment.dealer >= p[1].commitment.dealer)
        {
            return Err(BeaconError::Shape);
        }
        for deal in &freeze.deals {
            self.verify_deal(deal)?;
        }
        Ok(freeze)
    }

    /// Admit the exact ordered freeze. No public API can replace this parent
    /// with an alleged height, a caller's digest or an unordered signature set.
    ///
    /// # Errors
    /// Requires the Global B−2 receipt for this exact instance, incumbent and
    /// slot, and the original public table that its native header commits to.
    pub fn freeze(
        &self,
        parent: &VerifiedSumeragiBlock,
        bytes: &[u8],
    ) -> Result<FrozenV1, BeaconError> {
        let header = parent.0.header.as_ref().ok_or(BeaconError::Parent)?;
        if parent.root_scope() != SumeragiRootScope::Global
            || parent.native_instance_id() != Some(self.instance)
            || parent.height() != self.boundary - 2
            || parent.commitment().beacon.is_some()
            || Self::new(self.instance, &parent.commitment().schedule.current)?.slot != self.slot
            || bytes.len() > MAX_FREEZE_BYTES
        {
            return Err(BeaconError::Parent);
        }
        let marker = digest(b"freeze", &[&self.slot, bytes]);
        if header.control_witness.as_slice() != marker {
            return Err(BeaconError::Parent);
        }
        let freeze = self.validate_freeze(bytes)?;
        let parent_id = digest(
            b"certified-parent",
            &[
                &self.slot,
                &marker,
                &parent.height().to_be_bytes(),
                parent.block().hash().as_ref(),
                &parent.core_hash().0,
                &parent.result().0,
            ],
        );
        Ok(FrozenV1 {
            round: self.clone(),
            freeze,
            parent: parent_id,
            core: parent.core_hash().0,
            result: parent.result().0,
            block_hash: parent.block().hash(),
        })
    }
}

/// A verified dealer set bound to the actual certified native parent. No
/// serialization or constructor from unverified fields is available.
#[derive(Debug)]
pub struct FrozenV1 {
    core: [u8; 32],
    result: [u8; 32],
    block_hash: iroha_crypto::HashOf<crate::block::BlockHeader>,
    round: RoundV1,
    freeze: FreezeV1,
    parent: Word,
}

impl FrozenV1 {
    /// Immutable source slot.
    pub const fn slot(&self) -> &Word {
        self.round.slot()
    }
    /// Exact parent identifier used to assemble the public opening.
    pub const fn parent(&self) -> &Word {
        &self.parent
    }
    /// Ordered qualified dealers. All of them must be reconstructed.
    pub fn deals(&self) -> &[DealV1] {
        &self.freeze.deals
    }

    /// Confirm that a private row was acknowledged for the very same table
    /// ordered in the freeze. A different dealer's valid table is insufficient.
    ///
    /// # Errors
    /// Rejects omitted, changed or unavailable contributions.
    pub fn check_custody(&self, table: &CommitmentV1, row: &RowV1) -> Result<(), BeaconError> {
        let deal = self
            .deals()
            .iter()
            .find(|d| d.commitment == *table)
            .ok_or(BeaconError::Commitment)?;
        if !deal.receipts.iter().any(|receipt| receipt.seat == row.seat) {
            return Err(BeaconError::Shape);
        }
        self.round.check_row(table, row)
    }

    /// Reconstruct every frozen dealer from public rows. The entropy excludes
    /// receipt and reconstruction subset encodings. Only the fixed parent,
    /// ordered dealer IDs, and uniquely interpolated values enter the draw.
    ///
    /// # Errors
    /// Rejects noncanonical frames, missing or extra dealers, altered openings,
    /// wrong parents, duplicate or unsorted seats and invalid cross-points.
    pub fn verify_opening(&self, bytes: &[u8]) -> Result<OutcomeV1, BeaconError> {
        let proof: OpeningV1 =
            norito::decode_canonical_with_limits(bytes, limits(bytes.len(), MAX_OPENING_BYTES)?)
                .map_err(|_| BeaconError::Frame)?;
        if proof.parent != self.parent {
            return Err(BeaconError::Parent);
        }
        if proof.reveals.len() != self.deals().len() {
            return Err(BeaconError::Shape);
        }
        let mut contributions = Zeroizing::new(Vec::with_capacity(self.deals().len() * 49));
        for (deal, reveal) in self.deals().iter().zip(&proof.reveals) {
            if reveal.dealer != deal.commitment.dealer
                || reveal.rows.len() != self.round.threshold()
                || reveal.rows.windows(2).any(|p| p[0].seat >= p[1].seat)
            {
                return Err(BeaconError::Shape);
            }
            for row in &reveal.rows {
                self.check_custody(&deal.commitment, row)?;
            }
            let secret = Zeroizing::new(sharing::reconstruct(
                self.round.keys.len() as u8,
                &reveal.rows,
            )?);
            contributions.push(reveal.dealer);
            contributions.extend_from_slice(&secret[..]);
        }
        let entropy = digest(b"reconstructed", &[&self.parent, &contributions]);
        let seed = |role: &[u8], target: u64| -> [u8; 32] {
            let result = digest(
                role,
                &[
                    self.round.network.as_bytes(),
                    &self.round.slot,
                    &self.parent,
                    &entropy,
                    &self.round.boundary.to_be_bytes(),
                    &target.to_be_bytes(),
                ],
            );
            let mut seed = [0; 32];
            seed.copy_from_slice(&result[..32]);
            seed
        };
        let leader_seed = seed(b"leader", self.round.epoch + 1);
        let election_seed = seed(b"election", self.round.epoch + 2);
        if leader_seed == [0; 32] || election_seed == [0; 32] {
            return Err(BeaconError::Output);
        }
        Ok(OutcomeV1 {
            parent: self.parent,
            entropy,
            leader_seed,
            election_seed,
        })
    }
}

/// PQ control bytes at B−1 are pulse, E+1 leader seed and E+2 election
/// seed. The previous native decision signs a 48-byte freeze marker.
/// Other heights must be empty. Only the genesis-selected scheme can
/// interpret these fixed-width encodings.
const DRAW_BYTES: usize = 48 + 32 + 32;

impl OutcomeV1 {
    /// Exact signed header control for B−1. Independent of recovery subset.
    pub fn control(&self) -> [u8; DRAW_BYTES] {
        let mut wire = [0; DRAW_BYTES];
        wire[..48].copy_from_slice(&self.pulse());
        wire[48..80].copy_from_slice(&self.leader_seed);
        wire[80..].copy_from_slice(&self.election_seed);
        wire
    }
}

/// Validate the exact native header phase and widths for a PQ epoch.
/// This does not verify its quorum or reconstruct the external evidence.
///
/// # Errors
/// Rejects another policy, height, missing or surplus control, or a BLS pulse.
pub fn validate_control(
    result: &super::ExecutionResultCommitment,
    header: &super::CoreHeader,
) -> Result<(), super::FinalityError> {
    let auth = &result.schedule.current.authorization;
    let bytes = header.control_witness.as_slice();
    super::need(
        auth.beacon == BeaconEpochBindingV1::PqV1
            && result.height == header.height
            && result.beacon.is_none()
            && match auth.last_height.checked_sub(result.height) {
                Some(2) => bytes.len() == 48 && bytes != [0; 48],
                Some(1) => {
                    bytes.len() == DRAW_BYTES
                        && bytes[..48] != [0; 48]
                        && bytes[48..80] != [0; 32]
                        && bytes[80..] != [0; 32]
                }
                Some(_) => bytes.is_empty(),
                None => false,
            },
        "missing, misplaced or malformed native PQ beacon control",
    )
}

// Only after validate_control and native certificate verification. The two
// seed roles must be used by the boundary even across a retained checkpoint.
pub(super) fn certified_seeds(decoded: &super::DecodedSumeragiBlock) -> Option<[[u8; 32]; 2]> {
    control_seeds(
        decoded.certified_result.commitment(),
        decoded.header.as_ref(),
    )
}

impl VerifiedSumeragiBlock {
    /// Ordered leader and election seeds from the signed B−1 header, if any.
    /// Use the original opening to independently verify the draw.
    #[must_use]
    pub fn pq_beacon_seeds(&self) -> Option<[[u8; 32]; 2]> {
        certified_seeds(&self.0)
    }
}

/// Read both seed roles from the exact signed proposal for structural
/// boundary validation. The caller must separately authenticate its source.
#[must_use]
pub fn control_seeds(
    body: &super::ExecutionResultCommitment,
    header: Option<&super::CoreHeader>,
) -> Option<[[u8; 32]; 2]> {
    let header = header?;
    validate_control(body, header).ok()?;
    let auth = &body.schedule.current.authorization;
    if auth.beacon != BeaconEpochBindingV1::PqV1
        || body.height.checked_add(1) != Some(auth.last_height)
    {
        return None;
    }
    let bytes = header.control_witness.as_slice();
    Some([
        bytes.get(48..80)?.try_into().ok()?,
        bytes.get(80..)?.try_into().ok()?,
    ])
}

impl FrozenV1 {
    /// Match the exact B−1 native and Iroha proposal edge before opening
    /// verification. The frozen round retains the complete epoch context hash
    /// used to derive its slot, so retries need no second receipt quorum check.
    /// The caller must still authenticate its own current State cut, bind the
    /// complete proposal payload and verify the opening and signed control.
    #[must_use]
    pub fn matches_successor(
        &self,
        current: &ValidatorEpochContextV1,
        header: &super::CoreHeader,
        proposal: &crate::block::BlockHeader,
    ) -> bool {
        header.height == self.round.boundary - 1
            && proposal.height().get() == header.height
            && proposal.prev_block_hash() == Some(self.block_hash)
            && header.parent_hash.0 == self.core
            && header.parent_result.0 == self.result
            && header.instance.0 == self.round.instance
            && header.epoch.epoch == self.round.epoch
            && header.epoch.context.0 == self.round.context
            && current.context_id() == Ok(self.round.context)
    }

    /// Verify the actual signed B−1 control, including both scheduling uses.
    /// The opening is external evidence and is never taken on the authority of
    /// the party supplying the signed header.
    ///
    /// # Errors
    /// A foreign parent, incomplete reconstruction, substituted seed or pulse.
    pub fn verify_pulse(
        &self,
        block: &VerifiedSumeragiBlock,
        opening: &[u8],
    ) -> Result<OutcomeV1, BeaconError> {
        let header = block.0.header.as_ref().ok_or(BeaconError::Parent)?;
        if block.root_scope() != SumeragiRootScope::Global
            || block.commitment().beacon.is_some()
            || !self.matches_successor(
                &block.commitment().schedule.current,
                header,
                &block.header(),
            )
        {
            return Err(BeaconError::Parent);
        }
        let draw = self.verify_opening(opening)?;
        if header.control_witness.as_slice() != draw.control() {
            return Err(BeaconError::Output);
        }
        Ok(draw)
    }
}

#[cfg(all(test, feature = "pqc"))]
mod tests;
