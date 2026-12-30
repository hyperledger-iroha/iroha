//! Private, single-provider DLMM inventory and APX1 witness construction.
//!
//! The liquidity provider keeps the current inventory until it has authenticated
//! settlement of the successor. A failed proof or expired registration must never
//! advance the book. Neither inventory nor a pending fill implements Debug or a
//! wire codec.

pub use iroha_private_swap_math::{
    Direction as PrivateSwapDirectionV1, LadderBinV1 as PrivateSwapBinV1,
};
use iroha_private_swap_math::{LadderStateV1, ladder_swap_v1};
use rand::TryCryptoRng;
use thiserror::Error;
use zeroize::Zeroize;

use super::{
    PRIVATE_SWAP_DEPTH_V1, PrivateSwapLeafV1, PrivateSwapOrderV1, PrivateSwapPoolConfigInputV1,
    PrivateSwapPoolHeadInputV1, PrivateSwapVisitV1, PrivateSwapWitnessV1,
    ResolvedPrivateSwapStatementV1, check_private_swap_relation_v1, relation::node_digest_v1,
};
use crate::privacy_engines::{
    ivm_private_note::PrivateNotePlaintextV1, prover_randomness::derive_healthy_try_crypto_seed_v1,
};

/// APX1 commits to exactly this many leaves, including empty price bins.
pub const PRIVATE_SWAP_BOOK_SIZE_V1: usize = 1 << PRIVATE_SWAP_DEPTH_V1;

/// Redacted local preparation failures. No order or inventory values are included.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSwapPlanningErrorV1 {
    /// The committed head, configuration or order is inconsistent.
    #[error("private swap market or order mismatch")]
    Market,
    /// No full fill within the visit, amount and slippage limits.
    #[error("private swap cannot fill the order")]
    Unfilled,
    /// A replacement commitment cannot safely be blinded.
    #[error("private swap blinding failed")]
    Randomness,
    /// Note openings or public statement differ from the planned transition.
    #[error("private swap payment binding mismatch")]
    Binding,
}

use PrivateSwapPlanningErrorV1 as Error;

/// Full, private APX1 inventory in ascending rank order.
pub struct PrivateSwapBookV1 {
    leaves: [PrivateSwapLeafV1; PRIVATE_SWAP_BOOK_SIZE_V1],
}

impl Drop for PrivateSwapBookV1 {
    fn drop(&mut self) {
        for leaf in &mut self.leaves {
            leaf.reserves.reserve_base.zeroize();
            leaf.reserves.reserve_quote.zeroize();
            leaf.blind.zeroize();
        }
    }
}

/// Exact, unapplied transition. Only the economic output and committed successor
/// are exposed before the two APZ1 payment openings have been checked.
pub struct PlannedPrivateSwapV1 {
    config: PrivateSwapPoolConfigInputV1,
    predecessor: PrivateSwapPoolHeadInputV1,
    successor: PrivateSwapPoolHeadInputV1,
    next: PrivateSwapBookV1,
    order: PrivateSwapOrderV1,
    visits: Vec<PrivateSwapVisitV1>,
    output: u128,
}

impl PrivateSwapBookV1 {
    /// Restore a private inventory. Compare its root to the authenticated book head.
    ///
    /// # Errors
    /// A zero or reused blinding would expose repeated inventory commitments.
    pub fn from_leaves(
        leaves: [PrivateSwapLeafV1; PRIVATE_SWAP_BOOK_SIZE_V1],
    ) -> Result<Self, Error> {
        let book = Self { leaves };
        for (rank, leaf) in book.leaves.iter().enumerate() {
            if leaf.blind == [0; 32]
                || book.leaves[..rank]
                    .iter()
                    .any(|other| other.blind == leaf.blind)
            {
                return Err(Error::Randomness);
            }
        }
        Ok(book)
    }

    /// Borrow the private leaf openings for the provider's protected durable store.
    #[must_use]
    pub fn openings(&self) -> &[PrivateSwapLeafV1; PRIVATE_SWAP_BOOK_SIZE_V1] {
        &self.leaves
    }

    fn path(&self, mut index: usize) -> ([u8; 32], [[u8; 32]; PRIVATE_SWAP_DEPTH_V1]) {
        let mut row = self.leaves.each_ref().map(PrivateSwapLeafV1::digest);
        let mut path = [[0; 32]; PRIVATE_SWAP_DEPTH_V1];
        let mut width = PRIVATE_SWAP_BOOK_SIZE_V1;
        for (level, sibling) in path.iter_mut().enumerate() {
            *sibling = row[index ^ 1];
            width /= 2;
            for n in 0..width {
                row[n] = node_digest_v1(level as u8, &row[2 * n], &row[2 * n + 1]);
            }
            index /= 2;
        }
        (row[0], path)
    }

