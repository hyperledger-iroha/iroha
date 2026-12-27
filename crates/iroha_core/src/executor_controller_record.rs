//! The authority's controller record at the start of execution
//! (`specs/account_id_commitment.md` section 7.1).
//!
//! Admission binds the transaction's witness to its authority and never reads
//! `world.account_controllers`. Execution reads it once, after the fee meter opens
//! and before the effect budget does:
//!
//! 1. a multisig authority without a record is refused with
//!    `MultisigRegistrationRequired`: only `Register<Account>` reveals a policy;
//! 2. a record that differs from the bound witness is refused with
//!    `AccountControllerConflict`;
//! 3. a single-key authority without a record has its key recorded (write 3). The
//!    record's gas is a transaction-level charge the fee meter reserves before the
//!    insert (open item 21), so a refusal before the first instruction stays uncharged
//!    and a charged rejection writes the record again.
//!
//! The fee quote prices every transaction-level record write the same way
//! ([`quoted_controller_record_gas`]).

use std::collections::{BTreeMap, BTreeSet};

use iroha_crypto::HashOf;
use iroha_data_model::{
    ValidationFail,
    account::{
        AccountAlias, AccountClass, AccountController, AccountId, AuthorityWitnessRef,
        WitnessKeyError,
    },
    isi::{
        AddSignatory, InstructionBox, RemoveSignatory, SetAccountQuorum,
        account_recovery::{FinalizeAccountRecovery, ReplaceAccountController},
        error::{AccountAdmissionError, InstructionExecutionError},
        register::RegisterBox,
    },
    transaction::{Executable, ExecutableBatchItem, SignedTransaction},
};
use iroha_executor_data_model::isi::multisig::{
    MultisigApprove, MultisigInstructionBox, MultisigProposalId, MultisigProposalState,
    MultisigPropose,
};
use mv::storage::StorageReadOnly as _;

use super::FeeQuoteSubject;
use crate::{
    smartcontracts::isi::multisig::{
        ApprovalEffect, MAX_MULTISIG_DEFERRED_EXECUTION_DEPTH, apply_approval,
        read_sized_proposal_state,
    },
    state::{StateTransaction, WorldReadOnly},
};

/// What execution start does with the authority's controller record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AuthorityRecordStep {
    /// The record exists and equals the bound witness.
    Recorded,
    /// Write 3: record this single-key controller.
    Write(AccountController),
}

/// Why execution start refuses the authority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AuthorityRecordRefusal {
    /// Step 1: a multisig authority without a record.
    MultisigRegistrationRequired,
    /// Step 2: the record differs from the bound witness.
    ControllerConflict,
    /// Step 3 needs the key, and this build does not implement its algorithm.
    Unsupported(iroha_crypto::UnsupportedImplementation),
    /// A stored record or a bound witness that cannot be read: an invariant breach,
    /// since admission checked the witness and every record write checked the binding.
    Invariant(String),
}

/// The pure decision of section 7.1, in its order: steps 1 to 3.
pub(super) fn authority_record_step(
    record: Option<&AccountController>,
    witness: AuthorityWitnessRef<'_>,
) -> Result<AuthorityRecordStep, AuthorityRecordRefusal> {
    match (record, witness.class()) {
        (None, AccountClass::Multisig) => Err(AuthorityRecordRefusal::MultisigRegistrationRequired),
        (Some(record), _) => {
            let recorded = AuthorityWitnessRef::try_from_controller(record).map_err(|error| {
                AuthorityRecordRefusal::Invariant(format!(
                    "stored controller record cannot be viewed as a witness: {error}"
                ))
            })?;
            if recorded == witness {
                Ok(AuthorityRecordStep::Recorded)
            } else {
                Err(AuthorityRecordRefusal::ControllerConflict)
            }
        }
        (None, AccountClass::SingleKey) => match witness.single_public_key() {
            Ok(key) => Ok(AuthorityRecordStep::Write(AccountController::single(key))),
            Err(WitnessKeyError::UnsupportedImplementation(original)) => {
                Err(AuthorityRecordRefusal::Unsupported(original))
            }
            Err(error) => Err(AuthorityRecordRefusal::Invariant(format!(
                "admitted single-key witness has no key: {error}"
            ))),
        },
        (None, AccountClass::Protocol) => Err(AuthorityRecordRefusal::Invariant(
            "a protocol account has no witness".into(),
        )),
    }
}

