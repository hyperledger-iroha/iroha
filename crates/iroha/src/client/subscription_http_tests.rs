//! Asynchronous subscription capability, signing and draft contract tests.

use super::Client;
use super::evidence_http_tests::{base_url, client_with_base_url};
use crate::collections::{Collection, ListQuery, Page, field};
use crate::{
    Error, blocking,
    http::{HttpTransport, Method, Response, TransportFuture, TransportRequest},
    http_default::{DefaultHttpTransport, RequestSnapshot},
    subscriptions::*,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    account::AccountId,
    asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId},
    events::{
        EventFilterBox,
        execute_trigger::ExecuteTriggerEventFilter,
        time::{ExecutionTime, Schedule, TimeEventFilter},
    },
    isi::{ExecuteTrigger, InstructionBox, Register, RemoveKeyValue, SetKeyValue, Unregister},
    nexus::FeeSponsorProgramId,
    nft::{Nft, NftId},
    proof::{ProofAttachment, ProofBox, VerifyingKeyId},
    subscription::{
        SUBSCRIPTION_INVOICE_METADATA_KEY, SUBSCRIPTION_METADATA_KEY,
        SUBSCRIPTION_PLAN_METADATA_KEY, SUBSCRIPTION_TRIGGER_REF_METADATA_KEY, SubscriptionBillFor,
        SubscriptionBilling, SubscriptionCadence, SubscriptionFixedPeriodCadence,
        SubscriptionFixedPricing, SubscriptionInvoice, SubscriptionInvoiceStatus, SubscriptionPlan,
        SubscriptionPricing, SubscriptionState, SubscriptionStatus, SubscriptionTriggerRef,
        SubscriptionUsageDelta,
    },
    transaction::{
        Executable, FeeChargeKind, FeeChargeLimit, FeePaymentIntent, IvmBytecode,
        TransactionBuilder, TransactionPayload,
    },
    trigger::{
        Trigger, TriggerId,
        action::{Action, Repeats},
    },
};
use iroha_model_base::domain::DomainId;
use iroha_model_base::metadata::Metadata;
use iroha_primitives::{json::Json, numeric::Quantity};
use iroha_torii_shared::subscriptions as wire;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use wire::SubscriptionCancelMode;

type Responder = dyn Fn(&RequestSnapshot) -> eyre::Result<Response<Vec<u8>>> + Send + Sync;

struct AsyncTransport {
    responder: Box<Responder>,
    requests: Arc<Mutex<Vec<RequestSnapshot>>>,
    calls: Arc<AtomicUsize>,
    delay: Duration,
}
impl std::fmt::Debug for AsyncTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SubscriptionAsyncTransport")
    }
}
impl HttpTransport for AsyncTransport {
    fn send_blocking(&self, _: TransportRequest) -> eyre::Result<Response<Vec<u8>>> {
        panic!("subscription transport must be asynchronous")
    }
    fn send(&self, request: TransportRequest) -> TransportFuture<'_> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            tokio::time::sleep(self.delay).await;
            let snapshot = RequestSnapshot {
                method: request.method,
                url: request.url,
                headers: request
                    .headers
                    .iter()
                    .map(|(name, value)| {
                        (
                            name.to_string(),
                            std::str::from_utf8(value.as_bytes()).unwrap().to_owned(),
                        )
                    })
                    .collect(),
                body: request.body,
                timeout: request.timeout,
                max_response_bytes: request.max_response_bytes,
                direct_loopback: request.direct_loopback,
            };
            let response = (self.responder)(&snapshot);
            self.requests.lock().unwrap().push(snapshot);
            response
        })
    }
}
fn attach(
    client: Client,
    responder: impl Fn(&RequestSnapshot) -> eyre::Result<Response<Vec<u8>>> + Send + Sync + 'static,
    delay: Duration,
) -> (Client, Arc<Mutex<Vec<RequestSnapshot>>>, Arc<AtomicUsize>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let transport = AsyncTransport {
        responder: Box::new(responder),
        requests: requests.clone(),
        calls: calls.clone(),
        delay,
    };
    (
        client.with_test_http_transport(DefaultHttpTransport::from_shared(Arc::new(transport))),
        requests,
        calls,
    )
}
fn json<T: norito::json::JsonSerialize>(value: &T) -> Response<Vec<u8>> {
    Response::builder()
        .status(200)
        .header("Content-Type", "application/json")
        .body(norito::json::to_vec(value).unwrap())
        .unwrap()
}
fn id() -> NftId {
    "sub-1$subscriptions.universal".parse().unwrap()
}
fn plan_id() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("commerce", "universal").unwrap(),
        "fixed_plan".parse().unwrap(),
    )
}
fn plan(provider: AccountId) -> SubscriptionPlan {
    SubscriptionPlan {
        provider,
        billing: SubscriptionBilling {
            cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                period_ms: 1000,
            }),
            bill_for: SubscriptionBillFor::PreviousPeriod,
            retry_backoff_ms: 100,
            max_failures: 3,
            grace_ms: 500,
        },
        pricing: SubscriptionPricing::Fixed(SubscriptionFixedPricing {
            amount: Quantity::from(5_u32),
            asset_definition: plan_id(),
        }),
    }
}
fn state(authority: &AccountId) -> SubscriptionState {
    SubscriptionState {
        plan_id: plan_id(),
        provider: authority.clone(),
        subscriber: authority.clone(),
        status: SubscriptionStatus::Active,
        current_period_start_ms: 0,
        current_period_end_ms: 1000,
        next_charge_ms: 1000,
        cancel_at_period_end: false,
        cancel_at_ms: None,
        failure_count: 0,
        usage_accumulated: BTreeMap::new(),
        billing_trigger_id: "sub-1-bill".parse().unwrap(),
    }
}
fn intent() -> SubscriptionCreate {
    SubscriptionCreate {
        subscription_id: id(),
        plan_id: plan_id(),
        billing_trigger_id: Some("sub-1-bill".parse().unwrap()),
        usage_trigger_id: None,
        first_charge_ms: Some(1000),
        grant_usage_to_provider: Some(false),
    }
}
fn usage_intent() -> SubscriptionUsage {
    SubscriptionUsage {
        unit_key: "compute_ms".parse().unwrap(),
        delta: Quantity::from(3_u32),
        usage_trigger_id: Some("sub-1-usage".parse().unwrap()),
    }
}
fn framed(instructions: Vec<InstructionBox>) -> Vec<wire::SubscriptionInstructionDraft> {
    instructions
        .into_iter()
        .map(|instruction| {
            let (wire_id, bytes) =
                iroha_data_model::isi::framed_instruction_payload(&instruction).unwrap();
            wire::SubscriptionInstructionDraft {
                wire_id: wire_id.to_owned(),
                payload_hex: hex::encode(bytes),
            }
        })
        .collect()
}
fn billing(authority: &AccountId, state: &SubscriptionState) -> InstructionBox {
    billing_with_binding(authority, state, Some((&id(), true)))
}
fn billing_with_binding(
    authority: &AccountId,
    state: &SubscriptionState,
    binding: Option<(&NftId, bool)>,
) -> InstructionBox {
    billing_with_program(
        authority,
        state,
        binding,
        wire::SUBSCRIPTION_BILLING_PROGRAM.to_vec(),
    )
}
fn billing_with_program(
    authority: &AccountId,
    state: &SubscriptionState,
    binding: Option<(&NftId, bool)>,
    program: Vec<u8>,
) -> InstructionBox {
    billing_registration(
        authority,
        state,
        binding,
        program,
        ExecutionTime::Schedule(Schedule {
            start_ms: state.next_charge_ms,
            period_ms: None,
        }),
    )
}
fn immediate_billing(authority: &AccountId, state: &SubscriptionState) -> InstructionBox {
    billing_registration(
        authority,
        state,
        Some((&id(), true)),
        wire::SUBSCRIPTION_BILLING_PROGRAM.to_vec(),
        ExecutionTime::PreCommit,
    )
}
fn billing_registration(
    authority: &AccountId,
    state: &SubscriptionState,
    binding: Option<(&NftId, bool)>,
    program: Vec<u8>,
    execution: ExecutionTime,
) -> InstructionBox {
    let mut metadata = Metadata::default();
    metadata.insert(
        SUBSCRIPTION_TRIGGER_REF_METADATA_KEY.parse().unwrap(),
        Json::new(SubscriptionTriggerRef {
            subscription_nft_id: id(),
        }),
    );
    if let Some((source, value)) = binding {
        metadata.insert(
            wire::subscription_billing_binding_key(source),
            Json::new(value),
        );
    }
    let action = Action::new(
        Executable::Ivm(IvmBytecode::from_compiled(program)),
        Repeats::Exactly(1),
        authority.clone(),
        EventFilterBox::Time(TimeEventFilter(execution)),
    )
    .unwrap()
    .with_metadata(metadata);
    Register::trigger(Trigger::new(state.billing_trigger_id.clone(), action)).into()
}
fn usage_registration(
    authority: &AccountId,
    trigger: &TriggerId,
    program: Vec<u8>,
) -> InstructionBox {
    let action = Action::new(
        Executable::Ivm(IvmBytecode::from_compiled(program)),
        Repeats::Indefinitely,
        authority.clone(),
        ExecuteTriggerEventFilter::new()
            .for_trigger(trigger.clone())
            .under_authority(authority.clone()),
    )
    .unwrap();
    Register::trigger(Trigger::new(trigger.clone(), action)).into()
}
fn create_response(authority: &AccountId) -> wire::SubscriptionCreateResponse {
    create_response_for_state(state(authority))
}
fn create_response_for_state(state: SubscriptionState) -> wire::SubscriptionCreateResponse {
    let authority = &state.subscriber;
    let mut metadata = Metadata::default();
    metadata.insert(
        SUBSCRIPTION_METADATA_KEY.parse().unwrap(),
        Json::new(state.clone()),
    );
    metadata.insert(wire::SubscriptionRevision::INITIAL.key(), Json::new(true));
    wire::SubscriptionCreateResponse {
        version: 1,
        authority: authority.clone(),
        action: "create".to_owned(),
        subscription_id: id(),
        plan_id: plan_id(),
        billing_trigger_id: state.billing_trigger_id.clone(),
        usage_trigger_id: None,
        first_charge_ms: state.next_charge_ms,
        provider_usage_grant_included: false,
        tx_instructions: framed(vec![
            Register::nft(Nft::new(id(), metadata)).into(),
            billing(authority, &state),
        ]),
        resulting_subscription: state,
    }
}
fn revision(number: u64, paused: bool) -> wire::SubscriptionRevision {
    wire::SubscriptionRevision { number, paused }
}

