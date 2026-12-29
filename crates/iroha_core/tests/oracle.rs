//! Oracle ISI integration tests.
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
    str::FromStr,
    sync::Arc,
};

use iroha_config::parameters::{
    actual::{
        Oracle as OracleConfig, OracleChangeThresholds, OracleEconomics, OracleGovernance,
        OracleTwitterBinding,
    },
    defaults,
};
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::Execute as _,
    smartcontracts::{ValidQuery, ValidSingularQuery},
    state::{State, StateTransaction, World, WorldReadOnly},
    telemetry::StateTelemetry,
};
use iroha_crypto::{Hash, KeyPair, PrivateKey, SignatureOf};
use iroha_data_model::{
    account::Account,
    asset::{Asset, AssetDefinition},
    block::BlockHeader,
    domain::Domain,
    isi::{
        AggregateOracleFeed, InstructionBox, OpenOracleDispute, ProposeOracleChange,
        RecordTwitterBinding, RegisterOracleFeed, ResolveOracleDispute, RevokeTwitterBinding,
        RollbackOracleChange, SubmitOracleObservation, VoteOracleChangeStage,
    },
    nexus::UniversalAccountId,
    oracle::{
        AbsoluteOutlier, AggregationRule, FeedConfig, FeedConfigVersion, FeedEventOutcome, FeedId,
        FeedSlot, KeyedHash, Observation, ObservationBody, ObservationErrorCode,
        ObservationOutcome, ObservationValue, OracleChangeClass, OracleChangeId, OracleChangeStage,
        OracleChangeStatus, OracleProviderKey, OutlierPolicy, RiskClass, TWITTER_FOLLOW_FEED_ID,
        TwitterBindingAttestation, TwitterBindingStatus,
    },
    permission::Permission,
    prelude::*,
    query::dsl::CompoundPredicate,
    role::{Role, RoleId},
};
use iroha_executor_data_model::permission::oracle as oracle_permission;
use iroha_primitives::numeric::Quantity;
use iroha_telemetry::metrics::Metrics;
use mv::storage::StorageReadOnly;
use nonzero_ext::nonzero;

fn test_telemetry() -> StateTelemetry {
    StateTelemetry::new(Arc::new(Metrics::default()), false)
}

fn oracle_config() -> OracleConfig {
    OracleConfig {
        history_depth: nonzero!(4_usize),
        economics: OracleEconomics {
            reward_asset: defaults::oracle::reward_asset(),
            reward_pool: defaults::oracle::reward_pool(),
            reward_amount: defaults::oracle::reward_amount(),
            slash_asset: defaults::oracle::slash_asset(),
            slash_receiver: defaults::oracle::slash_receiver(),
            slash_outlier_amount: defaults::oracle::slash_outlier_amount(),
            slash_error_amount: defaults::oracle::slash_error_amount(),
            slash_no_show_amount: defaults::oracle::slash_no_show_amount(),
            dispute_bond_asset: defaults::oracle::dispute_bond_asset(),
            dispute_bond_amount: defaults::oracle::dispute_bond_amount(),
            dispute_reward_amount: defaults::oracle::dispute_reward_amount(),
            frivolous_slash_amount: defaults::oracle::frivolous_slash_amount(),
        },
        governance: OracleGovernance {
            intake_sla_blocks: defaults::oracle::intake_sla_blocks(),
            rules_sla_blocks: defaults::oracle::rules_sla_blocks(),
            cop_sla_blocks: defaults::oracle::cop_sla_blocks(),
            technical_sla_blocks: defaults::oracle::technical_sla_blocks(),
            policy_jury_sla_blocks: defaults::oracle::policy_jury_sla_blocks(),
            enact_sla_blocks: defaults::oracle::enact_sla_blocks(),
            intake_min_votes: defaults::oracle::intake_min_votes(),
            rules_min_votes: defaults::oracle::rules_min_votes(),
            cop_min_votes: OracleChangeThresholds {
                low: defaults::oracle::cop_low_votes(),
                medium: defaults::oracle::cop_medium_votes(),
                high: defaults::oracle::cop_high_votes(),
            },
            technical_min_votes: defaults::oracle::technical_min_votes(),
            policy_jury_min_votes: OracleChangeThresholds {
                low: defaults::oracle::policy_jury_low_votes(),
                medium: defaults::oracle::policy_jury_medium_votes(),
                high: defaults::oracle::policy_jury_high_votes(),
            },
        },
        twitter_binding: OracleTwitterBinding {
            feed_id: defaults::oracle::twitter_binding_feed_id(),
            pepper_id: defaults::oracle::twitter_binding_pepper_id(),
            max_ttl_ms: defaults::oracle::twitter_binding_max_ttl_ms(),
            min_ttl_ms: defaults::oracle::twitter_binding_min_ttl_ms(),
            min_update_spacing_ms: defaults::oracle::twitter_binding_min_update_spacing_ms(),
        },
    }
}

fn single_voter_oracle_config() -> OracleConfig {
    let mut config = oracle_config();
    config.governance.intake_min_votes = nonzero!(1_usize);
    config.governance.rules_min_votes = nonzero!(1_usize);
    config.governance.cop_min_votes = OracleChangeThresholds {
        low: nonzero!(1_usize),
        medium: nonzero!(1_usize),
        high: nonzero!(1_usize),
    };
    config.governance.technical_min_votes = nonzero!(1_usize);
    config.governance.policy_jury_min_votes = OracleChangeThresholds {
        low: nonzero!(1_usize),
        medium: nonzero!(1_usize),
        high: nonzero!(1_usize),
    };
    config
}

fn feed_config(feed_id: FeedId, providers: Vec<AccountId>) -> FeedConfig {
    let committee_size = u16::try_from(providers.len()).expect("provider count fits");
    FeedConfig {
        feed_id,
        feed_config_version: FeedConfigVersion(1),
        providers,
        connector_id: "http-bin".to_string(),
        connector_version: 1,
        cadence_slots: nonzero!(1_u64),
        aggregation: AggregationRule::MedianMad(300),
        outlier_policy: OutlierPolicy::Mad(350),
        min_signers: 1,
        committee_size,
        risk_class: RiskClass::Low,
        max_observers: 4,
        max_value_len: 128,
        max_error_rate_bps: 250,
        dispute_window_slots: nonzero!(4_u64),
        replay_window_slots: nonzero!(2_u64),
    }
}

fn two_provider_feed(
    feed_id: &FeedId,
    provider_a: &AccountId,
    provider_b: &AccountId,
) -> FeedConfig {
    feed_config(
        feed_id.clone(),
        vec![provider_a.clone(), provider_b.clone()],
    )
}

fn oracle_participants() -> ((AccountId, KeyPair), (AccountId, KeyPair)) {
    (
        iroha_test_samples::gen_account_in("validators"),
        iroha_test_samples::gen_account_in("validators"),
    )
}

fn checked_signature_of<T: norito::codec::Encode>(
    private_key: &PrivateKey,
    payload: &T,
) -> SignatureOf<T> {
    SignatureOf::try_new(private_key, payload).expect("test fixture signing should succeed")
}

fn observation(
    provider: AccountId,
    signer: &KeyPair,
    feed_id: &FeedId,
    slot: u64,
    request_hash: Hash,
    value: i128,
) -> Observation {
    observation_with_outcome(
        provider,
        signer,
        feed_id,
        slot,
        request_hash,
        ObservationOutcome::Value(ObservationValue::new(value, 5)),
    )
}

fn error_observation(
    provider: AccountId,
    signer: &KeyPair,
    feed_id: &FeedId,
    slot: u64,
    request_hash: Hash,
    code: ObservationErrorCode,
) -> Observation {
    observation_with_outcome(
        provider,
        signer,
        feed_id,
        slot,
        request_hash,
        ObservationOutcome::Error(code),
    )
}

fn observation_with_outcome(
    provider: AccountId,
    signer: &KeyPair,
    feed_id: &FeedId,
    slot: u64,
    request_hash: Hash,
    outcome: ObservationOutcome,
) -> Observation {
    let body = ObservationBody {
        feed_id: feed_id.clone(),
        feed_config_version: FeedConfigVersion(1),
        slot,
        provider_id: provider,
        connector_id: "http-bin".to_string(),
        connector_version: 1,
        request_hash,
        outcome,
        timestamp_ms: Some(1_700_000_000_000),
    };
    let signature = checked_signature_of(signer.private_key(), &body);
    Observation { body, signature }
}

fn grant_permission(world: &mut World, account: &AccountId, permission: impl Into<Permission>) {
    let permission = permission.into();
    let mut permissions = {
        let permissions = world.account_permissions_mut_for_testing().view();
        permissions.get(account).cloned().unwrap_or_default()
    };
    permissions.insert(permission);
    world
        .account_permissions_mut_for_testing()
        .insert(account.clone(), permissions);
}

fn grant_oracle_operator_permissions(world: &mut World, account: &AccountId) {
    grant_permission(world, account, oracle_permission::CanRegisterOracleFeed);
    grant_permission(world, account, oracle_permission::CanProposeOracleChange);
    grant_permission(world, account, oracle_permission::CanRollbackOracleChange);
    grant_permission(world, account, oracle_permission::CanResolveOracleDispute);
    grant_permission(world, account, oracle_permission::CanManageTwitterBindings);
    for stage in [
        OracleChangeStage::Intake,
        OracleChangeStage::RulesCommittee,
        OracleChangeStage::CopReview,
        OracleChangeStage::TechnicalAudit,
        OracleChangeStage::PolicyJury,
        OracleChangeStage::Enactment,
    ] {
        grant_permission(
            world,
            account,
            oracle_permission::CanVoteOracleChangeStage { stage },
        );
    }
}

fn execute_boxed(
    instruction: impl Into<InstructionBox>,
    authority: &AccountId,
    tx: &mut StateTransaction<'_, '_>,
) -> Result<(), iroha_data_model::isi::error::InstructionExecutionError> {
    let instruction: InstructionBox = instruction.into();
    instruction.execute(authority, tx)
}

fn assert_rejects_with(
    result: Result<(), iroha_data_model::isi::error::InstructionExecutionError>,
    expected: &str,
) {
    let err = result.expect_err("operation should reject");
    let rendered = format!("{err:?}");
    assert!(
        rendered.contains(expected),
        "expected error to contain `{expected}`, got `{rendered}`"
    );
}

fn register_feed(tx: &mut StateTransaction<'_, '_>, authority: &AccountId, feed: FeedConfig) {
    RegisterOracleFeed { feed }
        .execute(authority, tx)
        .expect("register feed");
}

fn assert_feed_registration_rejected(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    feed: FeedConfig,
    expected: &str,
) {
    assert_rejects_with(RegisterOracleFeed { feed }.execute(authority, tx), expected);
}

fn submit_observation(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    observation: Observation,
) {
    SubmitOracleObservation { observation }
        .execute(authority, tx)
        .expect("submit observation");
}

fn assert_observation_rejected(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    observation: Observation,
    expected: &str,
) {
    assert_rejects_with(
        SubmitOracleObservation { observation }.execute(authority, tx),
        expected,
    );
}

fn aggregate_feed(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    feed_id: FeedId,
    slot: FeedSlot,
    request_hash: Hash,
    evidence_hashes: Vec<Hash>,
) {
    AggregateOracleFeed {
        feed_id,
        slot,
        request_hash,
        evidence_hashes,
    }
    .execute(authority, tx)
    .expect("aggregate feed");
}

fn assert_aggregation_rejected(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    feed_id: FeedId,
    slot: FeedSlot,
    request_hash: Hash,
    expected: &str,
) {
    assert_rejects_with(
        AggregateOracleFeed {
            feed_id,
            slot,
            request_hash,
            evidence_hashes: Vec::new(),
        }
        .execute(authority, tx),
        expected,
    );
}

fn propose_oracle_change(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    change_id: OracleChangeId,
    feed: FeedConfig,
    class: OracleChangeClass,
    payload_hash: Hash,
    evidence_hashes: Vec<Hash>,
) -> Result<(), iroha_data_model::isi::error::InstructionExecutionError> {
    execute_boxed(
        ProposeOracleChange {
            change_id,
            feed,
            class,
            payload_hash,
            evidence_hashes,
        },
        authority,
        tx,
    )
}

fn vote_oracle_change(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    change_id: OracleChangeId,
    stage: OracleChangeStage,
    approve: bool,
    evidence_hashes: Vec<Hash>,
) -> Result<(), iroha_data_model::isi::error::InstructionExecutionError> {
    execute_boxed(
        VoteOracleChangeStage {
            change_id,
            stage,
            approve,
            evidence_hashes,
        },
        authority,
        tx,
    )
}

fn rollback_oracle_change(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    change_id: OracleChangeId,
    stage: Option<OracleChangeStage>,
    reason: &str,
) -> Result<(), iroha_data_model::isi::error::InstructionExecutionError> {
    execute_boxed(
        RollbackOracleChange {
            change_id,
            stage,
            reason: reason.to_string(),
        },
        authority,
        tx,
    )
}

fn role_with_permission(role_id: RoleId, permission: impl Into<Permission>) -> Role {
    let mut permissions = BTreeSet::new();
    permissions.insert(permission.into());
    Role {
        id: role_id,
        permissions,
        permission_epochs: BTreeMap::new(),
    }
}

