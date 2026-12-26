//! Treasury transactions read from verified Global blocks.
//!
//! A finality source only supplies candidates. Every block after the pinned checkpoint is verified
//! in order, so a height that is missing, altered or out of order stops the read. The scan covers
//! the executed block: its own inputs, the inputs merged from lanes and the transactions inside
//! sealed reveals. The block certificate also binds a record of every asset transfer, including
//! transfers that a contract, a trigger or another account caused.
use super::reward_finality::{peer_source, pinned_verifier};
use super::reward_submission::{DispatchOutcome, TransactionHash};
use super::*;
use eyre::ensure;
use iroha_data_model::{
    account::Account,
    asset::Asset,
    isi::TransferBox,
    sumeragi_finality::{SumeragiFinalityVerifier, VerifiedSumeragiBlock},
    transaction::Executable,
};
use iroha_deploy::verify::finality::{FinalitySource, FinalityVerifier};
use std::time::Instant;

/// Blocks read under one time limit. The checkpoint moves after each group, so memory stays bounded.
const PROOF_GROUP: u64 = if cfg!(test) { 2 } else { 256 };

/// Range of the Global chain that a command verifies.
#[derive(clap::Args, Debug)]
pub struct RewardChainArgs {
    /// Independently retained native checkpoint, older than the first payment of the ledger.
    #[arg(long, value_name = "PATH")]
    pub trusted_checkpoint: PathBuf,
    /// Independently pinned lowercase BLAKE3 digest of the checkpoint file.
    #[arg(long, value_name = "HEX")]
    pub checkpoint_blake3: String,
    /// Validator endpoint that serves finality proofs. Repeat it for more endpoints.
    #[arg(long, value_name = "BLS_KEY=URL", required = true)]
    pub finality_peer: Vec<String>,
    /// Last block to verify. Use the current height of the network.
    #[arg(long, value_name = "HEIGHT")]
    pub through_height: u64,
    /// Longest time for reading each group of 256 finality proofs.
    #[arg(long, value_name = "SECONDS", default_value_t = 600)]
    pub proof_timeout: u64,
}

impl RewardChainArgs {
    /// Read the transactions of every treasury of the ledger, and the `listed` ones.
    pub(super) fn read<C: RunContext>(
        &self,
        context: &C,
        state: &IncentivesState,
        listed: BTreeSet<TransactionHash>,
    ) -> Result<RewardHistory> {
        let config = context.config();
        ensure!(
            state.active_budget()?.epoch_policy.network_id == config.network_id,
            "the ledger belongs to a different network than the client"
        );
        let trusted = pinned_verifier(
            Some(&self.trusted_checkpoint),
            Some(&self.checkpoint_blake3),
            config,
        )?;
        let treasuries = state
            .budgets
            .iter()
            .map(|budget| budget.treasury_account.clone())
            .collect();
        read_history(&trusted, self.through_height, &treasuries, listed, || {
            let deadline = Instant::now()
                .checked_add(Duration::from_secs(self.proof_timeout))
                .ok_or_else(|| eyre!("invalid --proof-timeout"))?;
            peer_source(&self.finality_peer, config, &trusted, deadline)
        })
    }
}

/// Sums per receiver and asset.
pub(super) type AssetTotals = BTreeMap<(AccountId, AssetDefinitionId), Quantity>;

pub(super) fn add_transfer(
    totals: &mut AssetTotals,
    payee: &AccountId,
    asset: &AssetDefinitionId,
    amount: &Quantity,
) -> Result<()> {
    let total = totals
        .entry((payee.clone(), asset.clone()))
        .or_insert_with(Quantity::zero);
    *total = total.checked_add(amount)?;
    Ok(())
}

/// Asset transfer in a plain instruction.
pub(super) fn asset_transfer(
    instruction: &InstructionBox,
) -> Option<&Transfer<Asset, Quantity, Account>> {
    match instruction.as_any().downcast_ref::<TransferBox>() {
        Some(TransferBox::Asset(transfer)) => Some(transfer),
        _ => None,
    }
}