/// Run steps 1 to 3 for the admitted `transaction` of `authority`.
///
/// # Errors
///
/// `MultisigRegistrationRequired` or `AccountControllerConflict` as an instruction
/// failure; a deferral when this build cannot decode the single key; an internal error
/// when the witness or a stored record cannot be read.
pub(super) fn ensure_authority_controller_record(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    transaction: &SignedTransaction,
) -> Result<(), ValidationFail> {
    let witness = transaction.bound_authority_witness().map_err(|error| {
        ValidationFail::InternalError(format!(
            "admitted transaction no longer binds its authority witness: {error}"
        ))
    })?;
    let step = authority_record_step(
        state_transaction.world.account_controller(authority),
        witness.view(),
    );
    match step {
        Ok(AuthorityRecordStep::Recorded) => Ok(()),
        Ok(AuthorityRecordStep::Write(controller)) => {
            // Reserve the charge before the record is inserted (open item 21).
            let gas = crate::gas::account_controller_record_gas(&controller);
            state_transaction.reserve_execution_fee_authority_controller(
                authority.clone(),
                controller.clone(),
                gas,
            )?;
            let written = state_transaction
                .world
                .record_account_controller(authority, &controller)
                .map_err(admission_failure)?;
            if !written {
                return Err(ValidationFail::InternalError(
                    "write 3 found the authority's record after reading none".into(),
                ));
            }
            Ok(())
        }
        Err(AuthorityRecordRefusal::MultisigRegistrationRequired) => Err(admission_failure(
            AccountAdmissionError::MultisigRegistrationRequired,
        )),
        Err(AuthorityRecordRefusal::ControllerConflict) => Err(admission_failure(
            AccountAdmissionError::AccountControllerConflict,
        )),
        Err(AuthorityRecordRefusal::Unsupported(original)) => Err(state_transaction
            .defer_execution(
                ivm::error::ExecutionDeferral::CryptoImplementationUnavailable(original),
            )),
        Err(AuthorityRecordRefusal::Invariant(message)) => {
            Err(ValidationFail::InternalError(message))
        }
    }
}

fn admission_failure(error: AccountAdmissionError) -> ValidationFail {
    ValidationFail::InstructionFailed(InstructionExecutionError::AccountAdmission(error))
}

