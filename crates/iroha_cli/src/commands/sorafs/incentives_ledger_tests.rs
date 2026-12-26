// Ledger, export, audit and daemon tests with their shared CLI fixtures.
test_items! {
fn incentive_quantity_parser_rejects_negative_amounts() {
    let error = parse_quantity_str("-1", "--requested-amount")
        .expect_err("negative reward quantities must be rejected");
    assert!(error.to_string().contains("non-negative quantity"));
}
}
pub(super) fn sample_account_key(name: &str) -> KeyPair {
    let mut hasher = Blake3Hasher::new();
    hasher.update(b"sorafs-sample-account");
    hasher.update(name.as_bytes());
    KeyPair::try_from_seed(hasher.finalize().as_bytes().to_vec(), Algorithm::Ed25519)
        .expect("sample account key")
}
pub(super) fn sample_account_id(name: &str) -> AccountId {
    AccountId::new(sample_account_key(name).public_key().clone())
}
pub(super) fn sample_account_literal(name: &str) -> String {
    let account = sample_account_id(name);
    account.to_string()
}
fn xor_asset_id() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        iroha_model_base::domain::DomainId::try_new("sora", "universal").unwrap(),
        "xor".parse().unwrap(),
    )
}
pub(super) fn sample_budget_id_hex() -> String {
    hex::encode(sample_budget_id())
}
pub(super) fn sample_budget_id() -> [u8; 32] {
    sample_reward_config().budget_approval_id.unwrap()
}
pub(super) fn write_reward_config_with_budget(budget_hex: Option<&str>) -> NamedTempFile {
    let mut config = sample_reward_config_json();
    let budget_value = budget_hex.map_or(Value::Null, |hex| Value::String(hex.to_string()));
    config
        .as_object_mut()
        .expect("sample reward config should be an object")
        .insert("budget_approval_id".to_string(), budget_value);
    let mut file = NamedTempFile::new().expect("config file");
    let bytes = norito::json::to_vec(&config).expect("encode config");
    file.write_all(&bytes).expect("write config");
    file
}
pub(super) fn write_sample_reward_config_file() -> NamedTempFile {
    let mut file = NamedTempFile::new().expect("config file");
    let bytes = norito::json::to_vec(&sample_reward_config_json()).expect("encode config");
    file.write_all(&bytes).expect("write config");
    file
}
pub(super) fn write_metrics_file(metrics: &RelayEpochMetricsV1) -> NamedTempFile {
    let mut file = NamedTempFile::new().expect("metrics file");
    let bytes = reward_epoch_fixtures::report(metrics, sample_budget_id());
    file.write_all(&bytes).expect("write metrics");
    file
}
pub(super) fn incentives_submission_fixture() -> IncentivesState {
    let config = sample_reward_config();
    let mut state = IncentivesState::new(&config);
    let context_id = [0x13_u8; 32];
    state.submission_checkpoint = Some(
        norito::json::from_value(norito::json!({ "height": 2, "context_id": context_id })).unwrap(),
    );
    let mut service = build_payout_service(&state, sample_budget_id()).unwrap();
    let bond = sample_bond_entry(2_000);
    for epoch in [7, 8] {
        let file = write_metrics_file(&RelayEpochMetricsV1 {
            epoch,
            ..sample_metrics()
        });
        let report = read_finalized_epoch(file.path()).unwrap();
        let outcome = service
            .process_epoch(&report, &bond, sample_account_id("beneficiary"), unix_now())
            .unwrap();
        assert!(!outcome.instruction.is_zero_amount());
        store_payout_instruction(&mut state, &outcome.instruction);
    }
    state
}
pub(super) fn write_bond_file(bond: &RelayBondLedgerEntryV1) -> NamedTempFile {
    let mut file = NamedTempFile::new().expect("bond file");
    let bytes = to_bytes(bond).expect("encode bond");
    file.write_all(&bytes).expect("write bond");
    file
}
fn write_gc_manifest(
    root: &Path,
    manifest_id: &str,
    retention_epoch: u64,
    storage_class: ManifestStorageClass,
    payload_bytes: u64,
    car_bytes: u64,
) {
    let manifest = ManifestBuilder::new()
        .root_cid(vec![0x01, 0x02, 0x03])
        .dag_codec(DagCodecId(0x71))
        .chunking_profile(ChunkingProfileV1 {
            profile_id: ProfileId(7),
            namespace: "sorafs".into(),
            name: "sf1".into(),
            semver: "1.0.0".into(),
            min_size: 4096,
            target_size: 262_144,
            max_size: 524_288,
            break_mask: 0,
            multihash_code: BLAKE3_256_MULTIHASH_CODE,
            aliases: vec!["sf1".into()],
        })
        .chunk_digest_sha3_256([0xCD; 32])
        .por_root(if payload_bytes == 0 {
            sorafs_manifest::EMPTY_POR_ROOT_V1
        } else {
            [0xCE; 32]
        })
        .content_length(payload_bytes)
        .car_digest([0xAB; 32])
        .car_size(car_bytes)
        .pin_policy(PinPolicy {
            min_replicas: 1,
            storage_class,
            retention_epoch,
        })
        .build()
        .expect("build manifest");
    let bytes = to_bytes(&manifest).expect("encode manifest");
    let manifest_dir = root.join(SORAFS_MANIFEST_DIR).join(manifest_id);
    fs::create_dir_all(&manifest_dir).expect("create manifest dir");
    fs::write(manifest_dir.join(SORAFS_MANIFEST_FILE), bytes).expect("write manifest file");
}
fn read_state(path: &Path) -> IncentivesState {
    load_incentives_state(path).expect("decode incentives state")
}
pub(super) fn initialize_incentives_state(config: &Path, state: &Path) -> TestContext {
    let args = IncentivesServiceInitArgs {
        approved_budget: sample_budget_id_hex(),
        state: state.to_path_buf(),
        config: config.to_path_buf(),
        treasury_account: sample_account_literal("treasury"),
        force: false,
    };
    let mut context = TestContext::new();
    args.run(&mut context).expect("init command runs");
    context
}
fn write_state_without_budget(path: &Path) {
    let config_file = write_reward_config_with_budget(None);
    let reward_config = read_reward_config(config_file.path()).expect("reward config");
    let state = IncentivesState::new(&reward_config);
    save_incentives_state(path, &state).expect("write incentives state");
}

