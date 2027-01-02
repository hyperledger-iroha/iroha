// Outermost HTTP request admission for application-API routed reads.
use http_body_util::BodyExt as _;
#[derive(Clone)]
struct AppRoutedReadHttpAdmission {
    reservation: QueryFanoutMemoryReservation,
    decode_plan: ToriiRoutedReadRequestDecodePlan,
    /// Fixed-size replay admission for this exact HTTP request. Each larger-owner
    /// attempt verifies credentials again without publishing the same nonce twice.
    canonical_auth:
        Arc<std::sync::OnceLock<Option<crate::app_auth::CanonicalRequestReplayAdmission>>>,
}
tokio::task_local! {
    static APP_ROUTED_READ_HTTP_ADMISSION: AppRoutedReadHttpAdmission;
    static APP_ROUTED_READ_DEADLINE: tokio::time::Instant;
}
/// Every wait in an HTTP read spends the same absolute request budget.
fn query_admission_remaining(app: &AppState) -> Duration {
    APP_ROUTED_READ_DEADLINE
        .try_with(|deadline| deadline.saturating_duration_since(tokio::time::Instant::now()))
        .unwrap_or(app.query_queue_timeout)
}

fn app_routed_read_deadline_response() -> Response {
    torii_proxy_error_response(
        StatusCode::TOO_MANY_REQUESTS,
        "query_capacity_exceeded",
        "The routed read did not complete within its admission deadline.",
    )
}
/// Replay admission minted by an earlier authenticated attempt of this routed read:
/// `Some(Some(_))` signed, `Some(None)` verified as unsigned, `None` not yet verified.
#[expect(
    clippy::option_option,
    reason = "The outer option records whether authentication ran; the inner option distinguishes signed from verified unsigned requests."
)]
fn routed_read_canonical_auth() -> Option<Option<crate::app_auth::CanonicalRequestReplayAdmission>>
{
    APP_ROUTED_READ_HTTP_ADMISSION
        .try_with(|admission| admission.canonical_auth.get().copied())
        .ok()
        .flatten()
}
/// Retain only a compact replay capability across owner changes, never decoded credentials.
fn remember_routed_read_canonical_auth(
    verified: Option<&crate::app_auth::CanonicalRequestReplayAdmission>,
) {
    let _ = APP_ROUTED_READ_HTTP_ADMISSION.try_with(|admission| {
        let _ = admission.canonical_auth.set(verified.copied());
    });
}
#[cfg(feature = "app_api")]
fn current_app_routed_read_fanout_reservation(
    app: &SharedAppState,
) -> Option<QueryFanoutMemoryReservation> {
    APP_ROUTED_READ_HTTP_ADMISSION
        .try_with(|admission| admission.reservation.clone())
        .ok()
        .filter(|reservation| reservation.belongs_to(app))
}
fn current_app_routed_read_decode_plan() -> Option<ToriiRoutedReadRequestDecodePlan> {
    APP_ROUTED_READ_HTTP_ADMISSION
        .try_with(|admission| admission.decode_plan)
        .ok()
}
#[cfg(feature = "app_api")]
fn app_routed_read_http_admission_is_active() -> bool {
    APP_ROUTED_READ_HTTP_ADMISSION.try_with(|_| ()).is_ok()
}
#[derive(Clone, Debug)]
struct AdmittedAppRoutedReadBody {
    bytes: Bytes,
    #[cfg(feature = "app_api")]
    destination_bytes: usize,
}
#[cfg(feature = "app_api")]
fn admitted_app_routed_read_body(request: &Request<Body>) -> Option<Bytes> {
    if !app_routed_read_http_admission_is_active() {
        return None;
    }
    request
        .extensions()
        .get::<AdmittedAppRoutedReadBody>()
        .map(|body| {
            debug_assert!(body.bytes.len() <= body.destination_bytes);
            body.bytes.clone()
        })
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppRoutedReadHttpDecoder {
    #[cfg(feature = "app_api")]
    None,
    #[cfg(feature = "app_api")]
    Query(&'static str),
    StringQuery(&'static str),
    #[cfg(feature = "app_api")]
    JsonOrNorito(&'static str),
    #[cfg(feature = "app_api")]
    Json(&'static str),
    #[cfg(feature = "app_api")]
    ExactInternalAssetScope,
}
impl AppRoutedReadHttpDecoder {
    fn body_type_name(self) -> Option<&'static str> {
        match self {
            #[cfg(feature = "app_api")]
            Self::JsonOrNorito(name) | Self::Json(name) => Some(name),
            #[cfg(feature = "app_api")]
            Self::None | Self::Query(_) | Self::ExactInternalAssetScope => None,
            Self::StringQuery(_) => None,
        }
    }
    fn typed_request_name(self) -> Option<&'static str> {
        match self {
            #[cfg(feature = "app_api")]
            Self::Query(name) | Self::JsonOrNorito(name) | Self::Json(name) => Some(name),
            Self::StringQuery(name) => Some(name),
            #[cfg(feature = "app_api")]
            Self::None | Self::ExactInternalAssetScope => None,
        }
    }
    #[expect(
        clippy::result_large_err,
        reason = "HTTP rejections retain the complete Axum response at this transport boundary."
    )]
    fn preflight_media(self, headers: &HeaderMap) -> Result<(), Response> {
        #[cfg(not(feature = "app_api"))]
        let _ = headers;
        match self {
            #[cfg(feature = "app_api")]
            Self::JsonOrNorito(_) => crate::utils::typed_request_content_format(headers).map(drop),
            #[cfg(feature = "app_api")]
            Self::Json(_) => crate::utils::canonical_json_request_content_type(headers),
            #[cfg(feature = "app_api")]
            Self::None | Self::Query(_) | Self::ExactInternalAssetScope => Ok(()),
            Self::StringQuery(_) => Ok(()),
        }
    }
}
#[derive(Clone, Copy, Debug)]
#[cfg(feature = "app_api")]
struct AppRoutedReadHttpEndpoint {
    endpoint: ToriiReadEndpointV1,
    route: iroha_torii_shared::route_catalog::RouteDescriptor,
    decoder: AppRoutedReadHttpDecoder,
}
#[cfg(feature = "app_api")]
macro_rules! app_routed_read_endpoint {
    ($endpoint:ident, $route:path, $decoder:expr) => {
        AppRoutedReadHttpEndpoint {
            endpoint: ToriiReadEndpointV1::$endpoint,
            route: $route,
            decoder: $decoder,
        }
    };
}
#[cfg(feature = "app_api")]
const APP_ROUTED_READ_HTTP_ENDPOINTS_V1: [AppRoutedReadHttpEndpoint; 53] = [
    app_routed_read_endpoint!(RolesList, route_catalog::application_api::ROLES_GET, AppRoutedReadHttpDecoder::Query("ListQuery")),
    app_routed_read_endpoint!(RolesQuery, route_catalog::application_api::ROLES_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(AccountRolesGet, route_catalog::application_api::ACCOUNTS_BY_ACCOUNT_ID_ROLES_GET, AppRoutedReadHttpDecoder::Query("ListQuery")),
    app_routed_read_endpoint!(AccountRolesQuery, route_catalog::application_api::ACCOUNTS_BY_ACCOUNT_ID_ROLES_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(AccountPermissionsQuery, route_catalog::application_api::ACCOUNTS_BY_ACCOUNT_ID_PERMISSIONS_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(UaidManifestsQuery, route_catalog::application_api::SPACE_DIRECTORY_UAIDS_BY_UAID_MANIFESTS_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(AccountGet, route_catalog::application_api::ACCOUNTS_BY_ACCOUNT_ID_GET, AppRoutedReadHttpDecoder::None),
    app_routed_read_endpoint!(ExplorerAccountDetail, route_catalog::application_api::EXPLORER_ACCOUNTS_BY_ACCOUNT_ID_GET, AppRoutedReadHttpDecoder::None),
    app_routed_read_endpoint!(AccountAssetsGet, route_catalog::application_api::ACCOUNTS_BY_ACCOUNT_ID_ASSETS_GET, AppRoutedReadHttpDecoder::Query("ListQuery")),
    app_routed_read_endpoint!(AccountAssetsQuery, route_catalog::application_api::ACCOUNTS_BY_ACCOUNT_ID_ASSETS_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(AccountPermissionsGet, route_catalog::application_api::ACCOUNTS_BY_ACCOUNT_ID_PERMISSIONS_GET, AppRoutedReadHttpDecoder::Query("ListQuery")),
    app_routed_read_endpoint!(AccountTransactionsGet, route_catalog::application_api::ACCOUNTS_BY_ACCOUNT_ID_TRANSACTIONS_GET, AppRoutedReadHttpDecoder::Query("ListQuery")),
    app_routed_read_endpoint!(AccountTransactionsQuery, route_catalog::application_api::ACCOUNTS_BY_ACCOUNT_ID_TRANSACTIONS_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(TransactionsQuery, route_catalog::application_api::TRANSACTIONS_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(PipelineTransactionStatusGet, route_catalog::pipeline::TRANSACTION_STATUS, AppRoutedReadHttpDecoder::StringQuery("PipelineStatusQuery")),
    app_routed_read_endpoint!(ProofRecordGet, route_catalog::pipeline::PROOF, AppRoutedReadHttpDecoder::None),
    app_routed_read_endpoint!(AccountsList, route_catalog::application_api::ACCOUNTS_GET, AppRoutedReadHttpDecoder::Query("ListQuery")),
    app_routed_read_endpoint!(AccountsQuery, route_catalog::application_api::ACCOUNTS_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(AccountsPortfolio, route_catalog::application_api::ACCOUNTS_BY_UAID_PORTFOLIO_GET, AppRoutedReadHttpDecoder::Query("AccountsPortfolioQuery")),
    app_routed_read_endpoint!(AssetDefinitionsList, route_catalog::application_api::ASSETS_DEFINITIONS_GET, AppRoutedReadHttpDecoder::Query("ListQuery")),
    app_routed_read_endpoint!(AssetDefinitionGet, route_catalog::application_api::ASSETS_DEFINITIONS_BY_ASSET_GET, AppRoutedReadHttpDecoder::None),
    app_routed_read_endpoint!(AssetDefinitionsQuery, route_catalog::application_api::ASSETS_DEFINITIONS_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(AssetHoldersGet, route_catalog::telemetry::ASSET_HOLDERS, AppRoutedReadHttpDecoder::Query("AssetHolderGetParams")),
    app_routed_read_endpoint!(AssetHoldersQuery, route_catalog::telemetry::ASSET_HOLDERS_QUERY, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(DomainsList, route_catalog::application_api::DOMAINS_GET, AppRoutedReadHttpDecoder::Query("Pagination")),
    app_routed_read_endpoint!(DomainsQuery, route_catalog::application_api::DOMAINS_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(NftsList, route_catalog::application_api::NFTS_GET, AppRoutedReadHttpDecoder::Query("ListQuery")),
    app_routed_read_endpoint!(NftsQuery, route_catalog::application_api::NFTS_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(NexusPublicLaneValidators, route_catalog::application_api::NEXUS_PUBLIC_LANES_BY_LANE_ID_VALIDATORS_GET, AppRoutedReadHttpDecoder::Query("PublicLaneValidatorsQueryParams")),
    app_routed_read_endpoint!(NexusPublicLaneStake, route_catalog::application_api::NEXUS_PUBLIC_LANES_BY_LANE_ID_STAKE_GET, AppRoutedReadHttpDecoder::Query("PublicLaneStakeQueryParams")),
    app_routed_read_endpoint!(NexusPublicLaneRewards, route_catalog::application_api::NEXUS_PUBLIC_LANES_BY_LANE_ID_REWARDS_PENDING_GET, AppRoutedReadHttpDecoder::Query("PublicLaneRewardsQueryParams")),
    app_routed_read_endpoint!(NexusDataspacesAccountSummary, route_catalog::application_api::NEXUS_DATASPACES_ACCOUNTS_BY_LITERAL_SUMMARY_GET, AppRoutedReadHttpDecoder::Query("NexusDataspacesAccountSummaryQueryParams")),
    app_routed_read_endpoint!(SpaceDirectoryBindingsGet, route_catalog::application_api::SPACE_DIRECTORY_UAIDS_BY_UAID_GET, AppRoutedReadHttpDecoder::Query("SpaceDirectoryBindingsQuery")),
    app_routed_read_endpoint!(SpaceDirectoryManifestsGet, route_catalog::application_api::SPACE_DIRECTORY_UAIDS_BY_UAID_MANIFESTS_GET, AppRoutedReadHttpDecoder::Query("ListQuery")),
    app_routed_read_endpoint!(RwasList, route_catalog::application_api::RWAS_GET, AppRoutedReadHttpDecoder::Query("ListQuery")),
    app_routed_read_endpoint!(RwasQuery, route_catalog::application_api::RWAS_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(AliasResolve, route_catalog::aliases::RESOLVE, AppRoutedReadHttpDecoder::Json("AliasResolveRequestDto")),
    app_routed_read_endpoint!(AliasResolveIndex, route_catalog::aliases::RESOLVE_INDEX, AppRoutedReadHttpDecoder::Json("AliasResolveIndexRequestDto")),
    app_routed_read_endpoint!(AliasLookupByAccount, route_catalog::aliases::BY_ACCOUNT, AppRoutedReadHttpDecoder::Json("AliasLookupByAccountRequestDto")),
    app_routed_read_endpoint!(ExplorerAssetDefinitionDetail, route_catalog::application_api::EXPLORER_ASSET_DEFINITIONS_BY_DEFINITION_ID_GET, AppRoutedReadHttpDecoder::None),
    app_routed_read_endpoint!(ExplorerAssetDefinitionEconometrics, route_catalog::application_api::EXPLORER_ASSET_DEFINITIONS_BY_DEFINITION_ID_ECONOMETRICS_GET, AppRoutedReadHttpDecoder::None),
    app_routed_read_endpoint!(ExplorerAssetDefinitionSnapshot, route_catalog::application_api::EXPLORER_ASSET_DEFINITIONS_BY_DEFINITION_ID_SNAPSHOT_GET, AppRoutedReadHttpDecoder::None),
    app_routed_read_endpoint!(ContractAliasResolve, route_catalog::contracts_and_verification_keys::CONTRACTS_ALIASES_RESOLVE_POST, AppRoutedReadHttpDecoder::Json("ContractAliasResolveRequestDto")),
    app_routed_read_endpoint!(ContractStateGet, route_catalog::contracts_and_verification_keys::CONTRACTS_STATE_GET, AppRoutedReadHttpDecoder::Query("ContractStateQuery")),
    app_routed_read_endpoint!(ContractViewPost, route_catalog::contracts_and_verification_keys::CONTRACTS_VIEW_POST, AppRoutedReadHttpDecoder::JsonOrNorito("ContractViewDto")),
    app_routed_read_endpoint!(ContractViewBatchPost, route_catalog::contracts_and_verification_keys::CONTRACTS_VIEW_BATCH_POST, AppRoutedReadHttpDecoder::JsonOrNorito("ContractViewBatchDto")),
    app_routed_read_endpoint!(AccountHistoryQuery, route_catalog::application_api::ACCOUNTS_BY_ACCOUNT_ID_HISTORY_QUERY_POST, AppRoutedReadHttpDecoder::Json("ListQuery")),
    app_routed_read_endpoint!(AccountHistoryGet, route_catalog::application_api::ACCOUNTS_BY_ACCOUNT_ID_HISTORY_GET, AppRoutedReadHttpDecoder::Query("ListQuery")),
    app_routed_read_endpoint!(InternalAccountGet, route_catalog::application_api::INTERNAL_ACCOUNTS_BY_ACCOUNT_ID_GET, AppRoutedReadHttpDecoder::None),
    app_routed_read_endpoint!(InternalAccountTransactionGet, route_catalog::application_api::INTERNAL_ACCOUNTS_BY_ACCOUNT_ID_TRANSACTIONS_BY_ENTRYPOINT_HASH_GET, AppRoutedReadHttpDecoder::None),
    app_routed_read_endpoint!(InternalAccountAssetGet, route_catalog::application_api::INTERNAL_ACCOUNTS_BY_ACCOUNT_ID_ASSETS_BY_ASSET_DEFINITION_ID_GET, AppRoutedReadHttpDecoder::ExactInternalAssetScope),
    app_routed_read_endpoint!(ContractDeploymentState, route_catalog::contracts_and_verification_keys::CONTRACTS_DEPLOYMENT_STATE_POST, AppRoutedReadHttpDecoder::Json("ContractDeploymentStateRequestDto")),
    app_routed_read_endpoint!(AccountOnboardingCurrentState, route_catalog::application_api::ACCOUNTS_ONBOARDING_CURRENT_STATE_POST, AppRoutedReadHttpDecoder::Json("AccountOnboardingCurrentStateRequestV1")),
];
/// Closed local collections share the HTTP owner without inventing wire endpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(feature = "app_api")]
enum AppLocalCollectionRead {
    AccountInspection,
    ContractActivity,
    ContractEvents,
    SwapFills,
    SwapCandles,
    TraderActivity,
    TraderAccount,
    UranaiMarketHistory,
    AssetMovements,
    RepoAgreements,
    SubscriptionPlans,
    Subscriptions,
    ExplorerAccounts,
    ExplorerDomains,
    ExplorerAssetDefinitions,
    ExplorerAssets,
    ExplorerNfts,
    ExplorerRwas,
    ExplorerBlocks,
    ExplorerTransactions,
    ExplorerLatestTransactions,
    ExplorerInstructions,
    ExplorerLatestInstructions,
    ExplorerBlockDetail,
    ExplorerTransactionDetail,
    ExplorerTransactionProof,
    ExplorerInstructionDetail,
    ExplorerInstructionContractView,
    ExplorerHealth,
    ExplorerDomainDetail,
    ExplorerAssetDetail,
    ExplorerNftDetail,
    ExplorerRwaDetail,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppReadHttpIdentity {
    #[cfg(feature = "app_api")]
    Routed(ToriiReadEndpointV1),
    #[cfg(feature = "app_api")]
    LocalCollection(AppLocalCollectionRead),
    Sccp(SccpHttpRead),
}
#[derive(Clone, Copy, Debug)]
struct AppReadHttpRoute {
    endpoint: AppReadHttpIdentity,
    route: iroha_torii_shared::route_catalog::RouteDescriptor,
    decoder: AppRoutedReadHttpDecoder,
}
impl AppReadHttpRoute {
    fn body_limit(self, admitted_limit: usize) -> usize {
        #[cfg(feature = "app_api")]
        if matches!(
            self.endpoint,
            AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::AccountInspection)
        ) {
            return admitted_limit.min(account_inspection::MAX_REQUEST_BYTES);
        }
        admitted_limit
    }

    fn body_read_timeout(self, configured_timeout: Duration) -> Duration {
        #[cfg(feature = "app_api")]
        if matches!(
            self.endpoint,
            AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::AccountInspection)
        ) {
            return configured_timeout.min(account_inspection::BODY_READ_TIMEOUT);
        }
        configured_timeout
    }

    /// Largest owner that may serve this read. A proof checks a whole Commit certificate, which
    /// the ordinary working set cannot fund once validators vote with ML-DSA-65.
    fn owner_ceiling(self, app: &AppState) -> usize {
        let ordinary = app.query_fanout_working_set_bytes;
        if matches!(
            self.endpoint,
            AppReadHttpIdentity::Sccp(SccpHttpRead::MessageProof | SccpHttpRead::ControlProof)
        ) {
            ordinary.max(app.finality_working_set_bytes)
        } else {
            ordinary
        }
    }
}
#[cfg(feature = "app_api")]
const APP_LOCAL_COLLECTION_HTTP_ROUTES_V1: [AppReadHttpRoute; 50] = [
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::AccountInspection),
        route: route_catalog::application_api::ACCOUNTS_INSPECT_POST,
        decoder: AppRoutedReadHttpDecoder::Json("AccountInspectionRequest"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ContractActivity),
        route: route_catalog::application_api::CONTRACTS_ACTIVITY_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ContractActivity),
        route: route_catalog::application_api::CONTRACTS_ACTIVITY_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ContractEvents),
        route: route_catalog::application_api::CONTRACTS_EVENTS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ContractEvents),
        route: route_catalog::application_api::CONTRACTS_EVENTS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    // Rollups read the same authenticated event history as /contracts/events.
    // Even an empty wallet may need to build the index under the HTTP reservation.
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::SwapFills),
        route: route_catalog::application_api::CONTRACTS_ROLLUPS_SWAPS_FILLS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ContractRollupSwapsFillsParams"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::SwapCandles),
        route: route_catalog::application_api::CONTRACTS_ROLLUPS_SWAPS_CANDLES_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ContractRollupSwapsCandlesParams"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::TraderActivity),
        route: route_catalog::application_api::CONTRACTS_ROLLUPS_TRADER_ACTIVITY_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ContractEventGetParams"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::TraderAccount),
        route: route_catalog::application_api::CONTRACTS_ROLLUPS_TRADER_ACCOUNT_GET,
        decoder: AppRoutedReadHttpDecoder::Query("TraderRollupAccountParams"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::UranaiMarketHistory),
        route: route_catalog::application_api::CONTRACTS_ROLLUPS_URANAI_MARKETS_HISTORY_GET,
        decoder: AppRoutedReadHttpDecoder::Query("UranaiMarketHistoryParams"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::AssetMovements),
        route: route_catalog::application_api::ASSETS_BY_DEFINITION_ID_MOVEMENTS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::AssetMovements),
        route: route_catalog::application_api::ASSETS_BY_DEFINITION_ID_MOVEMENTS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::RepoAgreements),
        route: route_catalog::application_api::REPO_AGREEMENTS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::RepoAgreements),
        route: route_catalog::application_api::REPO_AGREEMENTS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::SubscriptionPlans),
        route: route_catalog::application_api::SUBSCRIPTIONS_PLANS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::SubscriptionPlans),
        route: route_catalog::application_api::SUBSCRIPTIONS_PLANS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::Subscriptions),
        route: route_catalog::application_api::SUBSCRIPTIONS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::Subscriptions),
        route: route_catalog::application_api::SUBSCRIPTIONS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerAccounts),
        route: route_catalog::application_api::EXPLORER_ACCOUNTS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerAccounts),
        route: route_catalog::application_api::EXPLORER_ACCOUNTS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerDomains),
        route: route_catalog::application_api::EXPLORER_DOMAINS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerDomains),
        route: route_catalog::application_api::EXPLORER_DOMAINS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerAssetDefinitions,
        ),
        route: route_catalog::application_api::EXPLORER_ASSET_DEFINITIONS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerAssetDefinitions,
        ),
        route: route_catalog::application_api::EXPLORER_ASSET_DEFINITIONS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerAssets),
        route: route_catalog::application_api::EXPLORER_ASSETS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerAssets),
        route: route_catalog::application_api::EXPLORER_ASSETS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerNfts),
        route: route_catalog::application_api::EXPLORER_NFTS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerNfts),
        route: route_catalog::application_api::EXPLORER_NFTS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerRwas),
        route: route_catalog::application_api::EXPLORER_RWAS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerRwas),
        route: route_catalog::application_api::EXPLORER_RWAS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerBlocks),
        route: route_catalog::application_api::EXPLORER_BLOCKS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerBlocks),
        route: route_catalog::application_api::EXPLORER_BLOCKS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerTransactions,
        ),
        route: route_catalog::application_api::EXPLORER_TRANSACTIONS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerTransactions,
        ),
        route: route_catalog::application_api::EXPLORER_TRANSACTIONS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerLatestTransactions,
        ),
        route: route_catalog::application_api::EXPLORER_TRANSACTIONS_LATEST_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerLatestTransactions,
        ),
        route: route_catalog::application_api::EXPLORER_TRANSACTIONS_LATEST_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerInstructions,
        ),
        route: route_catalog::application_api::EXPLORER_INSTRUCTIONS_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerInstructions,
        ),
        route: route_catalog::application_api::EXPLORER_INSTRUCTIONS_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerLatestInstructions,
        ),
        route: route_catalog::application_api::EXPLORER_INSTRUCTIONS_LATEST_GET,
        decoder: AppRoutedReadHttpDecoder::Query("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerLatestInstructions,
        ),
        route: route_catalog::application_api::EXPLORER_INSTRUCTIONS_LATEST_QUERY_POST,
        decoder: AppRoutedReadHttpDecoder::Json("ListQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerBlockDetail),
        route: route_catalog::application_api::EXPLORER_BLOCKS_BY_IDENTIFIER_GET,
        decoder: AppRoutedReadHttpDecoder::None,
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerTransactionDetail,
        ),
        route: route_catalog::application_api::EXPLORER_TRANSACTIONS_BY_HASH_GET,
        decoder: AppRoutedReadHttpDecoder::None,
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerTransactionProof,
        ),
        route: route_catalog::application_api::EXPLORER_TRANSACTIONS_BY_HASH_PROOF_GET,
        decoder: AppRoutedReadHttpDecoder::None,
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerInstructionDetail,
        ),
        route: route_catalog::application_api::EXPLORER_INSTRUCTIONS_BY_HASH_BY_INDEX_GET,
        decoder: AppRoutedReadHttpDecoder::None,
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerInstructionContractView,
        ),
        route:
            route_catalog::application_api::EXPLORER_INSTRUCTIONS_BY_HASH_BY_INDEX_CONTRACT_VIEW_GET,
        decoder: AppRoutedReadHttpDecoder::None,
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerHealth),
        route: route_catalog::application_api::EXPLORER_HEALTH_GET,
        decoder: AppRoutedReadHttpDecoder::None,
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(
            AppLocalCollectionRead::ExplorerDomainDetail,
        ),
        route: route_catalog::application_api::EXPLORER_DOMAINS_BY_DOMAIN_ID_GET,
        decoder: AppRoutedReadHttpDecoder::None,
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerAssetDetail),
        route: route_catalog::application_api::EXPLORER_ASSETS_BY_ASSET_ID_GET,
        decoder: AppRoutedReadHttpDecoder::None,
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerNftDetail),
        route: route_catalog::application_api::EXPLORER_NFTS_BY_NFT_ID_GET,
        decoder: AppRoutedReadHttpDecoder::None,
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::LocalCollection(AppLocalCollectionRead::ExplorerRwaDetail),
        route: route_catalog::application_api::EXPLORER_RWAS_BY_RWA_ID_GET,
        decoder: AppRoutedReadHttpDecoder::None,
    },
];
/// Closed SCCP selectors reuse the exact bodyless request admission and decoder corridor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SccpHttpRead {
    History,
    MessageProof,
    ControlProof,
}
const SCCP_HTTP_READ_ROUTES_V1: [AppReadHttpRoute; 3] = [
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::Sccp(SccpHttpRead::History),
        route: route_catalog::sccp::HISTORY,
        decoder: AppRoutedReadHttpDecoder::StringQuery("HistoryQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::Sccp(SccpHttpRead::MessageProof),
        route: route_catalog::sccp::MESSAGE_PROOF,
        decoder: AppRoutedReadHttpDecoder::StringQuery("ProofQuery"),
    },
    AppReadHttpRoute {
        endpoint: AppReadHttpIdentity::Sccp(SccpHttpRead::ControlProof),
        route: route_catalog::sccp::CONTROL_PROOF,
        decoder: AppRoutedReadHttpDecoder::StringQuery("ProofQuery"),
    },
];
fn app_routed_read_http_endpoint(route_id: &str) -> Option<AppReadHttpRoute> {
    // Non-routed requests go through this admission layer too. Index the
    // closed route tables once instead of scanning all descriptors on a miss.
    static ROUTES: std::sync::LazyLock<std::collections::HashMap<&'static str, AppReadHttpRoute>> =
        std::sync::LazyLock::new(|| {
            let routes = SCCP_HTTP_READ_ROUTES_V1.into_iter();
            #[cfg(feature = "app_api")]
            let routes = routes
                .chain(
                    APP_ROUTED_READ_HTTP_ENDPOINTS_V1
                        .iter()
                        .map(|entry| AppReadHttpRoute {
                            endpoint: AppReadHttpIdentity::Routed(entry.endpoint),
                            route: entry.route,
                            decoder: entry.decoder,
                        }),
                )
                .chain(APP_LOCAL_COLLECTION_HTTP_ROUTES_V1);
            routes
                .map(|entry| (entry.route.stable_route_id(), entry))
                .collect()
        });
    ROUTES.get(route_id).copied()
}
async fn enforce_app_routed_read_http_admission(
    State(app): State<SharedAppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let Some(endpoint) = request
        .extensions()
        .get::<MatchedRouteMetadata>()
        .and_then(|metadata| app_routed_read_http_endpoint(metadata.stable_route_id()))
    else {
        return next.run(request).await;
    };
    let read = serve_app_routed_read_with_admission(app.clone(), request, next, endpoint);
    // Zero retains the configured fail-fast admission contract; it is not a
    // zero-duration execution deadline for otherwise immediately admitted reads.
    if app.query_queue_timeout.is_zero() {
        return read.await;
    }
    let deadline = tokio::time::Instant::now() + app.query_queue_timeout;
    APP_ROUTED_READ_DEADLINE
        .scope(deadline, async {
            tokio::time::timeout_at(deadline, read)
                .await
                .unwrap_or_else(|_| app_routed_read_deadline_response())
        })
        .await
}

