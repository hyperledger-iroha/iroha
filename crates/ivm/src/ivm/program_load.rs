//! Shared loader admission whose image producers return before VM installation.

use super::*;
use crate::error::VmTrap;

/// Prepare a C10 image under the explicit [`IvmProfileId::C10_ABI_V1`] profile, installing it
/// only when a VM was supplied. Validation-only callers retire the same admitted image without
/// mutable VM storage. Root-owned callers prepare under their resolved profile instead.
pub(super) fn prepare(program: &[u8], destination: Option<&mut IVM>) -> Result<(), VMError> {
    prepare_for_profile(program, destination, IvmProfileId::C10_ABI_V1)
}

/// Named-profile admission selected by the caller, retained through installation.
/// The engine of the caller's policy prepares the image; no other engine is consulted.
pub(super) fn prepare_for_policy(
    program: &[u8],
    destination: Option<&mut IVM>,
    policy: SyscallPolicy,
) -> Result<(), VMError> {
    prepare_for_profile(program, destination, IvmProfileId::of_policy(policy))
}

/// Admission under one explicitly resolved profile; its engine prepares the image.
pub(super) fn prepare_for_profile(
    program: &[u8],
    destination: Option<&mut IVM>,
    profile: IvmProfileId,
) -> Result<(), VMError> {
    engine::prepare(program, destination, profile)
}

/// Preparation of the consolidated (C10) engine for one of its named profiles.
pub(super) fn prepare_c10(
    program: &[u8],
    destination: Option<&mut IVM>,
    profile: IvmProfileId,
) -> Result<(), VMError> {
    prepare_with_engine_rules(program, destination, profile)
}

/// Preparation of the frozen baseline engine: the anchor loader, read in the 49-byte header
/// layout, with baseline opcode validation, syscall decoding and gas pricing.
pub(super) fn prepare_baseline(
    program: &[u8],
    destination: Option<&mut IVM>,
    profile: IvmProfileId,
) -> Result<(), VMError> {
    prepare_with_engine_rules(program, destination, profile)
}

/// The loader sequence both engines share: fixed header, then the contract or generic image,
/// every engine-specific rule taken from `profile`'s engine.
fn prepare_with_engine_rules(
    program: &[u8],
    destination: Option<&mut IVM>,
    profile: IvmProfileId,
) -> Result<(), VMError> {
    let budget = destination
        .as_deref()
        .and_then(|vm| vm.memory.allocation_budget());
    let header = ProgramMetadata::parse_header_for_profile(program, profile)?;
    if header.declares_contract_interface() {
        let contract = prepare_contract_image(program, budget, profile)?;
        return destination.map_or(Ok(()), |vm| vm.load_prepared(&contract));
    }
    let image = prepare_generic_image(program, header, budget)?;
    destination.map_or(Ok(()), |vm| vm.install_program(image))
}

// Keep contract admission/preparation scratch in a returning frame. Mutable
// installation must start only after this frame and its temporaries retire.
#[inline(never)]
fn prepare_contract_image(
    program: &[u8],
    budget: Option<&AllocationBudget>,
    profile: IvmProfileId,
) -> Result<crate::PreparedContract, VMError> {
    match budget {
        Some(budget) => crate::contract_artifact::prepare_contract_with_memory_budget_for_profile(
            program, budget, profile,
        ),
        None => crate::contract_artifact::prepare_contract_for_profile(
            Arc::<[u8]>::from(program),
            profile,
        ),
    }
    .map_err(crate::ContractArtifactError::into_vm_error)
}

