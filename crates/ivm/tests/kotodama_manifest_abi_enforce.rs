//! Kotodama compiler-owned first-release metadata tests.
#[test]
fn compiler_emits_fixed_v1_header_and_matching_manifest() {
    use ivm::ProgramMetadata;
    use kotodama_lang::compiler::Compiler;
    let src = "seiyaku FixedHeader { view fn f() authorize(anyone) -> int { return 3; } }";
    let (artifact, manifest) = Compiler::new()
        .compile_source_with_manifest(src)
        .expect("compile first-release artifact");
    let parsed = ProgramMetadata::parse(&artifact).expect("parse compiler artifact");
    assert_eq!(parsed.metadata.abi_version, 1);
    assert_eq!(parsed.metadata.max_cycles, 0);
    assert_eq!(parsed.header_len, ivm::HEADER_SIZE);
    assert_eq!(
        manifest.abi_hash,
        Some(iroha_crypto::Hash::prehashed(
            ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        ))
    );
}
