//! Replay a retained Core effect frame against the public funded preparer.
//! Usage: FastpqTapeOracle FRAME DIGEST_FILE INPUT_FILE [--decimal|--retire].
//! The default path uses the original source leaf. The optional cases are
//! local fixtures with separate entry identities and freshly computed leaves.
//! Input rows preserve chronological effects and original decimal scales.
//! Standard output lists the prepared rows in physical order, one per line.

use std::{env, fmt::Write as _, fs, io::Read as _, path::Path};

use fastpq_prover::gadgets::public_transfer_statement::{
    TransferSmtBuildLimits,
    execution_effect::{
        ExecutionEffectExpectations, ExecutionEffectLimits, PreparedExecutionEffects,
        materialization_allocation_bytes, materialize_source_execution_effect_statement,
        preparation_allocation_bytes, prepare_source_execution_effect_view,
    },
};
use iroha_allocation::AllocationBudget;
use iroha_crypto::Hash;
use iroha_data_model::{
    asset::AssetBalanceScope,
    fastpq::{
        FastpqExecutionEffectKindV1 as Kind, FastpqExecutionEffectV1 as Effect,
        FastpqExecutionEffectsV1 as Tape, FastpqExecutionQuantityKeyV1 as Key,
        FastpqExecutionSupplyChangeV1 as Supply, FastpqExecutionTransferV1 as Transfer,
        FastpqOrdinarySourceStatementLeafV1 as Leaf, FastpqPublicInputs, FastpqQuantityUnits,
        execution_effects_digest_v1, execution_quantity_key_v1,
    },
    prelude::Quantity,
};
use iroha_model_base::topology::DataSpaceId;

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(s, "{b:02x}").unwrap();
    }
    s
}

fn bounded(path: &Path, limit: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .unwrap()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .unwrap();
    assert!(bytes.len() as u64 <= limit, "file exceeds bound");
    bytes
}

pub(crate) fn captured(frame: &Path, digest: &Path) -> (Tape, Leaf) {
    let bytes = bounded(frame, 1_048_576);
    let hash = bounded(digest, 65);
    assert_eq!(
        hex(Hash::new(&bytes).as_ref()).as_bytes(),
        hash.strip_suffix(b"\n").unwrap_or(&hash)
    );
    let (tape, inputs, leaf): (Tape, FastpqPublicInputs, Leaf) =
        norito::decode_canonical_with_limits(
            &bytes,
            norito::DecodeLimits::new(4096, 1_048_576, 16384, 4_194_304, 64),
        )
        .unwrap();
    assert_eq!(
        norito::encode_canonical(&(tape.clone(), inputs, leaf)).unwrap(),
        bytes
    );
    assert_eq!(tape.context.source.height, 2);
    assert_eq!(tape.effects.len(), 4);
    assert_eq!(inputs.slot, 5_000_000);
    assert_eq!((inputs.old_root, inputs.new_root), ([0; 32], [0; 32]));
    assert_eq!(leaf.source, tape.context.source);
    assert_eq!(leaf.entry_hash, tape.context.entry.entry_hash);
    assert_eq!(leaf.effect_count, 4);
    assert_eq!(leaf.slot, inputs.slot);
    assert_eq!(leaf.perm_root, inputs.perm_root);
    assert_eq!(leaf.tx_set_hash, inputs.tx_set_hash);
    assert_eq!(
        leaf.effects_digest,
        <[u8; 32]>::from(execution_effects_digest_v1(&tape).unwrap())
    );
    // The signer in this particular Core fixture is the first sender.
    let Kind::Transfer(first) = &tape.effects[0].kind else {
        panic!("expected the original transfer")
    };
    let actor = &first.source.account;
    let authority = iroha_data_model::block::proofs::fastpq_authority_digest_v1(actor);
    let preimage = [
        b"iroha:fastpq:v1:authority|".as_slice(),
        &50_u64.to_le_bytes(),
        actor.id_bytes().as_bytes(),
    ]
    .concat();
    assert_eq!(authority, Hash::new(&preimage));
    assert!(tape.effects.iter().all(|e| e.authority_digest == authority));
    assert!(matches!(&tape.effects[1].kind, Kind::Mint(_)));
    assert!(matches!(&tape.effects[2].kind, Kind::Burn(_)));
    assert!(matches!(&tape.effects[3].kind, Kind::Transfer(_)));
    (tape, leaf)
}

