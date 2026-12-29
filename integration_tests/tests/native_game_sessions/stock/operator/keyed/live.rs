//! Four validators for a live race between two browsers and two wallets.
//! `sora-cars/scripts/test-stock-live-race.mjs` starts this gate and drives it
//! through one owner-only directory. The gate starts the network, keeps blocks
//! coming, stages public session rows, submits the settlement as an unrelated
//! payer and restarts a validator. It never holds a driver's spending key or
//! gameplay key, and it never submits an entry, a checkpoint or a dispute step.
use super::*;
use iroha_data_model::sumeragi_finality::KeyedStateRowsV1;
use std::collections::BTreeMap;

/// The race lasts 270 seconds and the checkpoint window at least 180 seconds.
/// Leave room for slow programs without coming near the end of the policy.
const LAST: u64 = 4_000;
/// Wallet evidence expires after 60 seconds, so a quiet network needs blocks.
/// This steady source is part of the test. No shipped program provides one.
const BLOCK_PAUSE: Duration = Duration::from_secs(4);
const STAKE: u32 = 1;
const PRIZE: u32 = 2;

#[test]
#[ignore = "started by sora-cars/scripts/test-stock-live-race.mjs with fresh local programs"]
fn two_wallets_race_live_and_settle_a_dispute() -> Result<()> {
    run_game_gate(live)
}

/// Where one external transaction ran, taken from a verified decision.
struct Applied {
    height: u64,
    executed: bool,
    fee: Option<String>,
}

/// Follows the archive of the first validator and verifies every decision.
struct Ledger {
    archive: PathBuf,
    verifier: SumeragiPqVerifierV1,
    next: u64,
    applied: BTreeMap<String, Applied>,
}

impl Ledger {
    fn new(deployment: &Deployment) -> Result<Self> {
        let policy = deployment.entry_policy()?;
        let pins: StockFinalityPolicyV1 = norito::decode_canonical_with_limits(
            &policy,
            norito::canonical_decode_limits(policy.len()),
        )?;
        let export = deployment.roots[0].open_child("export")?;
        Ok(Self {
            archive: export.open_child("archive")?.path().to_path_buf(),
            verifier: Deployment::verifier(&pins, &export)?,
            next: 2,
            applied: BTreeMap::new(),
        })
    }

    fn follow(&mut self) -> Result<()> {
        while self
            .archive
            .join(format!("decision-{:020}.norito", self.next))
            .try_exists()?
        {
            let block =
                PqArchivedDecisionV1::read(&self.archive, self.next)?.verify(&mut self.verifier)?;
            for (index, entry) in block.block().network_entrypoints().enumerate() {
                let TransactionEntrypoint::External(input) = entry else {
                    continue;
                };
                let (_, output) = block
                    .block()
                    .network_output_at(u32::try_from(index)?)
                    .ok_or_else(|| eyre!("missing execution output"))?;
                self.applied.insert(
                    hex::encode(input.hash_as_entrypoint().as_ref()),
                    Applied {
                        height: self.next,
                        executed: output.result.0.is_ok(),
                        fee: output
                            .result
                            .nexus_fee_receipt()
                            .map(|fee| fee.fee_amount.to_string()),
                    },
                );
            }
            self.next += 1;
        }
        Ok(())
    }

    fn locate(&self, hash: &str) -> json::Value {
        match self.applied.get(hash) {
            None => norito::json!({ "found": false, "verified": (self.next - 1) }),
            Some(at) => norito::json!({
                "found": true,
                "height": (at.height),
                "executed": (at.executed),
                "fee": (at.fee.clone().unwrap_or_default())
            }),
        }
    }
}

/// Stage one public row per height for the operator's witness and publisher
/// streams. The streams verify each row against their own archive.
struct Rows {
    dir: PrivateDirectory,
    session: Option<(Hash, String)>,
    reads: u64,
}

impl Rows {
    fn put(&self, id: &str, height: u64, bytes: &[u8]) -> Result<()> {
        let name = format!("session-{id}-{height:020}.norito");
        if self
            .dir
            .read_optional(&name, MAX_STATE_ROWS_FRAME_BYTES_V1)?
            .is_none()
        {
            self.dir
                .write_atomic(&name, bytes, PublishMode::CreateNew)?;
        }
        Ok(())
    }

