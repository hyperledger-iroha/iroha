//! Exact table/key lookups at the present certified Global State root and a few before it.
use crate::history_producer::HistoryProducerOwner;
use crate::native_projection_response::{capacity, view_after_busy};
use crate::*;
use iroha_allocation::AllocationBudget;
use iroha_core::{
    runtime::{state_row_permission, state_scope_permission},
    smartcontracts::isi::kaigi::{KaigiReader, KaigiRow},
    state::{KeyedExecution, StorageReadOnly as _, WorldReadOnly as _, WorldView},
};
use iroha_data_model::{
    account::AccountId,
    permission::Permissions,
    sumeragi::finality::{
        NATIVE_FINALITY_MAX_BLOCK_BYTES, NATIVE_FINALITY_MAX_JOURNAL_BYTES, NativeFinalityLimits,
    },
    sumeragi_finality::{
        MAX_STATE_PROOF_KEY_BYTES_V1, MAX_STATE_PROOF_ROWS_V1, MAX_STATE_ROWS_FRAME_BYTES_V1,
    },
};
use iroha_executor_data_model::permission::query::{CanReadStateRow, CanReadStateScope};
use norito::codec::Encode as _;

pub(super) const MAX_REQUEST_BYTES: usize = 64 * 1024;
const ROUTE: &str = iroha_torii_shared::route_catalog::core::LEDGER_STATE_ROWS_POST.path();

fn unavailable() -> Error {
    Error::AppServiceUnavailable {
        code: "state_rows_unavailable",
        message: "The selected certified State rows are unavailable.".into(),
    }
}

/// The same retryable refusal for a height that this node does not keep.
fn height_unavailable(kept: Option<(u64, u64)>) -> Error {
    let Some((first, last)) = kept else {
        return unavailable();
    };
    Error::AppServiceUnavailable {
        code: "state_rows_unavailable",
        message: format!("This node proves State rows at the heights {first} to {last} now."),
    }
}

fn height_selector(value: &str) -> Result<u64, Error> {
    value
        .parse::<u64>()
        .ok()
        .filter(|h| *h >= 2 && h.to_string() == value)
        .ok_or_else(|| {
            conversion_error("State row proof requires canonical non-genesis height".into())
        })
}

#[derive(norito::derive::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct Selection {
    rows: Vec<CanReadStateRow>,
}
fn selectors(body: &[u8]) -> Result<Vec<CanReadStateRow>, Error> {
    let invalid =
        || conversion_error("expected exact State rows in ascending (table, key) order".into());
    let limits = norito::DecodeLimits::new(
        MAX_STATE_PROOF_ROWS_V1,
        MAX_STATE_PROOF_KEY_BYTES_V1 * 2,
        MAX_STATE_PROOF_ROWS_V1 * 3 + 1,
        4 * MAX_REQUEST_BYTES,
        4,
    );
    norito::json::preflight_slice(
        body,
        norito::json::JsonPreflightLimits::from_decode_limits(MAX_REQUEST_BYTES, limits),
    )
    .map_err(|e| {
        if e.resource_kind().is_some() {
            crate::native_projection_response::capacity()
        } else {
            invalid()
        }
    })?;
    let selection: Selection =
        norito::core::with_decode_limits_scope(limits, || norito::json::from_slice(body))
            .map_err(|_| invalid())?;
    if selection.rows.is_empty()
        || selection.rows.len() > MAX_STATE_PROOF_ROWS_V1
        || !selection.rows.iter().all(CanReadStateRow::is_valid)
        || selection
            .rows
            .windows(2)
            .any(|pair| (&pair[0].table, &pair[0].key_hex) >= (&pair[1].table, &pair[1].key_hex))
    {
        return Err(invalid());
    }
    Ok(selection.rows)
}

fn forbidden() -> Error {
    Error::Query(iroha_data_model::ValidationFail::NotPermitted(
        "Current read authority for every selected State row is required".into(),
    ))
}