/// Transaction with its result, read from a verified block.
#[derive(Debug, Clone)]
pub(super) struct FinalizedPayment {
    pub(super) height: u64,
    pub(super) applied: bool,
    pub(super) authority: AccountId,
    /// `None` when the transaction was not a plain instruction list.
    pub(super) instructions: Option<Vec<InstructionBox>>,
}

/// Treasury transactions of a range of verified blocks without a gap.
#[derive(Debug)]
pub(super) struct RewardHistory {
    /// Creation time of the pinned checkpoint block. Every block below it is older.
    pub(super) checkpoint_time_ms: u64,
    /// First verified block, directly after the pinned checkpoint.
    pub(super) first_height: u64,
    pub(super) last_height: u64,
    /// Creation time of the last verified block.
    pub(super) last_time_ms: u64,
    /// Transactions that the scan looked for by hash. Only for these is absence known.
    pub(super) listed: BTreeSet<TransactionHash>,
    pub(super) payments: BTreeMap<TransactionHash, FinalizedPayment>,
    /// Everything that left a treasury, whatever caused the transfer.
    pub(super) received: AssetTotals,
}

impl RewardHistory {
    fn scan(
        &mut self,
        block: &VerifiedSumeragiBlock,
        treasuries: &BTreeSet<AccountId>,
    ) -> Result<()> {
        let executed = block.block();
        for index in 0..executed.network_entrypoint_count() {
            // Sealed commitments and anonymous ballots hold no readable transaction.
            let Some(transaction) = executed.external_signed_transaction_ref_at(index) else {
                continue;
            };
            let hash = transaction.hash();
            if !treasuries.contains(transaction.authority()) && !self.listed.contains(&hash) {
                continue;
            }
            let (_, output) = executed
                .network_output_at(u32::try_from(index)?)
                .ok_or_else(|| {
                    eyre!(
                        "block {} holds no result for transaction {hash}",
                        block.height()
                    )
                })?;
            let payment = FinalizedPayment {
                height: block.height(),
                applied: output.result.is_ok(),
                authority: transaction.authority().clone(),
                instructions: match transaction.instructions() {
                    Executable::Instructions(list) => Some(list.iter().cloned().collect()),
                    _ => None,
                },
            };
            ensure!(
                self.payments.insert(hash, payment).is_none(),
                "transaction {hash} is finalized twice"
            );
        }
        for delta in executed
            .fastpq_transcripts()
            .values()
            .flatten()
            .flat_map(|transcript| &transcript.deltas)
            .filter(|delta| treasuries.contains(&delta.from_account))
        {
            add_transfer(
                &mut self.received,
                &delta.to_account,
                &delta.asset_definition,
                &delta.amount,
            )?;
        }
        self.last_time_ms = executed.header().creation_time_ms;
        Ok(())
    }

    /// Final result of a submission. The error names the evidence that is still missing.
    ///
    /// Validators refuse a transaction in a block created after its signed expiry, whether it
    /// arrives directly or from a lane, and block times always grow. A transaction that is in no
    /// block from its authorization until such a block can therefore never be included.
    pub(super) fn outcome(&self, record: &SubmissionRecord) -> Result<DispatchOutcome> {
        let hash = record.hash()?;
        ensure!(
            self.listed.contains(&hash),
            "the scan did not look for this transaction"
        );
        if let Some(payment) = self.payments.get(&hash) {
            return Ok(if payment.applied {
                DispatchOutcome::Applied
            } else {
                DispatchOutcome::Rejected
            });
        }
        ensure!(
            self.first_height.saturating_sub(1) <= record.authorized_height,
            "the trusted checkpoint must not be above block {}, where the payment was authorized",
            record.authorized_height
        );
        ensure!(
            self.last_time_ms > record.expires_at_ms,
            "block {} was created at {} ms; verify through a block created after {} ms",
            self.last_height,
            self.last_time_ms,
            record.expires_at_ms
        );
        Ok(DispatchOutcome::Expired)
    }
}

