//! Measure forced dispute fees on four local validators using the native gas schedule.
use super::*;
const MAX_VOTE_BYTES: usize =
    iroha_core::sumeragi::finality::pq::PqVoteCollectorV1::MAX_FRAME_BYTES;
include!("validator_pin.rs");
include!("validator_votes.rs");
include!("validator_audit.rs");
const TOKYO: &[u8; 10728] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../crates/iroha_core_privacy/tests/fixtures/stock/tokyo.controls"
));
const FINISH: u32 = 5364;

// Check the real private-directory API without starting a chain or writing
// any test bytes into a validator home.
#[test]
fn stock_forced_vote_file_delivery() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = OwnerDirectory::open(tmp.path().canonicalize()?)?;
    let mut roots = Vec::new();
    let name = format!("vote-{:020}.norito", 1800);
    for source in 0_u8..4 {
        let root = base.create_private_child(source.to_string())?;
        let archive = root.create_child("export")?.create_child("archive")?;
        archive.write_atomic(&name, &[source], PublishMode::CreateNew)?;
        let replicas = root.create_child("replicas")?;
        for slot in ["0", "1", "2"] {
            replicas.create_child(slot)?;
        }
        roots.push(root);
    }
    let delivery = VoteRelay::new(&roots)?;
    delivery.relay(1800)?;
    delivery.relay(1800)?;
    for (target, root) in roots.iter().enumerate() {
        let inputs = root.open_child("replicas")?;
        let others = (0_u8..4).filter(|&source| usize::from(source) != target);
        for (slot, source) in others.enumerate() {
            let staged = inputs
                .open_child(slot.to_string())?
                .read(&name, MAX_VOTE_BYTES)?;
            ensure!(staged.as_slice() == [source], "incorrect public vote route");
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires the private forced-validator launcher and four local PQ validators"]
fn stock_forced_validator_fees() -> Result<()> {
    run_game_gate(four_peers)
}

async fn four_peers() -> Result<()> {
    init_instruction_registry();
    let drivers = [test_key(81)?, test_key(82)?];
    let payer = test_key(83)?;
    let clock = test_key(87)?;
    let accounts = [
        account(&drivers[0]),
        account(&drivers[1]),
        account(&payer),
        account(&clock),
    ];
    let (recipe, schema) = founding_plan(Schedule::Fixed, HEIGHTS)?;
    let (builder, _profile) = wallet_profile(true, || {
        Pricing::OneXor.configure(game_network_builder(&accounts)?)
    })?;
    let mode = std::env::var("STOCK_PRIVATE_MODE")?;
    let prefixes: &[u32] = match mode.as_str() {
        "v1-short" => &[5352],
        "v1-full" => &[2682],
        _ => return Err(eyre!("invalid private benchmark mode")),
    };
    let builder = configure(builder, recipe)?;
    // The final four-peer comparison streams and verifies every original
    // block on each peer, sequentially. Allow time for over 7,000 reads
    // on the long runs. No consensus or driving deadline changes.
    let builder = if prefixes.contains(&2682) {
        builder.with_sync_timeout(Duration::from_secs(1800))
    } else {
        builder
    };
    let network = builder
        .with_config_layer(|layer| {
            layer.write("chain", METER_CHAIN);
        })
        .build();
    inspect_private_network(&network)?;
    let deployment = Deployment::commission(&network, schema, FIRST..=LAST, Schedule::Fixed)?;
    let result = timeout(Duration::from_secs(24 * 3600), async {
        network.start_all().await?;
        let relay = client(&network.peers()[0], &payer)?;
        let source = client(&network.peers()[0], &clock)?;
        network.ensure_blocks(1).await?;
        for (step, at) in HEIGHTS.into_iter().enumerate() {
            Box::pin(activate(&network, &relay, step, at)).await?;
        }
        for &prefix in prefixes {
            let mut audit = CostAudit::new(&deployment, account(&payer), prefix)?;
            let row = Box::pin(publish_prefix(&network, drivers.clone(), prefix)).await?;
            Box::pin(assert_replicas(&network, &row, 4)).await?;
            audit.begin(&network).await?;
            Box::pin(dispute(&network, &relay, &source, &mut audit, row)).await?;
            audit.finish()?;
            eprintln!("STOCK_FORCED_VERIFIED mode={mode} prefix={prefix} tick=5364 winner=1");
        }
        Ok::<(), eyre::Report>(())
    })
    .await;
    network.shutdown().await;
    result.map_err(|_| eyre!("private forced game timed out"))?
}

// Use node quotes in both groups. No synthetic gas input is accepted.
async fn pay(
    network: &Network,
    relay: &Client,
    audit: &mut CostAudit,
    phase: &str,
    op: impl Into<InstructionBox>,
) -> Result<()> {
    let tx = Pricing::OneXor.prepare(relay, op).await?;
    ensure!(
        relay
            .account_client()
            .submit_transaction_and_wait(&tx)
            .await?
            == tx.hash(),
        "signed {phase} transaction changed"
    );
    audit.record(network, phase, &tx).await
}

async fn dispute(
    network: &Network,
    relay: &Client,
    clock: &Client,
    audit: &mut CostAudit,
    start: ReplayGameSessionV1,
) -> Result<()> {
    let session_id = start.session_id;
    let gameplay = [test_key(91)?, test_key(92)?];
    let digest = game_message_hash_v1(
        &start.network_id,
        "challenge",
        &(session_id, start.epoch, 0_u8),
    );
    pay(
        network,
        relay,
        audit,
        "challenge",
        ChallengeGameSessionV1 {
            session_id,
            epoch: start.epoch,
            slot: 0,
            signature: Signature::new(gameplay[0].private_key(), digest.as_ref()),
        },
    )
    .await?;
    let selecting = record(relay, session_id).await?;
    let (height, ms) = audit
        .tip
        .ok_or_else(|| eyre!("challenge was not recorded"))?;
    ensure!(
        selecting.phase == GamePhaseV1::SelectingCheckpoint
            && selecting.deadline_height == height + 30
            && selecting.deadline_ms == ms + 180_000,
        "unexpected selection deadlines"
    );
    // Real certified block times, with a separate payer for background logs.
    let (mut h, mut t) = (height, ms);
    for n in 0..120_u32 {
        if selecting.deadline_passed(h, t) {
            break;
        }
        sleep(BLOCK_PAUSE).await;
        submit_instruction(
            clock,
            Log::new(
                Level::INFO,
                format!("Stock selection {session_id} heartbeat {n}"),
            ),
            fees(),
        )
        .await?;
        (h, t) = audit.wait_for_progress().await?;
    }
    ensure!(
        selecting.deadline_passed(h, t),
        "selection did not expire on both clocks"
    );
    pay(
        network,
        relay,
        audit,
        "advance",
        AdvanceGameDeadlineV1::new(session_id),
    )
    .await?;
    let mut row = record(relay, session_id).await?;
    ensure!(
        row.next_tick == start.next_tick
            && row.epoch == 0
            && row.forced_batches.is_empty()
            && row.checkpoint == start.checkpoint,
        "wrong selected prefix"
    );
    while row.next_tick < FINISH {
        row = Box::pin(turn(network, relay, audit, &gameplay, row)).await?;
    }
    ensure!(
        row.phase == GamePhaseV1::AwaitingProof
            && row.next_tick == FINISH
            && row.checkpoint == start.checkpoint
            && row.forced_batches.len() == usize::try_from((FINISH - start.next_tick) / 6)?,
        "forced suffix did not finish from the signed prefix"
    );
    validate_retained_stock_history_v1(&row)?;
    let (proof, outcome) = derive_stock_settlement_v1(&row)?;
    verify_stock_settlement_v1(&row, &proof, &outcome)?;
    ensure!(
        outcome.terminal_tick == FINISH && outcome.winner_slots == [1],
        "unexpected race result"
    );
    let accounts = [
        row.participants[0].account.clone(),
        row.participants[1].account.clone(),
    ];
    let before = driver_funds(network, &accounts).await?;
    pay(
        network,
        relay,
        audit,
        "payout",
        SettleStockSessionV1::new(session_id, proof, outcome.clone()),
    )
    .await?;
    let settled = record(relay, session_id).await?;
    ensure!(
        settled.phase == GamePhaseV1::Settled
            && settled.result.as_ref() == Some(&outcome)
            && settled.liability.is_zero()
            && settled
                .payout_claims
                .iter()
                .all(|claim| claim.remaining.is_zero()),
        "unpaid or divergent Stock award"
    );
    validate_retained_stock_history_v1(&settled)?;
    Box::pin(assert_replicas(network, &settled, 4)).await?;
    let after = driver_funds(network, &accounts).await?;
    ensure!(
        after[0] == before[0] && after[1].checked_sub(&before[1])? == Quantity::from(PRIZE),
        "incorrect final driver balances"
    );
    Ok(())
}

async fn driver_funds(network: &Network, accounts: &[AccountId; 2]) -> Result<[Quantity; 2]> {
    let funds = balances(network, accounts).await?;
    let amounts = funds["drivers"]
        .as_array()
        .ok_or_else(|| eyre!("missing driver funds"))?;
    ensure!(amounts.len() == 2, "expected both balances");
    Ok([
        amounts[0]
            .as_str()
            .ok_or_else(|| eyre!("missing first balance"))?
            .parse()?,
        amounts[1]
            .as_str()
            .ok_or_else(|| eyre!("missing second balance"))?
            .parse()?,
    ])
}

// Reference controls make prices comparable. Each signature covers just the
// next six ticks and is produced only after the preceding pair is final.
async fn turn(
    network: &Network,
    relay: &Client,
    audit: &mut CostAudit,
    keys: &[KeyPair; 2],
    row: ReplayGameSessionV1,
) -> Result<ReplayGameSessionV1> {
    ensure!(
        row.phase == GamePhaseV1::ForcedCommit
            && row.next_tick.is_multiple_of(6)
            && row.epoch == u64::try_from(row.forced_batches.len())?,
        "stale input frontier"
    );
    let session_id = row.session_id;
    let offset = 2 * usize::try_from(row.next_tick)?;
    let window = TOKYO
        .get(offset..offset + 12)
        .ok_or_else(|| eyre!("incomplete control window"))?;
    let mut openings = Vec::new();
    let mut inputs = Vec::new();
    for slot in 0_u8..2 {
        let payload: Vec<u8> = window
            .chunks_exact(2)
            .flat_map(|frame| u16::from(frame[usize::from(slot)]).to_le_bytes())
            .collect();
        inputs.push(payload.clone());
        let reveal = GameInputRevealV1 {
            session_id,
            slot,
            epoch: row.epoch,
            start_tick: row.next_tick,
            payload,
            salt: Hash::new(rand::random::<[u8; 32]>()),
        };
        let mut input = GameInputCommitmentV1 {
            session_id,
            slot,
            epoch: row.epoch,
            start_tick: row.next_tick,
            commitment: game_input_commitment_v1(&row.network_id, &reveal),
            signature: Signature::from_bytes(&[]),
        };
        input.signature = Signature::new(
            keys[usize::from(slot)].private_key(),
            game_input_message_hash_v1(&row.network_id, &input).as_ref(),
        );
        pay(
            network,
            relay,
            audit,
            &format!("commit-{slot}"),
            CommitGameInputsV1::new(input),
        )
        .await?;
        openings.push(reveal);
    }
    let open = record(relay, session_id).await?;
    ensure!(
        open.phase == GamePhaseV1::ForcedReveal
            && open.epoch == row.epoch
            && open.input_commitments.iter().all(Option::is_some)
            && open.input_reveals.iter().all(Option::is_none),
        "both commitments must be final before disclosure"
    );
    for reveal in openings {
        pay(
            network,
            relay,
            audit,
            &format!("reveal-{}", reveal.slot),
            RevealGameInputsV1 { reveal },
        )
        .await?;
    }
    let next = record(relay, session_id).await?;
    let last = next
        .forced_batches
        .last()
        .ok_or_else(|| eyre!("no resolved batch"))?;
    ensure!(
        next.next_tick == row.next_tick + 6
            && next.epoch == row.epoch + 1
            && next.revision == row.revision + 4
            && next.forced_batches.len() == row.forced_batches.len() + 1
            && last.epoch == row.epoch
            && last.start_tick == row.next_tick
            && last.dnf_slots.is_empty()
            && last.inputs == inputs,
        "validator changed controls or skipped a decision"
    );
    Ok(next)
}

async fn publish_prefix(
    network: &Network,
    drivers: [KeyPair; 2],
    prefix: u32,
) -> Result<ReplayGameSessionV1> {
    let pricing = Pricing::OneXor;
    selection::check(network).await?;
    let clients = [
        client(&network.peers()[0], &drivers[0])?,
        client(&network.peers()[0], &drivers[1])?,
    ];
    let host = &clients[0];
    let session_id = Hash::new(format!("private-stock-forced-{prefix}").as_bytes());
    let mut rules = manifest(stock_application_id_v1(), stock_replay_profile_id_v1());
    rules.payout_policy = GamePayoutPolicyV1::EqualWinnersOrRefund;
    // Stake and Nexus charges use the test network's actual global XOR asset.
    let asset_definition: AssetDefinitionId =
        iroha_config::parameters::defaults::nexus::fees::fee_asset_id().parse()?;
    pricing
        .submit(
            host,
            OpenGameSessionV1 {
                session_id,
                manifest: rules.clone(),
                asset_definition: asset_definition.clone(),
                stake: Quantity::from(pricing.stake()),
                join_deadline_height: height(host).await? + 100,
            },
        )
        .await?;
    let opened = record(host, session_id).await?;
    ensure!(
        opened.network_id == network.network_id()
            && opened.session_id == session_id
            && opened.manifest == rules
            && opened.manifest_hash
                == game_message_hash_v1(&opened.network_id, "session-manifest", &rules)
            && opened.asset_definition == asset_definition
            && opened.stake == Quantity::from(pricing.stake())
            && opened.liability.is_zero()
            && opened.payout_claims.is_empty(),
        "Stock entry terms changed"
    );
    let gameplay = [test_key(91)?, test_key(92)?];
    for (slot, driver) in clients.iter().enumerate() {
        pricing
            .submit(
                driver,
                JoinGameSessionV1 {
                    session_id,
                    input_key: gameplay[slot].public_key().clone(),
                    application_data: vec![u8::try_from(slot)?],
                    resources: Vec::new(),
                    invitation: None,
                    expected_manifest_hash: opened.manifest_hash,
                    expected_asset_definition: asset_definition.clone(),
                    expected_stake: Quantity::from(pricing.stake()),
                },
            )
            .await?;
    }
    pricing
        .submit(host, StartGameSessionV1 { session_id })
        .await?;
    let started = record(host, session_id).await?;
    ensure!(
        started.phase == GamePhaseV1::Playing
            && started.participants.len() == 2
            && started.liability == Quantity::from(pricing.prize())
            && started.payout_claims.is_empty(),
        "unexpected Stock admission state"
    );
    for (slot, player) in started.participants.iter().enumerate() {
        ensure!(
            player.account == account(&drivers[slot])
                && player.input_key == *gameplay[slot].public_key()
                && player.application_data == [u8::try_from(slot)?],
            "unexpected Stock admission at slot {slot}"
        );
    }
    let replay = TOKYO[..usize::try_from(prefix)? * 2].to_vec();
    let checkpoint = derive_stock_checkpoint_v1(&started, &replay)?;
    ensure!(
        !checkpoint.terminal && checkpoint.tick == prefix,
        "wrong nonterminal prefix"
    );
    let mut signed = SignedStockCheckpointV1 {
        checkpoint,
        replay,
        signatures: Vec::new(),
    };
    let message = stock_checkpoint_message_v1(&started, &signed);
    for (slot, key) in gameplay.iter().enumerate() {
        signed.signatures.push(GameSlotSignatureV1 {
            slot: u8::try_from(slot)?,
            signature: Signature::new(key.private_key(), &message),
        });
    }
    let approved = pricing
        .prepare(
            host,
            CommitStockCheckpointV1 {
                session_id,
                checkpoint: signed.clone(),
                frontier: None,
            },
        )
        .await?;
    ensure!(
        host.account_client()
            .submit_transaction_and_wait(&approved)
            .await?
            == approved.hash(),
        "wrong Stock checkpoint confirmation"
    );
    let source = record(host, session_id).await?;
    ensure!(
        source.phase == GamePhaseV1::Playing
            && source.next_tick == prefix
            && source.checkpoint.as_ref() == Some(&signed)
            && source.participants == started.participants
            && source.verification_id.is_none()
            && source.result.is_none()
            && source.liability == Quantity::from(pricing.prize())
            && source.payout_claims.is_empty(),
        "consensus did not retain the signed Stock prefix"
    );
    Ok(source)
}
