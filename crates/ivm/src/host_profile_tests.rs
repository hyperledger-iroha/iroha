//! The original artifact profile survives preparation, caching and program installation.
use crate::{HostProfileV1, IVM, ProgramMetadata};
use kotodama_lang::compiler::{Compiler, CompilerOptions};

#[test]
fn immutable_host_profile_survives_prepared_and_raw_loads_and_failed_replacement() {
    let source = "seiyaku Profile { view fn value() authorize(anyone) -> int { return 7; } }";
    let mut vm = IVM::new(u64::MAX);
    assert_eq!(vm.host_profile(), HostProfileV1::Baseline);
    for profile in [
        HostProfileV1::Baseline,
        HostProfileV1::ExecutionHeaderClock,
        HostProfileV1::Baseline,
    ] {
        let artifact = Compiler::new_with_options(CompilerOptions {
            host_profile: profile,
            ..Default::default()
        })
        .compile_source(source)
        .unwrap();
        let prepared = crate::prepare_contract(artifact.clone().into()).unwrap();
        assert_eq!(prepared.host_profile(), profile);
        assert_eq!(
            prepared.metadata().encode_for_profile(profile),
            artifact[..crate::metadata::HEADER_SIZE]
        );
        vm.load_prepared(&prepared).unwrap();
        assert_eq!(vm.host_profile(), profile);
        vm.load_program(&artifact).unwrap();
        assert_eq!(vm.host_profile(), profile);
        assert_eq!(vm.try_clone_snapshot().unwrap().host_profile(), profile);
        let mut unknown = ProgramMetadata::default().encode_for_profile(profile);
        unknown[17] ^= 1;
        assert!(vm.load_program(&unknown).is_err());
        assert_eq!(
            vm.host_profile(),
            profile,
            "failed admission must not publish a different profile"
        );
    }
    vm.load_code(&[]).unwrap();
    assert_eq!(
        vm.host_profile(),
        HostProfileV1::Baseline,
        "raw diagnostic load must clear a prior artifact profile"
    );
}

#[test]
fn captured_c63_baseline_artifact_keeps_its_exact_hash_and_logical_clock() {
    // Tracked c63 artifact; never regenerate this baseline to bless new semantics.
    let artifact = include_bytes!(
        "../tests/fixtures/predecoder/mixed/artifacts/artifact_v1_1_mode00_vlen0_cycles0_abi1.to"
    );
    let parsed = ProgramMetadata::parse(artifact).unwrap();
    assert_eq!(parsed.host_profile, HostProfileV1::Baseline);
    assert_eq!(
        parsed.encode_header(),
        artifact[..crate::metadata::HEADER_SIZE]
    );
    assert_eq!(&artifact[17..49], &HostProfileV1::Baseline.hash());
    let mut vm = IVM::new(u64::MAX);
    vm.load_program(artifact).unwrap();
    let mut host = crate::CoreHost::new()
        .with_current_time_ms(7)
        .with_execution_header_time_ms(42);
    use crate::host::IVMHost;
    host.syscall(crate::syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS, &mut vm)
        .unwrap();
    assert_eq!(
        vm.register(10),
        7,
        "an old admitted artifact retains its original logical clock"
    );
}
