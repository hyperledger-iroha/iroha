//! General-State edge fixtures. Pass --contract-edge KIND.
//!
//! Each KIND deploys one signed guest declaring two or more states over seeded
//! durable rows, then sends one transaction per height from three and records
//! the decision Rust commits, its gas and any fault. A transaction naming more
//! than one entrypoint is a Batch.
//!
//! - `get-N` reads a stored record of exactly N bytes.
//! - `set-N` replaces a row with a record of exactly N bytes, then reads it.
//! - `map-key-N` reads and replaces a map row whose key record is N bytes.
//! - `path-N` does the same through a map path whose canonical encoding is N bytes.
//! - `nine-states` reads and replaces nine declared states in one call.
//! - `batch-states`: call 1 writes `alpha`, call 2 copies `beta` into `gamma`.
//! - `batch-output`: three writes whose third exceeds the governed output byte
//!   cap, then the first two alone under the same cap.
//! - `count` and `scan` run COUNT and SCAN on a declared map.
//! - `heap-default` calls ALLOC with 65,536, 65,544, 1,048,568, 1,048,576 and
//!   1,048,577 bytes, then GROW_HEAP with 8, under the default governed memory.
//! - `heap-small` sets the governed memory to 131,072 at height 3, then calls
//!   ALLOC with 131,064, 131,072 and 131,080 bytes. The root call's result
//!   table already owns the first 8 heap bytes.
//! - `json-account-roundtrip` sets an account field on an empty JSON object and
//!   reads it back; `json-account-network` reads a field holding the same
//!   account under discriminant 369; `json-account-checksum` reads a field
//!   whose literal has one checksum symbol changed.
//!
//! N is 1024 or 1025. `edge.txt` records the sizes the kind was built to.
use super::artifact_kinds::{UNIT_RETURN, callable, entrypoint};
use super::*;
use iroha_data_model::transaction::ExecutableBatchItem;
use iroha_model_base::state_path::StatePath;
use ivm::{
    EmbeddedStateType as Ty,
    pointer_abi::{PointerType as Ptr, encode_tlv},
    syscalls::*,
};
use ivm_abi::baseline::{
    encoding::wide as enc,
    instruction::wide::{
        arithmetic::{ADDI, ROTL_IMM},
        memory::LDLIT,
    },
};
use ivm_abi::state_value::{
    StateValueAtomV1 as Atom, StateValueKindV1 as Kind, StateValueNodeV1 as Node,
    StateValueRecordV1, StateValueSchemaV1, state_value_schema_hash_v1,
};

/// Signed gas limit of every edge transaction.
const GAS: u64 = 200_000;
/// Governed `MaxOutputBytes` for `batch-output`: above the first two writes
/// together, below the third write alone.
const OUTPUT_CAP: u64 = 2048;
/// Blob bytes of the third `batch-output` write.
const LARGE_BLOB: usize = 4096;
/// Bytes a durable write adds to the output budget besides its path and value.
const DURABLE_OVERHEAD: usize = 64;
/// Governed `SmartContractParameters.memory` that `heap-small` sets at height 3.
const HEAP_SMALL: u64 = 131_072;
/// The wrong-network discriminant of `json-account-network`.
const OTHER_DISCRIMINANT: u16 = 369;

pub(super) fn kind() -> Option<String> {
    (env::args().nth(2).as_deref() == Some("--contract-edge"))
        .then(|| env::args().nth(3).expect("edge kind"))
}
pub(super) fn selected() -> bool {
    kind().is_some()
}
pub(super) fn seeded() -> bool {
    selected() && !spec().expect("edge specification").seeds.is_empty()
}

struct Entry {
    name: &'static str,
    reads: Vec<String>,
    writes: Vec<String>,
    words: Vec<u32>,
}

