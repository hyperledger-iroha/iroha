//! A trial against the ordinary executor, on a certified test chain.
//!
//! The State of the cut fixture was not built to execute a block. So the execution is tested
//! where the ordinary executor can certify the same block afterwards. The parent from the archive
//! is tested in `../tests.rs` and in `certified_chain/taira_cut/tests.rs`.

use super::super::tests::{chain, chain_with, files, input_refused, key, lane, lanes, log};
use super::*;
use crate::{
    state::{World, WorldBlock},
    sumeragi::{
        finality::build_proof,
        test_chain::{CertifiedTestChain, Signers},
    },
};
use iroha_data_model::{
    Level, NetworkId,
    account::{MultisigMember, MultisigPolicy},
    events::data::prelude::{AccountEventFilter, DataEventFilter},
    isi::{InstructionBox, Log, Register, SetKeyValue},
    parameter::{Parameter, system::SumeragiParameters},
    runtime::definition::{RestrictionEntryV1, RestrictionV1},
    smart_contract::{ContractAddress, ContractArtifactId, manifest::ContractManifest},
    sumeragi_lanes::{SumeragiFixedLane, SumeragiLanePolicy, SumeragiLaneRoute},
    trigger::{
        Trigger,
        action::{Action, Repeats},
    },
};
use iroha_executor_data_model::isi::multisig::{
    DEFAULT_MULTISIG_TTL_MS, MultisigRegister, MultisigSpec,
};
use iroha_model_base::topology::DataSpaceId;
use iroha_primitives::json::Json;
use std::{
    collections::BTreeMap,
    num::{NonZeroU64, NonZeroUsize},
    path::Path,
};

const TIME_MS: u64 = 30_000;

/// The archive for context records in the store of `chain`, with this limit for one record.
fn contexts(chain: &CertifiedTestChain, maximum: NonZeroUsize) -> NativeContextArchive {
    NativeContextArchive::open(chain.kura(), chain.state().ivm_execution_budget(), maximum).unwrap()
}

fn trial_on(
    chain: &CertifiedTestChain,
    parent: &SignedBlock,
    transactions: Vec<SignedTransaction>,
    time_ms: u64,
) -> Result<TairaCutTrial, NodeError> {
    let contexts = contexts(chain, chain.kura().native_context_archive_max_bytes());
    timed_trial(chain, &contexts, parent, transactions, time_ms).map(|(made, _)| made)
}

fn timed_trial(
    chain: &CertifiedTestChain,
    contexts: &NativeContextArchive,
    parent: &SignedBlock,
    transactions: Vec<SignedTransaction>,
    time_ms: u64,
) -> Result<(TairaCutTrial, Duration), NodeError> {
    let height = parent.header().height().get();
    let proof = build_proof(&chain.state().view(), height).unwrap();
    Unvoted {
        state: chain.state(),
        contexts,
        crypto: &BlsCrypto::new(),
        instance: chain.instance(),
        root_scope: chain.root_scope(),
        genesis_account: chain.genesis_account(),
        consensus_mode: ConsensusMode::Permissioned,
        // The parent is a current block here, so it brings its own certificate.
        certified: None,
        proof_sha256: proof_digest(&proof).unwrap(),
    }
    .run(parent, transactions, time_ms)
}

fn trial(
    chain: &CertifiedTestChain,
    transactions: Vec<SignedTransaction>,
    time_ms: u64,
) -> Result<TairaCutTrial, NodeError> {
    let parent = chain.committed(chain.height());
    trial_on(chain, parent.block(), transactions, time_ms)
}

/// The complete State and every file of the store.
fn observe(chain: &CertifiedTestChain) -> (String, BTreeMap<PathBuf, Vec<u8>>) {
    let state: &State = chain.state();
    (
        norito::json::to_json(state).unwrap(),
        files(&chain.kura().store_root()),
    )
}

