//! Execution-owned fee basis retained across business rollback.
//!
//! The direct body supplies its actual instruction count and VM/ISI gas. The
//! record closes before Data callbacks; their completed work remains separately
//! accountable to the block. Rejection settlement never executes that work again.
//!
//! The meter also retains the transaction-level controller record charges of
//! `specs/account_id_commitment.md` section 7.1: write 3 (the single-key
//! authority's record, written at the start of execution) and the write-4
//! records `AddSignatory`, `RemoveSignatory`, `SetAccountQuorum` and
//! `FinalizeAccountRecovery` compute from State (open item 21). Their gas joins
//! the fee basis but is not recorded work, so a refusal before the first
//! instruction stays uncharged; a charged rejection writes the write-3 record
//! again in its fee-only overlay.

use super::*;

/// How the Nexus fee applies to one admitted signed body.
#[derive(core::fmt::Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionFeeExemption {
    /// The ordinary fee applies whether the body succeeds or fails.
    Charged,
    /// No fee applies, whether the body succeeds or fails: the initial genesis bootstrap and
    /// the successful-claim exemption.
    Exempt,
    /// No fee applies when the body succeeds. When it fails, the ordinary Nexus fee is charged
    /// within the signed fee intent, when that intent covers it and the payer can pay it;
    /// otherwise the failure is uncharged and keeps its own rejection reason. SCCP exemptions
    /// work this way (`specs/sccp.md` §4.19).
    ExemptOnSuccess,
}

impl ExecutionFeeExemption {
    /// Return whether a successful body skips the fee.
    pub(crate) const fn skips_fee_on_success(self) -> bool {
        !matches!(self, Self::Charged)
    }

    /// Return whether a failed body with actual work owes a rejection fee.
    pub(crate) const fn charges_on_failure(self) -> bool {
        !matches!(self, Self::Exempt)
    }
}

/// Private meter for one admitted signed execution, never caller-supplied costs.
pub struct ExecutionFeeMeter {
    source: iroha_crypto::HashOf<SignedTransaction>,
    // Authenticated by fee admission before this meter opens. Never inferred
    // from the beneficiary, transaction metadata or an instruction argument.
    sponsor: Option<FeeSponsorProgramRevisionKey>,
    proposal: iroha_crypto::HashOf<iroha_data_model::block::BlockHeader>,
    network: iroha_data_model::NetworkId,
    lane: Option<iroha_model_base::topology::LaneId>,
    dataspace: Option<DataSpaceId>,
    index: Option<u64>,
    gas_policy: iroha_config::parameters::actual::Gas,
    parameters: crate::pipeline_gas_policy::RetainedStateParameters,
    tx_bytes_len: usize,
    exemption: ExecutionFeeExemption,
    work: Option<ExecutionFeeWork>,
    /// Write 3: the authority's record written at the start of execution.
    authority_controller_record: Option<(AccountId, iroha_data_model::account::AccountController)>,
    /// Gas reserved for every transaction-level controller record write: write 3, write 2
    /// inside `MultisigRegister` and the State-computed write 4 (open item 21). It joins
    /// the fee basis and, once, the block's gas.
    controller_record_gas: u64,
    /// The part of `controller_record_gas` reserved by instructions (writes 2 and 4).
    instruction_record_gas: u64,
    /// For an executable whose fee quote prices its declared gas limit (contract code and the
    /// generic carrier, `prices_declared_gas_limit`), that limit, which bounds its recorded
    /// work and its instruction-level record writes together: the quote prices the limit once
    /// and adds nothing for writes made by nested execution. `None` for native instructions,
    /// whose writes the quote prices exactly.
    instruction_record_gas_cap: Option<u64>,
    closed: bool,
}

/// Open item 21 (`specs/account_id_commitment.md` section 11), the owner decision this
/// module isolates: whether reserved controller record gas counts toward
/// `gas_limit_per_block`. The provisional ruling counts it. Setting this to `false` is the
/// other option: every block component of record gas becomes zero
/// ([`StateTransaction::block_controller_record_gas`]), so the block checks
/// (`Executor::enforce_transaction_gas_fits_block`, the reservation check below and the
/// completed-output accounting in `state/output_producer.rs` and
/// `state/output_network.rs`) and the execution budgets see none of it, while the fee
/// basis is unchanged.
const CONTROLLER_RECORD_GAS_COUNTS_TOWARD_BLOCK: bool = true;

/// The part of a reserved controller record gas `gas` that counts toward the block's gas:
/// all of it, or none when record gas is left out of the block. The only reader of
/// [`CONTROLLER_RECORD_GAS_COUNTS_TOWARD_BLOCK`], so deciding item 21 changes this function
/// alone.
const fn controller_record_gas_toward_block(gas: u64) -> u64 {
    if CONTROLLER_RECORD_GAS_COUNTS_TOWARD_BLOCK {
        gas
    } else {
        0
    }
}

/// The bound [`ExecutionFeeMeter::instruction_record_gas_cap`] for `transaction` under
/// `selection`: its declared gas limit exactly when its fee quote prices that limit
/// (`prices_declared_gas_limit`, the generic carrier included).
fn instruction_record_gas_cap(
    selection: &iroha_data_model::runtime::definition::RootSelectionV1,
    transaction: &SignedTransaction,
) -> Result<Option<u64>, ValidationFail> {
    let prices_limit = prices_declared_gas_limit(selection, transaction.instructions())
        .map_err(|error| ValidationFail::InternalError(error.to_string()))?;
    Ok(prices_limit.then(|| {
        transaction
            .fee_payment_intent()
            .gas_limit()
            .map_or(0, core::num::NonZeroU64::get)
    }))
}

struct ExecutionFeeWork {
    instructions: usize,
    gas: u64,
}

/// Consuming fee authority from an actual admitted and attempted signed body.
/// It carries no business effects and cannot be cloned or built from a result.
pub struct ExecutionFeeSettlement {
    meter: ExecutionFeeMeter,
}

/// Distinguish a broken local owner from a legitimate fee-charge rejection.
pub enum ExecutionFeeSettlementError {
    /// Retained authority cannot be applied to the supplied fresh overlay.
    Owner(String),
    /// The authenticated charge could not be applied; its overlay must roll back.
    Charge(ValidationFail),
}

