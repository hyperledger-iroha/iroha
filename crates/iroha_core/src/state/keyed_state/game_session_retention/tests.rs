//! Original certified executions and local publication failure isolation.

mod paid;

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    Registrable,
    account::{Account, AccountId},
    asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    domain::Domain,
    execution_proofs::{RACE_MAX_TICKS_V1, RaceTrackV1},
    game::{GameAccessV1, GameManifestV1, GamePayoutPolicyV1},
    isi::{Log, game::OpenGameSessionV1},
    sumeragi_finality::KeyedStateRowsV1,
    transaction::{SignedTransaction, TransactionEntrypoint},
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::Quantity;

use super::*;
use crate::{
    runtime,
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};

fn fixture(replay: bool) -> (CertifiedTestChain, AssetDefinitionId, KeyPair) {
    let stock = KeyPair::from_seed(vec![0x54; 32], Algorithm::MlDsa);
    let payer = AccountId::new(stock.public_key().clone());
    let domain = DomainId::try_new("wonderland", "universal").unwrap();
    let asset = AssetDefinitionId::derive_from_components(domain.clone(), "rose".parse().unwrap());
    let world = World::with(
        [Domain::new(domain).build(&payer)],
        [Account::new(payer.clone()).build(&payer)],
        [
            AssetDefinition::numeric(asset.clone(), "Test", AssetBalancePolicy::Global, None)
                .build(&payer),
        ],
    );
    let mut chain = certified(keyed_config(world, replay));
    advance(&mut chain, &stock, 1_100);
    (chain, asset, stock)
}

fn keyed_config(mut world: World, replay: bool) -> TestChainConfig {
    runtime::keyed_state::install_for_test(&mut world);
    if replay {
        runtime::stock_replay::install_for_test(&mut world);
    }
    let mut config = TestChainConfig::new(world, 1_000);
    config.genesis_key = KeyPair::from_seed(vec![0x55; 32], Algorithm::MlDsa);
    config.validator_keys = Some(
        (0x56u8..=0x59)
            .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa))
            .collect(),
    );
    config
}

fn certified(config: TestChainConfig) -> CertifiedTestChain {
    let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::MlDsa]).unwrap();
    let prepared = CertifiedTestChain::prepare_with_crypto_policy(config, policy).unwrap();
    let chain = CertifiedTestChain::from_prepared(prepared).unwrap();
    assert_eq!(
        chain
            .validated_genesis()
            .public_key()
            .try_algorithm()
            .unwrap(),
        Algorithm::MlDsa
    );
    assert_eq!(chain.validators().len(), 4);
    assert!(
        chain
            .validators()
            .iter()
            .all(|(peer, _)| peer.public_key().try_algorithm().unwrap() == Algorithm::MlDsa)
    );
    chain
}

fn open(id: Hash, asset: AssetDefinitionId) -> OpenGameSessionV1 {
    OpenGameSessionV1::new(
        id,
        GameManifestV1 {
            version: 1,
            application_id: Hash::new(b"session-retention"),
            profile_id: iroha_core_privacy::execution_proofs::race_profile_id_v1(),
            application_parameters: norito::codec::encode_adaptive(&RaceTrackV1::NeonTokyo),
            min_participants: 2,
            max_participants: 2,
            batch_ticks: 6,
            max_ticks: RACE_MAX_TICKS_V1,
            max_input_bytes: 12,
            max_participant_data_bytes: 1,
            access: GameAccessV1::Public,
            payout_policy: GamePayoutPolicyV1::NoPayout,
        },
        asset,
        Quantity::zero(),
        10,
    )
}

fn commit_session(chain: &mut CertifiedTestChain, signed: SignedTransaction) {
    let block = chain.commit_entrypoints(vec![TransactionEntrypoint::External(signed)]);
    assert!(
        block
            .block()
            .network_execution_output_at(0)
            .unwrap()
            .1
            .result()
            .is_ok()
    );
}

// Advance with actual ML-DSA work under the same committed policy. The generic
// fixture clock signs with Ed25519, which this test genesis excludes.
fn advance(chain: &mut CertifiedTestChain, signer: &KeyPair, at: u64) {
    let work = chain.sign(
        signer,
        [Log::new(iroha_logger::Level::DEBUG, "session proof clock".to_owned()).into()],
        at,
    );
    commit_session(chain, work);
}

