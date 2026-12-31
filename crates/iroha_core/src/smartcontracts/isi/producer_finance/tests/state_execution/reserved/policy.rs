//! Issuer permission changes after the loan was funded.
use super::*;
use iroha_data_model::{
    asset::{
        ASSET_ISSUER_USAGE_POLICY_METADATA_KEY, AssetIssuerUsagePolicyV1, AssetSubjectBindingV1,
    },
    isi::SetKeyValue,
};
use iroha_primitives::json::Json;

fn issuer_rule(state: &State, height: u64, m: &MandateV1, rule: Json) {
    let mut block = at(state, height);
    let mut tx = block.transaction_for_callback_testing();
    SetKeyValue::asset_definition(
        m.currency.asset.clone(),
        ASSET_ISSUER_USAGE_POLICY_METADATA_KEY.parse().unwrap(),
        rule,
    )
    .execute(&actor(10), &mut tx)
    .unwrap();
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
}

#[test]
fn provider_binding_can_lapse_after_funding_without_blocking_discharge() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let mut pilot = Pilot::boats(m.clone());
    pilot.release_all();
    pilot.step(7, 60, ActionV1::Repay(800)).unwrap();
    let (payer, h, repay) = replay_to_last(&state, &m, &pilot);
    let provider = actor(11);
    let rules = |allowed: &[AccountId]| AssetIssuerUsagePolicyV1 {
        require_subject_binding: true,
        subject_bindings: allowed
            .iter()
            .cloned()
            .map(|id| (id, AssetSubjectBindingV1::default()))
            .collect(),
    };

    // A malformed rule, an ineligible vault and an ineligible payer are
    // execution failures. None consumes the operation or creates a claim.
    for rule in [
        Json::new(true),
        Json::new(rules(std::slice::from_ref(&payer))),
        Json::new(rules(&[m.custody()])),
    ] {
        issuer_rule(&state, h, &m, rule);
        assert!(dispatch(&state, h, &payer, &repay).is_err());
        let view = state.view();
        assert_eq!(claimable(view.world(), m.facility, &provider), Ok(0));
        assert!(receipt(view.world(), repay.operation).unwrap().is_none());
    }
    let mut rule = rules(&[payer.clone(), m.custody()]);
    issuer_rule(&state, h, &m, Json::new(rule.clone()));
    dispatch(&state, h, &payer, &repay).unwrap();
    let fee = OperationV1 {
        operation: [203; 32],
        prior: repay.prior + 1,
        action: ActionV1::PayFee,
        ..repay
    };
    // The account has a binding again, but lacks its required alias.
    rule.subject_bindings.insert(
        provider.clone(),
        AssetSubjectBindingV1 {
            allowed_domains: [DomainId::try_new("saver", "universal").unwrap()].into(),
            ..Default::default()
        },
    );
    issuer_rule(&state, h + 1, &m, Json::new(rule));
    dispatch(&state, h + 1, &payer, &fee).unwrap();
    let view = state.view();
    let result = receipt(view.world(), fee.operation).unwrap().unwrap();
    assert_eq!(result.stage, StageV1::Closed);
    assert_eq!(result.totals.outstanding, 0);
    assert_eq!(result.totals.reserved_payouts, 1_040);
    assert_eq!(claimable(view.world(), m.facility, &provider), Ok(1_040));
    drop(view);

    let claim = facility_op(&m, 204, 1, ActionV1::ClaimReserved(1_040));
    assert!(dispatch(&state, h + 2, &provider, &claim).is_err());
    assert_eq!(
        claimable(state.view().world(), m.facility, &provider),
        Ok(1_040)
    );
    issuer_rule(
        &state,
        h + 3,
        &m,
        Json::new(AssetIssuerUsagePolicyV1::default()),
    );
    dispatch(&state, h + 3, &provider, &claim).unwrap();
    assert_eq!(
        claimable(state.view().world(), m.facility, &provider),
        Ok(0)
    );
    check_replay(&state, &m);
}
