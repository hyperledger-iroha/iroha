//! Subscription trigger integration tests.
use eyre::{Result, WrapErr, eyre};
use integration_tests::{sandbox, sync::run_on_dedicated_thread};
use iroha::data_model::subscription::{
    SUBSCRIPTION_INVOICE_METADATA_KEY, SUBSCRIPTION_METADATA_KEY, SUBSCRIPTION_PLAN_METADATA_KEY,
    SUBSCRIPTION_TRIGGER_REF_METADATA_KEY,
};
use iroha::{
    blocking::Client,
    client::TransactionFinalityFailure,
    data_model::{Level, asset::AssetId, isi::error::InstructionExecutionError, prelude::*},
};
use iroha_model_base::domain::DomainId;
use iroha_model_base::metadata::Metadata;
use iroha_model_base::name::Name;
use iroha_test_network::*;
use iroha_test_samples::{ALICE_ID, BOB_ID, BOB_KEYPAIR};
use iroha_torii_shared::subscriptions::{
    SubscriptionCancelMode, SubscriptionRevision, subscription_billing_binding_key, usage,
};
use ivm::{ProgramMetadata, syscalls};
use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime},
};
use tokio::time::{sleep, timeout};
async fn run_or_skip<F, Fut>(context: &'static str, test: F) -> Result<()>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<()>>,
{
    if sandbox::handle_result(test().await, context)?.is_none() {
        return Ok(());
    }
    Ok(())
}
fn current_time() -> Duration {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("system time should be after unix epoch")
}
fn schedule_start_ms(network: &sandbox::SerializedNetwork) -> u64 {
    let now = current_time();
    let pipeline_time = network.block_cadence();
    let pipeline_setup_gap = pipeline_time
        .checked_mul(12)
        .unwrap_or_else(|| Duration::from_secs(45));
    let gap = std::cmp::max(Duration::from_secs(45), pipeline_setup_gap);
    let start = now + gap;
    u64::try_from(start.as_millis()).expect("timestamp should fit in u64")
}

// A one-shot can first match in the block following registration. The interval
// includes the parent timestamp and excludes the new block's timestamp.
fn first_billing_tick(registered_at_ms: u64, start_ms: u64) -> Result<Duration> {
    eyre::ensure!(
        registered_at_ms <= start_ms,
        "billing registration at {registered_at_ms}ms missed the one-shot due at {start_ms}ms"
    );
    Ok(Duration::from_millis(start_ms) + Duration::from_millis(1))
}

#[test]
fn one_shot_billing_requires_registration_before_the_interval_passes() -> Result<()> {
    let tick = Duration::from_millis(45_001);
    assert_eq!(first_billing_tick(44_999, 45_000)?, tick);
    assert_eq!(first_billing_tick(45_000, 45_000)?, tick);
    assert!(first_billing_tick(45_001, 45_000).is_err());
    Ok(())
}

fn ivm_syscall_program(syscall: u32) -> IvmBytecode {
    use ivm_abi::encoding::wide;
    let mut blob = ProgramMetadata::default().encode();
    blob.extend_from_slice(&wide::encode_scall(syscall).to_le_bytes());
    blob.extend_from_slice(&wide::encode_halt().to_le_bytes());
    IvmBytecode::from_compiled(blob)
}
fn asset_value(client: &Client, asset_id: &AssetId) -> Result<Quantity> {
    let asset = client
        .client()
        .query_single(FindAssetById::new(asset_id.clone()))?;
    assert_eq!(asset.id(), asset_id);
    Ok(asset.value().clone())
}
fn nft_metadata_value(client: &Client, nft_id: &NftId, key: &Name) -> Result<Option<Json>> {
    let nft = client
        .client()
        .query_single(FindNftById::new(nft_id.clone()))?;
    assert_eq!(nft.id(), nft_id);
    // Recording usage, billing and retrying must preserve the owner's revision.
    let mut revisions = nft
        .content()
        .iter()
        .filter(|(name, _)| SubscriptionRevision::reserved(name));
    assert_eq!(
        revisions.next(),
        Some((&SubscriptionRevision::INITIAL.key(), &Json::new(true)))
    );
    assert!(revisions.next().is_none());
    Ok(nft.content().get(key).cloned())
}
fn subscription_state_for_nft(client: &Client, nft_id: &NftId) -> Result<SubscriptionState> {
    let key: Name = SUBSCRIPTION_METADATA_KEY.parse()?;
    let Some(value) = nft_metadata_value(client, nft_id, &key)? else {
        return Err(eyre!("subscription metadata missing for {nft_id}"));
    };
    Ok(value.try_into_any_norito::<SubscriptionState>()?)
}
fn subscription_invoice_for_nft(
    client: &Client,
    nft_id: &NftId,
) -> Result<Option<SubscriptionInvoice>> {
    let key: Name = SUBSCRIPTION_INVOICE_METADATA_KEY.parse()?;
    let Some(value) = nft_metadata_value(client, nft_id, &key)? else {
        return Ok(None);
    };
    Ok(Some(value.try_into_any_norito::<SubscriptionInvoice>()?))
}

fn assert_billing_binding(trigger: &Trigger, nft_id: &NftId) {
    let metadata = trigger.action().metadata();
    assert_eq!(
        metadata.get(&subscription_billing_binding_key(nft_id)),
        Some(&Json::new(true)),
    );
    assert_eq!(
        metadata.get(SUBSCRIPTION_TRIGGER_REF_METADATA_KEY),
        Some(&Json::new(SubscriptionTriggerRef {
            subscription_nft_id: nft_id.clone(),
        })),
    );
}

fn billing_registration_ms(trigger: &Trigger) -> Result<u64> {
    Ok(trigger
        .action()
        .metadata()
        .get("__registered_at_ms")
        .ok_or_else(|| eyre!("billing trigger lacks its registration timestamp"))?
        .try_into_any_norito::<u64>()?)
}

// Submit the NFT and its one-shot trigger together so earlier setup transactions
// cannot consume the registration window. Explicit usage calls are eligible in
// the registration transaction, while billing is eligible only in a later block.
async fn register_subscription(
    client: &Client,
    nft_id: &NftId,
    state: &SubscriptionState,
    usage: Option<(TriggerId, SubscriptionUsageDelta)>,
) -> Result<Duration> {
    let mut metadata = Metadata::default();
    metadata.insert(
        SUBSCRIPTION_METADATA_KEY.parse::<Name>()?,
        Json::new(state.clone()),
    );
    metadata.insert(SubscriptionRevision::INITIAL.key(), Json::new(true));
    let mut instructions = vec![
        InstructionBox::from(Register::nft(Nft::new(nft_id.clone(), metadata))),
        InstructionBox::from(Transfer::nft(
            state.provider.clone(),
            nft_id.clone(),
            state.subscriber.clone(),
        )),
    ];
    if let Some((usage_trigger_id, usage_args)) = usage {
        let usage_program = IvmBytecode::from_compiled(
            usage::program(nft_id)
                .ok_or_else(|| eyre!("cannot encode usage trigger for {nft_id}"))?,
        );
        let usage_action = Action::new(
            Executable::Ivm(usage_program),
            Repeats::Indefinitely,
            state.provider.clone(),
            ExecuteTriggerEventFilter::new()
                .for_trigger(usage_trigger_id.clone())
                .under_authority(state.provider.clone()),
        )
        .expect("trigger action fixture satisfies validation invariants");
        instructions.push(InstructionBox::from(Register::trigger(Trigger::new(
            usage_trigger_id.clone(),
            usage_action,
        ))));
        instructions.push(InstructionBox::from(
            ExecuteTrigger::new(usage_trigger_id).with_args(usage_args),
        ));
    }
    let mut trigger_metadata = Metadata::default();
    trigger_metadata.insert(subscription_billing_binding_key(nft_id), Json::new(true));
    trigger_metadata.insert(
        SUBSCRIPTION_TRIGGER_REF_METADATA_KEY.parse::<Name>()?,
        Json::new(SubscriptionTriggerRef {
            subscription_nft_id: nft_id.clone(),
        }),
    );
    let schedule = TimeSchedule::starting_at(Duration::from_millis(state.next_charge_ms));
    let filter = TimeEventFilter::new(ExecutionTime::Schedule(schedule));
    let action = Action::new(
        Executable::Ivm(ivm_syscall_program(syscalls::SYSCALL_SUBSCRIPTION_BILL)),
        Repeats::Exactly(1),
        state.provider.clone(),
        filter,
    )
    .expect("trigger action fixture satisfies validation invariants")
    .with_metadata(trigger_metadata);
    instructions.push(InstructionBox::from(Register::trigger(Trigger::new(
        state.billing_trigger_id.clone(),
        action,
    ))));
    run_on_dedicated_thread({
        let client = client.clone();
        move || {
            client.submit_all(
                instructions,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
        }
    })
    .await??;
    let registered = client
        .account_client()
        .query_single(FindTriggerById::new(state.billing_trigger_id.clone()))
        .await?;
    assert_eq!(registered.id(), &state.billing_trigger_id);
    assert_billing_binding(&registered, nft_id);
    assert_eq!(registered.action().repeats(), Repeats::Exactly(1));
    assert_eq!(registered.action().filter(), &EventFilterBox::Time(filter));
    first_billing_tick(billing_registration_ms(&registered)?, state.next_charge_ms)
}

async fn tick_block(client: &Client) -> Result<()> {
    let client = client.clone();
    run_on_dedicated_thread(move || {
        client.submit(
            Log::new(Level::DEBUG, "subscription trigger tick".to_string()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
    })
    .await??;
    Ok(())
}
async fn wait_for_invoice_status(
    client: &Client,
    nft_id: &NftId,
    trigger_id: &TriggerId,
    status: SubscriptionInvoiceStatus,
    first_tick: Duration,
    sync_timeout: Duration,
    poll_delay: Duration,
) -> Result<SubscriptionInvoice> {
    match timeout(sync_timeout, async {
        sleep(first_tick.saturating_sub(current_time())).await;
        loop {
            tick_block(client).await?;
            let invoice = run_on_dedicated_thread({
                let client = client.clone();
                let nft_id = nft_id.clone();
                move || subscription_invoice_for_nft(&client, &nft_id)
            })
            .await??;
            if let Some(invoice) = invoice
                && invoice.status == status
            {
                // Both a paid renewal and a retry must carry the original binding forward.
                let rescheduled = client
                    .account_client()
                    .query_single(FindTriggerById::new(trigger_id.clone()))
                    .await?;
                assert_billing_binding(&rescheduled, nft_id);
                return Ok(invoice);
            }
            sleep(poll_delay).await;
        }
    })
    .await
    {
        Ok(result) => result,
        Err(elapsed) => {
            let status = client.client().status().get().await.map_or_else(
                |err| format!("status query failed: {err}"),
                |status| {
                    format!(
                        "blocks={}, blocks_non_empty={}, txs_approved={}, txs_rejected={}",
                        status.blocks,
                        status.blocks_non_empty,
                        status.txs_approved,
                        status.txs_rejected
                    )
                },
            );
            let diagnostics = run_on_dedicated_thread({
                let client = client.clone();
                let nft_id = nft_id.clone();
                let trigger_id = trigger_id.clone();
                move || {
                    let invoice = subscription_invoice_for_nft(&client, &nft_id).map_or_else(
                        |err| format!("invoice query failed: {err}"),
                        |invoice| format!("{invoice:?}"),
                    );
                    let state = subscription_state_for_nft(&client, &nft_id).map_or_else(
                        |err| format!("state query failed: {err}"),
                        |state| format!("{state:?}"),
                    );
                    let trigger = client
                        .client()
                        .query_single(FindTriggerById::new(trigger_id))
                        .map_or_else(
                            |err| format!("trigger query failed: {err}"),
                            |trigger| format!("{:?}", trigger.action()),
                        );
                    format!(
                        "{status}, first_tick_ms={}, state={state}, invoice={invoice}, billing_trigger={trigger}",
                        first_tick.as_millis()
                    )
                }
            })
            .await
            .unwrap_or_else(|err| format!("diagnostic task failed: {err}"));
            Err(elapsed).wrap_err(format!(
                "timed out waiting for subscription invoice ({diagnostics})"
            ))
        }
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::too_many_lines)]
async fn subscription_scenarios() -> Result<()> {
    let Some(network) = sandbox::start_network_async_or_skip(
        NetworkBuilder::new()
            .with_peers(4)
            .with_block_cadence(std::time::Duration::from_secs(2)),
        stringify!(subscription_scenarios),
    )
    .await?
    else {
        return Ok(());
    };
    let client = network.client();
    network.ensure_blocks_with(|h| h.total >= 1).await?;
    subscription_usage_arrears_billing_charges_usage_scenario(&network, &client).await?;
    subscription_fixed_advance_billing_charges_future_period_scenario(&network, &client).await?;
    subscription_retry_grace_failure_marks_past_due_scenario(&network, &client).await?;
    signed_resume_after_immediate_cancel(&client).await?;
    cancel_paused_subscription_after_trigger_reuse(&client).await?;
    delayed_charge_now_bills_once(&client, network.sync_timeout()).await?;
    delegated_usage_stays_on_enrolled_subscription(&network, &client).await
}

async fn sign_subscription_draft(
    account: &iroha::client::AccountClient,
    draft: iroha::subscriptions::SubscriptionDraft,
) -> Result<SignedTransaction> {
    use iroha::subscriptions::SubscriptionDraftArtifact;

    assert_eq!(draft.network_id(), account.network_id());
    assert_eq!(draft.authority(), account.authority());
    let SubscriptionDraftArtifact::Instructions(instructions) = draft.into_artifact() else {
        return Err(eyre!("expected subscription instructions"));
    };
    sign_subscription_instructions(account, instructions).await
}

async fn sign_subscription_instructions(
    account: &iroha::client::AccountClient,
    instructions: Vec<InstructionBox>,
) -> Result<SignedTransaction> {
    use iroha::client::{AccountTransactionDraft, FeeQuoteRequest};

    let mut payload = account.prepare_transaction(AccountTransactionDraft::new(
        instructions,
        FeePaymentIntent::authority(Vec::new(), None),
        Metadata::default(),
    ))?;
    let quote = account
        .quote_fees(FeeQuoteRequest::AccountSignature { payload: &payload })
        .await?;
    assert!(
        payload
            .fee_payment
            .has_same_payer_and_gas_bound(&quote.intent)
    );
    payload.fee_payment = quote.intent;
    Ok(account.sign_transaction(payload)?)
}

async fn register_metered_plan(client: &Client, unit: &Name) -> Result<AssetDefinitionId> {
    use iroha::data_model::asset::AssetBalancePolicy;

    let domain = DomainId::try_new("wonderland", "universal")?;
    let id = AssetDefinitionId::derive_from_components(domain.clone(), "metered_plan".parse()?);
    let plan = SubscriptionPlan {
        provider: BOB_ID.clone(),
        billing: SubscriptionBilling {
            cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                period_ms: 3_600_000,
            }),
            bill_for: SubscriptionBillFor::PreviousPeriod,
            retry_backoff_ms: 60_000,
            max_failures: 3,
            grace_ms: 0,
        },
        pricing: SubscriptionPricing::Usage(SubscriptionUsagePricing {
            unit_price: Quantity::from(2_u32),
            unit_key: unit.clone(),
            // The arrears scenario already registered the charge asset.
            asset_definition: AssetDefinitionId::derive_from_components(
                domain.clone(),
                "usd".parse()?,
            ),
        }),
    };
    let owner = client.account_client().authority().clone();
    let instructions: Vec<InstructionBox> = vec![
        Register::asset_definition(AssetDefinition::numeric(
            id.clone(),
            "metered_plan".to_owned(),
            AssetBalancePolicy::Global,
            Some(domain),
        ))
        .into(),
        SetKeyValue::asset_definition(
            id.clone(),
            SUBSCRIPTION_PLAN_METADATA_KEY.parse()?,
            Json::new(plan),
        )
        .into(),
        Transfer::asset_definition(owner, id.clone(), BOB_ID.clone()).into(),
    ];
    run_on_dedicated_thread({
        let client = client.clone();
        move || client.submit_all(instructions, FeePaymentIntent::authority(Vec::new(), None))
    })
    .await??;
    Ok(id)
}

async fn create_metered_subscription(
    account: &iroha::client::AccountClient,
    plan: &AssetDefinitionId,
    id: &NftId,
    trigger: &TriggerId,
    grant: bool,
) -> Result<SubscriptionState> {
    use iroha::subscriptions::SubscriptionCreate;

    let create = account
        .subscriptions()
        .prepare(&SubscriptionCreate {
            subscription_id: id.clone(),
            plan_id: plan.clone(),
            billing_trigger_id: None,
            usage_trigger_id: Some(trigger.clone()),
            first_charge_ms: None,
            grant_usage_to_provider: Some(grant),
        })
        .await?;
    let initial = create
        .resulting_subscription()
        .expect("initial usage state")
        .clone();
    assert_eq!(&initial.provider, &*BOB_ID);
    assert_eq!(&initial.subscriber, account.authority());
    assert!(initial.usage_accumulated.is_empty());
    let signed = sign_subscription_draft(account, create).await?;
    account.submit_transaction_and_wait(&signed).await?;
    let recorder = account
        .query_single(FindTriggerById::new(trigger.clone()))
        .await?;
    assert_eq!(recorder.action().authority(), account.authority());
    assert_eq!(recorder.action().repeats(), Repeats::Indefinitely);
    let Executable::Ivm(code) = recorder.action().executable() else {
        return Err(eyre!("expected usage program on {trigger}"));
    };
    assert_eq!(usage::inspect(code.as_ref()).as_ref(), Some(id));
    Ok(initial)
}

async fn committed_meter(
    subscriber: &iroha::client::AccountClient,
    id: &NftId,
    expected: SubscriptionState,
) -> Result<Nft> {
    let nft = subscriber
        .query_single(FindNftById::new(id.clone()))
        .await?;
    assert_eq!(nft.id(), id);
    assert_eq!(nft.owned_by(), subscriber.authority());
    let mut metadata = Metadata::default();
    metadata.insert(SUBSCRIPTION_METADATA_KEY.parse()?, Json::new(expected));
    metadata.insert(SubscriptionRevision::INITIAL.key(), Json::new(true));
    assert_eq!(nft.content(), &metadata);
    Ok(nft)
}

async fn delegated_usage_stays_on_enrolled_subscription(
    network: &sandbox::SerializedNetwork,
    client: &Client,
) -> Result<()> {
    use iroha::subscriptions::{SubscriptionDraftArtifact, SubscriptionUsage};

    // Keep both signers on the validator used by network.client().
    let bob = network.peers()[0].client_for(&BOB_ID, BOB_KEYPAIR.private_key().clone());
    let provider = bob.account_client();
    let subscriber = client.account_client();
    assert_ne!(provider.authority(), subscriber.authority());
    let unit: Name = "requests".parse()?;
    let plan = register_metered_plan(client, &unit).await?;
    let first: NftId = "meter_one$wonderland.universal".parse()?;
    let second: NftId = "meter_two$wonderland.universal".parse()?;
    let trigger: TriggerId = "record_meter_one".parse()?;
    let mut recorded =
        create_metered_subscription(subscriber, &plan, &first, &trigger, true).await?;
    let untouched = create_metered_subscription(
        subscriber,
        &plan,
        &second,
        &"record_meter_two".parse()?,
        false,
    )
    .await?;

    let usage = SubscriptionUsage {
        unit_key: unit.clone(),
        delta: Quantity::from(3_u32),
        usage_trigger_id: Some(trigger.clone()),
    };
    let draft = provider
        .subscriptions()
        .prepare_usage(&first, &usage)
        .await?;
    assert_eq!(draft.network_id(), provider.network_id());
    assert_eq!(draft.authority(), provider.authority());
    let SubscriptionDraftArtifact::Payload(payload) = draft.into_artifact() else {
        return Err(eyre!("expected a quoted usage payload"));
    };
    let signed = provider.sign_transaction(*payload)?;
    provider.submit_transaction_and_wait(&signed).await?;
    recorded
        .usage_accumulated
        .insert(unit.clone(), usage.delta.clone());

    let snapshots = [
        committed_meter(subscriber, &first, recorded).await?,
        committed_meter(subscriber, &second, untouched).await?,
    ];

    // The provider has permission to invoke this trigger. Only the NFT in
    // the argument changes. Both subscriptions have the same owner and unit.
    let wrong = ExecuteTrigger::new(trigger).with_args(SubscriptionUsageDelta {
        subscription_nft_id: second,
        unit_key: unit,
        delta: usage.delta,
    });
    let signed = sign_subscription_instructions(provider, vec![wrong.into()]).await?;
    let hash = signed.hash();
    let error = run_on_dedicated_thread(move || bob.submit_transaction_and_wait(&signed))
        .await?
        .expect_err("a usage grant must be confined to the enrolled subscription");
    let failure = error
        .downcast_ref::<TransactionFinalityFailure>()
        .ok_or_else(|| eyre!("missing state-resolved usage rejection: {error:?}"))?;
    failure.validate_for_hash(hash)?;
    assert_eq!(failure.response().status.kind, "Rejected");
    assert!(
        error.chain().any(|cause| matches!(
            cause.downcast_ref::<InstructionExecutionError>(),
            Some(InstructionExecutionError::Conversion(reason)) if reason.contains("AssertionFailed")
        )),
        "unexpected usage rejection: {error:?}"
    );
    for before in snapshots {
        let after = subscriber
            .query_single(FindNftById::new(before.id().clone()))
            .await?;
        assert_eq!(after.owned_by(), before.owned_by());
        assert_eq!(after.content(), before.content());
    }
    Ok(())
}

async fn create_fixed_subscription(
    account: &iroha::client::AccountClient,
    id: &NftId,
    trigger: &TriggerId,
    plan_name: &str,
    due: u64,
) -> Result<Trigger> {
    use iroha::subscriptions::SubscriptionCreate;

    // Alice owns wonderland. Keep the initial schedule outside the test.
    let create = account
        .subscriptions()
        .prepare(&SubscriptionCreate {
            subscription_id: id.clone(),
            plan_id: AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal")?,
                plan_name.parse()?,
            ),
            billing_trigger_id: Some(trigger.clone()),
            usage_trigger_id: None,
            first_charge_ms: Some(due),
            grant_usage_to_provider: None,
        })
        .await?;
    let create = sign_subscription_draft(account, create).await?;
    account.submit_transaction_and_wait(&create).await?;
    let billing = account
        .query_single(FindTriggerById::new(trigger.clone()))
        .await?;
    assert_eq!(billing.action().authority(), account.authority());
    assert_billing_binding(&billing, id);
    Ok(billing)
}

async fn signed_resume_after_immediate_cancel(client: &Client) -> Result<()> {
    use iroha::{data_model::query::error::FindError, query::AsyncQueryBuilderExt as _};

    let account = client.account_client();
    let subscriptions = account.subscriptions();
    let id: NftId = "signed_resume$wonderland.universal".parse()?;
    let trigger: TriggerId = "signed_resume_billing".parse()?;
    let due = u64::try_from((current_time() + Duration::from_secs(3_600)).as_millis())?;
    create_fixed_subscription(account, &id, &trigger, "fixed_plan", due).await?;

    let pause = sign_subscription_draft(account, subscriptions.prepare_pause(&id).await?).await?;
    account.submit_transaction_and_wait(&pause).await?;
    let paused_key = SubscriptionRevision::INITIAL.next(true).unwrap().key();
    let paused = account.query_single(FindNftById::new(id.clone())).await?;
    assert_eq!(paused.content().get(&paused_key), Some(&Json::new(true)));

    // Both signatures authorize the same paused revision. Commit cancellation first.
    let resume = subscriptions.prepare_resume(&id, Some(due)).await?;
    let stale = sign_subscription_draft(account, resume).await?;
    let cancel = subscriptions
        .prepare_cancel(&id, SubscriptionCancelMode::Immediate)
        .await?;
    let expected = cancel
        .resulting_subscription()
        .expect("cancellation state")
        .clone();
    assert_eq!(expected.status, SubscriptionStatus::Canceled);
    let cancel = sign_subscription_draft(account, cancel).await?;
    account.submit_transaction_and_wait(&cancel).await?;
    let canceled = account.query_single(FindNftById::new(id.clone())).await?;
    assert_eq!(
        canceled.content().get(SUBSCRIPTION_METADATA_KEY),
        Some(&Json::new(expected))
    );
    assert!(
        !canceled
            .content()
            .iter()
            .any(|(key, _)| SubscriptionRevision::reserved(key))
    );
    assert!(
        canceled
            .content()
            .get(SUBSCRIPTION_INVOICE_METADATA_KEY)
            .is_none()
    );

    // The blocking SDK also fetches the signed transaction's authenticated rejection details.
    let stale_hash = stale.hash();
    let error = run_on_dedicated_thread({
        let client = client.clone();
        move || client.submit_transaction_and_wait(&stale)
    })
    .await?
    .expect_err("an earlier signed resume must not restore canceled billing");
    let failure = error
        .downcast_ref::<TransactionFinalityFailure>()
        .ok_or_else(|| eyre!("expected a state-resolved rejection: {error:?}"))?;
    failure.validate_for_hash(stale_hash)?;
    assert_eq!(failure.response().status.kind, "Rejected");
    assert!(
        error.chain().any(|cause| matches!(
            cause.downcast_ref::<InstructionExecutionError>(),
            Some(InstructionExecutionError::Find(FindError::MetadataKey(key))) if key == &paused_key
        )),
        "unexpected resume rejection: {error:?}"
    );

    let after = account.query_single(FindNftById::new(id)).await?;
    assert_eq!(after.content(), canceled.content());
    let triggers = account.query(FindTriggers::new()).execute_all().await?;
    assert!(!triggers.iter().any(|row| row.id() == &trigger));
    Ok(())
}

async fn cancel_paused_subscription_after_trigger_reuse(client: &Client) -> Result<()> {
    let account = client.account_client();
    let subscriptions = account.subscriptions();
    let first: NftId = "paused_first$wonderland.universal".parse()?;
    let second: NftId = "active_second$wonderland.universal".parse()?;
    let trigger: TriggerId = "reused_billing".parse()?;
    let due = u64::try_from((current_time() + Duration::from_secs(3_600)).as_millis())?;
    create_fixed_subscription(account, &first, &trigger, "fixed_plan", due).await?;
    let pause =
        sign_subscription_draft(account, subscriptions.prepare_pause(&first).await?).await?;
    account.submit_transaction_and_wait(&pause).await?;
    let paused = account
        .query_single(FindNftById::new(first.clone()))
        .await?;
    let paused_key = SubscriptionRevision::INITIAL.next(true).unwrap().key();
    assert_eq!(paused.content().get(&paused_key), Some(&Json::new(true)));
    subscriptions.prepare_resume(&first, Some(due)).await?;

    // Same owner, plan, trigger ID and schedule. Only the NFT binding changes.
    let billing = create_fixed_subscription(account, &second, &trigger, "fixed_plan", due).await?;
    assert!(
        billing
            .action()
            .metadata()
            .get(&subscription_billing_binding_key(&first))
            .is_none()
    );
    let before = account
        .query_single(FindNftById::new(second.clone()))
        .await?;
    let resume = subscriptions.prepare_resume(&first, Some(due)).await;
    assert!(
        matches!(resume, Err(iroha::Error::Http { status: 400, .. })),
        "a fresh resume cannot replace the second subscription's billing trigger: {resume:?}"
    );
    let cancel = subscriptions
        .prepare_cancel(&first, SubscriptionCancelMode::Immediate)
        .await?;
    let expected = cancel
        .resulting_subscription()
        .expect("cancellation state")
        .clone();
    assert_eq!(expected.status, SubscriptionStatus::Canceled);
    let cancel = sign_subscription_draft(account, cancel).await?;
    account.submit_transaction_and_wait(&cancel).await?;

    let canceled = account.query_single(FindNftById::new(first)).await?;
    assert_eq!(
        canceled.content().get(SUBSCRIPTION_METADATA_KEY),
        Some(&Json::new(expected))
    );
    assert!(
        !canceled
            .content()
            .iter()
            .any(|(key, _)| SubscriptionRevision::reserved(key))
    );
    let after = account.query_single(FindNftById::new(second)).await?;
    assert_eq!(after.content(), before.content());
    let retained = account.query_single(FindTriggerById::new(trigger)).await?;
    assert_eq!(retained.id(), billing.id());
    assert_eq!(retained.action(), billing.action());
    Ok(())
}

async fn fund_charge_now_plan(
    client: &Client,
    plan_name: &str,
    period_ms: u64,
    amount: &Quantity,
) -> Result<AssetId> {
    use iroha::data_model::asset::AssetBalancePolicy;

    let domain = DomainId::try_new("wonderland", "universal")?;
    let definition =
        AssetDefinitionId::derive_from_components(domain.clone(), "instant_credit".parse()?);
    let plan_id = AssetDefinitionId::derive_from_components(domain.clone(), plan_name.parse()?);
    let owner = client.account_client().authority().clone();
    let asset = AssetId::of(definition.clone(), owner.clone());
    let plan = SubscriptionPlan {
        provider: BOB_ID.clone(),
        billing: SubscriptionBilling {
            cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence { period_ms }),
            bill_for: SubscriptionBillFor::NextPeriod,
            retry_backoff_ms: 60_000,
            max_failures: 3,
            grace_ms: 0,
        },
        pricing: SubscriptionPricing::Fixed(SubscriptionFixedPricing {
            amount: amount.clone(),
            asset_definition: definition.clone(),
        }),
    };
    // Fund two charges so a duplicate debit cannot be hidden by insufficient funds.
    let funded_amount = amount.checked_add(amount).expect("two test charges fit");
    let instructions: Vec<InstructionBox> = vec![
        Register::asset_definition(AssetDefinition::numeric(
            definition,
            "instant_credit".to_owned(),
            AssetBalancePolicy::Global,
            Some(domain.clone()),
        ))
        .into(),
        Register::asset_definition(AssetDefinition::numeric(
            plan_id.clone(),
            plan_name.to_owned(),
            AssetBalancePolicy::Global,
            Some(domain),
        ))
        .into(),
        SetKeyValue::asset_definition(
            plan_id.clone(),
            SUBSCRIPTION_PLAN_METADATA_KEY.parse()?,
            Json::new(plan),
        )
        .into(),
        Transfer::asset_definition(owner, plan_id, BOB_ID.clone()).into(),
        Mint::asset_quantity(funded_amount.clone(), asset.clone()).into(),
    ];
    run_on_dedicated_thread({
        let client = client.clone();
        move || client.submit_all(instructions, FeePaymentIntent::authority(Vec::new(), None))
    })
    .await??;
    let funded = client
        .account_client()
        .query_single(FindAssetById::new(asset.clone()))
        .await?;
    assert_eq!(funded.value(), &funded_amount);
    Ok(asset)
}