/// The record gas a fee quote adds for `subject` (`specs/account_id_commitment.md`
/// section 7.1, open item 21) at block time `now_ms`: the largest record gas execution
/// reserves.
///
/// - Write 3, when the single-key authority has no record yet.
/// - For native instructions, every record a transaction-level writer would insert,
///   simulated in order over the records State holds: `MultisigRegister` from the
///   supplied policy; `AddSignatory`, `RemoveSignatory` and `SetAccountQuorum` from the
///   named account's record; `FinalizeAccountRecovery` from the stored request of that
///   generation; and the instructions of the proposal a `MultisigApprove` names, only when
///   that approval executes them ([`apply_approval`]: the binding matches, the proposal
///   has not expired at `now_ms`, and the approvals reach the threshold). A
///   `MultisigPropose` writes nothing: it stores the proposal, which a later approval in the
///   same transaction may execute. Records persist and an ID binds its controller, so a
///   record inserted between the quote and execution only lowers the charge.
/// - For an executable whose quote prices its declared gas limit (contract code and the
///   generic carrier, [`super::prices_declared_gas_limit`]), whose writes depend on nested
///   execution, nothing beyond that limit: it bounds the work and these writes together,
///   because the meter refuses an instruction-level reservation that would take the two
///   above it and later contract calls of a batch run only on what is left.
///
/// The simulation reads each stored object once and stops once its record gas, or the bytes
/// it processes, exceed the block gas limit; the quote then prices `u64::MAX` gas
/// ([`QuotedRecords`]).
///
/// # Errors
///
/// The release catalog cannot be read.
pub(super) fn quoted_controller_record_gas(
    world: &impl WorldReadOnly,
    subject: FeeQuoteSubject<'_>,
    now_ms: u64,
) -> Result<u64, crate::runtime::CatalogError> {
    use iroha_data_model::{asset::instructions::TransferAsset, isi::TransferBox};

    let payload = subject.payload();
    let network = payload.network_id().copied();
    // Preserve the parameter decode before catalog resolution, including any
    // active codec budget, even if there are no record writes to simulate.
    let limit = crate::state::gas_limit_from_parameters(world.parameters());
    if super::prices_declared_gas_limit(world.runtime_selection(), &payload.instructions)? {
        return Ok(quoted_authority_record_gas(world, subject));
    }
    // A single native asset transfer cannot register, rekey, recover or
    // invoke a multisig. Keep the catalog lookup above and charge a first
    // authority record even when the instruction simulation is empty.
    if let Executable::Instructions(rows) = &payload.instructions
        && let [row] = rows.as_ref()
    {
        let value = row.as_any();
        if value.is::<TransferAsset>()
            || matches!(
                value.downcast_ref::<TransferBox>(),
                Some(TransferBox::Asset(_))
            )
        {
            return Ok(quoted_authority_record_gas(world, subject));
        }
    }
    let mut records = QuotedRecords::new(world, now_ms, network, limit);
    match &payload.instructions {
        Executable::Instructions(instructions) => {
            records.instructions(instructions.iter(), &payload.authority, 0);
        }
        Executable::Batch(items) => records.instructions(
            items.iter().filter_map(|item| match item {
                ExecutableBatchItem::Instruction(instruction) => Some(instruction),
                ExecutableBatchItem::ContractCall(_) => None,
            }),
            &payload.authority,
            0,
        ),
        // The declared gas limit bounds any controller writes for these calls.
        Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_) => {}
    }
    Ok(quoted_authority_record_gas(world, subject).saturating_add(records.quoted_gas()))
}

/// The quote's simulation of `instructions` executed by `authority` at block time `now_ms` on
/// `network`, over `world` with its block gas limit: the record gas it quotes and the work it
/// counted. Lets the multisig tests compare the quote with execution.
#[cfg(test)]
pub(crate) fn simulate_for_testing(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    now_ms: u64,
    network: iroha_data_model::NetworkId,
    instructions: &[InstructionBox],
) -> (u64, u64) {
    let mut records = QuotedRecords::new(
        world,
        now_ms,
        Some(network),
        crate::state::gas_limit_from_parameters(world.parameters()),
    );
    records.instructions(instructions.iter(), authority, 0);
    (records.quoted_gas(), records.work)
}

/// A rekey of one account, as `AddSignatory`, `RemoveSignatory` and `SetAccountQuorum`
/// request it. An ID binds its controller, so a rekey of one account always yields the same
/// record and the quote computes it once.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Rekey {
    Add(iroha_crypto::PublicKey),
    Remove(iroha_crypto::PublicKey),
    Quorum(u16),
}

/// The records quoted instructions would insert, over the records `world` holds.
///
/// The quote runs before any fee is charged (queue and stateful admission, Torii's draft
/// quote), so its work is bounded. Each stored object is read once per quote: a controller
/// record per account ID, a proposal per occurrence, a recovery request per generation; each
/// rekey of an account is computed once. `work` counts the bytes those reads, rekeys and
/// supplied policies process, and the simulation stops once `gas` or `work` exceeds `limit`,
/// the block gas limit ([`QuotedRecords::quoted_gas`]).
struct QuotedRecords<'world, W> {
    world: &'world W,
    /// The block time execution reads, against which proposals expire.
    now_ms: u64,
    /// The network a proposal stored by the quoted instructions derives its ID from.
    network: Option<iroha_data_model::NetworkId>,
    /// The block gas limit, which bounds the simulation's gas and work.
    limit: u64,
    /// Controller records as the quoted instructions leave them, over the records `world`
    /// holds, each read once (`None`: no record).
    records: BTreeMap<AccountId, Option<AccountController>>,
    /// Rekeys already simulated.
    rekeys: BTreeSet<(AccountId, Rekey)>,
    /// Recovery generations already simulated: execution consumes a request when it
    /// finalizes it.
    recoveries: BTreeSet<(AccountAlias, core::num::NonZeroU64)>,
    /// Proposals as the quoted instructions leave them, over the proposals `world` holds,
    /// each decoded once: `None` when there is none, or once an approval executed or closed
    /// it.
    proposals: BTreeMap<(AccountId, MultisigProposalId), Option<MultisigProposalState>>,
    gas: u64,
    work: u64,
    /// The simulation stopped: its gas or work exceeded `limit`.
    exhausted: bool,
}

