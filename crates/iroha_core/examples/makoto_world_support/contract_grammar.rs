//! Offline grammar oracle for deployable contract images.
//!
//! `BIN OUT --grammar-images` enumerates images from a fixed grammar and writes
//! each one as `OUT/<id>.code`, the exact bytes RegisterSmartContractBytes
//! carries, with the inputs admission authenticates: `<id>.signing` (the
//! manifest signature payload), `<id>.signer`, `<id>.signature`, `<id>.hash`
//! (the code hash) and `<id>.entry`. `OUT/verdicts.tsv` records the deployment
//! verdict in Rust's order:
//! `ivm::verify_contract_artifact_with_declared_profile`, then the cycle
//! ceiling at the default `pipeline.ivm_max_cycles_upper_bound`. Its columns
//! are id, entry, verdict (`ok`, `verifier` or `cycles`), the exact error
//! text and the signed manifest's origin (`verified` or `twin`, see [`images`]). `OUT/images.tsv` gives each image's grammar coordinates and both
//! results independently. The order is fixed, so a rerun writes the same files.
//!
//! An image is one State block, wrapped by a control flow and declared with
//! one hint shape and one `max_cycles`. The block is an optional
//! CONTRACT_ABORT (short SCALL or extended SYSTEM form) before and after one
//! State call. Four full products are taken, and repeats are dropped:
//! 1. flow x call x abort x max_cycles, with covering hints;
//! 2. call x every hint shape, straight line;
//! 3. flow x every hint shape, for GET and SET;
//! 4. abort x call x completeness x {empty, covering, `*` read, `*` write}.
use super::*;
use ivm_abi::{
    baseline::instruction::wide::{
        memory::{LOAD64, STORE64},
        system::SCALL,
    },
    state_value::{
        StateValueAtomV1, StateValueKindV1, StateValueNodeV1, StateValueRecordV1,
        StateValueSchemaV1, state_value_schema_hash_v1,
    },
    syscalls as sys,
};
use std::collections::BTreeSet;

const FLOWS: [&str; 6] = [
    "straight",
    "skip-taken",
    "skip-untaken",
    "loop",
    "call",
    "entry-entry",
];
const OPS: [&str; 8] = ["none", "get", "has", "len", "count", "scan", "set", "del"];
const ABORTS: [&str; 5] = [
    "none",
    "scall-before",
    "system-before",
    "scall-after",
    "system-after",
];
const COMPLETE: [&str; 4] = ["true", "false", "false-reason", "absent"];
const KEYS: [&str; 6] = ["empty", "wild", "own", "other", "decoy", "dup"];
const CYCLES: [u64; 2] = [1_000_000, 1_000_001];
/// `pipeline.ivm_max_cycles_upper_bound` default (iroha_config defaults).
const UPPER_BOUND: u64 = 1_000_000;
const OWN: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
struct Image {
    flow: usize,
    op: usize,
    abort: usize,
    complete: usize,
    read: usize,
    write: usize,
    cycles: usize,
    /// Verifier probes (MAKOTO_GRAMMAR_WIDE): a second State call after the
    /// first (OPS index, 0 for none), the abort between them (0 none, 1 SCALL,
    /// 2 SYSTEM), and the State call encoding (0 SYSTEM, 1 SCALL, 2 SCALL
    /// with nonzero bits 8..23, also on the aborts).
    second: usize,
    between: usize,
    form: usize,
}

/// Hints that name exactly the State the call touches, in its access class.
fn covering(op: usize) -> (usize, usize) {
    match OPS[op] {
        "none" => (0, 0),
        "set" | "del" => (0, OWN),
        _ => (OWN, 0),
    }
}