async fn delayed_charge_now_bills_once(client: &Client, sync_timeout: Duration) -> Result<()> {
    const PLAN: &str = "instant_plan";
    const PERIOD_MS: u64 = 3_600_000;
    let amount = Quantity::from(25_u32);
    let asset = fund_charge_now_plan(client, PLAN, PERIOD_MS, &amount).await?;
    let account = client.account_client();
    let id: NftId = "delayed_charge$wonderland.universal".parse()?;
    let trigger: TriggerId = "delayed_charge_billing".parse()?;
    let initial = u64::try_from((current_time() + Duration::from_secs(86_400)).as_millis())?;
    let original = create_fixed_subscription(account, &id, &trigger, PLAN, initial).await?;
    assert_eq!(
        original.action().filter(),
        &EventFilterBox::Time(TimeEventFilter::new(ExecutionTime::Schedule(
            TimeSchedule::starting_at(Duration::from_millis(initial)),
        ))),
    );

    let draft = account.subscriptions().prepare_charge(&id, None).await?;
    let projected = draft
        .resulting_subscription()
        .expect("charge-now subscription");
    let scheduled = projected.next_charge_ms;
    assert_eq!(&projected.subscriber, account.authority());
    assert_eq!(&projected.provider, &*BOB_ID);
    assert_ne!(projected.subscriber, projected.provider);
    let provider_asset = AssetId::of(asset.definition().clone(), projected.provider.clone());
    let next = scheduled
        .checked_add(PERIOD_MS)
        .ok_or_else(|| eyre!("period overflow"))?;
    assert!(next < initial);
    let signed = sign_subscription_draft(account, draft).await?;

    // A one-shot schedule for this exact instant would already be in the past
    // when registration commits. Keep the original signed charge time intact.
    let after_due = Duration::from_millis(scheduled) + Duration::from_millis(1);
    timeout(
        sync_timeout,
        sleep(after_due.saturating_sub(current_time())),
    )
    .await
    .wrap_err("charge-now returned a time beyond the test network's observation window")?;
    assert!(current_time() >= after_due);
    account.submit_transaction_and_wait(&signed).await?;
    let pending = account
        .query_single(FindTriggerById::new(trigger.clone()))
        .await?;
    let registered = billing_registration_ms(&pending)?;
    assert!(
        registered > scheduled,
        "registered={registered}, scheduled={scheduled}"
    );
    assert_eq!(pending.action().repeats(), Repeats::Exactly(1));
    assert_eq!(
        pending.action().filter(),
        &EventFilterBox::Time(TimeEventFilter::new(ExecutionTime::PreCommit))
    );
    assert_billing_binding(&pending, &id);

    // Sign before the callback. Billing will change the invoice and advance
    // the schedule while preserving the owner revision and trigger binding.
    let old_pause = account.subscriptions().prepare_pause(&id).await?;
    let old_pause = sign_subscription_draft(account, old_pause).await?;

    tick_block(client).await?;
    let billed = account.query_single(FindNftById::new(id.clone())).await?;
    let invoice: SubscriptionInvoice = billed
        .content()
        .get(SUBSCRIPTION_INVOICE_METADATA_KEY)
        .ok_or_else(|| eyre!("missing invoice after the first eligible block"))?
        .try_into_any_norito()?;
    assert_eq!(invoice.subscription_nft_id, id);
    assert_eq!(invoice.status, SubscriptionInvoiceStatus::Paid);
    assert_eq!(invoice.amount, amount);
    assert_eq!(&invoice.asset_definition, asset.definition());
    assert_eq!(invoice.period_start_ms, scheduled);
    assert_eq!(invoice.period_end_ms, next);
    assert!(invoice.attempted_at_ms >= registered);
    let state: SubscriptionState = billed
        .content()
        .get(SUBSCRIPTION_METADATA_KEY)
        .ok_or_else(|| eyre!("missing subscription after billing"))?
        .try_into_any_norito()?;
    assert_eq!(state.status, SubscriptionStatus::Active);
    assert_eq!(state.failure_count, 0);
    assert_eq!(state.current_period_start_ms, scheduled);
    assert_eq!(state.current_period_end_ms, next);
    assert_eq!(state.next_charge_ms, next);
    let revision = SubscriptionRevision::INITIAL.next(false).unwrap();
    assert_eq!(
        billed.content().get(&revision.key()),
        Some(&Json::new(true))
    );
    let renewed = account
        .query_single(FindTriggerById::new(trigger.clone()))
        .await?;
    assert_billing_binding(&renewed, &id);
    assert_eq!(renewed.action().repeats(), Repeats::Exactly(1));
    assert_eq!(
        renewed.action().filter(),
        &EventFilterBox::Time(TimeEventFilter::new(ExecutionTime::Schedule(
            TimeSchedule::starting_at(Duration::from_millis(next)),
        )))
    );

    let hash = old_pause.hash();
    let error = run_on_dedicated_thread({
        let client = client.clone();
        move || client.submit_transaction_and_wait(&old_pause)
    })
    .await?
    .expect_err("a pause signed before payment cannot overwrite the paid period");
    let failure = error
        .downcast_ref::<TransactionFinalityFailure>()
        .ok_or_else(|| eyre!("missing state-resolved pause rejection: {error:?}"))?;
    failure.validate_for_hash(hash)?;
    assert_eq!(failure.response().status.kind, "Rejected");
    assert!(
        error.chain().any(|cause| matches!(
            cause.downcast_ref::<InstructionExecutionError>(),
            Some(InstructionExecutionError::Conversion(reason)) if reason.contains("AssertionFailed")
        )),
        "unexpected pause rejection: {error:?}"
    );

    tick_block(client).await?;
    let after = account.query_single(FindNftById::new(id)).await?;
    assert_eq!(after.content(), billed.content());
    let retained = account.query_single(FindTriggerById::new(trigger)).await?;
    assert_eq!(retained.action(), renewed.action());
    for balance in [asset, provider_asset] {
        let observed = account.query_single(FindAssetById::new(balance)).await?;
        assert_eq!(observed.value(), &amount);
    }
    Ok(())
}

