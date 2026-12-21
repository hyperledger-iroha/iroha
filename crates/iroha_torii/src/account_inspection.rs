//! Bounded native account inspection for clients without a native codec.
//!
//! This endpoint inspects the supplied public literal. Its one ledger read is
//! the account's controller record in the committed State view
//! (`specs/account_id_commitment.md` sections 6.3 and 7.1); it never queries
//! account existence, permissions, aliases, or other ledger data and grants no
//! read authority.

use super::*;
use iroha_data_model::account::{AccountAddress, AccountController};
use iroha_torii_shared::AccountControllerReadView;
use norito::json::{BoundedJsonError, JsonSerialize, JsonWriteSink};

pub const MAX_REQUEST_BYTES: usize = 32 * 1024;
pub const BODY_READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_ACCOUNT_BYTES: usize = 32 * 1024;
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const ENDPOINT: &str = "v1/accounts/inspect";

#[derive(crate::json_macros::JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct AccountInspectionRequest {
    version: u8,
    network_id: String,
    request_id: String,
    nonce: String,
    account_id: String,
}

/// The validated request and everything the response reads from the ID.
struct InspectedAccount {
    request: AccountInspectionRequest,
    account: AccountId,
    account_id_hex: String,
}

#[derive(crate::json_macros::JsonSerialize)]
struct AccountInspectionResponse<'a> {
    version: u8,
    network_id: &'a str,
    request_id: &'a str,
    nonce: &'a str,
    account_id: &'a str,
    account_id_hex: &'a str,
    kind: &'static str,
    curve_id: Option<u8>,
    algorithm: Option<&'static str>,
    controller: AccountControllerReadView<'a>,
}

impl InspectedAccount {
    fn response<'a>(
        &'a self,
        controller: AccountControllerReadView<'a>,
    ) -> AccountInspectionResponse<'a> {
        AccountInspectionResponse {
            version: 1,
            network_id: &self.request.network_id,
            request_id: &self.request.request_id,
            nonce: &self.request.nonce,
            account_id: &self.request.account_id,
            account_id_hex: &self.account_id_hex,
            kind: self.account.class().as_str(),
            curve_id: self.account.curve_id(),
            algorithm: self
                .account
                .single_key_algorithm()
                .ok()
                .map(|algorithm| algorithm.as_static_str()),
            controller,
        }
    }
}

/// The controller state of `inspected` from `world`'s record, and the
/// response that carries it (section 6.3, open item 23), written by
/// [`account_object_json`] within [`MAX_RESPONSE_BYTES`].
fn controller_projection(
    owner: &crate::history_producer::HistoryProducerOwner,
    inspected: &InspectedAccount,
    world: &impl WorldReadOnly,
) -> Result<AxResponse, Error> {
    account_object_json(
        owner,
        world.account_controller(&inspected.account),
        MAX_RESPONSE_BYTES,
        |controller| inspected.response(controller),
    )
}

/// Write one account object as a JSON response within `limit`, with the
/// three-state `controller` of `specs/account_id_commitment.md` section 7.1:
/// `absent` without a record; `recorded` when the bounded writer admits the
/// object with the record within `limit`; otherwise `too_large`. Only `limit`
/// itself gives `too_large` ([`HistoryProducerOwner::json_within_limit`]);
/// every other refusal keeps the route's error.
///
/// [`HistoryProducerOwner::json_within_limit`]: crate::history_producer::HistoryProducerOwner::json_within_limit
pub(crate) fn account_object_json<'a, T: JsonSerialize>(
    owner: &crate::history_producer::HistoryProducerOwner,
    record: Option<&'a AccountController>,
    limit: usize,
    object: impl Fn(AccountControllerReadView<'a>) -> T,
) -> Result<AxResponse, Error> {
    let Some(record) = record else {
        return owner.json_with_limit(&object(AccountControllerReadView::Absent), limit);
    };
    if let Some(response) =
        owner.json_within_limit(&object(AccountControllerReadView::of(Some(record))), limit)?
    {
        return Ok(response);
    }
    owner.json_with_limit(&object(AccountControllerReadView::TooLarge), limit)
}

