//! Reconciliation of the payout ledger against finalized treasury transactions.
//!
//! The ledger supplies transaction hashes only. Every sender, amount, recipient and result comes
//! from a block whose finality this process verified itself. The report also covers what the ledger
//! does not name: every transaction that a treasury signed in the verified range, and the total that
//! each beneficiary received from a treasury through any transaction, contract or trigger.
use super::reward_chain::{
    AssetTotals, FinalizedPayment, RewardChainArgs, RewardHistory, add_transfer, asset_transfer,
};
use super::reward_submission::{DispatchOutcome, TransactionHash};
use super::*;
use eyre::ensure;
use iroha_data_model::NetworkId;
use sorafs_orchestrator::treasury::ExpectedTransfer;

/// Match every recorded payout and credit to a finalized treasury transaction.
#[derive(clap::Args, Debug)]
pub struct IncentivesServiceReconcileArgs {
    /// Path to the persisted incentives state JSON.
    #[arg(long, value_name = "PATH")]
    pub state: PathBuf,
    /// Verified part of the chain.
    #[command(flatten)]
    pub chain: RewardChainArgs,
    /// Hash of a payment made outside this ledger: an exported transfer, a dispute credit or the
    /// replacement for a submission that paid nothing.
    #[arg(long, value_name = "HASH")]
    pub external_transaction: Vec<String>,
    /// Report output and verification.
    #[command(flatten)]
    pub report: RewardReportArgs,
    /// Emit pretty JSON instead of a compact payload.
    ///
    /// Ignored when `--output-format json` is used.
    #[arg(long, default_value_t = false)]
    pub pretty: bool,
}

#[derive(Debug, norito::json::JsonSerialize)]
struct ReconciledTransfer {
    relay_id: String,
    epoch: u32,
    dispute_id: Option<DisputeId>,
    amount: Quantity,
    /// Finalized transaction that made the transfer. Absent while the transfer is missing.
    transaction: Option<String>,
    block_height: Option<u64>,
}

#[derive(Debug, norito::json::JsonSerialize)]
struct ReconciledTransaction {
    transaction: String,
    /// `submission`, `external` or `unlisted`.
    source: String,
    /// `matched`, `mismatched`, `refused`, `not_finalized`, `expired` or `unrelated`.
    outcome: String,
    block_height: Option<u64>,
}

#[derive(Debug, norito::json::JsonSerialize)]
struct UnexpectedInstruction {
    transaction: String,
    index: u64,
}

/// Beneficiary that got more from a treasury than the settled transfers add up to.
#[derive(Debug, norito::json::JsonSerialize)]
struct Overpayment {
    beneficiary: String,
    asset_definition: String,
    settled: Quantity,
    received: Quantity,
}

#[derive(Debug, norito::json::JsonSerialize)]
struct ReconciliationReport {
    kind: String,
    clean: bool,
    tool_version: String,
    network_id: String,
    ledger_blake3: String,
    checkpoint_blake3: String,
    /// The report covers exactly these blocks.
    first_height: u64,
    last_height: u64,
    last_block_time_ms: u64,
    expected_transfers: u64,
    missing_transfers: u64,
    expected_total: Quantity,
    settled_total: Quantity,
    transfers: Vec<ReconciledTransfer>,
    transactions: Vec<ReconciledTransaction>,
    /// Instructions of an external or unlisted transaction that the ledger does not explain.
    unexpected_instructions: Vec<UnexpectedInstruction>,
    overpayments: Vec<Overpayment>,
}

/// Payments found so far, next to the transfer list they settle.
pub(super) struct Matcher {
    /// Everyone who has a payout in the ledger, including payouts of zero.
    beneficiaries: BTreeSet<AccountId>,
    expected: Vec<ExpectedTransfer>,
    settled: Vec<Option<(TransactionHash, u64)>>,
    transactions: Vec<ReconciledTransaction>,
    unexpected: Vec<UnexpectedInstruction>,
    overpayments: Vec<Overpayment>,
    /// The ledger accounts for every payment that the blocks show, and no submission is open.
    explained: bool,
}

