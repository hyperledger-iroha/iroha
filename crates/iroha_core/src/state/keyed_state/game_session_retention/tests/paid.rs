//! Funded original executions shared with the offline Stock receipt gate.

mod beacon;
mod deals;

use std::path::{Path, PathBuf};

use iroha_crypto::Signature;
use iroha_data_model::{
    asset::AssetId,
    block::consensus::NexusFeeSettlementV1,
    game::{
        GamePhaseV1, GameSlotSignatureV1, ReplayGameSessionV1, SignedStockCheckpointV1,
        stock::stock_checkpoint_message_v1,
    },
    isi::{
        InstructionBox, Mint, Register,
        game::{
            CommitStockCheckpointV1, JoinGameSessionV1, SettleStockSessionV1, StartGameSessionV1,
        },
    },
    nexus::FeeDebitSource,
    parameter::Parameter,
    transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent, TransactionBuilder},
};

use super::*;
use crate::{
    execution_proofs::{
        derive_stock_checkpoint_v1, derive_stock_settlement_v1, validate_retained_stock_history_v1,
    },
    state::WorldReadOnly,
    sumeragi::finality::with_proof_reader,
};

fn key(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa)
}

fn account(signer: &KeyPair) -> AccountId {
    AccountId::new(signer.public_key().clone())
}

fn funded_config(
    entrants: &[KeyPair; 2],
    relay: &KeyPair,
    pq: bool,
) -> (TestChainConfig, AssetDefinitionId) {
    let mut config = keyed_config(World::new(), true);
    let mut policy = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    let asset = policy.fee_asset_id.clone();
    let sink = account(&key(0x64));
    policy.fee_sink_account_id = sink.clone();
    policy.base_fee = Quantity::one();
    policy.per_byte_fee = Quantity::zero();
    policy.per_instruction_fee = Quantity::zero();
    policy.per_gas_unit_fee = Quantity::zero();
    config
        .genesis_parameters
        .push(Parameter::Custom(policy.into_custom_parameter().unwrap()));
    config.genesis_instructions.extend([
        Register::account(Account::new(sink)).into(),
        Register::asset_definition(AssetDefinition::new(
            asset.clone(),
            "Stock test XOR",
            if pq {
                iroha_primitives::numeric::NumericSpec::fractional(9)
            } else {
                Default::default()
            },
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
    ]);
    for signer in entrants.iter().chain([relay]) {
        let id = account(signer);
        config.genesis_instructions.extend([
            Register::account(Account::new(id.clone())).into(),
            Mint::asset_quantity(20_u32, AssetId::of(asset.clone(), id)).into(),
        ]);
    }
    (config, asset)
}

struct Race<'a> {
    chain: CertifiedTestChain,
    beacon: Option<beacon::Epoch<'a>>,
    sessions: &'a PrivateDirectory,
    asset: AssetDefinitionId,
    session_id: Hash,
    schema: [u8; 32],
}

impl Race<'_> {
    // The application payload, actual payer, one-unit paid fee and worker row
    // must all resolve to exactly this certified execution.
    async fn apply(
        &mut self,
        signer: &KeyPair,
        instruction: InstructionBox,
    ) -> ReplayGameSessionV1 {
        let height = self.chain.height() + 1;
        let mut builder = TransactionBuilder::new(
            self.chain.network_id(),
            account(signer),
            FeePaymentIntent::authority(
                vec![FeeChargeLimit::new(
                    FeeChargeKind::Nexus,
                    self.asset.clone(),
                    Quantity::one(),
                )],
                None,
            ),
        );
        builder.set_creation_time(Duration::from_millis(height * 1_000));
        builder.set_ttl(Duration::from_secs(60));
        let signed = builder
            .with_instructions([instruction])
            .sign(signer.private_key());
        signed.verify_signature().unwrap();
        let approved = norito::encode_canonical(&signed).unwrap();
        let entries = vec![TransactionEntrypoint::External(signed)];
        let committed = match &mut self.beacon {
            Some(epoch) => epoch.commit(&mut self.chain, entries),
            None => self.chain.commit_entrypoints(entries),
        };
        assert_eq!(self.chain.height(), height);
        let block = committed.block();
        assert_eq!(block.external_transactions().count(), 1);
        let actual = block.external_transactions().next().unwrap();
        assert_eq!(norito::encode_canonical(actual).unwrap(), approved);
        actual.verify_signature().unwrap();
        let result = &block.network_output_at(0).unwrap().1.result;
        assert!(
            result.is_ok(),
            "rejected H{height}: {:?}",
            block.output_error(0)
        );
        let fee = result.nexus_fee_receipt().expect("paid Stock operation");
        fee.validate_for_network_input(block.network_entrypoint_at(0).unwrap(), height)
            .unwrap();
        assert_eq!(fee.debit_source, FeeDebitSource::Account(account(signer)));
        assert_eq!(fee.fee_asset_id, self.asset);
        assert_eq!(fee.fee_amount, Quantity::one());
        assert_eq!(fee.settlement, NexusFeeSettlementV1::Burn);

        let name = filename(&self.chain, self.session_id, height);
        wait_for_proof(self.sessions, &name).await;
        let frame = self
            .sessions
            .read(name, MAX_STATE_ROWS_FRAME_BYTES_V1)
            .unwrap();
        let recovered = GameSessionProofRetentionV1::recover_public_stock(
            self.chain.state(),
            height,
            self.session_id,
        )
        .unwrap();
        assert_eq!(recovered.as_slice(), frame.as_slice());
        let proof: KeyedStateRowsV1 = norito::decode_canonical(&frame).unwrap();
        assert_eq!(proof.schema_hash, self.schema);
        assert_eq!(proof.height, height);
        assert_eq!(proof.block_hash, committed.block_hash());
        let [row] = proof.rows.as_slice() else {
            panic!("expected one selected session")
        };
        assert_eq!(row.position.table, REPLAY_TABLE);
        assert_eq!(
            row.position.key,
            norito::codec::encode_adaptive(&self.session_id)
        );
        let value = row.value.as_deref().unwrap();
        assert!(row.witness.verify(
            &self.schema,
            committed.commitment().execution.world_state_root.as_ref(),
            &row.position,
            Some(value),
        ));
        let view = self.chain.state().view();
        let record = view
            .world()
            .replay_game_sessions
            .get(&self.session_id)
            .unwrap();
        norito::codec::verify_exact_payload(record, value).unwrap();
        assert_eq!(record.session_id, self.session_id);
        assert_eq!(record.network_id, self.chain.network_id());
        assert_eq!(record.asset_definition, self.asset);
        assert_eq!(record.stake, 3_u32.into());
        self.balance(&record.custody, &record.liability);
        record.clone()
    }

    fn balance(&self, owner: &AccountId, expected: &Quantity) {
        let view = self.chain.state().view();
        let balance = view
            .world()
            .assets
            .get(&AssetId::of(self.asset.clone(), owner.clone()))
            .map_or_else(Quantity::zero, |value| value.0.clone());
        assert_eq!(&balance, expected);
    }

    fn export(&self, directory: &PrivateDirectory) {
        let genesis = self.chain.validated_genesis();
        let gate = (
            genesis.canonical_wire().to_vec(),
            genesis.public_key().clone(),
            self.chain.state().chain_id_ref().to_string(),
            self.schema,
            self.session_id,
        );
        with_proof_reader(&self.chain.state().view(), |reader| {
            for height in 1..=self.chain.height() {
                let proof = reader.proof(height).unwrap();
                directory
                    .write_atomic(
                        format!("proof-{height}.norito"),
                        &norito::encode_canonical(&proof).unwrap(),
                        PublishMode::CreateNew,
                    )
                    .unwrap();
            }
        });
        // Last file marks a complete handoff. No secret, snapshot or path leaves Core.
        directory
            .write_atomic(
                "gate.norito",
                &norito::encode_canonical(&gate).unwrap(),
                PublishMode::CreateNew,
            )
            .unwrap();
    }
}

