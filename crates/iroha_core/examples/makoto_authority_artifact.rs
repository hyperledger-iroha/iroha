//! Build and execute the deployed authority comparison using the ordinary ledger CoreHost.
mod makoto_contract_fixture;

use iroha_core::smartcontracts::ivm::host::CoreHost;
use iroha_data_model::{
    account::{AccountId, AuthorityWitnessRef},
    block::decode_framed_signed_block,
    transaction::Executable,
};
use ivm::{
    IvmProfileId,
    pointer_abi::{PointerType, encode_tlv},
};
use ivm_abi::baseline::{
    encoding::wide,
    instruction::wide::{arithmetic, control, memory},
};
use std::{error::Error, fs, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn image(template: &[u8], account: &AccountId) -> Result<Vec<u8>> {
    let frame = ivm::codec::encode_canonical_norito(account)?;
    let tlv = encode_tlv(PointerType::AccountId, &frame)?;
    let mut out = makoto_contract_fixture::with_literals(template, &[&tlv])?;
    // Both dynamically allocated pointers must equal the actual expected AccountId literal.
    // Retain both handles so the stock witness and Makoto can inspect every returned byte.
    for op in [
        wide::encode_syscallx(ivm::syscalls::SYSCALL_GET_AUTHORITY),
        wide::encode_ri(arithmetic::ADDI, 5, 10, 0),
        wide::encode_literal(memory::LDLIT, 11, 0),
        wide::encode_syscallx(ivm::syscalls::SYSCALL_TLV_EQ),
        wide::encode_rr(arithmetic::SEQ, 7, 10, 0),
        wide::encode_syscallx(ivm::syscalls::SYSCALL_SYSVAR_AUTHORITY),
        wide::encode_ri(arithmetic::ADDI, 6, 10, 0),
        wide::encode_literal(memory::LDLIT, 11, 0),
        wide::encode_syscallx(ivm::syscalls::SYSCALL_TLV_EQ),
        wide::encode_rr(arithmetic::SEQ, 8, 10, 0),
        wide::encode_rr(arithmetic::OR, 7, 7, 8),
        wide::encode_store(memory::STORE64, 12, 7, 0),
        wide::encode_ri(arithmetic::ADDI, 10, 12, 0),
        wide::encode_ri(arithmetic::ADDI, 11, 0, 1),
        wide::encode_rr(control::JALR, 0, 1, 0),
    ] {
        out.extend(op.to_le_bytes());
    }
    ivm::verify_contract_artifact_for_profile(&out, IvmProfileId::BASELINE_ABI_V1)?;
    Ok(out)
}

fn execute(bytes: &[u8], account: &AccountId, gas: u64) -> Result<u64> {
    let mut vm = ivm::IVM::new(1_000);
    vm.load_program_for_profile(bytes, IvmProfileId::BASELINE_ABI_V1)?;
    vm.select_entrypoint("run")?;
    vm.set_gas_limit(gas);
    let mut host = CoreHost::new(account.clone());
    vm.run_with_host(&mut host)?;
    if vm.public_call_result_word(0)? != 0 || vm.register(5) == vm.register(6) {
        return Err("Unit return or authority pointer identity mismatch".into());
    }
    let expected = ivm::codec::encode_canonical_norito(account)?;
    for reg in [5, 6] {
        let ptr = vm.validate_tlv(vm.register(reg))?;
        if ptr.type_id != PointerType::AccountId || ptr.version != 1 || ptr.payload != expected {
            return Err("authority TLV does not contain the original full AccountId".into());
        }
    }
    Ok(gas.checked_sub(vm.remaining_gas()).ok_or("invalid gas")?)
}

fn main() -> Result<()> {
    let cmd: Vec<_> = std::env::args().skip(1).collect();
    let [mode, directory, subject] = cmd.as_slice() else {
        return Err("expected build|reference|controls DIRECTORY ACCOUNT_FRAME_OR_BLOCK".into());
    };
    let d = Path::new(directory);
    let source = fs::read(subject)?;
    match mode.as_str() {
        "build" => {
            let account: AccountId = norito::decode_canonical(&source)?;
            let bytes = image(&fs::read(d.join("clock.to"))?, &account)?;
            let contract = ivm::verify_contract_artifact_with_declared_profile(&bytes)?;
            fs::write(d.join("clock.to"), bytes)?;
            fs::write(
                d.join("unsigned-manifest.nrt"),
                norito::encode_canonical(&contract.manifest)?,
            )?;
        }
        "reference" => {
            let bytes = fs::read(d.join("clock.to"))?;
            let block = decode_framed_signed_block(&source)?;
            let mut all = block.external_transactions();
            let tx = all.next().ok_or("no signed call")?;
            let Executable::ContractCall(call) = tx.instructions() else {
                return Err("expected ContractCall".into());
            };
            tx.verify_signature()?;
            if all.next().is_some()
                || call.entrypoint != "run"
                || call.arguments.is_some()
                || call.expected_code_hash != ivm::contract_code_hash(&bytes)
            {
                return Err("signed call differs from artifact".into());
            }
            let limit = tx
                .payload()
                .fee_payment_intent()
                .gas_limit()
                .ok_or("missing signed gas")?
                .get();
            let used = execute(&bytes, tx.authority(), limit)?;
            let frame = ivm::codec::encode_canonical_norito(tx.authority())?;
            if frame != fs::read(d.join("authority.nrt"))? {
                return Err("captured identity differs from the caller".into());
            }
            let AuthorityWitnessRef::Single { key, .. } = tx
                .bound_authority_witness()
                .map_err(|_| "authority witness does not bind the authority")?
                .view()
            else {
                return Err("expected single key".into());
            };
            print!("Authority {} {used}", block.header().height());
            for b in key {
                print!(" {b}");
            }
            println!();
        }
        "controls" => {
            let account: AccountId = norito::decode_canonical(&source)?;
            let bytes = fs::read(d.join("clock.to"))?;
            let used = execute(&bytes, &account, 100_000)?;
            let other = AccountId::new(
                iroha_crypto::KeyPair::random_with_algorithm(iroha_crypto::Algorithm::Ed25519)
                    .public_key()
                    .clone(),
            );
            if execute(&bytes, &other, 100_000).is_ok()
                || execute(&bytes, &account, used - 1).is_ok()
                || execute(&bytes, &account, used)? != used
            {
                return Err("wrong caller or gas threshold unexpected".into());
            }
            println!(
                "Full identity matched at exact gas {used}. One gas below and a different caller were refused."
            );
        }
        _ => return Err("unknown operation".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_ledger_host_returns_only_the_selected_caller_at_the_metered_boundary() {
        let (template, _) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(
                "seiyaku Caller { kotoage fn run() authorize(anyone) {} }",
            )
            .expect("baseline Unit contract");
        let account = AccountId::new(
            iroha_crypto::KeyPair::random_with_algorithm(iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        assert!(image(b"", &account).is_err());
        let bytes = image(&template, &account).expect("embed the caller in the typed literal");
        let gas = execute(&bytes, &account, 100_000).expect("ledger returns the selected account");
        assert_eq!(execute(&bytes, &account, gas).unwrap(), gas);
        assert!(execute(&bytes, &account, gas - 1).is_err());
        let other = AccountId::new(
            iroha_crypto::KeyPair::random_with_algorithm(iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        assert!(execute(&bytes, &other, 100_000).is_err());
    }
}