impl Matcher {
    /// Every payment is explained and every recorded transfer was made.
    fn clean(&self) -> bool {
        self.explained && self.settled.iter().all(Option::is_some)
    }

    /// Recorded transfers that no payment made.
    ///
    /// # Errors
    /// Refuses when the blocks show a payment that the ledger does not explain, because it may
    /// have paid one of them.
    pub(super) fn missing(&self) -> Result<impl Iterator<Item = &ExpectedTransfer>> {
        ensure!(
            self.explained,
            "the verified blocks show more than missing transfers. Run `service reconcile` with \
             the same options and explain every other entry first"
        );
        Ok(self
            .expected
            .iter()
            .zip(&self.settled)
            .filter(|(_, payment)| payment.is_none())
            .map(|(entry, _)| entry))
    }

    fn note(
        &mut self,
        hash: TransactionHash,
        source: &str,
        outcome: &str,
        payment: Option<&FinalizedPayment>,
    ) {
        self.transactions.push(ReconciledTransaction {
            transaction: hash.to_string(),
            source: source.to_owned(),
            outcome: outcome.to_owned(),
            block_height: payment.map(|payment| payment.height),
        });
    }

    /// A submission must hold exactly the transfers of its ledger rows, in order.
    fn submission(
        &mut self,
        state: &IncentivesState,
        record: &SubmissionRecord,
        history: &RewardHistory,
    ) -> Result<()> {
        let hash = record.hash()?;
        let Some(payment) = history.payments.get(&hash) else {
            // A submission that is in no block is closed only when no later block can hold it.
            // `Applied` and `Rejected` name a block, so its absence contradicts them.
            let closed = !matches!(
                record.outcome,
                DispatchOutcome::Applied | DispatchOutcome::Rejected
            ) && history.outcome(record).is_ok();
            self.explained &= closed;
            let outcome = if closed { "expired" } else { "not_finalized" };
            self.note(hash, "submission", outcome, None);
            return Ok(());
        };
        if !payment.applied {
            self.note(hash, "submission", "refused", Some(payment));
            return Ok(());
        }
        let mut rows = Vec::new();
        for row in record
            .rows(state)?
            .iter()
            .filter(|row| !row.is_zero_amount())
        {
            rows.push(
                self.expected
                    .iter()
                    .position(|entry| {
                        entry.dispute_id.is_none()
                            && (entry.relay_id, entry.epoch) == (row.relay_id, row.epoch)
                    })
                    .ok_or_else(|| eyre!("submitted payout is missing from the ledger"))?,
            );
        }
        let exact = payment.instructions.as_ref().is_some_and(|instructions| {
            instructions.len() == rows.len()
                && instructions.iter().zip(&rows).all(|(actual, &index)| {
                    let expected = &self.expected[index].transfer;
                    self.settled[index].is_none()
                        && actual == expected
                        && debits(expected, &payment.authority)
                })
        });
        self.explained &= exact;
        if exact {
            for index in rows {
                self.settled[index] = Some((hash, payment.height));
            }
        }
        let outcome = if exact { "matched" } else { "mismatched" };
        self.note(hash, "submission", outcome, Some(payment));
        Ok(())
    }

    /// An external payment settles any open transfers that it contains exactly.
    fn external(&mut self, hash: TransactionHash, payment: Option<&FinalizedPayment>) {
        let outcome = match payment {
            None => "not_finalized",
            Some(payment) if !payment.applied => "refused",
            Some(payment) => {
                let unexpected = self.unexpected.len();
                let instructions = payment.instructions.as_deref().unwrap_or_default();
                for (index, instruction) in (0_u64..).zip(instructions) {
                    let open =
                        self.expected
                            .iter()
                            .zip(&self.settled)
                            .position(|(entry, settled)| {
                                settled.is_none()
                                    && &entry.transfer == instruction
                                    && debits(instruction, &payment.authority)
                            });
                    match open {
                        Some(open) => self.settled[open] = Some((hash, payment.height)),
                        None => self.unexpected.push(UnexpectedInstruction {
                            transaction: hash.to_string(),
                            index,
                        }),
                    }
                }
                if instructions.is_empty() || self.unexpected.len() != unexpected {
                    "mismatched"
                } else {
                    "matched"
                }
            }
        };
        self.explained &= outcome == "matched";
        self.note(hash, "external", outcome, payment);
    }

