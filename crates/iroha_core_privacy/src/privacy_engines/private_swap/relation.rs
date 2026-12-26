//! Standalone public statement, commitment frames and native checker for LadderV1.

use crate::privacy_engines::ivm_private_note::{PrivateNotePlaintextV1, derive_note_commitment_v1};
use iroha_private_swap_math::{
    Direction, DivisionWitness, LadderBinV1, LadderConfigV1, LadderStateV1,
    apply_ladder_outcome_v1, ladder_swap_v1,
};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

/// Swap protocol identifier of an APX1 statement.
pub const PRIVATE_SWAP_PROTOCOL_V1: u8 = 1;
/// Proof profile identifier of an APX1 statement.
pub const PRIVATE_SWAP_PROFILE_APX1: [u8; 4] = *b"APX1";
/// Number of node levels in the APX1 pool.
pub const PRIVATE_SWAP_DEPTH_V1: usize = 6;
/// Maximum visits admitted by APX1.
pub const PROFILE_MAX_VISITS_V1: usize = 4;

pub(super) const LEAF_DOMAIN_V1: &[u8] = b"iroha:private-swap:bin-leaf:v1";
pub(super) const NODE_DOMAIN_V1: &[u8] = b"iroha:private-swap:bin-node:v1";
pub(super) const ORDER_DOMAIN_V1: &[u8] = b"iroha:private-swap:order:v1";
const CONFIG_DOMAIN_V1: &[u8] = b"iroha:private-swap:config:v1";

pub(super) const fn direction_tag_v1(direction: Direction) -> u8 {
    match direction {
        Direction::BaseIn => 1,
        Direction::QuoteIn => 0,
    }
}

/// Public route and governed private asset binding of one pool side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSwapAssetBindingV1 {
    /// Data space of the settlement route.
    pub dataspace_id: u64,
    /// Lane on that route.
    pub lane_id: u32,
    /// Exact incarnation of the lane.
    pub lane_incarnation: [u8; 32],
    /// Private-note pool on that route.
    pub note_pool_id: [u8; 32],
    /// Governed, salted commitment to the asset definition.
    pub asset_binding_commitment: [u8; 32],
}

impl PrivateSwapAssetBindingV1 {
    fn bind(self, hash: &mut Sha256) {
        hash.update(self.dataspace_id.to_be_bytes());
        hash.update(self.lane_id.to_be_bytes());
        hash.update(self.lane_incarnation);
        hash.update(self.note_pool_id);
        hash.update(self.asset_binding_commitment);
    }
}

/// Resolved public configuration supplied to both prover and verifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSwapConfigV1 {
    /// Exact checked arithmetic parameters.
    pub ladder: LadderConfigV1,
    /// Binding of the base asset.
    pub base: PrivateSwapAssetBindingV1,
    /// Binding of the quote asset.
    pub quote: PrivateSwapAssetBindingV1,
}

impl PrivateSwapConfigV1 {
    /// SHA-256 of the public configuration of this particular pool.
    ///
    /// After the domain and pool id, fields are the base and quote bindings,
    /// the two scales, fee, step, first bin id, depth, visit bound and rule id.
    /// Integers are fixed-width big-endian. Depth and visit bound use u32.
    pub fn digest(&self, pool_id: &[u8; 32]) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(CONFIG_DOMAIN_V1);
        hash.update(pool_id);
        self.base.bind(&mut hash);
        self.quote.bind(&mut hash);
        hash.update([self.ladder.base_scale, self.ladder.quote_scale]);
        hash.update(self.ladder.fee_pips.to_be_bytes());
        hash.update(self.ladder.bin_step.to_be_bytes());
        hash.update(self.ladder.first_bin_id.to_be_bytes());
        hash.update(self.ladder.bin_count.trailing_zeros().to_be_bytes());
        hash.update(self.ladder.max_visits.to_be_bytes());
        hash.update(b"LadderV1");
        hash.finalize().into()
    }
}

/// Certified public slot-0 output of a settlement leg.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSwapSlotV1 {
    /// The exact 256 bits returned by the note commitment function.
    pub commitment: [u8; 32],
    /// Public memo digest in the commitment frame.
    pub memo: [u8; 32],
}

