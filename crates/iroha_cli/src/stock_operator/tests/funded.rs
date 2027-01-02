//! Cross-crate rehearsal. Execution, fees and the keyed originals come from
//! Core. Only the auxiliary signing keys are created here, for this one run.
use super::*;
use iroha_core::sumeragi::finality::pq::archive::beacon_name;
use iroha_data_model::{
    sumeragi::epoch::{BeaconEpochBindingV1, ValidatorEpochDecisionV1},
    sumeragi_finality::pq_beacon::{MAX_FREEZE_BYTES, MAX_OPENING_BYTES},
};
use iroha_wallet::stock::StockBeaconVerifierV1;

#[test]
#[ignore = "requires STOCK_KEYED_GATE_DIR from the funded Core retention fixture"]
fn funded_keyed_receipts_from_core() {
    run_gate(ConsensusMode::Permissioned);
}

#[test]
#[ignore = "requires STOCK_KEYED_GATE_DIR from the funded Core PQ beacon fixture"]
fn funded_pq_beacon_receipts_from_core() {
    run_gate(ConsensusMode::Npos);
}

fn run_gate(mode: ConsensusMode) {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(move || rehearse(mode))
        .unwrap()
        .join()
        .unwrap()
        .unwrap();
}

// The wallet's pinned policy and original published bytes are its only
// inputs. Losing the freeze, opening or handoff must neither advance its
// lineage nor discard the previous signed purchase under review.
fn advance_pq_page(
    history: &mut StockHistoryV1,
    beacon: &mut StockBeaconVerifierV1,
    height: u64,
    through: u64,
    frame: &[u8],
) -> Result<()> {
    if (4..=6).contains(&height) {
        let mut stripped: StockHistoryPageV1 = decode(frame)?;
        let [step] = stripped.successors.as_mut_slice() else {
            return Err(eyre!("expected one PQ successor at {height}"));
        };
        if height == 6 {
            ensure!(step.next_keys.take().is_some(), "missing execution handoff");
        } else {
            ensure!(step.beacon.take().is_some(), "missing PQ sideframe");
        }
        let incomplete = stripped.encode_frame()?;
        ensure!(
            history.advance(&incomplete, through).is_err()
                && beacon.advance(&incomplete).is_err()
                && history.height() == height - 1
                && beacon.height() == height - 1,
            "incomplete PQ decision advanced a wallet reader at {height}"
        );
    }
    ensure!(
        beacon.advance(frame)? == height && beacon.last_draw().is_some() == (height >= 5),
        "unexpected independent wallet beacon at {height}"
    );
    Ok(())
}