fn world_with_providers(providers: &[AccountId]) -> World {
    let validator_domain_id: DomainId =
        DomainId::try_new("validators", "universal").expect("domain");
    let domain: Domain = Domain::new(validator_domain_id.clone())
        .build(providers.first().expect("at least one provider"));
    let accounts = providers
        .iter()
        .map(|id| Account::new(id.clone()).build(id));
    let mut world = World::with([domain], accounts, []);
    for provider in providers {
        grant_oracle_operator_permissions(&mut world, provider);
    }
    world
}

fn world_with_provider_role_permission(
    provider: &AccountId,
    role_id: RoleId,
    permission: impl Into<Permission>,
) -> World {
    let validator_domain_id: DomainId =
        DomainId::try_new("validators", "universal").expect("domain");
    let domain: Domain = Domain::new(validator_domain_id).build(provider);
    let account = Account::new(provider.clone()).build(provider);
    let role = role_with_permission(role_id.clone(), permission);
    let mut world = World::with_assets_and_roles(
        [domain],
        [account],
        std::iter::empty::<AssetDefinition>(),
        std::iter::empty::<Asset>(),
        std::iter::empty::<Nft>(),
        [role],
    );
    world.grant_role_for_tests(provider.clone(), role_id);
    world
}

fn state_with_oracle(world: World, config: OracleConfig) -> State {
    let mut state = State::with_telemetry(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        test_telemetry(),
    );
    state.set_oracle(config);
    state
}

fn header(height: u64) -> BlockHeader {
    let nonzero_height = NonZeroU64::new(height).expect("height must be non-zero");
    BlockHeader::new(nonzero_height, None, None, None, 0, 0)
}

fn oracle_state_with_accounts(
    providers: &[AccountId],
) -> (State, AssetDefinitionId, AccountId, AccountId) {
    let asset_def_id: AssetDefinitionId = defaults::oracle::reward_asset();
    let reward_pool = defaults::oracle::reward_pool();
    let slash_receiver = defaults::oracle::slash_receiver();

    let validator_domain_id: DomainId =
        DomainId::try_new("validators", "universal").expect("domain");
    let validator_domain: Domain =
        Domain::new(validator_domain_id.clone()).build(providers.first().expect("provider"));
    let sora_domain_id: DomainId = DomainId::try_new("sora", "universal").expect("domain");
    let sora_domain: Domain = Domain::new(sora_domain_id.clone()).build(&reward_pool);

    let asset_def = AssetDefinition::numeric(asset_def_id.clone()).build(&reward_pool);
    let mut assets = vec![
        Asset::new(
            AssetId::new(asset_def_id.clone(), reward_pool.clone()),
            Quantity::from_str("10").expect("reward pool amount"),
        ),
        Asset::new(
            AssetId::new(asset_def_id.clone(), slash_receiver.clone()),
            Quantity::from_str("5").expect("slash receiver amount"),
        ),
    ];
    let accounts: Vec<_> = providers
        .iter()
        .map(|id| {
            assets.push(Asset::new(
                AssetId::new(asset_def_id.clone(), id.clone()),
                Quantity::from_str("5").expect("provider balance"),
            ));
            Account::new(id.clone()).build(id)
        })
        .collect();

    let mut world = World::with_assets(
        [validator_domain, sora_domain],
        accounts.into_iter().chain([
            Account::new(reward_pool.clone()).build(&reward_pool),
            Account::new(slash_receiver.clone()).build(&slash_receiver),
        ]),
        [asset_def],
        assets,
        [],
    );
    for provider in providers {
        grant_oracle_operator_permissions(&mut world, provider);
    }
    let state = state_with_oracle(world, oracle_config());
    (state, asset_def_id, reward_pool, slash_receiver)
}

fn aggregate_round(
    tx: &mut StateTransaction<'_, '_>,
    feed_id: &FeedId,
    providers: [(&AccountId, &KeyPair); 2],
    slot: u64,
    request: Hash,
    value: i128,
    evidence_hashes: Vec<Hash>,
) {
    for (provider, signer) in providers {
        submit_observation(
            tx,
            provider,
            observation(provider.clone(), signer, feed_id, slot, request, value),
        );
    }
    aggregate_feed(
        tx,
        providers[0].0,
        feed_id.clone(),
        slot,
        request,
        evidence_hashes,
    );
}

fn record_twitter_binding_round(
    tx: &mut StateTransaction<'_, '_>,
    provider: &AccountId,
    signer: &KeyPair,
    feed_config: &FeedConfig,
    attestation: &TwitterBindingAttestation,
) {
    register_feed(tx, provider, feed_config.clone());
    aggregate_twitter_binding(tx, provider, signer, feed_config, attestation);
    RecordTwitterBinding {
        attestation: attestation.clone(),
        feed_id: feed_config.feed_id.clone(),
    }
    .execute(provider, tx)
    .expect("record twitter binding");
}

#[test]
fn oracle_flow_persists_history_and_prunes() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let feed_id: FeedId = "price_xor_usd".parse().expect("feed id");

    let (mut state, _, _, _) =
        oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);
    let mut oracle_cfg = oracle_config();
    oracle_cfg.history_depth = nonzero!(1_usize);
    state.set_oracle(oracle_cfg);

    // First round: register feed, buffer observations, aggregate, and persist history.
    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = two_provider_feed(&feed_id, &provider_a, &provider_b);
    config.replay_window_slots = nonzero!(1_u64);
    register_feed(&mut stx, &provider_a, config.clone());

    let req0 = Hash::new(b"req-0");
    aggregate_round(
        &mut stx,
        &feed_id,
        [(&provider_a, &signer_a), (&provider_b, &signer_b)],
        10,
        req0,
        1_000_000,
        vec![Hash::new(b"bundle-0")],
    );
    stx.apply();
    sb.commit().expect("commit first block");

    {
        let view = state.view();
        let history = view
            .world()
            .oracle_history()
            .get(&feed_id)
            .expect("history exists");
        assert_eq!(history.len(), 1);
        let record = history.last().expect("latest record");
        assert_eq!(record.evidence_hashes.len(), 1);
        match &record.event.outcome {
            FeedEventOutcome::Success(success) => {
                assert_eq!(success.value, ObservationValue::new(1_000_000, 5));
                assert_eq!(success.entries.len(), 2);
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert!(view.world().oracle_observations().iter().next().is_none());
    }

    // Second round: new slot should prune history because depth is capped at one.
    let mut sb = state.block(header(2));
    let mut stx = sb.transaction();
    let req1 = Hash::new(b"req-1");
    aggregate_round(
        &mut stx,
        &feed_id,
        [(&provider_a, &signer_a), (&provider_b, &signer_b)],
        11,
        req1,
        2_000_000,
        Vec::new(),
    );
    stx.apply();
    sb.commit().expect("commit second block");

    let view = state.view();
    let history = view
        .world()
        .oracle_history()
        .get(&feed_id)
        .expect("history exists");
    assert_eq!(history.len(), 1, "older record pruned to depth");
    assert_eq!(history.last().unwrap().event.slot, 11);
    assert!(view.world().oracle_observations().iter().next().is_none());
}

#[test]
fn oracle_rejects_wrong_authority() {
    let (provider, signer) = iroha_test_samples::gen_account_in("validators");
    let (outsider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "price_xor_usd".parse().expect("feed id");
    let world = world_with_providers(&[provider.clone(), outsider.clone()]);
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let telemetry = test_telemetry();
    let state = State::with_telemetry(world, kura, query, telemetry);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    register_feed(
        &mut stx,
        &provider,
        feed_config(feed_id.clone(), vec![provider.clone()]),
    );

    let req = Hash::new(b"req-unauthorized");
    let err = SubmitOracleObservation {
        observation: observation(provider.clone(), &signer, &feed_id, 7, req, 42_000),
    }
    .execute(&outsider, &mut stx)
    .expect_err("authority mismatch must reject");
    assert!(matches!(
        err,
        iroha_data_model::isi::error::InstructionExecutionError::InvalidParameter(_)
    ));
}

#[test]
fn oracle_register_requires_typed_permission_and_accepts_role_permission() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "role_permission_feed".parse().expect("feed id");
    let validator_domain_id: DomainId =
        DomainId::try_new("validators", "universal").expect("domain");
    let domain = Domain::new(validator_domain_id).build(&provider);
    let account = Account::new(provider.clone()).build(&provider);
    let state = state_with_oracle(World::with([domain], [account], []), oracle_config());

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let err = execute_boxed(
        RegisterOracleFeed {
            feed: feed_config(feed_id.clone(), vec![provider.clone()]),
        },
        &provider,
        &mut stx,
    )
    .expect_err("direct permission or role permission is required");
    assert!(matches!(
        err,
        iroha_data_model::isi::error::InstructionExecutionError::InvalidParameter(_)
    ));

    let role_id: RoleId = "oracle_registerer".parse().expect("role id");
    let role_world = world_with_provider_role_permission(
        &provider,
        role_id,
        oracle_permission::CanRegisterOracleFeed,
    );
    let state = state_with_oracle(role_world, oracle_config());

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    execute_boxed(
        RegisterOracleFeed {
            feed: feed_config(feed_id.clone(), vec![provider.clone()]),
        },
        &provider,
        &mut stx,
    )
    .expect("role permission should authorize feed registration");
    stx.apply();
    sb.commit().expect("commit role-authorized registration");

    assert!(state.view().world().oracle_feeds().get(&feed_id).is_some());
}

#[test]
fn oracle_instruction_box_dispatch_covers_operator_surface() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let feed_id: FeedId = "dispatch_price_feed".parse().expect("feed id");
    let (mut state, _, _, _) =
        oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);

    state.set_oracle(single_voter_oracle_config());

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let config = two_provider_feed(&feed_id, &provider_a, &provider_b);
    execute_boxed(
        RegisterOracleFeed {
            feed: config.clone(),
        },
        &provider_a,
        &mut stx,
    )
    .expect("dispatch register feed");

    let request = Hash::new(b"dispatch-request");
    for (provider, signer, value) in [
        (&provider_a, &signer_a, 42_000_i128),
        (&provider_b, &signer_b, 42_100_i128),
    ] {
        execute_boxed(
            SubmitOracleObservation {
                observation: observation(provider.clone(), signer, &feed_id, 12, request, value),
            },
            provider,
            &mut stx,
        )
        .expect("dispatch submit observation");
    }
    execute_boxed(
        AggregateOracleFeed {
            feed_id: feed_id.clone(),
            slot: 12,
            request_hash: request,
            evidence_hashes: vec![Hash::new(b"dispatch-bundle")],
        },
        &provider_a,
        &mut stx,
    )
    .expect("dispatch aggregate feed");

    execute_boxed(
        OpenOracleDispute {
            feed_id: feed_id.clone(),
            slot: 12,
            request_hash: request,
            target: provider_b.clone(),
            bond: None,
            evidence_hashes: vec![Hash::new(b"dispatch-dispute")],
            reason: "provider challenge".to_string(),
        },
        &provider_a,
        &mut stx,
    )
    .expect("dispatch open dispute");
    execute_boxed(
        ResolveOracleDispute {
            dispute_id: dispute_id(&feed_id, 12, request, &provider_a, &provider_b),
            outcome: iroha_data_model::oracle::OracleDisputeOutcome::Frivolous,
            notes: "insufficient evidence".to_string(),
        },
        &provider_a,
        &mut stx,
    )
    .expect("dispatch resolve dispute");

    let change_id = OracleChangeId(Hash::new(b"dispatch-change"));
    let change_feed_id: FeedId = "dispatch_change_feed".parse().expect("feed id");
    propose_oracle_change(
        &mut stx,
        &provider_a,
        change_id,
        feed_config(change_feed_id, vec![provider_a.clone(), provider_b.clone()]),
        OracleChangeClass::Low,
        Hash::new(b"dispatch-change-payload"),
        vec![Hash::new(b"dispatch-intake")],
    )
    .expect("dispatch propose change");
    vote_oracle_change(
        &mut stx,
        &provider_a,
        change_id,
        OracleChangeStage::Intake,
        true,
        vec![Hash::new(b"dispatch-vote")],
    )
    .expect("dispatch vote stage");
    rollback_oracle_change(
        &mut stx,
        &provider_a,
        change_id,
        Some(OracleChangeStage::RulesCommittee),
        "operator rollback",
    )
    .expect("dispatch rollback change");

    let twitter_feed = twitter_feed_config(&provider_a);
    let uaid = UniversalAccountId::from_hash(Hash::new(b"dispatch-uaid"));
    let binding_hash = twitter_binding_hash(b"dispatch-user");
    let attestation = twitter_binding_attestation(&twitter_feed, &uaid, binding_hash.clone(), 100);
    execute_boxed(
        RegisterOracleFeed {
            feed: twitter_feed.clone(),
        },
        &provider_a,
        &mut stx,
    )
    .expect("dispatch register twitter feed");
    execute_boxed(
        SubmitOracleObservation {
            observation: twitter_binding_observation(
                &provider_a,
                &signer_a,
                &twitter_feed,
                &attestation,
            ),
        },
        &provider_a,
        &mut stx,
    )
    .expect("dispatch submit twitter observation");
    execute_boxed(
        AggregateOracleFeed {
            feed_id: twitter_feed.feed_id.clone(),
            slot: attestation.slot,
            request_hash: attestation.request_hash,
            evidence_hashes: Vec::new(),
        },
        &provider_a,
        &mut stx,
    )
    .expect("dispatch aggregate twitter feed");
    execute_boxed(
        RecordTwitterBinding {
            attestation,
            feed_id: twitter_feed.feed_id.clone(),
        },
        &provider_a,
        &mut stx,
    )
    .expect("dispatch record twitter binding");
    execute_boxed(
        RevokeTwitterBinding {
            binding_hash: binding_hash.clone(),
            reason: "operator cleanup".to_string(),
        },
        &provider_a,
        &mut stx,
    )
    .expect("dispatch revoke twitter binding");

    stx.apply();
    sb.commit().expect("commit dispatch block");

    let view = state.view();
    assert!(view.world().oracle_feeds().get(&feed_id).is_some());
    assert_eq!(
        view.world()
            .oracle_history()
            .get(&feed_id)
            .expect("history")
            .len(),
        1
    );
    assert!(
        view.world()
            .twitter_bindings()
            .get(&binding_hash.digest)
            .is_none()
    );
}