/// Verify every block after the checkpoint through `last_height`.
fn read_history<S: FinalitySource>(
    trusted: &FinalityVerifier,
    last_height: u64,
    treasuries: &BTreeSet<AccountId>,
    listed: BTreeSet<TransactionHash>,
    mut open_source: impl FnMut() -> Result<S>,
) -> Result<RewardHistory> {
    let mut checkpoint = trusted.checkpoint().clone();
    ensure!(
        last_height > checkpoint.height(),
        "--through-height {last_height} is not above the trusted checkpoint at block {}",
        checkpoint.height()
    );
    let mut history = RewardHistory {
        checkpoint_time_ms: checkpoint.tip().block_header.creation_time_ms,
        first_height: checkpoint.height() + 1,
        last_height,
        last_time_ms: 0,
        listed,
        payments: BTreeMap::new(),
        received: AssetTotals::new(),
    };
    while checkpoint.height() < last_height {
        let source = open_source()?;
        let mut verifier = SumeragiFinalityVerifier::from_trusted_checkpoint(
            &checkpoint,
            &checkpoint.network_id(),
            checkpoint.chain_id(),
        )?;
        let first = checkpoint.height() + 1;
        let last = last_height.min(checkpoint.height().saturating_add(PROOF_GROUP));
        for height in first..=last {
            let height = NonZeroU64::new(height).ok_or_else(|| eyre!("invalid block height"))?;
            let proof = source.finality_proof(height)?;
            // The verifier accepts only the direct successor of the block before.
            history.scan(&verifier.verify(&proof)?, treasuries)?;
            if height.get() == last {
                checkpoint = verifier.export_checkpoint(&proof)?;
            }
        }
    }
    Ok(history)
}

/// Certified chain with synthetic results, for tests of the commands that read it.
#[cfg(test)]
pub(super) mod fixture {
    use super::*;
    use crate::commands::sorafs::tests::sample_account_key;
    use iroha_crypto::{Hash, KeyPair};
    use iroha_data_model::{
        ValidationFail,
        block::{
            BlockSignatures, SignedBlock,
            builder::BlockBuilder,
            execution_output::{ExecutionOutputV1, NetworkExecutionOutputV1},
            output_budget::ExecutionOutputLimits,
        },
        fastpq::{TransferDeltaTranscript, TransferSmtWitness, TransferTranscript},
        nexus::AxtPolicySnapshot,
        sumeragi_finality::{MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof},
        testing::native_finality::NativeFinalityFixture,
        transaction::{
            FeePaymentIntent, TransactionBuilder, TransactionResultInner,
            error::TransactionRejectionReason,
        },
    };
    use iroha_deploy::verify::finality::FinalityAttestation;
    use iroha_model_base::peer::PeerId;

    /// Source that serves the certified blocks of a [`Chain`].
    pub(in crate::commands::sorafs) struct Proofs(BTreeMap<u64, SumeragiFinalityProof>);

    impl FinalitySource for Proofs {
        type Error = io::Error;
        fn finality_proof(&self, height: NonZeroU64) -> io::Result<SumeragiFinalityProof> {
            self.0
                .get(&height.get())
                .cloned()
                .ok_or_else(|| io::ErrorKind::NotFound.into())
        }
        fn latest_attestation(&self, _: &PeerId, _: &[u8; 32]) -> io::Result<FinalityAttestation> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    /// Chain whose trusted checkpoint, block 2, precedes every payment.
    pub(in crate::commands::sorafs) struct Chain {
        pub(in crate::commands::sorafs) native: NativeFinalityFixture,
        pub(in crate::commands::sorafs) trusted: FinalityVerifier,
        pub(in crate::commands::sorafs) proofs: BTreeMap<u64, SumeragiFinalityProof>,
    }

    pub(in crate::commands::sorafs) fn treasury() -> KeyPair {
        sample_account_key("treasury")
    }

    /// Execution record of a transfer. The balances and witnesses are synthetic.
    fn delta(instruction: &InstructionBox) -> Option<TransferDeltaTranscript> {
        let transfer = asset_transfer(instruction)?;
        Some(TransferDeltaTranscript {
            from_account: transfer.source().account().clone(),
            to_account: transfer.destination().clone(),
            asset_definition: transfer.source().definition().clone(),
            amount: transfer.object().clone(),
            from_balance_before: transfer.object().clone(),
            from_balance_after: Quantity::zero(),
            to_balance_before: Quantity::zero(),
            to_balance_after: transfer.object().clone(),
            from_smt_witness: TransferSmtWitness::default(),
            to_smt_witness: TransferSmtWitness::default(),
        })
    }