/// Public input to the standalone private-swap relation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateSwapStatementV1 {
    /// Swap protocol version (1).
    pub protocol: u8,
    /// Proof profile identifier (APX1).
    pub profile: [u8; 4],
    /// Genesis-derived network identity, in canonical digest bytes.
    pub chain_id: [u8; 32],
    /// Swap pool identifier.
    pub pool_id: [u8; 32],
    /// Public configuration resolved for this pool.
    pub config: PrivateSwapConfigV1,
    /// Digest of the complete resolved configuration, including the pool id.
    pub config_digest: [u8; 32],
    /// Which asset the payer supplies.
    pub direction: Direction,
    /// Epoch of the predecessor book.
    pub old_epoch: u64,
    /// Predecessor active rank.
    pub active_rank: u32,
    /// Predecessor book root.
    pub old_root: [u8; 32],
    /// Successor active rank.
    pub new_active_rank: u32,
    /// Successor book root.
    pub new_root: [u8; 32],
    /// Slot zero on the paying leg.
    pub paying: PrivateSwapSlotV1,
    /// Slot zero on the delivering leg.
    pub delivering: PrivateSwapSlotV1,
    /// Payer-authorized order commitment.
    pub order_cm: [u8; 32],
    /// Certified pre-proof settlement intent digest.
    pub intent_digest: [u8; 32],
    /// Last admissible settlement height. The order opening commits to the
    /// same eight big-endian bytes.
    pub expiry_height: u64,
}

/// Failures of public statement validation or the native witness check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSwapRelationErrorV1 {
    /// The supplied public parameters or claimed visit interval are invalid.
    #[error("invalid private-swap public statement")]
    Statement,
    /// A witness opening, path or oracle record disagrees with the statement.
    #[error("invalid private-swap witness")]
    Witness,
}

impl PrivateSwapStatementV1 {
    /// Count the consecutive visits between the two public active ranks.
    ///
    /// # Errors
    /// Rejects an invalid interval, direction, or profile visit bound.
    pub fn visit_count(&self) -> Result<usize, PrivateSwapRelationErrorV1> {
        let ladder = &self.config.ladder;
        if self.active_rank >= ladder.bin_count || self.new_active_rank >= ladder.bin_count {
            return Err(PrivateSwapRelationErrorV1::Statement);
        }
        let delta = match self.direction {
            Direction::BaseIn => self.active_rank.checked_sub(self.new_active_rank),
            Direction::QuoteIn => self.new_active_rank.checked_sub(self.active_rank),
        };
        let count = delta
            .and_then(|delta| delta.checked_add(1))
            .filter(|count| *count <= ladder.max_visits && *count as usize <= PROFILE_MAX_VISITS_V1)
            .ok_or(PrivateSwapRelationErrorV1::Statement)?;
        Ok(count as usize)
    }

    /// Rank at the given zero-based visit index in the public interval.
    ///
    /// # Errors
    /// Rejects an invalid interval or an out-of-interval visit.
    pub fn rank_at(&self, index: usize) -> Result<u32, PrivateSwapRelationErrorV1> {
        if index >= self.visit_count()? {
            return Err(PrivateSwapRelationErrorV1::Statement);
        }
        Ok(match self.direction {
            Direction::BaseIn => self.active_rank - index as u32,
            Direction::QuoteIn => self.active_rank + index as u32,
        })
    }

    /// Validate the parameter digest, depth, protocol and public rank interval.
    ///
    /// # Errors
    /// Rejects a malformed statement before allocating witness or trace storage.
    pub fn validate(&self) -> Result<(), PrivateSwapRelationErrorV1> {
        let ladder = self.config.ladder;
        ladder
            .validate()
            .map_err(|_| PrivateSwapRelationErrorV1::Statement)?;
        if self.protocol != PRIVATE_SWAP_PROTOCOL_V1
            || self.profile != PRIVATE_SWAP_PROFILE_APX1
            || ladder.bin_count != 1 << PRIVATE_SWAP_DEPTH_V1
            || ladder.max_visits as usize > PROFILE_MAX_VISITS_V1
            || self.config.digest(&self.pool_id) != self.config_digest
        {
            return Err(PrivateSwapRelationErrorV1::Statement);
        }
        self.visit_count()?;
        Ok(())
    }