fn enumerate() -> Vec<Image> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut push = |image: Image| {
        if seen.insert(image) {
            out.push(image);
        }
    };
    for flow in 0..FLOWS.len() {
        for op in 0..OPS.len() {
            for abort in 0..ABORTS.len() {
                for cycles in 0..CYCLES.len() {
                    let (read, write) = covering(op);
                    push(Image {
                        flow,
                        op,
                        abort,
                        complete: 0,
                        read,
                        write,
                        cycles,
                        ..Default::default()
                    });
                }
            }
        }
    }
    let shapes = || {
        (0..COMPLETE.len()).flat_map(|complete| {
            (0..KEYS.len())
                .flat_map(move |read| (0..KEYS.len()).map(move |write| (complete, read, write)))
        })
    };
    for op in 0..OPS.len() {
        for (complete, read, write) in shapes() {
            push(Image {
                flow: 0,
                op,
                abort: 0,
                complete,
                read,
                write,
                cycles: 0,
                ..Default::default()
            });
        }
    }
    for flow in 0..FLOWS.len() {
        for op in [1, 6] {
            for (complete, read, write) in shapes() {
                push(Image {
                    flow,
                    op,
                    abort: 0,
                    complete,
                    read,
                    write,
                    cycles: 0,
                    ..Default::default()
                });
            }
        }
    }
    for abort in 0..ABORTS.len() {
        for op in 0..OPS.len() {
            for complete in 0..COMPLETE.len() {
                for (read, write) in [(0, 0), covering(op), (1, 0), (0, 1)] {
                    push(Image {
                        flow: 0,
                        op,
                        abort,
                        complete,
                        read,
                        write,
                        cycles: 0,
                        ..Default::default()
                    });
                }
            }
        }
    }
    if env::var("MAKOTO_GRAMMAR_WIDE").is_ok() {
        // Two State calls, optionally separated by an abort, under hints that
        // name neither, either or both states.
        for op in 1..OPS.len() {
            for second in 1..OPS.len() {
                for between in 0..3 {
                    for read in [0, 1, 2, 3, 6] {
                        for write in [0, 1, 2, 3, 6] {
                            push(Image {
                                op,
                                second,
                                between,
                                read,
                                write,
                                ..Default::default()
                            });
                        }
                    }
                }
            }
        }
        // GET, SET and DEL in the short SCALL form, plain or with nonzero
        // bits 8..23 (also on the aborts).
        for op in [1, 6, 7] {
            for form in [1, 2] {
                for abort in 0..ABORTS.len() {
                    for (read, write) in [(0, 0), covering(op), (1, 0), (0, 1)] {
                        push(Image {
                            op,
                            abort,
                            read,
                            write,
                            form,
                            ..Default::default()
                        });
                    }
                }
            }
        }
    }
    out
}

/// The code and manifest entrypoints of enumerated image `index`.
pub(crate) fn shape_of(index: usize) -> Result<(Vec<u8>, Vec<EntrypointDescriptor>)> {
    let image = *enumerate().get(index).ok_or("no such grammar image")?;
    image_bytes(&image, &literals()?)
}

/// Map calls touch `book`; every other call touches `slot`.
fn touched(op: usize) -> (&'static str, &'static str) {
    if matches!(OPS[op], "count" | "scan") {
        ("book", "slot")
    } else {
        ("slot", "book")
    }
}

fn keys(choice: usize, op: usize) -> Vec<String> {
    let (own, other) = touched(op);
    match KEYS.get(choice).copied().unwrap_or("") {
        "empty" => vec![],
        "wild" => vec!["*".into()],
        "own" => vec![format!("state:{own}")],
        "other" => vec![format!("state:{other}")],
        "decoy" => vec!["state:decoy".into()],
        "dup" => vec![format!("state:{own}"); 2],
        _ if choice == 6 => vec!["state:slot".into(), "state:book".into()],
        _ => unreachable!(),
    }
}

