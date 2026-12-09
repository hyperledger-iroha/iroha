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
//!
//! Verifier families follow those 3,518 images with the next ids. Each is a
//! single `run` entry and callable at pc 0 with frame 0, a Unit result, no
//! arguments and complete hints, crossed with {empty, covering, `*` write}
//! (`ledger-dynamic` uses {empty, `*` read, `*` write}; `two-state` adds
//! read-only). `invalid-opcode`, `jal-rd0-over-state`, `abort-tail`, `jmp` and
//! `branch-skip` also take max_cycles 1,000,001. Opcodes, syscall numbers and
//! POSEIDON6 words come from the tables `--verifier-tables` writes. The
//! `family` and `variant` columns of `images.tsv` name them; state-block images
//! have family `state-block`.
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
#[path = "contract_verifier_tables.rs"]
mod tables;
pub(crate) use tables::tables as verifier_tables;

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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Image {
    flow: usize,
    op: usize,
    abort: usize,
    complete: usize,
    read: usize,
    write: usize,
    cycles: usize,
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
                    });
                }
            }
        }
    }
    out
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
    match KEYS[choice] {
        "empty" => vec![],
        "wild" => vec!["*".into()],
        "own" => vec![format!("state:{own}")],
        "other" => vec![format!("state:{other}")],
        "decoy" => vec!["state:decoy".into()],
        "dup" => vec![format!("state:{own}"); 2],
        _ => unreachable!(),
    }
}

