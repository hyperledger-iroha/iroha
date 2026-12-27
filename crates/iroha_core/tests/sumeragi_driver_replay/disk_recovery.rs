//! Paid expiry across a process exit with the original Kura files and no State snapshot.
//! The child exits without destructors. This exercises process loss, not power failure.

#[path = "reopen.rs"]
mod reopen;

use std::{cell::Cell, env, fs, path::Path, process::Command};

use iroha_core::{
    kura::{BlockIndex, BlockStore, Kura},
    private_settlement::PreparedRegistration,
    state::WorldReadOnly as _,
    sumeragi::{certified_chain::committed_block, test_chain::native_payment::fee_asset},
};
use iroha_crypto::HashOf;
use iroha_data_model::{
    account::AccountId, block::consensus::NexusFeeSettlementV1, isi::SettlementId,
    nexus::FeeDebitSource, transaction::signed::TransactionEntrypoint,
};
use mv::storage::StorageReadOnly as _;

use super::{DEADLINE, REFERENCE, RELEASE, exercise_paid_expiry, inspect_payment, paid_config};

const CHILD: &str = "IROHA_TEST_PAID_DISK_CHILD";
const TEST: &str = "store::disk_recovery::paid_expiry_recovers_the_original_after_process_exit";
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Cut {
    Refused,
    Appended,
    Published,
}

// Unique child exit codes distinguish the selected boundary from a libtest
// assertion, an empty selector and a normal exit.
const CASES: [(Cut, i32); 3] = [
    (Cut::Refused, 85),
    (Cut::Appended, 86),
    (Cut::Published, 87),
];

/// Refused exits after the scheduler consumed the busy append refusal and
/// the writer released its lock. Appended exits after the idempotent append
/// retry. Both Appended and Published exit before the scheduler receives
/// their successful completion. No producer shutdown flush is run.
fn produce(root: &Path) -> ! {
    let path = root.join("journal");
    fs::create_dir(&path).unwrap();
    let data = fs::read("registration").unwrap();
    let registration: PreparedRegistration = norito::decode_canonical(&data).unwrap();
    assert!(norito::to_bytes(&registration).unwrap() == data);
    assert_eq!(registration.expiry_height(), DEADLINE);
    let marker = fs::read_to_string("cut").unwrap();
    let (cut, code) = CASES
        .into_iter()
        .find(|(_, code)| code.to_string() == marker)
        .unwrap();
    let payer = AccountId::new(paid_config(&registration).genesis_key.public_key().clone());
    let step = Cell::new(0);
    exercise_paid_expiry(
        &registration,
        |config| reopen::start(&path, config),
        |state, published, id| {
            let phase = step.get();
            step.set(phase + 1);
            // Both original-pool and busy-writer refusals must precede append.
            let disk = state.exact_durable_block_count().unwrap();
            let expected = match phase {
                0 | 1 => (DEADLINE, false),
                2 => (RELEASE, false),
                3 => (RELEASE, true),
                _ => panic!("unexpected extra worker observation"),
            };
            assert_eq!((u64::try_from(disk).unwrap(), published), expected);
            let pool = state.ivm_execution_budget();
            assert_eq!(pool.peak_reserved_bytes(), pool.limit_bytes());
            if phase == 0 || CASES[phase - 1].0 != cut {
                return;
            }
            let frame = originals(&path, disk);
            fs::write(
                "tip",
                iroha_crypto::Hash::new(frame.last().unwrap()).as_ref(),
            )
            .unwrap();
            if published {
                let view = state.view();
                let settlement = SettlementId::new(payer.clone(), REFERENCE.parse().unwrap());
                let receipt = view.world().settlement_receipts().get(&settlement).unwrap();
                fs::write("receipt", norito::to_bytes(receipt).unwrap()).unwrap();
            }
            eprintln!(
                "Paid expiry child {cut:?} durable={disk} visible={} peak={} limit={}",
                state.committed_height(),
                pool.peak_reserved_bytes(),
                pool.limit_bytes()
            );
            assert_eq!(state.kura().store_root(), path);
            fs::write("payment", norito::to_bytes(&id).unwrap()).unwrap();
            fs::write("producer", std::process::id().to_le_bytes()).unwrap();
            std::process::exit(code);
        },
    );
    panic!("worker never reached the requested publication cut");
}

/// Take a read-only comparison copy before the first writable reopen. Never import it.
fn originals(path: &Path, count: usize) -> Vec<Vec<u8>> {
    let mut reader = BlockStore::open_read_only(Kura::canonical_storage_path(path)).unwrap();
    assert_eq!(
        reader.read_index_count().unwrap(),
        u64::try_from(count).unwrap()
    );
    let mut indices = vec![BlockIndex::default(); count];
    reader.read_block_indices(0, &mut indices).unwrap();
    indices
        .into_iter()
        .map(|index| {
            assert!(index.length > 0);
            reader
                .block_bytes(index.start, index.length)
                .unwrap()
                .to_vec()
        })
        .collect()
}