fn prepare(tape: &Tape, leaf: &Leaf) -> PreparedExecutionEffects {
    let limits = ExecutionEffectLimits::default();
    let trees = TransferSmtBuildLimits::for_update_limit(2 * tape.effects.len()).unwrap();
    let demand = materialization_allocation_bytes(tape, limits, trees).unwrap();
    let pool = AllocationBudget::new(demand);
    let mut credit = pool.try_reserve_bytes(demand).unwrap();
    let built = materialize_source_execution_effect_statement(
        tape,
        leaf,
        limits,
        trees,
        &pool,
        &mut credit,
    )
    .unwrap();
    assert!(std::ptr::eq(built.effects(), tape));
    let statement = built.statement();
    let expected = ExecutionEffectExpectations {
        effects_digest: Hash::from_marked_bytes(leaf.effects_digest).unwrap(),
        statement_digest: statement.digest(limits.max_public_bytes).unwrap(),
        public_inputs: statement.public_inputs(),
    };
    let demand = preparation_allocation_bytes(tape, limits).unwrap();
    let budget = AllocationBudget::new(demand);
    let mut reservation = budget.try_reserve_bytes(demand).unwrap();
    prepare_source_execution_effect_view(
        &statement,
        leaf,
        expected,
        limits,
        &budget,
        &mut reservation,
    )
    .unwrap()
}

/// Preserve both original ports before any key sort or quantity normalization.
fn fields(kind: &Kind) -> (&'static str, [Key; 2], Option<[&Quantity; 5]>) {
    match kind {
        Kind::Transfer(t) => (
            "transfer",
            [
                Key::Balance(t.source.clone()),
                Key::Balance(t.destination.clone()),
            ],
            Some([
                &t.amount,
                &t.source_before,
                &t.source_after,
                &t.destination_before,
                &t.destination_after,
            ]),
        ),
        Kind::Mint(t) | Kind::Burn(t) => (
            if matches!(kind, Kind::Mint(_)) {
                "mint"
            } else {
                "burn"
            },
            [
                Key::Balance(t.balance.clone()),
                Key::Supply(t.balance.asset.clone()),
            ],
            Some([
                &t.amount,
                &t.balance_before,
                &t.balance_after,
                &t.supply_before,
                &t.supply_after,
            ]),
        ),
        Kind::Retire(a) => (
            "retire",
            [Key::Supply(a.clone()), Key::Lifecycle(a.clone())],
            None,
        ),
    }
}

pub(crate) fn input(tape: &Tape) -> String {
    let mut s = String::new();
    for e in &tape.effects {
        let (op, ports, values) = fields(&e.kind);
        write!(
            s,
            "{}\t{op}\t{}\t{}",
            e.ordinal,
            hex(e.authority_digest.as_ref()),
            hex(e.authorization_context.as_ref())
        )
        .unwrap();
        for port in &ports {
            let (asset, account, scope) = match port {
                Key::Balance(b) => (
                    &b.asset,
                    hex(b.account.id_bytes().as_bytes()),
                    match b.scope {
                        AssetBalanceScope::Global => "-".to_owned(),
                        AssetBalanceScope::Dataspace(id) => id.as_u64().to_string(),
                    },
                ),
                Key::Supply(a) => (a, "-".to_owned(), "supply".to_owned()),
                Key::Lifecycle(a) => (a, "-".to_owned(), "lifecycle".to_owned()),
            };
            write!(
                s,
                "\t{}\t{account}\t{}\t{scope}",
                hex(asset.incarnation.as_bytes()),
                hex(&asset.definition.aid_bytes())
            )
            .unwrap();
        }
        if let Some(values) = values {
            for q in values {
                write!(s, "\t{}\t{}", q.mantissa(), q.scale()).unwrap();
            }
        } else {
            s.push_str(&"\t-".repeat(10));
        }
        s.push('\n');
    }
    s
}

/// Restore common-scale trailing zeros after the canonical ledger round trip.
fn units(value: FastpqQuantityUnits) -> String {
    let q = value.to_quantity().unwrap();
    assert_eq!(
        FastpqQuantityUnits::from_quantity(&q, value.scale()),
        Some(value)
    );
    let mut digits = q.mantissa().to_string();
    if !q.is_zero() {
        digits.push_str(&"0".repeat((value.scale() - q.scale()) as usize));
    }
    digits
}

fn output(tape: &Tape, prepared: &PreparedExecutionEffects) -> String {
    let mut s = String::new();
    let mut seen = vec![[false; 2]; tape.effects.len()];
    assert_eq!(prepared.rows().len(), 2 * tape.effects.len());
    assert!(prepared.keys().windows(2).all(|p| p[0].key < p[1].key));
    for (position, row) in prepared.rows().iter().enumerate() {
        let ordinal = row.effect_ordinal as usize;
        let leg = row.leg;
        assert!(!std::mem::replace(&mut seen[ordinal][leg], true));
        let effect = &tape.effects[ordinal];
        assert_eq!(effect.ordinal, row.effect_ordinal);
        let key = &prepared.keys()[row.key_index];
        assert_eq!(
            key.key,
            execution_quantity_key_v1(&fields(&effect.kind).1[leg]).unwrap()
        );
        assert_eq!(key.path, row.update.path);
        assert_eq!(row.scale, row.before.scale());
        assert_eq!(row.scale, row.after.scale());
        let base = u32::from_le_bytes(key.key_hash[..4].try_into().unwrap());
        let old = row.update.old_leaf.map(u32::to_le_bytes);
        let new = row.update.new_leaf.map(u32::to_le_bytes);
        writeln!(
            s,
            "{ordinal}\t{leg}\t{position}\t{}\t{}\t{base}\t{}\t{}\t{}\t{}\t{}\t{}",
            row.key_index,
            hex(&key.key),
            key.path,
            row.scale,
            units(row.before),
            units(row.after),
            hex(old.as_flattened()),
            hex(new.as_flattened())
        )
        .unwrap();
    }
    assert!(seen.iter().all(|pair| *pair == [true; 2]));
    s
}

