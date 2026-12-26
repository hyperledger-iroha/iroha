//! Ledger-facing resolution of the APX1 public statement.
//!
//! The ledger keeps its own wire types. These primitive mirrors let it hand
//! over a statement and its authenticated pool configuration field for field,
//! without this crate depending on the ledger's data model. Resolution checks
//! everything the proof needs from public data alone: the protocol and
//! profile, the pool identity, the recomputed configuration digest, the
//! direction, both ranks, the visit bound and the geometric price domain.

use super::relation::*;
use iroha_private_swap_math::{Direction, LadderConfigV1};

/// Pricing rule of a pool configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateSwapRuleV1 {
    /// The conventional ladder walk (`specs/private_swap.md` section 4).
    LadderV1,
}

/// Primitive mirror of the ledger's pool configuration record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSwapPoolConfigInputV1 {
    /// Pool identifier.
    pub pool_id: [u8; 32],
    /// Binding of the base asset.
    pub base: PrivateSwapAssetBindingV1,
    /// Binding of the quote asset.
    pub quote: PrivateSwapAssetBindingV1,
    /// Base asset scale.
    pub base_scale: u8,
    /// Quote asset scale.
    pub quote_scale: u8,
    /// Fee in pips.
    pub fee_pips: u32,
    /// Bin step in pips.
    pub bin_step: u32,
    /// Bin identifier of rank zero.
    pub first_bin_id: i32,
    /// Book depth; APX1 admits six only.
    pub depth: u8,
    /// Largest number of visits of one swap.
    pub max_visits: u8,
    /// Pricing rule.
    pub rule: PrivateSwapRuleV1,
}

impl PrivateSwapPoolConfigInputV1 {
    /// Resolve the configuration under the APX1 profile.
    ///
    /// The ladder validator checks the fee, step, scales, visit bound, both
    /// endpoint ids and the geometric power at the farther endpoint, so every
    /// rank of an admitted book has a price of at most 20000 and at least
    /// 1/20000. Its digest is [`PrivateSwapConfigV1::digest`].
    ///
    /// # Errors
    /// Rejects any depth other than six, a visit bound above the profile's and
    /// every configuration the ladder validator refuses.
    pub fn resolve(&self) -> Result<PrivateSwapConfigV1, PrivateSwapRelationErrorV1> {
        match self.rule {
            PrivateSwapRuleV1::LadderV1 => {}
        }
        if usize::from(self.depth) != PRIVATE_SWAP_DEPTH_V1
            || usize::from(self.max_visits) > PROFILE_MAX_VISITS_V1
        {
            return Err(PrivateSwapRelationErrorV1::Statement);
        }
        let ladder = LadderConfigV1 {
            first_bin_id: self.first_bin_id,
            bin_count: 1 << self.depth,
            fee_pips: self.fee_pips,
            bin_step: self.bin_step,
            base_scale: self.base_scale,
            quote_scale: self.quote_scale,
            max_visits: u32::from(self.max_visits),
        };
        ladder
            .validate()
            .map_err(|_| PrivateSwapRelationErrorV1::Statement)?;
        Ok(PrivateSwapConfigV1 {
            ladder,
            base: self.base,
            quote: self.quote,
        })
    }
}

/// Primitive mirror of the ledger's pool head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSwapPoolHeadInputV1 {
    /// Transitions applied since pool creation.
    pub epoch: u64,
    /// Active rank of the book.
    pub active_rank: u32,
    /// Raw SHA-256 book root.
    pub root: [u8; 32],
}