/// The account object `object(controller)` to place in a page or row whose
/// one object may take at most `limit` JSON bytes (section 7.1): `absent`
/// without a record; `recorded` when the object with the record counts within
/// `limit`; otherwise `too_large`. Counting allocates nothing. A refusal other
/// than the size bound keeps `recorded`, so the route's own writer reports it.
pub(crate) fn account_object_within<'a, T: JsonSerialize>(
    record: Option<&'a AccountController>,
    limit: usize,
    object: impl Fn(AccountControllerReadView<'a>) -> T,
) -> T {
    let Some(record) = record else {
        return object(AccountControllerReadView::Absent);
    };
    let recorded = object(AccountControllerReadView::of(Some(record)));
    let mut count = JsonByteCount { length: 0, limit };
    if matches!(
        recorded.json_serialize_to(&mut count),
        Err(BoundedJsonError::BodyTooLarge)
    ) {
        return object(AccountControllerReadView::TooLarge);
    }
    recorded
}

/// Allocation-free compact JSON byte count that refuses past `limit`.
struct JsonByteCount {
    length: usize,
    limit: usize,
}

impl JsonWriteSink for JsonByteCount {
    fn push(&mut self, value: char) -> Result<(), BoundedJsonError> {
        self.push_str(value.encode_utf8(&mut [0; 4]))
    }

    fn push_str(&mut self, value: &str) -> Result<(), BoundedJsonError> {
        self.length = self
            .length
            .checked_add(value.len())
            .filter(|length| *length <= self.limit)
            .ok_or(BoundedJsonError::BodyTooLarge)?;
        Ok(())
    }
}

fn invalid(message: &'static str) -> Error {
    Error::Query(iroha_data_model::ValidationFail::QueryFailed(
        iroha_data_model::query::error::QueryExecutionFail::Conversion(message.into()),
    ))
}