impl<'world, W: WorldReadOnly> QuotedRecords<'world, W> {
    fn new(
        world: &'world W,
        now_ms: u64,
        network: Option<iroha_data_model::NetworkId>,
        limit: u64,
    ) -> Self {
        Self {
            world,
            now_ms,
            network,
            limit,
            records: BTreeMap::new(),
            rekeys: BTreeSet::new(),
            recoveries: BTreeSet::new(),
            proposals: BTreeMap::new(),
            gas: 0,
            work: 0,
            exhausted: false,
        }
    }

    /// The record gas the quote adds: the simulated gas, or `u64::MAX` once the simulation
    /// stopped. Record gas counts toward the block, so a transaction whose record gas
    /// exceeds the block gas limit cannot complete, and every fee rate prices the saturated
    /// gas above any cap. The rule reads only the quote's inputs, so every node stops at the
    /// same instruction.
    fn quoted_gas(&self) -> u64 {
        if self.exhausted { u64::MAX } else { self.gas }
    }

    /// Count `units` of simulation work and stop once the gas or the work exceeds the limit.
    fn spend(&mut self, units: u64) {
        self.work = self.work.saturating_add(units);
        if self.gas.max(self.work) > self.limit {
            self.exhausted = true;
        }
    }

    /// The record of `id` as the quoted instructions leave it, read from `world` once.
    fn record(&mut self, id: &AccountId) -> Option<&AccountController> {
        if !self.records.contains_key(id) {
            let read = self.world.account_controller(id).cloned();
            if let Some(controller) = &read {
                self.spend(crate::gas::account_controller_record_gas(controller));
            }
            self.records.insert(id.clone(), read);
        }
        self.records.get(id).and_then(Option::as_ref)
    }

    /// A transaction-level write of `controller`'s record: charged when it is new.
    /// A controller without a commitment is refused at execution and writes no
    /// record, so it is not charged.
    fn charge(&mut self, controller: AccountController) {
        let gas = crate::gas::account_controller_record_gas(&controller);
        self.spend(gas);
        if self.exhausted {
            return;
        }
        let Ok(id) = controller.account_id() else {
            return;
        };
        if self.record(&id).is_none() {
            self.gas = self.gas.saturating_add(gas);
            self.spend(0);
            self.records.insert(id, Some(controller));
        }
    }

    /// A write that instruction gas already pays: later writers only see its record.
    fn observe(&mut self, controller: &AccountController) {
        if let Ok(id) = controller.account_id() {
            self.records
                .entry(id)
                .or_default()
                .get_or_insert_with(|| controller.clone());
        }
    }

    /// Write 4 of `account` (`AddSignatory`, `RemoveSignatory`, `SetAccountQuorum`) from its
    /// recorded policy, computed once per account and rekey.
    fn rekey(&mut self, account: &AccountId, rekey: Rekey) {
        use crate::smartcontracts::isi::multisig::{
            policy_with_signatory, policy_with_threshold, policy_without_signatory,
        };
        if !self.rekeys.insert((account.clone(), rekey.clone())) {
            return;
        }
        let Some(AccountController::Multisig(policy)) = self.record(account) else {
            return;
        };
        let next = match rekey {
            Rekey::Add(key) => policy_with_signatory(policy, key).ok(),
            Rekey::Remove(key) => policy_without_signatory(policy, &key).and_then(Result::ok),
            Rekey::Quorum(threshold) => policy_with_threshold(policy, threshold).ok(),
        };
        if let Some(next) = next {
            self.charge(AccountController::multisig(next));
        }
    }