#[test]
fn incentives_budget_digest_proposes_a_commitment_but_does_not_approve_it() {
    let file = write_reward_config_with_budget(None);
    let mut context = TestContext::new();
    IncentivesBudgetDigestArgs {
        config: file.path().to_owned(),
    }
    .run(&mut context)
    .unwrap();
    let output: Value = norito::json::from_str(&context.outputs()[0]).unwrap();
    assert_eq!(
        output["candidate_budget_digest"],
        Value::from(sample_budget_id_hex())
    );
    assert_eq!(
        output["candidate_parameter"],
        norito::json::to_value(&sample_reward_config().budget_parameter().unwrap()).unwrap()
    );
    assert_eq!(
        read_reward_config(file.path()).unwrap().budget_approval_id,
        None
    );
    let config = sample_reward_config();
    let mut state = IncentivesState::new(&config);
    assert!(build_payout_service(&state, [0x11; 32]).is_err());
    assert!(require_submission_authority(&config, &context).is_err());
    // An edited treasury no longer matches the budget digest.
    state.budgets[0].treasury_account = context.cfg.account.clone();
    assert!(build_payout_service(&state, sample_budget_id()).is_err());
    assert!(
        audit_budget(&state, sample_budget_id())
            .unwrap()
            .failure_count()
            > 0
    );
}

#[test]
fn incentives_audit_rejects_empty_malformed_or_zero_governance_approvals() {
    let config = read_reward_config(write_sample_reward_config_file().path()).unwrap();
    let mut state = IncentivesState::new(&config);
    assert_eq!(
        audit_budget(&state, sample_budget_id())
            .unwrap()
            .failure_count(),
        0
    );
    for invalid in [None, Some("invalid".to_owned()), Some("00".repeat(32))] {
        state.budgets[0].budget_approval_id = invalid;
        assert!(
            !audit_budget(&state, sample_budget_id())
                .is_ok_and(|summary| summary.failure_count() == 0)
        );
        assert!(build_payout_service(&state, sample_budget_id()).is_err());
    }
}