/// The optional aborts around one State call. Literal 0 is the `slot` path,
/// 1 the `book` path and 2 a Bool record.
fn block(image: &Image) -> Vec<u32> {
    let abort = |form: &str| match form {
        "scall" => enc::encode_sys(SCALL, sys::SYSCALL_CONTRACT_ABORT as u8),
        _ => enc::encode_syscallx(sys::SYSCALL_CONTRACT_ABORT),
    };
    let mut words = Vec::new();
    if let Some(form) = ABORTS[image.abort].strip_suffix("-before") {
        words.push(abort(form));
    }
    let call = |number| enc::encode_syscallx(number);
    match OPS[image.op] {
        "none" => {}
        "count" | "scan" => {
            words.push(enc::encode_literal(LDLIT, 10, 1));
            words.push(call(if OPS[image.op] == "count" {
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
    let hints = Hints {
        read: keys(image.read, image.op),
        write: keys(image.write, image.op),
        complete,
        skipped,
    };
    assemble(
        &words,
        entries,
        callables,
        &hints,
        CYCLES[image.cycles],
        literals,
    )
}

/// Access hints every entrypoint of one image declares.
struct Hints {
    read: Vec<String>,
    write: Vec<String>,
    complete: Option<bool>,
    skipped: Vec<String>,
}

/// Header, CNTR, literal table and code of one image.
fn assemble(
    words: &[u32],
    entries: Vec<(&'static str, u64)>,
    callables: Vec<EmbeddedCallableV1>,
    hints: &Hints,
    max_cycles: u64,
    literals: &[Vec<u8>],
) -> Result<(Vec<u8>, Vec<EntrypointDescriptor>)> {
    let entries = entries
        .into_iter()
        .map(|(name, pc)| {
            let mut entry = entrypoint(name, pc);
            entry.read_keys = hints.read.clone();
            entry.write_keys = hints.write.clone();
            entry.access_hints_complete = hints.complete;
            entry.access_hints_skipped = hints.skipped.clone();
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
        max_cycles,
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

/// One verifier-family image: a single `run` entry and callable at pc 0 with
/// frame 0, a Unit result, no arguments and complete hints.
struct Probe {
    family: &'static str,
    variant: String,
    /// State calls the words make, as `get`, `set`, `get+set` or `none`.
    ops: &'static str,
    read: (&'static str, Vec<String>),
    write: (&'static str, Vec<String>),
    max_cycles: u64,
    words: Vec<u32>,
}

fn get() -> Vec<u32> {
    vec![
        enc::encode_literal(LDLIT, 10, 0),
        enc::encode_syscallx(sys::SYSCALL_STATE_GET),
    ]
}
fn set() -> Vec<u32> {
    vec![
        enc::encode_literal(LDLIT, 10, 0),
        enc::encode_literal(LDLIT, 11, 2),
        enc::encode_syscallx(sys::SYSCALL_STATE_SET),
    ]
}
fn cat(parts: &[&[u32]]) -> Vec<u32> {
    parts.concat()
}
fn slot() -> Vec<String> {
    vec!["state:slot".into()]
}
fn wild() -> Vec<String> {
    vec!["*".into()]
}
/// The six-word baseline nominal-abort suffix `shared_nominal_abort_tail_pcs` proves.
fn abort_tail() -> [u32; 6] {
    use ivm_abi::baseline::instruction::wide::arithmetic::ADDI;
    [
        enc::encode_sys(SCALL, sys::SYSCALL_INPUT_PUBLISH_TLV as u8),
        enc::encode_rr(ADDI, 12, 0, 0),
        enc::encode_rr(ADDI, 13, 0, 0),
        enc::encode_rr(ADDI, 14, 0, 0),
        enc::encode_rr(ADDI, 15, 0, 0),
        enc::encode_sys(SCALL, sys::SYSCALL_CONTRACT_ABORT as u8),
    ]
}

type Shape = (&'static str, Vec<String>, &'static str, Vec<String>);

/// {empty, covering, `*` write}; covering repeats empty for a call-free image and is dropped.
fn shapes(ops: &str) -> Vec<Shape> {
    let reads = ops.contains("get");
    let writes = ops.contains("set");
    let mut out = vec![("empty", vec![], "empty", vec![])];
    if reads || writes {
        let side = |on: bool| {
            if on {
                ("own", slot())
            } else {
                ("empty", vec![])
            }
        };
        let (read_name, read) = side(reads);
        let (write_name, write) = side(writes);
        out.push((read_name, read, write_name, write));
    }
    out.push(("empty", vec![], "wild", wild()));
    out
}

/// Every verifier family in its fixed order.
fn probes() -> Vec<Probe> {
    use ivm_abi::{
        baseline::instruction::wide::{arithmetic::ADDI, control::*},
        syscalls::SyscallAccess,
    };
    let g = get();
    let r = UNIT_RETURN.to_vec();
    let rr = &UNIT_RETURN[..3];
    let mut out = Vec::new();
    let mut family = |name: &'static str,
                      ops: &'static str,
                      cycles: bool,
                      shapes: Vec<Shape>,
                      variants: Vec<(String, Vec<u32>)>| {
        for (variant, words) in variants {
            for (read_name, read, write_name, write) in &shapes {
                for max_cycles in if cycles { &CYCLES[..] } else { &CYCLES[..1] } {
                    out.push(Probe {
                        family: name,
                        variant: variant.clone(),
                        ops,
                        read: (*read_name, read.clone()),
                        write: (*write_name, write.clone()),
                        max_cycles: *max_cycles,
                        words: words.clone(),
                    });
                }
            }
        }
    };
    let invalid = tables::invalid_opcodes();
    let mut opcodes = invalid[..2].to_vec();
    opcodes.push(*invalid.last().expect("an invalid opcode"));
    let mut variants = vec![];
    for op in opcodes {
        let word = u32::from(op) << 24;
        variants.push((format!("pc0-0x{op:02x}"), cat(&[&[word], &g, &r])));
        variants.push((format!("after-state-0x{op:02x}"), cat(&[&g, &[word], &r])));
        variants.push((format!("after-return-0x{op:02x}"), cat(&[&g, &r, &[word]])));
    }
    family("invalid-opcode", "get", true, shapes("get"), variants);
    let jr = enc::encode_rr(JR, 0, 1, 0);
    family(
        "jr",
        "get",
        false,
        shapes("get"),
        vec![
            ("reachable".into(), cat(&[&g, &[jr], &r])),
            ("unreachable".into(), cat(&[&g, &r, &[jr]])),
        ],
    );
    family(
        "jalr",
        "get",
        false,
        shapes("get"),
        [(1, 1, 0), (0, 2, 0), (0, 1, 1)]
            .into_iter()
            .map(|(rd, rs, imm)| {
                (
                    format!("rd{rd}-rs{rs}-imm{imm}"),
                    cat(&[&g, &[enc::encode_rr(JALR, rd, rs, imm)], &r]),
                )
            })
            .collect(),
    );
    family(
        "jal-rd2",
        "get",
        false,
        shapes("get"),
        vec![(
            "next-word".into(),
            cat(&[&[enc::encode_jump(JAL, 2, 1)], &g, &r]),
        )],
    );
    family(
        "jal-rd0-over-state",
        "get",
        true,
        shapes("get"),
        vec![(
            "skip-get".into(),
            cat(&[&[enc::encode_jump(JAL, 0, 3)], &g, &r]),
        )],
    );
    let mut variants = vec![];
    let kinds: [(&str, fn(i32) -> u32); 2] = [
        ("jal-rd1", |offset| enc::encode_jump(JAL, 1, offset as i16)),
        ("jals", |offset| enc::encode_offset24(JALS, offset)),
    ];
    for (kind, call) in kinds {
        // pc 0 calls pc 20, a helper placed after the root's return.
        variants.push((
            format!("{kind}-helper-after-return"),
            cat(&[&[call(5)], &r, &g, &r]),
        ));
        variants.push((format!("{kind}-self"), cat(&[&[call(0)], &g, &r])));
        // pc 12 calls pc 4, inside the root's own straight flow.
        variants.push((
            format!("{kind}-shared-flow"),
            cat(&[&[enc::encode_ri(ADDI, 5, 0, 0)], &g, &[call(-2)], &r]),
        ));
        // pc 24, after the return, calls the helper at pc 28.
        variants.push((format!("{kind}-dead-code"), cat(&[&g, &r, &[call(1)], &r])));
    }
    family("direct-call", "get", false, shapes("get"), variants);
    let tail = abort_tail();
    let mut changed = tail;
    changed[2] = enc::encode_ri(ADDI, 13, 0, 1);
    let mut variants = vec![];
    for (suffix, tail) in [("", tail), ("-changed", changed)] {
        // pc 8 branches to pc 52, whose JMP enters the tail at pc 28.
        variants.push((
            format!("root-jmp{suffix}"),
            cat(&[
                &g,
                &[enc::encode_branch(BNE, 10, 0, 11)],
                &r,
                &tail,
                &[enc::encode_offset24(JMP, -6)],
            ]),
        ));
        // pc 0 calls the helper at pc 20; pc 28 branches to pc 72, whose JMP enters the tail at pc 48.
        variants.push((
            format!("helper-jals{suffix}"),
            cat(&[
                &[enc::encode_offset24(JALS, 5)],
                &r,
                &g,
                &[enc::encode_branch(BNE, 10, 0, 11)],
                &r,
                &tail,
                &[enc::encode_offset24(JMP, -6)],
            ]),
        ));
    }
    family("abort-tail", "get", true, shapes("get"), variants);
    let refused = tables::disallowed_scall_byte();
    family(
        "disallowed-syscall",
        "get",
        false,
        shapes("get"),
        vec![
            (
                "system-0xffffff".into(),
                cat(&[&g, &[enc::encode_syscallx(0xFF_FFFF)], &r]),
            ),
            (
                format!("scall-0x{refused:02x}"),
                cat(&[&g, &[enc::encode_sys(SCALL, refused)], &r]),
            ),
        ],
    );
    family(
        "private-input",
        "get",
        false,
        shapes("get"),
        vec![
            (
                "system".into(),
                cat(&[
                    &g,
                    &[enc::encode_syscallx(sys::SYSCALL_GET_PRIVATE_INPUT)],
                    &r,
                ]),
            ),
            (
                "scall".into(),
                cat(&[
                    &g,
                    &[enc::encode_sys(SCALL, sys::SYSCALL_GET_PRIVATE_INPUT as u8)],
                    &r,
                ]),
            ),
        ],
    );
    let (accepted, refused) = tables::poseidon6_samples();
    family(
        "poseidon6",
        "get",
        false,
        shapes("get"),
        vec![
            (
                format!("noncanonical-0x{refused:06x}"),
                cat(&[&g, &[tables::poseidon6_word(refused)], &r]),
            ),
            (
                format!("canonical-0x{accepted:06x}"),
                cat(&[&g, &[tables::poseidon6_word(accepted)], &r]),
            ),
        ],
    );
    family(
        "branch-target",
        "get",
        false,
        shapes("get"),
        vec![
            (
                "negative".into(),
                cat(&[&[enc::encode_branch(BEQ, 0, 0, -1)], &g, &r]),
            ),
            // Seven words: the target is the end of the stream.
            (
                "past-end".into(),
                cat(&[&[enc::encode_branch(BEQ, 0, 0, 7)], &g, &r]),
            ),
            (
                "last-word".into(),
                cat(&[&g, &r, &[enc::encode_branch(BNE, 0, 0, -1)]]),
            ),
        ],
    );
    family(
        "no-return",
        "get",
        false,
        shapes("get"),
        vec![("last-addi".into(), cat(&[&g, rr]))],
    );
    let halt = enc::encode_halt();
    family(
        "halt",
        "get",
        false,
        shapes("get"),
        vec![
            ("before-state".into(), cat(&[&[halt], &g, &r])),
            ("instead-of-return".into(), cat(&[&g, rr, &[halt]])),
        ],
    );
    family(
        "jmp",
        "get",
        true,
        shapes("get"),
        vec![
            (
                "forward-over-state".into(),
                cat(&[&[enc::encode_offset24(JMP, 3)], &g, &r]),
            ),
            (
                "backward-loop".into(),
                cat(&[&g, &[enc::encode_offset24(JMP, -2)], &r]),
            ),
            // pc 24, after the return, jumps to the State call at pc 4.
            (
                "dead-back-to-state".into(),
                cat(&[&g, &r, &[enc::encode_offset24(JMP, -5)]]),
            ),
        ],
    );
    family(
        "branch-skip",
        "get",
        true,
        shapes("get"),
        [("blt", BLT), ("bge", BGE), ("bltu", BLTU), ("bgeu", BGEU)]
            .into_iter()
            .map(|(name, op)| {
                (
                    name.to_owned(),
                    cat(&[&[enc::encode_branch(op, 0, 0, 3)], &g, &r]),
                )
            })
            .collect(),
    );
    // pc 0 branches to the SET at pc 16; the GET at pc 4 jumps to the return at pc 28.
    let mut two = shapes("get+set");
    two.insert(1, ("own", slot(), "empty", vec![]));
    family(
        "two-state",
        "get+set",
        false,
        two,
        vec![(
            "beq-get-or-set".into(),
            cat(&[
                &[enc::encode_branch(BEQ, 10, 0, 4)],
                &g,
                &[enc::encode_offset24(JMP, 4)],
                &set(),
                &r,
            ]),
        )],
    );
    family(
        "ledger-dynamic",
        "none",
        false,
        vec![
            ("empty", vec![], "empty", vec![]),
            ("wild", wild(), "empty", vec![]),
            ("empty", vec![], "wild", wild()),
        ],
        [
            ("ledger-read", SyscallAccess::LedgerRead),
            ("ledger-write", SyscallAccess::LedgerWrite),
            ("dynamic", SyscallAccess::Dynamic),
        ]
        .into_iter()
        .map(|(name, access)| {
            let number = tables::first_with_access(access);
            (
                format!("{name}-0x{number:06x}"),
                cat(&[&[enc::encode_syscallx(number)], &r]),
            )
        })
        .collect(),
    );
    out
}

/// Write every grammar image, its signed admission inputs and its offline Rust
/// verdicts to `output`. `key` signs each manifest, as the deployment captures do.
///
/// A verified image signs the manifest the verifier derives. The verifier's
/// derivation is private, so a refused image signs the hint path's twin: the
/// base image's verified manifest with the refused image's code hash and the
/// entrypoints its own CNTR declares. Every grammar image shares the other
/// CNTR fields with the base, and callables are not part of the manifest.
///
/// The 3,518 state-block images come first, in their original order and ids.
/// The verifier families of [`probes`] follow with the next ids.
pub(crate) fn images(output: &Path, key: &KeyPair) -> Result<()> {
    let bound = NonZeroU64::new(UPPER_BOUND).ok_or("zero cycle bound")?;
    let literals = literals()?;
    let base = Image {
        flow: 0,
        op: 0,
        abort: 0,
        complete: 0,
        read: 0,
        write: 0,
        cycles: 0,
    };
    let twin =
        ivm::verify_contract_artifact_with_declared_profile(&image_bytes(&base, &literals)?.0)
            .map_err(|e| format!("base grammar image: {e}"))?
            .manifest;
    let mut verdicts = String::from("id\tentry\tverdict\ttext\tmanifest\n");
    let mut coordinates = String::from(
        "id\tflow\top\tabort\tcomplete\tread\twrite\tmax_cycles\tverifier\tcycles\tfamily\tvariant\n",
    );
    let mut rows: Vec<(Vec<u8>, Vec<EntrypointDescriptor>, [String; 7], [String; 2])> = Vec::new();
    for image in enumerate() {
        let (code, entrypoints) = image_bytes(&image, &literals)?;
        rows.push((
            code,
            entrypoints,
            [
                FLOWS[image.flow].into(),
                OPS[image.op].into(),
                ABORTS[image.abort].into(),
                COMPLETE[image.complete].into(),
                KEYS[image.read].into(),
                KEYS[image.write].into(),
                CYCLES[image.cycles].to_string(),
            ],
            ["state-block".into(), "-".into()],
        ));
    }
    for probe in probes() {
        let hints = Hints {
            read: probe.read.1.clone(),
            write: probe.write.1.clone(),
            complete: Some(true),
            skipped: vec![],
        };
        let (code, entrypoints) = assemble(
            &probe.words,
            vec![("run", 0)],
            vec![callable(0)],
            &hints,
            probe.max_cycles,
            &literals,
        )?;
        rows.push((
            code,
            entrypoints,
            [
                "-".into(),
                probe.ops.into(),
                "-".into(),
                "true".into(),
                probe.read.0.into(),
                probe.write.0.into(),
                probe.max_cycles.to_string(),
            ],
            [probe.family.into(), probe.variant],
        ));
    }
    for (index, (code, entrypoints, columns, family)) in rows.into_iter().enumerate() {
        let id = format!("{index:05}");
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
            "{id}\t{}\t{}\t{}\t{}\n",
            columns.join("\t"),
            result(&verifier),
            result(&cycles),
            family.join("\t"),
        ));
    }
    fs::write(output.join("verdicts.tsv"), verdicts)?;
    fs::write(output.join("images.tsv"), coordinates)?;
    Ok(())
}
