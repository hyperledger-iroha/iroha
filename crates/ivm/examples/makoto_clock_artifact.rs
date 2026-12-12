//! Build the public baseline Kotoage used to compare certified block-context reads.
use std::{error::Error, fs, path::PathBuf};

fn clock_artifact() -> Vec<u8> {
    use ivm_abi::baseline::{
        encoding::wide,
        instruction::wide::{arithmetic, control, memory, system},
    };
    let metadata = ivm::ProgramMetadata {
        max_cycles: 1_000,
        ..ivm::ProgramMetadata::default()
    };
    let interface = ivm::EmbeddedContractInterfaceV1 {
        events: Vec::new(),
        enum_types: Vec::new(),
        permissions: Vec::new(),
        callables: vec![ivm::call::EmbeddedCallableV1 {
                entry_pc: 0,
                frame_bytes: 0,
                arguments: ivm::call::CallSchemaV1::empty(),
                results: ivm::call::CallSchemaV1::unit(),
            }],
        seiyaku_name: "BlockClock".to_owned(),
        compiler_fingerprint: "iroha-block-clock-comparison".to_owned(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
            name: "run".to_owned(),
            kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
            params: Vec::new(),
            argument_schema: None,
            return_type: Some("()".to_owned()),
            return_schema: Some(iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeV1 {
                nodes: vec![iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeNodeV1::Unit],
            }),
            authorization: iroha_data_model::smart_contract::manifest::EntrypointAuthorizationV1::Anyone,
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
            entry_pc: 0,
        }],
        error_messages: Vec::new(),
        error_types: Vec::new(),
        states: Vec::new(),
    };
    let mut artifact = metadata.encode_for_profile(ivm::IvmProfileId::BASELINE_ABI_V1, 0);
    artifact.extend_from_slice(&interface.encode_section());
    for instruction in [
        wide::encode_syscallx(ivm::syscalls::SYSCALL_SYSVAR_BLOCK_HEIGHT),
        wide::encode_ri(arithmetic::ADDI, 5, 10, 0),
        wide::encode_syscallx(ivm::syscalls::SYSCALL_SYSVAR_BLOCK_TIME_MS),
        wide::encode_ri(arithmetic::ADDI, 6, 10, 0),
        wide::encode_sys(
            system::SCALL,
            u8::try_from(ivm::syscalls::SYSCALL_CURRENT_TIME_MS).unwrap(),
        ),
        // The public Unit result must be zero. A missing height or time, or a
        // disagreement between the two time calls, produces a rejected return.
        wide::encode_rr(arithmetic::SNE, 7, 6, 10),
        wide::encode_rr(arithmetic::SEQ, 8, 5, 0),
        wide::encode_rr(arithmetic::OR, 7, 7, 8),
        wide::encode_rr(arithmetic::SEQ, 8, 6, 0),
        wide::encode_rr(arithmetic::OR, 7, 7, 8),
        wide::encode_store(memory::STORE64, 12, 7, 0),
        wide::encode_ri(arithmetic::ADDI, 10, 12, 0),
        wide::encode_ri(arithmetic::ADDI, 11, 0, 1),
        // The baseline protected return is the register form of `JALR`.
        wide::encode_rr(control::JALR, 0, 1, 0),
    ] {
        artifact.extend_from_slice(&instruction.to_le_bytes());
    }
    ivm::verify_contract_artifact_with_declared_profile(&artifact).expect("valid contract fixture");
    artifact
}

fn execute(image: &[u8], height: u64, time_ms: u64, limit: u64) -> Result<u64, Box<dyn Error>> {
    let mut host = ivm::host::DefaultHost::new();
    host.set_current_block_height(height);
    host.set_current_time_ms(time_ms);
    let mut vm = ivm::IVM::new(1_000);
    vm.set_host(host);
    vm.load_program_for_profile(image, ivm::IvmProfileId::BASELINE_ABI_V1)?;
    vm.select_entrypoint("run")?;
    vm.set_gas_limit(limit);
    vm.run()?;
    if vm.public_call_result_word(0)? != 0 || (vm.register(5), vm.register(6)) != (height, time_ms)
    {
        return Err("guest result or observed context differs".into());
    }
    Ok(limit
        .checked_sub(vm.remaining_gas())
        .ok_or("invalid remaining gas")?)
}

fn main() -> Result<(), Box<dyn Error>> {
    use iroha_data_model::transaction::Executable;
    let paths: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    match paths.as_slice() {
        [out] => {
            let image = clock_artifact();
            let selected = ivm::verify_contract_artifact_with_declared_profile(&image)?;
            fs::write(out.join("clock.to"), &image)?;
            fs::write(
                out.join("unsigned-manifest.nrt"),
                norito::encode_canonical(&selected.manifest)?,
            )?;
        }
        [out, wire] => {
            let image = fs::read(out.join("clock.to"))?;
            let block = iroha_data_model::block::decode_framed_signed_block(&fs::read(wire)?)?;
            let mut txs = block.external_transactions();
            let tx = txs.next().ok_or("missing signed call")?;
            let Executable::ContractCall(call) = tx.instructions() else {
                return Err("expected contract call".into());
            };
            if txs.next().is_some()
                || call.entrypoint != "run"
                || call.arguments.is_some()
                || call.expected_code_hash != ivm::contract_code_hash(&image)
            {
                return Err("unexpected invocation or artifact".into());
            }
            let limit = tx
                .payload()
                .fee_payment_intent()
                .gas_limit()
                .ok_or("missing signed gas limit")?
                .get();
            let header = block.header();
            let height = header.height().get();
            let block_time_ms = u64::try_from(header.creation_time().as_millis())?;
            // Stock Core passes the signed transaction creation time as the logical
            // invocation clock. Static block validation requires it to precede the block.
            let guest_time_ms = u64::try_from(tx.creation_time().as_millis())?;
            if guest_time_ms >= block_time_ms {
                return Err("call creation time must precede its block".into());
            }
            let gas = execute(&image, height, guest_time_ms, limit)?;
            println!("Context {height} {guest_time_ms} {block_time_ms} {gas}");
        }
        _ => return Err("expected OUTPUT_DIR [COMMITTED_WIRE]".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn return_requires_real_block_context() {
        let image = clock_artifact();
        for (height, time, succeeds) in [(3, 987_654, true), (0, 987_654, false), (3, 0, false)] {
            let gas = execute(&image, height, time, 100_000);
            assert_eq!(gas.is_ok(), succeeds);
            if let Ok(gas) = gas {
                assert!(gas > 0 && gas < 100_000);
            }
        }
    }
}
