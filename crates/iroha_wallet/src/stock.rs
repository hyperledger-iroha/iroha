//! Wallet-side Stock source, settlement and payout authentication.
//!
//! Each read requires a dual-quorum Global Sumeragi decision, the exact World row,
//! and an independent ML-DSA-65 witness quorum from that decision's validators.
//! The caller supplies a fresh local finality verifier and independently provisioned
//! roster. A Torii response cannot supply either trust root.

use eyre::{Result, ensure, eyre};
use iroha_core_privacy::execution_proofs;
use iroha_crypto::{Algorithm, Hash, HashOf, PublicKey, Signature};
use iroha_data_model::{
    NetworkId,
    game::{
        GamePayoutPolicyV1, GamePhaseV1, ReplayGameSessionV1, game_winner_amounts_v1,
        stock::{stock_application_id_v1, stock_replay_profile_id_v1, stock_state_witness_v1},
    },
    isi::game::{ClaimGamePayoutV1, SettleStockSessionV1},
    query::CommittedTransaction,
    sumeragi_finality::{
        SumeragiFinalityProof, VerifiedSumeragiBlock, WorldStateSnapshotV1,
        keyed_state::StateKeyV1, pq::SumeragiPqVerifierV1,
    },
    transaction::{Executable, TransactionEntrypoint},
};
use iroha_model_base::topology::is_valid_committee_size;
use iroha_primitives::numeric::Quantity;
use norito::codec::Encode;

#[path = "stock_beacon.rs"]
mod beacon;
pub use beacon::StockBeaconVerifierV1;

#[path = "stock_deployment.rs"]
mod deployment;
pub use deployment::{StockDeploymentPolicyV1, TairaStockFinalityPolicyV1};

#[path = "stock_entry.rs"]
mod entry;
pub use entry::validate_stock_lobby_v1;
#[path = "stock_recovery.rs"]
mod recovery;
pub use recovery::{StockRecoveryV1, stock_certificate_outcome_v1, validate_stock_refund_v1};
#[path = "stock_evidence.rs"]
mod evidence;
pub use evidence::{
    StockEvidenceV1, StockFinalityPolicyV1, StockHistoryPageV1, StockHistoryV1, StockObservationV1,
    StockPositionV1, StockSourceV1, StockSuccessorV1,
};

#[path = "stock_signing.rs"]
mod signing;
#[path = "stock_witness.rs"]
mod witness;

pub use signing::{StockActionV1, StockOrderV1, StockReviewV1};
pub use witness::StockWitnessCollectorV1;

/// Exact State commitment selected by the wallet for the permitted height interval.
#[derive(Clone, Copy, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_wallet::stock::StockStatePolicyV1")]
pub enum StockStatePolicyV1 {
    /// Baseline world accumulator schema hash.
    World(Hash),
    /// Governed keyed State schema digest.
    Keyed([u8; 32]),
}

/// A proof for exactly one selected commitment scheme.
#[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_wallet::stock::StockMembershipV1")]
pub enum StockMembershipV1 {
    /// Bounded canonical full World snapshot.
    World(Vec<u8>),
    /// Membership at the key and value derived from the requested game record.
    Keyed(iroha_data_model::sumeragi_finality::keyed_state::StateLookupProofV1),
}

/// Trust assumptions selected in the wallet independently of the deployment file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StockTrustProfileV1 {
    /// Native ML-DSA-65 from genesis with no BLS election beacon.
    Strict,
    /// Original Taira testnet only. Trusts historical BLS votes and the BLS beacon.
    TairaTestnet,
}

/// An independently authenticated epoch of paired validator keys, provisioned in
/// canonical consensus order. No wire decoder or response-driven discovery.
pub struct StockTrustV1 {
    network: NetworkId,
    chain: String,
    schema: StockStatePolicyV1,
    heights: std::ops::RangeInclusive<u64>,
    validators: Vec<(PublicKey, PublicKey)>,
    genesis_authority: Option<PublicKey>,
    taira: Option<deployment::TairaBinding>,
}