/// The optional aborts around one State call. Literal 0 is the `slot` path,
/// 1 the `book` path and 2 a Bool record.
fn block(image: &Image) -> Vec<u32> {
    let junk = if image.form == 2 { 0x0012_3400 } else { 0 };
    let abort = |form: &str| match form {
        "scall" => enc::encode_sys(SCALL, sys::SYSCALL_CONTRACT_ABORT as u8) | junk,
        _ => enc::encode_syscallx(sys::SYSCALL_CONTRACT_ABORT),
    };
    let mut words = Vec::new();
    if let Some(form) = ABORTS[image.abort].strip_suffix("-before") {
        words.push(abort(form));
    }
    let call = |number: u32| {
        if image.form != 0 && number < 256 {
            enc::encode_sys(SCALL, number as u8) | junk
        } else {
            enc::encode_syscallx(number)
        }
    };
    let state = |op: usize, words: &mut Vec<u32>| match OPS[op] {
        "none" => {}
        "count" | "scan" => {
            words.push(enc::encode_literal(LDLIT, 10, 1));
            words.push(call(if OPS[op] == "count" {
                sys::SYSCALL_STATE_COUNT
            } else {
                sys::SYSCALL_STATE_SCAN
            }));
        }
        "set" => words.extend([
            enc::encode_literal(LDLIT, 10, 0),
            enc::encode_literal(LDLIT, 11, 2),
            call(sys::SYSCALL_STATE_SET),
        ]),
        op => words.extend([
            enc::encode_literal(LDLIT, 10, 0),
            call(match op {
                "get" => sys::SYSCALL_STATE_GET,
                "has" => sys::SYSCALL_STATE_HAS,
                "len" => sys::SYSCALL_STATE_LEN,
                _ => sys::SYSCALL_STATE_DEL,
            }),
        ]),
    };
    state(image.op, &mut words);
    if image.second != 0 {
        match image.between {
            1 => words.push(abort("scall")),
            2 => words.push(abort("system")),
            _ => {}
        }
        state(image.second, &mut words);
    }
    if let Some(form) = ABORTS[image.abort].strip_suffix("-after") {
        words.push(abort(form));
    }
    words
}

