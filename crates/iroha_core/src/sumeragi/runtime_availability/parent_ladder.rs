//! Execution identities from which the global availability authority may resume a walk.
//!
//! The parent of a requested height is authenticated by a walk down from State's published tip.
//! Peers choose the heights they ask for, and one that catches up asks in ascending order, so
//! walks that always began at the tip would read the whole chain once for each served block.
//! The ladder keeps identities that long walks authenticated: one on every rung, and the run of
//! neighbouring ones where the last such walk ended.
//!
//! Every kept identity is an ancestor of the one tip that owns the ladder. A later tip may use it
//! only after a walk from that later tip reached the owner and found the same identity there:
//! parent links are hashes, so both tips then share everything below. The ladder holds no frame,
//! schedule or certificate verdict, and every frame from the resumed identity down to the parent
//! is read and checked again. It is node-local, fixed in size and never persisted.

use std::{collections::BTreeMap, num::NonZeroUsize};

use super::NativeGlobalAvailability;
use crate::{
    execution_attempt::ExecutionAttemptError as Attempt,
    state::{AuthenticatedExecutionIdentity, NativeExecutionTip, StateReadOnly},
    sumeragi::certified_chain::{ChainReadError, CommittedBlock, committed_block},
};

/// Smallest distance between two rungs. A walk no longer than this needs no ladder.
const RUNG_DISTANCE: u64 = 64;
/// Most rungs of one ladder; a longer chain has wider distances instead.
const RUNGS: u64 = 16_384;
/// Neighbouring identities kept where the last long walk ended.
const RUN: usize = 256;
/// Frames of a walk to the neighbouring height, which leaves the kept run in place.
const STEP: usize = 2;

/// Distance between the rungs of a chain with this tip: a power of two, so that the rungs of a
/// longer chain are a part of those of a shorter one.
fn rung_distance(tip_height: u64) -> u64 {
    tip_height
        .div_ceil(RUNGS)
        .next_power_of_two()
        .max(RUNG_DISTANCE)
}

/// The identities that one authenticated descending walk adds to a ladder.
struct WalkTrace {
    distance: u64,
    rungs: BTreeMap<u64, AuthenticatedExecutionIdentity>,
    run: BTreeMap<u64, AuthenticatedExecutionIdentity>,
}
impl WalkTrace {
    const fn new(distance: u64) -> Self {
        Self {
            distance,
            rungs: BTreeMap::new(),
            run: BTreeMap::new(),
        }
    }
    fn visit(&mut self, receipt: &CommittedBlock) {
        let identity = AuthenticatedExecutionIdentity::of(receipt);
        if identity.height().is_multiple_of(self.distance) {
            self.rungs.insert(identity.height(), identity);
        }
        self.run.insert(identity.height(), identity);
        if self.run.len() > RUN {
            self.run.pop_last();
        }
    }
}

/// See the module documentation.
pub(super) struct ParentLadder {
    owner: NativeExecutionTip,
    distance: u64,
    rungs: BTreeMap<u64, AuthenticatedExecutionIdentity>,
    run: BTreeMap<u64, AuthenticatedExecutionIdentity>,
}
impl ParentLadder {
    fn new(owner: NativeExecutionTip, trace: WalkTrace) -> Self {
        Self {
            owner,
            distance: trace.distance,
            rungs: trace.rungs,
            run: trace.run,
        }
    }
    /// Add what a walk from `owner` authenticated. The caller proved that `owner` is the present
    /// owner or its descendant.
    fn extend(&mut self, owner: NativeExecutionTip, mut trace: WalkTrace) {
        self.owner = owner;
        self.rungs.append(&mut trace.rungs);
        if self.distance != trace.distance {
            self.distance = trace.distance;
            self.rungs
                .retain(|height, _| height.is_multiple_of(trace.distance));
        }
        if trace.run.len() > STEP {
            self.run = trace.run;
        }
    }
    /// The lowest kept identity at or above `height`.
    fn resume(&self, height: u64) -> Option<AuthenticatedExecutionIdentity> {
        [&self.rungs, &self.run]
            .into_iter()
            .filter_map(|kept| kept.range(height..).next())
            .map(|(_, identity)| *identity)
            .min_by_key(AuthenticatedExecutionIdentity::height)
    }
}

