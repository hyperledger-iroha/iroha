// Pipeline fixture custody after retirement of the baseline consent shim.
#[test]
fn pipeline_metadata_fixture_preserves_action_registration_and_parent() {
    use crate::smartcontracts::isi::triggers::{
        set::ExecutableRef, specialized::LoadedActionTrait,
    };

    let chain_id = ChainId::from("pipeline-metadata-fixture");
    let (authority, _) = gen_account_in("wonderland");
    let state = state_with_transaction_policy(&chain_id, &authority, false, false);
    let native_chain = component_chain(state);
    let state = native_chain.state();
    let parent = state
        .view()
        .latest_block()
        .expect("original parent read")
        .expect("retained signed genesis");
    let trigger_id: TriggerId = "pipeline_metadata_fixture".parse().expect("trigger id");
    let key: Name = "pipeline_metadata_fixture_marker"
        .parse()
        .expect("metadata key");
    // The fixture must retain even a filter that public registration rejects,
    // so the existing negative event-matching cases still exercise it.
    let filter =
        PipelineEventFilterBox::from(BlockEventFilter::new().for_status(BlockStatus::Committed));
    add_pipeline_metadata_trigger(
        state,
        &authority,
        "pipeline_metadata_fixture",
        key.clone(),
        filter.clone(),
    );

    let triggers = state.world.triggers.view();
    let action = triggers
        .pipeline_triggers()
        .get(&trigger_id)
        .expect("fixture action retained in its original store");
    assert_eq!(action.authority, authority);
    assert_eq!(action.filter, filter);
    assert_eq!(action.repeats, Repeats::Exactly(1));
    assert!(action.retry_policy.is_none());
    assert!(action.retry_state.is_none());
    let expected = [InstructionBox::from(SetKeyValue::account(
        authority,
        key,
        Json::new("ok"),
    ))];
    let ExecutableRef::Instructions(instructions) = action.executable() else {
        panic!("fixture must retain its exact instruction body");
    };
    assert_eq!(instructions.as_ref(), expected.as_slice());
    let mut metadata = Metadata::default();
    metadata.insert(
        crate::smartcontracts::isi::triggers::TRIGGER_REGISTERED_BLOCK_HEIGHT_METADATA_KEY
            .parse()
            .expect("registration metadata key"),
        Json::from(parent.header().height().get()),
    );
    assert_eq!(action.metadata, metadata);
    assert_eq!(
        state
            .view()
            .latest_block()
            .expect("parent read after fixture setup")
            .expect("original parent remains")
            .hash(),
        parent.hash(),
        "fixture setup must not replace signed history"
    );
}