    async fn stage(&mut self, network: &Network, deployment: &Deployment) -> Result<()> {
        let Some((_, id)) = self.session.clone() else {
            return Ok(());
        };
        // Validators retain a row at every height that changed the session.
        // The execution of each transaction is therefore always available.
        let retained = deployment.roots[0]
            .open_child("export")?
            .open_child("sessions")?;
        let prefix = format!("session-{id}-");
        for entry in std::fs::read_dir(retained.path())? {
            let name = entry?.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(height) = name
                .strip_prefix(&prefix)
                .and_then(|rest| rest.get(..20))
                .and_then(|digits| digits.parse().ok())
            else {
                continue;
            };
            let bytes = retained.read(name, MAX_STATE_ROWS_FRAME_BYTES_V1)?;
            self.put(&id, height, &bytes)?;
        }
        // At every other height an ordinary reader asks Torii for a proof.
        self.reads += 1;
        let Ok(path) = Box::pin(desktop::public_row(
            network,
            &network.peers()[0],
            &id,
            self.reads,
        ))
        .await
        else {
            // Before the opening executed there is nothing to prove.
            return Ok(());
        };
        let bytes = iroha_fs::read_regular(&path, MAX_STATE_ROWS_FRAME_BYTES_V1)?;
        let rows: KeyedStateRowsV1 = norito::decode_canonical_with_limits(
            &bytes,
            norito::canonical_decode_limits(bytes.len()),
        )?;
        self.put(&id, rows.height, &bytes)
    }
}

async fn live() -> Result<()> {
    init_instruction_registry();
    let path = std::env::var_os("STOCK_LIVE_EXCHANGE")
        .ok_or_else(|| eyre!("start this gate from test-stock-live-race.mjs"))?;
    let exchange = PrivateDirectory::open(path)?;
    let mut drivers = Vec::new();
    for slot in 0..2 {
        let public = exchange.read(format!("wallet-{slot}.bin"), 1952)?;
        ensure!(public.len() == 1952, "expected an ML-DSA-65 public key");
        drivers.push(AccountId::new(PublicKey::from_bytes(
            Algorithm::MlDsa,
            &public,
        )?));
    }
    let payer = test_key(83)?;
    ensure!(
        drivers[0] != drivers[1] && !drivers.contains(&account(&payer)),
        "expected three independent accounts"
    );
    let accounts = [drivers[0].clone(), drivers[1].clone(), account(&payer)];
    let (recipe, schema) = founding_plan(Schedule::Fixed, HEIGHTS)?;
    let (builder, _profile) = wallet_profile(true, || {
        Pricing::OneXor.configure(game_network_builder(&accounts)?)
    })?;
    let network = configure(entry::browser_transport(builder)?, recipe)?.build();
    let deployment = Deployment::commission(&network, schema, FIRST..=LAST, Schedule::Fixed)?;
    let result = Box::pin(timeout(
        Duration::from_mins(120),
        serve(&network, &deployment, &exchange, &payer, &drivers),
    ))
    .await;
    network.shutdown().await;
    result.map_err(|_| eyre!("live Stock race timed out"))?
}

fn reply(exchange: &PrivateDirectory, name: &str, value: &json::Value) -> Result<()> {
    exchange.write_atomic(name, &json::to_vec(value)?, PublishMode::CreateNew)?;
    Ok(())
}