async fn settle(directory: &PrivateDirectory, pq: bool) {
    let drivers = [key(0x61), key(0x62)];
    let relay = key(0x63);
    let inputs = [key(0x65), key(0x66)];
    let (config, asset) = funded_config(&drivers, &relay, pq);
    let (chain, beacon) = if pq {
        let (chain, epoch) = beacon::Epoch::new(config, directory, &asset);
        (chain, Some(epoch))
    } else {
        (certified(config), None)
    };
    let schema =
        runtime::keyed_state::schema_digest(chain.state().view().world().runtime_selection())
            .unwrap();
    let sessions = directory.create_child("sessions").unwrap();
    let worker =
        GameSessionProofRetentionV1::watch(sessions.retain().unwrap(), directory.retain().unwrap())
            .unwrap()
            .with_public_stock_retention()
            .start(chain.state())
            .unwrap();
    let session_id = Hash::new(b"paid Stock on the native ML-DSA committee");
    let mut race = Race {
        chain,
        beacon,
        sessions: &sessions,
        asset: asset.clone(),
        session_id,
        schema,
    };
    let mut instruction = open(session_id, asset.clone());
    instruction.manifest.profile_id = stock_replay_profile_id_v1();
    instruction.manifest.application_id = stock_application_id_v1();
    instruction.manifest.application_parameters =
        norito::codec::encode_adaptive(&RaceTrackV1::Sakura);
    instruction.manifest.payout_policy = GamePayoutPolicyV1::EqualWinnersOrRefund;
    instruction.stake = 3_u32.into();
    let opened = race.apply(&drivers[0], instruction.into()).await;
    assert_eq!(opened.phase, GamePhaseV1::Lobby);
    assert!(opened.liability.is_zero());
    for (slot, (driver, input)) in drivers.iter().zip(&inputs).enumerate() {
        let join = JoinGameSessionV1 {
            session_id,
            input_key: input.public_key().clone(),
            application_data: vec![u8::try_from(slot).unwrap()],
            resources: vec![],
            invitation: None,
            expected_manifest_hash: opened.manifest_hash,
            expected_asset_definition: asset.clone(),
            expected_stake: 3_u32.into(),
        };
        let joined = race.apply(driver, join.into()).await;
        assert_eq!(joined.participants.len(), slot + 1);
        assert_eq!(joined.participants[slot].account, account(driver));
        assert_eq!(joined.participants[slot].input_key, *input.public_key());
        assert_eq!(joined.liability, [3_u32, 6][slot].into());
        race.balance(&account(driver), &[15_u32, 16][slot].into());
    }
    let started = race
        .apply(&drivers[0], StartGameSessionV1::new(session_id).into())
        .await;
    assert_eq!(started.phase, GamePhaseV1::Playing);
    assert_eq!(started.liability, 6_u32.into());
    assert_eq!(started.deadline_height, race.chain.height() + 300);
    assert!(
        started
            .participants
            .iter()
            .all(|participant| participant.account != account(&relay))
    );
    // Recorded browser controls. Both finish on Sakura, at ticks 2515 and 2517.
    let replay = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../iroha_core_privacy/tests/fixtures/stock/sakura.controls"
    ))
    .to_vec();
    let checkpoint = derive_stock_checkpoint_v1(&started, &replay).unwrap();
    assert!(checkpoint.terminal);
    assert_eq!(checkpoint.tick, 2520);
    let mut signed = SignedStockCheckpointV1 {
        checkpoint,
        replay,
        signatures: vec![],
    };
    let message = stock_checkpoint_message_v1(&started, &signed);
    for (slot, key) in inputs.iter().enumerate() {
        signed.signatures.push(GameSlotSignatureV1 {
            slot: u8::try_from(slot).unwrap(),
            signature: Signature::new(key.private_key(), &message),
        });
    }
    let commit = CommitStockCheckpointV1 {
        session_id,
        checkpoint: signed,
        frontier: None,
    };
    let source = race.apply(&drivers[0], commit.into()).await;
    assert_eq!(source.phase, GamePhaseV1::AwaitingProof);
    assert_eq!(source.liability, 6_u32.into());
    race.balance(&account(&drivers[0]), &13_u32.into());
    race.balance(&account(&relay), &20_u32.into());
    let (proof, result) = derive_stock_settlement_v1(&source).unwrap();
    assert_eq!(result.winner_slots, [0]);
    assert_eq!(result.terminal_tick, 2520);
    let settlement = SettleStockSessionV1 {
        session_id,
        proof,
        outcome: result.clone(),
    };
    let settled = race.apply(&relay, settlement.into()).await;
    assert_eq!(settled.phase, GamePhaseV1::Settled);
    assert_eq!(settled.result, Some(result));
    assert_eq!(settled.terminal_at_height, Some(7));
    assert!(settled.verification_id.is_some());
    assert!(settled.liability.is_zero());
    let [award] = settled.payout_claims.as_slice() else {
        panic!("expected single winner")
    };
    assert_eq!(award.slot, 0);
    assert_eq!(award.amount, 6_u32.into());
    assert!(award.remaining.is_zero());
    validate_retained_stock_history_v1(&settled).unwrap();
    race.balance(&account(&drivers[0]), &19_u32.into());
    race.balance(&account(&drivers[1]), &16_u32.into());
    race.balance(&account(&relay), &19_u32.into());
    worker.shutdown().await;
    assert_eq!(sessions.entries(6).unwrap().len(), 6);
    race.export(directory);
}

