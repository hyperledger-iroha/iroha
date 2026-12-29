//! Executor migration cannot invalidate live escrow settlement authority.

use super::*;
use crate::executor::{Executor, executor_norito};
use crate::smartcontracts::Execute;
use iroha_data_model::escrow::{AssetEscrowKind, AssetEscrowRecord, AssetEscrowStatus, EscrowId};

fn escrow(status: AssetEscrowStatus) -> AssetEscrowRecord {
    let live = crate::runtime::obligations::is_live(status);
    AssetEscrowRecord {
        id: EscrowId(Hash::prehashed([0x91; 32])),
        seller: ALICE_ID.clone(),
        buyer: Some(BOB_ID.clone()),
        asset_definition: iroha_config::parameters::defaults::nexus::fees::fee_asset_id()
            .parse()
            .unwrap(),
        amount: Quantity::one(),
        custody: ALICE_ID.clone(),
        status,
        kind: if matches!(
            status,
            AssetEscrowStatus::Locked | AssetEscrowStatus::DrawnDown | AssetEscrowStatus::Expired
        ) {
            AssetEscrowKind::Lock
        } else {
            AssetEscrowKind::Marketplace
        },
        remaining_amount: if live {
            Quantity::one()
        } else {
            Quantity::zero()
        },
        release_authority: None,
        expires_at_ms: None,
        evidence_hashes: Vec::new(),
        conditions: Vec::new(),
        created_at_ms: 1,
        accepted_at_ms: None,
        payment_sent_at_ms: None,
        disputed_at_ms: None,
        closed_at_ms: (!live).then_some(2),
        resolution: None,
    }
}

fn with_escrow(status: AssetEscrowStatus, run: impl FnOnce(&mut StateTransaction<'_, '_>)) {
    let mut world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
    world.account_permissions.insert(
        ALICE_ID.clone(),
        BTreeSet::from([
            executor_permission::executor::CanUpgradeExecutor.into(),
            Permission::new("original_settlement_authority".into(), Json::new(())),
        ]),
    );
    let record = escrow(status);
    world.asset_escrows.insert(record.id, record);
    let state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        query::store::LiveQueryStore::start_test(),
        ChainId::from("executor-live-custody"),
    );
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, 3, 0));
    let mut tx = block.transaction();
    run(&mut tx);
}

fn replacement() -> data_model_executor::Executor {
    data_model_executor::Executor::new(IvmBytecode::from_compiled(generate_migration_program(&Ok(
        initial_executor_data_model_fallback(),
    ))))
}

#[test]
fn executor_upgrade_refuses_every_live_custody_state_before_migration() {
    for status in [
        AssetEscrowStatus::Open,
        AssetEscrowStatus::Accepted,
        AssetEscrowStatus::PaymentSent,
        AssetEscrowStatus::Disputed,
        AssetEscrowStatus::Locked,
    ] {
        with_escrow(status, |tx| {
            let permissions = tx.world.account_permissions.get(&ALICE_ID).unwrap().clone();
            let model = tx.world.executor_data_model.get().clone();
            let records: Vec<_> = tx
                .world
                .asset_escrows
                .iter()
                .map(|(id, value)| (*id, value.clone()))
                .collect();
            let before =
                executor_norito::to_bytes(tx.world.executor.get()).expect("executor encodes");
            let error = iroha_data_model::isi::Upgrade::executor(replacement())
                .execute(&ALICE_ID, tx)
                .unwrap_err();
            assert!(
                matches!(error, InstructionExecutionError::InvariantViolation(ref reason) if reason.contains("live obligations")),
                "{status:?}: {error:?}"
            );
            assert_eq!(
                executor_norito::to_bytes(tx.world.executor.get()).expect("executor encodes"),
                before
            );
            assert_eq!(tx.world.executor_data_model.get(), &model);
            assert_eq!(
                tx.world.account_permissions.get(&ALICE_ID),
                Some(&permissions)
            );
            assert_eq!(
                tx.world
                    .asset_escrows
                    .iter()
                    .map(|(id, value)| (*id, value.clone()))
                    .collect::<Vec<_>>(),
                records
            );
            assert!(!tx.is_execution_deferred());
        });
    }
}

#[test]
fn executor_upgrade_runs_only_after_every_custody_obligation_has_drained() {
    for status in [
        AssetEscrowStatus::Released,
        AssetEscrowStatus::Cancelled,
        AssetEscrowStatus::Resolved,
        AssetEscrowStatus::DrawnDown,
        AssetEscrowStatus::Expired,
    ] {
        with_escrow(status, |tx| {
            iroha_data_model::isi::Upgrade::executor(replacement())
                .execute(&ALICE_ID, tx)
                .expect("drained custody permits authorized migration");
            assert!(matches!(tx.world.executor.get(), Executor::UserProvided(_)));
            assert_eq!(
                tx.world
                    .asset_escrows
                    .get(&EscrowId(Hash::prehashed([0x91; 32])))
                    .unwrap()
                    .status,
                status
            );
        });
    }
}

#[test]
fn direct_and_identical_code_executor_migrations_cannot_bypass_live_custody() {
    with_escrow(AssetEscrowStatus::Locked, |tx| {
        let raw = replacement();
        let mut executor = Executor::UserProvided(LoadedExecutor::load(raw.clone()).unwrap());
        let before = executor_norito::to_bytes(&executor).expect("executor encodes");
        let model = tx.world.executor_data_model.get().clone();
        assert!(matches!(
            executor.migrate(raw, tx, &ALICE_ID),
            Err(ExecutorMigrationError::LiveCustody)
        ));
        assert_eq!(
            executor_norito::to_bytes(&executor).expect("executor encodes"),
            before
        );
        assert_eq!(tx.world.executor_data_model.get(), &model);
        let invalid = data_model_executor::Executor::new(IvmBytecode::from_compiled(Vec::new()));
        assert!(
            matches!(
                executor.migrate(invalid, tx, &ALICE_ID),
                Err(ExecutorMigrationError::LiveCustody)
            ),
            "custody is checked before loading untrusted replacement code"
        );
    });
}