async fn serve(
    network: &Network,
    deployment: &Deployment,
    exchange: &PrivateDirectory,
    payer: &KeyPair,
    drivers: &[AccountId],
) -> Result<()> {
    network.start_all().await?;
    let relay = client(&network.peers()[0], payer)?;
    network.ensure_blocks(1).await?;
    for (step, at) in HEIGHTS.into_iter().enumerate() {
        Box::pin(activate(network, &relay, step, at)).await?;
    }
    let mut rows = Rows {
        dir: OwnerDirectory::open(network.env_dir())?.create_private_child("live-rows")?,
        session: None,
        reads: 0,
    };
    let mut nodes = Vec::new();
    for (peer, root) in network.peers().iter().zip(&deployment.roots) {
        let home = root.path().parent().ok_or_else(|| eyre!("no home"))?;
        nodes.push(norito::json!({
            "torii": (peer.torii_url()),
            "home": (home.display().to_string()),
            "export": (root.path().join("export").display().to_string()),
            "replicas": (root.path().join("replicas").display().to_string())
        }));
    }
    let asset = iroha_config::parameters::defaults::nexus::fees::fee_asset_id();
    let network_hex = hex::encode(deployment.network.as_bytes());
    let policy = deployment.policy.path().join("policy.norito");
    reply(
        exchange,
        "network.json",
        &norito::json!({
            "network_hex": (network_hex),
            "asset": (asset.to_string()),
            "policy": (policy.display().to_string()),
            "mirror": (deployment.public.path().display().to_string()),
            "rows": (rows.dir.path().display().to_string()),
            "cli": (deployment.cli.display().to_string()),
            "first": (FIRST),
            "last": (LAST),
            "nodes": (nodes)
        }),
    )?;
    let mut ledger = Ledger::new(deployment)?;
    let mut request = 1_u64;
    let mut block_at = std::time::Instant::now();
    loop {
        if std::time::Instant::now() >= block_at {
            submit_instruction(
                &relay,
                iroha_data_model::isi::Log::new(
                    iroha_data_model::Level::INFO,
                    "steady block source of the live race test".into(),
                ),
                fees(),
            )
            .await?;
            rows.stage(network, deployment).await?;
            block_at = std::time::Instant::now() + BLOCK_PAUSE;
        }
        ledger.follow()?;
        if let Some(bytes) = exchange.read_optional(format!("request-{request}.json"), 4096)? {
            let asked: json::Value = json::from_slice(&bytes)?;
            let answer = match asked["kind"].as_str() {
                Some("track") => {
                    let id = asked["session"].as_str().unwrap_or_default().to_owned();
                    let session = session(&id)?;
                    ensure!(rows.session.is_none(), "one race per run");
                    rows.session = Some((session, id));
                    norito::json!({ "tracked": true })
                }
                Some("locate") => ledger.locate(asked["hash"].as_str().unwrap_or_default()),
                Some("height") => norito::json!({ "height": (height(&relay).await?) }),
                Some("balances") => balances(network, drivers).await?,
                Some("settle") => settle(network, &relay, tracked(&rows)?, drivers).await?,
                Some("restart") => restart(network, &relay, tracked(&rows)?).await?,
                Some("stop") => {
                    reply(
                        exchange,
                        &format!("reply-{request}.json"),
                        &norito::json!({ "stopped": true }),
                    )?;
                    return Ok(());
                }
                _ => return Err(eyre!("unknown live race request")),
            };
            reply(exchange, &format!("reply-{request}.json"), &answer)?;
            request += 1;
        }
        sleep(Duration::from_millis(200)).await;
    }
}

fn session(id: &str) -> Result<Hash> {
    let mut raw = [0; 32];
    hex::decode_to_slice(id, &mut raw)?;
    let hash = Hash::prehashed(raw);
    ensure!(hash.as_ref() == raw.as_slice(), "expected a session hash");
    Ok(hash)
}

fn tracked(rows: &Rows) -> Result<Hash> {
    rows.session
        .as_ref()
        .map(|(session, _)| *session)
        .ok_or_else(|| eyre!("no race is tracked"))
}

/// The same balances on all four validators, read by an ordinary client.
async fn balances(network: &Network, drivers: &[AccountId]) -> Result<json::Value> {
    let definition: AssetDefinitionId =
        iroha_config::parameters::defaults::nexus::fees::fee_asset_id().parse()?;
    let mut agreed: Option<Vec<String>> = None;
    for peer in network.peers() {
        let reader = peer.client();
        let assets: Vec<_> = drivers
            .iter()
            .map(|driver| AssetId::new(definition.clone(), driver.clone()))
            .collect();
        let amounts = read_on_dedicated_thread(move || {
            assets
                .into_iter()
                .map(|asset| {
                    let found = reader.client().query_single(FindAssetById::new(asset))?;
                    Ok(found.value().to_string())
                })
                .collect::<Result<Vec<_>>>()
        })
        .await?;
        ensure!(
            agreed.get_or_insert_with(|| amounts.clone()) == &amounts,
            "validators disagree on a driver balance"
        );
    }
    let amounts = agreed.ok_or_else(|| eyre!("no validators"))?;
    Ok(norito::json!({ "drivers": (amounts) }))
}

