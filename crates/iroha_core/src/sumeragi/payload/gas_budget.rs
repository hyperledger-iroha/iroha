//! Proposer pacing of block gas (`specs/sccp.md` §4.19).
//!
//! Execution refuses a transaction that would take the block over its committed gas limit, and
//! a refused transaction is still committed as a failure. A proposer therefore leaves a
//! transaction that can no longer fit in the queue for the next block. The transactions it
//! selects run first and in this order, so the gas of those already selected is what the next
//! one finds used. This is local packing policy: it never decides whether a received block is
//! valid.
//!
//! Native instructions are metered before they run, so their gas is known. A contract call may
//! use anything up to the limit its payer signed, and execution cuts that down to what the
//! block has left. Contract calls therefore never wait. Two kinds of native work wait for room
//! beside their whole signed limits:
//!
//! - forgery evidence and keepalives, because a block in which one of them fails is invalid;
//! - a transaction that verifies source-chain data, because its sender has usually paid for a
//!   transfer on another chain and may owe no fee for a failure.
//!
//! Other native work waits behind native work alone, so it can still fail after contract calls
//! that use most of the block. Work that waits is reached again: once an older transaction
//! commits, the next scan starts from the oldest one in the queue.

use iroha_data_model::transaction::TransactionEntrypoint;

use crate::smartcontracts::isi::sccp::{admission::SccpExemptClassV1, keepalive, verifier_budget};

/// One part in this many of the block is left for what metering does not foresee: the records
/// of new accounts and the triggers that a transaction sets off.
const UNFORESEEN: u64 = 32;
/// One part in this many of the block is kept from paid and claimed source proofs, so that
/// they cannot let a light client age out of its window.
const KEEPER: u64 = 4;

/// What one queued transaction needs.
#[derive(Clone, Copy, Debug)]
pub(super) struct GasNeed {
    gas: u64,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Runs contract code; the gas is the limit its payer signed.
    Code,
    /// Forgery evidence or a keepalive: the block is invalid if it fails.
    MustSucceed,
    /// Other native instructions that verify no source-chain data.
    Native,
    /// A keeper's light-client advance.
    KeeperAdvance,
    /// Any other verification of source-chain data.
    SourceProof,
}

impl GasNeed {
    /// The need of `transaction` of exempt class `class`, which the queue admitted at `gas`.
    pub(super) fn new(
        transaction: &TransactionEntrypoint,
        class: Option<SccpExemptClassV1>,
        gas: u64,
    ) -> Self {
        let signed = match transaction {
            TransactionEntrypoint::External(signed) => Some(signed),
            TransactionEntrypoint::SealedReveal(reveal) => Some(reveal.signed_transaction()),
            TransactionEntrypoint::SealedCommitment(_)
            | TransactionEntrypoint::AnonymousBallot(_) => None,
        };
        let kind = if signed
            .is_some_and(|signed| signed.instructions().requires_transaction_gas_limit())
        {
            Kind::Code
        } else if class == Some(SccpExemptClassV1::ForgeryEvidence)
            || keepalive::payload(transaction)
                .is_some_and(|payload| keepalive::count(&payload.instructions) != 0)
        {
            Kind::MustSucceed
        } else if !verifier_budget::verifies(transaction) {
            Kind::Native
        } else if verifier_budget::is_keeper_advance(class) {
            Kind::KeeperAdvance
        } else {
            Kind::SourceProof
        };
        Self { gas, kind }
    }
}

/// The block gas that the transactions selected so far may use.
#[derive(Debug)]
pub(super) struct GasBudget {
    /// The committed block gas limit.
    limit: u64,
    /// Metered gas of native instructions, source-chain verification included.
    native: u64,
    /// Signed limits of contract calls.
    declared: u64,
    /// The part of `native` that belongs to [`Kind::SourceProof`].
    source_proofs: u64,
}

impl GasBudget {
    /// Start one selection pass under the committed block gas `limit`.
    pub(super) const fn new(limit: u64) -> Self {
        Self {
            limit,
            native: 0,
            declared: 0,
            source_proofs: 0,
        }
    }

    /// Whether a transaction may join those already selected. One that not even an empty block
    /// could hold may, unless the block must not see it fail: it is refused for its own reason
    /// and must not wait for ever.
    pub(super) fn fits(&self, need: &GasNeed) -> bool {
        let GasNeed { gas, kind } = *need;
        if kind == Kind::Code {
            return true;
        }
        if gas > self.limit {
            return kind != Kind::MustSucceed;
        }
        let native = self.native.saturating_add(gas);
        if kind == Kind::Native {
            return native <= self.limit;
        }
        let first = self.native == 0 && self.declared == 0;
        let has_room =
            first || native.saturating_add(self.declared) <= self.limit - self.limit / UNFORESEEN;
        let in_share = kind != Kind::SourceProof
            || self.source_proofs == 0
            || self.source_proofs.saturating_add(gas) <= self.limit - self.limit / KEEPER;
        has_room && in_share
    }

