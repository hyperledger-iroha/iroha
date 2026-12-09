//! Build the registered guest that returns Unit only for its full live address and entrypoint.
mod makoto_contract_fixture;
use iroha_data_model::{
    block::decode_framed_signed_block, smart_contract::ContractAddress, transaction::Executable,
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
fn image(template: &[u8], addr: &ContractAddress) -> Result<Vec<u8>> {
    let address = encode_tlv(PointerType::Blob, addr.as_str().as_bytes())?;
    let entry = encode_tlv(PointerType::Blob, b"run")?;
    let mut out = makoto_contract_fixture::with_literals(template, &[&address, &entry])?;
    for op in [
        wide::encode_syscallx(ivm::syscalls::SYSCALL_SYSVAR_CONTRACT_ADDRESS),
        wide::encode_ri(arithmetic::ADDI, 5, 10, 0),
        wide::encode_literal(memory::LDLIT, 11, 0),
        wide::encode_syscallx(ivm::syscalls::SYSCALL_TLV_EQ),
        wide::encode_rr(arithmetic::SEQ, 7, 10, 0),
        wide::encode_syscallx(ivm::syscalls::SYSCALL_SYSVAR_ENTRYPOINT),
        wide::encode_ri(arithmetic::ADDI, 6, 10, 0),
        wide::encode_literal(memory::LDLIT, 11, 1),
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
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [command, directory, more @ ..] = args.as_slice() else {
        return Err("expected build|reference DIRECTORY [WIRE]".into());
    };
    let dir = Path::new(directory);
    let text = fs::read_to_string(dir.join("expected-address.txt"))?;
    let address: ContractAddress = text.trim().parse()?;
    match (command.as_str(), more) {
        ("build", []) => {
            let bytes = image(&fs::read(dir.join("clock.to"))?, &address)?;
            let verified = ivm::verify_contract_artifact_with_declared_profile(&bytes)?;
            fs::write(dir.join("clock.to"), bytes)?;
            fs::write(
                dir.join("unsigned-manifest.nrt"),
                norito::encode_canonical(&verified.manifest)?,
            )?;
        }
        ("reference", [wire]) => {
            let bytes = fs::read(dir.join("clock.to"))?;
            let block = decode_framed_signed_block(&fs::read(wire)?)?;
            let mut txs = block.external_transactions();
            let tx = txs.next().ok_or("missing invocation")?;
            tx.verify_signature()?;
            let Executable::ContractCall(call) = tx.instructions() else {
                return Err("expected registered call".into());
            };
            let limit = tx
                .payload()
                .fee_payment_intent()
                .gas_limit()
                .ok_or("missing gas budget")?
                .get();
            let (_, outcome) = block
                .network_execution_output_at(0)
                .ok_or("missing executed call")?;
            if txs.next().is_some()
                || outcome.result().is_err()
                || call.contract_address != address
                || call.entrypoint != "run"
                || call.arguments.is_some()
                || call.expected_code_hash != ivm::contract_code_hash(&bytes)
                || norito::encode_canonical(tx)? != fs::read(dir.join("invocation.signed.nrt"))?
            {
                return Err("signed identity differs from the deployed guest".into());
            }
            let sim: norito::json::Value =
                norito::json::from_slice(&fs::read(dir.join("simulation.json"))?)?;
            let get = |name: &str| {
                sim.get(name)
                    .ok_or_else(|| format!("simulation lacks {name}"))
            };
            let gas = get("gas_used")?.as_u64().ok_or("invalid gas")?;
            if get("ok")?.as_bool() != Some(true)
                || get("contract_address")?.as_str() != Some(address.as_str())
                || get("entrypoint")?.as_str() != Some("run")
                || get("gas_limit")?.as_u64() != Some(limit)
                || gas == 0
                || get("code_hash_hex")?.as_str().map(str::to_ascii_lowercase)
                    != Some(format!("{}", call.expected_code_hash).to_ascii_lowercase())
            {
                return Err(format!("unexpected stock simulation receipt {sim:?}").into());
            }
            println!(
                "Identity {} {gas} {} run",
                block.header().height(),
                address.as_str()
            );
        }
        _ => return Err("unknown command".into()),
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn admitted_guest_binds_both_identity_literals() {
        let (t, _) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(
                "seiyaku Identity { kotoage fn run() authorize(anyone) {} }",
            )
            .unwrap();
        let a: ContractAddress = "irohac1qyqqqqqqqqqqqqz5cvzv4jl3rz9y8j5gwgjmh27p79c0djgpsceut"
            .parse()
            .unwrap();
        let i = image(&t, &a).unwrap();
        assert!(i.windows(60).any(|w| w == a.as_str().as_bytes()));
        assert!(
            i.windows(4).any(|w| w
                == wide::encode_syscallx(ivm::syscalls::SYSCALL_SYSVAR_ENTRYPOINT).to_le_bytes())
        );
        assert!(image(b"", &a).is_err());
    }
}
