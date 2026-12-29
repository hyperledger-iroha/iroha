//! One four-validator ledger that enacts validation-fee policy through its own Parliament.
//!
//! Every step is an ordinary signed, paid transaction against unmodified daemons, and each
//! enactment is authenticated from the signed genesis on every validator. The body sizes and
//! ballot windows are this private ledger's own configured block counts; the thirty-day notice
//! and the Honiara month boundary are the production rules and are never shortened, so a fresh
//! ledger ends with a scheduled policy that cannot charge anyone yet.

use super::*;
use iroha::{
    client::{
        AccountTransactionDraft, ValidationFeePolicyProofCatchUp,
        ValidationFeeProposalDraftPayloadV1, ValidationFeeProposalDraftRequestV1,
    },
    data_model::{
        block::consensus::SumeragiRootScope,
        governance::types::{BodyElectionAttemptId, GovernanceAttemptId, TleKeySessionId},
        isi::{
            consensus_keys::ThresholdKeyLifecycleActionV1,
            governance::{
                CreateParliamentGovernanceAttemptV1, ProposeValidationFeePayoutLifecycle,
                ProposeValidationFeePolicy,
            },
            staking::ClaimPublicLaneRewards,
        },
        nexus::PublicLaneRewardClaimPlanV1,
        query::error::{FindError, QueryExecutionFail},
        sumeragi_finality::{
            FinalityValidator, SumeragiFinalityCheckpoint, SumeragiFinalityVerifier,
            VerifiedSumeragiBlock,
        },
        transaction::{error::TransactionRejectionReason, executable::ContractInvocation},
        validation_fee::{
            RETAIL_FEE_ASSESSMENT_METADATA_KEY, RetailFeeAssessmentV1, RetailFeeScheduleV1,
            VALIDATION_FEE_DS_SCALE, VALIDATION_FEE_POLICY_SCHEMA_VERSION,
            VALIDATION_FEE_TREASURY_PAYOUT_EXEMPTION_CLASS, ValidationFeeChargingMode,
            ValidationFeePolicyV1, ValidationFeeTreasuryPayoutBindingV1, honiara_month_bounds,
            initial_validation_fee_amount, validate_retail_activation,
        },
    },
};
use iroha_primitives::{json::Json, numeric::Numeric};
use std::sync::{Mutex, MutexGuard, PoisonError};

#[path = "committee_ledger/fees.rs"]
mod fees;
#[path = "committee_ledger/parliament.rs"]
mod parliament;
#[path = "committee_ledger/payout.rs"]
mod payout;
#[path = "committee_ledger/release_key.rs"]
mod release_key;
#[path = "committee_ledger/rewards.rs"]
mod rewards;
#[path = "committee_ledger/workflow.rs"]
pub mod workflow;

use parliament::Enactment;
use release_key::ReleaseKey;

const BODY_SEATS: i64 = 3;
/// Share of gross service rewards each validator keeps before its nominators are paid.
const COMMISSION_BPS: u32 = 1_000;
/// Real time between this proposal and the earliest month it may take effect in: the thirty
/// days the protocol requires from enactment, plus room to finish the vote first.
const PLANNED_NOTICE_MS: u64 = 32 * 86_400_000;

/// Most finality proofs one interval request returns.
const PROOF_PAGE: u64 = 64;

/// Certified outcome of one transaction this process submitted.
pub struct Decided {
    /// XOR the network burned for inclusion, whatever the outcome.
    burned: Quantity,
}

/// One applied payment that signed a fee assessment.
struct AssessedPayment {
    height: u64,
    payer: AccountId,
    assessment: RetailFeeAssessmentV1,
    /// A later block refused the same payment intent and quote as stale.
    replay_refused: bool,
}

/// Facts a new session needs, read only from blocks verified back to the signed genesis.
#[derive(Default)]
struct History {
    /// Ordinary-write root of every certified height.
    roots: BTreeMap<u64, Hash>,
    /// Applied assessed payments by transaction hash.
    assessed: BTreeMap<[u8; 32], AssessedPayment>,
    /// Release key installed last.
    release_key: Option<TleKeySessionId>,
    /// Admitted fee proposals by content.
    proposals: BTreeSet<[u8; 32]>,
    /// Admitted price proposals in ledger order.
    prices: Vec<ValidationFeePolicyV1>,
    /// Number of Parliament attempts started for each proposal content.
    attempts: BTreeMap<[u8; 32], u32>,
    /// Direct reward payments and eligible replay refusals in ledger order.
    claims: Vec<ClaimRecord>,
}

/// One certified reward claim transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ClaimRecord {
    height: u64,
    recipient: AccountId,
    plan: PublicLaneRewardClaimPlanV1,
    applied: bool,
}

impl ClaimRecord {
    fn amount(&self) -> &Quantity {
        &self.plan.fee_claim.amount
    }
}