// The private dispatcher forwards the header parsed from this same original
// program. Keep section decoding and instruction preparation out of installation's
// live call stack; returning the image transfers its existing owners unchanged.
#[inline(never)]
fn prepare_generic_image<'a>(
    program: &'a [u8],
    header: crate::metadata::ParsedProgramHeader<'a>,
    budget: Option<&AllocationBudget>,
) -> Result<ProgramLoadImage<'a>, VMError> {
    let parsed = header.parse_sections()?;
    let engine = parsed.profile.engine();
    let strict_return_integrity = false;
    let header_len = parsed.header_len;
    let literal_prefix = parsed.prefix_len();
    let literal_table = decode_literal_table(
        program,
        header_len,
        parsed.literal_section,
        parsed.syscall_policy,
        budget,
    )?;
    let code_region = &program[header_len..];
    let code_len =
        u64::try_from(code_region.len()).map_err(|_| VMError::Trap(VmTrap::InvalidMetadata))?;
    if code_len > Memory::HEAP_START {
        return Err(VMError::Trap(VmTrap::InvalidMetadata));
    }
    if literal_prefix > code_region.len() {
        return Err(VMError::Trap(VmTrap::InvalidMetadata));
    }
    let instruction_region = &code_region[literal_prefix..];
    let entry_pc =
        u64::try_from(literal_prefix).map_err(|_| VMError::Trap(VmTrap::InvalidMetadata))?;
    let meta = parsed.metadata;
    let (predecoded, prepared) = if instruction_region.is_empty() {
        (None, None)
    } else {
        let decoded = match budget {
            Some(budget) => crate::ivm_cache::IvmCache::decode_stream_with_memory_budget(
                instruction_region,
                budget,
            )?,
            None => crate::ivm_cache::global_get(instruction_region)?,
        };
        if matches!(
            parsed.profile,
            IvmProfileId::C10_GENERIC_CARRIER | IvmProfileId::C10_SUBSCRIPTION_BILLING
        ) {
            validate_restricted_program_syscalls(decoded.as_ref(), parsed.syscall_policy)?;
        } else {
            validate_generic_program_syscalls(decoded.as_ref(), engine)?;
        }
        let prepared = prepare_instruction_stream(
            instruction_region,
            decoded.as_ref(),
            entry_pc,
            literal_table.entries(),
            budget,
            engine,
        )?;
        (Some(decoded), Some(prepared))
    };
    let image = ProgramLoadImage {
        code_region,
        metadata: meta,
        profile: parsed.profile,
        vector_length: parsed.vector_length,
        contract_interface: parsed.contract_interface.map(|interface| {
            let exclusively_owned = interface
                .entrypoints
                .iter()
                .all(|entry| entry.triggers.is_empty());
            crate::prepared::shared_metadata(interface, exclusively_owned)
        }),
        contract_debug: parsed.contract_debug,
        literal_table,
        predecoded,
        prepared,
        code_hash: crate::metadata::contract_code_hash(program).into(),
        entry_pc,
        strict_return_integrity,
        allow_koto_test_syscalls: false,
    };
    Ok(image)
}

