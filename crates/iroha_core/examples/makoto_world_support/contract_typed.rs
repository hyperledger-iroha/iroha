//! Certified typed invocation fixtures. Pass --contract-typed TYPE MODE [GAS].
//! TYPE is int, decimal, quantity, bool, string, bytes, name or unit.
//! The read-only map and persisted deletion fixtures use populated initial storage.
//! write and scan run twice (optional successful first budget). remove-gas
//! first requires paid exhaustion at every supplied budget, then removes the
//! retained scalar in a funded successor. gas and scan-gas require exhaustion.
use super::*;
use iroha_data_model::executor::fault::{
    IvmFaultKindV1, IvmFaultPositionV1, IvmFaultV1, NumericFaultV1, PointerAbiFaultV1,
};
use iroha_data_model::smart_contract::manifest::{
    ContractErrorTypeDescriptor, ContractErrorVariantDescriptor,
};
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

use ivm_abi::{
    encoding::wide,
    instruction::wide::{arithmetic, control, memory},
};

pub(crate) fn typed() -> bool {
    env::args().nth(2).as_deref() == Some("--contract-typed")
}
fn mode() -> String {
    env::args().nth(4).unwrap_or_default()
}
pub(super) fn item_limit() -> Option<NonZeroU64> {
    if typed() && matches!(mode().as_str(), "items" | "items-get" | "batch-items") {
        let raw = env::args().nth(5).expect("item limit");
        let limit = raw.parse().expect("item limit integer");
        assert!((1..=3).contains(&limit));
        return NonZeroU64::new(limit);
    }
    None
}
pub(super) fn argument_guest() -> bool {
    typed() && mode() == "argument"
}
pub(super) fn argument_schema()
-> iroha_data_model::smart_contract::entrypoint::EntrypointArgumentSchemaV1 {
    use iroha_data_model::smart_contract::entrypoint::*;
    EntrypointArgumentSchemaV1 {
        fields: vec![EntrypointArgumentFieldV1 {
            name: "approved".into(),
            ty: EntrypointValueTypeV1 {
                nodes: vec![EntrypointValueTypeNodeV1::Leaf(EntrypointValueKindV1::Bool)],
            },
        }],
    }
}
fn argument(flag: bool) -> Result<Vec<u8>> {
    Ok(ivm_abi::arguments::encode_argument_record_from_json(
        &argument_schema(),
        &iroha_primitives::json::Json::new(norito::json!({"approved": flag})),
    )?)
}
pub(crate) fn argument_review(
    executable: &Executable,
) -> Result<Option<iroha_model_base::metadata::Metadata>> {
    use iroha_primitives::json::Json;
    let Executable::ContractCall(call) = executable else {
        return Ok(None);
    };
    if !argument_guest() {
        return Ok(None);
    }
    let flag = call.arguments.as_deref() == Some(argument(true)?.as_slice());
    assert_eq!(call.arguments.as_deref(), Some(argument(flag)?.as_slice()));
    let mut review = iroha_model_base::metadata::Metadata::default();
    for (name, value) in [
        (
            "contract_address",
            Json::new(call.contract_address.to_string()),
        ),
        (
            "contract_code_hash",
            Json::new(call.expected_code_hash.to_string()),
        ),
        ("contract_entrypoint", Json::new(call.entrypoint.clone())),
        (
            "contract_payload",
            Json::new(norito::json!({"approved": flag})),
        ),
    ] {
        review.insert(name.parse()?, value);
    }
    Ok(Some(review))
}
pub(super) fn general_names() -> Vec<String> {
    if !typed() {
        return vec![];
    }
    let count = match mode().as_str() {
        "items"
        | "items-get"
        | "batch-items"
        | "block-calls"
        | "block-rollback"
        | "multi-large-open"
        | "multi-large-set"
        | "multi-foreign-get"
        | "multi-cycle"
        | "multi-contract-abort"
        | "multi-malformed-open"
        | "multi-hints"
        | "multi-hints-gas"
        | "multi-fee-read" => 2,
        "multi-slots" | "multi-delete" => env::args()
            .nth(5)
            .expect("state count")
            .parse()
            .expect("state count integer"),
        _ => return vec![],
    };
    assert!((2..=9).contains(&count));
    let mut names = vec!["balance".into()];
    if count == 2 {
        names.push(
            if mode() == "multi-fee-read" {
                "ValidationFeeRewards"
            } else {
                "reserve"
            }
            .into(),
        );
    } else {
        // Deliberately reverse the remaining declarations so the peer must
        // preserve its own physical ordering instead of using CNTR order.
        names.extend((1..count).rev().map(|i| format!("slot{i}")));
    }
    names
}
pub(super) fn cycle_limit_case() -> bool {
    matches!(mode().as_str(), "cycle" | "multi-cycle")
}
pub(super) fn narrow_hints() -> bool {
    matches!(mode().as_str(), "multi-hints" | "multi-hints-gas")
}
pub(super) fn native_slot() -> bool {
    mode() == "native"
}
pub(super) fn map_write() -> bool {
    typed() && mode() == "map-write"
}
pub(super) fn map() -> bool {
    matches!(
        mode().as_str(),
        "map-write"
            | "scan"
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
            "scan"
                | "scan-gas"
                | "full-page"
                | "count"
                | "remove"
                | "remove-gas"
                | "multi-delete"
                | "multi-large-open"
                | "multi-foreign-get"
                | "multi-malformed-open"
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
fn large_record() -> Result<Vec<u8>> {
    let blob = encode_tlv(Ptr::Blob, &[42; 1024])?;
    let nodes = vec![Node::Leaf(Kind::Bytes)];
    let schema = norito::encode_canonical(&StateValueSchemaV1 { nodes })?;
    Ok(norito::encode_canonical(&StateValueRecordV1 {
        schema_hash: state_value_schema_hash_v1(&schema),
        atoms: vec![Atom::Pointer(blob)],
    })?)
}
fn seed_paths() -> Result<Vec<StatePath>> {
    if !seeded() {
        return Ok(vec![]);
    }
    let general = general_names();
    if !general.is_empty() {
        return general.into_iter().map(|s| Ok(s.parse()?)).collect();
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
        let value = if i == 0 && mode() == "multi-large-open" {
            large_record()?
        } else if i == 0 && mode() == "multi-foreign-get" {
            record(&Ty::Bytes, true)?
        } else if i == 0 && mode() == "multi-malformed-open" {
            vec![1]
        } else {
            record(&scalar()?, i == 0)?
        };
        world
            .smart_contract_state_mut_for_testing()
            .insert(path, value);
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
    words.push(wide::encode_ri(arithmetic::ADDI, 6, 12, 0)); // preserve the protected result pointer
    for op in calls {
        words.extend([
            wide::encode_literal(memory::LDLIT, 10, 3),
            wide::encode_literal(memory::LDLIT, 11, 4),
            wide::encode_ri(arithmetic::ADDI, 12, 0, 0),
            wide::encode_ri(arithmetic::ADDI, 13, 0, 0),
            wide::encode_ri(arithmetic::ADDI, 14, 0, 0),
            wide::encode_ri(arithmetic::ADDI, 15, 0, 0),
        ]);
        match op {
            SYSCALL_INT_FROM_I64 | SYSCALL_INT_FROM_U64 => {
                words.push(wide::encode_ri(arithmetic::ADDI, 10, 0, 4))
            }
            SYSCALL_INT_TO_I64
            | SYSCALL_INT_TO_U64
            | SYSCALL_INT_NEG
            | SYSCALL_INT_ABS
            | SYSCALL_INT_ISQRT
            | SYSCALL_DECIMAL_NEG
            | SYSCALL_DECIMAL_TO_INT_EXACT
            | SYSCALL_DECIMAL_TO_INT_TRUNC
            | SYSCALL_DECIMAL_TO_INT_ROUND => {
                words.push(wide::encode_ri(arithmetic::ADDI, 11, 0, 0))
            }
            SYSCALL_DECIMAL_FROM_INT => words.extend([
                wide::encode_literal(memory::LDLIT, 10, 5),
                wide::encode_ri(arithmetic::ADDI, 11, 0, 0),
            ]),
            SYSCALL_DECIMAL_DIV_ROUND => words.push(wide::encode_literal(memory::LDLIT, 12, 5)),
            SYSCALL_DECIMAL_MUL_DIV_ROUND => words.extend([
                wide::encode_literal(memory::LDLIT, 12, 4),
                wide::encode_literal(memory::LDLIT, 13, 5),
            ]),
            _ => {}
        }
        words.push(wide::encode_scall(op));
    }
    words.push(wide::encode_ri(arithmetic::ADDI, 12, 6, 0));
    Ok(())
}
/// Exercise each reachable numeric rejection with canonical typed operands.
fn numeric_rejection(words: &mut Vec<u32>, literals: &mut Vec<Vec<u8>>, mode: &str) -> Result<()> {
    let tiny = format!("0.{}1", "0".repeat(27));
    let large = format!("1{}", "0".repeat(100));
    let (call, left, right) = match mode {
        "math-mantissa" => (
            SYSCALL_DECIMAL_MUL,
            number(&Ty::Decimal, &large)?,
            number(&Ty::Decimal, &large)?,
        ),
        "math-scale" => (
            SYSCALL_DECIMAL_MUL,
            number(&Ty::Decimal, &tiny)?,
            number(&Ty::Decimal, "0.1")?,
        ),
        "math-repeat" => (
            SYSCALL_DECIMAL_DIV_EXACT,
            number(&Ty::Decimal, "1")?,
            number(&Ty::Decimal, "3")?,
        ),
        "math-exact-scale" => (
            SYSCALL_DECIMAL_DIV_EXACT,
            number(&Ty::Decimal, &tiny)?,
            number(&Ty::Decimal, "2")?,
        ),
        "math-bad-scale" | "math-rounding" => (
            SYSCALL_DECIMAL_DIV_ROUND,
            number(&Ty::Decimal, "4")?,
            number(&Ty::Decimal, "2")?,
        ),
        "math-inexact" => (
            SYSCALL_DECIMAL_TO_INT_EXACT,
            number(&Ty::Decimal, "0.5")?,
            vec![],
        ),
        "math-negative-quantity" => (SYSCALL_QUANTITY_FROM_INT, number(&Ty::Int, "-1")?, vec![]),
        "math-underflow" => (
            SYSCALL_QUANTITY_SUB,
            number(&Ty::Quantity, "1")?,
            number(&Ty::Quantity, "2")?,
        ),
        "math-mode" | "math-reserved" | "math-address" => (
            SYSCALL_INT_ADD,
            number(&Ty::Int, "1")?,
            number(&Ty::Int, "2")?,
        ),
        "math-root" => (SYSCALL_INT_ISQRT, number(&Ty::Int, "-1")?, vec![]),
        _ => return Err("unknown numeric rejection".into()),
    };
    literals.push(left);
    words.extend([
        wide::encode_ri(arithmetic::ADDI, 6, 12, 0),
        wide::encode_literal(memory::LDLIT, 10, 3),
        wide::encode_ri(arithmetic::ADDI, 11, 0, 0),
        wide::encode_ri(arithmetic::ADDI, 12, 0, 0),
        wide::encode_ri(arithmetic::ADDI, 13, 0, 0),
        wide::encode_ri(arithmetic::ADDI, 14, 0, 0),
        wide::encode_ri(arithmetic::ADDI, 15, 0, 0),
    ]);
    if !right.is_empty() {
        literals.push(right);
        words.push(wide::encode_literal(memory::LDLIT, 11, 4));
    }
    match mode {
        "math-bad-scale" | "math-rounding" => {
            literals.push(number(
                &Ty::Int,
                if mode == "math-rounding" { "2" } else { "29" },
            )?);
            words.push(wide::encode_literal(memory::LDLIT, 12, 5));
            if mode == "math-rounding" {
                words.push(wide::encode_ri(arithmetic::ADDI, 13, 0, 7));
            }
        }
        "math-mode" => words.push(wide::encode_ri(arithmetic::ADDI, 14, 0, 2)),
        "math-reserved" => words.push(wide::encode_ri(arithmetic::ADDI, 12, 0, 1)),
        "math-address" => words.push(wide::encode_ri(arithmetic::ADDI, 10, 0, 0)),
        _ => {}
    }
    words.extend([
        wide::encode_scall(call),
        wide::encode_ri(arithmetic::ADDI, 12, 6, 0),
    ]);
    Ok(())
}
fn append_general(words: &mut Vec<u32>, literals: &mut Vec<Vec<u8>>, ty: &Ty) -> Result<()> {
    let mode = mode();
    let names = general_names();
    for name in names.iter().skip(1) {
        let path: StatePath = name.parse()?;
        literals.push(encode_tlv(
            Ptr::NoritoBytes,
            &norito::encode_canonical(&path)?,
        )?);
    }
    let first = u16::try_from(names.len())?;
    let second = first + 1;
    let first_record = if mode == "multi-large-set" {
        large_record()?
    } else {
        record(ty, true)?
    };
    literals.push(encode_tlv(Ptr::NoritoBytes, &first_record)?);
    literals.push(encode_tlv(Ptr::NoritoBytes, &record(ty, false)?)?);
    for slot in 0..first {
        let path = wide::encode_literal(memory::LDLIT, 10, slot);
        if mode == "multi-delete" && slot % 2 == 0 {
            words.extend([path, wide::encode_scall(SYSCALL_STATE_DEL)]);
        } else if matches!(
            mode.as_str(),
            "multi-large-open"
                | "multi-foreign-get"
                | "multi-malformed-open"
                | "multi-delete"
                | "multi-fee-read"
        ) {
            words.extend([path, wide::encode_scall(SYSCALL_STATE_GET)]);
        } else {
            words.push(path);
            if mode == "items" {
                words.extend([
                    wide::encode_scall(SYSCALL_STATE_HAS),
                    wide::encode_ri(arithmetic::ADDI, 8, 10, 0),
                ]);
            } else {
                words.extend([
                    wide::encode_scall(SYSCALL_STATE_GET),
                    wide::encode_rr(arithmetic::SNE, 8, 10, 0),
                ]);
            }
            // In this fixture the refused transaction deletes a previously present
            // value before it runs out of gas. The following GET sees the rollback.
            if mode == "block-rollback" && slot == 0 {
                words.extend([path, wide::encode_scall(SYSCALL_STATE_DEL)]);
            }
            words.extend([
                path,
                wide::encode_literal(memory::LDLIT, 11, first),
                wide::encode_literal(memory::LDLIT, 9, second),
                wide::encode_rr(arithmetic::SUB, 9, 9, 11),
                wide::encode_rr(arithmetic::MUL, 9, 9, 8),
                wide::encode_rr(arithmetic::ADD, 11, 11, 9),
                wide::encode_scall(SYSCALL_STATE_SET),
            ]);
        }
    }
    Ok(())
}
pub(super) fn append(code: &mut Vec<u8>, header: usize, path: Vec<u8>) -> Result<()> {
    let ty = scalar()?;
    if argument_guest() {
        for word in [
            wide::encode_load(memory::LOAD64, 5, 10, 0),
            wide::encode_rr(arithmetic::SEQ, 7, 5, 0),
            wide::encode_store(memory::STORE64, 12, 7, 0),
            wide::encode_ri(arithmetic::ADDI, 10, 12, 0),
            wide::encode_ri(arithmetic::ADDI, 11, 0, 1),
            wide::encode_rr(control::JALR, 0, 1, 0),
        ] {
            code.extend(word.to_le_bytes());
        }
        return Ok(());
    }
    let mode = mode();
    let path = if mode == "bad-path" {
        encode_tlv(Ptr::NoritoBytes, &[1])?
    } else {
        path
    };
    let mut literals = vec![path];
    let mut words = vec![];
    if !general_names().is_empty() {
        append_general(&mut words, &mut literals, &ty)?;
    } else if native_slot() {
        words.extend([
            wide::encode_literal(memory::LDLIT, 10, 0),
            wide::encode_scall(SYSCALL_STATE_HAS),
        ]);
    } else if map_write() {
        let path = norito::encode_canonical(&map_key(true)?)?;
        literals.push(encode_tlv(Ptr::NoritoBytes, &path)?);
        literals.push(encode_tlv(Ptr::NoritoBytes, &record(&ty, true)?)?);
        words.extend([
            wide::encode_literal(memory::LDLIT, 10, 1),
            wide::encode_literal(memory::LDLIT, 11, 2),
            wide::encode_scall(SYSCALL_STATE_SET),
        ]);
    } else if map() {
        // Preserve the protected result pointer while r12 carries the page limit.
        words.extend([
            wide::encode_ri(arithmetic::ADDI, 6, 12, 0),
            wide::encode_literal(memory::LDLIT, 10, 0),
            wide::encode_scall(SYSCALL_STATE_COUNT),
        ]);
        if mode != "count" {
            words.push(wide::encode_literal(memory::LDLIT, 10, 0));
            if mode == "bad-cursor" || mode == "wrong-scope" {
                let cursor = if mode == "bad-cursor" {
                    vec![1]
                } else {
                    foreign_cursor()?
                };
                literals.push(encode_tlv(Ptr::NoritoBytes, &cursor)?);
                words.push(wide::encode_literal(memory::LDLIT, 11, 1));
            } else {
                words.push(wide::encode_ri(arithmetic::ADDI, 11, 0, 0));
            }
            let limit = match mode.as_str() {
                "bad-limit" => 65,
                "zero-limit" => 0,
                "full-page" => 64,
                _ => 1,
            };
            words.extend([
                wide::encode_ri(arithmetic::ADDI, 12, 0, limit),
                wide::encode_ri(arithmetic::ADDI, 13, 0, 0),
                wide::encode_ri(arithmetic::ADDI, 14, 0, 0),
                wide::encode_ri(arithmetic::ADDI, 15, 0, 0),
                wide::encode_scall(SYSCALL_STATE_SCAN),
            ]);
            if mode == "scan" || mode == "scan-gas" {
                // Resume with the exact r11 returned by the previous stock page, through exhaustion.
                for _ in 0..2 {
                    words.extend([
                        wide::encode_literal(memory::LDLIT, 10, 0),
                        wide::encode_ri(arithmetic::ADDI, 12, 0, 1),
                        wide::encode_ri(arithmetic::ADDI, 13, 0, 0),
                        wide::encode_scall(SYSCALL_STATE_SCAN),
                    ]);
                }
            }
        }
        words.push(wide::encode_ri(arithmetic::ADDI, 12, 6, 0));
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
            wide::encode_literal(memory::LDLIT, 10, 0),
            wide::encode_scall(SYSCALL_STATE_HAS),
            wide::encode_ri(arithmetic::ADDI, 8, 10, 0),
            wide::encode_literal(memory::LDLIT, 10, 0),
            wide::encode_scall(SYSCALL_STATE_GET),
            wide::encode_literal(memory::LDLIT, 10, 0),
            wide::encode_literal(memory::LDLIT, 11, 1),
            wide::encode_literal(memory::LDLIT, 9, 2),
            wide::encode_rr(arithmetic::SUB, 9, 9, 11),
            wide::encode_rr(arithmetic::MUL, 9, 9, 8),
            wide::encode_rr(arithmetic::ADD, 11, 11, 9),
            wide::encode_scall(SYSCALL_STATE_SET),
            wide::encode_literal(memory::LDLIT, 10, 0),
            wide::encode_scall(SYSCALL_STATE_GET),
            wide::encode_literal(memory::LDLIT, 10, 0),
            wide::encode_scall(SYSCALL_STATE_COUNT),
        ]);
        if mode.starts_with("math-") {
            numeric_rejection(&mut words, &mut literals, &mode)?;
        } else if matches!(ty, Ty::Int | Ty::Decimal) {
            arithmetic(&mut words, &mut literals, &ty, &mode)?;
        }
        if mode == "divide-word" {
            words.push(wide::encode_rr(arithmetic::DIV, 8, 0, 0)); // DIV r8,r0,r0
        }
        if matches!(mode.as_str(), "clear" | "remove" | "remove-gas") {
            words.extend([
                wide::encode_literal(memory::LDLIT, 10, 0),
                wide::encode_scall(SYSCALL_STATE_DEL),
                wide::encode_literal(memory::LDLIT, 10, 0),
                wide::encode_scall(SYSCALL_STATE_COUNT),
            ]);
        }
    }
    if mode == "multi-contract-abort" {
        let descriptor = ContractErrorTypeDescriptor {
            identity: "pkg:unit/Failure".into(),
            variants: vec![ContractErrorVariantDescriptor {
                name: "Denied".into(),
                code: 1,
            }],
        };
        let literal = u16::try_from(literals.len())?;
        literals.push(encode_tlv(
            Ptr::NoritoBytes,
            &norito::encode_canonical(&descriptor)?,
        )?);
        words.extend([
            wide::encode_literal(memory::LDLIT, 10, literal),
            wide::encode_ri(arithmetic::ADDI, 11, 0, 1),
            wide::encode_ri(arithmetic::ADDI, 12, 0, 0),
            wide::encode_ri(arithmetic::ADDI, 13, 0, 0),
            wide::encode_ri(arithmetic::ADDI, 14, 0, 0),
            wide::encode_ri(arithmetic::ADDI, 15, 0, 0),
            wide::encode_scall(SYSCALL_CONTRACT_ABORT),
        ]);
    }
    if mode == "abort" {
        words.push(wide::encode_scall(SYSCALL_ABORT));
    }
    if mode == "bad-result" {
        // Write a well-formed result table containing an invalid Unit word.
        words.extend([
            wide::encode_ri(arithmetic::ADDI, 8, 0, 1),
            wide::encode_store(memory::STORE64, 12, 8, 0),
        ]);
    } else if mode != "no-result" {
        words.push(wide::encode_store(memory::STORE64, 12, 0, 0));
    }
    words.extend([
        wide::encode_ri(arithmetic::ADDI, 10, 12, 0),
        wide::encode_ri(arithmetic::ADDI, 11, 0, 1),
        wide::encode_rr(control::JALR, 0, 1, 0),
    ]);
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
    let expected = match mode().as_str() {
        "math-mantissa" => Some(NumericFaultV1::MantissaOverflow),
        "math-scale" => Some(NumericFaultV1::ScaleOverflow),
        "math-repeat" => Some(NumericFaultV1::RepeatingDecimal),
        "math-exact-scale" => Some(NumericFaultV1::ExactDivisionScaleOverflow),
        "math-bad-scale" => Some(NumericFaultV1::InvalidScale),
        "math-inexact" => Some(NumericFaultV1::InexactConversion),
        "math-negative-quantity" => Some(NumericFaultV1::NegativeQuantity),
        "math-underflow" => Some(NumericFaultV1::QuantityUnderflow),
        "math-rounding" => Some(NumericFaultV1::InvalidRoundingMode),
        "math-mode" => Some(NumericFaultV1::InvalidFailureMode),
        "math-reserved" => Some(NumericFaultV1::ReservedRegisterNonZero),
        "math-root" => Some(NumericFaultV1::NegativeSquareRoot),
        _ => None,
    };
    if let Some(detail) = expected {
        assert_eq!(fault.kind, IvmFaultKindV1::Numeric(detail));
    }
    let boundary = match mode().as_str() {
        "cycle" => Some((IvmFaultKindV1::ExceededMaxCycles, 56)),
        "abort" => Some((IvmFaultKindV1::AssertionFailed, 68)),
        "no-result" => Some((IvmFaultKindV1::AssertionFailed, 72)),
        "bad-result" => Some((IvmFaultKindV1::DecodeError, 80)),
        "math-address" => Some((
            IvmFaultKindV1::PointerAbi(PointerAbiFaultV1::InvalidAddress),
            100,
        )),
        "divide-word" => Some((IvmFaultKindV1::Numeric(NumericFaultV1::DivisionByZero), 64)),
        "items" => Some((IvmFaultKindV1::HostOutputItemsExceeded, 76)),
        "items-get" => Some((IvmFaultKindV1::HostOutputItemsExceeded, 76)),
        "multi-foreign-get" | "multi-malformed-open" => Some((IvmFaultKindV1::DecodeError, 4)),
        "multi-cycle" => Some((IvmFaultKindV1::ExceededMaxCycles, 56)),
        "argument" => Some((IvmFaultKindV1::DecodeError, 20)),
        "multi-contract-abort" => Some((IvmFaultKindV1::NoritoInvalid, 104)),
        _ => None,
    };
    if let Some((kind, pc_offset)) = boundary {
        assert_eq!(fault.kind, kind);
        assert_eq!(
            fault.site.position,
            IvmFaultPositionV1::Execute { pc_offset }
        );
    }
    Ok(match fault.kind {
        IvmFaultKindV1::OutOfGas => 180,
        IvmFaultKindV1::PermissionDenied => 182,
        IvmFaultKindV1::HostOutputItemsExceeded => 184,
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
        "items" | "items-get" | "batch-items" => {
            let decision = if item_limit().unwrap().get() == 1 {
                184
            } else {
                1
            };
            if mode() == "batch-items" {
                vec![(200_000, decision)]
            } else {
                vec![(200_000, decision), (200_000, decision)]
            }
        }
        "multi-slots" | "multi-delete" | "multi-large-open" | "multi-hints" => {
            vec![(200_000, 1), (200_000, 1)]
        }
        "argument" => vec![(200_000, 1), (200_000, 183)],
        "map-write" => vec![(200_000, 1), (10, 180)],
        "block-calls" | "block-rollback" => vec![(200_000, 1), (200_000, 1)],
        "multi-large-set" | "multi-fee-read" => vec![(200_000, 1)],
        "multi-hints-gas" => vec![(498, 180)],
        "multi-foreign-get" | "multi-cycle" | "multi-contract-abort" | "multi-malformed-open" => {
            vec![(200_000, 183)]
        }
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
        | "bad-limit" | "divide" | "pointer" | "cycle" | "abort" | "bad-result" | "no-result" => {
            vec![(200_000, 183)]
        }
        "gas" | "scan-gas" | "remove-gas" => env::args()
            .skip(5)
            .map(|s| Ok((s.parse()?, 180)))
            .collect::<Result<Vec<_>>>()?,
        other if other.starts_with("math-") || other == "divide-word" => vec![(200_000, 183)],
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
        let mut call = call.clone();
        if argument_guest() {
            let Executable::ContractCall(invocation) = &mut call else {
                unreachable!()
            };
            invocation.arguments = Some(argument(index == 0)?.try_into()?);
        }
        if mode() == "batch-items" {
            use iroha_data_model::transaction::ExecutableBatchItem;
            let Executable::ContractCall(invocation) = call else {
                unreachable!()
            };
            call = Executable::Batch(
                vec![
                    ExecutableBatchItem::ContractCall(invocation.clone()),
                    ExecutableBatchItem::ContractCall(invocation),
                ]
                .into(),
            );
        }
        let (limits, decisions) =
            if index == 0 && matches!(mode().as_str(), "block-calls" | "block-rollback") {
                // Distinct signed gas intents also distinguish the sources; the
                // middle transaction can stage one write before reaching its cap.
                let middle = if mode() == "block-rollback" { 320 } else { 498 };
                (vec![gas, middle, gas - 1], vec![1, 180, 1])
            } else {
                (vec![gas], vec![decision])
            };
        capture_executables(
            chain,
            keys,
            id,
            id,
            limits
                .into_iter()
                .map(|limit| (&keys[0], call.clone(), NonZeroU64::new(limit))),
            &decisions,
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
        let names = general_names();
        if !names.is_empty() {
            let values = view.smart_contract_state();
            for (slot, key) in names.iter().enumerate() {
                let path = ivm::mock_wsv::contract_state_path(address, &key.parse()?)?;
                let actual = values.get(&path);
                let expected = match mode().as_str() {
                    "multi-delete" if slot % 2 == 0 => None,
                    "multi-delete"
                    | "multi-large-open"
                    | "multi-foreign-get"
                    | "multi-malformed-open" => {
                        Some(if slot == 0 && mode() == "multi-large-open" {
                            large_record()?
                        } else if slot == 0 && mode() == "multi-foreign-get" {
                            record(&Ty::Bytes, true)?
                        } else if slot == 0 && mode() == "multi-malformed-open" {
                            vec![1]
                        } else {
                            record(&scalar()?, slot == 0)?
                        })
                    }
                    "multi-large-set" if slot == 0 => Some(large_record()?),
                    "multi-fee-read" => None,
                    "block-calls" | "block-rollback" | "batch-items" if decision == 1 => {
                        Some(record(&scalar()?, false)?)
                    }
                    _ if decision == 1 => Some(record(&scalar()?, index == 0)?),
                    _ => None,
                };
                assert_eq!(actual, expected.as_ref());
                if let Some(record) = actual {
                    let hash =
                        iroha_data_model::sumeragi_finality::world_state_value_hash_v1(&path)?;
                    fs::write(
                        dir.join(format!("closing-state-{}.bare", hex(hash.as_ref()))),
                        norito::codec::encode_adaptive(record),
                    )?;
                }
            }
        } else if map_write() {
            let physical = ivm::mock_wsv::contract_state_path(address, &map_key(true)?)?;
            let stored = view
                .smart_contract_state()
                .get(&physical)
                .ok_or("missing map row")?;
            assert_eq!(stored, &record(&scalar()?, true)?);
            let hash = iroha_data_model::sumeragi_finality::world_state_value_hash_v1(&physical)?;
            fs::write(
                dir.join(format!("closing-state-{}.bare", hex(hash.as_ref()))),
                norito::codec::encode_adaptive(stored),
            )?;
        } else if !map() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_arguments_are_distinct_canonical_bool_records() -> Result<()> {
        let approved = argument(true)?;
        let rejected = argument(false)?;
        assert_ne!(approved, rejected);
        assert_eq!(argument(true)?, approved);
        assert!(ivm::call::CallSchemaV1::from_entrypoint_arguments(&argument_schema()).is_some());
        Ok(())
    }

    #[test]
    fn numeric_probes_encode_every_24_bit_call_in_order() {
        for (ty, first, last) in [
            (Ty::Int, SYSCALL_INT_FROM_I64, SYSCALL_INT_MEAN),
            (
                Ty::Decimal,
                SYSCALL_DECIMAL_FROM_INT,
                SYSCALL_DECIMAL_MUL_DIV_ROUND,
            ),
        ] {
            let mut words = Vec::new();
            arithmetic(&mut words, &mut Vec::new(), &ty, "arithmetic").unwrap();
            let mut calls = Vec::new();
            for word in words {
                ivm_abi::instruction::wide::validate_word(word).unwrap();
                if let Some(number) = ivm_abi::instruction::wide::decoded_syscall_number(word) {
                    calls.push(number);
                }
            }
            assert_eq!(calls, (first..=last).collect::<Vec<_>>());
        }
    }
}