#[test]
fn oracle_register_rejects_invalid_feed_configs() {
    let (provider_a, _) = iroha_test_samples::gen_account_in("validators");
    let (provider_b, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "invalid_feed_config".parse().expect("feed id");
    let world = world_with_providers(&[provider_a.clone(), provider_b.clone()]);
    let state = state_with_oracle(world, oracle_config());

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();

    let mut duplicate = feed_config(
        feed_id.clone(),
        vec![provider_a.clone(), provider_a.clone()],
    );
    duplicate.committee_size = 2;
    assert_feed_registration_rejected(
        &mut stx,
        &provider_a,
        duplicate,
        "duplicate oracle provider",
    );

    let mut zero_quorum = feed_config(feed_id.clone(), vec![provider_a.clone()]);
    zero_quorum.min_signers = 0;
    assert_feed_registration_rejected(&mut stx, &provider_a, zero_quorum, "at least one signer");

    let mut oversized_committee = feed_config(feed_id.clone(), vec![provider_a.clone()]);
    oversized_committee.committee_size = 2;
    assert_feed_registration_rejected(
        &mut stx,
        &provider_a,
        oversized_committee,
        "committee_size 2 exceeds providers 1",
    );

    let mut min_exceeds_committee = feed_config(feed_id.clone(), vec![provider_a.clone()]);
    min_exceeds_committee.min_signers = 2;
    assert_feed_registration_rejected(
        &mut stx,
        &provider_a,
        min_exceeds_committee,
        "min_signers 2 exceeds committee_size 1",
    );

    let mut invalid_error_rate = feed_config(feed_id.clone(), vec![provider_a.clone()]);
    invalid_error_rate.max_error_rate_bps = 10_001;
    assert_feed_registration_rejected(
        &mut stx,
        &provider_a,
        invalid_error_rate,
        "max_error_rate_bps 10001 exceeds 10000",
    );

    let mut replay_exceeds_history = feed_config(feed_id, vec![provider_a]);
    replay_exceeds_history.replay_window_slots = nonzero!(5_u64);
    assert_feed_registration_rejected(
        &mut stx,
        &provider_b,
        replay_exceeds_history,
        "replay_window_slots 5 exceeds retained history depth 4",
    );
}

#[test]
fn oracle_register_rejects_empty_oversized_and_duplicate_version_configs() {
    let (provider_a, _) = iroha_test_samples::gen_account_in("validators");
    let (provider_b, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "invalid_feed_config_adversarial".parse().expect("feed id");
    let world = world_with_providers(&[provider_a.clone(), provider_b.clone()]);
    let state = state_with_oracle(world, oracle_config());

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();

    let mut empty_providers = feed_config(feed_id.clone(), vec![provider_a.clone()]);
    empty_providers.providers.clear();
    assert_feed_registration_rejected(
        &mut stx,
        &provider_a,
        empty_providers,
        "must list at least one provider",
    );

    let mut zero_committee = feed_config(feed_id.clone(), vec![provider_a.clone()]);
    zero_committee.committee_size = 0;
    assert_feed_registration_rejected(
        &mut stx,
        &provider_a,
        zero_committee,
        "non-zero committee size",
    );

    let mut too_many_observers = two_provider_feed(&feed_id, &provider_a, &provider_b);
    too_many_observers.max_observers = 1;
    assert_feed_registration_rejected(
        &mut stx,
        &provider_a,
        too_many_observers,
        "allows 2/1 observers",
    );

    let mut committee_exceeds_observers = feed_config(feed_id.clone(), vec![provider_a.clone()]);
    committee_exceeds_observers.committee_size = 2;
    committee_exceeds_observers.max_observers = 1;
    assert_feed_registration_rejected(
        &mut stx,
        &provider_a,
        committee_exceeds_observers,
        "committee_size 2 exceeds max_observers 1",
    );

    register_feed(
        &mut stx,
        &provider_a,
        feed_config(feed_id.clone(), vec![provider_a.clone()]),
    );
    assert_feed_registration_rejected(
        &mut stx,
        &provider_b,
        feed_config(feed_id, vec![provider_a]),
        "already registered with version 1 (incoming 1)",
    );
}

#[test]
fn oracle_operator_calls_reject_unregistered_feed_and_missing_change() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "missing_operator_feed".parse().expect("feed id");
    let world = world_with_providers(std::slice::from_ref(&provider));
    let state = state_with_oracle(world, oracle_config());

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    assert_aggregation_rejected(
        &mut stx,
        &provider,
        feed_id.clone(),
        1,
        Hash::new(b"missing-feed-aggregate"),
        "is not registered",
    );
    assert_rejects_with(
        execute_boxed(
            OpenOracleDispute {
                feed_id,
                slot: 1,
                request_hash: Hash::new(b"missing-feed-dispute"),
                target: provider.clone(),
                bond: None,
                evidence_hashes: vec![Hash::new(b"missing-feed-evidence")],
                reason: "missing feed".to_string(),
            },
            &provider,
            &mut stx,
        ),
        "is not registered",
    );
    assert_rejects_with(
        vote_oracle_change(
            &mut stx,
            &provider,
            OracleChangeId(Hash::new(b"missing-vote-change")),
            OracleChangeStage::Intake,
            true,
            Vec::new(),
        ),
        "is not registered",
    );
}

#[test]
fn oracle_observations_reject_unknown_provider_tampering_duplicates_and_version_mismatch() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let (outsider, outsider_signer) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "observation_adversarial_guards".parse().expect("feed id");
    let (state, _, _, _) =
        oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone(), outsider.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    register_feed(
        &mut stx,
        &provider_a,
        two_provider_feed(&feed_id, &provider_a, &provider_b),
    );

    assert_observation_rejected(
        &mut stx,
        &outsider,
        observation(
            outsider.clone(),
            &outsider_signer,
            &feed_id,
            1,
            Hash::new(b"unknown-provider"),
            10,
        ),
        "is not part of feed",
    );

    let mut tampered = observation(
        provider_a.clone(),
        &signer_a,
        &feed_id,
        2,
        Hash::new(b"tampered-signature"),
        10,
    );
    tampered.body.outcome = ObservationOutcome::Value(ObservationValue::new(11, 5));
    assert_observation_rejected(
        &mut stx,
        &provider_a,
        tampered,
        "invalid observation signature",
    );

    let mut wrong_version = observation(
        provider_b.clone(),
        &signer_b,
        &feed_id,
        3,
        Hash::new(b"wrong-version"),
        12,
    );
    wrong_version.body.feed_config_version = FeedConfigVersion(2);
    wrong_version.signature = checked_signature_of(signer_b.private_key(), &wrong_version.body);
    assert_observation_rejected(
        &mut stx,
        &provider_b,
        wrong_version,
        "feed config version mismatch",
    );

    let request = Hash::new(b"duplicate-observation");
    let valid = observation(provider_a.clone(), &signer_a, &feed_id, 4, request, 42);
    submit_observation(&mut stx, &provider_a, valid.clone());
    assert_observation_rejected(&mut stx, &provider_a, valid, "duplicate observation");
}

#[test]
fn oracle_invalid_signature_does_not_poison_window_or_count_for_quorum() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let feed_id: FeedId = "invalid_signature_window_guard".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = two_provider_feed(&feed_id, &provider_a, &provider_b);
    config.min_signers = 2;
    register_feed(&mut stx, &provider_a, config.clone());

    let request = Hash::new(b"invalid-signature-window");
    let mut tampered = observation(provider_a.clone(), &signer_a, &feed_id, 6, request, 60);
    tampered.body.outcome = ObservationOutcome::Value(ObservationValue::new(61, 5));
    assert_observation_rejected(
        &mut stx,
        &provider_a,
        tampered,
        "invalid observation signature",
    );

    submit_observation(
        &mut stx,
        &provider_b,
        observation(provider_b.clone(), &signer_b, &feed_id, 6, request, 60),
    );
    assert_aggregation_rejected(
        &mut stx,
        &provider_b,
        feed_id.clone(),
        6,
        request,
        "insufficient oracle quorum",
    );

    SubmitOracleObservation {
        observation: observation(provider_a.clone(), &signer_a, &feed_id, 6, request, 60),
    }
    .execute(&provider_b, &mut stx)
    .expect_err("authority mismatch should still reject");
    submit_observation(
        &mut stx,
        &provider_a,
        observation(provider_a.clone(), &signer_a, &feed_id, 6, request, 60),
    );
    aggregate_feed(
        &mut stx,
        &provider_a,
        feed_id.clone(),
        6,
        request,
        Vec::new(),
    );

    assert_eq!(
        stx.world
            .oracle_history()
            .get(&feed_id)
            .expect("history")
            .len(),
        1
    );
}

#[test]
fn oracle_feed_upgrade_rejects_stale_version_observations_and_old_windows() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let feed_id: FeedId = "feed_upgrade_observation_guards".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    register_feed(
        &mut stx,
        &provider_a,
        two_provider_feed(&feed_id, &provider_a, &provider_b),
    );

    let request = Hash::new(b"upgrade-stale-window");
    submit_observation(
        &mut stx,
        &provider_a,
        observation(provider_a.clone(), &signer_a, &feed_id, 1, request, 10),
    );

    let mut upgraded = two_provider_feed(&feed_id, &provider_a, &provider_b);
    upgraded.feed_config_version = FeedConfigVersion(2);
    register_feed(&mut stx, &provider_a, upgraded);

    assert_observation_rejected(
        &mut stx,
        &provider_b,
        observation(provider_b.clone(), &signer_b, &feed_id, 1, request, 10),
        "feed config version mismatch",
    );
    assert_aggregation_rejected(
        &mut stx,
        &provider_a,
        feed_id,
        1,
        request,
        "insufficient oracle quorum",
    );
}

#[test]
fn oracle_register_rejects_current_version_replay_and_downgrade_after_upgrade() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "feed_version_replay_guard".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(std::slice::from_ref(&provider));

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let feed_v1 = feed_config(feed_id.clone(), vec![provider.clone()]);
    register_feed(&mut stx, &provider, feed_v1.clone());

    let mut feed_v2 = feed_v1.clone();
    feed_v2.feed_config_version = FeedConfigVersion(2);
    register_feed(&mut stx, &provider, feed_v2.clone());

    assert_feed_registration_rejected(
        &mut stx,
        &provider,
        feed_v1,
        "already registered with version 2 (incoming 1)",
    );
    assert_feed_registration_rejected(
        &mut stx,
        &provider,
        feed_v2,
        "already registered with version 2 (incoming 2)",
    );
}

#[test]
fn oracle_observations_reject_inactive_slot_and_connector_mismatch() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let feed_id: FeedId = "observation_metadata_guards".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = two_provider_feed(&feed_id, &provider_a, &provider_b);
    config.cadence_slots = nonzero!(2_u64);
    register_feed(&mut stx, &provider_a, config.clone());

    assert_observation_rejected(
        &mut stx,
        &provider_a,
        observation(
            provider_a.clone(),
            &signer_a,
            &feed_id,
            3,
            Hash::new(b"inactive-slot"),
            10,
        ),
        "slot 3 is not active for cadence 2",
    );

    let mut wrong_connector = observation(
        provider_b.clone(),
        &signer_b,
        &feed_id,
        4,
        Hash::new(b"wrong-connector"),
        11,
    );
    wrong_connector.body.connector_id = "evil-bin".to_string();
    wrong_connector.signature = checked_signature_of(signer_b.private_key(), &wrong_connector.body);
    assert_observation_rejected(&mut stx, &provider_b, wrong_connector, "connector mismatch");
}

