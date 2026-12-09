//! Ensures invalid instructions are rolled back without side effects.
use eyre::Result;
use integration_tests::sandbox;
use iroha::client::TransactionFinalityFailure;
use iroha::collections::{Collection, ListQuery, field};
use iroha::data_model::{
    isi::error::InstructionExecutionError,
    prelude::*,
    query::error::{FindError, QueryExecutionFail},
    transaction::error::TransactionRejectionReason,
};
use iroha::query::QueryError;
use iroha_model_base::domain::DomainId;
use iroha_test_network::*;
use iroha_test_samples::ALICE_ID;

#[test]
fn client_sends_transaction_with_invalid_instruction_should_not_see_any_changes() -> Result<()> {
    let Some((network, _rt)) = sandbox::start_network_blocking_or_skip(
        NetworkBuilder::new(),
        stringify!(client_sends_transaction_with_invalid_instruction_should_not_see_any_changes),
    )?
    else {
        return Ok(());
    };
    let client = network.client();
    let account_id = ALICE_ID.clone();
    let domain = DomainId::try_new("wonderland", "universal")?;
    let created =
        AssetDefinitionId::derive_from_components(domain.clone(), "rollback-created".parse()?);
    let missing =
        AssetDefinitionId::derive_from_components(domain.clone(), "rollback-missing".parse()?);
    let assert_absent = |id: &AssetDefinitionId| -> Result<()> {
        // The definition point query does not return a typed absence identity.
        let page = client.list_page(
            &Collection::AssetDefinitions,
            &ListQuery::new()
                .filter(field("id").eq(id.to_string()))
                .limit(2),
        )?;
        assert!(
            page.next_cursor.is_none(),
            "incomplete exact definition lookup"
        );
        assert!(page.items.is_empty(), "definition {id} exists");
        Ok(())
    };
    assert_absent(&created)?;
    assert_absent(&missing)?;

    let register = Register::asset_definition(AssetDefinition::numeric(
        created.clone(),
        "rollback-created".to_owned(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        Some(domain),
    ));
    let missing_asset = AssetId::new(missing.clone(), account_id.clone());
    let error = client
        .submit_all::<InstructionBox>(
            [
                register.clone().into(),
                Mint::asset_quantity(200u32, missing_asset.clone()).into(),
            ],
            iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .expect_err("invalid second instruction must reject the transaction");
    assert!(
        error
            .downcast_ref::<TransactionFinalityFailure>()
            .is_some_and(|failure| { failure.response().status.kind == "Rejected" }),
        "expected a state-resolved rejection: {error:?}"
    );
    assert!(
        matches!(
            error.downcast_ref::<TransactionRejectionReason>(),
            Some(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                InstructionExecutionError::Find(FindError::AssetDefinition(id))
            ))) if id == &missing
        ),
        "unexpected rollback rejection: {error:?}"
    );
    assert_absent(&created)?;
    assert_absent(&missing)?;
    let asset_error = client
        .client()
        .query_single(FindAssetById::new(missing_asset.clone()))
        .expect_err("rejected mint must leave no asset");
    assert!(matches!(asset_error,
        QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(FindError::Asset(id)))) if *id == missing_asset
    ));

    // Reuse the same registration and change only the mint target. This proves
    // the first instruction was valid and its effects were rolled back.
    let valid_asset = AssetId::new(created.clone(), account_id);
    client.submit_all::<InstructionBox>(
        [
            register.into(),
            Mint::asset_quantity(200u32, valid_asset.clone()).into(),
        ],
        iroha::data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )?;
    let asset = client
        .client()
        .query_single(FindAssetById::new(valid_asset.clone()))?;
    assert_eq!(asset.id(), &valid_asset);
    assert_eq!(asset.value().as_numeric(), &numeric!(200));
    assert_absent(&missing)?;
    Ok(())
}
