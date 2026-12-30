//! An authenticated scalar write followed by reads of the staged value.
use super::*;
use ivm_abi::{
    encoding::wide,
    instruction::wide::{arithmetic, control, memory},
};
#[path = "contract_limits.rs"]
mod limits;
use ivm_abi::state_value::{
    StateValueAtomV1, StateValueKindV1, StateValueNodeV1, StateValueRecordV1, StateValueSchemaV1,
    state_value_schema_hash_v1,
};

pub(super) fn selected() -> bool {
    matches!(
        env::args().nth(2).as_deref(),
        Some(
            "--contract-state-write"
                | "--contract-state-clear"
                | "--contract-state-reserved"
                | "--contract-output-above"
                | "--contract-output-exact"
                | "--contract-output-short"
        )
    )
}
pub(super) fn output_bytes() -> Option<NonZeroU64> {
    match env::args().nth(2).as_deref() {
        Some("--contract-output-above") => NonZeroU64::new(228),
        Some("--contract-output-exact") => NonZeroU64::new(227),
        Some("--contract-output-short") => NonZeroU64::new(226),
        _ => None,
    }
}
pub(super) fn output_refused() -> bool {
    output_bytes().map(NonZeroU64::get) == Some(226)
}
pub(super) fn reserved() -> bool {
    env::args().nth(2).as_deref() == Some("--contract-state-reserved")
}
pub(super) fn slot() -> &'static str {
    if reserved() {
        "pkdeploy_verified_lane_relay_shadow"
    } else {
        "balance"
    }
}
fn clear() -> bool {
    env::args().nth(2).as_deref() == Some("--contract-state-clear")
}
fn schema() -> Result<Vec<u8>> {
    Ok(norito::encode_canonical(&StateValueSchemaV1 {
        nodes: vec![StateValueNodeV1::Leaf(StateValueKindV1::Bool)],
    })?)
}
fn record(value: bool) -> Result<Vec<u8>> {
    Ok(norito::encode_canonical(&StateValueRecordV1 {
        schema_hash: state_value_schema_hash_v1(&schema()?),
        atoms: vec![StateValueAtomV1::Bool(value)],
    })?)
}

// This is the first write after a provisional deletion. A 220-gas call reaches
// this instruction and fails the reservation, rolling back the entire overlay.
pub(super) const SET_PC: u64 = 40;
pub(super) fn append(code: &mut Vec<u8>, header: usize, path: Vec<u8>) -> Result<()> {
    use ivm::{
        pointer_abi::{PointerType, encode_tlv},
        syscalls::*,
    };
    let literals = [
        path,
        encode_tlv(PointerType::NoritoBytes, &record(true)?)?,
        encode_tlv(PointerType::NoritoBytes, &record(false)?)?,
    ];
    let length: usize = literals.iter().map(Vec::len).sum();
    let pad = (4 - (code.len() - header + length) % 4) % 4;
    code.extend(b"LTLB");
    for n in [literals.len(), pad, length] {
        code.extend((n as u32).to_le_bytes());
    }
    let mut offset = 16 + 8 * literals.len() as u64;
    for literal in &literals {
        code.extend(offset.to_le_bytes());
        offset += literal.len() as u64;
    }
    for literal in literals {
        code.extend(literal);
    }
    code.resize(code.len() + pad, 0);
    // Choose true on insertion and false on replacement. The prior presence
    // bit selects one of two authenticated literal addresses.
    let mut words = vec![
        wide::encode_literal(memory::LDLIT, 10, 0),
        wide::encode_scall(SYSCALL_STATE_HAS),
        wide::encode_ri(arithmetic::ADDI, 8, 10, 0),
        wide::encode_literal(memory::LDLIT, 10, 0),
        wide::encode_scall(SYSCALL_STATE_DEL),
        wide::encode_literal(memory::LDLIT, 11, 1),
        wide::encode_literal(memory::LDLIT, 9, 2),
        wide::encode_rr(arithmetic::SUB, 9, 9, 11),
        wide::encode_rr(arithmetic::MUL, 9, 9, 8),
        wide::encode_rr(arithmetic::ADD, 11, 11, 9),
    ];
    assert_eq!(words.len() as u64 * 4, SET_PC);
    words.extend([
        wide::encode_scall(SYSCALL_STATE_SET),
        wide::encode_literal(memory::LDLIT, 10, 0),
        wide::encode_scall(SYSCALL_STATE_GET),
        wide::encode_ri(arithmetic::ADDI, 9, 10, 0),
    ]);
    if clear() {
        words.extend([
            wide::encode_literal(memory::LDLIT, 10, 0),
            wide::encode_scall(SYSCALL_STATE_DEL),
        ]);
    }
    words.extend([
        wide::encode_literal(memory::LDLIT, 10, 0),
        wide::encode_scall(SYSCALL_STATE_HAS),
        wide::encode_ri(arithmetic::ADDI, 5, 10, 0),
        wide::encode_literal(memory::LDLIT, 10, 0),
        wide::encode_scall(SYSCALL_STATE_LEN),
        wide::encode_ri(arithmetic::ADDI, 6, 10, 0),
        wide::encode_ri(arithmetic::ADDI, 7, 11, 0),
        wide::encode_store(memory::STORE64, 12, 0, 0),
        wide::encode_ri(arithmetic::ADDI, 10, 12, 0),
        wide::encode_ri(arithmetic::ADDI, 11, 0, 1),
        wide::encode_rr(control::JALR, 0, 1, 0),
    ]);
    for word in words {
        code.extend(word.to_le_bytes());
    }
    Ok(())
}
pub(super) fn execute(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    output: &Path,
    call: Executable,
    address: &ContractAddress,
) -> Result<()> {
    let path = ivm::mock_wsv::contract_state_path(address, &slot().parse()?)?;
    fs::write(output.join("bool-schema.nrt"), schema()?)?;
    fs::write(output.join("bool-true.nrt"), record(true)?)?;
    fs::write(output.join("bool-false.nrt"), record(false)?)?;
    fs::write(
        output.join("state-path.bare"),
        norito::codec::encode_adaptive(&path),
    )?;
    if !reserved() && output_bytes().is_none() {
        limits::capture(chain, &keys[0], address, output)?;
    }
    let calls = if reserved() || output_refused() {
        vec![(3, 2_000, fault_code())]
    } else {
        vec![(3, 2_000, 1), (4, 2_000, 1), (5, 220, fault_code())]
    };
    for (height, gas, decision) in calls {
        let dir = output.join(format!("fresh-height-{height}"));
        capture_executables(
            chain,
            keys,
            id,
            id,
            [(&keys[0], call.clone(), NonZeroU64::new(gas))].into_iter(),
            &[decision],
            &dir,
            Round::Fresh,
            100_000,
        )?;
        fs::write(dir.join("call-limit.txt"), gas.to_string())?;
        let view = chain.state().world_view();
        let actual = view.smart_contract_state().get(&path);
        if clear() || reserved() || output_refused() {
            assert!(actual.is_none());
        } else {
            let value = actual.ok_or("missing published scalar")?;
            assert_eq!(value, &record(height == 3)?);
            fs::write(
                dir.join("closing-state.bare"),
                norito::codec::encode_adaptive(value),
            )?;
            fs::write(
                output.join(format!("{height}.state.bare")),
                norito::codec::encode_adaptive(value),
            )?;
        }
    }
    Ok(())
}
