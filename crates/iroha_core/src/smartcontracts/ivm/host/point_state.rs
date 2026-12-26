//! One-shot, local comparison of point-state syscalls against caller-supplied expectations.

use super::{
    BurnBox, CoreHostImpl, HostExecutionClass, IVM, InstructionBox, MintBox, QueryStateAccess,
    RegisterBox, StatePath, TransferAssetBatch, TransferBox,
};

/// One expected successful point-state operation or queued payment, in execution order.
///
/// Paths include the physical contract scope. Values are the exact stored
/// payload bytes, without the outer syscall TLV. This type intentionally
/// provides neither debug formatting nor serialization.
pub enum ExpectedPointState {
    /// GET returns the payload, or `None` for absence (including a tombstone).
    Get(StatePath, Option<Vec<u8>>),
    /// SET stages these bytes. An empty payload is still a present value.
    Set(StatePath, Vec<u8>),
    /// DEL stages a tombstone.
    Delete(StatePath),
    /// HAS returns the key's current presence.
    Has(StatePath, bool),
    /// LEN returns the stored byte count, or `None` for absence.
    Len(StatePath, Option<usize>),
    /// One asset-definition registration or individual asset transfer, mint
    /// or burn entered the queue. This marks order only, never its contents.
    Payment,
}

// Outside nested journals: a failed comparison cannot be undone by rollback.
// Only the caller's expectations are retained. Actual values are borrowed
// during comparison and never copied into a trace.
pub(super) struct Comparison {
    expected: Vec<ExpectedPointState>,
    next: Option<usize>,
}

impl Comparison {
    pub(super) fn new(expected: Vec<ExpectedPointState>) -> Self {
        Self {
            expected,
            next: Some(0),
        }
    }

    fn check(&mut self, matches: impl FnOnce(&ExpectedPointState) -> bool) {
        self.next = self
            .next
            .filter(|index| self.expected.get(*index).is_some_and(matches))
            .map(|index| index + 1);
    }

    pub(super) fn invalidate(&mut self) {
        self.next = None;
    }

    pub(super) fn complete(&self) -> bool {
        self.next == Some(self.expected.len())
    }

    pub(super) fn instruction(&mut self, instruction: &InstructionBox) {
        let any = instruction.as_any();
        if any.is::<TransferAssetBatch>() {
            self.invalidate();
        } else if matches!(
            any.downcast_ref::<RegisterBox>(),
            Some(RegisterBox::AssetDefinition(_))
        ) || matches!(
            any.downcast_ref::<TransferBox>(),
            Some(TransferBox::Asset(_))
        ) || matches!(any.downcast_ref::<MintBox>(), Some(MintBox::Asset(_)))
            || matches!(any.downcast_ref::<BurnBox>(), Some(BurnBox::Asset(_)))
        {
            self.check(|event| matches!(event, ExpectedPointState::Payment));
        }
    }

    pub(super) fn get(&mut self, key: &StatePath, value: Option<&[u8]>) {
        self.check(|event| {
            matches!(event, ExpectedPointState::Get(k, v)
            if k == key && v.as_deref() == value)
        });
    }

    pub(super) fn set(&mut self, key: &StatePath, value: &[u8]) {
        self.check(|event| {
            matches!(event, ExpectedPointState::Set(k, v)
            if k == key && v.as_slice() == value)
        });
    }

    pub(super) fn delete(&mut self, key: &StatePath) {
        self.check(|event| matches!(event, ExpectedPointState::Delete(k) if k == key));
    }

    pub(super) fn has(&mut self, key: &StatePath, present: bool) {
        self.check(|event| {
            matches!(event, ExpectedPointState::Has(k, p)
            if k == key && *p == present)
        });
    }

    pub(super) fn len(&mut self, key: &StatePath, length: Option<usize>) {
        self.check(|event| {
            matches!(event, ExpectedPointState::Len(k, n)
            if k == key && *n == length)
        });
    }
}

impl<QS: Default + QueryStateAccess> CoreHostImpl<'_, '_, QS> {
    /// Run a bound contract once and compare point-state syscalls and payment markers.
    ///
    /// Supply a fresh host bound to the selected deployed entrypoint, its local
    /// state snapshot and any prepared argument record. The contract must match
    /// the bound code hash. Committed child calls contribute their own scoped
    /// operations in execution order. Any rollback (including a nested view),
    /// scan, count, transfer batch, execution error, rejected output, or missing,
    /// extra or mismatched event returns false. Hosts with attached proof custody
    /// are ineligible. Operations requiring ledger queries still need a query source.
    ///
    /// Only the five point-state syscalls and the individual asset instructions
    /// described by [`ExpectedPointState::Payment`] are compared. Ledger queries,
    /// payment contents, other queued effects and return values are outside this check.
    ///
    /// The VM and host are consumed locally. This neither applies queued ledger
    /// effects nor authenticates the supplied state, arguments or expectations.
    /// The boolean is for trusted local testing only. It is an equality oracle,
    /// with no timing guarantees, and must not be exposed to untrusted callers.
    #[must_use]
    pub fn verify_point_state(
        mut self,
        contract: &ivm::PreparedContract,
        gas_limit: u64,
        expected: Vec<ExpectedPointState>,
    ) -> bool {
        let Some(binding) = self.current_entrypoint_authorization.as_ref() else {
            return false;
        };
        if !matches!(
            self.execution_class,
            HostExecutionClass::Contract | HostExecutionClass::View
        ) || self.current_contract_runtime_context.is_none()
            || self.attachment_custody.is_some()
            || self.nested_contract_call_depth != 0
            || !self.nested_contract_call_journals.is_empty()
            || !self.durable_state_overlay.is_empty()
            || !self.queued.is_empty()
            || self.ensure_output_budget().is_err()
            || binding.code_hash != contract.code_hash()
        {
            return false;
        }
        let Some(pc) = contract
            .entrypoint_descriptor(&binding.entrypoint)
            .and_then(|entry| contract.instruction_entry_pc().checked_add(entry.entry_pc))
        else {
            return false;
        };
        let Ok(mut vm) = IVM::try_new(gas_limit) else {
            return false;
        };
        if vm.load_prepared(contract).is_err() || vm.set_program_counter(pc).is_err() {
            return false;
        }
        vm.set_register(1, vm.memory.code_len());
        if self
            .entrypoint_argument_record
            .as_ref()
            .is_some_and(|args| args.precharge_vm(&mut vm).is_err())
        {
            return false;
        }

        self.point_state = Some(Box::new(Comparison::new(expected)));
        vm.run_with_host(&mut self).is_ok()
            && matches!(self.finish_contract_result(&vm), Ok(false))
            && self.amx_budget_violation.is_none()
            && self
                .point_state
                .as_deref()
                .is_some_and(Comparison::complete)
    }
}
