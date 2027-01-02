//! Original signed seven-seat genesis and two PQ draws through a four-seat
//! replacement. The native execution roots and enrollment keys are fixtures.

use super::*;
use iroha_crypto::Signature;
use iroha_data_model::sumeragi_finality::{
    pq_beacon::fixture, test_fixtures::NativeFinalityFixture,
};

fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::MlDsa).unwrap()
}

fn public(keys: &[KeyPair]) -> Vec<PublicKey> {
    keys.iter().map(|k| k.public_key().clone()).collect()
}

fn write_decision(
    archive: &PrivateDirectory,
    verifier: &mut SumeragiPqVerifierV1,
    proof: SumeragiFinalityProof,
    voters: &[KeyPair],
    next_keys: Option<Vec<PublicKey>>,
    beacon: Option<Vec<u8>>,
) -> Result<()> {
    let height = proof.height();
    let challenge =
        verifier.challenge_with_beacon(&proof, next_keys.as_deref(), beacon.as_deref())?;
    let mut votes = Vec::new();
    for (i, signer) in voters.iter().take(challenge.quorum()).enumerate() {
        votes.push((
            u8::try_from(i)?,
            Signature::try_new(signer.private_key(), challenge.message())?,
        ));
    }
    let decision = PqArchivedDecisionV1 {
        proof,
        votes,
        next_keys,
        beacon,
    };
    decision.verify(verifier)?;
    immutable(
        archive,
        &format!("decision-{height:020}.norito"),
        &norito::encode_canonical(&decision)?,
    )
}

fn prepare_export(
    export: &PrivateDirectory,
    chain: &mut NativeFinalityFixture,
    initial: &[KeyPair],
) -> Result<Vec<PublicKey>> {
    let archive = export.create_child("archive")?;
    let first = chain.genesis_proof();
    immutable(
        export,
        "genesis-proof.norito",
        &norito::encode_canonical(first)?,
    )?;
    let mut voter = SumeragiPqVerifierV1::new(
        chain.genesis(),
        chain.network_id(),
        chain.chain_id(),
        first.committee.clone(),
        public(initial),
    )?;
    voter.verify_genesis(first)?;
    let elected = (140..144).map(key).collect::<Vec<_>>();
    for boundary in [4, 8] {
        let round = chain.pq_beacon_round();
        let freeze = norito::encode_canonical(&fixture::proposal(&round))?;
        let marker = round.freeze_marker(&freeze)?;
        let block = chain.block_with_submitted_work(chain.next_header());
        let proof = chain.certify_beacon_freeze(block, &marker);
        write_decision(&archive, &mut voter, proof, initial, None, Some(freeze))?;
        let frozen = voter.frozen_beacon().unwrap();
        let opening =
            norito::encode_canonical(&fixture::opening(&round, *frozen.parent(), &[0, 1, 2]))?;
        let draw = frozen.verify_opening(&opening)?;
        let proof = chain.certify_pq_draw(&draw.control());
        write_decision(&archive, &mut voter, proof, initial, None, Some(opening))?;
        let [handoff, successor] = chain.certify_pq_boundary(&draw, (boundary == 4).then_some(4));
        let next = if boundary == 4 { initial } else { &elected };
        write_decision(
            &archive,
            &mut voter,
            handoff,
            initial,
            Some(public(next)),
            None,
        )?;
        write_decision(&archive, &mut voter, successor, next, None, None)?;
    }
    Ok(chain
        .latest()
        .committee
        .iter()
        .map(|member| member.public_key.clone())
        .collect())
}