    /// Write 4 of `FinalizeAccountRecovery` from the stored request of its generation, once.
    fn finalize_recovery(&mut self, finalize: &FinalizeAccountRecovery) {
        if !self
            .recoveries
            .insert((finalize.alias.clone(), finalize.request_generation))
        {
            return;
        }
        let proposed = self
            .world
            .account_recovery_requests()
            .get(&finalize.alias)
            .filter(|request| request.request_generation == finalize.request_generation)
            .map(|request| request.proposed_controller.clone());
        if let Some(controller) = proposed {
            self.charge(controller);
        }
    }

    /// Simulate `instructions` executed by `authority` inside `depth` executing approvals,
    /// until the simulation stops.
    fn instructions<'i>(
        &mut self,
        instructions: impl Iterator<Item = &'i InstructionBox>,
        authority: &AccountId,
        depth: usize,
    ) {
        for instruction in instructions {
            if self.exhausted {
                return;
            }
            self.instruction(instruction, authority, depth);
        }
    }

    /// Read the stored proposal `id` of `account` into `proposals` once.
    fn load_proposal(&mut self, account: &AccountId, id: &MultisigProposalId) {
        let key = (account.clone(), *id);
        if self.proposals.contains_key(&key) {
            return;
        }
        let read = read_sized_proposal_state(self.world, account, id)
            .ok()
            .flatten()
            .map(|(proposal, bytes)| (proposal, u64::try_from(bytes).unwrap_or(u64::MAX)));
        let proposal = read.map(|(proposal, bytes)| {
            self.spend(bytes);
            proposal
        });
        self.proposals.insert(key, proposal);
    }

    /// C2: a proposal executes nothing; record it for a later approval in this transaction.
    /// It cannot expire before one, since both read the same block time. Execution refuses
    /// a proposal whose occurrence is taken, which the quote may miss: it then only
    /// over-quotes.
    fn propose(&mut self, propose: &MultisigPropose, authority: &AccountId) {
        let Some(network) = self.network else {
            return;
        };
        let id = MultisigProposalId::derive(&network, &propose.account, &propose.proposal_nonce);
        self.load_proposal(&propose.account, &id);
        let key = (propose.account.clone(), id);
        if matches!(self.proposals.get(&key), Some(Some(_))) {
            return;
        }
        let proposal = MultisigProposalState {
            network_id: network,
            multisig_account_id: propose.account.clone(),
            proposal_nonce: propose.proposal_nonce,
            proposal_id: id,
            instructions_hash: HashOf::new(&propose.instructions),
            transaction_ttl_ms: propose.transaction_ttl_ms,
            instructions: propose.instructions.clone(),
            proposed_at_ms: self.now_ms,
            expires_at_ms: u64::MAX,
            approvals: BTreeSet::from([authority.clone()]),
        };
        self.proposals.insert(key, Some(proposal));
    }

    /// C1: follow the proposal's instructions, executed by the multisig account, only when
    /// this approval executes them ([`apply_approval`], shared with execution), on the
    /// proposal read once and updated by every approval before it.
    fn approve(&mut self, approve: &MultisigApprove, authority: &AccountId, depth: usize) {
        self.record(&approve.account);
        self.load_proposal(&approve.account, &approve.proposal_id);
        if self.exhausted {
            return;
        }
        let key = (approve.account.clone(), approve.proposal_id);
        let Some(Some(AccountController::Multisig(policy))) = self.records.get(&approve.account)
        else {
            return;
        };
        let Some(Some(proposal)) = self.proposals.get_mut(&key) else {
            return;
        };
        let effect = apply_approval(
            policy,
            proposal,
            &approve.instructions_hash,
            authority,
            self.now_ms,
        );
        match effect {
            ApprovalEffect::BindingMismatch | ApprovalEffect::Recorded => {}
            ApprovalEffect::Expired => {
                self.proposals.insert(key, None);
            }
            ApprovalEffect::Executes => {
                let executed = self.proposals.insert(key, None).flatten();
                // Execution refuses a proposal nested this deep (`TooComplex`).
                if let Some(executed) = executed
                    && depth < MAX_MULTISIG_DEFERRED_EXECUTION_DEPTH
                {
                    self.instructions(executed.instructions.iter(), &approve.account, depth + 1);
                }
            }
        }
    }

    fn instruction(&mut self, instruction: &InstructionBox, authority: &AccountId, depth: usize) {
        let any = instruction.as_any();
        if let Some(RegisterBox::Account(register)) = any.downcast_ref::<RegisterBox>() {
            if let Some(controller) = register.object.controller() {
                self.observe(controller);
            }
        } else if let Some(replace) = any.downcast_ref::<ReplaceAccountController>() {
            self.observe(&replace.new_controller);
        } else if let Some(add) = any.downcast_ref::<AddSignatory>() {
            self.rekey(&add.account, Rekey::Add(add.signatory.clone()));
        } else if let Some(remove) = any.downcast_ref::<RemoveSignatory>() {
            self.rekey(&remove.account, Rekey::Remove(remove.signatory.clone()));
        } else if let Some(quorum) = any.downcast_ref::<SetAccountQuorum>() {
            self.rekey(&quorum.account, Rekey::Quorum(quorum.quorum.get()));
        } else if let Some(finalize) = any.downcast_ref::<FinalizeAccountRecovery>() {
            self.finalize_recovery(finalize);
        } else {
            let selection = self.world.runtime_selection();
            // A non-carrier cannot write a controller record here. Avoid building
            // a discarded conversion error for every such instruction. All custom
            // payloads still go through the selected decoder at this exact point.
            if !MultisigInstructionBox::is_instruction_candidate(instruction) {
                return;
            }
            let Ok(multisig) =
                crate::runtime::ironwood::admission::multisig_instruction(instruction, selection)
            else {
                return;
            };
            match multisig {
                MultisigInstructionBox::Register(register) => {
                    self.charge(AccountController::multisig(register.spec.policy().clone()));
                }
                MultisigInstructionBox::Propose(propose) => self.propose(&propose, authority),
                MultisigInstructionBox::Approve(approve) => {
                    self.approve(&approve, authority, depth);
                }
                _ => {}
            }
        }
    }
}

