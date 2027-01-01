//! Current-cut private-settlement originals under full-ledger read authority.
//! Complete World hashes authenticate absence but expose unrelated row identities and permit
//! low-entropy value dictionaries. Selected-dataspace grants cannot authorize this response.
//! TODO: replace this full snapshot with genuinely scoped keyed-State inclusion/absence proofs
//! before offering restricted bank one-call context reads.
use crate::history_producer::HistoryProducerOwner;
use crate::*;
use iroha_allocation::AllocationBudget;
use iroha_data_model::{
    nexus::{
        PRIVATE_SETTLEMENT_CONTEXT_REQUEST_MAX_BYTES_V1, PrivateSettlementContextRequestV1,
        PrivateSettlementPoolKeyV1,
    },
    sumeragi::finality::{
        NATIVE_FINALITY_MAX_BLOCK_BYTES, NATIVE_FINALITY_MAX_JOURNAL_BYTES, NativeFinalityLimits,
    },
    sumeragi_finality::MAX_WORLD_STATE_SNAPSHOT_BYTES_V1,
};
type SelectedPools = iroha_allocation::shared::Shared<
    PrivateSettlementContextRequestV1,
    iroha_allocation::AllocationReservation,
>;
const ROUTE: &str = "/v1/nexus/private-settlements/context/{height}";
fn unavailable() -> Error {
    Error::AppServiceUnavailable {
        code: "private_settlement_context_unavailable",
        message: "The exact current certified private-settlement context is unavailable.".into(),
    }
}
// Only the current cut is served and a committed height never returns. Unlike a
// height that this node has yet to apply, no repeat of this request can succeed:
// the caller has to select and authenticate a later cut itself.
fn superseded() -> Error {
    Error::AppConflict {
        code: "private_settlement_context_superseded",
        message: "A later certified cut has replaced the requested private-settlement context."
            .into(),
    }
}
fn height_selector(value: &str) -> Result<u64, Error> {
    value
        .parse::<u64>()
        .ok()
        .filter(|h| *h >= 2 && h.to_string() == value)
        .ok_or_else(|| {
            conversion_error("private context requires canonical non-genesis height".into())
        })
}
fn selector(body: &[u8], budget: &AllocationBudget) -> Result<SelectedPools, Error> {
    let capacity = crate::native_projection_response::capacity;
    if body.is_empty() || body.len() > PRIVATE_SETTLEMENT_CONTEXT_REQUEST_MAX_BYTES_V1 {
        return Err(capacity());
    }
    let _decode = budget
        .try_reserve_bytes(256 * 1024)
        .map_err(|_| capacity())?;
    let context = norito::core::DecodeBudgetContext::try_new_owned(
        norito::DecodeLimits::new(
            255,
            PRIVATE_SETTLEMENT_CONTEXT_REQUEST_MAX_BYTES_V1,
            255,
            256 * 1024,
            16,
        ),
        budget,
    )
    .map_err(|_| capacity())?;
    let selector: PrivateSettlementContextRequestV1 = context
        .with(|| norito::core::classify_decode_attempt(|| norito::decode_canonical(body)))
        .map_err(|error| {
            if error.kind() == norito::core::DecodeAttemptErrorKind::Invalid {
                conversion_error("private context requires exact canonical pool selector".into())
            } else {
                capacity()
            }
        })?;
    selector.validate().map_err(|_| {
        conversion_error("private context requires exact unique native pools".into())
    })?;
    let retained = selector
        .pools
        .capacity()
        .checked_mul(std::mem::size_of::<PrivateSettlementPoolKeyV1>())
        .and_then(|bytes| bytes.checked_add(SelectedPools::layout().size()))
        .ok_or_else(capacity)?;
    let charge = budget.try_reserve_bytes(retained).map_err(|_| capacity())?;
    // Hand off while the decoder's original allocation scope still covers the Vec.
    // The concrete shared owner frees its nested selectors and control before refund.
    SelectedPools::try_new(selector, charge).map_err(|_| capacity())
}

// The outer HTTP error boundary supplies the matching Retry-After header and
// detail. Only a refused physical grant or a busy publication reaches here.
fn context_busy() -> AxResponse {
    torii_proxy_error_response(
        StatusCode::TOO_MANY_REQUESTS,
        "query_capacity_exceeded",
        "Private context read capacity is temporarily unavailable.",
    )
}

// Never use the broad query_validation_failed envelope to infer contention.
// It also covers per-account quotas, gas, rate limits and codec refusals.
fn admitted<T>(grant: Result<T, Error>) -> Result<Option<T>, Error> {
    match grant {
        Err(Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::CapacityLimit,
        ))) => Ok(None),
        other => other.map(Some),
    }
}

// Only a refused physical reader or writer acquisition is contention. A cut
// replaced since its tip was read is superseded. A cut behind its tip, an
// invalid original or an exhausted decoder stays unavailable.
fn admitted_snapshot<T>(
    result: Result<T, iroha_core::state::WorldStateSnapshotError>,
) -> Result<Option<T>, Error> {
    use iroha_core::state::{StateViewError, WorldStateSnapshotError};
    match result {
        Ok(value) => Ok(Some(value)),
        Err(
            WorldStateSnapshotError::View(StateViewError::Busy(_))
            | WorldStateSnapshotError::Acquisition(mv::storage::AdmittedStorageError::Busy {
                ..
            }),
        ) => Ok(None),
        Err(WorldStateSnapshotError::CutChanged {
            requested_height,
            observed_height,
        }) if observed_height > requested_height => Err(superseded()),
        Err(_) => Err(unavailable()),
    }
}