/// Read and check every frame from `start` down to `height`.
fn walk(
    view: &impl StateReadOnly,
    start: AuthenticatedExecutionIdentity,
    height: u64,
    distance: u64,
) -> Result<(CommittedBlock, WalkTrace), Attempt<ChainReadError>> {
    let index = usize::try_from(height)
        .ok()
        .and_then(NonZeroUsize::new)
        .ok_or(ChainReadError::NotCommitted { height })?;
    let mut trace = WalkTrace::new(distance);
    let mut reached = None;
    view.canonical_history()
        .visit_executed_backwards_from_identity(
            start,
            index,
            |_, _| Ok(()),
            |receipt| {
                trace.visit(&receipt);
                if receipt.height() == height {
                    reached = Some(receipt);
                }
                Ok(())
            },
        )
        .map_err(|error| {
            error.map_rejection(|error| ChainReadError::Malformed {
                height,
                reason: error.to_string(),
            })
        })?;
    let reached = reached.ok_or_else(|| {
        Attempt::Rejected(ChainReadError::Malformed {
            height,
            reason: "requested execution was absent from its authenticated interval".into(),
        })
    })?;
    Ok((reached, trace))
}

impl NativeGlobalAvailability {
    /// Read the committed parent at `height`, below the captured `tip`, through the shortest walk
    /// that the ancestry of this tip authenticates.
    pub(super) fn parent_receipt(
        &self,
        view: &impl StateReadOnly,
        tip: NativeExecutionTip,
        height: u64,
    ) -> Result<CommittedBlock, Attempt<ChainReadError>> {
        if cfg!(all(test, sumeragi_core_mutation = "HC493")) {
            return committed_block(view, height);
        }
        let cursor = *self.parent_cursor.lock();
        let mut start = cursor
            .filter(|(owner, parent)| *owner == tip && parent.height() >= height)
            .map_or_else(
                || AuthenticatedExecutionIdentity::tip(tip),
                |(_, parent)| parent,
            );
        let long = start.height().saturating_sub(height) > RUNG_DISTANCE;
        let kept = self.parent_ladder.lock().as_ref().and_then(|ladder| {
            let owner = ladder.owner;
            // Another owner has to lie strictly between the parent and this tip.
            let usable =
                owner == tip || (long && (height + 1..tip.height()).contains(&owner.height()));
            usable
                .then(|| ladder.resume(height))
                .flatten()
                .map(|identity| (owner, identity))
        });
        if let Some((owner, identity)) = kept
            && identity.height() < start.height()
            && !cfg!(all(test, sumeragi_core_mutation = "HC1115"))
            && (owner == tip || self.inherit_ladder(view, owner, tip)?)
        {
            start = identity;
        }
        let distance = rung_distance(tip.height());
        let (parent, trace) = walk(view, start, height, distance)?;
        let mut ladder = self.parent_ladder.lock();
        match ladder.as_mut() {
            Some(known) if known.owner == tip => known.extend(tip, trace),
            _ if long => *ladder = Some(ParentLadder::new(tip, trace)),
            _ => {}
        }
        Ok(parent)
    }

    /// Hand the ladder of `owner` to the later `tip` if this tip's own ancestry reaches `owner`.
    /// Drop the ladder if it does not.
    fn inherit_ladder(
        &self,
        view: &impl StateReadOnly,
        owner: NativeExecutionTip,
        tip: NativeExecutionTip,
    ) -> Result<bool, Attempt<ChainReadError>> {
        let start = AuthenticatedExecutionIdentity::tip(tip);
        let (reached, trace) = walk(view, start, owner.height(), rung_distance(tip.height()))?;
        let inherited = cfg!(all(test, sumeragi_core_mutation = "HC1114"))
            || (owner.root_scope() == tip.root_scope()
                && AuthenticatedExecutionIdentity::of(&reached)
                    == AuthenticatedExecutionIdentity::tip(owner));
        let mut ladder = self.parent_ladder.lock();
        // Another reader may have moved the ladder during this walk; its result then stands.
        if ladder.as_ref().is_some_and(|known| known.owner == owner) {
            if inherited {
                if let Some(known) = ladder.as_mut() {
                    known.extend(tip, trace);
                }
            } else {
                *ladder = None;
            }
        }
        Ok(inherited)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::World,
        sumeragi::{
            crypto::BlsCrypto,
            test_chain::{CertifiedTestChain, TestChainConfig},
        },
    };
    use std::sync::Arc;