    impl Chain {
        pub(in crate::commands::sorafs) fn new() -> Self {
            Self::from_genesis(NativeFinalityFixture::start("reward-chain"))
        }

        pub(in crate::commands::sorafs) fn from_genesis(mut native: NativeFinalityFixture) -> Self {
            let block = native.block_with_submitted_work(native.next_header());
            native.certify(block);
            let trusted = FinalityVerifier::from_checkpoint(
                native.checkpoint(),
                native.network_id(),
                native.chain_id(),
            )
            .unwrap();
            Self {
                native,
                trusted,
                proofs: BTreeMap::new(),
            }
        }

        pub(in crate::commands::sorafs) fn height(&self) -> u64 {
            self.native.latest().height()
        }

        /// Creation time of the latest block.
        pub(in crate::commands::sorafs) fn time_ms(&self) -> u64 {
            self.native.latest().block_header.creation_time_ms
        }

        /// Sign a transaction for the next block.
        pub(in crate::commands::sorafs) fn sign(
            &self,
            signer: &KeyPair,
            executable: Executable,
        ) -> SignedTransaction {
            let mut transaction = TransactionBuilder::new(
                self.native.network_id(),
                AccountId::new(signer.public_key().clone()),
                FeePaymentIntent::authority(vec![], None),
            );
            transaction.set_creation_time(Duration::from_millis(self.time_ms()));
            transaction
                .with_executable(executable)
                .sign(signer.private_key())
        }

        /// Certify the block with one result per network input. `moved` holds the asset transfers
        /// that the execution of a transaction caused.
        pub(in crate::commands::sorafs) fn certify(
            &mut self,
            mut block: SignedBlock,
            applied: &[bool],
            moved: &[(TransactionHash, &[InstructionBox])],
        ) {
            let outputs = (0..)
                .zip(applied)
                .map(|(input_index, &applied)| {
                    let result: TransactionResultInner = if applied {
                        Ok(Vec::new())
                    } else {
                        Err(TransactionRejectionReason::Validation(
                            ValidationFail::NotPermitted("fixture rejection".into()),
                        ))
                    };
                    ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
                        input_index,
                        result: result.into(),
                        completions: Vec::new(),
                    })
                })
                .collect();
            let transcripts = moved
                .iter()
                .filter(|(_, transfers)| !transfers.is_empty())
                .map(|(transaction, transfers)| {
                    // The node records a transfer under the hash of the signed transaction.
                    let batch_hash = Hash::from(*transaction);
                    let transcript = TransferTranscript {
                        batch_hash,
                        deltas: transfers.iter().filter_map(delta).collect(),
                        authority_digest: Hash::new(b"authority"),
                        poseidon_preimage_digest: None,
                    };
                    (batch_hash, vec![transcript])
                })
                .collect();
            block
                .set_execution_outputs(
                    outputs,
                    0,
                    transcripts,
                    Vec::new(),
                    AxtPolicySnapshot::default(),
                    BTreeSet::new(),
                    &ExecutionOutputLimits {
                        max_outputs: 1024,
                        max_output_bytes: 16 * 1024 * 1024,
                        max_total_output_bytes: 32 * 1024 * 1024,
                        max_executed_wire_bytes: MAX_FINALITY_BLOCK_BYTES as u64,
                    },
                )
                .unwrap();
            let proof = self.native.certify(block);
            self.proofs.insert(proof.height(), proof);
        }

        /// Certify a block that holds one signed transaction, which causes the `moved` transfers.
        pub(in crate::commands::sorafs) fn include(
            &mut self,
            signer: &KeyPair,
            executable: Executable,
            applied: bool,
            moved: &[InstructionBox],
        ) -> TransactionHash {
            let transaction = self.sign(signer, executable);
            let hash = transaction.hash();
            let mut builder = BlockBuilder::new(self.native.next_header());
            builder.push_transaction(transaction);
            self.certify(
                builder.build(BlockSignatures::default()),
                &[applied],
                &[(hash, moved)],
            );
            hash
        }

