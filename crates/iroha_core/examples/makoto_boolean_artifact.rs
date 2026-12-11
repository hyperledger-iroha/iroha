//! Build and independently execute a registered, single-Boolean Kotoage using the ledger CoreHost.
use iroha_core::smartcontracts::ivm::host::CoreHost;
use iroha_data_model::{
    account::AccountId,
    block::decode_framed_signed_block,
    executor::ValidationFail,
    prelude::Json,
    smart_contract::entrypoint::{
        EntrypointArgumentFieldV1, EntrypointArgumentSchemaV1, EntrypointValueKindV1,
        EntrypointValueTypeNodeV1, EntrypointValueTypeV1,
    },
    transaction::{Executable, error::TransactionRejectionReason},
};
use std::{error::Error, fs, path::Path, sync::Arc};
type Result<T> = std::result::Result<T, Box<dyn Error>>;
fn schema() -> EntrypointArgumentSchemaV1 {
    EntrypointArgumentSchemaV1 {
        fields: vec![EntrypointArgumentFieldV1 {
            name: "approved".into(),
            ty: EntrypointValueTypeV1 {
                nodes: vec![EntrypointValueTypeNodeV1::Leaf(EntrypointValueKindV1::Bool)],
            },
        }],
    }
}
fn record(value: bool) -> Result<Vec<u8>> {
    Ok(ivm_abi::arguments::encode_argument_record_from_json(
        &schema(),
        &Json::new(norito::json!({"approved": value})),
    )?)
}
fn run(image: &[u8], account: &AccountId, original: &[u8], gas: u64) -> Result<(u64, u64)> {
    let read = ivm::ProgramMetadata::parse_for_profile(image, ivm::IvmProfileId::BASELINE_ABI_V1)?;
    let interface = read.contract_interface.ok_or("interface missing")?;
    let selector = interface
        .entrypoints
        .iter()
        .find(|e| e.name == "run")
        .ok_or("missing selector")?;
    let schema = selector
        .argument_schema
        .as_ref()
        .ok_or("missing typed arguments")?;
    let prepared = ivm::prepare_argument_record_with_gas_limit(schema, Arc::from(original), gas)?;
    let mut vm = ivm::IVM::new(1000);
    vm.load_program_for_profile(image, ivm::IvmProfileId::BASELINE_ABI_V1)?;
    vm.select_entrypoint("run")?;
    vm.set_gas_limit(gas);
    prepared.precharge_vm(&mut vm)?;
    let mut host = CoreHost::with_accounts_and_argument_record(
        account.clone(),
        Arc::new(vec![]),
        Some(prepared),
    );
    vm.run_with_host(&mut host)?;
    if vm.public_call_result_word(0)? != 0 {
        return Err("expected canonical Unit".into());
    }
    Ok((vm.register(5), gas - vm.remaining_gas()))
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [action, directory, tail @ ..] = args.as_slice() else {
        return Err("expected build|reference|refusal DIRECTORY [BLOCK SIGNED [MODE]]".into());
    };
    let dir = Path::new(directory);
    if action == "build" && tail.is_empty() {
        let bytes = typed_artifact(&schema());
        let verified = ivm::verify_contract_artifact_with_declared_profile(&bytes)?;
        fs::write(dir.join("clock.to"), &bytes)?;
        fs::write(
            dir.join("unsigned-manifest.nrt"),
            norito::encode_canonical(&verified.manifest)?,
        )?;
        for flag in [true, false] {
            fs::write(dir.join(format!("arg-{flag}.nrt")), record(flag)?)?;
        }
        return Ok(());
    }
    let [block, signed, mode @ ..] = tail else {
        return Err("missing certified original or signed input".into());
    };
    let wire = decode_framed_signed_block(&fs::read(block)?)?;
    let mut all = wire.external_transactions();
    let tx = all.next().ok_or("signed input missing")?;
    tx.verify_signature()?;
    if all.next().is_some() || norito::encode_canonical(tx)? != fs::read(signed)? {
        return Err("signed transaction mismatch".into());
    }
    let Executable::ContractCall(call) = tx.instructions() else {
        return Err("expected registered call".into());
    };
    let bytes = fs::read(dir.join("clock.to"))?;
    if call.entrypoint != "run" || call.expected_code_hash != ivm::contract_code_hash(&bytes) {
        return Err("registered code mismatch".into());
    }
    let arg = call.arguments.as_deref().ok_or("missing argument")?;
    let (_, out) = wire
        .network_execution_output_at(0)
        .ok_or("missing certified outcome")?;
    let limit = tx
        .payload()
        .fee_payment_intent()
        .gas_limit()
        .ok_or("missing signed gas")?
        .get();
    let computed = run(&bytes, tx.authority(), arg, limit);
    if action == "reference" && mode.is_empty() {
        if out.result().is_err() || arg != record(true)? {
            return Err("expected applied true call".into());
        }
        let (value, gas) = computed?;
        if value != 1 {
            return Err("guest read wrong Boolean".into());
        }
        println!("Boolean {} {gas} true", wire.header().height());
    } else if action == "refusal" && mode.len() == 1 {
        let why = out
            .result()
            .as_ref()
            .err()
            .ok_or("expected refused transaction")?;
        use iroha_data_model::executor::fault::{
            IvmFaultKindV1, IvmFaultPositionV1, IvmInvocationSelectorV1,
        };
        let expected = match (mode[0].as_str(), why.baseline()) {
            (
                "wrong-review",
                Some(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(detail))),
            ) => {
                arg == record(true)?
                    && computed.is_ok()
                    && detail
                        == "top-level ContractCall arguments differ from the canonical contract_payload metadata"
            }
            (
                "missing-review",
                Some(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(detail))),
            ) => {
                arg == record(true)?
                    && computed.is_ok()
                    && detail == "parameterized entrypoint requires a payload"
            }
            (
                "false-argument",
                Some(TransactionRejectionReason::Validation(ValidationFail::IvmFault(fault))),
            ) => {
                arg == record(false)?
                    && computed.is_err()
                    && fault.kind == IvmFaultKindV1::DecodeError
                    && fault.site.code_hash == call.expected_code_hash
                    && fault.site.selector == IvmInvocationSelectorV1::Entrypoint(0)
                    && fault.site.position == (IvmFaultPositionV1::Execute { pc_offset: 20 })
            }
            _ => false,
        };
        if !expected {
            return Err(format!("unexpected typed outcome {why:?}").into());
        }
        println!("{} H{} {why:?}", mode[0], wire.header().height());
    } else {
        return Err("unknown operation".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_boolean_record_controls_the_result_and_metering() {
        let account = AccountId::new(
            iroha_crypto::KeyPair::random_with_algorithm(iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let image = typed_artifact(&schema());
        let yes = record(true).unwrap();
        let (observed, gas) = run(&image, &account, &yes, 100_000).unwrap();
        assert_eq!(observed, 1);
        let required = (gas..gas + 1000)
            .find(|limit| run(&image, &account, &yes, *limit).is_ok())
            .unwrap();
        assert_eq!(run(&image, &account, &yes, required).unwrap(), (1, gas));
        assert!(run(&image, &account, &yes, required - 1).is_err());
        assert!(run(&image, &account, &record(false).unwrap(), 100_000).is_err());
        let mut bad = yes;
        bad[31] ^= 1;
        assert!(run(&image, &account, &bad, 100_000).is_err());
    }
}
fn typed_artifact(schema: &EntrypointArgumentSchemaV1) -> Vec<u8> {
    use ivm_abi::baseline::{
        encoding::wide,
        instruction::wide::{arithmetic, control, memory},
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
                arguments: ivm::call::CallSchemaV1::from_entrypoint_arguments(schema).unwrap(),
                results: ivm::call::CallSchemaV1::unit(),
            }],
        seiyaku_name: "SignedBoolean".to_owned(),
        compiler_fingerprint: "stock-signed-boolean".to_owned(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
            name: "run".to_owned(),
            kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
            params: schema.fields.iter().map(|f| iroha_data_model::smart_contract::manifest::EntrypointParamDescriptor { name:f.name.clone(), type_name:"bool".into() }).collect(),
            argument_schema: Some(schema.clone()),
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
        wide::encode_load(memory::LOAD64, 5, 10, ((schema.fields.len() - 1) * 8) as i8),
        wide::encode_rr(arithmetic::SEQ, 7, 5, 0),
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
