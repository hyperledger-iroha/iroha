//! Certified typed invocation fixtures. Pass --contract-typed TYPE MODE [GAS].
//! TYPE is int, decimal, quantity, bool, string, bytes, name or unit.
//! The read-only map and persisted deletion fixtures use populated initial storage.
//! write and scan run twice (optional successful first budget). remove-gas
//! first requires paid exhaustion at every supplied budget, then removes the
//! retained scalar in a funded successor. gas and scan-gas require exhaustion.
use super::*;
use iroha_data_model::executor::fault::{IvmFaultKindV1, IvmFaultV1};
use iroha_model_base::state_path::StatePath;
use iroha_primitives::{
    numeric::Quantity,
    numeric_abi::{DecimalValueV1, IntValueV1, QuantityValueV1},
};
use ivm::{
    EmbeddedStateType as Ty,
    pointer_abi::{PointerType as Ptr, encode_tlv},
    syscalls::*,
};
use ivm_abi::state_value::{
    StateValueAtomV1 as Atom, StateValueKindV1 as Kind, StateValueNodeV1 as Node,
    StateValueRecordV1, StateValueSchemaV1, state_value_schema_hash_v1,
};

pub(crate) fn typed() -> bool {
    env::args().nth(2).as_deref() == Some("--contract-typed")
}
fn mode() -> String {
    env::args().nth(4).unwrap_or_default()
}
pub(super) fn native_slot() -> bool {
    mode() == "native"
}
pub(super) fn map() -> bool {
    matches!(
        mode().as_str(),
        "scan"
            | "scan-gas"
            | "empty"
            | "full-page"
            | "zero-limit"
            | "bad-limit"
            | "bad-cursor"
            | "wrong-scope"
            | "count"
    )
}
pub(crate) fn seeded() -> bool {
    typed()
        && matches!(
            mode().as_str(),
            "scan" | "scan-gas" | "full-page" | "count" | "remove" | "remove-gas"
        )
}
fn scalar() -> Result<Ty> {
    Ok(match env::args().nth(3).as_deref() {
        Some("int") => Ty::Int,
        Some("decimal") => Ty::Decimal,
        Some("quantity") => Ty::Quantity,
        Some("bool") => Ty::Bool,
        Some("string") => Ty::String,
        Some("bytes") => Ty::Bytes,
        Some("name") => Ty::Name,
        Some("unit") => Ty::Unit,
        _ => return Err("unknown scalar".into()),
    })
}
pub(super) fn declaration() -> Result<Ty> {
    let ty = scalar()?;
    Ok(if map() {
        Ty::StateMap {
            key: Box::new(Ty::Bool),
            value: Box::new(ty),
        }
    } else {
        ty
    })
}
fn number(ty: &Ty, text: &str) -> Result<Vec<u8>> {
    Ok(match ty {
        Ty::Int => encode_tlv(
            Ptr::Int,
            &IntValueV1::try_new(text.parse::<i64>()?.into())?.encode_frame()?,
        )?,
        Ty::Decimal => encode_tlv(
            Ptr::Decimal,
            &DecimalValueV1::new(text.parse()?).encode_frame()?,
        )?,
        Ty::Quantity => encode_tlv(
            Ptr::Quantity,
            &QuantityValueV1::new(Quantity::from_canonical_numeric(text.parse()?)?)
                .encode_frame()?,
        )?,
        _ => return Err("expected number".into()),
    })
}
fn record(ty: &Ty, first: bool) -> Result<Vec<u8>> {
    let leaf = |kind, p| (Node::Leaf(kind), Atom::Pointer(p));
    let (node, atom) = match ty {
        Ty::Int => leaf(Kind::Int, number(ty, if first { "42" } else { "-987" })?),
        Ty::Decimal => leaf(
            Kind::Decimal,
            number(ty, if first { "0.5" } else { "123.45" })?,
        ),
        Ty::Quantity => leaf(
            Kind::Quantity,
            number(ty, if first { "0.5" } else { "123.45" })?,
        ),
        Ty::Bool => (Node::Leaf(Kind::Bool), Atom::Bool(first)),
        Ty::String => leaf(
            Kind::String,
            encode_tlv(Ptr::Blob, if first { b"" } else { "雪".as_bytes() })?,
        ),
        Ty::Bytes => leaf(
            Kind::Bytes,
            encode_tlv(Ptr::Blob, if first { b"old" } else { &[0, 255] })?,
        ),
        Ty::Name => {
            let name: iroha_model_base::name::Name =
                if first { "opening" } else { "updated" }.parse()?;
            leaf(
                Kind::Name,
                encode_tlv(Ptr::Name, &norito::encode_canonical(&name)?)?,
            )
        }
        Ty::Unit => (Node::Unit, Atom::Unit),
        _ => return Err("unsupported type".into()),
    };
    let schema = norito::encode_canonical(&StateValueSchemaV1 { nodes: vec![node] })?;
    Ok(norito::encode_canonical(&StateValueRecordV1 {
        schema_hash: state_value_schema_hash_v1(&schema),
        atoms: vec![atom],
    })?)
}
fn map_key(on: bool) -> Result<StatePath> {
    Ok(ivm::host::canonical_state_map_path(
        &"balance".parse()?,
        &record(&Ty::Bool, on)?,
    )?)
}
fn seed_paths() -> Result<Vec<StatePath>> {
    if !seeded() {
        return Ok(vec![]);
    }
    if map() {
        return Ok(vec![
            map_key(false)?,
            map_key(true)?,
            "balance_extra".parse()?,
        ]);
    }
    Ok(vec![
        "balance".parse()?,
        "a".parse()?,
        "balance_extra".parse()?,
    ])
}
pub(crate) fn seed(
    world: &mut World,
    owner: &AccountId,
    initial: &CertifiedTestChain,
) -> Result<()> {
    let address = ContractAddress::derive(&initial.network_id(), owner, 0, DS)?;
    for (i, key) in seed_paths()?.into_iter().enumerate() {
        let path = ivm::mock_wsv::contract_state_path(&address, &key)?;
        world
            .smart_contract_state_mut_for_testing()
            .insert(path, record(&scalar()?, i == 0)?);
    }
    Ok(())
}
fn foreign_cursor() -> Result<Vec<u8>> {
    use iroha_data_model::smart_contract::state_cursor::*;
    let schema = norito::encode_canonical(&declaration()?)?;
    let ks = ivm_abi::state_value::state_map_key_schema_v1(&Ty::Bool)?;
    Ok(StateCursorV1 {
        instance: format!("sc/{}/", "0".repeat(64)),
        map: "balance".parse()?,
        schema_hash: iroha_crypto::Hash::new_from_chunks(&[
            STATE_CURSOR_SCHEMA_HASH_DOMAIN_V1,
            &schema,
        ])
        .into(),
        key_schema_hash: iroha_data_model::smart_contract::entrypoint::state_key_schema_hash_v1(
            &ks,
        )
        .ok_or("invalid map key schema")?,
        last_key: map_key(false)?,
    }
    .encode_frame()?)
}
// Use all frozen calls in one entry per family. Each instruction reloads its
// operands, including reserved zero registers, from canonical literals.
fn arithmetic(
    words: &mut Vec<u32>,
    literals: &mut Vec<Vec<u8>>,
    ty: &Ty,
    mode: &str,
) -> Result<()> {
    let int = matches!(ty, Ty::Int);
    let divide = mode == "divide";
    literals.push(number(ty, "4")?);
    literals.push(if mode == "pointer" {
        encode_tlv(Ptr::Blob, b"x")?
    } else {
        number(ty, if divide { "0" } else { "2" })?
    });
    literals.push(number(&Ty::Int, "2")?);
    let calls = match (mode, int) {
        ("arithmetic", true) => SYSCALL_INT_FROM_I64..=SYSCALL_INT_MEAN,
        ("arithmetic", false) => SYSCALL_DECIMAL_FROM_INT..=SYSCALL_DECIMAL_MUL_DIV_ROUND,
        ("divide", true) => SYSCALL_INT_DIV..=SYSCALL_INT_DIV,
        ("divide", false) => SYSCALL_DECIMAL_DIV_EXACT..=SYSCALL_DECIMAL_DIV_EXACT,
        (_, true) => SYSCALL_INT_ADD..=SYSCALL_INT_ADD,
        (_, false) => SYSCALL_DECIMAL_ADD..=SYSCALL_DECIMAL_ADD,
    };
    words.push(0x20060c00); // preserve the protected result pointer
    for op in calls {
        words.extend([
            0x340a0003, 0x340b0004, 0x200c0000, 0x200d0000, 0x200e0000, 0x200f0000,
        ]);
        match op {
            SYSCALL_INT_FROM_I64 | SYSCALL_INT_FROM_U64 => words.push(0x200a0004),
            SYSCALL_INT_TO_I64
            | SYSCALL_INT_TO_U64
            | SYSCALL_INT_NEG
            | SYSCALL_INT_ABS
            | SYSCALL_INT_ISQRT
            | SYSCALL_DECIMAL_NEG
            | SYSCALL_DECIMAL_TO_INT_EXACT
            | SYSCALL_DECIMAL_TO_INT_TRUNC
            | SYSCALL_DECIMAL_TO_INT_ROUND => words.push(0x200b0000),
            SYSCALL_DECIMAL_FROM_INT => words.extend([0x340a0005, 0x200b0000]),
            SYSCALL_DECIMAL_DIV_ROUND => words.push(0x340c0005),
            SYSCALL_DECIMAL_MUL_DIV_ROUND => words.extend([0x340c0004, 0x340d0005]),
            _ => {}
        }
        words.push(0x62000000 | op);
    }
    words.push(0x200c0600);
    Ok(())
}
pub(super) fn append(code: &mut Vec<u8>, header: usize, path: Vec<u8>) -> Result<()> {
    let ty = scalar()?;
    let mode = mode();
    let call = |n| 0x62000000u32 | n;
    let path = if mode == "bad-path" {
        encode_tlv(Ptr::NoritoBytes, &[1])?
    } else {
        path
    };
    let mut literals = vec![path];
    let mut words = vec![];
    if native_slot() {
        words.extend([0x340a0000, call(SYSCALL_STATE_HAS)]);
    } else if map() {
        // Preserve the protected result pointer while r12 carries the page limit.
        words.extend([0x20060c00, 0x340a0000, call(SYSCALL_STATE_COUNT)]);
        if mode != "count" {
            words.push(0x340a0000);
            if mode == "bad-cursor" || mode == "wrong-scope" {
                let cursor = if mode == "bad-cursor" {
                    vec![1]
                } else {
                    foreign_cursor()?
                };
                literals.push(encode_tlv(Ptr::NoritoBytes, &cursor)?);
                words.push(0x340b0001);
            } else {
                words.push(0x200b0000);
            }
            let limit = match mode.as_str() {
                "bad-limit" => 65,
                "zero-limit" => 0,
                "full-page" => 64,
                _ => 1,
            };
            words.extend([
                0x200c0000 | limit,
                0x200d0000,
                0x200e0000,
                0x200f0000,
                call(SYSCALL_STATE_SCAN),
            ]);
            if mode == "scan" || mode == "scan-gas" {
                // Resume with the exact r11 returned by the previous stock page, through exhaustion.
                for _ in 0..2 {
                    words.extend([0x340a0000, 0x200c0001, 0x200d0000, call(SYSCALL_STATE_SCAN)]);
                }
            }
        }
        words.push(0x200c0600);
    } else {
        let first = if mode == "bad-record" {
            vec![1]
        } else if mode == "wrong" {
            record(
                &if matches!(ty, Ty::Bool) {
                    Ty::Int
                } else {
                    Ty::Bool
                },
                true,
            )?
        } else {
            record(&ty, true)?
        };
        literals.push(encode_tlv(Ptr::NoritoBytes, &first)?);
        literals.push(encode_tlv(Ptr::NoritoBytes, &record(&ty, false)?)?);
        // Select the replacement only when the predecessor contained this exact slot.
        words.extend([
            0x340a0000,
            call(SYSCALL_STATE_HAS),
            0x20080a00,
            0x340a0000,
            call(SYSCALL_STATE_GET),
            0x340a0000,
            0x340b0001,
            0x34090002,
            0x0209090b,
            0x10090908,
            0x010b0b09,
            call(SYSCALL_STATE_SET),
            0x340a0000,
            call(SYSCALL_STATE_GET),
            0x340a0000,
            call(SYSCALL_STATE_COUNT),
        ]);
        if matches!(ty, Ty::Int | Ty::Decimal) {
            arithmetic(&mut words, &mut literals, &ty, &mode)?;
        }
        if matches!(mode.as_str(), "clear" | "remove" | "remove-gas") {
            words.extend([
                0x340a0000,
                call(SYSCALL_STATE_DEL),
                0x340a0000,
                call(SYSCALL_STATE_COUNT),
            ]);
        }
    }
    words.extend([0x310c0000, 0x200a0c00, 0x200b0001, 0x48000100]);
    let size = literals.iter().map(Vec::len).sum::<usize>();
    let pad = (4 - (code.len() - header + size) % 4) % 4;
    code.extend(b"LTLB");
    for n in [literals.len(), pad, size] {
        code.extend((n as u32).to_le_bytes());
    }
    let mut offset = 16 + 8 * literals.len() as u64;
    for value in &literals {
        code.extend(offset.to_le_bytes());
        offset += value.len() as u64;
    }
    for value in literals {
        code.extend(value);
    }
    code.resize(code.len() + pad, 0);
    for word in words {
        code.extend(word.to_le_bytes());
    }
    Ok(())
}
pub(crate) fn capture_fault(output: &Path, fault: &IvmFaultV1) -> Result<u8> {
    fs::write(
        output.join("fault.bare"),
        norito::codec::encode_adaptive(fault),
    )?;
    fs::write(output.join("fault.txt"), format!("{fault:?}"))?;
    Ok(match fault.kind {
        IvmFaultKindV1::OutOfGas => 180,
        IvmFaultKindV1::PermissionDenied => 182,
        _ => 183,
    })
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
    fs::write(
        output.join("state-path.bare"),
        norito::codec::encode_adaptive(&path),
    )?;
    for key in seed_paths()? {
        let physical = ivm::mock_wsv::contract_state_path(address, &key)?;
        let view = chain.state().world_view();
        let value = view
            .smart_contract_state()
            .get(&physical)
            .ok_or("seeded scope differs from deployed address")?;
        let hash = iroha_data_model::sumeragi_finality::world_state_value_hash_v1(&physical)?;
        fs::write(
            output.join(format!("1.state-{}.bare", hex(hash.as_ref()))),
            norito::codec::encode_adaptive(value),
        )?;
    }
    let mut cases = match mode().as_str() {
        "write" | "arithmetic" | "scan" | "count" | "empty" | "full-page" => {
            let budget = env::args()
                .nth(5)
                .map(|s| s.parse())
                .transpose()?
                .unwrap_or(200_000);
            vec![(budget, 1), (200_000, 1)]
        }
        "clear" | "remove" => vec![(200_000, 1)],
        "native" => vec![(200_000, 182)],
        "wrong" | "bad-record" | "bad-path" | "zero-limit" | "bad-cursor" | "wrong-scope"
        | "bad-limit" | "divide" | "pointer" => {
            vec![(200_000, 183)]
        }
        "gas" | "scan-gas" | "remove-gas" => env::args()
            .skip(5)
            .map(|s| Ok((s.parse()?, 180)))
            .collect::<Result<Vec<_>>>()?,
        _ => return Err("unknown typed fixture mode".into()),
    };
    if cases.is_empty() {
        return Err("supply gas limits".into());
    }
    if mode() == "remove-gas" {
        cases.push((200_000, 1));
    }
    for (index, (gas, decision)) in cases.into_iter().enumerate() {
        let height = index + 3;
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
            250_000,
        )?;
        fs::write(dir.join("call-limit.txt"), gas.to_string())?;
        let view = chain.state().world_view();
        let closing: Vec<_> = view
            .smart_contract_state()
            .iter()
            .map(|(path, _)| path.clone())
            .collect();
        fs::write(
            dir.join("closing-keys.bare"),
            norito::codec::encode_adaptive(&closing),
        )?;
        if !map() {
            let actual = view.smart_contract_state().get(&path);
            if decision == 1 && matches!(mode().as_str(), "write" | "arithmetic") {
                let value = actual.ok_or("missing typed scalar")?;
                assert_eq!(value, &record(&scalar()?, index == 0)?);
                fs::write(
                    dir.join("closing-state.bare"),
                    norito::codec::encode_adaptive(value),
                )?;
            } else if decision != 1 && mode() == "remove-gas" {
                assert_eq!(actual, Some(&record(&scalar()?, true)?));
            } else {
                assert!(actual.is_none());
            }
        }
    }
    Ok(())
}