fn rehearse(mode: ConsensusMode) -> Result<()> {
    let path = PathBuf::from(
        std::env::var_os("STOCK_KEYED_GATE_DIR")
            .ok_or_else(|| eyre!("missing STOCK_KEYED_GATE_DIR"))?,
    );
    ensure!(
        path.is_absolute(),
        "expected an absolute Core gate directory"
    );
    let input = PrivateDirectory::open(&path)?;
    let (genesis, authority, chain, schema, session): (Vec<u8>, PublicKey, String, [u8; 32], Hash) =
        decode(&input.read("gate.norito", POLICY_LIMIT)?)?;
    let id = hex::encode(session.as_ref());
    let proof = |h| -> Result<SumeragiFinalityProof> {
        decode(&input.read(
            format!("proof-{h}.norito"),
            PqArchivedDecisionV1::MAX_NATIVE_BYTES,
        )?)
    };
    let tmp = tempfile::tempdir()?;
    let root = OwnerDirectory::open(tmp.path())?.create_private_child("deployment")?;
    let Operators {
        policy_path,
        export,
        archive,
        homes,
        responses,
        signers,
        mut verifier,
    } = commission(&root, genesis, &authority, &chain, schema, &proof(1)?, mode)?;
    let assignment = commissioning::policy(&policy_path)?;
    let network = assignment.network;
    let policy = iroha_fs::read_regular(&policy_path, POLICY_LIMIT)?;
    let mut reader = StockHistoryV1::new(&policy, network, None)?;
    let pq = mode == ConsensusMode::Npos;
    let mut beacon_reader = if pq {
        // Pin the commissioned bytes before writing the public mirror. The
        // game and the fresh desktop process compare this independently.
        println!(
            "\nSTOCK_KEYED_POLICY_SHA256={}",
            hex::encode(Sha256::digest(&policy))
        );
        Some(StockBeaconVerifierV1::new(
            &decode_framed_signed_block(&assignment.genesis)?,
            network,
            &assignment.chain,
            assignment.initial.clone(),
            assignment.initial_keys.clone(),
        )?)
    } else {
        None
    };
    // Optional public artifacts for the independent game / native SDK gate.
    // Never preserve the temporary test signers or modify an existing directory.
    let mirror = if let Some(selected) = std::env::var_os("STOCK_KEYED_MIRROR_DIR") {
        let output = PathBuf::from(selected);
        let parent = output.parent().ok_or_else(|| eyre!("no output parent"))?;
        let target = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .canonicalize()?;
        ensure!(
            parent.starts_with(target) && parent.canonicalize()? == parent,
            "expected a canonical parent below target"
        );
        let dir = OwnerDirectory::open(parent)?.create_private_child(
            output
                .file_name()
                .ok_or_else(|| eyre!("missing mirror name"))?,
        )?;
        immutable(&dir, "policy.norito", &policy)?;
        dir
    } else {
        root.create_child("public")?
    };
    let mut prior = None;
    let mut count = 0u64;
    for height in 2..=64 {
        let original = proof(height)?;
        let expected = pq && matches!(height, 4 | 5);
        ensure!(
            verifier.required_beacon_height() == expected.then_some(height),
            "unexpected authenticated PQ beacon schedule at {height}"
        );
        let limit = if height == 5 {
            MAX_OPENING_BYTES
        } else {
            MAX_FREEZE_BYTES
        };
        let beacon = input
            .read_optional(beacon_name(height), limit)?
            .map(|mut bytes| std::mem::take(&mut *bytes));
        ensure!(
            beacon.is_some() == expected,
            "wrong Core sideframes at {height}"
        );
        let next_keys = (pq && height == 6).then(|| assignment.initial_keys.clone());
        if expected {
            ensure!(
                verifier.challenge(&original, None).is_err(),
                "execution signer accepted a missing PQ sideframe"
            );
        }
        let challenge =
            verifier.challenge_with_beacon(&original, next_keys.as_deref(), beacon.as_deref())?;
        let votes = (0..u8::try_from(challenge.quorum())?)
            .map(|slot| {
                Ok((
                    slot,
                    Signature::try_new(
                        signers[usize::from(slot)].private_key(),
                        challenge.message(),
                    )?,
                ))
            })
            .collect::<Result<_>>()?;
        let decision = PqArchivedDecisionV1 {
            proof: original,
            next_keys,
            beacon,
            votes,
        };
        let block = decision.verify(&mut verifier)?;
        if pq {
            let schedule = &block.commitment().schedule;
            ensure!(
                block.commitment().beacon.is_none()
                    && schedule.current.authorization.beacon == BeaconEpochBindingV1::PqV1,
                "unexpected threshold beacon at {height}"
            );
            if height == 6 {
                let handoff = schedule
                    .boundary
                    .as_ref()
                    .ok_or_else(|| eyre!("missing PQ boundary"))?;
                ensure!(
                    handoff.next.authorization.decision == ValidatorEpochDecisionV1::Retain
                        && handoff.next.committee == schedule.current.committee,
                    "expected the initial committee to retain custody"
                );
            }
            if height == 7 {
                let draw = verifier
                    .last_beacon_draw()
                    .ok_or_else(|| eyre!("missing PQ draw"))?;
                ensure!(
                    schedule.current.authorization.first_height == 7
                        && schedule.current.leader_seed == draw.leader_seed(),
                    "successor did not use the verified draw"
                );
            }
        }
        let header = hex::encode(block.header().hash().as_ref());
        immutable(
            &archive,
            &format!("decision-{height:020}.norito"),
            &norito::encode_canonical(&decision)?,
        )?;
        let name = format!("session-{id}-{height:020}-{header}.norito");
        if input
            .open_child("sessions")?
            .read_optional(&name, MAX_STATE_ROWS_FRAME_BYTES_V1)?
            .is_none()
        {
            ensure!(
                prior.is_none(),
                "missing execution-time game row at {height}"
            );
            continue;
        }
        let mut entries = block.block().network_entrypoints();
        let tx = entries
            .next()
            .ok_or_else(|| eyre!("no Stock transaction"))?
            .hash();
        ensure!(
            entries.next().is_none(),
            "expected exactly one transaction at {height}"
        );
        let hash = hex::encode(tx.as_ref());
        let read = Read {
            source: Prefix {
                policy: policy_path.clone(),
                export: export.path().to_owned(),
                decision_export: None,
                height,
            },
            session,
            row: Some(path.join("sessions").join(&name)),
        };
        for home in homes.iter().take(3) {
            publication::witness(&read, home)
                .wrap_err_with(|| format!("could not witness {height}"))?;
        }
        publication::publish(&read, &responses, mirror.path())?;
        let mut args = vec![
            "iroha-stock".to_owned(),
            "receipt".to_owned(),
            "--policy".to_owned(),
            policy_path.display().to_string(),
            "--mirror".into(),
            mirror.path().display().to_string(),
            "--session".into(),
            id.clone(),
            "--transaction".into(),
            hash.clone(),
            "--height".into(),
            height.to_string(),
        ];
        if let Some(reviewed) = prior {
            args.extend(["--prior".to_owned(), format!("{reviewed}")]);
        }
        run(Options::try_parse_from(args.clone())?.command)
            .wrap_err_with(|| format!("receipt {height}"))?;

        // An independent wallet reader uses only the staged public files.
        let public = mirror.open_child(hex::encode(network.as_bytes()))?;
        let review = format!("review-{id}-{hash}.stock");
        ensure!(public.read_optional(&review, FRAME_LIMIT + 8)?.is_none());
        args.push("--publish-review".into());
        if let Some(at) = prior {
            run(Options::try_parse_from(args)?.command)?;
            ensure!(
                public.read(&review, FRAME_LIMIT + 8)?
                    == public.read(format!("observation-{id}-{at}.stock"), FRAME_LIMIT + 8)?,
                "published review changed the verified observation"
            );
        } else {
            ensure!(Options::try_parse_from(args).is_err());
        }
        while reader.height() < height {
            let h = reader.height() + 1;
            let page = public.read(format!("history-{h}.stock"), FRAME_LIMIT + 8)?;
            ensure!(
                page.starts_with(&h.to_be_bytes()),
                "wrong public page height"
            );
            if let Some(beacon) = &mut beacon_reader {
                advance_pq_page(&mut reader, beacon, h, height, &page[8..])?;
            }
            ensure!(
                reader.advance(&page[8..], height)? == h,
                "incorrect public history page"
            );
        }
        if let Some(beacon) = &beacon_reader {
            ensure!(
                beacon.last_draw() == verifier.last_beacon_draw(),
                "wallet reconstructed a different PQ draw"
            );
        }
        let observed = public.read(format!("receipt-{id}-{hash}.stock"), FRAME_LIMIT + 8)?;
        ensure!(
            observed.starts_with(&height.to_be_bytes()),
            "wrong receipt height"
        );
        let authenticated = reader.receipt(&observed[8..], session, tx, prior.is_none())?;
        ensure!(
            authenticated.tip.height == height
                && Some(&authenticated.tip.digest) == verifier.tip_digest(),
            "different wallet lineage"
        );
        println!(
            "STOCK_KEYED_RECEIPT={} {id} {height} {hash}",
            hex::encode(network.as_bytes())
        );
        count += 1;
        let row = &authenticated.session;
        println!(
            "funded keyed Stock H{height} {:?} liability={}",
            row.phase, row.liability
        );
        if row.phase == GamePhaseV1::Settled {
            if pq {
                ensure!(
                    height == 7
                        && row.terminal_at_height == Some(7)
                        && row.verification_id.is_some()
                        && row.stake == 3_u32.into()
                        && matches!(row.payout_claims.as_slice(), [award] if award.slot == 0 && award.amount == 6_u32.into()),
                    "expected the certified six-unit award after the PQ boundary"
                );
            }
            ensure!(
                count == 6
                    && row.participants.len() == 2
                    && row.stake > 0u32.into()
                    && row.liability == 0u32.into()
                    && !row.payout_claims.is_empty()
                    && row
                        .payout_claims
                        .iter()
                        .all(|claim| claim.remaining == 0u32.into()),
                "unexpected funded settlement"
            );
            return Ok(());
        }
        reader.review(&observed[8..], session)?;
        prior = Some(height);
    }
    Err(eyre!("missing funded settlement"))
}