/// Check the reader's current authority, waiting until `deadline` for a publication or
/// another reader that refuses the authorization view.
async fn with_reader<T>(
    app: &SharedAppState,
    owner: &crate::history_producer::HistoryProducerOwner,
    account: &AccountId,
    deadline: tokio::time::Instant,
    mut check: impl FnMut(&WorldView<'_>, bool) -> Result<T, Error>,
) -> Result<T, Error> {
    crate::app_auth::authorize_after_publication_outcome(
        &app.auth_publication_waiters,
        deadline.saturating_duration_since(tokio::time::Instant::now()),
        || {
            owner.scope(|| {
                app.state
                    .try_with_authorization_view(owner.allocation_context(), |view| {
                        let world = view.world();
                        if world.accounts().get(account).is_none() {
                            return Err(forbidden());
                        }
                        check(world, crate::stream_control::can_read_all(world, account)?)
                    })
                    .map_err(crate::app_auth::authorization_view_error)?
            })
        },
    )
    .await
    .0
}

/// Why one selected row is open to the reader.
enum RowAuthority {
    /// A direct grant for this row or for its scope.
    Grant(Permission),
    /// The reader takes part in the Kaigi call that owns this row.
    Kaigi(KaigiRow),
}

enum ReadAuthority {
    Ledger,
    Rows {
        rows: Vec<RowAuthority>,
        /// The reader as a member of calls, if a Kaigi row was requested.
        participant: Option<KaigiReader>,
    },
}

impl ReadAuthority {
    fn select(
        world: &WorldView<'_>,
        reader: &AccountId,
        global: bool,
        keys: &[(String, Vec<u8>)],
        exact: &[Permission],
    ) -> Result<Self, Error> {
        if global {
            return Ok(Self::Ledger);
        }
        if keys.len() != exact.len() {
            return Err(forbidden());
        }
        let exact_active = state_row_permission::active(world.runtime_selection());
        // The ID history of the reader, followed at most once and only for a Kaigi row.
        let mut participant = None;
        let rows = keys
            .iter()
            .zip(exact)
            .map(|((table, key), permission)| {
                if exact_active && world.account_contains_inherent_permission(reader, permission) {
                    return Ok(RowAuthority::Grant(permission.clone()));
                }
                if let Some(grant) = state_scope_permission::read_grant(world, reader, table, key) {
                    return Ok(RowAuthority::Grant(grant.clone()));
                }
                let row = KaigiRow::parse(table, key).ok_or_else(forbidden)?;
                participant
                    .get_or_insert_with(|| KaigiReader::new(world, reader))
                    .as_ref()
                    .filter(|participant| participant.may_read(world, &row))
                    .ok_or_else(forbidden)?;
                Ok(RowAuthority::Kaigi(row))
            })
            .collect::<Result<_, Error>>()?;
        Ok(Self::Rows {
            rows,
            participant: participant.flatten(),
        })
    }

    /// Whether the reader also had this authority at an earlier `execution`.
    ///
    /// The present State decides who reads, here as everywhere. This keeps a value that was
    /// replaced before the reader got access from being served to that reader afterwards.
    fn held_at(
        &self,
        execution: &KeyedExecution,
        reader: &AccountId,
        budget: &AllocationBudget,
    ) -> Result<bool, Error> {
        let Self::Rows { rows, participant } = self else {
            return Ok(true);
        };
        let in_call = rows.iter().all(|authority| match authority {
            RowAuthority::Grant(_) => true,
            RowAuthority::Kaigi(row) => participant
                .as_ref()
                .is_some_and(|participant| participant.could_read(execution, row)),
        });
        let mut grants = rows
            .iter()
            .filter_map(|authority| match authority {
                RowAuthority::Grant(grant) => Some(grant),
                RowAuthority::Kaigi(_) => None,
            })
            .peekable();
        if !in_call || grants.peek().is_none() {
            return Ok(in_call);
        }
        let table = "world.account_permissions";
        let key = reader.encode();
        let bytes = execution.value(table, &key).map_or(0, <[u8]>::len);
        let _scratch = budget
            .try_reserve_bytes(norito::canonical_decode_limits(bytes).max_total_allocated_bytes())
            .map_err(|_| capacity())?;
        let granted = execution
            .row::<Permissions>(table, &key)
            .map_err(|_| unavailable())?
            .unwrap_or_default();
        Ok(grants.all(|grant| granted.contains(grant)))
    }

    /// Check scoped grants against the certified value itself. `refused` names the refusal.
    fn check_certified(
        &self,
        proof: &iroha_data_model::sumeragi_finality::KeyedStateRowsV1,
        budget: &AllocationBudget,
        refused: fn() -> Error,
    ) -> Result<(), Error> {
        let Self::Rows { rows: grants, .. } = self else {
            return Ok(());
        };
        if grants.len() != proof.rows.len() {
            return Err(refused());
        }
        for (grant, row) in grants.iter().zip(&proof.rows) {
            let RowAuthority::Grant(grant) = grant else {
                continue;
            };
            if grant.name() != state_scope_permission::NAME {
                continue;
            }
            let mut row_bytes = row.position.key.len();
            if matches!(
                row.position.table.as_str(),
                "world.asset_escrows" | "world.identifier_claims"
            ) {
                row_bytes = row_bytes.saturating_add(row.value.as_ref().map_or(0, Vec::len));
            }
            let grant_bytes = grant.payload().as_ref().len();
            let scratch_bytes = norito::canonical_decode_limits(row_bytes)
                .max_total_allocated_bytes()
                .saturating_add(
                    norito::canonical_decode_limits(grant_bytes).max_total_allocated_bytes(),
                );
            let _scratch = budget
                .try_reserve_bytes(scratch_bytes)
                .map_err(|_| crate::native_projection_response::capacity())?;
            let scope = CanReadStateScope::try_from(grant).map_err(|_| refused())?;
            if !state_scope_permission::admits_certified_value(
                &scope,
                &row.position.table,
                &row.position.key,
                row.value.as_deref(),
            ) {
                return Err(refused());
            }
        }
        Ok(())
    }

    fn recheck(
        &self,
        world: &WorldView<'_>,
        reader: &AccountId,
        global: bool,
    ) -> Result<(), Error> {
        if global {
            return Ok(());
        }
        let Self::Rows { rows: grants, .. } = self else {
            return Err(forbidden());
        };
        let selection = world.runtime_selection();
        let exact = state_row_permission::active(selection);
        let scoped = state_scope_permission::active(selection);
        let mut participant = None;
        if grants.iter().all(|authority| match authority {
            RowAuthority::Grant(grant) => {
                (if grant.name() == state_scope_permission::NAME {
                    scoped
                } else {
                    exact
                }) && world.account_contains_inherent_permission(reader, grant)
            }
            RowAuthority::Kaigi(row) => participant
                .get_or_insert_with(|| KaigiReader::new(world, reader))
                .as_ref()
                .is_some_and(|participant| participant.may_read(world, row)),
        }) {
            Ok(())
        } else {
            Err(forbidden())
        }
    }
}

/// Memory owners of one signed proof read: its authorization and its proof.
///
/// Authorization stays live through egress. Queue both working sets atomically so
/// two requests cannot each hold an authorization owner while waiting for a proof.
pub(crate) async fn proof_read_owners(
    app: &SharedAppState,
) -> Result<(HistoryProducerOwner, QueryFanoutMemoryReservation), Error> {
    let pool = &app.query_fanout_inflight;
    let bytes = u64::try_from(app.query_fanout_working_set_bytes).map_err(|_| capacity())?;
    if HistoryProducerOwner::current_if_admitted()?.is_some() {
        // Validate the inherited generation and never queue against our own credit.
        let auth = HistoryProducerOwner::authentication_read(app)?;
        let proof = pool.try_acquire_parts([bytes]).ok_or_else(capacity)?;
        return Ok((auth, QueryFanoutMemoryReservation::new(proof)));
    }
    let envelope =
        QueryFanoutMemoryEnvelope::for_body_admission(app.query_fanout_working_set_bytes)
            .map_err(|_| capacity())?;
    let (reservation, proof) = read_and_response_memory(app, envelope).await?;
    let auth = HistoryProducerOwner::from_reservation(&reservation)?;
    Ok((auth, proof))
}

/// Queue the memory of a read (`envelope`) and of its retained response as one acquisition,
/// so that no request can hold one of them while it waits for the other.
pub(crate) async fn read_and_response_memory(
    app: &SharedAppState,
    envelope: QueryFanoutMemoryEnvelope,
) -> Result<(QueryFanoutMemoryReservation, QueryFanoutMemoryReservation), Error> {
    let pool = &app.query_fanout_inflight;
    let bytes = u64::try_from(envelope.working_set_bytes).map_err(|_| capacity())?;
    let pair = pool
        .permits_for_parts([bytes, bytes])
        .ok_or_else(capacity)?;
    let single = pool.permits_for_parts([bytes]).ok_or_else(capacity)?;
    let mut permit = acquire_query_pool_permits(app, pool, pair)
        .await
        .ok_or_else(capacity)?;
    let response = permit
        .split(usize::try_from(single.get()).map_err(|_| capacity())?)
        .ok_or_else(capacity)?;
    let read =
        QueryFanoutMemoryReservation::from_admitted_fanout(permit, envelope, pool.generation())
            .map_err(|_| capacity())?;
    Ok((read, QueryFanoutMemoryReservation::new(response)))
}

/// Charge the exact request buffer independently before retaining it in the proof queue.
pub(crate) async fn read_body(
    app: &SharedAppState,
    headers: &HeaderMap,
    body: Body,
) -> Result<Bytes, Response> {
    let declared = preflight_app_routed_read_content_length(headers, MAX_REQUEST_BYTES)?;
    let memory =
        acquire_app_routed_read_body_memory(app, declared.unwrap_or(MAX_REQUEST_BYTES)).await?;
    let admitted = tokio::time::timeout(
        app.app_api_routed_read_body_read_timeout,
        collect_app_routed_read_body(body, MAX_REQUEST_BYTES, declared, memory),
    )
    .await
    .map_err(|_| {
        torii_proxy_error_response(
            StatusCode::REQUEST_TIMEOUT,
            "request_body_timeout",
            "The proof request body timed out.",
        )
    })??;
    Ok(admitted.bytes)
}

/// Serve a signed batch of exact row reads from one certified Global execution.
///
/// The execution is the present one or one of the few before it that the node keeps. The present
/// State decides who may read, at every height.
///
/// # Errors
/// Rejects malformed selections, invalid signatures, insufficient grants, unavailable
/// certified rows, and admission or egress refusals.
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
            "State row proof requires exact signed request target".into(),
        ));
    }
    let missing_auth = || Error::AppUnauthorized {
        code: "state_rows_authentication_required",
        message: "canonical signed account authentication is required".into(),
    };
    if !crate::app_auth::canonical_request_auth_headers_present(&headers)
        .map_err(crate::app_auth::canonical_authentication_error)?
    {
        return Err(missing_auth());
    }
    let deadline = tokio::time::Instant::now() + query_admission_remaining(&app);
    let body = match APP_ROUTED_READ_DEADLINE
        .scope(deadline, read_body(&app, &headers, body))
        .await
    {
        Ok(body) => body,
        Err(response) => return Ok(response),
    };
    let (auth, memory) = APP_ROUTED_READ_DEADLINE
        .scope(deadline, proof_read_owners(&app))
        .await?;
    let (verified, _) = crate::app_auth::authorize_after_publication_outcome(
        &app.auth_publication_waiters,
        deadline.saturating_duration_since(tokio::time::Instant::now()),
        || {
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
        },
    )
    .await;
    let verified = verified
        .map_err(crate::app_auth::canonical_authentication_error)?
        .ok_or_else(missing_auth)?;
    let principal = validate_api_token(app.as_ref(), &headers)?.authenticated_principal();
    let format = match negotiate_heavy_query_response_format(&headers) {
        Ok(value) => value,
        Err(response) => return Ok(response),
    };
    let rate_key = rate_limit_key(&headers, Some(remote.ip()), ROUTE, principal);
    rate_limit_requests_with_cost(&app, &rate_key, FINALITY_HEAVY_QUERY_RATE_COST).await?;
    // Other workers can be queued on this pool. Never wait for one with the pair held.
    let admission = acquire_query_admission(app.as_ref(), true)
        .now_or_never()
        .ok_or_else(capacity)??;
    let bytes = app.query_fanout_working_set_bytes;
    let budget = AllocationBudget::new(bytes);
    let body_charge = budget
        .try_reserve_bytes(body.len())
        .map_err(|_| capacity())?;

    // The HTTP future retains the selected permissions through its final revocation check.
    let selection_charge = std::sync::Arc::new(
        budget
            .try_reserve_bytes(
                4 * body.len() + MAX_STATE_PROOF_ROWS_V1 * std::mem::size_of::<CanReadStateRow>(),
            )
            .map_err(|_| capacity())?,
    );
    let selectors = selectors(&body)?;
    drop(body);
    drop(body_charge);
    let grants: Vec<_> = selectors
        .iter()
        .map(crate::torii_permission_target)
        .collect::<Result<_, _>>()?;
    // A detached blocking worker keeps its lookup keys funded even if the caller disconnects.
    let key_bytes = selectors
        .iter()
        .map(|row| {
            std::mem::size_of::<(String, Vec<u8>)>() + row.table.len() + row.key_hex.len() / 2
        })
        .sum();
    let key_charge = budget
        .try_reserve_bytes(key_bytes)
        .map_err(|_| capacity())?;
    let keys: Vec<_> = selectors
        .iter()
        .map(|r| {
            hex::decode(&r.key_hex)
                .map(|k| (r.table.clone(), k))
                .map_err(|_| conversion_error("invalid State key".into()))
        })
        .collect::<Result<_, _>>()?;
    // Each check opens a fresh view under the same admitted authorization budget.
    let authority = std::sync::Arc::new(
        with_reader(&app, &auth, &verified.account, deadline, |world, global| {
            ReadAuthority::select(world, &verified.account, global, &keys, &grants)
        })
        .await?,
    );
    drop(grants);
    let source_authority = authority.clone();
    let source_selection_charge = selection_charge.clone();
    let reader = verified.account.clone();
    let state = app.state.clone();
    let recent = app.recent_state_rows.clone();
    let waiters = app.auth_publication_waiters.clone();
    let maximum = app
        .torii_proxy_max_response_bytes
        .min(MAX_STATE_ROWS_FRAME_BYTES_V1);
    let response =
        routing::run_admitted_blocking(admission, "State row proof worker failed", move || {
            let _keys_charge = key_charge;
            let _selection_charge = source_selection_charge;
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
            let view = view_after_busy(&state, &waiters, deadline.into_std())
                .map_err(crate::native_projection_response::view_error)?;
            let present = u64::try_from(view.height()).ok() == Some(height);
            let proof = if present {
                let tip = norito::core::with_decode_limits_scope(decode_limits, || {
                    crate::native_projection_response::current_global_tip(
                        &view,
                        height,
                        limits,
                        unavailable,
                    )
                })?;
                state
                    .keyed_state_rows(view, &tip, &keys, &budget)
                    .or_else(|refusal| {
                        // The next block can commit while the certificate is read.
                        let execution = recent.at(height).ok_or(refusal)?;
                        execution.certified_rows(&tip, &keys, &budget)
                    })
            } else {
                let missing = || height_unavailable(recent.heights());
                // Hold no replaced rows while the certificate is read from disk.
                let published = recent.at(height).ok_or_else(missing)?.tip();
                let tip = norito::core::with_decode_limits_scope(decode_limits, || {
                    crate::native_projection_response::published_global_tip(
                        &view,
                        published,
                        limits,
                        unavailable,
                    )
                })?;
                drop(view);
                let execution = recent.at(height).ok_or_else(missing)?;
                if !source_authority.held_at(&execution, &reader, &budget)? {
                    return Err(unavailable());
                }
                execution.certified_rows(&tip, &keys, &budget)
            }
            .map_err(|_| unavailable())?;
            // A grant that does not cover an earlier value can still cover the present one.
            let refused: fn() -> Error = if present { forbidden } else { unavailable };
            source_authority.check_certified(&proof, &budget, refused)?;
            let mut body =
                crate::native_projection_response::encode(&*proof, format, maximum, &budget)?;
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
            Ok(response)
        })
        .await?;
    with_reader(&app, &auth, &verified.account, deadline, |world, global| {
        authority.recheck(world, &verified.account, global)
    })
    .await?;
    let mut response = proof_response_with_exact_egress_bounded(
        app.as_ref(),
        &headers,
        Some(remote.ip()),
        ROUTE,
        response,
        true,
        maximum,
    )
    .await?;
    with_reader(&app, &auth, &verified.account, deadline, |world, global| {
        authority.recheck(world, &verified.account, global)
    })
    .await?;
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_owner_app() -> SharedAppState {
        let mut app = crate::mk_app_state_for_tests();
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.query_fanout_inflight =
            ByteWeightedMemoryPool::new(2 * inner.query_fanout_working_set_bytes).unwrap();
        inner.query_queue_timeout = Duration::from_secs(5);
        inner.app_routed_read_waiters = Arc::new(tokio::sync::Semaphore::new(2));
        app
    }

    #[tokio::test]
    async fn incomplete_or_duplicate_credentials_never_enter_the_body_or_proof_queue() {
        let app = two_owner_app();
        let body_pool = &app.app_routed_read_body_inflight;
        let _busy = body_pool
            .try_acquire_parts([body_pool.capacity_bytes()])
            .unwrap();
        let mut incomplete = HeaderMap::new();
        incomplete.insert(HEADER_ACCOUNT, HeaderValue::from_static("account"));
        let mut duplicate = HeaderMap::new();
        duplicate.append(HEADER_WITNESS, HeaderValue::from_static("one"));
        duplicate.append(HEADER_WITNESS, HeaderValue::from_static("two"));
        let mut mixed = HeaderMap::new();
        mixed.insert(HEADER_WITNESS, HeaderValue::from_static("witness"));
        mixed.insert(HEADER_SIGNATURE, HeaderValue::from_static("signature"));
        for headers in [HeaderMap::new(), incomplete, duplicate, mixed] {
            let result = handler(
                State(app.clone()),
                axum::extract::Path("2".to_owned()),
                headers,
                Method::POST,
                Uri::from_static("/v1/ledger/state-proof/2"),
                crate::loopback_connect_info(),
                Body::empty(),
            )
            .now_or_never();
            assert!(matches!(result, Some(Err(Error::AppUnauthorized { .. }))));
        }
        assert_eq!(app.app_routed_read_waiters.available_permits(), 2);
    }

    #[tokio::test]
    async fn request_bytes_are_charged_while_queued_and_refunded_on_cancellation() {
        let app = two_owner_app();
        let body_pool = &app.app_routed_read_body_inflight;
        let initial = body_pool.available_bytes();
        let held = proof_read_owners(&app).await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::CONTENT_LENGTH,
            HeaderValue::from_static("2"),
        );
        headers.insert(HEADER_WITNESS, HeaderValue::from_static("unverified"));
        let mut queued = Box::pin(handler(
            State(app.clone()),
            axum::extract::Path("2".to_owned()),
            headers.clone(),
            Method::POST,
            Uri::from_static("/v1/ledger/state-proof/2"),
            crate::loopback_connect_info(),
            Body::from("{}"),
        ));
        assert!(queued.as_mut().now_or_never().is_none());
        assert_eq!(body_pool.available_bytes(), initial - 2);
        assert_eq!(app.app_routed_read_waiters.available_permits(), 1);
        drop(queued);
        assert_eq!(app.app_routed_read_waiters.available_permits(), 2);
        assert_eq!(body_pool.available_bytes(), initial);
        drop(held);
        assert_eq!(
            read_body(&app, &headers, Body::from("{"))
                .await
                .unwrap_err()
                .status(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            read_body(
                &app,
                &HeaderMap::new(),
                Body::from(vec![0; MAX_REQUEST_BYTES + 1])
            )
            .await
            .unwrap_err()
            .status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        assert_eq!(body_pool.available_bytes(), initial);
    }

    #[tokio::test]
    async fn queued_rows_acquire_both_owners_together_and_release_them_independently() {
        let app = two_owner_app();
        let pool = &app.query_fanout_inflight;
        let bytes = u64::try_from(app.query_fanout_working_set_bytes).unwrap();
        let busy = pool.try_acquire_parts([bytes]).unwrap();
        let mut first = Box::pin(proof_read_owners(&app));
        let mut second = Box::pin(proof_read_owners(&app));
        assert!(first.as_mut().now_or_never().is_none());
        assert!(second.as_mut().now_or_never().is_none());
        assert!(proof_read_owners(&app).now_or_never().unwrap().is_err());
        drop(busy);
        let (auth, proof) = first.await.unwrap();
        assert!(second.as_mut().now_or_never().is_none());
        drop(auth);
        assert!(second.as_mut().now_or_never().is_none());
        drop(proof);
        let (auth, proof) = second.await.unwrap();
        drop(proof);
        assert_eq!(pool.available_bytes(), bytes);
        drop(auth);
        assert_eq!(pool.available_bytes(), 2 * bytes);
        assert_eq!(app.app_routed_read_waiters.available_permits(), 2);
    }

    #[tokio::test]
    async fn cancelled_or_nonwaiting_rows_leave_no_partial_reservation() {
        let mut app = two_owner_app();
        let bytes = u64::try_from(app.query_fanout_working_set_bytes).unwrap();
        let busy = app
            .query_fanout_inflight
            .try_acquire_parts([bytes])
            .unwrap();
        assert!(proof_read_owners(&app).now_or_never().is_none());
        assert!(
            APP_ROUTED_READ_DEADLINE
                .scope(tokio::time::Instant::now(), proof_read_owners(&app))
                .await
                .is_err()
        );
        assert_eq!(app.app_routed_read_waiters.available_permits(), 2);
        assert_eq!(app.query_fanout_inflight.available_bytes(), bytes);
        Arc::get_mut(&mut app).unwrap().query_queue_timeout = Duration::ZERO;
        assert!(proof_read_owners(&app).now_or_never().unwrap().is_err());
        drop(busy);
        drop(proof_read_owners(&app).now_or_never().unwrap().unwrap());
        assert_eq!(app.query_fanout_inflight.available_bytes(), 2 * bytes);
    }

    #[tokio::test]
    async fn the_two_owners_round_up_independently_in_a_coarse_pool() {
        let mut app = two_owner_app();
        let bytes = app.query_fanout_working_set_bytes.next_multiple_of(4);
        // One working set costs two permits. Rounding their sum only once would book three.
        Arc::get_mut(&mut app).unwrap().query_fanout_inflight =
            ByteWeightedMemoryPool::with_max_permits(3 * bytes, 4).unwrap();
        let pool = &app.query_fanout_inflight;
        let (auth, proof) = proof_read_owners(&app).await.unwrap();
        assert_eq!(pool.available_permits(), 0);
        drop(proof);
        assert_eq!(pool.available_permits(), 2);
        drop(auth);
        assert_eq!(pool.available_permits(), 4);
    }

    #[tokio::test]
    async fn inherited_row_auth_cannot_wait_for_itself_or_cross_pool_generations() {
        let app = two_owner_app();
        let owner = HistoryProducerOwner::authentication_read(&app).unwrap();
        let pair = owner.scope(|| proof_read_owners(&app).now_or_never().unwrap().unwrap());
        assert_eq!(app.query_fanout_inflight.available_bytes(), 0);
        assert!(owner.scope(|| proof_read_owners(&app).now_or_never().unwrap().is_err()));
        drop(pair);
        let other = two_owner_app();
        assert!(owner.scope(|| proof_read_owners(&other).now_or_never().unwrap().is_err()));
        let pool = &other.query_fanout_inflight;
        assert_eq!(pool.available_bytes(), pool.capacity_bytes());
    }

    #[test]
    fn direct_grants_authorize_the_whole_batch_and_revocation_stops_egress() {
        use iroha_core::state::World;
        use iroha_data_model::{Account, Registrable};
        use iroha_test_samples::ALICE_ID;
        let reader = &*ALICE_ID;
        let mut world = World::with([], [Account::new(reader.clone()).build(reader)], []);
        iroha_core::runtime::keyed_state::install_for_test(&mut world);
        let keys = vec![
            ("world.parameters".into(), vec![]),
            ("world.runtime_selection".into(), vec![]),
        ];
        let grants: Vec<Permission> = keys
            .iter()
            .map(|(table, _)| {
                CanReadStateRow {
                    table: String::clone(table),
                    key_hex: String::new(),
                }
                .into()
            })
            .collect();
        assert!(ReadAuthority::select(&world.view(), reader, false, &keys, &[]).is_err());
        let original = ReadAuthority::select(&world.view(), reader, true, &keys, &grants).unwrap();
        assert!(original.recheck(&world.view(), reader, false).is_err());
        world
            .account_permissions_mut_for_testing()
            .insert(reader.clone(), [grants[0].clone()].into());
        assert!(ReadAuthority::select(&world.view(), reader, false, &keys, &grants).is_err());
        world
            .account_permissions_mut_for_testing()
            .insert(reader.clone(), grants.iter().cloned().collect());
        let allowed = ReadAuthority::select(&world.view(), reader, false, &keys, &grants).unwrap();
        assert!(allowed.recheck(&world.view(), reader, false).is_ok());
        world
            .account_permissions_mut_for_testing()
            .insert(reader.clone(), [grants[1].clone()].into());
        assert!(allowed.recheck(&world.view(), reader, false).is_err());
    }

    /// `state` behind the real handler. Nothing follows its heights but the test itself.
    fn app_on(state: &Arc<iroha_core::state::State>) -> SharedAppState {
        let mut app = two_owner_app();
        Arc::get_mut(&mut app).unwrap().state = Arc::clone(state);
        app
    }

    fn follow(app: &SharedAppState) {
        drop(
            app.recent_state_rows
                .follow(&app.state, tokio::time::Instant::now()),
        );
    }

    /// The status, the code and the text of a refusal.
    type Refusal = (StatusCode, Option<HeaderValue>, String);

    /// One signed request to the real handler.
    async fn read(
        app: &SharedAppState,
        (reader, key): (&AccountId, &iroha_crypto::KeyPair),
        height: u64,
        keys: &[(String, Vec<u8>)],
    ) -> Result<iroha_data_model::sumeragi_finality::KeyedStateRowsV1, Refusal> {
        let rows = keys
            .iter()
            .map(|(table, key)| {
                norito::json!({"table": (table.clone()), "key_hex": (hex::encode(key))})
            })
            .collect::<Vec<_>>();
        let body = norito::json::to_json(&norito::json!({ "rows": rows })).unwrap();
        let uri: Uri = ROUTE
            .replace("{height}", &height.to_string())
            .parse()
            .unwrap();
        let mut headers = crate::tests_runtime_handlers::signed_network_app_headers(
            app.state.network_id_ref(),
            reader,
            key,
            &Method::POST,
            &uri,
            body.as_bytes(),
        );
        headers.insert(
            axum::http::header::ACCEPT,
            HeaderValue::from_static("application/x-norito"),
        );
        let response = handler(
            State(app.clone()),
            axum::extract::Path(height.to_string()),
            headers,
            Method::POST,
            uri,
            crate::loopback_connect_info(),
            Body::from(body),
        )
        .await
        .unwrap_or_else(axum::response::IntoResponse::into_response);
        let status = response.status();
        let code = response.headers().get("x-iroha-reject-code").cloned();
        let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap();
        if status != StatusCode::OK {
            return Err((status, code, String::from_utf8_lossy(&bytes).into_owned()));
        }
        Ok(norito::decode_canonical_for_admission(
            &bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .unwrap())
    }

    /// The refusal after which a client asks again, for a newer height. Returns its text.
    #[track_caller]
    fn retryable<T: std::fmt::Debug>(reply: Result<T, Refusal>) -> String {
        let (status, code, text) = reply.unwrap_err();
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{text}");
        assert_eq!(code.unwrap(), "state_rows_unavailable", "{text}");
        text
    }

    /// The refusal of a reader who has no access.
    #[track_caller]
    fn refused<T: std::fmt::Debug>(reply: Result<T, Refusal>) {
        let (status, _, text) = reply.unwrap_err();
        assert_eq!(status, StatusCode::FORBIDDEN, "{text}");
    }

    /// Alice reads the whole ledger and grants. Bob reads what he is granted.
    struct Ledger {
        chain: iroha_core::sumeragi::test_chain::CertifiedTestChain,
        app: SharedAppState,
    }

    impl Ledger {
        const CHAIN: &'static str = "recent-state-rows";

        fn new() -> Self {
            use iroha_core::{
                state::World,
                sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
            };
            use iroha_data_model::{Account, Registrable, isi::Grant};
            use iroha_test_samples::{ALICE_ID, BOB_ID};
            let accounts =
                [&ALICE_ID, &BOB_ID].map(|owner| Account::new((*owner).clone()).build(&ALICE_ID));
            let mut world = World::with([], accounts, []);
            iroha_core::runtime::keyed_state::install_for_test(&mut world);
            let mut config = TestChainConfig::new(world, 1_000);
            config.chain_id = Self::CHAIN.into();
            config
                .genesis_instructions
                .push(Grant::account_permission(CanReadAllLedgerData, ALICE_ID.clone()).into());
            let chain = CertifiedTestChain::start(config).unwrap();
            let app = app_on(chain.state());
            Self { chain, app }
        }

        /// Commit one block that grants `permission` to Bob, or revokes it. Returns its height.
        fn change(&mut self, permission: &Permission, grant: bool) -> u64 {
            use iroha_data_model::isi::{Grant, InstructionBox, Revoke};
            use iroha_test_samples::{ALICE_KEYPAIR, BOB_ID};
            let instruction: InstructionBox = if grant {
                Grant::account_permission(permission.clone(), BOB_ID.clone()).into()
            } else {
                Revoke::account_permission(permission.clone(), BOB_ID.clone()).into()
            };
            let now = self
                .chain
                .committed(self.chain.height())
                .block()
                .header()
                .creation_time_ms
                + 1;
            let signed = self.chain.sign(&ALICE_KEYPAIR, [instruction], now);
            assert_eq!(self.chain.commit(vec![signed]), vec![true]);
            follow(&self.app);
            self.chain.height()
        }

        /// What a client trusts: the block of `height`, verified from genesis on.
        fn verified(
            &self,
            height: u64,
        ) -> iroha_data_model::sumeragi_finality::VerifiedSumeragiBlock {
            use iroha_data_model::sumeragi_finality::{
                FinalityValidator, SumeragiFinalityVerifier,
            };
            let validators = self
                .chain
                .validators()
                .iter()
                .map(|(peer, pop)| FinalityValidator {
                    public_key: peer.public_key().clone(),
                    proof_of_possession: pop.clone(),
                })
                .collect();
            let mut verifier =
                SumeragiFinalityVerifier::new(self.chain.genesis(), Self::CHAIN, validators)
                    .unwrap();
            let view = self.chain.state().view();
            (1..=height)
                .map(|height| {
                    let proof = iroha_core::sumeragi::finality::build_proof(&view, height).unwrap();
                    verifier.verify(&proof).unwrap()
                })
                .last()
                .unwrap()
        }

        /// Verify a reply as a client does and return the one value in it.
        fn value(
            &self,
            height: u64,
            keys: &[(String, Vec<u8>)],
            reply: &iroha_data_model::sumeragi_finality::KeyedStateRowsV1,
        ) -> Option<Vec<u8>> {
            use iroha_data_model::sumeragi_finality::{
                SelectedStateSchemaV1, keyed_state::StateKeyV1,
            };
            let schema = SelectedStateSchemaV1::from_selection(
                self.chain.state().view().world().runtime_selection(),
                &iroha_core::runtime::release_catalog().unwrap().definitions,
            )
            .unwrap();
            let expected = keys
                .iter()
                .map(|(table, key)| StateKeyV1 {
                    table: table.clone(),
                    key: key.clone(),
                })
                .collect::<Vec<_>>();
            reply
                .verify(&self.verified(height), &schema, &expected)
                .unwrap();
            assert_eq!(reply.rows.len(), 1);
            reply.rows[0].value.clone()
        }
    }

    fn row_grant((table, key): &(String, Vec<u8>)) -> Permission {
        CanReadStateRow {
            table: table.clone(),
            key_hex: hex::encode(key),
        }
        .into()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_earlier_height_verifies_against_its_own_block_until_the_window_leaves_it() {
        use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
        let mut ledger = Ledger::new();
        let alice = (&*ALICE_ID, &*ALICE_KEYPAIR);
        let keys = [("world.account_permissions".to_owned(), BOB_ID.encode())];
        let permissions = ["world.parameters", "world.runtime_selection"]
            .map(|table| row_grant(&(table.to_owned(), Vec::new())));

        let first = ledger.change(&permissions[0], true);
        let second = ledger.change(&permissions[1], true);
        assert_eq!((first, second), (2, 3));
        for (height, expected) in [(first, &permissions[..1]), (second, &permissions[..])] {
            let reply = read(&ledger.app, alice, height, &keys).await.unwrap();
            assert_eq!(reply.height, height);
            let expected: Permissions = expected.iter().cloned().collect();
            assert_eq!(
                ledger.value(height, &keys, &reply),
                Some(expected.encode()),
                "the value at height {height}"
            );
        }

        // Nothing is served for a height that did not commit yet. The refusal says what is.
        let text = retryable(read(&ledger.app, alice, second + 1, &keys).await);
        assert!(text.contains("the heights 2 to 3 now"), "{text}");
        // The present height is all that is left after a while, also if no block follows.
        let later = tokio::time::Instant::now() + crate::recent_state_rows::EARLIER_AGE;
        drop(
            ledger
                .app
                .recent_state_rows
                .follow(&ledger.app.state, later),
        );
        let text = retryable(read(&ledger.app, alice, first, &keys).await);
        assert!(text.contains("the heights 3 to 3 now"), "{text}");
        assert!(read(&ledger.app, alice, second, &keys).await.is_ok());

        // A node that keeps nothing serves its present height and refuses every other one.
        let bare = app_on(ledger.chain.state());
        assert!(read(&bare, alice, second, &keys).await.is_ok());
        retryable(read(&bare, alice, first, &keys).await);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_grant_must_hold_at_the_earlier_height_and_still_hold_now() {
        use iroha_test_samples::{BOB_ID, BOB_KEYPAIR};
        let mut ledger = Ledger::new();
        let bob = (&*BOB_ID, &*BOB_KEYPAIR);
        // The row is the list of Bob's own permissions, so every change below replaces it.
        let keys = [("world.account_permissions".to_owned(), BOB_ID.encode())];
        let grant = row_grant(&keys[0]);
        let other = row_grant(&("world.parameters".to_owned(), Vec::new()));

        let before = ledger.change(&other, true);
        refused(read(&ledger.app, bob, before, &keys).await);
        let granted = ledger.change(&grant, true);
        let kept = ledger.change(&other, false);
        // The value that was replaced before the grant is not Bob's to read.
        retryable(read(&ledger.app, bob, before, &keys).await);
        for height in [granted, kept] {
            let reply = read(&ledger.app, bob, height, &keys).await.unwrap();
            assert!(ledger.value(height, &keys, &reply).is_some());
        }

        // The revocation closes every height at once, the ones before it included.
        let revoked = ledger.change(&grant, false);
        for height in [before, granted, kept, revoked] {
            refused(read(&ledger.app, bob, height, &keys).await);
        }
        assert_eq!(
            ledger.app.recent_state_rows.heights(),
            Some((before, revoked)),
            "the node still keeps the heights that it refuses to this reader"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_eviction_closes_the_heights_at_which_the_member_was_in_the_call() {
        use iroha_data_model::kaigi::session::{KaigiRosterPageKeyV1, KaigiSeatKeyV1};
        use iroha_test_samples::{
            ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR, CARPENTER_ID, CARPENTER_KEYPAIR,
        };
        let mut fixture = crate::kaigi_call_fixture::KaigiCallFixture::new(|_| {});
        let app = app_on(fixture.state());
        let call = fixture.call.clone();
        let page = [(
            "world.kaigi_roster_pages".to_owned(),
            KaigiRosterPageKeyV1 {
                call: call.clone(),
                page: 0,
            }
            .encode(),
        )];
        let seat = KaigiSeatKeyV1 {
            call: call.clone(),
            owner: BOB_ID.clone(),
        };
        let seat = [("world.kaigi_seats".to_owned(), seat.encode())];
        let height = || u64::try_from(app.state.committed_height()).unwrap();
        let alice = (&*ALICE_ID, &*ALICE_KEYPAIR);
        let bob = (&*BOB_ID, &*BOB_KEYPAIR);
        let carpenter = (&*CARPENTER_ID, &*CARPENTER_KEYPAIR);

        fixture.join(&ALICE_KEYPAIR, &BOB_ID);
        follow(&app);
        let invited = height();
        fixture.join(&BOB_KEYPAIR, &BOB_ID);
        follow(&app);
        let joined = height();
        // Another member's invitation leaves Bob where he is.
        fixture.join(&ALICE_KEYPAIR, &CARPENTER_ID);
        follow(&app);
        let present = height();
        for height in [joined, present] {
            assert_eq!(read(&app, bob, height, &page).await.unwrap().height, height);
        }
        // Bob was only invited then, and nobody showed him who was in the call.
        retryable(read(&app, bob, invited, &page).await);
        assert!(read(&app, bob, invited, &seat).await.is_ok());
        assert!(read(&app, alice, invited, &page).await.is_ok());
        for height in [invited, joined, present] {
            refused(read(&app, carpenter, height, &page).await);
        }

        fixture.leave(&ALICE_KEYPAIR, &BOB_ID);
        follow(&app);
        let evicted = height();
        for height in [invited, joined, present, evicted] {
            refused(read(&app, bob, height, &page).await);
            assert!(read(&app, bob, height, &seat).await.is_ok());
            assert!(read(&app, alice, height, &page).await.is_ok());
        }
    }

    #[test]
    fn the_rule_for_an_earlier_height_is_the_rule_of_the_present_one() {
        use iroha_data_model::kaigi::{
            KaigiRoomPolicy,
            session::{KaigiRosterPageKeyV1, KaigiSeatKeyV1},
        };
        use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR, CARPENTER_ID};
        let readers = [&*ALICE_ID, &*BOB_ID, &*CARPENTER_ID];
        let check = |fixture: &crate::kaigi_call_fixture::KaigiCallFixture| {
            let call = &fixture.call;
            let seats = readers.map(|owner| KaigiSeatKeyV1 {
                call: call.clone(),
                owner: owner.clone(),
            });
            let page = KaigiRosterPageKeyV1 {
                call: call.clone(),
                page: 0,
            };
            let rows = [
                ("world.kaigi_calls", call.encode()),
                ("world.kaigi_roster_pages", page.encode()),
            ]
            .into_iter()
            .chain(seats.iter().flat_map(|seat| {
                ["world.kaigi_seats", "world.kaigi_deposits"].map(|table| (table, seat.encode()))
            }))
            .map(|(table, key)| KaigiRow::parse(table, &key).expect("a row of a call"));
            let [_, present] = fixture.state().keyed_executions();
            let present = present.expect("a keyed chain");
            let view = fixture.state().view();
            let mut open = 0;
            for row in rows {
                for reader in readers {
                    let participant = KaigiReader::new(view.world(), reader).unwrap();
                    let now = participant.may_read(view.world(), &row);
                    assert_eq!(participant.could_read(&present, &row), now, "{row:?}");
                    open += usize::from(now);
                }
            }
            open
        };
        for policy in [KaigiRoomPolicy::Authenticated, KaigiRoomPolicy::Public] {
            let mut fixture = crate::kaigi_call_fixture::KaigiCallFixture::new(|call| {
                call.room_policy = policy;
            });
            let created = check(&fixture);
            if policy == KaigiRoomPolicy::Authenticated {
                // A public room takes no invitations.
                fixture.join(&ALICE_KEYPAIR, &BOB_ID);
                check(&fixture);
            }
            fixture.join(&BOB_KEYPAIR, &BOB_ID);
            let live = check(&fixture);
            assert!(live > created, "a seat opens rows");
            fixture.leave(&ALICE_KEYPAIR, &BOB_ID);
            assert!(check(&fixture) < live, "an eviction closes rows");
        }
    }

    #[test]
    fn request_admits_only_bounded_ordered_unique_exact_keys() {
        let selected = selectors(br#"{"rows":[{"table":"state.runtime","key_hex":""},{"table":"world.assets","key_hex":"00ab"}]}"#).unwrap();
        assert_eq!(selected.len(), 2);
        for invalid in [
            br#"{"rows":[]}"#.as_slice(),
            br#"{"rows":[],"rows":[]}"#,
            br#"{"rows":[{"table":"world.assets","key_hex":"A0"}]}"#,
            br#"{"rows":[{"table":"world.assets","key_hex":"0"}]}"#,
            br#"{"rows":[{"table":"world.assets","key_hex":"00","extra":0}]}"#,
            br#"{"rows":[{"table":"world.a","key_hex":"01"},{"table":"world.a","key_hex":"01"}]}"#,
            br#"{"rows":[{"table":"world.b","key_hex":"01"},{"table":"world.a","key_hex":"00"}]}"#,
        ] {
            assert!(selectors(invalid).is_err());
        }
        let overflow = format!(
            r#"{{"rows":[{}]}}"#,
            (0..=MAX_STATE_PROOF_ROWS_V1)
                .map(|n| format!(r#"{{"table":"world.assets","key_hex":"{n:02x}"}}"#))
                .collect::<Vec<_>>()
                .join(",")
        );
        assert!(selectors(overflow.as_bytes()).is_err());
        assert_eq!(height_selector("2").unwrap(), 2);
        for bad in ["0", "1", "02", "+2", ""] {
            assert!(height_selector(bad).is_err());
        }
    }

    #[test]
    fn a_direct_grant_for_every_selected_row_is_required_and_revocable() {
        use iroha_core::{
            state::World,
            sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
        };
        use iroha_data_model::{
            Account, Registrable,
            isi::{Grant, Revoke},
        };
        let issuer = iroha_test_samples::ALICE_ID.clone();
        let owner = iroha_test_samples::BOB_ID.clone();
        let mut world = World::with(
            [],
            [
                Account::new(issuer.clone()).build(&issuer),
                Account::new(owner.clone()).build(&issuer),
            ],
            [],
        );
        iroha_core::runtime::keyed_state::install_for_test(&mut world);
        let mut cfg = TestChainConfig::new(world, 1000);
        cfg.genesis_instructions
            .push(Grant::account_permission(CanReadAllLedgerData, issuer.clone()).into());
        let mut chain = CertifiedTestChain::start(cfg).unwrap();
        let mut app = crate::mk_app_state_for_tests();
        Arc::get_mut(&mut app).unwrap().state = Arc::clone(chain.state());
        let selectors = selectors(br#"{"rows":[{"table":"world.assets","key_hex":"01"},{"table":"world.assets","key_hex":"02"}]}"#).unwrap();
        let grants = selectors
            .iter()
            .map(crate::torii_permission_target)
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        let keys: Vec<_> = selectors
            .iter()
            .map(|row| (row.table.clone(), hex::decode(&row.key_hex).unwrap()))
            .collect();
        let auth =
            crate::history_producer::HistoryProducerOwner::authentication_read(&app).unwrap();
        let select = |account: &AccountId, count: usize| {
            let now = tokio::time::Instant::now();
            with_reader(&app, &auth, account, now, |world, global| {
                ReadAuthority::select(world, account, global, &keys[..count], &grants[..count])
            })
            .now_or_never()
            .expect("no publication to wait for")
        };
        let mut change = |permission: Permission, grant: bool| {
            let instruction = if grant {
                Grant::account_permission(permission, owner.clone()).into()
            } else {
                Revoke::account_permission(permission, owner.clone()).into()
            };
            let now = chain
                .committed(chain.height())
                .block()
                .header()
                .creation_time_ms
                + 1;
            let tx = chain.sign(&iroha_test_samples::ALICE_KEYPAIR, [instruction], now);
            assert_eq!(chain.commit(vec![tx]), vec![true]);
        };
        assert!(select(&owner, grants.len()).is_err());
        change(
            iroha_executor_data_model::permission::query::CanReadCertifiedOriginals.into(),
            true,
        );
        assert!(select(&owner, grants.len()).is_err());
        change(grants[0].clone(), true);
        assert!(select(&owner, 1).is_ok());
        assert!(select(&owner, grants.len()).is_err());
        change(grants[1].clone(), true);
        assert!(select(&owner, grants.len()).is_ok());
        change(grants[1].clone(), false);
        assert!(select(&owner, grants.len()).is_err());
        assert!(select(&issuer, grants.len()).is_ok());
    }

    #[test]
    fn a_kaigi_seat_opens_its_own_rows_and_an_eviction_stops_the_reply() {
        use iroha_data_model::kaigi::session::{KaigiRosterPageKeyV1, KaigiSeatKeyV1};
        use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR, CARPENTER_ID};
        use norito::codec::Encode as _;

        let mut fixture = crate::kaigi_call_fixture::KaigiCallFixture::new(|_| {});
        let call = fixture.call.clone();
        let header = ("world.kaigi_calls".to_owned(), call.encode());
        let page = (
            "world.kaigi_roster_pages".to_owned(),
            KaigiRosterPageKeyV1 {
                call: call.clone(),
                page: 0,
            }
            .encode(),
        );
        let seat = |owner: &AccountId| {
            let key = KaigiSeatKeyV1 {
                call: call.clone(),
                owner: owner.clone(),
            };
            ("world.kaigi_seats".to_owned(), key.encode())
        };
        let own = seat(&BOB_ID);
        let other = seat(&CARPENTER_ID);
        // Nobody holds a grant here, so only the call can open a row.
        let select = |state: &iroha_core::state::State, reader: &AccountId, keys: &[_]| {
            let exact: Vec<_> = keys
                .iter()
                .map(|(table, key): &(String, Vec<u8>)| {
                    CanReadStateRow {
                        table: table.clone(),
                        key_hex: hex::encode(key),
                    }
                    .into()
                })
                .collect();
            ReadAuthority::select(state.view().world(), reader, false, keys, &exact)
        };
        let opens =
            |fixture: &crate::kaigi_call_fixture::KaigiCallFixture,
             reader: &AccountId,
             keys: &[_]| { select(fixture.state(), reader, keys).is_ok() };
        let everything = [header.clone(), page.clone(), own.clone(), other.clone()];
        assert!(opens(&fixture, &ALICE_ID, &everything));
        for row in &everything[..2] {
            assert!(!opens(&fixture, &BOB_ID, core::slice::from_ref(row)));
        }

        // An invitation shows what the member is invited to, and not who is there.
        fixture.join(&ALICE_KEYPAIR, &BOB_ID);
        assert!(opens(&fixture, &BOB_ID, &[header.clone(), own.clone()]));
        assert!(!opens(&fixture, &BOB_ID, core::slice::from_ref(&page)));

        fixture.join(&BOB_KEYPAIR, &BOB_ID);
        let live = [header.clone(), page.clone(), own.clone()];
        assert!(opens(&fixture, &BOB_ID, &live));
        assert!(!opens(
            &fixture,
            &CARPENTER_ID,
            core::slice::from_ref(&header)
        ));
        // One row that is not open refuses the whole request.
        assert!(!opens(&fixture, &BOB_ID, &everything));
        let domain = ("world.domains".to_owned(), call.domain_id.encode());
        assert!(!opens(&fixture, &BOB_ID, &[header.clone(), domain]));
        // Another encoding of a key is another row, and none of the caller's.
        let mut padded = header.clone();
        padded.1.push(0);
        assert!(!opens(&fixture, &BOB_ID, &[padded]));

        let admitted = select(fixture.state(), &BOB_ID, &live).unwrap();
        let recheck = |fixture: &crate::kaigi_call_fixture::KaigiCallFixture| {
            admitted.recheck(fixture.state().view().world(), &BOB_ID, false)
        };
        assert!(recheck(&fixture).is_ok());
        fixture.leave(&ALICE_KEYPAIR, &BOB_ID);
        assert!(recheck(&fixture).is_err());
        assert!(!opens(&fixture, &BOB_ID, core::slice::from_ref(&header)));
        assert!(!opens(&fixture, &BOB_ID, core::slice::from_ref(&page)));
        // What the ledger keeps about a former member stays open to that member.
        assert!(opens(&fixture, &BOB_ID, core::slice::from_ref(&own)));
        assert!(opens(&fixture, &ALICE_ID, &everything));
    }
}