    /// Any other treasury transaction is clean only when it visibly pays nobody of this ledger.
    /// A contract call or another instruction can move funds in ways that this report cannot see.
    fn unlisted(&mut self, hash: TransactionHash, payment: &FinalizedPayment) {
        let outcome = if !payment.applied {
            "refused"
        } else if let Some(instructions) = &payment.instructions {
            let unexpected = self.unexpected.len();
            for (index, instruction) in (0_u64..).zip(instructions) {
                if !self.is_unrelated(instruction) {
                    self.unexpected.push(UnexpectedInstruction {
                        transaction: hash.to_string(),
                        index,
                    });
                }
            }
            if self.unexpected.len() == unexpected {
                "unrelated"
            } else {
                "mismatched"
            }
        } else {
            "mismatched"
        };
        self.explained &= outcome != "mismatched";
        self.note(hash, "unlisted", outcome, Some(payment));
    }

    /// `true` for an asset transfer to somebody who has no payout in this ledger.
    fn is_unrelated(&self, instruction: &InstructionBox) -> bool {
        asset_transfer(instruction)
            .is_some_and(|transfer| !self.beneficiaries.contains(transfer.destination()))
    }

    /// Compare the certified totals of each beneficiary with the settled transfers. This finds a
    /// payment that no treasury signature shows, such as a transfer by a contract or a delegate.
    fn totals(&mut self, received: &AssetTotals) -> Result<()> {
        let mut settled = AssetTotals::new();
        for (entry, _) in self
            .expected
            .iter()
            .zip(&self.settled)
            .filter(|(_, payment)| payment.is_some())
        {
            if let Some(transfer) = asset_transfer(&entry.transfer) {
                let asset = transfer.source().definition();
                add_transfer(&mut settled, transfer.destination(), asset, &entry.amount)?;
            }
        }
        for (key, received) in received {
            let settled = settled.get(key).cloned().unwrap_or_else(Quantity::zero);
            let (beneficiary, asset) = key;
            if self.beneficiaries.contains(beneficiary) && *received > settled {
                self.explained = false;
                self.overpayments.push(Overpayment {
                    beneficiary: beneficiary.to_string(),
                    asset_definition: asset.to_string(),
                    settled,
                    received: received.clone(),
                });
            }
        }
        Ok(())
    }
}

fn debits(instruction: &InstructionBox, authority: &AccountId) -> bool {
    asset_transfer(instruction).is_some_and(|transfer| transfer.source().account() == authority)
}

/// Compare the ledger with the treasury transactions of the verified blocks.
pub(super) fn reconcile(
    state: &IncentivesState,
    external: &[TransactionHash],
    history: &RewardHistory,
) -> Result<Matcher> {
    let expected = accounting_service(state)?.expected_transfers()?;
    let mut matcher = Matcher {
        beneficiaries: state
            .payouts
            .iter()
            .map(|payout| payout.beneficiary.clone())
            .collect(),
        settled: vec![None; expected.len()],
        expected,
        transactions: Vec::new(),
        unexpected: Vec::new(),
        overpayments: Vec::new(),
        explained: true,
    };
    for record in &state.submissions {
        matcher.submission(state, record, history)?;
    }
    for hash in external {
        matcher.external(*hash, history.payments.get(hash));
    }
    for (hash, payment) in &history.payments {
        if !history.listed.contains(hash) {
            matcher.unlisted(*hash, payment);
        }
    }
    matcher.totals(&history.received)?;
    Ok(matcher)
}

