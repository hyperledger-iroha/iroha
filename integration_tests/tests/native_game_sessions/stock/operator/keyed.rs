//! Signed genesis, activation, scoped recovery and funded settlement on one network.
use super::*;
use iroha_data_model::{
    isi::decode_instruction_from_pair,
    parameter::{CustomParameter, CustomParameters, Parameter, RuntimeUpgradePolicyV1},
    runtime::lifecycle::{ChangeSetRecordV1, ChangeSetStatusV1, RuntimeNoticeV1},
    sumeragi_finality::MAX_STATE_ROWS_FRAME_BYTES_V1,
};
use norito::json;

#[path = "keyed/desktop.rs"]
pub(super) mod desktop;
#[path = "keyed/live.rs"]
mod live;
#[path = "keyed/payout.rs"]
pub(super) mod payout;
#[path = "keyed/pq_beacon.rs"]
mod pq_beacon;

/// The two keyed State steps, then the lifecycle tables, the start of the session migration
/// and the cutover that selects the Stock profile. All five are signed into genesis.
pub(super) const STEPS: usize = 5;
const HEIGHTS: [u64; STEPS] = [6, 11, 16, 21, 27];
const QUALIFICATIONS: [[u8; 32]; STEPS] =
    [[0x41; 32], [0x42; 32], [0x43; 32], [0x44; 32], [0x45; 32]];
const FIRST: u64 = HEIGHTS[STEPS - 1] + 1;
const CHECKPOINT: u64 = FIRST + 4;

// Use the same review artifacts that the genesis signer and policy builder
// consume. No direct mutation of the runtime catalog or World is available.
pub(super) fn founding_plan(
    schedule: Schedule,
    heights: [u64; STEPS],
) -> Result<(CustomParameter, [u8; 32])> {
    let staging = tempfile::tempdir()?;
    let plan = staging.path().canonicalize()?.join("plan");
    let mut command = Command::new(executable("IROHA_STOCK_CLI", "iroha-stock")?);
    command
        .args([
            "genesis-plan",
            "--kernel-height",
            &heights[0].to_string(),
            "--cutover-height",
            &heights[1].to_string(),
            "--kernel-qualification",
            &hex::encode(QUALIFICATIONS[0]),
            "--cutover-qualification",
            &hex::encode(QUALIFICATIONS[1]),
            "--stock-heights",
        ])
        .args(heights[2..].iter().map(ToString::to_string))
        .arg("--stock-qualifications")
        .args(QUALIFICATIONS[2..].iter().map(hex::encode))
        .arg("--output")
        .arg(&plan);
    if schedule == Schedule::PqNpos {
        command.arg("--pq-beacon");
    }
    launch(&mut command)?;
    let output = PrivateDirectory::open(plan)?;
    let bytes = output.read("parameter.norito", 4096)?;
    let parameter: CustomParameter =
        norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))?;
    // The recipe and schema alone do not distinguish the two profiles. Check
    // the operator's entire custom map against the parameters we will sign.
    let manifest: CustomParameters = json::from_slice(&output.read("genesis-custom.json", 4096)?)?;
    let beacon = iroha_data_model::sumeragi_finality::pq_beacon_parameter_v1();
    let pq = schedule == Schedule::PqNpos;
    ensure!(
        manifest.len() == 1 + usize::from(pq)
            && manifest.get(parameter.id()) == Some(&parameter)
            && manifest.get(beacon.id()) == pq.then_some(&beacon),
        "Stock operator genesis plan differs from the selected schedule"
    );
    let line = output.read("schema.hex", 65)?;
    let mut schema = [0; 32];
    hex::decode_to_slice(
        line.strip_suffix(b"\n")
            .ok_or_else(|| eyre!("no schema digest"))?,
        &mut schema,
    )?;
    Ok((parameter, schema))
}

#[test]
#[ignore = "requires fresh local iroha3d_pq and iroha-stock executables"]
fn commissioned_keyed_stock_from_signed_genesis() -> Result<()> {
    run_game_gate(|| exercise(Mode::Native(Schedule::Fixed)))
}