#[allow(clippy::too_many_lines)]
async fn subscription_usage_arrears_billing_charges_usage_scenario(
    network: &sandbox::SerializedNetwork,
    client: &Client,
) -> Result<()> {
    let client = client.clone();
    run_or_skip(
        stringify!(subscription_usage_arrears_billing_charges_usage),
        || async {
            let provider = ALICE_ID.clone();
            let subscriber = BOB_ID.clone();
            let charge_def_id: AssetDefinitionId = AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal")?,
                "usd".parse()?,
            );
            let plan_id: AssetDefinitionId = AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal")?,
                "usage_plan".parse()?,
            );
            let billing_trigger_id: TriggerId = "usage_billing".parse()?;
            let usage_trigger_id: TriggerId = "usage_record".parse()?;
            let nft_id: NftId = "subscription_usage$wonderland.universal".parse()?;
            let unit_key: Name = "requests".parse()?;
            let period_ms = 2_000_u64;
            let retry_backoff_ms = 500_u64;
            let unit_price = Quantity::from(2_u32);
            let usage_delta = Quantity::from(3_u32);
            let amount = Quantity::from(6_u32);
            let initial_balance = Quantity::from(100_u32);
            run_on_dedicated_thread({
                let client = client.clone();
                let charge_def_id = charge_def_id.clone();
                move || {
                    client.submit(
                        Register::asset_definition(AssetDefinition::numeric(
                            charge_def_id.clone(),
                            "usd".to_owned(),
                            iroha_data_model::asset::AssetBalancePolicy::Global,
                            Some(DomainId::try_new("wonderland", "universal")?),
                        )),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            run_on_dedicated_thread({
                let client = client.clone();
                let plan_id = plan_id.clone();
                move || {
                    client.submit(
                        Register::asset_definition(AssetDefinition::numeric(
                            plan_id.clone(),
                            "usage_plan".to_owned(),
                            iroha_data_model::asset::AssetBalancePolicy::Global,
                            Some(DomainId::try_new("wonderland", "universal")?),
                        )),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            let plan = SubscriptionPlan {
                provider: provider.clone(),
                billing: SubscriptionBilling {
                    cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                        period_ms,
                    }),
                    bill_for: SubscriptionBillFor::PreviousPeriod,
                    retry_backoff_ms,
                    max_failures: 3,
                    grace_ms: 0,
                },
                pricing: SubscriptionPricing::Usage(SubscriptionUsagePricing {
                    unit_price: unit_price.clone(),
                    unit_key: unit_key.clone(),
                    asset_definition: charge_def_id.clone(),
                }),
            };
            let plan_key: Name = SUBSCRIPTION_PLAN_METADATA_KEY.parse()?;
            run_on_dedicated_thread({
                let client = client.clone();
                let plan_id = plan_id.clone();
                let plan_key = plan_key.clone();
                let plan = plan.clone();
                move || {
                    client.submit(
                        SetKeyValue::asset_definition(plan_id, plan_key, Json::new(plan)),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            let asset_id = AssetId::new(charge_def_id.clone(), subscriber.clone());
            let mint_amount = initial_balance.clone();
            run_on_dedicated_thread({
                let client = client.clone();
                let asset_id = asset_id.clone();
                let amount = mint_amount;
                move || {
                    client.submit(
                        Mint::asset_quantity(amount, asset_id),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            let bob_client = network
                .peer()
                .client_for(&subscriber, BOB_KEYPAIR.private_key().clone());
            let transfer_permission: Permission =
                iroha_executor_data_model::permission::asset::CanTransferAsset {
                    asset: asset_id.clone(),
                }
                .into();
            run_on_dedicated_thread({
                let client = bob_client.clone();
                let provider = provider.clone();
                move || {
                    client.submit(
                        Grant::account_permission(transfer_permission, provider),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            let start_ms = schedule_start_ms(network);
            let subscription_state = SubscriptionState {
                plan_id: plan_id.clone(),
                provider: provider.clone(),
                subscriber: subscriber.clone(),
                status: SubscriptionStatus::Active,
                current_period_start_ms: start_ms - period_ms,
                current_period_end_ms: start_ms,
                next_charge_ms: start_ms,
                cancel_at_period_end: false,
                cancel_at_ms: None,
                failure_count: 0,
                usage_accumulated: BTreeMap::new(),
                billing_trigger_id: billing_trigger_id.clone(),
            };
            let usage_args = SubscriptionUsageDelta {
                subscription_nft_id: nft_id.clone(),
                unit_key: unit_key.clone(),
                delta: usage_delta.clone(),
            };
            let first_tick = register_subscription(
                &client,
                &nft_id,
                &subscription_state,
                Some((usage_trigger_id, usage_args)),
            )
            .await?;
            let usage_state = run_on_dedicated_thread({
                let client = client.clone();
                let nft_id = nft_id.clone();
                move || subscription_state_for_nft(&client, &nft_id)
            })
            .await??;
            assert_eq!(
                usage_state.usage_accumulated.get(&unit_key),
                Some(&usage_delta)
            );
            let poll_delay = std::cmp::max(
                Duration::from_millis(200),
                network
                    .block_cadence()
                    .checked_div(2)
                    .unwrap_or_else(|| network.block_cadence()),
            );
            let invoice = wait_for_invoice_status(
                &client,
                &nft_id,
                &billing_trigger_id,
                SubscriptionInvoiceStatus::Paid,
                first_tick,
                network.sync_timeout(),
                poll_delay,
            )
            .await?;
            assert_eq!(invoice.subscription_nft_id, nft_id);
            assert_eq!(invoice.amount, amount);
            assert_eq!(invoice.asset_definition, charge_def_id);
            assert_eq!(invoice.period_start_ms, start_ms - period_ms);
            assert_eq!(invoice.period_end_ms, start_ms);
            let billed_state = run_on_dedicated_thread({
                let client = client.clone();
                let nft_id = nft_id.clone();
                move || subscription_state_for_nft(&client, &nft_id)
            })
            .await??;
            assert_eq!(billed_state.status, SubscriptionStatus::Active);
            assert_eq!(billed_state.failure_count, 0);
            assert_eq!(billed_state.next_charge_ms, start_ms + period_ms);
            assert_eq!(billed_state.current_period_start_ms, start_ms);
            assert_eq!(billed_state.current_period_end_ms, start_ms + period_ms);
            assert!(!billed_state.usage_accumulated.contains_key(&unit_key));
            let final_balance = run_on_dedicated_thread({
                let client = client.clone();
                let asset_id = asset_id.clone();
                move || asset_value(&client, &asset_id)
            })
            .await??;
            let expected_balance = initial_balance
                .checked_sub(&amount)
                .expect("balance should cover usage bill");
            assert_eq!(final_balance, expected_balance);
            Ok(())
        },
    )
    .await
}
#[allow(clippy::too_many_lines)]
async fn subscription_fixed_advance_billing_charges_future_period_scenario(
    network: &sandbox::SerializedNetwork,
    client: &Client,
) -> Result<()> {
    let client = client.clone();
    run_or_skip(
        stringify!(subscription_fixed_advance_billing_charges_future_period),
        || async {
            let provider = ALICE_ID.clone();
            let subscriber = BOB_ID.clone();
            let charge_def_id: AssetDefinitionId = AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal")?,
                "usd_fixed".parse()?,
            );
            let plan_id: AssetDefinitionId = AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal")?,
                "fixed_plan".parse()?,
            );
            let billing_trigger_id: TriggerId = "fixed_billing".parse()?;
            let nft_id: NftId = "subscription_fixed$wonderland.universal".parse()?;
            let period_ms = 3_000_u64;
            let amount = Quantity::from(120_u32);
            let initial_balance = Quantity::from(300_u32);
            run_on_dedicated_thread({
                let client = client.clone();
                let charge_def_id = charge_def_id.clone();
                move || {
                    client.submit(
                        Register::asset_definition(AssetDefinition::numeric(
                            charge_def_id.clone(),
                            "usd_fixed".to_owned(),
                            iroha_data_model::asset::AssetBalancePolicy::Global,
                            Some(DomainId::try_new("wonderland", "universal")?),
                        )),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            run_on_dedicated_thread({
                let client = client.clone();
                let plan_id = plan_id.clone();
                move || {
                    client.submit(
                        Register::asset_definition(AssetDefinition::numeric(
                            plan_id.clone(),
                            "fixed_plan".to_owned(),
                            iroha_data_model::asset::AssetBalancePolicy::Global,
                            Some(DomainId::try_new("wonderland", "universal")?),
                        )),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            let plan = SubscriptionPlan {
                provider: provider.clone(),
                billing: SubscriptionBilling {
                    cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                        period_ms,
                    }),
                    bill_for: SubscriptionBillFor::NextPeriod,
                    retry_backoff_ms: 1_000,
                    max_failures: 3,
                    grace_ms: 0,
                },
                pricing: SubscriptionPricing::Fixed(SubscriptionFixedPricing {
                    amount: amount.clone(),
                    asset_definition: charge_def_id.clone(),
                }),
            };
            let plan_key: Name = SUBSCRIPTION_PLAN_METADATA_KEY.parse()?;
            run_on_dedicated_thread({
                let client = client.clone();
                let plan_id = plan_id.clone();
                let plan_key = plan_key.clone();
                let plan = plan.clone();
                move || {
                    client.submit(
                        SetKeyValue::asset_definition(plan_id, plan_key, Json::new(plan)),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            let asset_id = AssetId::new(charge_def_id.clone(), subscriber.clone());
            let mint_amount = initial_balance.clone();
            run_on_dedicated_thread({
                let client = client.clone();
                let asset_id = asset_id.clone();
                let amount = mint_amount;
                move || {
                    client.submit(
                        Mint::asset_quantity(amount, asset_id),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            let bob_client = network
                .peer()
                .client_for(&subscriber, BOB_KEYPAIR.private_key().clone());
            let transfer_permission: Permission =
                iroha_executor_data_model::permission::asset::CanTransferAsset {
                    asset: asset_id.clone(),
                }
                .into();
            run_on_dedicated_thread({
                let client = bob_client.clone();
                let provider = provider.clone();
                move || {
                    client.submit(
                        Grant::account_permission(transfer_permission, provider),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            let start_ms = schedule_start_ms(network);
            let subscription_state = SubscriptionState {
                plan_id: plan_id.clone(),
                provider: provider.clone(),
                subscriber: subscriber.clone(),
                status: SubscriptionStatus::Active,
                current_period_start_ms: start_ms,
                current_period_end_ms: start_ms + period_ms,
                next_charge_ms: start_ms,
                cancel_at_period_end: false,
                cancel_at_ms: None,
                failure_count: 0,
                usage_accumulated: BTreeMap::new(),
                billing_trigger_id: billing_trigger_id.clone(),
            };
            let first_tick =
                register_subscription(&client, &nft_id, &subscription_state, None).await?;
            let poll_delay = std::cmp::max(
                Duration::from_millis(200),
                network
                    .block_cadence()
                    .checked_div(2)
                    .unwrap_or_else(|| network.block_cadence()),
            );
            let invoice = wait_for_invoice_status(
                &client,
                &nft_id,
                &billing_trigger_id,
                SubscriptionInvoiceStatus::Paid,
                first_tick,
                network.sync_timeout(),
                poll_delay,
            )
            .await?;
            assert_eq!(invoice.amount, amount);
            assert_eq!(invoice.asset_definition, charge_def_id);
            assert_eq!(invoice.period_start_ms, start_ms);
            assert_eq!(invoice.period_end_ms, start_ms + period_ms);
            let billed_state = run_on_dedicated_thread({
                let client = client.clone();
                let nft_id = nft_id.clone();
                move || subscription_state_for_nft(&client, &nft_id)
            })
            .await??;
            assert_eq!(billed_state.status, SubscriptionStatus::Active);
            assert_eq!(billed_state.current_period_start_ms, start_ms);
            assert_eq!(billed_state.current_period_end_ms, start_ms + period_ms);
            assert_eq!(billed_state.next_charge_ms, start_ms + period_ms);
            let final_balance = run_on_dedicated_thread({
                let client = client.clone();
                let asset_id = asset_id.clone();
                move || asset_value(&client, &asset_id)
            })
            .await??;
            let expected_balance = initial_balance
                .checked_sub(&amount)
                .expect("balance should cover fixed bill");
            assert_eq!(final_balance, expected_balance);
            Ok(())
        },
    )
    .await
}
#[allow(clippy::too_many_lines)]
async fn subscription_retry_grace_failure_marks_past_due_scenario(
    network: &sandbox::SerializedNetwork,
    client: &Client,
) -> Result<()> {
    let client = client.clone();
    run_or_skip(
        stringify!(subscription_retry_grace_failure_marks_past_due),
        || async {
            let provider = ALICE_ID.clone();
            let subscriber = BOB_ID.clone();
            let charge_def_id: AssetDefinitionId = AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal")?,
                "usd_retry".parse()?,
            );
            let plan_id: AssetDefinitionId = AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal")?,
                "retry_plan".parse()?,
            );
            let billing_trigger_id: TriggerId = "retry_billing".parse()?;
            let nft_id: NftId = "subscription_retry$wonderland.universal".parse()?;
            let period_ms = 1_500_u64;
            let retry_backoff_ms = 750_u64;
            let amount = Quantity::from(120_u32);
            let initial_balance = Quantity::from(50_u32);
            run_on_dedicated_thread({
                let client = client.clone();
                let charge_def_id = charge_def_id.clone();
                move || {
                    client.submit(
                        Register::asset_definition(AssetDefinition::numeric(
                            charge_def_id.clone(),
                            "usd_retry".to_owned(),
                            iroha_data_model::asset::AssetBalancePolicy::Global,
                            Some(DomainId::try_new("wonderland", "universal")?),
                        )),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            run_on_dedicated_thread({
                let client = client.clone();
                let plan_id = plan_id.clone();
                move || {
                    client.submit(
                        Register::asset_definition(AssetDefinition::numeric(
                            plan_id.clone(),
                            "retry_plan".to_owned(),
                            iroha_data_model::asset::AssetBalancePolicy::Global,
                            Some(DomainId::try_new("wonderland", "universal")?),
                        )),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            let plan = SubscriptionPlan {
                provider: provider.clone(),
                billing: SubscriptionBilling {
                    cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                        period_ms,
                    }),
                    bill_for: SubscriptionBillFor::PreviousPeriod,
                    retry_backoff_ms,
                    max_failures: 3,
                    grace_ms: 0,
                },
                pricing: SubscriptionPricing::Fixed(SubscriptionFixedPricing {
                    amount: amount.clone(),
                    asset_definition: charge_def_id.clone(),
                }),
            };
            let plan_key: Name = SUBSCRIPTION_PLAN_METADATA_KEY.parse()?;
            run_on_dedicated_thread({
                let client = client.clone();
                let plan_id = plan_id.clone();
                let plan_key = plan_key.clone();
                let plan = plan.clone();
                move || {
                    client.submit(
                        SetKeyValue::asset_definition(plan_id, plan_key, Json::new(plan)),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            let asset_id = AssetId::new(charge_def_id.clone(), subscriber.clone());
            let mint_amount = initial_balance.clone();
            run_on_dedicated_thread({
                let client = client.clone();
                let asset_id = asset_id.clone();
                let amount = mint_amount;
                move || {
                    client.submit(
                        Mint::asset_quantity(amount, asset_id),
                        iroha_data_model::transaction::FeePaymentIntent::authority(
                            Vec::new(),
                            None,
                        ),
                    )
                }
            })
            .await??;
            let start_ms = schedule_start_ms(network);
            let subscription_state = SubscriptionState {
                plan_id: plan_id.clone(),
                provider: provider.clone(),
                subscriber: subscriber.clone(),
                status: SubscriptionStatus::Active,
                current_period_start_ms: start_ms - period_ms,
                current_period_end_ms: start_ms,
                next_charge_ms: start_ms,
                cancel_at_period_end: false,
                cancel_at_ms: None,
                failure_count: 0,
                usage_accumulated: BTreeMap::new(),
                billing_trigger_id: billing_trigger_id.clone(),
            };
            let first_tick =
                register_subscription(&client, &nft_id, &subscription_state, None).await?;
            let poll_delay = std::cmp::max(
                Duration::from_millis(200),
                network
                    .block_cadence()
                    .checked_div(2)
                    .unwrap_or_else(|| network.block_cadence()),
            );
            let invoice = wait_for_invoice_status(
                &client,
                &nft_id,
                &billing_trigger_id,
                SubscriptionInvoiceStatus::Failed,
                first_tick,
                network.sync_timeout(),
                poll_delay,
            )
            .await?;
            assert_eq!(invoice.subscription_nft_id, nft_id);
            assert_eq!(invoice.amount, amount);
            assert_eq!(invoice.asset_definition, charge_def_id);
            assert_eq!(invoice.period_start_ms, start_ms - period_ms);
            assert_eq!(invoice.period_end_ms, start_ms);
            let billed_state = run_on_dedicated_thread({
                let client = client.clone();
                let nft_id = nft_id.clone();
                move || subscription_state_for_nft(&client, &nft_id)
            })
            .await??;
            assert_eq!(billed_state.status, SubscriptionStatus::PastDue);
            assert_eq!(billed_state.failure_count, 1);
            assert_eq!(
                billed_state.next_charge_ms,
                invoice.attempted_at_ms.saturating_add(retry_backoff_ms)
            );
            let final_balance = run_on_dedicated_thread({
                let client = client.clone();
                let asset_id = asset_id.clone();
                move || asset_value(&client, &asset_id)
            })
            .await??;
            assert_eq!(final_balance, initial_balance);
            Ok(())
        },
    )
    .await
}
