#[test]
#[allow(clippy::too_many_lines)]
fn incentives_service_dispute_flow_updates_state() {
    let config_file = write_sample_reward_config_file();
    let tmp_dir = tempfile::tempdir().expect("temp dir");
    let state_path = tmp_dir.path().join("payout_state.json");

    let init_args = IncentivesServiceInitArgs {
        state: state_path.clone(),
        config: config_file.path().to_path_buf(),
        treasury_account: sample_account_literal("treasury"),
        force: false,
    };
    let mut init_ctx = TestContext::new();
    init_args.run(&mut init_ctx).expect("init command runs");

    let metrics_file = write_metrics_file(&sample_metrics());
    let bond_file = write_bond_file(&sample_bond_entry(2_000));
    let process_args = IncentivesServiceProcessArgs {
        state: state_path.clone(),
        metrics: vec![metrics_file.path().to_path_buf()],
        bond: vec![bond_file.path().to_path_buf()],
        beneficiary: vec![sample_account_literal("beneficiary")],
        instruction_out: None,
        transfer_out: None,
        submit_transfer: false,
        pretty: false,
    };
    let mut process_ctx = TestContext::new();
    process_args
        .run(&mut process_ctx)
        .expect("process command runs");

    let state = read_state(&state_path);
    let instruction = state.payouts[0].clone();

    let file_args = IncentivesServiceDisputeFileArgs {
        state: state_path.clone(),
        relay_id: hex::encode(instruction.relay_id),
        epoch: instruction.epoch,
        submitted_by: sample_account_literal("operator"),
        requested_amount: "120".into(),
        reason: "missing bandwidth".into(),
        filed_at: Some(9_999),
        adjust_credit: Some("25".into()),
        adjust_debit: None,
        norito_out: None,
        pretty: true,
    };
    let mut dispute_ctx = TestContext::new();
    file_args.run(&mut dispute_ctx).expect("file dispute runs");
    assert_eq!(dispute_ctx.outputs().len(), 1);

    let state = read_state(&state_path);
    assert_eq!(state.disputes.len(), 1);
    let stored = &state.disputes[0];
    assert_eq!(
        stored.requested_amount,
        Quantity::from_str("120").expect("quantity literal")
    );
    assert_eq!(
        stored
            .requested_adjustment
            .as_ref()
            .expect("adjustment present")
            .amount,
        Quantity::from_str("25").expect("quantity literal")
    );

    let transfer_file = NamedTempFile::new().expect("transfer file");
    let resolve_args = IncentivesServiceDisputeResolveArgs {
        state: state_path.clone(),
        dispute_id: stored.id,
        resolution: IncentivesDisputeResolutionKind::Credit,
        amount: Some("25".into()),
        notes: "approved".into(),
        resolved_at: Some(10_500),
        transfer_out: Some(transfer_file.path().to_path_buf()),
        pretty: true,
    };
    let mut resolve_ctx = TestContext::new();
    resolve_args
        .run(&mut resolve_ctx)
        .expect("resolve dispute runs");
    assert_eq!(resolve_ctx.outputs().len(), 1);

    let state = read_state(&state_path);
    assert_eq!(state.disputes.len(), 1);
    match &state.disputes[0].status {
        StoredDisputeStatus::Resolved { kind, amount, .. } => {
            assert!(matches!(kind, StoredResolutionKind::Credit));
            assert_eq!(
                amount.clone(),
                Some(Quantity::from_str("25").expect("quantity literal"))
            );
        }
        other => panic!("unexpected dispute status: {other:?}"),
    }

    let transfer_bytes = fs::read(transfer_file.path()).expect("read transfer");
    let transfer: InstructionBox = decode_from_bytes(&transfer_bytes).expect("decode transfer");
    let transfer_box = transfer
        .as_any()
        .downcast_ref::<TransferBox>()
        .expect("transfer instruction");
    let TransferBox::Asset(transfer) = transfer_box else {
        panic!("expected asset transfer, found {transfer_box:?}");
    };
    assert_eq!(transfer.object, Quantity::from(25_u32));
    assert_eq!(transfer.destination, sample_account_id("beneficiary"));
    assert_eq!(transfer.source.account, sample_account_id("treasury"));
}
