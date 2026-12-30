//! Shared list-query ingress over Explorer's bounded, visibility-scoped scanners.
//!
//! Native scan positions remain internal. The public cursor binds the collection,
//! complete filter and current authorization scope; history positions also retain
//! their committed snapshot. Filtering an entire bounded candidate page may yield
//! an empty page with a continuation, which clients must follow.

use super::*;
use crate::collections::specs::{FieldSpec, FieldType};
use crate::collections::{CollectionError, CollectionSpec, Limits, RowPage, prepare};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use iroha_torii_shared::list_query::{CURSOR_MAX_BYTES, FilterExpr, ListQuery};
use norito::json::{Map, Value};

const fn field(name: &'static str, ty: FieldType) -> FieldSpec {
    FieldSpec {
        name,
        ty,
        sortable: false,
        account: false,
        list: false,
    }
}
use FieldType::{Bool, Json, Number, String as Text};

macro_rules! spec {
    ($name:ident, $id:literal, $tag:literal, [$($key:literal),+], $metadata:literal, [$($field:literal => $ty:ident),* $(,)?]) => {
        static $name: CollectionSpec = CollectionSpec {
            id: $id, tag: $tag, fields: &[$(field($field, $ty)),*], metadata: $metadata,
            default_sort: &[], identity: &[$($key),+], positioned: 0, ordered: false,
        };
    };
}
spec!(ACCOUNTS, "explorer_accounts", 40, ["id"], true, [
    "id" => Text, "network_prefix" => Number, "owned_domains" => Number,
    "owned_assets" => Number, "owned_nfts" => Number,
    // The three-state controller object (`specs/account_id_commitment.md` section 7.1).
    "controller" => Json,
]);
spec!(DOMAINS, "explorer_domains", 41, ["id"], true, [
    "id" => Text, "logo" => Text, "owned_by" => Text, "accounts" => Number,
    "assets" => Number, "nfts" => Number,
]);
spec!(DEFINITIONS, "explorer_asset_definitions", 42, ["id"], true, [
    "id" => Text, "owning_domain" => Text, "owning_dataspace" => Text, "mintable" => Text, "logo" => Text,
    "owned_by" => Text, "assets" => Number, "total_quantity" => Number,
    "locked_quantity" => Number, "circulating_quantity" => Number,
]);
spec!(ASSETS, "explorer_assets", 43, ["id"], false, [
    "id" => Text, "definition_id" => Text, "account_id" => Text, "value" => Number,
]);
spec!(NFTS, "explorer_nfts", 44, ["id"], true, ["id" => Text, "owned_by" => Text]);
spec!(RWAS, "explorer_rwas", 45, ["id"], true, [
    "id" => Text, "owned_by" => Text, "quantity" => Number, "held_quantity" => Number,
    "primary_reference" => Text, "status" => Text, "is_frozen" => Bool, "parents" => Json,
]);
spec!(BLOCKS, "explorer_blocks", 46, ["height"], false, [
    "hash" => Text, "height" => Number, "created_at" => Text, "prev_block_hash" => Text,
    "transactions_hash" => Text, "transactions_rejected" => Number, "transactions_total" => Number,
]);
spec!(TRANSACTIONS, "explorer_transactions", 47, ["hash"], false, [
    "authority" => Text, "hash" => Text, "block" => Number, "created_at" => Text,
    "executable" => Text, "status" => Text,
]);
spec!(LATEST_TRANSACTIONS, "explorer_transactions_latest", 48, ["hash"], false, [
    "authority" => Text, "hash" => Text, "block" => Number, "created_at" => Text,
    "executable" => Text, "status" => Text,
]);
// Instruction boxes serialize exactly `wire_id`, `framed_sha256` and the base64
// `instruction` frame (`explorer_history::InstructionProjectionBox`).
spec!(INSTRUCTIONS, "explorer_instructions", 49, ["transaction_hash", "index"], false, [
    "authority" => Text, "created_at" => Text, "kind" => Text, "box" => Json,
    "box.wire_id" => Text, "box.framed_sha256" => Text, "box.instruction" => Text,
    "transaction_hash" => Text, "transaction_status" => Text, "block" => Number, "index" => Number,
]);
spec!(LATEST_INSTRUCTIONS, "explorer_instructions_latest", 50, ["transaction_hash", "index"], false, [
    "authority" => Text, "created_at" => Text, "kind" => Text, "box" => Json,
    "box.wire_id" => Text, "box.framed_sha256" => Text, "box.instruction" => Text,
    "transaction_hash" => Text, "transaction_status" => Text, "block" => Number, "index" => Number,
]);

fn specification(path: &str) -> Option<&'static CollectionSpec> {
    Some(match path.strip_suffix("/query").unwrap_or(path) {
        "/v1/explorer/accounts" => &ACCOUNTS,
        "/v1/explorer/domains" => &DOMAINS,
        "/v1/explorer/asset-definitions" => &DEFINITIONS,
        "/v1/explorer/assets" => &ASSETS,
        "/v1/explorer/nfts" => &NFTS,
        "/v1/explorer/rwas" => &RWAS,
        "/v1/explorer/blocks" => &BLOCKS,
        "/v1/explorer/transactions" => &TRANSACTIONS,
        "/v1/explorer/transactions/latest" => &LATEST_TRANSACTIONS,
        "/v1/explorer/instructions" => &INSTRUCTIONS,
        "/v1/explorer/instructions/latest" => &LATEST_INSTRUCTIONS,
        _ => return None,
    })
}

fn invalid(control: &'static str, message: impl Into<String>) -> Error {
    CollectionError::from(iroha_torii_shared::list_query::ListQueryError::new(
        control, message,
    ))
    .into()
}

/// Retain the public account-literal diagnostic; leave other failures typed so
/// their normal HTTP status and internal-error redaction remain intact.
fn account_filter_error(error: Error) -> Error {
    match error {
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(message),
        )) => invalid("filter", message),
        other => other,
    }
}

/// Page bounds of one Explorer collection. Block summaries are fixed-size rows,
/// so the block feed admits the larger page its native history walk serves.
fn limits(spec: &CollectionSpec) -> Limits {
    let max_limit = if spec.id == BLOCKS.id {
        explorer::ExplorerHistoryCollection::Blocks.max_limit()
    } else {
        explorer::EXPLORER_CURSOR_MAX_LIMIT
    };
    Limits::from_page_limits(
        u64::from(explorer::EXPLORER_CURSOR_DEFAULT_LIMIT),
        u64::from(max_limit),
    )
}

/// Height bounds in the block query's outer conjunction seek the native walk;
/// the complete filter still decides every row, and the outer cursor binds it.
fn block_feed_heights(query: &ScanQuery) -> routing::ExplorerBlockHeightRange {
    collections::conjunctive_height_range(query.rows.filter.as_ref(), "height")
}

/// A conjunctive equality can narrow the native scanner without changing the
/// full row predicate. Disjunctions and negations never become scan bounds.
fn conjunctive_equality<'a>(filter: Option<&'a FilterExpr>, name: &str) -> Option<&'a Value> {
    match filter? {
        FilterExpr::Eq(field, value) if field.as_str() == name => Some(value),
        FilterExpr::And(children) => children
            .iter()
            .find_map(|child| conjunctive_equality(Some(child), name)),
        _ => None,
    }
}

/// Decode either the API's raw selector or Norito's checksum-bound DTO spelling.
/// Both paths retain the native hash marker-bit and literal-checksum checks.
fn instruction_hash_selector(value: &str) -> Result<HashOf<TransactionEntrypoint>, Error> {
    if value.starts_with("hash:") {
        <HashOf<TransactionEntrypoint> as norito::json::JsonObjectKeyOwned>::from_json_key_text(
            value,
        )
        .map_err(|error| invalid("filter", format!("invalid transaction_hash: {error}")))
    } else {
        value
            .parse()
            .map_err(|error| invalid("filter", format!("invalid transaction_hash: {error}")))
    }
}

