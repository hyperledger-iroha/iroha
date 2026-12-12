//! Construct a registered guest that checks each signed Int predicate on 512-bit operands.
mod makoto_contract_fixture;
use iroha_data_model::{block::decode_framed_signed_block, transaction::Executable};
use iroha_primitives::{bigint::BigInt, numeric_abi::IntValueV1};
use ivm::{
    IvmProfileId,
    pointer_abi::{PointerType, encode_tlv},
    syscalls,
};
use ivm_abi::baseline::{
    encoding::wide,
    instruction::wide::{arithmetic, control, memory},
};
use std::{error::Error, fs, path::Path};
type Result<T> = std::result::Result<T, Box<dyn Error>>;

const OPS: [u32; 6] = [
    syscalls::SYSCALL_INT_EQ,
    syscalls::SYSCALL_INT_NE,
    syscalls::SYSCALL_INT_LT,
    syscalls::SYSCALL_INT_LE,
    syscalls::SYSCALL_INT_GT,
    syscalls::SYSCALL_INT_GE,
];

fn literal(digits: &[u8]) -> Result<Vec<u8>> {
    let value = IntValueV1::try_new(BigInt::from_twos_bytes(digits)?)?;
    Ok(encode_tlv(PointerType::Int, &value.encode_frame()?)?)
}

fn image(template: &[u8]) -> Result<Vec<u8>> {
    let mut min = [0u8; 64];
    min[63] = 0x80;
    let mut max = [0xffu8; 64];
    max[63] = 0x7f;
    let lo = literal(&min)?;
    let hi = literal(&max)?;
    let mut output = makoto_contract_fixture::with_literals(template, &[&lo, &hi])?;
    // Set one error bit for any incorrect answer. Returning a nonzero word fails
    // the canonical Unit result check in the registered execution path.
    for (left, right, expected) in [
        (0, 1, [false, true, true, true, false, false]),
        (1, 0, [false, true, false, false, true, true]),
        (0, 0, [true, false, false, true, false, true]),
    ] {
        for (number, true_result) in OPS.into_iter().zip(expected) {
            let mut instructions = vec![
                wide::encode_literal(memory::LDLIT, 10, left),
                wide::encode_literal(memory::LDLIT, 11, right),
                wide::encode_syscallx(number),
            ];
            if true_result {
                instructions.push(wide::encode_rr(arithmetic::SEQ, 10, 10, 0));
            }
            instructions.push(wide::encode_rr(arithmetic::OR, 7, 7, 10));
            for word in instructions {
                output.extend(word.to_le_bytes());
            }
        }
    }
    for word in [
        wide::encode_store(memory::STORE64, 12, 7, 0),
        wide::encode_ri(arithmetic::ADDI, 10, 12, 0),
        wide::encode_ri(arithmetic::ADDI, 11, 0, 1),
        wide::encode_rr(control::JALR, 0, 1, 0),
    ] {
        output.extend(word.to_le_bytes());
    }
    ivm::verify_contract_artifact_for_profile(&output, IvmProfileId::BASELINE_ABI_V1)?;
    Ok(output)
}

fn verify(dir: &Path, wire: &Path) -> Result<()> {
    let image = fs::read(dir.join("clock.to"))?;
    let block = decode_framed_signed_block(&fs::read(wire)?)?;
    let mut transactions = block.external_transactions();
    let tx = transactions.next().ok_or("missing registered invocation")?;
    tx.verify_signature()?;
    let Executable::ContractCall(call) = tx.instructions() else {
        return Err("expected ContractCall".into());
    };
    let (_, outcome) = block
        .network_execution_output_at(0)
        .ok_or("missing executed call")?;
    let signed = tx
        .payload()
        .fee_payment_intent()
        .gas_limit()
        .ok_or("missing gas budget")?
        .get();
    let sim: norito::json::Value =
        norito::json::from_slice(&fs::read(dir.join("simulation.json"))?)?;
    let gas = sim
        .get("gas_used")
        .and_then(norito::json::Value::as_u64)
        .ok_or("missing gas use")?;
    let code = format!("{}", call.expected_code_hash).to_ascii_lowercase();
    if transactions.next().is_some()
        || outcome.result().is_err()
        || call.entrypoint != "run"
        || call.arguments.is_some()
        || call.expected_code_hash != ivm::contract_code_hash(&image)
        || norito::encode_canonical(tx)? != fs::read(dir.join("invocation.signed.nrt"))?
        || sim.get("entrypoint").and_then(norito::json::Value::as_str) != Some("run")
        || sim
            .get("contract_address")
            .and_then(norito::json::Value::as_str)
            != Some(call.contract_address.as_str())
        || sim
            .get("code_hash_hex")
            .and_then(norito::json::Value::as_str)
            .map(str::to_ascii_lowercase)
            != Some(code)
        || sim.get("ok").and_then(norito::json::Value::as_bool) != Some(true)
        || sim.get("gas_limit").and_then(norito::json::Value::as_u64) != Some(signed)
        || gas == 0
    {
        return Err("stock simulation and committed Int comparison differ".into());
    }
    println!("IntComparisons {} {gas}", block.header().height());
    Ok(())
}
fn main() -> Result<()> {
    let argv: Vec<_> = std::env::args().skip(1).collect();
    match argv.as_slice() {
        [op, dir] if op == "build" => {
            let dir = Path::new(dir);
            let bytes = image(&fs::read(dir.join("clock.to"))?)?;
            let checked = ivm::verify_contract_artifact_with_declared_profile(&bytes)?;
            fs::write(dir.join("clock.to"), bytes)?;
            fs::write(
                dir.join("unsigned-manifest.nrt"),
                norito::encode_canonical(&checked.manifest)?,
            )?;
            Ok(())
        }
        [op, dir, wire] if op == "reference" => verify(Path::new(dir), Path::new(wire)),
        _ => Err("expected build DIRECTORY or reference DIRECTORY SIGNED_BLOCK".into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_extrema_are_authenticated_at_their_full_width() {
        let mut min = [0u8; 64];
        min[63] = 128;
        let bytes = literal(&min).unwrap();
        assert_eq!(
            ivm::numeric_tlv::decode_int_bytes(&bytes)
                .unwrap()
                .to_twos_bytes(),
            min
        );
    }
    #[test]
    fn registered_image_exercises_each_predicate_in_all_three_orderings() {
        let (template, _) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest("seiyaku Ints { kotoage fn run() authorize(anyone) {} }")
            .unwrap();
        let bytes = image(&template).unwrap();
        for op in OPS {
            assert_eq!(
                bytes
                    .windows(4)
                    .filter(|word| *word == wide::encode_syscallx(op).to_le_bytes())
                    .count(),
                3
            );
        }
        assert!(image(b"").is_err());
    }
}