        /// Certify a block that holds one signed transaction with the given transfers.
        pub(in crate::commands::sorafs) fn pay(
            &mut self,
            signer: &KeyPair,
            transfers: Vec<InstructionBox>,
            applied: bool,
        ) -> TransactionHash {
            let moved = if applied {
                transfers.clone()
            } else {
                Vec::new()
            };
            self.include(signer, Executable::from(transfers), applied, &moved)
        }

        /// Certify a block without any reward transaction.
        pub(in crate::commands::sorafs) fn idle(&mut self) {
            let block = self
                .native
                .block_with_submitted_work(self.native.next_header());
            let proof = self.native.certify(block);
            self.proofs.insert(proof.height(), proof);
        }

        pub(in crate::commands::sorafs) fn read_through(
            &self,
            last_height: u64,
            listed: &[TransactionHash],
        ) -> Result<RewardHistory> {
            read_history(
                &self.trusted,
                last_height,
                &BTreeSet::from([AccountId::new(treasury().public_key().clone())]),
                listed.iter().copied().collect(),
                || Ok(Proofs(self.proofs.clone())),
            )
        }

        /// Read the whole chain.
        pub(in crate::commands::sorafs) fn read(
            &self,
            listed: &[TransactionHash],
        ) -> Result<RewardHistory> {
            self.read_through(self.height(), listed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::{Chain, treasury};
    use super::*;
    use crate::commands::sorafs::tests::{
        TestContext, incentives_submission_fixture, sample_account_id,
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        Level,
        block::{
            BlockExecutionContextBundle, BlockSignatures, ExternalExecutionContext,
            builder::BlockBuilder,
        },
        isi::Log,
        sumeragi_lanes::{SumeragiLaneMerge, SumeragiLaneMergeSection},
        testing::native_finality::NativeFinalityFixture,
        transaction::{TransactionEntrypoint, signed::SealedTransactionReveal},
    };
    use iroha_deploy::verify::http::HttpFinalityError;
    use iroha_model_base::topology::{DataSpaceId, LaneId};
    use std::{
        io::{BufRead as _, BufReader, Write as _},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
    };

    fn transfers() -> Vec<InstructionBox> {
        let state = incentives_submission_fixture();
        state
            .payouts
            .iter()
            .map(|payout| state.payout_transfer(payout).unwrap())
            .collect()
    }

    fn record(hash: TransactionHash, chain: &Chain) -> SubmissionRecord {
        SubmissionRecord {
            transaction_hash: hash.to_string(),
            first_payout: 0,
            end_payout: 2,
            authorized_height: chain.trusted.checkpoint().height(),
            expires_at_ms: chain.time_ms(),
            outcome: DispatchOutcome::Unresolved,
        }
    }

    fn never_sent() -> TransactionHash {
        HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"never sent"))
    }

    #[test]
    fn incentives_chain_reads_results_from_every_verified_block() {
        let mut chain = Chain::new();
        let mut hashes = Vec::new();
        // More blocks than one group, so the read continues from its own checkpoint.
        for applied in [true, false, true, true, false] {
            hashes.push((chain.pay(&treasury(), transfers(), applied), applied));
        }
        let listed: Vec<_> = hashes.iter().map(|(hash, _)| *hash).collect();
        let history = chain.read(&listed).unwrap();
        assert_eq!((history.first_height, history.last_height), (3, 7));
        assert_eq!(history.last_time_ms, chain.time_ms());
        assert_eq!(history.payments.len(), 5);
        for (height, (hash, applied)) in (3..).zip(&hashes) {
            let payment = &history.payments[hash];
            assert_eq!((payment.height, payment.applied), (height, *applied));
            assert_eq!(payment.instructions.as_deref(), Some(&*transfers()));
            let expected = if *applied {
                DispatchOutcome::Applied
            } else {
                DispatchOutcome::Rejected
            };
            let submitted = record(*hash, &chain);
            assert_eq!(history.outcome(&submitted).unwrap(), expected);
        }

        // Another signer appears only when its transaction is listed.
        let foreign = chain.pay(&KeyPair::random(), transfers(), true);
        let find = |listed: &[TransactionHash]| {
            let history = chain.read(listed).unwrap();
            history.payments.contains_key(&foreign)
        };
        assert!(find(&[foreign]));
        assert!(!find(&[]));
    }