#[test]
fn a_live_amx_participation_blocks_executor_migration() {
    use iroha_data_model::sumeragi_amx::{AmxBeginV1, AmxGlobalEntryV1, SumeragiAmxState};
    use iroha_model_base::topology::DataSpaceId;
    with_escrow(AssetEscrowStatus::Released, |tx| {
        let source = SumeragiAmxState {
            dataspaces: Vec::new(),
            transactions: vec![AmxGlobalEntryV1 {
                begin: AmxBeginV1 {
                    tx: [0x92; 32],
                    participants: vec![DataSpaceId::new(41), DataSpaceId::new(42)],
                    deadline: 10,
                    expires_at_ms: 1_000,
                },
                begun_at: 1,
                begun_time_ms: 1,
                original_cadence_ms: 100,
                yes: Vec::new(),
                decided: None,
            }],
        };
        *tx.world.sumeragi_amx.get_mut() = crate::sumeragi::amx::RetainedGlobalAmx::admit(
            &source,
            tx.pipeline_ivm_prepared_cache.execution_budget(),
        )
        .unwrap();
        let raw = replacement();
        let mut executor = Executor::UserProvided(LoadedExecutor::load(raw.clone()).unwrap());
        assert!(
            matches!(
                executor.migrate(raw, tx, &ALICE_ID),
                Err(ExecutorMigrationError::LiveCustody)
            ),
            "an undecided AMX transaction keeps the authorization it was admitted under"
        );
    });
}

const UPGRADE_REJECTION_CHILD: &str = "IROHA_UPGRADE_REJECTION_CHILD";

/// Execute an authorized upgrade whose bytecode does not load and return the
/// committed rejection text and the hash of the transaction result that the
/// block's result root covers.
fn rejected_upgrade_result() -> (
    String,
    HashOf<iroha_data_model::transaction::TransactionResult>,
) {
    let mut world = World::with([], [Account::new(ALICE_ID.clone()).build(&ALICE_ID)], []);
    world.account_permissions.insert(
        ALICE_ID.clone(),
        BTreeSet::from([executor_permission::executor::CanUpgradeExecutor.into()]),
    );
    let state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        query::store::LiveQueryStore::start_test(),
        ChainId::from("executor-upgrade-rejection"),
    );
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, 3, 0));
    let mut tx = block.transaction();
    let malformed = data_model_executor::Executor::new(IvmBytecode::from_compiled(vec![
        0xde, 0xad, 0xbe, 0xef,
    ]));
    let error = iroha_data_model::isi::Upgrade::executor(malformed)
        .execute(&ALICE_ID, &mut tx)
        .unwrap_err();
    let InstructionExecutionError::InvalidParameter(
        iroha_data_model::isi::error::InvalidParameterError::SmartContract(ref text),
    ) = error
    else {
        panic!("a malformed replacement must be a smart-contract parameter rejection: {error:?}");
    };
    let text = text.clone();
    let result = iroha_data_model::transaction::TransactionResult::new(Err(
        iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
            ValidationFail::InstructionFailed(error),
        ),
    ));
    (text, result.hash())
}

/// The committed rejection of a failed executor migration must not depend on the
/// node's environment or on where its source was built. `std::backtrace` reads
/// `RUST_BACKTRACE` once per process, so each setting runs in its own child.
#[test]
fn executor_upgrade_rejection_is_independent_of_environment_and_source_location() {
    if std::env::var_os(UPGRADE_REJECTION_CHILD).is_some() {
        let (text, hash) = rejected_upgrade_result();
        println!("UPGRADE-REJECTION {hash} {}", hex::encode(text.as_bytes()));
        return;
    }
    let run = |backtrace: Option<&str>| -> (String, String) {
        let mut command = std::process::Command::new(std::env::current_exe().expect("test binary"));
        command
            .args([
                "--exact",
                "executor::tests::custody_upgrade::executor_upgrade_rejection_is_independent_of_environment_and_source_location",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(UPGRADE_REJECTION_CHILD, "1")
            .env_remove("RUST_LIB_BACKTRACE")
            .env_remove("RUST_BACKTRACE");
        if let Some(value) = backtrace {
            command.env("RUST_BACKTRACE", value);
        }
        let output = command.output().expect("child runs");
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8(output.stdout).expect("utf-8");
        // The harness prints the test name on the same line before the report.
        let line = stdout
            .lines()
            .find_map(|line| {
                line.split_once("UPGRADE-REJECTION ")
                    .map(|(_, report)| report)
            })
            .unwrap_or_else(|| panic!("child reported no rejection: {stdout}"));
        let (hash, text) = line.split_once(' ').expect("hash and text");
        (
            hash.to_owned(),
            String::from_utf8(hex::decode(text).expect("hex")).expect("utf-8"),
        )
    };
    let (quiet_hash, quiet) = run(None);
    let (traced_hash, traced) = run(Some("1"));
    assert_eq!(
        (quiet_hash.as_str(), quiet.as_str()),
        (traced_hash.as_str(), traced.as_str()),
        "RUST_BACKTRACE changed the committed rejection"
    );
    for part in ["Location", "world.rs", "backtrace", "Caused by"] {
        assert!(
            !quiet.contains(part),
            "{part:?} in the committed rejection: {quiet:?}"
        );
    }
    assert!(quiet.starts_with("Migration failed: "), "{quiet:?}");
}