/// Write 3's part of [`quoted_controller_record_gas`]: the authority's key when its
/// single-key authority has no record yet, otherwise `0`. A refused or unreadable witness
/// quotes `0`, since such a transaction is refused before it is charged.
fn quoted_authority_record_gas(world: &impl WorldReadOnly, subject: FeeQuoteSubject<'_>) -> u64 {
    let controller = match subject {
        FeeQuoteSubject::Signed(transaction)
        | FeeQuoteSubject::Execution(&super::ExecutionFeeInput { transaction, .. }) => {
            // A present record admits only Recorded or a refusal, both
            // priced at zero. This is a write quote only. Actual admission
            // and execution still bind the witness and check for conflict.
            let record = world.account_controller(transaction.authority());
            if record.is_some() && norito::core::unmetered_encode_root() {
                return 0;
            }
            let Ok(witness) = transaction.bound_authority_witness() else {
                return 0;
            };
            match authority_record_step(record, witness.view()) {
                Ok(AuthorityRecordStep::Write(controller)) => controller,
                _ => return 0,
            }
        }
        FeeQuoteSubject::Draft { payload, witness } => {
            // The witness the draft's signer will attach, under the binding steps W1, W2
            // to W4 that admission runs on it (section 5.3); a witness admission would
            // refuse quotes `0`, as a refused signed witness does.
            let authority = &payload.authority;
            let witness = witness.view();
            if authority.class() == AccountClass::Protocol
                || witness.class() != authority.class()
                || witness.check_structure().is_err()
                || !witness.binds(authority)
            {
                return 0;
            }
            match authority_record_step(world.account_controller(authority), witness) {
                Ok(AuthorityRecordStep::Write(controller)) => controller,
                _ => return 0,
            }
        }
    };
    crate::gas::account_controller_record_gas(&controller)
}

#[cfg(test)]
mod tests {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::account::{MultisigMember, MultisigPolicy};

    use super::*;

    fn key(seed: u8) -> iroha_crypto::PublicKey {
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
            .public_key()
            .clone()
    }

    fn policy(seeds: &[u8]) -> MultisigPolicy {
        MultisigPolicy::new(
            1,
            seeds
                .iter()
                .map(|seed| MultisigMember::new(key(*seed), 1).expect("member"))
                .collect(),
        )
        .expect("policy")
    }