impl StateTransaction<'_, '_> {
    /// Freeze the exact admitted fee policy before any signed body effects.
    pub(crate) fn begin_execution_fee_meter(
        &mut self,
        transaction: &SignedTransaction,
        tx_bytes_len: usize,
        exemption: ExecutionFeeExemption,
    ) -> Result<(), ValidationFail> {
        if self.execution_fee_meter.is_some() {
            return Err(ValidationFail::InternalError(
                "signed execution already owns a fee meter".into(),
            ));
        }
        let instruction_record_gas_cap =
            instruction_record_gas_cap(self.world.runtime_selection.get(), transaction)?;
        self.execution_fee_meter = Some(ExecutionFeeMeter {
            source: transaction.hash(),
            sponsor: transaction
                .fee_payment_intent()
                .sponsor_program()
                .filter(|_| !exemption.skips_fee_on_success())
                .map(|(program, revision)| {
                    FeeSponsorProgramRevisionKey::new(program.clone(), revision)
                }),
            proposal: self.curr_block_hash(),
            network: self.network_id,
            lane: self.current_lane_id,
            dataspace: self.current_dataspace_id,
            index: self.current_entrypoint_index,
            gas_policy: self.pipeline.gas.clone(),
            // Share the exact committed predecessor; local authoring recipes and
            // transaction-local parameter writes cannot select monetary policy.
            parameters: root_fees::execution_parameters(self).clone(),
            tx_bytes_len,
            exemption,
            work: None,
            authority_controller_record: None,
            controller_record_gas: 0,
            instruction_record_gas: 0,
            instruction_record_gas_cap,
            closed: false,
        });
        Ok(())
    }

    /// The admitted program paying for this signed body, while it executes.
    /// The meter can outlive the body for settlement, but later callbacks
    /// cannot inherit sponsorship. A mismatched source cannot drop a conflict.
    pub(crate) fn admitted_fee_sponsor(
        &self,
    ) -> Result<Option<&FeeSponsorProgramRevisionKey>, ValidationFail> {
        let Some(meter) = self.execution_fee_meter.as_ref().filter(|m| !m.closed) else {
            return Ok(None);
        };
        if meter.sponsor.is_some() && self.current_tx_hash != Some(meter.source) {
            return Err(ValidationFail::InternalError(
                "fee sponsor differs from the executing signed source".into(),
            ));
        }
        Ok(meter.sponsor.as_ref())
    }

    /// Reserve write 3 (`specs/account_id_commitment.md` section 7.1) before its record is
    /// inserted: the record of the single-key authority `id` and its gas. Its gas joins
    /// the fee basis and the block's gas but is not recorded work; a charged rejection
    /// writes the record again.
    ///
    /// # Errors
    ///
    /// `NotPermitted` when the reservation does not fit the block (open item 21).
    pub(crate) fn reserve_execution_fee_authority_controller(
        &mut self,
        id: AccountId,
        controller: iroha_data_model::account::AccountController,
        gas: u64,
    ) -> Result<(), ValidationFail> {
        let Some(meter) = self.execution_fee_meter.as_ref() else {
            return Ok(());
        };
        if meter.closed {
            return Ok(());
        }
        if meter.authority_controller_record.is_some() || meter.work.is_some() {
            return Err(ValidationFail::InternalError(
                "the authority's controller record must be written once, before any work".into(),
            ));
        }
        let reserved = checked_record_gas(meter.controller_record_gas, gas)?;
        self.ensure_controller_record_gas_fits_block(reserved)?;
        if let Some(meter) = self.execution_fee_meter.as_mut() {
            meter.authority_controller_record = Some((id, controller));
            meter.controller_record_gas = reserved;
        }
        Ok(())
    }

    /// Reserve the gas of an instruction's controller record write before the record is
    /// inserted (open item 21): write 2 inside `MultisigRegister` and the State-computed
    /// write 4 (`AddSignatory`, `RemoveSignatory`, `SetAccountQuorum`,
    /// `FinalizeAccountRecovery`). Outside an open signed-execution meter there is no fee
    /// and nothing to reserve.
    ///
    /// # Errors
    ///
    /// `NotPermitted` when the reservation does not fit the block, or when, for an
    /// executable that runs contract code, it and the work recorded so far exceed the
    /// declared gas limit (the bound its fee quote priced once).
    pub(crate) fn reserve_controller_record_gas(&mut self, gas: u64) -> Result<(), ValidationFail> {
        let Some(meter) = self.execution_fee_meter.as_ref() else {
            return Ok(());
        };
        if meter.closed {
            return Ok(());
        }
        let instruction_reserved = checked_record_gas(meter.instruction_record_gas, gas)?;
        if let Some(cap) = meter.instruction_record_gas_cap {
            let work = meter.work.as_ref().map_or(0, |work| work.gas);
            if u128::from(work) + u128::from(instruction_reserved) > u128::from(cap) {
                return Err(ValidationFail::NotPermitted(format!(
                    "controller record gas {instruction_reserved} and work gas {work} exceed the declared gas limit {cap}"
                )));
            }
        }
        let reserved = checked_record_gas(meter.controller_record_gas, gas)?;
        self.ensure_controller_record_gas_fits_block(reserved)?;
        if let Some(meter) = self.execution_fee_meter.as_mut() {
            meter.instruction_record_gas = instruction_reserved;
            meter.controller_record_gas = reserved;
        }
        Ok(())
    }

    /// The part of the open root meter's record gas that instructions reserved (writes 2
    /// and 4), which a later contract call of a batch leaves out of its gas limit; `0`
    /// without an open meter.
    pub(crate) fn execution_fee_instruction_record_gas(&self) -> u64 {
        self.execution_fee_meter
            .as_ref()
            .filter(|meter| !meter.closed)
            .map_or(0, |meter| meter.instruction_record_gas)
    }

