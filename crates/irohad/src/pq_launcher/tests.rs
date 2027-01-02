//! Disposable local fixtures exercise enrollment, startup and custody loss.

use super::*;
use iroha_core::sumeragi::finality::pq::service::PqFinalityRuntimeV1;
use iroha_data_model::sumeragi_finality::{
    SumeragiFinalityProof, test_fixtures::NativeFinalityFixture,
};
use iroha_model_base::peer::PeerId;

fn identity(key: &PublicKey) -> NodeIdentity {
    NodeIdentity {
        node_id: PeerId::new(key.clone()),
        config_fingerprint: Hash::new(b"PQ launcher test"),
    }
}

fn public_inputs(fixture: &NativeFinalityFixture) -> Enrollment {
    let authority = fixture
        .genesis()
        .external_transactions()
        .next()
        .unwrap()
        .bound_authority_witness()
        .unwrap()
        .view()
        .single_public_key()
        .unwrap();
    Enrollment {
        network_id: fixture.network_id(),
        genesis_authority: authority,
        validator: fixture.genesis_proof().committee[0].public_key.clone(),
        replicas: 3,
        retain_public_stock: true,
    }
}

fn recovered(fixture: &NativeFinalityFixture) -> RecoveredGenesisV1 {
    RecoveredGenesisV1 {
        network: fixture.network_id(),
        chain: fixture.chain_id().to_owned(),
        proof: fixture.genesis_proof().clone(),
    }
}

fn private(cwd: &Path) -> io::Result<PrivateDirectory> {
    OwnerDirectory::open(cwd)?.open_private_child(ROOT)
}

#[test]
fn fresh_enrollment_reopens_only_original_identity_intent_and_genesis() -> io::Result<()> {
    let fixture = NativeFinalityFixture::start_pq("enrollment");
    let source = recovered(&fixture);
    let local = public_inputs(&fixture);
    let node = identity(&local.validator);
    let holders = source
        .proof
        .committee
        .iter()
        .map(|_| tempfile::tempdir())
        .collect::<io::Result<Vec<_>>>()?;
    let mut keys = Vec::new();
    for (member, home) in source.proof.committee.iter().zip(&holders) {
        let mut own = local.clone();
        own.validator = member.public_key.clone();
        enroll(home.path(), own.clone(), false)?;
        assert!(enroll(home.path(), own, false).is_err());
        let root = private(home.path())?;
        let private = root.open_child("beacon-custody")?;
        private.open_child("keys")?;
        private.open_child("deliveries")?;
        assert!(iroha_core::sumeragi::pq_beacon::live::provision(&private).is_err());
        let persisted: Enrollment = decode(&root.open_child("custody")?.read(LOCAL, 8192)?)?;
        assert!(persisted.retain_public_stock);
        let export = root.open_child("export")?;
        let (validator, execution): (PublicKey, PublicKey) =
            decode(&export.read(ENROLLMENT, 8192)?)?;
        assert_eq!(validator, member.public_key);
        assert!(is_mldsa(&execution));
        assert_ne!(validator, execution);
        assert!(!keys.contains(&execution));
        assert!(export.read_optional(SEED, 32)?.is_none());
        keys.push(execution);
    }
    let cwd = holders[0].path();
    let root = private(cwd)?;
    let export = root.open_child("export")?;
    let pins = (
        fixture.genesis().encode_wire().unwrap(),
        source.network,
        source.chain.clone(),
        keys,
    );
    let frame = encode(&pins, PIN_LIMIT)?;
    let mut trailing = frame.clone();
    trailing.push(0);
    assert!(decode::<Pins>(&trailing).is_err());
    // A replica cannot supply either the root pins or a genesis execution.
    let mirror = root.open_child("replicas")?.open_child("0")?;
    mirror.write_atomic("pins.norito", &frame, PublishMode::CreateNew)?;
    mirror.write_atomic(PROOF, b"untrusted", PublishMode::CreateNew)?;
    assert!(commission(cwd, &source, &node).is_err());
    assert!(export.read_optional(PROOF, PIN_LIMIT)?.is_none());
    root.write_atomic("pins.norito", &frame, PublishMode::CreateNew)?;
    let wrong = identity(&source.proof.committee[1].public_key);
    assert!(commission(cwd, &source, &wrong).is_err());

    let home = cwd.to_path_buf();
    let runtime = PqFinalityArchiveV1::deferred(move |recovered, identity| {
        commission(&home, recovered, identity)
    });
    assert!(runtime.game_session_retention().is_none());
    let worker = runtime.open(&source, &node)?;
    assert_eq!(worker.next_height(), Some(2));
    assert!(runtime.game_session_retention().is_some());
    assert!(runtime.game_session_retention().is_none());
    assert!(commission(cwd, &source, &node).is_err());
    drop(worker);
    drop(runtime);

    let proof: SumeragiFinalityProof = decode(&export.read(PROOF, PIN_LIMIT)?)?;
    assert_eq!(proof, source.proof);
    drop(commission(cwd, &source, &node)?);
    root.write_atomic(SESSIONS, b"malformed selection", PublishMode::CreateNew)?;
    let archive = commission(cwd, &source, &node)?;
    assert!(archive.game_session_retention().is_none());
    assert_eq!(archive.open(&source, &node)?.next_height(), Some(2));
    drop(archive);
    let vault = root.open_child("custody")?;
    for name in ["intent", SEED, LOCAL] {
        let original = vault.path().join(name);
        let parked = vault.path().join("parked");
        std::fs::rename(&original, &parked)?;
        assert!(commission(cwd, &source, &node).is_err());
        assert!(!original.exists());
        std::fs::rename(&parked, &original)?;
    }
    export.write_atomic(PROOF, b"changed", PublishMode::Replace)?;
    assert!(commission(cwd, &source, &node).is_err());
    assert_eq!(export.read(PROOF, PIN_LIMIT)?.as_slice(), b"changed");
    Ok(())
}

