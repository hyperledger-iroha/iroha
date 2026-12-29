//! Closed operation tags for the ABI V1 instruction syscall.
//!
//! The authenticated host policy determines which typed instructions the
//! contract may submit. A decoded instruction alone never authorizes an effect.

use super::*;
use ivm::{SyscallPolicy, syscalls};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Obligation {
    Register,
    Complete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    SubmitBallot,
    PresentX509,
    Runtime(Obligation),
}

impl Operation {
    fn resolve(policy: SyscallPolicy, tag: u64) -> Option<Self> {
        use SyscallPolicy::{AbiV1, AbiV1AxtPair, AbiV1Oracle, AbiV1RuntimeLifecycle};
        match (policy, tag) {
            (
                AbiV1 | AbiV1AxtPair | AbiV1Oracle | AbiV1RuntimeLifecycle,
                syscalls::SMARTCONTRACT_INSTRUCTION_TAG_SUBMIT_BALLOT,
            ) => Some(Self::SubmitBallot),
            (
                AbiV1 | AbiV1AxtPair | AbiV1Oracle | AbiV1RuntimeLifecycle,
                syscalls::SMARTCONTRACT_INSTRUCTION_TAG_PRESENT_X509,
            ) => Some(Self::PresentX509),
            (
                AbiV1RuntimeLifecycle,
                syscalls::SMARTCONTRACT_INSTRUCTION_TAG_REGISTER_RUNTIME_OBLIGATION,
            ) => Some(Self::Runtime(Obligation::Register)),
            (
                AbiV1RuntimeLifecycle,
                syscalls::SMARTCONTRACT_INSTRUCTION_TAG_COMPLETE_RUNTIME_OBLIGATION,
            ) => Some(Self::Runtime(Obligation::Complete)),
            _ => None,
        }
    }
}

impl<QS: Default + QueryStateAccess> CoreHostImpl<'_, '_, QS> {
    pub(super) fn queue_tagged_instruction(
        &mut self,
        vm: &mut dyn ivm::host::SyscallContext,
    ) -> Result<u64, ivm::VMError> {
        let tag = vm.public_register(11)?;
        let operation = Operation::resolve(vm.quote().syscall_policy(), tag);
        match operation {
            Some(Operation::Runtime(action)) => return self.queue_runtime_obligation(vm, action),
            Some(Operation::PresentX509) => return self.queue_x509_attachment(vm),
            Some(Operation::SubmitBallot) | None => {}
        }

        // Preserve the ABI's payload and lifecycle error precedence for unknown
        // tags. No other instruction (including RecordSccpMessage) can be queued.
        let instruction = self.decode_opaque_instruction(vm)?;
        self.ensure_instruction_queue_allowed(&instruction)?;
        if operation.is_none() {
            return Err(ivm::VMError::Trap(VmTrap::PermissionDenied));
        }
        let sb = instruction
            .as_any()
            .downcast_ref::<DMZk::SubmitBallot>()
            .ok_or(ivm::VMError::Trap(VmTrap::PermissionDenied))?;
        let mut proof = sb.ballot_proof.clone();
        let pending_hash = if proof.envelope_hash.is_none() {
            self.zk_last_env_hash_ballot.front().copied()
        } else {
            None
        };
        if let Some(hash) = pending_hash {
            proof.envelope_hash = Some(hash);
        }
        let instruction = InstructionBox::from(DMZk::SubmitBallot {
            election_id: sb.election_id.clone(),
            ciphertext: sb.ciphertext.clone(),
            ballot_proof: proof,
            nullifier: sb.nullifier,
        });
        let gas = crate::gas::meter_instruction(&instruction, &self.confidential_gas)
            .map_err(|cause| ivm::VMError::Deferred(VmDeferral::VerificationDeferred(cause)))?;
        ivm::host::preflight_reserved_syscall_gas(vm, gas)?;
        if pending_hash.is_some() {
            let consumed_hash = Arc::make_mut(&mut self.zk_last_env_hash_ballot).pop_front();
            debug_assert_eq!(consumed_hash, pending_hash);
        }
        self.enqueue_priced_instruction(instruction);
        Ok(gas)
    }

