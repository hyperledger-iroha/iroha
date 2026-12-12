//! Build a registered chain-ID reader and check its exact returned Blob using the ledger CoreHost.

mod makoto_contract_fixture;

use iroha_core::smartcontracts::ivm::host::CoreHost;
use iroha_data_model::{
    account::AccountId, block::decode_framed_signed_block, transaction::Executable,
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

fn image(template: &[u8], chain: &str) -> Result<Vec<u8>> {
    let literal = encode_tlv(PointerType::Blob, chain.as_bytes())?;
    let mut out = makoto_contract_fixture::with_literals(template, &[&literal])?;
    for op in [
        wide::encode_syscallx(ivm::syscalls::SYSCALL_SYSVAR_CHAIN_ID),
        wide::encode_ri(arithmetic::ADDI, 5, 10, 0),
        wide::encode_literal(memory::LDLIT, 11, 0),
        wide::encode_syscallx(ivm::syscalls::SYSCALL_TLV_EQ),
        wide::encode_rr(arithmetic::SEQ, 7, 10, 0),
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

fn execute(bytes: &[u8], account: &AccountId, label: &str, gas: u64) -> Result<u64> {
    let mut vm = ivm::IVM::new(1_000);
    vm.load_program_for_profile(bytes, IvmProfileId::BASELINE_ABI_V1)?;
    vm.select_entrypoint("run")?;
    vm.set_gas_limit(gas);
    let mut host = CoreHost::new(account.clone());
    host.set_chain_id(&label.parse()?);
    vm.run_with_host(&mut host)?;
    let cell = vm.validate_tlv(vm.register(5))?;
    if cell.type_id != PointerType::Blob
        || cell.version != 1
        || cell.payload != label.as_bytes()
        || vm.public_call_result_word(0)? != 0
    {
        return Err("registered chain-id result differs from the trusted ledger label".into());
    }
    Ok(gas.checked_sub(vm.remaining_gas()).ok_or("invalid gas")?)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [command, folder, label, rest @ ..] = args.as_slice() else {
        return Err("expected build|reference DIRECTORY CHAIN_LABEL [SIGNED_BLOCK]".into());
    };
    let path = Path::new(folder);
    let artifact = path.join("clock.to");
    match (command.as_str(), rest) {
        ("build", []) => {
            let bytes = image(&fs::read(&artifact)?, label)?;
            let checked = ivm::verify_contract_artifact_with_declared_profile(&bytes)?;
            fs::write(artifact, bytes)?;
            fs::write(
                path.join("unsigned-manifest.nrt"),
                norito::encode_canonical(&checked.manifest)?,
            )?;
        }
        ("reference", [wire]) => {
            let bytes = fs::read(artifact)?;
            let block = decode_framed_signed_block(&fs::read(wire)?)?;
            let mut txs = block.external_transactions();
            let tx = txs.next().ok_or("missing registered call")?;
            let Executable::ContractCall(call) = tx.instructions() else {
                return Err("expected ContractCall".into());
            };
            if txs.next().is_some()
                || call.entrypoint != "run"
                || call.arguments.is_some()
                || call.expected_code_hash != ivm::contract_code_hash(&bytes)
            {
                return Err("committed code identity differs".into());
            }
            let limit = tx
                .payload()
                .fee_payment_intent()
                .gas_limit()
                .ok_or("missing signed gas")?
                .get();
            let used = execute(&bytes, tx.authority(), label, limit)?;
            if execute(&bytes, tx.authority(), &format!("{label}X"), limit).is_ok()
                || execute(&bytes, tx.authority(), label, used - 1).is_ok()
                || execute(&bytes, tx.authority(), label, used)? != used
            {
                return Err("chain substitution or gas control differs".into());
            }
            print!("ChainId {} {used}", block.header().height().get());
            for byte in label.bytes() {
                print!(" {byte}");
            }
            println!();
        }
        _ => return Err("expected build|reference DIRECTORY CHAIN_LABEL [SIGNED_BLOCK]".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_guest_checks_chain_blob_and_exact_gas() {
        let (template, _) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest("seiyaku Chain { kotoage fn run() authorize(anyone) {} }")
            .expect("baseline Unit contract");
        let account = AccountId::new(
            iroha_crypto::KeyPair::random_with_algorithm(iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let label = "makoto-local-observer";
        assert!(image(&[], label).is_err());
        let bytes = image(&template, label).expect("admitted chain ID reader");
        let gas = execute(&bytes, &account, label, 10_000).expect("matching stock chain ID");
        assert_eq!(gas, 134);
        assert_eq!(execute(&bytes, &account, label, gas).unwrap(), gas);
        assert!(execute(&bytes, &account, label, gas - 1).is_err());
        assert!(execute(&bytes, &account, "other-chain", gas).is_err());
    }
}