#[test]
#[ignore = "requires fresh local iroha3d_pq and iroha-stock with native PQ beacon exchange"]
fn commissioned_keyed_pq_beacon_from_signed_genesis() -> Result<()> {
    run_game_gate(|| exercise(Mode::Native(Schedule::PqNpos)))
}

#[test]
#[ignore = "requires the desktop wallet and freshly built iroha3d_pq and iroha-stock"]
fn desktop_wallet_settles_on_commissioned_keyed_state() -> Result<()> {
    run_game_gate(|| async {
        exercise(Mode::Desktop {
            wallet: desktop_wallet()?,
            operator: None,
        })
        .await
    })
}

#[test]
#[ignore = "requires the desktop wallet and freshly built iroha3d_pq and iroha-stock"]
fn desktop_wallet_claims_on_commissioned_keyed_state() -> Result<()> {
    run_game_gate(|| async {
        exercise(Mode::Desktop {
            wallet: desktop_wallet()?,
            operator: Some(test_key(85)?),
        })
        .await
    })
}

#[test]
#[ignore = "requires Chromium and the desktop wallet on commissioned local validators"]
fn browser_enters_on_commissioned_keyed_state() -> Result<()> {
    run_game_gate(|| async {
        ensure!(
            std::env::var_os("STOCK_TEST_BROWSER_POST").as_deref()
                == Some(std::ffi::OsStr::new("1")),
            "Chromium must submit entry"
        );
        exercise(Mode::Browser(desktop_wallet()?)).await
    })
}

enum Mode {
    Native(Schedule),
    Desktop {
        wallet: RelayWallet,
        // Only the issuer's delegate can lift the slot-zero incoming hold.
        operator: Option<KeyPair>,
    },
    Browser(RelayWallet),
}

pub(super) fn configure(
    builder: NetworkBuilder,
    recipe: CustomParameter,
) -> Result<NetworkBuilder> {
    // These short notices and disposable qualifications are for a local
    // rehearsal. Both changes need all four real support signatures.
    let notice = RuntimeNoticeV1 {
        blocks: 4,
        ms: 0,
        approval_cushion_ms: 0,
    };
    let policy = RuntimeUpgradePolicyV1 {
        activation: notice,
        disable: notice,
        support_window_blocks: std::num::NonZeroU64::MIN,
    }
    .to_custom_parameter()?;
    Ok(builder
        .with_ml_dsa_validators()
        .with_genesis_keypair(stock_genesis::authority())
        .with_config_layer(|layer| {
            layer
                .write(["snapshot", "mode"], "disabled")
                .write(["nexus", "governance", "default_module"], "parliament")
                .write(
                    [
                        "nexus",
                        "governance",
                        "modules",
                        "parliament",
                        "module_type",
                    ],
                    "parliament_sortition_jit",
                )
                .write(["pipeline", "ivm_execution_max_bytes"], 2_147_483_648_i64);
        })
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(policy)))
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(recipe))))
}

