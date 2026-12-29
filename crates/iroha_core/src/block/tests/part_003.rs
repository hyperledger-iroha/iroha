#[test]
fn rejected_data_trigger_execution_still_charges_nexus_fee() {
    let _guard = nexus_fee_test_guard(false);

    let chain_id = ChainId::from("rejected-trigger-fee-test");
    let fixture = nexus_fee_fixture(&chain_id, true);
    {
        let mut world = fixture.state.world.block();
        world
            .parameters
            .set_parameter(iroha_data_model::parameter::Parameter::SmartContract(
                iroha_data_model::parameter::SmartContractParameter::ExecutionDepth(0),
            ));
        world.commit();
    }
    let latest_signed = latest_signed_test_block();

    let trigger_id: TriggerId = "fee_depth_limit_trigger".parse().unwrap();
    let flag_key: Name = "fee_trigger_flag".parse().unwrap();
    let event_key: Name = "fee_trigger_event".parse().unwrap();
    let trigger = Trigger::new(
        trigger_id,
        Action::new(
            vec![InstructionBox::from(SetKeyValue::account(
                fixture.payer.clone(),
                flag_key,
                Json::from(true),
            ))],
            Repeats::Indefinitely,
            fixture.payer.clone(),
            DataEventFilter::Any,
        ),
    );
    let fee_payment = nexus_fee_payment(&fixture.definition);
    let mut builder = TransactionBuilder::new(chain_id.clone(), fixture.payer.clone(), fee_payment);
    builder.set_creation_time(Duration::from_millis(0));
    let tx = builder
        .with_instructions::<InstructionBox>([
            Grant::account_permission(
                iroha_executor_data_model::permission::trigger::CanRegisterTrigger {
                    authority: fixture.payer.clone(),
                },
                fixture.payer.clone(),
            )
            .into(),
            Register::trigger(trigger).into(),
            SetKeyValue::account(fixture.payer.clone(), event_key.clone(), Json::from(true)).into(),
        ])
        .sign(fixture.payer_keypair.private_key());
    let (state_block, valid_block) = fixture.validate_transaction(&chain_id, &latest_signed, tx);

    assert_eq!(
        valid_block.as_ref().errors().next().map(|(idx, _)| idx),
        Some(0)
    );
    let first_error = valid_block.as_ref().errors().next().map(|(_, err)| err);
    assert!(
        matches!(
            first_error,
            Some(TransactionRejectionReason::TriggerExecution(
                dm_transaction::error::TriggerExecutionFail::MaxDepthExceeded
            ))
        ),
        "unexpected trigger rejection: {first_error:?}"
    );

    let (payer_balance, sink_balance) = fixture.balances(&state_block);

    assert_eq!(payer_balance, "9", "tx error: {first_error:?}");
    assert_eq!(sink_balance, "0");
    let event_value = state_block
        .world
        .map_account(&fixture.payer, |account| {
            account.value().metadata().get(&event_key).cloned()
        })
        .expect("payer account exists");
    assert!(
        event_value.is_none(),
        "trigger-rejected transaction state changes must still be rolled back"
    );
}