#[test]
fn incentives_finalize_checks_client_authority_and_never_overwrites_reports() {
    let input = write_sample_reward_config_file();
    let directory = TempDir::new().unwrap();
    let metrics = sample_metrics();
    let evidence = directory.path().join("evidence.json");
    let output = directory.path().join("closed");
    fs::write(
        &evidence,
        norito::json::to_vec(&reward_epoch_fixtures::evidence(&metrics)).unwrap(),
    )
    .unwrap();
    let finalize = || IncentivesFinalizeArgs {
        approved_budget: sample_budget_id_hex(),
        config: input.path().to_owned(),
        evidence: evidence.clone(),
        out_dir: output.clone(),
    };
    let mut context = TestContext::new();
    assert!(finalize().run(&mut context).is_err());
    context.cfg.key_pair = reward_epoch_fixtures::auditor();
    context.cfg.account = AccountId::new(context.cfg.key_pair.public_key().clone());
    context.cfg.chain = ChainId::from("other-chain");
    assert!(finalize().run(&mut context).is_err());
    assert!(!output.exists());
    context.cfg.chain = ChainId::from("test-chain");
    let mut unapproved = finalize();
    unapproved.approved_budget = "11".repeat(32);
    assert!(unapproved.run(&mut context).is_err());
    assert!(!output.exists());
    finalize().run(&mut context).unwrap();
    let path = output.join(epoch_filename(metrics.relay_id, metrics.epoch));
    let bytes = fs::read(&path).unwrap();
    let report = read_finalized_epoch(&path).unwrap();
    let (observed, _) = report
        .verify(
            &reward_epoch_fixtures::policy(),
            sample_reward_config().bandwidth_target_bytes,
            sample_budget_id(),
            unix_now(),
        )
        .unwrap();
    assert_eq!(
        observed.verified_bandwidth_bytes,
        metrics.verified_bandwidth_bytes
    );
    assert!(finalize().run(&mut context).is_err());
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn incentives_daemon_rejects_partial_snapshots_and_replays_only_identical_reports() {
    let tmp = TempDir::new().unwrap();
    let outbox = TempDir::new().unwrap();
    let state_path = outbox.path().join("state.json");
    let output = DaemonOutput {
        state_path: &state_path,
        instructions: None,
        transfers: outbox.path(),
        archive: None,
    };
    let original = sample_metrics();
    let config_file = write_sample_reward_config_file();
    let reward = read_reward_config(config_file.path()).unwrap();
    let mut state = IncentivesState::new(&reward);
    let mut service = build_payout_service(&state, sample_budget_id()).unwrap();
    let bond = write_bond_file(&sample_bond_entry(2_000));
    let daemon = DaemonConfig {
        relays: HashMap::from([(
            original.relay_id,
            DaemonRelayEntry {
                relay_hex: hex::encode(original.relay_id),
                beneficiary: sample_account_id("beneficiary"),
                bond_path: bond.path().to_owned(),
            },
        )]),
        metrics_textfile: None,
    };
    let process = |state: &mut IncentivesState, service: &mut RelayPayoutService| {
        process_daemon_iteration(
            state,
            service,
            &daemon,
            tmp.path(),
            output,
            Some(&sample_budget_id()),
        )
        .unwrap()
    };
    let path = tmp
        .path()
        .join(epoch_filename(original.relay_id, original.epoch));
    let partial = norito::encode_canonical(&original).unwrap();
    fs::write(&path, &partial).unwrap();
    let rejected = process(&mut state, &mut service);
    assert_eq!((rejected.errors.len(), rejected.rejected_reports), (1, 1));
    assert!(state.payouts.is_empty());
    let signed = reward_epoch_fixtures::report(&original, sample_budget_id());
    fs::write(&path, signed).unwrap();
    let mut redirected = daemon.clone();
    redirected
        .relays
        .get_mut(&original.relay_id)
        .unwrap()
        .beneficiary = sample_account_id("other");
    let rejected = process_daemon_iteration(
        &mut state,
        &mut service,
        &redirected,
        tmp.path(),
        output,
        Some(&sample_budget_id()),
    )
    .unwrap();
    assert_eq!((rejected.errors.len(), rejected.rejected_reports), (1, 1));
    assert!(rejected.processed.is_empty());
    assert!(state.payouts.is_empty());
    let partial_path = path.with_extension("123.to");
    fs::write(&partial_path, partial).unwrap();
    let summary = process(&mut state, &mut service);
    assert_eq!(summary.processed.len(), 1);
    assert_eq!(summary.errors.len(), 1);
    assert_eq!(state.payouts.len(), 1);
    fs::remove_file(partial_path).unwrap();
    let replay = process(&mut state, &mut service);
    assert_eq!(replay.skipped_duplicate, 1);
    assert!(replay.errors.is_empty());
    let mut conflicting = original;
    conflicting.verified_bandwidth_bytes += 1;
    fs::write(
        path,
        reward_epoch_fixtures::report(&conflicting, sample_budget_id()),
    )
    .unwrap();
    let replay = process(&mut state, &mut service);
    assert_eq!(replay.skipped_duplicate, 0);
    assert_eq!(replay.errors.len(), 1);
    assert_eq!(state.payouts.len(), 1);
}

/// Every reason leaves a relay unpaid, so the metrics textfile shows each of them.
#[test]
fn incentives_daemon_counts_refused_inputs_by_reason() {
    let inbox = TempDir::new().unwrap();
    let outbox = TempDir::new().unwrap();
    let metrics = sample_metrics();
    let config = write_sample_reward_config_file();
    let mut state = IncentivesState::new(&read_reward_config(config.path()).unwrap());
    let mut service = build_payout_service(&state, sample_budget_id()).unwrap();
    let bond = write_bond_file(&sample_bond_entry(2_000));
    let report = inbox
        .path()
        .join(epoch_filename(metrics.relay_id, metrics.epoch));
    let signed = reward_epoch_fixtures::report(&metrics, sample_budget_id());
    let absent = outbox.path().join("absent.to");
    let absent = absent.as_path();
    for (configured, bond_path, bytes, refused) in [
        (false, bond.path(), &signed[..], [1_usize, 0, 0]),
        (true, absent, &signed[..], [0, 1, 0]),
        (true, bond.path(), &b"no report"[..], [0, 0, 1]),
        (true, bond.path(), &signed[..], [0, 0, 0]),
    ] {
        fs::write(&report, bytes).unwrap();
        let entry = DaemonRelayEntry {
            relay_hex: hex::encode(metrics.relay_id),
            beneficiary: sample_account_id("beneficiary"),
            bond_path: bond_path.to_owned(),
        };
        let summary = process_daemon_iteration(
            &mut state,
            &mut service,
            &DaemonConfig {
                relays: configured
                    .then_some((metrics.relay_id, entry))
                    .into_iter()
                    .collect(),
                metrics_textfile: None,
            },
            inbox.path(),
            DaemonOutput {
                state_path: &outbox.path().join("state.json"),
                instructions: None,
                transfers: outbox.path(),
                archive: None,
            },
            Some(&sample_budget_id()),
        )
        .unwrap();
        let counted = [
            summary.skipped_missing_config,
            summary.skipped_missing_bond,
            summary.rejected_reports,
        ];
        assert_eq!(counted, refused);
        assert_eq!(summary.errors.len(), refused.iter().sum::<usize>());
        assert_eq!(state.payouts.len(), summary.processed.len());
    }
    assert_eq!(state.payouts.len(), 1);
}

#[test]
fn incentives_record_recomputes_the_instruction_before_materializing_a_transfer() {
    let tmp = TempDir::new().unwrap();
    let state_path = tmp.path().join("state.json");
    let config = write_sample_reward_config_file();
    initialize_incentives_state(config.path(), &state_path);
    let epoch = write_metrics_file(&sample_metrics());
    let bond = write_bond_file(&sample_bond_entry(2_000));
    let instruction = tmp.path().join("instruction.to");
    let transfer = tmp.path().join("transfer.to");
    let mut context = TestContext::new();
    IncentivesComputeArgs {
        approved_budget: sample_budget_id_hex(),
        config: config.path().to_owned(),
        metrics: epoch.path().to_owned(),
        bond: bond.path().to_owned(),
        beneficiary: sample_account_literal("beneficiary"),
        norito_out: Some(instruction.clone()),
        pretty: false,
    }
    .run(&mut context)
    .unwrap();
    let record = || IncentivesServiceRecordArgs {
        finality: RewardFinalityArgs::default(),
        approved_budget: sample_budget_id_hex(),
        state: state_path.clone(),
        metrics: epoch.path().to_owned(),
        bond: bond.path().to_owned(),
        beneficiary: sample_account_literal("beneficiary"),
        instruction: instruction.clone(),
        transfer_out: Some(transfer.clone()),
        submit_transfer: false,
        pretty: false,
    };
    let accepted = read_reward_instruction(&instruction).unwrap();
    let mut changed = accepted.clone();
    changed.payout_amount = Quantity::from(5_000_u32);
    write_norito_payload(&instruction, &changed).unwrap();
    assert!(record().run(&mut context).is_err());
    assert!(!transfer.exists());
    assert!(read_state(&state_path).payouts.is_empty());
    write_norito_payload(&instruction, &accepted).unwrap();
    context.cfg.account = sample_account_id("treasury");
    let mut live = record();
    live.submit_transfer = true;
    let err = live.run(&mut context).unwrap_err();
    assert!(err.to_string().contains("twice"));
    let mut live = record();
    live.submit_transfer = true;
    live.transfer_out = None;
    let err = live.run(&mut context).unwrap_err();
    assert!(err.to_string().contains("--trusted-checkpoint"));
    // Without a payment the ledger would close the epoch, and nobody would pay the relay.
    let mut unpaid = record();
    unpaid.transfer_out = None;
    let err = unpaid.run(&mut context).unwrap_err();
    assert!(err.to_string().contains("--transfer-out"));
    let live_process = |transfer_out| IncentivesServiceProcessArgs {
        finality: RewardFinalityArgs::default(),
        approved_budget: sample_budget_id_hex(),
        state: state_path.clone(),
        metrics: vec![epoch.path().to_owned()],
        bond: vec![bond.path().to_owned()],
        beneficiary: vec![sample_account_literal("beneficiary")],
        instruction_out: None,
        transfer_out,
        submit_transfer: true,
        pretty: false,
    };
    let err = live_process(Some(transfer.clone()))
        .run(&mut context)
        .unwrap_err();
    assert!(err.to_string().contains("twice"));
    let err = live_process(None).run(&mut context).unwrap_err();
    assert!(err.to_string().contains("--trusted-checkpoint"));
    let mut unpaid = live_process(None);
    unpaid.submit_transfer = false;
    let err = unpaid.run(&mut context).unwrap_err();
    assert!(err.to_string().contains("--transfer-out"));
    assert!(!transfer.exists());
    assert!(read_state(&state_path).payouts.is_empty());
    record().run(&mut context).unwrap();
    assert!(transfer.is_file());
    assert!(record().run(&mut context).is_err());
    let reset = IncentivesServiceInitArgs {
        approved_budget: sample_budget_id_hex(),
        state: state_path.clone(),
        config: config.path().to_owned(),
        treasury_account: sample_account_literal("treasury"),
        force: true,
    };
    assert!(reset.run(&mut context).is_err());
    assert_eq!(read_state(&state_path).payouts, vec![accepted]);
}

#[test]
fn incentives_daemon_restarts_pending_exports_before_archiving_any_accepted_epoch() {
    let tmp = TempDir::new().unwrap();
    let state_path = tmp.path().join("payout.json");
    let reports = tmp.path().join("closed");
    let instructions = tmp.path().join("instructions");
    let transfers = tmp.path().join("transfers");
    let archive = tmp.path().join("archive");
    for dir in [&reports, &instructions, &transfers, &archive] {
        fs::create_dir(dir).unwrap();
    }
    let config_file = write_sample_reward_config_file();
    initialize_incentives_state(config_file.path(), &state_path);
    let guard = lock_state(&state_path).unwrap();
    assert!(lock_state(&state_path).is_err());
    drop(guard);
    let original = sample_metrics();
    let bond = write_bond_file(&sample_bond_entry(2_000));
    let daemon = DaemonConfig {
        relays: HashMap::from([(
            original.relay_id,
            DaemonRelayEntry {
                relay_hex: hex::encode(original.relay_id),
                beneficiary: sample_account_id("beneficiary"),
                bond_path: bond.path().to_owned(),
            },
        )]),
        metrics_textfile: None,
    };
    let name = epoch_filename(original.relay_id, original.epoch);
    let signed = reward_epoch_fixtures::report(&original, sample_budget_id());
    fs::write(reports.join(&name), &signed).unwrap();
    let transfer = transfers.join(&name).with_extension("transfer.to");
    let reward = instructions.join(&name).with_extension("reward.to");
    let run = |out: &Path| {
        let (mut state, mut service) =
            load_state_service(&state_path, &sample_budget_id_hex()).unwrap();
        process_daemon_iteration(
            &mut state,
            &mut service,
            &daemon,
            &reports,
            DaemonOutput {
                state_path: &state_path,
                instructions: Some(&instructions),
                transfers: out,
                archive: Some(&archive),
            },
            Some(&sample_budget_id()),
        )
    };
    // Refuse to clobber unrelated bytes, even after the first output is durable.
    fs::write(&transfer, b"collision").unwrap();
    assert!(run(&transfers).is_err());
    let stored = read_state(&state_path);
    assert!(stored.pending_exports.is_some());
    assert_eq!(stored.payouts.len(), 1);
    assert_eq!(read_reward_instruction(&reward).unwrap(), stored.payouts[0]);
    assert_eq!(fs::read(&transfer).unwrap(), b"collision");
    assert!(reports.join(&name).exists());
    assert!(!archive.join(&name).exists());
    // The export needs the directory in which it began.
    assert!(run(&instructions).is_err());
    fs::remove_file(&transfer).unwrap();
    let mut changed = original.clone();
    changed.verified_bandwidth_bytes += 1;
    fs::write(
        reports.join(&name),
        reward_epoch_fixtures::report(&changed, sample_budget_id()),
    )
    .unwrap();
    assert!(run(&transfers).is_err());
    assert!(!transfer.exists());
    fs::write(reports.join(&name), &signed).unwrap();
    let summary = run(&transfers).unwrap();
    assert_eq!(summary.skipped_duplicate, 1);
    assert!(summary.processed.is_empty());
    let stored = read_state(&state_path);
    assert_eq!(stored.payouts.len(), 1);
    assert!(stored.pending_exports.is_none());
    assert_eq!(
        fs::read(&transfer).unwrap(),
        norito::to_bytes(&stored.payout_transfer(&stored.payouts[0]).unwrap()).unwrap()
    );
    assert_eq!(fs::read(archive.join(&name)).unwrap(), signed);
    assert!(!reports.join(&name).exists());
    // Replaying the signed input after downstream collection cannot export a second payment.
    fs::remove_file(&transfer).unwrap();
    fs::write(reports.join(&name), signed).unwrap();
    assert_eq!(run(&transfers).unwrap().skipped_duplicate, 1);
    assert!(!transfer.exists());
}

/// The snapshot audit script reads the relay's Norito files as bytes. This test ties it to the
/// real encoding of the reason.
#[cfg(unix)]
#[test]
fn incentives_snapshot_audit_reads_the_real_reason_encoding() {
    use iroha_primitives::json::Json;
    let spool = TempDir::new().unwrap();
    let relay = "ab".repeat(32);
    let write = |stamp: u32, reason: &str| {
        let mut metrics = sample_metrics();
        for (key, value) in [
            ("measurement_count", Json::from(1_u64)),
            ("snapshot", Json::from(true)),
            ("snapshot_reason", Json::from(reason)),
        ] {
            metrics.metadata.insert(key.parse().unwrap(), value);
        }
        let name = format!("relay-{relay}-epoch-7-{stamp}.to");
        fs::write(spool.path().join(name), to_bytes(&metrics).unwrap()).unwrap();
    };
    let audit = || {
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../check_pending_incentive_snapshots.sh");
        let output = std::process::Command::new("bash")
            .arg(script)
            .arg("--dir")
            .arg(spool.path())
            .output()
            .unwrap();
        let report: Value = norito::json::from_slice(&output.stdout).unwrap();
        (output.status.code(), report)
    };
    write(1, "uptime");
    let (code, report) = audit();
    assert_eq!(code, Some(0), "no verifier has to measure the relay");
    assert_eq!(report["unmeasured"][0]["epoch"].as_u64(), Some(7));
    write(2, "measurement");
    let (code, report) = audit();
    assert_eq!(code, Some(0));
    for list in ["missing", "unknown", "unmeasured"] {
        assert!(report[list].as_array().unwrap().is_empty(), "{list}");
    }
}