    /// Fixed-width fields bound by the APX1 public-input transcript domain.
    ///
    /// The configuration is represented by its checked digest. The expiry
    /// height follows the intent digest as `u64` big-endian.
    pub fn transcript_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.push(self.protocol);
        bytes.extend(self.profile);
        bytes.extend(self.chain_id);
        bytes.extend(self.pool_id);
        bytes.extend(self.config_digest);
        bytes.push(direction_tag_v1(self.direction));
        bytes.extend(self.old_epoch.to_be_bytes());
        bytes.extend(self.active_rank.to_be_bytes());
        bytes.extend(self.old_root);
        bytes.extend(self.new_active_rank.to_be_bytes());
        bytes.extend(self.new_root);
        for slot in [self.paying, self.delivering] {
            bytes.extend(slot.commitment);
            bytes.extend(slot.memo);
        }
        bytes.extend(self.order_cm);
        bytes.extend(self.intent_digest);
        bytes.extend(self.expiry_height.to_be_bytes());
        bytes
    }
}

/// Secret opening of the fixed-width order commitment.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateSwapOrderV1 {
    /// Authorized pool.
    pub pool_id: [u8; 32],
    /// Authorized direction.
    pub direction: Direction,
    /// Exact input atoms.
    pub amount_in: u128,
    /// Smallest acceptable output in atoms.
    pub min_out: u128,
    /// Required authority of the delivering note.
    pub payee_authority: [u8; 32],
    /// Expiry height committed by the payer; equal to the public expiry.
    pub expiry: u64,
    /// Order commitment blinding.
    pub blind: [u8; 32],
}

impl Drop for PrivateSwapOrderV1 {
    fn drop(&mut self) {
        use zeroize::Zeroize as _;
        self.amount_in.zeroize();
        self.min_out.zeroize();
        self.payee_authority.zeroize();
        self.expiry.zeroize();
        self.blind.zeroize();
    }
}

impl PrivateSwapOrderV1 {
    /// Commit the seven fields in specification order by raw concatenation
    /// following the APX1 order domain. Monetary values and height are big-endian.
    pub fn commitment(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(ORDER_DOMAIN_V1);
        hash.update(self.pool_id);
        hash.update([direction_tag_v1(self.direction)]);
        hash.update(self.amount_in.to_be_bytes());
        hash.update(self.min_out.to_be_bytes());
        hash.update(self.payee_authority);
        hash.update(self.expiry.to_be_bytes());
        hash.update(self.blind);
        hash.finalize().into()
    }
}

/// Private opening of a bin leaf at a rank determined by its path.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PrivateSwapLeafV1 {
    /// Base and quote atoms, in that order.
    pub reserves: LadderBinV1,
    /// Secret commitment blinding.
    pub blind: [u8; 32],
}

impl PrivateSwapLeafV1 {
    /// Compute the exact section 3 bin-leaf digest.
    pub fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        hash.update(LEAF_DOMAIN_V1);
        hash.update(self.reserves.reserve_base.to_be_bytes());
        hash.update(self.reserves.reserve_quote.to_be_bytes());
        hash.update(self.blind);
        hash.finalize().into()
    }
}

pub(super) fn node_digest_v1(level: u8, left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(NODE_DOMAIN_V1);
    hash.update([level]);
    hash.update(left);
    hash.update(right);
    hash.finalize().into()
}

/// Authenticated transition of a single visited bin.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateSwapVisitV1 {
    /// Bin opening before this visit.
    pub old: PrivateSwapLeafV1,
    /// Bin opening after this visit.
    pub new: PrivateSwapLeafV1,
    /// Siblings from the bottom up, relative to the current intermediate root.
    pub path: [[u8; 32]; PRIVATE_SWAP_DEPTH_V1],
    /// Every division in the oracle's execution order.
    pub steps: Vec<DivisionWitness>,
}