/// Code words, entrypoint pcs and callables for the image's control flow.
fn program(image: &Image) -> (Vec<u32>, Vec<(&'static str, u64)>, Vec<EmbeddedCallableV1>) {
    let body = block(image);
    let skip = body.len() as i8 + 1;
    let mut words = Vec::new();
    let mut entries = vec![("run", 0)];
    let mut callables = vec![callable(0)];
    match FLOWS[image.flow] {
        "straight" => words.extend(&body),
        "skip-taken" | "skip-untaken" => {
            let op = if FLOWS[image.flow] == "skip-taken" {
                control::BEQ
            } else {
                control::BNE
            };
            words.push(enc::encode_branch(op, 0, 0, skip));
            words.extend(&body);
        }
        // Runs the block twice: r5 counts down from 2.
        "loop" => {
            words.push(addi(5, 0, 2));
            words.extend(&body);
            words.extend([
                addi(5, 5, -1),
                enc::encode_branch(control::BNE, 5, 0, -skip),
            ]);
        }
        // V1 table call: a 32-byte caller frame holds the return address, the
        // caller's result base and the helper's one-word result table.
        "call" => {
            words = vec![
                addi(31, 31, -32),
                enc::encode_store(STORE64, 31, 1, 0),
                enc::encode_store(STORE64, 31, 12, 8),
                addi(10, 0, 0),
                addi(11, 0, 0),
                addi(12, 31, 16),
                addi(13, 0, 1),
                call(8),
                enc::encode_load(LOAD64, 12, 31, 8),
                enc::encode_store(STORE64, 12, 0, 0),
                addi(10, 12, 0),
                addi(11, 0, 1),
                enc::encode_load(LOAD64, 1, 31, 0),
                addi(31, 31, 32),
                RETURN,
            ];
            callables[0].frame_bytes = 32;
            callables.push(callable(60));
            words.extend(&body);
        }
        // run calls the entrypoint `other` at pc 28, which holds the block.
        "entry-entry" => {
            words = vec![addi(9, 1, 0), call(6), addi(1, 9, 0)];
            words.extend(UNIT_RETURN);
            entries.push(("other", 28));
            callables.push(callable(28));
            words.extend(&body);
        }
        _ => unreachable!(),
    }
    words.extend(UNIT_RETURN);
    (words, entries, callables)
}

fn literals() -> Result<Vec<Vec<u8>>> {
    use ivm::pointer_abi::{PointerType, encode_tlv};
    let path = |name: &str| -> Result<Vec<u8>> {
        let path: iroha_model_base::state_path::StatePath = name.parse()?;
        Ok(encode_tlv(
            PointerType::NoritoBytes,
            &ivm_abi::codec::encode_canonical_norito(&path)?,
        )?)
    };
    let schema = norito::encode_canonical(&StateValueSchemaV1 {
        nodes: vec![StateValueNodeV1::Leaf(StateValueKindV1::Bool)],
    })?;
    let record = norito::encode_canonical(&StateValueRecordV1 {
        schema_hash: state_value_schema_hash_v1(&schema),
        atoms: vec![StateValueAtomV1::Bool(true)],
    })?;
    Ok(vec![
        path("slot")?,
        path("book")?,
        encode_tlv(PointerType::NoritoBytes, &record)?,
    ])
}

/// The image bytes and the manifest entrypoints its CNTR declares.
fn image_bytes(
    image: &Image,
    literals: &[Vec<u8>],
) -> Result<(Vec<u8>, Vec<EntrypointDescriptor>)> {
    let (words, entries, callables) = program(image);
    let complete = match COMPLETE[image.complete] {
        "true" => Some(true),
        "false" | "false-reason" => Some(false),
        _ => None,
    };
    let skipped = if COMPLETE[image.complete] == "false-reason" {
        vec!["grammar probe".to_owned()]
    } else {
        vec![]
    };
    let entries = entries
        .into_iter()
        .map(|(name, pc)| {
            let mut entry = entrypoint(name, pc);
            entry.read_keys = keys(image.read, image.op);
            entry.write_keys = keys(image.write, image.op);
            entry.access_hints_complete = complete;
            entry.access_hints_skipped = skipped.clone();
            entry
        })
        .collect();
    let mut descriptor = interface(entries, callables);
    descriptor.seiyaku_name = "GrammarProbe".into();
    descriptor.compiler_fingerprint = "grammar-oracle".into();
    descriptor.states = vec![
        ivm::EmbeddedStateDescriptor {
            name: "slot".into(),
            ty: ivm::EmbeddedStateType::Bool,
        },
        ivm::EmbeddedStateDescriptor {
            name: "book".into(),
            ty: ivm::EmbeddedStateType::StateMap {
                key: Box::new(ivm::EmbeddedStateType::Bool),
                value: Box::new(ivm::EmbeddedStateType::Bool),
            },
        },
    ];
    let metadata = ivm::ProgramMetadata {
        max_cycles: CYCLES[image.cycles],
        ..Default::default()
    };
    let mut code = metadata.encode_for_profile(ivm::IvmProfileId::BASELINE_ABI_V1, 0);
    let header = code.len();
    code.extend(descriptor.encode_section());
    let length: usize = literals.iter().map(Vec::len).sum();
    let pad = (4 - (code.len() - header + length) % 4) % 4;
    code.extend(b"LTLB");
    for n in [literals.len(), pad, length] {
        code.extend((n as u32).to_le_bytes());
    }
    let mut offset = 16 + 8 * literals.len() as u64;
    for literal in literals {
        code.extend(offset.to_le_bytes());
        offset += literal.len() as u64;
    }
    for literal in literals {
        code.extend(literal);
    }
    code.resize(code.len() + pad, 0);
    for word in words {
        code.extend(word.to_le_bytes());
    }
    Ok((code, manifest_entrypoints(&descriptor)))
}

fn clean(text: impl std::fmt::Display) -> String {
    text.to_string().replace(['\t', '\n'], " ")
}

/// Write every grammar image, its signed admission inputs and its offline Rust
/// verdicts to `output`. `key` signs each manifest, as the deployment captures do.
///
/// A verified image signs the manifest the verifier derives. The verifier's
/// derivation is private, so a refused image signs the hint path's twin: the
/// base image's verified manifest with the refused image's code hash and the
/// entrypoints its own CNTR declares. Every grammar image shares the other
/// CNTR fields with the base, and callables are not part of the manifest.
pub(crate) fn images(output: &Path, key: &KeyPair) -> Result<()> {
    let bound = NonZeroU64::new(UPPER_BOUND).ok_or("zero cycle bound")?;
    let literals = literals()?;
    let base = Image::default();
    let twin =
        ivm::verify_contract_artifact_with_declared_profile(&image_bytes(&base, &literals)?.0)
            .map_err(|e| format!("base grammar image: {e}"))?
            .manifest;
    let mut verdicts = String::from("id\tentry\tverdict\ttext\tmanifest\n");
    let mut coordinates = String::from(
        "id\tflow\top\tabort\tcomplete\tread\twrite\tmax_cycles\tverifier\tcycles\tsecond\tbetween\tform\n",
    );
    for (index, image) in enumerate().iter().enumerate() {
        let id = format!("{index:05}");
        let (code, entrypoints) = image_bytes(image, &literals)?;
        let checked = ivm::verify_contract_artifact_with_declared_profile(&code);
        let (manifest, origin) = match &checked {
            Ok(verified) => (verified.manifest.clone(), "verified"),
            Err(_) => {
                let mut manifest = twin.clone();
                manifest.code_hash = Some(ivm::contract_code_hash(&code));
                manifest.entrypoints = Some(entrypoints);
                (manifest, "twin")
            }
        };
        let cycles = match &checked {
            Ok(verified) => Ok(verified.metadata.clone()),
            Err(_) => ivm_abi::metadata::ProgramMetadata::parse_for_profile(
                &code,
                ivm::IvmProfileId::BASELINE_ABI_V1,
            )
            .map(|parsed| parsed.metadata)
            .map_err(|error| format!("header: {}", clean(error))),
        }
        .and_then(|metadata| {
            ivm_abi::baseline::validate_cycle_ceiling(&metadata, bound)
                .map(drop)
                .map_err(clean)
        });
        let verifier = checked.map(drop).map_err(clean);
        let budget = iroha_allocation::AllocationBudget::new(10_485_760);
        let _reserve = budget.try_reserve_bytes(8_388_608)?;
        let ctx = norito::core::DecodeBudgetContext::try_new_owned(
            norito::DecodeLimits::new(16_384, 1_048_576, 16_384, 8_388_608, 256),
            &budget,
        )?;
        let manifest = manifest.try_signed(&ctx, 1_048_576, key)?;
        let provenance = manifest
            .provenance
            .as_ref()
            .ok_or("missing manifest provenance")?;
        for (suffix, bytes) in [
            ("code", code.clone()),
            (
                "signing",
                manifest.signature_payload_bytes(&ctx, 1_048_576)?,
            ),
            ("signer", provenance.signer.to_bytes().1.to_vec()),
            ("signature", provenance.signature.payload().to_vec()),
            ("hash", ivm::contract_code_hash(&code).as_ref().to_vec()),
            ("entry", b"run".to_vec()),
        ] {
            fs::write(output.join(format!("{id}.{suffix}")), bytes)?;
        }
        let (verdict, text) = match (&verifier, &cycles) {
            (Err(text), _) => ("verifier", text.as_str()),
            (Ok(()), Err(text)) => ("cycles", text.as_str()),
            (Ok(()), Ok(())) => ("ok", ""),
        };
        verdicts.push_str(&format!("{id}\trun\t{verdict}\t{text}\t{origin}\n"));
        let result = |r: &std::result::Result<(), String>| match r {
            Ok(()) => "ok".to_owned(),
            Err(text) => text.clone(),
        };
        coordinates.push_str(&format!(
            "{id}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            FLOWS[image.flow],
            OPS[image.op],
            ABORTS[image.abort],
            COMPLETE[image.complete],
            KEYS.get(image.read).copied().unwrap_or("both"),
            KEYS.get(image.write).copied().unwrap_or("both"),
            CYCLES[image.cycles],
            result(&verifier),
            result(&cycles),
            OPS[image.second],
            image.between,
            image.form,
        ));
    }
    fs::write(output.join("verdicts.tsv"), verdicts)?;
    fs::write(output.join("images.tsv"), coordinates)?;
    Ok(())
}
