//! Transfers that the ledger records and that no finalized payment made.
//!
//! A recorded payout can stay unpaid: its submission was refused or never sent, or its exported file
//! was lost. The ledger cannot tell whether such a transfer was paid, so this list comes from
//! verified blocks, by the rules of `reconcile`. Printing it records nothing.
use super::reward_chain::{RewardChainArgs, RewardHistory};
use super::reward_reconcile::{listed_transactions, reconcile};
use super::reward_submission::{TransactionHash, now_ms};
use super::*;
use eyre::ensure;

/// Largest age of the last verified block when the command starts. A payment in a later block is
/// not visible to the command.
const MAX_TIP_AGE_MS: u64 = 5 * 60 * 1_000;

/// Printed next to the list, which itself has to stay plain JSON.
const NOTICE: &str = "\
These transfers are owed: no verified block pays them. A payment that was signed and is not in a \
block yet does not show here. Before you pay, delete every exported file and unsent payment for \
the same entries, because this list replaces them. Pay it once: pass it to `iroha tx prepare \
--journal DIR`, then run `iroha tx submit --journal DIR`. Pass the transaction hash to `service \
reconcile --external-transaction`. Never pay an older list. Print a new one instead.";

/// Print the recorded transfers that no payment in the verified blocks made.
///
/// The output is the JSON instruction list that `iroha tx prepare --journal DIR` reads from its
/// standard input. Printing the list records nothing.
#[derive(Debug, clap::Args)]
pub struct IncentivesServiceOwedTransfersArgs {
    /// Independently obtained Parliament approval for the exact reward budget and routes.
    #[arg(long, value_name = "HEX")]
    pub approved_budget: String,
    /// Operator-owned incentives ledger.
    #[arg(long, value_name = "PATH")]
    pub state: PathBuf,
    /// Verified part of the chain.
    #[command(flatten)]
    pub chain: RewardChainArgs,
    /// Hash of a payment made outside this ledger, as for `reconcile`.
    #[arg(long, value_name = "HASH")]
    pub external_transaction: Vec<String>,
}

impl Run for IncentivesServiceOwedTransfersArgs {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        let started_ms = now_ms()?;
        let budget = parse_approved_budget(&self.approved_budget)?;
        let state = load_settled_files(&self.state, budget)?;
        let (external, listed) = listed_transactions(&state, &self.external_transaction)?;
        let history = self.chain.read(context, &state, listed)?;
        // The ledger stayed unlocked while the chain was read, so `halt` never had to wait. A
        // payment that was submitted meanwhile is not in `listed` and refuses the list.
        let _state_lock = reward_exports::lock_state_blocking(&self.state)?;
        let state = load_settled_files(&self.state, budget)?;
        context.print_data(&owed_transfers(&state, &external, &history, started_ms)?)?;
        eprintln!("{NOTICE}");
        Ok(())
    }
}

/// Load a ledger that may issue payments and owes no file. Nothing is written.
fn load_settled_files(path: &Path, approved_budget: [u8; 32]) -> Result<IncentivesState> {
    let state = load_incentives_state(path)?;
    state.require_running()?;
    build_payout_service(&state, approved_budget)?;
    ensure!(
        state.pending_files.is_empty() && state.pending_exports.is_none(),
        "an interrupted command still has to write its files, which can pay the same transfers. \
         Run that command again first"
    );
    Ok(state)
}

/// Every condition that could hide an earlier payment refuses the whole list, because a transfer
/// that is listed by mistake is paid twice.
fn owed_transfers(
    state: &IncentivesState,
    external: &[TransactionHash],
    history: &RewardHistory,
    started_ms: u64,
) -> Result<Vec<InstructionBox>> {
    ensure!(
        history.last_time_ms.saturating_add(MAX_TIP_AGE_MS) >= started_ms,
        "block {} was created at {} ms, which leaves room for a later payment. Set \
         --through-height to the current height; an idle network needs a new block first",
        history.last_height,
        history.last_time_ms
    );
    // Equal transfers are interchangeable. A payment of any older epoch that the range misses
    // could therefore make a paid transfer look missing.
    let first_epoch_end = state.first_epoch_end_ms()?;
    ensure!(
        history.checkpoint_time_ms <= first_epoch_end,
        "a payment can be older than the trusted checkpoint, which is from {} ms. Use a checkpoint \
         that is not newer than the end of the first recorded epoch, {first_epoch_end} ms",
        history.checkpoint_time_ms
    );
    let owed: Vec<_> = reconcile(state, external, history)?
        .missing()?
        .map(|entry| entry.transfer.clone())
        .collect();
    ensure!(
        !owed.is_empty(),
        "no transfer is missing: blocks {} to {} hold every recorded payment",
        history.first_height,
        history.last_height
    );
    Ok(owed)
}