#[test]
fn two_trials_give_the_values_that_the_executor_certifies_and_change_nothing() {
    let mut chain = chain();
    let transactions = vec![
        log(&chain, &key(1), TIME_MS - 1),
        log(&chain, &key(2), TIME_MS - 2),
    ];
    let before = observe(&chain);
    let first = trial(&chain, transactions.clone(), TIME_MS).unwrap();
    let second = trial(&chain, transactions.clone(), TIME_MS).unwrap();
    assert_eq!(first, second);
    assert!(observe(&chain) == before, "a trial changed State or store");
    // The unknown account is rejected inside a valid block, with a reason.
    assert_eq!(first.rejected.len(), 1);
    assert_eq!(first.rejected[0].0, 1);
    assert!(!first.rejected[0].1.is_empty());

    // The ordinary executor certifies the same block with the same result.
    assert_eq!(chain.commit_at(TIME_MS, transactions), [true, false]);
    let committed = chain.committed(4);
    assert_eq!(first.block, committed.block_hash());
    assert_eq!(first.result, committed.result().0);
    let execution = &committed.commitment().execution;
    assert_eq!(
        first.parent_world_state_root,
        execution.parent_world_state_root
    );
    assert_eq!(first.world_state_root, execution.world_state_root);
}

/// A seat makes the context record of a block before its vote. If the record is above the limit,
/// the seat stops there, and at A+2 that would leave A+1 final alone.
#[test]
fn a_context_record_above_its_limit_is_refused() {
    let mut chain = chain();
    let transactions = vec![
        log(&chain, &key(1), TIME_MS - 1),
        log(&chain, &key(1), TIME_MS - 2),
    ];
    let before = observe(&chain);
    let parent = chain.committed(3);
    let small = contexts(&chain, NonZeroUsize::MIN);
    // The trial of A+1, and the one with both transactions, which stands for A+2.
    for count in [1, 2] {
        input_refused(
            timed_trial(
                &chain,
                &small,
                parent.block(),
                transactions[..count].to_vec(),
                TIME_MS,
            ),
            "the trial of A+1 is refused: the context record of the block cannot be made: native \
             context archive record exceeds 1 bytes",
        );
    }
    assert!(
        observe(&chain) == before,
        "a refusal changed State or store"
    );
    trial(&chain, transactions.clone(), TIME_MS).unwrap();
    assert_eq!(chain.commit_at(TIME_MS, transactions), [true, true]);
}

/// The trial makes the record of its block and drops it. The executor writes one with the same
/// name when it applies the block.
#[test]
fn a_trial_publishes_no_record_and_tells_the_time_for_it() {
    let mut chain = chain();
    let transactions = vec![log(&chain, &key(1), TIME_MS - 1)];
    let contexts = contexts(&chain, chain.kura().native_context_archive_max_bytes());
    let parent = chain.committed(3);
    let started = Instant::now();
    let (made, recording) = timed_trial(
        &chain,
        &contexts,
        parent.block(),
        transactions.clone(),
        TIME_MS,
    )
    .unwrap();
    assert!(Duration::ZERO < recording && recording < started.elapsed());

    let hash: &[u8; 32] = made.block.as_ref();
    let name = format!("{:020}-{}", 4, hex::encode(hash));
    // A staged file, the intents and the FASTPQ source have the same name with other endings.
    let records = |chain: &CertifiedTestChain| {
        files(&chain.kura().store_root())
            .into_keys()
            .filter(|path| path.to_string_lossy().contains(&name))
            .collect::<Vec<_>>()
    };
    assert_eq!(records(&chain), Vec::<PathBuf>::new());
    assert_eq!(chain.commit_at(TIME_MS, transactions), [true]);
    let written = records(&chain);
    let record = Path::new("native-contexts").join(format!("{name}.nrt"));
    assert!(
        written.iter().any(|path| path.ends_with(&record)),
        "{written:?}"
    );
}

/// Another input gives another value, so equal values mean equal inputs.
#[test]
fn a_trial_depends_on_its_transactions_and_on_its_time() {
    let chain = chain();
    let one = log(&chain, &key(1), TIME_MS - 1);
    let two = log(&chain, &key(1), TIME_MS - 2);
    let first = trial(&chain, vec![one.clone(), two.clone()], TIME_MS).unwrap();
    let turned = trial(&chain, vec![two, one.clone()], TIME_MS).unwrap();
    assert_ne!(first.block, turned.block);
    assert_ne!(first.result, turned.result);
    let alone = trial(&chain, vec![one.clone()], TIME_MS).unwrap();
    let later = trial(&chain, vec![one], TIME_MS + 1).unwrap();
    assert_ne!(alone.block, later.block);
    assert_ne!(alone.result, later.result);
}