    /// The gas limit a later contract call of a batch runs with, after the batch's work
    /// `work_gas_used` so far (`specs/account_id_commitment.md` section 7.1): the declared
    /// `signed_gas_limit` less that work and the instruction-level record gas reserved so far,
    /// which the limit also bounds, and at most the block's gas left for work, read afresh
    /// since earlier items may have reserved record gas (open item 21).
    pub(crate) fn batch_contract_call_gas_limit(
        &self,
        signed_gas_limit: Option<u64>,
        work_gas_used: u64,
    ) -> u64 {
        live_batch_contract_execution_limit(
            signed_gas_limit,
            work_gas_used.saturating_add(self.execution_fee_instruction_record_gas()),
            self.block_gas_remaining_for_work(),
            self.last_tx_gas_used,
        )
    }

    /// The controller record gas the open root meter reserved, which the fee charges add
    /// to their instruction and VM gas; `0` without an open meter.
    pub(crate) fn execution_fee_controller_record_gas(&self) -> u64 {
        self.execution_fee_meter
            .as_ref()
            .filter(|meter| !meter.closed)
            .map_or(0, |meter| meter.controller_record_gas)
    }

    /// The controller record gas this transaction reserved, as a component of the block's
    /// gas (open item 21): counted once by the block checks and the completed output,
    /// whether or not a fee is charged, and also after the meter closes. `0` when record
    /// gas is left out of the block ([`controller_record_gas_toward_block`]).
    pub(crate) fn block_controller_record_gas(&self) -> u64 {
        controller_record_gas_toward_block(
            self.execution_fee_meter
                .as_ref()
                .map_or(0, |meter| meter.controller_record_gas),
        )
    }

    /// Block gas left for this transaction's instruction and VM work: the limit less the
    /// block's earlier gas and the record gas this transaction reserved; `u64::MAX` when
    /// the block has no limit.
    pub(crate) fn block_gas_remaining_for_work(&self) -> u64 {
        if self.gas_limit_per_block == 0 {
            return u64::MAX;
        }
        self.gas_limit_per_block
            .saturating_sub(self.gas_used_in_block_so_far)
            .saturating_sub(self.block_controller_record_gas())
    }

    /// Check a total reservation `reserved` against the block, beside the block's earlier
    /// gas and this transaction's gas so far, as separate components.
    fn ensure_controller_record_gas_fits_block(&self, reserved: u64) -> Result<(), ValidationFail> {
        let reserved = controller_record_gas_toward_block(reserved);
        if reserved == 0 {
            return Ok(());
        }
        let limit = self.gas_limit_per_block;
        let components = [
            self.gas_used_in_block_so_far,
            self.last_tx_gas_used,
            reserved,
        ];
        if crate::gas::gas_components_fit_block_limit(limit, components) {
            return Ok(());
        }
        let total: u128 = components.iter().copied().map(u128::from).sum();
        Err(ValidationFail::NotPermitted(format!(
            "block gas limit exceeded by controller record gas: {total} > {limit}"
        )))
    }

    /// Record the actual authored/replayed instruction set when execution starts.
    pub(crate) fn record_execution_fee_instructions(
        &mut self,
        count: usize,
        gas: u64,
    ) -> Result<(), ValidationFail> {
        let Some(meter) = self.execution_fee_meter.as_mut() else {
            return Ok(());
        };
        if meter.closed {
            return Ok(());
        }
        if meter.work.is_some() {
            return Err(ValidationFail::InternalError(
                "direct instruction fee work was recorded twice".into(),
            ));
        }
        meter.work = Some(ExecutionFeeWork {
            instructions: count,
            gas,
        });
        Ok(())
    }

    /// Retain actual completed VM work, including a guest or artifact failure.
    /// Batch calls add to the already metered authored instruction set. A closed
    /// root never adopts later callback work as another direct-body fee basis.
    pub(crate) fn record_execution_fee_vm_work(&mut self, gas: u64) -> Result<(), ValidationFail> {
        let Some(meter) = self.execution_fee_meter.as_mut() else {
            return Ok(());
        };
        if meter.closed {
            return Ok(());
        }
        let work = meter.work.get_or_insert(ExecutionFeeWork {
            instructions: 0,
            gas: 0,
        });
        work.gas = work.gas.checked_add(gas).ok_or_else(|| {
            ValidationFail::InternalError("direct VM fee work overflows u64".into())
        })?;
        Ok(())
    }

    /// Finish the root meter before later callback traversal can alter its costs.
    pub(crate) fn close_execution_fee_meter(&mut self) {
        if let Some(meter) = self.execution_fee_meter.as_mut() {
            meter.closed = true;
        }
    }

    /// Transfer the sole fee record before dropping the failed business overlay.
    /// Admission-only failures and always-exempt roots have no chargeable record; a root
    /// exempt on success only (SCCP) keeps its record (`specs/sccp.md` §4.19).
    pub(crate) fn take_execution_fee_settlement(
        &mut self,
    ) -> Result<Option<ExecutionFeeSettlement>, String> {
        let Some(meter) = self.execution_fee_meter.take() else {
            return Ok(None);
        };
        if !meter.closed {
            return Err("execution fee meter was not closed by its actual root".into());
        }
        Ok(
            (meter.work.is_some() && meter.exemption.charges_on_failure())
                .then_some(ExecutionFeeSettlement { meter }),
        )
    }
}

fn checked_record_gas(reserved: u64, gas: u64) -> Result<u64, ValidationFail> {
    reserved.checked_add(gas).ok_or_else(|| {
        ValidationFail::InternalError("controller record fee gas overflows u64".into())
    })
}

