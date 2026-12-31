//! Crate-wide fixtures shared by unit tests.

pub(crate) mod archive;

/// How long a test waits for something that must happen before it reports a hang.
///
/// The wait only separates "late" from "never": it is not a performance bound, so a loaded
/// host must not reach it. Assert a bound the code promises with a controlled clock instead.
pub(crate) const HANG_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// How long a test keeps a lock or a worker held if nobody releases it.
///
/// It exceeds [`HANG_LIMIT`], so an observer that wrongly waits for the holder reports the
/// hang before the holder lets go.
pub(crate) const HOLD_LIMIT: std::time::Duration = std::time::Duration::from_secs(300);

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{NetworkId, block::BlockHeader};

/// Read exactly the observed bytes of a fixture file and check for substitution or growth.
/// An EOF probe on a zero-length Kura lock would trip Windows mandatory byte-range locking.
pub(crate) fn read_fixture_extent(
    path: &std::path::Path,
    metadata: &iroha_fs::FileMetadata,
) -> Vec<u8> {
    use std::io::Read as _;

    assert!(
        metadata.is_file(),
        "expected regular file {}",
        path.display()
    );
    let mut original = std::fs::File::open(path).unwrap();
    let held = iroha_fs::FileMetadata::of(&original).unwrap();
    assert_eq!(held.identity(), metadata.identity());
    let mut bytes = vec![0; usize::try_from(held.len()).unwrap()];
    original
        .read_exact(&mut bytes)
        .unwrap_or_else(|error| panic!("snapshot {}: {error}", path.display()));
    let after = iroha_fs::FileMetadata::of(&original).unwrap();
    let named = iroha_fs::FileMetadata::symlink_metadata(path).unwrap();
    for observed in [metadata, &after, &named] {
        assert_eq!(observed.identity(), held.identity());
        assert_eq!(observed.links(), held.links());
        assert_eq!(observed.len(), held.len());
        assert_eq!(observed.modified().unwrap(), held.modified().unwrap());
    }
    bytes
}

/// The forgery input of `specs/account_id_commitment.md` section 4 for `victim`: the same
/// payload, so the victim's authority, with the attacker's single-key witness and the attacker's
/// signature over the payload hash.
///
/// No builder makes it, because every builder attaches a witness that binds. It reaches a node
/// decoded, so it is decoded here: from the victim's JSON with the witness replaced by the one
/// the attacker's own transaction carries, then re-signed by the attacker.
pub fn forged_witness_transaction(
    victim: &iroha_data_model::transaction::SignedTransaction,
    attacker: &iroha_crypto::KeyPair,
) -> iroha_data_model::transaction::SignedTransaction {
    use iroha_data_model::transaction::{
        SignedTransaction, TransactionBuilder, signed::TransactionSignature,
    };
    // The witness does not depend on the network, so a genesis victim gets a synthetic one.
    let own = TransactionBuilder::new(
        victim
            .network_id()
            .copied()
            .unwrap_or_else(|| synthetic_network_id("forged witness")),
        iroha_data_model::account::AccountId::new(attacker.public_key().clone()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .sign(attacker.private_key());
    let witness = norito::json::to_value(&own)
        .expect("the attacker's transaction JSON")
        .as_object()
        .and_then(|fields| fields.get("authority_witness").cloned())
        .expect("a signed transaction carries its witness");
    let mut fields = norito::json::to_value(victim).expect("the victim's transaction JSON");
    fields
        .as_object_mut()
        .expect("signed transaction object")
        .insert("authority_witness".to_owned(), witness);
    let mut forged: SignedTransaction =
        norito::json::from_value(fields).expect("decoding does not check the binding");
    let signature = iroha_crypto::SignatureOf::try_new(attacker.private_key(), forged.payload())
        .expect("the attacker signs the victim's payload");
    forged.set_signature(TransactionSignature(signature));
    forged
}

/// `signed` with its witness replaced by the single-key witness `key_text`, a key in the
/// `PublicKey` multihash spelling that need not be well formed, and its signature kept.
///
/// A malformed witness reaches a node only decoded, and no builder makes one; the JSON decoder
/// reads the key's algorithm and bytes and leaves its structure to step W3
/// (`specs/account_id_commitment.md` section 5.3).
pub fn with_single_witness_text(
    signed: &iroha_data_model::transaction::SignedTransaction,
    key_text: &str,
) -> iroha_data_model::transaction::SignedTransaction {
    let mut witness = norito::json::Map::new();
    witness.insert("kind".to_owned(), norito::json!("Single"));
    witness.insert("payload".to_owned(), norito::json!(key_text));
    let mut fields = norito::json::to_value(signed).expect("the transaction JSON");
    fields
        .as_object_mut()
        .expect("signed transaction object")
        .insert(
            "authority_witness".to_owned(),
            norito::json::Value::Object(witness),
        );
    norito::json::from_value(fields).expect("decoding leaves the witness structure to W3")
}

/// Two real step W3 refusals with different diagnostics: an honest transaction's witness
/// replaced by a one-byte Ed25519 key, and by a secp256k1 key with an uncompressed prefix.
pub fn malformed_witness_errors()
-> [iroha_data_model::transaction::signed::TransactionSignatureError; 2] {
    use iroha_data_model::transaction::{FeePaymentIntent, TransactionBuilder};
    let keys = iroha_crypto::KeyPair::random_with_algorithm(iroha_crypto::Algorithm::Ed25519);
    let honest = TransactionBuilder::new(
        synthetic_network_id("malformed witness errors"),
        iroha_data_model::account::AccountId::new(keys.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .sign(keys.private_key());
    ["ed0101AA".to_owned(), format!("e70121{}{}", "04", "11".repeat(32))].map(|key_text| {
        match with_single_witness_text(&honest, &key_text).bound_authority_witness() {
            Err(
                error @ iroha_data_model::transaction::signed::TransactionSignatureError::MalformedAuthorityWitness(_),
            ) => error,
            other => panic!("{key_text}: a malformed witness is refused at step W3: {other:?}"),
        }
    })
}

/// Build a deterministic exact network identity for protocol fixtures.
pub fn synthetic_network_id(seed: &str) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
        seed.as_bytes(),
    )))
}

