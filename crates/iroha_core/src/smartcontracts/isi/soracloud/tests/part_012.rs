#[test]
fn soracloud_uploaded_model_finalize_rejects_retired_pin_after_register() -> Result<(), eyre::Report>
{
    let state = sample_soracloud_state()?;
    let mut state_block = state.block(sample_block_header());
    let mut stx = state_block.transaction();

    let bundle = register_uploaded_model_bundle(&mut stx, 0xD7)?;
    let digest = bundle.sorafs_manifest_digest;
    insert_uploaded_model_pin(&mut stx, digest, PinStatus::Retired(12));

    let result = sample_uploaded_model_finalize_instruction(
        &bundle,
        "uploaded-artifact-retired",
        bundle.bundle_root,
    )
    .execute(&ALICE_ID, &mut stx);
    assert!(result.is_err());
    assert_uploaded_model_artifact_absent(&stx, "uploaded-artifact-retired");
    Ok(())
}