impl ExecutionFeeSettlement {
    /// Charge the retained direct-body basis in its exact fresh fee-only overlay.
    /// Work was already counted by the failed execution owner. Charging its price
    /// must not reserve or count that gas a second time against the block ceiling.
    pub(crate) fn settle(
        self,
        state: &mut StateTransaction<'_, '_>,
        transaction: &SignedTransaction,
    ) -> Result<bool, ExecutionFeeSettlementError> {
        let meter = self.meter;
        if meter.source != transaction.hash()
            || meter.proposal != state.curr_block_hash()
            || meter.network != state.network_id
            || meter.lane != state.current_lane_id
            || meter.dataspace != state.current_dataspace_id
            || meter.dataspace != state.world.current_dataspace_id
            || meter.index != state.current_entrypoint_index
            || state.current_tx_hash != Some(meter.source)
            || state.tx_call_hash
                != Some(iroha_crypto::Hash::from(transaction.hash_as_entrypoint()))
            || state.last_tx_gas_used != 0
            || state.execution_fee_meter.is_some()
            || !meter
                .parameters
                .same_version(root_fees::execution_parameters(state))
        {
            return Err(ExecutionFeeSettlementError::Owner(
                "rejection fee record differs from its exact fresh source overlay".into(),
            ));
        }
        let work = meter.work.ok_or_else(|| {
            ExecutionFeeSettlementError::Owner("fee settlement lost its actual direct work".into())
        })?;
        // The controller record gas joins the retained basis (section 7.1).
        let gas = work
            .gas
            .checked_add(meter.controller_record_gas)
            .ok_or_else(|| {
                ExecutionFeeSettlementError::Owner("rejection fee gas overflows u64".into())
            })?;
        let authority_controller_record = meter.authority_controller_record;
        // The charge routine below borrows this same predecessor owner. Keep the
        // local authoring recipe untouched, including the zero-charge return.
        let nexus_fees = meter.parameters.root_fees().ok_or_else(|| {
            ExecutionFeeSettlementError::Owner(
                "rejection fee record has no original committed root fee policy".into(),
            )
        })?;
        state.pipeline.gas = meter.gas_policy;
        let on_success_only = meter.exemption == ExecutionFeeExemption::ExemptOnSuccess;
        // A root exempt on success was admitted without a fee quote, so its rejection tail
        // reserved no PipelineGas transfer: its failure is charged the Nexus fee only.
        let gas_asset = transaction
            .fee_payment_intent()
            .charge_limits()
            .iter()
            .find(|limit| limit.kind == FeeChargeKind::PipelineGas)
            .map(|limit| limit.asset_definition_id.canonical_address())
            .filter(|_| !on_success_only);
        let pipeline_charge =
            should_charge_pipeline_gas_asset(false, nexus_fees, gas_asset.as_deref())
                && gas_asset.is_some()
                && gas != 0;
        let nexus_charge =
            compute_nexus_fee_amount(nexus_fees, meter.tx_bytes_len, work.instructions, gas)
                .map_err(ExecutionFeeSettlementError::Charge)?;
        if !pipeline_charge && nexus_charge.is_zero() {
            return Ok(false);
        }
        let sponsor = transaction
            .fee_payment_intent()
            .sponsor_program()
            .map(|(id, _)| id.clone());
        if should_charge_pipeline_gas_asset(false, nexus_fees, gas_asset.as_deref())
            && let Some(asset) = gas_asset
        {
            Executor::charge_pipeline_gas_asset_fee(
                state,
                transaction.authority(),
                transaction,
                &asset,
                gas,
                sponsor.as_ref(),
            )
            .map_err(ExecutionFeeSettlementError::Charge)?;
        }
        match Executor::charge_nexus_fees(
            state,
            transaction.authority(),
            transaction,
            sponsor.as_ref(),
            meter.tx_bytes_len,
            work.instructions,
            gas,
        ) {
            Ok(()) => {}
            // A fee its signed intent does not cover, or its payer cannot pay, is not charged
            // to a root exempt on success; the failure keeps its own rejection reason and the
            // caller drops this fee-only overlay. A local deferral is never absorbed.
            Err(_) if on_success_only && !state.is_execution_deferred() => return Ok(false),
            Err(error) => return Err(ExecutionFeeSettlementError::Charge(error)),
        }
        // A charged rejection keeps the authority's record with the fee that paid for it
        // (`specs/account_id_commitment.md` section 7.1, write 3).
        if let Some((id, controller)) = authority_controller_record {
            state
                .world
                .record_account_controller(&id, &controller)
                .map_err(|error| {
                    ExecutionFeeSettlementError::Owner(format!(
                        "rejection fee overlay cannot keep the authority's controller record: {error}"
                    ))
                })?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::ExecutionFeeExemption;

    /// Open item 21: a reservation counts toward the fee basis while the meter is open and
    /// toward the block's gas until the transaction completes, as a separate component;
    /// one that does not fit the block is refused and leaves the reservation unchanged.
    #[test]
    fn record_gas_reservations_count_toward_the_block_and_the_fee_basis() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::{
            ValidationFail,
            account::AccountId,
            block::BlockHeader,
            isi::InstructionBox,
            transaction::{FeePaymentIntent, TransactionBuilder},
        };
        use iroha_model_base::chain::ChainId;

        let state = State::new_with_chain(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from("record-gas-reservation"),
        );
        let key = KeyPair::from_seed(vec![0x21; 32], Algorithm::Ed25519);
        let signed = TransactionBuilder::new(
            *state.network_id_ref(),
            AccountId::new(key.public_key().clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(Vec::<InstructionBox>::new())
        .sign(key.private_key());
        let mut block = state.block(BlockHeader::new(
            core::num::NonZeroU64::new(1).expect("height"),
            None,
            None,
            0,
            0,
        ));
        let mut tx = block.transaction();
        tx.gas_limit_per_block = 1_000;
        tx.gas_used_in_block_so_far = 900;
        tx.last_tx_gas_used = 50;
        // Outside a signed execution there is no fee and nothing to reserve.
        tx.reserve_controller_record_gas(500)
            .expect("no meter, no reservation");
        assert_eq!(tx.block_controller_record_gas(), 0);
        tx.begin_execution_fee_meter(&signed, 1, ExecutionFeeExemption::Charged)
            .expect("meter");
        tx.reserve_controller_record_gas(40)
            .expect("fits the block");
        assert_eq!(tx.execution_fee_controller_record_gas(), 40);
        assert_eq!(tx.block_controller_record_gas(), 40);
        assert_eq!(tx.block_gas_remaining_for_work(), 60);
        // 900 + 50 + (40 + 20) exceeds 1000.
        assert!(matches!(
            tx.reserve_controller_record_gas(20),
            Err(ValidationFail::NotPermitted(_))
        ));
        assert_eq!(tx.block_controller_record_gas(), 40);
        // A closed meter no longer prices fees, but the block still counts its reservation.
        tx.close_execution_fee_meter();
        assert_eq!(tx.execution_fee_controller_record_gas(), 0);
        assert_eq!(tx.block_controller_record_gas(), 40);
        tx.gas_limit_per_block = 0;
        assert_eq!(tx.block_gas_remaining_for_work(), u64::MAX);
    }

    /// Open item 21: for an executable that runs contract code, the declared gas limit,
    /// which the fee quote prices once, bounds the recorded work and the instruction-level
    /// record gas together.
    #[test]
    fn contract_code_work_and_record_gas_share_the_declared_gas_limit() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::{
            ValidationFail,
            account::AccountId,
            block::BlockHeader,
            transaction::{Executable, FeePaymentIntent, IvmBytecode, TransactionBuilder},
        };
        use iroha_model_base::chain::ChainId;

        let state = State::new_with_chain(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from("record-gas-contract-limit"),
        );
        let key = KeyPair::from_seed(vec![0x22; 32], Algorithm::Ed25519);
        let signed = TransactionBuilder::new(
            *state.network_id_ref(),
            AccountId::new(key.public_key().clone()),
            FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(100)),
        )
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(vec![0; 4])))
        .sign(key.private_key());
        let mut block = state.block(BlockHeader::new(
            core::num::NonZeroU64::new(1).expect("height"),
            None,
            None,
            0,
            0,
        ));
        let mut tx = block.transaction();
        tx.begin_execution_fee_meter(&signed, 1, ExecutionFeeExemption::Charged)
            .expect("meter");
        tx.record_execution_fee_vm_work(70).expect("VM work");
        tx.reserve_controller_record_gas(30)
            .expect("work and record gas reach the limit exactly");
        assert_eq!(tx.execution_fee_instruction_record_gas(), 30);
        // 70 + (30 + 1) exceeds the declared 100.
        assert!(matches!(
            tx.reserve_controller_record_gas(1),
            Err(ValidationFail::NotPermitted(_))
        ));
        assert_eq!(tx.execution_fee_instruction_record_gas(), 30);
        assert_eq!(tx.execution_fee_controller_record_gas(), 30);
    }

    /// t3: after a refused reservation, a rejection's fee basis is its work, write 3's record
    /// gas and the earlier reservations, and the settlement carries write 3's record to
    /// re-write it with a nonzero charge (`settle`; end to end in
    /// `output_network_fee_tests::fee_only_settlement_does_not_charge_completed_work_again_at_the_block_limit`).
    #[test]
    fn a_refused_reservation_leaves_work_write_3_and_earlier_reservations_in_the_basis() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::{
            ValidationFail,
            account::{AccountController, AccountId},
            block::BlockHeader,
            transaction::{Executable, FeePaymentIntent, IvmBytecode, TransactionBuilder},
        };
        use iroha_model_base::chain::ChainId;

        let state = State::new_with_chain(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from("record-gas-rejection-basis"),
        );
        let key = KeyPair::from_seed(vec![0x24; 32], Algorithm::Ed25519);
        let authority = AccountId::new(key.public_key().clone());
        let signed = TransactionBuilder::new(
            *state.network_id_ref(),
            authority.clone(),
            FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(100)),
        )
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(vec![0; 4])))
        .sign(key.private_key());
        let mut block = state.block(BlockHeader::new(
            core::num::NonZeroU64::new(1).expect("height"),
            None,
            None,
            0,
            0,
        ));
        let mut tx = block.transaction();
        tx.begin_execution_fee_meter(&signed, 1, ExecutionFeeExemption::Charged)
            .expect("meter");
        super::super::controller_record::ensure_authority_controller_record(
            &mut tx, &authority, &signed,
        )
        .expect("write 3");
        let write_3 = crate::gas::account_controller_record_gas(&AccountController::single(
            key.public_key().clone(),
        ));
        tx.record_execution_fee_vm_work(70).expect("VM work");
        tx.reserve_controller_record_gas(30)
            .expect("an earlier reservation");
        assert!(matches!(
            tx.reserve_controller_record_gas(1),
            Err(ValidationFail::NotPermitted(_))
        ));
        tx.close_execution_fee_meter();
        let settlement = tx
            .take_execution_fee_settlement()
            .expect("closed meter")
            .expect("a charged rejection");
        let meter = &settlement.meter;
        assert_eq!(
            meter.work.as_ref().expect("work").gas + meter.controller_record_gas,
            70 + write_3 + 30
        );
        assert!(matches!(
            &meter.authority_controller_record,
            Some((id, controller))
                if id == &authority && controller == &AccountController::single(key.public_key().clone())
        ));
    }

    /// F6: the execution-start step the executor runs after the fee meter opens
    /// (`specs/account_id_commitment.md` section 7.1, checks 1 and 2). A multisig authority
    /// without a record is refused with `MultisigRegistrationRequired`, and a single-key
    /// authority whose record differs from its witness with `AccountControllerConflict`;
    /// neither reserves record gas or writes a record. A matching record passes with no
    /// reservation either.
    #[test]
    fn execution_start_refuses_an_unregistered_multisig_and_a_conflicting_record() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World, WorldReadOnly as _},
        };
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::{
            ValidationFail,
            account::{AccountController, AccountId, MultisigMember, MultisigPolicy},
            block::BlockHeader,
            isi::error::{AccountAdmissionError, InstructionExecutionError},
            prelude::{Level, Log},
            transaction::{FeePaymentIntent, TransactionBuilder},
        };
        use iroha_model_base::chain::ChainId;
        use mv::storage::StorageReadOnly as _;

        let state = State::new_with_chain(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from("execution-start-refusals"),
        );
        let network = *state.network_id_ref();
        let keys: Vec<KeyPair> = (0..2_u8)
            .map(|seed| KeyPair::from_seed(vec![0x30 + seed; 32], Algorithm::Ed25519))
            .collect();
        let policy = MultisigPolicy::new(
            2,
            keys.iter()
                .map(|key| MultisigMember::new(key.public_key().clone(), 1).expect("member"))
                .collect(),
        )
        .expect("policy");
        let multisig = AccountId::new_multisig(policy.clone());
        let multisig_signed = TransactionBuilder::new(
            network,
            multisig.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "unregistered multisig".into())])
        .sign_multisig_with_policy(&policy, keys.iter().map(KeyPair::private_key));
        let single = AccountId::new(keys[0].public_key().clone());
        let single_signed = TransactionBuilder::new(
            network,
            single.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "recorded single key".into())])
        .sign(keys[0].private_key());
        let mut block = state.block(BlockHeader::new(
            core::num::NonZeroU64::new(2).expect("height"),
            None,
            None,
            0,
            0,
        ));
        let mut tx = block.transaction();
        let admission = |result: Result<(), ValidationFail>| match result {
            Err(ValidationFail::InstructionFailed(
                InstructionExecutionError::AccountAdmission(error),
            )) => error,
            other => panic!("expected an admission refusal, got {other:?}"),
        };
        let records = |tx: &crate::state::StateTransaction<'_, '_>| {
            tx.world.account_controllers.iter().count()
        };

        tx.begin_execution_fee_meter(&multisig_signed, 1, ExecutionFeeExemption::Charged)
            .expect("meter");
        assert_eq!(
            admission(
                super::super::controller_record::ensure_authority_controller_record(
                    &mut tx,
                    &multisig,
                    &multisig_signed,
                )
            ),
            AccountAdmissionError::MultisigRegistrationRequired
        );
        assert_eq!(records(&tx), 0);
        tx.close_execution_fee_meter();
        let settlement = tx.take_execution_fee_settlement().expect("closed meter");
        assert!(settlement.is_none_or(|settlement| {
            settlement.meter.controller_record_gas == 0
                && settlement.meter.authority_controller_record.is_none()
        }));

        let quote =
            |tx: &crate::state::StateTransaction<'_, '_>,
             signed: &iroha_data_model::transaction::SignedTransaction| {
                let run = || {
                    super::super::controller_record::quoted_controller_record_gas(
                        &tx.world,
                        super::super::FeeQuoteSubject::Signed(signed),
                        0,
                    )
                    .unwrap()
                };
                let gas = run();
                let _meter = norito::core::EncodeValueDepthGuard::enter().unwrap();
                assert_eq!(gas, run());
                gas
            };
        assert!(quote(&tx, &single_signed) > 0);
        assert_eq!(quote(&tx, &multisig_signed), 0);
        // A record that differs from the witness, as only a fixture can insert one.
        let other = AccountController::single(keys[1].public_key().clone());
        tx.world
            .account_controllers
            .insert(single.clone(), other.clone());
        assert_eq!(quote(&tx, &single_signed), 0);
        tx.begin_execution_fee_meter(&single_signed, 1, ExecutionFeeExemption::Charged)
            .expect("meter");
        assert_eq!(
            admission(
                super::super::controller_record::ensure_authority_controller_record(
                    &mut tx,
                    &single,
                    &single_signed,
                )
            ),
            AccountAdmissionError::AccountControllerConflict
        );
        assert_eq!(tx.world.account_controller(&single), Some(&other));
        tx.close_execution_fee_meter();
        let settlement = tx.take_execution_fee_settlement().expect("closed meter");
        assert!(settlement.is_none_or(|settlement| settlement.meter.controller_record_gas == 0));

        // A matching record passes and reserves nothing.
        let recorded_id = AccountId::new(keys[1].public_key().clone());
        let recorded_signed = TransactionBuilder::new(
            network,
            recorded_id.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "matching record".into())])
        .sign(keys[1].private_key());
        assert_eq!(
            tx.world.record_account_controller(&recorded_id, &other),
            Ok(true)
        );
        assert_eq!(quote(&tx, &recorded_signed), 0);
        tx.begin_execution_fee_meter(&recorded_signed, 1, ExecutionFeeExemption::Charged)
            .expect("meter");
        super::super::controller_record::ensure_authority_controller_record(
            &mut tx,
            &recorded_id,
            &recorded_signed,
        )
        .expect("a recorded authority passes");
        tx.close_execution_fee_meter();
        let settlement = tx.take_execution_fee_settlement().expect("closed meter");
        assert!(settlement.is_none_or(|settlement| settlement.meter.controller_record_gas == 0));
    }

    /// t2: a batch's later contract call runs with the declared gas limit less the batch's
    /// work and the instruction-level record gas reserved so far, and within the block's gas
    /// left for work, which every reservation has reduced.
    #[test]
    fn a_batch_call_runs_on_the_limit_left_after_work_and_record_gas() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_crypto::{Algorithm, Hash, KeyPair};
        use iroha_data_model::{
            account::AccountId,
            block::BlockHeader,
            isi::{InstructionBox, Log},
            prelude::Level,
            smart_contract::ContractAddress,
            transaction::{
                Executable, ExecutableBatchItem, FeePaymentIntent, TransactionBuilder,
                executable::ContractInvocation,
            },
        };
        use iroha_model_base::{chain::ChainId, topology::DataSpaceId};

        let state = State::new_with_chain(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from("record-gas-batch-call"),
        );
        let key = KeyPair::from_seed(vec![0x23; 32], Algorithm::Ed25519);
        let authority = AccountId::new(key.public_key().clone());
        let call = ContractInvocation {
            contract_address: ContractAddress::derive(
                state.network_id_ref(),
                &authority,
                1,
                DataSpaceId::UNIVERSAL,
            )
            .expect("address"),
            expected_code_hash: Hash::new(b"code"),
            entrypoint: "run".to_owned(),
            arguments: None,
        };
        let native: InstructionBox = Log::new(Level::INFO, "native item".to_owned()).into();
        let signed = TransactionBuilder::new(
            *state.network_id_ref(),
            authority,
            FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(100)),
        )
        .with_executable(Executable::Batch(
            vec![
                ExecutableBatchItem::Instruction(native),
                ExecutableBatchItem::ContractCall(call),
            ]
            .into(),
        ))
        .sign(key.private_key());
        let mut block = state.block(BlockHeader::new(
            core::num::NonZeroU64::new(1).expect("height"),
            None,
            None,
            0,
            0,
        ));
        let mut tx = block.transaction();
        tx.gas_limit_per_block = 1_000;
        tx.begin_execution_fee_meter(&signed, 1, ExecutionFeeExemption::Charged)
            .expect("meter");
        // The batch records its native items' gas first; the native rekey then reserves its
        // record, and write 3 its own.
        tx.record_execution_fee_instructions(1, 10)
            .expect("native work");
        tx.last_tx_gas_used = 10;
        tx.reserve_controller_record_gas(20)
            .expect("native record write");
        assert_eq!(tx.batch_contract_call_gas_limit(Some(100), 10), 70);
        // The block bounds the call too: 1_000 - 900 - 20 - 10 leaves 70; at 950 it leaves 20.
        tx.gas_used_in_block_so_far = 900;
        assert_eq!(tx.batch_contract_call_gas_limit(Some(100), 10), 70);
        tx.gas_used_in_block_so_far = 950;
        assert_eq!(tx.batch_contract_call_gas_limit(Some(100), 10), 20);
    }

    /// The executable kinds whose fee quote section 7.1 rules on.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum Kind {
        Instructions,
        NativeBatch,
        Carrier,
        ContractBatch,
        ContractCall,
        Ivm,
        IvmProved,
    }

    impl Kind {
        const ALL: [Self; 7] = [
            Self::Instructions,
            Self::NativeBatch,
            Self::Carrier,
            Self::ContractBatch,
            Self::ContractCall,
            Self::Ivm,
            Self::IvmProved,
        ];

        /// The kind of `executable`. The match is exhaustive over `Executable`, so a new
        /// executable kind does not compile until it has a kind here and a row below.
        fn of(executable: &iroha_data_model::transaction::Executable, carrier: bool) -> Self {
            use iroha_data_model::transaction::{Executable, ExecutableBatchItem};
            match executable {
                Executable::Instructions(_) if carrier => Self::Carrier,
                Executable::Instructions(_) => Self::Instructions,
                Executable::Batch(items)
                    if items
                        .iter()
                        .any(|item| matches!(item, ExecutableBatchItem::ContractCall(_))) =>
                {
                    Self::ContractBatch
                }
                Executable::Batch(_) => Self::NativeBatch,
                Executable::ContractCall(_) => Self::ContractCall,
                Executable::Ivm(_) => Self::Ivm,
                Executable::IvmProved(_) => Self::IvmProved,
            }
        }

        /// Whether the quote prices the declared gas limit for this kind.
        const fn prices_limit(self) -> bool {
            !matches!(self, Self::Instructions | Self::NativeBatch)
        }
    }

    /// The execution-time quote's gas term `G` for `signed` on `tx`'s start State: the fee
    /// bound's gas plus the quoted record gas.
    fn quoted_gas(
        tx: &crate::state::StateTransaction<'_, '_>,
        signed: &iroha_data_model::transaction::SignedTransaction,
    ) -> u64 {
        let subject = super::super::FeeQuoteSubject::Signed(signed);
        let Ok((_, _, bound)) = super::super::generic_carrier::fee_bound(
            &tx.world,
            subject,
            &crate::gas::DEFAULT_ZK_GAS,
        ) else {
            panic!("fee bound");
        };
        let record = super::super::controller_record::quoted_controller_record_gas(
            &tx.world,
            subject,
            tx.block_unix_timestamp_ms(),
        )
        .expect("release catalog");
        bound + record
    }

    /// The charged gas term `G` the open meter holds: recorded work plus record gas.
    fn charged_gas(tx: &crate::state::StateTransaction<'_, '_>) -> u64 {
        let meter = tx.execution_fee_meter.as_ref().expect("open meter");
        meter.work.as_ref().map_or(0, |work| work.gas) + meter.controller_record_gas
    }

    /// Open the meter for `signed` as execution does and write the authority's record
    /// (write 3); return whether the meter caps record gas by the declared limit.
    fn open_meter(
        tx: &mut crate::state::StateTransaction<'_, '_>,
        signed: &iroha_data_model::transaction::SignedTransaction,
    ) -> bool {
        tx.begin_execution_fee_meter(signed, 1, ExecutionFeeExemption::Charged)
            .expect("meter");
        super::super::controller_record::ensure_authority_controller_record(
            tx,
            signed.authority(),
            signed,
        )
        .expect("write 3");
        tx.execution_fee_meter
            .as_ref()
            .expect("open meter")
            .instruction_record_gas_cap
            .is_some()
    }

    /// t7 (`specs/account_id_commitment.md` section 7.1): for every executable kind the
    /// execution-time quote's gas term equals the largest one the meter lets execution
    /// charge, driven here to that worst case: native kinds execute their record write;
    /// contract kinds and the carrier use the whole declared limit `L` in work and record gas
    /// and are refused one more unit. The authority has no record, so write 3 counts in both.
    #[test]
    fn the_quote_equals_the_worst_case_charge_for_every_executable_kind() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            smartcontracts::Execute,
            state::{State, World},
        };
        use iroha_crypto::{Algorithm, Hash, KeyPair};
        use iroha_data_model::{
            ValidationFail,
            account::{AccountController, AccountId, MultisigMember, MultisigPolicy},
            block::BlockHeader,
            isi::AddSignatory,
            smart_contract::ContractAddress,
            transaction::{
                Executable, ExecutableBatchItem, FeePaymentIntent, IvmBytecode, IvmProved,
                TransactionBuilder, executable::ContractInvocation,
            },
        };
        use iroha_executor_data_model::isi::multisig::{
            MultisigInstructionBox, MultisigRegister, MultisigSpec,
        };
        use iroha_model_base::{chain::ChainId, topology::DataSpaceId};

        // Above a native `AddSignatory`'s instruction gas, so the contract batch's native item
        // and its record write fit `L` with room left for the call.
        const LIMIT: u64 = 100_000;
        let key = |seed: u8| KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        let mut world = World::new();
        world
            .set_parameter_for_testing(
                crate::sumeragi::test_chain::crypto_fixture_policy()
                    .into_parameter()
                    .expect("crypto policy parameter"),
            )
            .expect("component crypto policy");
        let state = State::new_with_chain(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from("record-gas-quote-every-kind"),
        );
        let policy = MultisigPolicy::new(
            1,
            vec![MultisigMember::new(key(1).public_key().clone(), 1).expect("member")],
        )
        .expect("policy");
        let spec = MultisigSpec::new(
            policy.clone(),
            core::num::NonZeroU64::new(60_000).expect("TTL"),
        );
        let rekey = AddSignatory::new(spec.account_id(), key(2).public_key().clone());
        let rekey_gas = crate::gas::account_controller_record_gas(&AccountController::multisig(
            crate::smartcontracts::isi::multisig::policy_with_signatory(
                &policy,
                key(2).public_key().clone(),
            )
            .expect("rekeyed policy"),
        ));
        let mut block = state.block(BlockHeader::new(
            core::num::NonZeroU64::new(1).expect("height"),
            None,
            None,
            0,
            0,
        ));
        let mut setup = block.transaction();
        let owner = AccountId::new(key(0x30).public_key().clone());
        iroha_data_model::isi::Register::account(iroha_data_model::account::NewAccount::new(
            owner.clone(),
        ))
        .execute(&owner, &mut setup)
        .expect("register the owner");
        crate::smartcontracts::isi::multisig::execute_multisig_instruction(
            &mut setup,
            &owner,
            MultisigInstructionBox::Register(MultisigRegister::from_spec(
                None::<iroha_model_base::domain::DomainId>,
                spec,
            )),
        )
        .expect("register the multisig account");
        setup.apply();
        let signer = key(0x31);
        let authority = AccountId::new(signer.public_key().clone());
        let native_gas =
            crate::gas::meter_instructions(&[rekey.clone().into()], &crate::gas::DEFAULT_ZK_GAS)
                .expect("native gas");
        assert!(native_gas + rekey_gas < LIMIT, "the native item fits L");
        let call = ContractInvocation {
            contract_address: ContractAddress::derive(
                state.network_id_ref(),
                &authority,
                1,
                DataSpaceId::UNIVERSAL,
            )
            .expect("address"),
            expected_code_hash: Hash::new(b"code"),
            entrypoint: "run".to_owned(),
            arguments: None,
        };
        let bytecode = || IvmBytecode::from_compiled(vec![0; 4]);
        let executables = [
            Executable::Instructions(vec![rekey.clone().into()].into()),
            Executable::Batch(vec![ExecutableBatchItem::Instruction(rekey.clone().into())].into()),
            Executable::Batch(
                vec![
                    ExecutableBatchItem::Instruction(rekey.clone().into()),
                    ExecutableBatchItem::ContractCall(call.clone()),
                ]
                .into(),
            ),
            Executable::ContractCall(call),
            Executable::Ivm(bytecode()),
            Executable::IvmProved(IvmProved {
                bytecode: bytecode(),
                overlay: vec![rekey.clone().into()].into(),
                events_commitment: Hash::new(b"events"),
                gas_policy_commitment: Hash::new(b"gas"),
            }),
        ];
        let mut covered = std::collections::BTreeSet::new();
        for executable in executables {
            let kind = Kind::of(&executable, false);
            let signed = TransactionBuilder::new(
                *state.network_id_ref(),
                authority.clone(),
                FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(LIMIT)),
            )
            .with_executable(executable)
            .sign(signer.private_key());
            let mut tx = block.transaction();
            let quoted = quoted_gas(&tx, &signed);
            let capped = open_meter(&mut tx, &signed);
            assert_eq!(capped, kind.prices_limit(), "{kind:?}");
            match kind {
                Kind::Instructions | Kind::NativeBatch => {
                    tx.record_execution_fee_instructions(1, native_gas)
                        .expect("native work");
                    rekey.clone().execute(&authority, &mut tx).expect("rekey");
                }
                Kind::ContractBatch => {
                    tx.record_execution_fee_instructions(1, native_gas)
                        .expect("native work");
                    rekey.clone().execute(&authority, &mut tx).expect("rekey");
                    let left = tx.batch_contract_call_gas_limit(Some(LIMIT), native_gas);
                    tx.record_execution_fee_vm_work(left).expect("call work");
                }
                Kind::ContractCall | Kind::Ivm | Kind::IvmProved => {
                    tx.record_execution_fee_vm_work(LIMIT - rekey_gas)
                        .expect("VM work");
                    rekey
                        .clone()
                        .execute(&authority, &mut tx)
                        .expect("queued rekey");
                }
                Kind::Carrier => unreachable!("the carrier row runs on its own State"),
            }
            if capped {
                assert!(matches!(
                    tx.reserve_controller_record_gas(1),
                    Err(ValidationFail::NotPermitted(_))
                ));
            }
            assert_eq!(quoted, charged_gas(&tx), "{kind:?}");
            covered.insert(kind);
        }
        // The carrier row (C3): its quote prices `L`, and its meter caps work and record gas
        // by `L` though its artifacts reserve none.
        {
            use crate::runtime::generic_carriers::execution::tests as carrier;
            let (state, instruction, candidate) =
                carrier::fixture(carrier::program(&[ivm_abi::encoding::wide::encode_halt()]));
            let mut block = state.block(carrier::header());
            candidate.install(&mut block);
            let mut tx = block.transaction();
            let signed = carrier::source(&tx, &instruction);
            let limit = signed
                .fee_payment_intent()
                .gas_limit()
                .expect("carrier gas limit")
                .get();
            let carrier = super::super::prices_declared_gas_limit(
                tx.world.runtime_selection.get(),
                signed.instructions(),
            )
            .expect("release catalog");
            let kind = Kind::of(signed.instructions(), carrier);
            assert_eq!(kind, Kind::Carrier);
            let quoted = quoted_gas(&tx, &signed);
            assert!(open_meter(&mut tx, &signed));
            tx.record_execution_fee_instructions(1, 100)
                .expect("native carrier gas");
            tx.record_execution_fee_vm_work(limit - 100)
                .expect("engine work");
            assert!(matches!(
                tx.reserve_controller_record_gas(1),
                Err(ValidationFail::NotPermitted(_))
            ));
            assert_eq!(quoted, charged_gas(&tx), "{kind:?}");
            covered.insert(kind);
        }
        assert_eq!(covered, Kind::ALL.into_iter().collect());
    }

    #[test]
    fn exemptions_split_success_and_failure_charging() {
        use ExecutionFeeExemption::{Charged, Exempt, ExemptOnSuccess};
        assert!(!Charged.skips_fee_on_success());
        assert!(Charged.charges_on_failure());
        assert!(Exempt.skips_fee_on_success());
        assert!(!Exempt.charges_on_failure());
        assert!(ExemptOnSuccess.skips_fee_on_success());
        assert!(ExemptOnSuccess.charges_on_failure());
    }
}