/// Pre-admit one waiter node from the fixture's original finite pool.
///
/// Call before saturating that pool or acquiring the physical guard whose release
/// is observed. This helper allocates no fallback pool and preserves pool identity.
pub fn release_registration(
    budget: &iroha_allocation::AllocationBudget,
) -> iroha_allocation::release::ReleaseRegistration {
    use iroha_allocation::release::ReleaseRegistration;
    let mut reservation = budget
        .try_reserve(ReleaseRegistration::allocation_layout())
        .expect("original fixture pool admits its waiter before contention");
    let registration = ReleaseRegistration::from_reservation(&mut reservation)
        .expect("the original reservation funds the complete waiter node");
    assert!(registration.belongs_to(budget));
    registration
}

/// Exercise a collector pass between a fixture's baseline and its exact refund check.
///
/// Each test owns its State pool. The process also has a shared epoch collector
/// that can refund retired setup generations to that pool on any test thread.
pub(crate) fn exercise_fixture_reclamation() {
    crossbeam_epoch::pin().flush();
    std::thread::spawn(|| {
        for _ in 0..256 {
            crossbeam_epoch::pin().flush();
        }
    })
    .join()
    .expect("run the concurrent fixture collector");
}

/// Launch bound for one disposable Core test child on macOS.
///
/// The unoptimized Core test image spans about 2 GiB and nearly fills the
/// addresses below the dyld shared region. When the random slide of a launch
/// leaves the image end just below that region, the OS refuses the launch with
/// ESRCH before a child exists. At worst this is about one launch in twelve,
/// and every launch draws a new slide.
#[cfg(target_os = "macos")]
const MAX_TEST_CHILD_LAUNCHES: usize = 8;

/// Start a disposable Core test child. On macOS launch again, up to
/// `MAX_TEST_CHILD_LAUNCHES` in total, while the OS refuses with ESRCH.
/// Never retry another error, a wait, a child exit or a failed test assertion.
pub(crate) fn spawn_test_child(
    mut spawn: impl FnMut() -> std::io::Result<std::process::Child>,
) -> std::io::Result<std::process::Child> {
    #[cfg(target_os = "macos")]
    for launch in 1..MAX_TEST_CHILD_LAUNCHES {
        match spawn() {
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => {
                eprintln!("Core test child launch {launch} returned ESRCH on macOS, retrying");
            }
            started_or_failed => return started_or_failed,
        }
    }
    spawn()
}