/// A native state read whose ML-DSA witnesses still need to be checked.
pub struct PendingStockReadV1<'a> {
    session: &'a ReplayGameSessionV1,
    validators: &'a [(PublicKey, PublicKey)],
    block: VerifiedSumeragiBlock,
    trust_profile: StockTrustProfileV1,
    last_witness_height: u64,
    settlement: Option<SettleStockSessionV1>,
    message: [u8; 48],
}

/// A read bound to the native decision and its independently witnessed exact row.
/// The retained proposal was derived locally before any witness was accepted.
pub struct VerifiedStockReadV1<'a> {
    session: &'a ReplayGameSessionV1,
    block: VerifiedSumeragiBlock,
    trust_profile: StockTrustProfileV1,
    last_witness_height: u64,
    settlement: Option<SettleStockSessionV1>,
}

impl StockTrustV1 {
    /// Bind an externally provisioned roster to its inclusive height interval.
    /// Each pair is (ML-DSA-65 consensus key, independent ML-DSA-65 witness key).
    ///
    /// # Errors
    /// Rejects invalid committee geometry, duplicate keys and malformed policy bounds.
    pub fn from_pinned_roster(
        network: NetworkId,
        chain: String,
        schema: StockStatePolicyV1,
        heights: std::ops::RangeInclusive<u64>,
        validators: Vec<(PublicKey, PublicKey)>,
    ) -> Result<Self> {
        let n = validators.len();
        ensure!(is_valid_committee_size(n), "invalid Global committee size");
        ensure!(
            !heights.is_empty() && *heights.start() > 1,
            "invalid witness epoch"
        );
        ensure!(
            !chain.is_empty() && chain.len() <= 1024 && !chain.chars().any(char::is_control),
            "invalid chain label"
        );
        for (index, (consensus, witness)) in validators.iter().enumerate() {
            ensure!(
                consensus.try_algorithm().ok() == Some(Algorithm::MlDsa)
                    && !validators.iter().any(|(key, _)| key == witness)
                    && witness.try_algorithm().ok() == Some(Algorithm::MlDsa),
                "unexpected Stock validator algorithms"
            );
            ensure!(
                !validators[..index]
                    .iter()
                    .any(|(a, b)| a == consensus || b == witness),
                "repeated Stock validator key"
            );
        }
        Ok(Self {
            network,
            chain,
            schema,
            heights,
            validators,
            genesis_authority: None,
            taira: None,
        })
    }