impl History {
    fn record(&mut self, block: &VerifiedSumeragiBlock) -> Result<()> {
        self.roots
            .insert(block.height(), block.execution().ordinary_writes_root);
        for (index, input) in block.block().network_entrypoints().enumerate() {
            let TransactionEntrypoint::External(transaction) = input else {
                continue;
            };
            let (_, output) = block
                .block()
                .network_output_at(u32::try_from(index)?)
                .ok_or_else(|| eyre!("a certified transaction has no outcome"))?;
            self.record_transaction(block.height(), transaction, output.result.0.as_ref().err())?;
        }
        Ok(())
    }

    fn record_transaction(
        &mut self,
        height: u64,
        transaction: &SignedTransaction,
        rejection: Option<&TransactionRejectionReason>,
    ) -> Result<()> {
        let applied = rejection.is_none();
        let Executable::Instructions(instructions) = transaction.instructions() else {
            return Ok(());
        };
        for instruction in instructions {
            let instruction = instruction.as_any();
            if let Some(claim) = instruction.downcast_ref::<ClaimPublicLaneRewards>()
                && instructions.len() == 1
                && transaction.authority() == &claim.account
                && claim.lane_id == LaneId::SINGLE
                && claim.claim_plan.valid_until_height >= height
                && rejection.is_none_or(rewards::is_replay_refusal)
            {
                self.claims.push(ClaimRecord {
                    height,
                    recipient: claim.account.clone(),
                    plan: claim.claim_plan.clone(),
                    applied,
                });
            }
            if !applied {
                continue;
            }
            if let Some(install) =
                instruction.downcast_ref::<ApplyThresholdKeyLifecycleCertificateV1>()
                && install.certificate.action
                    == ThresholdKeyLifecycleActionV1::InstallParliamentTleKey
            {
                self.release_key = Some(TleKeySessionId::new(install.certificate.session_id));
            }
            if let Some(create) = instruction.downcast_ref::<CreateParliamentGovernanceAttemptV1>()
            {
                let started = self
                    .attempts
                    .entry(create.proposal.fingerprint())
                    .or_default();
                ensure!(
                    *started == create.attempt_sequence,
                    "certified Parliament attempts are not consecutive"
                );
                *started += 1;
            }
            let proposed =
                if let Some(proposal) = instruction.downcast_ref::<ProposeValidationFeePolicy>() {
                    self.prices.push(proposal.policy.clone());
                    Some(ValidationFeeProposalDraftPayloadV1::Policy {
                        policy: proposal.policy.clone(),
                    })
                } else {
                    instruction
                        .downcast_ref::<ProposeValidationFeePayoutLifecycle>()
                        .map(
                            |proposal| ValidationFeeProposalDraftPayloadV1::PayoutLifecycle {
                                payout_binding: proposal.payout_binding.clone(),
                            },
                        )
                };
            if let Some(proposal) = proposed {
                self.proposals.insert(
                    proposal
                        .proposal_kind(transaction.authority())
                        .fingerprint(),
                );
            }
        }
        if let Some(value) = transaction
            .metadata()
            .get(RETAIL_FEE_ASSESSMENT_METADATA_KEY)
        {
            if let Some(reason) = rejection {
                return fees::record_replay(self, height, transaction, value.get(), reason);
            }
            self.assessed.insert(
                *transaction.hash().as_ref(),
                AssessedPayment {
                    height,
                    payer: transaction.authority().clone(),
                    assessment: norito::json::from_str(value.get())?,
                    replay_refused: false,
                },
            );
        }
        Ok(())
    }
}

/// Global confirmation can come from another validator. The next release key must
/// target the block after the proposal on the reading peer, even when that peer lags.
fn submit_and_observe_proposal<H>(
    deadline: Instant,
    submit: impl FnOnce() -> Result<H>,
    observe_local: impl FnOnce(H, iroha::client::TransactionWaitOptions) -> Result<()>,
) -> Result<()> {
    ensure!(
        Instant::now() < deadline,
        "proposal submission deadline elapsed"
    );
    let hash = submit()?;
    let timeout = deadline.saturating_duration_since(Instant::now());
    ensure!(!timeout.is_zero(), "proposal confirmation deadline elapsed");
    observe_local(
        hash,
        iroha::client::TransactionWaitOptions {
            timeout,
            poll_interval: POLL,
        },
    )
}

/// One running ledger and the authority already established over it.
pub struct Ledger<'a> {
    network: &'a Network,
    admin: Client,
    /// Checkpoint of the signed genesis block itself.
    genesis: SumeragiFinalityCheckpoint,
    /// Newest checkpoint promoted from the signed genesis by verified finality alone.
    trusted: Mutex<SumeragiFinalityCheckpoint>,
    active_release_key: Mutex<Option<TleKeySessionId>>,
}