/// Run one disposable Core test child to its end and collect its output.
pub(crate) fn test_child_output(
    command: &mut std::process::Command,
) -> std::io::Result<std::process::Output> {
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    spawn_test_child(|| command.spawn())?.wait_with_output()
}

/// Run one exact test in this harness with private process-wide globals.
///
/// Returns `true` in the parent after the child completes exactly once, and
/// `false` in the child so the caller executes its original assertions.
pub fn run_in_isolated_harness(exact: &str) -> bool {
    const CHILD: &str = "IROHA_CORE_ISOLATED_UNIT_TEST_CHILD";
    if std::env::var_os(CHILD).as_deref() == Some(std::ffi::OsStr::new(exact)) {
        return false;
    }
    let status_dir = tempfile::tempdir().expect("create isolated test status directory");
    let status_path = status_dir.path().join("libtest.log");
    let mut command = std::process::Command::new(
        std::env::current_exe().expect("resolve Core unit-test executable"),
    );
    command
        .arg(exact)
        .args(["--exact", "--nocapture", "--test-threads=1"])
        .arg("--logfile")
        .arg(&status_path)
        .env(CHILD, exact);
    let output = test_child_output(&mut command).expect("run exact isolated test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "{exact} failed in its isolated harness\nstdout:\n{}\nstderr:\n{}",
        isolated_harness_diagnostic(&stdout),
        isolated_harness_diagnostic(&stderr),
    );
    // --nocapture permits ordinary child output between libtest's name and result.
    // The separate status stream retains the exact terminal identity without interleaving.
    let status = std::fs::read_to_string(&status_path).expect("read isolated test terminal status");
    let mut summaries = stdout
        .lines()
        .filter(|line| line.starts_with("test result:"));
    let summary = summaries.next();
    assert!(
        status == format!("ok {exact}\n")
            && summary.is_some_and(|line| line
                .starts_with("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; "))
            && summaries.next().is_none(),
        "{exact} did not complete exactly once\nstatus:\n{}\nstdout:\n{}\nstderr:\n{}",
        isolated_harness_diagnostic(&status),
        isolated_harness_diagnostic(&stdout),
        isolated_harness_diagnostic(&stderr),
    );
    true
}

// Child diagnostics cannot introduce another top-level libtest inventory into
// the parent's report. Keep every original message under a visible line prefix.
fn isolated_harness_diagnostic(output: &str) -> String {
    use std::fmt::Write as _;
    let mut diagnostic = String::new();
    for line in output.lines() {
        writeln!(diagnostic, "  | {line}").expect("write child diagnostics to String");
    }
    diagnostic
}

/// Produce the complete original AXT fixture after transient local contention.
///
/// Only the typed busy result is retried. Semantic, resource and verification
/// failures remain immediate test failures, and the request never changes.
pub fn prove_axt_bound_batch_when_available(
    batch: &fastpq_prover::TransitionBatch,
    binding: &iroha_data_model::nexus::AxtFastpqBinding,
) -> Vec<u8> {
    let limits = fastpq_prover::offline_compact::ProvingLimits::default().private_smt;
    // Each transition updates one participant. Fund even the all-distinct
    // tree for this batch, and reuse that same finite pool on contention.
    let updates = batch.transitions.len();
    let tree_bytes = limits
        .allocation_bytes(updates, updates)
        .expect("the maintained fixture tree policy fits");
    prove_axt_bound_batch_with_tree_bytes(batch, binding, tree_bytes)
}

/// Prove a fixture under its original tree budget, even across producer contention.
pub(crate) fn prove_axt_bound_batch_with_tree_bytes(
    batch: &fastpq_prover::TransitionBatch,
    binding: &iroha_data_model::nexus::AxtFastpqBinding,
    tree_bytes: usize,
) -> Vec<u8> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // The limit covers only producers that do not take turns here.
    axt_fixture_proof_in_turn(
        &TURN,
        tree_bytes,
        std::time::Duration::from_hours(2),
        |budget, reservation| {
            fastpq_prover::prove_axt_bound_batch(batch, binding, budget, reservation)
        },
    )
    .expect("produce and self-verify the canonical masked AXT artifact")
}

