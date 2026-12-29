//! Measurements over a private copy of the original Taira network's data.
//!
//! Every test is ignored and names its inputs through the environment, so no network data is
//! part of this repository:
//! - `TAIRA_REAL_BLOCK_STORE`: a canonical Kura directory (`blocks.data`, `.index`, `.hashes`),
//! - `TAIRA_REAL_ARCHIVE`: staged finality proofs named `<height>.norito`,
//! - `TAIRA_REAL_LIVE`: saved answers named `v1_bridge_finality_<height>.200.{norito,json}`.

use super::{
    archived_decision::{TairaArchivedDecisionV1, check_original_frame},
    *,
};
use iroha_data_model::{
    block::{SharedSignedBlock, decode_framed_signed_block},
    sumeragi_finality::{SumeragiFinalityProof, taira_history::TairaOriginV1},
};
use std::{collections::BTreeMap, fs::File, os::unix::fs::FileExt, path::PathBuf, time::Instant};

fn input(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}"))
}

struct Store {
    data: File,
    index: Vec<(u64, u64)>,
    hashes: Vec<[u8; 32]>,
}

impl Store {
    fn open() -> Self {
        let root = input("TAIRA_REAL_BLOCK_STORE");
        let word = |bytes: &[u8]| u64::from_le_bytes(bytes.try_into().unwrap());
        Self {
            data: File::open(root.join("blocks.data")).unwrap(),
            index: std::fs::read(root.join("blocks.index"))
                .unwrap()
                .chunks_exact(16)
                .map(|entry| (word(&entry[..8]), word(&entry[8..])))
                .collect(),
            hashes: std::fs::read(root.join("blocks.hashes"))
                .unwrap()
                .chunks_exact(32)
                .map(|hash| hash.try_into().unwrap())
                .collect(),
        }
    }

    fn tip(&self) -> u64 {
        assert_eq!(self.index.len(), self.hashes.len());
        self.index.len() as u64
    }

    fn wire(&self, height: u64) -> Vec<u8> {
        let (start, length) = self.index[usize::try_from(height - 1).unwrap()];
        let mut wire = vec![0; usize::try_from(length).unwrap()];
        self.data.read_exact_at(&mut wire, start).unwrap();
        wire
    }

    fn hash(&self, height: u64) -> [u8; 32] {
        self.hashes[usize::try_from(height - 1).unwrap()]
    }
}

fn staged(height: u64) -> SumeragiFinalityProof {
    let bytes =
        std::fs::read(input("TAIRA_REAL_ARCHIVE").join(format!("{height}.norito"))).unwrap();
    norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))
        .unwrap()
}

/// Failures by reason: how many heights, the first and the last.
#[derive(Default)]
struct Failures(BTreeMap<String, (u64, u64, u64)>);

impl Failures {
    fn note(&mut self, height: u64, reason: String) {
        let entry = self.0.entry(reason).or_insert((0, height, height));
        entry.0 += 1;
        entry.2 = height;
    }

    fn report(&self, what: &str) {
        for (reason, (count, first, last)) in &self.0 {
            eprintln!("{what}: {count} heights, {first}..={last}: {reason}");
        }
    }
}