/// Parse the hashes of external payments, and add those of the submissions to look for them all.
pub(super) fn listed_transactions(
    state: &IncentivesState,
    external: &[String],
) -> Result<(Vec<TransactionHash>, BTreeSet<TransactionHash>)> {
    let external = external
        .iter()
        .map(|hash| {
            hash.parse()
                .map_err(|_| eyre!("invalid --external-transaction hash `{hash}`"))
        })
        .collect::<Result<Vec<TransactionHash>>>()?;
    let mut listed = state
        .submissions
        .iter()
        .map(SubmissionRecord::hash)
        .collect::<Result<BTreeSet<_>>>()?;
    for hash in &external {
        ensure!(
            listed.insert(*hash),
            "transaction {hash} is listed twice or already belongs to a submission"
        );
    }
    Ok((external, listed))
}

impl Run for IncentivesServiceReconcileArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let ledger = read_state_bytes(&self.state)?;
        let state = parse_incentives_state_snapshot(&ledger)?;
        let (external, listed) = listed_transactions(&state, &self.external_transaction)?;
        let history = self.chain.read(context, &state, listed)?;
        let matcher = reconcile(&state, &external, &history)?;
        let report = build_report(
            matcher,
            &history,
            self.report.tool_version()?,
            context.config().network_id,
            &ledger,
            self.chain.checkpoint_blake3,
        )?;
        self.report
            .finish(context, &report, report.clean, self.pretty)
    }
}

fn build_report(
    matcher: Matcher,
    history: &RewardHistory,
    tool_version: String,
    network_id: NetworkId,
    ledger: &[u8],
    checkpoint_blake3: String,
) -> Result<ReconciliationReport> {
    let clean = matcher.clean();
    let (mut expected_total, mut settled_total) = (Quantity::zero(), Quantity::zero());
    let mut transfers = Vec::with_capacity(matcher.expected.len());
    for (entry, settled) in matcher.expected.into_iter().zip(&matcher.settled) {
        expected_total = expected_total.checked_add(&entry.amount)?;
        if settled.is_some() {
            settled_total = settled_total.checked_add(&entry.amount)?;
        }
        transfers.push(ReconciledTransfer {
            relay_id: relay_id_to_hex(entry.relay_id),
            epoch: entry.epoch,
            dispute_id: entry.dispute_id,
            amount: entry.amount,
            transaction: settled.map(|(hash, _)| hash.to_string()),
            block_height: settled.map(|(_, height)| height),
        });
    }
    Ok(ReconciliationReport {
        kind: reward_report::RECONCILIATION_KIND.to_owned(),
        clean,
        tool_version,
        network_id: network_id.to_string(),
        ledger_blake3: blake3::hash(ledger).to_hex().to_string(),
        checkpoint_blake3,
        first_height: history.first_height,
        last_height: history.last_height,
        last_block_time_ms: history.last_time_ms,
        expected_transfers: transfers.len() as u64,
        missing_transfers: matcher
            .settled
            .iter()
            .filter(|settled| settled.is_none())
            .count() as u64,
        expected_total,
        settled_total,
        transfers,
        transactions: matcher.transactions,
        unexpected_instructions: matcher.unexpected,
        overpayments: matcher.overpayments,
    })
}

#[cfg(test)]
mod tests {
    use super::super::reward_chain::fixture::{Chain, treasury};
    use super::*;
    use crate::commands::sorafs::tests::{
        incentives_submission_fixture, sample_account_id, sample_account_key,
    };
    use iroha_data_model::{
        Level,
        isi::Log,
        transaction::{Executable, ExecutableBatchItem},
    };

    fn transfers(state: &IncentivesState) -> Vec<InstructionBox> {
        state
            .payouts
            .iter()
            .map(|payout| state.payout_transfer(payout).unwrap())
            .collect()
    }

    /// Record the transaction as authorized at the trusted checkpoint and signed for the next block.
    fn submitted(
        state: &mut IncentivesState,
        chain: &Chain,
        hash: TransactionHash,
        outcome: DispatchOutcome,
    ) {
        state.submissions.push(SubmissionRecord {
            transaction_hash: hash.to_string(),
            first_payout: 0,
            end_payout: state.payouts.len() as u64,
            authorized_height: chain.trusted.checkpoint().height(),
            expires_at_ms: chain.time_ms(),
            outcome,
        });
    }