impl<'a> Ledger<'a> {
    /// Connect to a running ledger, trusting only its original signed genesis.
    async fn open(network: &'a Network) -> Result<Self> {
        let admin = rebind_blocking_client(&network.validators()[0].client(), |builder| {
            builder.transaction_status_timeout = WAIT;
        });
        let originals = network.native_genesis_provisioning_bundle()?;
        let manifest: iroha_genesis::RawGenesisTransaction =
            norito::json::from_slice(&originals.manifest_json)?;
        let genesis = iroha_genesis::validate_prepared_genesis_bundle(
            &originals.signed_wire,
            &manifest,
            &originals.public_key,
            originals.block_hash,
        )?;
        let validators = genesis
            .validator_pops()
            .iter()
            .map(|(public_key, proof_of_possession)| FinalityValidator {
                public_key: public_key.clone(),
                proof_of_possession: proof_of_possession.clone(),
            })
            .collect::<Vec<_>>();
        let mut verifier = SumeragiFinalityVerifier::new(
            genesis.block(),
            network.chain_id().as_ref(),
            validators,
        )?;
        let trusted = read_on_dedicated_thread({
            let reader = admin.client().clone();
            move || -> Result<_> {
                let first = reader
                    .get_sumeragi_finality_proof(NonZeroU64::MIN, SumeragiRootScope::Global)?;
                verifier.verify(&first)?;
                Ok(verifier.export_checkpoint(&first)?)
            }
        })
        .await?;
        ensure!(
            trusted.network_id() == network.network_id(),
            "the checkpoint belongs to another genesis"
        );
        Ok(Self {
            network,
            admin,
            genesis: trusted.clone(),
            trusted: Mutex::new(trusted),
            active_release_key: Mutex::new(None),
        })
    }

    /// The newest trusted checkpoint. Never hold it while waiting for the network.
    fn trusted(&self) -> MutexGuard<'_, SumeragiFinalityCheckpoint> {
        self.trusted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The release key that the newest installation made active, if there is one.
    fn active_release_key(&self) -> MutexGuard<'_, Option<TleKeySessionId>> {
        self.active_release_key
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    async fn height(&self) -> Result<u64> {
        committee_status::height_until(self.admin.client(), Instant::now() + WAIT).await
    }

    /// Apply one signed transaction and return only after the reading peer applied it.
    async fn submit(
        &self,
        client: &Client,
        instructions: impl IntoIterator<Item = impl Into<InstructionBox>> + Send,
    ) -> Result<SignedTransaction> {
        committee_parliament::submit_and_observe(
            client,
            instructions,
            Instant::now() + WAIT,
            "the ledger acknowledged another transaction",
        )
        .await
    }

    /// Authenticate the blocks after one trusted checkpoint, up to a page or `end`.
    async fn next_page(
        &self,
        trusted: SumeragiFinalityCheckpoint,
        end: u64,
    ) -> Result<(Vec<VerifiedSumeragiBlock>, SumeragiFinalityCheckpoint)> {
        read_on_dedicated_thread({
            let reader = self.admin.client().clone();
            move || -> Result<_> {
                let from = trusted.height();
                let to = end.min(from + PROOF_PAGE - 1);
                let bound = |height| {
                    NonZeroU64::new(height).ok_or_else(|| eyre!("blocks start at height one"))
                };
                let proofs = reader.get_sumeragi_finality_interval(
                    bound(from)?,
                    bound(to)?,
                    SumeragiRootScope::Global,
                )?;
                let mut verifier = SumeragiFinalityVerifier::from_trusted_checkpoint(
                    &trusted,
                    &trusted.network_id(),
                    trusted.chain_id(),
                )?;
                let (first, rest) = proofs
                    .split_first()
                    .ok_or_else(|| eyre!("the peer returned no finality proofs"))?;
                verifier.verify_same_decision(trusted.tip(), first)?;
                let verified = rest
                    .iter()
                    .map(|proof| Ok(verifier.verify(proof)?))
                    .collect::<Result<Vec<_>>>()?;
                let last = proofs.last().expect("a split page is never empty");
                ensure!(
                    last.height() == to,
                    "the peer returned finality through {} instead of {to}",
                    last.height()
                );
                Ok((verified, verifier.export_checkpoint(last)?))
            }
        })
        .await
    }

    /// Authenticate every block after the trusted checkpoint through `end`, in order.
    async fn blocks_through(&self, end: u64) -> Result<Vec<VerifiedSumeragiBlock>> {
        let mut blocks = Vec::new();
        while self.trusted().height() < end {
            let trusted = self.trusted().clone();
            let (page, promoted) = self.next_page(trusted, end).await?;
            blocks.extend(page);
            *self.trusted() = promoted;
        }
        Ok(blocks)
    }