    /// Return the public Merkle commitment to the current private inventory.
    #[must_use]
    pub fn root(&self) -> [u8; 32] {
        self.path(0).0
    }

    /// Resolve one payer-authorized exact-input order against a committed head.
    /// Every path is relative to the previous visit's root. Empty bins remain
    /// byte-identical. Changed bins receive independent replacement blindings.
    ///
    /// # Errors
    /// Rejects a stale book, invalid parameters, unfilled order, overflow or
    /// entropy failure without modifying the provider's current inventory.
    pub fn plan<R: TryCryptoRng + ?Sized>(
        &self,
        config: PrivateSwapPoolConfigInputV1,
        predecessor: PrivateSwapPoolHeadInputV1,
        order: PrivateSwapOrderV1,
        rng: &mut R,
    ) -> Result<PlannedPrivateSwapV1, Error> {
        let resolved = config.resolve().map_err(|_| Error::Market)?;
        let epoch = predecessor.epoch.checked_add(1).ok_or(Error::Market)?;
        if predecessor.root != self.root()
            || predecessor.active_rank >= resolved.ladder.bin_count
            || order.pool_id != config.pool_id
            || order.expiry == 0
            || order.blind == [0; 32]
            || order.payee_authority == [0; 32]
        {
            return Err(Error::Market);
        }
        let mut state = LadderStateV1 {
            active_rank: predecessor.active_rank,
            bins: self.leaves.iter().map(|leaf| leaf.reserves).collect(),
        };
        let outcome = ladder_swap_v1(
            &resolved.ladder,
            &state,
            order.direction,
            order.amount_in,
            order.min_out,
        );
        for bin in &mut state.bins {
            bin.reserve_base.zeroize();
            bin.reserve_quote.zeroize();
        }
        let outcome = outcome.map_err(|_| Error::Unfilled)?;
        let mut next = Self {
            leaves: self.leaves,
        };
        let mut visits = Vec::with_capacity(outcome.visits.len());
        for step in outcome.visits {
            let rank = step.rank as usize;
            let old = *next.leaves.get(rank).ok_or(Error::Market)?;
            let path = next.path(rank).1;
            let mut new = old;
            if step.after != old.reserves {
                let blind = derive_healthy_try_crypto_seed_v1(
                    rng,
                    b"iroha:private-swap:replacement-blind:v1",
                )
                .map_err(|_| Error::Randomness)?;
                if *blind == [0; 32]
                    || self
                        .leaves
                        .iter()
                        .chain(&next.leaves)
                        .any(|leaf| leaf.blind == *blind)
                {
                    return Err(Error::Randomness);
                }
                new.reserves = step.after;
                new.blind = *blind;
            }
            next.leaves[rank] = new;
            visits.push(PrivateSwapVisitV1 {
                old,
                new,
                path,
                steps: step.steps,
            });
        }
        Ok(PlannedPrivateSwapV1 {
            config,
            predecessor,
            order,
            visits,
            successor: PrivateSwapPoolHeadInputV1 {
                epoch,
                active_rank: outcome.active_rank_after,
                root: next.root(),
            },
            output: outcome.out,
            next,
        })
    }
}

impl PlannedPrivateSwapV1 {
    /// Exact amount to deliver in output atoms, including every rounding step.
    #[must_use]
    pub const fn output(&self) -> u128 {
        self.output
    }

    /// Prospective public head. It has no authority to advance a live book.
    #[must_use]
    pub const fn successor(&self) -> PrivateSwapPoolHeadInputV1 {
        self.successor
    }

    /// Bind both APZ1 slot-zero openings to the order and planned book. Preserve
    /// the pending inventory separately until the ledger certifies this exact fill.
    ///
    /// # Errors
    /// Rejects a substituted configuration, head, note, memo, payee or amount.
    pub fn bind_payments(
        self,
        statement: &ResolvedPrivateSwapStatementV1,
        paying: PrivateNotePlaintextV1,
        delivering: PrivateNotePlaintextV1,
    ) -> Result<(PrivateSwapWitnessV1, PrivateSwapBookV1), Error> {
        let s = statement.statement();
        if s.old_epoch != self.predecessor.epoch
            || s.active_rank != self.predecessor.active_rank
            || s.old_root != self.predecessor.root
            || s.new_root != self.successor.root
            || s.new_active_rank != self.successor.active_rank
            || s.pool_id != self.config.pool_id
            || s.config != self.config.resolve().map_err(|_| Error::Market)?
        {
            return Err(Error::Binding);
        }
        let witness = PrivateSwapWitnessV1 {
            paying,
            delivering,
            order: self.order,
            visits: self.visits,
        };
        check_private_swap_relation_v1(s, &witness).map_err(|_| Error::Binding)?;
        Ok((witness, self.next))
    }
}