/// Whether the current reader accepts each archived body as the exact block it is.
#[test]
#[ignore = "needs a private copy of the original network's block store"]
fn archived_bodies_read_as_exact_current_blocks() {
    iroha_genesis::init_instruction_registry();
    let store = Store::open();
    let budget = iroha_allocation::AllocationBudget::new(1024 * 1024 * 1024);
    let (mut bodies, mut receipts) = (Failures::default(), Failures::default());
    let (mut exact, mut linked, mut sources, mut outputs) = (0_u64, 0_u64, 0_usize, 0_usize);
    let (mut commitments, mut pins) = (0_u64, 0_u64);
    let mut parent = None;
    let started = Instant::now();
    for height in 1..=store.tip() {
        let wire = store.wire(height);
        let block = match decode_framed_signed_block(&wire) {
            Ok(block) => block,
            Err(error) => {
                bodies.note(height, format!("decode: {error}"));
                parent = None;
                continue;
            }
        };
        if *block.hash().as_ref() != store.hash(height) {
            bodies.note(height, "header hash differs from the journal".into());
        } else if block.encode_wire().ok().as_deref() != Some(wire.as_slice()) {
            bodies.note(height, "re-encoding differs from the original".into());
        } else {
            exact += 1;
        }
        sources += block.network_entrypoint_count();
        outputs += block.execution_outputs().len();
        commitments += u64::from(block.da_commitments().is_some());
        pins += u64::from(block.da_pin_intents().is_some());
        let shared = SharedSignedBlock::reserve(&budget)
            .unwrap()
            .initialize(block);
        let read = read_frame(
            shared,
            height,
            iroha_data_model::block::consensus::SumeragiRootScope::Global,
        );
        parent = match read {
            Ok(receipt) => {
                if let (Some((core, result)), Some(header)) = (parent, receipt.header()) {
                    if header.parent_hash == core && header.parent_result == result {
                        linked += 1;
                    } else {
                        receipts.note(height, "parent link differs".into());
                    }
                }
                Some((receipt.core_hash(), receipt.result()))
            }
            Err(error) => {
                receipts.note(height, format!("receipt: {error}"));
                None
            }
        };
    }
    eprintln!(
        "archived bodies: tip={} exact={exact} linked={linked} network_sources={sources} \
         outputs={outputs} \
         da_commitment_blocks={commitments} da_pin_blocks={pins} seconds={}",
        store.tip(),
        started.elapsed().as_secs()
    );
    bodies.report("body");
    receipts.report("receipt");
    assert_eq!((exact, linked), (store.tip(), store.tip() - 1));
}

/// Every archived frame passes the read-back check of the finality route, and the answers this
/// code gives are the saved answers of the deployed release, byte for byte.
#[test]
#[ignore = "needs private copies of the original network's block store, archive and answers"]
fn archived_answers_equal_the_deployed_release() {
    let store = Store::open();
    let genesis = staged(1);
    let instance = TairaOriginV1::authenticate(&genesis).unwrap().instance();
    let mut failures = Failures::default();
    let started = Instant::now();
    let mut compared = Vec::new();
    for height in 1..=store.tip() {
        let audited = staged(height);
        let wire = store.wire(height);
        assert_eq!(
            *audited.block_header.hash().as_ref(),
            store.hash(height),
            "the staged proof and the store name different blocks at {height}"
        );
        let commitment = match check_original_frame(instance, &audited, &wire) {
            Ok(commitment) => commitment,
            Err(error) => {
                failures.note(height, error.to_string());
                continue;
            }
        };
        let live = input("TAIRA_REAL_LIVE").join(format!("v1_bridge_finality_{height}.200.norito"));
        let Ok(live_norito) = std::fs::read(&live) else {
            continue;
        };
        let proof =
            TairaArchivedDecisionV1::of(audited.block_header, &wire, commitment).into_proof();
        let norito_equal = norito::encode_canonical(&proof).unwrap() == live_norito;
        let live_json = std::fs::read(live.with_extension("json")).unwrap();
        let json_equal = norito::json::to_json(&proof).unwrap().into_bytes() == live_json;
        eprintln!(
            "height {height}: norito {} bytes equal={norito_equal}, json {} bytes equal={json_equal}",
            live_norito.len(),
            live_json.len()
        );
        compared.push((height, norito_equal && json_equal));
    }
    eprintln!(
        "archived frames: tip={} seconds={}",
        store.tip(),
        started.elapsed().as_secs()
    );
    failures.report("frame");
    assert!(failures.0.is_empty());
    assert!(
        !compared.is_empty() && compared.iter().all(|(_, equal)| *equal),
        "{compared:?}"
    );
}