/// Two honest seats can hold different valid certificates of one block, and the next block
/// carries one of them. So the trial names the proof file, and one file serves all seats.
#[test]
fn another_certificate_of_the_parent_changes_the_trial_and_the_proof_digest() {
    let [first, second, third] =
        [Signers::Quorum, Signers::LastThree, Signers::Quorum].map(chain_with);
    let transactions = vec![log(&first, &key(1), TIME_MS - 1)];
    let made = |chain: &CertifiedTestChain| {
        let state: &State = chain.state();
        let world = norito::json::to_json(&state.world).unwrap();
        (world, trial(chain, transactions.clone(), TIME_MS).unwrap())
    };
    let (parent, other) = (first.committed(3), second.committed(3));
    assert_eq!(parent.block_hash(), other.block_hash());
    assert_eq!(parent.result(), other.result());
    let ((world, one), (other_world, two)) = (made(&first), made(&second));
    assert!(world == other_world, "both seats have the same World");
    assert_ne!(one.proof_sha256, two.proof_sha256);
    assert_ne!(one.block, two.block);
    assert_ne!(one.result, two.result);
    // The State before the block does not know the certificate. This value tells "another proof
    // file" from "another State".
    assert_eq!(one.parent_world_state_root, two.parent_world_state_root);
    // The same certificate gives another seat equal values.
    assert_eq!(made(&third), (world, one));
}