#[cfg(test)]
mod tests {
    use rand::{SeedableRng, rngs::StdRng};

    use super::*;
    use crate::privacy_engines::private_swap::{PrivateSwapRuleV1, relation::tests::fixture_v1};

    fn inventory(direction: PrivateSwapDirectionV1, visits: usize) -> PrivateSwapBookV1 {
        let mut leaves = std::array::from_fn(|rank| PrivateSwapLeafV1 {
            reserves: PrivateSwapBinV1 {
                reserve_base: 700,
                reserve_quote: 720,
            },
            blind: [rank as u8 + 1; 32],
        });
        for i in 0..visits - 1 {
            let reserve = if i == 1 { 0 } else { 20 };
            match direction {
                PrivateSwapDirectionV1::BaseIn => leaves[32 - i].reserves.reserve_quote = reserve,
                PrivateSwapDirectionV1::QuoteIn => leaves[32 + i].reserves.reserve_base = reserve,
            }
        }
        PrivateSwapBookV1::from_leaves(leaves).unwrap()
    }

    fn market(
        statement: &super::super::PrivateSwapStatementV1,
    ) -> (PrivateSwapPoolConfigInputV1, PrivateSwapPoolHeadInputV1) {
        let c = &statement.config;
        (
            PrivateSwapPoolConfigInputV1 {
                pool_id: statement.pool_id,
                base: c.base,
                quote: c.quote,
                base_scale: c.ladder.base_scale,
                quote_scale: c.ladder.quote_scale,
                fee_pips: c.ladder.fee_pips,
                bin_step: c.ladder.bin_step,
                first_bin_id: c.ladder.first_bin_id,
                max_visits: 4,
                depth: 6,
                rule: PrivateSwapRuleV1::LadderV1,
            },
            PrivateSwapPoolHeadInputV1 {
                epoch: statement.old_epoch,
                active_rank: statement.active_rank,
                root: statement.old_root,
            },
        )
    }

    #[test]
    fn planned_paths_match_the_oracle_and_bind_both_payment_openings() {
        for side in [
            PrivateSwapDirectionV1::BaseIn,
            PrivateSwapDirectionV1::QuoteIn,
        ] {
            for n in 1..=4 {
                let mut rng = StdRng::seed_from_u64(987);
                let (mut s, w) = fixture_v1(side, n);
                let (market, old) = market(&s);
                let book = inventory(side, n);
                assert_eq!(book.root(), s.old_root);
                let plan = book.plan(market, old, w.order.clone(), &mut rng).unwrap();
                assert_eq!(plan.output(), w.delivering.value());
                let successor = plan.successor();
                assert_eq!(successor.active_rank, s.new_active_rank);
                assert_eq!(successor.epoch, old.epoch + 1);
                s.new_root = successor.root;
                let resolved = ResolvedPrivateSwapStatementV1::new(s).unwrap();
                let (proof, next) = plan
                    .bind_payments(&resolved, w.paying, w.delivering)
                    .unwrap();
                assert_eq!(proof.visits.len(), n);
                assert_eq!(next.root(), successor.root);
                assert_eq!(old.root, book.root());
                for (before, after) in book.openings().iter().zip(next.openings()) {
                    assert_eq!(
                        before.reserves == after.reserves,
                        before.blind == after.blind
                    );
                }
            }
        }
    }

    #[test]
    fn book_rejects_reused_blindings_stale_heads_slippage_and_payment_substitution() {
        let side = PrivateSwapDirectionV1::BaseIn;
        let book = inventory(side, 4);
        let mut leaves = *book.openings();
        leaves[1].blind = leaves[0].blind;
        assert!(PrivateSwapBookV1::from_leaves(leaves).is_err());
        let (mut s, mut w) = fixture_v1(side, 4);
        let (market, mut old) = market(&s);
        let mut rng = StdRng::seed_from_u64(222);
        old.root[0] ^= 1;
        assert!(book.plan(market, old, w.order.clone(), &mut rng).is_err());
        old.root = book.root();
        let plan = book.plan(market, old, w.order.clone(), &mut rng).unwrap();
        s.new_root = plan.successor().root;
        w.order.min_out = plan.output() + 1;
        assert!(book.plan(market, old, w.order, &mut rng).is_err());
        let resolved = ResolvedPrivateSwapStatementV1::new(s).unwrap();
        assert!(matches!(
            plan.bind_payments(&resolved, w.delivering, w.paying),
            Err(Error::Binding)
        ));
        assert_eq!(book.root(), old.root);
    }
}