async fn serve_app_routed_read_with_admission(
    app: SharedAppState,
    request: Request<Body>,
    next: Next,
    endpoint: AppReadHttpRoute,
) -> Response {
    if let Err(response) = endpoint.decoder.preflight_media(request.headers()) {
        return response;
    }
    let decode_plan = match ToriiRoutedReadMemoryBudget::new(
        app.query_fanout_working_set_bytes,
        app.torii_proxy_max_response_bytes,
    )
    .and_then(|budget| budget.request_decode_plan_for_path(endpoint.route.path()))
    {
        Ok(plan) => plan,
        Err(response) => return response,
    };
    // Hyper has already retained the complete request target. Charge its URI
    // representation once, including an absolute-form scheme/authority, fixed
    // route literals, dynamic percent-encoded path segments, and query bytes.
    // Axum's path percent decoder can only shrink this representation before
    // bounded typed/canonical parsing starts.
    let target_bytes = app_routed_read_raw_target_bytes(request.uri());
    if let Err(response) = decode_plan.admit_raw_input(target_bytes) {
        return map_app_routed_read_request_response(response);
    }
    let accepts_body = endpoint.decoder.body_type_name().is_some();
    let body_limit = if accepts_body {
        endpoint.body_limit(
            decode_plan
                .raw_input_limit_bytes
                .saturating_sub(target_bytes),
        )
    } else {
        0
    };
    let preflight_declared_body_bytes = match if accepts_body {
        preflight_app_routed_read_content_length(request.headers(), body_limit)
    } else {
        preflight_bodyless_app_routed_read(request.headers())
    } {
        Ok(declared) => declared,
        Err(response) => return response,
    };
    // Start with the smallest owner whose own limits admit this target and declared
    // body; a body without a declared length starts with the configured working set.
    // A read moves to the next owner only when a limit derived from its current
    // owner refuses it, so every attempt is bounded by the owner it actually holds.
    let ceiling = endpoint.owner_ceiling(&app);
    let mut working_sets = routed_read_owner_working_sets_to(ceiling)
        .filter(|&working_set| {
            app_routed_read_owner_admits(
                &app,
                endpoint,
                working_set,
                target_bytes,
                accepts_body.then_some(preflight_declared_body_bytes),
            )
        })
        .peekable();
    // Read the complete body before asking for execution credit. The client decides how
    // slowly a body arrives, so a stalled one may hold only the retention credit of the
    // bytes it has sent, never a working set that complete requests need. The credit is
    // kept through every retry. Neither pool waits while holding credit needed by a
    // request acquiring the pools in the opposite order.
    let destination_bytes = if accepts_body {
        preflight_declared_body_bytes.unwrap_or(body_limit)
    } else {
        0
    };
    let body_memory = match acquire_app_routed_read_body_memory(&app, destination_bytes).await {
        Ok(memory) => memory,
        Err(response) => return response,
    };
    let canonical_auth = Arc::new(std::sync::OnceLock::new());
    let (parts, unread_body) = request.into_parts();
    let admitted_body = match tokio::time::timeout(
        endpoint.body_read_timeout(app.app_api_routed_read_body_read_timeout),
        collect_app_routed_read_body(
            unread_body,
            body_limit,
            preflight_declared_body_bytes,
            body_memory,
        ),
    )
    .await
    {
        Ok(Ok(body)) => body,
        Ok(Err(response)) => return response,
        Err(_) => {
            return torii_proxy_error_response(
                StatusCode::REQUEST_TIMEOUT,
                "request_body_timeout",
                "The application routed-read body did not complete before its absolute deadline.",
            );
        }
    };
    let _inventory_identity = (endpoint.endpoint, endpoint.decoder.typed_request_name());
    loop {
        let working_set = working_sets
            .next()
            .unwrap_or(ceiling);
        // Axum has already installed its decoded URL-parameter Arcs before an
        // endpoint middleware runs. That pre-route allocation is covered by the
        // listener's bounded HTTP-head envelope. Reject an over-P target before a
        // fanout permit can overlap it; for an accepted target, the decoded values
        // only shrink and share the outer P phase with the exact body destination.
        let reservation = match acquire_app_routed_read_http_memory(&app, working_set).await {
            Ok(reservation) => reservation,
            Err(response) => return response,
        };
        // From admission onward, every decoder uses the geometry owned by this
        // permit. The earlier configuration-derived plan only preflights framing
        // before acquisition; it cannot authorize a larger retained decode graph.
        let decode_plan = match ToriiRoutedReadMemoryBudget::from_envelope(
            match reservation.admitted_envelope(&app) {
                Ok(envelope) => envelope,
                Err(response) => {
                    return hold_query_fanout_memory_in_response_body(response, reservation);
                }
            },
            app.torii_proxy_max_response_bytes,
        )
        .request_decode_plan_for_path(endpoint.route.path())
        {
            Ok(plan) => plan,
            Err(response) => {
                return hold_query_fanout_memory_in_response_body(response, reservation);
            }
        };
        if let Err(response) = decode_plan.admit_raw_input(target_bytes) {
            return hold_query_fanout_memory_in_response_body(
                map_app_routed_read_request_response(response),
                reservation,
            );
        }
        let body_limit = if accepts_body {
            endpoint.body_limit(
                decode_plan
                    .raw_input_limit_bytes
                    .saturating_sub(target_bytes),
            )
        } else {
            0
        };
        if admitted_body.bytes.len() > body_limit {
            return hold_query_fanout_memory_in_response_body(
                app_routed_read_request_capacity_response(
                    "raw body bytes",
                    admitted_body.bytes.len(),
                    body_limit,
                ),
                reservation,
            );
        }
        // Every attempt decodes the exact bytes that were admitted once.
        let body = AdmittedAppRoutedReadBody::clone(&admitted_body);
        let mut request = Request::from_parts(parts.clone(), Body::from(body.bytes.clone()));
        if accepts_body {
            request.extensions_mut().insert(body);
        }
        let admission = AppRoutedReadHttpAdmission {
            reservation: reservation.clone(),
            decode_plan,
            canonical_auth: Arc::clone(&canonical_auth),
        };
        let response = APP_ROUTED_READ_HTTP_ADMISSION
            .scope(admission, next.clone().run(request))
            .await;
        if working_sets.peek().is_some() && app_routed_read_owner_refused(&response, &reservation) {
            // Retained exact bytes keep their independent body-pool lease. Release
            // execution credit before waiting for a larger execution owner.
            drop(response);
            drop(reservation);
            continue;
        }
        return hold_app_routed_read_reservation_if_needed(response, reservation);
    }
}
/// Whether the owner limits derived from `working_set_bytes` admit this request target and,
/// for a body-bearing route, its declared body length (`Some(None)`: undeclared).
#[expect(
    clippy::option_option,
    reason = "No body, an undeclared body length, and a known body length have distinct admission limits."
)]
fn app_routed_read_owner_admits(
    app: &AppState,
    endpoint: AppReadHttpRoute,
    working_set_bytes: usize,
    target_bytes: usize,
    declared_body_bytes: Option<Option<usize>>,
) -> bool {
    let Ok(plan) =
        QueryFanoutMemoryEnvelope::for_body_admission(working_set_bytes).and_then(|envelope| {
            ToriiRoutedReadMemoryBudget::from_envelope(envelope, app.torii_proxy_max_response_bytes)
                .request_decode_plan_for_path(endpoint.route.path())
        })
    else {
        return false;
    };
    if plan.admit_raw_input(target_bytes).is_err() {
        return false;
    }
    match declared_body_bytes {
        None => true,
        Some(Some(declared)) => {
            declared <= endpoint.body_limit(plan.raw_input_limit_bytes.saturating_sub(target_bytes))
        }
        Some(None) => working_set_bytes >= app.query_fanout_working_set_bytes,
    }
}
/// Whether this routed read was refused by a limit derived from its own owner, so a
/// larger owner can serve it: owner-limit refusals answer `query_capacity_exceeded`
/// or mark the owner, including when a producer returns a valid partial page after
/// exhausting its source budget. The caller retries only while a larger owner exists.
fn app_routed_read_owner_refused(
    response: &Response,
    reservation: &QueryFanoutMemoryReservation,
) -> bool {
    reservation.owner_limit_refused()
        || (!response.status().is_success()
            && response
                .headers()
                .get("x-iroha-reject-code")
                .is_some_and(|code| code == "query_capacity_exceeded"))
}
fn app_routed_read_raw_target_bytes(uri: &axum::http::Uri) -> usize {
    let path_and_query = uri
        .path_and_query()
        .map_or_else(|| uri.path().len(), |target| target.as_str().len());
    let mut total = Some(path_and_query);
    if let Some(scheme) = uri.scheme_str() {
        total = total
            .and_then(|bytes| bytes.checked_add(scheme.len()))
            .and_then(|bytes| bytes.checked_add(1)); // `:`
    }
    if let Some(authority) = uri.authority() {
        let prefix = if uri.scheme().is_some() { 2 } else { 0 }; // `//`
        total = total
            .and_then(|bytes| bytes.checked_add(prefix))
            .and_then(|bytes| bytes.checked_add(authority.as_str().len()));
    }
    // A parsed in-memory URI cannot realistically overflow this sum. Mapping
    // overflow above every valid admission limit keeps the boundary fail-closed.
    total.unwrap_or(usize::MAX)
}
fn hold_app_routed_read_reservation_if_needed(
    response: Response,
    reservation: QueryFanoutMemoryReservation,
) -> Response {
    if response
        .extensions()
        .get::<QueryFanoutMemoryReservation>()
        .is_some()
    {
        response
    } else {
        hold_query_fanout_memory_in_response_body(response, reservation)
    }
}
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn preflight_app_routed_read_content_length(
    headers: &HeaderMap,
    body_limit: usize,
) -> Result<Option<usize>, Response> {
    if headers.contains_key(axum::http::header::CONTENT_LENGTH)
        && headers.contains_key(axum::http::header::TRANSFER_ENCODING)
    {
        return Err(torii_proxy_error_response(
            StatusCode::BAD_REQUEST,
            "request_body_invalid",
            "Content-Length and Transfer-Encoding cannot both frame one request body.",
        ));
    }
    let mut values = headers.get_all(axum::http::header::CONTENT_LENGTH).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(torii_proxy_error_response(
            StatusCode::BAD_REQUEST,
            "request_body_invalid",
            "The request contains multiple Content-Length values.",
        ));
    }
    let encoded = value.as_bytes();
    if encoded.is_empty()
        || !encoded.iter().all(u8::is_ascii_digit)
        || (encoded.len() > 1 && encoded[0] == b'0')
    {
        return Err(torii_proxy_error_response(
            StatusCode::BAD_REQUEST,
            "request_body_invalid",
            "The request Content-Length is not a canonical unsigned decimal.",
        ));
    }
    let declared = value
        .to_str()
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| {
            app_routed_read_request_capacity_response(
                "declared body bytes",
                body_limit.saturating_add(1),
                body_limit,
            )
        })?;
    if declared > body_limit {
        return Err(app_routed_read_request_capacity_response(
            "declared body bytes",
            declared,
            body_limit,
        ));
    }
    Ok(Some(declared))
}
#[expect(
    clippy::result_large_err,
    reason = "HTTP rejections retain the complete Axum response at this transport boundary."
)]
fn preflight_bodyless_app_routed_read(headers: &HeaderMap) -> Result<Option<usize>, Response> {
    if headers.contains_key(axum::http::header::TRANSFER_ENCODING) {
        return Err(torii_proxy_error_response(
            StatusCode::BAD_REQUEST,
            "request_body_invalid",
            "This application routed-read endpoint does not accept a framed request body.",
        ));
    }
    preflight_app_routed_read_content_length(headers, 0)
}
async fn collect_app_routed_read_body(
    body: Body,
    limit: usize,
    declared_bytes: Option<usize>,
    memory: AppRoutedReadBodyMemory,
) -> Result<AdmittedAppRoutedReadBody, Response> {
    // Storage and its credit grow with the bytes that have arrived, up to the declared
    // length or, without Content-Length, the whole limit. A non-empty exact owner moves
    // into the request extension and replacement body; a zero-length owner is dropped
    // only after EOF and replaced by the canonical static empty `Bytes` value.
    let destination_bytes = declared_bytes.unwrap_or(limit);
    if destination_bytes != memory.capacity_bytes {
        return Err(torii_proxy_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_server_error",
            "The routed-read body destination differs from its reserved memory.",
        ));
    }
    let mut owner = ExactAppRoutedReadBody {
        storage: Vec::new(),
        memory,
    };
    let mut body = body;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| app_routed_read_body_error_response())?;
        let data = frame.into_data().map_err(|_| {
            torii_proxy_error_response(
                StatusCode::BAD_REQUEST,
                "request_body_invalid",
                "Application routed-read request trailers are not accepted.",
            )
        })?;
        if data.is_empty() {
            continue;
        }
        let next = owner.storage.len().checked_add(data.len()).ok_or_else(|| {
            app_routed_read_request_capacity_response(
                "raw body bytes",
                limit.saturating_add(1),
                limit,
            )
        })?;
        if next > destination_bytes {
            return Err(app_routed_read_request_capacity_response(
                "raw body bytes",
                next,
                destination_bytes,
            ));
        }
        if !owner.memory.cover(next) {
            return Err(app_routed_read_deadline_response());
        }
        let unused = owner.memory.charged_bytes - owner.storage.len();
        owner.storage.try_reserve_exact(unused).map_err(|_| {
            torii_proxy_error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "route_unavailable",
                "The admitted application request destination could not be allocated.",
            )
        })?;
        owner.storage.extend_from_slice(&data);
    }
    if let Some(declared_bytes) = declared_bytes
        && owner.storage.len() != declared_bytes
    {
        return Err(torii_proxy_error_response(
            StatusCode::BAD_REQUEST,
            "request_body_invalid",
            format!(
                "The request body length differs from Content-Length (actual {}, declared {declared_bytes}).",
                owner.storage.len()
            ),
        ));
    }
    let bytes = if owner.storage.is_empty() {
        Bytes::new()
    } else {
        Bytes::from_owner(owner)
    };
    Ok(AdmittedAppRoutedReadBody {
        bytes,
        #[cfg(feature = "app_api")]
        destination_bytes,
    })
}
fn app_routed_read_body_error_response() -> Response {
    torii_proxy_error_response(
        StatusCode::BAD_REQUEST,
        "request_body_invalid",
        "The application routed-read request body stream failed.",
    )
}
struct ExactAppRoutedReadBody {
    storage: Vec<u8>,
    // Declared last: storage is freed before its original pool credit returns.
    memory: AppRoutedReadBodyMemory,
}

