//! Integration tests for Torii subscription endpoints.
#![cfg(feature = "app_api")]
use crate::fixtures;
use axum::{
    body::Body,
    extract::connect_info::ConnectInfo,
    http::{Request, header::CONTENT_TYPE},
    response::Response,
};
use http::StatusCode;
use http_body_util::BodyExt as _;
use iroha_core::{
    kiso::KisoHandle,
    query::store::LiveQueryStore,
    queue::Queue,
    smartcontracts::{Execute, triggers::set::SetReadOnly},
    state::{State, World, WorldReadOnly},
};
use iroha_data_model::{
    HasMetadata, Registrable,
    account::Account,
    asset::{AssetDefinition, AssetDefinitionId},
    block::BlockHeader,
    domain::Domain,
    events::time::{ExecutionTime, Schedule, TimeEventFilter},
    isi::{
        InstructionBox, InstructionType, Register, RemoveKeyValue, SetKeyValue, Unregister,
        decode_instruction_from_pair,
        error::{InstructionExecutionError, RepetitionError},
    },
    nft::{Nft, NftId},
    prelude::Repeats,
    query::error::FindError,
    subscription::{
        SUBSCRIPTION_INVOICE_METADATA_KEY, SUBSCRIPTION_METADATA_KEY,
        SUBSCRIPTION_PLAN_METADATA_KEY, SUBSCRIPTION_TRIGGER_REF_METADATA_KEY, SubscriptionBillFor,
        SubscriptionBilling, SubscriptionCadence, SubscriptionFixedPeriodCadence,
        SubscriptionFixedPricing, SubscriptionInvoice, SubscriptionInvoiceStatus, SubscriptionPlan,
        SubscriptionPricing, SubscriptionState, SubscriptionStatus, SubscriptionTriggerRef,
    },
    transaction::{
        Executable, FeePaymentIntent, IvmBytecode, SignedTransaction, TransactionBuilder,
    },
    trigger::{Trigger, TriggerId, action::Action},
};
use iroha_model_base::domain::DomainId;
use iroha_model_base::metadata::Metadata;
use iroha_model_base::name::Name;
use iroha_primitives::{
    json::Json as IrohaJson,
    numeric::{NumericSpec, Quantity},
};
use iroha_test_samples::{ALICE_ID, BOB_ID, BOB_KEYPAIR};
use iroha_torii::{MaybeTelemetry, OnlinePeersProvider, Torii, json_entry, json_object};
use iroha_torii_shared::subscriptions::{
    SubscriptionActionRequest, SubscriptionCancelMode, SubscriptionCreateRequest,
    SubscriptionRevision, subscription_billing_binding_key,
};
use mv::storage::StorageReadOnly;
use std::{net::SocketAddr, num::NonZeroU64, str::FromStr as _, sync::Arc};
use tower::ServiceExt as _;
struct SubscriptionHarness {
    app: fixtures::CommittedToriiRouterRuntime,
    state: Arc<State>,
    queue: Arc<Queue>,
    charge_asset_id: AssetDefinitionId,
    plan_id: AssetDefinitionId,
    subscription_id: NftId,
    billing_trigger_id: TriggerId,
    _data_dir: iroha_torii::test_utils::TestDataDirGuard,
}
impl SubscriptionHarness {
    async fn shutdown(self) {
        self.app.shutdown().await;
    }
}
fn build_subscription_plan(charge_asset_id: AssetDefinitionId) -> SubscriptionPlan {
    SubscriptionPlan {
        provider: ALICE_ID.clone(),
        billing: SubscriptionBilling {
            cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                period_ms: 1_000,
            }),
            bill_for: SubscriptionBillFor::NextPeriod,
            retry_backoff_ms: 500,
            max_failures: 3,
            grace_ms: 1_000,
        },
        pricing: SubscriptionPricing::Fixed(SubscriptionFixedPricing {
            amount: Quantity::from(25_u32),
            asset_definition: charge_asset_id,
        }),
    }
}
fn build_subscription_state(
    plan_id: AssetDefinitionId,
    billing_trigger_id: TriggerId,
    status: SubscriptionStatus,
    failure_count: u32,
) -> SubscriptionState {
    SubscriptionState {
        plan_id,
        provider: ALICE_ID.clone(),
        subscriber: BOB_ID.clone(),
        status,
        current_period_start_ms: 1_000,
        current_period_end_ms: 2_000,
        next_charge_ms: 3_000,
        cancel_at_period_end: false,
        cancel_at_ms: None,
        failure_count,
        usage_accumulated: std::collections::BTreeMap::new(),
        billing_trigger_id,
    }
}
fn build_subscription_invoice(
    subscription_id: NftId,
    charge_asset_id: AssetDefinitionId,
    status: SubscriptionInvoiceStatus,
) -> SubscriptionInvoice {
    SubscriptionInvoice {
        subscription_nft_id: subscription_id,
        period_start_ms: 1_000,
        period_end_ms: 2_000,
        attempted_at_ms: 2_500,
        amount: Quantity::from(25_u32),
        asset_definition: charge_asset_id,
        status,
        tx_hash: None,
    }
}
fn billing_trigger(trigger_id: TriggerId, subscription_id: NftId, start_ms: u64) -> Trigger {
    use ivm_abi::encoding::wide;
    let mut program = ivm::ProgramMetadata::default().encode();
    program.extend_from_slice(
        &wide::encode_scall(ivm::syscalls::SYSCALL_SUBSCRIPTION_BILL).to_le_bytes(),
    );
    program.extend_from_slice(&wide::encode_halt().to_le_bytes());
    let mut metadata = Metadata::default();
    metadata.insert(
        subscription_billing_binding_key(&subscription_id),
        IrohaJson::new(true),
    );
    metadata.insert(
        SUBSCRIPTION_TRIGGER_REF_METADATA_KEY.parse().unwrap(),
        IrohaJson::new(SubscriptionTriggerRef {
            subscription_nft_id: subscription_id,
        }),
    );
    Trigger::new(
        trigger_id,
        Action::new(
            Executable::Ivm(IvmBytecode::from_compiled(program)),
            Repeats::Exactly(1),
            BOB_ID.clone(),
            TimeEventFilter(ExecutionTime::Schedule(Schedule {
                start_ms,
                period_ms: None,
            })),
        )
        .expect("trigger action fixture satisfies validation invariants")
        .with_metadata(metadata),
    )
}
// Exercise a committed revision that cannot be inferred from block height.
const PAUSED: SubscriptionRevision = SubscriptionRevision {
    number: 7,
    paused: true,
};

fn build_subscription_harness(status: SubscriptionStatus) -> SubscriptionHarness {
    build_harness_with_invoice(status, 0, SubscriptionInvoiceStatus::Paid)
}

