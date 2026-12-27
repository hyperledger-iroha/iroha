//! Runtime façade for embedding the IVM safely.
//!
//! This module groups the VM construction types used by embedded hosts.
//!
//! Typical usage:
//! ```
//! use ivm::runtime::{IvmBuilder, IvmConfig};
//!
//! // Start from a configuration preset.
//! let config = IvmConfig::deterministic(1_000);
//! // Optionally tweak via the builder helpers.
//! let mut builder = IvmBuilder::with_config(config).suppress_startup_banner();
//! builder.set_gas_limit(2_000);
//! let (cfg, mut vm) = builder.build_with_config();
//! // `cfg` can be reused to spawn another VM later.
//! let mut vm2 = IvmBuilder::with_config(cfg)
//!     .suppress_startup_banner()
//!     .build();
//! // ... attach host, load programs, run, etc.
//! ```
use crate::error::VmTrap;
pub use crate::ivm::{
    AccelerationPolicy, HardwareCapabilities, IvmBuilder, IvmConfig, IvmConfigBuilder,
};
pub use crate::stack_policy::IvmStackPolicy;
use crate::{VMError, host::IVMHost};

/// A host policy decision for one syscall. Keep the mutable borrow and the
/// number together so the quote and execution cannot use a different host.
pub(crate) struct AuthorizedSyscall<'a> {
    host: &'a mut dyn IVMHost,
    number: u32,
}

impl<'a> AuthorizedSyscall<'a> {
    /// Probe outside the caller's proof logger, including for implicit host calls.
    pub(crate) fn probe(
        host: &'a mut dyn IVMHost,
        policy: crate::SyscallPolicy,
        number: u32,
    ) -> Option<Self> {
        let _host_logger_mask = crate::zk::RegLoggerGuard::mask();
        host.allows_syscall(policy, number)
            .then_some(Self { host, number })
    }

    /// Implicit calls have the same denial as a guest SCALL instruction.
    pub(crate) fn require(
        host: &'a mut dyn IVMHost,
        policy: crate::SyscallPolicy,
        number: u32,
    ) -> Result<Self, VMError> {
        Self::probe(host, policy, number).ok_or(VMError::Trap(VmTrap::UnknownSyscall(number)))
    }