fn run_handoff() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = OwnerDirectory::open(tmp.path())?.create_private_child("deployment")?;
    let mut chain = NativeFinalityFixture::start_pq_beacon_with_seats("stock-rotation", 7);
    let network = chain.network_id();
    let initial = (100..107).map(key).collect::<Vec<_>>();
    let genesis = chain.genesis().encode_wire()?;
    immutable(&root, "genesis.norito", &genesis)?;
    let export = root.create_child("export")?;
    let selected = prepare_export(&export, &mut chain, &initial)?;
    assert_eq!(selected.len(), 4);
    let output = root.path().join("pins");
    let mut args = vec![
        "iroha-stock".to_owned(),
        "policy".into(),
        "--genesis".into(),
        root.path().join("genesis.norito").display().to_string(),
        "--genesis-sha256".into(),
        hex::encode(Sha256::digest(&genesis)),
        "--network-id".into(),
        network.to_string(),
        "--chain".into(),
        chain.chain_id().to_owned(),
        "--genesis-authority".into(),
        key(41).public_key().to_string(),
        "--schema".into(),
        "ab".repeat(32),
        "--first".into(),
        "9".into(),
        "--last".into(),
        "12".into(),
        "--output".into(),
        output.display().to_string(),
    ];
    for (i, (member, signer)) in chain
        .genesis_proof()
        .committee
        .iter()
        .zip(&initial)
        .enumerate()
    {
        let name = format!("execution-{i}.norito");
        let enrollment = (member.public_key.clone(), signer.public_key().clone());
        immutable(&root, &name, &norito::encode_canonical(&enrollment)?)?;
        args.extend([
            "--execution".to_owned(),
            root.path().join(name).display().to_string(),
        ]);
    }
    for (i, member) in selected.iter().enumerate() {
        let name = format!("witness-{i}.norito");
        let enrollment = (
            member.clone(),
            key(160 + u8::try_from(i)?).public_key().clone(),
        );
        immutable(&root, &name, &norito::encode_canonical(&enrollment)?)?;
        args.extend([
            "--witness".to_owned(),
            root.path().join(name).display().to_string(),
        ]);
    }

    let handoff = [
        "--handoff-export".to_owned(),
        export.path().display().to_string(),
    ];
    let mut missing_pq = args.clone();
    missing_pq.extend(handoff.clone());
    assert!(Options::try_parse_from(missing_pq).is_err());
    args.push("--pq-beacon".into());
    assert!(run(Options::try_parse_from(args.clone())?.command).is_err());
    args.extend(handoff);

    // Correct final handoff bytes cannot compensate for a missing original
    // freeze in the preceding epoch.
    let incomplete = root.create_child("incomplete")?;
    immutable(
        &incomplete,
        "genesis-proof.norito",
        &norito::encode_canonical(chain.genesis_proof())?,
    )?;
    let partial = incomplete.create_child("archive")?;
    let archive = export.open_child("archive")?;
    for height in 2..=8 {
        let mut decision = PqArchivedDecisionV1::read(archive.path(), height)?;
        if height == 2 {
            assert!(decision.beacon.take().is_some());
        }
        immutable(
            &partial,
            &format!("decision-{height:020}.norito"),
            &norito::encode_canonical(&decision)?,
        )?;
    }
    // An unrelated ML-DSA witness, or a valid earlier handoff to a different
    // committee, must fail before either output is written.
    let unrelated = (key(169).public_key().clone(), key(170).public_key().clone());
    immutable(
        &root,
        "other.norito",
        &norito::encode_canonical(&unrelated)?,
    )?;
    for (flag, value) in [
        ("--handoff-export", incomplete.path().display().to_string()),
        (
            "--witness",
            root.path().join("other.norito").display().to_string(),
        ),
        ("--first", "5".into()),
        ("--first", "8".into()),
    ] {
        let mut wrong = args.clone();
        let index = wrong.iter().position(|arg| arg == flag).unwrap() + 1;
        wrong[index] = value;
        assert!(run(Options::try_parse_from(wrong)?.command).is_err());
        assert!(!output.exists());
    }
    run(Options::try_parse_from(args)?.command)?;
    let path = output.join("policy.norito");
    let installed = policy(&path)?;
    check_renewal(&root, &path, &installed)?;
    assert_eq!(installed.initial_keys, public(&initial));
    assert!(
        selected
            .iter()
            .eq(installed.witnesses.iter().map(|(native, _)| native))
    );
    let mut wallet = StockHistoryV1::new(&installed.encode_frame()?, network, None)?;
    let mirror = root.create_child("mirror")?;
    publication::history(
        &Prefix {
            policy: path,
            export: export.path().to_owned(),
            decision_export: None,
            height: 9,
        },
        mirror.path(),
    )?;
    let served = mirror.open_child(hex::encode(network.as_bytes()))?;
    for height in 1..=9_u64 {
        let page = served.read(format!("history-{height}.stock"), FRAME_LIMIT + 8)?;
        assert_eq!(wallet.advance(&page[8..], 9)?, height);
    }
    Ok(())
}

// Keep the old and new intervals independently anchored to the original
// seven validators even though the successor has four new witnesses.
fn check_renewal(
    root: &PrivateDirectory,
    path: &Path,
    installed: &StockDeploymentPolicyV1,
) -> Result<()> {
    let StockDeploymentPolicyV1::Strict(pins) = installed else {
        return Err(eyre!("expected strict PQ handoff"));
    };
    let mut prior = pins.clone();
    prior.first = 2;
    prior.last = 8;
    prior.witnesses = prior
        .initial
        .iter()
        .enumerate()
        .map(|(i, seat)| {
            (
                seat.public_key.clone(),
                key(190 + i as u8).public_key().clone(),
            )
        })
        .collect();
    let original = norito::encode_canonical(&prior)?;
    immutable(root, "previous.norito", &original)?;
    run(Options::try_parse_from([
        "iroha-stock",
        "verify-renewal",
        "--network-id",
        &pins.network.to_string(),
        "--previous",
        &root.path().join("previous.norito").display().to_string(),
        "--policy",
        &path.display().to_string(),
    ])?
    .command)?;
    let next = installed.encode_frame()?;
    assert!(renewal::check(&next, &original, pins.network).is_err());
    assert!(renewal::check(&original, &original, pins.network).is_err());
    for last in [7, 9, u64::MAX] {
        let mut altered = prior.clone();
        altered.last = last;
        assert!(renewal::check(&norito::encode_canonical(&altered)?, &next, pins.network).is_err());
    }
    let reject = |candidate: &StockFinalityPolicyV1| -> Result<()> {
        let changed = norito::encode_canonical(candidate)?;
        // Both policies are valid independently, but belong to different deployments.
        decode_policy(&changed)?.checked_parts()?;
        assert!(renewal::check(&original, &changed, pins.network).is_err());
        Ok(())
    };
    let mut alternate = pins.clone();
    alternate.initial_keys.swap(0, 1);
    reject(&alternate)?;
    let mut changed = pins.clone();
    changed.schema = StockStatePolicyV1::Keyed([0x6c; 32]);
    reject(&changed)?;
    Ok(())
}

#[test]
fn commissioned_witness_roster_follows_verified_pq_replacement() -> Result<()> {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(run_handoff)?
        .join()
        .unwrap()
}
