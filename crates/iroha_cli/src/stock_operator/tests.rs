//! A signed native ML-DSA chain with one synthetic, keyed, paid lobby.
//! No wallet files, deployed keys, network or proving service are required.
use super::*;
use iroha_core::state::AllocationBudget;
use iroha_crypto::Signature;
use iroha_data_model::{
    account::AccountId,
    asset::AssetDefinitionId,
    block::{BlockSignatures, builder::BlockBuilder},
    execution_proofs::RaceTrackV1,
    game::{
        GameAccessV1, GameManifestV1, GamePayoutPolicyV1, GamePhaseV1, game_custody_account_v1,
        game_message_hash_v1, replay_game_dispute_root_v1,
        stock::{stock_application_id_v1, stock_replay_profile_id_v1},
    },
    isi::game::OpenGameSessionV1,
    sumeragi_finality::{
        KeyedStateRowV1,
        keyed_state::{KeyedStateTreeV1, StateKeyV1},
        test_fixtures::NativeFinalityFixture,
    },
    transaction::{FeePaymentIntent, TransactionBuilder},
};
use iroha_model_base::domain::DomainId;

const SCHEMA: [u8; 32] = [0x51; 32];

#[test]
fn taira_fee_check_scopes_address_decoding_without_rewriting_the_policy() -> Result<()> {
    use iroha_data_model::{
        account::address::{ChainDiscriminantGuard, chain_discriminant},
        block::consensus::{RootFeeExemptions, RootFeePolicy},
        parameter::CustomParameters,
    };
    use iroha_torii_shared::TAIRA_CHAIN_DISCRIMINANT;

    let _caller = ChainDiscriminantGuard::enter(753);
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("race-fees.json");
    let write = |prefix, byte_rate: &str| -> Result<()> {
        let _author = ChainDiscriminantGuard::enter(prefix);
        let policy = RootFeePolicy {
            fee_asset_id: AssetDefinitionId::derive_from_components(
                DomainId::try_new("session", "universal").unwrap(),
                "xor".parse().unwrap(),
            ),
            fee_sink_account_id: iroha_test_samples::ALICE_ID.clone(),
            sponsor_vault_custody_account_id: iroha_test_samples::BOB_ID.clone(),
            successful_claim_fee_exempt_authorities: RootFeeExemptions::new(),
            base_fee: "0".parse().unwrap(),
            per_byte_fee: byte_rate.parse().unwrap(),
            per_instruction_fee: "0.0001".parse().unwrap(),
            per_gas_unit_fee: "0.000000005".parse().unwrap(),
        };
        let mut custom = CustomParameters::new();
        assert!(
            custom
                .try_insert(policy.into_custom_parameter()?)?
                .is_none()
        );
        std::fs::write(&path, norito::json::to_string(&custom)?)?;
        Ok(())
    };
    write(TAIRA_CHAIN_DISCRIMINANT, "0")?;
    let original = std::fs::read(&path)?;
    check_taira_fees(&path)?;
    assert_eq!(std::fs::read(&path)?, original);
    assert_eq!(chain_discriminant(), 753);
    write(753, "0")?;
    assert!(check_taira_fees(&path).is_err());
    assert_eq!(chain_discriminant(), 753);
    write(TAIRA_CHAIN_DISCRIMINANT, "0.000182465")?;
    assert!(check_taira_fees(&path).is_err());
    assert_eq!(chain_discriminant(), 753);
    Ok(())
}

fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::MlDsa).unwrap()
}

#[test]
fn custody_is_bound_and_never_recreated() -> Result<()> {
    let home = tempfile::tempdir()?;
    let chain = NativeFinalityFixture::start_pq("stock-operator");
    let network = chain.network_id();
    let native = key(99).public_key().clone();
    commissioning::init(home.path(), network, native.clone())?;
    let first = commissioning::open(home.path())?;
    assert_eq!(first.network, network);
    assert_eq!(first.validator, native);
    assert!(commissioning::init(home.path(), network, native).is_err());
    commissioning::export(home.path())?;
    let second = commissioning::open(home.path())?;
    assert_eq!(first.key.public_key(), second.key.public_key());
    let dir = OwnerDirectory::open(home.path())?.open_private_child("stock-witness")?;
    dir.write_atomic("seed.bin", &[1; 31], PublishMode::Replace)?;
    assert!(commissioning::export(home.path()).is_err());
    assert!(commissioning::init(home.path(), network, key(33).public_key().clone()).is_err());
    Ok(())
}

