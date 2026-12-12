// Ledger export, reconciliation assertions and their shared CLI fixtures.
fn sample_transfer_record(kind: TransferKind, amount: u32) -> LedgerTransferRecord {
    LedgerTransferRecord {
        relay_id: [0xAA; 32],
        epoch: 3,
        kind,
        dispute_id: None,
        amount: Quantity::from(amount),
        source_asset: AssetId::new(xor_asset_id(), sample_account_id("treasury")),
        destination: sample_account_id("relay"),
    }
}
test_items! {
fn incentive_quantity_parser_rejects_negative_amounts() {
    let error = parse_quantity_str("-1", "--requested-amount")
        .expect_err("negative reward quantities must be rejected");
    assert!(error.to_string().contains("non-negative quantity"));
}
fn ledger_export_schema_mismatch_reports_expected_and_actual() {
    const SCHEMA_OFFSET: usize = 4 + 1 + 1;
    let export = LedgerExportFile {
        version: LedgerExportFile::VERSION,
        transfers: vec![sample_transfer_record(TransferKind::Payout, 5)],
    };
    let mut bytes = to_bytes(&export).expect("encode ledger export");
    bytes[SCHEMA_OFFSET] ^= 0xFF;
    let expected = hex::encode(norito::schema::identity::frame_hash::<LedgerExportFile>());
    let actual = hex::encode(&bytes[SCHEMA_OFFSET..SCHEMA_OFFSET + 16]);
    let file = NamedTempFile::new().expect("temp file");
    fs::write(file.path(), bytes).expect("write ledger export");
    let err = read_ledger_export(file.path()).expect_err("schema mismatch should fail");
    let messages = err.chain().map(ToString::to_string).collect::<Vec<_>>();
    let combined = messages.join("\n");
    assert_compact! { combined.contains("schema mismatch"); "expected schema mismatch in error chain: {combined}" };
    assert_compact! { combined.contains("expected"); "expected schema hash detail in error chain: {combined}" };
    assert_compact! { combined.contains("got"); "expected actual schema hash detail in error chain: {combined}" };
    assert!(combined.contains(&format!("expected {expected}")));
    assert!(combined.contains(&format!("got {actual}")));
}
fn reconciliation_summary_builds_expected_counts() {
    let missing_record = sample_transfer_record(TransferKind::Payout, 100);
    let unexpected_record = sample_transfer_record(TransferKind::Credit, 25);
    let mismatch_expected = sample_transfer_record(TransferKind::Debit, 40);
    let mut mismatch_actual = sample_transfer_record(TransferKind::Debit, 35);
    mismatch_actual.destination = sample_account_id("alt-treasury");
    let mut invalid_amount_record = sample_transfer_record(TransferKind::Payout, 5);
    invalid_amount_record.amount = "340282366920938463463374607431768211456"
        .parse::<Quantity>()
        .expect("2^128 quantity");
    let report = LedgerReconciliationReport {
        total_expected_transfers: 3,
        matched_transfers: 1,
        expected_amount: 150_u64.into(),
        exported_amount: 70_u64.into(),
        missing_transfers: vec![ExpectedLedgerTransfer {
            record: missing_record.clone(),
        }],
        unexpected_transfers: vec![unexpected_record.clone()],
        mismatched_transfers: vec![LedgerTransferMismatch {
            expected: mismatch_expected.clone(),
            actual: mismatch_actual.clone(),
            reasons: vec![MismatchReason::Amount, MismatchReason::Destination],
        }],
        amount_arithmetic_errors: vec![LedgerAmountArithmeticError {
            source: LedgerAmountSource::Exported,
            record: invalid_amount_record.clone(),
        }],
    };
    let summary = ReconciliationReportSummary::from_report(&report);
    assert!(!summary.clean);
    assert_eq!(summary.matched_transfers, 1);
    assert_eq!(summary.total_expected_transfers, 3);
    assert_eq!(summary.missing_transfers.len(), 1);
    assert_eq!(summary.unexpected_transfers.len(), 1);
    assert_eq!(summary.mismatched_transfers.len(), 1);
    assert_eq_compact! { summary.missing_transfers[0].relay_id => relay_id_to_hex(missing_record.relay_id) };
    assert_eq_compact! { summary.unexpected_transfers[0].kind => transfer_kind_label(unexpected_record.kind) };
    assert_compact! { summary.mismatched_transfers[0].reasons.iter().any(|reason| reason == "amount") };
    assert_eq!(summary.amount_arithmetic_errors.len(), 1);
    assert_eq!(summary.amount_arithmetic_errors[0].source, "exported");
    assert_eq_compact! { summary.amount_arithmetic_errors[0].record.amount => invalid_amount_record.amount.to_string() };
    assert_eq_compact! { summary.amount_arithmetic_errors[0].record.amount_nanos => None };
    assert_compact! { summary.amount_arithmetic_errors[0].record.amount_conversion_error.is_some() };
}
}
fn sample_account_id(name: &str) -> AccountId {
    let mut hasher = Blake3Hasher::new();
    hasher.update(b"sorafs-sample-account");
    hasher.update(name.as_bytes());
    let digest = hasher.finalize();
    let mut seed = [0u8; 32];
    seed.copy_from_slice(digest.as_bytes());
    let signing = SigningKey::from_bytes(&seed);
    let verifying = signing.verifying_key();
    let public_key =
        PublicKey::from_bytes(Algorithm::Ed25519, verifying.as_bytes()).expect("public key");
    AccountId::new(public_key)
}
fn sample_account_literal(name: &str) -> String {
    let account = sample_account_id(name);
    account.to_string()
}
fn xor_asset_id() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        iroha_model_base::domain::DomainId::try_new("sora", "universal").unwrap(),
        "xor".parse().unwrap(),
    )
}
fn sample_budget_id_hex() -> String {
    hex::encode(sample_budget_id())
}
fn sample_budget_id() -> [u8; 32] {
    sample_reward_config().budget_approval_id.unwrap()
}
fn write_reward_config_with_budget(budget_hex: Option<&str>) -> NamedTempFile {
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
fn write_sample_reward_config_file() -> NamedTempFile {
    let mut file = NamedTempFile::new().expect("config file");
    let bytes = norito::json::to_vec(&sample_reward_config_json()).expect("encode config");
    file.write_all(&bytes).expect("write config");
    file
}
fn write_metrics_file(metrics: &RelayEpochMetricsV1) -> NamedTempFile {
    let mut file = NamedTempFile::new().expect("metrics file");
    let bytes = reward_epoch_fixtures::report(metrics, sample_budget_id());
    file.write_all(&bytes).expect("write metrics");
    file
}
pub(super) fn incentives_submission_fixture() -> IncentivesState {
    let config = sample_reward_config();
    let mut state = IncentivesState::new(&config, config.treasury_account.clone());
    let context_id = [0x13_u8; 32];
    state.submission_checkpoint = Some(
        norito::json::from_value(norito::json!({ "height": 2, "context_id": context_id })).unwrap(),
    );
    let mut service = build_clean_payout_service(&state, sample_budget_id()).unwrap();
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
fn write_bond_file(bond: &RelayBondLedgerEntryV1) -> NamedTempFile {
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
fn initialize_incentives_state(config: &Path, state: &Path) -> TestContext {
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
    let state = IncentivesState::new(&reward_config, sample_account_id("treasury"));
    save_incentives_state(path, &state).expect("write incentives state");
}

#[test]
fn ledger_export_canonical_frame_rejects_invalid_owner_and_boundaries() {
    use norito::NoritoSchema as _;
    const SCHEMA_OFFSET: usize = 4 + 1 + 1;
    let export = LedgerExportFile {
        version: LedgerExportFile::VERSION,
        transfers: vec![sample_transfer_record(TransferKind::Payout, 5)],
    };
    assert_eq!(
        LedgerExportFile::nominal_name(),
        "iroha::commands::sorafs::LedgerExportFile"
    );
    let frame = norito::encode_canonical(&export).expect("encode declared owner frame");
    assert_eq!(
        frame[SCHEMA_OFFSET..SCHEMA_OFFSET + 16],
        norito::core::schema_hash_for_name("iroha::commands::sorafs::LedgerExportFile")
    );
    let restored: LedgerExportFile =
        norito::decode_canonical(&frame).expect("decode declared owner frame");
    assert_eq!(
        norito::encode_canonical(&restored).expect("reencode restored owner"),
        frame
    );
    let mut wrong_owner = frame.clone();
    wrong_owner[SCHEMA_OFFSET] ^= 1;
    assert!(matches!(
        norito::decode_canonical::<LedgerExportFile>(&wrong_owner),
        Err(norito::Error::SchemaMismatch)
    ));
    assert!(norito::decode_canonical::<LedgerExportFile>(&frame[..frame.len() - 1]).is_err());
    let mut trailing = frame;
    trailing.push(0);
    assert!(norito::decode_canonical::<LedgerExportFile>(&trailing).is_err());
}

#[test]
fn ledger_export_frame_round_trip_and_version_rejection_use_the_file_reader() {
    use norito::NoritoSchema as _;
    let export = LedgerExportFile {
        version: LedgerExportFile::VERSION,
        transfers: vec![sample_transfer_record(TransferKind::Payout, 5)],
    };
    assert_eq!(
        LedgerExportFile::nominal_name(),
        "iroha::commands::sorafs::LedgerExportFile"
    );
    assert_eq!(
        LedgerExportFile::frame_name(),
        LedgerExportFile::nominal_name()
    );
    let file = NamedTempFile::new().expect("ledger export file");
    let bytes = to_bytes(&export).expect("encode current ledger export frame");
    fs::write(file.path(), &bytes).expect("write current export");
    let decoded = read_ledger_export(file.path()).expect("read current ledger export");
    assert_eq!(decoded.version, export.version);
    assert_eq!(decoded.transfers, export.transfers);
    assert_eq!(to_bytes(&decoded).expect("re-encode ledger export"), bytes);
    for version in [0, LedgerExportFile::VERSION + 1] {
        let unsupported = LedgerExportFile {
            version,
            transfers: export.transfers.clone(),
        };
        fs::write(
            file.path(),
            to_bytes(&unsupported).expect("encode unsupported export"),
        )
        .expect("write unsupported export");
        let error = read_ledger_export(file.path()).expect_err("unsupported version must fail");
        assert!(
            error
                .to_string()
                .contains(&format!("unsupported ledger export version {version}"))
        );
    }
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
    let mut state = IncentivesState::new(&config, config.treasury_account.clone());
    assert!(build_clean_payout_service(&state, [0x11; 32]).is_err());
    assert!(require_submission_authority(&state, &context).is_err());
    state.treasury_account = context.cfg.account.clone();
    assert!(build_clean_payout_service(&state, sample_budget_id()).is_err());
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
    let mut state = IncentivesState::new(&config, sample_account_id("treasury"));
    assert_eq!(
        audit_budget(&state, sample_budget_id())
            .unwrap()
            .failure_count(),
        0
    );
    for invalid in [None, Some("invalid".to_owned()), Some("00".repeat(32))] {
        state.reward_config.budget_approval_id = invalid;
        assert!(
            !audit_budget(&state, sample_budget_id())
                .is_ok_and(|summary| summary.failure_count() == 0)
        );
        assert!(build_clean_payout_service(&state, sample_budget_id()).is_err());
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
    let original = sample_metrics();
    let config_file = write_sample_reward_config_file();
    let reward = read_reward_config(config_file.path()).unwrap();
    let mut state = IncentivesState::new(&reward, sample_account_id("treasury"));
    let mut service = build_clean_payout_service(&state, sample_budget_id()).unwrap();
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
    };
    let process = |state: &mut IncentivesState, service: &mut RelayPayoutService| {
        process_daemon_iteration(
            state,
            service,
            &daemon,
            tmp.path(),
            None,
            Some(&sample_budget_id()),
        )
        .unwrap()
    };
    let path = tmp
        .path()
        .join(epoch_filename(original.relay_id, original.epoch));
    let partial = norito::encode_canonical(&original).unwrap();
    fs::write(&path, &partial).unwrap();
    assert_eq!(process(&mut state, &mut service).errors.len(), 1);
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
        None,
        Some(&sample_budget_id()),
    )
    .unwrap();
    assert_eq!(rejected.errors.len(), 1);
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
    assert!(err.to_string().contains("--trusted-checkpoint"));
    let live_process = IncentivesServiceProcessArgs {
        finality: RewardFinalityArgs::default(),
        approved_budget: sample_budget_id_hex(),
        state: state_path.clone(),
        metrics: vec![epoch.path().to_owned()],
        bond: vec![bond.path().to_owned()],
        beneficiary: vec![sample_account_literal("beneficiary")],
        instruction_out: None,
        transfer_out: Some(transfer.clone()),
        submit_transfer: true,
        pretty: false,
    };
    let err = live_process.run(&mut context).unwrap_err();
    assert!(err.to_string().contains("--trusted-checkpoint"));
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
    };
    let name = epoch_filename(original.relay_id, original.epoch);
    let signed = reward_epoch_fixtures::report(&original, sample_budget_id());
    fs::write(reports.join(&name), &signed).unwrap();
    let transfer = transfers.join(&name).with_extension("transfer.to");
    let reward = instructions.join(&name).with_extension("reward.to");
    let run = |out| {
        let (mut state, mut service) =
            load_state_service(&state_path, &sample_budget_id_hex()).unwrap();
        process_daemon_iteration(
            &mut state,
            &mut service,
            &daemon,
            &reports,
            Some(DaemonOutput {
                state_path: &state_path,
                instructions: Some(&instructions),
                transfers: out,
                archive: Some(&archive),
            }),
            Some(&sample_budget_id()),
        )
    };
    // Refuse to clobber unrelated bytes, even after the first output is durable.
    fs::write(&transfer, b"collision").unwrap();
    assert!(run(Some(&transfers)).is_err());
    let stored = read_state(&state_path);
    assert!(stored.pending_exports.is_some());
    assert_eq!(stored.payouts.len(), 1);
    assert_eq!(read_reward_instruction(&reward).unwrap(), stored.payouts[0]);
    assert_eq!(fs::read(&transfer).unwrap(), b"collision");
    assert!(reports.join(&name).exists());
    assert!(!archive.join(&name).exists());
    assert!(run(None).is_err());
    fs::remove_file(&transfer).unwrap();
    let mut changed = original.clone();
    changed.verified_bandwidth_bytes += 1;
    fs::write(
        reports.join(&name),
        reward_epoch_fixtures::report(&changed, sample_budget_id()),
    )
    .unwrap();
    assert!(run(Some(&transfers)).is_err());
    assert!(!transfer.exists());
    fs::write(reports.join(&name), &signed).unwrap();
    let summary = run(Some(&transfers)).unwrap();
    assert_eq!(summary.skipped_duplicate, 1);
    assert!(summary.processed.is_empty());
    let stored = read_state(&state_path);
    assert_eq!(stored.payouts.len(), 1);
    assert!(stored.pending_exports.is_none());
    assert_eq!(
        fs::read(&transfer).unwrap(),
        norito::to_bytes(&stored.payouts[0].to_transfer_instruction(&stored.treasury_account))
            .unwrap()
    );
    assert_eq!(fs::read(archive.join(&name)).unwrap(), signed);
    assert!(!reports.join(&name).exists());
    // Replaying the signed input after downstream collection cannot export a second payment.
    fs::remove_file(&transfer).unwrap();
    fs::write(reports.join(&name), signed).unwrap();
    assert_eq!(run(Some(&transfers)).unwrap().skipped_duplicate, 1);
    assert!(!transfer.exists());
}