impl PrivateSwapVisitV1 {
    fn root(&self, rank: u32, leaf: &PrivateSwapLeafV1) -> [u8; 32] {
        let mut digest = leaf.digest();
        for (level, sibling) in self.path.iter().enumerate() {
            digest = if (rank >> level) & 1 == 0 {
                node_digest_v1(level as u8, &digest, sibling)
            } else {
                node_digest_v1(level as u8, sibling, &digest)
            };
        }
        digest
    }
}

/// LP's private note, order and book openings.
#[derive(Clone, PartialEq, Eq)]
pub struct PrivateSwapWitnessV1 {
    /// Opening of the paying leg's slot-0 note.
    pub paying: PrivateNotePlaintextV1,
    /// Opening of the delivering leg's slot-0 note.
    pub delivering: PrivateNotePlaintextV1,
    /// Payer's order opening.
    pub order: PrivateSwapOrderV1,
    /// Visits, in traversal order.
    pub visits: Vec<PrivateSwapVisitV1>,
}

/// Verify the private-swap statement directly using the LadderV1 oracle.
///
/// The oracle requires a dense array. Only ranks in the claimed interval are
/// populated; the checked visit count prevents a walk that reads another rank
/// from qualifying. Authentication uses the intermediate root of each visit.
///
/// # Errors
/// Returns a redacted error for any invalid statement, opening, transition or
/// division witness.
pub fn check_private_swap_relation_v1(
    statement: &PrivateSwapStatementV1,
    witness: &PrivateSwapWitnessV1,
) -> Result<(), PrivateSwapRelationErrorV1> {
    use PrivateSwapRelationErrorV1::Witness;
    statement.validate()?;
    if witness.visits.len() != statement.visit_count()? {
        return Err(Witness);
    }
    for (slot, note) in [
        (statement.paying, &witness.paying),
        (statement.delivering, &witness.delivering),
    ] {
        if slot.memo != *note.memo_digest()
            || slot.commitment
                != derive_note_commitment_v1(note)
                    .map_err(|_| Witness)?
                    .into_bytes()
        {
            return Err(Witness);
        }
    }
    let order = &witness.order;
    if order.pool_id != statement.pool_id
        || order.direction != statement.direction
        || order.amount_in != witness.paying.value()
        || order.payee_authority != *witness.delivering.spending_authority()
        || order.expiry != statement.expiry_height
        || order.commitment() != statement.order_cm
    {
        return Err(Witness);
    }

    let ladder = &statement.config.ladder;
    let mut state = LadderStateV1 {
        active_rank: statement.active_rank,
        bins: vec![LadderBinV1::default(); ladder.bin_count as usize],
    };
    for (index, visit) in witness.visits.iter().enumerate() {
        state.bins[statement.rank_at(index)? as usize] = visit.old.reserves;
    }
    let outcome = ladder_swap_v1(
        ladder,
        &state,
        statement.direction,
        order.amount_in,
        order.min_out,
    )
    .map_err(|_| Witness)?;
    // Applying the outcome re-validates its first rank against the public
    // predecessor rank, its last rank against the successor rank, the visit
    // count and every pre-trade reserve.
    let applied = apply_ladder_outcome_v1(&state, &outcome).map_err(|_| Witness)?;
    if outcome.out != witness.delivering.value()
        || outcome.active_rank_after != statement.new_active_rank
        || applied.active_rank != statement.new_active_rank
        || outcome.visits.len() != witness.visits.len()
    {
        return Err(Witness);
    }
    let mut root = statement.old_root;
    for (visit, oracle) in witness.visits.iter().zip(&outcome.visits) {
        let after = applied.bins[oracle.rank as usize];
        let changed_reserves = oracle.before != after;
        if visit.steps != oracle.steps
            || visit.new.reserves != after
            || (visit.old.blind != visit.new.blind) != changed_reserves
            || visit.root(oracle.rank, &visit.old) != root
        {
            return Err(Witness);
        }
        root = visit.root(oracle.rank, &visit.new);
    }
    if root != statement.new_root {
        return Err(Witness);
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;