    /// The executed block holds more than the proposal of its leader.
    #[test]
    fn incentives_chain_sees_merged_lane_inputs_and_sealed_reveals() {
        let mut chain = Chain::new();
        let revealed = chain.sign(&treasury(), Executable::from(vec![transfers().remove(0)]));
        let merged = chain.sign(&treasury(), Executable::from(transfers()));
        let (revealed_hash, merged_hash) = (revealed.hash(), merged.hash());
        assert_ne!(revealed_hash, merged_hash);

        let reveal =
            SealedTransactionReveal::new(iroha_crypto::Hash::new(b"commitment"), revealed, [7; 32]);
        let merged = TransactionEntrypoint::External(merged);
        let route = |hash, lane| {
            ExternalExecutionContext::new(hash, LaneId::new(lane), DataSpaceId::new(0))
        };
        let mut contexts = BlockExecutionContextBundle::new(vec![route(
            TransactionEntrypoint::SealedReveal(reveal.clone()).hash(),
            0,
        )]);
        contexts.lane_merge = Some(SumeragiLaneMergeSection {
            merges: vec![SumeragiLaneMerge {
                lane: LaneId::new(16),
                incarnation: [1; 32],
                from: 1,
                to: 1,
                tip_hash: [2; 32],
                tip_result: [3; 32],
            }],
            time_floor_ms: 0,
            merged_count: 0,
        });
        let mut builder = BlockBuilder::new(chain.native.next_header());
        builder.push_sealed_transaction_reveal(reveal);
        builder.set_execution_context(Some(contexts));
        let merged_route = route(merged.hash(), 16);
        let executed = builder
            .build(BlockSignatures::default())
            .with_merged_entrypoints(vec![merged], vec![merged_route])
            .unwrap_or_else(|(_, _, _, reason)| panic!("{reason}"));
        assert_eq!(executed.merged_entrypoint_count(), 1);
        chain.certify(
            executed,
            &[true, false],
            &[(revealed_hash, &transfers()[..1])],
        );

        // No hash is listed: both are found through the signature of the treasury.
        let history = chain.read(&[]).unwrap();
        assert_eq!(history.payments.len(), 2);
        assert!(history.payments[&revealed_hash].applied);
        assert!(!history.payments[&merged_hash].applied);
        let received: Vec<_> = history.received.into_values().collect();
        assert_eq!(received, [Quantity::from(100_u32)]);
    }