// Capture the precise publication that refused the view and wait for it, within
// the request's own deadline. A check refused by a publication has read nothing
// and accepted no nonce. An expired deadline means one synchronous attempt.
async fn current_authorization<T>(
    app: &SharedAppState,
    deadline: tokio::time::Instant,
    check: impl FnMut() -> Result<T, Error>,
) -> Result<Option<T>, Error> {
    let (result, publication_busy) = crate::app_auth::authorize_after_publication_outcome(
        &app.auth_publication_waiters,
        deadline.saturating_duration_since(tokio::time::Instant::now()),
        check,
    )
    .await;
    if publication_busy {
        admitted(result)
    } else {
        result.map(Some)
    }
}

fn require_permission(
    app: &SharedAppState,
    owner: &HistoryProducerOwner,
    account: &AccountId,
    _selectors: &PrivateSettlementContextRequestV1,
) -> Result<(), Error> {
    // The selected typed values do not reduce the full hash-list disclosure. Reuse the
    // canonical all-ledger permission matcher at every current authorization check.
    owner.scope(|| {
        app.state
            .try_with_authorization_view(owner.allocation_context(), |view| {
                use iroha_core::state::{StorageReadOnly as _, WorldReadOnly as _};
                let world = view.world();
                let allowed = world.accounts().get(account).is_some()
                    && crate::stream_control::can_read_all(world, account)?;
                if !allowed {
                    return Err(Error::Query(
                        iroha_data_model::ValidationFail::NotPermitted(
                            "private context full World snapshot requires all-ledger read permission".into(),
                        ),
                    ));
                }
                Ok(())
            })
            .map_err(crate::app_auth::authorization_view_error)?
    })
}
pub async fn handler(
    State(app): State<SharedAppState>,
    axum::extract::Path(height): axum::extract::Path<String>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    body: Body,
) -> Result<AxResponse, Error> {
    let height = height_selector(&height)?;
    if method != Method::POST
        || uri.query().is_some()
        || uri.path() != ROUTE.replace("{height}", &height.to_string())
    {
        return Err(conversion_error(
            "private context requires exact signed request target".into(),
        ));
    }
    let missing_auth = || Error::AppUnauthorized {
        code: "private_settlement_context_authentication_required",
        message: "canonical signed account authentication is required".into(),
    };
    // An anonymous request never enters the memory queue.
    if !crate::app_auth::canonical_request_auth_headers_present(&headers)
        .map_err(crate::app_auth::canonical_authentication_error)?
    {
        return Err(missing_auth());
    }
    // One deadline bounds the memory queue and every wait for a publication.
    let deadline = tokio::time::Instant::now() + query_admission_remaining(&app);
    // Charge the body before it can wait. The signature is still unverified here, so the
    // per-address gate in front of authentication bounds how many reads one source queues.
    let body = match APP_ROUTED_READ_DEADLINE
        .scope(
            deadline,
            crate::ledger_state_rows::read_body(&app, &headers, body),
        )
        .await
    {
        Ok(body) => body,
        Err(response) => return Ok(response),
    };
    // Keep the physical authentication owner for the verified account and all
    // three fresh permission checks, and own the proof's memory before spending
    // the nonce. A queued finality read claims the whole pool as it drains. Two
    // separate attempts to take what is left would refuse this read instead of
    // giving it its turn. Never replace an inherited reservation.
    let Some((auth, memory)) = admitted(
        APP_ROUTED_READ_DEADLINE
            .scope(deadline, crate::ledger_state_rows::proof_read_owners(&app))
            .await,
    )?
    else {
        return Ok(context_busy());
    };
    let Some(verified) = current_authorization(&app, deadline, || {
        auth.scope(|| {
            crate::app_auth::verify_canonical_network_request(
                &app.state,
                app.state.network_id_ref(),
                &headers,
                crate::app_auth::CanonicalRequestParts {
                    method: &method,
                    uri: &uri,
                    body: &body,
                },
                None,
                auth.allocation_context(),
            )
        })
        .map_err(crate::app_auth::canonical_authentication_error)?
        .ok_or_else(missing_auth)
    })
    .await?
    else {
        return Ok(context_busy());
    };
    let principal = validate_api_token(app.as_ref(), &headers)?.authenticated_principal();
    let format = match negotiate_heavy_query_response_format(&headers) {
        Ok(value) => value,
        Err(response) => return Ok(response),
    };
    let rate_key = rate_limit_key(&headers, Some(remote.ip()), ROUTE, principal);
    rate_limit_requests_with_cost(&app, &rate_key, FINALITY_HEAVY_QUERY_RATE_COST).await?;
    // Other workers can be queued on this pool. Never wait for one with both owners held.
    let admission = acquire_query_admission(app.as_ref(), true).now_or_never();
    let Some(admission) = admission.map_or(Ok(None), admitted)? else {
        return Ok(context_busy());
    };
    let bytes = app.query_fanout_working_set_bytes;
    let capacity = crate::native_projection_response::capacity;
    let budget = AllocationBudget::new(bytes);
    let body_charge = budget
        .try_reserve_bytes(body.len())
        .map_err(|_| capacity())?;
    let selectors = selector(&body, &budget)?;
    let permission = || require_permission(&app, &auth, &verified.account, &selectors);
    if current_authorization(&app, deadline, permission)
        .await?
        .is_none()
    {
        return Ok(context_busy());
    }
    let state = app.state.clone();
    let maximum = app
        .torii_proxy_max_response_bytes
        .min(MAX_WORLD_STATE_SNAPSHOT_BYTES_V1);
    let original_selectors = selectors.clone();
    let response =
        routing::run_admitted_blocking(admission, "private context worker failed", move || {
            let _body = (body, body_charge);
            let unit = bytes / 8;
            let limits = NativeFinalityLimits {
                block_bytes: unit.min(NATIVE_FINALITY_MAX_BLOCK_BYTES),
                journal_bytes: (unit * 2).min(NATIVE_FINALITY_MAX_JOURNAL_BYTES),
                block_count: 8,
                allocated_bytes: unit * 4,
            };
            let decode_limits = limits.decode_limits().map_err(|_| capacity())?;
            let _source = budget
                .try_reserve_bytes(limits.journal_bytes + limits.allocated_bytes)
                .map_err(|_| capacity())?;
            let view = state.view();
            if u64::try_from(view.height()).is_ok_and(|tip| tip > height) {
                return Err(superseded());
            }
            let tip = norito::core::with_decode_limits_scope(decode_limits, || {
                crate::native_projection_response::current_global_tip(
                    &view,
                    height,
                    limits,
                    unavailable,
                )
            })?;
            drop(view);
            let snapshot = state.with_native_private_settlement_context_v1(
                &tip,
                &original_selectors,
                &budget,
                |proof| {
                    crate::native_projection_response::encode(&proof, format, maximum, &budget)
                        .map_err(|_| "private context output unavailable".to_owned())
                },
            );
            let Some(mut body) = admitted_snapshot(snapshot)? else {
                return Ok(None);
            };
            let unread = memory.unread();
            body.memory = Some(memory);
            let mut response = AxResponse::new(Body::from(Bytes::from_owner(body)));
            response.extensions_mut().insert(unread);
            response.headers_mut().insert(
                axum::http::header::CONTENT_TYPE,
                HeaderValue::from_static(match format {
                    ResponseFormat::Norito => "application/x-norito",
                    ResponseFormat::Json => "application/json",
                }),
            );
            Ok(Some(response))
        })
        .await?;
    let Some(response) = response else {
        // The worker has released its permits. Only the client can decide
        // whether its existing deadline and signed-read budget allow a retry.
        return Ok(context_busy());
    };
    if current_authorization(&app, deadline, permission)
        .await?
        .is_none()
    {
        return Ok(context_busy());
    }
    let mut response = proof_response_with_exact_egress(
        app.as_ref(),
        &headers,
        Some(remote.ip()),
        ROUTE,
        response,
        true,
    )
    .await?;
    if current_authorization(&app, deadline, permission)
        .await?
        .is_none()
    {
        return Ok(context_busy());
    }
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_context_snapshot_only_classifies_physical_contention_as_busy() {
        use iroha_core::state::{StateViewError, WorldStateSnapshotError as Snapshot};
        use mv::storage::{AdmittedStorageError as Storage, StorageRole};
        let release = iroha_allocation::release::ReleaseNotification::new_charged(());
        assert_eq!(admitted_snapshot(Ok(7)).unwrap(), Some(7));
        for error in [
            Snapshot::View(StateViewError::Busy(release.observe())),
            Snapshot::Acquisition(Storage::Busy {
                role: StorageRole::Current,
                release: release.observe(),
            }),
        ] {
            assert!(admitted_snapshot::<()>(Err(error)).unwrap().is_none());
        }
        for error in [
            Snapshot::View(StateViewError::Changed),
            Snapshot::Acquisition(Storage::Changed),
            Snapshot::Acquisition(Storage::Poisoned {
                role: StorageRole::Current,
            }),
            Snapshot::CutChanged {
                requested_height: 8,
                observed_height: 7,
            },
            Snapshot::Invalid("invalid private context".to_owned()),
        ] {
            assert!(matches!(
                admitted_snapshot::<()>(Err(error)),
                Err(Error::AppServiceUnavailable {
                    code: "private_settlement_context_unavailable",
                    ..
                })
            ));
        }
        assert!(matches!(
            admitted_snapshot::<()>(Err(Snapshot::CutChanged {
                requested_height: 7,
                observed_height: 8,
            })),
            Err(Error::AppConflict {
                code: "private_settlement_context_superseded",
                ..
            })
        ));
    }

    #[test]
    fn private_context_exact_height_and_route_are_canonical() {
        assert_eq!(height_selector("2").unwrap(), 2);
        for bad in ["0", "1", "02", "+2", "2 ", "18446744073709551616"] {
            assert!(height_selector(bad).is_err());
        }
        assert_eq!(
            ROUTE,
            iroha_torii_shared::route_catalog::private_settlement::CONTEXT.path()
        );
    }
    #[test]
    fn private_context_selector_refuses_malformed_and_unfunded_input() {
        let key = PrivateSettlementPoolKeyV1 {
            route: iroha_data_model::nexus::PrivateSettlementRouteV1 {
                dataspace_id: iroha_model_base::topology::DataSpaceId::new(7),
                lane_id: iroha_model_base::topology::LaneId::new(3),
                lane_incarnation: Hash::new(b"scope"),
            },
            pool_id: iroha_data_model::privacy::PrivacyPoolIdV1::new([9; 32]),
        };
        let selectors = PrivateSettlementContextRequestV1 { pools: vec![key] };
        let body = norito::encode_canonical(&selectors).unwrap();
        let budget = AllocationBudget::new(512 * 1024);
        let retained = selector(&body, &budget).unwrap();
        assert_eq!(*retained, selectors);
        let bytes = retained.pools.capacity() * std::mem::size_of::<PrivateSettlementPoolKeyV1>()
            + SelectedPools::layout().size();
        assert_eq!(budget.reserved_bytes(), bytes);
        let same = retained.clone();
        assert!(SelectedPools::ptr_eq(&retained, &same));
        drop(retained);
        assert_eq!(budget.reserved_bytes(), bytes);
        drop(same);
        assert_eq!(budget.reserved_bytes(), 0);
        assert!(selector(&body, &AllocationBudget::new(0)).is_err());
        let mut trailing = body;
        trailing.push(0);
        assert!(selector(&trailing, &budget).is_err());
    }
    #[test]
    fn private_context_full_world_permission_is_exact_and_revocation_applies_before_egress() {
        use iroha_core::state::World;
        use iroha_data_model::{Account, Registrable};
        let owner = iroha_test_samples::ALICE_ID.clone();
        let world = World::with([], [Account::new(owner.clone()).build(&owner)], []);
        let app = crate::tests_runtime_handlers::mk_app_state_for_tests_with_world(world);
        let auth = HistoryProducerOwner::authentication_read(&app).unwrap();
        let ds = iroha_model_base::topology::DataSpaceId::new(7);
        let key = PrivateSettlementPoolKeyV1 {
            route: iroha_data_model::nexus::PrivateSettlementRouteV1 {
                dataspace_id: ds,
                lane_id: iroha_model_base::topology::LaneId::new(3),
                lane_incarnation: Hash::new(b"scope"),
            },
            pool_id: iroha_data_model::privacy::PrivacyPoolIdV1::new([9; 32]),
        };
        let change = |permission: iroha_data_model::permission::Permission, grant| {
            let mut block = app.state.block(iroha_data_model::block::BlockHeader::new(
                std::num::NonZeroU64::new(1).unwrap(),
                None,
                None,
                0,
                0,
            ));
            let mut tx = block.transaction();
            if grant {
                tx.world_mut_for_testing()
                    .add_account_permission(&owner, permission);
            } else {
                assert!(
                    tx.world_mut_for_testing()
                        .remove_account_permission(&owner, &permission)
                );
            }
            tx.apply();
            block.commit_world_overlay_for_testing().unwrap();
        };
        assert!(
            require_permission(
                &app,
                &auth,
                &owner,
                &PrivateSettlementContextRequestV1 { pools: vec![key] }
            )
            .is_err()
        );
        change(
            CanReadRestrictedDataspace {
                dataspace: iroha_model_base::topology::DataSpaceId::new(8),
            }
            .into(),
            true,
        );
        assert!(
            require_permission(
                &app,
                &auth,
                &owner,
                &PrivateSettlementContextRequestV1 { pools: vec![key] }
            )
            .is_err(),
            "foreign dataspace grant grants no selected-context read"
        );
        change(CanReadRestrictedDataspace { dataspace: ds }.into(), true);
        assert!(
            require_permission(
                &app,
                &auth,
                &owner,
                &PrivateSettlementContextRequestV1 { pools: vec![key] }
            )
            .is_err(),
            "even all selected dataspace grants cannot disclose unrelated complete World hashes"
        );
        change(CanReadAllLedgerData.into(), true);
        require_permission(
            &app,
            &auth,
            &owner,
            &PrivateSettlementContextRequestV1 { pools: vec![key] },
        )
        .unwrap();
        change(CanReadAllLedgerData.into(), false);
        assert!(
            require_permission(
                &app,
                &auth,
                &owner,
                &PrivateSettlementContextRequestV1 { pools: vec![key] }
            )
            .is_err(),
            "a retained request cannot hide current revocation"
        );
    }
    async fn assert_context_busy(response: AxResponse) {
        let (parts, body) = response.into_parts();
        assert_eq!(parts.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            parts.headers["x-iroha-reject-code"],
            "query_capacity_exceeded"
        );
        let bytes = axum::body::to_bytes(body, 8192).await.unwrap();
        let envelope = norito::decode_from_bytes::<ErrorEnvelope>(&bytes).unwrap();
        assert_eq!(envelope.code(), "query_capacity_exceeded");
        let response = canonical_error_response(parts, envelope, ResponseFormat::Norito, false);
        assert_eq!(
            response.headers()["x-iroha-reject-code"],
            "query_capacity_exceeded"
        );
        assert_eq!(response.headers()[axum::http::header::RETRY_AFTER], "1");
        let bytes = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let envelope = norito::decode_from_bytes::<ErrorEnvelope>(&bytes).unwrap();
        assert_eq!(envelope.code(), "query_capacity_exceeded");
        assert_eq!(envelope.details.unwrap().retry_after_seconds, Some(1));
    }

    #[tokio::test]
    async fn private_context_capacity_excludes_quota_gas_and_nonpublication_refusals() {
        use iroha_data_model::{ValidationFail, query::error::QueryExecutionFail};
        let app = crate::tests_runtime_handlers::mk_app_state_for_tests();
        for refusal in [
            QueryExecutionFail::GasBudgetExceeded,
            QueryExecutionFail::AuthorityQuotaExceeded,
        ] {
            assert!(
                admitted::<()>(Err(Error::Query(ValidationFail::QueryFailed(refusal)))).is_err()
            );
        }
        // An exhausted decoder and a busy authorization view can both produce
        // CapacityLimit. Only the latter carries a publication release notice.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
        let refused = current_authorization::<()>(&app, deadline, || {
            Err(crate::app_auth::canonical_request_capacity_error())
        })
        .now_or_never()
        .expect("an exhausted decoder waits for no publication");
        assert!(matches!(
            refused,
            Err(Error::Query(ValidationFail::QueryFailed(
                QueryExecutionFail::CapacityLimit
            )))
        ));
    }

    #[tokio::test]
    async fn private_context_pool_and_worker_pressure_refund_credit_and_preserve_replay() {
        use iroha_core::sumeragi::test_chain::native_private_context_route_fixture;
        let (chain, key, signer) = native_private_context_route_fixture();
        let account = AccountId::new(signer.public_key().clone());
        let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
        let unique = Arc::get_mut(&mut app).unwrap();
        unique.state = chain.state().clone();
        unique.kura = chain.kura().clone();
        unique.chain_id = Arc::new(chain.state().chain_id_ref().clone());
        unique.query_inflight = Arc::new(tokio::sync::Semaphore::new(1));
        unique.query_heavy_inflight = Arc::new(tokio::sync::Semaphore::new(1));
        unique.query_queue_timeout = std::time::Duration::ZERO;
        let uri: Uri = "/v1/nexus/private-settlements/context/2".parse().unwrap();
        let body = Bytes::from(
            norito::encode_canonical(&PrivateSettlementContextRequestV1 { pools: vec![key] })
                .unwrap(),
        );
        let signed = || {
            crate::tests_runtime_handlers::signed_network_app_headers(
                app.state.network_id_ref(),
                &account,
                &signer,
                &Method::POST,
                &uri,
                &body,
            )
        };
        let call = |headers| {
            handler(
                State(app.clone()),
                axum::extract::Path("2".to_owned()),
                headers,
                Method::POST,
                uri.clone(),
                axum::extract::ConnectInfo("127.0.0.1:19080".parse().unwrap()),
                body.clone().into(),
            )
        };
        let pool = &app.query_fanout_inflight;
        let available = u32::try_from(pool.available_permits()).unwrap();
        let one = pool
            .permits_for_parts([u64::try_from(app.query_fanout_working_set_bytes).unwrap()])
            .unwrap()
            .get();
        let hold = |weight| {
            pool.semaphore
                .clone()
                .try_acquire_many_owned(weight)
                .unwrap()
        };
        let check_free = || {
            assert_eq!(
                pool.available_permits(),
                usize::try_from(available).unwrap()
            );
            assert_eq!(app.query_inflight.available_permits(), 1);
            assert_eq!(app.query_heavy_inflight.available_permits(), 1);
        };
        // A memory refusal precedes authentication and spends no nonce, also
        // when the pool could still fund one of the two owners.
        let first = signed();
        for held in [available, available - one] {
            let held = hold(held);
            assert_context_busy(call(first.clone()).await.unwrap()).await;
            drop(held);
            check_free();
        }
        // Each refusal after authentication spends the original nonce.
        for (headers, worker) in [
            (first, &app.query_inflight),
            (signed(), &app.query_heavy_inflight),
        ] {
            let held = worker.clone().try_acquire_owned().unwrap();
            assert_context_busy(call(headers.clone()).await.unwrap()).await;
            drop(held);
            check_free();
            let replay = call(headers).await.unwrap_err();
            assert!(matches!(
                replay,
                Error::AppUnauthorized {
                    code: "canonical_authentication_invalid",
                    ..
                }
            ));
            check_free();
        }

        // A concurrent State block owns the World writer without publishing a
        // new cut. Authentication remains valid, but capture must fail closed.
        let headers = signed();
        let writer = app
            .state
            .try_block(iroha_data_model::block::BlockHeader::new(
                std::num::NonZeroU64::new(3).unwrap(),
                None,
                None,
                2_001,
                0,
            ))
            .unwrap();
        let refused = call(headers.clone()).await;
        drop(writer);
        check_free();
        assert_context_busy(refused.unwrap()).await;
        check_free();
        assert!(matches!(
            call(headers).await,
            Err(Error::AppUnauthorized {
                code: "canonical_authentication_invalid",
                ..
            })
        ));
        let original = call(signed()).await.unwrap();
        assert_eq!(original.status(), StatusCode::OK);
        drop(original);
        check_free();
    }

    struct ContextRoute {
        chain: iroha_core::sumeragi::test_chain::CertifiedTestChain,
        app: SharedAppState,
        account: AccountId,
        signer: iroha_crypto::KeyPair,
        body: Bytes,
    }

    impl ContextRoute {
        /// The actual certified H2 fixture behind this node's ordinary query limits.
        fn new() -> Self {
            let (chain, key, signer) =
                iroha_core::sumeragi::test_chain::native_private_context_route_fixture();
            let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
            let unique = Arc::get_mut(&mut app).unwrap();
            unique.state = chain.state().clone();
            unique.kura = chain.kura().clone();
            unique.chain_id = Arc::new(chain.state().chain_id_ref().clone());
            unique.query_queue_timeout = std::time::Duration::from_secs(60);
            Self {
                account: AccountId::new(signer.public_key().clone()),
                body: norito::encode_canonical(&PrivateSettlementContextRequestV1 {
                    pools: vec![key],
                })
                .unwrap()
                .into(),
                chain,
                app,
                signer,
            }
        }

        /// One freshly signed read of the context at `height`.
        fn read(&self, height: u64) -> impl Future<Output = Result<AxResponse, Error>> + use<> {
            let uri: Uri = ROUTE
                .replace("{height}", &height.to_string())
                .parse()
                .unwrap();
            let headers = crate::tests_runtime_handlers::signed_network_app_headers(
                self.app.state.network_id_ref(),
                &self.account,
                &self.signer,
                &Method::POST,
                &uri,
                &self.body,
            );
            handler(
                State(self.app.clone()),
                axum::extract::Path(height.to_string()),
                headers,
                Method::POST,
                uri,
                axum::extract::ConnectInfo("127.0.0.1:19080".parse().unwrap()),
                self.body.clone().into(),
            )
        }
    }

    /// A queued finality read owns every byte of the pool that becomes free,
    /// before it has its grant. A context read that arrives then gets the next
    /// turn. It used to be refused at once.
    #[tokio::test]
    async fn private_context_takes_its_turn_behind_a_queued_finality_read() {
        let route = ContextRoute::new();
        let app = &route.app;
        let pool = &app.query_fanout_inflight;
        let available = pool.available_permits();
        let waiters = app.app_routed_read_waiters.available_permits();
        let workers = app.query_inflight.available_permits();
        // One unrelated byte keeps the finality read, which needs the whole pool, waiting.
        let unrelated = pool.try_acquire_parts([1]).unwrap();
        let mut finality = Box::pin(acquire_finite_finality_memory(
            app,
            try_acquire_query_admission(app, true).unwrap(),
            tokio::time::Instant::now() + std::time::Duration::from_secs(60),
        ));
        assert!(futures::poll!(finality.as_mut()).is_pending());
        let mut context = Box::pin(route.read(2));
        assert!(
            futures::poll!(context.as_mut()).is_pending(),
            "a queued finality read does not refuse a context read"
        );
        assert_eq!(app.app_routed_read_waiters.available_permits(), waiters - 2);
        assert_eq!(app.query_inflight.available_permits(), workers);
        drop(unrelated);
        let finality = finality.await.unwrap();
        assert_eq!(pool.available_permits(), 0);
        assert!(futures::poll!(context.as_mut()).is_pending());
        drop(finality);
        let response = context.await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        drop(response);
        assert_eq!(pool.available_permits(), available);
        assert_eq!(app.app_routed_read_waiters.available_permits(), waiters);
        assert_eq!(app.query_inflight.available_permits(), workers);
    }

    #[tokio::test]
    async fn an_abandoned_or_anonymous_context_read_leaves_the_queue_unchanged() {
        let route = ContextRoute::new();
        let app = &route.app;
        let pool = &app.query_fanout_inflight;
        let available = pool.available_permits();
        let waiters = app.app_routed_read_waiters.available_permits();
        let bodies = &app.app_routed_read_body_inflight;
        let body_bytes = bodies.available_bytes();
        let held = pool.try_acquire_parts([pool.capacity_bytes()]).unwrap();
        let mut abandoned = Box::pin(route.read(2));
        assert!(futures::poll!(abandoned.as_mut()).is_pending());
        assert_eq!(app.app_routed_read_waiters.available_permits(), waiters - 1);
        assert!(
            bodies.available_bytes() < body_bytes,
            "a queued body is charged"
        );
        drop(abandoned);
        assert_eq!(app.app_routed_read_waiters.available_permits(), waiters);
        assert_eq!(bodies.available_bytes(), body_bytes);
        let mut large = HeaderMap::new();
        large.insert(HEADER_WITNESS, HeaderValue::from_static("unverified"));
        let refused = handler(
            State(app.clone()),
            axum::extract::Path("2".to_owned()),
            large,
            Method::POST,
            Uri::from_static("/v1/nexus/private-settlements/context/2"),
            axum::extract::ConnectInfo("127.0.0.1:19080".parse().unwrap()),
            Body::from(vec![0; PRIVATE_SETTLEMENT_CONTEXT_REQUEST_MAX_BYTES_V1 + 1]),
        )
        .now_or_never()
        .expect("an oversized body never queues")
        .unwrap();
        assert_eq!(refused.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(bodies.available_bytes(), body_bytes);
        let anonymous = handler(
            State(app.clone()),
            axum::extract::Path("2".to_owned()),
            HeaderMap::new(),
            Method::POST,
            Uri::from_static("/v1/nexus/private-settlements/context/2"),
            axum::extract::ConnectInfo("127.0.0.1:19080".parse().unwrap()),
            route.body.clone().into(),
        )
        .now_or_never()
        .expect("an anonymous read never queues");
        assert!(matches!(
            anonymous,
            Err(Error::AppUnauthorized {
                code: "private_settlement_context_authentication_required",
                ..
            })
        ));
        drop(held);
        assert_eq!(pool.available_permits(), available);
    }

    /// Every block commit publishes State. A read that meets one waits for it
    /// under its own deadline instead of making the client sleep a full second.
    #[tokio::test]
    async fn private_context_waits_for_a_publication_within_its_deadline() {
        use std::sync::mpsc;
        let route = ContextRoute::new();
        let (held_tx, held_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel::<()>(1);
        let state = route.app.state.clone();
        let holder = std::thread::spawn(move || {
            state.with_held_header_for_reader_test(|_| {
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
            })
        });
        held_rx.recv_timeout(crate::test_utils::HANG_LIMIT).unwrap();
        let mut context = Box::pin(route.read(2));
        assert!(futures::poll!(context.as_mut()).is_pending());
        drop(release_tx);
        holder.join().unwrap();
        assert_eq!(context.await.unwrap().status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn private_context_separates_a_superseded_cut_from_one_not_yet_applied() {
        let mut route = ContextRoute::new();
        assert!(matches!(
            route.read(3).await,
            Err(Error::AppServiceUnavailable {
                code: "private_settlement_context_unavailable",
                ..
            })
        ));
        route.chain.commit(Vec::new());
        assert_eq!(route.chain.height(), 3);
        assert_eq!(route.read(3).await.unwrap().status(), StatusCode::OK);
        let superseded = route.read(2).await.unwrap_err();
        assert!(matches!(
            &superseded,
            Error::AppConflict {
                code: "private_settlement_context_superseded",
                ..
            }
        ));
        let (parts, body) = superseded.into_response().into_parts();
        assert_eq!(parts.status, StatusCode::CONFLICT);
        let bytes = axum::body::to_bytes(body, 8192).await.unwrap();
        let envelope = norito::decode_from_bytes::<ErrorEnvelope>(&bytes).unwrap();
        let response = canonical_error_response(parts, envelope, ResponseFormat::Norito, false);
        assert_eq!(
            response.headers()["x-iroha-reject-code"],
            "private_settlement_context_superseded"
        );
        assert!(
            !response
                .headers()
                .contains_key(axum::http::header::RETRY_AFTER),
            "no repeat of the same read can succeed"
        );
    }

    #[tokio::test]
    async fn private_context_authentication_refuses_invalid_and_replay_but_preserves_capacity() {
        use iroha_core::sumeragi::test_chain::native_private_context_route_fixture;
        use iroha_executor_data_model::permission::query::CanReadAllLedgerData;
        use std::sync::mpsc;
        let (chain, key, signer) = native_private_context_route_fixture();
        let account = AccountId::new(signer.public_key().clone());
        let mut app = crate::tests_runtime_handlers::mk_app_state_for_tests();
        let unique = Arc::get_mut(&mut app).unwrap();
        unique.state = chain.state().clone();
        unique.kura = chain.kura().clone();
        unique.chain_id = Arc::new(chain.state().chain_id_ref().clone());
        // Observe one synchronous attempt against the held publication below.
        unique.query_queue_timeout = std::time::Duration::ZERO;
        assert!(app.state.authenticated_root_scope().is_some());
        // Keep the actual signed-genesis/native-execution root owner. The standard test
        // overlay removes only this reader's grant so valid authentication reaches the
        // current permission refusal; this is not a distributed revocation fixture.
        let mut block = app.state.block(iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::new(3).unwrap(),
            None,
            None,
            2_001,
            0,
        ));
        let mut tx = block.transaction();
        assert!(
            tx.world_mut_for_testing()
                .remove_account_permission(&account, &CanReadAllLedgerData.into())
        );
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
        let uri: Uri = "/v1/nexus/private-settlements/context/2".parse().unwrap();
        let body = Bytes::from(
            norito::encode_canonical(&PrivateSettlementContextRequestV1 { pools: vec![key] })
                .unwrap(),
        );
        let headers = crate::tests_runtime_handlers::signed_network_app_headers(
            app.state.network_id_ref(),
            &account,
            &signer,
            &Method::POST,
            &uri,
            &body,
        );
        let call = |headers, body: Bytes| {
            handler(
                State(app.clone()),
                axum::extract::Path("2".to_owned()),
                headers,
                Method::POST,
                uri.clone(),
                axum::extract::ConnectInfo("127.0.0.1:19080".parse().unwrap()),
                body.into(),
            )
        };
        assert_eq!(
            call(HeaderMap::new(), body.clone())
                .await
                .unwrap_err()
                .status_code(),
            StatusCode::UNAUTHORIZED
        );
        let invalid = call(headers.clone(), Bytes::from_static(b"changed signed body"))
            .await
            .unwrap_err();
        assert!(
            matches!(&invalid, Error::AppUnauthorized { code, .. } if *code == "canonical_authentication_invalid")
        );
        assert_eq!(invalid.status_code(), StatusCode::UNAUTHORIZED);
        let (held_tx, held_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel::<()>(1);
        let state = app.state.clone();
        let holder = std::thread::spawn(move || {
            state.with_held_header_for_reader_test(|_| {
                held_tx.send(()).unwrap();
                let _ = release_rx.recv();
            })
        });
        held_rx.recv_timeout(crate::test_utils::HANG_LIMIT).unwrap();
        let busy = call(headers.clone(), body.clone()).await.unwrap();
        drop(release_tx);
        holder.join().unwrap();
        assert_context_busy(busy).await;
        let forbidden = call(headers.clone(), body.clone()).await.unwrap_err();
        assert!(
            matches!(&forbidden, Error::Query(iroha_data_model::ValidationFail::NotPermitted(message))
            if message == "private context full World snapshot requires all-ledger read permission"),
            "the exact nonce must authenticate after invalid-body and source-capacity refusals: {forbidden:?}"
        );
        assert_eq!(forbidden.status_code(), StatusCode::FORBIDDEN);
        let replay = call(headers, body).await.unwrap_err();
        assert!(matches!(&replay, Error::AppUnauthorized { code, message }
            if *code == "canonical_authentication_invalid" && message == "request nonce already used"));
        assert_eq!(replay.status_code(), StatusCode::UNAUTHORIZED);
    }
    #[test]
    fn private_context_restricted_grant_cannot_disclose_foreign_balance_dictionary() {
        use iroha_core::state::{StorageReadOnly as _, World, WorldReadOnly as _};
        use iroha_data_model::{
            Registrable,
            account::Account,
            asset::{
                Asset, AssetBalancePolicy, AssetBalanceScope, AssetDefinition, AssetDefinitionId,
                AssetId, AssetValue,
            },
            domain::Domain,
            sumeragi_finality::{
                WorldStateElementKindV1, WorldStateSnapshotEntryV1, world_state_value_hash_v1,
            },
        };
        use iroha_model_base::{domain::DomainId, topology::DataSpaceId};
        use iroha_primitives::numeric::Quantity;
        let owner = iroha_test_samples::ALICE_ID.clone();
        let bank_a = DataSpaceId::new(7);
        let bank_b = DataSpaceId::new(8);
        let domain = DomainId::parse_fully_qualified("balances.private-context").unwrap();
        let asset =
            AssetDefinitionId::derive_from_components(domain.clone(), "cash".parse().unwrap());
        let mut definition = AssetDefinition::numeric(
            asset.clone(),
            "Restricted test cash",
            AssetBalancePolicy::DataspaceRestricted,
            Some(domain.clone()),
        )
        .build(&owner);
        definition.total_quantity = 114_u32.into();
        let a = AssetId::with_scope(
            asset.clone(),
            owner.clone(),
            AssetBalanceScope::Dataspace(bank_a),
        );
        let b = AssetId::with_scope(asset, owner.clone(), AssetBalanceScope::Dataspace(bank_b));
        let world = World::with_assets(
            [Domain::new(domain).build(&owner)],
            [Account::new(owner.clone()).build(&owner)],
            [definition],
            [Asset::new(a, 41_u32), Asset::new(b.clone(), 73_u32)],
            [],
        );
        let app = crate::tests_runtime_handlers::mk_app_state_for_tests_with_world(world);
        let mut block = app.state.block(iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::new(1).unwrap(),
            None,
            None,
            0,
            0,
        ));
        let mut tx = block.transaction();
        tx.world_mut_for_testing().add_account_permission(
            &owner,
            CanReadRestrictedDataspace { dataspace: bank_a }.into(),
        );
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
        let view = app.state.view();
        assert!(crate::stream_control::can_read_dataspace(view.world(), &owner, bank_a).unwrap());
        assert!(!crate::stream_control::can_read_dataspace(view.world(), &owner, bank_b).unwrap());
        assert!(!crate::stream_control::can_read_all(view.world(), &owner).unwrap());
        // These are the exact registry key/value encodings disclosed by the full-World
        // publisher, not an encrypted value or a membership proof invented by this test.
        let leaked = WorldStateSnapshotEntryV1 {
            field_id: "world.assets".into(),
            kind: WorldStateElementKindV1::Table,
            key_hash: Some(world_state_value_hash_v1(&b).unwrap()),
            value_hash: world_state_value_hash_v1(view.world().assets().get(&b).unwrap()).unwrap(),
        };
        drop(view);
        let recovered = (0_u32..=100)
            .filter(|candidate| {
                world_state_value_hash_v1(&AssetValue::new(Quantity::from(*candidate))).unwrap()
                    == leaked.value_hash
            })
            .collect::<Vec<_>>();
        assert_eq!(
            recovered,
            vec![73],
            "unsalted complete-World value hashes reveal the exact foreign low-entropy quantity"
        );
        let selectors = PrivateSettlementContextRequestV1 {
            pools: vec![PrivateSettlementPoolKeyV1 {
                route: iroha_data_model::nexus::PrivateSettlementRouteV1 {
                    dataspace_id: bank_a,
                    lane_id: iroha_model_base::topology::LaneId::new(3),
                    lane_incarnation: Hash::new(b"authorized bank A"),
                },
                pool_id: iroha_data_model::privacy::PrivacyPoolIdV1::new([9; 32]),
            }],
        };
        let auth = HistoryProducerOwner::authentication_read(&app).unwrap();
        assert!(
            require_permission(&app, &auth, &owner, &selectors).is_err(),
            "Bank A read permission must not authorize a full World hash list that reveals Bank B balances"
        );
    }
}

#[cfg(test)]
#[path = "private_settlement_context_worker_tests.rs"]
mod worker_tests;