    /// Queue the exact kernel operation under the original authenticated contract frame.
    /// Effect application retains its ordinary gas/output ownership and immutable authorization.
    fn queue_runtime_obligation(
        &mut self,
        vm: &mut dyn ivm::host::SyscallContext,
        operation: Obligation,
    ) -> Result<u64, ivm::VMError> {
        use iroha_data_model::isi::runtime_obligation::{
            CompleteRuntimeObligationV1, RegisterContractRuntimeObligationV1,
        };
        let instruction = self.decode_opaque_instruction(vm)?;
        let context = self
            .current_contract_runtime_context
            .as_ref()
            .ok_or(ivm::VMError::Trap(VmTrap::PermissionDenied))?;
        if self.current_entrypoint_authorization.is_none() {
            return Err(ivm::VMError::Trap(VmTrap::PermissionDenied));
        }
        let permitted = match operation {
            Obligation::Register => instruction
                .as_any()
                .is::<RegisterContractRuntimeObligationV1>(),
            Obligation::Complete => instruction
                .as_any()
                .downcast_ref::<CompleteRuntimeObligationV1>()
                .is_some_and(|complete| complete.owner == context.contract_subject),
        };
        if !permitted {
            return Err(ivm::VMError::Trap(VmTrap::PermissionDenied));
        }
        let gas = self.queue_instruction_after_preflight(vm, instruction)?;
        // Output admission may retain an original local refusal without enqueueing the effect.
        // Publish the queue-success return only after that same admission has succeeded.
        self.ensure_output_budget()?;
        vm.write_register(10, 0)?;
        Ok(gas)
    }
    pub(super) fn decode_opaque_instruction(
        &self,
        vm: &dyn ivm::host::SyscallContext,
    ) -> Result<InstructionBox, ivm::VMError> {
        let pointer = vm.public_register(10)?;
        let tlv = Self::decode_pointer_tlv(vm, pointer, PointerType::NoritoBytes)?;
        let value = decode_canonical_norito(tlv.payload)
            .map_err(trap_unless_deferred(VmTrap::NoritoInvalid))?;
        if crate::runtime::ironwood::admission::instruction_requires_ironwood(&value) {
            let query_state = self.query_state.get();
            let state = query_state
                .as_ref()
                .ok_or(ivm::VMError::Trap(VmTrap::PermissionDenied))?;
            if !crate::runtime::ironwood::enabled(state.runtime_selection()) {
                return Err(ivm::VMError::Trap(VmTrap::NoritoInvalid));
            }
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::{Obligation, Operation, SyscallPolicy};

    #[test]
    fn only_the_lifecycle_host_grants_obligation_operations() {
        use SyscallPolicy::{
            AbiV1, AbiV1AxtPair, AbiV1GenericCarrier, AbiV1Oracle, AbiV1RuntimeLifecycle,
        };
        for (tag, ordinary, lifecycle) in [
            (0, None, None),
            (
                1,
                Some(Operation::SubmitBallot),
                Some(Operation::SubmitBallot),
            ),
            (
                2,
                Some(Operation::PresentX509),
                Some(Operation::PresentX509),
            ),
            (3, None, Some(Operation::Runtime(Obligation::Register))),
            (4, None, Some(Operation::Runtime(Obligation::Complete))),
            (5, None, None),
            (u64::MAX, None, None),
        ] {
            assert_eq!(Operation::resolve(AbiV1, tag), ordinary);
            assert_eq!(Operation::resolve(AbiV1Oracle, tag), ordinary);
            assert_eq!(Operation::resolve(AbiV1AxtPair, tag), ordinary);
            assert_eq!(Operation::resolve(AbiV1RuntimeLifecycle, tag), lifecycle);
            assert_eq!(Operation::resolve(AbiV1GenericCarrier, tag), None);
        }
    }
}