    #[test]
    fn incentives_chain_adds_up_what_left_the_treasury_whatever_caused_it() {
        let state = incentives_submission_fixture();
        let mut elsewhere = state.payouts[0].clone();
        elsewhere.beneficiary = sample_account_id("other");
        let elsewhere = state.payout_transfer(&elsewhere).unwrap();
        // The other account pays from its own balance.
        let foreign = state.payouts[0].to_transfer_instruction(&sample_account_id("payer"));

        let mut chain = Chain::new();
        chain.pay(&treasury(), transfers(), true);
        chain.pay(&treasury(), transfers(), false);
        let note = Executable::from([Log::new(Level::INFO, "no transfer here".into())]);
        let moved = [transfers().remove(0), elsewhere, foreign];
        chain.include(&KeyPair::random(), note, true, &moved);

        let history = chain.read(&[]).unwrap();
        let received = |name| {
            history
                .received
                .iter()
                .filter(|((payee, _), _)| *payee == sample_account_id(name))
                .map(|(_, amount)| amount.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(received("beneficiary"), [Quantity::from(300_u32)]);
        assert_eq!(received("other"), [Quantity::from(100_u32)]);
        assert_eq!(history.received.len(), 2);
        // The call itself has another signer, so only its effect is known.
        assert_eq!(history.payments.len(), 2);
    }

    #[test]
    fn incentives_chain_proves_expiry_only_with_complete_evidence() {
        let mut chain = Chain::new();
        chain.idle();
        let lost = record(never_sent(), &chain);

        // The last block was created exactly at the expiry, so it could hold the transaction.
        let history = chain.read(&[never_sent()]).unwrap();
        assert_eq!(history.last_time_ms, lost.expires_at_ms);
        let missing = history.outcome(&lost).unwrap_err().to_string();
        assert!(missing.contains(&format!("created after {} ms", lost.expires_at_ms)));

        chain.idle();
        let history = chain.read(&[never_sent()]).unwrap();
        assert_eq!(history.outcome(&lost).unwrap(), DispatchOutcome::Expired);

        // A checkpoint above the authorization leaves blocks unseen that could hold it.
        let early = SubmissionRecord {
            authorized_height: lost.authorized_height - 1,
            ..lost.clone()
        };
        let missing = history.outcome(&early).unwrap_err().to_string();
        assert!(missing.contains("must not be above block 1"), "{missing}");

        // Absence is unknown for a transaction that the scan did not look for.
        assert!(chain.read(&[]).unwrap().outcome(&lost).is_err());
    }

    #[test]
    fn incentives_chain_refuses_gaps_foreign_blocks_and_an_empty_range() {
        let mut chain = Chain::new();
        for _ in 0..3 {
            chain.idle();
        }
        chain.read(&[]).unwrap();
        let error = chain.read_through(2, &[]).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("not above the trusted checkpoint")
        );
        assert!(chain.read_through(6, &[]).is_err());

        let genuine = chain.proofs.clone();
        // A later block in place of a missing one does not close the gap.
        chain.proofs.insert(4, genuine[&5].clone());
        assert!(chain.read(&[]).is_err());
        chain.proofs.remove(&4);
        assert!(chain.read(&[]).is_err());

        let mut foreign = Chain::from_genesis(NativeFinalityFixture::start_at(
            "another-reward-chain",
            1_000,
        ));
        foreign.idle();
        foreign.idle();
        chain.proofs = genuine;
        chain.proofs.insert(4, foreign.proofs[&4].clone());
        assert!(chain.read(&[]).is_err());
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Fault {
        /// Announce the whole body, send half of it and close.
        Truncated,
        /// Accept the request and never answer.
        Silent,
    }

    const PROOF: &str = "/v1/bridge/finality/";

    /// Loopback validator that serves the proofs of a chain.
    struct Endpoint {
        url: String,
        stop: Arc<AtomicBool>,
        worker: thread::JoinHandle<Vec<String>>,
    }

    impl Endpoint {
        fn serve(chain: &Chain, fault: Option<Fault>) -> Self {
            let capabilities = norito::json!({
                "data_model_version": (iroha::data_model::DATA_MODEL_VERSION),
                "signed_transaction_schema_hash_hex":
                    (hex::encode(norito::schema::identity::frame_hash::<SignedTransaction>())),
            });
            let mut routes = BTreeMap::from([(
                "GET /v1/node/capabilities".to_owned(),
                (
                    "application/json",
                    norito::json::to_vec(&capabilities).unwrap(),
                ),
            )]);
            for (height, proof) in &chain.proofs {
                let body = norito::encode_canonical(proof).unwrap();
                routes.insert(
                    format!("GET {PROOF}{height}"),
                    ("application/x-norito", body),
                );
            }
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            listener.set_nonblocking(true).unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = Arc::clone(&stop);
            let worker = thread::spawn(move || {
                let (mut requests, mut silent) = (Vec::new(), Vec::new());
                while !stopped.load(Ordering::Acquire) {
                    let Ok((stream, _)) = listener.accept() else {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    };
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(60)))
                        .unwrap();
                    let mut input = BufReader::new(stream);
                    let mut head = String::new();
                    while !head.ends_with("\r\n\r\n") && input.read_line(&mut head).unwrap() > 0 {}
                    let mut stream = input.into_inner();
                    let request = head.split(" HTTP/1.1").next().unwrap().to_owned();
                    let (media, body) = &routes[&request];
                    let fault = fault.filter(|_| request.contains(PROOF));
                    requests.push(request);
                    if fault == Some(Fault::Silent) {
                        silent.push(stream);
                        continue;
                    }
                    let sent = if fault.is_some() {
                        body.len() / 2
                    } else {
                        body.len()
                    };
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {media}\r\nContent-Length: {}\r\n\
                         Connection: close\r\n\r\n",
                        body.len()
                    );
                    // A client may close early after a refusal.
                    let _ = stream.write_all(&[head.as_bytes(), &body[..sent]].concat());
                }
                requests
            });
            Self { url, stop, worker }
        }