    fn never_sent() -> TransactionHash {
        HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"never sent"))
    }

    /// Reconcile with everything that the command would list for this ledger.
    fn check(state: &IncentivesState, external: &[TransactionHash], chain: &Chain) -> Matcher {
        let mut listed = external.to_vec();
        listed.extend(
            state
                .submissions
                .iter()
                .map(|record| record.hash().unwrap()),
        );
        reconcile(state, external, &chain.read(&listed).unwrap()).unwrap()
    }

    fn outcomes(matcher: &Matcher) -> Vec<(&str, &str)> {
        matcher
            .transactions
            .iter()
            .map(|transaction| (transaction.source.as_str(), transaction.outcome.as_str()))
            .collect()
    }

    #[test]
    fn incentives_reconcile_settles_a_submission_from_its_finalized_block() {
        let mut state = incentives_submission_fixture();
        let mut chain = Chain::new();
        let hash = chain.pay(&treasury(), transfers(&state), true);
        // The outcome saved by the CLI plays no part when a block holds the transaction.
        submitted(&mut state, &chain, hash, DispatchOutcome::Unresolved);
        let history = chain.read(&[hash]).unwrap();
        let matcher = reconcile(&state, &[], &history).unwrap();
        assert!(matcher.clean());
        let report = build_report(
            matcher,
            &history,
            "test".into(),
            chain.native.network_id(),
            b"ledger",
            "checkpoint".into(),
        )
        .unwrap();
        assert!(report.clean);
        assert_eq!(
            (report.expected_transfers, report.missing_transfers),
            (2, 0)
        );
        assert_eq!((report.first_height, report.last_height), (3, 3));
        assert_eq!(report.last_block_time_ms, chain.time_ms());
        assert_eq!(report.expected_total, Quantity::from(200_u32));
        assert_eq!(report.settled_total, Quantity::from(200_u32));
        assert!(report.overpayments.is_empty());
        assert!(report.transfers.iter().all(|transfer| {
            transfer.transaction == Some(hash.to_string()) && transfer.block_height == Some(3)
        }));
    }

    #[test]
    fn incentives_reconcile_reports_changed_refused_and_absent_submissions() {
        let fixture = incentives_submission_fixture();
        let mut wrong = fixture.payouts[1].clone();
        wrong.payout_amount = 99_u32.into();
        let mut short = transfers(&fixture);
        short.pop();
        let mut changed = short.clone();
        changed.push(fixture.payout_transfer(&wrong).unwrap());
        for (instructions, applied, outcome) in [
            (changed, true, "mismatched"),
            (short, true, "mismatched"),
            (transfers(&fixture), false, "refused"),
        ] {
            let mut state = fixture.clone();
            let mut chain = Chain::new();
            let hash = chain.pay(&treasury(), instructions, applied);
            // A recorded `Applied` cannot replace the finalized result.
            submitted(&mut state, &chain, hash, DispatchOutcome::Applied);
            let matcher = check(&state, &[], &chain);
            assert!(!matcher.clean());
            assert_eq!(outcomes(&matcher), [("submission", outcome)]);
            assert!(matcher.settled.iter().all(Option::is_none));
        }
        let mut state = fixture;
        let mut chain = Chain::new();
        submitted(&mut state, &chain, never_sent(), DispatchOutcome::Applied);
        chain.idle();
        let matcher = check(&state, &[], &chain);
        assert!(!matcher.clean());
        assert_eq!(outcomes(&matcher), [("submission", "not_finalized")]);
    }

    #[test]
    fn incentives_reconcile_matches_each_external_transfer_once() {
        let state = incentives_submission_fixture();
        let owed = transfers(&state);
        let mut chain = Chain::new();
        // The two payouts are equal, so one payment must not settle both.
        let first = chain.pay(&treasury(), vec![owed[0].clone()], true);
        let matcher = check(&state, &[first], &chain);
        assert!(!matcher.clean());
        assert_eq!(matcher.settled.iter().flatten().count(), 1);

        let second = chain.pay(&treasury(), vec![owed[1].clone()], true);
        assert!(check(&state, &[first, second], &chain).clean());

        // A third equal transfer is a double payment.
        let third = chain.pay(&treasury(), vec![owed[1].clone()], true);
        let matcher = check(&state, &[first, second, third], &chain);
        assert!(!matcher.clean());
        assert_eq!(
            outcomes(&matcher),
            [
                ("external", "matched"),
                ("external", "matched"),
                ("external", "mismatched")
            ]
        );
        assert_eq!(matcher.unexpected.len(), 1);

        // Only the treasury's own signature settles a treasury transfer.
        let mut chain = Chain::new();
        let foreign = chain.pay(&sample_account_key("other"), owed, true);
        let matcher = check(&state, &[foreign], &chain);
        assert!(!matcher.clean());
        assert_eq!(matcher.unexpected.len(), 2);
    }

    /// The operator lists one of two payments. The report must still show the other one.
    #[test]
    fn incentives_reconcile_finds_unlisted_treasury_transactions() {
        let state = incentives_submission_fixture();
        let paid = |chain: &mut Chain| chain.pay(&treasury(), transfers(&state), true);
        let beneficiary = &state.payouts[0];
        let mut other_amount = beneficiary.clone();
        other_amount.payout_amount = 1_u32.into();
        let mut elsewhere = beneficiary.clone();
        elsewhere.beneficiary = sample_account_id("other");
        let batch = Executable::Batch(
            transfers(&state)
                .into_iter()
                .map(ExecutableBatchItem::Instruction)
                .collect(),
        );
        let other_amount = vec![state.payout_transfer(&other_amount).unwrap()];
        let elsewhere = vec![state.payout_transfer(&elsewhere).unwrap()];
        for (executable, moved, outcome, instructions) in [
            // The same list signed twice.
            (
                Executable::from(transfers(&state)),
                transfers(&state),
                "mismatched",
                2,
            ),
            // Another amount for the same relay.
            (
                Executable::from(other_amount.clone()),
                other_amount,
                "mismatched",
                1,
            ),
            // The signature shows no plain payment here.
            (batch, transfers(&state), "mismatched", 0),
            (
                Executable::from([Log::new(Level::INFO, "treasury".into())]),
                Vec::new(),
                "mismatched",
                1,
            ),
            // Harmless, but still in the report.
            (
                Executable::from(elsewhere.clone()),
                elsewhere,
                "unrelated",
                0,
            ),
            (
                Executable::from(transfers(&state)),
                Vec::new(),
                "refused",
                0,
            ),
        ] {
            let mut chain = Chain::new();
            let listed = paid(&mut chain);
            chain.include(&treasury(), executable, outcome != "refused", &moved);
            let matcher = check(&state, &[listed], &chain);
            assert!(matcher.settled.iter().all(Option::is_some));
            assert_eq!(
                outcomes(&matcher),
                [("external", "matched"), ("unlisted", outcome)]
            );
            assert_eq!(matcher.unexpected.len(), instructions);
            assert_eq!(matcher.clean(), outcome != "mismatched");
            let pays_twice = moved
                .iter()
                .filter_map(asset_transfer)
                .any(|transfer| transfer.destination() == &beneficiary.beneficiary);
            assert_eq!(matcher.overpayments.len(), usize::from(pays_twice));
        }

        // A relay that earned nothing must not receive anything either.
        let mut idle = state.clone();
        for payout in &mut idle.payouts {
            payout.payout_amount = Quantity::zero();
        }
        let mut chain = Chain::new();
        chain.idle();
        assert!(check(&idle, &[], &chain).clean());
        paid(&mut chain);
        let matcher = check(&idle, &[], &chain);
        assert!(!matcher.clean());
        assert_eq!(outcomes(&matcher), [("unlisted", "mismatched")]);
    }

    /// A contract or a delegate moves treasury funds without the signature of the treasury.
    #[test]
    fn incentives_reconcile_finds_payments_that_the_treasury_did_not_sign() {
        let state = incentives_submission_fixture();
        let mut elsewhere = state.payouts[0].clone();
        elsewhere.beneficiary = sample_account_id("other");
        for (moved, clean) in [
            (transfers(&state).remove(0), false),
            (state.payout_transfer(&elsewhere).unwrap(), true),
        ] {
            let mut chain = Chain::new();
            let paid = chain.pay(&treasury(), transfers(&state), true);
            let call = Executable::from([Log::new(Level::INFO, "call".into())]);
            chain.include(&sample_account_key("caller"), call, true, &[moved]);
            let matcher = check(&state, &[paid], &chain);
            assert_eq!(matcher.clean(), clean);
            assert_eq!(outcomes(&matcher), [("external", "matched")]);
            let overpaid: Vec<_> = matcher
                .overpayments
                .iter()
                .map(|entry| (entry.settled.clone(), entry.received.clone()))
                .collect();
            let expected = (Quantity::from(200_u32), Quantity::from(300_u32));
            assert_eq!(overpaid, if clean { vec![] } else { vec![expected] });
        }
    }

    #[test]
    fn incentives_reconcile_closes_an_absent_submission_only_with_proof() {
        let fixture = incentives_submission_fixture();
        for (outcome, clean) in [
            // The verified blocks alone decide. A lost result does not block the report.
            (DispatchOutcome::Unresolved, true),
            (DispatchOutcome::Confirmed, true),
            (DispatchOutcome::NotDispatched, true),
            (DispatchOutcome::Expired, true),
            // These results name a block, and no block holds this transaction.
            (DispatchOutcome::Rejected, false),
            (DispatchOutcome::Applied, false),
        ] {
            let mut state = fixture.clone();
            let mut chain = Chain::new();
            submitted(&mut state, &chain, never_sent(), outcome);
            let paid = chain.pay(&treasury(), transfers(&fixture), true);
            let matcher = check(&state, &[paid], &chain);
            assert!(matcher.settled.iter().all(Option::is_some));
            assert_eq!(matcher.clean(), clean, "{outcome:?}");

            // The transaction could still follow while its signature is valid.
            state.submissions[0].expires_at_ms = chain.time_ms();
            let matcher = check(&state, &[paid], &chain);
            assert!(!matcher.clean(), "{outcome:?}");
            assert_eq!(outcomes(&matcher)[0], ("submission", "not_finalized"));
        }
    }

    /// Dead submission, printed transfers, external payment, clean report, then a second payment.
    #[test]
    fn incentives_reconcile_accepts_one_payment_of_a_dead_submission() {
        let mut state = incentives_submission_fixture();
        let mut chain = Chain::new();
        let refused = chain.pay(&treasury(), transfers(&state), false);
        submitted(&mut state, &chain, refused, DispatchOutcome::Rejected);
        let matcher = check(&state, &[], &chain);
        assert!(!matcher.clean());
        assert_eq!(matcher.missing().unwrap().count(), 2);

        let paid = chain.pay(&treasury(), transfers(&state), true);
        let matcher = check(&state, &[paid], &chain);
        assert!(matcher.clean());
        assert_eq!(
            outcomes(&matcher),
            [("submission", "refused"), ("external", "matched")]
        );

        assert_eq!(matcher.missing().unwrap().count(), 0);

        // Paying again is found, whether or not the operator lists it.
        let again = chain.pay(&treasury(), transfers(&state), true);
        for (external, source) in [(vec![paid], "unlisted"), (vec![paid, again], "external")] {
            let matcher = check(&state, &external, &chain);
            assert!(!matcher.clean());
            assert_eq!(outcomes(&matcher)[2], (source, "mismatched"));
            assert!(matcher.missing().is_err());
            assert_eq!(matcher.unexpected.len(), 2);
        }
    }
}