fn filename(chain: &CertifiedTestChain, id: Hash, height: u64) -> String {
    format!(
        "session-{}-{height:020}-{}.norito",
        hex::encode(id.as_ref()),
        hex::encode(Hash::from(chain.committed(height).block_hash()).as_ref())
    )
}

async fn wait_for_proof(dir: &PrivateDirectory, file: &str) {
    tokio::time::timeout(crate::unit_test_support::HANG_LIMIT, async {
        loop {
            match dir.read_optional(file, MAX_STATE_ROWS_FRAME_BYTES_V1) {
                Ok(Some(_)) => break,
                Ok(None) => {}
                // NTFS can expose the new name before the publisher closes its writer.
                #[cfg(windows)]
                Err(error) if error.raw_os_error() == Some(32) => {}
                Err(error) => panic!("reading published session proof: {error}"),
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("session proof publication deadline");
}

#[cfg(windows)]
#[tokio::test]
async fn proof_poll_waits_for_the_published_file_to_be_readable() {
    use std::os::windows::fs::OpenOptionsExt as _;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("proofs");
    let dir = PrivateDirectory::open_or_create(&path).unwrap();
    dir.write_atomic("proof", b"original", PublishMode::CreateNew)
        .unwrap();
    let writer = std::fs::OpenOptions::new()
        .write(true)
        .share_mode(0)
        .open(path.join("proof"))
        .unwrap();
    assert_eq!(
        dir.read_optional("proof", 8).unwrap_err().raw_os_error(),
        Some(32)
    );
    let pending = wait_for_proof(&dir, "proof");
    tokio::pin!(pending);
    tokio::select! {
        biased;
        () = &mut pending => panic!("proof accepted while its writer was still open"),
        () = std::future::ready(()) => {}
    }
    drop(writer);
    pending.await;
    assert_eq!(dir.read("proof", 8).unwrap().as_slice(), b"original");
}

#[test]
fn only_bounded_distinct_session_lists_are_admitted() {
    let temp = tempfile::tempdir().unwrap();
    let dir = PrivateDirectory::open_or_create(temp.path().join("proofs")).unwrap();
    let plan = |ids| GameSessionProofRetentionV1::new(dir.retain().unwrap(), ids);
    let mut ids = (0..=64u8).map(|n| Hash::new([n])).collect::<Vec<_>>();
    ids.sort_unstable();
    assert!(plan(Vec::new()).is_err());
    assert!(plan(vec![ids[0], ids[0]]).is_err());
    assert!(plan(vec![ids[1], ids[0]]).is_err());
    assert!(plan(ids.clone()).is_err());
    ids.pop();
    assert!(plan(ids).is_ok());
}

#[test]
fn validates_live_replacements_before_changing_the_selection() {
    let temp = tempfile::tempdir().unwrap();
    let dir = PrivateDirectory::open_or_create(temp.path().join("config")).unwrap();
    let make = || {
        GameSessionProofRetentionV1::watch(
            dir.ensure_child("proofs").unwrap(),
            dir.retain().unwrap(),
        )
    };
    let mut plan = make().unwrap();
    assert!(plan.sessions.is_empty());
    let selected = vec![Hash::new(b"current")];
    dir.write_atomic(
        MANIFEST,
        &norito::encode_canonical(&selected).unwrap(),
        PublishMode::CreateNew,
    )
    .unwrap();
    assert!(plan.refresh().unwrap());
    assert!(!plan.refresh().unwrap());
    assert_eq!(plan.sessions, selected);
    for bad in [
        vec![0; 8193],
        vec![1; 16],
        norito::encode_canonical(&vec![selected[0], selected[0]]).unwrap(),
    ] {
        dir.write_atomic(MANIFEST, &bad, PublishMode::Replace)
            .unwrap();
        assert!(make().is_err());
        assert!(plan.refresh().is_err());
        assert_eq!(plan.sessions, selected);
    }
    assert!(dir.remove_private(MANIFEST).unwrap());
    assert!(plan.refresh().unwrap());
    assert!(plan.sessions.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exports_only_selected_originals_across_live_publication_and_restart() {
    let temp = tempfile::tempdir().unwrap();
    let dir = PrivateDirectory::open_or_create(temp.path().join("proofs")).unwrap();
    let id = Hash::new(b"selected");
    let other = Hash::new(b"unlisted");
    let absent = Hash::new(b"absent");
    let mut ids = vec![id, absent];
    ids.sort_unstable();
    let plan = || GameSessionProofRetentionV1::new(dir.retain().unwrap(), ids.clone()).unwrap();

    let (mut chain, asset, signer) = fixture(false);
    assert!(GameSessionProofRetentionV1::recover_public_stock(chain.state(), 2, id).is_err());
    let worker = plan().start(chain.state()).unwrap();
    assert!(plan().start(chain.state()).is_err());
    let signed = chain.sign(
        &signer,
        [open(id, asset.clone()).into(), open(other, asset).into()],
        1_500,
    );
    commit_session(&mut chain, signed);
    let budget = AllocationBudget::new(2 * MAX_STATE_ROWS_FRAME_BYTES_V1);
    let keys = [(TABLE.to_owned(), norito::codec::encode_adaptive(&id))];
    let expected = chain
        .state()
        .keyed_state_rows(chain.state().view(), &chain.committed(3), &keys, &budget)
        .unwrap();
    wait_for_proof(&dir, &filename(&chain, id, 3)).await;
    advance(&mut chain, &signer, 2_000);
    worker.shutdown().await;

    // The current-only query is no longer available for the older execution.
    assert!(
        chain
            .state()
            .keyed_state_rows(chain.state().view(), &chain.committed(3), &keys, &budget)
            .is_err()
    );
    assert_eq!(dir.entries(10).unwrap().len(), 2);
    let bytes = dir
        .read(filename(&chain, id, 3), MAX_STATE_ROWS_FRAME_BYTES_V1)
        .unwrap();
    assert_eq!(
        bytes.as_slice(),
        norito::encode_canonical(&*expected).unwrap()
    );
    let bytes = dir
        .read(filename(&chain, id, 4), MAX_STATE_ROWS_FRAME_BYTES_V1)
        .unwrap();
    let proof: KeyedStateRowsV1 = norito::decode_canonical(&bytes).unwrap();
    let [row] = proof.rows.as_slice() else {
        panic!("expected one session")
    };
    assert_eq!(row.position.table, TABLE);
    assert_eq!(row.position.key, keys[0].1);
    assert_eq!(proof.height, 4);
    assert_eq!(proof.block_hash, chain.committed(4).block_hash());
    assert!(
        row.witness.verify(
            &proof.schema_hash,
            chain
                .committed(4)
                .commitment()
                .execution
                .world_state_root
                .as_ref(),
            &row.position,
            row.value.as_deref(),
        )
    );

    // A restored publication cannot manufacture an execution. A changed
    // post-tail row cannot be released, even with a genuine execution witness.
    let mut cut = chain.state().keyed_versions.lock().current.clone().unwrap();
    assert!(capture(&cut, absent, &budget).unwrap().is_none());
    assert!(capture(&cut, id, &AllocationBudget::new(1)).is_err());
    cut.published.replace(&row.position, None).unwrap();
    assert!(capture(&cut, id, &budget).is_err());
    cut.execution = None;
    assert!(capture(&cut, id, &budget).is_err());

    // Reattaching exports the live execution idempotently. A conflicting
    // file cannot be overwritten or prevent subsequent block publication.
    plan().start(chain.state()).unwrap().shutdown().await;
    assert_eq!(
        dir.read(filename(&chain, id, 4), bytes.len())
            .unwrap()
            .as_slice(),
        bytes.as_slice()
    );
    let current = filename(&chain, id, 4);
    assert!(dir.remove_private(&current).unwrap());
    dir.write_atomic(&current, b"conflict", PublishMode::CreateNew)
        .unwrap();
    let worker = plan().start(chain.state()).unwrap();
    advance(&mut chain, &signer, 2_500);
    worker.shutdown().await;
    assert_eq!(dir.read(current, 8).unwrap().as_slice(), b"conflict");
    assert_eq!(dir.entries(10).unwrap().len(), 3);
    assert_eq!(chain.height(), 5);

    // A late enrollment can capture the current execution on an idle chain.
    let config = PrivateDirectory::open_or_create(temp.path().join("config")).unwrap();
    let watched =
        GameSessionProofRetentionV1::watch(dir.retain().unwrap(), config.retain().unwrap())
            .unwrap()
            .start(chain.state())
            .unwrap();
    config
        .write_atomic(
            MANIFEST,
            &norito::encode_canonical(&vec![other]).unwrap(),
            PublishMode::CreateNew,
        )
        .unwrap();
    wait_for_proof(&dir, &filename(&chain, other, 5)).await;
    watched.shutdown().await;
    assert_eq!(dir.entries(10).unwrap().len(), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_retention_selects_only_public_stock_touches_without_a_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let root = PrivateDirectory::open_or_create(temp.path().join("config")).unwrap();
    let dir = root.ensure_child("proofs").unwrap();
    let (mut chain, asset, signer) = fixture(true);
    let plan = || {
        GameSessionProofRetentionV1::watch(dir.retain().unwrap(), root.retain().unwrap()).unwrap()
    };
    let id = Hash::new(b"public-stock");
    let public = |id| {
        let mut instruction = open(id, asset.clone());
        instruction.manifest.application_id = stock_application_id_v1();
        instruction.manifest.profile_id = stock_replay_profile_id_v1();
        instruction
    };
    let mut private = public(Hash::new(b"invitation-only"));
    private.manifest.access = GameAccessV1::Invite(signer.public_key().clone());
    let other = open(Hash::new(b"other-public-game"), asset.clone());
    let worker = plan()
        .with_public_stock_retention()
        .start(chain.state())
        .unwrap();
    let signed = chain.sign(
        &signer,
        [public(id).into(), private.into(), other.into()],
        1_500,
    );
    commit_session(&mut chain, signed);
    wait_for_proof(&dir, &filename(&chain, id, 3)).await;
    for (height, requested) in [
        (1, id),
        (4, id),
        (3, Hash::new(b"unknown-session")),
        (3, Hash::new(b"invitation-only")),
        (3, Hash::new(b"other-public-game")),
    ] {
        assert!(
            GameSessionProofRetentionV1::recover_public_stock(chain.state(), height, requested)
                .is_err()
        );
    }
    advance(&mut chain, &signer, 2_000);
    worker.shutdown().await;
    let file = filename(&chain, id, 3);
    let bytes = dir.read(file, MAX_STATE_ROWS_FRAME_BYTES_V1).unwrap();
    let proof: KeyedStateRowsV1 = norito::decode_canonical(&bytes).unwrap();
    assert_eq!(proof.height, 3);
    assert_eq!(proof.rows.len(), 1);
    assert_eq!(proof.rows[0].position.table, REPLAY_TABLE);
    assert_eq!(
        proof.rows[0].position.key,
        norito::codec::encode_adaptive(&id)
    );
    // An unchanged session at height four needs an explicit subscription.
    assert_eq!(dir.entries(10).unwrap().len(), 1);
    // Recovery requires this exact live execution even if the previous
    // block has the same published row and a proof still in memory.
    let recover =
        |height| GameSessionProofRetentionV1::recover_public_stock(chain.state(), height, id);
    assert!(recover(3).is_err());
    let unchanged: KeyedStateRowsV1 = norito::decode_canonical(&recover(4).unwrap()).unwrap();
    assert_eq!(unchanged.height, 4);
    assert_eq!(unchanged.rows[0].value, proof.rows[0].value);
    // A snapshot can restore the published row without an execution version.
    let original = chain
        .state()
        .keyed_versions
        .lock()
        .current
        .as_mut()
        .unwrap()
        .execution
        .take();
    assert!(recover(4).is_err());
    chain
        .state()
        .keyed_versions
        .lock()
        .current
        .as_mut()
        .unwrap()
        .execution = original;
    assert_eq!(dir.entries(10).unwrap().len(), 1);

    let worker = plan().start(chain.state()).unwrap();
    let signed = chain.sign(&signer, [public(Hash::new(b"disabled")).into()], 2_500);
    commit_session(&mut chain, signed);
    worker.shutdown().await;
    assert_eq!(dir.entries(10).unwrap().len(), 1);

    // A blocked exporter must never backpressure publication. Leave the
    // receiver idle with its sole slot full until after the next commit.
    let (tx, rx) = mpsc::sync_channel(1);
    let stalled = Arc::new(Registration {
        tx,
        public_stock: true,
    });
    let previous = {
        let mut versions = chain.state().keyed_versions.lock();
        versions.retention = Arc::downgrade(&stalled);
        let tip = versions.current.as_ref().unwrap().tip;
        versions.notify_session_export(tip);
        tip
    };
    advance(&mut chain, &signer, 3_000);
    assert_eq!(chain.height(), 6);
    assert_eq!(rx.try_recv().unwrap(), previous);
    assert!(rx.try_recv().is_err());
}
