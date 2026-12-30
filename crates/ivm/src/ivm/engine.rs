//! The C10 interpreter shared by all named host profiles.
//!
//! Preparation resolves the policy before installing an image. Execution selects only
//! the observers required for this invocation, leaving the authenticated policy intact.

use super::*;

/// Execute on this worker with the VM's own SIMD policy, also for nested calls.
#[inline]
pub(super) fn run(
    vm: &mut IVM,
    host: &mut dyn IVMHost,
    recorder: Option<&mut DiagnosticStepRecorder>,
) -> Result<(), VMError> {
    let _simd = vector::SimdOverrideGuard::install(vm.acceleration_policy().forced_simd());
    if vm.zk_mode && vm.zk_trace_enabled {
        vm.run_with_host_ref(crate::registers::ScopedRegisters, host, recorder)
    } else if recorder.is_some() || vm.native_packets.is_some() || vm.trace_mode != TraceMode::Off {
        vm.run_with_host_ref(super::run_observers::LocalObservers, host, recorder)
    } else {
        vm.run_with_host_ref(crate::registers::UnobservedRegisters, host, recorder)
    }
}

impl IVM {
    /// Compiled identity of the profile the loaded image runs under.
    ///
    /// A VM without a loaded program reports the profile of the ABI V1 interface.
    #[must_use]
    pub fn profile_id(&self) -> IvmProfileId {
        self.profile
    }

    /// Set the absolute heap ceiling of this instance and clamp the active limit to it.
    ///
    /// # Errors
    /// Refuses a ceiling below the allocated heap or above the ABI heap window.
    pub fn set_heap_max_limit(&mut self, limit: u64) -> Result<(), VMError> {
        self.memory.set_heap_max_limit(limit)
    }

    /// Length in bytes of the loaded code region.
    #[must_use]
    pub fn code_len(&self) -> u64 {
        self.memory.code_len()
    }
}

#[cfg(test)]
mod tests {
    use super::program_load::prepare_for_profile;
    use super::*;
    use crate::encoding::wide::encode_halt;
    use crate::error::VmTrap;

    fn halting_program(policy: SyscallPolicy) -> Vec<u8> {
        let mut program = ProgramMetadata::default().encode_for_policy(policy);
        program.extend_from_slice(&encode_halt().to_le_bytes());
        program
    }

    #[test]
    fn facade_reports_the_profile_of_the_loaded_image() {
        let mut vm = IVM::new(1_000);
        assert_eq!(
            vm.profile_id(),
            IvmProfileId::C10_ABI_V1,
            "an empty VM carries the explicit C10 profile of raw code"
        );
        vm.load_program(&halting_program(SyscallPolicy::AbiV1))
            .expect("load a generic C10 program");
        assert_eq!(vm.profile_id(), IvmProfileId::C10_ABI_V1);
        assert_eq!(vm.code_len(), 4, "one halt instruction after the header");
        vm.run().expect("the loaded program runs");
    }

    #[test]
    fn preparation_dispatch_keeps_the_resolved_policy_and_never_retries_another() {
        let named = halting_program(SyscallPolicy::AbiV1RuntimeLifecycle);
        // The ordinary ABI V1 profile rejects a lifecycle header before decoding code.
        let refusal = prepare_for_profile(&named, None, IvmProfileId::C10_ABI_V1)
            .expect_err("the resolved profile does not match the header");
        assert!(
            matches!(
                refusal,
                VMError::Trap(VmTrap::ArtifactAbiHashMismatch { expected, actual })
                    if expected == IvmProfileId::C10_ABI_V1.abi_hash()
                        && actual
                            == IvmProfileId::of_policy(SyscallPolicy::AbiV1RuntimeLifecycle)
                                .abi_hash()
            ),
            "unexpected refusal: {refusal:?}"
        );
        assert_eq!(
            format!("{:?}", IVM::validate_program(&named).unwrap_err()),
            format!("{refusal:?}"),
            "the public C10 validator is the same dispatch"
        );
        prepare_for_profile(
            &halting_program(SyscallPolicy::AbiV1),
            None,
            IvmProfileId::C10_ABI_V1,
        )
        .expect("the C10 profile admits its own header");
    }

    #[test]
    fn interface_policy_and_default_loader_admit_the_same_program() {
        let program = halting_program(SyscallPolicy::AbiV1);
        let profile = IvmProfileId::of_policy(SyscallPolicy::AbiV1);
        assert_eq!(profile, IvmProfileId::C10_ABI_V1);
        IVM::validate_program(&program).unwrap();
        IVM::validate_program_for_policy(&program, SyscallPolicy::AbiV1).unwrap();
        let mut vm = IVM::new(1_000);
        vm.load_program_for_policy(&program, SyscallPolicy::AbiV1)
            .unwrap();
        assert_eq!(vm.profile_id(), profile);
        vm.run().unwrap();
    }

    #[test]
    fn generic_profiles_meter_the_same_instruction_and_report_the_same_fault() {
        for profile in [IvmProfileId::C10_ABI_V1, IvmProfileId::C10_GENERIC_CARRIER] {
            let mut image = ProgramMetadata::default().encode_for_profile(profile);
            let add =
                crate::encoding::wide::encode_ri(instruction::wide::arithmetic::ADDI, 3, 0, 1);
            image.extend_from_slice(&add.to_le_bytes());
            image.extend_from_slice(&encode_halt().to_le_bytes());
            let mut vm = IVM::new(0);
            vm.load_program_for_profile(&image, profile).unwrap();
            let error = vm.run().expect_err("ADDI consumes gas");
            assert_eq!(
                error.fault_kind(),
                Some(iroha_data_model::executor::fault::IvmFaultKindV1::OutOfGas)
            );
            assert!(matches!(error, VMError::Trap(VmTrap::OutOfGas)));
        }
    }

    #[test]
    fn heap_ceiling_is_bounded_by_the_abi_window() {
        let mut vm = IVM::new(0);
        vm.set_heap_max_limit(Memory::HEAP_MAX_SIZE)
            .expect("the ABI heap window is a valid ceiling");
        assert!(vm.set_heap_max_limit(Memory::HEAP_MAX_SIZE + 1).is_err());
    }
}