#[test]
fn oracle_observations_reject_unregistered_feed_connector_version_and_processed_window() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let feed_id: FeedId = "observation_processed_guards".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    assert_observation_rejected(
        &mut stx,
        &provider_a,
        observation(
            provider_a.clone(),
            &signer_a,
            &feed_id,
            1,
            Hash::new(b"unregistered-feed"),
            10,
        ),
        "is not registered",
    );

    register_feed(
        &mut stx,
        &provider_a,
        two_provider_feed(&feed_id, &provider_a, &provider_b),
    );

    let mut wrong_connector_version = observation(
        provider_a.clone(),
        &signer_a,
        &feed_id,
        1,
        Hash::new(b"wrong-connector-version"),
        11,
    );
    wrong_connector_version.body.connector_version = 2;
    wrong_connector_version.signature =
        checked_signature_of(signer_a.private_key(), &wrong_connector_version.body);
    assert_observation_rejected(
        &mut stx,
        &provider_a,
        wrong_connector_version,
        "connector mismatch",
    );

    let request = Hash::new(b"processed-submit");
    aggregate_round(
        &mut stx,
        &feed_id,
        [(&provider_a, &signer_a), (&provider_b, &signer_b)],
        2,
        request,
        20,
        Vec::new(),
    );
    assert_observation_rejected(
        &mut stx,
        &provider_a,
        observation(provider_a.clone(), &signer_a, &feed_id, 2, request, 21),
        "already processed",
    );
}

#[test]
fn oracle_aggregation_rejects_insufficient_quorum_replay_and_stale_windows() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let feed_id: FeedId = "aggregation_guards".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = two_provider_feed(&feed_id, &provider_a, &provider_b);
    config.min_signers = 2;
    config.replay_window_slots = nonzero!(1_u64);
    register_feed(&mut stx, &provider_a, config.clone());

    let request_1 = Hash::new(b"quorum-request-1");
    submit_observation(
        &mut stx,
        &provider_a,
        observation(provider_a.clone(), &signer_a, &feed_id, 1, request_1, 10),
    );
    assert_aggregation_rejected(
        &mut stx,
        &provider_a,
        feed_id.clone(),
        1,
        request_1,
        "insufficient oracle quorum",
    );

    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);
    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    register_feed(&mut stx, &provider_a, config.clone());

    let request_2 = Hash::new(b"quorum-request-2");
    for (provider, signer, value) in [
        (&provider_a, &signer_a, 20_i128),
        (&provider_b, &signer_b, 20_i128),
    ] {
        submit_observation(
            &mut stx,
            provider,
            observation(provider.clone(), signer, &feed_id, 2, request_2, value),
        );
    }
    aggregate_feed(
        &mut stx,
        &provider_a,
        feed_id.clone(),
        2,
        request_2,
        Vec::new(),
    );
    assert_aggregation_rejected(
        &mut stx,
        &provider_a,
        feed_id.clone(),
        2,
        request_2,
        "already processed",
    );

    let request_3 = Hash::new(b"quorum-request-3");
    aggregate_round(
        &mut stx,
        &feed_id,
        [(&provider_a, &signer_a), (&provider_b, &signer_b)],
        4,
        request_3,
        30,
        Vec::new(),
    );

    let stale_request = Hash::new(b"quorum-request-stale");
    assert_observation_rejected(
        &mut stx,
        &provider_a,
        observation(
            provider_a.clone(),
            &signer_a,
            &feed_id,
            1,
            stale_request,
            12,
        ),
        "stale oracle window",
    );
}

#[test]
fn oracle_aggregation_wrong_request_does_not_consume_matching_window() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let feed_id: FeedId = "aggregation_request_isolation".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = two_provider_feed(&feed_id, &provider_a, &provider_b);
    config.min_signers = 2;
    register_feed(&mut stx, &provider_a, config.clone());

    let request = Hash::new(b"correct-aggregate-request");
    for (provider, signer) in [(&provider_a, &signer_a), (&provider_b, &signer_b)] {
        submit_observation(
            &mut stx,
            provider,
            observation(provider.clone(), signer, &feed_id, 5, request, 55),
        );
    }

    assert_aggregation_rejected(
        &mut stx,
        &provider_a,
        feed_id.clone(),
        5,
        Hash::new(b"wrong-aggregate-request"),
        "insufficient oracle quorum",
    );

    aggregate_feed(
        &mut stx,
        &provider_a,
        feed_id.clone(),
        5,
        request,
        vec![Hash::new(b"request-isolation-evidence")],
    );

    let history = stx
        .world
        .oracle_history()
        .get(&feed_id)
        .cloned()
        .unwrap_or_default();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].event.request_hash, request);
}

#[test]
fn oracle_aggregation_rejects_unauthorized_empty_mismatched_scale_and_stale_manual_windows() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let (outsider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "aggregation_adversarial_guards".parse().expect("feed id");
    let (state, _, _, _) =
        oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone(), outsider.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = two_provider_feed(&feed_id, &provider_a, &provider_b);
    config.min_signers = 2;
    config.replay_window_slots = nonzero!(1_u64);
    register_feed(&mut stx, &provider_a, config.clone());

    assert_aggregation_rejected(
        &mut stx,
        &outsider,
        feed_id.clone(),
        1,
        Hash::new(b"unauthorized-aggregate"),
        "is not part of feed",
    );

    assert_aggregation_rejected(
        &mut stx,
        &provider_a,
        feed_id.clone(),
        1,
        Hash::new(b"empty-aggregate"),
        "insufficient oracle quorum",
    );

    let request = Hash::new(b"mismatched-scale");
    submit_observation(
        &mut stx,
        &provider_a,
        observation(provider_a.clone(), &signer_a, &feed_id, 2, request, 10),
    );
    let mut scaled = observation(provider_b.clone(), &signer_b, &feed_id, 2, request, 10);
    scaled.body.outcome = ObservationOutcome::Value(ObservationValue::new(10, 6));
    scaled.signature = checked_signature_of(signer_b.private_key(), &scaled.body);
    submit_observation(&mut stx, &provider_b, scaled);
    assert_aggregation_rejected(
        &mut stx,
        &provider_a,
        feed_id.clone(),
        2,
        request,
        "mismatched scales",
    );

    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);
    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    register_feed(&mut stx, &provider_a, config.clone());

    let stale_request = Hash::new(b"stale-manual-window");
    for (provider, signer, value) in [
        (&provider_a, &signer_a, 20_i128),
        (&provider_b, &signer_b, 20_i128),
    ] {
        submit_observation(
            &mut stx,
            provider,
            observation(provider.clone(), signer, &feed_id, 1, stale_request, value),
        );
    }
    aggregate_round(
        &mut stx,
        &feed_id,
        [(&provider_a, &signer_a), (&provider_b, &signer_b)],
        3,
        Hash::new(b"fresh-window"),
        30,
        Vec::new(),
    );
    assert_aggregation_rejected(
        &mut stx,
        &provider_a,
        feed_id,
        1,
        stale_request,
        "stale oracle window",
    );
}

#[test]
fn oracle_aggregation_rejects_value_overflow_and_all_outlier_quorum_collapse() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let feed_id: FeedId = "aggregation_value_guards".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = feed_config(feed_id.clone(), vec![provider_a.clone()]);
    config.max_value_len = 4;
    register_feed(&mut stx, &provider_a, config.clone());

    let request = Hash::new(b"value-too-long");
    submit_observation(
        &mut stx,
        &provider_a,
        observation(
            provider_a.clone(),
            &signer_a,
            &feed_id,
            1,
            request,
            i128::MAX,
        ),
    );
    assert_aggregation_rejected(
        &mut stx,
        &provider_a,
        feed_id.clone(),
        1,
        request,
        "observation value too long",
    );

    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);
    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = two_provider_feed(&feed_id, &provider_a, &provider_b);
    config.min_signers = 1;
    config.outlier_policy = OutlierPolicy::Absolute(AbsoluteOutlier { max_delta: 0 });
    register_feed(&mut stx, &provider_a, config);

    let request = Hash::new(b"all-outliers");
    for (provider, signer, value) in [
        (&provider_a, &signer_a, 0_i128),
        (&provider_b, &signer_b, 10_i128),
    ] {
        submit_observation(
            &mut stx,
            provider,
            observation(provider.clone(), signer, &feed_id, 2, request, value),
        );
    }
    assert_aggregation_rejected(
        &mut stx,
        &provider_a,
        feed_id,
        2,
        request,
        "insufficient oracle quorum",
    );
}

#[test]
fn oracle_aggregation_rejects_error_rate_spikes_and_mismatched_error_quorum() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let feed_id: FeedId = "error_outcome_adversarial".parse().expect("feed id");

    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);
    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = two_provider_feed(&feed_id, &provider_a, &provider_b);
    config.min_signers = 1;
    config.max_error_rate_bps = 250;
    register_feed(&mut stx, &provider_a, config.clone());

    let request = Hash::new(b"error-rate-spike");
    submit_observation(
        &mut stx,
        &provider_a,
        error_observation(
            provider_a.clone(),
            &signer_a,
            &feed_id,
            1,
            request,
            ObservationErrorCode::Timeout,
        ),
    );
    submit_observation(
        &mut stx,
        &provider_b,
        observation(provider_b.clone(), &signer_b, &feed_id, 1, request, 100),
    );
    assert_aggregation_rejected(
        &mut stx,
        &provider_a,
        feed_id.clone(),
        1,
        request,
        "oracle error rate exceeded",
    );

    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);
    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = two_provider_feed(&feed_id, &provider_a, &provider_b);
    config.min_signers = 2;
    config.max_error_rate_bps = 10_000;
    register_feed(&mut stx, &provider_a, config.clone());

    let request = Hash::new(b"mismatched-error-quorum");
    for (provider, signer, code) in [
        (
            &provider_a,
            &signer_a,
            ObservationErrorCode::ResourceUnavailable,
        ),
        (&provider_b, &signer_b, ObservationErrorCode::Timeout),
    ] {
        submit_observation(
            &mut stx,
            provider,
            error_observation(provider.clone(), signer, &feed_id, 2, request, code),
        );
    }
    assert_aggregation_rejected(
        &mut stx,
        &provider_a,
        feed_id,
        2,
        request,
        "insufficient oracle quorum",
    );
}