#[test]
fn rejects_mixed_roles_wrong_network_and_wrong_execution_slot() -> io::Result<()> {
    let fixture = NativeFinalityFixture::start_pq("independent pins");
    let local = public_inputs(&fixture);
    let source = recovered(&fixture);
    let keys: Vec<_> = source
        .proof
        .committee
        .iter()
        .map(|_| {
            KeyPair::try_random_with_algorithm(Algorithm::MlDsa)
                .unwrap()
                .public_key()
                .clone()
        })
        .collect();
    let wire = fixture.genesis().encode_wire().unwrap();
    let pins = (wire, local.network_id, source.chain.clone(), keys.clone());
    let plan = Plan::new();
    verify(&source, &local, pins.clone(), &keys[0], &plan)?;
    assert!(verify(&source, &local, pins.clone(), &keys[1], &plan).is_err());
    // A new execution signer can replay this validator's old assignment,
    // but cannot obtain a seat without an explicit handoff.
    let mut next = keys.clone();
    next[0] = KeyPair::try_random_with_algorithm(Algorithm::MlDsa)
        .unwrap()
        .public_key()
        .clone();
    assert!(verify(&source, &local, pins.clone(), &next[0], &plan).is_err());
    verify(
        &source,
        &local,
        pins.clone(),
        &next[0],
        &Plan::from([(100, next.clone())]),
    )?;
    next[2] = local.genesis_authority.clone();
    assert!(
        verify(
            &source,
            &local,
            pins.clone(),
            &keys[0],
            &Plan::from([(100, next)]),
        )
        .is_err()
    );
    let mut changed = pins.clone();
    changed.3[2] = source.proof.committee[2].public_key.clone();
    assert!(verify(&source, &local, changed, &keys[0], &plan).is_err());
    let mut changed = pins.clone();
    changed.2.push('x');
    assert!(verify(&source, &local, changed, &keys[0], &plan).is_err());
    let mut changed = pins.clone();
    changed.1 = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"wrong network"),
    ));
    assert!(verify(&source, &local, changed, &keys[0], &plan).is_err());
    let mut changed = local.clone();
    changed.genesis_authority = keys[1].clone();
    assert!(verify(&source, &changed, pins, &keys[0], &plan).is_err());
    let mut changed = local.clone();
    changed.genesis_authority = changed.validator.clone();
    assert!(validate_local(&changed).is_err());
    changed.genesis_authority = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .unwrap()
        .public_key()
        .clone();
    assert!(validate_local(&changed).is_err());
    Ok(())
}