#[test]
fn stock_publisher_rechecks_imported_policy_before_reading_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = OwnerDirectory::open(tmp.path())?.create_private_child("deployment")?;
    let export = root.create_child("export")?;
    export.create_child("archive")?;
    let mirror = root.create_child("mirror")?;
    let chain = NativeFinalityFixture::start_mldsa_npos("stock-operator");
    let initial = chain.genesis_proof().committee.clone();
    let witnesses = initial
        .iter()
        .zip(80_u8..)
        .map(|(member, seed)| (member.public_key.clone(), key(seed).public_key().clone()))
        .collect();
    let policy = StockFinalityPolicyV1 {
        genesis: chain.genesis().encode_wire()?,
        network: chain.network_id(),
        chain: chain.chain_id().into(),
        initial,
        initial_keys: (20..24)
            .map(|seed| key(seed).public_key().clone())
            .collect(),
        schema: StockStatePolicyV1::Keyed(SCHEMA),
        first: 2,
        last: 64,
        witnesses,
    };
    immutable(&root, "import.norito", &norito::encode_canonical(&policy)?)?;
    let source = Prefix {
        policy: root.path().join("import.norito"),
        export: export.path().to_owned(),
        decision_export: None,
        height: 2,
    };
    // No archive frames are supplied. The signed mode suffices for refusal.
    let error = publication::history(&source, mirror.path()).unwrap_err();
    assert!(error.to_string().contains("BLS beacon"));
    Ok(())
}

#[test]
fn operator_rejects_unmarked_or_alternate_address_forms() {
    use clap::CommandFactory as _;
    Options::command().debug_assert();
    let canonical = "ab".repeat(32);
    assert!(parse_hash(&canonical).is_ok());
    assert!(parse_hash(&canonical.to_uppercase()).is_err());
    assert!(parse_hash(&"00".repeat(32)).is_err());
    assert!(parse_hash("../observation.stock").is_err());
}

#[test]
fn taira_policy_requires_independent_pins_and_cannot_select_another_chain() -> Result<()> {
    use iroha_data_model::sumeragi_finality::pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1};

    let tmp = tempfile::tempdir()?;
    let output = tmp.path().join("pins");
    let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
        TAIRA_NETWORK_ID_V1,
    )));
    let mut args = vec![
        "iroha-stock".to_owned(),
        "taira-policy".into(),
        "--network-id".into(),
        network.to_string(),
        "--chain".into(),
        TAIRA_CHAIN_ID_V1.into(),
        "--genesis".into(),
        "original.norito".into(),
        "--genesis-sha256".into(),
        "ab".repeat(32),
        "--genesis-authority".into(),
        key(41).public_key().to_string(),
        "--schema".into(),
        hex::encode(SCHEMA),
        "--execution".into(),
        "execution.norito".into(),
        "--witness".into(),
        "witness.norito".into(),
        "--first".into(),
        "20001".into(),
        "--last".into(),
        "20099".into(),
        "--output".into(),
        output.display().to_string(),
    ];
    assert!(Options::try_parse_from(args.clone()).is_err());
    for seed in 1..=4 {
        let signer = KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)?;
        args.extend([
            "--initial-validator".into(),
            signer.public_key().to_string(),
        ]);
    }
    args.extend(["--activation-height".into(), "20000".into()]);
    assert!(Options::try_parse_from(args.clone()).is_err());
    args.extend(["--activation-result".into(), "cd".repeat(32)]);
    assert!(Options::try_parse_from(args.clone()).is_err());
    args.extend(["--genesis-proof".into(), "original-proof.norito".into()]);
    assert!(Options::try_parse_from(args.clone()).is_err());
    args.extend(["--encoding-boundary".into(), "taira-encoding.norito".into()]);
    assert!(matches!(
        Options::try_parse_from(args.clone())?.command,
        Command::TairaPolicy(_)
    ));
    let mut strict = args.clone();
    strict[1] = "policy".into();
    assert!(Options::try_parse_from(strict).is_err());
    for (name, value, message) in [
        ("--chain", "foreign".to_owned(), "original Taira network"),
        (
            "--network-id",
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
                b"another genesis",
            )))
            .to_string(),
            "original Taira network",
        ),
        (
            "--activation-height",
            "20001".into(),
            "after the pinned Taira activation",
        ),
        (
            "--activation-result",
            "00".repeat(32),
            "after the pinned Taira activation",
        ),
        (
            "--initial-validator",
            key(90).public_key().to_string(),
            "BLS-normal roster",
        ),
    ] {
        let mut invalid = args.clone();
        let index = invalid.iter().position(|arg| arg == name).unwrap() + 1;
        invalid[index] = value;
        let error = run(Options::try_parse_from(invalid)?.command).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
        assert!(!output.exists());
    }
    Ok(())
}