    fn chain(genesis_time_ms: u64, tip: u64) -> CertifiedTestChain {
        let config = TestChainConfig::new(World::new(), genesis_time_ms);
        let mut chain = CertifiedTestChain::start(config).unwrap();
        for _ in 1..tip {
            chain.commit(Vec::new());
        }
        chain
    }
    fn tip_of(chain: &CertifiedTestChain) -> NativeExecutionTip {
        chain.state().view().native_execution_tip().unwrap()
    }
    fn trace(chain: &CertifiedTestChain, distance: u64, heights: &[u64]) -> WalkTrace {
        let mut trace = WalkTrace::new(distance);
        for height in heights {
            trace.visit(&chain.committed(*height));
        }
        trace
    }

    #[test]
    fn rungs_stay_bounded_and_nest_as_the_chain_grows() {
        assert_eq!(rung_distance(1), RUNG_DISTANCE);
        assert_eq!(rung_distance(RUNGS * RUNG_DISTANCE), RUNG_DISTANCE);
        assert_eq!(rung_distance(RUNGS * RUNG_DISTANCE + 1), 2 * RUNG_DISTANCE);
        for tip in [1, 1 << 20, (1 << 24) + 7, u64::MAX >> 1] {
            let distance = rung_distance(tip);
            assert!(tip / distance <= RUNGS && distance.is_multiple_of(RUNG_DISTANCE));
        }
    }

    #[test]
    fn a_ladder_keeps_rungs_and_the_run_of_the_last_long_walk() {
        let chain = chain(1_000, 8);
        let tip = tip_of(&chain);
        let height_of =
            |ladder: &ParentLadder, height| ladder.resume(height).map(|identity| identity.height());
        let mut ladder = ParentLadder::new(tip, trace(&chain, 2, &[8, 7, 6, 5]));
        assert_eq!(ladder.rungs.len(), 2);
        assert_eq!(
            [1, 5, 7, 8, 9].map(|height| height_of(&ladder, height)),
            [Some(5), Some(5), Some(7), Some(8), None],
        );
        ladder.extend(tip, trace(&chain, 2, &[5, 4]));
        assert_eq!(
            [3, 4, 5].map(|height| height_of(&ladder, height)),
            [Some(4), Some(4), Some(5)],
            "a step adds its rung and leaves the run",
        );
        ladder.extend(tip, trace(&chain, 4, &[4, 3, 2]));
        assert_eq!(ladder.rungs.keys().copied().collect::<Vec<_>>(), [4, 8]);
        assert_eq!(
            [1, 3, 5].map(|height| height_of(&ladder, height)),
            [Some(2), Some(3), Some(8)],
            "a longer walk moves the run, and a wider distance drops rungs",
        );
    }

    #[test]
    fn a_later_tip_uses_a_ladder_only_if_its_ancestry_reaches_the_owner() {
        let original = chain(1_000, RUNG_DISTANCE + 6);
        let foreign = chain(2_000, 4);
        let provider = || {
            NativeGlobalAvailability::new(
                original.state().clone(),
                original.instance(),
                Arc::new(BlsCrypto::new()),
            )
            .unwrap()
        };
        let expected = provider().resolve(2).unwrap();
        let provider = provider();
        *provider.parent_ladder.lock() = Some(ParentLadder::new(
            tip_of(&foreign),
            trace(&foreign, RUNG_DISTANCE, &[4, 3, 2]),
        ));
        let actual = provider.resolve(2);
        assert!(
            actual.is_ok_and(|actual| actual == expected),
            "a walk must not resume from an identity outside the ancestry of its own tip"
        );
        let ladder = provider.parent_ladder.lock();
        let ladder = ladder.as_ref().expect("the long walk left its own ladder");
        assert_eq!(ladder.owner, tip_of(&original));
        assert_eq!(
            ladder.resume(2),
            Some(AuthenticatedExecutionIdentity::of(&original.committed(2))),
        );
    }
}