/// An unrelated account pays for the settlement and cannot choose the winner.
/// A second settlement of the same race must fail and must change nothing.
async fn settle(
    network: &Network,
    relay: &Client,
    session: Hash,
    drivers: &[AccountId],
) -> Result<json::Value> {
    let source = record(relay, session).await?;
    ensure!(
        source.phase == GamePhaseV1::AwaitingProof
            && source.stake == Quantity::from(STAKE)
            && source.liability == Quantity::from(PRIZE)
            && source.participants.len() == 2
            && source
                .participants
                .iter()
                .zip(drivers)
                .all(|(entrant, driver)| &entrant.account == driver),
        "the disputed race is not ready for settlement"
    );
    let checkpoint = source
        .checkpoint
        .as_ref()
        .ok_or_else(|| eyre!("no signed result on the ledger"))?;
    ensure!(
        checkpoint.checkpoint.terminal && checkpoint.signatures.len() == 2,
        "expected the result that both drivers signed"
    );
    // This native replay is independent of both browsers.
    let (proof, outcome) = derive_stock_settlement_v1(&source)?;
    verify_stock_settlement_v1(&source, &proof, &outcome)?;
    ensure!(
        outcome.winner_slots == [0],
        "the native replay names another winner"
    );
    let replay = hex::encode(Sha256::digest(&checkpoint.replay));
    let tx = prepare_instruction(
        relay,
        SettleStockSessionV1::new(session, proof.clone(), outcome.clone()),
        fees(),
    )
    .await?;
    ensure!(
        relay
            .account_client()
            .submit_transaction_and_wait(&tx)
            .await?
            == tx.hash(),
        "settlement hash changed"
    );
    let settled = record(relay, session).await?;
    ensure!(
        settled.phase == GamePhaseV1::Settled
            && settled.liability == Quantity::zero()
            && settled
                .payout_claims
                .iter()
                .all(|claim| claim.remaining == Quantity::zero()),
        "the award was not paid in full"
    );
    Box::pin(assert_replicas(network, &settled, 4)).await?;
    let again = async {
        let tx = prepare_instruction(
            relay,
            SettleStockSessionV1::new(session, proof, outcome),
            fees(),
        )
        .await?;
        relay
            .account_client()
            .submit_transaction_and_wait(&tx)
            .await
    };
    let refusal = match again.await {
        Ok(_) => return Err(eyre!("the ledger settled one race twice")),
        Err(error) => error.to_string(),
    };
    ensure!(
        record(relay, session).await? == settled,
        "a refused settlement changed the race"
    );
    Ok(norito::json!({
        "hash": (hex::encode(tx.hash_as_entrypoint().as_ref())),
        "replay_sha256": (replay),
        "tick": (checkpoint.checkpoint.tick),
        "winners": (settled
            .result
            .as_ref()
            .ok_or_else(|| eyre!("missing settled result"))?
            .winner_slots
            .iter()
            .map(|slot| u64::from(*slot))
            .collect::<Vec<_>>()),
        "second_settlement": (refusal)
    }))
}

/// Stop one validator, start it again from its own store and compare the race
/// on all four.
async fn restart(network: &Network, relay: &Client, session: Hash) -> Result<json::Value> {
    let expected = record(relay, session).await?;
    let layers: Vec<_> = network
        .config_layers()
        .map(|layer| ConfigLayer(layer.into_owned()))
        .collect();
    let peer = &network.peers()[3];
    peer.shutdown().await;
    ensure!(!peer.is_running(), "the fourth validator did not stop");
    peer.start_checked(layers.iter(), None).await?;
    Box::pin(assert_replicas(network, &expected, 4)).await?;
    Ok(norito::json!({ "restarted": true, "height": (height(relay).await?) }))
}

#[path = "validators.rs"]
mod forced_price;