/// Queue one fixture behind the others of this process, then produce it.
///
/// A full libtest run queues many multi-minute debug proofs on one process-wide
/// permit, and the length of that queue depends on the host. Waiting for a turn
/// is therefore unlimited: every fixture ahead of this one is making progress.
fn axt_fixture_proof_in_turn(
    turn: &std::sync::Mutex<()>,
    tree_bytes: usize,
    wait_limit: std::time::Duration,
    produce: impl FnMut(
        &iroha_allocation::AllocationBudget,
        &mut iroha_allocation::AllocationReservation,
    ) -> fastpq_prover::Result<Vec<u8>>,
) -> fastpq_prover::Result<Vec<u8>> {
    // The lock protects no state, so a fixture that panicked leaves it usable.
    let _turn = turn
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    try_axt_fixture_proof(tree_bytes, wait_limit, produce)
}

fn try_axt_fixture_proof(
    tree_bytes: usize,
    wait_limit: std::time::Duration,
    mut produce: impl FnMut(
        &iroha_allocation::AllocationBudget,
        &mut iroha_allocation::AllocationReservation,
    ) -> fastpq_prover::Result<Vec<u8>>,
) -> fastpq_prover::Result<Vec<u8>> {
    use std::time::{Duration, Instant};

    let budget = iroha_allocation::AllocationBudget::new(tree_bytes);
    let start = Instant::now();
    let mut delay = Duration::from_millis(10);
    loop {
        let mut reservation = budget
            .try_reserve_bytes(tree_bytes)
            .expect("the original fixture pool is reusable after contention");
        let result = produce(&budget, &mut reservation);
        drop(reservation);
        assert_eq!(
            budget.reserved_bytes(),
            0,
            "private tree backing was released"
        );
        if !matches!(result, Err(fastpq_prover::Error::ProducerBusy)) {
            return result;
        }
        // Busy is the process-wide producer permit. Bound only the wait for
        // it, never the work of a producer that actually acquired it.
        let remaining = wait_limit.saturating_sub(start.elapsed());
        if remaining <= delay {
            return result;
        }
        std::thread::sleep(delay);
        delay = (delay * 2).min(Duration::from_secs(1));
    }
}

mod tests {
    use super::synthetic_network_id;

    #[test]
    fn axt_fixture_retries_only_busy_and_restores_the_same_tree_budget() {
        use fastpq_prover::Error;
        use std::time::Duration;

        let mut calls = 0;
        let result =
            super::try_axt_fixture_proof(64, Duration::from_secs(60), |budget, reservation| {
                calls += 1;
                assert_eq!(budget.reserved_bytes(), 64);
                assert_eq!(reservation.remaining_bytes(), 64);
                assert!(reservation.belongs_to(budget));
                let _taken = reservation.try_partition_bytes(32).unwrap();
                match calls {
                    1 => Err(Error::ProducerBusy),
                    2 => Err(Error::AllocationForeignPool),
                    _ => panic!("a non-busy failure must not be retried"),
                }
            });
        assert!(matches!(result, Err(Error::AllocationForeignPool)));
        assert_eq!(calls, 2);
        let result = super::try_axt_fixture_proof(64, Duration::ZERO, |_, _| {
            calls += 1;
            Err(Error::ProducerBusy)
        });
        assert!(matches!(result, Err(Error::ProducerBusy)));
        assert_eq!(calls, 3);
    }