    /// Count a selected transaction. One that no block could hold is refused before it uses
    /// any gas.
    pub(super) fn take(&mut self, need: &GasNeed) {
        let GasNeed { gas, kind } = *need;
        if kind == Kind::Code {
            self.declared = self.declared.saturating_add(gas.min(self.limit));
        } else if gas <= self.limit {
            self.native = self.native.saturating_add(gas);
            if kind == Kind::SourceProof {
                self.source_proofs = self.source_proofs.saturating_add(gas);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: u64 = 3_200;

    fn need(kind: Kind, gas: u64) -> GasNeed {
        GasNeed { gas, kind }
    }

    fn after(selected: &[GasNeed]) -> GasBudget {
        let mut budget = GasBudget::new(LIMIT);
        for need in selected {
            assert!(budget.fits(need), "{need:?} after {budget:?}");
            budget.take(need);
        }
        budget
    }

    #[test]
    fn native_transactions_fill_the_block_exactly() {
        let budget = after(&[need(Kind::Native, 3_000), need(Kind::Native, 200)]);
        assert!(!budget.fits(&need(Kind::Native, 1)));
        assert!(budget.fits(&need(Kind::Native, 0)), "a ballot needs no gas");
        assert!(
            budget.fits(&need(Kind::Code, LIMIT)),
            "execution cuts a contract call down to what is left"
        );
    }

    #[test]
    fn contract_limits_hold_back_source_verification_and_what_must_succeed() {
        for kind in [Kind::SourceProof, Kind::KeeperAdvance, Kind::MustSucceed] {
            let budget = after(&[need(Kind::Code, 2_000), need(Kind::Native, 100)]);
            assert!(budget.fits(&need(kind, 1_000)), "3100 of 3200 are foreseen");
            assert!(!budget.fits(&need(kind, 1_001)), "the rest is not foreseen");
            assert!(budget.fits(&need(Kind::Native, 3_100)));
        }
    }

    #[test]
    fn source_proofs_leave_a_share_for_keeper_advances() {
        let budget = after(&[
            need(Kind::SourceProof, 1_200),
            need(Kind::SourceProof, 1_200),
        ]);
        assert!(!budget.fits(&need(Kind::SourceProof, 1)));
        assert!(budget.fits(&need(Kind::KeeperAdvance, 700)));
        assert!(budget.fits(&need(Kind::MustSucceed, 700)));
        // The share never shuts out a single large claim, and advances are not held to it.
        assert!(after(&[]).fits(&need(Kind::SourceProof, LIMIT)));
        assert!(after(&[need(Kind::Native, 50)]).fits(&need(Kind::SourceProof, 3_050)));
        after(&[
            need(Kind::KeeperAdvance, 2_000),
            need(Kind::KeeperAdvance, 1_100),
        ]);
    }

    #[test]
    fn what_no_block_can_hold_neither_waits_nor_makes_others_wait() {
        for kind in [Kind::Native, Kind::KeeperAdvance, Kind::SourceProof] {
            let budget = after(&[need(Kind::Native, 3_000), need(kind, LIMIT + 1)]);
            assert!(budget.fits(&need(Kind::Native, 200)));
        }
        let budget = after(&[need(Kind::Code, u64::MAX)]);
        assert_eq!(budget.declared, LIMIT, "a call uses at most the block");
        assert!(!budget.fits(&need(Kind::SourceProof, 1)));
    }

    /// A block with a failed keepalive or failed forgery evidence is invalid, so every leader
    /// with the same queue would propose an invalid block again.
    #[test]
    fn what_must_succeed_never_enters_a_block_that_may_refuse_it() {
        for limit in [LIMIT, u64::MAX] {
            let budget = after(&[need(Kind::Code, limit)]);
            assert!(!budget.fits(&need(Kind::MustSucceed, 1)));
        }
        assert!(!after(&[]).fits(&need(Kind::MustSucceed, LIMIT + 1)));
        // First in line, it may use the whole block, and what follows leaves it its gas.
        let budget = after(&[need(Kind::MustSucceed, LIMIT)]);
        assert!(!budget.fits(&need(Kind::Native, 1)));
        assert!(budget.fits(&need(Kind::Code, LIMIT)));
    }

    #[test]
    fn transactions_are_told_apart_by_what_they_run() {
        use crate::smartcontracts::isi::sccp::test_support::{
            SampleInstructions, sample_signed_transaction, sample_transaction,
        };
        use iroha_data_model::bridge::SccpNetworkV1;
        let kind =
            |transaction: &TransactionEntrypoint, class| GasNeed::new(transaction, class, 7).kind;
        let plain = TransactionEntrypoint::External(sample_signed_transaction());
        assert_eq!(kind(&plain, None), Kind::Native);
        assert_eq!(
            kind(&plain, Some(SccpExemptClassV1::ForgeryEvidence)),
            Kind::MustSucceed
        );
        let keepalive = TransactionEntrypoint::External(sample_transaction(vec![
            iroha_data_model::isi::chain::Keepalive {}.into(),
        ]));
        for class in [None, Some(SccpExemptClassV1::Keepalive)] {
            assert_eq!(kind(&keepalive, class), Kind::MustSucceed);
        }
        let claim = TransactionEntrypoint::External(sample_transaction(vec![
            SampleInstructions::inbound().into(),
        ]));
        assert_eq!(kind(&claim, None), Kind::SourceProof);
        assert_eq!(
            kind(&claim, Some(SccpExemptClassV1::SelfClaim)),
            Kind::SourceProof
        );
        let advance = TransactionEntrypoint::External(sample_transaction(vec![
            SampleInstructions::advance().into(),
        ]));
        let keeper = SccpExemptClassV1::KeeperAdvance {
            network: SccpNetworkV1::BscMainnet,
        };
        assert_eq!(kind(&advance, Some(keeper)), Kind::KeeperAdvance);
        assert_eq!(
            kind(&advance, None),
            Kind::SourceProof,
            "anyone may pay for one"
        );
    }
}