/// Compare hash identities in the same canonical spelling as the serialized rows.
/// This changes only equality/membership hash operands, not Boolean structure,
/// ordered text comparisons, projection, authorization or the cursor digest.
fn normalize_instruction_hash_identities(expr: &mut FilterExpr) -> Result<(), Error> {
    fn operand(value: &mut Value) -> Result<(), Error> {
        if let Value::String(text) = value {
            let hash = instruction_hash_selector(text)?;
            *value = norito::json::to_value(&hash)
                .map_err(|error| invalid("filter", error.to_string()))?;
        }
        Ok(())
    }
    match expr {
        FilterExpr::And(children) | FilterExpr::Or(children) => {
            for child in children {
                normalize_instruction_hash_identities(child)?;
            }
        }
        FilterExpr::Not(child) => normalize_instruction_hash_identities(child)?,
        FilterExpr::Eq(field, value) | FilterExpr::Ne(field, value)
            if field.as_str() == "transaction_hash" =>
        {
            operand(value)?
        }
        FilterExpr::In(field, values) | FilterExpr::Nin(field, values)
            if field.as_str() == "transaction_hash" =>
        {
            for value in values {
                operand(value)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Synthetic selectors that use maintained indexes or committed instruction semantics.
/// They are equality-only conjuncts; ordinary DTO fields accept the complete filter AST.
fn synthetic_fields(spec: &CollectionSpec) -> &'static [&'static str] {
    match spec.id {
        "explorer_accounts" => &["domain", "with_asset"],
        "explorer_nfts" | "explorer_rwas" => &["domain"],
        "explorer_transactions" | "explorer_transactions_latest" => &["asset_id"],
        "explorer_instructions" | "explorer_instructions_latest" => &["account", "asset_id"],
        _ => &[],
    }
}

fn extract_selectors(
    expr: FilterExpr,
    names: &[&str],
    selectors: &mut BTreeMap<String, String>,
) -> Result<Option<FilterExpr>, Error> {
    fn contains(expr: &FilterExpr, names: &[&str]) -> bool {
        match expr {
            FilterExpr::And(children) | FilterExpr::Or(children) => {
                children.iter().any(|expr| contains(expr, names))
            }
            FilterExpr::Not(expr) => contains(expr, names),
            expr => expr
                .field()
                .is_some_and(|field| names.contains(&field.as_str())),
        }
    }

    if let FilterExpr::And(children) = expr {
        let children = children
            .into_iter()
            .map(|expr| extract_selectors(expr, names, selectors))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        return Ok((!children.is_empty()).then_some(FilterExpr::And(children)));
    }
    if let FilterExpr::Eq(ref field, Value::String(ref value)) = expr
        && names.contains(&field.as_str())
    {
        if selectors.insert(field.0.clone(), value.clone()).is_some() {
            return Err(invalid(
                "filter",
                format!("synthetic selector `{field}` may appear only once"),
            ));
        }
        return Ok(None);
    }

    if contains(&expr, names) {
        return Err(invalid(
            "filter",
            format!(
                "synthetic selectors {} require one string equality in the top-level conjunction",
                names.join(", ")
            ),
        ));
    }
    Ok(Some(expr))
}

struct ScanQuery {
    spec: &'static CollectionSpec,
    rows: ListQuery,
    selectors: BTreeMap<String, String>,
    native: explorer::ExplorerCursorQuery,
    digest: [u8; 32],
    limits: Limits,
}

impl ScanQuery {
    fn new(
        spec: &'static CollectionSpec,
        query: ListQuery,
        visibility: [u8; 32],
        limits: Limits,
    ) -> Result<Self, Error> {
        query.validate().map_err(CollectionError::from)?;
        for (unsupported, present) in [
            ("sort", !query.sort.is_empty()),
            ("aggregate", query.aggregate.is_some()),
            ("include_total", query.include_total),
        ] {
            if present {
                return Err(invalid(
                    unsupported,
                    "bounded Explorer feeds support filter, select, limit and cursor; full-scan controls are unavailable",
                ));
            }
        }
        let filter = query
            .filter
            .as_ref()
            .map(|filter| limits.bytes.key(filter))
            .transpose()?
            .unwrap_or_default();
        let scope_bytes = b"iroha-explorer-list-query-v1\0"
            .len()
            .checked_add(spec.id.len())
            .and_then(|n| n.checked_add(1 + 32))
            .and_then(|n| n.checked_add(filter.len()))
            .ok_or_else(|| collections::memory::capacity("Explorer query digest"))?;
        collections::memory::ensure(
            collections::memory::add(scope_bytes, filter.capacity())?,
            limits.bytes.scratch_bytes,
            "Explorer query digest",
        )?;
        let mut scope = collections::memory::vector::<u8>(
            scope_bytes,
            limits.bytes.scratch_bytes,
            "Explorer query digest",
        )?;
        scope.extend_from_slice(b"iroha-explorer-list-query-v1\0");
        scope.extend_from_slice(spec.id.as_bytes());
        scope.push(0);
        scope.extend_from_slice(&visibility);
        scope.extend_from_slice(filter.as_bytes());
        let digest = *iroha_crypto::Hash::new(scope).as_ref();
        drop(filter);
        let native_cursor = query
            .cursor
            .as_deref()
            .map(|token| Self::unwrap_cursor(spec.tag, &digest, token))
            .transpose()?;
        let mut rows = query;
        rows.cursor = None;
        let mut selectors = BTreeMap::new();
        rows.filter = rows
            .filter
            .take()
            .map(|expr| extract_selectors(expr, synthetic_fields(spec), &mut selectors))
            .transpose()?
            .flatten();
        if matches!(
            spec.id,
            "explorer_instructions" | "explorer_instructions_latest"
        ) && let Some(filter) = rows.filter.as_mut()
        {
            normalize_instruction_hash_identities(filter)?;
        }
        let plan = prepare(spec, "", &rows, &limits)?;
        let native = explorer::ExplorerCursorQuery {
            cursor: native_cursor,
            limit: u32::try_from(plan.limit()).expect("bounded limit"),
        };
        Ok(Self {
            spec,
            rows,
            selectors,
            native,
            digest,
            limits,
        })
    }

    fn unwrap_cursor(tag: u8, digest: &[u8; 32], token: &str) -> Result<String, Error> {
        let fail = || {
            invalid(
                "cursor",
                "cursor must come from this Explorer collection with the same filter and authorization scope",
            )
        };
        if token.len() > CURSOR_MAX_BYTES {
            return Err(fail());
        }
        let bytes = URL_SAFE_NO_PAD.decode(token).map_err(|_| fail())?;
        if bytes.len() <= 37
            || &bytes[..4] != b"IEL1"
            || bytes[4] != tag
            || &bytes[5..37] != digest
            || URL_SAFE_NO_PAD.encode(&bytes) != token
        {
            return Err(fail());
        }
        String::from_utf8(bytes[37..].to_vec()).map_err(|_| fail())
    }

    fn wrap_cursor(&self, native: &str, scratch_bytes: usize) -> Result<String, Error> {
        let frame_bytes = 37usize
            .checked_add(native.len())
            .ok_or_else(|| collections::memory::capacity("Explorer cursor"))?;
        let encoded_bytes = base64::encoded_len(frame_bytes, false)
            .ok_or_else(|| collections::memory::capacity("Explorer cursor"))?;
        if encoded_bytes > CURSOR_MAX_BYTES {
            return Err(invalid(
                "cursor",
                "Explorer scan position exceeds the cursor bound",
            ));
        }
        collections::memory::ensure(
            collections::memory::add(frame_bytes, encoded_bytes)?,
            scratch_bytes,
            "Explorer cursor frame and encoding",
        )?;
        let mut bytes =
            collections::memory::vector::<u8>(frame_bytes, scratch_bytes, "Explorer cursor")?;
        bytes.extend_from_slice(b"IEL1");
        bytes.push(self.spec.tag);
        bytes.extend_from_slice(&self.digest);
        bytes.extend_from_slice(native.as_bytes());
        let mut encoded = collections::memory::vector::<u8>(
            encoded_bytes,
            scratch_bytes - frame_bytes,
            "Explorer cursor encoding",
        )?;
        encoded.resize(encoded_bytes, 0);
        URL_SAFE_NO_PAD
            .encode_slice(&bytes, &mut encoded)
            .map_err(|_| collections::memory::capacity("Explorer cursor"))?;
        String::from_utf8(encoded)
            .map_err(|_| collections::memory::capacity("Explorer cursor").into())
    }

    /// Decode the native page into the rows [`Self::page`] retains.
    ///
    /// The page holds up to `limit` rows, so its graph is bounded by the retained-page phase
    /// rather than by one source row's ceiling; a single field still fits one row's. A
    /// refusal is this owner's capacity limit, never an invalid client query, so the routed
    /// read can serve the page again with a larger owner.
    fn decode_scan(&self, bytes: &[u8]) -> Result<Value, Error> {
        let policy = self.limits.bytes;
        let decode_limits = norito::DecodeLimits::new(
            policy.source_frame_bytes,
            policy.row_bytes,
            policy.retained_bytes,
            policy.retained_bytes,
            norito::core::MAX_VALUE_NESTING_DEPTH,
        );
        norito::json::preflight_slice(
            bytes,
            norito::json::JsonPreflightLimits::from_decode_limits(
                policy.source_frame_bytes,
                decode_limits,
            ),
        )
        .map_err(|_| collections::memory::capacity("Explorer scan graph"))?;
        let (scan, usage) = norito::core::with_decode_limits_measured(decode_limits, || {
            norito::json::from_slice::<Value>(bytes)
        });
        let scan = scan.map_err(|_| collections::memory::capacity("Explorer scan graph"))?;
        collections::memory::ensure(
            usage.total_allocated_bytes(),
            policy.retained_bytes,
            "Explorer scan graph",
        )?;
        Ok(scan)
    }

    fn page(&self, scan: Value) -> Result<RowPage, Error> {
        let plan = prepare(self.spec, "", &self.rows, &self.limits)?;
        let Value::Object(mut scan) = scan else {
            return Err(invalid("query", "Explorer scan must be an object"));
        };
        let cursor = scan
            .get("pagination")
            .and_then(|meta| meta.get("next_cursor"));
        let next_cursor = match cursor {
            Some(Value::Null) => None,
            Some(Value::String(token)) if !token.is_empty() => {
                Some(self.wrap_cursor(token, plan.runtime_bytes().scratch_bytes)?)
            }
            _ => {
                return Err(invalid(
                    "query",
                    "Explorer scan did not produce a continuation boundary",
                ));
            }
        };
        let Some(Value::Array(source)) = scan.remove("items") else {
            return Err(invalid("query", "Explorer scan did not produce rows"));
        };
        let cursor_bytes = next_cursor.as_ref().map_or(0, String::capacity);
        let scratch = plan
            .runtime_bytes()
            .scratch_bytes
            .checked_sub(cursor_bytes)
            .ok_or_else(|| collections::memory::capacity("Explorer retained cursor"))?;
        let mut items =
            collections::memory::vector::<Map>(source.len(), scratch, "Explorer projection slots")?;
        let mut retained = collections::memory::slots::<Map>(items.capacity())?;
        for item in source {
            let Value::Object(row) = item else {
                return Err(invalid("query", "Explorer scan row must be an object"));
            };
            if plan.matches(&row) {
                retained =
                    collections::memory::add(retained, collections::memory::map_heap_bytes(&row)?)?;
                collections::memory::ensure(
                    retained,
                    self.limits.bytes.retained_bytes,
                    "Explorer retained page",
                )?;
                items.push(row);
            }
        }
        Ok(plan.project(RowPage {
            items,
            next_cursor,
            total: None,
        })?)
    }
}

pub async fn get(
    State(app): State<SharedAppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
) -> Result<Response, Error> {
    let caller =
        torii_visibility_account_from_headers(&app, &headers, &method, &uri, &[], "v1/explorer")
            .await?;
    let query = list_query_from_query_string(uri.query())?;
    execute(&app, &headers, remote.ip(), &uri, caller, query).await
}

pub async fn post(
    State(app): State<SharedAppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    body: axum::body::Bytes,
) -> Result<Response, Error> {
    let caller = torii_visibility_account_from_headers(
        &app,
        &headers,
        &method,
        &uri,
        body.as_ref(),
        "v1/explorer/query",
    )
    .await?;
    let plan = match torii_routed_read_request_decode_plan(&app) {
        Ok(plan) => plan,
        Err(response) => return Ok(response),
    };
    let value =
        match decode_torii_proxy_json_body::<Value>(plan, body.as_ref(), "Explorer list query") {
            Ok(value) => value,
            Err(response) => return Ok(response),
        };
    execute(
        &app,
        &headers,
        remote.ip(),
        &uri,
        caller,
        list_query_from_json(value)?,
    )
    .await
}

async fn execute(
    app: &SharedAppState,
    headers: &HeaderMap,
    remote: std::net::IpAddr,
    uri: &Uri,
    caller: ToriiAccountReadVisibility,
    mut query: ListQuery,
) -> Result<Response, Error> {
    let spec =
        specification(uri.path()).ok_or_else(|| invalid("query", "unknown Explorer collection"))?;
    let visibility = caller.dataspace_visibility(app.as_ref());
    if let Some(filter) = query.filter.as_mut() {
        let fields: &[&str] = match spec.id {
            "explorer_accounts" => &["id"],
            "explorer_domains"
            | "explorer_asset_definitions"
            | "explorer_nfts"
            | "explorer_rwas" => &["owned_by"],
            "explorer_assets" => &["account_id"],
            "explorer_transactions" | "explorer_transactions_latest" => &["authority"],
            "explorer_instructions" | "explorer_instructions_latest" => &["authority", "account"],
            _ => &[],
        };
        for field in fields {
            routing::canonicalize_filter_account_literals(
                filter,
                field,
                Some(&app.state),
                &app.telemetry_handle(),
                "/v1/explorer?filter",
            )
            .map_err(account_filter_error)?;
        }
    }
    let mut query_limits = limits(spec);
    query_limits.bytes = collections::memory::BytePolicy::for_admitted_read(
        current_routed_read_memory_envelope(app)
            .map_err(|_| collections::memory::capacity("working set"))?,
        app.torii_proxy_max_response_bytes,
    );
    let query = ScanQuery::new(
        spec,
        query,
        visibility.visible_route_set_digest(),
        query_limits,
    )?;
    if !limits::is_allowed_by_cidr(headers, Some(remote), &app.api_rate_limit_bypass_nets) {
        let cost = routing::app_query_limits().rate_limit_cost(u64::from(query.native.limit));
        check_access_enforced_with_cost(app, headers, Some(remote), spec.id, true, cost).await?;
    }
    let account = |name: &str| {
        query
            .selectors
            .get(name)
            .map(|value| parse_account_id_for_endpoint(app, value, "/v1/explorer?filter"))
            .transpose()
    };
    let domain = query
        .selectors
        .get("domain")
        .map(|value| parse_domain_id(value))
        .transpose()?;
    let asset = query
        .selectors
        .get("asset_id")
        .map(|value| parse_asset_id(value))
        .transpose()?;
    let block = conjunctive_equality(query.rows.filter.as_ref(), "block").and_then(|value| {
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
    });
    let transaction_hash = conjunctive_equality(query.rows.filter.as_ref(), "transaction_hash")
        .and_then(Value::as_str)
        .map(instruction_hash_selector)
        .transpose()?;
    let admission = acquire_query_admission(app.as_ref(), true).await?;
    let state = app.state.clone();
    let telemetry = app.telemetry.clone();
    let native = query.native.clone();
    let response = match spec.id {
        "explorer_accounts" => {
            routing::handle_v1_explorer_accounts_admitted(
                state,
                visibility,
                native,
                domain,
                query
                    .selectors
                    .get("with_asset")
                    .map(|value| parse_asset_definition_id(app, value))
                    .transpose()?,
                admission,
            )
            .await?
        }
        "explorer_domains" => {
            routing::handle_v1_explorer_domains_admitted(state, visibility, native, None, admission)
                .await?
        }
        "explorer_asset_definitions" => {
            routing::handle_v1_explorer_asset_definitions_admitted(
                state, visibility, native, None, None, admission,
            )
            .await?
        }
        "explorer_assets" => {
            routing::handle_v1_explorer_assets_admitted(
                state, visibility, native, None, None, None, admission,
            )
            .await?
        }
        "explorer_nfts" => {
            routing::handle_v1_explorer_nfts_admitted(
                state, visibility, native, None, domain, admission,
            )
            .await?
        }
        "explorer_rwas" => {
            routing::handle_v1_explorer_rwas_admitted(
                state, visibility, native, None, domain, admission,
            )
            .await?
        }
        "explorer_blocks" => {
            routing::handle_v1_explorer_blocks_admitted(
                state,
                telemetry,
                visibility,
                native,
                (
                    block_feed_heights(&query),
                    Arc::clone(&app.explorer_block_summaries),
                ),
                admission,
            )
            .await?
        }
        "explorer_transactions" => {
            routing::handle_v1_explorer_transactions_admitted(
                state,
                telemetry,
                visibility,
                native,
                (None, block, asset),
                admission,
            )
            .await?
        }
        "explorer_transactions_latest" => {
            routing::handle_v1_explorer_transactions_latest_admitted(
                state,
                telemetry,
                visibility,
                native,
                (None, block, asset),
                admission,
            )
            .await?
        }
        "explorer_instructions" | "explorer_instructions_latest" => {
            let filters = routing::ExplorerInstructionQuery {
                account: account("account")?,
                authority: None,
                transaction_hash,
                block,
                kind: None,
                asset_id: asset,
            };
            if spec.id == "explorer_instructions" {
                routing::handle_v1_explorer_instructions_admitted(
                    state, telemetry, visibility, native, filters, admission,
                )
                .await?
            } else {
                routing::handle_v1_explorer_instructions_latest_admitted(
                    state, telemetry, visibility, native, filters, admission,
                )
                .await?
            }
        }
        _ => unreachable!("closed Explorer collection table"),
    };
    if response.status() != StatusCode::OK {
        return Ok(response);
    }
    // The page is rebuilt below; this header belongs to the page and must survive that.
    let history_start = response
        .headers()
        .get(routing::collection_sources::HISTORY_START_HEADER)
        .cloned();
    let bytes = axum::body::to_bytes(response.into_body(), query.limits.bytes.source_frame_bytes)
        .await
        .map_err(|error| invalid("query", error.to_string()))?;
    let admission = acquire_query_admission(app.as_ref(), true).await?;
    routing::run_admitted_blocking(admission, "Explorer projection worker failed", move || {
        let scan = query.decode_scan(&bytes)?;
        let mut page =
            routing::collection_sources::row_page_response(query.page(scan)?, query.limits.bytes)?;
        if let Some(start) = history_start {
            page.headers_mut()
                .insert(routing::collection_sources::HISTORY_START_HEADER, start);
        }
        Ok(page)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_torii_shared::list_query::{FieldPath, field};

    #[tokio::test]
    async fn account_filter_error_retains_canonical_literal_diagnostic() {
        let mut dotted = iroha_test_samples::ALICE_ID.to_string();
        dotted.insert(4, '.');
        let reason = iroha_data_model::account::AccountId::parse_encoded(&dotted)
            .expect_err("dotted account literal must fail")
            .code_str();
        let mut filter = FilterExpr::parse(&format!(r#"authority == "{dotted}""#))
            .expect("valid textual filter grammar");
        let error = routing::canonicalize_filter_account_literals(
            &mut filter,
            "authority",
            None,
            &routing::MaybeTelemetry::disabled(),
            "/v1/explorer?filter",
        )
        .map_err(account_filter_error)
        .expect_err("noncanonical authority must fail");
        let response = utils::with_current_response_format(utils::ResponseFormat::Json, async {
            error.into_response()
        })
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(response.into_body(), 4_096)
            .await
            .expect("bounded diagnostic body");
        let payload: Value = norito::json::from_slice(&body).expect("diagnostic JSON");
        assert_eq!(payload["code"].as_str(), Some("invalid_filter"));
        assert_eq!(payload["details"]["field"].as_str(), Some("filter"));
        assert!(payload["message"].as_str().unwrap().contains(reason));
    }

    #[tokio::test]
    async fn account_filter_error_preserves_internal_failure_and_redaction() {
        let private_detail = "private backend path must remain server-side";
        let error = account_filter_error(Error::Query(
            iroha_data_model::ValidationFail::InternalError(private_detail.to_owned()),
        ));
        assert!(matches!(
            &error,
            Error::Query(iroha_data_model::ValidationFail::InternalError(detail))
                if detail == private_detail
        ));
        let response = utils::with_current_response_format(utils::ResponseFormat::Json, async {
            error.into_response()
        })
        .await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = axum::body::to_bytes(response.into_body(), 4_096)
            .await
            .expect("bounded redacted body");
        let payload: Value = norito::json::from_slice(&body).expect("redacted JSON");
        assert_eq!(payload["code"].as_str(), Some("internal_server_error"));
        assert!(!std::str::from_utf8(&body).unwrap().contains(private_detail));
    }

    fn standalone_scan(
        spec: &'static CollectionSpec,
        query: ListQuery,
        visibility: [u8; 32],
    ) -> Result<ScanQuery, Error> {
        ScanQuery::new(spec, query, visibility, limits(spec))
    }

    #[tokio::test]
    async fn exhausted_block_feed_preserves_public_projection_and_unread_cursor() {
        use crate::history_producer::HistoryProducerOwner;
        use iroha_core::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};
        use std::num::NonZeroUsize;

        let envelope = QueryFanoutMemoryEnvelope::for_body_admission(48_000_000).unwrap();
        let owner = || {
            let semaphore = Arc::new(tokio::sync::Semaphore::new(1));
            let reservation = QueryFanoutMemoryReservation::from_admitted_fanout(
                semaphore.try_acquire_owned().unwrap(),
                envelope,
                7,
            )
            .unwrap();
            HistoryProducerOwner::from_reservation(&reservation).unwrap()
        };
        let mut limits = limits(&BLOCKS);
        limits.bytes =
            collections::memory::BytePolicy::for_admitted_read(envelope, envelope.route_body_bytes);
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(iroha_core::state::World::new(), 1_000))
                .unwrap();
        chain.commit(Vec::new());
        let state = Arc::clone(chain.state());
        let measured = owner();
        measured
            .scope(|| {
                state.read_canonical_history_block(
                    NonZeroUsize::new(2).unwrap(),
                    &measured.canonical_history_budget(),
                )
            })
            .unwrap();
        let first =
            usize::try_from(measured.allocation_context().consumed_allocated_bytes()).unwrap();
        measured
            .scope(|| {
                state.read_canonical_history_block(
                    NonZeroUsize::MIN,
                    &measured.canonical_history_budget(),
                )
            })
            .unwrap();
        let second = usize::try_from(measured.allocation_context().consumed_allocated_bytes())
            .unwrap()
            - first;
        assert!(first > 0 && second > 0);

        let visibility = routing::DataspaceReadVisibility::all_for_tests();
        let summaries = crate::explorer_history::ExplorerBlockSummaryCache::new(16);
        let mut input = ListQuery::new().limit(100).select([
            FieldPath::from("height"),
            FieldPath::from("transactions_total"),
        ]);
        for expected_height in [2, 1] {
            let query = ScanQuery::new(
                &BLOCKS,
                input.clone(),
                visibility.visible_route_set_digest(),
                limits,
            )
            .unwrap();
            if expected_height == 1 {
                assert!(query.native.cursor.is_some());
                assert_ne!(query.native.cursor.as_deref(), input.cursor.as_deref());
            }
            let request = owner();
            // The source and the public adapter spend one cumulative grant. The
            // source reserve must cover every downstream phase, not just native JSON.
            let policy = query.limits.bytes;
            let output_reserve = policy.source_frame_bytes
                + policy.retained_bytes
                + policy.scratch_bytes
                + policy.response_bytes
                + explorer::EXPLORER_HISTORY_RESPONSE_METADATA_BYTES;
            assert_eq!(request.block_feed_output_reserve().unwrap(), output_reserve);
            if expected_height == 2 {
                let selected =
                    std::alloc::Layout::array::<crate::explorer_history::HistoryBlockRow>(100)
                        .unwrap()
                        .size();
                let source = first + second / 2;
                let burn = request.allocation_limit_for_test() - output_reserve - selected - source;
                request
                    .scope(|| norito::core::reserve_decode_allocation(burn))
                    .unwrap();
            }
            let response = request
                .physical_scope(|| {
                    routing::handle_v1_explorer_blocks_sync(
                        &state,
                        &routing::MaybeTelemetry::disabled(),
                        &visibility,
                        &query.native,
                        (block_feed_heights(&query), &summaries),
                    )
                })
                .expect("a spent source budget still produces its native page");
            let bytes = axum::body::to_bytes(response.into_body(), policy.source_frame_bytes)
                .await
                .unwrap();
            let before_projection = request.allocation_context().consumed_allocated_bytes();
            // Run the same complete public adapter as execute, retaining the exact
            // original owner after its partially decoded next block was refused.
            let response = request
                .scope(|| {
                    let scan = query.decode_scan(&bytes)?;
                    routing::collection_sources::row_page_response(query.page(scan)?, policy)
                })
                .expect("the original owner retains room for public projection and JSON");
            assert_eq!(response.status(), StatusCode::OK);
            assert!(request.allocation_context().consumed_allocated_bytes() > before_projection);
            assert!(
                request.allocation_context().consumed_allocated_bytes()
                    <= request.allocation_limit_for_test() as u64
            );
            let bytes = axum::body::to_bytes(response.into_body(), policy.response_bytes)
                .await
                .unwrap();
            let payload: Value = norito::json::from_slice(&bytes).unwrap();
            let items = payload.get("items").and_then(Value::as_array).unwrap();
            assert_eq!(items.len(), 1);
            let row = items[0].as_object().unwrap();
            assert_eq!(row.len(), 2, "the public projection is applied");
            assert_eq!(
                row.get("height").and_then(Value::as_u64),
                Some(expected_height)
            );
            assert!(
                row.get("transactions_total")
                    .and_then(Value::as_u64)
                    .is_some()
            );
            input.cursor = payload
                .get("next_cursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            assert_eq!(input.cursor.is_some(), expected_height == 2);
        }
    }

    /// What one block-feed read observed: the public page and its owner's refusal signal.
    #[derive(Debug)]
    struct ServedBlockFeed {
        heights: Vec<u64>,
        next_cursor: Option<String>,
        /// The admitted owner was marked as refused by one of its own limits.
        owner_refused: bool,
        /// The routed-read admission would serve this response again with a larger owner.
        retried_with_a_larger_owner: bool,
    }

    /// Serve one `/v1/explorer/blocks` read exactly as `execute` does — the native source
    /// page, then the complete public adapter — under one freshly admitted owner. With
    /// `source_bytes`, the owner is left exactly that much room for source decoding.
    async fn serve_block_feed(
        state: &Arc<iroha_core::state::State>,
        input: &ListQuery,
        source_bytes: Option<usize>,
    ) -> Result<ServedBlockFeed, Error> {
        use crate::history_producer::HistoryProducerOwner;

        let envelope = QueryFanoutMemoryEnvelope::for_body_admission(48_000_000).unwrap();
        let reservation = QueryFanoutMemoryReservation::from_admitted_fanout(
            Arc::new(tokio::sync::Semaphore::new(1))
                .try_acquire_owned()
                .unwrap(),
            envelope,
            7,
        )
        .unwrap();
        let request = HistoryProducerOwner::from_reservation(&reservation).unwrap();
        let mut limits = limits(&BLOCKS);
        limits.bytes =
            collections::memory::BytePolicy::for_admitted_read(envelope, envelope.route_body_bytes);
        let visibility = routing::DataspaceReadVisibility::all_for_tests();
        let query = ScanQuery::new(
            &BLOCKS,
            input.clone(),
            visibility.visible_route_set_digest(),
            limits,
        )?;
        let policy = query.limits.bytes;
        if let Some(source_bytes) = source_bytes {
            let selected = std::alloc::Layout::array::<crate::explorer_history::HistoryBlockRow>(
                usize::try_from(query.native.limit).unwrap(),
            )
            .unwrap()
            .size();
            let burn = request.allocation_limit_for_test()
                - request.block_feed_output_reserve().unwrap()
                - selected
                - source_bytes;
            request
                .scope(|| norito::core::reserve_decode_allocation(burn))
                .unwrap();
        }
        // Every page reads cold: a warm summary would hide the source refusal under test.
        let summaries = crate::explorer_history::ExplorerBlockSummaryCache::new(16);
        let native = request.physical_scope(|| {
            routing::handle_v1_explorer_blocks_sync(
                state,
                &routing::MaybeTelemetry::disabled(),
                &visibility,
                &query.native,
                (block_feed_heights(&query), &summaries),
            )
        })?;
        let bytes = axum::body::to_bytes(native.into_body(), policy.source_frame_bytes)
            .await
            .unwrap();
        let response = request.scope(|| {
            let scan = query.decode_scan(&bytes)?;
            routing::collection_sources::row_page_response(query.page(scan)?, policy)
        })?;
        assert_eq!(response.status(), StatusCode::OK);
        // The signal is read where the routed-read admission reads it: from the request's
        // reservation, after the successful public response exists.
        let owner_refused = reservation.owner_limit_refused();
        let retried_with_a_larger_owner =
            crate::app_routed_read_owner_refused(&response, &reservation);
        let bytes = axum::body::to_bytes(response.into_body(), policy.response_bytes)
            .await
            .unwrap();
        let payload: Value = norito::json::from_slice(&bytes).unwrap();
        Ok(ServedBlockFeed {
            heights: payload["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["height"].as_u64().unwrap())
                .collect(),
            next_cursor: payload["next_cursor"].as_str().map(str::to_owned),
            owner_refused,
            retried_with_a_larger_owner,
        })
    }

    #[tokio::test]
    async fn partial_block_feed_pages_keep_the_owner_refusal_through_public_projection() {
        use crate::history_producer::HistoryProducerOwner;
        use iroha_core::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};
        use std::num::NonZeroUsize;

        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(iroha_core::state::World::new(), 1_000))
                .unwrap();
        chain.commit(Vec::new());
        chain.commit(Vec::new());
        let state = Arc::clone(chain.state());
        // Source bytes each canonical body costs, newest first: heights 3, 2, 1.
        let measured = HistoryProducerOwner::for_test();
        let mut spent = 0_usize;
        let cost: Vec<usize> = [3, 2, 1]
            .into_iter()
            .map(|height| {
                measured
                    .scope(|| {
                        state.read_canonical_history_block(
                            NonZeroUsize::new(height).unwrap(),
                            &measured.canonical_history_budget(),
                        )
                    })
                    .unwrap();
                let total =
                    usize::try_from(measured.allocation_context().consumed_allocated_bytes())
                        .unwrap();
                let block = total - spent;
                spent = total;
                assert!(block > 0, "height {height} decodes a canonical body");
                block
            })
            .collect();

        let request = ListQuery::new().limit(100);
        // An ample owner serves the complete page and reports no refusal: nothing to retry.
        let complete = serve_block_feed(&state, &request, None).await.unwrap();
        assert_eq!(complete.heights, [3, 2, 1]);
        assert_eq!(complete.next_cursor, None);
        assert!(!complete.owner_refused && !complete.retried_with_a_larger_owner);

        // An owner whose source budget ends inside height 2 still answers 200 with the
        // row it read and a continuation at the unread height. The original refusal stays
        // on that owner through native paging and the public projection, so adaptive
        // admission releases it and serves the read again with a larger owner instead of
        // returning the short page.
        let partial = serve_block_feed(&state, &request, Some(cost[0] + cost[1] / 2))
            .await
            .unwrap();
        assert_eq!(partial.heights, [3]);
        let unread = partial
            .next_cursor
            .clone()
            .expect("continuation at height 2");
        assert!(
            partial.owner_refused,
            "a successful partial page keeps the refusal"
        );
        assert!(partial.retried_with_a_larger_owner);

        // The continuation is an ordinary read: with the same small owner it is partial
        // again and asks for growth again; with a larger owner it completes silently.
        let continued = request.clone().cursor(unread);
        let partial_again = serve_block_feed(&state, &continued, Some(cost[1] + cost[2] / 2))
            .await
            .unwrap();
        assert_eq!(partial_again.heights, [2]);
        assert!(partial_again.next_cursor.is_some());
        assert!(partial_again.owner_refused && partial_again.retried_with_a_larger_owner);
        let finished = serve_block_feed(&state, &continued, None).await.unwrap();
        assert_eq!(finished.heights, [2, 1]);
        assert_eq!(finished.next_cursor, None);
        assert!(!finished.owner_refused && !finished.retried_with_a_larger_owner);

        // A first block larger than a full page's source share is a one-row page whose
        // continuation passes it. The owner is marked, so a larger one is tried first.
        let large = serve_block_feed(&state, &request, Some(cost[0] / 2))
            .await
            .expect("the first row borrows the unused output reserve");
        assert_eq!(large.heights, [3]);
        assert!(large.owner_refused && large.retried_with_a_larger_owner);
        let passed = serve_block_feed(
            &state,
            &request
                .clone()
                .cursor(large.next_cursor.expect("continuation at height 2")),
            None,
        )
        .await
        .unwrap();
        assert_eq!(passed.heights, [2, 1]);
    }

    #[tokio::test]
    async fn a_block_walk_by_cursor_passes_a_large_block_in_the_middle_of_the_chain() {
        use crate::history_producer::HistoryProducerOwner;
        use iroha_core::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};
        use iroha_data_model::Registrable as _;
        use std::num::NonZeroUsize;

        let alice = iroha_test_samples::ALICE_ID.clone();
        let account = iroha_data_model::account::Account::new(alice.clone()).build(&alice);
        let world = iroha_core::state::World::with([], [account], []);
        let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1_000)).unwrap();
        chain.commit(Vec::new());
        let large =
            chain.sign(
                &iroha_test_samples::ALICE_KEYPAIR,
                [iroha_data_model::isi::Log::new(
                    iroha_data_model::Level::INFO,
                    "x".repeat(16 * 1024),
                )
                .into()],
                2_500,
            );
        chain.commit(vec![large]);
        chain.commit(Vec::new());
        chain.commit(Vec::new());
        let state = Arc::clone(chain.state());
        let measured = HistoryProducerOwner::for_test();
        measured
            .scope(|| {
                state.read_canonical_history_block(
                    NonZeroUsize::new(3).unwrap(),
                    &measured.canonical_history_budget(),
                )
            })
            .unwrap();
        let cost =
            usize::try_from(measured.allocation_context().consumed_allocated_bytes()).unwrap();

        // A full page's source share is one byte too small for the block at height 3.
        let mut request = ListQuery::new().limit(100);
        let mut heights = Vec::new();
        for _page in 0..5 {
            let page = serve_block_feed(&state, &request, Some(cost - 1))
                .await
                .expect("no block of the chain ends the walk");
            heights.extend(page.heights);
            let Some(cursor) = page.next_cursor else {
                break;
            };
            request = request.cursor(cursor);
        }
        assert_eq!(heights, [5, 4, 3, 2, 1]);
    }

    #[tokio::test]
    async fn partial_block_feed_pages_stay_inside_their_conjunctive_height_range() {
        use crate::history_producer::HistoryProducerOwner;
        use iroha_core::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};
        use std::num::NonZeroUsize;

        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(iroha_core::state::World::new(), 1_000))
                .unwrap();
        for _ in 0..3 {
            chain.commit(Vec::new());
        }
        let state = Arc::clone(chain.state());
        let measured = HistoryProducerOwner::for_test();
        let mut spent = 0_usize;
        let mut cost = |height: usize| {
            measured
                .scope(|| {
                    state.read_canonical_history_block(
                        NonZeroUsize::new(height).unwrap(),
                        &measured.canonical_history_budget(),
                    )
                })
                .unwrap();
            let total =
                usize::try_from(measured.allocation_context().consumed_allocated_bytes()).unwrap();
            let block = total - spent;
            spent = total;
            block
        };
        let (third, second) = (cost(3), cost(2));

        // `height >= 2 and height <= 3` seeks the walk below the tip (height 4) and ends
        // it above genesis; the row filter still decides each row.
        let range = || field("height").gte(2).and(field("height").lte(3));
        let request = ListQuery::new().filter(range()).limit(100);
        let complete = serve_block_feed(&state, &request, None).await.unwrap();
        assert_eq!(complete.heights, [3, 2]);
        assert_eq!(complete.next_cursor, None);

        // A source-budget partial page inside the range continues at its unread height,
        // and that continuation never leaves the range that issued it.
        let partial = serve_block_feed(&state, &request, Some(third + second / 2))
            .await
            .unwrap();
        assert_eq!(partial.heights, [3]);
        assert!(partial.owner_refused);
        let unread = partial.next_cursor.expect("continuation inside the range");
        let finished = serve_block_feed(&state, &request.clone().cursor(unread.clone()), None)
            .await
            .unwrap();
        assert_eq!(
            finished.heights,
            [2],
            "the walk stops at the range's bottom"
        );
        assert_eq!(finished.next_cursor, None);

        // The complete filter decides every row of a partial page too.
        let odd = ListQuery::new()
            .filter(range().and(field("height").ne(3)))
            .limit(100);
        let filtered = serve_block_feed(&state, &odd, Some(third + second / 2))
            .await
            .unwrap();
        assert!(
            filtered.heights.is_empty(),
            "the only row the source budget reached is rejected by the row filter"
        );
        assert!(filtered.next_cursor.is_some() && filtered.owner_refused);

        // A continuation is bound to the bounds that issued it.
        for other in [
            ListQuery::new().limit(100),
            ListQuery::new()
                .filter(field("height").gte(1).and(field("height").lte(3)))
                .limit(100),
        ] {
            assert!(
                serve_block_feed(&state, &other.cursor(unread.clone()), None)
                    .await
                    .is_err()
            );
        }
    }

    const FAUCET_HEX: &str = "38eb3689fb42390f656ac9e1fa0d02451f1f4f1a1b92c1b074f1c2b6761e8631";
    const FAUCET_LITERAL: &str =
        "hash:38EB3689FB42390F656AC9E1FA0D02451F1F4F1A1B92C1B074F1C2B6761E8631#008C";
    const LOG_LITERAL: &str =
        "hash:66BF60AB1C762607F02BBDFC834E2D832243EF413D0C24BBFF8EE3D00A2830DB#DB6C";

    fn instruction_scan_page() -> Value {
        norito::json!({"items":[
            {"transaction_hash":FAUCET_LITERAL,"index":0,"kind":"Transfer","block":8},
            {"transaction_hash":LOG_LITERAL,"index":0,"kind":"Log","block":9}
        ],"pagination":{"next_cursor":"native-next"}})
    }

    #[test]
    fn instruction_hash_identity_matches_canonical_rows_and_preserves_cursor_scope() {
        for spec in [&INSTRUCTIONS, &LATEST_INSTRUCTIONS] {
            for selector in [
                FAUCET_HEX.to_owned(),
                FAUCET_HEX.to_uppercase(),
                format!("0x{FAUCET_HEX}"),
                FAUCET_LITERAL.to_owned(),
            ] {
                let input = ListQuery::new()
                    .filter(
                        field("transaction_hash")
                            .eq(selector)
                            .and(field("block").eq(8)),
                    )
                    .select([FieldPath::from("kind")]);
                let query = standalone_scan(spec, input.clone(), [1; 32]).unwrap();
                let bound = conjunctive_equality(query.rows.filter.as_ref(), "transaction_hash")
                    .and_then(Value::as_str)
                    .unwrap();
                assert_eq!(bound, FAUCET_LITERAL);
                assert_eq!(
                    instruction_hash_selector(bound).unwrap(),
                    FAUCET_HEX.parse().unwrap()
                );
                let page = query.page(instruction_scan_page()).unwrap();
                assert_eq!(
                    page.items,
                    vec![
                        norito::json!({"kind":"Transfer"})
                            .as_object()
                            .unwrap()
                            .clone()
                    ]
                );
                let token = page.next_cursor.unwrap();
                let mut next = input.clone();
                next.cursor = Some(token.clone());
                assert_eq!(
                    standalone_scan(spec, next.clone(), [1; 32])
                        .unwrap()
                        .native
                        .cursor
                        .as_deref(),
                    Some("native-next")
                );
                assert!(standalone_scan(spec, next.clone(), [2; 32]).is_err());
                next.filter = Some(field("transaction_hash").eq(LOG_LITERAL));
                assert!(standalone_scan(spec, next, [1; 32]).is_err());
                let other = if spec.id == INSTRUCTIONS.id {
                    &LATEST_INSTRUCTIONS
                } else {
                    &INSTRUCTIONS
                };
                let mut other_query = input;
                other_query.cursor = Some(token);
                assert!(standalone_scan(other, other_query, [1; 32]).is_err());
            }
        }
    }

    #[test]
    fn instruction_hash_identity_keeps_the_real_committed_log_row() {
        let raw = "66bf60ab1c762607f02bbdfc834e2d832243ef413d0c24bbff8ee3d00a2830db";
        for spec in [&INSTRUCTIONS, &LATEST_INSTRUCTIONS] {
            for selector in [raw, LOG_LITERAL] {
                let query = standalone_scan(
                    spec,
                    ListQuery::new().filter(
                        field("transaction_hash")
                            .eq(selector)
                            .and(field("block").eq(9)),
                    ),
                    [1; 32],
                )
                .unwrap();
                let page = query.page(instruction_scan_page()).unwrap();
                assert_eq!(page.items.len(), 1);
                assert_eq!(
                    page.items[0].get("kind").and_then(Value::as_str),
                    Some("Log")
                );
                assert_eq!(
                    page.items[0]
                        .get("transaction_hash")
                        .and_then(Value::as_str),
                    Some(LOG_LITERAL)
                );
            }
        }
    }

    #[test]
    fn instruction_hash_identity_keeps_boolean_and_membership_semantics() {
        let eq = field("transaction_hash").eq(FAUCET_HEX);
        let cases = [
            (eq.clone().or(field("kind").eq("Log")), 2),
            (FilterExpr::Not(Box::new(eq)), 1),
            (field("transaction_hash").ne(FAUCET_HEX), 1),
            (
                FilterExpr::In(
                    FieldPath::from("transaction_hash"),
                    vec![Value::String(FAUCET_HEX.into())],
                ),
                1,
            ),
            (
                FilterExpr::Nin(
                    FieldPath::from("transaction_hash"),
                    vec![Value::String(FAUCET_HEX.into())],
                ),
                1,
            ),
        ];
        for (filter, count) in cases {
            let query =
                standalone_scan(&INSTRUCTIONS, ListQuery::new().filter(filter), [1; 32]).unwrap();
            assert!(conjunctive_equality(query.rows.filter.as_ref(), "transaction_hash").is_none());
            assert_eq!(
                query.page(instruction_scan_page()).unwrap().items.len(),
                count
            );
        }
    }

    #[test]
    fn instruction_hash_identity_rejects_bad_checksum_marker_and_malformed_operands() {
        for selector in [
            FAUCET_LITERAL.replace("#008C", "#0000"),
            "10".repeat(32),
            "hash:invalid".to_owned(),
            "bad-raw-hash".to_owned(),
        ] {
            for spec in [&INSTRUCTIONS, &LATEST_INSTRUCTIONS] {
                assert!(
                    standalone_scan(
                        spec,
                        ListQuery::new().filter(field("transaction_hash").eq(selector.clone())),
                        [1; 32]
                    )
                    .is_err()
                );
            }
        }
    }

    #[test]
    fn instruction_box_fields_match_the_serialized_frame() {
        let scan = norito::json!({"items":[
            {"transaction_hash":FAUCET_LITERAL,"index":0,"kind":"Transfer","block":8,
             "box":{"wire_id":"iroha.transfer","framed_sha256":"aa","instruction":"AAE="}},
            {"transaction_hash":LOG_LITERAL,"index":0,"kind":"Log","block":9,
             "box":{"wire_id":"iroha.log","framed_sha256":"bb","instruction":"AgM="}}
        ],"pagination":{"next_cursor":null}});
        for spec in [&INSTRUCTIONS, &LATEST_INSTRUCTIONS] {
            let query = standalone_scan(
                spec,
                ListQuery::new()
                    .filter(field("box.wire_id").eq("iroha.log"))
                    .select([
                        FieldPath::from("box.wire_id"),
                        FieldPath::from("box.framed_sha256"),
                        FieldPath::from("box.instruction"),
                    ]),
                [1; 32],
            )
            .expect("instruction box members are row fields");
            let page = query.page(scan.clone()).expect("filtered page");
            assert_eq!(
                page.items,
                vec![
                    norito::json!({"box":{"wire_id":"iroha.log","framed_sha256":"bb","instruction":"AgM="}})
                        .as_object()
                        .unwrap()
                        .clone()
                ]
            );
            for retired in ["box.encoded", "box.json"] {
                assert!(
                    standalone_scan(
                        spec,
                        ListQuery::new().select([FieldPath::from(retired)]),
                        [1; 32]
                    )
                    .is_err(),
                    "{retired} is not serialized"
                );
            }
        }
    }

    #[test]
    fn direct_home_filter_preserves_large_exact_dataspace_identity() {
        let query = standalone_scan(
            &DEFINITIONS,
            ListQuery::new().filter(field("owning_dataspace").eq("4611686018427387905")),
            [1; 32],
        )
        .expect("direct home query");
        let page = query.page(norito::json!({
            "items": [
                {"id":"direct", "owning_domain":null, "owning_dataspace":"4611686018427387905"},
                {"id":"adjacent", "owning_domain":null, "owning_dataspace":"4611686018427387906"},
                {"id":"domain", "owning_domain":"treasury.paynet", "owning_dataspace":null}
            ],
            "pagination":{"next_cursor":null}
        })).expect("filtered definitions");
        assert_eq!(page.items.len(), 1);
        assert_eq!(
            page.items[0].get("id").and_then(Value::as_str),
            Some("direct")
        );
    }

    #[test]
    fn shared_filter_projection_preserves_counters_and_empty_continuations() {
        let query = ListQuery::new()
            .filter(field("owned_assets").gte(2))
            .select([FieldPath::from("id"), FieldPath::from("owned_assets")]);
        let query = standalone_scan(&ACCOUNTS, query, [1; 32]).expect("query");
        let page = query.page(norito::json!({"items":[{"id":"alice","owned_assets":1}],"pagination":{"next_cursor":"native"}})).expect("page");
        assert!(page.items.is_empty());
        let token = page
            .next_cursor
            .expect("continue after an empty filtered page");
        let next = standalone_scan(
            &ACCOUNTS,
            ListQuery {
                cursor: Some(token.clone()),
                select: None,
                ..query.rows.clone()
            },
            [1; 32],
        )
        .expect("projection may change");
        assert_eq!(next.native.cursor.as_deref(), Some("native"));
        assert!(
            standalone_scan(
                &ACCOUNTS,
                ListQuery {
                    cursor: Some(token),
                    ..ListQuery::new()
                },
                [1; 32]
            )
            .is_err()
        );
        let page = query.page(norito::json!({"items":[{"id":"bob","owned_assets":3,"network_prefix":753}],"pagination":{"next_cursor":null}})).expect("page");
        assert_eq!(
            page.items,
            vec![
                norito::json!({"id":"bob","owned_assets":3})
                    .as_object()
                    .unwrap()
                    .clone()
            ]
        );
        assert!(page.next_cursor.is_none());
        assert!(page.total.is_none());
    }

    #[test]
    fn history_status_predicates_preserve_boolean_rows_and_cursor_scope() {
        for (spec, status_field, identity_field) in [
            (&TRANSACTIONS, "status", "hash"),
            (&LATEST_TRANSACTIONS, "status", "hash"),
            (&INSTRUCTIONS, "transaction_status", "transaction_hash"),
            (
                &LATEST_INSTRUCTIONS,
                "transaction_status",
                "transaction_hash",
            ),
        ] {
            let scan = |statuses: &[(&str, u64)], cursor: Option<&str>| {
                let items = statuses
                    .iter()
                    .map(|(status, block)| {
                        let mut row = Map::new();
                        row.insert(identity_field.into(), Value::from(FAUCET_LITERAL));
                        row.insert(status_field.into(), Value::from(*status));
                        row.insert("block".into(), Value::from(*block));
                        row.insert("index".into(), Value::from(0_u64));
                        Value::Object(row)
                    })
                    .collect::<Vec<_>>();
                norito::json!({"items":items,"pagination":{"next_cursor":cursor}})
            };
            let filter = field(status_field).eq("Committed");
            let query = standalone_scan(spec, ListQuery::new().filter(filter.clone()), [1; 32])
                .expect("status predicate");
            assert!(query.selectors.is_empty());
            assert_eq!(query.rows.filter.as_ref(), Some(&filter));
            let empty = query
                .page(scan(&[("Rejected", 7)], Some("native-next")))
                .expect("bounded rejected candidate page");
            assert!(empty.items.is_empty());
            let token = empty
                .next_cursor
                .expect("filtered pages retain their continuation");
            let next = standalone_scan(
                spec,
                ListQuery::new().filter(filter).cursor(token.clone()),
                [1; 32],
            )
            .expect("same status predicate resumes");
            assert_eq!(next.native.cursor.as_deref(), Some("native-next"));
            let page = next
                .page(scan(&[("Committed", 8), ("Rejected", 9)], None))
                .expect("committed rows");
            assert_eq!(page.items.len(), 1);
            assert_eq!(page.items[0][status_field].as_str(), Some("Committed"));
            assert!(page.next_cursor.is_none());
            assert!(
                standalone_scan(
                    spec,
                    ListQuery::new()
                        .filter(field(status_field).eq("Rejected"))
                        .cursor(token),
                    [1; 32]
                )
                .is_err()
            );
            let boolean = field(status_field).eq("Committed").or(field(status_field)
                .ne("Committed")
                .and(field("block").eq(9)));
            let query = standalone_scan(spec, ListQuery::new().filter(boolean), [1; 32])
                .expect("full Boolean status predicate");
            let page = query
                .page(scan(
                    &[("Committed", 8), ("Rejected", 7), ("Rejected", 9)],
                    None,
                ))
                .expect("Boolean rows");
            assert_eq!(page.items.len(), 2);
            assert_eq!(page.items[0][status_field].as_str(), Some("Committed"));
            assert_eq!(page.items[1][status_field].as_str(), Some("Rejected"));
            assert_eq!(page.items[1]["block"].as_u64(), Some(9));
        }
    }

    #[test]
    fn cursor_rejects_different_visibility_collection_and_legacy_position() {
        let query = standalone_scan(&ACCOUNTS, ListQuery::new(), [1; 32]).expect("query");
        let token = query
            .wrap_cursor("native", query.limits.bytes.scratch_bytes)
            .expect("cursor");
        for (spec, scope) in [(&ACCOUNTS, [2; 32]), (&DOMAINS, [1; 32])] {
            assert!(
                standalone_scan(
                    spec,
                    ListQuery {
                        cursor: Some(token.clone()),
                        ..ListQuery::new()
                    },
                    scope
                )
                .is_err()
            );
        }
        assert!(
            standalone_scan(
                &ACCOUNTS,
                ListQuery {
                    cursor: Some("native".into()),
                    ..ListQuery::new()
                },
                [1; 32]
            )
            .is_err()
        );
    }

    #[test]
    fn synthetic_filters_are_explicit_and_never_silently_reinterpreted() {
        let query = ListQuery::new().filter(
            field("domain")
                .eq("wonderland")
                .and(field("owned_assets").gt(1)),
        );
        let query = standalone_scan(&ACCOUNTS, query, [0; 32]).expect("conjunctive selector");
        assert_eq!(
            query.selectors.get("domain").map(String::as_str),
            Some("wonderland")
        );
        for filter in [
            field("domain").ne("wonderland"),
            field("domain").eq("a").or(field("id").eq("b")),
            field("domain").eq("a").and(field("domain").eq("b")),
        ] {
            assert!(standalone_scan(&ACCOUNTS, ListQuery::new().filter(filter), [0; 32]).is_err());
        }
        for query in [
            ListQuery {
                include_total: true,
                ..ListQuery::new()
            },
            ListQuery {
                limit: Some(101),
                ..ListQuery::new()
            },
            ListQuery::new().filter(field("unknown").eq(1)),
        ] {
            assert!(standalone_scan(&ACCOUNTS, query, [0; 32]).is_err());
        }
    }

    #[test]
    fn explorer_cursor_checks_transport_and_scratch_before_allocation() {
        let query = standalone_scan(&ACCOUNTS, ListQuery::new(), [1; 32]).unwrap();
        let frame = 37 + "native".len();
        let encoded = base64::encoded_len(frame, false).unwrap();
        assert!(query.wrap_cursor("native", frame + encoded).is_ok());
        assert!(query.wrap_cursor("native", frame + encoded - 1).is_err());
        assert!(
            query
                .wrap_cursor(&"x".repeat(CURSOR_MAX_BYTES), usize::MAX)
                .is_err()
        );
    }

    #[test]
    fn explorer_projection_enforces_admitted_retained_graph() {
        let mut bounds = limits(&ACCOUNTS);
        bounds.bytes.retained_bytes = 1;
        let query = ScanQuery::new(&ACCOUNTS, ListQuery::new(), [1; 32], bounds).unwrap();
        assert!(
            query
                .page(norito::json!({"items":[{"id":"alice"}],"pagination":{"next_cursor":null}}))
                .is_err()
        );
    }

    #[test]
    fn explorer_scan_beyond_its_owner_is_that_owner_capacity_refusal() {
        // A native page decodes into the rows its projection retains. A full page beyond
        // the smallest routed-read owner must be that owner's capacity refusal, which moves
        // the read to a larger owner; Taira answered a 100-row accounts continuation with a
        // final 400 `invalid_query` instead. Its rows nest six metadata objects, and every
        // decoded object owns a B-tree node, so ~35 KB of JSON outgrew the 256 KiB phase.
        let scan = |unit: usize| {
            let envelope = crate::QueryFanoutMemoryEnvelope::for_body_admission(
                unit * crate::QUERY_FANOUT_PREBODY_UNITS
                    + crate::query_fanout_fixed_overhead_bytes().expect("fixed overhead"),
            )
            .expect("routed-read owner");
            let mut bounds = limits(&ACCOUNTS);
            bounds.bytes = collections::memory::BytePolicy::for_admitted_read(envelope, usize::MAX);
            ScanQuery::new(&ACCOUNTS, ListQuery::new(), [1; 32], bounds).unwrap()
        };
        let rows = (0..100)
            .map(|index| {
                norito::json!({
                    "id": (format!("account-{index:03}")),
                    "metadata": {"asset_transfer_controls": {"controls": [{
                        "asset_definition_id": "7TdbS7ACHkfy1TSW4VwbnMXouos4",
                        "incoming_availability": {"state": "Enabled", "value": null},
                        "limits": [],
                        "outgoing_availability": {"state": "Disabled", "value": null},
                        "usages": []
                    }]}},
                    "network_prefix": 369,
                    "owned_assets": 0,
                    "owned_domains": 0,
                    "owned_nfts": 0
                })
            })
            .collect::<Vec<_>>();
        let page = norito::json::to_json(
            &norito::json!({"items": (rows), "pagination": {"next_cursor": "native-next"}}),
        )
        .unwrap();
        let [smallest, larger] = [
            crate::ROUTED_READ_OWNER_PHASE_UNITS[0],
            crate::ROUTED_READ_OWNER_PHASE_UNITS[1],
        ];
        assert!(page.len() < smallest / 2, "the page frame itself is small");
        match scan(smallest).decode_scan(page.as_bytes()) {
            Err(Error::CollectionQuery(error)) => {
                assert_eq!(error.code, "query_capacity_exceeded");
            }
            other => panic!("expected the owner's capacity refusal, got {other:?}"),
        }
        assert!(scan(larger).decode_scan(page.as_bytes()).is_ok());
    }

    #[test]
    fn only_the_block_feed_accepts_one_thousand_row_pages() {
        let scan = |spec: &'static CollectionSpec, limit: u32| {
            ScanQuery::new(spec, ListQuery::new().limit(limit), [1; 32], limits(spec))
        };
        assert_eq!(
            limits(&BLOCKS).max_limit,
            explorer::ExplorerHistoryCollection::Blocks.max_limit()
        );
        assert_eq!(
            scan(&BLOCKS, 1_000)
                .expect("maximum block page")
                .native
                .limit,
            1_000
        );
        assert!(scan(&BLOCKS, 1_001).is_err());
        for spec in [
            &ACCOUNTS,
            &TRANSACTIONS,
            &LATEST_TRANSACTIONS,
            &INSTRUCTIONS,
        ] {
            assert_eq!(limits(spec).max_limit, explorer::EXPLORER_CURSOR_MAX_LIMIT);
            assert_eq!(scan(spec, 100).expect("maximum page").native.limit, 100);
            assert!(scan(spec, 101).is_err(), "{}", spec.id);
        }
    }

    /// One `/v1/explorer/blocks/query` page served exactly as `execute` serves it under
    /// `envelope`: the native source page, then the complete public adapter, sharing one
    /// summary cache across requests the way the app state does. The flag is the
    /// routed-read admission's retry signal for this attempt: the owner was marked as
    /// refused by its own limit, or the read failed with `query_capacity_exceeded`.
    async fn serve_block_query(
        state: &Arc<iroha_core::state::State>,
        input: &ListQuery,
        envelope: QueryFanoutMemoryEnvelope,
        visibility: &routing::DataspaceReadVisibility,
        summaries: &crate::explorer_history::ExplorerBlockSummaryCache,
    ) -> (Result<(ServedBlockFeed, Vec<Value>), Error>, bool) {
        use crate::history_producer::HistoryProducerOwner;

        let reservation = QueryFanoutMemoryReservation::from_admitted_fanout(
            Arc::new(tokio::sync::Semaphore::new(1))
                .try_acquire_owned()
                .unwrap(),
            envelope,
            7,
        )
        .unwrap();
        let outcome = async {
            let request = HistoryProducerOwner::from_reservation(&reservation).unwrap();
            let mut limits = limits(&BLOCKS);
            limits.bytes = collections::memory::BytePolicy::for_admitted_read(
                envelope,
                envelope.route_body_bytes,
            );
            let query = ScanQuery::new(
                &BLOCKS,
                input.clone(),
                visibility.visible_route_set_digest(),
                limits,
            )?;
            let policy = query.limits.bytes;
            let native = request.physical_scope(|| {
                routing::handle_v1_explorer_blocks_sync(
                    state,
                    &routing::MaybeTelemetry::disabled(),
                    visibility,
                    &query.native,
                    (block_feed_heights(&query), summaries),
                )
            })?;
            let bytes = axum::body::to_bytes(native.into_body(), policy.source_frame_bytes)
                .await
                .unwrap();
            let response = request.scope(|| {
                let scan = query.decode_scan(&bytes)?;
                routing::collection_sources::row_page_response(query.page(scan)?, policy)
            })?;
            assert_eq!(response.status(), StatusCode::OK);
            let retried_with_a_larger_owner =
                crate::app_routed_read_owner_refused(&response, &reservation);
            let bytes = axum::body::to_bytes(response.into_body(), policy.response_bytes)
                .await
                .unwrap();
            let payload: Value = norito::json::from_slice(&bytes).unwrap();
            Ok::<_, Error>((payload, retried_with_a_larger_owner))
        }
        .await;
        let owner_refused = reservation.owner_limit_refused();
        match outcome {
            Err(error) => {
                let capacity = matches!(
                    &error,
                    Error::CollectionQuery(refusal) if refusal.code == "query_capacity_exceeded"
                );
                (Err(error), owner_refused || capacity)
            }
            Ok((payload, retried_with_a_larger_owner)) => {
                let items = payload["items"].as_array().unwrap().clone();
                (
                    Ok(served_page(
                        &payload,
                        items,
                        owner_refused,
                        retried_with_a_larger_owner,
                    )),
                    retried_with_a_larger_owner,
                )
            }
        }
    }

    /// The public page of one served block query.
    fn served_page(
        payload: &Value,
        items: Vec<Value>,
        owner_refused: bool,
        retried_with_a_larger_owner: bool,
    ) -> (ServedBlockFeed, Vec<Value>) {
        (
            ServedBlockFeed {
                heights: items
                    .iter()
                    .map(|row| row["height"].as_u64().unwrap())
                    .collect(),
                next_cursor: payload["next_cursor"].as_str().map(str::to_owned),
                owner_refused,
                retried_with_a_larger_owner,
            },
            items,
        )
    }

    /// Serve one page as routed-read admission does: start with the smallest owner of
    /// the default ladder and move to the next one only when the served page reports a
    /// refusal by its own owner. Returns the page and the ladder step that served it.
    async fn serve_block_query_on_the_ladder(
        state: &Arc<iroha_core::state::State>,
        input: &ListQuery,
        visibility: &routing::DataspaceReadVisibility,
        summaries: &crate::explorer_history::ExplorerBlockSummaryCache,
    ) -> (ServedBlockFeed, Vec<Value>, usize) {
        let ladder = default_owner_ladder();
        for (step, envelope) in ladder.iter().enumerate() {
            let (served, retry) =
                serve_block_query(state, input, *envelope, visibility, summaries).await;
            let last = step + 1 == ladder.len();
            match served {
                _ if retry && !last => {}
                Ok((page, rows)) => return (page, rows, step),
                Err(error) => panic!("owner {step} failed the block query: {error:?}"),
            }
        }
        unreachable!("the last owner always answers")
    }

    /// The default routed-read owner ladder: every phase-unit owner below the default
    /// 48 MB working set, then that working set itself.
    fn default_owner_ladder() -> Vec<QueryFanoutMemoryEnvelope> {
        let configured = usize::try_from(
            iroha_config::parameters::defaults::torii::QUERY_FANOUT_MAX_WORKING_SET_BYTES.0,
        )
        .unwrap();
        let fixed = crate::query_fanout_fixed_overhead_bytes().expect("fixed overhead");
        crate::ROUTED_READ_OWNER_PHASE_UNITS
            .into_iter()
            .map(|unit| unit * crate::QUERY_FANOUT_PREBODY_UNITS + fixed)
            .filter(|working_set| *working_set < configured)
            .chain(std::iter::once(configured))
            .map(|working_set| QueryFanoutMemoryEnvelope::for_body_admission(working_set).unwrap())
            .collect()
    }

    /// Read the whole feed with the dashboard's query, following every continuation.
    async fn read_dashboard_feed(
        state: &Arc<iroha_core::state::State>,
        visibility: &routing::DataspaceReadVisibility,
        summaries: &crate::explorer_history::ExplorerBlockSummaryCache,
    ) -> Vec<(ServedBlockFeed, usize)> {
        let mut input = dashboard_block_query();
        let mut pages = Vec::new();
        loop {
            let (page, rows, step) =
                serve_block_query_on_the_ladder(state, &input, visibility, summaries).await;
            for row in &rows {
                let row = row.as_object().unwrap();
                assert_eq!(
                    row.len(),
                    DASHBOARD_BLOCK_FIELDS.len(),
                    "the projection is applied"
                );
                for field in DASHBOARD_BLOCK_FIELDS {
                    assert!(row.contains_key(field), "{field}");
                }
            }
            let next = page.next_cursor.clone();
            pages.push((page, step));
            match next {
                Some(cursor) => input = dashboard_block_query().cursor(cursor),
                None => return pages,
            }
        }
    }

    /// The fields the Network and Activity dashboards select from the block feed.
    const DASHBOARD_BLOCK_FIELDS: [&str; 5] = [
        "height",
        "hash",
        "created_at",
        "transactions_total",
        "transactions_rejected",
    ];

    /// The dashboard's real block-feed request: its projection at the 1,000-row ceiling.
    fn dashboard_block_query() -> ListQuery {
        ListQuery::new()
            .limit(explorer::EXPLORER_BLOCK_FEED_MAX_LIMIT)
            .select(DASHBOARD_BLOCK_FIELDS.map(FieldPath::from))
    }

    #[tokio::test]
    async fn dashboard_block_pages_cross_the_1001_block_boundary_cold_warm_and_after_appends() {
        use iroha_core::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};

        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(iroha_core::state::World::new(), 1_000))
                .unwrap();
        for _ in 1..1_001 {
            chain.commit(Vec::new());
        }
        let state = Arc::clone(chain.state());
        assert_eq!(state.committed_height(), 1_001);
        let all = routing::DataspaceReadVisibility::all_for_tests();
        let summaries = crate::explorer_history::ExplorerBlockSummaryCache::new(
            crate::explorer_history::EXPLORER_BLOCK_SUMMARY_CACHE_CAPACITY,
        );
        let kura = Arc::clone(chain.kura());
        let body_reads = || kura.canonical_query_reads_for_test().0;
        let covered = |pages: &[(ServedBlockFeed, usize)]| {
            pages
                .iter()
                .flat_map(|(page, _)| page.heights.iter().copied())
                .collect::<Vec<u64>>()
        };

        // Cold: every body is read once. A page may end early when its owner's source
        // budget is spent, and its continuation resumes at the unread height.
        kura.reset_canonical_query_reads_for_test();
        let cold = read_dashboard_feed(&state, &all, &summaries).await;
        assert_eq!(covered(&cold), (1..=1_001).rev().collect::<Vec<u64>>());
        assert_eq!(
            summaries.inserted(),
            1_001,
            "every block was summarized once"
        );
        assert!(body_reads() >= 1_001, "a cold feed reads every body");

        // Warm: the 1,001-block boundary is one full 1,000-row page and one single-row
        // page, served by the default ladder's middle owner without any body read.
        kura.reset_canonical_query_reads_for_test();
        let warm = read_dashboard_feed(&state, &all, &summaries).await;
        let sizes: Vec<usize> = warm.iter().map(|(page, _)| page.heights.len()).collect();
        assert_eq!(sizes, [1_000, 1]);
        assert_eq!(warm[0].0.heights[0], 1_001);
        assert_eq!(warm[1].0.heights, [1]);
        assert!(warm[1].0.next_cursor.is_none());
        assert!(warm.iter().all(|(_, step)| *step <= 1), "steps: {warm:?}");
        assert_eq!(summaries.inserted(), 1_001);
        assert_eq!(body_reads(), 0, "a warm feed reads no block body");

        // The smallest owner refuses the full warm page, so admission moves it up once.
        let smallest = default_owner_ladder()[0];
        let (_, retry) =
            serve_block_query(&state, &dashboard_block_query(), smallest, &all, &summaries).await;
        assert!(
            retry,
            "the smallest owner must refuse or flag a full 1,000-row page"
        );

        // An append changes the journal image, so each earlier row must be read again.
        chain.commit(Vec::new());
        kura.reset_canonical_query_reads_for_test();
        let appended = read_dashboard_feed(&state, &all, &summaries).await;
        assert_eq!(covered(&appended), (1..=1_002).rev().collect::<Vec<u64>>());
        assert_eq!(summaries.inserted(), 2_003);
        assert!(
            body_reads() >= 1_002,
            "the new journal image requires fresh reads"
        );

        // Another reader's visibility never reuses these summaries.
        let restricted = routing::DataspaceReadVisibility::default();
        let other = read_dashboard_feed(&state, &restricted, &summaries).await;
        assert_eq!(covered(&other), (1..=1_002).rev().collect::<Vec<u64>>());
        assert_eq!(
            summaries.inserted(),
            3_005,
            "the restricted reader read its own rows"
        );

        // The block feed's ceiling is 1,000 rows.
        assert!(
            ScanQuery::new(
                &BLOCKS,
                dashboard_block_query().limit(1_001),
                all.visible_route_set_digest(),
                limits(&BLOCKS),
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn a_maximum_block_page_outgrows_the_smallest_owner_and_fits_the_next() {
        use crate::explorer_history::{HistoryBlockRow, HistoryBlockTime, HistoryPage};
        use crate::history_producer::HistoryProducerOwner;
        use iroha_crypto::{Hash, HashOf};

        // The largest native page the block feed produces: 1,000 summaries with every
        // hash present, the longest timestamp text, the largest counters and the
        // longest continuation.
        let hash = |byte| Hash::prehashed([byte; Hash::LENGTH]);
        let items = (0..1_000_u64)
            .map(|index| HistoryBlockRow {
                hash: HashOf::from_untyped_unchecked(hash(0xA1)),
                height: u64::MAX - index,
                created_at: HistoryBlockTime(Some(std::time::Duration::new(
                    1_795_000_000,
                    123_456_789,
                ))),
                prev_block_hash: Some(HashOf::from_untyped_unchecked(hash(0xB2))),
                transactions_hash: Some(HashOf::from_untyped_unchecked(hash(0xC3))),
                transactions_rejected: u32::MAX,
                transactions_total: u32::MAX,
            })
            .collect();
        let native = norito::json::to_json(&HistoryPage {
            pagination: explorer::ExplorerHistoryCursorMeta {
                limit: explorer::EXPLORER_BLOCK_FEED_MAX_LIMIT,
                snapshot_height: u64::MAX,
                snapshot_hash: Some(
                    HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(hash(
                        0xD4,
                    ))
                    .to_string(),
                ),
                next_cursor: Some("A".repeat(explorer::EXPLORER_HISTORY_CURSOR_MAX_ENCODED_BYTES)),
                has_more: true,
            },
            items,
        })
        .unwrap();
        let owner = |unit: usize| {
            crate::QueryFanoutMemoryEnvelope::for_body_admission(
                unit * crate::QUERY_FANOUT_PREBODY_UNITS
                    + crate::query_fanout_fixed_overhead_bytes().expect("fixed overhead"),
            )
            .expect("routed-read owner")
        };
        let scan = |envelope| {
            let mut bounds = limits(&BLOCKS);
            bounds.bytes = collections::memory::BytePolicy::for_admitted_read(envelope, usize::MAX);
            ScanQuery::new(&BLOCKS, ListQuery::new().limit(1_000), [1; 32], bounds).unwrap()
        };

        // The block handler encodes its native page within the owner's source phase, so the
        // smallest owner refuses a maximum page as its own limit and the routed read moves to
        // the next owner; the public adapter refuses that frame the same way.
        let smallest = owner(crate::ROUTED_READ_OWNER_PHASE_UNITS[0]);
        assert!(native.len() > smallest.route_body_bytes);
        match scan(smallest).decode_scan(native.as_bytes()) {
            Err(Error::CollectionQuery(error)) => {
                assert_eq!(error.code, "query_capacity_exceeded");
            }
            other => panic!("expected the owner's capacity refusal, got {other:?}"),
        }

        // The next owner holds the native frame, its decoded scan, the projection and the
        // public JSON of all 1,000 rows without refusing any phase.
        let larger = owner(crate::ROUTED_READ_OWNER_PHASE_UNITS[1]);
        assert!(native.len() <= larger.route_body_bytes);
        let reservation = QueryFanoutMemoryReservation::from_admitted_fanout(
            Arc::new(tokio::sync::Semaphore::new(1))
                .try_acquire_owned()
                .unwrap(),
            larger,
            7,
        )
        .unwrap();
        let request = HistoryProducerOwner::from_reservation(&reservation).unwrap();
        let query = scan(larger);
        let policy = query.limits.bytes;
        let response = request
            .scope(|| {
                let scan = query.decode_scan(native.as_bytes())?;
                routing::collection_sources::row_page_response(query.page(scan)?, policy)
            })
            .expect("the second owner serves a maximum block page");
        assert!(!reservation.owner_limit_refused());
        let bytes = axum::body::to_bytes(response.into_body(), policy.response_bytes)
            .await
            .unwrap();
        let payload: Value = norito::json::from_slice(&bytes).unwrap();
        assert_eq!(payload["items"].as_array().unwrap().len(), 1_000);
        assert!(payload["next_cursor"].as_str().is_some());
    }

    #[test]
    fn every_feed_has_one_get_and_post_schema() {
        for path in [
            "accounts",
            "domains",
            "asset-definitions",
            "assets",
            "nfts",
            "rwas",
            "blocks",
            "transactions",
            "transactions/latest",
            "instructions",
            "instructions/latest",
        ] {
            let path = format!("/v1/explorer/{path}");
            assert_eq!(
                specification(&path).expect("get").id,
                specification(&format!("{path}/query")).expect("post").id
            );
        }
    }

    #[test]
    fn only_conjunctive_equalities_narrow_history_scans() {
        let bound = field("block").eq(7).and(field("status").eq("committed"));
        assert_eq!(
            conjunctive_equality(Some(&bound), "block").and_then(Value::as_u64),
            Some(7)
        );
        let unbounded = field("block").eq(7).or(field("status").eq("committed"));
        assert!(conjunctive_equality(Some(&unbounded), "block").is_none());
    }

    #[test]
    fn block_feed_height_bounds_seek_without_replacing_the_row_filter() {
        let range = field("height")
            .gte(901)
            .and(field("height").lte(1000))
            .and(field("transactions_total").gt(0));
        let query = ScanQuery::new(
            &BLOCKS,
            ListQuery::new().filter(range).limit(100),
            [7; 32],
            limits(&BLOCKS),
        )
        .expect("blocks query");
        assert_eq!(
            collections::conjunctive_height_range(query.rows.filter.as_ref(), "height"),
            (901, 1000)
        );
        // The bounds stay in the row predicate: seeking narrows, never filters.
        let rows = query.rows.filter.as_ref().expect("row filter").to_string();
        assert!(rows.contains("height >= 901") && rows.contains("transactions_total > 0"));

        let either = field("height")
            .gte(901)
            .or(field("transactions_rejected").gt(0));
        assert_eq!(
            collections::conjunctive_height_range(Some(&either), "height"),
            (0, u64::MAX)
        );
    }

    /// One `/query` page over the block feed: the native walk seeks the
    /// filter's height bounds, then the complete row filter decides each row.
    async fn block_feed_page(
        state: &std::sync::Arc<iroha_core::state::State>,
        filter: &FilterExpr,
        cursor: Option<String>,
    ) -> RowPage {
        let mut input = ListQuery::new().filter(filter.clone()).limit(30);
        input.cursor = cursor;
        let query = standalone_scan(&BLOCKS, input, [7; 32]).expect("blocks query");
        let response = routing::handle_v1_explorer_blocks(
            state.clone(),
            routing::MaybeTelemetry::disabled(),
            routing::DataspaceReadVisibility::all_for_tests(),
            query.native.clone(),
            block_feed_heights(&query),
        )
        .await
        .expect("native block page");
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("native body");
        query
            .page(norito::json::from_slice(&bytes).expect("native json"))
            .expect("row page")
    }

    /// Every page of a block-feed query, following its cursors to the end.
    async fn block_feed_pages(
        state: &std::sync::Arc<iroha_core::state::State>,
        filter: &FilterExpr,
    ) -> Vec<RowPage> {
        let mut pages = Vec::new();
        let mut cursor = None;
        loop {
            let page = block_feed_page(state, filter, cursor.take()).await;
            cursor = page.next_cursor.clone();
            pages.push(page);
            if cursor.is_none() {
                return pages;
            }
            assert!(pages.len() < 20, "a bounded walk must end");
        }
    }

    #[tokio::test]
    async fn block_feed_query_pages_through_filtered_rows_without_leaving_its_range() {
        let state = routing::explorer_blocks_seek_test_state(250);
        let inside = || field("height").gte(51).and(field("height").lte(100));

        // Hash-only blocks report no transactions, so the row filter rejects
        // every block the walk visits: each page is empty but still advances.
        let nothing = inside().and(field("transactions_total").gt(0));
        let pages = block_feed_pages(&state, &nothing).await;
        assert_eq!(
            pages.len(),
            2,
            "50 blocks in range at 30 per page, not 250 walked from the tip"
        );
        assert!(pages.iter().all(|page| page.items.is_empty()));

        let gap = inside().and(field("height").ne(75));
        let heights: Vec<u64> = block_feed_pages(&state, &gap)
            .await
            .iter()
            .flat_map(|page| &page.items)
            .map(|row| row.get("height").and_then(Value::as_u64).expect("height"))
            .collect();
        let expected: Vec<u64> = (51..=100).rev().filter(|height| *height != 75).collect();
        assert_eq!(heights, expected);

        // A negated height bound filters rows without narrowing the walk: the
        // first page reads 100..=71 and keeps nothing, the next keeps 60..=51.
        let late = inside().and(field("height").gt(60).negate());
        let pages = block_feed_pages(&state, &late).await;
        assert_eq!(pages.len(), 2);
        assert!(pages[0].items.is_empty() && pages[0].next_cursor.is_some());
        let heights: Vec<u64> = pages[1]
            .items
            .iter()
            .map(|row| row.get("height").and_then(Value::as_u64).expect("height"))
            .collect();
        assert_eq!(heights, (51..=60).rev().collect::<Vec<u64>>());
        assert_eq!(pages[1].next_cursor, None);

        let first = block_feed_page(&state, &gap, None).await;
        let token = first.next_cursor.expect("continuation");
        let mut replay = ListQuery::new().filter(inside()).limit(30);
        replay.cursor = Some(token);
        assert!(
            standalone_scan(&BLOCKS, replay, [7; 32]).is_err(),
            "a continuation stays bound to the filter that issued it"
        );
    }
}