#[test]
fn the_proof_digest_is_the_sha256_of_the_proof_file() {
    let chain = chain();
    assert_proof_digests(|height| build_proof(&chain.state().view(), height).unwrap());
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn archived_proof_digests_match_the_original_proof_files() {
    let archive = crate::kura::taira_fixture::ArchiveFixture::new();
    assert_proof_digests(|height| archive.proof(height).clone());
}

/// The digest is the one that an operator computes over the file.
fn assert_proof_digests(proof_at: impl Fn(u64) -> SumeragiFinalityProof) {
    let dir = tempfile::tempdir().unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for height in 1..=3 {
        let proof = proof_at(height);
        let file = dir.path().join(format!("{height}.norito"));
        std::fs::write(&file, norito::encode_canonical(&proof).unwrap()).unwrap();
        let expected: [u8; 32] = Sha256::digest(std::fs::read(&file).unwrap()).into();
        assert_eq!(proof_digest(&proof).unwrap(), expected);
        assert!(seen.insert(expected), "every proof has a digest of its own");
    }
}

#[test]
fn a_block_time_below_the_floor_is_refused_and_not_moved() {
    let chain = chain();
    let before = observe(&chain);
    // The youngest transaction sets the floor.
    input_refused(
        trial(&chain, vec![log(&chain, &key(1), TIME_MS - 1)], TIME_MS - 1),
        "the earliest possible block time is 30000 ms, not the agreed 29999 ms",
    );
    // An old transaction leaves the parent and one block interval as the floor.
    let parent = chain.committed(3).block_time_ms();
    input_refused(
        trial(&chain, vec![log(&chain, &key(1), parent - 1)], parent),
        &format!("not the agreed {parent} ms"),
    );
    assert!(
        observe(&chain) == before,
        "a refusal changed State or store"
    );
}

#[test]
fn a_parent_that_is_not_the_tip_is_refused() {
    let chain = chain();
    let transactions = vec![log(&chain, &key(1), TIME_MS - 1)];
    input_refused(
        trial_on(&chain, chain.committed(2).block(), transactions, TIME_MS),
        "the parent is not the tip of the State",
    );
}

fn account(seed: u8) -> AccountId {
    AccountId::new(key(seed).public_key().clone())
}

/// The trigger would change the State in a way that the signer of the transaction does not see.
/// An ordinary block accepts the same transaction, so only the trial can refuse it in time.
#[test]
fn a_transaction_that_runs_a_trigger_is_refused_by_name() {
    let mut chain = chain();
    let action = Action::new(
        vec![InstructionBox::from(Log::new(Level::INFO, "ran".into()))],
        Repeats::Exactly(1),
        account(1),
        DataEventFilter::Account(AccountEventFilter::new().for_account(account(1))),
    )
    .unwrap();
    let register = Register::trigger(Trigger::new("watches_account".parse().unwrap(), action));
    let register = chain.sign(&key(1), [register.into()], 19_999);
    assert_eq!(chain.commit_at(20_000, vec![register]), [true]);

    let quiet = log(&chain, &key(1), TIME_MS - 1);
    let fires = chain.sign(
        &key(1),
        [SetKeyValue::account(account(1), "note".parse().unwrap(), Json::new(1_u32)).into()],
        TIME_MS - 2,
    );
    let before = observe(&chain);
    input_refused(
        trial(&chain, vec![quiet.clone(), fires.clone()], TIME_MS),
        "the trial of A+1 is refused: transaction 2 runs triggers in the same block: \
         watches_account. ",
    );
    // A transaction that fires nothing passes on the same State.
    let passed = trial(&chain, vec![quiet.clone()], TIME_MS).unwrap();
    assert!(passed.rejected.is_empty());
    assert!(observe(&chain) == before, "a trial changed State or store");
    assert_eq!(chain.commit_at(TIME_MS, vec![quiet, fires]), [true, true]);
}

/// The chosen log entry changes no such table. Another transaction would, and an ordinary block
/// accepts it. After A+1 the validators could then not sign their last statement.
#[test]
fn a_block_that_changes_a_compared_table_is_refused_with_its_name() {
    let mut chain = chain();
    let policy = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(key(3).public_key().clone(), 1).unwrap()],
    )
    .unwrap();
    let spec = MultisigSpec::new(policy, NonZeroU64::new(DEFAULT_MULTISIG_TTL_MS).unwrap());
    let register = chain.sign(
        &key(1),
        [MultisigRegister::from_spec(None, spec).into()],
        TIME_MS - 1,
    );
    let before = observe(&chain);
    input_refused(
        trial(&chain, vec![register.clone()], TIME_MS),
        "the trial of A+1 is refused: the block changes the table smart_contract_state. ",
    );
    assert!(
        observe(&chain) == before,
        "a refusal changed State or store"
    );
    assert_eq!(chain.commit_at(TIME_MS, vec![register]), [true]);
}

/// The list of `verify_new_state` and `held` in `commission.rs` of `taira-verify-history`.
#[test]
fn every_compared_table_is_found_and_no_other() {
    let world = World::default();
    let before = world.view();
    let catalog = crate::runtime::release_catalog().unwrap();
    let artifact = ContractArtifactId::new(DataSpaceId::UNIVERSAL, Hash::new(b"code"));
    let changed = |change: &dyn Fn(&mut WorldBlock<'_>)| {
        let mut after = world.block();
        assert_eq!(changed_table(&before, &after), None);
        change(&mut after);
        changed_table(&before, &after)
    };
    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"1")));
    let address =
        ContractAddress::derive(&network, &account(1), 1, DataSpaceId::UNIVERSAL).unwrap();
    let (id, definition) = catalog
        .definitions
        .iter()
        .find(|(id, _)| before.runtime_definitions().get(*id).is_none())
        .expect("the release has a definition that a new World does not publish");

    assert_eq!(
        changed(&|after| {
            after.contract_code.insert(artifact.clone(), vec![1]);
        }),
        Some("contract_code")
    );
    assert_eq!(
        changed(&|after| {
            after
                .contract_manifests
                .insert(artifact.clone(), manifest());
        }),
        Some("contract_manifests")
    );
    assert_eq!(
        changed(&|after| {
            after
                .contract_instances
                .insert(address.clone(), Hash::new(b"code"));
        }),
        Some("contract_instances")
    );
    assert_eq!(
        changed(&|after| {
            let restriction = RestrictionEntryV1 {
                definition: *id,
                restriction: RestrictionV1::Disabled(1),
            };
            let selection = after.runtime_selection.get_mut();
            selection.restrictions.push(restriction);
        }),
        Some("runtime_selection")
    );
    assert_eq!(
        changed(&|after| {
            after.runtime_definitions.insert(*id, definition.clone());
        }),
        Some("runtime_definitions")
    );
    let row = |path: &str| {
        changed(&|after| {
            let path = path.parse().unwrap();
            after.smart_contract_state.insert(path, vec![1]);
        })
    };
    for path in [
        CERTIFICATE_PATH,
        "multisig/account/a",
        "multisig/signatory/a",
        "multisig/reservation",
        "multisig/reservation/a",
    ] {
        assert_eq!(row(path), Some("smart_contract_state"), "{path}");
    }
    // The converter does not compare open proposals and the storage of contracts.
    for path in ["multisig/proposal/a", "multisig/reservations", "contract/a"] {
        assert_eq!(row(path), None, "{path}");
    }
}