fn keyed_lobby(network_id: NetworkId) -> ReplayGameSessionV1 {
    let session_id = Hash::new(b"stock-wallet-synthetic-record");
    let profile_id = stock_replay_profile_id_v1();
    let asset_definition = AssetDefinitionId::derive_from_components(
        DomainId::try_new("session", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let manifest = GameManifestV1 {
        version: 1,
        application_id: stock_application_id_v1(),
        profile_id,
        application_parameters: RaceTrackV1::NeonTokyo.encode(),
        min_participants: 2,
        max_participants: 2,
        batch_ticks: 6,
        max_ticks: 8100,
        max_input_bytes: 12,
        max_participant_data_bytes: 1,
        access: GameAccessV1::Public,
        payout_policy: GamePayoutPolicyV1::EqualWinnersOrRefund,
    };
    let mut row = ReplayGameSessionV1 {
        version: 1,
        network_id,
        session_id,
        profile_id,
        manifest_hash: game_message_hash_v1(&network_id, "session-manifest", &manifest),
        manifest,
        custody: game_custody_account_v1(&network_id, &session_id, &asset_definition),
        asset_definition,
        stake: 3_u32.into(),
        payout_scale: 0,
        liability: 0_u32.into(),
        payout_claims: Vec::new(),
        item_stakes: Vec::new(),
        resources: Vec::new(),
        participants: vec![],
        roster_hash: Hash::new([]),
        phase: GamePhaseV1::Lobby,
        revision: 1,
        epoch: 0,
        deadline_height: 100,
        checkpoint: None,
        deadline_ms: 0,
        simulation_state: vec![],
        pending_certificate: None,
        next_tick: 0,
        input_commitments: vec![],
        input_reveals: vec![],
        transcript_anchors: vec![],
        forced_batches: vec![],
        dispute_root: Hash::new(b"synthetic history"),
        verification_id: None,
        terminal_at_height: None,
        result: None,
    };
    row.dispute_root = replay_game_dispute_root_v1(&row);
    row
}

#[test]
fn verify_operator_round_trip() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(round_trip)
        .unwrap()
        .join()
        .unwrap()
        .unwrap();
}

#[path = "tests/funded.rs"]
mod funded;
#[path = "tests/genesis_plan.rs"]
mod genesis_plan;
#[path = "tests/pq_beacon.rs"]
mod pq_beacon;

struct Operators {
    policy_path: PathBuf,
    export: PrivateDirectory,
    archive: PrivateDirectory,
    homes: Vec<PathBuf>,
    responses: Vec<PathBuf>,
    signers: Vec<KeyPair>,
    verifier: SumeragiPqVerifierV1,
}

// Only the test author holds synthetic execution keys. Witnesses always
// go through the real independent enrollment, custody and publication path.
fn commission(
    root: &PrivateDirectory,
    genesis: Vec<u8>,
    authority: &PublicKey,
    label: &str,
    schema: [u8; 32],
    first: &SumeragiFinalityProof,
    mode: ConsensusMode,
) -> Result<Operators> {
    let policy_path = root.path().join("release/policy.norito");
    let export = root.create_child("export")?;
    let archive = export.create_child("archive")?;
    let block = decode_framed_signed_block(&genesis)?;
    let network = NetworkId::from_genesis_hash(block.hash());
    immutable(&root, "genesis.norito", &genesis)?;
    immutable(
        &export,
        "genesis-proof.norito",
        &norito::encode_canonical(first)?,
    )?;
    let mut homes = Vec::new();
    let mut execution = Vec::new();
    let mut witness = Vec::new();
    let mut responses = Vec::new();
    let mut signers = vec![];
    for (i, member) in first.committee.iter().enumerate() {
        let native = &member.public_key;
        let signer = key(180 + u8::try_from(i)?);
        let home = root.create_child(format!("validator-{i}"))?;
        immutable(
            &home,
            "execution.norito",
            &norito::encode_canonical(&(native.clone(), signer.public_key().clone()))?,
        )?;
        signers.push(signer);
        commissioning::init(home.path(), network, native.clone())?;
        let output = home.path().join("stock-witness/export");
        execution.push(home.path().join("execution.norito"));
        witness.push(output.join("enrollment.norito"));
        responses.push(output);
        homes.push(home.path().to_owned());
    }
    let mut args = vec![
        "iroha-stock".to_owned(),
        "policy".to_owned(),
        "--genesis".into(),
        root.path().join("genesis.norito").display().to_string(),
        "--genesis-sha256".into(),
        hex::encode(Sha256::digest(&genesis)),
        "--network-id".into(),
        network.to_string(),
        "--chain".into(),
        label.to_owned(),
        "--genesis-authority".into(),
        authority.to_string(),
        "--schema".into(),
        hex::encode(schema),
        "--first".into(),
        "2".into(),
        "--last".into(),
        "64".into(),
        "--output".into(),
        root.path().join("release").display().to_string(),
    ];
    for path in execution.iter().rev() {
        args.extend(["--execution".to_owned(), path.display().to_string()]);
    }
    for path in &witness {
        args.extend(["--witness".to_owned(), path.display().to_string()]);
    }
    if mode == ConsensusMode::Npos {
        assert!(run(Options::try_parse_from(args.clone())?.command).is_err());
        args.push("--pq-beacon".to_owned());
    } else {
        let mut wrong_mode = args.clone();
        wrong_mode.push("--pq-beacon".to_owned());
        assert!(run(Options::try_parse_from(wrong_mode)?.command).is_err());
    }
    let mut wrong = args.clone();
    wrong[5] = "00".repeat(32);
    assert!(run(Options::try_parse_from(wrong)?.command).is_err());
    let mut reused = args.clone();
    let last = reused.iter().rposition(|arg| arg == "--witness").unwrap() + 1;
    reused[last] = execution[3].display().to_string();
    assert!(run(Options::try_parse_from(reused)?.command).is_err());
    for existing in ["taira-pins.norito", "pins.norito"] {
        let mixed = root.create_child(format!("conflict-{existing}"))?;
        immutable(&mixed, existing, b"unrelated validator pins")?;
        let mut conflict = args.clone();
        let index = conflict.iter().position(|arg| arg == "--output").unwrap() + 1;
        conflict[index] = mixed.path().display().to_string();
        assert!(run(Options::try_parse_from(conflict)?.command).is_err());
        assert!(
            mixed
                .read_optional("policy.norito", POLICY_LIMIT)?
                .is_none()
        );
    }
    run(Options::try_parse_from(args)?.command)?;
    let policy = commissioning::policy(&policy_path)?;
    let (original, id, label_pin, keys): (Vec<u8>, NetworkId, String, Vec<PublicKey>) = decode(
        &root
            .open_child("release")?
            .read("pins.norito", POLICY_LIMIT)?,
    )?;
    assert_eq!(
        (original, id, label_pin, keys),
        (
            genesis,
            network,
            policy.chain.clone(),
            policy.initial_keys.clone()
        )
    );
    let mut verifier = SumeragiPqVerifierV1::new(
        &block,
        network,
        label,
        policy.initial.clone(),
        policy.initial_keys.clone(),
    )?;
    verifier.verify_genesis(first)?;
    Ok(Operators {
        policy_path,
        export,
        archive,
        homes,
        responses,
        signers,
        verifier,
    })
}

fn round_trip() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = OwnerDirectory::open(tmp.path())?.create_private_child("deployment")?;
    let mut chain = NativeFinalityFixture::start_pq("stock-operator");
    let network = chain.network_id();
    let Operators {
        policy_path,
        export,
        archive,
        homes,
        mut responses,
        signers,
        mut verifier,
    } = commission(
        &root,
        chain.genesis().encode_wire()?,
        key(41).public_key(),
        chain.chain_id(),
        SCHEMA,
        chain.genesis_proof(),
        ConsensusMode::Permissioned,
    )?;
    let row = keyed_lobby(network);
    let session = row.session_id;
    let header = chain.next_header();
    let author = key(77);
    let mut tx = TransactionBuilder::new(
        network,
        AccountId::new(author.public_key().clone()),
        FeePaymentIntent::authority(vec![], None),
    );
    tx.set_creation_time(std::time::Duration::from_millis(
        header.creation_time_ms - 1,
    ));
    let tx = tx
        .with_instructions([OpenGameSessionV1::new(
            session,
            row.manifest.clone(),
            row.asset_definition.clone(),
            row.stake.clone(),
            row.deadline_height,
        )])
        .sign(author.private_key());
    let transaction = Hash::from(tx.hash_as_entrypoint());
    let mut builder = BlockBuilder::new(header);
    builder.push_transaction(tx);
    let mut block = builder.build(BlockSignatures::default());
    NativeFinalityFixture::install_network_results(&mut block, vec![Ok(Vec::new())]);
    let position = StateKeyV1 {
        table: "world.replay_game_sessions".into(),
        key: session.encode(),
    };
    let mut tree = KeyedStateTreeV1::new(SCHEMA, &AllocationBudget::new(16 * 1024 * 1024));
    let value = row.encode();
    tree.replace(&position, Some(&value)).unwrap();
    let proof = chain.certify_with_world_root(block, tree.root());
    let rows = KeyedStateRowsV1 {
        height: 2,
        block_hash: proof.block_header.hash(),
        schema_hash: SCHEMA,
        rows: vec![KeyedStateRowV1 {
            witness: tree.prove(&position).unwrap(),
            position,
            value: Some(value),
        }],
    };
    let challenge = verifier.challenge(&proof, None)?;
    let votes = (0..3_u8)
        .map(|i| {
            (
                i,
                Signature::try_new(signers[usize::from(i)].private_key(), challenge.message())
                    .unwrap(),
            )
        })
        .collect();
    let decision = PqArchivedDecisionV1 {
        proof,
        next_keys: None,
        beacon: None,
        votes,
    };
    let mut read = Read {
        source: Prefix {
            policy: policy_path.clone(),
            export: export.path().to_owned(),
            decision_export: None,
            height: 2,
        },
        session,
        row: Some(export.path().join("row.norito")),
    };
    let put = |rows: &KeyedStateRowsV1| -> Result<()> {
        export.write_atomic(
            "row.norito",
            &norito::encode_canonical(rows)?,
            PublishMode::Replace,
        )?;
        Ok(())
    };
    put(&rows)?;
    let mirror = root.create_child("public")?;
    assert!(publication::history(&read.source, mirror.path()).is_err());
    let served = mirror.open_child(hex::encode(network.as_bytes()))?;
    assert!(
        served
            .read_optional("history-1.stock", FRAME_LIMIT + 8)?
            .is_none()
    );
    assert!(publication::witness(&read, &homes[0]).is_err());
    immutable(
        &archive,
        "decision-00000000000000000002.norito",
        &norito::encode_canonical(&decision)?,
    )?;
    assert!(publication::witness(&read, &homes[3]).is_err());
    let mut wrong = rows.clone();
    wrong.height = 3;
    put(&wrong)?;
    assert!(publication::witness(&read, &homes[0]).is_err());
    wrong = rows.clone();
    wrong.rows[0].position.table = "world.game_sessions".into();
    put(&wrong)?;
    assert!(publication::witness(&read, &homes[0]).is_err());
    wrong = rows.clone();
    wrong.rows[0].value.as_mut().unwrap()[0] ^= 1;
    put(&wrong)?;
    assert!(publication::witness(&read, &homes[0]).is_err());
    put(&rows)?;
    read.session = Hash::new(b"another session");
    assert!(publication::witness(&read, &homes[0]).is_err());
    read.session = session;
    for home in homes.iter().take(3) {
        publication::witness(&read, home)?;
    }
    publication::witness(&read, &homes[0])?;
    let mut duplicate = responses.clone();
    duplicate[2] = responses[0].clone();
    assert!(publication::publish(&read, &duplicate, mirror.path()).is_err());
    publication::publish(&read, &responses, mirror.path())?;
    responses.reverse();
    publication::publish(&read, &responses, mirror.path())?;
    let receipt = |hash: Hash| -> Result<()> {
        run(Options::try_parse_from([
            "iroha-stock",
            "receipt",
            "--policy",
            policy_path.to_str().unwrap(),
            "--mirror",
            mirror.path().to_str().unwrap(),
            "--session",
            &hex::encode(session.as_ref()),
            "--transaction",
            &hex::encode(hash.as_ref()),
            "--height",
            "2",
        ])?
        .command)
    };
    // Receipt replay and live observations use disjoint output namespaces.
    // A live publisher can still exclude competing live writers.
    let live = served.open_ownership_lock("stock-publisher.lock")?;
    live.try_lock().map_err(std::io::Error::from)?;
    assert!(publication::publish(&read, &responses, mirror.path()).is_err());
    assert!(receipt(Hash::new(b"unexecuted")).is_err());
    receipt(transaction)?;
    drop(live);
    let writer = served.open_ownership_lock("stock-receipt.lock")?;
    writer.try_lock().map_err(std::io::Error::from)?;
    assert!(receipt(transaction).is_err());
    publication::publish(&read, &responses, mirror.path())?;
    drop(writer);
    receipt(transaction)?;
    let id = hex::encode(session.as_ref());
    let current = served.read(format!("current-{id}.stock"), FRAME_LIMIT + 8)?;
    assert_eq!(current[..8], 2_u64.to_be_bytes());
    assert_eq!(
        current,
        served.read(
            format!("receipt-{id}-{}.stock", hex::encode(transaction.as_ref())),
            FRAME_LIMIT + 8
        )?
    );
    // A retained subscription publishes an unchanged row against a new
    // authenticated execution. A missing selection must leave the stream usable.
    let directory = export.create_child("sessions")?;
    let retain = |proof: &KeyedStateRowsV1| -> Result<()> {
        immutable(
            &directory,
            &format!(
                "session-{id}-{:020}-{}.norito",
                proof.height,
                hex::encode(proof.block_hash.as_ref())
            ),
            &norito::encode_canonical(proof)?,
        )
    };
    retain(&rows)?;
    // The same authenticated execution collected by a different replica.
    let alternate = PqArchivedDecisionV1 {
        proof: decision.proof.clone(),
        next_keys: None,
        beacon: decision.beacon.clone(),
        votes: (1..4u8)
            .map(|i| {
                Ok((
                    i,
                    Signature::try_new(signers[usize::from(i)].private_key(), challenge.message())?,
                ))
            })
            .collect::<Result<_>>()?,
    };
    decision.verify(&mut verifier)?;
    let block = chain.block_with_submitted_work(chain.next_header());
    let proof = chain.certify_with_world_root(block, tree.root());
    let challenge = verifier.challenge(&proof, None)?;
    let votes = (0..3u8)
        .map(|i| {
            (
                i,
                Signature::try_new(signers[usize::from(i)].private_key(), challenge.message())
                    .unwrap(),
            )
        })
        .collect();
    let next_row = KeyedStateRowsV1 {
        height: 3,
        block_hash: proof.block_header.hash(),
        ..rows
    };
    retain(&next_row)?;
    immutable(
        &archive,
        "decision-00000000000000000003.norito",
        &norito::encode_canonical(&PqArchivedDecisionV1 {
            proof,
            next_keys: None,
            beacon: None,
            votes,
        })?,
    )?;
    let missing = hex::encode(Hash::new(b"no matching public row").as_ref());
    let request = format!("2 {missing}\n2 {id}\n3 {id}\n");
    let stream = |mode: Vec<String>, status: &str| -> Result<()> {
        let mut args = vec![
            "iroha-stock".to_owned(),
            "stream".to_owned(),
            "--policy".to_owned(),
            policy_path.display().to_string(),
            "--export".to_owned(),
            export.path().display().to_string(),
        ];
        args.extend(mode);
        let Command::Stream(task) = Options::try_parse_from(args)?.command else {
            return Err(eyre!("missing stream"));
        };
        let mut output = Vec::new();
        task.process(request.as_bytes(), &mut output)?;
        assert_eq!(
            String::from_utf8(output)?,
            format!("refused 2 {missing}\n{status} 2 {id}\npublished 3 {id}\n")
        );
        Ok(())
    };
    // A second export contains only public decisions. It has no genesis
    // proof, session rows or custody. Select it explicitly, and never fill
    // gaps from the complete local history.
    let replica = root.create_child("decisions")?;
    let shared = replica.create_child("archive")?;
    let witness_args = |slot: usize| {
        vec![
            "--decision-export".to_owned(),
            replica.path().display().to_string(),
            "witness".to_owned(),
            "--home".to_owned(),
            homes[slot].display().to_string(),
        ]
    };
    let refused = stream(witness_args(1), "published").unwrap_err();
    assert!(refused.to_string().contains("unavailable decision at 2"));
    let first_name = "decision-00000000000000000002.norito";
    let second_name = "decision-00000000000000000003.norito";
    immutable(&shared, first_name, &norito::encode_canonical(&alternate)?)?;
    // The shared quorum omitted slot zero. Its vote file must come only
    // from the witness's own export, even if a shared vote file exists.
    immutable(&shared, "vote-00000000000000000002.norito", b"untrusted")?;
    let refused = stream(witness_args(0), "published").unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("unavailable local execution vote at 2")
    );
    let refused = stream(witness_args(1), "published").unwrap_err();
    assert!(refused.to_string().contains("unavailable decision at 3"));
    immutable(
        &shared,
        second_name,
        &archive.read(second_name, PqArchivedDecisionV1::MAX_BYTES)?,
    )?;
    stream(witness_args(1), "published")?;
    run(Options::try_parse_from([
        "iroha-stock",
        "history",
        "--policy",
        policy_path.to_str().unwrap(),
        "--export",
        export.path().to_str().unwrap(),
        "--decision-export",
        replica.path().to_str().unwrap(),
        "--height",
        "2",
        "--mirror",
        mirror.path().to_str().unwrap(),
    ])?
    .command)?;
    // The replica cannot redirect height two to another genuine decision.
    shared.write_atomic(
        first_name,
        &archive.read(second_name, PqArchivedDecisionV1::MAX_BYTES)?,
        PublishMode::Replace,
    )?;
    let refused = stream(witness_args(1), "published").unwrap_err();
    assert!(refused.to_string().contains("unavailable decision at 2"));

    // A valid retained row at height two must not hide a wrong staged
    // proof. Height three still succeeds without starting another stream.
    let staged = root.create_child("torii")?;
    let frame = norito::encode_canonical(&next_row)?;
    for height in [2, 3] {
        immutable(
            &staged,
            &format!("session-{id}-{height:020}.norito"),
            &frame,
        )?;
    }
    let staged_args = || vec!["--rows".to_owned(), staged.path().display().to_string()];
    for (slot, home) in homes.iter().take(3).enumerate() {
        let mut mode = if slot == 0 { staged_args() } else { vec![] };
        mode.extend([
            "witness".into(),
            "--home".into(),
            home.display().to_string(),
        ]);
        stream(mode, if slot == 0 { "refused" } else { "published" })?;
    }
    let mut args = vec![
        "publish".into(),
        "--mirror".into(),
        mirror.path().display().to_string(),
    ];
    for dir in &responses {
        args.extend(["--responses".to_owned(), dir.display().to_string()]);
    }
    let original_page = served.read("history-2.stock", FRAME_LIMIT + 8)?;
    let replace_page =
        |bytes: &[u8]| served.write_atomic("history-2.stock", bytes, PublishMode::Replace);
    let mut corrupt_page = original_page.clone();
    *corrupt_page.last_mut().unwrap() ^= 1;
    replace_page(&corrupt_page)?;
    assert!(publication::history(&read.source, mirror.path()).is_err());
    assert_eq!(
        served.read("history-2.stock", FRAME_LIMIT + 8)?,
        corrupt_page
    );
    replace_page(&original_page)?;
    archive.write_atomic(
        "decision-00000000000000000002.norito",
        &norito::encode_canonical(&alternate)?,
        PublishMode::Replace,
    )?;
    // Switch input after height two. Keep the original page, then extend
    // it through height three and reverify the original transaction.
    let mut staged_mode = staged_args();
    staged_mode.extend(args.iter().cloned());
    stream(staged_mode, "refused")?;
    stream(args, "published")?;
    assert_eq!(
        served.read("history-2.stock", FRAME_LIMIT + 8)?,
        original_page
    );
    // Backfill an old execution. Its receipt is still valid and cannot
    // roll back the current observation or change any original bytes.
    publication::publish(&read, &responses, mirror.path())?;
    receipt(transaction)?;
    assert_eq!(
        served.read(format!("current-{id}.stock"), FRAME_LIMIT + 8)?[..8],
        3u64.to_be_bytes()
    );
    assert_eq!(
        served.read(
            format!("receipt-{id}-{}.stock", hex::encode(transaction.as_ref())),
            FRAME_LIMIT + 8
        )?,
        current
    );
    Ok(())
}
