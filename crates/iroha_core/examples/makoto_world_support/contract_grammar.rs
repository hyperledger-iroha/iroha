//! Offline Makoto contract admission fixtures for the current ABI V1 instruction set.
//!
//! Each image keeps the same State read guest's header, interface and indexed
//! literal. Change its instructions only, then ask the native verifier for the
//! verdict. A refused guest has a separately marked test manifest with the
//! original interface and its own code hash. The signature authenticates the
//! test input and does not imply admission.
use std::{fmt::Write as _, fs, path::Path};

use iroha_crypto::KeyPair;
use iroha_data_model::smart_contract::manifest::ContractManifest;
use ivm_abi::{
    encoding::wide as enc,
    instruction::wide::{self as isa, arithmetic, control, memory},
    syscalls as sys,
};

use super::Result;

/// Generate bodies in stable order. Derive invalid opcodes from the live ISA.
fn bodies() -> Vec<(String, Vec<u32>)> {
    let load = enc::encode_literal(memory::LDLIT, 10, 0);
    let ret = [
        enc::encode_store(memory::STORE64, 12, 0, 0),
        enc::encode_ri(arithmetic::ADDI, 10, 12, 0),
        enc::encode_ri(arithmetic::ADDI, 11, 0, 1),
        enc::encode_ri(control::JALR, 0, 1, 0),
    ];
    let mut cases = vec![("unit".to_owned(), ret.to_vec())];
    for (name, number) in [
        ("get", sys::SYSCALL_STATE_GET),
        ("has", sys::SYSCALL_STATE_HAS),
        ("len", sys::SYSCALL_STATE_LEN),
        ("del", sys::SYSCALL_STATE_DEL),
        ("set", sys::SYSCALL_STATE_SET),
        ("test-only", sys::SYSCALL_KOTO_TEST_ACTOR_ACCOUNT),
    ] {
        let call = enc::encode_scall(number);
        for (flow, mut words) in [
            ("straight", vec![]),
            ("skip", vec![enc::encode_branch(control::BEQ, 0, 0, 3)]),
            (
                "fallthrough",
                vec![enc::encode_branch(control::BNE, 0, 0, 3)],
            ),
            (
                "abort",
                vec![enc::encode_scall(sys::SYSCALL_CONTRACT_ABORT)],
            ),
        ] {
            words.extend([load, call]);
            words.extend(ret);
            cases.push((format!("{flow}-{name}"), words));
        }
    }
    for (name, word) in [
        (
            "branch-past-end",
            enc::encode_branch(control::BEQ, 0, 0, 100),
        ),
        ("jump-before-start", enc::encode_offset24(control::JMP, -1)),
        ("missing-literal", enc::encode_literal(memory::LDLIT, 10, 1)),
        ("literal-reserved-bits", load | 1 << 16),
    ] {
        let mut words = vec![word];
        words.extend(ret);
        cases.push((name.to_owned(), words));
    }
    cases.push(("missing-return".to_owned(), vec![load]));
    for op in (0..=u8::MAX).filter(|&op| !isa::is_valid_opcode(op)) {
        let mut words = vec![u32::from(op) << 24];
        words.extend(ret);
        cases.push((format!("invalid-opcode-{op:02x}"), words));
    }
    cases
}

fn capture(
    output: &Path,
    id: &str,
    key: &KeyPair,
    code: &[u8],
    original: &ContractManifest,
) -> Result<String> {
    let hash = ivm::contract_code_hash(code);
    let (manifest, verdict, origin, reason) =
        match ivm::verify_contract_artifact_with_declared_profile(code) {
            Ok(artifact) => (artifact.manifest, "ok", "verified", String::new()),
            Err(error) if error.is_local_deferral() => return Err(error.into()),
            Err(error) => {
                let mut twin = original.clone();
                twin.code_hash = Some(hash);
                (
                    twin,
                    "refused",
                    "twin",
                    error.to_string().replace(['\t', '\n', '\r'], " "),
                )
            }
        };
    let budget = iroha_allocation::AllocationBudget::new(10_485_760);
    let _reserve = budget.try_reserve_bytes(8_388_608)?;
    let ctx = norito::core::DecodeBudgetContext::try_new_owned(
        norito::DecodeLimits::new(16_384, 1_048_576, 16_384, 8_388_608, 256),
        &budget,
    )?;
    let signed = manifest.try_signed(&ctx, 1_048_576, key)?;
    let provenance = signed
        .provenance
        .as_ref()
        .ok_or("missing signing evidence")?;
    let signing = signed.signature_payload_bytes(&ctx, 1_048_576)?;
    for (suffix, bytes) in [
        ("code", code),
        ("signing", signing.as_slice()),
        ("signer", provenance.signer.to_bytes().1),
        ("signature", provenance.signature.payload()),
        ("hash", hash.as_ref()),
        ("entry", b"run".as_slice()),
    ] {
        fs::write(output.join(format!("{id}.{suffix}")), bytes)?;
    }
    Ok(format!("{verdict}\t{origin}\t{reason}"))
}

pub(crate) fn write(output: &Path, key: &KeyPair) -> Result<()> {
    let mut code = super::artifact(false)?;
    let template = ivm::verify_contract_artifact_with_declared_profile(&code)?;
    let mut rows = String::from("id\tcase\tverdict\tmanifest\treason\n");
    for (index, (name, words)) in bodies().into_iter().enumerate() {
        code.truncate(template.code_offset);
        code.extend(words.into_iter().flat_map(u32::to_le_bytes));
        let id = format!("{index:05}");
        let verdict = capture(output, &id, key, &code, &template.manifest)?;
        writeln!(rows, "{id}\t{name}\t{verdict}")?;
    }
    fs::write(output.join("verdicts.tsv"), rows)?;
    Ok(())
}

#[test]
fn signed_grammar_distinguishes_admitted_and_refused_code() -> Result<()> {
    use iroha_crypto::{Algorithm, Signature};

    let dir = tempfile::tempdir()?;
    let key = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519);
    write(dir.path(), &key)?;
    let rows = fs::read_to_string(dir.path().join("verdicts.tsv"))?;
    assert_eq!(rows.lines().skip(1).count(), bodies().len());
    for (name, expected) in [
        ("unit", "ok\tverified"),
        ("invalid-opcode-ff", "refused\ttwin"),
    ] {
        let row = rows
            .lines()
            .find(|row| row.split('\t').nth(1) == Some(name))
            .unwrap();
        assert!(row.contains(expected), "{row}");
        let id = row.split_once('\t').unwrap().0;
        let read = |suffix| fs::read(dir.path().join(format!("{id}.{suffix}")));
        let hash = ivm::contract_code_hash(&read("code")?);
        assert_eq!(read("hash")?.as_slice(), hash.as_ref().as_slice());
        let signature = Signature::from_bytes(&read("signature")?);
        signature.verify(key.public_key(), &read("signing")?)?;
    }
    Ok(())
}