    /// Replay every certified decision from the signed genesis through `end`.
    async fn history(&self, end: u64) -> Result<History> {
        let mut history = History::default();
        let mut trusted = self.genesis.clone();
        while trusted.height() < end {
            let (page, promoted) = self.next_page(trusted, end).await?;
            for block in &page {
                history.record(block)?;
            }
            trusted = promoted;
        }
        Ok(history)
    }

    /// Bind instructions to one signer, quote their inclusion fee and sign, without submitting.
    async fn sign(
        &self,
        client: &Client,
        instructions: Vec<InstructionBox>,
        metadata: Metadata,
    ) -> Result<SignedTransaction> {
        let deadline = Instant::now() + WAIT;
        let account = client
            .client()
            .with_request_deadline(deadline)
            .account_client()?;
        let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
            instructions,
            FeePaymentIntent::authority(Vec::new(), None),
            metadata,
        ))?;
        let quote = committee_status::quote_fees_until(&account, &payload, deadline).await?;
        ensure!(
            payload
                .fee_payment
                .has_same_payer_and_gas_bound(&quote.intent),
            "the fee quote changed the signed payer or gas bound"
        );
        payload.fee_payment = quote.intent;
        account.sign_transaction(payload).map_err(Into::into)
    }

    /// Submit one signed transaction and authenticate the block that decided it.
    ///
    /// `rejection` names text the certified rejection must contain; without it the
    /// transaction must apply. Both outcomes pay the network's XOR inclusion fee.
    async fn decide(
        &self,
        client: &Client,
        transaction: SignedTransaction,
        rejection: Option<&str>,
    ) -> Result<Decided> {
        // Everything before this transaction is already decided and carries nothing of it.
        self.blocks_through(self.height().await?).await?;
        let deadline = Instant::now() + WAIT;
        let bounded = client.client().with_request_deadline(deadline);
        let submitted = bounded
            .account_client()?
            .submit_transaction_and_wait(&transaction)
            .await;
        match (submitted, rejection) {
            (Ok(_), None) => {
                self.admin
                    .client()
                    .with_request_deadline(deadline)
                    .wait_until_transaction_applied_local(
                        transaction.hash(),
                        iroha::client::TransactionWaitOptions {
                            timeout: deadline.saturating_duration_since(Instant::now()),
                            poll_interval: POLL,
                        },
                    )
                    .await?;
            }
            (Err(error), Some(_)) => {
                let Some(failure) = error.chain().find_map(|cause| {
                    cause.downcast_ref::<iroha::client::TransactionFinalityFailure>()
                }) else {
                    return Err(error).wrap_err("the refusal has no final ledger decision");
                };
                committee_status::observe_rejected_until(
                    self.admin.client().clone(),
                    transaction.hash(),
                    failure,
                    deadline,
                )
                .await?;
            }
            (Ok(_), Some(expected)) => {
                return Err(eyre!("a payment that must fail with `{expected}` applied"));
            }
            (Err(error), None) => return Err(error).wrap_err("a valid transaction was refused"),
        }
        let xor = TAIRA_XOR.parse()?;
        for block in self.blocks_through(self.height().await?).await? {
            for (index, input) in block.block().network_entrypoints().enumerate() {
                let TransactionEntrypoint::External(included) = input else {
                    continue;
                };
                if included != &transaction {
                    continue;
                }
                let (_, output) = block
                    .block()
                    .network_output_at(u32::try_from(index)?)
                    .ok_or_else(|| eyre!("the certified transaction has no outcome"))?;
                let reason = output
                    .result
                    .0
                    .as_ref()
                    .err()
                    .map(|error| format!("{error:?}"));
                ensure!(
                    match (&reason, rejection) {
                        (None, None) => true,
                        (Some(reason), Some(expected)) => reason.contains(expected),
                        _ => false,
                    },
                    "certified outcome {reason:?} differs from the expected {rejection:?}"
                );
                let burned = committee_slashing::paid_burn(
                    input,
                    output.result.nexus_fee_receipt(),
                    block.height(),
                    &xor,
                )?;
                return Ok(Decided {
                    burned: burned.clone(),
                });
            }
        }
        Err(eyre!("no certified block contains the decided transaction"))
    }

    /// Call one contract as the founder with a signed gas bound.
    async fn call(&self, invocation: ContractInvocation, gas: u64) -> Result<SignedTransaction> {
        let deadline = Instant::now() + WAIT;
        committee_status::submit_async_until(
            self.admin.client().clone(),
            deadline,
            |bounded| async move {
                let account = bounded.account_client()?;
                let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
                    Executable::ContractCall(invocation),
                    FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(gas)),
                    Metadata::default(),
                ))?;
                let quote =
                    committee_status::quote_fees_until(&account, &payload, deadline).await?;
                ensure!(
                    payload
                        .fee_payment
                        .has_same_payer_and_gas_bound(&quote.intent),
                    "the fee quote changed the signed payer or gas bound"
                );
                payload.fee_payment = quote.intent;
                let transaction = account.sign_transaction(payload)?;
                account.submit_transaction_and_wait(&transaction).await?;
                bounded
                    .wait_until_transaction_applied_local(
                        transaction.hash(),
                        iroha::client::TransactionWaitOptions {
                            timeout: deadline.saturating_duration_since(Instant::now()),
                            poll_interval: POLL,
                        },
                    )
                    .await?;
                Ok(transaction)
            },
        )
        .await
    }

    /// Reach a height with paid records, because an idle chain creates no blocks.
    async fn advance_to(&self, target: u64) -> Result<()> {
        loop {
            let height = self.height().await?;
            if height >= target {
                return Ok(());
            }
            self.submit(
                &self.admin,
                [Log::new(
                    Level::INFO,
                    format!("committee ledger progress {height}"),
                )],
            )
            .await?;
        }
    }

    /// Sign as one seated citizen, reading through the same peer as every other step.
    fn member(&self, account: &AccountId) -> Result<Client> {
        committee_parliament::citizen_client(self.network, account)
    }

    /// Exact committee order from finality this process verified back to genesis.
    async fn committee(&self) -> Result<Vec<PeerId>> {
        self.authenticate(&self.admin).await?;
        Ok(self
            .trusted()
            .tip()
            .committee
            .iter()
            .map(|validator| PeerId::new(validator.public_key.clone()))
            .collect())
    }

    /// The committee's consensus keys, in the same order.
    fn committee_keys(&self, committee: &[PeerId]) -> Result<Vec<KeyPair>> {
        committee
            .iter()
            .map(|seat| {
                self.network
                    .validators()
                    .iter()
                    .find(|peer| peer.id() == *seat)
                    .and_then(NetworkPeer::bls_key_pair)
                    .cloned()
                    .ok_or_else(|| eyre!("a committee seat is not one of this ledger's peers"))
            })
            .collect()
    }

    /// Verify a peer's fee-policy registry against finality chained from the signed genesis.
    async fn authenticate(&self, client: &Client) -> Result<ValidationFeePolicyProofCatchUp> {
        let trusted = self.trusted().clone();
        let proof = read_on_dedicated_thread({
            let reader = client.client().clone();
            move || reader.catch_up_validation_fee_current_policy_proof(&trusted)
        })
        .await?;
        let mut trusted = self.trusted();
        if proof.promoted_checkpoint.height() > trusted.height() {
            *trusted = proof.promoted_checkpoint.clone();
        }
        drop(trusted);
        Ok(proof)
    }

    /// Require every validator to prove the same registry at or after one height.
    async fn registry_everywhere(&self, height: u64) -> Result<ValidationFeePolicyRegistryV1> {
        self.network.ensure_blocks(height).await?;
        let mut agreed: Option<ValidationFeePolicyRegistryV1> = None;
        for peer in self.network.validators() {
            let proof = self.authenticate(&peer.client()).await?;
            ensure!(
                proof.final_page.evaluated_block_height >= height,
                "{} proved a registry older than height {height}",
                peer.mnemonic()
            );
            let registry = proof.final_page.registry.ok_or_else(|| {
                eyre!(
                    "{} proved an absent validation-fee registry",
                    peer.mnemonic()
                )
            })?;
            ensure!(
                agreed.get_or_insert_with(|| registry.clone()) == &registry,
                "{} proved a different validation-fee registry",
                peer.mnemonic()
            );
        }
        agreed.ok_or_else(|| eyre!("the ledger has no validators"))
    }

    /// Read one balance; only the typed absence of that exact asset counts as zero.
    async fn balance(&self, id: AssetId) -> Result<Quantity> {
        read_on_dedicated_thread({
            let reader = self.admin.client().clone();
            move || match reader.query_single(FindAssetById::new(id.clone())) {
                Ok(asset) => Ok(asset.value().clone()),
                Err(iroha::query::QueryError::Validation(ValidationFail::QueryFailed(
                    QueryExecutionFail::Find(FindError::Asset(missing)),
                ))) if missing.as_ref() == &id => Ok(Quantity::zero()),
                Err(error) => Err(error).wrap_err_with(|| format!("read balance {id}")),
            }
        })
        .await
    }

    /// Submit one proposal as a bonded citizen and carry it through Parliament.
    ///
    /// Everything a stopped session left behind is read back from certified blocks. The hidden
    /// ballot's secrets are not, so an unfinished attempt first runs to its own end.
    async fn enact(&self, proposal: ValidationFeeProposalDraftPayloadV1) -> Result<Enactment> {
        let operator = committee_parliament::citizen(0)?;
        let kind = proposal.proposal_kind(&operator);
        let content = kind.fingerprint();
        let history = self.history(self.height().await?).await?;
        *self.active_release_key() = history.release_key;
        if !history.proposals.contains(&content) {
            let client = self.member(&operator)?;
            let deadline = Instant::now() + WAIT;
            read_on_dedicated_thread(move || {
                let client = client.with_request_deadline(deadline)?;
                let request = ValidationFeeProposalDraftRequestV1 {
                    version: 1,
                    proposal_operator: operator,
                    proposal,
                };
                submit_and_observe_proposal(
                    deadline,
                    || {
                        client
                            .submit_validation_fee_proposal(&request, parliament_submission::fee())
                    },
                    |hash, options| {
                        client.wait_for_transaction_applied_local(hash, options)?;
                        Ok(())
                    },
                )
            })
            .await?;
        }
        let started = history.attempts.get(&content).copied().unwrap_or(0);
        if let Some(unfinished) = started.checked_sub(1)
            && let Some(enacted) = parliament::finish(self, &kind, unfinished).await?
        {
            return Ok(enacted);
        }
        parliament::enact(self, kind, started).await
    }

    /// Enact the conversion lifecycle and require every validator to prove that exact binding.
    async fn enact_payout(
        &self,
        binding: &ValidationFeeTreasuryPayoutBindingV1,
    ) -> Result<Enactment> {
        let enacted = self
            .enact(ValidationFeeProposalDraftPayloadV1::PayoutLifecycle {
                payout_binding: binding.clone(),
            })
            .await?;
        let registry = self
            .registry_everywhere(enacted.certificate.enact_at_height)
            .await?;
        let entry = registry
            .payout_policies
            .head()
            .ok_or_else(|| eyre!("the enacted payout lifecycle is absent"))?;
        ensure!(
            entry.payout_binding == *binding
                && entry.parliament_authorization.governance_certificate == enacted.certificate
                && registry.head().is_none(),
            "the registry holds another payout lifecycle or an unvoted price"
        );
        Ok(enacted)
    }

    /// Enact the retail price and require every validator to prove that exact policy.
    async fn enact_pricing(
        &self,
        binding: &ValidationFeeTreasuryPayoutBindingV1,
    ) -> Result<(ValidationFeePolicyV1, Enactment)> {
        // A price names its own publication time, so another session cannot repeat it. Every
        // vote a stopped session left open must end before a new price is proposed.
        let history = self.history(self.height().await?).await?;
        let operator = committee_parliament::citizen(0)?;
        let mut decided = None;
        for policy in history.prices {
            let kind = ValidationFeeProposalDraftPayloadV1::Policy {
                policy: policy.clone(),
            }
            .proposal_kind(&operator);
            let started = history.attempts.get(&kind.fingerprint()).copied();
            if let Some(unfinished) = started.and_then(|count| count.checked_sub(1))
                && let Some(enacted) = parliament::finish(self, &kind, unfinished).await?
            {
                decided = Some((policy, enacted));
                break;
            }
        }
        let (policy, enacted) = if let Some(decided) = decided {
            decided
        } else {
            let policy = pricing(self.network.network_id(), binding, workflow::unix_ms()?)?;
            let enacted = self
                .enact(ValidationFeeProposalDraftPayloadV1::Policy {
                    policy: policy.clone(),
                })
                .await?;
            (policy, enacted)
        };
        let registry = self
            .registry_everywhere(enacted.certificate.enact_at_height)
            .await?;
        let entry = registry
            .head()
            .ok_or_else(|| eyre!("the enacted price is absent"))?;
        let height = self.height().await?;
        ensure!(
            entry.policy == policy
                && entry.parliament_authorization.governance_certificate == enacted.certificate
                && registry
                    .effective_entry_at(height + 1, self.ledger_time_ms().await?)
                    .is_none()
                && registry
                    .effective_entry_at(height + 1, policy.effective_from_ms)
                    .is_some_and(|scheduled| scheduled.policy == policy),
            "the enacted price must wait for its published month and then take effect"
        );
        Ok((policy, enacted))
    }

    async fn ledger_time_ms(&self) -> Result<u64> {
        self.authenticate(&self.admin).await?;
        let header = self.trusted().tip().block_header.clone();
        Ok(u64::try_from(header.creation_time().as_millis())?)
    }
}