/// A separate fixture can reuse a captured asset and accounts, but its
/// effects and authorization fields have their own test-only identities.
pub(crate) fn synthetic(original: &Tape, leaf: Leaf, mode: &str) -> (Tape, Leaf) {
    let Kind::Transfer(first) = &original.effects[0].kind else {
        unreachable!("captured tape starts with a transfer")
    };
    let mut source = first.source.clone();
    let mut destination = first.destination.clone();
    let q = |s: &str| s.parse::<Quantity>().unwrap();
    let kinds = match mode {
        "--decimal" => {
            let scope = AssetBalanceScope::Dataspace(DataSpaceId::new(7));
            source.scope = scope;
            destination.scope = scope;
            let tiny = q("0.0000000000000000000000000001");
            vec![
                Kind::Transfer(Transfer {
                    source: source.clone(),
                    destination: destination.clone(),
                    amount: q("1.25"),
                    source_before: q("10.5"),
                    source_after: q("9.25"),
                    destination_before: Quantity::zero(),
                    destination_after: q("1.25"),
                }),
                Kind::Mint(Supply {
                    balance: source.clone(),
                    amount: q("0.5"),
                    balance_before: q("9.25"),
                    balance_after: q("9.75"),
                    supply_before: q("10.5"),
                    supply_after: q("11"),
                }),
                Kind::Burn(Supply {
                    balance: source.clone(),
                    amount: q("0.25"),
                    balance_before: q("9.75"),
                    balance_after: q("9.5"),
                    supply_before: q("11"),
                    supply_after: q("10.75"),
                }),
                Kind::Transfer(Transfer {
                    source,
                    destination,
                    source_before: q("9.5"),
                    source_after: q("9.5").try_sub(&tiny).unwrap(),
                    destination_before: q("1.25"),
                    destination_after: q("1.25").try_add(&tiny).unwrap(),
                    amount: tiny,
                }),
            ]
        }
        "--retire" => vec![
            Kind::Burn(Supply {
                balance: source.clone(),
                amount: q("0.125"),
                balance_before: q("0.125"),
                balance_after: Quantity::zero(),
                supply_before: q("0.125"),
                supply_after: Quantity::zero(),
            }),
            Kind::Retire(source.asset),
        ],
        _ => panic!("unknown fixture mode {mode}"),
    };
    let entry_hash = Hash::new_from_chunks(&[b"synthetic tape fixture", mode.as_bytes()]);
    let mut context = original.context;
    context.entry.entry_hash = entry_hash;
    let effects = kinds
        .into_iter()
        .enumerate()
        .map(|(i, kind)| {
            let ordinal = u32::try_from(i).unwrap();
            Effect {
                ordinal,
                kind,
                authority_digest: Hash::new(b"synthetic fixture authority"),
                authorization_context: Hash::new_from_chunks(&[
                    entry_hash.as_ref(),
                    &ordinal.to_le_bytes(),
                ]),
            }
        })
        .collect();
    let tape = Tape { context, effects };
    let synthetic_leaf = Leaf {
        entry_hash,
        effect_count: u32::try_from(tape.effects.len()).unwrap(),
        effects_digest: execution_effects_digest_v1(&tape).unwrap().into(),
        perm_root: Hash::new(b"synthetic permissions").into(),
        tx_set_hash: Hash::new(b"synthetic transaction set").into(),
        ..leaf
    };
    (tape, synthetic_leaf)
}

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    assert!(
        matches!(args.len(), 3 | 4),
        "expected FRAME DIGEST_FILE INPUT_FILE [--decimal|--retire]"
    );
    let (tape, leaf) = captured(Path::new(&args[0]), Path::new(&args[1]));
    let original = prepare(&tape, &leaf);
    assert_eq!(original.rows().len(), 8);
    assert_eq!(original.keys().len(), 3);
    let (tape, prepared) = if let Some(mode) = args.get(3) {
        let (fixture, source) = synthetic(&tape, leaf, mode.to_str().unwrap());
        let prepared = prepare(&fixture, &source);
        (fixture, prepared)
    } else {
        (tape, original)
    };
    let rows = output(&tape, &prepared);
    fs::write(&args[2], input(&tape)).unwrap();
    print!("{rows}");
}