    #[test]
    fn axt_fixtures_produce_one_at_a_time_and_survive_a_failed_turn() {
        use fastpq_prover::Error;
        use std::{
            sync::{
                Mutex,
                atomic::{AtomicBool, Ordering},
            },
            time::Duration,
        };

        let turn = Mutex::new(());
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            super::axt_fixture_proof_in_turn(&turn, 64, Duration::ZERO, |_, _| {
                panic!("a fixture fails in its turn")
            })
        }));
        assert!(failed.is_err());

        // Each fixture reports the permit busy if it overlaps another one, and
        // the zero limit turns the first such report into a failure.
        let permit = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let fixtures: Vec<_> = (0..4_u8)
                .map(|id| {
                    let (turn, permit) = (&turn, &permit);
                    scope.spawn(move || {
                        super::axt_fixture_proof_in_turn(turn, 64, Duration::ZERO, |_, _| {
                            assert!(turn.try_lock().is_err(), "the turn is held");
                            if permit.swap(true, Ordering::SeqCst) {
                                return Err(Error::ProducerBusy);
                            }
                            std::thread::yield_now();
                            permit.store(false, Ordering::SeqCst);
                            Ok(vec![id])
                        })
                    })
                })
                .collect();
            for (id, fixture) in (0..4_u8).zip(fixtures) {
                let proof = fixture.join().expect("fixture thread");
                assert_eq!(proof.expect("the fixture had its turn"), [id]);
            }
        });
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn disposable_test_spawn_bounds_launches_and_retries_only_esrch() {
        for (code, expected_calls) in [
            (libc::ESRCH, super::MAX_TEST_CHILD_LAUNCHES),
            (libc::ENOENT, 1),
            (libc::EACCES, 1),
        ] {
            let mut calls = 0;
            let error = super::spawn_test_child(|| {
                calls += 1;
                Err(std::io::Error::from_raw_os_error(code))
            })
            .expect_err("persistent spawn errors must reach the original test");
            assert_eq!(calls, expected_calls);
            assert_eq!(error.raw_os_error(), Some(code));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn disposable_test_spawn_returns_the_first_started_child_even_on_failure() {
        // Two refusals in a row are ordinary: at worst about one child in 144.
        for refused in [0, 1, 2, super::MAX_TEST_CHILD_LAUNCHES - 1] {
            let mut calls = 0;
            let mut child = super::spawn_test_child(|| {
                calls += 1;
                if calls <= refused {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                std::process::Command::new("/usr/bin/false").spawn()
            })
            .expect("start the failing child");
            assert!(!child.wait().expect("collect failure").success());
            assert_eq!(calls, refused + 1);
        }
    }

    #[test]
    fn isolated_child_failure_preserves_cause_without_duplicate_libtest_records() {
        const EXACT: &str = "unit_test_support::tests::isolated_child_failure_preserves_cause_without_duplicate_libtest_records";
        const CAUSE: &str = "original isolated diagnostic failure";
        if std::env::var_os("IROHA_CORE_ISOLATED_UNIT_TEST_CHILD").as_deref()
            == Some(std::ffi::OsStr::new(EXACT))
        {
            panic!("{CAUSE}");
        }
        let failure = std::panic::catch_unwind(|| super::run_in_isolated_harness(EXACT))
            .expect_err("the real failing child must fail its parent boundary");
        let message = failure
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| failure.downcast_ref::<&str>().copied())
            .expect("the original harness failure has a textual diagnostic");
        assert!(message.contains(CAUSE));
        assert!(message.contains(&format!("  | test {EXACT} ...")));
        assert!(message.contains("  | test result: FAILED. 0 passed; 1 failed;"));
        assert!(message.contains("  | running 1 test"));
        assert!(message.lines().all(|line| {
            !line.starts_with("running ")
                && !line.starts_with("test ")
                && !line.starts_with("test result:")
        }));
    }

    #[test]
    fn isolated_child_stdout_preserves_exact_terminal_result() {
        const EXACT: &str =
            "unit_test_support::tests::isolated_child_stdout_preserves_exact_terminal_result";
        if super::run_in_isolated_harness(EXACT) {
            return;
        }
        std::io::Write::write_all(
            &mut std::io::stdout(),
            b"ordinary child stdout interleaves with the libtest name and result\n",
        )
        .expect("write actual isolated child stdout");
    }

    #[test]
    fn isolated_child_empty_selection_is_refused() {
        const MISSING: &str =
            "unit_test_support::tests::missing_isolated_child_for_completion_check";
        let failure = std::panic::catch_unwind(|| super::run_in_isolated_harness(MISSING))
            .expect_err("a successful zero-test child must not qualify the requested test");
        let message = failure
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| failure.downcast_ref::<&str>().copied())
            .expect("the original harness failure has a textual diagnostic");
        assert!(message.contains("did not complete exactly once"));
        assert!(message.contains("  | test result: ok. 0 passed; 0 failed;"));
        assert!(message.lines().all(|line| {
            !line.starts_with("running ")
                && !line.starts_with("test ")
                && !line.starts_with("test result:")
        }));
    }

    #[test]
    fn synthetic_network_id_is_deterministic_per_seed() {
        assert_eq!(synthetic_network_id("a"), synthetic_network_id("a"));
        assert_ne!(synthetic_network_id("a"), synthetic_network_id("b"));
    }
}