/// The initial retail tariff, effective in the first whole month after a full notice period.
fn pricing(
    network_id: NetworkId,
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    now_ms: u64,
) -> Result<ValidationFeePolicyV1> {
    let earliest = now_ms
        .checked_add(PLANNED_NOTICE_MS)
        .ok_or_else(|| eyre!("notice period overflows the clock"))?;
    let (start, next) = honiara_month_bounds(earliest).map_err(|error| eyre!(error))?;
    let effective_from_ms = if start == earliest { start } else { next };
    let policy = ValidationFeePolicyV1 {
        schema_version: VALIDATION_FEE_POLICY_SCHEMA_VERSION,
        network_id,
        policy_version: 1,
        previous_policy_hash: None,
        ds_asset_id: binding.ds_asset_id.clone(),
        ds_scale: VALIDATION_FEE_DS_SCALE,
        retail_schedule: RetailFeeScheduleV1::default(),
        effective_from_ms,
        notice_published_at_ms: now_ms,
        fee: initial_validation_fee_amount(),
        treasury_account_id: binding.treasury_account_id.clone(),
        charging_mode: ValidationFeeChargingMode::RetailMonthlyAllowance,
        exemption_classes: vec![VALIDATION_FEE_TREASURY_PAYOUT_EXEMPTION_CLASS.to_owned()],
        reward_custody: binding.custody(),
    };
    if let Some(reason) = policy.policy_invariant_error() {
        return Err(eyre!("the proposed price is invalid: {reason}"));
    }
    Ok(policy)
}