#[test]
fn oracle_dispute_rejects_non_feed_target_wrong_request_and_missing_resolution() {
    let ((challenger, challenger_signer), (target, target_signer)) = oracle_participants();
    let (outsider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "dispute_exact_anchor_guards".parse().expect("feed id");
    let (state, _, _, _) =
        oracle_state_with_accounts(&[challenger.clone(), target.clone(), outsider.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = feed_config(feed_id.clone(), vec![challenger.clone(), target.clone()]);
    config.min_signers = 2;
    register_feed(&mut stx, &challenger, config.clone());

    let request = Hash::new(b"exact-dispute-anchor");
    aggregate_round(
        &mut stx,
        &feed_id,
        [(&challenger, &challenger_signer), (&target, &target_signer)],
        7,
        request,
        42,
        vec![Hash::new(b"exact-dispute-bundle")],
    );

    assert_rejects_with(
        execute_boxed(
            OpenOracleDispute {
                feed_id: feed_id.clone(),
                slot: 7,
                request_hash: request,
                target: outsider,
                bond: None,
                evidence_hashes: vec![Hash::new(b"outsider-target")],
                reason: "not a feed provider".to_string(),
            },
            &challenger,
            &mut stx,
        ),
        "is not part of feed",
    );

    assert_rejects_with(
        execute_boxed(
            OpenOracleDispute {
                feed_id: feed_id.clone(),
                slot: 7,
                request_hash: Hash::new(b"wrong-dispute-request"),
                target: target.clone(),
                bond: None,
                evidence_hashes: vec![Hash::new(b"wrong-request")],
                reason: "wrong request hash".to_string(),
            },
            &challenger,
            &mut stx,
        ),
        "no retained oracle feed event",
    );

    assert_rejects_with(
        execute_boxed(
            ResolveOracleDispute {
                dispute_id: iroha_data_model::oracle::OracleDisputeId(1_000_000),
                outcome: iroha_data_model::oracle::OracleDisputeOutcome::Reduced,
                notes: "missing dispute".to_string(),
            },
            &challenger,
            &mut stx,
        ),
        "does not exist",
    );
}

#[test]
fn oracle_dispute_rejects_old_version_anchor_after_feed_upgrade() {
    let ((challenger, challenger_signer), (target, target_signer)) = oracle_participants();
    let feed_id: FeedId = "dispute_upgrade_anchor_guard".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(&[challenger.clone(), target.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config_v1 = feed_config(feed_id.clone(), vec![challenger.clone(), target.clone()]);
    config_v1.min_signers = 2;
    register_feed(&mut stx, &challenger, config_v1.clone());

    let request = Hash::new(b"old-version-dispute-anchor");
    aggregate_round(
        &mut stx,
        &feed_id,
        [(&challenger, &challenger_signer), (&target, &target_signer)],
        9,
        request,
        42,
        vec![Hash::new(b"old-version-event-evidence")],
    );

    let mut config_v2 = config_v1;
    config_v2.feed_config_version = FeedConfigVersion(2);
    execute_boxed(
        RegisterOracleFeed { feed: config_v2 },
        &challenger,
        &mut stx,
    )
    .expect("upgrade feed");

    assert_rejects_with(
        execute_boxed(
            OpenOracleDispute {
                feed_id,
                slot: 9,
                request_hash: request,
                target,
                bond: None,
                evidence_hashes: vec![Hash::new(b"old-version-dispute-evidence")],
                reason: "old version event after upgrade".to_string(),
            },
            &challenger,
            &mut stx,
        ),
        "no retained oracle feed event",
    );
}

#[test]
fn oracle_dispute_rejects_oversized_bond_without_recording_dispute() {
    let ((challenger, challenger_signer), (target, target_signer)) = oracle_participants();
    let feed_id: FeedId = "dispute_bond_guard_feed".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(&[challenger.clone(), target.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = feed_config(feed_id.clone(), vec![challenger.clone(), target.clone()]);
    config.min_signers = 2;
    register_feed(&mut stx, &challenger, config.clone());

    let request = Hash::new(b"oversized-bond-dispute");
    aggregate_round(
        &mut stx,
        &feed_id,
        [(&challenger, &challenger_signer), (&target, &target_signer)],
        8,
        request,
        42,
        Vec::new(),
    );
    let dispute = dispute_id(&feed_id, 8, request, &challenger, &target);
    assert!(
        execute_boxed(
            OpenOracleDispute {
                feed_id: feed_id.clone(),
                slot: 8,
                request_hash: request,
                target: target.clone(),
                bond: Some(Quantity::from_str("999").expect("quantity")),
                evidence_hashes: vec![Hash::new(b"oversized-bond-evidence")],
                reason: "cannot afford bond".to_string(),
            },
            &challenger,
            &mut stx,
        )
        .is_err(),
        "bond larger than challenger balance must reject"
    );
    assert!(
        stx.world.oracle_disputes().get(&dispute).is_none(),
        "failed dispute opening must not record a dispute"
    );
}

#[test]
fn oracle_dispute_requires_history_anchor_evidence_and_target_relevance() {
    let ((challenger, challenger_signer), (target, target_signer)) = oracle_participants();
    let (uninvolved, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "dispute_anchor_guards".parse().expect("feed id");
    let (state, _, _, _) =
        oracle_state_with_accounts(&[challenger.clone(), target.clone(), uninvolved.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = feed_config(
        feed_id.clone(),
        vec![challenger.clone(), target.clone(), uninvolved.clone()],
    );
    config.min_signers = 2;
    config.committee_size = 3;
    register_feed(&mut stx, &challenger, config.clone());

    let request = Hash::new(b"dispute-anchor");
    assert_rejects_with(
        execute_boxed(
            OpenOracleDispute {
                feed_id: feed_id.clone(),
                slot: 10,
                request_hash: request,
                target: target.clone(),
                bond: None,
                evidence_hashes: Vec::new(),
                reason: "missing evidence".to_string(),
            },
            &challenger,
            &mut stx,
        ),
        "evidence must not be empty",
    );
    assert_rejects_with(
        execute_boxed(
            OpenOracleDispute {
                feed_id: feed_id.clone(),
                slot: 10,
                request_hash: request,
                target: target.clone(),
                bond: None,
                evidence_hashes: vec![Hash::new(b"evidence")],
                reason: "missing history".to_string(),
            },
            &challenger,
            &mut stx,
        ),
        "no retained oracle feed event",
    );

    aggregate_round(
        &mut stx,
        &feed_id,
        [(&challenger, &challenger_signer), (&target, &target_signer)],
        10,
        request,
        42,
        vec![Hash::new(b"bundle")],
    );
    assert_rejects_with(
        execute_boxed(
            OpenOracleDispute {
                feed_id,
                slot: 10,
                request_hash: request,
                target: uninvolved,
                bond: None,
                evidence_hashes: vec![Hash::new(b"evidence")],
                reason: "uninvolved provider".to_string(),
            },
            &challenger,
            &mut stx,
        ),
        "did not contribute",
    );
}

#[test]
fn oracle_dispute_rejects_stale_duplicate_unauthorized_and_repeat_resolution() {
    let ((challenger, challenger_signer), (target, target_signer)) = oracle_participants();
    let (outsider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "dispute_adversarial_guards".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(&[challenger.clone(), target.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut config = feed_config(feed_id.clone(), vec![challenger.clone(), target.clone()]);
    config.min_signers = 2;
    config.dispute_window_slots = nonzero!(1_u64);
    register_feed(&mut stx, &challenger, config.clone());

    let stale_request = Hash::new(b"stale-dispute");
    aggregate_round(
        &mut stx,
        &feed_id,
        [(&challenger, &challenger_signer), (&target, &target_signer)],
        10,
        stale_request,
        42,
        vec![Hash::new(b"stale-bundle")],
    );
    let fresh_request = Hash::new(b"fresh-dispute");
    aggregate_round(
        &mut stx,
        &feed_id,
        [(&challenger, &challenger_signer), (&target, &target_signer)],
        12,
        fresh_request,
        43,
        vec![Hash::new(b"fresh-bundle")],
    );

    assert_rejects_with(
        execute_boxed(
            OpenOracleDispute {
                feed_id: feed_id.clone(),
                slot: 10,
                request_hash: stale_request,
                target: target.clone(),
                bond: None,
                evidence_hashes: vec![Hash::new(b"stale-evidence")],
                reason: "too old".to_string(),
            },
            &challenger,
            &mut stx,
        ),
        "outside dispute window",
    );

    execute_boxed(
        OpenOracleDispute {
            feed_id: feed_id.clone(),
            slot: 12,
            request_hash: fresh_request,
            target: target.clone(),
            bond: None,
            evidence_hashes: vec![Hash::new(b"fresh-evidence")],
            reason: "fresh challenge".to_string(),
        },
        &challenger,
        &mut stx,
    )
    .expect("open fresh dispute");
    assert_rejects_with(
        execute_boxed(
            OpenOracleDispute {
                feed_id: feed_id.clone(),
                slot: 12,
                request_hash: fresh_request,
                target: target.clone(),
                bond: None,
                evidence_hashes: vec![Hash::new(b"duplicate-evidence")],
                reason: "duplicate challenge".to_string(),
            },
            &challenger,
            &mut stx,
        ),
        "already exists",
    );

    let dispute = dispute_id(&feed_id, 12, fresh_request, &challenger, &target);
    assert_rejects_with(
        execute_boxed(
            ResolveOracleDispute {
                dispute_id: dispute,
                outcome: iroha_data_model::oracle::OracleDisputeOutcome::Reduced,
                notes: "outsider attempt".to_string(),
            },
            &outsider,
            &mut stx,
        ),
        "does not have `CanResolveOracleDispute`",
    );

    execute_boxed(
        ResolveOracleDispute {
            dispute_id: dispute,
            outcome: iroha_data_model::oracle::OracleDisputeOutcome::Reduced,
            notes: "resolved".to_string(),
        },
        &challenger,
        &mut stx,
    )
    .expect("resolve dispute");
    assert_rejects_with(
        execute_boxed(
            ResolveOracleDispute {
                dispute_id: dispute,
                outcome: iroha_data_model::oracle::OracleDisputeOutcome::Upheld,
                notes: "second resolution".to_string(),
            },
            &challenger,
            &mut stx,
        ),
        "already resolved",
    );
}

#[test]
fn oracle_change_votes_reject_missing_permission_and_stage_jumps() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "stage_guard_feed".parse().expect("feed id");
    let validator_domain_id: DomainId =
        DomainId::try_new("validators", "universal").expect("domain");
    let domain = Domain::new(validator_domain_id).build(&provider);
    let account = Account::new(provider.clone()).build(&provider);
    let mut world = World::with([domain], [account], []);
    grant_permission(
        &mut world,
        &provider,
        oracle_permission::CanProposeOracleChange,
    );
    let state = state_with_oracle(world, oracle_config());

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let change_id = OracleChangeId(Hash::new(b"stage-missing-permission"));
    propose_oracle_change(
        &mut stx,
        &provider,
        change_id,
        feed_config(feed_id.clone(), vec![provider.clone()]),
        OracleChangeClass::Low,
        Hash::new(b"payload"),
        Vec::new(),
    )
    .expect("propose change");
    assert_rejects_with(
        vote_oracle_change(
            &mut stx,
            &provider,
            change_id,
            OracleChangeStage::Intake,
            true,
            Vec::new(),
        ),
        "does not have `CanVoteOracleChangeStage`",
    );

    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "stage_jump_feed".parse().expect("feed id");
    let world = world_with_providers(std::slice::from_ref(&provider));
    let mut cfg = oracle_config();
    cfg.governance.intake_min_votes = nonzero!(1_usize);
    cfg.governance.rules_min_votes = nonzero!(1_usize);
    let state = state_with_oracle(world, cfg);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let change_id = OracleChangeId(Hash::new(b"stage-jump"));
    propose_oracle_change(
        &mut stx,
        &provider,
        change_id,
        feed_config(feed_id, vec![provider.clone()]),
        OracleChangeClass::Low,
        Hash::new(b"payload"),
        Vec::new(),
    )
    .expect("propose change");
    assert_rejects_with(
        vote_oracle_change(
            &mut stx,
            &provider,
            change_id,
            OracleChangeStage::RulesCommittee,
            true,
            Vec::new(),
        ),
        "cannot vote future oracle change stage",
    );
    vote_oracle_change(
        &mut stx,
        &provider,
        change_id,
        OracleChangeStage::Intake,
        true,
        Vec::new(),
    )
    .expect("advance intake");
    assert_rejects_with(
        vote_oracle_change(
            &mut stx,
            &provider,
            change_id,
            OracleChangeStage::Intake,
            true,
            Vec::new(),
        ),
        "cannot vote past oracle change stage",
    );
}

#[test]
fn oracle_change_duplicate_vote_does_not_satisfy_quorum() {
    let (provider_a, _) = iroha_test_samples::gen_account_in("validators");
    let (provider_b, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "duplicate_vote_quorum_feed".parse().expect("feed id");
    let world = world_with_providers(&[provider_a.clone(), provider_b.clone()]);
    let mut cfg = oracle_config();
    cfg.governance.intake_min_votes = nonzero!(2_usize);
    let state = state_with_oracle(world, cfg);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let change_id = OracleChangeId(Hash::new(b"duplicate-vote-quorum"));
    propose_oracle_change(
        &mut stx,
        &provider_a,
        change_id,
        feed_config(feed_id, vec![provider_a.clone()]),
        OracleChangeClass::Low,
        Hash::new(b"duplicate-vote-payload"),
        Vec::new(),
    )
    .expect("propose change");

    for _ in 0..2 {
        vote_oracle_change(
            &mut stx,
            &provider_a,
            change_id,
            OracleChangeStage::Intake,
            true,
            vec![Hash::new(b"duplicate-vote-evidence")],
        )
        .expect("duplicate vote is accepted but must not count twice");
    }

    let proposal = stx
        .world
        .oracle_changes()
        .get(&change_id)
        .cloned()
        .expect("change exists");
    let intake = proposal
        .stages
        .iter()
        .find(|stage| stage.stage == OracleChangeStage::Intake)
        .expect("intake stage exists");
    assert_eq!(intake.approvals.len(), 1);
    assert!(matches!(proposal.status, OracleChangeStatus::Pending));
    assert_eq!(
        proposal.current_stage().map(|stage| stage.stage),
        Some(OracleChangeStage::Intake)
    );

    vote_oracle_change(
        &mut stx,
        &provider_b,
        change_id,
        OracleChangeStage::Intake,
        true,
        vec![Hash::new(b"second-voter-evidence")],
    )
    .expect("second distinct voter satisfies quorum");
    let proposal = stx
        .world
        .oracle_changes()
        .get(&change_id)
        .cloned()
        .expect("change exists");
    assert_eq!(
        proposal.current_stage().map(|stage| stage.stage),
        Some(OracleChangeStage::RulesCommittee)
    );
}

#[test]
fn oracle_change_stage_permission_is_specific_even_when_role_grants_intake() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "stage_specific_role_feed".parse().expect("feed id");
    let role_id: RoleId = "intake_voter".parse().expect("role id");
    let mut world = world_with_provider_role_permission(
        &provider,
        role_id,
        oracle_permission::CanVoteOracleChangeStage {
            stage: OracleChangeStage::Intake,
        },
    );
    grant_permission(
        &mut world,
        &provider,
        oracle_permission::CanProposeOracleChange,
    );
    let mut cfg = oracle_config();
    cfg.governance.intake_min_votes = nonzero!(1_usize);
    cfg.governance.rules_min_votes = nonzero!(1_usize);
    let state = state_with_oracle(world, cfg);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let change_id = OracleChangeId(Hash::new(b"stage-specific-role"));
    propose_oracle_change(
        &mut stx,
        &provider,
        change_id,
        feed_config(feed_id, vec![provider.clone()]),
        OracleChangeClass::Low,
        Hash::new(b"stage-specific-role-payload"),
        Vec::new(),
    )
    .expect("propose change");
    vote_oracle_change(
        &mut stx,
        &provider,
        change_id,
        OracleChangeStage::Intake,
        true,
        Vec::new(),
    )
    .expect("role-granted intake vote succeeds");

    assert_rejects_with(
        vote_oracle_change(
            &mut stx,
            &provider,
            change_id,
            OracleChangeStage::RulesCommittee,
            true,
            Vec::new(),
        ),
        "does not have `CanVoteOracleChangeStage`",
    );
}

#[test]
fn oracle_change_proposal_rejects_invalid_feeds_and_terminal_enacted_operations() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "change_invalid_feed_guard".parse().expect("feed id");
    let world = world_with_providers(std::slice::from_ref(&provider));
    let state = state_with_oracle(world, single_voter_oracle_config());

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let mut duplicate_provider =
        feed_config(feed_id.clone(), vec![provider.clone(), provider.clone()]);
    duplicate_provider.committee_size = 2;
    assert_rejects_with(
        propose_oracle_change(
            &mut stx,
            &provider,
            OracleChangeId(Hash::new(b"invalid-duplicate-provider-change")),
            duplicate_provider,
            OracleChangeClass::Low,
            Hash::new(b"invalid-duplicate-provider-payload"),
            Vec::new(),
        ),
        "duplicate oracle provider",
    );

    let mut invalid_quorum = feed_config(feed_id.clone(), vec![provider.clone()]);
    invalid_quorum.min_signers = 2;
    assert_rejects_with(
        propose_oracle_change(
            &mut stx,
            &provider,
            OracleChangeId(Hash::new(b"invalid-quorum-change")),
            invalid_quorum,
            OracleChangeClass::Low,
            Hash::new(b"invalid-quorum-payload"),
            Vec::new(),
        ),
        "min_signers 2 exceeds committee_size 1",
    );

    let change_id = OracleChangeId(Hash::new(b"enacted-terminal-change"));
    propose_oracle_change(
        &mut stx,
        &provider,
        change_id,
        feed_config(feed_id, vec![provider.clone()]),
        OracleChangeClass::Low,
        Hash::new(b"enacted-terminal-payload"),
        Vec::new(),
    )
    .expect("propose valid change");
    for stage in [
        OracleChangeStage::Intake,
        OracleChangeStage::RulesCommittee,
        OracleChangeStage::CopReview,
        OracleChangeStage::TechnicalAudit,
        OracleChangeStage::PolicyJury,
        OracleChangeStage::Enactment,
    ] {
        vote_oracle_change(&mut stx, &provider, change_id, stage, true, Vec::new())
            .expect("advance valid change");
    }

    assert_rejects_with(
        vote_oracle_change(
            &mut stx,
            &provider,
            change_id,
            OracleChangeStage::Enactment,
            true,
            Vec::new(),
        ),
        "already finalized",
    );
    assert_rejects_with(
        rollback_oracle_change(
            &mut stx,
            &provider,
            change_id,
            None,
            "too late after enactment",
        ),
        "already finalized",
    );
}

#[test]
fn oracle_change_rejects_vote_and_rollback_after_terminal_rejection() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "change_terminal_guard_feed".parse().expect("feed id");
    let world = world_with_providers(std::slice::from_ref(&provider));
    let state = state_with_oracle(world, oracle_config());

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let change_id = OracleChangeId(Hash::new(b"terminal-change"));
    propose_oracle_change(
        &mut stx,
        &provider,
        change_id,
        feed_config(feed_id, vec![provider.clone()]),
        OracleChangeClass::Low,
        Hash::new(b"terminal-payload"),
        Vec::new(),
    )
    .expect("propose change");
    vote_oracle_change(
        &mut stx,
        &provider,
        change_id,
        OracleChangeStage::Intake,
        false,
        vec![Hash::new(b"reject-evidence")],
    )
    .expect("reject intake");

    assert_rejects_with(
        vote_oracle_change(
            &mut stx,
            &provider,
            change_id,
            OracleChangeStage::Intake,
            true,
            Vec::new(),
        ),
        "already finalized",
    );
    assert_rejects_with(
        rollback_oracle_change(&mut stx, &provider, change_id, None, "too late"),
        "already finalized",
    );
}

#[test]
fn oracle_change_rejects_duplicate_id_and_late_enactment_conflict() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "change_late_conflict_feed".parse().expect("feed id");
    let world = world_with_providers(std::slice::from_ref(&provider));
    let state = state_with_oracle(world, single_voter_oracle_config());

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let change_id = OracleChangeId(Hash::new(b"change-duplicate-conflict"));
    let feed = feed_config(feed_id.clone(), vec![provider.clone()]);
    propose_oracle_change(
        &mut stx,
        &provider,
        change_id,
        feed.clone(),
        OracleChangeClass::Low,
        Hash::new(b"change-conflict-payload"),
        vec![Hash::new(b"change-conflict-evidence")],
    )
    .expect("propose change");
    assert_rejects_with(
        propose_oracle_change(
            &mut stx,
            &provider,
            change_id,
            feed.clone(),
            OracleChangeClass::Low,
            Hash::new(b"duplicate-payload"),
            Vec::new(),
        ),
        "already exists",
    );

    register_feed(&mut stx, &provider, feed);

    for stage in [
        OracleChangeStage::Intake,
        OracleChangeStage::RulesCommittee,
        OracleChangeStage::CopReview,
        OracleChangeStage::TechnicalAudit,
        OracleChangeStage::PolicyJury,
    ] {
        vote_oracle_change(&mut stx, &provider, change_id, stage, true, Vec::new())
            .expect("advance change stage");
    }

    assert_rejects_with(
        vote_oracle_change(
            &mut stx,
            &provider,
            change_id,
            OracleChangeStage::Enactment,
            true,
            Vec::new(),
        ),
        "already registered with version 1 (incoming 1)",
    );
}

#[test]
fn oracle_change_rejects_unauthorized_proposal_unknown_change_and_rollback_stage_jumps() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "change_rollback_guard_feed".parse().expect("feed id");
    let validator_domain_id: DomainId =
        DomainId::try_new("validators", "universal").expect("domain");
    let domain = Domain::new(validator_domain_id).build(&provider);
    let account = Account::new(provider.clone()).build(&provider);
    let state = state_with_oracle(World::with([domain], [account], []), oracle_config());

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    assert_rejects_with(
        propose_oracle_change(
            &mut stx,
            &provider,
            OracleChangeId(Hash::new(b"unauthorized-proposal")),
            feed_config(feed_id.clone(), vec![provider.clone()]),
            OracleChangeClass::Low,
            Hash::new(b"unauthorized-payload"),
            Vec::new(),
        ),
        "does not have `CanProposeOracleChange`",
    );

    let world = world_with_providers(std::slice::from_ref(&provider));
    let mut cfg = oracle_config();
    cfg.governance.intake_min_votes = nonzero!(1_usize);
    let state = state_with_oracle(world, cfg);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let change_id = OracleChangeId(Hash::new(b"rollback-stage-jump"));
    propose_oracle_change(
        &mut stx,
        &provider,
        change_id,
        feed_config(feed_id, vec![provider.clone()]),
        OracleChangeClass::Low,
        Hash::new(b"rollback-payload"),
        Vec::new(),
    )
    .expect("propose change");

    assert_rejects_with(
        rollback_oracle_change(
            &mut stx,
            &provider,
            change_id,
            Some(OracleChangeStage::RulesCommittee),
            "skip forward",
        ),
        "cannot roll back future oracle change stage",
    );

    vote_oracle_change(
        &mut stx,
        &provider,
        change_id,
        OracleChangeStage::Intake,
        true,
        Vec::new(),
    )
    .expect("advance intake");

    assert_rejects_with(
        rollback_oracle_change(
            &mut stx,
            &provider,
            change_id,
            Some(OracleChangeStage::Intake),
            "skip backward",
        ),
        "cannot roll back past oracle change stage",
    );

    assert_rejects_with(
        rollback_oracle_change(
            &mut stx,
            &provider,
            OracleChangeId(Hash::new(b"missing-change")),
            None,
            "missing",
        ),
        "is not registered",
    );
}

#[test]
fn oracle_queries_return_feeds_history_stats_disputes_changes_and_bindings() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let feed_id: FeedId = "query_surface_feed".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let config = two_provider_feed(&feed_id, &provider_a, &provider_b);
    register_feed(&mut stx, &provider_a, config.clone());
    let request = Hash::new(b"query-request");
    aggregate_round(
        &mut stx,
        &feed_id,
        [(&provider_a, &signer_a), (&provider_b, &signer_b)],
        10,
        request,
        50,
        vec![Hash::new(b"query-bundle")],
    );
    execute_boxed(
        OpenOracleDispute {
            feed_id: feed_id.clone(),
            slot: 10,
            request_hash: request,
            target: provider_b.clone(),
            bond: None,
            evidence_hashes: vec![Hash::new(b"query-dispute")],
            reason: "query dispute".to_string(),
        },
        &provider_a,
        &mut stx,
    )
    .expect("open dispute");
    let dispute_id = dispute_id(&feed_id, 10, request, &provider_a, &provider_b);
    let change_id = OracleChangeId(Hash::new(b"query-change"));
    let change_feed_id: FeedId = "query_change_feed".parse().expect("feed id");
    propose_oracle_change(
        &mut stx,
        &provider_a,
        change_id,
        feed_config(
            change_feed_id.clone(),
            vec![provider_a.clone(), provider_b.clone()],
        ),
        OracleChangeClass::Low,
        Hash::new(b"query-change-payload"),
        Vec::new(),
    )
    .expect("propose change");

    let twitter_kit = iroha_data_model::oracle::kits::twitter_follow_binding();
    let mut twitter_feed = twitter_kit.feed_config;
    twitter_feed.providers = vec![provider_a.clone()];
    twitter_feed.min_signers = 1;
    twitter_feed.committee_size = 1;
    twitter_feed.feed_id = TWITTER_FOLLOW_FEED_ID.parse().expect("feed id");
    let uaid = UniversalAccountId::from_hash(Hash::new(b"query-uaid"));
    let binding_hash = KeyedHash::new(
        defaults::oracle::twitter_binding_pepper_id(),
        defaults::oracle::twitter_binding_pepper_id(),
        b"query-user",
    );
    let attestation = twitter_binding_attestation(&twitter_feed, &uaid, binding_hash.clone(), 500);
    record_twitter_binding_round(
        &mut stx,
        &provider_a,
        &signer_a,
        &twitter_feed,
        &attestation,
    );

    stx.apply();
    sb.commit().expect("commit query state");

    let view = state.view();
    assert_eq!(
        FindOracleFeedById::new(feed_id.clone())
            .execute(&view)
            .expect("find feed")
            .feed_id,
        feed_id
    );
    assert!(
        FindOracleFeeds
            .execute(CompoundPredicate::PASS, &view)
            .expect("find feeds")
            .any(|feed| feed.feed_id == feed_id)
    );
    assert_eq!(
        FindOracleHistoryByFeedId::new(feed_id.clone())
            .execute(CompoundPredicate::PASS, &view)
            .expect("find history")
            .count(),
        1
    );
    let stats_key = OracleProviderKey::new(feed_id.clone(), provider_a.clone());
    assert!(
        FindOracleProviderStatsByKey::new(stats_key.clone())
            .execute(&view)
            .expect("find provider stats")
            .inliers
            > 0
    );
    assert!(
        FindOracleProviderStatsByFeedId::new(feed_id.clone())
            .execute(CompoundPredicate::PASS, &view)
            .expect("find provider stats by feed")
            .any(|record| record.key == stats_key)
    );
    assert_eq!(
        FindOracleDisputeById::new(dispute_id)
            .execute(&view)
            .expect("find dispute")
            .id,
        dispute_id
    );
    assert!(
        FindOracleDisputes
            .execute(CompoundPredicate::PASS, &view)
            .expect("find disputes")
            .any(|dispute| dispute.id == dispute_id)
    );
    assert!(
        FindOracleDisputesByFeedId::new(feed_id)
            .execute(CompoundPredicate::PASS, &view)
            .expect("find disputes by feed")
            .any(|dispute| dispute.id == dispute_id)
    );
    assert_eq!(
        FindOracleChangeById::new(change_id)
            .execute(&view)
            .expect("find change")
            .feed
            .feed_id,
        change_feed_id
    );
    assert!(
        FindOracleChanges
            .execute(CompoundPredicate::PASS, &view)
            .expect("find changes")
            .any(|change| change.id == change_id)
    );
    assert_eq!(
        FindTwitterBindingByHash::new(binding_hash.clone())
            .execute(&view)
            .expect("find twitter binding")
            .attestation
            .uaid,
        uaid
    );
    assert!(
        FindTwitterBindingsByUaid::new(uaid)
            .execute(CompoundPredicate::PASS, &view)
            .expect("find twitter bindings by uaid")
            .any(|binding| binding.attestation.binding_hash == binding_hash)
    );
}

#[test]
fn oracle_iter_queries_do_not_leak_unrelated_feed_records() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let feed_a: FeedId = "query_isolation_a".parse().expect("feed id");
    let feed_b: FeedId = "query_isolation_b".parse().expect("feed id");
    let missing_feed: FeedId = "query_isolation_missing".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone()]);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    for feed_id in [&feed_a, &feed_b] {
        let mut config = two_provider_feed(&feed_id, &provider_a, &provider_b);
        config.min_signers = 2;
        register_feed(&mut stx, &provider_a, config);
    }

    let request_a = Hash::new(b"query-isolation-a");
    let request_b = Hash::new(b"query-isolation-b");
    aggregate_round(
        &mut stx,
        &feed_a,
        [(&provider_a, &signer_a), (&provider_b, &signer_b)],
        1,
        request_a,
        10,
        Vec::new(),
    );
    aggregate_round(
        &mut stx,
        &feed_b,
        [(&provider_a, &signer_a), (&provider_b, &signer_b)],
        1,
        request_b,
        20,
        Vec::new(),
    );
    execute_boxed(
        OpenOracleDispute {
            feed_id: feed_a.clone(),
            slot: 1,
            request_hash: request_a,
            target: provider_b.clone(),
            bond: None,
            evidence_hashes: vec![Hash::new(b"query-isolation-dispute")],
            reason: "feed a only".to_string(),
        },
        &provider_a,
        &mut stx,
    )
    .expect("open feed-a dispute");

    stx.apply();
    sb.commit().expect("commit query isolation state");

    let view = state.view();
    let feed_b_history = FindOracleHistoryByFeedId::new(feed_b.clone())
        .execute(CompoundPredicate::PASS, &view)
        .expect("find feed-b history")
        .collect::<Vec<_>>();
    assert_eq!(feed_b_history.len(), 1);
    assert_eq!(feed_b_history[0].event.feed_id, feed_b);
    assert_eq!(feed_b_history[0].event.request_hash, request_b);

    assert_eq!(
        FindOracleDisputesByFeedId::new(feed_b)
            .execute(CompoundPredicate::PASS, &view)
            .expect("find feed-b disputes")
            .count(),
        0
    );
    assert_eq!(
        FindOracleProviderStatsByFeedId::new(missing_feed)
            .execute(CompoundPredicate::PASS, &view)
            .expect("find missing feed stats")
            .count(),
        0
    );
}

#[test]
fn oracle_singular_queries_reject_missing_records() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "missing_query_feed".parse().expect("feed id");
    let (state, _, _, _) = oracle_state_with_accounts(std::slice::from_ref(&provider));
    let view = state.view();

    assert!(
        FindOracleFeedById::new(feed_id.clone())
            .execute(&view)
            .is_err()
    );
    assert!(
        FindOracleDisputeById::new(iroha_data_model::oracle::OracleDisputeId(999))
            .execute(&view)
            .is_err()
    );
    assert!(
        FindOracleChangeById::new(OracleChangeId(Hash::new(b"missing-change-query")))
            .execute(&view)
            .is_err()
    );
    assert!(
        FindOracleProviderStatsByKey::new(OracleProviderKey::new(feed_id, provider))
            .execute(&view)
            .is_err()
    );
    assert!(
        FindTwitterBindingByHash::new(KeyedHash::new(
            defaults::oracle::twitter_binding_pepper_id(),
            b"missing-pepper",
            b"missing-user",
        ))
        .execute(&view)
        .is_err()
    );
}

fn dispute_id(
    feed_id: &FeedId,
    slot: FeedSlot,
    request_hash: Hash,
    challenger: &AccountId,
    target: &AccountId,
) -> iroha_data_model::oracle::OracleDisputeId {
    let mut hasher = blake3::Hasher::new();
    hasher.update(feed_id.as_str().as_bytes());
    hasher.update(&slot.to_le_bytes());
    hasher.update(request_hash.as_ref());
    hasher.update(challenger.to_string().as_bytes());
    hasher.update(target.to_string().as_bytes());
    let mut buf = [0_u8; 8];
    buf.copy_from_slice(&hasher.finalize().as_bytes()[..8]);
    iroha_data_model::oracle::OracleDisputeId(u64::from_le_bytes(buf))
}

fn asset_value(view: &impl WorldReadOnly, asset_id: &AssetId) -> Quantity {
    view.asset(asset_id)
        .unwrap_or_else(|_| panic!("missing asset {asset_id}"))
        .as_ref()
        .clone()
}

#[test]
fn oracle_applies_rewards_and_penalties() {
    let ((provider_a, signer_a), (provider_b, signer_b)) = oracle_participants();
    let (provider_c, signer_c) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "price_xor_usd".parse().expect("feed id");

    let (state, asset_def_id, reward_pool, slash_receiver) =
        oracle_state_with_accounts(&[provider_a.clone(), provider_b.clone(), provider_c.clone()]);

    let mut config = feed_config(
        feed_id.clone(),
        vec![provider_a.clone(), provider_b.clone(), provider_c.clone()],
    );
    config.outlier_policy = OutlierPolicy::Absolute(AbsoluteOutlier { max_delta: 5 });

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    register_feed(&mut stx, &provider_a, config.clone());

    let req = Hash::new(b"reward-penalty");
    for (provider, signer, value) in [
        (&provider_a, &signer_a, 10),
        (&provider_b, &signer_b, 12),
        (&provider_c, &signer_c, 100),
    ] {
        submit_observation(
            &mut stx,
            provider,
            observation(provider.clone(), signer, &feed_id, 42, req, value),
        );
    }
    aggregate_feed(&mut stx, &provider_a, feed_id.clone(), 42, req, Vec::new());
    stx.apply();
    sb.commit().expect("commit block");

    let view = state.view();
    let a_id = AssetId::new(asset_def_id.clone(), provider_a.clone());
    let b_id = AssetId::new(asset_def_id.clone(), provider_b.clone());
    let c_id = AssetId::new(asset_def_id.clone(), provider_c.clone());
    let pool_id = AssetId::new(asset_def_id.clone(), reward_pool.clone());
    let slash_id = AssetId::new(asset_def_id, slash_receiver.clone());

    assert_eq!(
        asset_value(view.world(), &a_id),
        Quantity::from_str("6").expect("quantity")
    );
    assert_eq!(
        asset_value(view.world(), &b_id),
        Quantity::from_str("6").expect("quantity")
    );
    assert_eq!(
        asset_value(view.world(), &c_id),
        Quantity::from_str("4").expect("quantity")
    );
    assert_eq!(
        asset_value(view.world(), &pool_id),
        Quantity::from_str("8").expect("quantity")
    );
    assert_eq!(
        asset_value(view.world(), &slash_id),
        Quantity::from_str("6").expect("quantity")
    );

    let stats_a = view
        .world()
        .oracle_provider_stats()
        .get(&OracleProviderKey::new(feed_id.clone(), provider_a.clone()))
        .copied()
        .expect("provider a stats");
    let stats_b = view
        .world()
        .oracle_provider_stats()
        .get(&OracleProviderKey::new(feed_id.clone(), provider_b.clone()))
        .copied()
        .expect("provider b stats");
    let stats_c = view
        .world()
        .oracle_provider_stats()
        .get(&OracleProviderKey::new(feed_id.clone(), provider_c.clone()))
        .copied()
        .expect("provider c stats");
    assert_eq!(10_000, stats_a.reputation_score_bps());
    assert_eq!(10_000, stats_b.reputation_score_bps());
    assert_eq!(0, stats_c.reputation_score_bps());
    assert_eq!(10_000, stats_c.adjusted_reputation_score_bps(10_000));
    assert_eq!(0, stats_a.adjusted_reputation_score_bps(-10_000));
}

#[test]
fn oracle_dispute_bond_and_resolution_flow() {
    let ((challenger, challenger_signer), (target, target_signer)) = oracle_participants();
    let feed_id: FeedId = "price_xor_usd".parse().expect("feed id");

    let (state, asset_def_id, _reward_pool, slash_receiver) =
        oracle_state_with_accounts(&[challenger.clone(), target.clone()]);

    let config = feed_config(feed_id.clone(), vec![challenger.clone(), target.clone()]);
    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();

    register_feed(&mut stx, &challenger, config.clone());

    let slot = 10;
    let request = Hash::new(b"dispute-request");
    aggregate_round(
        &mut stx,
        &feed_id,
        [(&challenger, &challenger_signer), (&target, &target_signer)],
        slot,
        request,
        42_000,
        vec![Hash::new(b"dispute-bundle")],
    );
    OpenOracleDispute {
        feed_id: feed_id.clone(),
        slot,
        request_hash: request,
        target: target.clone(),
        bond: None,
        evidence_hashes: vec![Hash::new(b"dispute-evidence")],
        reason: "outlier".to_string(),
    }
    .execute(&challenger, &mut stx)
    .expect("open dispute");

    let dispute = dispute_id(&feed_id, slot, request, &challenger, &target);
    ResolveOracleDispute {
        dispute_id: dispute,
        outcome: iroha_data_model::oracle::OracleDisputeOutcome::Upheld,
        notes: String::new(),
    }
    .execute(&challenger, &mut stx)
    .expect("resolve dispute");

    stx.apply();
    sb.commit().expect("commit block");

    let view = state.view();
    let challenger_id = AssetId::new(asset_def_id.clone(), challenger.clone());
    let target_id = AssetId::new(asset_def_id.clone(), target.clone());
    let slash_id = AssetId::new(asset_def_id, slash_receiver.clone());

    assert_eq!(
        asset_value(view.world(), &challenger_id),
        Quantity::from_str("7").expect("quantity")
    );
    assert_eq!(
        asset_value(view.world(), &target_id),
        Quantity::from_str("5").expect("quantity")
    );
    assert_eq!(
        asset_value(view.world(), &slash_id),
        Quantity::from_str("5").expect("quantity")
    );

    let dispute_record = view
        .world()
        .oracle_disputes()
        .get(&dispute)
        .expect("dispute recorded");
    assert!(matches!(
        dispute_record.status,
        iroha_data_model::oracle::OracleDisputeStatus::Resolved(
            iroha_data_model::oracle::OracleDisputeOutcome::Upheld
        )
    ));
}

#[test]
fn oracle_change_pipeline_applies_feed() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "change_price_feed".parse().expect("feed id");
    let world = world_with_providers(std::slice::from_ref(&provider));
    let state = state_with_oracle(world, single_voter_oracle_config());

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let feed = feed_config(feed_id.clone(), vec![provider.clone()]);
    let change_id = OracleChangeId(Hash::new(b"change-ok"));

    ProposeOracleChange {
        change_id,
        feed: feed.clone(),
        class: OracleChangeClass::High,
        payload_hash: Hash::new(b"payload-1"),
        evidence_hashes: vec![Hash::new(b"evidence-intake")],
    }
    .execute(&provider, &mut stx)
    .expect("propose change");

    for stage in [
        OracleChangeStage::Intake,
        OracleChangeStage::RulesCommittee,
        OracleChangeStage::CopReview,
        OracleChangeStage::TechnicalAudit,
        OracleChangeStage::PolicyJury,
        OracleChangeStage::Enactment,
    ] {
        VoteOracleChangeStage {
            change_id,
            stage,
            approve: true,
            evidence_hashes: Vec::new(),
        }
        .execute(&provider, &mut stx)
        .expect("stage vote");
    }

    stx.apply();
    sb.commit().expect("commit block");

    let view = state.view();
    let stored = view
        .world()
        .oracle_feeds()
        .get(&feed_id)
        .cloned()
        .expect("feed enacted");
    assert_eq!(stored.feed_config_version, feed.feed_config_version);

    let change = view
        .world()
        .oracle_changes()
        .get(&change_id)
        .cloned()
        .expect("change persisted");
    assert!(matches!(change.status, OracleChangeStatus::Enacted(_)));
    let enact = change
        .stages
        .iter()
        .find(|stage| stage.stage == OracleChangeStage::Enactment)
        .expect("enact stage present");
    assert!(enact.completed_at.is_some());
}

#[test]
fn oracle_change_deadline_rolls_back() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = "change_deadline_feed".parse().expect("feed id");
    let world = world_with_providers(std::slice::from_ref(&provider));
    let mut cfg = oracle_config();
    cfg.governance.intake_sla_blocks = 1;
    cfg.governance.rules_sla_blocks = 1;
    cfg.governance.cop_sla_blocks = 1;
    cfg.governance.technical_sla_blocks = 1;
    cfg.governance.policy_jury_sla_blocks = 1;
    cfg.governance.enact_sla_blocks = 1;
    let state = state_with_oracle(world, cfg);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    let change_id = OracleChangeId(Hash::new(b"change-deadline"));
    ProposeOracleChange {
        change_id,
        feed: feed_config(feed_id, vec![provider.clone()]),
        class: OracleChangeClass::Low,
        payload_hash: Hash::new(b"payload-2"),
        evidence_hashes: Vec::new(),
    }
    .execute(&provider, &mut stx)
    .expect("propose change");
    stx.apply();
    sb.commit().expect("commit proposal block");

    let sb2 = state.block(header(3));
    sb2.commit().expect("commit sweep block");

    let view = state.view();
    let change = view
        .world()
        .oracle_changes()
        .get(&change_id)
        .cloned()
        .expect("change persisted");
    assert!(matches!(
        &change.status,
        OracleChangeStatus::Failed(failure)
            if matches!(failure.reason, iroha_data_model::oracle::OracleChangeStageFailure::DeadlineMissed)
    ));
}

fn twitter_binding_attestation(
    feed_config: &FeedConfig,
    uaid: &UniversalAccountId,
    binding_hash: KeyedHash,
    observed_at_ms: u64,
) -> TwitterBindingAttestation {
    let cadence = feed_config.cadence_slots.get();
    let base_slot: FeedSlot = 42;
    let slot = if base_slot.is_multiple_of(cadence) {
        base_slot
    } else {
        base_slot + (cadence - (base_slot % cadence))
    };
    TwitterBindingAttestation {
        binding_hash,
        uaid: *uaid,
        status: TwitterBindingStatus::Following,
        tweet_id: Some("tweet-1".to_string()),
        challenge_hash: None,
        expires_at_ms: observed_at_ms + 600_000,
        observed_at_ms,
        request_hash: Hash::new(b"req-twitter"),
        slot,
        feed_config_version: feed_config.feed_config_version,
    }
}

fn twitter_binding_observation(
    provider: &AccountId,
    signer: &KeyPair,
    feed: &FeedConfig,
    attestation: &TwitterBindingAttestation,
) -> Observation {
    let body = ObservationBody {
        feed_id: feed.feed_id.clone(),
        feed_config_version: feed.feed_config_version,
        slot: attestation.slot,
        provider_id: provider.clone(),
        connector_id: feed.connector_id.clone(),
        connector_version: feed.connector_version,
        request_hash: attestation.request_hash,
        outcome: ObservationOutcome::Value(attestation.observation_value()),
        timestamp_ms: Some(attestation.observed_at_ms),
    };
    let signature = checked_signature_of(signer.private_key(), &body);
    Observation { body, signature }
}

fn twitter_feed_config(provider: &AccountId) -> FeedConfig {
    let mut feed = iroha_data_model::oracle::kits::twitter_follow_binding().feed_config;
    feed.providers = vec![provider.clone()];
    feed.min_signers = 1;
    feed.committee_size = 1;
    feed.feed_id = TWITTER_FOLLOW_FEED_ID.parse().expect("feed id");
    feed
}

fn twitter_binding_hash(user: &[u8]) -> KeyedHash {
    KeyedHash::new(
        defaults::oracle::twitter_binding_pepper_id(),
        defaults::oracle::twitter_binding_pepper_id(),
        user,
    )
}

fn aggregate_twitter_binding(
    tx: &mut StateTransaction<'_, '_>,
    provider: &AccountId,
    signer: &KeyPair,
    feed: &FeedConfig,
    attestation: &TwitterBindingAttestation,
) {
    submit_observation(
        tx,
        provider,
        twitter_binding_observation(provider, signer, feed, attestation),
    );
    aggregate_feed(
        tx,
        provider,
        feed.feed_id.clone(),
        attestation.slot,
        attestation.request_hash,
        Vec::new(),
    );
}

#[test]
fn record_twitter_binding_updates_registry_and_index() {
    let (provider, signer) = iroha_test_samples::gen_account_in("validators");
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid-123"));

    let (state, _, _, _) = oracle_state_with_accounts(std::slice::from_ref(&provider));

    let feed_config = twitter_feed_config(&provider);
    let binding_hash = twitter_binding_hash(b"user-123");
    let attestation = twitter_binding_attestation(&feed_config, &uaid, binding_hash.clone(), 1_000);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    record_twitter_binding_round(&mut stx, &provider, &signer, &feed_config, &attestation);
    stx.apply();
    sb.commit().expect("commit block");

    let view = state.view();
    let stored = view
        .world()
        .twitter_bindings()
        .get(&binding_hash.digest)
        .cloned()
        .expect("stored binding");
    assert_eq!(stored.attestation.uaid, uaid);
    assert_eq!(stored.attestation.status, TwitterBindingStatus::Following);
    let by_uaid = view
        .world()
        .twitter_bindings_by_uaid()
        .get(&uaid)
        .cloned()
        .expect("uaid index");
    assert!(by_uaid.contains(&binding_hash.digest));
}

#[test]
fn record_twitter_binding_rejects_wrong_feed_pepper_missing_history_and_missing_revoke() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = TWITTER_FOLLOW_FEED_ID.parse().expect("feed id");
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid-negative"));

    let (state, _, _, _) = oracle_state_with_accounts(std::slice::from_ref(&provider));

    let feed_config = twitter_feed_config(&provider);
    let binding_hash = twitter_binding_hash(b"user-negative");
    let attestation = twitter_binding_attestation(&feed_config, &uaid, binding_hash.clone(), 5_000);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    register_feed(&mut stx, &provider, feed_config.clone());

    assert_rejects_with(
        execute_boxed(
            RecordTwitterBinding {
                attestation: attestation.clone(),
                feed_id: "wrong_twitter_feed".parse().expect("feed id"),
            },
            &provider,
            &mut stx,
        ),
        "does not match configured feed",
    );

    let mut wrong_pepper = attestation.clone();
    wrong_pepper.binding_hash = KeyedHash::new("wrong-pepper", b"wrong", b"user-negative");
    assert_rejects_with(
        execute_boxed(
            RecordTwitterBinding {
                attestation: wrong_pepper,
                feed_id: feed_id.clone(),
            },
            &provider,
            &mut stx,
        ),
        "does not match expected",
    );

    assert_rejects_with(
        execute_boxed(
            RecordTwitterBinding {
                attestation,
                feed_id,
            },
            &provider,
            &mut stx,
        ),
        "no oracle feed event found",
    );

    assert_rejects_with(
        execute_boxed(
            RevokeTwitterBinding {
                binding_hash,
                reason: "missing binding".to_string(),
            },
            &provider,
            &mut stx,
        ),
        "twitter binding not found",
    );
}