    /// Open item 21: the quote prices a registration from its supplied policy once, and a
    /// rekey that follows it in the same transaction from the record the registration
    /// writes; a rekey of an account with no multisig record quotes nothing.
    #[test]
    fn the_quote_prices_registration_and_the_rekeys_that_follow_it() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_executor_data_model::isi::multisig::{MultisigRegister, MultisigSpec};
        use iroha_model_base::chain::ChainId;

        let state = State::new_with_chain(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from("controller-record-quote"),
        );
        let view = state.view();
        let spec = MultisigSpec::new(
            policy(&[1, 2]),
            core::num::NonZeroU64::new(60_000).expect("TTL"),
        );
        let account = spec.account_id();
        let added =
            crate::smartcontracts::isi::multisig::policy_with_signatory(spec.policy(), key(3))
                .expect("policy with the added key");
        let register: InstructionBox = MultisigRegister::from_spec(None, spec.clone()).into();
        let instructions: [InstructionBox; 4] = [
            register.clone(),
            register,
            AddSignatory::new(account, key(3)).into(),
            AddSignatory::new(AccountId::new(key(4)), key(5)).into(),
        ];
        let mut records = QuotedRecords::new(view.world(), 0, None, u64::MAX);
        records.instructions(instructions.iter(), &AccountId::new(key(9)), 0);
        assert_eq!(
            records.gas,
            crate::gas::account_controller_record_gas(&AccountController::multisig(
                spec.policy().clone()
            )) + crate::gas::account_controller_record_gas(&AccountController::multisig(added))
        );
    }

    /// F2: the simulation stops once its record gas, or the work it counts, exceeds the
    /// block gas limit, and the quote then prices saturated gas; within the limit it prices
    /// every record (positive controls).
    #[test]
    fn the_simulation_stops_once_gas_or_work_exceeds_the_block_gas_limit() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_executor_data_model::isi::multisig::{MultisigRegister, MultisigSpec};
        use iroha_model_base::chain::ChainId;

        let state = State::new_with_chain(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from("controller-record-quote-budget"),
        );
        let view = state.view();
        let ttl = core::num::NonZeroU64::new(60_000).expect("TTL");
        let seeds: [&[u8]; 3] = [&[1, 2], &[3, 4], &[5, 6]];
        let specs = seeds.map(|seeds| MultisigSpec::new(policy(seeds), ttl));
        let gas = |spec: &MultisigSpec| {
            crate::gas::account_controller_record_gas(&AccountController::multisig(
                spec.policy().clone(),
            ))
        };
        let register = |spec: &MultisigSpec| -> InstructionBox {
            MultisigRegister::from_spec(None, spec.clone()).into()
        };
        let authority = AccountId::new(key(9));
        // The quoted record gas and whether the last registration was simulated.
        let simulate = |limit: u64, instructions: &[InstructionBox]| {
            let mut quote = QuotedRecords::new(view.world(), 0, None, limit);
            quote.instructions(instructions.iter(), &authority, 0);
            (
                quote.quoted_gas(),
                quote.records.contains_key(&specs[2].account_id()),
            )
        };
        let all: Vec<InstructionBox> = specs.iter().map(register).collect();
        let total: u64 = specs.iter().map(gas).sum();
        assert_eq!(simulate(total, &all), (total, true));
        // The second registration takes the record gas, and the work with it, past the
        // limit: the third is never simulated.
        assert_eq!(simulate(gas(&specs[0]), &all), (u64::MAX, false));
        // Work alone past the limit, the gas within it: a repeated registration charges
        // once but is computed each time.
        let once = gas(&specs[0]);
        let repeated = |count| -> Vec<InstructionBox> {
            core::iter::repeat_n(register(&specs[0]), count).collect()
        };
        assert_eq!(simulate(2 * once, &repeated(2)).0, once);
        assert_eq!(simulate(2 * once, &repeated(3)).0, u64::MAX);
    }

    #[test]
    fn unrelated_instructions_preserve_controller_quote_work_and_limits() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_data_model::{
            asset::AssetId,
            isi::{CustomInstruction, Transfer},
            sccp::escrow::sccp_taira_xor_asset_definition_id,
        };
        use iroha_executor_data_model::isi::multisig::{MultisigRegister, MultisigSpec};

        let state = State::new_for_testing(
            World::with([], [], []),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let view = state.view();
        let authority = AccountId::new(key(9));
        let transfer: InstructionBox = Transfer::asset_quantity(
            AssetId::of(sccp_taira_xor_asset_definition_id(), authority.clone()),
            1_u32,
            AccountId::new(key(8)),
        )
        .into();
        assert!(!MultisigInstructionBox::is_instruction_candidate(&transfer));
        let spec = MultisigSpec::new(policy(&[1, 2]), core::num::NonZeroU64::MIN);
        let registration: InstructionBox = MultisigRegister::from_spec(None, spec.clone()).into();
        let mixed = [
            transfer.clone(),
            CustomInstruction::new("other custom instruction").into(),
            registration.clone(),
            transfer,
            registration.clone(),
        ];
        let reference = [registration.clone(), registration];
        let simulate = |limit: u64, rows: &[InstructionBox]| {
            let mut records = QuotedRecords::new(view.world(), 0, None, limit);
            records.instructions(rows.iter(), &authority, 0);
            (records.quoted_gas(), records.work, records.records)
        };
        let (gas, work, records) = simulate(u64::MAX, &reference);
        assert!(gas > 0 && work > gas);
        assert!(records.contains_key(&spec.account_id()));
        for limit in [0, gas, work - 1, work, u64::MAX] {
            assert_eq!(simulate(limit, &mixed), simulate(limit, &reference));
        }
    }

    #[test]
    fn single_key_without_record_writes_its_key() {
        let witness_controller = AccountController::single(key(1));
        let witness = AuthorityWitnessRef::try_from_controller(&witness_controller).unwrap();
        assert_eq!(
            authority_record_step(None, witness),
            Ok(AuthorityRecordStep::Write(AccountController::single(key(
                1
            ))))
        );
    }

    #[test]
    fn multisig_without_record_requires_registration() {
        let witness_controller = AccountController::multisig(policy(&[1, 2]));
        let witness = AuthorityWitnessRef::try_from_controller(&witness_controller).unwrap();
        assert_eq!(
            authority_record_step(None, witness),
            Err(AuthorityRecordRefusal::MultisigRegistrationRequired)
        );
    }

    #[test]
    fn equal_record_passes_and_differing_record_conflicts() {
        let single = AccountController::single(key(1));
        let other_single = AccountController::single(key(2));
        let multisig = AccountController::multisig(policy(&[1, 2]));
        let other_multisig = AccountController::multisig(policy(&[1, 3]));
        for (record, witness_controller, expected) in [
            (&single, &single, Ok(AuthorityRecordStep::Recorded)),
            (&multisig, &multisig, Ok(AuthorityRecordStep::Recorded)),
            (
                &other_single,
                &single,
                Err(AuthorityRecordRefusal::ControllerConflict),
            ),
            (
                &other_multisig,
                &multisig,
                Err(AuthorityRecordRefusal::ControllerConflict),
            ),
            (
                &single,
                &multisig,
                Err(AuthorityRecordRefusal::ControllerConflict),
            ),
        ] {
            let witness = AuthorityWitnessRef::try_from_controller(witness_controller).unwrap();
            assert_eq!(authority_record_step(Some(record), witness), expected);
        }
    }

    #[test]
    fn a_record_is_compared_before_the_class_rules_apply() {
        // Step 2 decides whenever a record exists: a multisig witness with an equal
        // record is not refused by step 1, and a single-key witness with a record is
        // never written again.
        let multisig = AccountController::multisig(policy(&[4, 5]));
        let witness = AuthorityWitnessRef::try_from_controller(&multisig).unwrap();
        assert_eq!(
            authority_record_step(Some(&multisig), witness),
            Ok(AuthorityRecordStep::Recorded)
        );
        let single = AccountController::single(key(6));
        let witness = AuthorityWitnessRef::try_from_controller(&single).unwrap();
        assert_ne!(
            authority_record_step(Some(&single), witness),
            Ok(AuthorityRecordStep::Write(single.clone()))
        );
    }
}