fn action_prefix(row: &SubscriptionState, action: &str) -> Vec<InstructionBox> {
    owner_prefix(row, action, revision(7, action == "resume"))
}

fn owner_nft(id: NftId, source: &SubscriptionState) -> Nft {
    let mut content = Metadata::default();
    content.insert(
        SUBSCRIPTION_METADATA_KEY.parse().unwrap(),
        Json::new(source.clone()),
    );
    Nft {
        id,
        content,
        owned_by: source.subscriber.clone(),
    }
}

fn owner_prefix(
    row: &SubscriptionState,
    action: &str,
    current: wire::SubscriptionRevision,
) -> Vec<InstructionBox> {
    let mut source = state(&row.subscriber);
    if current.paused {
        source.status = SubscriptionStatus::Paused;
    }
    if action == "keep" {
        source.cancel_at_period_end = true;
        source.cancel_at_ms = Some(source.current_period_end_ms);
    }
    let guard = wire::owner::build(&owner_nft(id(), &source), row).unwrap();
    let execute = ExecuteTrigger::new(guard.id().clone());
    let mut instructions = vec![
        Register::trigger(guard).into(),
        RemoveKeyValue::nft(id(), current.key()).into(),
        execute.into(),
    ];
    if row.status != SubscriptionStatus::Canceled {
        let next = current.next(action == "pause").unwrap();
        instructions.push(SetKeyValue::nft(id(), next.key(), Json::new(true)).into());
    }
    instructions
}

fn take_billing_binding(row: &SubscriptionState, source: &NftId) -> InstructionBox {
    RemoveKeyValue::trigger(
        row.billing_trigger_id.clone(),
        wire::subscription_billing_binding_key(source),
    )
    .into()
}

fn action_response(
    authority: &AccountId,
    action: &str,
    request: &wire::SubscriptionActionRequest,
) -> wire::SubscriptionActionResponse {
    let mut state = state(authority);
    match action {
        "pause" => state.status = SubscriptionStatus::Paused,
        "cancel" if request.cancel_mode == Some(wire::SubscriptionCancelMode::Immediate) => {
            state.status = SubscriptionStatus::Canceled
        }
        "cancel" => {
            state.cancel_at_period_end = true;
            state.cancel_at_ms = Some(1000);
        }
        _ => {}
    }
    let charge =
        matches!(action, "resume" | "charge-now").then_some(request.charge_at_ms.unwrap_or(1000));
    if let Some(charge) = charge {
        state.next_charge_ms = charge;
    }
    let mut instructions = action_prefix(&state, action);
    if action == "charge-now" && request.charge_at_ms.is_none() {
        instructions.push(immediate_billing(authority, &state));
    } else if charge.is_some() {
        instructions.push(billing(authority, &state));
    } else if action == "keep" || request.cancel_mode == Some(SubscriptionCancelMode::PeriodEnd) {
        instructions.push(take_billing_binding(&state, &id()));
        instructions.push(
            SetKeyValue::trigger(
                state.billing_trigger_id.clone(),
                wire::subscription_billing_binding_key(&id()),
                Json::new(true),
            )
            .into(),
        );
    }
    wire::SubscriptionActionResponse {
        version: 1,
        authority: authority.clone(),
        action: if action == "charge-now" {
            "charge_now"
        } else {
            action
        }
        .to_owned(),
        subscription_id: id(),
        details: wire::SubscriptionActionDraftDetails {
            billing_trigger_id: state.billing_trigger_id.clone(),
            billing_trigger_operation: if charge.is_some() { "register" } else { "none" }
                .to_owned(),
            effective_charge_ms: charge,
            cancel_mode: request.cancel_mode,
            resulting_subscription: state,
        },
        tx_instructions: framed(instructions),
    }
}
fn payload_response(client: &Client, instructions: Vec<InstructionBox>) -> (String, String) {
    let builder = TransactionBuilder::new(
        client.network_id,
        client.account.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions);
    (
        STANDARD.encode(builder.encode_payload()),
        STANDARD.encode(builder.payload_hash_bytes()),
    )
}
fn rewrite_payload_response(
    response: Response<Vec<u8>>,
    mutate: impl FnOnce(&mut TransactionPayload),
) -> Response<Vec<u8>> {
    let bytes = response.into_body();
    let mut body: norito::json::Value = norito::json::from_slice(&bytes).unwrap();
    let fields = body.as_object_mut().unwrap();
    let bytes = STANDARD
        .decode(fields["transaction_payload_b64"].as_str().unwrap())
        .unwrap();
    let mut payload = TransactionBuilder::decode_payload(&bytes)
        .unwrap()
        .into_payload()
        .unwrap();
    mutate(&mut payload);
    let builder = TransactionBuilder::from_payload(payload).unwrap();
    fields.insert(
        "transaction_payload_b64".to_owned(),
        norito::json::Value::String(STANDARD.encode(builder.encode_payload())),
    );
    // Keep the response hash consistent with the mutation: these tests exercise
    // the operation contract independently of canonical encoding and hashing.
    fields.insert(
        "signing_message_b64".to_owned(),
        norito::json::Value::String(STANDARD.encode(builder.payload_hash_bytes())),
    );
    json(&body)
}
fn plan_response(
    client: &Client,
    request: &wire::SubscriptionPlanCreateRequest,
) -> wire::SubscriptionPlanCreateResponse {
    let (transaction_payload_b64, signing_message_b64) = payload_response(
        client,
        vec![
            Register::asset_definition(AssetDefinition::numeric(
                request.plan_id.clone(),
                request.plan_id.to_string(),
                AssetBalancePolicy::Global,
                None,
            ))
            .into(),
            SetKeyValue::asset_definition(
                request.plan_id.clone(),
                SUBSCRIPTION_PLAN_METADATA_KEY.parse().unwrap(),
                Json::new(request.plan.clone()),
            )
            .into(),
        ],
    );
    wire::SubscriptionPlanCreateResponse {
        submitted: false,
        plan_id: request.plan_id.clone(),
        transaction_payload_b64,
        signing_message_b64,
    }
}
fn respond(client: &Client, snapshot: &RequestSnapshot) -> Response<Vec<u8>> {
    let path = snapshot.url.path();
    if path.ends_with("/query") {
        return json(&Page::<norito::json::Value> {
            items: Vec::new(),
            total: Some(0),
            next_cursor: None,
        });
    }
    if snapshot.method == Method::GET {
        return json(&wire::SubscriptionGetResponse {
            subscription_id: id(),
            subscription: state(&client.account),
            invoice: None,
            plan: None,
        });
    }
    if path == "/v1/subscriptions/plans" {
        let request = norito::json::from_slice(&snapshot.body).unwrap();
        return json(&plan_response(client, &request));
    }
    if path == "/v1/subscriptions" {
        return json(&create_response(&client.account));
    }
    if path.ends_with("/usage") {
        let request: wire::SubscriptionUsageRequest =
            norito::json::from_slice(&snapshot.body).unwrap();
        let trigger = request.usage_trigger_id.clone().unwrap_or_else(|| {
            format!(
                "sub_usage_{}",
                hex::encode(Hash::new(id().to_string()).as_ref())
            )
            .parse()
            .unwrap()
        });
        let instruction = ExecuteTrigger::new(trigger).with_args(SubscriptionUsageDelta {
            subscription_nft_id: id(),
            unit_key: request.unit_key,
            delta: request.delta,
        });
        let (transaction_payload_b64, signing_message_b64) =
            payload_response(client, vec![instruction.into()]);
        return json(&wire::SubscriptionUsageResponse {
            submitted: false,
            subscription_id: id(),
            transaction_payload_b64,
            signing_message_b64,
        });
    }
    let request = norito::json::from_slice(&snapshot.body).unwrap();
    json(&action_response(
        &client.account,
        path.rsplit('/').next().unwrap(),
        &request,
    ))
}