async fn exercise(mode: Mode) -> Result<()> {
    init_instruction_registry();
    let drivers = [test_key(81)?, test_key(82)?];
    let payer = test_key(83)?;
    let mut accounts = vec![account(&drivers[1]), account(&payer)];
    if !matches!(mode, Mode::Browser(_)) {
        accounts.push(account(&drivers[0]));
    }
    if let Mode::Desktop { wallet, .. } | Mode::Browser(wallet) = &mode {
        ensure!(
            !accounts.contains(&wallet.account()),
            "desktop must be an independent payer"
        );
        accounts.push(wallet.account());
    }
    let schedule = match &mode {
        Mode::Native(schedule) => *schedule,
        Mode::Desktop { .. } | Mode::Browser(_) => Schedule::Fixed,
    };
    let (recipe, schema) = founding_plan(schedule, HEIGHTS)?;
    let (builder, _profile) = wallet_profile(!matches!(mode, Mode::Native(_)), || {
        if let Mode::Desktop {
            wallet,
            operator: Some(key),
        } = &mode
        {
            let funded = [account(&drivers[0]), account(&drivers[1]), wallet.account()];
            return Pricing::DeferredDesktop.configure(custody::builder(
                &funded,
                Some(&account(key)),
                Some(&account(&payer)),
            )?);
        }
        let network = game_network_builder(&accounts)?;
        if matches!(mode, Mode::Browser(_)) {
            Pricing::DeferredDesktop.configure(network)
        } else {
            Ok(network)
        }
    })?;
    let builder = if matches!(mode, Mode::Browser(_)) {
        entry::browser_transport(builder)?
    } else {
        builder
    };
    let builder = match schedule {
        Schedule::Fixed => builder,
        Schedule::PqNpos => pq_beacon::configure(builder)?,
    };
    let network = configure(builder, recipe)?.build();
    let mut deployment = Deployment::commission(&network, schema, FIRST..=64, schedule)?;
    if matches!(mode, Mode::Native(_)) {
        deployment = deployment.with_test_mirror()?;
    }
    let result = timeout(Duration::from_mins(30), async {
        network.start_all().await?;
        let relay = client(&network.peers()[0], &payer)?;
        network.ensure_blocks(1).await?;
        for (step, at) in HEIGHTS.into_iter().enumerate() {
            Box::pin(activate(&network, &relay, step, at)).await?;
        }
        deployment.replicate(2, FIRST - 1).await?;
        let (source, checkpoint_tx) = if let Mode::Browser(wallet) = &mode {
            let RelayWallet::Desktop { key, exchange } = wallet else {
                return Err(eyre!("desktop controller missing"));
            };
            let gameplay =
                PublicKey::from_bytes(Algorithm::MlDsa, &exchange.read("gameplay.bin", 1952)?)?;
            ensure!(&gameplay != key, "controller cannot be the gameplay key");
            Box::pin(entry::play(
                &network,
                key,
                gameplay,
                exchange,
                &drivers[1],
                entry::Evidence::Keyed(&deployment, Pricing::DeferredDesktop),
                true,
            ))
            .await?
        } else {
            Box::pin(publish_terminal(&network, drivers)).await?
        };
        ensure!(
            height(&relay).await? == CHECKPOINT,
            "wrong checkpoint height"
        );
        Box::pin(assert_replicas(&network, &source, 4)).await?;
        if !matches!(mode, Mode::Browser(_)) {
            deployment.replicate(FIRST, CHECKPOINT).await?;
        }
        deployment.verify(CHECKPOINT, 3)?;
        if schedule == Schedule::PqNpos {
            pq_beacon::verify(&deployment, CHECKPOINT)?;
        }
        let audit = Box::pin(payout::Audit::at_checkpoint(
            &network,
            &source,
            if matches!(mode, Mode::Browser(_)) {
                Pricing::DeferredDesktop
            } else {
                Pricing::Standard
            },
        ))
        .await?;

        let layers: Vec<_> = network
            .config_layers()
            .map(|layer| ConfigLayer(layer.into_owned()))
            .collect();
        let peer = &network.peers()[3];
        peer.shutdown().await;
        let recovered = deployment.check_recovery(peer, source.session_id)?;
        peer.start_checked(layers.iter(), None).await?;
        Box::pin(assert_replicas(&network, &source, 4)).await?;
        let (proof, outcome) = derive_stock_settlement_v1(&source)?;
        verify_stock_settlement_v1(&source, &proof, &outcome)?;
        ensure!(outcome.winner_slots == [0], "wrong winner");
        if let Mode::Desktop { wallet, operator } = &mode {
            let (settled, position) = Box::pin(desktop::settle(
                &deployment,
                &network,
                &relay,
                wallet,
                &source,
                (proof, outcome),
                operator.is_some(),
            ))
            .await?;
            if let Some(key) = operator {
                Box::pin(audit.verify(&network, false)).await?;
                // Reopen the same store while all six XOR are still owed.
                // The restarted peer supplies the public row for Claim.
                peer.shutdown().await;
                ensure!(!peer.is_running(), "fourth validator did not stop");
                peer.start_checked(layers.iter(), None).await?;
                Box::pin(assert_replicas(&network, &settled, 4)).await?;
                Box::pin(audit.verify(&network, false)).await?;
                let controller = client(peer, key)?;
                Box::pin(desktop::claim(
                    &deployment,
                    &network,
                    &relay,
                    wallet,
                    &controller,
                    &settled,
                    position,
                ))
                .await?;
            }
            return Box::pin(audit.verify(&network, true)).await;
        }
        let tx = prepare_instruction(
            &relay,
            SettleStockSessionV1::new(source.session_id, proof, outcome),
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
        let settled = record(&relay, source.session_id).await?;
        ensure!(
            settled.phase == GamePhaseV1::Settled
                && settled.liability == Quantity::zero()
                && !settled.payout_claims.is_empty()
                && settled
                    .payout_claims
                    .iter()
                    .all(|claim| claim.remaining == Quantity::zero()),
            "missing award or unpaid liability"
        );
        Box::pin(assert_replicas(&network, &settled, 4)).await?;
        Box::pin(audit.verify(&network, true)).await?;
        let through = height(&relay).await?;
        ensure!(through == CHECKPOINT + 1, "wrong settlement height");
        deployment.replicate(through, through).await?;
        deployment.verify(through, 0)?;
        if schedule == Schedule::PqNpos {
            pq_beacon::verify(&deployment, through)?;
        }
        deployment.publish_race(&settled, &checkpoint_tx, &tx, &recovered)?;
        Ok(())
    })
    .await;
    network.shutdown().await;
    result.map_err(|_| eyre!("keyed Stock network timed out"))?
}

async fn change(peer: &NetworkPeer, step: usize, at: u64) -> Result<(String, ChangeSetRecordV1)> {
    let reader = peer.client();
    read_on_dedicated_thread(move || {
        let view = reader.client().get_runtime_upgrades_json()?;
        let items = view["items"]
            .as_array()
            .ok_or_else(|| eyre!("missing runtime changes"))?;
        ensure!(
            items.len() == STEPS,
            "expected only the signed genesis changes"
        );
        let item = &items[step];
        let id = item["id_hex"]
            .as_str()
            .ok_or_else(|| eyre!("no change ID"))?;
        let record: ChangeSetRecordV1 = json::from_value(item["record"].clone())?;
        ensure!(
            record.change_set.effective_height == at
                && record.change_set.qualification == QUALIFICATIONS[step]
                && record.approved_height == 1
                && hex::encode(record.change_set.id()?.0) == id,
            "wrong genesis plan"
        );
        Ok((id.to_owned(), record))
    })
    .await
}

// Block availability can precede the runtime read view. Only Scheduled is
// transient. Never resubmit an attestation or advance past a terminal failure.
fn activation_ready(status: &ChangeSetStatusV1, at: u64) -> Result<bool> {
    match status {
        ChangeSetStatusV1::Scheduled => Ok(false),
        ChangeSetStatusV1::Activated(height) if *height == at => Ok(true),
        other => Err(eyre!("expected activation at {at}, observed {other:?}")),
    }
}

#[test]
fn activation_wait_retries_only_scheduled_and_preserves_the_exact_height() {
    use ChangeSetStatusV1::{Activated, Cancelled, Lapsed, Scheduled};
    assert!(!activation_ready(&Scheduled, 6).unwrap());
    assert!(activation_ready(&Activated(6), 6).unwrap());
    for status in [Lapsed(6), Cancelled(5), Activated(5), Activated(7)] {
        assert!(activation_ready(&status, 6).is_err());
    }
}

pub(super) async fn activate(
    network: &Network,
    payer: &Client,
    step: usize,
    at: u64,
) -> Result<()> {
    let (expected, prior) = change(&network.peers()[0], step, at).await?;
    ensure!(
        prior.status == ChangeSetStatusV1::Scheduled && prior.attestations.is_empty(),
        "unexpected initial support"
    );
    for peer in network.peers() {
        let id = expected.clone();
        let node = peer.client();
        let instruction = read_on_dedicated_thread(move || {
            let draft = node.client().post_runtime_attest_upgrade_json(&id)?;
            let [item] = draft["tx_instructions"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
            else {
                return Err(eyre!("expected one support instruction"));
            };
            let wire = item["wire_id"]
                .as_str()
                .ok_or_else(|| eyre!("no wire ID"))?;
            let bytes = hex::decode(
                item["payload_hex"]
                    .as_str()
                    .ok_or_else(|| eyre!("no attestation"))?,
            )?;
            Ok(decode_instruction_from_pair(wire, &bytes)?)
        })
        .await?;
        submit_instruction(payer, instruction, fees()).await?;
    }
    // Four supports fill the usual interval. A longer one is closed by ordinary paid logs.
    while height(payer).await? < at - 1 {
        let next = height(payer).await? + 1;
        submit_instruction(
            payer,
            Log::new(Level::INFO, format!("awaiting keyed State step {step}")),
            fees(),
        )
        .await?;
        network.ensure_blocks(next).await?;
    }
    ensure!(height(payer).await? == at - 1, "missed activation interval");
    submit_instruction(
        payer,
        Log::new(Level::INFO, format!("keyed State step {step}")),
        fees(),
    )
    .await?;
    network.ensure_blocks(at).await?;
    for (seat, peer) in network.peers().iter().enumerate() {
        let record = timeout(network.sync_timeout(), async {
            loop {
                let (id, record) = change(peer, step, at).await?;
                ensure!(
                    id == expected,
                    "keyed step {step} changed identity at seat {seat}"
                );
                if activation_ready(&record.status, at)? {
                    return Ok::<_, eyre::Report>(record);
                }
                sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .map_err(|_| {
            eyre!("keyed step {step} at {at} timed out awaiting activation on seat {seat}")
        })??;
        ensure!(
            record.attestations.len() == 4,
            "keyed step {step} lacks all four attestations"
        );
        for support in &record.attestations {
            ensure!(
                support.attestation.validator.try_algorithm()? == Algorithm::MlDsa,
                "classical attester"
            );
            support.verify()?;
        }
    }
    eprintln!("Stock network activated keyed State step {step} at {at}");
    Ok(())
}

// Each signer independently checks the selected row against its own archive.
// Only the restarted signer uses its replay output. An untrusted public read
// needs to work for every signer even when nobody retained the unchanged row.
pub(super) enum RowSource<'a> {
    Retained,
    Replayed(&'a std::path::Path),
    Public(&'a std::path::Path),
}

impl Deployment {
    // Only permit the separate native SDK test to retain public files, and
    // only in a new child of a canonical directory under this repo's target.
    pub(super) fn with_test_mirror(mut self) -> Result<Self> {
        if let Some(path) = std::env::var_os("STOCK_KEYED_MIRROR_DIR") {
            let output = PathBuf::from(path);
            let parent = output.parent().ok_or_else(|| eyre!("no output parent"))?;
            let target = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../target")
                .canonicalize()?;
            ensure!(
                parent.starts_with(target) && parent.canonicalize()? == parent,
                "invalid mirror parent"
            );
            self.public = OwnerDirectory::open(parent)?.create_private_child(
                output
                    .file_name()
                    .ok_or_else(|| eyre!("missing mirror name"))?,
            )?;
            let bytes = self
                .policy
                .read("policy.norito", StockFinalityPolicyV1::MAX_POLICY_BYTES)?;
            println!(
                "\nSTOCK_KEYED_POLICY_SHA256={}",
                hex::encode(Sha256::digest(bytes.as_slice()))
            );
            self.public
                .write_atomic("policy.norito", &bytes, PublishMode::CreateNew)?;
        }
        Ok(self)
    }

    fn check_recovery(&self, peer: &NetworkPeer, session: Hash) -> Result<PathBuf> {
        // Ask for the start, then require replay to continue through the checkpoint.
        let h = CHECKPOINT - 1;
        let (ok, dir) = self.replay_row(peer, session, h, CHECKPOINT)?;
        ensure!(ok, "keyed recovery failed");
        let recovered =
            PrivateDirectory::open(&dir)?.read("row.norito", MAX_STATE_ROWS_FRAME_BYTES_V1)?;
        let export = self.roots[3].open_child("export")?;
        let decision = PqArchivedDecisionV1::read(export.open_child("archive")?.path(), h)?;
        let header = hex::encode(decision.proof.block_header.hash().as_ref());
        let id = hex::encode(session.as_ref());
        let live = export.open_child("sessions")?.read(
            format!("session-{id}-{h:020}-{header}.norito"),
            MAX_STATE_ROWS_FRAME_BYTES_V1,
        )?;
        ensure!(
            recovered == live,
            "replayed Stock row differs from live execution"
        );
        Ok(dir.join("row.norito"))
    }

    pub(super) fn publish_observation(&self, h: u64, id: &str, row: RowSource<'_>) -> Result<()> {
        let path = self.policy.path().join("policy.norito");
        let command = |name: &str, index: usize| {
            let mut command = Command::new(&self.cli);
            command
                .args([name, "--policy"])
                .arg(&path)
                .arg("--export")
                .arg(self.roots[index].path().join("export"))
                .args(["--height", &h.to_string(), "--session", id]);
            let override_path = match row {
                RowSource::Public(path) => Some(path),
                RowSource::Replayed(path) if name == "publish" || index == 3 => Some(path),
                _ => None,
            };
            if let Some(path) = override_path {
                command.arg("--row").arg(path);
            }
            command
        };
        let mut publish = command("publish", 0);
        publish.arg("--mirror").arg(self.public.path());
        // Each validator authenticates its own immutable prefix. Waiting for
        // three cold replays in series needlessly ages the approval evidence.
        // Join every process before publishing or returning an error.
        std::thread::scope(|scope| -> Result<()> {
            let mut witnesses = Vec::with_capacity(3);
            for i in [0, 1, 3] {
                let home = self.roots[i]
                    .path()
                    .parent()
                    .ok_or_else(|| eyre!("missing home"))?;
                let mut witness = command("witness", i);
                witness.arg("--home").arg(home);
                publish
                    .arg("--responses")
                    .arg(home.join("stock-witness/export"));
                witnesses.push(
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || launch(&mut witness))?,
                );
            }
            for worker in witnesses {
                worker
                    .join()
                    .map_err(|_| eyre!("Stock witness worker panicked"))??;
            }
            Ok(())
        })?;
        launch(&mut publish)
    }

    pub(super) fn issue_receipt(
        &self,
        h: u64,
        id: &str,
        hash_hex: &str,
        publish_review: bool,
    ) -> Result<()> {
        let path = self.policy.path().join("policy.norito");
        let mut receipt = Command::new(&self.cli);
        receipt
            .args(["receipt", "--policy"])
            .arg(&path)
            .arg("--mirror")
            .arg(self.public.path())
            .args([
                "--height",
                &h.to_string(),
                "--session",
                id,
                "--transaction",
                hash_hex,
            ]);
        if h != *self.interval.start() {
            receipt.arg("--prior").arg((h - 1).to_string());
        }
        if publish_review {
            receipt.arg("--publish-review");
        }
        launch(&mut receipt)
    }

    fn publish_race(
        &self,
        settled: &ReplayGameSessionV1,
        checkpoint_tx: &SignedTransaction,
        tx: &SignedTransaction,
        recovered: &std::path::Path,
    ) -> Result<()> {
        let policy = self
            .policy
            .read("policy.norito", StockFinalityPolicyV1::MAX_POLICY_BYTES)?;
        let pins: StockFinalityPolicyV1 = norito::decode_canonical_with_limits(
            &policy,
            norito::canonical_decode_limits(policy.len()),
        )?;
        let export = self.roots[0].open_child("export")?;
        let archive = export.open_child("archive")?;
        let mut verifier = Self::verifier(&pins, &export)?;
        let mut reader = StockHistoryV1::new(&policy, self.network, None)?;
        let network = hex::encode(self.network.as_bytes());
        let published = self.public.open_child(&network)?;
        let session = settled.session_id;
        let id = hex::encode(session.as_ref());
        let through = CHECKPOINT + 1;
        for h in 1..=through {
            let bytes = published.read(
                format!("history-{h}.stock"),
                StockFinalityPolicyV1::MAX_EVIDENCE_BYTES + 8,
            )?;
            ensure!(
                bytes.starts_with(&h.to_be_bytes()) && reader.advance(&bytes[8..], through)? == h
            );
            if h == 1 {
                continue;
            }
            let block = PqArchivedDecisionV1::read(archive.path(), h)?.verify(&mut verifier)?;
            if h < FIRST {
                continue;
            }
            let mut entries = block.block().network_entrypoints();
            let Some(TransactionEntrypoint::External(input)) = entries.next() else {
                return Err(eyre!(
                    "expected an external Stock transaction at height {h}"
                ));
            };
            ensure!(input.authority().single_key_algorithm() == Ok(Algorithm::MlDsa));
            // Join each signature to a successful execution and its bounded
            // authority-paid fee. Also match the exact retained authorizations
            // across the restart, independently of the unsigned receipt ID.
            let approved = match h {
                CHECKPOINT => checkpoint_tx,
                _ if h == through => tx,
                _ => input,
            };
            assert_paid_game_transaction(block.block(), approved)?;
            let hash = approved.hash_as_entrypoint();
            ensure!(entries.next().is_none(), "ambiguous payment at height {h}");
            let hash_hex = hex::encode(hash.as_ref());
            let row = if h == CHECKPOINT - 1 {
                RowSource::Replayed(recovered)
            } else {
                RowSource::Retained
            };
            self.publish_observation(h, &id, row)?;
            self.issue_receipt(h, &id, &hash_hex, false)?;
            let observed = published.read(
                format!("receipt-{id}-{hash_hex}.stock"),
                StockFinalityPolicyV1::MAX_EVIDENCE_BYTES + 8,
            )?;
            ensure!(
                observed.starts_with(&h.to_be_bytes()),
                "wrong receipt height"
            );
            let authenticated = reader.receipt(&observed[8..], session, hash, h == FIRST)?;
            ensure!(
                authenticated.tip.height == h
                    && Some(&authenticated.tip.digest) == verifier.tip_digest(),
                "wallet lineage mismatch at {h}"
            );
            if h == through {
                ensure!(
                    hash == tx.hash_as_entrypoint() && authenticated.session == *settled,
                    "wrong settlement receipt"
                );
            } else {
                reader.review(&observed[8..], session)?;
            }
            println!("STOCK_KEYED_RECEIPT={network} {id} {h} {hash_hex}");
        }
        Ok(())
    }
}

impl Deployment {
    pub(in super::super) fn entry_policy(&self) -> Result<Vec<u8>> {
        Ok(self
            .policy
            .read("policy.norito", StockFinalityPolicyV1::MAX_POLICY_BYTES)?
            .to_vec())
    }

    pub(in super::super) async fn entry_receipt(
        &self,
        height: u64,
        session: Hash,
        tx: &SignedTransaction,
    ) -> Result<()> {
        ensure!(self.interval.contains(&height) && height - self.interval.start() <= 4);
        // At B-1, even non-signing observers must finish archiving the
        // opening before the browser is asked for the B checkpoint.
        self.replicate(height, height).await?;
        let id = hex::encode(session.as_ref());
        self.publish_observation(height, &id, RowSource::Retained)?;
        self.issue_receipt(
            height,
            &id,
            &hex::encode(tx.hash_as_entrypoint().as_ref()),
            false,
        )?;
        let policy = self.entry_policy()?;
        let pins: StockFinalityPolicyV1 = norito::decode_canonical_with_limits(
            &policy,
            norito::canonical_decode_limits(policy.len()),
        )?;
        let export = self.roots[0].open_child("export")?;
        let archive = export.open_child("archive")?;
        let mut verifier = Self::verifier(&pins, &export)?;
        for h in 2..=height {
            let block = PqArchivedDecisionV1::read(archive.path(), h)?.verify(&mut verifier)?;
            if h == height {
                assert_paid_game_transaction(block.block(), tx)?;
            }
        }
        Ok(())
    }

    pub(in super::super) fn entry_read(
        &self,
        exchange: &PrivateDirectory,
        row: &ReplayGameSessionV1,
        height: u64,
        previous: Option<StockPositionV1>,
        executed: bool,
    ) -> Result<(StockPositionV1, Vec<u8>)> {
        let id = hex::encode(row.session_id.as_ref());
        let phase = if executed { "execution" } else { "approval" };
        let frame = desktop::archive(
            self,
            exchange,
            phase,
            height,
            &format!("current-{id}.stock"),
        )?;
        let authenticated = StockFinalityPolicyV1::read(
            &self.entry_policy()?,
            &frame,
            self.network,
            row.session_id,
            previous,
        )?;
        ensure!(
            authenticated.session == *row && authenticated.tip.height == height,
            "keyed browser row mismatch"
        );
        Ok((authenticated.tip, frame))
    }
}