/// Capacity and commission every genesis validator signs for its whole tenure.
fn validator_terms() -> Result<Metadata> {
    use iroha::data_model::nexus::DelegationContract;
    let mut terms = Metadata::default();
    terms.insert(DelegationContract::LIMIT.parse()?, 1_000_000_000_000_u64);
    terms.insert(DelegationContract::COMMISSION.parse()?, COMMISSION_BPS);
    Ok(terms)
}

/// Genesis and node configuration of the ledger: real bonds and custody, small public bodies.
fn genesis() -> Result<NetworkBuilder> {
    let npos = SumeragiNposParameters {
        epoch_length_blocks: NonZeroU64::new(EPOCH).expect("nonzero epoch"),
        max_validators: 4,
        min_self_bond: 1_000_u64.into(),
        evidence_horizon_blocks: EPOCH * 2,
        slashing_delay_blocks: SLASHING_DELAY,
        ..SumeragiNposParameters::default()
    };
    npos.validate().map_err(|error| eyre!(error))?;
    let xor = npos.xor_asset_definition_id.clone();
    ensure!(
        xor.to_string() == TAIRA_XOR,
        "staking must use the genesis-pinned XOR"
    );
    let builder = NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_npos_consensus()
        .with_npos_genesis_bootstrap(npos.min_self_bond.clone())
        .with_npos_genesis_validator_metadata(validator_terms()?)
        .with_genesis_staking_policy(committee_slashing::signed_policy(&xor))
        .with_genesis_instruction(SetParameter::new(Parameter::Sumeragi(
            SumeragiParameter::EpochLengthBlocks(npos.epoch_length_blocks),
        )))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.into_custom_parameter(),
        )))
        .with_config_layer(|layer| {
            // Every restart must rebuild the state from original blocks.
            layer.write(["snapshot", "mode"], "disabled");
            for body in [
                "coordination_council_size",
                "mpc_committee_size",
                "fma_committee_size",
                "confirmation_jury_size",
            ] {
                layer.write(["gov", body], BODY_SEATS);
            }
            layer
                .write(["gov", "min_enactment_delay"], 4_i64)
                .write(["gov", "parliament_invitation_phase_blocks"], 56_i64)
                .write(["gov", "parliament_public_finding_phase_blocks"], 20_i64);
            for (window, blocks) in [
                ("registration_phase_blocks", 15_i64),
                ("survivor_freeze_phase_blocks", 9),
                ("commitment_phase_blocks", 9),
                ("release_delay_blocks", 7),
                ("opening_phase_blocks", 9),
                ("max_ballot_retries", 0),
                ("max_corpus_entries", 8),
            ] {
                layer.write(["gov", "parliament_timed_ovn", window], blocks);
            }
        });
    fees::genesis(payout::genesis(committee_parliament::genesis(builder)?)?)
}