// The certified-chain fixture keeps a complete epoch and both session layouts alive
// across awaits. Give its debug test future a dedicated stack, as in migration_tests.
fn run_paid<F: std::future::Future<Output = ()>>(test: impl FnOnce() -> F + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(test());
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn funded_stock_settles_by_an_independent_payer_on_certified_mldsa_state() {
    run_paid(|| funded(false));
}

#[test]
fn funded_pq_beacon_stock_crosses_a_native_boundary() {
    run_paid(|| funded(true));
}

async fn funded(pq: bool) {
    let temporary = tempfile::tempdir().unwrap();
    let directory = PrivateDirectory::open_or_create(temporary.path().join("gate")).unwrap();
    settle(&directory, pq).await;
}

#[test]
#[ignore = "pass a fresh absolute STOCK_KEYED_GATE_DIR below this workspace's target directory"]
fn export_paid_stock_gate() {
    run_paid(|| export_gate(false));
}

#[test]
#[ignore = "pass a fresh absolute STOCK_KEYED_GATE_DIR below this workspace's target directory"]
fn export_paid_pq_beacon_stock_gate() {
    run_paid(|| export_gate(true));
}

async fn export_gate(pq: bool) {
    let path =
        PathBuf::from(std::env::var_os("STOCK_KEYED_GATE_DIR").expect("explicit gate directory"));
    let parent = path.parent().expect("expected gate directory parent");
    let target = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .canonicalize()
        .unwrap();
    assert_eq!(parent.canonicalize().unwrap(), parent);
    assert!(parent.starts_with(target));
    let owner = iroha_fs::OwnerDirectory::open(parent).unwrap();
    let directory = owner
        .create_private_child(path.file_name().unwrap())
        .unwrap();
    settle(&directory, pq).await;
}