#[derive(Default)]
struct Spec {
    states: Vec<(String, Ty)>,
    seeds: Vec<(StatePath, Vec<u8>)>,
    literals: Vec<Vec<u8>>,
    entries: Vec<Entry>,
    /// One transaction per height; more than one entrypoint makes a Batch.
    calls: Vec<Vec<&'static str>>,
    /// Durable writes whose output-budget cost `edge.txt` records.
    costs: Vec<(StatePath, usize)>,
    notes: Vec<String>,
    /// Instructions committed at height 3, before the first call.
    setup: Vec<InstructionBox>,
}
impl Spec {
    fn literal(&mut self, payload: &[u8]) -> Result<u32> {
        self.typed(Ptr::NoritoBytes, payload)
    }
    fn typed(&mut self, ty: Ptr, payload: &[u8]) -> Result<u32> {
        self.literals.push(encode_tlv(ty, payload)?);
        Ok(self.literals.len() as u32 - 1)
    }
    fn path(&mut self, path: &StatePath) -> Result<u32> {
        self.literal(&norito::encode_canonical(path)?)
    }
    fn entry(&mut self, name: &'static str, reads: &[&str], writes: &[&str], words: Vec<u32>) {
        let hints = |names: &[&str]| -> Vec<String> {
            names.iter().map(|n| format!("state:{n}")).collect()
        };
        self.entries.push(Entry {
            name,
            reads: hints(reads),
            writes: hints(writes),
            words,
        });
    }
}

fn load(register: u8, index: u32) -> u32 {
    enc::encode_literal(LDLIT, register, index as u16)
}
const fn sys(number: u32) -> u32 {
    0x6200_0000 | number
}
fn get(path: u32) -> [u32; 2] {
    [load(10, path), sys(SYSCALL_STATE_GET)]
}
fn set(path: u32, value: u32) -> [u32; 3] {
    [load(10, path), load(11, value), sys(SYSCALL_STATE_SET)]
}
/// GET `from`, then SET `to` to the value GET returned.
fn copy(from: u32, to: u32) -> [u32; 5] {
    [
        load(10, from),
        sys(SYSCALL_STATE_GET),
        0x200b0a00, // r11 = r10
        load(10, to),
        sys(SYSCALL_STATE_SET),
    ]
}

fn bytes_record(blob: &[u8]) -> Result<Vec<u8>> {
    let nodes = vec![Node::Leaf(Kind::Bytes)];
    let schema = norito::encode_canonical(&StateValueSchemaV1 { nodes })?;
    Ok(norito::encode_canonical(&StateValueRecordV1 {
        schema_hash: state_value_schema_hash_v1(&schema),
        atoms: vec![Atom::Pointer(encode_tlv(Ptr::Blob, blob)?)],
    })?)
}
/// A canonical Bytes record of exactly `n` encoded bytes.
fn sized(n: usize) -> Result<Vec<u8>> {
    for len in 0..n {
        let record = bytes_record(&vec![42; len])?;
        if record.len() == n {
            return Ok(record);
        }
    }
    Err(format!("no Bytes record of {n} bytes").into())
}
fn int(first: bool) -> Result<Vec<u8>> {
    super::typed_guest::record(&Ty::Int, first)
}
fn scalar(name: &str) -> Result<StatePath> {
    Ok(name.parse()?)
}
fn bytes_map() -> Ty {
    Ty::StateMap {
        key: Box::new(Ty::Bytes),
        value: Box::new(Ty::Int),
    }
}
fn path_notes(spec: &mut Spec, key: &[u8], row: &StatePath) -> Result<()> {
    spec.notes
        .push(format!("map key record bytes {}", key.len()));
    spec.notes
        .push(format!("path text bytes {}", row.as_ref().len()));
    spec.notes.push(format!(
        "path canonical encoding bytes {}",
        norito::encode_canonical(row)?.len()
    ));
    Ok(())
}
/// A map row seeded with one Int, read and replaced in one call, and a scalar read.
fn map_row(spec: &mut Spec, base: &str, row: StatePath) -> Result<()> {
    spec.states = vec![(base.into(), bytes_map()), ("reserve".into(), Ty::Int)];
    spec.seeds = vec![(row.clone(), int(true)?), (scalar("reserve")?, int(true)?)];
    let path = spec.path(&row)?;
    let reserve = spec.path(&scalar("reserve")?)?;
    let value = spec.literal(&int(false)?)?;
    let mut words = get(path).to_vec();
    words.extend(set(path, value));
    words.extend(get(reserve));
    spec.entry("run", &[base, "reserve"], &[base], words);
    spec.calls = vec![vec!["run"]];
    Ok(())
}