/// Credit that a request body owns before its first byte arrives.
///
/// It covers ordinary requests in one step. A larger body must send bytes to own more, so a
/// client that announces a large body and then stalls does not take the pool from others.
const APP_ROUTED_READ_BODY_INITIAL_CREDIT_BYTES: usize = 8 * 1024;

/// Retention credit of one body, charged for the bytes that arrive and not for the bytes that
/// the client announces.
struct AppRoutedReadBodyMemory {
    pool: ByteWeightedMemoryPool,
    /// Upper bound of `charged_bytes`: the declared length or the endpoint's limit.
    capacity_bytes: usize,
    charged_bytes: usize,
    permit: Option<tokio::sync::OwnedSemaphorePermit>,
}
impl AppRoutedReadBodyMemory {
    /// Credit that a body of up to `capacity_bytes` owns before its first byte.
    fn initial_bytes(capacity_bytes: usize) -> usize {
        capacity_bytes.min(APP_ROUTED_READ_BODY_INITIAL_CREDIT_BYTES)
    }
    /// Take the first part of a body's credit from `pool` without waiting for it.
    fn try_new(pool: &ByteWeightedMemoryPool, capacity_bytes: usize) -> Option<Self> {
        let mut memory = Self {
            pool: pool.clone(),
            capacity_bytes,
            charged_bytes: 0,
            permit: None,
        };
        memory
            .cover(Self::initial_bytes(capacity_bytes))
            .then_some(memory)
    }
    /// Own credit for the first `needed` body bytes, which must not exceed the capacity.
    ///
    /// Growth doubles, so a body is charged at most twice what it sent. While others hold part of
    /// the pool a smaller step may still fit, but no step is so small that copying the body into
    /// its new storage would cost quadratic time. Growth never waits: two half-received bodies
    /// that wait for each other's credit would both run into the deadline.
    fn cover(&mut self, needed: usize) -> bool {
        if needed > self.charged_bytes {
            for divisor in [1, 2, 4, 8] {
                let step = self.charged_bytes / divisor;
                let target = needed
                    .max(self.charged_bytes.saturating_add(step))
                    .min(self.capacity_bytes);
                if self.grow_to(target) {
                    break;
                }
            }
        }
        needed <= self.charged_bytes
    }
    fn grow_to(&mut self, target: usize) -> bool {
        let Some(credit) = target
            .checked_sub(self.charged_bytes)
            .and_then(|bytes| u64::try_from(bytes).ok())
            .and_then(|additional| self.pool.try_acquire_parts([additional]))
        else {
            return false;
        };
        match &mut self.permit {
            Some(permit) => permit.merge(credit),
            None => self.permit = Some(credit),
        }
        self.charged_bytes = target;
        true
    }
}

/// Queue for the first part of a body's retention credit.
async fn acquire_app_routed_read_body_memory(
    app: &SharedAppState,
    capacity_bytes: usize,
) -> Result<AppRoutedReadBodyMemory, Response> {
    let pool = app.app_routed_read_body_inflight.clone();
    let charged_bytes = AppRoutedReadBodyMemory::initial_bytes(capacity_bytes);
    let permit = if charged_bytes == 0 {
        None
    } else {
        Some(
            acquire_query_pool_credit_from(app, &pool, charged_bytes)
                .await
                .ok_or_else(app_routed_read_deadline_response)?,
        )
    };
    Ok(AppRoutedReadBodyMemory {
        pool,
        capacity_bytes,
        charged_bytes,
        permit,
    })
}
impl AsRef<[u8]> for ExactAppRoutedReadBody {
    fn as_ref(&self) -> &[u8] {
        &self.storage
    }
}
#[cfg(all(test, feature = "app_api"))]
include!("tests/lib_routed_reads/app_routed_read_http_admission.rs");

#[cfg(test)]
#[path = "tests/lib_routed_reads/sccp_http_admission.rs"]
mod sccp_http_admission_tests;