#[test]
fn public_cli_and_live_session_selection_are_bounded_and_canonical() -> io::Result<()> {
    let fixture = NativeFinalityFixture::start_pq("manifest");
    let local = public_inputs(&fixture);
    let input = EnrollCommand::try_parse_from([
        "enroll",
        "--network-id",
        &local.network_id.to_string(),
        "--genesis-authority",
        &local.genesis_authority.to_string(),
        "--validator",
        &local.validator.to_string(),
        "--replicas",
        "3",
    ])
    .unwrap();
    let holder = tempfile::tempdir()?;
    let cwd = holder.path();
    assert!(!input.local.retain_public_stock);
    assert!(!input.omit_decision_export);
    enroll(cwd, input.local.clone(), input.omit_decision_export)?;
    let root = private(cwd)?;
    assert!(!omit_decisions(
        &root.open_child("custody")?,
        &input.local,
        false
    )?);
    let mut ids = [Hash::new(b"race-a"), Hash::new(b"race-b")];
    ids.sort_unstable();
    let one = ids[0].to_string();
    let two = ids[1].to_string();
    select_sessions(
        cwd,
        Sessions::try_parse_from(["sessions", &two, &one]).unwrap(),
    )?;
    let current = || -> io::Result<Vec<Hash>> { decode(&root.read(SESSIONS, 8192)?) };
    assert_eq!(current()?, ids);
    assert!(
        select_sessions(
            cwd,
            Sessions {
                replace: false,
                sessions: vec![ids[0]]
            }
        )
        .is_err()
    );
    assert!(
        select_sessions(
            cwd,
            Sessions {
                replace: true,
                sessions: vec![ids[0]; 2]
            }
        )
        .is_err()
    );
    assert!(
        select_sessions(
            cwd,
            Sessions {
                replace: true,
                sessions: Vec::new()
            }
        )
        .is_err()
    );
    assert_eq!(current()?, ids);
    select_sessions(
        cwd,
        Sessions::try_parse_from(["sessions", "--replace", &one]).unwrap(),
    )?;
    assert_eq!(current()?, vec![ids[0]]);
    assert!(Sessions::try_parse_from(["sessions", "invalid"]).is_err());
    Ok(())
}

#[test]
fn stock_enrollment_requires_the_signed_pq_schedule_from_genesis() {
    for (fixture, expected) in [
        (NativeFinalityFixture::start_pq_beacon("stock-pq"), true),
        (
            NativeFinalityFixture::start_mldsa_npos("stock-threshold"),
            false,
        ),
    ] {
        let mut local = public_inputs(&fixture);
        let source = recovered(&fixture);
        let keys = source
            .proof
            .committee
            .iter()
            .map(|_| {
                KeyPair::try_random_with_algorithm(Algorithm::MlDsa)
                    .unwrap()
                    .public_key()
                    .clone()
            })
            .collect::<Vec<_>>();
        let pins = (
            fixture.genesis().encode_wire().unwrap(),
            local.network_id,
            source.chain.clone(),
            keys.clone(),
        );
        let result = verify(&source, &local, pins.clone(), &keys[0], &Plan::new());
        assert_eq!(result.is_ok(), expected);
        // A generic execution archive on the very same chain carries no
        // authorization for Stock spending.
        local.retain_public_stock = false;
        verify(&source, &local, pins, &keys[0], &Plan::new()).unwrap();
    }
}

#[test]
fn decision_export_is_a_seat_local_choice_independent_of_session_proofs() -> io::Result<()> {
    let fixture = NativeFinalityFixture::start_pq("replica-export");
    let local = public_inputs(&fixture);
    let args = EnrollCommand::try_parse_from([
        "enroll",
        "--network-id",
        &local.network_id.to_string(),
        "--genesis-authority",
        &local.genesis_authority.to_string(),
        "--validator",
        &local.validator.to_string(),
        "--replicas",
        "3",
        "--retain-public-stock",
        "--omit-decision-export",
    ])
    .unwrap();
    assert!(args.omit_decision_export && args.local.retain_public_stock);
    let holder = tempfile::tempdir()?;
    enroll(holder.path(), args.local, args.omit_decision_export)?;
    let root = private(holder.path())?;
    let custody = root.open_child("custody")?;
    let (persisted, migration) = taira::load_enrollment(&root, &custody)?;
    assert!(persisted.retain_public_stock);
    assert!(omit_decisions(&custody, &persisted, migration)?);
    assert!(omit_decisions(&custody, &persisted, true).is_err());
    let mut other = persisted;
    other.validator = fixture.genesis_proof().committee[1].public_key.clone();
    assert!(omit_decisions(&custody, &other, false).is_err());
    custody.write_atomic(OMIT_DECISIONS, &[0], PublishMode::Replace)?;
    assert!(omit_decisions(&custody, &local, false).is_err());
    Ok(())
}