#[test]
fn record_twitter_binding_rejects_missing_registered_feed_before_binding_lookup() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = TWITTER_FOLLOW_FEED_ID.parse().expect("feed id");
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid-missing-twitter-feed"));
    let (state, _, _, _) = oracle_state_with_accounts(std::slice::from_ref(&provider));

    let feed_config = twitter_feed_config(&provider);
    let binding_hash = twitter_binding_hash(b"user-missing-twitter-feed");
    let attestation = twitter_binding_attestation(&feed_config, &uaid, binding_hash.clone(), 1_000);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    assert_rejects_with(
        execute_boxed(
            RecordTwitterBinding {
                attestation,
                feed_id,
            },
            &provider,
            &mut stx,
        ),
        "is not registered",
    );
    assert_rejects_with(
        execute_boxed(
            RevokeTwitterBinding {
                binding_hash,
                reason: "missing feed".to_string(),
            },
            &provider,
            &mut stx,
        ),
        "is not registered",
    );
}

#[test]
fn record_twitter_binding_requires_management_permission_before_history_checks() {
    let (provider, _) = iroha_test_samples::gen_account_in("validators");
    let (outsider, _) = iroha_test_samples::gen_account_in("validators");
    let validator_domain_id: DomainId =
        DomainId::try_new("validators", "universal").expect("domain");
    let domain = Domain::new(validator_domain_id).build(&provider);
    let mut world = World::with(
        [domain],
        [
            Account::new(provider.clone()).build(&provider),
            Account::new(outsider.clone()).build(&outsider),
        ],
        [],
    );
    grant_oracle_operator_permissions(&mut world, &provider);
    let state = state_with_oracle(world, oracle_config());

    let feed_id: FeedId = TWITTER_FOLLOW_FEED_ID.parse().expect("feed id");
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid-permission-negative"));
    let feed_config = twitter_feed_config(&provider);
    let binding_hash = twitter_binding_hash(b"user-permission-negative");
    let attestation = twitter_binding_attestation(&feed_config, &uaid, binding_hash.clone(), 1_000);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    register_feed(&mut stx, &provider, feed_config);

    assert_rejects_with(
        execute_boxed(
            RecordTwitterBinding {
                attestation,
                feed_id,
            },
            &outsider,
            &mut stx,
        ),
        "does not have `CanManageTwitterBindings`",
    );
    assert_rejects_with(
        execute_boxed(
            RevokeTwitterBinding {
                binding_hash,
                reason: "no permission".to_string(),
            },
            &outsider,
            &mut stx,
        ),
        "does not have `CanManageTwitterBindings`",
    );
}