    fn matches_roster<'a>(&self, committee: impl Iterator<Item = &'a PublicKey>) -> bool {
        committee.eq(self.validators.iter().map(|(native, _)| native))
    }

    fn independent_execution_keys(&self, keys: &[PublicKey]) -> bool {
        self.validators
            .iter()
            .all(|(native, witness)| !keys.contains(native) && !keys.contains(witness))
    }

    // Initial and successor assignments each have their own native order and size.
    // A historical committee may differ from the selected Stock epoch, but neither
    // it nor its execution signers may take a pinned witness or genesis key.
    fn check_roles<'a>(
        &self,
        authority: &PublicKey,
        mut committee: impl ExactSizeIterator<Item = &'a PublicKey>,
        execution: &[PublicKey],
    ) -> Result<()> {
        // The initial assignment comes from a bounded file, before the native
        // verifier has checked its cardinality. Bound pairwise checks first.
        ensure!(
            is_valid_committee_size(committee.len()) && committee.len() == execution.len(),
            "invalid Stock key assignment size"
        );
        ensure!(
            !execution.contains(authority)
                && self.independent_execution_keys(execution)
                && self
                    .validators
                    .iter()
                    .all(|(native, witness)| native != authority && witness != authority)
                && committee.all(|native| {
                    native != authority
                        && !execution.contains(native)
                        && self.validators.iter().all(|(_, witness)| native != witness)
                }),
            "Stock genesis, validator, execution and witness keys must be independent"
        );
        Ok(())
    }

    /// Recheck the locally verified tip, its Global committee and the exact native
    /// game table row. Validators can sign the resulting message after checking
    /// this against their own independently executed and finalized state.
    ///
    /// # Errors
    /// Rejects stale, unverified or out-of-epoch decisions, mismatched World data,
    /// and any session without a replayable terminal result.
    pub fn prepare<'a>(
        &'a self,
        verifier: &SumeragiPqVerifierV1,
        proof: &SumeragiFinalityProof,
        world: &StockMembershipV1,
        expected_session: Hash,
        session: &'a ReplayGameSessionV1,
    ) -> Result<PendingStockReadV1<'a>> {
        ensure!(
            session.version == 1
                && session.network_id == self.network
                && session.session_id == expected_session
                && session.profile_id == stock_replay_profile_id_v1()
                && session.manifest.profile_id == session.profile_id
                && session.manifest.application_id == stock_application_id_v1(),
            "wrong Stock network, session or profile"
        );
        self.require_race_verifier(verifier)?;
        ensure!(
            self.independent_execution_keys(verifier.keys())
                && self.matches_roster(proof.committee.iter().map(|member| &member.public_key)),
            "unrecognized Stock validator roster"
        );
        let block = verifier
            .verify_retained_tip(proof)
            .map_err(|_| eyre!("Stock decision is outside the authenticated prefix"))?;
        block
            .verify_global_scope(self.network, &self.chain)
            .map_err(|_| eyre!("wrong Stock consensus scope"))?;
        ensure!(
            Some(block.height()) == verifier.authenticated_height()
                && self.heights.contains(&block.height()),
            "stale or out-of-epoch Stock state"
        );
        match (self.schema, world) {
            (StockStatePolicyV1::World(schema), StockMembershipV1::World(bytes)) => {
                let snapshot = WorldStateSnapshotV1::decode_bounded_canonical(bytes)
                    .map_err(|_| eyre!("invalid Stock snapshot"))?;
                ensure!(snapshot.schema_hash == schema, "wrong Stock World schema");
                snapshot
                    .authenticate(&block)
                    .map_err(|_| eyre!("uncertified Stock World snapshot"))?
                    .verify_table_value("world.replay_game_sessions", &expected_session, session)
                    .map_err(|_| eyre!("game record differs from authenticated World row"))?;
            }
            (StockStatePolicyV1::Keyed(schema), StockMembershipV1::Keyed(witness)) => {
                let position = StateKeyV1 {
                    table: "world.replay_game_sessions".into(),
                    key: expected_session.encode(),
                };
                ensure!(
                    witness.verify(
                        &schema,
                        block.execution().world_state_root.as_ref(),
                        &position,
                        Some(&session.encode())
                    ),
                    "game record differs from authenticated keyed State row"
                );
            }
            _ => return Err(eyre!("wrong Stock State commitment profile")),
        }
        // Both publisher and verifier replay their own selected state. A mirror
        // can supply a witness but cannot supply the expected proof or awards.
        let settlement = if session.phase == GamePhaseV1::Lobby
            || (session.phase == GamePhaseV1::Playing && session.next_tick == 0)
        {
            validate_stock_lobby_v1(session)?;
            None
        } else if session.phase == GamePhaseV1::Cancelled {
            ensure!(
                session
                    .terminal_at_height
                    .is_some_and(|h| h <= block.height()),
                "future Stock refund"
            );
            validate_stock_refund_v1(session)?;
            None
        } else if matches!(
            session.phase,
            GamePhaseV1::Playing
                | GamePhaseV1::SelectingCheckpoint
                | GamePhaseV1::ForcedCommit
                | GamePhaseV1::ForcedReveal
        ) && execution_proofs::derive_stock_settlement_v1(session).is_err()
        {
            recovery::validate_dispute(session)?;
            None
        } else if session.phase == GamePhaseV1::Settled {
            ensure!(
                session
                    .terminal_at_height
                    .is_some_and(|h| h <= block.height()),
                "future Stock result"
            );
            execution_proofs::validate_retained_stock_history_v1(session)
                .map_err(|_| eyre!("Stock award history does not replay"))?;
            None
        } else {
            let (envelope, outcome) = execution_proofs::derive_stock_settlement_v1(session)
                .map_err(|_| eyre!("Stock replay did not yield a valid settlement"))?;
            Some(SettleStockSessionV1::new(
                expected_session,
                envelope,
                outcome,
            ))
        };
        let message = stock_state_witness_v1(
            session,
            block.height(),
            &block.core_hash().0,
            &block.result().0,
            &self.validators,
        );
        Ok(PendingStockReadV1 {
            session,
            block,
            validators: &self.validators,
            trust_profile: if self.taira.is_some() {
                StockTrustProfileV1::TairaTestnet
            } else {
                StockTrustProfileV1::Strict
            },
            last_witness_height: *self.heights.end(),
            settlement,
            message,
        })
    }
}

