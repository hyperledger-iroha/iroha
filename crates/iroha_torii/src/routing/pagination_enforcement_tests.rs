use super::*;
use crate::utils::extractors::NoritoJson;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use std::sync::Arc;
const TEST_ACCOUNT: &str = "sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE";
fn test_state() -> Arc<CoreState> {
    Arc::new(State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ))
}
#[derive(Clone, Copy)]
enum ZeroLimitRoute {
    AccountPermissions,
    DomainsList,
    DomainsQuery,
    AssetDefinitionsList,
    AssetDefinitionsQuery,
    RepoAgreementsList,
    RepoAgreementsQuery,
    NftsList,
    NftsQuery,
    AccountsList,
    AccountsQuery,
}
async fn assert_zero_limit_rejected(route: ZeroLimitRoute) {
    let state = test_state();
    let pagination = PaginationParams {
        limit: Some(0),
        offset: 0,
        count_mode: None,
    };
    let list_filter = ListFilterParams {
        filter: None,
        limit: Some(0),
        offset: 0,
        sort: None,
        count_mode: None,
    };
    let envelope = crate::filter::QueryEnvelope {
        pagination: crate::filter::Pagination {
            limit: Some(0),
            offset: 0,
        },
        ..Default::default()
    };
    let error = match route {
        ZeroLimitRoute::AccountPermissions => handle_v1_account_permissions_with_policy(
            state,
            axum::extract::Path(TEST_ACCOUNT.to_owned()),
            crate::NoritoQuery(pagination),
            MaybeTelemetry::disabled(),
        )
        .await
        .err(),
        ZeroLimitRoute::DomainsList => handle_v1_domains(state, crate::NoritoQuery(pagination))
            .await
            .err(),
        ZeroLimitRoute::DomainsQuery => handle_v1_domains_query(state, NoritoJson(envelope))
            .await
            .err(),
        ZeroLimitRoute::AssetDefinitionsList => {
            handle_v1_assets_definitions(state, crate::NoritoQuery(list_filter))
                .await
                .err()
        }
        ZeroLimitRoute::AssetDefinitionsQuery => {
            handle_v1_assets_definitions_query(state, NoritoJson(envelope))
                .await
                .err()
        }
        ZeroLimitRoute::RepoAgreementsList => handle_v1_repo_agreements(
            state,
            crate::NoritoQuery(list_filter),
            MaybeTelemetry::disabled(),
        )
        .await
        .err(),
        ZeroLimitRoute::RepoAgreementsQuery => {
            handle_v1_repo_agreements_query(state, NoritoJson(envelope), MaybeTelemetry::disabled())
                .await
                .err()
        }
        ZeroLimitRoute::NftsList => handle_v1_nfts(state, crate::NoritoQuery(list_filter))
            .await
            .err(),
        ZeroLimitRoute::NftsQuery => handle_v1_nfts_query(state, NoritoJson(envelope))
            .await
            .err(),
        ZeroLimitRoute::AccountsList => handle_v1_accounts(
            state,
            crate::NoritoQuery(list_filter),
            MaybeTelemetry::disabled(),
        )
        .await
        .err(),
        ZeroLimitRoute::AccountsQuery => {
            handle_v1_accounts_query(state, NoritoJson(envelope), MaybeTelemetry::disabled())
                .await
                .err()
        }
    };
    assert!(matches!(
        error,
        Some(Error::AppQueryValidation {
            code: "invalid_pagination",
            ..
        })
    ));
}
#[tokio::test]
async fn list_and_query_route_families_reject_limit_zero() {
    for route in [
        ZeroLimitRoute::AccountPermissions,
        ZeroLimitRoute::DomainsList,
        ZeroLimitRoute::DomainsQuery,
        ZeroLimitRoute::AssetDefinitionsList,
        ZeroLimitRoute::AssetDefinitionsQuery,
        ZeroLimitRoute::RepoAgreementsList,
        ZeroLimitRoute::RepoAgreementsQuery,
        ZeroLimitRoute::NftsList,
        ZeroLimitRoute::NftsQuery,
        ZeroLimitRoute::AccountsList,
        ZeroLimitRoute::AccountsQuery,
    ] {
        assert_zero_limit_rejected(route).await;
    }
}