#[test]
fn record_twitter_binding_rejects_attestation_value_not_anchored_to_history() {
    let (provider, signer) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = TWITTER_FOLLOW_FEED_ID.parse().expect("feed id");
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid-history-mismatch"));

    let (state, _, _, _) = oracle_state_with_accounts(std::slice::from_ref(&provider));

    let feed_config = twitter_feed_config(&provider);
    let binding_hash = twitter_binding_hash(b"user-history-mismatch");
    let attestation = twitter_binding_attestation(&feed_config, &uaid, binding_hash.clone(), 1_000);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    register_feed(&mut stx, &provider, feed_config.clone());
    aggregate_twitter_binding(&mut stx, &provider, &signer, &feed_config, &attestation);

    let mut mismatched = attestation;
    mismatched.binding_hash = KeyedHash::new(
        defaults::oracle::twitter_binding_pepper_id(),
        defaults::oracle::twitter_binding_pepper_id(),
        b"user-history-mismatch-other",
    );
    assert_rejects_with(
        execute_boxed(
            RecordTwitterBinding {
                attestation: mismatched,
                feed_id,
            },
            &provider,
            &mut stx,
        ),
        "no oracle feed event found",
    );
}

#[test]
fn record_twitter_binding_rejects_version_ttl_and_non_provider_revoke() {
    let (provider, signer) = iroha_test_samples::gen_account_in("validators");
    let (outsider, _) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = TWITTER_FOLLOW_FEED_ID.parse().expect("feed id");
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid-ttl-negative"));

    let (state, _, _, _) = oracle_state_with_accounts(&[provider.clone(), outsider.clone()]);

    let feed_config = twitter_feed_config(&provider);
    let binding_hash = twitter_binding_hash(b"user-ttl-negative");
    let attestation = twitter_binding_attestation(&feed_config, &uaid, binding_hash.clone(), 5_000);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    register_feed(&mut stx, &provider, feed_config.clone());

    let mut wrong_version = attestation.clone();
    wrong_version.feed_config_version = FeedConfigVersion(2);
    assert_rejects_with(
        execute_boxed(
            RecordTwitterBinding {
                attestation: wrong_version,
                feed_id: feed_id.clone(),
            },
            &provider,
            &mut stx,
        ),
        "does not match registered version",
    );

    let mut too_long = attestation.clone();
    too_long.expires_at_ms =
        too_long.observed_at_ms + defaults::oracle::twitter_binding_max_ttl_ms() + 1;
    assert_rejects_with(
        execute_boxed(
            RecordTwitterBinding {
                attestation: too_long,
                feed_id: feed_id.clone(),
            },
            &provider,
            &mut stx,
        ),
        "exceeds max",
    );

    let mut too_short = attestation.clone();
    too_short.expires_at_ms =
        too_short.observed_at_ms + defaults::oracle::twitter_binding_min_ttl_ms() - 1;
    assert_rejects_with(
        execute_boxed(
            RecordTwitterBinding {
                attestation: too_short,
                feed_id: feed_id.clone(),
            },
            &provider,
            &mut stx,
        ),
        "below min",
    );

    aggregate_twitter_binding(&mut stx, &provider, &signer, &feed_config, &attestation);
    RecordTwitterBinding {
        attestation,
        feed_id,
    }
    .execute(&provider, &mut stx)
    .expect("record binding");

    assert_rejects_with(
        execute_boxed(
            RevokeTwitterBinding {
                binding_hash,
                reason: "outsider revoke".to_string(),
            },
            &outsider,
            &mut stx,
        ),
        "is not part of feed",
    );
}