impl<'a> PendingStockReadV1<'a> {
    /// The domain-separated message for the supplementary validator signatures.
    #[must_use]
    pub const fn witness_message(&self) -> &[u8; 48] {
        &self.message
    }

    /// Require exactly n − f signatures in strictly increasing validator order.
    ///
    /// # Errors
    /// Rejects duplicate slots, signer supersets and every incorrect signature.
    pub fn verify(self, votes: &[(u8, Signature)]) -> Result<VerifiedStockReadV1<'a>> {
        let n = self.validators.len();
        ensure!(
            votes.len() == n - (n - 1) / 3 && votes.windows(2).all(|w| w[0].0 < w[1].0),
            "Stock witness quorum must be exact and ordered"
        );
        for (slot, signature) in votes {
            let key = &self
                .validators
                .get(usize::from(*slot))
                .ok_or_else(|| eyre!("unknown Stock validator slot"))?
                .1;
            ensure!(
                signature.payload().len() == Algorithm::MlDsa.signature_payload_len()
                    && signature.verify(key, &self.message).is_ok(),
                "invalid Stock validator witness"
            );
        }
        Ok(VerifiedStockReadV1 {
            session: self.session,
            block: self.block,
            trust_profile: self.trust_profile,
            last_witness_height: self.last_witness_height,
            settlement: self.settlement,
        })
    }
}