/// The fresh enactment test restarts all four peers without snapshots. Allow
/// each to replay both votes and several hundred blocks before Torii is ready.
fn enactment_network() -> Result<NetworkBuilder> {
    Ok(genesis()?.with_peer_startup_timeout(WAIT))
}

/// Enact both decisions on a fresh ledger, then require every restarted validator to agree.
pub(super) async fn run() -> Result<()> {
    init_instruction_registry();
    let network = sandbox::build_network_or_skip(enactment_network()?, "validation-fee-enactment")
        .ok_or_else(|| eyre!("validation-fee enactment requires four real peers"))?;
    let result = Box::pin(exercise(&network)).await;
    let shutdown = shutdown_all_cleanly(&network).await;
    let result = match (result, shutdown) {
        (Ok(()), shutdown) => shutdown,
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(closure)) => {
            Err(error).wrap_err(format!("the ledger's shutdown also failed: {closure:#}"))
        }
    };
    Box::pin(network.shutdown_and_release()).await;
    result
}

/// Give a booted ledger its citizens, its conversion contracts and its funded customers.
async fn establish(ledger: &Ledger<'_>) -> Result<payout::Deployment> {
    committee_parliament::fund_and_register_citizens(
        ledger.network,
        &ledger.admin,
        &TAIRA_XOR.parse()?,
        ledger.network.genesis().0.hash(),
    )
    .await?;
    let deployment = payout::deploy(ledger).await?;
    fees::Desk::new(ledger, &deployment.binding, None)?
        .fund()
        .await?;
    Ok(deployment)
}