#[test]
fn record_twitter_binding_rejects_expired_and_duplicates_and_allows_revoke() {
    let (provider, signer) = iroha_test_samples::gen_account_in("validators");
    let feed_id: FeedId = TWITTER_FOLLOW_FEED_ID.parse().expect("feed id");
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid-456"));

    let (state, _, _, _) = oracle_state_with_accounts(std::slice::from_ref(&provider));

    let feed_config = twitter_feed_config(&provider);
    let binding_hash = twitter_binding_hash(b"user-456");
    let base_attestation =
        twitter_binding_attestation(&feed_config, &uaid, binding_hash.clone(), 5_000);

    let mut sb = state.block(header(1));
    let mut stx = sb.transaction();
    record_twitter_binding_round(
        &mut stx,
        &provider,
        &signer,
        &feed_config,
        &base_attestation,
    );
    stx.apply();
    sb.commit().expect("commit block");

    // Expired attestation rejected.
    let mut sb = state.block(header(2));
    let mut stx = sb.transaction();
    let mut expired = base_attestation.clone();
    expired.expires_at_ms = expired.observed_at_ms;
    assert!(
        RecordTwitterBinding {
            attestation: expired,
            feed_id: feed_id.clone(),
        }
        .execute(&provider, &mut stx)
        .is_err()
    );

    // Duplicate within spacing rejected.
    let mut duplicate = base_attestation.clone();
    duplicate.observed_at_ms += 1;
    assert!(
        RecordTwitterBinding {
            attestation: duplicate,
            feed_id: feed_id.clone(),
        }
        .execute(&provider, &mut stx)
        .is_err()
    );

    // Revoke removes registry entries.
    RevokeTwitterBinding {
        binding_hash: binding_hash.clone(),
        reason: "duplicate user report".to_string(),
    }
    .execute(&provider, &mut stx)
    .expect("revoke binding");
    stx.apply();
    sb.commit().expect("commit revoke block");

    let view = state.view();
    assert!(
        view.world()
            .twitter_bindings()
            .get(&binding_hash.digest)
            .is_none()
    );
}