        /// Stop the endpoint and count the proofs that were requested.
        fn proofs_requested(self) -> usize {
            self.stop.store(true, Ordering::Release);
            let requests = self.worker.join().unwrap();
            requests
                .iter()
                .filter(|request| request.contains(PROOF))
                .count()
        }
    }

    /// Read `chain` from the endpoint, starting at the checkpoint of `chain`.
    fn read_over_http(
        chain: &Chain,
        endpoint: &Endpoint,
        proof_timeout: u64,
    ) -> Result<RewardHistory> {
        let mut state = incentives_submission_fixture();
        state.budgets[0].epoch_policy.network_id = chain.native.network_id();
        let mut context = TestContext::new();
        let config = context.config_mut();
        config.network_id = chain.native.network_id();
        config.chain = chain.native.chain_id().parse().unwrap();
        let checkpoint = chain.trusted.checkpoint().encode_canonical().unwrap();
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&checkpoint).unwrap();
        let peer = KeyPair::try_from_seed(vec![1; 32], Algorithm::BlsNormal).unwrap();
        RewardChainArgs {
            trusted_checkpoint: file.path().to_owned(),
            checkpoint_blake3: blake3::hash(&checkpoint).to_hex().to_string(),
            finality_peer: vec![format!("{}={}", peer.public_key(), endpoint.url)],
            through_height: chain.height(),
            proof_timeout,
        }
        .read(&context, &state, BTreeSet::new())
    }

    #[test]
    fn incentives_chain_reads_payments_over_http() {
        let mut chain = Chain::new();
        let hash = chain.pay(&treasury(), transfers(), true);
        chain.idle();
        chain.idle();
        let endpoint = Endpoint::serve(&chain, None);
        let history = read_over_http(&chain, &endpoint, 600).unwrap();
        assert!(history.payments[&hash].applied);
        assert_eq!(endpoint.proofs_requested(), 3);
    }

    #[test]
    fn incentives_chain_accepts_nothing_from_a_faulty_endpoint() {
        let mut chain = Chain::new();
        chain.pay(&treasury(), transfers(), true);

        // Correctly certified blocks of another network.
        let mut foreign = Chain::from_genesis(NativeFinalityFixture::start_at(
            "another-reward-chain",
            1_000,
        ));
        foreign.pay(&treasury(), transfers(), true);
        assert_ne!(foreign.native.network_id(), chain.native.network_id());
        let endpoint = Endpoint::serve(&foreign, None);
        assert!(read_over_http(&chain, &endpoint, 600).is_err());
        assert!(endpoint.proofs_requested() > 0);

        for (fault, proof_timeout) in [(Fault::Truncated, 600), (Fault::Silent, 3)] {
            let endpoint = Endpoint::serve(&chain, Some(fault));
            let error = read_over_http(&chain, &endpoint, proof_timeout).unwrap_err();
            assert!(error.is::<HttpFinalityError>(), "{error:#}");
            assert!(endpoint.proofs_requested() > 0);
        }
    }

    #[test]
    fn incentives_chain_refuses_a_ledger_of_another_network() {
        let chain = Chain::new();
        let mut context = TestContext::new();
        context.config_mut().network_id = chain.native.network_id();
        let error = RewardChainArgs {
            trusted_checkpoint: PathBuf::from("unused.nrt"),
            checkpoint_blake3: String::new(),
            finality_peer: Vec::new(),
            through_height: 3,
            proof_timeout: 1,
        }
        .read(&context, &incentives_submission_fixture(), BTreeSet::new())
        .unwrap_err();
        assert!(error.to_string().contains("different network"));
    }
}