fn exact_request_id(value: &str) -> bool {
    value.len() == 36
        && value != "00000000-0000-0000-0000-000000000000"
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

fn exact_nonce(value: &str) -> bool {
    value.len() == 64
        && value.bytes().any(|byte| byte != b'0')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn inspect(
    expected_network: &iroha_data_model::NetworkId,
    body: &[u8],
) -> Result<InspectedAccount, Error> {
    if body.len() > MAX_REQUEST_BYTES {
        return Err(invalid("account inspection request exceeds 32768 bytes"));
    }
    // A stricter local scope composes with the original admitted query owner.
    norito::with_decode_limits_scope(
        norito::DecodeLimits::new(
            MAX_REQUEST_BYTES,
            MAX_REQUEST_BYTES,
            64 * 1024,
            64 * 1024,
            8,
        ),
        || {
            let request: AccountInspectionRequest = norito::json::from_slice(body)
                .map_err(|_| invalid("invalid closed account inspection request"))?;
            if request.version != 1 || request.network_id != expected_network.to_string() {
                return Err(invalid(
                    "account inspection version or network does not match",
                ));
            }
            if !exact_request_id(&request.request_id) || !exact_nonce(&request.nonce) {
                return Err(invalid(
                    "account inspection request_id or nonce is not canonical",
                ));
            }
            if request.account_id.is_empty() || request.account_id.len() > MAX_ACCOUNT_BYTES {
                return Err(invalid(
                    "account_id exceeds the native inspection literal bound",
                ));
            }
            // The native codec enforces the configured discriminant, checksum and
            // ID header. The commitment carries no public key or controller.
            let address = AccountAddress::from_i105(&request.account_id).map_err(|_| {
                invalid("account_id is not a canonical native account for this network")
            })?;
            let account = address
                .to_account_id()
                .map_err(|_| invalid("account_id has an invalid native controller"))?;
            let account_id_hex = address
                .canonical_hex()
                .map_err(|_| invalid("account_id cannot be rendered by the native codec"))?;
            Ok(InspectedAccount {
                request,
                account,
                account_id_hex,
            })
        },
    )
}

pub async fn handler(
    State(app): State<SharedAppState>,
    axum::extract::ConnectInfo(remote): axum::extract::ConnectInfo<std::net::SocketAddr>,
    request: axum::http::Request<Body>,
) -> AxResponse {
    let mut response = match handle(app, remote.ip(), request).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    };
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}

async fn handle(
    app: SharedAppState,
    remote: std::net::IpAddr,
    request: axum::http::Request<Body>,
) -> Result<AxResponse, Error> {
    if let Err(response) = utils::canonical_json_request_content_type(request.headers()) {
        return Ok(response);
    }
    if !limits::is_allowed_by_cidr(
        request.headers(),
        Some(remote),
        &app.api_rate_limit_bypass_nets,
    ) {
        check_access(&app, request.headers(), Some(remote), ENDPOINT).await?;
    }
    let admission = acquire_query_admission(&app, true).await?;
    let request = match collect_bounded_body_with_deadline(
        request,
        MAX_REQUEST_BYTES,
        BODY_READ_TIMEOUT,
        BoundedBodyReadMessages {
            context: "native account inspection",
            too_large: "account inspection request exceeds 32768 bytes",
            protocol_error: "account inspection body stream ended with a protocol error",
            timeout: "account inspection body exceeded the read deadline",
        },
    )
    .await
    {
        Ok(request) => request,
        Err(response) => return Ok(response),
    };
    let body = axum::body::to_bytes(request.into_body(), MAX_REQUEST_BYTES)
        .await
        .map_err(|_| invalid("account inspection body could not be read"))?;
    let network = *app.state.network_id_ref();
    let state = Arc::clone(&app.state);
    routing::run_admitted_blocking(
        admission,
        "native account inspection worker failed",
        move || {
            let owner = crate::history_producer::HistoryProducerOwner::current()?;
            let inspected = inspect(&network, &body)?;
            let view = state.view();
            controller_projection(&owner, &inspected, view.world())
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt as _;
    use iroha_core::state::World;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId,
        account::{Account, AccountController, MultisigMember, MultisigPolicy},
        block::BlockHeader,
    };

    fn network(seed: u8) -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            [seed; 32],
        )))
    }

    fn key(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("native inspection key")
    }

    fn account(seed: u8) -> AccountId {
        AccountId::new(key(seed).public_key().clone())
    }

    fn body(network: &NetworkId, account: &str) -> Vec<u8> {
        norito::json::to_vec(&norito::json!({
            "version": 1,
            "network_id": (network.to_string()),
            "request_id": "8a70f738-e08d-4d2c-bb07-f3eec382f441",
            "nonce": ("a1".repeat(32)),
            "account_id": account,
        }))
        .unwrap()
    }

    /// The JSON response for `literal` against `world`, and its length.
    fn respond(network: &NetworkId, literal: &str, world: &World) -> (norito::json::Value, usize) {
        let inspected = inspect(network, &body(network, literal)).unwrap();
        let owner = crate::history_producer::HistoryProducerOwner::for_test();
        let response = controller_projection(&owner, &inspected, &world.view()).unwrap();
        let bytes = futures::executor::block_on(response.into_body().collect())
            .unwrap()
            .to_bytes();
        assert!(bytes.len() <= MAX_RESPONSE_BYTES);
        (norito::json::from_slice(&bytes).unwrap(), bytes.len())
    }

    /// A World whose genesis accounts carry their controller records.
    fn world_with(controllers: &[&AccountController]) -> World {
        let mut world = World::with(
            [],
            controllers.iter().map(|controller| {
                let account = controller.account_id().unwrap();
                Account::new(account.clone()).build(&account)
            }),
            [],
        );
        world.record_account_controllers_for_tests(
            controllers.iter().map(|controller| (*controller).clone()),
        );
        world
    }

    fn ml_dsa_87_policy(count: u8) -> MultisigPolicy {
        MultisigPolicy::new(
            1,
            (0..count)
                .map(|index| {
                    // ML-DSA refuses an all-zero seed.
                    let mut seed = vec![0x87; 32];
                    seed[0] = index;
                    let pair = KeyPair::try_from_seed(seed, Algorithm::MlDsa87).unwrap();
                    MultisigMember::new(pair.public_key().clone(), 1).unwrap()
                })
                .collect(),
        )
        .unwrap()
    }

    /// The five fields read from the ID, beside the request echo.
    fn assert_id_fields(json: &norito::json::Value, account: &AccountId, literal: &str) {
        let address = AccountAddress::from_account_id(account).unwrap();
        assert_eq!(json["account_id"].as_str(), Some(literal));
        assert_eq!(
            json["account_id_hex"].as_str(),
            Some(address.canonical_hex().unwrap().as_str())
        );
        assert_eq!(json["kind"].as_str(), Some(account.class().as_str()));
        assert_eq!(json["curve_id"].as_u64(), account.curve_id().map(u64::from));
        assert_eq!(
            json["algorithm"].as_str(),
            account
                .single_key_algorithm()
                .ok()
                .map(|algorithm| algorithm.as_static_str())
        );
    }

    #[test]
    fn account_inspection_reports_a_single_key_record_as_recorded() {
        let network = network(0xb1);
        let controller = AccountController::single(key(0xc1).public_key().clone());
        let account = account(0xc1);
        let literal = account.to_string();
        let (json, _) = respond(&network, &literal, &world_with(&[&controller]));
        assert_id_fields(&json, &account, &literal);
        assert_eq!(json["kind"].as_str(), Some("single_key"));
        assert_eq!(json["algorithm"].as_str(), Some("ed25519"));
        assert_eq!(
            json["network_id"].as_str(),
            Some(network.to_string().as_str())
        );
        assert_eq!(
            json["request_id"].as_str(),
            Some("8a70f738-e08d-4d2c-bb07-f3eec382f441")
        );
        assert_eq!(json["nonce"].as_str(), Some("a1".repeat(32).as_str()));
        assert_eq!(json["controller"]["status"].as_str(), Some("recorded"));
        assert_eq!(
            json["controller"]["record"],
            norito::json::to_value(&controller).unwrap()
        );
        assert_eq!(json["controller"].as_object().unwrap().len(), 2);
        assert_eq!(json.as_object().unwrap().len(), 10);
    }

    #[test]
    fn account_inspection_matches_ml_dsa_65_browser_testnet_vector() {
        // The browser SDK uses this same public vector for a prefix-369
        // inspection. An unknown ledger account still has a valid ID.
        let _guard = iroha_data_model::account::address::ChainDiscriminantGuard::enter(369);
        let network = network(0x65);
        let vectors: norito::json::Value = norito::json::from_slice(include_bytes!(
            "../../../fixtures/account/id_commitment_vectors.json"
        ))
        .unwrap();
        let vector = vectors["positive"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"].as_str() == Some("single-ml-dsa-65"))
            .unwrap();
        let literal = vector["i105"]["test"].as_str().unwrap();
        let (json, _) = respond(&network, literal, &World::new());
        assert_eq!(json["account_id"].as_str(), Some(literal));
        assert_eq!(json["account_id_hex"], vector["canonical_hex"]);
        assert_eq!(json["kind"].as_str(), Some("single_key"));
        assert_eq!(json["curve_id"].as_u64(), Some(2));
        assert_eq!(json["algorithm"].as_str(), Some("ml-dsa"));
        assert_eq!(json["controller"], norito::json!({ "status": "absent" }));
        let foreign = vector["i105"]["sora"].as_str().unwrap();
        assert!(inspect(&network, &body(&network, foreign)).is_err());
    }

    #[test]
    fn account_inspection_reports_an_account_without_a_record_as_absent() {
        let network = network(0xb6);
        let account = account(0xc6);
        let literal = account.to_string();
        let (json, _) = respond(&network, &literal, &World::new());
        assert_id_fields(&json, &account, &literal);
        assert_eq!(json["controller"], norito::json!({ "status": "absent" }));
    }

    #[test]
    fn account_inspection_reports_a_record_over_the_bound_as_too_large() {
        let network = network(0xb2);
        // The smallest ML-DSA-87 multisig whose record no longer fits: the
        // response with one fewer member still carries the record.
        let mut under = None;
        for count in 1..=16 {
            let controller = AccountController::multisig(ml_dsa_87_policy(count));
            let account = controller.account_id().unwrap();
            let literal = account.to_string();
            let (json, len) = respond(&network, &literal, &world_with(&[&controller]));
            assert_id_fields(&json, &account, &literal);
            assert_eq!(json["kind"].as_str(), Some("multisig"));
            assert!(json["curve_id"].is_null() && json["algorithm"].is_null());
            match json["controller"]["status"].as_str() {
                Some("recorded") => {
                    assert_eq!(
                        json["controller"]["record"],
                        norito::json::to_value(&controller).unwrap()
                    );
                    under = Some((count, len));
                }
                Some("too_large") => {
                    let (last, last_len) = under.expect("small records fit");
                    assert_eq!(last + 1, count, "the first record that does not fit");
                    assert!(last_len <= MAX_RESPONSE_BYTES);
                    assert_eq!(json["controller"], norito::json!({ "status": "too_large" }));
                    assert_eq!(json.as_object().unwrap().len(), 10);
                    // The whole response with the record would exceed the bound.
                    let inspected = inspect(&network, &body(&network, &literal)).unwrap();
                    assert!(
                        norito::json::to_vec(
                            &inspected.response(AccountControllerReadView::of(Some(&controller)))
                        )
                        .unwrap()
                        .len()
                            > MAX_RESPONSE_BYTES
                    );
                    return;
                }
                other => panic!("unexpected controller status {other:?}"),
            }
        }
        panic!("16 ML-DSA-87 members exceed the response bound");
    }

    #[test]
    fn account_object_within_keeps_the_record_up_to_the_exact_limit() {
        #[derive(crate::json_macros::JsonSerialize)]
        struct Object<'a> {
            id: &'a AccountId,
            controller: AccountControllerReadView<'a>,
        }
        let controller = AccountController::multisig(ml_dsa_87_policy(2));
        let account = controller.account_id().unwrap();
        let record = &controller;
        let object = |controller| Object {
            id: &account,
            controller,
        };
        let recorded = norito::json::to_vec(&object(AccountControllerReadView::of(Some(record))))
            .unwrap()
            .len();
        let at_bound = account_object_within(Some(record), recorded, &object);
        assert!(at_bound.controller.is_recorded());
        let over = account_object_within(Some(record), recorded - 1, &object);
        assert!(matches!(
            over.controller,
            AccountControllerReadView::TooLarge
        ));
        assert_eq!(
            norito::json::to_value(&over).unwrap()["controller"],
            norito::json!({ "status": "too_large" })
        );
        // Without a record the object is `absent` whatever the bound.
        assert!(matches!(
            account_object_within(None, 0, &object).controller,
            AccountControllerReadView::Absent
        ));
    }

    #[test]
    fn long_single_key_accounts_fit_inspection_limits() {
        let network = network(0xbc);
        let ml_dsa = KeyPair::try_from_seed(vec![0x87; 32], Algorithm::MlDsa87).unwrap();
        let sm2 = KeyPair::try_from_seed(vec![0x42; 32], Algorithm::Sm2).unwrap();
        let (_, encoded) = sm2.public_key().try_to_bytes().unwrap();
        let sec1 = &encoded[encoded.len() - 65..];
        let payload =
            iroha_crypto::sm::encode_sm2_public_key_payload(&"x".repeat(8191), sec1).unwrap();
        let personalized_sm2 =
            iroha_crypto::PublicKey::from_bytes(Algorithm::Sm2, &payload).unwrap();
        let keys = [ml_dsa.public_key(), &personalized_sm2];
        let controllers = keys.map(|key| AccountController::single(key.clone()));
        let world = world_with(&controllers.each_ref());
        for key in keys {
            let account = AccountId::new(key.clone());
            let literal = account.to_string();
            assert!(body(&network, &literal).len() <= MAX_REQUEST_BYTES);
            let (json, _) = respond(&network, &literal, &world);
            assert_id_fields(&json, &account, &literal);
            assert_eq!(
                json["algorithm"].as_str(),
                Some(key.algorithm().as_static_str())
            );
            // The largest single-key records fit with the record.
            assert_eq!(json["controller"]["status"].as_str(), Some("recorded"));
        }
    }

    #[test]
    fn account_inspection_rejects_foreign_prefix_checksum_alias_and_hex() {
        let network = network(0xb3);
        let account = account(0xc3);
        let address = AccountAddress::from_account_id(&account).unwrap();
        let canonical = account.to_string();
        let prefix = AccountAddress::i105_discriminant(&canonical).unwrap();
        let mut bad_checksum: Vec<_> = canonical.chars().collect();
        let last = bad_checksum.pop().unwrap();
        bad_checksum.push(if last == 'x' { 'y' } else { 'x' });
        for literal in [
            address.to_i105_for_discriminant(prefix ^ 1).unwrap(),
            bad_checksum.into_iter().collect(),
            "reader@private.dataspace".into(),
            address.canonical_hex().unwrap(),
            format!(" {canonical}"),
        ] {
            assert!(inspect(&network, &body(&network, &literal)).is_err());
        }
    }

    #[test]
    fn account_inspection_rejects_network_binding_unknown_duplicate_and_unbounded_requests() {
        let network = network(0xb4);
        let original = body(&network, &account(0xc4).to_string());
        assert!(inspect(&super::tests::network(0xb5), &original).is_err());
        let mut value: norito::json::Value = norito::json::from_slice(&original).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .insert("unknown".into(), norito::json::Value::Null);
        assert!(inspect(&network, &norito::json::to_vec(&value).unwrap()).is_err());
        let duplicate = String::from_utf8(original)
            .unwrap()
            .replacen('{', "{\"version\":1,", 1);
        assert!(inspect(&network, duplicate.as_bytes()).is_err());
        assert!(inspect(&network, &vec![b' '; MAX_REQUEST_BYTES + 1]).is_err());
        for (request_id, nonce) in [
            ("00000000-0000-0000-0000-000000000000", "a1".repeat(32)),
            ("8A70f738-e08d-4d2c-bb07-f3eec382f441", "a1".repeat(32)),
            ("8a70f738-e08d-4d2c-bb07-f3eec382f441", "00".repeat(32)),
            ("8a70f738-e08d-4d2c-bb07-f3eec382f441", "A1".repeat(32)),
        ] {
            let invalid = norito::json!({"version": 1, "network_id": (network.to_string()),
                "request_id": request_id, "nonce": nonce, "account_id": (account(0xc4).to_string())});
            assert!(inspect(&network, &norito::json::to_vec(&invalid).unwrap()).is_err());
        }
    }

    #[tokio::test]
    async fn account_inspection_http_bounds_media_and_keeps_responses_private() {
        let app = crate::tests_runtime_handlers::mk_native_app_state_for_tests();
        let request_body = body(app.state.network_id_ref(), &account(0xc5).to_string());
        for (media, bytes, status) in [
            ("application/json", request_body, StatusCode::OK),
            (
                "text/plain",
                b"{}".to_vec(),
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ),
            (
                "application/json",
                vec![b' '; MAX_REQUEST_BYTES + 1],
                StatusCode::PAYLOAD_TOO_LARGE,
            ),
        ] {
            let request = axum::http::Request::post("/v1/accounts/inspect")
                .header(axum::http::header::CONTENT_TYPE, media)
                .body(Body::from(bytes))
                .unwrap();
            // A direct-handler test must provide the original owner that the
            // production route receives from outer HTTP admission.
            let reservation = try_acquire_new_query_fanout_memory(&app).unwrap();
            let response = COLLECTION_READ_MEMORY_RESERVATION
                .scope(
                    reservation,
                    handler(State(app.clone()), crate::loopback_connect_info(), request),
                )
                .await;
            assert_eq!(response.status(), status);
            assert_eq!(
                response.headers()[axum::http::header::CACHE_CONTROL],
                "private, no-store"
            );
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            assert!(bytes.len() <= MAX_RESPONSE_BYTES);
        }
    }
}