impl VerifiedStockReadV1<'_> {
    /// Return the exact independently verified record for a wallet's native
    /// settlement review. This does not authorize a transaction.
    ///
    /// # Errors
    /// Rejects a lobby, ongoing checkpoint selection or a closed session.
    pub fn settlement_source(&self) -> Result<Vec<u8>> {
        ensure!(
            self.settlement.is_some(),
            "Stock session is already settled"
        );
        Ok(self.session.encode())
    }

    /// Return the authenticated post-settlement source for a separate owner
    /// payout review. Claim amounts must be rechecked by the native adapter.
    ///
    /// # Errors
    /// Rejects a nonterminal record, a future settlement or an empty liability.
    pub fn claim_source(&self) -> Result<Vec<u8>> {
        self.require_claim_source()?;
        Ok(self.session.encode())
    }

    fn require_claim_source(&self) -> Result<()> {
        ensure!(
            ((self.session.phase == GamePhaseV1::Settled
                && self.session.result.is_some()
                && self.session.verification_id.is_some())
                || (self.session.phase == GamePhaseV1::Cancelled
                    && validate_stock_refund_v1(self.session).is_ok()))
                && self
                    .session
                    .terminal_at_height
                    .is_some_and(|height| height > 0 && height <= self.block.height())
                && !self.session.liability.is_zero(),
            "no settled Stock liability"
        );
        Ok(())
    }

    // Authenticated input and output membership, the network, the signature
    // and successful execution are checked together by the finality verifier.
    fn approved_instruction<'tx, T: 'static>(
        &self,
        expected: HashOf<TransactionEntrypoint>,
        committed: &'tx CommittedTransaction,
    ) -> Result<&'tx T> {
        ensure!(
            *committed.entrypoint_hash() == expected,
            "unexpected Stock transaction"
        );
        self.block
            .verify_committed_transaction(&self.session.network_id, committed)
            .map_err(|_| eyre!("Stock transaction did not execute successfully"))?;
        let TransactionEntrypoint::External(tx) = committed.entrypoint() else {
            return Err(eyre!("expected an external Stock transaction"));
        };
        ensure!(
            tx.authority().single_key_algorithm() == Ok(Algorithm::MlDsa),
            "wrong Stock authority"
        );
        let Executable::Instructions(instructions) = tx.instructions() else {
            return Err(eyre!("expected direct Stock instructions"));
        };
        ensure!(instructions.len() == 1, "expected one Stock instruction");
        instructions[0]
            .as_any()
            .downcast_ref::<T>()
            .ok_or_else(|| eyre!("unexpected Stock instruction"))
    }

    /// Confirm the approved payout in the authenticated execution block.
    /// `expected` identifies the wallet-approved intent. Inclusion and the
    /// execution block's actual signature are verified independently.
    /// The fee payer may be anyone. The full outstanding amount must go directly
    /// to the original owner, even when the fee payer is that owner.
    ///
    /// Other slots may also have been paid between the two reads, including in
    /// this block. Their balances may only decrease and their immutable awards
    /// must remain unchanged. We authenticate aggregate liability and the selected
    /// payment, without attributing those other payments to specific transactions.
    ///
    /// # Errors
    /// Rejects stale or foreign state, failed or substituted transactions, changes
    /// to the settled history or receipt, and inconsistent claims or liabilities.
    pub fn verify_claim(
        &self,
        before: &VerifiedStockReadV1<'_>,
        expected: HashOf<TransactionEntrypoint>,
        committed: &CommittedTransaction,
    ) -> Result<()> {
        before.require_claim_source()?;
        ensure!(
            before.block.height() < self.block.height()
                && before.session.network_id == self.session.network_id
                && before.session.session_id == self.session.session_id,
            "expected a later Stock payout on the same network and session"
        );
        let claim = self.approved_instruction::<ClaimGamePayoutV1>(expected, committed)?;
        verify_claim_transition(before.session, self.session, claim)
    }

    /// Check successful inclusion of the approved intent and independently
    /// verify its actual transaction signature and result at the execution height.
    /// Unpaid claims can remain after settlement.
    ///
    /// # Errors
    /// Rejects a different transaction, extra instructions, wrong history, wrong
    /// receipt, an unsuccessful execution or a result from another World cut.
    pub fn verify_settlement(
        &self,
        before: &VerifiedStockReadV1<'_>,
        expected: HashOf<TransactionEntrypoint>,
        committed: &CommittedTransaction,
    ) -> Result<()> {
        let old = before.session;
        let row = self.session;
        let replay = before
            .settlement
            .as_ref()
            .ok_or_else(|| eyre!("no Stock settlement was authorized from this source"))?;
        let settle = self.approved_instruction::<SettleStockSessionV1>(expected, committed)?;
        ensure!(
            settle.session_id == replay.session_id
                && settle.proof == replay.proof
                && settle.outcome == replay.outcome,
            "committed Stock settlement differs from the original replay"
        );
        ensure!(
            self.settlement.is_none()
                && row.terminal_at_height == Some(self.block.height())
                && before.block.height() < self.block.height()
                && row.revision > old.revision,
            "wrong terminal Stock state"
        );
        // prepare() has replayed the new row, including its exact receipt,
        // original awards and remaining liability. Other transactions in this
        // block can already have paid some of these claims.
        let mut successor = old.clone();
        successor.phase = GamePhaseV1::Settled;
        successor.terminal_at_height = Some(self.block.height());
        successor.verification_id = row.verification_id;
        successor.result = Some(replay.outcome.clone());
        successor.revision = row.revision;
        successor.liability.clone_from(&row.liability);
        successor.payout_claims.clone_from(&row.payout_claims);
        ensure!(
            &successor == row,
            "Stock settlement changed the approved history"
        );
        Ok(())
    }
}