#[cfg(test)]
mod tests {
    use super::super::reward_chain::fixture::{Chain, treasury};
    use super::super::reward_state::HaltRecord;
    use super::super::reward_submission::DispatchOutcome;
    use super::*;
    use crate::commands::sorafs::tests::{
        TestContext, incentives_submission_fixture, sample_account_key, sample_budget_id,
    };
    use iroha_data_model::{
        Level, isi::Log, testing::native_finality::NativeFinalityFixture, transaction::Executable,
    };

    fn transfers(state: &IncentivesState) -> Vec<InstructionBox> {
        state
            .payouts
            .iter()
            .map(|payout| state.payout_transfer(payout).unwrap())
            .collect()
    }

    /// Print the list right after the last block, with everything that the command would look for.
    fn print(
        state: &IncentivesState,
        external: &[TransactionHash],
        chain: &Chain,
    ) -> Result<Vec<InstructionBox>> {
        let external: Vec<_> = external.iter().map(ToString::to_string).collect();
        let (external, listed) = listed_transactions(state, &external)?;
        let history = chain.read(&listed.into_iter().collect::<Vec<_>>())?;
        owed_transfers(state, &external, &history, chain.time_ms())
    }

    #[test]
    fn incentives_owed_transfers_are_the_unpaid_part_of_the_ledger() {
        let state = incentives_submission_fixture();
        let owed = transfers(&state);
        let mut chain = Chain::new();
        chain.idle();
        // Recorded without a payment, or the exported files were lost.
        assert_eq!(print(&state, &[], &chain).unwrap(), owed);

        let first = chain.pay(&treasury(), vec![owed[0].clone()], true);
        assert_eq!(print(&state, &[first], &chain).unwrap(), owed[1..]);
        // The operator forgot to list the payment. The list must not contain it again.
        let error = print(&state, &[], &chain).unwrap_err();
        assert!(error.to_string().contains("service reconcile"), "{error}");

        let second = chain.pay(&treasury(), vec![owed[1].clone()], true);
        let error = print(&state, &[first, second], &chain).unwrap_err();
        assert!(
            error.to_string().contains("no transfer is missing"),
            "{error}"
        );
    }

    #[test]
    fn incentives_owed_transfers_include_a_credit_and_follow_the_treasury() {
        let mut state = incentives_submission_fixture();
        state.payouts.truncate(1);
        state.payouts[0].payout_amount = 75_u32.into();
        let mut service = accounting_service(&state).unwrap();
        let relay = state.payouts[0].relay_id;
        let dispute = service
            .file_dispute(
                relay,
                7,
                state.payouts[0].beneficiary.clone(),
                25_u32.into(),
                "missing bandwidth".to_owned(),
                1,
                None,
            )
            .unwrap();
        let notes = "approved".to_owned();
        let amount = 25_u32.into();
        let credited = service
            .resolve_dispute(dispute.id, DisputeResolution::Credit { amount, notes }, 2)
            .unwrap();
        upsert_dispute_record(&mut state, &credited.dispute).unwrap();
        let credit = credited.transfer.unwrap();

        let mut chain = Chain::new();
        chain.idle();
        let owed = print(&state, &[], &chain).unwrap();
        assert_eq!(owed, [transfers(&state).remove(0), credit.clone()]);
        let paid = chain.pay(&treasury(), transfers(&state), true);
        assert_eq!(print(&state, &[paid], &chain).unwrap(), [credit]);
    }

    /// Dead submission, printed list, external payment, clean report. No second list follows.
    #[test]
    fn incentives_owed_transfers_replace_a_dead_submission_once() {
        let mut state = incentives_submission_fixture();
        let mut chain = Chain::new();
        let refused = chain.pay(&treasury(), transfers(&state), false);
        state.submissions.push(SubmissionRecord {
            transaction_hash: refused.to_string(),
            first_payout: 0,
            end_payout: 2,
            authorized_height: chain.trusted.checkpoint().height(),
            expires_at_ms: chain.time_ms(),
            outcome: DispatchOutcome::Rejected,
        });
        let list = print(&state, &[], &chain).unwrap();
        assert_eq!(list, transfers(&state));
        let paid = chain.pay(&treasury(), list, true);
        assert!(print(&state, &[paid], &chain).is_err());
        assert!(print(&state, &[], &chain).is_err());

        // A submission that a later block can still hold keeps its transfers.
        let mut open = state.clone();
        open.submissions[0].transaction_hash =
            HashOf::<SignedTransaction>::from_untyped_unchecked(iroha_crypto::Hash::new(b"open"))
                .to_string();
        open.submissions[0].outcome = DispatchOutcome::Unresolved;
        let mut chain = Chain::new();
        chain.idle();
        open.submissions[0].expires_at_ms = chain.time_ms();
        assert!(print(&open, &[], &chain).is_err());
        chain.idle();
        assert_eq!(print(&open, &[], &chain).unwrap(), transfers(&open));
        // `Applied` names a block, and no verified block holds the transaction.
        open.submissions[0].outcome = DispatchOutcome::Applied;
        assert!(print(&open, &[], &chain).is_err());
    }