/// Carrier and billing programs each have their own closed host surface.
/// Existing generic profiles retain their original validator and rejection precedence.
fn validate_restricted_program_syscalls(
    decoded: &[crate::ivm_cache::DecodedOp],
    policy: SyscallPolicy,
) -> Result<(), VMError> {
    for operation in decoded {
        if let Some(number) = IvmEngine::C10.syscall_number(operation.inst)
            && !crate::syscalls::is_generic_program_syscall_allowed(policy, number)
        {
            return Err(VMError::Trap(VmTrap::UnknownSyscall(number)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_carrier_profile_alone_admits_its_closed_state_syscall_surface() {
        fn image(profile: IvmProfileId, number: u32) -> Vec<u8> {
            let mut image = ProgramMetadata::default().encode_for_profile(profile, 0);
            image.extend_from_slice(&crate::encoding::wide::encode_scall(number).to_le_bytes());
            image.extend_from_slice(&crate::encoding::wide::encode_halt().to_le_bytes());
            image
        }
        let profile = IvmProfileId::C10_GENERIC_CARRIER;
        for &number in crate::syscalls::syscalls_for_policy(profile.policy()) {
            let image = image(profile, number);
            IVM::validate_program_for_profile(&image, profile).unwrap();
            IVM::new(10_000)
                .load_program_for_profile(&image, profile)
                .unwrap();
        }
        for number in [
            crate::syscalls::SYSCALL_STATE_SCAN,
            crate::syscalls::SYSCALL_CALL_CONTRACT,
            crate::syscalls::SYSCALL_SMARTCONTRACT_EXECUTE_INSTRUCTION,
        ] {
            assert!(
                matches!(IVM::validate_program_for_profile(&image(profile, number), profile), Err(VMError::Trap(VmTrap::UnknownSyscall(actual))) if actual == number)
            );
        }
        for number in [
            crate::syscalls::SYSCALL_STATE_GET,
            crate::syscalls::SYSCALL_STATE_SET,
            crate::syscalls::SYSCALL_STATE_DEL,
        ] {
            assert!(
                matches!(IVM::validate_program_for_profile(&image(IvmProfileId::C10_ABI_V1, number), IvmProfileId::C10_ABI_V1), Err(VMError::Trap(VmTrap::GenericSyscallNotAllowed { syscall })) if syscall == number)
            );
        }
    }
    use crate::error::{VmDeferral, VmTrap};

    fn generic(instructions: &[u8]) -> Vec<u8> {
        let mut program = ProgramMetadata::default().encode();
        program.extend_from_slice(instructions);
        program
    }

    fn same_static_verdict(program: &[u8], valid: bool) {
        let admitted = IVM::validate_program(program);
        let loaded = IVM::new(100_000).load_program(program);
        // These fixtures cover completed header/instruction failures, never local owners.
        let equivalent = match (&admitted, &loaded) {
            (Ok(()), Ok(()))
            | (
                Err(VMError::Trap(VmTrap::InvalidMetadata)),
                Err(VMError::Trap(VmTrap::InvalidMetadata)),
            ) => true,
            (
                Err(VMError::Trap(VmTrap::InvalidOpcode(a))),
                Err(VMError::Trap(VmTrap::InvalidOpcode(b))),
            ) => a == b,
            (
                Err(VMError::Trap(VmTrap::UnknownSyscall(a))),
                Err(VMError::Trap(VmTrap::UnknownSyscall(b))),
            ) => a == b,
            (
                Err(VMError::Trap(VmTrap::GenericSyscallNotAllowed { syscall: a })),
                Err(VMError::Trap(VmTrap::GenericSyscallNotAllowed { syscall: b })),
            ) => a == b,
            (
                Err(VMError::Trap(VmTrap::MemoryAccessViolation { addr: a, perm: p })),
                Err(VMError::Trap(VmTrap::MemoryAccessViolation { addr: b, perm: q })),
            ) => a == b && p == q,
            (
                Err(VMError::Trap(VmTrap::UnsupportedProgramAbiVersion { version: a })),
                Err(VMError::Trap(VmTrap::UnsupportedProgramAbiVersion { version: b })),
            ) => a == b,
            (
                Err(VMError::Trap(VmTrap::UnsupportedProgramFeatureBits { bits: a })),
                Err(VMError::Trap(VmTrap::UnsupportedProgramFeatureBits { bits: b })),
            ) => a == b,
            _ => false,
        };
        assert!(
            equivalent,
            "static and mutable loaders disagree: {admitted:?} != {loaded:?}"
        );
        assert_eq!(admitted.is_ok(), valid);
    }

    #[test]
    fn static_admission_and_loading_share_generic_instruction_and_header_policy() {
        same_static_verdict(
            &generic(&crate::encoding::wide::encode_halt().to_le_bytes()),
            true,
        );
        same_static_verdict(&generic(&[]), true);
        same_static_verdict(&generic(&[0xff; 4]), false);
        same_static_verdict(&generic(&[0; 3]), false);
        for metadata in [
            ProgramMetadata {
                abi_version: 2,
                ..ProgramMetadata::default()
            },
            ProgramMetadata {
                mode: 0x80,
                ..ProgramMetadata::default()
            },
        ] {
            same_static_verdict(&metadata.encode(), false);
        }
        let number = crate::syscalls::abi_syscall_list()
            .iter()
            .copied()
            .find(|number| {
                !crate::syscalls::is_generic_program_syscall_allowed(SyscallPolicy::AbiV1, *number)
            })
            .expect("contract-only syscall exists");
        same_static_verdict(
            &generic(&crate::encoding::wide::encode_scall(number).to_le_bytes()),
            false,
        );
    }

    #[test]
    fn static_admission_rejects_malformed_literal_and_authenticated_contract_images() {
        let mut truncated = generic(b"LTLB");
        truncated.extend_from_slice(&1_u32.to_le_bytes());
        same_static_verdict(&truncated, false);
        let mut contract = kotodama_lang::compiler::Compiler::new_c10()
            .compile_source(
                "seiyaku Admission { view fn main() authorize(anyone) -> bool { true } }",
            )
            .unwrap();
        same_static_verdict(&contract, true);
        let code = ProgramMetadata::parse(&contract).unwrap().code_offset;
        contract[code..code + 4].copy_from_slice(&[0xff; 4]);
        same_static_verdict(&contract, false);
    }

    #[test]
    fn static_admission_preserves_local_preparation_refusal_and_retry() {
        let contract = kotodama_lang::compiler::Compiler::new_c10()
            .compile_source(
                "seiyaku Admission { view fn main() authorize(anyone) -> bool { true } }",
            )
            .unwrap();
        let _limits = crate::ivm_cache::CacheLimitsGuard::new(crate::ivm_cache::CacheLimits {
            capacity: 0,
            max_bytes: 0,
            max_decoded_ops: 0,
        });
        let refused = crate::cache_memory::with_refused_shared_allocation_for_test(|| {
            IVM::validate_program(&contract)
        });
        assert!(matches!(
            refused,
            Err(VMError::Deferred(VmDeferral::ExecutionDeferred(
                crate::error::ExecutionDeferral::AllocationUnavailable
            )))
        ));
        IVM::validate_program(&contract).unwrap();
    }
}