fn spec() -> Result<Spec> {
    let kind = kind().ok_or("edge kind")?;
    let mut s = Spec::default();
    match kind.as_str() {
        "get-1024" | "get-1025" | "set-1024" | "set-1025" => {
            let reading = kind.starts_with("get");
            let record = sized(kind[4..].parse()?)?;
            let small = super::typed_guest::record(&Ty::Bytes, true)?;
            s.states = vec![("balance".into(), Ty::Bytes), ("reserve".into(), Ty::Bytes)];
            s.seeds = vec![
                (
                    scalar("balance")?,
                    if reading {
                        record.clone()
                    } else {
                        small.clone()
                    },
                ),
                (scalar("reserve")?, small),
            ];
            let balance = s.path(&scalar("balance")?)?;
            let reserve = s.path(&scalar("reserve")?)?;
            let mut words = vec![];
            if !reading {
                let value = s.literal(&record)?;
                words.extend(set(balance, value));
            }
            words.extend(get(balance));
            words.extend(get(reserve));
            let writes: &[&str] = if reading { &[] } else { &["balance"] };
            s.entry("run", &["balance", "reserve"], writes, words);
            s.calls = vec![vec!["run"]];
            s.notes
                .push(format!("balance record bytes {}", record.len()));
        }
        "map-key-1024" | "map-key-1025" => {
            let key = sized(kind[8..].parse()?)?;
            let row = ivm::host::canonical_state_map_path(&"balance".parse()?, &key)?;
            path_notes(&mut s, &key, &row)?;
            map_row(&mut s, "balance", row)?;
        }
        "path-1024" | "path-1025" => {
            let target: usize = kind[5..].parse()?;
            // The path text is the base, a separator and the hex key, so the base
            // length selects the parity of the encoded path.
            let mut found = None;
            'search: for base in ["balance", "balances"] {
                for len in 1..target {
                    let key = bytes_record(&vec![7; len])?;
                    let row = ivm::host::canonical_state_map_path(&base.parse()?, &key)?;
                    if norito::encode_canonical(&row)?.len() == target {
                        found = Some((base, key, row));
                        break 'search;
                    }
                }
            }
            let (base, key, row) = found.ok_or("no map path of that encoded size")?;
            path_notes(&mut s, &key, &row)?;
            map_row(&mut s, base, row)?;
        }
        "nine-states" => {
            let names: Vec<String> = std::iter::once("balance".to_owned())
                .chain((1..9).rev().map(|i| format!("slot{i}")))
                .collect();
            let value = s.literal(&int(false)?)?;
            let mut words = vec![];
            for name in &names {
                s.states.push((name.clone(), Ty::Int));
                s.seeds.push((scalar(name)?, int(true)?));
                let path = s.path(&scalar(name)?)?;
                words.extend(get(path));
                words.extend(set(path, value));
            }
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let hints: Vec<String> = names.iter().map(|n| format!("state:{n}")).collect();
            s.entries.push(Entry {
                name: "run",
                reads: hints.clone(),
                writes: hints,
                words,
            });
            s.calls = vec![vec!["run"]];
        }
        "batch-states" => {
            for name in ["alpha", "beta", "gamma"] {
                s.states.push((name.into(), Ty::Int));
            }
            s.seeds = vec![(scalar("beta")?, int(false)?)];
            let alpha = s.path(&scalar("alpha")?)?;
            let beta = s.path(&scalar("beta")?)?;
            let gamma = s.path(&scalar("gamma")?)?;
            let value = s.literal(&int(true)?)?;
            s.entry("write_a", &[], &["alpha"], set(alpha, value).to_vec());
            s.entry(
                "read_b_write_c",
                &["beta"],
                &["gamma"],
                copy(beta, gamma).to_vec(),
            );
            s.calls = vec![vec!["write_a", "read_b_write_c"]];
        }
        "batch-output" => {
            let small = super::typed_guest::record(&Ty::Bytes, true)?;
            let large = bytes_record(&[42; LARGE_BLOB])?;
            for (name, entry, value) in [
                ("alpha", "put_alpha", &small),
                ("beta", "put_beta", &small),
                ("gamma", "put_gamma", &large),
            ] {
                s.states.push((name.into(), Ty::Bytes));
                let path = s.path(&scalar(name)?)?;
                let literal = s.literal(value)?;
                s.entry(entry, &[], &[name], set(path, literal).to_vec());
                s.costs.push((scalar(name)?, value.len()));
            }
            s.calls = vec![
                vec!["put_alpha", "put_beta", "put_gamma"],
                vec!["put_alpha", "put_beta"],
            ];
            s.notes
                .push(format!("governed max_output_bytes {OUTPUT_CAP}"));
        }
        "count" | "scan" => {
            s.states = vec![
                (
                    "balance".into(),
                    Ty::StateMap {
                        key: Box::new(Ty::Bool),
                        value: Box::new(Ty::Int),
                    },
                ),
                ("reserve".into(), Ty::Int),
            ];
            let map: iroha_model_base::name::Name = "balance".parse()?;
            for on in [false, true] {
                let key = super::typed_guest::record(&Ty::Bool, on)?;
                s.seeds
                    .push((ivm::host::canonical_state_map_path(&map, &key)?, int(!on)?));
            }
            s.seeds.push((scalar("reserve")?, int(true)?));
            let base = s.path(&scalar("balance")?)?;
            let reserve = s.path(&scalar("reserve")?)?;
            // r6 keeps the result pointer while r12 carries the page limit.
            let mut words = vec![0x20060c00, load(10, base)];
            if kind == "count" {
                words.push(sys(SYSCALL_STATE_COUNT));
            } else {
                words.extend([
                    0x200b0000, // no cursor
                    0x200c0040, // 64 keys
                    0x200d0000,
                    0x200e0000,
                    0x200f0000,
                    sys(SYSCALL_STATE_SCAN),
                ]);
            }
            words.push(0x200c0600);
            words.extend(get(reserve));
            s.entry("run", &["balance", "reserve"], &[], words);
            s.calls = vec![vec!["run"]];
        }
        "heap-default" | "heap-small" => {
            let small = kind == "heap-small";
            // r10 = (1 << shift) + delta, built with ADDI and ROTL_IMM.
            let sizes: &[(&'static str, i8, i8)] = if small {
                &[
                    ("alloc_131064", 17, -8),
                    ("alloc_131072", 17, 0),
                    ("alloc_131080", 17, 8),
                ]
            } else {
                &[
                    ("alloc_65536", 16, 0),
                    ("alloc_65544", 16, 8),
                    ("alloc_1048568", 20, -8),
                    ("alloc_1048576", 20, 0),
                    ("alloc_1048577", 20, 1),
                ]
            };
            for &(name, shift, delta) in sizes {
                let mut words = vec![
                    enc::encode_ri(ADDI, 10, 0, 1),
                    enc::encode_ri(ROTL_IMM, 10, 10, shift),
                ];
                if delta != 0 {
                    words.push(enc::encode_ri(ADDI, 10, 10, delta));
                }
                words.push(sys(SYSCALL_ALLOC));
                s.entry(name, &[], &[], words);
                s.calls.push(vec![name]);
                s.notes.push(format!(
                    "{name}: ALLOC r10 = {}",
                    (1_i64 << shift) + i64::from(delta)
                ));
            }
            if small {
                s.setup = vec![
                    iroha_data_model::isi::SetParameter(Parameter::SmartContract(
                        iroha_data_model::parameter::SmartContractParameter::Memory(
                            NonZeroU64::new(HEAP_SMALL).ok_or("nonzero memory")?,
                        ),
                    ))
                    .into(),
                ];
                s.notes
                    .push(format!("height 3 sets governed memory to {HEAP_SMALL}"));
            } else {
                s.entry(
                    "grow_8",
                    &[],
                    &[],
                    vec![enc::encode_ri(ADDI, 10, 0, 8), sys(SYSCALL_GROW_HEAP)],
                );
                s.calls.push(vec!["grow_8"]);
                s.notes.push("grow_8: GROW_HEAP r10 = 8".into());
            }
        }
        "json-account-roundtrip" | "json-account-network" | "json-account-checksum" => {
            let owner = AccountId::new(
                KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519)
                    .public_key()
                    .clone(),
            );
            let name: iroha_model_base::name::Name = "owner".parse()?;
            let key = s.typed(Ptr::Name, &norito::encode_canonical(&name)?)?;
            let words = if kind == "json-account-roundtrip" {
                let account = s.typed(Ptr::AccountId, &norito::encode_canonical(&owner)?)?;
                s.notes.push(format!("SET_ACCOUNT_ID owner {owner}"));
                // r6 keeps the result table base while r12 carries the account.
                vec![
                    0x20060c00,
                    sys(SYSCALL_JSON_OBJECT),
                    load(11, key),
                    load(12, account),
                    sys(SYSCALL_JSON_SET_ACCOUNT_ID),
                    load(11, key),
                    sys(SYSCALL_JSON_GET_ACCOUNT_ID),
                    0x200c0600,
                ]
            } else {
                let text = if kind == "json-account-network" {
                    owner
                        .to_i105_for_discriminant(OTHER_DISCRIMINANT)
                        .map_err(|error| format!("{error:?}"))?
                } else {
                    // Replace the last checksum symbol with another I105 symbol.
                    let canonical = owner.to_string();
                    let last = canonical.chars().last().ok_or("empty literal")?;
                    let other = if last == '1' { '2' } else { '1' };
                    canonical[..canonical.len() - last.len_utf8()].to_owned() + &other.to_string()
                };
                let json =
                    iroha_primitives::json::Json::from(norito::json!({ "owner": (text.clone()) }));
                let literal = s.typed(Ptr::Json, &norito::encode_canonical(&json)?)?;
                s.notes.push(format!("JSON field owner {text}"));
                s.notes.push(format!("canonical owner {owner}"));
                vec![
                    load(10, literal),
                    load(11, key),
                    sys(SYSCALL_JSON_GET_ACCOUNT_ID),
                ]
            };
            s.entry("run", &[], &[], words);
            s.calls = vec![vec!["run"]];
        }
        other => return Err(format!("unknown edge kind {other}").into()),
    }
    Ok(s)
}

