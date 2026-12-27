//! Authenticated V1 Unit-call fixtures shared by Core's nonshipping test harness.

/// Resolve the declared host policy for offline test fixtures.
pub fn declared_profile(artifact: &[u8]) -> ivm::IvmProfileId {
    // Malformed fixtures still go through the ordinary header check, which
    // rejects an unrecognized or missing hash.
    ivm::IvmProfileId::declared(artifact).unwrap_or(ivm::IvmProfileId::C10_ABI_V1)
}

/// Find the next aligned INPUT allocation through read-only host preflights.
/// Reserving all HEAP headroom prevents an envelope from falling back to HEAP.
pub fn next_host_input_address(context: &dyn ivm::host::SyscallContext) -> u64 {
    let heap_headroom = context.heap_limit() - context.heap_allocated_len();
    let mut low = 0;
    let mut high = ivm::Memory::INPUT_SIZE;
    while low < high {
        let len = low + (high - low).div_ceil(2);
        match context
            .preflight_host_tlv_allocations_with_reserved_heap(&[len as usize], heap_headroom)
        {
            Ok(()) => low = len,
            Err(ivm::VMError::Trap(ivm::error::VmTrap::OutOfMemory)) => high = len - 1,
            Err(error) => panic!("unexpected probe failure: {error}"),
        }
    }
    ivm::Memory::INPUT_START + ivm::Memory::INPUT_SIZE - low
}

/// Parse a fixture's header under [`declared_profile`].
pub fn parse_declared(
    artifact: &[u8],
) -> Result<ivm_abi::metadata::ParsedProgramMetadata, ivm::VMError> {
    ivm::ProgramMetadata::parse_for_profile(artifact, declared_profile(artifact))
}

/// Prepare a contract fixture under [`declared_profile`].
pub fn prepare_declared(
    artifact: std::sync::Arc<[u8]>,
) -> Result<ivm::PreparedContract, ivm::ContractArtifactError> {
    let profile = declared_profile(&artifact);
    ivm::prepare_contract_for_profile(artifact, profile)
}

/// Prepare a contract fixture under [`declared_profile`] against an execution budget.
pub fn prepare_declared_with_memory_budget(
    artifact: &[u8],
    budget: &iroha_allocation::AllocationBudget,
) -> Result<ivm::PreparedContract, ivm::ContractArtifactError> {
    ivm::prepare_contract_with_memory_budget_for_profile(
        artifact,
        budget,
        declared_profile(artifact),
    )
}

/// Descriptor for a zero-argument function returning exactly one initialized Unit word.
pub fn unit_callable(entry_pc: u64) -> ivm::call::EmbeddedCallableV1 {
    ivm::call::EmbeddedCallableV1 {
        entry_pc,
        frame_bytes: 0,
        arguments: ivm::call::CallSchemaV1::empty(),
        results: ivm::call::CallSchemaV1::unit(),
    }
}

/// A complete Unit return through the caller-owned result table and protected return address.
pub fn unit_return() -> [u8; 16] {
    use ivm::{
        encoding::wide,
        instruction::wide::{arithmetic, control, memory},
    };
    let instructions = [
        wide::encode_store(memory::STORE64, 12, 0, 0),
        wide::encode_ri(arithmetic::ADDI, 10, 12, 0),
        wide::encode_ri(arithmetic::ADDI, 11, 0, 1),
        wide::encode_ri(control::JALR, 0, 1, 0),
    ];
    let mut code = [0; 16];
    for (slot, instruction) in code.as_chunks_mut::<4>().0.iter_mut().zip(instructions) {
        slot.copy_from_slice(&instruction.to_le_bytes());
    }
    code
}

/// A generic V1 program with no trace bound.
pub fn program(words: &[u32]) -> Vec<u8> {
    let mut program = ivm::ProgramMetadata::default().encode();
    for word in words {
        program.extend_from_slice(&word.to_le_bytes());
    }
    program
}

#[test]
fn fixtures_use_the_ordinary_interface_profile() {
    let artifact = program(&[ivm::encoding::wide::encode_halt()]);
    let parsed = parse_declared(&artifact).unwrap();
    assert_eq!(parsed.profile, ivm::IvmProfileId::C10_ABI_V1);
    assert_eq!(parsed.metadata.max_cycles, 0);
    assert!(parse_declared(b"IVM\0").is_err());
    let mut corrupt = artifact;
    corrupt[ivm::HEADER_ABI_HASH_OFFSET] ^= 1;
    assert!(parse_declared(&corrupt).is_err());
    let policy = ivm::IvmProfileId::C10_RUNTIME_LIFECYCLE;
    let named = ivm::ProgramMetadata::default().encode_for_profile(policy);
    assert_eq!(declared_profile(&named), policy);
}