fn manifest() -> ContractManifest {
    ContractManifest {
        events: Vec::new(),
        enum_types: Vec::new(),
        permissions: Vec::new(),
        seiyaku_name: None,
        code_hash: Some(Hash::new(b"code")),
        abi_hash: None,
        compiler_fingerprint: None,
        features_bitmap: None,
        access_set_hints: None,
        entrypoints: None,
        states: None,
        kotoba: None,
        error_messages: None,
        error_types: None,
        provenance: None,
    }
}

/// A chain at height 3 whose policy sends `account(1)` to lane 5 from block `active_from` + 1 on.
fn chain_with_lane(active_from: u64) -> CertifiedTestChain {
    let chain = chain();
    let mut record = lane(0, active_from);
    record.committee.sort();
    let policy = SumeragiLanePolicy {
        fixed: vec![SumeragiFixedLane {
            lane: record.lane,
            dataspace: record.dataspace,
            committee: record.committee.clone(),
        }],
        routes: vec![SumeragiLaneRoute {
            lane: record.lane,
            account: Some(account(1).to_string()),
            instruction: None,
        }],
        ..SumeragiLanePolicy::for_chain(SumeragiParameters::default(), record.da_layout)
    };
    policy.validate().expect("a valid policy");
    let policy = Parameter::Custom(policy.into_custom_parameter());
    chain.setup_world_at(20_000, |transaction| {
        let world = &mut transaction.world;
        world.set_parameter_for_testing(policy).unwrap();
        *world.sumeragi_lanes.get_mut() = lanes(record);
    });
    chain
}

/// No proposer would take such a transaction while it is young, so the cut would stop at A.
#[test]
fn a_transaction_of_another_lane_is_refused() {
    let transactions = |chain: &CertifiedTestChain| {
        vec![
            log(chain, &key(2), TIME_MS - 1),
            log(chain, &key(1), TIME_MS - 1),
        ]
    };
    // A lane that takes work only from A+2 on would hold the second of the two transactions.
    for (active_from, height) in [(3, 4), (4, 5)] {
        let chain = chain_with_lane(active_from);
        let before = observe(&chain);
        input_refused(
            trial(&chain, transactions(&chain), TIME_MS),
            &format!(
                "the trial of A+1 is refused: transaction 2 belongs to lane 5 at height {height}"
            ),
        );
        assert!(
            observe(&chain) == before,
            "a refusal changed State or store"
        );
    }
    // A lane that takes work after A+2 changes nothing for the two blocks.
    let chain = chain_with_lane(5);
    require_lane_zero(&chain.state().view(), &transactions(&chain), 3).unwrap();
}

#[test]
fn a_rejection_names_its_causes() {
    use iroha_data_model::{ValidationFail, transaction::error::TransactionRejectionReason};
    let reason = TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
        "only the owner".into(),
    ));
    let text = reason_with_causes(TransactionRejectionRef::Baseline(&reason));
    assert!(text.starts_with(&reason.to_string()), "{text}");
    assert!(text.contains("only the owner"), "{text}");
}