    #[test]
    fn incentives_owed_transfers_refuse_blocks_that_can_hide_a_payment() {
        let state = incentives_submission_fixture();
        let mut chain = Chain::new();
        chain.idle();
        let history = chain.read(&[]).unwrap();
        let at = |started_ms| owed_transfers(&state, &[], &history, started_ms);
        let last = history.last_time_ms;
        assert_eq!(at(last + MAX_TIP_AGE_MS).unwrap(), transfers(&state));
        let error = at(last + MAX_TIP_AGE_MS + 1).unwrap_err();
        assert!(error.to_string().contains("--through-height"), "{error}");

        // Epoch 7 ends at 28,800,000 ms. The checkpoint is block 2, one millisecond after genesis.
        for (genesis, owes) in [(28_799_999, true), (28_800_000, false)] {
            let native = NativeFinalityFixture::start_at("reward-chain", genesis);
            let mut chain = Chain::from_genesis(native);
            // Both epochs owe the same transfer. If epoch 7 was paid before the checkpoint, this
            // payment of epoch 8 settles epoch 7 in the report, and epoch 8 looks missing.
            let paid = chain.pay(&treasury(), vec![transfers(&state).remove(1)], true);
            let list = print(&state, &[paid], &chain);
            assert_eq!(list.is_ok(), owes);
            if let Err(error) = list {
                assert!(error.to_string().contains("trusted checkpoint"), "{error}");
            }
        }

        // A contract paid the relay without a signature of the treasury.
        let call = Executable::from([Log::new(Level::INFO, "call".into())]);
        let moved = transfers(&state).remove(0);
        chain.include(&sample_account_key("caller"), call, true, &[moved]);
        assert!(print(&state, &[], &chain).is_err());
        // The operator names a payment that no block holds yet.
        let mut chain = Chain::new();
        chain.idle();
        let signed = HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"signed"));
        assert!(print(&state, &[signed], &chain).is_err());
    }

    #[test]
    fn incentives_owed_transfers_need_a_running_ledger_without_unwritten_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ledger.json");
        let state = incentives_submission_fixture();
        let load = |state: &IncentivesState, budget| {
            save_incentives_state(&path, state).unwrap();
            let before = fs::read(&path).unwrap();
            let loaded = load_settled_files(&path, budget).map(drop);
            assert_eq!(fs::read(&path).unwrap(), before);
            loaded
        };
        load(&state, sample_budget_id()).unwrap();
        assert!(load(&state, [0x11; 32]).is_err());
        let mut halted = state.clone();
        halted.halted = Some(HaltRecord {
            reason: "incident".into(),
            halted_at_unix: 1,
        });
        let error = load(&halted, sample_budget_id()).unwrap_err();
        assert!(error.to_string().contains("incident"), "{error}");
        let mut owing = state;
        let content = PendingContent::Transfer { payout: 0 };
        let file = PendingFile::new(&dir.path().join("transfer.to"), content).unwrap();
        owing.pending_files = vec![file];
        let error = load(&owing, sample_budget_id()).unwrap_err();
        assert!(error.to_string().contains("write its files"), "{error}");
        assert!(!dir.path().join("transfer.to").exists());

        // The command stops at the ledger, before it opens the checkpoint or prints anything.
        let mut context = TestContext::new();
        let error = IncentivesServiceOwedTransfersArgs {
            approved_budget: hex::encode(sample_budget_id()),
            state: path.clone(),
            chain: RewardChainArgs {
                trusted_checkpoint: PathBuf::from("unused.nrt"),
                checkpoint_blake3: String::new(),
                finality_peer: Vec::new(),
                through_height: 0,
                proof_timeout: 0,
            },
            external_transaction: Vec::new(),
        }
        .run(&mut context)
        .unwrap_err();
        assert!(error.to_string().contains("write its files"), "{error}");
        assert!(context.outputs().is_empty());
        assert!(NOTICE.contains("--external-transaction"));
        assert!(NOTICE.contains("Never pay an older list"));
    }
}