    pub(crate) fn into_parts(self) -> (&'a mut dyn IVMHost, u32) {
        (self.host, self.number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::IVM;
    use crate::PreparedArgumentRecord;
    use crate::error::VmTrap;
    use iroha_primitives::json::Json;
    use std::{any::Any, sync::Arc};

    struct PolicyHost {
        allow: bool,
        calls: usize,
    }
    impl IVMHost for PolicyHost {
        fn allows_syscall(&self, _policy: crate::SyscallPolicy, _number: u32) -> bool {
            self.allow
        }
        fn prepare_syscall(
            &self,
            _number: u32,
            _vm: crate::host::SyscallQuote<'_>,
        ) -> Result<u64, VMError> {
            assert!(self.allow, "denial must precede the host quote");
            Ok(2)
        }
        fn syscall(
            &mut self,
            number: u32,
            vm: &mut dyn crate::host::SyscallContext,
        ) -> Result<u64, VMError> {
            self.calls += 1;
            match number {
                crate::syscalls::SYSCALL_GET_MERKLE_COMPACT => {
                    vm.write_compact_memory_merkle_path()?
                }
                crate::syscalls::SYSCALL_GET_REGISTER_MERKLE_COMPACT => {
                    vm.write_compact_register_merkle_path()?
                }
                _ => panic!("unexpected syscall"),
            };
            panic!("host body unwound")
        }
        fn as_any(&mut self) -> &mut dyn Any {
            self
        }
    }

    #[test]
    fn implicit_root_input_respects_borrowed_and_owned_host_denials_before_quoting() {
        let program = kotodama_lang::compiler::Compiler::new()
            .compile_source(
                "seiyaku Input { view fn echo(bool ready) authorize(anyone) -> bool { return ready; } }",
            )
            .unwrap();
        let number = crate::syscalls::SYSCALL_GET_PUBLIC_INPUT;
        let base = crate::gas::cost_of(crate::encoding::wide::encode_scall(number)).unwrap();
        for owned in [false, true] {
            let mut vm = IVM::new(100_000);
            vm.load_program(&program).unwrap();
            vm.select_entrypoint("echo").unwrap();
            vm.set_register(10, 99);
            let mut host = PolicyHost {
                allow: false,
                calls: 0,
            };
            let result = if owned {
                vm.set_host(host);
                vm.run()
            } else {
                vm.run_with_host(&mut host)
            };
            assert!(matches!(result, Err(VMError::Trap(VmTrap::UnknownSyscall(n))) if n == number));
            assert_eq!(vm.register(10), 99);
            assert_eq!(vm.remaining_gas(), 100_000 - base);
            assert_eq!(vm.get_cycle_count(), 0);
            assert!(vm.call_result_word_count().is_err());
        }
    }

    #[test]
    fn permissive_host_cannot_treat_an_excluded_public_call_as_private() {
        let profile = crate::IvmProfileId::C10_GENERIC_CARRIER;
        let mut program = crate::ProgramMetadata::default().encode_for_profile(profile);
        program.extend_from_slice(&crate::encoding::wide::encode_halt().to_le_bytes());
        let mut vm = IVM::new(100);
        vm.load_program_for_profile(&program, profile).unwrap();
        let mut host = PolicyHost {
            allow: true,
            calls: 0,
        };
        let number = crate::syscalls::SYSCALL_STATE_SCAN;
        assert!(matches!(
            vm.execute_syscall(&mut host, number),
            Err(VMError::Trap(VmTrap::UnknownSyscall(n))) if n == number
        ));
        assert_eq!(vm.remaining_gas(), 100);
        assert_eq!(host.calls, 0);
    }

    #[test]
    fn compact_requests_append_exact_proofs_for_the_original_guest_state() {
        use crate::{Memory, merkle_utils};
        let mut vm = IVM::new(100_000);
        vm.memory
            .store_bytes(Memory::OUTPUT_START, b"prefix")
            .unwrap();
        for index in 10..=13 {
            vm.set_register(index, 1000 + index as u64);
        }
        let registers = vm.registers.snapshot();
        let root = vm.register_root();
        for (index, cap) in [(10, None), (11, Some(3)), (12, None), (13, Some(32))] {
            let before = vm.read_output_used().to_vec();
            let gas = vm.remaining_gas();
            let expected =
                merkle_utils::registers_compact_bundle(&vm.registers, index, cap).unwrap();
            let actual = vm.get_registers_compact_bundle(index, cap).unwrap();
            assert_eq!(actual, expected);
            if cap.is_none() {
                assert_eq!(actual.root, root);
            }
            assert_eq!(vm.registers.snapshot(), registers);
            assert_eq!(vm.register_root(), root);
            assert!(vm.remaining_gas() < gas);
            assert!(vm.read_output_used().starts_with(&before));
            assert_eq!(
                vm.read_output_used().len(),
                before.len() + 9 + 32 * (usize::from(actual.depth) + 1)
            );
            assert!(vm.read_output_used().ends_with(&actual.root));
        }
        for cap in [Some(4), None] {
            let before = vm.read_output_used().to_vec();
            let addr = Memory::HEAP_START;
            let expected = merkle_utils::memory_compact_bundle(&mut vm.memory, addr, cap).unwrap();
            let actual = vm.get_memory_compact_bundle(addr, cap).unwrap();
            assert_eq!(actual, expected);
            assert!(vm.read_output_used().starts_with(&before));
            assert!(vm.read_output_used().ends_with(&actual.root));
            assert_eq!(vm.registers.snapshot(), registers);
        }
    }

    #[test]
    fn compact_append_publishes_one_tracked_write_or_no_bytes_on_refusal() {
        use crate::{Memory, merkle_utils};
        let mut vm = IVM::new(100_000);
        vm.attach_access_logs();
        for i in 0..3 {
            vm.memory.store_u8(Memory::OUTPUT_START + i, 7).unwrap();
        }
        // One row remains. A multi-store header would consume it and leave
        // partial bytes on the next allocation refusal.
        crate::cache_memory::refuse_next_owned_vec_growth_for_test();
        let path = vm.get_registers_compact_bundle(10, Some(1)).unwrap();
        let before = vm.read_output_used().to_vec();
        let gas = vm.remaining_gas();
        let prior_root = vm.memory.root().unwrap();
        assert!(matches!(
            vm.get_memory_compact_bundle(Memory::HEAP_START, Some(1)),
            Err(VMError::Deferred(
                crate::error::VmDeferral::ExecutionDeferred(
                    crate::error::ExecutionDeferral::AllocationUnavailable
                )
            ))
        ));
        assert_eq!(vm.read_output_used(), before);
        assert_eq!(vm.memory.root().unwrap(), prior_root);
        assert!(vm.remaining_gas() < gas);
        assert_eq!(vm.syscall_reserved_gas(), 0);
        let writes = vm.memory.try_write_log_snapshot().unwrap();
        assert_eq!(writes.len(), 4);
        assert_eq!(writes[3].address(), Memory::OUTPUT_START + 3);
        assert_eq!(writes[3].bytes(), &before[3..]);
        let (decoded, len) = merkle_utils::decode_compact_proof_bytes(writes[3].bytes()).unwrap();
        assert_eq!(decoded, path.to_compact_proof());
        assert_eq!(&writes[3].bytes()[len..], &path.root);
        assert!(vm.memory.try_read_log_snapshot().unwrap().is_empty());
        vm.get_memory_compact_bundle(Memory::HEAP_START, Some(1))
            .unwrap();
        assert_eq!(vm.memory.try_write_log_snapshot().unwrap().len(), 5);
    }

    #[test]
    fn compact_append_requires_room_for_the_whole_proof_and_root() {
        use crate::Memory;
        let mut vm = IVM::new(100_000);
        // A one-level proof uses the 9-byte header, a sibling and the root.
        let start = Memory::OUTPUT_START + Memory::OUTPUT_SIZE - (9 + 32 + 32);
        vm.memory.store_u8(start, 7).unwrap();
        let before = vm.read_output_used().to_vec();
        for result in [
            vm.get_registers_compact_bundle(1, Some(1)),
            vm.get_memory_compact_bundle(0, Some(1)),
        ] {
            assert!(matches!(
                result,
                Err(VMError::Trap(VmTrap::MemoryOutOfBounds))
            ));
        }
        assert_eq!(vm.read_output_used(), before);
        assert_eq!(vm.remaining_gas(), 100_000);
        vm.memory.clear_output().unwrap();
        vm.memory.store_u8(start - 1, 7).unwrap();
        vm.get_registers_compact_bundle(1, Some(1)).unwrap();
        assert_eq!(vm.output_used_len(), Memory::OUTPUT_SIZE);
    }

    #[test]
    fn compact_proof_denial_preserves_guest_registers_without_charging_a_quote() {
        let mut vm = IVM::new(100);
        vm.set_host(PolicyHost {
            allow: false,
            calls: 0,
        });
        let registers = [10, 11, 12, 13];
        for i in registers {
            vm.set_register(i, i as u64 + 100);
        }
        for result in [
            vm.get_memory_compact_bundle(0, Some(2)),
            vm.get_registers_compact_bundle(1, Some(3)),
        ] {
            assert!(matches!(
                result,
                Err(VMError::Trap(VmTrap::UnknownSyscall(_)))
            ));
        }
        assert_eq!(registers.map(|i| vm.register(i)), [110, 111, 112, 113]);
        assert_eq!(vm.remaining_gas(), 100);
    }

    #[test]
    fn compact_proof_requests_restore_the_same_owned_host_after_unwind() {
        let mut vm = IVM::new(100);
        vm.set_host(PolicyHost {
            allow: true,
            calls: 0,
        });
        vm.set_register(10, 987);
        for calls in 1..=2 {
            let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if calls == 1 {
                    vm.get_memory_compact_bundle(0, None)
                } else {
                    vm.get_registers_compact_bundle(0, None)
                }
            }));
            assert!(panic.is_err());
            assert_eq!(vm.output_used_len(), 0);
            let host = vm
                .host_mut_any()
                .unwrap()
                .downcast_mut::<PolicyHost>()
                .unwrap();
            assert_eq!(host.calls, calls);
            assert_eq!(vm.register(10), 987);
            assert_eq!(vm.syscall_quote().public_register(10).unwrap(), 987);
            assert_eq!(vm.syscall_reserved_gas(), 0);
            assert_eq!(vm.remaining_gas(), 100 - 2 * calls as u64);
        }
    }

    struct PreparedHost(PreparedArgumentRecord);

    impl IVMHost for PreparedHost {
        fn prepared_entrypoint_arguments(&self) -> Option<PreparedArgumentRecord> {
            Some(self.0.clone())
        }

        fn prepare_syscall(
            &self,
            _number: u32,
            _vm: crate::host::SyscallQuote<'_>,
        ) -> Result<u64, VMError> {
            Err(VMError::Trap(VmTrap::PermissionDenied))
        }

        fn syscall(
            &mut self,
            _number: u32,
            _vm: &mut dyn crate::host::SyscallContext,
        ) -> Result<u64, VMError> {
            panic!("prepared arguments must not request public input")
        }

        fn as_any(&mut self) -> &mut dyn Any {
            self
        }
    }

    #[test]
    fn owned_host_retains_prepared_arguments_and_requires_exact_prepayment() {
        let (program, _) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(
                "seiyaku Prepared { view fn echo(bool ready) authorize(anyone) -> bool { return ready; } }",
            )
            .expect("compile parameterized view");
        let verified = crate::verify_contract_artifact(&program).expect("verify view");
        let schema = verified
            .contract_interface
            .entrypoints
            .iter()
            .find(|entrypoint| entrypoint.name == "echo")
            .expect("echo entrypoint")
            .argument_schema
            .as_ref()
            .expect("argument schema");
        let canonical = ivm_abi::arguments::encode_argument_record_from_json(
            schema,
            &Json::from(norito::json!({"ready": true})),
        )
        .expect("encode arguments");
        crate::reset_argument_record_decode_count();
        let prepared =
            crate::prepare_argument_record_with_gas_limit(schema, Arc::from(canonical), 100_000)
                .expect("prepare arguments");

        let mut vm = IVM::new(100_000);
        vm.load_program(&program).expect("load view");
        vm.select_entrypoint("echo").expect("select view");
        prepared.precharge_vm(&mut vm).expect("prepay arguments");
        vm.set_host(PreparedHost(prepared.clone()));
        vm.run().expect("owned host retains preparation");
        assert_eq!(vm.call_result_word_count().unwrap(), 1);
        assert_eq!(vm.public_call_result_word(0).unwrap(), 1);
        #[cfg(debug_assertions)]
        assert_eq!(crate::argument_record_decode_count(), 1);

        let mut unpaid = IVM::new(100_000);
        unpaid.load_program(&program).unwrap();
        unpaid.select_entrypoint("echo").unwrap();
        unpaid.set_host(PreparedHost(prepared));
        assert!(matches!(
            unpaid.run(),
            Err(VMError::Trap(VmTrap::DecodeError))
        ));
        assert!(unpaid.call_result_word_count().is_err());
        #[cfg(debug_assertions)]
        assert_eq!(crate::argument_record_decode_count(), 1);
    }

    struct SoracloudTemplateHost {
        arguments: PreparedArgumentRecord,
        inner: crate::host::DefaultHost,
    }
    impl IVMHost for SoracloudTemplateHost {
        fn prepared_entrypoint_arguments(&self) -> Option<PreparedArgumentRecord> {
            Some(self.arguments.clone())
        }
        fn prepare_syscall(
            &self,
            number: u32,
            vm: crate::host::SyscallQuote<'_>,
        ) -> Result<u64, VMError> {
            self.inner.prepare_syscall(number, vm)
        }
        fn syscall(
            &mut self,
            number: u32,
            vm: &mut dyn crate::host::SyscallContext,
        ) -> Result<u64, VMError> {
            self.inner.syscall(number, vm)
        }
        fn as_any(&mut self) -> &mut dyn Any {
            self
        }
    }
    #[test]
    fn compiler_soracloud_template_uses_exact_context_schema_and_completed_json_result() {
        let source = include_str!(
            "../../iroha_cli/src/soracloud/templates/v1/static/single_api_contract.ko"
        )
        .replace("__CONTRACT_NAME__", "CanonicalSoracloud")
        .replace("__APP_NAME__", "canonical-app");
        let (program, _) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(&source)
            .expect("compile actual CLI Soracloud template");
        let contract =
            crate::prepare_contract(Arc::from(program)).expect("canonical compiled contract");
        let descriptor = contract
            .entrypoint_descriptor("serve_healthz")
            .expect("template query");
        let schema = descriptor
            .argument_schema
            .as_ref()
            .expect("template context fields");
        assert_eq!(
            schema
                .fields
                .iter()
                .map(|field| field.name.as_str())
                .collect::<Vec<_>>(),
            ["_request_body", "_request_meta", "observed_height"]
        );
        assert_eq!(
            schema
                .fields
                .iter()
                .map(|field| field.ty.nodes.as_slice())
                .collect::<Vec<_>>(),
            [
                &[ivm_abi::entrypoint::EntrypointValueTypeNodeV1::Leaf(
                    ivm_abi::entrypoint::EntrypointValueKindV1::Blob
                )][..],
                &[ivm_abi::entrypoint::EntrypointValueTypeNodeV1::Leaf(
                    ivm_abi::entrypoint::EntrypointValueKindV1::Json
                )][..],
                &[ivm_abi::entrypoint::EntrypointValueTypeNodeV1::Leaf(
                    ivm_abi::entrypoint::EntrypointValueKindV1::Int
                )][..],
            ]
        );
        let canonical = ivm_abi::arguments::encode_argument_record_from_json(schema,
            &Json::from(norito::json!({"_request_body": "0x616263", "_request_meta": {"method": "GET"}, "observed_height": "17"})))
            .expect("exact authenticated template fields");
        let arguments =
            crate::prepare_argument_record_with_gas_limit(schema, Arc::from(canonical), u64::MAX)
                .expect("prepare canonical template input");
        let mut vm = IVM::new(u64::MAX);
        vm.load_prepared(&contract).unwrap();
        vm.select_entrypoint("serve_healthz").unwrap();
        arguments.precharge_vm(&mut vm).unwrap();
        vm.set_host(SoracloudTemplateHost {
            arguments,
            inner: crate::host::DefaultHost::new(),
        });
        vm.run().expect("execute actual compiler-produced query");
        assert_eq!(vm.call_result_word_count().unwrap(), 1);
        let tlv = vm
            .validate_tlv(vm.public_call_result_word(0).unwrap())
            .unwrap();
        assert_eq!(tlv.type_id, crate::pointer_abi::PointerType::Json);
        let json: Json = norito::decode_canonical(tlv.payload).unwrap();
        let value: norito::json::Value = norito::json::from_str(json.get()).unwrap();
        assert_eq!(
            value,
            norito::json!({"app": "canonical-app", "observed_height": "17", "route": "/api/healthz", "status": "ready"})
        );
    }
}