fn verify_claim_transition(
    old: &ReplayGameSessionV1,
    row: &ReplayGameSessionV1,
    claim: &ClaimGamePayoutV1,
) -> Result<()> {
    let count = old.participants.len();
    ensure!(
        ((2..=8).contains(&count)
            || (count == 1
                && old.phase == GamePhaseV1::Cancelled
                && validate_stock_refund_v1(old).is_ok()))
            && old.manifest.payout_policy == GamePayoutPolicyV1::EqualWinnersOrRefund
            && old.stake.scale() <= old.payout_scale
            && !old.stake.is_zero()
            && old.session_id == claim.session_id
            && !claim.amount.is_zero(),
        "invalid Stock payout terms"
    );
    let owner = old
        .participants
        .get(usize::from(claim.slot))
        .ok_or_else(|| eyre!("unknown Stock owner slot"))?;
    ensure!(
        claim.destination == owner.account
            && claim.destination != old.custody
            && owner.account.single_key_algorithm() == Ok(Algorithm::MlDsa),
        "Stock payment must go to the original ML-DSA owner"
    );
    let slots = match &old.result {
        Some(outcome) if !outcome.winner_slots.is_empty() => outcome.winner_slots.clone(),
        Some(_) => (0..count as u8).collect(),
        None if old.phase == GamePhaseV1::Cancelled => vec![0],
        None => return Err(eyre!("missing Stock result")),
    };
    ensure!(
        slots.len() == old.payout_claims.len()
            && slots.len() == row.payout_claims.len()
            && slots.windows(2).all(|pair| pair[0] < pair[1])
            && slots.iter().all(|slot| usize::from(*slot) < count)
            && slots.contains(&claim.slot),
        "Stock claims do not match the original recipients"
    );
    let pool = (0..count)
        .try_fold(Quantity::zero(), |sum, _| sum.checked_add(&old.stake))
        .map_err(|_| eyre!("Stock pool overflow"))?;
    let awards =
        game_winner_amounts_v1(&pool, slots.len(), old.payout_scale).map_err(|e| eyre!(e))?;
    // Build the only permitted successor by retaining every original field,
    // including the terminal result, receipt, custody and exact roster.
    let mut expected = old.clone();
    let mut previous_total = Quantity::zero();
    let mut outstanding = Quantity::zero();
    let mut changed = 0_u64;
    for (index, (slot, award)) in slots.into_iter().zip(awards).enumerate() {
        let prior = &mut expected.payout_claims[index];
        let remaining = &row.payout_claims[index].remaining;
        ensure!(
            prior.slot == slot
                && prior.amount == award
                && prior.remaining <= award
                && remaining <= &prior.remaining,
            "invalid Stock payout row"
        );
        if slot == claim.slot {
            ensure!(
                prior.remaining == claim.amount && remaining.is_zero(),
                "Stock payment must exhaust the exact reviewed balance"
            );
        }
        previous_total = previous_total
            .checked_add(&prior.remaining)
            .map_err(|_| eyre!("Stock source liability overflow"))?;
        outstanding = outstanding
            .checked_add(remaining)
            .map_err(|_| eyre!("Stock payout liability overflow"))?;
        if remaining != &prior.remaining {
            changed += 1;
            prior.remaining.clone_from(remaining);
        }
    }
    // Every payment advances the revision. Multiple partial payments can
    // account for extra revisions only when another slot also changed.
    let revisions = row
        .revision
        .checked_sub(old.revision)
        .ok_or_else(|| eyre!("Stock payout revision regressed"))?;
    ensure!(
        previous_total == old.liability && revisions >= changed && (changed > 1 || revisions == 1),
        "inconsistent Stock source liability or payout revision"
    );
    expected.revision = row.revision;
    expected.liability = outstanding;
    ensure!(
        &expected == row,
        "Stock payout changed the settlement or its outstanding liability"
    );
    Ok(())
}

#[cfg(test)]
#[path = "stock_tests.rs"]
mod tests;