/// The governed output cap of `batch-output`, and the parameter grant of `heap-small`.
pub(super) fn genesis(cfg: &mut TestChainConfig, account: &AccountId) {
    if kind().as_deref() == Some("heap-small") {
        cfg.genesis_instructions.push(
            Grant::account_permission(
                iroha_executor_data_model::permission::parameter::CanSetParameters,
                account.clone(),
            )
            .into(),
        );
    }
    if kind().as_deref() == Some("batch-output") {
        cfg.genesis_parameters.push(Parameter::SmartContract(
            iroha_data_model::parameter::SmartContractParameter::MaxOutputBytes(
                NonZeroU64::new(OUTPUT_CAP).expect("nonzero cap"),
            ),
        ));
    }
}

pub(super) fn seed(
    world: &mut World,
    owner: &AccountId,
    initial: &CertifiedTestChain,
) -> Result<()> {
    let address = ContractAddress::derive(&initial.network_id(), owner, 0, DS)?;
    for (key, value) in spec()?.seeds {
        let path = ivm::mock_wsv::contract_state_path(&address, &key)?;
        world
            .smart_contract_state_mut_for_testing()
            .insert(path, value);
    }
    Ok(())
}

/// The signed artifact and its manifest entrypoints.
pub(super) fn artifact() -> Result<(
    Vec<u8>,
    Vec<iroha_data_model::smart_contract::manifest::EntrypointDescriptor>,
)> {
    let spec = spec()?;
    let mut entrypoints = vec![];
    let mut callables = vec![];
    let mut words = vec![];
    for entry in &spec.entries {
        let pc = 4 * words.len() as u64;
        let mut descriptor = entrypoint(entry.name, pc);
        descriptor.read_keys = entry.reads.clone();
        descriptor.write_keys = entry.writes.clone();
        entrypoints.push(descriptor);
        callables.push(callable(pc));
        words.extend(&entry.words);
        words.extend(UNIT_RETURN);
    }
    let descriptor = ivm::EmbeddedContractInterfaceV1 {
        events: vec![],
        enum_types: vec![],
        permissions: vec![],
        callables,
        seiyaku_name: "EdgeProbe".into(),
        compiler_fingerprint: "general-state-edge".into(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: vec![],
        entrypoints,
        error_messages: vec![],
        error_types: vec![],
        states: spec
            .states
            .iter()
            .map(|(name, ty)| ivm::EmbeddedStateDescriptor {
                name: name.clone(),
                ty: ty.clone(),
            })
            .collect(),
    };
    let metadata = ivm::ProgramMetadata {
        max_cycles: 10_000,
        ..Default::default()
    };
    let mut code = metadata.encode_for_profile(ivm::IvmProfileId::BASELINE_ABI_V1, 0);
    let header = code.len();
    code.extend(descriptor.encode_section());
    let size = spec.literals.iter().map(Vec::len).sum::<usize>();
    let pad = (4 - (code.len() - header + size) % 4) % 4;
    code.extend(b"LTLB");
    for n in [spec.literals.len(), pad, size] {
        code.extend((n as u32).to_le_bytes());
    }
    let mut offset = 16 + 8 * spec.literals.len() as u64;
    for value in &spec.literals {
        code.extend(offset.to_le_bytes());
        offset += value.len() as u64;
    }
    for value in &spec.literals {
        code.extend(value);
    }
    code.resize(code.len() + pad, 0);
    for word in words {
        code.extend(word.to_le_bytes());
    }
    let entrypoints = descriptor
        .entrypoints
        .iter()
        .map(ivm::EmbeddedEntrypointDescriptor::to_manifest_descriptor)
        .collect();
    Ok((code, entrypoints))
}

/// Send each transaction of the kind and record the originals, decisions and closing rows.
pub(super) fn execute(
    chain: &mut CertifiedTestChain,
    keys: &[KeyPair; 2],
    id: &AssetDefinitionId,
    output: &Path,
    call: Executable,
    address: &ContractAddress,
) -> Result<()> {
    let Executable::ContractCall(template) = call else {
        return Err("expected a contract call".into());
    };
    let mut spec = spec()?;
    for (key, _) in &spec.seeds {
        let physical = ivm::mock_wsv::contract_state_path(address, key)?;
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
    for (key, value) in &spec.costs {
        let physical = ivm::mock_wsv::contract_state_path(address, key)?;
        let path = physical.as_ref().len();
        spec.notes.push(format!(
            "write {}: path {path} + value {value} + {DURABLE_OVERHEAD} = {}",
            key.as_ref(),
            path + value + DURABLE_OVERHEAD
        ));
    }
    fs::write(output.join("edge.txt"), spec.notes.join("\n") + "\n")?;
    let first = 3 + usize::from(!spec.setup.is_empty());
    if !spec.setup.is_empty() {
        let dir = output.join("fresh-height-3");
        capture_height(
            chain,
            keys,
            id,
            std::slice::from_ref(&spec.setup),
            &[1],
            &dir,
            Round::Fresh,
            100_000,
        )?;
        fs::write(dir.join("setup.txt"), format!("{:?}\n", spec.setup))?;
    }
    let heap = kind().is_some_and(|kind| kind.starts_with("heap-"));
    for (index, names) in spec.calls.iter().enumerate() {
        let dir = output.join(format!("fresh-height-{}", index + first));
        let item = |name: &str| ContractInvocation {
            entrypoint: name.into(),
            ..template.clone()
        };
        let executable = if let [name] = names.as_slice() {
            Executable::ContractCall(item(name))
        } else {
            Executable::Batch(
                names
                    .iter()
                    .map(|name| ExecutableBatchItem::ContractCall(item(name)))
                    .collect::<Vec<_>>()
                    .into(),
            )
        };
        capture_executables(
            chain,
            keys,
            id,
            id,
            [(&keys[0], executable, NonZeroU64::new(GAS))].into_iter(),
            &[0],
            &dir,
            Round::Fresh,
            250_000,
        )?;
        fs::write(dir.join("call-limit.txt"), GAS.to_string())?;
        if heap {
            let memory = chain
                .state()
                .world_view()
                .parameters()
                .smart_contract()
                .memory();
            fs::write(dir.join("governed-memory.txt"), format!("{memory}\n"))?;
        }
        fs::write(dir.join("calls.txt"), names.join("\n") + "\n")?;
        let view = chain.state().world_view();
        let mut closing = vec![];
        for (path, value) in view.smart_contract_state().iter() {
            let hash = iroha_data_model::sumeragi_finality::world_state_value_hash_v1(path)?;
            fs::write(
                dir.join(format!("closing-state-{}.bare", hex(hash.as_ref()))),
                norito::codec::encode_adaptive(value),
            )?;
            closing.push(path.clone());
        }
        fs::write(
            dir.join("closing-keys.bare"),
            norito::codec::encode_adaptive(&closing),
        )?;
    }
    Ok(())
}