fn build_harness_with_invoice(
    status: SubscriptionStatus,
    failure_count: u32,
    invoice_status: SubscriptionInvoiceStatus,
) -> SubscriptionHarness {
    let data_dir = iroha_torii::test_utils::TestDataDirGuard::new();
    let mut cfg = iroha_torii::test_utils::mk_minimal_root_cfg();
    let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
    let charge_asset_id = AssetDefinitionId::derive_from_components(
        domain_id.clone(),
        Name::from_str("fee").expect("asset name"),
    );
    let plan_id = AssetDefinitionId::derive_from_components(
        domain_id.clone(),
        Name::from_str("subscription_plan").expect("asset name"),
    );
    let subscription_id = NftId::of(
        domain_id.clone(),
        Name::from_str("subscription").expect("subscription name"),
    );
    let billing_trigger_id: TriggerId = "bill_subscription_router".parse().expect("trigger id");
    let mut metadata = Metadata::default();
    let revision = if status == SubscriptionStatus::Paused {
        PAUSED
    } else {
        SubscriptionRevision::INITIAL
    };
    metadata.insert(revision.key(), IrohaJson::new(true));
    metadata.insert(
        Name::from_str(SUBSCRIPTION_METADATA_KEY).expect("subscription metadata key"),
        IrohaJson::new(build_subscription_state(
            plan_id.clone(),
            billing_trigger_id.clone(),
            status,
            failure_count,
        )),
    );
    metadata.insert(
        Name::from_str(SUBSCRIPTION_INVOICE_METADATA_KEY).expect("invoice metadata key"),
        IrohaJson::new(build_subscription_invoice(
            subscription_id.clone(),
            charge_asset_id.clone(),
            invoice_status,
        )),
    );
    let domain = Domain::new(domain_id).build(&ALICE_ID);
    let provider_account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let subscriber_account = Account::new(BOB_ID.clone()).build(&BOB_ID);
    let mut plan_definition = AssetDefinition::new(
        plan_id.clone(),
        "subscription_plan".to_owned(),
        NumericSpec::integer(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    )
    .build(&ALICE_ID);
    plan_definition.metadata.insert(
        Name::from_str(SUBSCRIPTION_PLAN_METADATA_KEY).expect("plan metadata key"),
        IrohaJson::new(build_subscription_plan(charge_asset_id.clone())),
    );
    let charge_asset_definition = AssetDefinition::new(
        charge_asset_id.clone(),
        "fee".to_owned(),
        NumericSpec::integer(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    )
    .build(&ALICE_ID);
    let nft = Nft::new(subscription_id.clone(), metadata).build(&BOB_ID);
    let world = World::with_assets(
        [domain],
        [provider_account, subscriber_account],
        [plan_definition, charge_asset_definition],
        [],
        [nft],
    );
    // Alice owns the domain. Holding the NFT alone grants Bob neither
    // permission to update its metadata nor to register the second NFT.
    use iroha_data_model::isi::Grant;
    use iroha_executor_data_model::permission::nft::{CanModifyNftMetadata, CanRegisterNft};
    let subscriber_grants = vec![
        Grant::account_permission(
            CanModifyNftMetadata {
                nft: subscription_id.clone(),
            },
            BOB_ID.clone(),
        )
        .into(),
        Grant::account_permission(
            CanModifyNftMetadata {
                nft: "second-subscription$wonderland.universal".parse().unwrap(),
            },
            BOB_ID.clone(),
        )
        .into(),
        Grant::account_permission(
            CanModifyNftMetadata {
                nft: "new-subscription$wonderland.universal".parse().unwrap(),
            },
            BOB_ID.clone(),
        )
        .into(),
        Grant::account_permission(
            CanRegisterNft {
                domain: subscription_id.domain().clone(),
            },
            BOB_ID.clone(),
        )
        .into(),
    ];
    let native_chain = fixtures::commit_signed_genesis(&mut cfg, world, subscriber_grants);
    let state = native_chain.state().clone();
    let (kiso, _child) = KisoHandle::start(cfg.clone());
    {
        let expected_height = u64::try_from(state.view().height())
            .unwrap_or(0)
            .saturating_add(1);
        let header = BlockHeader::new(
            NonZeroU64::new(expected_height).expect("height > 0"),
            None,
            None,
            0,
            0,
        );
        let mut block = state.block(header);
        let mut stx = block.transaction();
        Register::trigger(billing_trigger(
            billing_trigger_id.clone(),
            subscription_id.clone(),
            3_000,
        ))
        .execute(&BOB_ID, &mut stx)
        .expect("register billing trigger");
        stx.apply();
        block
            .commit_world_overlay_for_testing()
            .expect("commit trigger registration");
    }
    let queue_cfg = iroha_config::parameters::actual::Queue::default();
    let events_sender: iroha_core::EventsSender = tokio::sync::broadcast::channel(1).0;
    let queue = Arc::new(Queue::from_config(queue_cfg, events_sender));
    let (peers_tx, peers_rx) = tokio::sync::watch::channel(<_>::default());
    let _ = peers_tx;
    let torii = Torii::new_with_handle(
        state.chain_id_ref().clone(),
        *state.network_id_ref(),
        kiso,
        cfg.torii.clone(),
        queue.clone(),
        tokio::sync::broadcast::channel(1).0,
        LiveQueryStore::start_test(),
        native_chain.kura().clone(),
        state.clone(),
        cfg.common.key_pair.clone(),
        OnlinePeersProvider::new(peers_rx),
        None,
        iroha_torii::test_utils::with_private_settlement_test_signers(
            iroha_torii::ToriiRuntimeDeps::new(
                build_identity_test_fixture::build_identity(),
                MaybeTelemetry::disabled(),
            ),
            &iroha_torii::test_utils::private_settlement_test_node_key(),
        ),
    )
    .expect("valid Torii subscription fixture");
    SubscriptionHarness {
        app: fixtures::CommittedToriiRouterRuntime::new(
            torii
                .api_router_for_tests()
                .expect("test Torii router initializes"),
            native_chain,
        ),
        state,
        queue,
        charge_asset_id,
        plan_id,
        subscription_id,
        billing_trigger_id,
        _data_dir: data_dir,
    }
}
async fn call_app(app: &axum::Router, mut request: Request<Body>) -> Response {
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 0))));
    app.clone().oneshot(request).await.expect("router responds")
}
fn signed_bob_mutation(
    network_id: &iroha_data_model::NetworkId,
    uri: &str,
    body: &str,
) -> Request<Body> {
    fixtures::app_signed_request(
        network_id,
        &BOB_ID,
        &BOB_KEYPAIR,
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_owned()))
            .expect("request"),
        body.as_bytes(),
    )
}
async fn response_json(resp: Response) -> norito::json::Value {
    let body = resp
        .into_body()
        .collect()
        .await
        .expect("response body")
        .to_bytes();
    norito::json::from_slice(&body).expect("valid json response")
}
#[tokio::test]
async fn subscription_mutation_routes_are_registered() {
    let harness = build_subscription_harness(SubscriptionStatus::Paused);
    let subscription_id = harness.subscription_id.to_string();
    for uri in [
        "/v1/subscriptions/plans".to_owned(),
        "/v1/subscriptions".to_owned(),
        format!("/v1/subscriptions/{subscription_id}/pause"),
        format!("/v1/subscriptions/{subscription_id}/resume"),
        format!("/v1/subscriptions/{subscription_id}/cancel"),
        format!("/v1/subscriptions/{subscription_id}/keep"),
        format!("/v1/subscriptions/{subscription_id}/usage"),
        format!("/v1/subscriptions/{subscription_id}/charge-now"),
    ] {
        let body = "{}";
        let resp = call_app(
            &harness.app,
            signed_bob_mutation(harness.state.network_id_ref(), &uri, body),
        )
        .await;
        assert!(
            !matches!(
                resp.status(),
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ),
            "subscription route `{uri}` should be registered"
        );
    }
    harness.shutdown().await;
}
#[tokio::test]
async fn subscription_list_and_get_return_generic_plan_metadata() {
    let harness = build_subscription_harness(SubscriptionStatus::Paused);
    let subscription_id = harness.subscription_id.to_string();
    let list_resp = call_app(
        &harness.app,
        Request::builder()
            .uri("/v1/subscriptions")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_json = response_json(list_resp).await;
    let items = list_json["items"].as_array().expect("items array");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"].as_str(), Some(subscription_id.as_str()));
    let list_plan: SubscriptionPlan =
        norito::json::from_value(items[0]["plan"].clone()).expect("subscription plan");
    assert_eq!(list_plan.provider, *ALICE_ID);
    assert_eq!(items[0]["status"].as_str(), Some("paused"));
    let list_invoice: SubscriptionInvoice =
        norito::json::from_value(items[0]["invoice"].clone()).expect("subscription invoice");
    assert_eq!(list_invoice.asset_definition, harness.charge_asset_id);
    let get_resp = call_app(
        &harness.app,
        Request::builder()
            .uri(format!("/v1/subscriptions/{subscription_id}"))
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(get_resp.status(), StatusCode::OK);
    let get_json = response_json(get_resp).await;
    let get_plan: SubscriptionPlan =
        norito::json::from_value(get_json["plan"].clone()).expect("subscription plan");
    assert_eq!(get_plan.provider, *ALICE_ID);
    let get_state: SubscriptionState =
        norito::json::from_value(get_json["subscription"].clone()).expect("subscription state");
    assert_eq!(get_state.status, SubscriptionStatus::Paused);
    let get_invoice: SubscriptionInvoice =
        norito::json::from_value(get_json["invoice"].clone()).expect("subscription invoice");
    assert_eq!(get_invoice.asset_definition, harness.charge_asset_id);
    harness.shutdown().await;
}
fn decode_draft(wire: &norito::json::Value) -> InstructionBox {
    let payload = hex::decode(wire["payload_hex"].as_str().expect("draft payload"))
        .expect("hexadecimal instruction bytes");
    decode_instruction_from_pair(wire["wire_id"].as_str().expect("instruction ID"), &payload)
        .expect("decode the drafted instruction")
}

fn billing_action(harness: &SubscriptionHarness) -> Action {
    let view = harness.state.view();
    let triggers = view.world().triggers();
    let stored = triggers
        .time_triggers()
        .get(&harness.billing_trigger_id)
        .cloned()
        .expect("registered billing trigger");
    triggers.get_original_action(stored).unwrap()
}

fn remove_binding(harness: &SubscriptionHarness) -> InstructionBox {
    RemoveKeyValue::trigger(
        harness.billing_trigger_id.clone(),
        subscription_billing_binding_key(&harness.subscription_id),
    )
    .into()
}

fn assert_revision_change(
    response: &norito::json::Value,
    harness: &SubscriptionHarness,
    current: SubscriptionRevision,
    successor: Option<SubscriptionRevision>,
    trigger_actions: &[InstructionBox],
) {
    let instructions = response["tx_instructions"]
        .as_array()
        .expect("action draft");
    let row: SubscriptionState =
        norito::json::from_value(response["details"]["resulting_subscription"].clone())
            .expect("draft subscription");
    let id = &harness.subscription_id;
    let view = harness.state.view();
    let nft = view.world().nft(id).expect("committed subscription");
    let mut before = Nft {
        id: id.clone(),
        content: nft.content.clone(),
        owned_by: nft.owned_by.clone(),
    };
    assert_eq!(
        before.content.remove(&current.key()),
        Some(IrohaJson::new(true))
    );
    let guard = iroha_torii_shared::subscriptions::owner::build(&before, &row).unwrap();
    let guard_id = guard.id.clone();
    let mut expected = vec![
        InstructionBox::from(Register::trigger(guard)),
        InstructionBox::from(RemoveKeyValue::nft(id.clone(), current.key())),
        InstructionBox::from(iroha_data_model::isi::ExecuteTrigger::new(guard_id)),
    ];
    if let Some(next) = successor {
        expected.push(SetKeyValue::nft(id.clone(), next.key(), IrohaJson::new(true)).into());
    }
    expected.extend_from_slice(trigger_actions);
    assert_eq!(
        instructions.iter().map(decode_draft).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(nft.content.get(&current.key()), Some(&IrohaJson::new(true)));
    if let Some(next) = successor {
        assert!(nft.content.get(&next.key()).is_none());
    }
    assert_eq!(harness.queue.queued_len(), 0);
}

async fn post_action(
    harness: &SubscriptionHarness,
    action: &str,
    charge_at_ms: Option<u64>,
    cancel_mode: Option<SubscriptionCancelMode>,
) -> Response {
    let uri = format!("/v1/subscriptions/{}/{action}", harness.subscription_id);
    let body = norito::json::to_json(&SubscriptionActionRequest {
        authority: BOB_ID.clone(),
        charge_at_ms,
        cancel_mode,
    })
    .unwrap();
    call_app(
        &harness.app,
        signed_bob_mutation(harness.state.network_id_ref(), &uri, &body),
    )
    .await
}

async fn action_draft(
    harness: &SubscriptionHarness,
    action: &str,
    charge_at_ms: Option<u64>,
    cancel_mode: Option<SubscriptionCancelMode>,
) -> norito::json::Value {
    let response = post_action(harness, action, charge_at_ms, cancel_mode).await;
    assert_eq!(response.status(), StatusCode::OK, "{action}");
    response_json(response).await
}

fn sign_draft(
    harness: &SubscriptionHarness,
    draft: &norito::json::Value,
    created_ms: u64,
) -> SignedTransaction {
    let instructions = draft["tx_instructions"]
        .as_array()
        .unwrap()
        .iter()
        .map(decode_draft)
        .collect::<Vec<_>>();
    let mut builder = TransactionBuilder::new(
        *harness.state.network_id_ref(),
        BOB_ID.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(std::time::Duration::from_millis(created_ms));
    builder
        .with_instructions(instructions)
        .sign(BOB_KEYPAIR.private_key())
}

// Execute the signed HTTP draft in one Core transaction. A failed guard must
// discard preceding writes, including the proposed subscription row.
fn apply_draft(state: &State, signed: &SignedTransaction) -> Result<(), InstructionExecutionError> {
    use iroha_core::{
        smartcontracts::ivm::cache::IvmCache,
        tx::{AcceptedTransaction, execute_component_transaction_for_testing},
    };
    use iroha_data_model::{ValidationFail, transaction::error::TransactionRejectionReason};
    signed.verify_signature().unwrap();
    assert_eq!(signed.authority(), &*BOB_ID);
    let height = u64::try_from(state.view().height()).unwrap() + 1;
    let mut block = state.block(BlockHeader::new(
        NonZeroU64::new(height).unwrap(),
        None,
        None,
        0,
        0,
    ));
    // Execute the whole signed entrypoint so Core owns the pre-body callback
    // journal and applies the overlay only after the by-call guard completes.
    execute_component_transaction_for_testing(
        &mut block,
        AcceptedTransaction::new_unchecked(std::borrow::Cow::Borrowed(signed)),
        &mut IvmCache::new(),
        None,
    )
    .map_err(|reason| match reason {
        TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(error)) => error,
        other => panic!("unexpected draft rejection: {other:?}"),
    })?;
    block.commit_world_overlay_for_testing().unwrap();
    Ok(())
}

fn assert_snapshot_rejected(state: &State, signed: &SignedTransaction) {
    let error = apply_draft(state, signed).unwrap_err();
    assert!(
        matches!(&error, InstructionExecutionError::Conversion(reason) if reason.contains("AssertionFailed")),
        "{error:?}"
    );
}

// Keep the large State block and transaction out of the async HTTP test frame.
#[inline(never)]
fn write_concurrent_subscription_metadata(state: &State, id: &NftId, key: Name, value: IrohaJson) {
    let height = u64::try_from(state.view().height()).unwrap() + 1;
    let mut block = state.block(BlockHeader::new(
        NonZeroU64::new(height).unwrap(),
        None,
        None,
        0,
        0,
    ));
    let mut tx = block.transaction();
    SetKeyValue::nft(id.clone(), key, value)
        .execute(&BOB_ID, &mut tx)
        .unwrap();
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
}

#[test]
fn subscription_signed_pause_cannot_overwrite_usage_or_invoice_at_same_revision() {
    // Build and poll the subscription fixture on the same larger stack.
    std::thread::Builder::new()
        .name("signed-pause".to_owned())
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("subscription runtime")
                .block_on(async { Box::pin(check_signed_pause_revision()).await });
        })
        .expect("spawn signed-pause fixture")
        .join()
        .unwrap_or_else(|failure| std::panic::resume_unwind(failure));
}

async fn check_signed_pause_revision() {
    for update_invoice in [false, true] {
        let harness = build_subscription_harness(SubscriptionStatus::Active);
        let state = &harness.state;
        let id = &harness.subscription_id;
        let pause = action_draft(&harness, "pause", None, None).await;
        let stale = sign_draft(&harness, &pause, 1);
        let mut current = subscription_metadata(&harness, id);
        let (key, value) = if update_invoice {
            let mut invoice: SubscriptionInvoice = current
                .get(SUBSCRIPTION_INVOICE_METADATA_KEY)
                .unwrap()
                .try_into_any_norito()
                .unwrap();
            invoice.attempted_at_ms += 1;
            (SUBSCRIPTION_INVOICE_METADATA_KEY, IrohaJson::new(invoice))
        } else {
            let mut row: SubscriptionState = current
                .get(SUBSCRIPTION_METADATA_KEY)
                .unwrap()
                .try_into_any_norito()
                .unwrap();
            row.usage_accumulated
                .insert("seconds".parse().unwrap(), Quantity::from(7_u32));
            (SUBSCRIPTION_METADATA_KEY, IrohaJson::new(row))
        };
        let key: Name = key.parse().unwrap();
        current.insert(key.clone(), value.clone());
        write_concurrent_subscription_metadata(state, id, key, value);

        let trigger = billing_action(&harness);
        assert_snapshot_rejected(state, &stale);
        assert_eq!(subscription_metadata(&harness, id), current);
        assert_eq!(billing_action(&harness), trigger);
        let fresh = action_draft(&harness, "pause", None, None).await;
        apply_draft(state, &sign_draft(&harness, &fresh, 3)).unwrap();
        let after = subscription_metadata(&harness, id);
        let mut paused: SubscriptionState = current
            .get(SUBSCRIPTION_METADATA_KEY)
            .unwrap()
            .try_into_any_norito()
            .unwrap();
        paused.status = SubscriptionStatus::Paused;
        assert_eq!(
            after.get(SUBSCRIPTION_METADATA_KEY),
            Some(&IrohaJson::new(paused))
        );
        assert_eq!(
            after.get(SUBSCRIPTION_INVOICE_METADATA_KEY),
            current.get(SUBSCRIPTION_INVOICE_METADATA_KEY)
        );
        assert!(
            state
                .view()
                .world()
                .triggers()
                .by_call_triggers()
                .is_empty()
        );
        harness.shutdown().await;
    }
}

#[tokio::test]
async fn subscription_actions_require_the_matching_live_or_paused_revision() {
    for (status, action) in [
        (SubscriptionStatus::Paused, "pause"),
        (SubscriptionStatus::Paused, "charge-now"),
        (SubscriptionStatus::Active, "resume"),
        (SubscriptionStatus::Canceled, "resume"),
        (SubscriptionStatus::Suspended, "resume"),
        (SubscriptionStatus::Canceled, "pause"),
        (SubscriptionStatus::Suspended, "pause"),
    ] {
        let harness = build_subscription_harness(status);
        let response = post_action(&harness, action, None, None).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{action}");
        assert_eq!(harness.queue.queued_len(), 0);
        harness.shutdown().await;
    }
}

#[tokio::test]
async fn subscription_signed_resume_cannot_restore_billing_after_immediate_cancellation() {
    let harness = build_subscription_harness(SubscriptionStatus::Active);
    let live = SubscriptionRevision::INITIAL;
    let paused = live.next(true).unwrap();
    let pause = action_draft(&harness, "pause", None, None).await;
    assert_revision_change(
        &pause,
        &harness,
        live,
        Some(paused),
        &[
            remove_binding(&harness),
            Unregister::trigger(harness.billing_trigger_id.clone()).into(),
        ],
    );
    apply_draft(&harness.state, &sign_draft(&harness, &pause, 1)).unwrap();

    // No trigger exists here. Without the consumed pause key, the old resume
    // would successfully register the trigger again.
    let resume = action_draft(&harness, "resume", Some(5_000), None).await;
    assert_revision_change(
        &resume,
        &harness,
        paused,
        paused.next(false),
        &[Register::trigger(billing_trigger(
            harness.billing_trigger_id.clone(),
            harness.subscription_id.clone(),
            5_000,
        ))
        .into()],
    );
    let stale = sign_draft(&harness, &resume, 2);
    let cancel = action_draft(
        &harness,
        "cancel",
        None,
        Some(SubscriptionCancelMode::Immediate),
    )
    .await;
    assert_revision_change(&cancel, &harness, paused, None, &[]);
    let canceled = sign_draft(&harness, &cancel, 3);
    assert!(stale.creation_time() < canceled.creation_time());
    apply_draft(&harness.state, &canceled).unwrap();
    assert_eq!(
        apply_draft(&harness.state, &stale).unwrap_err(),
        InstructionExecutionError::Find(FindError::MetadataKey(paused.key())),
    );

    {
        let view = harness.state.view();
        let nft = view.world().nft(&harness.subscription_id).unwrap();
        let row: SubscriptionState = nft
            .content
            .get(SUBSCRIPTION_METADATA_KEY)
            .unwrap()
            .try_into_any_norito()
            .unwrap();
        assert_eq!(row.status, SubscriptionStatus::Canceled);
        assert!(
            !nft.content
                .iter()
                .any(|(name, _)| SubscriptionRevision::reserved(name))
        );
        assert!(
            view.world()
                .triggers()
                .time_triggers()
                .get(&harness.billing_trigger_id)
                .is_none()
        );
    }
    for action in ["resume", "pause", "keep", "charge-now"] {
        assert_eq!(
            post_action(&harness, action, None, None).await.status(),
            StatusCode::BAD_REQUEST,
            "{action}"
        );
    }
    harness.shutdown().await;
}

#[tokio::test]
async fn subscription_second_pause_does_not_revalidate_a_signed_resume_at_the_same_due_date() {
    let harness = build_subscription_harness(SubscriptionStatus::Active);
    let state = &harness.state;
    let pause = action_draft(&harness, "pause", None, None).await;
    apply_draft(state, &sign_draft(&harness, &pause, 1)).unwrap();
    let resume = action_draft(&harness, "resume", Some(5_000), None).await;
    let stale = sign_draft(&harness, &resume, 2);
    let winner = sign_draft(&harness, &resume, 3);
    assert_ne!(stale.hash_as_entrypoint(), winner.hash_as_entrypoint());
    apply_draft(state, &winner).unwrap();
    let pause_again = action_draft(&harness, "pause", None, None).await;
    apply_draft(state, &sign_draft(&harness, &pause_again, 4)).unwrap();

    let first = SubscriptionRevision::INITIAL.next(true).unwrap();
    let second = first.next(false).unwrap().next(true).unwrap();
    assert_eq!(
        apply_draft(state, &stale).unwrap_err(),
        InstructionExecutionError::Find(FindError::MetadataKey(first.key())),
    );
    let fresh = action_draft(&harness, "resume", Some(5_000), None).await;
    assert_revision_change(
        &fresh,
        &harness,
        second,
        second.next(false),
        &[Register::trigger(billing_trigger(
            harness.billing_trigger_id.clone(),
            harness.subscription_id.clone(),
            5_000,
        ))
        .into()],
    );
    apply_draft(state, &sign_draft(&harness, &fresh, 5)).unwrap();
    assert!(
        state
            .view()
            .world()
            .triggers()
            .time_triggers()
            .get(&harness.billing_trigger_id)
            .is_some()
    );
    harness.shutdown().await;
}

#[tokio::test]
async fn subscription_period_end_and_keep_restore_the_same_billing_binding() {
    let harness = build_subscription_harness(SubscriptionStatus::Active);
    let original = billing_action(&harness);
    let guard = [
        remove_binding(&harness),
        SetKeyValue::trigger(
            harness.billing_trigger_id.clone(),
            subscription_billing_binding_key(&harness.subscription_id),
            IrohaJson::new(true),
        )
        .into(),
    ];
    let mut current = SubscriptionRevision::INITIAL;
    for (action, mode) in [
        ("cancel", Some(SubscriptionCancelMode::PeriodEnd)),
        ("keep", None),
    ] {
        let draft = action_draft(&harness, action, None, mode).await;
        assert_eq!(
            draft["details"]["billing_trigger_operation"].as_str(),
            Some("none")
        );
        assert_eq!(
            draft["details"]["resulting_subscription"]["cancel_at_period_end"].as_bool(),
            Some(mode.is_some())
        );
        let next = current.next(false).unwrap();
        assert_revision_change(&draft, &harness, current, Some(next), &guard);
        apply_draft(&harness.state, &sign_draft(&harness, &draft, next.number)).unwrap();
        assert_eq!(billing_action(&harness), original);
        current = next;
    }
    harness.shutdown().await;
}

fn apply_period_end_closure(harness: &SubscriptionHarness) -> (SubscriptionState, IrohaJson) {
    let state = &harness.state;
    let id = &harness.subscription_id;
    let trigger = &harness.billing_trigger_id;

    // Apply the terminal writes of the advance billing callback. It retains
    // the previous invoice and the owner revision, then removes the trigger.
    let (mut row, invoice) = {
        let view = state.view();
        let nft = view.world().nft(id).unwrap();
        let row: SubscriptionState = nft
            .content
            .get(SUBSCRIPTION_METADATA_KEY)
            .unwrap()
            .try_into_any_norito()
            .unwrap();
        (
            row,
            nft.content
                .get(SUBSCRIPTION_INVOICE_METADATA_KEY)
                .unwrap()
                .clone(),
        )
    };
    assert!(row.cancel_at_period_end);
    row.status = SubscriptionStatus::Canceled;
    row.cancel_at_period_end = false;
    row.cancel_at_ms = None;
    {
        let height = u64::try_from(state.view().height()).unwrap() + 1;
        let mut block = state.block(BlockHeader::new(
            NonZeroU64::new(height).unwrap(),
            None,
            None,
            0,
            0,
        ));
        let mut tx = block.transaction();
        SetKeyValue::nft(
            id.clone(),
            SUBSCRIPTION_METADATA_KEY.parse().unwrap(),
            IrohaJson::new(row.clone()),
        )
        .execute(&BOB_ID, &mut tx)
        .unwrap();
        Unregister::trigger(trigger.clone())
            .execute(&BOB_ID, &mut tx)
            .unwrap();
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
    }
    (row, invoice)
}

#[tokio::test]
async fn subscription_signed_keep_cannot_reopen_a_closed_period() {
    let harness = build_subscription_harness(SubscriptionStatus::Active);
    let state = &harness.state;
    let cancel = action_draft(
        &harness,
        "cancel",
        None,
        Some(SubscriptionCancelMode::PeriodEnd),
    )
    .await;
    apply_draft(state, &sign_draft(&harness, &cancel, 1)).unwrap();
    let keep = action_draft(&harness, "keep", None, None).await;
    let stale = sign_draft(&harness, &keep, 2);
    let id = &harness.subscription_id;
    let trigger = &harness.billing_trigger_id;
    let (row, invoice) = apply_period_end_closure(&harness);
    assert_snapshot_rejected(state, &stale);
    {
        let view = state.view();
        let nft = view.world().nft(id).unwrap();
        assert_eq!(
            nft.content.get(SUBSCRIPTION_METADATA_KEY),
            Some(&IrohaJson::new(row))
        );
        assert_eq!(
            nft.content.get(SUBSCRIPTION_INVOICE_METADATA_KEY),
            Some(&invoice)
        );
        let current = SubscriptionRevision::INITIAL.next(false).unwrap();
        assert_eq!(nft.content.get(&current.key()), Some(&IrohaJson::new(true)));
        assert!(
            nft.content
                .get(&current.next(false).unwrap().key())
                .is_none()
        );
        assert!(
            view.world()
                .triggers()
                .time_triggers()
                .get(trigger)
                .is_none()
        );
    }
    for (action, mode) in [
        ("keep", None),
        ("cancel", Some(SubscriptionCancelMode::PeriodEnd)),
    ] {
        assert_eq!(
            post_action(&harness, action, None, mode).await.status(),
            StatusCode::BAD_REQUEST,
            "{action}"
        );
    }
    assert_eq!(harness.queue.queued_len(), 0);
    harness.shutdown().await;
}

#[tokio::test]
async fn subscription_charge_now_and_immediate_cancel_consume_the_same_live_revision() {
    let harness = build_subscription_harness(SubscriptionStatus::Active);
    let live = SubscriptionRevision::INITIAL;
    let remove = InstructionBox::from(Unregister::trigger(harness.billing_trigger_id.clone()));
    let charge = action_draft(&harness, "charge-now", Some(5_000), None).await;
    assert_revision_change(
        &charge,
        &harness,
        live,
        live.next(false),
        &[
            remove_binding(&harness),
            remove.clone(),
            Register::trigger(billing_trigger(
                harness.billing_trigger_id.clone(),
                harness.subscription_id.clone(),
                5_000,
            ))
            .into(),
        ],
    );
    let stale = sign_draft(&harness, &charge, 1);
    let cancel = action_draft(
        &harness,
        "cancel",
        None,
        Some(SubscriptionCancelMode::Immediate),
    )
    .await;
    assert_revision_change(
        &cancel,
        &harness,
        live,
        None,
        &[remove_binding(&harness), remove],
    );
    apply_draft(&harness.state, &sign_draft(&harness, &cancel, 2)).unwrap();
    assert_eq!(
        apply_draft(&harness.state, &stale).unwrap_err(),
        InstructionExecutionError::Find(FindError::MetadataKey(live.key())),
    );
    harness.shutdown().await;
}

async fn create_draft(
    harness: &SubscriptionHarness,
    id: &NftId,
    billing_trigger_id: Option<TriggerId>,
) -> norito::json::Value {
    let body = norito::json::to_json(&SubscriptionCreateRequest {
        authority: BOB_ID.clone(),
        subscription_id: id.clone(),
        plan_id: harness.plan_id.clone(),
        billing_trigger_id,
        usage_trigger_id: None,
        first_charge_ms: Some(5_000),
        grant_usage_to_provider: None,
    })
    .expect("serialize subscription creation");
    let response = call_app(
        &harness.app,
        signed_bob_mutation(harness.state.network_id_ref(), "/v1/subscriptions", &body),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    response_json(response).await
}

fn subscription_metadata(harness: &SubscriptionHarness, id: &NftId) -> Metadata {
    harness
        .state
        .view()
        .world()
        .nft(id)
        .unwrap()
        .content
        .clone()
}

// Use the same subscriber and the same plan so only the NFT identity can
// distinguish the new billing trigger from its predecessor.
async fn reuse_billing_id(harness: &SubscriptionHarness) -> NftId {
    let id: NftId = "second-subscription$wonderland.universal".parse().unwrap();
    let draft = create_draft(harness, &id, Some(harness.billing_trigger_id.clone())).await;
    apply_draft(&harness.state, &sign_draft(harness, &draft, 10)).unwrap();
    let action = billing_action(harness);
    assert_eq!(action.authority(), &*BOB_ID);
    assert_eq!(
        action.metadata().get(SUBSCRIPTION_TRIGGER_REF_METADATA_KEY),
        Some(&IrohaJson::new(SubscriptionTriggerRef {
            subscription_nft_id: id.clone(),
        })),
    );
    assert_eq!(
        action
            .metadata()
            .get(&subscription_billing_binding_key(&id)),
        Some(&IrohaJson::new(true)),
    );
    assert!(
        action
            .metadata()
            .get(&subscription_billing_binding_key(&harness.subscription_id))
            .is_none()
    );
    id
}

#[tokio::test]
async fn subscription_paused_resume_and_cancel_leave_a_reused_trigger_intact() {
    let harness = build_subscription_harness(SubscriptionStatus::Active);
    let pause = action_draft(&harness, "pause", None, None).await;
    apply_draft(&harness.state, &sign_draft(&harness, &pause, 1)).unwrap();
    let resume = action_draft(&harness, "resume", Some(5_000), None).await;
    assert_eq!(
        resume["details"]["billing_trigger_operation"].as_str(),
        Some("register")
    );
    let stale = sign_draft(&harness, &resume, 2);
    let paused = subscription_metadata(&harness, &harness.subscription_id);
    let second = reuse_billing_id(&harness).await;
    let second_row = subscription_metadata(&harness, &second);
    let trigger = billing_action(&harness);

    // A register-only draft signed while this ID was free cannot replace the
    // second subscription. A new resume must refuse even to draft that change.
    assert_eq!(
        apply_draft(&harness.state, &stale).unwrap_err(),
        InstructionExecutionError::Repetition(RepetitionError {
            instruction: InstructionType::Register,
            id: harness.billing_trigger_id.clone().into(),
        }),
    );
    assert_eq!(
        post_action(&harness, "resume", Some(5_000), None)
            .await
            .status(),
        StatusCode::BAD_REQUEST,
    );
    assert_eq!(
        subscription_metadata(&harness, &harness.subscription_id),
        paused
    );
    assert_eq!(billing_action(&harness), trigger);
    let cancel = action_draft(
        &harness,
        "cancel",
        None,
        Some(SubscriptionCancelMode::Immediate),
    )
    .await;
    assert_eq!(
        cancel["details"]["billing_trigger_operation"].as_str(),
        Some("none")
    );
    assert_revision_change(
        &cancel,
        &harness,
        SubscriptionRevision::INITIAL.next(true).unwrap(),
        None,
        &[],
    );
    apply_draft(&harness.state, &sign_draft(&harness, &cancel, 11)).unwrap();
    assert_eq!(subscription_metadata(&harness, &second), second_row);
    assert_eq!(billing_action(&harness), trigger);
    harness.shutdown().await;
}

#[tokio::test]
async fn subscription_signed_live_actions_cannot_touch_a_reused_trigger_after_closure() {
    let harness = build_subscription_harness(SubscriptionStatus::Active);
    let cancel = action_draft(
        &harness,
        "cancel",
        None,
        Some(SubscriptionCancelMode::PeriodEnd),
    )
    .await;
    apply_draft(&harness.state, &sign_draft(&harness, &cancel, 1)).unwrap();
    let mut pending = Vec::new();
    for (action, charge, mode) in [
        ("keep", None, None),
        ("cancel", None, Some(SubscriptionCancelMode::PeriodEnd)),
        ("pause", None, None),
        ("charge-now", Some(5_000), None),
        ("cancel", None, Some(SubscriptionCancelMode::Immediate)),
    ] {
        let draft = action_draft(&harness, action, charge, mode).await;
        let signed = sign_draft(&harness, &draft, 2 + pending.len() as u64);
        pending.push(signed);
    }
    apply_period_end_closure(&harness);
    let closed = subscription_metadata(&harness, &harness.subscription_id);
    let second = reuse_billing_id(&harness).await;
    let second_row = subscription_metadata(&harness, &second);
    let trigger = billing_action(&harness);
    for signed in pending {
        assert_snapshot_rejected(&harness.state, &signed);
        assert_eq!(
            subscription_metadata(&harness, &harness.subscription_id),
            closed
        );
        assert_eq!(subscription_metadata(&harness, &second), second_row);
        assert_eq!(billing_action(&harness), trigger);
    }
    let immediate = action_draft(
        &harness,
        "cancel",
        None,
        Some(SubscriptionCancelMode::Immediate),
    )
    .await;
    assert_revision_change(
        &immediate,
        &harness,
        SubscriptionRevision::INITIAL.next(false).unwrap(),
        None,
        &[],
    );
    apply_draft(&harness.state, &sign_draft(&harness, &immediate, 11)).unwrap();
    assert_eq!(subscription_metadata(&harness, &second), second_row);
    assert_eq!(billing_action(&harness), trigger);
    harness.shutdown().await;
}

#[tokio::test]
async fn subscription_create_initializes_the_live_revision_in_the_registered_nft() {
    let harness = build_subscription_harness(SubscriptionStatus::Active);
    let id: NftId = "new-subscription$wonderland.universal".parse().unwrap();
    let response = create_draft(&harness, &id, None).await;
    let row: SubscriptionState =
        norito::json::from_value(response["resulting_subscription"].clone())
            .expect("initial subscription");
    assert_eq!(row.status, SubscriptionStatus::Active);
    let expected_trigger = billing_trigger(row.billing_trigger_id.clone(), id.clone(), 5_000);
    let mut expected = Metadata::default();
    expected.insert(
        SUBSCRIPTION_METADATA_KEY.parse().unwrap(),
        IrohaJson::new(row),
    );
    expected.insert(SubscriptionRevision::INITIAL.key(), IrohaJson::new(true));
    let instructions = response["tx_instructions"]
        .as_array()
        .expect("create draft");
    assert_eq!(instructions.len(), 2);
    assert_eq!(
        decode_draft(&instructions[0]),
        InstructionBox::from(Register::nft(Nft::new(id.clone(), expected))),
    );
    assert_eq!(
        decode_draft(&instructions[1]),
        InstructionBox::from(Register::trigger(expected_trigger)),
    );
    assert!(harness.state.view().world().nft(&id).is_err());
    assert_eq!(harness.queue.queued_len(), 0);
    harness.shutdown().await;
}

#[tokio::test]
async fn subscription_resume_route_returns_exact_unsigned_draft_without_mutating() {
    let harness = build_subscription_harness(SubscriptionStatus::Paused);
    let subscription_id = harness.subscription_id.to_string();
    let body = json_object(vec![
        json_entry("authority", &BOB_ID.to_string()),
        json_entry("charge_at_ms", &5_000_u64),
    ]);
    let body = norito::json::to_json(&body).expect("serialize resume request");
    let resume_resp = call_app(
        &harness.app,
        signed_bob_mutation(
            harness.state.network_id_ref(),
            &format!("/v1/subscriptions/{subscription_id}/resume"),
            &body,
        ),
    )
    .await;
    assert_eq!(resume_resp.status(), StatusCode::OK);
    assert_eq!(harness.queue.queued_len(), 0);
    let resume_json = response_json(resume_resp).await;
    assert_eq!(resume_json["version"].as_u64(), Some(1));
    assert_eq!(resume_json["action"].as_str(), Some("resume"));
    assert_eq!(
        resume_json["authority"].as_str(),
        Some(BOB_ID.to_string().as_str())
    );
    assert_eq!(
        resume_json["subscription_id"].as_str(),
        Some(subscription_id.as_str())
    );
    assert_eq!(
        resume_json["details"]["billing_trigger_id"].as_str(),
        Some(harness.billing_trigger_id.to_string().as_str())
    );
    assert_eq!(
        resume_json["details"]["billing_trigger_operation"].as_str(),
        Some("replace")
    );
    assert_eq!(
        resume_json["details"]["effective_charge_ms"].as_u64(),
        Some(5_000)
    );
    assert_eq!(
        resume_json["details"]["resulting_subscription"]["status"]["status"].as_str(),
        Some("active")
    );
    assert_eq!(
        resume_json["details"]["resulting_subscription"]["next_charge_ms"].as_u64(),
        Some(5_000)
    );
    let instructions = resume_json["tx_instructions"]
        .as_array()
        .expect("draft instructions");
    assert_revision_change(
        &resume_json,
        &harness,
        PAUSED,
        PAUSED.next(false),
        &[
            remove_binding(&harness),
            Unregister::trigger(harness.billing_trigger_id.clone()).into(),
            Register::trigger(billing_trigger(
                harness.billing_trigger_id.clone(),
                harness.subscription_id.clone(),
                5_000,
            ))
            .into(),
        ],
    );
    assert!(instructions.iter().all(|instruction| {
        instruction["wire_id"].as_str().is_some()
            && instruction["payload_hex"]
                .as_str()
                .is_some_and(|payload| !payload.is_empty())
    }));
    assert!(resume_json.get("ok").is_none());
    assert!(resume_json.get("tx_hash_hex").is_none());
    assert_paused_state(&harness, 0);
    harness.shutdown().await;
}

fn assert_paused_state(harness: &SubscriptionHarness, failure_count: u32) {
    let view = harness.state.view();
    let nft = view
        .world()
        .nft(&harness.subscription_id)
        .expect("subscription nft should exist");
    let resumed_state: SubscriptionState = nft
        .content
        .get(&Name::from_str(SUBSCRIPTION_METADATA_KEY).expect("subscription metadata key"))
        .expect("subscription metadata present")
        .try_into_any_norito()
        .expect("subscription metadata decodes");
    assert_eq!(resumed_state.status, SubscriptionStatus::Paused);
    assert_eq!(resumed_state.failure_count, failure_count);
    assert_eq!(resumed_state.next_charge_ms, 3_000);
    assert_eq!(resumed_state.current_period_start_ms, 1_000);
    assert_eq!(resumed_state.current_period_end_ms, 2_000);
    assert!(
        view.world()
            .triggers()
            .time_triggers()
            .get(&harness.billing_trigger_id)
            .is_some(),
        "draft construction must not replace the committed billing trigger"
    );
}

#[tokio::test]
async fn subscription_resume_cannot_reset_failed_billing_on_a_paused_subscription() {
    let harness = build_harness_with_invoice(
        SubscriptionStatus::Paused,
        2,
        SubscriptionInvoiceStatus::Failed,
    );
    let before = subscription_metadata(&harness, &harness.subscription_id);
    let trigger = billing_action(&harness);
    let response = post_action(&harness, "resume", Some(5_000), None).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_paused_state(&harness, 2);
    assert_eq!(
        subscription_metadata(&harness, &harness.subscription_id),
        before
    );
    assert_eq!(billing_action(&harness), trigger);
    assert_eq!(harness.queue.queued_len(), 0);
    harness.shutdown().await;
}

#[tokio::test]
async fn subscription_rescheduling_rejects_each_independent_sign_of_unpaid_billing() {
    use SubscriptionInvoiceStatus::{Failed, Paid};
    use SubscriptionStatus::{Active, PastDue, Paused};

    for (status, failures, invoice) in [
        (Active, 0, Failed),
        (Paused, 0, Failed),
        (Active, 1, Paid),
        (Paused, 1, Paid),
        (PastDue, 0, Paid),
    ] {
        let harness = build_harness_with_invoice(status, failures, invoice);
        let before = subscription_metadata(&harness, &harness.subscription_id);
        let trigger = billing_action(&harness);
        let actions: &[(&str, Option<u64>)] = if status == Paused {
            &[("resume", Some(5_000))]
        } else {
            &[("pause", None), ("charge-now", Some(5_000))]
        };
        for &(action, charge) in actions {
            let response = post_action(&harness, action, charge, None).await;
            assert_eq!(
                response.status(),
                StatusCode::BAD_REQUEST,
                "{action}, {status:?}, failures={failures}, invoice={invoice:?}"
            );
            assert_eq!(
                subscription_metadata(&harness, &harness.subscription_id),
                before
            );
            assert_eq!(billing_action(&harness), trigger);
            assert_eq!(harness.queue.queued_len(), 0);
        }
        harness.shutdown().await;
    }
}

#[tokio::test]
async fn subscription_cancel_and_keep_preserve_the_outstanding_invoice() {
    let harness = build_harness_with_invoice(
        SubscriptionStatus::PastDue,
        2,
        SubscriptionInvoiceStatus::Failed,
    );
    let id = &harness.subscription_id;
    let original = subscription_metadata(&harness, id);
    let invoice = original.get(SUBSCRIPTION_INVOICE_METADATA_KEY).unwrap();
    let trigger = billing_action(&harness);
    let cancel = action_draft(
        &harness,
        "cancel",
        None,
        Some(SubscriptionCancelMode::PeriodEnd),
    )
    .await;
    apply_draft(&harness.state, &sign_draft(&harness, &cancel, 1)).unwrap();
    let pending = subscription_metadata(&harness, id);
    assert_eq!(
        pending.get(SUBSCRIPTION_INVOICE_METADATA_KEY),
        Some(invoice)
    );
    assert_eq!(billing_action(&harness), trigger);

    // Both signatures spend the same revision. A stale cancellation must
    // roll back its temporary trigger and preserve the winning status.
    let immediate = action_draft(
        &harness,
        "cancel",
        None,
        Some(SubscriptionCancelMode::Immediate),
    )
    .await;
    let stale = sign_draft(&harness, &immediate, 2);
    let keep = action_draft(&harness, "keep", None, None).await;
    apply_draft(&harness.state, &sign_draft(&harness, &keep, 3)).unwrap();
    let kept = subscription_metadata(&harness, id);
    assert_eq!(
        kept.get(SUBSCRIPTION_METADATA_KEY),
        original.get(SUBSCRIPTION_METADATA_KEY)
    );
    assert_eq!(kept.get(SUBSCRIPTION_INVOICE_METADATA_KEY), Some(invoice));
    assert_eq!(billing_action(&harness), trigger);
    assert_eq!(
        apply_draft(&harness.state, &stale).unwrap_err(),
        InstructionExecutionError::Find(FindError::MetadataKey(
            SubscriptionRevision::INITIAL.next(false).unwrap().key(),
        )),
    );
    assert_eq!(subscription_metadata(&harness, id), kept);
    assert_eq!(billing_action(&harness), trigger);

    let immediate = action_draft(
        &harness,
        "cancel",
        None,
        Some(SubscriptionCancelMode::Immediate),
    )
    .await;
    apply_draft(&harness.state, &sign_draft(&harness, &immediate, 4)).unwrap();
    let canceled = subscription_metadata(&harness, id);
    let row: SubscriptionState = canceled
        .get(SUBSCRIPTION_METADATA_KEY)
        .unwrap()
        .try_into_any_norito()
        .unwrap();
    assert_eq!(row.status, SubscriptionStatus::Canceled);
    assert_eq!(row.failure_count, 2);
    assert_eq!(
        canceled.get(SUBSCRIPTION_INVOICE_METADATA_KEY),
        Some(invoice)
    );
    assert!(
        !canceled
            .iter()
            .any(|(key, _)| SubscriptionRevision::reserved(key))
    );
    assert!(
        harness
            .state
            .view()
            .world()
            .triggers()
            .time_triggers()
            .get(&harness.billing_trigger_id)
            .is_none()
    );
    harness.shutdown().await;
}

#[tokio::test]
async fn subscription_action_route_rejects_legacy_private_key_payload() {
    let harness = build_subscription_harness(SubscriptionStatus::Paused);
    let subscription_id = harness.subscription_id.to_string();
    let body = norito::json::to_json(&json_object(vec![
        json_entry("authority", &BOB_ID.to_string()),
        json_entry("private_key", "forbidden"),
        json_entry("charge_at_ms", &5_000_u64),
    ]))
    .expect("serialize legacy request");
    let response = call_app(
        &harness.app,
        signed_bob_mutation(
            harness.state.network_id_ref(),
            &format!("/v1/subscriptions/{subscription_id}/resume"),
            &body,
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(harness.queue.queued_len(), 0);
    harness.shutdown().await;
}
#[tokio::test]
async fn subscription_cancel_route_requires_exact_tagged_mode() {
    let harness = build_subscription_harness(SubscriptionStatus::Paused);
    let subscription_id = harness.subscription_id.to_string();
    let uri = format!("/v1/subscriptions/{subscription_id}/cancel");
    let legacy_body = norito::json::to_json(&json_object(vec![
        json_entry("authority", &BOB_ID.to_string()),
        json_entry("cancel_mode", "immediate"),
    ]))
    .expect("serialize legacy cancel request");
    let response = call_app(
        &harness.app,
        signed_bob_mutation(harness.state.network_id_ref(), &uri, &legacy_body),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let cancel_mode = json_object(vec![
        json_entry("mode", "immediate"),
        ("value".to_owned(), norito::json::Value::Null),
    ]);
    let body = norito::json::to_json(&json_object(vec![
        json_entry("authority", &BOB_ID.to_string()),
        ("cancel_mode".to_owned(), cancel_mode),
    ]))
    .expect("serialize exact cancel request");
    let response = call_app(
        &harness.app,
        signed_bob_mutation(harness.state.network_id_ref(), &uri, &body),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let response = response_json(response).await;
    assert_revision_change(
        &response,
        &harness,
        PAUSED,
        None,
        &[
            remove_binding(&harness),
            Unregister::trigger(harness.billing_trigger_id.clone()).into(),
        ],
    );
    assert_eq!(
        response["details"]["cancel_mode"]["mode"].as_str(),
        Some("immediate")
    );
    assert_eq!(
        response["details"]["cancel_mode"]["value"],
        norito::json::Value::Null
    );
    assert_eq!(harness.queue.queued_len(), 0);
    harness.shutdown().await;
}

use crate::build_identity_test_fixture;

#[tokio::test]
async fn subscription_charge_now_does_not_schedule_an_already_elapsed_interval() {
    use iroha_data_model::events::EventFilterBox;
    for requested in [None, Some(5_000)] {
        let harness = build_subscription_harness(SubscriptionStatus::Active);
        let draft = action_draft(&harness, "charge-now", requested, None).await;
        let due = draft["details"]["effective_charge_ms"].as_u64().unwrap();
        assert_eq!(
            draft["details"]["resulting_subscription"]["next_charge_ms"].as_u64(),
            Some(due)
        );
        let expected = match requested {
            Some(start_ms) => {
                assert_eq!(due, start_ms);
                ExecutionTime::Schedule(Schedule {
                    start_ms,
                    period_ms: None,
                })
            }
            None => ExecutionTime::PreCommit,
        };
        apply_draft(&harness.state, &sign_draft(&harness, &draft, 1)).unwrap();
        let action = billing_action(&harness);
        assert_eq!(action.repeats(), Repeats::Exactly(1));
        assert_eq!(
            action.filter(),
            &EventFilterBox::Time(TimeEventFilter(expected))
        );
        harness.shutdown().await;
    }
}
