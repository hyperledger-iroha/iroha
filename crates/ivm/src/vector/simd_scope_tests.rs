//! Observe SIMD selection inside real ABI V1 and generic carrier host callbacks.

use super::{
    SimdChoice, SimdOverrideGuard, TLS_SIMD_OVERRIDE, decode_override, forced_simd_test_lock,
    simd_choice,
};
use crate::{
    IVM, IVMHost, IvmProfileId, ProgramMetadata, VMError,
    encoding::wide as c10,
    host::{SyscallContext, SyscallQuote},
    runtime::IvmConfig,
    syscalls::SYSCALL_ALLOC,
};
use std::panic::{AssertUnwindSafe, catch_unwind};

const PROFILES: [IvmProfileId; 2] = [IvmProfileId::C10_GENERIC_CARRIER, IvmProfileId::C10_ABI_V1];

// Check the requested setting before unsupported backends are clamped to scalar.
fn thread_override() -> Option<SimdChoice> {
    TLS_SIMD_OVERRIDE.with(|value| decode_override(value.get()))
}

struct Probe<F>(F);

impl<F: FnMut()> IVMHost for Probe<F> {
    fn prepare_syscall(&self, _: u32, _: SyscallQuote<'_>) -> Result<u64, VMError> {
        Ok(0)
    }

    fn syscall(&mut self, number: u32, vm: &mut dyn SyscallContext) -> Result<u64, VMError> {
        assert_eq!(number, SYSCALL_ALLOC);
        (self.0)();
        vm.write_register(10, 1)?;
        Ok(0)
    }

    fn as_any(&mut self) -> &mut dyn std::any::Any
    where
        Self: 'static,
    {
        self
    }
}

fn loaded(profile: IvmProfileId, choice: Option<SimdChoice>) -> IVM {
    let mut image = ProgramMetadata::default().encode_for_profile(profile);
    let words = [c10::encode_scall(SYSCALL_ALLOC), c10::encode_halt()];
    image.extend(words.into_iter().flat_map(u32::to_le_bytes));
    let config = IvmConfig::adaptive(1_000).with_forced_simd(choice);
    let mut vm = IVM::with_config(config).suppress_startup_banner().build();
    vm.load_program_for_profile(&image, profile).unwrap();
    vm
}

#[test]
fn config_forced_simd_overrides_detection() {
    let _lock = forced_simd_test_lock();
    let _caller = SimdOverrideGuard::install(Some(SimdChoice::Neon));
    for profile in PROFILES {
        let mut scalar = loaded(profile, Some(SimdChoice::Scalar));
        assert_eq!(
            scalar.acceleration_policy().forced_simd(),
            Some(SimdChoice::Scalar)
        );
        assert_eq!(thread_override(), Some(SimdChoice::Neon));
        let mut automatic = loaded(profile, Some(SimdChoice::Scalar));
        automatic.set_acceleration_policy(automatic.acceleration_policy().with_forced_simd(None));
        assert_eq!(thread_override(), Some(SimdChoice::Neon));

        scalar.set_host(Probe(|| {
            assert_eq!(thread_override(), Some(SimdChoice::Scalar));
            assert_eq!(simd_choice(), SimdChoice::Scalar);
        }));
        scalar.run().unwrap();
        assert_eq!(scalar.register(10), 1);
        assert_eq!(thread_override(), Some(SimdChoice::Neon));
        automatic
            .run_with_host(&mut Probe(|| assert_eq!(thread_override(), None)))
            .unwrap();
        assert_eq!(automatic.register(10), 1);
        assert_eq!(thread_override(), Some(SimdChoice::Neon));
    }
}

#[test]
fn nested_invocation_restores_outer_override_on_return_and_unwind() {
    let _lock = forced_simd_test_lock();
    let _caller = SimdOverrideGuard::install(Some(SimdChoice::Sse2));
    for [outer, inner] in [PROFILES, [PROFILES[1], PROFILES[0]]] {
        let mut parent = loaded(outer, Some(SimdChoice::Scalar));
        parent
            .run_with_host(&mut Probe(|| {
                assert_eq!(thread_override(), Some(SimdChoice::Scalar));
                let mut child = loaded(inner, None);
                assert_eq!(thread_override(), Some(SimdChoice::Scalar));
                child
                    .run_with_host(&mut Probe(|| assert_eq!(thread_override(), None)))
                    .unwrap();
                assert_eq!(child.register(10), 1);
                assert_eq!(thread_override(), Some(SimdChoice::Scalar));

                let mut failing = loaded(inner, Some(SimdChoice::Avx2));
                failing.set_host(Probe(|| {
                    assert_eq!(thread_override(), Some(SimdChoice::Avx2));
                    panic!("SIMD probe");
                }));
                let panic = catch_unwind(AssertUnwindSafe(|| failing.run())).unwrap_err();
                assert_eq!(panic.downcast_ref::<&str>(), Some(&"SIMD probe"));
                assert_eq!(thread_override(), Some(SimdChoice::Scalar));
            }))
            .unwrap();
        assert_eq!(parent.register(10), 1);
        assert_eq!(thread_override(), Some(SimdChoice::Sse2));
    }
}

#[test]
fn worker_uses_moved_vm_policy_and_restores_its_own_override_after_error() {
    let _lock = forced_simd_test_lock();
    let mut vm = loaded(IvmProfileId::C10_GENERIC_CARRIER, Some(SimdChoice::Scalar));
    std::thread::spawn(move || {
        let _worker = SimdOverrideGuard::install(Some(SimdChoice::Neon));
        vm.run_with_host(&mut Probe(|| {
            assert_eq!(thread_override(), Some(SimdChoice::Scalar))
        }))
        .unwrap();
        assert_eq!(vm.register(10), 1);
        assert_eq!(thread_override(), Some(SimdChoice::Neon));
        vm.set_program_counter(0).unwrap();
        vm.set_gas_limit(1);
        assert!(matches!(
            vm.run(),
            Err(VMError::Trap(crate::VmTrap::OutOfGas))
        ));
        assert_eq!(thread_override(), Some(SimdChoice::Neon));
    })
    .join()
    .unwrap();
}