/// Run normal startup twice on the same physical journal. Every certified frame,
/// payment, fee, receipt and private lock cut must survive both starts unchanged.
fn check_restarts(root: &Path, registration: &PreparedRegistration, cut: Cut) {
    let path = root.join("journal");
    assert_eq!(path.canonicalize().unwrap(), path);
    let included = cut != Cut::Refused;
    let height = if included { RELEASE } else { DEADLINE };
    let count = usize::try_from(height).unwrap();
    let original = originals(&path, count);
    let digest = iroha_crypto::Hash::new(original.last().unwrap());
    assert_eq!(fs::read(root.join("tip")).unwrap(), digest.as_ref());
    let before = root.join("receipt");
    assert_eq!(before.try_exists().unwrap(), cut == Cut::Published);
    let payment = fs::read(root.join("payment")).unwrap();
    let id: HashOf<TransactionEntrypoint> = norito::decode_canonical(&payment).unwrap();
    assert_eq!(norito::to_bytes(&id).unwrap(), payment);
    let mut first = None;
    for _ in 0..2 {
        let config = paid_config(registration);
        let payer = AccountId::new(config.genesis_key.public_key().clone());
        let state = reopen::from_disk(&path, config, original.len());
        assert_eq!(state.kura().store_root(), path);
        assert_eq!(state.exact_durable_block_count().unwrap(), original.len());
        inspect_payment(&state, registration, &payer, id, included);
        let view = state.view();
        for (height, wire) in (1..=height).zip(&original) {
            let actual = committed_block(&view, height).unwrap();
            assert_eq!(actual.height(), height);
            assert!(
                actual.block().encode_wire().unwrap() == *wire,
                "changed frame at height {height}"
            );
            if height > 1 {
                let block = actual.block();
                assert_eq!(block.network_entrypoint_count(), 1);
                let input = block.network_entrypoint_at(0).unwrap();
                let result = block.network_execution_output_at(0).unwrap().1.result();
                assert!(result.is_ok());
                let fee = result.nexus_fee_receipt().expect("funded payment fee");
                fee.validate_for_network_input(input, height).unwrap();
                assert_eq!(fee.fee_asset_id, fee_asset());
                assert_eq!(fee.fee_amount, 1_u32.into());
                assert_eq!(fee.debit_source, FeeDebitSource::Account(payer.clone()));
                assert_eq!(fee.settlement, NexusFeeSettlementV1::Burn);
            }
        }
        if !included {
            assert!(view.latest_block_hash().is_some());
            assert_eq!(
                view.latest_block_hash(),
                Some(committed_block(&view, DEADLINE).unwrap().block_hash())
            );
            continue;
        }
        let tip = committed_block(&view, RELEASE).unwrap();
        let block = tip.block();
        assert_eq!(block.network_entrypoint_at(0).unwrap().hash(), id);
        let settlement = SettlementId::new(payer, REFERENCE.parse().unwrap());
        let receipt = view.world().settlement_receipts().get(&settlement).unwrap();
        assert_eq!(receipt.block_hash, tip.block_hash());
        let outcome = (
            tip.core_hash(),
            tip.result(),
            norito::to_bytes(receipt).unwrap(),
        );
        if cut == Cut::Published {
            assert_eq!(fs::read(&before).unwrap(), outcome.2);
        }
        if let Some(before) = &first {
            assert_eq!(&outcome, before);
        } else {
            first = Some(outcome);
        }
    }
    assert!(
        originals(&path, count) == original,
        "startup rewrote a durable frame"
    );
}

#[test]
fn paid_expiry_recovers_the_original_after_process_exit() {
    if let Some(marker) = env::var_os(CHILD) {
        let root = env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(root.file_name(), Some(marker.as_os_str()));
        produce(&root);
    }
    let registration = PreparedRegistration::new(DEADLINE);
    for (cut, code) in CASES {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let scratch = builder.prefix("iroha-paid-disk-").tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        fs::write(
            root.join("registration"),
            norito::to_bytes(&registration).unwrap(),
        )
        .unwrap();
        fs::write(root.join("cut"), code.to_string()).unwrap();
        // Keep the child's libtest headers and partial test line out of the
        // parent report. Retain diagnostics for an unexpected child exit.
        let stdout = root.join("child.stdout");
        let stderr = root.join("child.stderr");
        let mut producer = Command::new(env::current_exe().unwrap())
            .args([TEST, "--exact", "--test-threads=1", "--nocapture"])
            .current_dir(&root)
            .env(CHILD, root.file_name().unwrap())
            .env("TMPDIR", &root)
            .env("TEMP", &root)
            .env("TMP", &root)
            .stdout(fs::File::create_new(&stdout).unwrap())
            .stderr(fs::File::create_new(&stderr).unwrap())
            .spawn()
            .unwrap();
        assert_ne!(producer.id(), std::process::id());
        let pid = producer.id();
        let status = producer.wait().unwrap();
        let diagnostics = fs::read_to_string(stderr).unwrap();
        assert_eq!(
            status.code(),
            Some(code),
            "{cut:?} child output\n{}\n{diagnostics}",
            fs::read_to_string(stdout).unwrap(),
        );
        let mut markers = diagnostics
            .lines()
            .filter(|line| line.starts_with("Paid expiry child "));
        let marker = markers.next().expect("missing child boundary");
        assert!(marker.starts_with(&format!("Paid expiry child {cut:?} ")));
        assert!(markers.next().is_none());
        eprintln!("{marker}");
        assert_eq!(fs::read(root.join("producer")).unwrap(), pid.to_le_bytes());
        check_restarts(&root, &registration, cut);
        eprintln!("Paid expiry recovered {cut:?}, child {pid}, two strict reopens");
    }
}