#[tokio::test(flavor = "current_thread")]
async fn all_eleven_operations_use_async_transport_and_exact_authority() {
    let base = client_with_base_url(base_url());
    let responder_client = base.clone();
    let (client, requests, calls) = attach(
        base,
        move |snapshot| Ok(respond(&responder_client, snapshot)),
        Duration::ZERO,
    );
    let account = client.account_client().unwrap();
    let public = client.subscriptions();
    let private = account.subscriptions();
    let params = ListQuery::new()
        .filter(field("provider").eq(client.account.to_string()))
        .limit(10)
        .cursor("plans-cursor")
        .include_total();
    client
        .list_page(&Collection::SubscriptionPlans, &params)
        .await
        .unwrap();
    client
        .list_page(
            &Collection::Subscriptions,
            &ListQuery::new()
                .filter(
                    field("owned_by").eq(client.account.to_string())
                        & field("provider").eq(client.account.to_string())
                        & field("status").eq("active"),
                )
                .limit(10)
                .cursor("subscriptions-cursor")
                .include_total(),
        )
        .await
        .unwrap();
    public.get(&id()).await.unwrap();
    let plan = private
        .prepare_plan(&plan_id(), &plan(client.account.clone()))
        .await
        .unwrap();
    assert_eq!(plan.authority(), account.authority());
    assert_eq!(plan.network_id(), account.network_id());
    assert!(matches!(
        plan.operation(),
        SubscriptionDraftOperation::Plan { .. }
    ));
    assert!(matches!(
        plan.artifact(),
        SubscriptionDraftArtifact::Payload(_)
    ));
    let created = private.prepare(&intent()).await.unwrap();
    assert!(created.resulting_subscription().is_some());
    assert!(
        matches!(created.into_artifact(), SubscriptionDraftArtifact::Instructions(instructions) if instructions.len() == 2)
    );
    private.prepare_pause(&id()).await.unwrap();
    private.prepare_resume(&id(), Some(2000)).await.unwrap();
    private
        .prepare_cancel(&id(), SubscriptionCancelMode::PeriodEnd)
        .await
        .unwrap();
    private.prepare_keep(&id()).await.unwrap();
    private.prepare_charge(&id(), Some(3000)).await.unwrap();
    private.prepare_usage(&id(), &usage_intent()).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 11);
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 11);
    for snapshot in requests.iter() {
        assert_eq!(snapshot.max_response_bytes, 64 * 1024 * 1024);
        if snapshot.method == Method::POST && !snapshot.url.path().ends_with("/query") {
            super::tests::assert_canonical_account_signed_json_request(&client, snapshot);
            let body: norito::json::Value = norito::json::from_slice(&snapshot.body).unwrap();
            assert_eq!(
                body.get("authority").unwrap(),
                &norito::json::to_value(account.authority()).unwrap()
            );
            assert!(body.get("private_key").is_none());
        } else {
            assert!(
                !snapshot
                    .headers
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case("X-Iroha-Signature"))
            );
            if snapshot.url.path().ends_with("/query") {
                assert_eq!(snapshot.method, Method::POST);
                assert!(snapshot.url.query().is_none());
                let query =
                    ListQuery::from_json_value(norito::json::from_slice(&snapshot.body).unwrap())
                        .unwrap();
                assert!(query.include_total);
                assert_eq!(query.limit, Some(10));
                assert_eq!(
                    query.cursor.as_deref(),
                    Some(if snapshot.url.path().contains("/plans/") {
                        "plans-cursor"
                    } else {
                        "subscriptions-cursor"
                    })
                );
                assert!(query.filter.is_some());
            }
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn account_reads_of_one_subscription_are_signed_and_public_reads_are_not() {
    let base = client_with_base_url(base_url());
    let responder_client = base.clone();
    let (client, requests, _) = attach(
        base,
        move |snapshot| Ok(respond(&responder_client, snapshot)),
        Duration::ZERO,
    );
    let account = client.account_client().unwrap();
    client.subscriptions().get(&id()).await.unwrap();
    let signed = account.subscriptions().get(&id()).await.unwrap();
    assert_eq!(signed.subscription_id, id());
    let requests = requests.lock().unwrap();
    let [public, private] = requests.as_slice() else {
        panic!("one request per read");
    };
    assert_eq!(public.url, private.url);
    for snapshot in [public, private] {
        assert_eq!(snapshot.method, Method::GET);
        assert!(snapshot.body.is_empty());
        assert_eq!(snapshot.max_response_bytes, 64 * 1024 * 1024);
    }
    assert!(
        public
            .headers
            .iter()
            .all(|(name, _)| !name.eq_ignore_ascii_case("X-Iroha-Signature"))
    );
    super::tests::assert_canonical_account_signed_request(&client, private);
}

#[tokio::test(flavor = "current_thread")]
async fn public_queries_remain_responsive_and_deadlines_cover_injected_transports() {
    let mut base = client_with_base_url(base_url());
    base.torii_request_timeout = Duration::from_millis(50);
    let (client, _, calls) = attach(
        base,
        |_| unreachable!("deadline expires before responder"),
        Duration::from_secs(1),
    );
    let ticks = Arc::new(AtomicUsize::new(0));
    let ticker = ticks.clone();
    let ticker = tokio::spawn(async move {
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(2)).await;
            ticker.fetch_add(1, Ordering::SeqCst);
        }
    });
    assert!(matches!(
        client
            .list_page(&Collection::Subscriptions, &ListQuery::new())
            .await,
        Err(Error::Timeout {
            operation: "collections.subscriptions"
        })
    ));
    ticker.await.unwrap();
    assert_eq!(ticks.load(Ordering::SeqCst), 3);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn structured_http_decode_transport_and_bound_errors_are_preserved_without_replay() {
    for status in [401, 409, 503] {
        let (client, _, calls) = attach(
            client_with_base_url(base_url()),
            move |_| {
                Ok(Response::builder()
                    .status(status)
                    .body(b"{\"code\":\"rejected\"}".to_vec())
                    .unwrap())
            },
            Duration::ZERO,
        );
        let error = client
            .account_client()
            .unwrap()
            .subscriptions()
            .prepare_pause(&id())
            .await
            .unwrap_err();
        assert!(
            matches!(error, Error::Http { status: actual, body, .. } if actual == status && body == b"{\"code\":\"rejected\"}")
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
    let (client, _, _) = attach(
        client_with_base_url(base_url()),
        |_| {
            Ok(Response::builder()
                .status(200)
                .header("Content-Type", "application/json")
                .body(b"{".to_vec())
                .unwrap())
        },
        Duration::ZERO,
    );
    assert!(matches!(
        client.subscriptions().get(&id()).await,
        Err(Error::Decode { .. })
    ));
    let (client, _, _) = attach(
        client_with_base_url(base_url()),
        |_| {
            Ok(Response::builder()
                .status(200)
                .header("Content-Length", (64 * 1024 * 1024 + 1).to_string())
                .body(Vec::new())
                .unwrap())
        },
        Duration::ZERO,
    );
    assert!(matches!(
        client.subscriptions().get(&id()).await,
        Err(Error::ResponseTooLarge {
            maximum: 67_108_864,
            ..
        })
    ));
    let (client, _, calls) = attach(
        client_with_base_url(base_url()),
        |_| Err(eyre::eyre!("offline fixture transport")),
        Duration::ZERO,
    );
    assert!(matches!(
        client.subscriptions().get(&id()).await,
        Err(Error::Transport { .. })
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn duplicate_response_content_types_are_rejected_without_replay() {
    for extra in ["application/json", "text/plain"] {
        let (client, _, calls) = attach(
            client_with_base_url(base_url()),
            move |_| {
                let mut response = json(&Page::<norito::json::Value> {
                    items: Vec::new(),
                    total: Some(0),
                    next_cursor: None,
                });
                response
                    .headers_mut()
                    .append("Content-Type", extra.parse().unwrap());
                Ok(response)
            },
            Duration::ZERO,
        );
        assert!(matches!(
            client
                .list_page(&Collection::Subscriptions, &ListQuery::new())
                .await,
            Err(Error::Decode {
                operation: "collections.subscriptions",
                ..
            })
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn foreign_plan_provider_fails_before_transport() {
    let (client, _, calls) = attach(
        client_with_base_url(base_url()),
        |_| unreachable!("foreign provider must fail before transport"),
        Duration::ZERO,
    );
    let foreign = client_with_base_url(base_url()).account;
    assert!(matches!(
        client
            .account_client()
            .unwrap()
            .subscriptions()
            .prepare_plan(&plan_id(), &plan(foreign))
            .await,
        Err(Error::InvalidRequest { .. })
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn payload_drafts_bind_network_authority_signing_hash_and_submission_state() {
    for mutation in ["network", "authority", "hash", "submitted", "instructions"] {
        let base = client_with_base_url(base_url());
        let mut responder_client = base.clone();
        if mutation == "network" {
            responder_client.network_id = iroha_data_model::NetworkId::from_genesis_hash(
                HashOf::from_untyped_unchecked(Hash::prehashed([0xB5; 32])),
            );
        }
        if mutation == "authority" {
            responder_client.account = client_with_base_url(base_url()).account;
        }
        let (client, _, calls) = attach(
            base,
            move |snapshot| {
                let mut request: wire::SubscriptionPlanCreateRequest =
                    norito::json::from_slice(&snapshot.body).unwrap();
                if mutation == "instructions" {
                    request.plan.billing.max_failures += 1;
                }
                let mut response = plan_response(&responder_client, &request);
                if mutation == "hash" {
                    response.signing_message_b64 = STANDARD.encode([0_u8; 32]);
                }
                if mutation == "submitted" {
                    response.submitted = true;
                }
                Ok(json(&response))
            },
            Duration::ZERO,
        );
        let result = client
            .account_client()
            .unwrap()
            .subscriptions()
            .prepare_plan(&plan_id(), &plan(client.account.clone()))
            .await;
        assert!(
            matches!(result, Err(Error::ResponseBinding { .. })),
            "must reject {mutation}: {result:?}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn payload_drafts_reject_unrequested_fixed_transaction_fields() {
    for usage in [false, true] {
        for (mutation, field) in [
            ("metadata", "metadata"),
            ("attachments", "attachments"),
            ("sponsor", "fee_payer_and_gas_bound"),
            ("gas", "fee_payer_and_gas_bound"),
        ] {
            let base = client_with_base_url(base_url());
            let responder_client = base.clone();
            let (client, _, calls) = attach(
                base,
                move |snapshot| {
                    Ok(rewrite_payload_response(
                        respond(&responder_client, snapshot),
                        |payload| match mutation {
                            "metadata" => {
                                payload.metadata.insert(
                                    "unrequested".parse().unwrap(),
                                    Json::new("extra transaction metadata"),
                                );
                            }
                            "attachments" => {
                                let backend = "subscription_fixture".into();
                                let attachment = ProofAttachment::new_ref(
                                    backend,
                                    ProofBox::new("subscription_fixture".into(), vec![1]),
                                    VerifyingKeyId::new("subscription_fixture", "fixture_key"),
                                );
                                payload.set_proof_attachments_v1(&[attachment]).unwrap();
                            }
                            "sponsor" => {
                                payload.fee_payment = FeePaymentIntent::sponsor(
                                    FeeSponsorProgramId::new(
                                        payload.authority.clone(),
                                        "unrequested".parse().unwrap(),
                                    ),
                                    1,
                                    Vec::new(),
                                    None,
                                );
                            }
                            "gas" => {
                                payload.fee_payment = FeePaymentIntent::authority(
                                    Vec::new(),
                                    Some(100_u64.try_into().unwrap()),
                                );
                            }
                            _ => unreachable!(),
                        },
                    ))
                },
                Duration::ZERO,
            );
            let account = client.account_client().unwrap();
            let result = if usage {
                account
                    .subscriptions()
                    .prepare_usage(&id(), &usage_intent())
                    .await
            } else {
                account
                    .subscriptions()
                    .prepare_plan(&plan_id(), &plan(client.account.clone()))
                    .await
            };
            {
                let actual_error = result.unwrap_err();
                let Error::ResponseBinding {
                    operation: actual_operation,
                    field: actual_field,
                } = &actual_error
                else {
                    panic!("unexpected SDK error: {actual_error:?}");
                };
                assert_eq!(
                    (actual_operation, actual_field,),
                    (
                        &(if usage {
                            "subscriptions.prepare_usage"
                        } else {
                            "subscriptions.prepare_plan"
                        }),
                        &(field),
                    ),
                    "must reject {mutation} on the requested operation"
                );
            };
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        }
    }
}

#[tokio::test]
async fn payload_drafts_preserve_all_quoted_charge_limits_for_review() {
    let fee = FeePaymentIntent::authority(
        vec![
            FeeChargeLimit::new(FeeChargeKind::Nexus, plan_id(), Quantity::from(42_u32)),
            FeeChargeLimit::new(
                FeeChargeKind::PipelineGas,
                plan_id(),
                Quantity::from(73_u32),
            ),
        ],
        None,
    );
    let response_fee = fee.clone();
    let base = client_with_base_url(base_url());
    let responder_client = base.clone();
    let (client, _, calls) = attach(
        base,
        move |snapshot| {
            Ok(rewrite_payload_response(
                respond(&responder_client, snapshot),
                |payload| payload.fee_payment = response_fee.clone(),
            ))
        },
        Duration::ZERO,
    );
    let account = client.account_client().unwrap();
    let drafts = [
        account
            .subscriptions()
            .prepare_plan(&plan_id(), &plan(client.account.clone()))
            .await
            .unwrap(),
        account
            .subscriptions()
            .prepare_usage(&id(), &usage_intent())
            .await
            .unwrap(),
    ];
    for draft in drafts {
        let SubscriptionDraftArtifact::Payload(payload) = draft.artifact() else {
            panic!("plan and usage operations must expose their exact payload");
        };
        assert_eq!(payload.fee_payment, fee);
        let json = norito::json::to_value(draft.artifact()).unwrap();
        assert_eq!(
            json.get("kind").and_then(norito::json::Value::as_str),
            Some("payload")
        );
        assert_eq!(
            json.get("value"),
            Some(&norito::json::to_value(payload.as_ref()).unwrap())
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn instruction_drafts_reject_wrong_resource_action_and_hidden_instruction_changes() {
    for mutation in [
        "authority",
        "resource",
        "action",
        "instruction",
        "paused_keep",
        "missing_revision",
        "extra_instruction",
        "version",
    ] {
        let base = client_with_base_url(base_url());
        let authority = base.account.clone();
        let (client, _, _) = attach(
            base,
            move |snapshot| {
                let request = norito::json::from_slice(&snapshot.body).unwrap();
                let mut response = action_response(&authority, "keep", &request);
                match mutation {
                    "authority" => response.authority = client_with_base_url(base_url()).account,
                    "resource" => {
                        response.subscription_id =
                            "another$subscriptions.universal".parse().unwrap()
                    }
                    "action" => response.action = "pause".to_owned(),
                    "version" => response.version = 2,
                    "instruction" => {
                        response.tx_instructions[0] = framed(vec![
                            SetKeyValue::nft(
                                "another$subscriptions.universal".parse().unwrap(),
                                SUBSCRIPTION_METADATA_KEY.parse().unwrap(),
                                Json::new(response.details.resulting_subscription.clone()),
                            )
                            .into(),
                        ])
                        .pop()
                        .unwrap()
                    }
                    "paused_keep" => {
                        response.details.resulting_subscription.status = SubscriptionStatus::Paused;
                        response.tx_instructions[0] = framed(action_prefix(
                            &response.details.resulting_subscription,
                            "keep",
                        ))
                        .remove(0);
                    }
                    "missing_revision" => {
                        response.tx_instructions.remove(1);
                    }
                    "extra_instruction" => response
                        .tx_instructions
                        .push(response.tx_instructions[0].clone()),
                    _ => unreachable!(),
                }
                Ok(json(&response))
            },
            Duration::ZERO,
        );
        let result = client
            .account_client()
            .unwrap()
            .subscriptions()
            .prepare_keep(&id())
            .await;
        assert!(
            matches!(result, Err(Error::ResponseBinding { .. })),
            "must reject {mutation}: {result:?}"
        );
    }
}

#[tokio::test]
async fn creation_requires_exactly_the_initial_live_revision() {
    for change in ["missing", "paused", "advanced", "false", "multiple"] {
        let base = client_with_base_url(base_url());
        let mut response = create_response(&base.account);
        let mut metadata = Metadata::default();
        metadata.insert(
            SUBSCRIPTION_METADATA_KEY.parse().unwrap(),
            Json::new(response.resulting_subscription.clone()),
        );
        if change != "missing" {
            let initial = revision(u64::from(change == "advanced"), change == "paused");
            metadata.insert(initial.key(), Json::new(change != "false"));
        }
        if change == "multiple" {
            metadata.insert(revision(1, true).key(), Json::new(true));
        }
        response.tx_instructions[0] = framed(vec![Register::nft(Nft::new(id(), metadata)).into()])
            .pop()
            .unwrap();
        let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
        let account = client.account_client().unwrap();
        assert!(
            matches!(
                account.subscriptions().prepare(&intent()).await,
                Err(Error::ResponseBinding {
                    field: "subscription_registration",
                    ..
                })
            ),
            "{change}"
        );
    }
}

#[tokio::test]
async fn creation_requires_the_billing_binding_in_addition_to_the_subscription_reference() {
    let foreign: NftId = "other$subscriptions.universal".parse().unwrap();
    let current = id();
    for binding in [None, Some((&foreign, true)), Some((&current, false))] {
        let base = client_with_base_url(base_url());
        let mut response = create_response(&base.account);
        response.tx_instructions[1] = framed(vec![billing_with_binding(
            &base.account,
            &response.resulting_subscription,
            binding,
        )])
        .pop()
        .unwrap();
        let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
        let account = client.account_client().unwrap();
        assert!(
            matches!(
                account.subscriptions().prepare(&intent()).await,
                Err(Error::ResponseBinding {
                    field: "billing_trigger_subscription",
                    ..
                })
            ),
            "{binding:?}"
        );
    }
}

#[tokio::test]
async fn creation_rejects_duplicate_trigger_ids_after_resolution() {
    for derive_usage in [false, true] {
        let base = client_with_base_url(base_url());
        let mut row = state(&base.account);
        if derive_usage {
            row.billing_trigger_id = format!("sub_usage_{}", Hash::new(id().to_string()))
                .parse()
                .unwrap();
        }
        let conflict = row.billing_trigger_id.clone();
        let mut request = intent();
        request.billing_trigger_id = Some(conflict.clone());
        request.usage_trigger_id = (!derive_usage).then(|| conflict.clone());
        let mut response = create_response_for_state(row);
        response.usage_trigger_id = Some(conflict.clone());
        response
            .tx_instructions
            .extend(framed(vec![usage_registration(
                &base.account,
                &conflict,
                wire::usage::program(&id()).unwrap(),
            )]));
        let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
        let account = client.account_client().unwrap();
        assert!(matches!(
            account.subscriptions().prepare(&request).await,
            Err(Error::ResponseBinding {
                field: "distinct_trigger_ids",
                ..
            })
        ));
    }
}

#[tokio::test]
async fn creation_rejects_precommit_even_when_the_plan_resolves_the_first_charge() {
    for first_charge_ms in [None, Some(1000)] {
        let base = client_with_base_url(base_url());
        let mut request = intent();
        request.first_charge_ms = first_charge_ms;
        let mut response = create_response(&base.account);
        response.tx_instructions[1] = framed(vec![immediate_billing(
            &base.account,
            &response.resulting_subscription,
        )])
        .pop()
        .unwrap();
        let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
        let account = client.account_client().unwrap();
        assert!(matches!(
            account.subscriptions().prepare(&request).await,
            Err(Error::ResponseBinding {
                field: "billing_trigger_schedule",
                ..
            })
        ));
    }
}

#[tokio::test]
async fn creation_binds_billing_and_usage_to_their_exact_programs() {
    for change in [
        "exact",
        "billing_runs_usage",
        "usage_runs_billing",
        "usage_for_other_subscription",
        "billing_header",
        "usage_header",
        "billing_trailing_word",
        "usage_trailing_word",
        "billing_truncated",
        "usage_truncated",
    ] {
        let mut billing = wire::SUBSCRIPTION_BILLING_PROGRAM.to_vec();
        let mut usage = wire::usage::program(&id()).unwrap();
        match change {
            "exact" => {}
            "billing_runs_usage" => billing.clone_from(&usage),
            "usage_runs_billing" => usage.clone_from(&billing),
            "usage_for_other_subscription" => {
                let other = "sub-2$subscriptions.universal".parse().unwrap();
                usage = wire::usage::program(&other).unwrap();
            }
            "billing_header" => billing[0] ^= 1,
            "usage_header" => usage[0] ^= 1,
            "billing_trailing_word" => billing.extend_from_slice(&[0; 4]),
            "usage_trailing_word" => usage.extend_from_slice(&[0; 4]),
            "billing_truncated" => billing.truncate(billing.len() - 4),
            "usage_truncated" => usage.truncate(usage.len() - 4),
            _ => unreachable!(),
        }
        let base = client_with_base_url(base_url());
        let usage_id: TriggerId = "sub-1-usage".parse().unwrap();
        let mut request = intent();
        request.usage_trigger_id = Some(usage_id.clone());
        let mut response = create_response(&base.account);
        response.usage_trigger_id = Some(usage_id.clone());
        // Reframe every variant so only the executable differs from a valid registration.
        let registrations = vec![
            billing_with_program(
                &base.account,
                &response.resulting_subscription,
                Some((&id(), true)),
                billing,
            ),
            usage_registration(&base.account, &usage_id, usage),
        ];
        response.tx_instructions.truncate(1);
        response
            .tx_instructions
            .extend(framed(registrations.clone()));
        let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
        let account = client.account_client().unwrap();
        let result = account.subscriptions().prepare(&request).await;
        if change == "exact" {
            let SubscriptionDraftArtifact::Instructions(actual) = result.unwrap().into_artifact()
            else {
                panic!("expected subscription creation instructions");
            };
            assert_eq!(&actual[1..], registrations.as_slice());
        } else {
            assert!(
                matches!(
                    result,
                    Err(Error::ResponseBinding {
                        operation: "subscriptions.prepare",
                        field: "trigger_executable",
                    })
                ),
                "{change}: {result:?}"
            );
        }
    }
}

#[tokio::test]
async fn owner_action_authenticates_registration_and_argument_free_invocation() {
    for change in [
        "registration_id",
        "billing_id",
        "executable",
        "repeats",
        "metadata",
        "call_id",
        "arguments",
        "write_instead_of_call",
        "extra_call",
    ] {
        let base = client_with_base_url(base_url());
        let request = wire::SubscriptionActionRequest {
            authority: base.account.clone(),
            charge_at_ms: None,
            cancel_mode: None,
        };
        let mut response = action_response(&base.account, "pause", &request);
        let row = &response.details.resulting_subscription;
        let mut guard = wire::owner::build(&owner_nft(id(), &state(&base.account)), row).unwrap();
        let mut call = ExecuteTrigger::new(guard.id().clone());
        let mut instructions = action_prefix(row, "pause");
        let expected = match change {
            "call_id" | "arguments" | "write_instead_of_call" => "subscription_owner_invocation",
            "extra_call" => "instruction_count",
            _ => "subscription_owner_guard",
        };
        match change {
            "registration_id" => guard.id = "sub-2-guard".parse().unwrap(),
            "billing_id" => {
                guard.id = row.billing_trigger_id.clone();
                call = ExecuteTrigger::new(guard.id().clone());
            }
            "executable" => {
                guard.action.executable = Executable::Ivm(IvmBytecode::from_compiled(
                    wire::usage::program(&id()).unwrap(),
                ));
            }
            "repeats" => guard.action.repeats = Repeats::Indefinitely,
            "metadata" => {
                guard
                    .action
                    .metadata
                    .insert("extra".parse().unwrap(), Json::new(true));
            }
            "call_id" => call = ExecuteTrigger::new(row.billing_trigger_id.clone()),
            "arguments" => call = call.with_args(norito::json!({"extra": true})),
            "write_instead_of_call" => {}
            "extra_call" => instructions.push(call.clone().into()),
            _ => unreachable!(),
        }
        instructions[0] = Register::trigger(guard).into();
        instructions[2] = if change == "write_instead_of_call" {
            SetKeyValue::nft(
                id(),
                SUBSCRIPTION_METADATA_KEY.parse().unwrap(),
                Json::new(row.clone()),
            )
            .into()
        } else {
            call.into()
        };
        response.tx_instructions = framed(instructions);
        let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
        let account = client.account_client().unwrap();
        let result = account.subscriptions().prepare_pause(&id()).await;
        assert!(
            matches!(result, Err(Error::ResponseBinding { field, .. }) if field == expected),
            "{change}: {result:?}"
        );
    }
}

#[tokio::test]
async fn guarded_pause_binds_the_snapshot_and_only_authorizes_the_status_change() {
    for change in [
        "paid",
        "failed",
        "invalid_invoice",
        "different_nft",
        "different_authority",
        "different_result",
        "other_source_status",
        "overwritten_schedule",
    ] {
        let base = client_with_base_url(base_url());
        let request = wire::SubscriptionActionRequest {
            authority: base.account.clone(),
            charge_at_ms: None,
            cancel_mode: None,
        };
        let mut response = action_response(&base.account, "pause", &request);
        let mut source = state(&base.account);
        let mut write = response.details.resulting_subscription.clone();
        let mut target = id();
        match change {
            "different_nft" => target = "other$subscriptions.universal".parse().unwrap(),
            "different_authority" => {
                source.subscriber = client_with_base_url(base_url()).account;
                write.subscriber = source.subscriber.clone();
            }
            "different_result" => write.next_charge_ms += 1,
            "other_source_status" => source.status = SubscriptionStatus::Suspended,
            "overwritten_schedule" => {
                write.next_charge_ms += 1;
                response.details.resulting_subscription = write.clone();
            }
            _ => {}
        }
        let mut expected = owner_nft(target, &source);
        if matches!(change, "paid" | "failed" | "invalid_invoice") {
            let invoice = SubscriptionInvoice {
                subscription_nft_id: id(),
                period_start_ms: 0,
                period_end_ms: 1000,
                attempted_at_ms: 1000,
                amount: Quantity::from(5_u32),
                asset_definition: plan_id(),
                status: if change == "paid" {
                    SubscriptionInvoiceStatus::Paid
                } else {
                    SubscriptionInvoiceStatus::Failed
                },
                tx_hash: None,
            };
            let value = if change == "invalid_invoice" {
                Json::new(false)
            } else {
                Json::new(invoice)
            };
            expected
                .content
                .insert(SUBSCRIPTION_INVOICE_METADATA_KEY.parse().unwrap(), value);
        }
        // Both instructions are internally consistent and use a genuine guard.
        // Binding the request and permitted transition is still the SDK's job.
        let guard = wire::owner::build(&expected, &write).unwrap();
        let call = ExecuteTrigger::new(guard.id().clone());
        let mut instructions = action_prefix(&response.details.resulting_subscription, "pause");
        instructions[0] = Register::trigger(guard).into();
        instructions[2] = call.into();
        response.tx_instructions = framed(instructions.clone());
        let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
        let account = client.account_client().unwrap();
        let result = account.subscriptions().prepare_pause(&id()).await;
        if change == "paid" {
            let SubscriptionDraftArtifact::Instructions(actual) = result.unwrap().into_artifact()
            else {
                panic!("expected a guarded pause");
            };
            assert_eq!(actual, instructions);
        } else {
            assert!(
                matches!(
                    result,
                    Err(Error::ResponseBinding {
                        field: "subscription_owner_guard",
                        ..
                    })
                ),
                "{change}: {result:?}"
            );
        }
    }
}

#[tokio::test]
async fn pause_requires_the_exact_next_revision_on_the_same_nft() {
    for (change, expected) in [
        ("missing", "instruction_count"),
        ("paused_source", "subscription_revision"),
        ("wrong_source_nft", "subscription_revision"),
        ("malformed_source", "subscription_revision"),
        ("other_metadata", "subscription_revision"),
        ("out_of_order", "subscription_revision"),
        ("wrong_nft", "subscription_revision_successor"),
        ("wrong_value", "subscription_revision_successor"),
        ("malformed", "subscription_revision_successor"),
        ("live", "subscription_revision_successor"),
        ("repeated", "subscription_revision_successor"),
        ("skipped", "subscription_revision_successor"),
        ("overflow", "subscription_revision_successor"),
    ] {
        let base = client_with_base_url(base_url());
        let request = wire::SubscriptionActionRequest {
            authority: base.account.clone(),
            charge_at_ms: None,
            cancel_mode: None,
        };
        let mut response = action_response(&base.account, "pause", &request);
        let mut instructions = action_prefix(&response.details.resulting_subscription, "pause");
        match change {
            "missing" => {
                instructions.remove(3);
            }
            "paused_source" => {
                instructions[1] = RemoveKeyValue::nft(id(), revision(7, true).key()).into()
            }
            "wrong_source_nft" => {
                instructions[1] = RemoveKeyValue::nft(
                    "other$subscriptions.universal".parse().unwrap(),
                    revision(7, false).key(),
                )
                .into();
            }
            "malformed_source" | "other_metadata" => {
                let key = if change == "malformed_source" {
                    "subscription_live_007"
                } else {
                    "subscription_invoice"
                };
                instructions[1] = RemoveKeyValue::nft(id(), key.parse().unwrap()).into();
            }
            "out_of_order" => instructions.swap(1, 2),
            "overflow" => {
                instructions[1] = RemoveKeyValue::nft(id(), revision(u64::MAX, false).key()).into();
                instructions[3] =
                    SetKeyValue::nft(id(), revision(0, true).key(), Json::new(true)).into();
            }
            _ => {
                let target = if change == "wrong_nft" {
                    "other$subscriptions.universal".parse().unwrap()
                } else {
                    id()
                };
                let key = match change {
                    "malformed" => "subscription_pause_008".parse().unwrap(),
                    "repeated" => revision(7, true).key(),
                    "skipped" => revision(9, true).key(),
                    _ => revision(8, change != "live").key(),
                };
                instructions[3] =
                    SetKeyValue::nft(target, key, Json::new(change != "wrong_value")).into();
            }
        }
        response.tx_instructions = framed(instructions);
        let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
        let account = client.account_client().unwrap();
        let result = account.subscriptions().prepare_pause(&id()).await;
        assert!(
            matches!(result, Err(Error::ResponseBinding { field, .. }) if field == expected),
            "{change}: {result:?}"
        );
    }
}

#[tokio::test]
async fn immediate_cancel_consumes_either_revision_without_writing_a_successor() {
    for change in [
        "live",
        "paused",
        "maximum",
        "mismatch",
        "missing",
        "successor",
    ] {
        let base = client_with_base_url(base_url());
        let request = wire::SubscriptionActionRequest {
            authority: base.account.clone(),
            charge_at_ms: None,
            cancel_mode: Some(SubscriptionCancelMode::Immediate),
        };
        let mut response = action_response(&base.account, "cancel", &request);
        let row = &response.details.resulting_subscription;
        let mut instructions = action_prefix(row, "cancel");
        match change {
            "live" => {}
            "paused" | "maximum" => {
                let number = if change == "maximum" { u64::MAX } else { 7 };
                instructions = owner_prefix(row, "cancel", revision(number, true));
            }
            "mismatch" => {
                instructions[1] = RemoveKeyValue::nft(id(), revision(7, true).key()).into();
            }
            "missing" => {
                instructions.remove(1);
            }
            "successor" => instructions
                .push(SetKeyValue::nft(id(), revision(8, false).key(), Json::new(true)).into()),
            _ => unreachable!(),
        }
        response.tx_instructions = framed(instructions);
        let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
        let account = client.account_client().unwrap();
        let result = account
            .subscriptions()
            .prepare_cancel(&id(), SubscriptionCancelMode::Immediate)
            .await;
        if matches!(change, "live" | "paused" | "maximum") {
            result.unwrap();
        } else {
            let expected = if change == "mismatch" {
                "subscription_owner_guard"
            } else {
                "instruction_count"
            };
            assert!(
                matches!(result, Err(Error::ResponseBinding { field, .. }) if field == expected),
                "{change}: {result:?}"
            );
        }
    }
}

#[tokio::test]
async fn pause_and_immediate_cancel_must_consume_the_exact_binding_before_unregistering() {
    for (action, paused) in [("pause", false), ("cancel", false), ("cancel", true)] {
        for (change, expected) in [
            ("exact", None),
            ("missing", Some("instruction_count")),
            ("foreign", Some("billing_trigger_binding")),
            ("swapped", Some("billing_trigger_binding")),
            ("wrong_trigger", Some("billing_trigger_removal")),
        ] {
            let base = client_with_base_url(base_url());
            let request = wire::SubscriptionActionRequest {
                authority: base.account.clone(),
                charge_at_ms: None,
                cancel_mode: (action == "cancel").then_some(SubscriptionCancelMode::Immediate),
            };
            let mut response = action_response(&base.account, action, &request);
            response.details.billing_trigger_operation = "unregister".to_owned();
            let row = &response.details.resulting_subscription;
            let mut instructions = owner_prefix(row, action, revision(7, paused));
            let index = instructions.len();
            if change != "missing" {
                let source = if change == "foreign" {
                    "other$subscriptions.universal".parse().unwrap()
                } else {
                    id()
                };
                instructions.push(take_billing_binding(row, &source));
            }
            let target = if change == "wrong_trigger" {
                "sub-2-bill".parse().unwrap()
            } else {
                row.billing_trigger_id.clone()
            };
            instructions.push(Unregister::trigger(target).into());
            if change == "swapped" {
                instructions.swap(index, index + 1);
            }
            response.tx_instructions = framed(instructions.clone());
            let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
            let account = client.account_client().unwrap();
            let private = account.subscriptions();
            let result = if action == "cancel" {
                private
                    .prepare_cancel(&id(), SubscriptionCancelMode::Immediate)
                    .await
            } else {
                private.prepare_pause(&id()).await
            };
            if let Some(expected) = expected {
                assert!(
                    matches!(result, Err(Error::ResponseBinding { field, .. }) if field == expected),
                    "{action} paused={paused} {change}: {result:?}"
                );
            } else {
                let SubscriptionDraftArtifact::Instructions(actual) =
                    result.unwrap().into_artifact()
                else {
                    panic!("expected a trigger removal draft");
                };
                assert_eq!(actual, instructions);
            }
        }
    }
}

#[tokio::test]
async fn only_charge_now_without_a_timestamp_requires_precommit() {
    for (action, charge_at_ms, precommit, valid) in [
        ("charge-now", None, true, true),
        ("charge-now", None, false, false),
        ("charge-now", Some(1000), true, false),
        ("charge-now", Some(1000), false, true),
        ("resume", None, true, false),
        ("resume", None, false, true),
        ("resume", Some(1000), true, false),
    ] {
        let base = client_with_base_url(base_url());
        let request = wire::SubscriptionActionRequest {
            authority: base.account.clone(),
            charge_at_ms,
            cancel_mode: None,
        };
        let mut response = action_response(&base.account, action, &request);
        let row = &response.details.resulting_subscription;
        let registration = if precommit {
            immediate_billing(&base.account, row)
        } else {
            billing(&base.account, row)
        };
        let mut expected = action_prefix(row, action);
        expected.push(registration);
        response.tx_instructions = framed(expected.clone());
        let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
        let account = client.account_client().unwrap();
        let private = account.subscriptions();
        let result = if action == "charge-now" {
            private.prepare_charge(&id(), charge_at_ms).await
        } else {
            private.prepare_resume(&id(), charge_at_ms).await
        };
        if valid {
            let SubscriptionDraftArtifact::Instructions(actual) = result.unwrap().into_artifact()
            else {
                panic!("expected billing instructions");
            };
            assert_eq!(actual, expected);
        } else {
            assert!(
                matches!(
                    result,
                    Err(Error::ResponseBinding {
                        field: "billing_trigger_schedule",
                        ..
                    })
                ),
                "{action} {charge_at_ms:?} precommit={precommit}: {result:?}"
            );
        }
    }
}

#[tokio::test]
async fn rescheduling_checks_the_revision_before_trigger_replacement() {
    for action in ["resume", "charge-now"] {
        for change in [
            "exact",
            "wrong_source",
            "paused_successor",
            "swapped",
            "missing",
            "missing_binding",
            "foreign_binding",
            "foreign_replacement",
            "usage_program",
        ] {
            let base = client_with_base_url(base_url());
            let request = wire::SubscriptionActionRequest {
                authority: base.account.clone(),
                charge_at_ms: Some(2_000),
                cancel_mode: None,
            };
            let mut response = action_response(&base.account, action, &request);
            response.details.billing_trigger_operation = "replace".to_owned();
            let row = &response.details.resulting_subscription;
            let mut instructions = action_prefix(row, action);
            instructions.push(take_billing_binding(row, &id()));
            instructions.push(Unregister::trigger(row.billing_trigger_id.clone()).into());
            instructions.push(billing(&base.account, row));
            let expected = match change {
                "exact" => None,
                "wrong_source" => {
                    instructions[1] =
                        RemoveKeyValue::nft(id(), revision(7, action != "resume").key()).into();
                    Some("subscription_revision")
                }
                "paused_successor" => {
                    instructions[3] =
                        SetKeyValue::nft(id(), revision(8, true).key(), Json::new(true)).into();
                    Some("subscription_revision_successor")
                }
                "swapped" => {
                    instructions.swap(5, 6);
                    Some("billing_trigger_removal")
                }
                "missing" => {
                    instructions.remove(1);
                    Some("instruction_count")
                }
                "missing_binding" => {
                    instructions.remove(4);
                    Some("instruction_count")
                }
                "foreign_binding" => {
                    instructions[4] = take_billing_binding(
                        row,
                        &"other$subscriptions.universal".parse().unwrap(),
                    );
                    Some("billing_trigger_binding")
                }
                "foreign_replacement" => {
                    let foreign = "other$subscriptions.universal".parse().unwrap();
                    instructions[6] =
                        billing_with_binding(&base.account, row, Some((&foreign, true)));
                    Some("billing_trigger_subscription")
                }
                "usage_program" => {
                    instructions[6] = billing_with_program(
                        &base.account,
                        row,
                        Some((&id(), true)),
                        wire::usage::program(&id()).unwrap(),
                    );
                    Some("trigger_executable")
                }
                _ => unreachable!(),
            };
            response.tx_instructions = framed(instructions.clone());
            let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
            let account = client.account_client().unwrap();
            let private = account.subscriptions();
            let result = if action == "resume" {
                private.prepare_resume(&id(), request.charge_at_ms).await
            } else {
                private.prepare_charge(&id(), request.charge_at_ms).await
            };
            if let Some(expected) = expected {
                assert!(
                    matches!(result, Err(Error::ResponseBinding { field, .. }) if field == expected),
                    "{action} {change}: {result:?}"
                );
            } else {
                let SubscriptionDraftArtifact::Instructions(actual) =
                    result.unwrap().into_artifact()
                else {
                    panic!("expected a trigger replacement draft");
                };
                assert_eq!(actual, instructions);
            }
        }
    }
}

#[tokio::test]
async fn interface_cancellation_changes_consume_and_restore_the_exact_live_trigger_binding() {
    for action in ["cancel", "keep"] {
        for change in [
            "exact",
            "missing",
            "missing_removal",
            "other_trigger",
            "other_nft",
            "other_key",
            "wrong_trigger_removal",
            "wrong_binding_removal",
            "false",
            "swapped",
            "out_of_order",
            "paused",
        ] {
            let base = client_with_base_url(base_url());
            let request = wire::SubscriptionActionRequest {
                authority: base.account.clone(),
                charge_at_ms: None,
                cancel_mode: (action == "cancel").then_some(SubscriptionCancelMode::PeriodEnd),
            };
            let mut response = action_response(&base.account, action, &request);
            if change == "paused" {
                response.details.resulting_subscription.status = SubscriptionStatus::Paused;
            }
            let row = response.details.resulting_subscription.clone();
            let mut instructions = action_prefix(&row, action);
            let foreign: NftId = "other$subscriptions.universal".parse().unwrap();
            let binding = wire::subscription_billing_binding_key(&id());
            instructions.push(match change {
                "wrong_trigger_removal" => {
                    RemoveKeyValue::trigger("sub-2-bill".parse().unwrap(), binding.clone()).into()
                }
                "wrong_binding_removal" => take_billing_binding(&row, &foreign),
                _ => take_billing_binding(&row, &id()),
            });
            if change != "missing" {
                let target = if change == "other_trigger" {
                    "sub-2-bill".parse().unwrap()
                } else {
                    row.billing_trigger_id.clone()
                };
                let key = match change {
                    "other_nft" => wire::subscription_billing_binding_key(&foreign),
                    "other_key" => SUBSCRIPTION_TRIGGER_REF_METADATA_KEY.parse().unwrap(),
                    _ => binding,
                };
                instructions
                    .push(SetKeyValue::trigger(target, key, Json::new(change != "false")).into());
            }
            if change == "out_of_order" {
                instructions.swap(3, 4);
            } else if change == "swapped" {
                instructions.swap(4, 5);
            } else if change == "missing_removal" {
                instructions.remove(4);
            }
            response.tx_instructions = framed(instructions.clone());
            let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
            let account = client.account_client().unwrap();
            let private = account.subscriptions();
            let result = if action == "cancel" {
                private
                    .prepare_cancel(&id(), SubscriptionCancelMode::PeriodEnd)
                    .await
            } else {
                private.prepare_keep(&id()).await
            };
            if change == "exact" {
                let draft = result.unwrap();
                assert_eq!(draft.resulting_subscription(), Some(&row));
                let SubscriptionDraftArtifact::Instructions(actual) = draft.into_artifact() else {
                    panic!("expected a cancellation instruction draft");
                };
                assert_eq!(actual, instructions);
            } else {
                let expected = match change {
                    "missing" | "missing_removal" => "instruction_count",
                    "out_of_order" => "subscription_revision_successor",
                    "wrong_trigger_removal" | "wrong_binding_removal" | "swapped" => {
                        "billing_trigger_binding"
                    }
                    "paused" => "resulting_subscription_state",
                    _ => "billing_trigger_guard",
                };
                assert!(
                    matches!(result, Err(Error::ResponseBinding { field, .. }) if field == expected),
                    "{action} {change}: {result:?}"
                );
            }
        }
    }
}

#[test]
fn blocking_subscription_contexts_reuse_async_dispatch_and_reject_nested_runtimes() {
    let base = client_with_base_url(base_url());
    let responder_client = base.clone();
    let (client, _, calls) = attach(
        base,
        move |snapshot| Ok(respond(&responder_client, snapshot)),
        Duration::ZERO,
    );
    let account = blocking::AccountClient::from_client(client.account_client().unwrap()).unwrap();
    account.subscriptions().prepare_pause(&id()).unwrap();
    account.clone().subscriptions().prepare_keep(&id()).unwrap();
    account.subscriptions().get(&id()).unwrap();
    let public = blocking::Client::from_client(client).unwrap();
    public
        .list_page(&Collection::SubscriptionPlans, &ListQuery::new())
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        assert!(matches!(
            account.subscriptions().prepare_keep(&id()),
            Err(Error::Blocking(
                blocking::BlockingCallError::AsyncRuntime { .. }
            ))
        ));
        assert!(matches!(
            public.list_page(&Collection::Subscriptions, &ListQuery::new()),
            Err(Error::Blocking(
                blocking::BlockingCallError::AsyncRuntime { .. }
            ))
        ));
        drop(account);
        drop(public);
    });
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

#[test]
fn subscription_context_futures_are_send_and_drafts_stay_compact() {
    fn require_send<F: std::future::Future + Send>(_: F) {}

    assert!(std::mem::size_of::<SubscriptionDraftArtifact>() <= 4 * std::mem::size_of::<usize>());
    let client = client_with_base_url(base_url());
    let account = client.account_client().unwrap();
    let public = client.subscriptions();
    let private = account.subscriptions();
    require_send(client.list_page(&Collection::SubscriptionPlans, &ListQuery::new()));
    require_send(client.list_page(&Collection::Subscriptions, &ListQuery::new()));
    require_send(public.get(&id()));
    require_send(private.get(&id()));
    require_send(private.prepare_plan(&plan_id(), &plan(client.account.clone())));
    require_send(private.prepare(&intent()));
    require_send(private.prepare_pause(&id()));
    require_send(private.prepare_resume(&id(), Some(2000)));
    require_send(private.prepare_cancel(&id(), SubscriptionCancelMode::PeriodEnd));
    require_send(private.prepare_keep(&id()));
    require_send(private.prepare_charge(&id(), Some(3000)));
    require_send(private.prepare_usage(&id(), &usage_intent()));
}

#[tokio::test]
async fn subscription_owner_rescheduling_rejects_pending_attempts() {
    for (action, failures) in [
        ("pause", 1),
        ("resume", 1),
        ("charge-now", 1),
        ("charge-now", 0),
    ] {
        let base = client_with_base_url(base_url());
        let request = wire::SubscriptionActionRequest {
            authority: base.account.clone(),
            charge_at_ms: (action != "pause").then_some(2_000),
            cancel_mode: None,
        };
        let mut response = action_response(&base.account, action, &request);
        let row = &mut response.details.resulting_subscription;
        row.failure_count = failures;
        if failures == 0 {
            row.status = SubscriptionStatus::PastDue;
        }
        response.tx_instructions[0] = framed(action_prefix(row, action)).remove(0);
        let (client, _, _) = attach(base, move |_| Ok(json(&response)), Duration::ZERO);
        let account = client.account_client().unwrap();
        let private = account.subscriptions();
        let result = match action {
            "pause" => private.prepare_pause(&id()).await,
            "resume" => private.prepare_resume(&id(), request.charge_at_ms).await,
            _ => private.prepare_charge(&id(), request.charge_at_ms).await,
        };
        assert!(
            matches!(
                result,
                Err(Error::ResponseBinding {
                    field: "resulting_subscription_state",
                    ..
                })
            ),
            "{action}: {result:?}"
        );
    }
}