async fn exercise(network: &Network) -> Result<()> {
    boot_genesis_beacon(network).await?;
    let ledger = Ledger::open(network).await?;
    let binding = establish(&ledger).await?.binding;
    let lifecycle = ledger.enact_payout(&binding).await?;
    let (policy, pricing) = ledger.enact_pricing(&binding).await?;
    ensure!(
        lifecycle.attempt != pricing.attempt,
        "each decision needs its own vote"
    );
    let desk = fees::Desk::new(&ledger, &binding, Some(&policy))?;
    desk.before_activation().await?;

    let height = ledger.height().await?;
    let registry = ledger.registry_everywhere(height).await?;
    shutdown_all_cleanly(network).await?;
    network.start_all().await?;
    ensure!(
        ledger.registry_everywhere(height).await? == registry
            && registry.head().map(|entry| &entry.policy) == Some(&policy),
        "a restarted validator replayed another fee registry"
    );
    desk.unrelated_deposits_only().await?;
    // The replayed ledger must still finalize, not only answer reads.
    ledger.advance_to(height + 1).await?;
    ledger.registry_everywhere(height + 1).await?;
    Ok(())
}

#[test]
fn fee_ledger_genesis_accepts_the_short_committee_epoch() -> Result<()> {
    use iroha_data_model::sumeragi_finality::authenticated_genesis;

    init_instruction_registry();
    let network = enactment_network()?.build();
    assert_eq!(network.peer_startup_timeout(), WAIT);
    let bundle = network.native_genesis_provisioning_bundle()?;
    let _profile = iroha_data_model::account::address::ChainDiscriminantGuard::enter(
        bundle.chain_discriminant,
    );
    let manifest: iroha_genesis::RawGenesisTransaction =
        norito::json::from_slice(&bundle.manifest_json)?;
    let params = manifest.effective_parameters()?;
    assert_eq!(params.sumeragi().epoch_length_blocks.get(), EPOCH);
    iroha_genesis::validate_prepared_genesis_bundle(
        &bundle.signed_wire,
        &manifest,
        &bundle.public_key,
        bundle.block_hash,
    )?;
    let (epoch, _) = authenticated_genesis(&network.genesis().0)?.into_parts();
    assert_eq!(epoch.authorization.last_height, EPOCH);
    Ok(())
}

#[test]
fn pricing_waits_for_a_whole_month_after_full_notice() -> Result<()> {
    let binding = payout::binding_fixture()?;
    let network_id = payout::test_network_id();
    const DAY_MS: u64 = 86_400_000;
    // Every day of a leap-year cycle, so both short and long months are proposed from.
    for day in 0..1_461_u64 {
        let now_ms = 1_798_000_000_000 + day * DAY_MS;
        let policy = pricing(network_id, &binding, now_ms)?;
        let enacted_ms = now_ms + 2 * DAY_MS;
        ensure!(
            validate_retail_activation(enacted_ms, policy.effective_from_ms).is_ok(),
            "a vote that takes two days must still leave the full notice"
        );
        ensure!(
            policy.effective_from_ms < now_ms + 64 * DAY_MS,
            "the price must take effect in the first eligible month"
        );
    }
    Ok(())
}

#[test]
fn proposal_waits_for_the_read_peer_before_selecting_the_installation_height() -> Result<()> {
    let mut local_height = 57_u64;
    let applied_height = 58;
    let mut submissions = 0;
    submit_and_observe_proposal(
        Instant::now() + WAIT,
        || {
            submissions += 1;
            Ok("proposal")
        },
        |hash, options| {
            assert_eq!(hash, "proposal");
            assert!(options.timeout > Duration::ZERO && options.timeout <= WAIT);
            assert_eq!(options.poll_interval, POLL);
            assert!(local_height < applied_height);
            local_height = applied_height;
            Ok(())
        },
    )?;
    assert_eq!(local_height + 1, 59);
    assert_eq!(submissions, 1);
    Ok(())
}

#[test]
fn proposal_timeout_never_resubmits_or_authorizes_the_next_step() {
    let mut submissions = 0;
    let result = submit_and_observe_proposal(
        Instant::now() + WAIT,
        || {
            submissions += 1;
            Ok("proposal")
        },
        |_, _| Err(eyre!("local application timed out")),
    );
    assert_eq!(submissions, 1);
    assert_eq!(
        result.unwrap_err().to_string(),
        "local application timed out"
    );
    assert!(
        submit_and_observe_proposal::<()>(
            Instant::now(),
            || unreachable!("expired submission"),
            |_, _| unreachable!("expired observation"),
        )
        .is_err()
    );
}