/// Primitive mirror of the ledger's swap statement, field for field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSwapLedgerStatementInputV1 {
    /// Swap protocol identifier.
    pub protocol: u8,
    /// Proof profile identifier.
    pub profile: [u8; 4],
    /// The 32 bytes of the genesis-derived network identity.
    pub network_id: [u8; 32],
    /// Swap pool identifier.
    pub pool_id: [u8; 32],
    /// Digest of the pool's authenticated configuration.
    pub config_digest: [u8; 32],
    /// Direction byte of the APX1 frames: 1 for base input, 0 for quote input.
    pub direction: u8,
    /// Head the transition starts from.
    pub old: PrivateSwapPoolHeadInputV1,
    /// Active rank after the swap.
    pub new_active_rank: u32,
    /// Book root after the swap.
    pub new_root: [u8; 32],
    /// Slot zero of the paying leg.
    pub paying: PrivateSwapSlotV1,
    /// Slot zero of the delivering leg.
    pub delivering: PrivateSwapSlotV1,
    /// Commitment to the payer's private order.
    pub order_cm: [u8; 32],
    /// Stored bytes of the intent's leg proof-binding digest.
    pub intent_digest: [u8; 32],
    /// Last admissible settlement height.
    pub expiry_height: u64,
}

/// An APX1 statement whose public fields resolved under its configuration.
///
/// Only [`resolve_private_swap_statement_v1`] and
/// [`ResolvedPrivateSwapStatementV1::new`] construct it, so the prover and
/// verifier entry points never see an unchecked statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPrivateSwapStatementV1 {
    statement: PrivateSwapStatementV1,
    visits: usize,
}

impl ResolvedPrivateSwapStatementV1 {
    /// Check a statement assembled in memory.
    ///
    /// # Errors
    /// Rejects every statement [`PrivateSwapStatementV1::validate`] rejects.
    pub fn new(statement: PrivateSwapStatementV1) -> Result<Self, PrivateSwapRelationErrorV1> {
        statement.validate()?;
        let visits = statement.visit_count()?;
        Ok(Self { statement, visits })
    }

    /// The resolved statement.
    pub fn statement(&self) -> &PrivateSwapStatementV1 {
        &self.statement
    }

    /// Number of visits, `|old rank - new rank| + 1`.
    pub fn visit_count(&self) -> usize {
        self.visits
    }
}

/// Resolve a ledger swap statement under its authenticated configuration.
///
/// Checks the protocol and profile, pool identity, the recomputed
/// configuration digest, the direction byte, both ranks against the book,
/// derives `visits = |old rank - new rank| + 1`, refuses more visits than the
/// configuration or profile admits and a rank move against the direction, and
/// validates the price domain of the whole book.
///
/// # Errors
/// Returns [`PrivateSwapRelationErrorV1::Statement`] for the first refusal.
pub fn resolve_private_swap_statement_v1(
    statement: &PrivateSwapLedgerStatementInputV1,
    config: &PrivateSwapPoolConfigInputV1,
) -> Result<ResolvedPrivateSwapStatementV1, PrivateSwapRelationErrorV1> {
    if statement.protocol != PRIVATE_SWAP_PROTOCOL_V1
        || statement.profile != PRIVATE_SWAP_PROFILE_APX1
        || statement.pool_id != config.pool_id
    {
        return Err(PrivateSwapRelationErrorV1::Statement);
    }
    let direction = match statement.direction {
        1 => Direction::BaseIn,
        0 => Direction::QuoteIn,
        _ => return Err(PrivateSwapRelationErrorV1::Statement),
    };
    ResolvedPrivateSwapStatementV1::new(PrivateSwapStatementV1 {
        protocol: statement.protocol,
        profile: statement.profile,
        chain_id: statement.network_id,
        pool_id: statement.pool_id,
        config: config.resolve()?,
        config_digest: statement.config_digest,
        direction,
        old_epoch: statement.old.epoch,
        active_rank: statement.old.active_rank,
        old_root: statement.old.root,
        new_active_rank: statement.new_active_rank,
        new_root: statement.new_root,
        paying: statement.paying,
        delivering: statement.delivering,
        order_cm: statement.order_cm,
        intent_digest: statement.intent_digest,
        expiry_height: statement.expiry_height,
    })
}

#[cfg(test)]
pub(super) mod tests;
