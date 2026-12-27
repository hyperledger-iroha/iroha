//! Actual native handoff execution by independent relayers, followed by fresh recovery.
//! DKG ceremonies are explicit proved component prestate, not a live-network claim.

use super::*;
use iroha_core::{
    query::native_receipts::amx_relays,
    state::{World, WorldReadOnly},
    sumeragi::{
        finality::build_proof,
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::Account,
    asset::{AssetBalancePolicy, AssetBalanceScope, AssetDefinition, AssetDefinitionId, AssetId},
    isi::{
        Grant, Mint, Register,
        sumeragi_amx::{RegisterAmxDataspaceV1, RegisterAmxParticipantV1, RelayGlobalAmxHandoffV1},
    },
    nexus::{DataSpaceCatalog, DataSpaceMetadata, LaneCatalog, LaneConfig},
    sumeragi_amx::NativeAmxParticipantStateV1,
    sumeragi_finality::{FinalityValidator, authenticated_genesis},
};
use iroha_model_base::{chain::ChainId, domain::DomainId, topology::DataSpaceId};
use iroha_primitives::numeric::Quantity;
use std::collections::BTreeMap;

const FIRST: DataSpaceId = DataSpaceId::new((1_u64 << 40) + 117);

fn payer() -> KeyPair {
    KeyPair::from_seed(vec![0x51; 32], Algorithm::Ed25519)
}
fn receiver() -> KeyPair {
    KeyPair::from_seed(vec![0x52; 32], Algorithm::Ed25519)
}
fn account(key: &KeyPair) -> AccountId {
    AccountId::new(key.public_key().clone())
}
fn principal() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("amx", "private-amx").unwrap(),
        "principal".parse().unwrap(),
    )
}
fn fee_asset() -> AssetDefinitionId {
    AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .unwrap()
}
fn global_config() -> TestChainConfig {
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.genesis_instructions.push(
        Grant::account_permission(
            iroha_executor_data_model::permission::parameter::CanSetParameters,
            account(&config.genesis_key),
        )
        .into(),
    );
    config
}

fn private_config(global: &CertifiedTestChain, id: DataSpaceId) -> TestChainConfig {
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.chain_id = ChainId::from("native-amx-private-root");
    config.root_scope = SumeragiRootScope::Dataspace {
        parent_network_id: global.network_id(),
        dataspace_id: id,
    };
    let mut nexus = iroha_config::parameters::actual::Nexus::default();
    nexus.lane_catalog = LaneCatalog::new(
        1_u32.try_into().unwrap(),
        vec![LaneConfig {
            dataspace_id: id,
            alias: "private-amx".into(),
            ..LaneConfig::default()
        }],
    )
    .unwrap();
    nexus.configured_lane_catalog = nexus.lane_catalog.clone();
    nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    nexus.dataspace_catalog = DataSpaceCatalog::new(vec![DataSpaceMetadata {
        id,
        alias: "private-amx".into(),
        description: None,
        fault_tolerance: 1,
    }])
    .unwrap();
    nexus.configured_dataspace_catalog = nexus.dataspace_catalog.clone();
    nexus.routing_policy.default_dataspace = id;
    nexus.fees.fee_asset_id = fee_asset().clone();
    nexus.fees.fee_sink_account_id = account(&config.genesis_key).clone();
    nexus.fees.base_fee = Quantity::zero();
    nexus.fees.per_byte_fee = Quantity::zero();
    nexus.fees.per_instruction_fee = Quantity::zero();
    nexus.fees.per_gas_unit_fee = Quantity::zero();
    config.nexus = Some(nexus);
    config
        .genesis_parameters
        .push(iroha_data_model::parameter::Parameter::Custom(
            iroha_data_model::block::consensus::RootFeePolicy {
                fee_asset_id: fee_asset(),
                base_fee: 1_u32.into(),
                per_byte_fee: Quantity::zero(),
                per_instruction_fee: 1_u32.into(),
                per_gas_unit_fee: 1_u32.into(),
                ..iroha_config::parameters::defaults::nexus::fees::genesis_policy()
            }
            .into_custom_parameter()
            .unwrap(),
        ));
    for (name, value) in [
        (
            "ivm_gas_tech_account_id",
            norito::json!(account(&config.genesis_key).to_string()),
        ),
        (
            "ivm_gas_accepted_assets",
            norito::json::Value::Array(vec![norito::json::Value::String(
                fee_asset().canonical_address(),
            )]),
        ),
        (
            "ivm_gas_units_per_gas",
            norito::json::Value::Array(vec![norito::json!({
                "asset": (fee_asset().canonical_address()), "units_per_gas": 1,
                "twap_local_per_xor": "1", "liquidity_profile": "tier2", "volatility_class": "stable",
            })]),
        ),
    ] {
        config
            .genesis_parameters
            .push(iroha_data_model::parameter::Parameter::Custom(
                iroha_data_model::parameter::CustomParameter::new(
                    name.parse().unwrap(),
                    iroha_primitives::json::Json::new(value),
                ),
            ));
    }
    let domain = DomainId::try_new("amx", "private-amx").unwrap();
    config.genesis_instructions = vec![
        Register::account(Account::new(account(&payer()))).into(),
        Register::account(Account::new(account(&receiver()))).into(),
        Register::domain(iroha_data_model::domain::Domain::new(domain.clone())).into(),
        Register::asset_definition(AssetDefinition::numeric(
            fee_asset(),
            "AMX fee",
            AssetBalancePolicy::DataspaceRestricted,
            Some(domain.clone()),
        ))
        .into(),
        Register::asset_definition(AssetDefinition::numeric(
            principal(),
            "AMX principal",
            AssetBalancePolicy::DataspaceRestricted,
            Some(domain),
        ))
        .into(),
        Mint::asset_quantity(
            1_000_000_u32,
            AssetId::with_scope(
                fee_asset(),
                account(&payer()),
                AssetBalanceScope::Dataspace(id),
            ),
        )
        .into(),
        Mint::asset_quantity(
            1_000_000_u32,
            AssetId::with_scope(
                fee_asset(),
                account(&receiver()),
                AssetBalanceScope::Dataspace(id),
            ),
        )
        .into(),
        Mint::asset_quantity(
            1_000_u32,
            AssetId::with_scope(
                principal(),
                account(&payer()),
                AssetBalanceScope::Dataspace(id),
            ),
        )
        .into(),
        RegisterAmxParticipantV1 {
            dataspace: id,
            global_chain_id: global_config().chain_id,
            global_genesis: global.committed(1).block().encode_wire().unwrap(),
            global_successor: global.committed(2).block().encode_wire().unwrap(),
        }
        .into(),
    ];
    // Every ordinary private fixture transaction, including clock work and negative controls,
    // pays the real signed private fee policy from its own restricted balance partition.
    for key in [
        config.genesis_key.clone(),
        KeyPair::from_seed(vec![0xCC; 32], Algorithm::Ed25519),
    ] {
        config.genesis_instructions.push(
            Mint::asset_quantity(
                1_000_000_u32,
                AssetId::with_scope(fee_asset(), account(&key), AssetBalanceScope::Dataspace(id)),
            )
            .into(),
        );
    }
    config
}

struct NativeSource(BTreeMap<u64, SumeragiFinalityProof>);
impl Source for NativeSource {
    fn locate(&self, _: HashOf<SignedTransaction>) -> WorkflowFuture<'_, Result<Location>> {
        panic!("independent handoff effect recovery cannot use status as authority");
    }
    fn proof(&self, height: NonZeroU64) -> WorkflowFuture<'_, Result<ProofInput>> {
        Box::pin(async move {
            self.0
                .get(&height.get())
                .cloned()
                .map(|proof| ProofInput::Fixture(Box::new(proof)))
                .ok_or_else(|| eyre!("no successor"))
        })
    }
    fn applied_height(&self) -> WorkflowFuture<'_, Result<u64>> {
        Box::pin(async { Ok(self.0.keys().next_back().copied().unwrap_or(0)) })
    }
}
struct NoEffects;
impl WorkflowLedger for NoEffects {
    fn dispatch<'a>(
        &'a self,
        _: &'a [u8],
        _: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, DispatchOutcome> {
        panic!("original certified handoff recovery must not submit another carrier");
    }
    fn committed_outcome<'a>(
        &'a self,
        _: &'a TransactionIdentityV1,
    ) -> WorkflowFuture<'a, CommittedOutcome> {
        panic!("original certified handoff recovery must not trust a delegate outcome");
    }
}

#[inline(never)]
fn roots() -> (CertifiedTestChain, CertifiedTestChain) {
    let mut global = CertifiedTestChain::npos_amx_boundary_fixture();
    let target = CertifiedTestChain::start(private_config(&global, FIRST)).unwrap();
    let registration = RegisterAmxDataspaceV1 {
        dataspace: FIRST,
        instance: target.instance().0,
        anchor: norito::encode_canonical(
            &authenticated_genesis(target.genesis())
                .unwrap()
                .into_parts()
                .0,
        )
        .unwrap(),
    };
    let signed = global.sign(&global_config().genesis_key, [registration.into()], 1_999);
    assert_eq!(global.commit(vec![signed]), vec![true]);
    (global, target)
}

fn boundary_instruction(source: &CertifiedTestChain, height: u64) -> InstructionBox {
    let view = source.state().view();
    let mut discovery = amx_relays(&view, height).unwrap();
    let intent = discovery.complete_next().unwrap().unwrap();
    assert!(discovery.complete_next().unwrap().is_none());
    // Exercise the actual durable plan with Core's authenticated, opaque descriptor.
    // Identity remains the complete original ten-field tuple, never proof authority.
    let descriptor = intent.descriptor();
    let instruction = instruction_digest(intent.instruction()).unwrap();
    let original = norito::encode_canonical(&(
        descriptor.source_network(),
        descriptor.source_scope(),
        descriptor.source_height(),
        descriptor.source_carrier(),
        descriptor.source(),
        descriptor.target_network(),
        descriptor.target_scope(),
        descriptor.target_instance(),
        descriptor.ready_at_ms(),
        instruction,
    ))
    .unwrap();
    let digest = crate::amx_relay::domain_digest(crate::amx_relay::ID_DOMAIN, &[&original]);
    let planned = crate::amx_relay::plan(descriptor, instruction).unwrap();
    assert_eq!(planned.kind, crate::amx_relay::WorkflowKindV1::AmxRelay);
    assert_eq!(planned.instance, hex::encode(digest));
    assert_eq!(planned.driver, crate::amx_relay::driver_identity());
    assert_eq!(planned.request_context_digest, digest);
    assert_eq!(
        planned.steps,
        vec![
            crate::amx_relay::StepDescriptorV1::transaction("relay", digest)
                .with_max_transaction_identities(crate::amx_relay::MAX_CARRIER_IDENTITIES)
        ]
    );
    for flags in [0, norito::core::default_encode_flags()] {
        let _ambient = norito::core::DecodeFlagsGuard::enter(flags);
        assert_eq!(
            crate::amx_relay::plan(descriptor, instruction).unwrap(),
            planned
        );
        assert_eq!(norito::core::get_decode_flags(), flags);
    }
    let changed =
        crate::amx_relay::plan(descriptor, Hash::new(b"changed relay instruction")).unwrap();
    assert_ne!(changed.instance, planned.instance);
    assert_ne!(
        changed.request_context_digest,
        planned.request_context_digest
    );
    assert_ne!(
        changed.steps[0].intent_digest,
        planned.steps[0].intent_digest
    );
    intent.into_parts().1
}

fn recovery_ledger(target: &CertifiedTestChain, max_reads: usize) -> RelayLedger {
    let view = target.state().view();
    let proofs = (1..=target.height())
        .map(|height| (height, build_proof(&view, height).unwrap()))
        .collect();
    let verifier = SumeragiFinalityVerifier::new(
        target.genesis(),
        "native-amx-private-root",
        target
            .validators()
            .iter()
            .map(|(peer, pop)| FinalityValidator {
                public_key: peer.public_key().clone(),
                proof_of_possession: pop.clone(),
            })
            .collect(),
    )
    .unwrap();
    RelayLedger {
        source: Arc::new(NativeSource(proofs)),
        dispatch: Arc::new(NoEffects),
        custody: PendingCustody::for_test(&verifier, account(&receiver())),
        original: verifier.into_genesis_verifier(),
        network: target.network_id(),
        authority: account(&receiver()),
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        instruction: Mutex::new(None).into(),
        approval: Mutex::new(None).into(),
        source_plan: Mutex::new(None).into(),
        handoff: Mutex::new(None).into(),
        test_lease: Mutex::new(None).into(),
        max_reads,
        reads: AtomicUsize::new(max_reads).into(),
    }
}

// Observe the actual native State through its existing canonical snapshot contract;
// this decoded test value never becomes runtime authority or bypasses retained custody.
fn participant_epoch(chain: &CertifiedTestChain) -> u64 {
    let view = chain.state().view();
    let wire = norito::encode_canonical(view.world().sumeragi_amx_participant()).unwrap();
    norito::decode_canonical::<Option<NativeAmxParticipantStateV1>>(&wire)
        .unwrap()
        .unwrap()
        .participant
        .global
        .epoch()
}

#[tokio::test]
async fn fresh_relayer_recovers_independent_native_handoffs_after_two_epochs_and_restart() {
    let (mut global, mut target) = roots();
    assert_eq!(global.height(), 10);
    let original_beacon = global
        .state()
        .view()
        .world()
        .consensus_schedule()
        .ready(11)
        .unwrap()
        .epoch
        .authorization
        .beacon;
    assert!(matches!(
        original_beacon,
        iroha_data_model::sumeragi::epoch::BeaconEpochBindingV1::Installed(_)
    ));
    let first = boundary_instruction(&global, 10);
    let signed = target.sign(&payer(), [first.clone()], 2_999);
    assert_eq!(target.commit_at(3_000, vec![signed]), vec![true]);
    global.advance_to_npos_pre_boundary_fixture();
    assert_eq!(global.height(), 19);
    global.commit(Vec::new());
    assert_eq!(global.height(), 20);
    assert_eq!(
        global
            .state()
            .view()
            .world()
            .consensus_schedule()
            .ready(21)
            .unwrap()
            .epoch
            .authorization
            .beacon,
        original_beacon,
        "retained epochs preserve the original installed DKG session and transcript"
    );
    let second = boundary_instruction(&global, 20);
    let signed = target.sign(&receiver(), [second.clone()], 3_999);
    assert_eq!(target.commit_at(4_000, vec![signed]), vec![true]);
    assert_eq!(participant_epoch(&target), 2);
    // Genuine pre-fix wedge: neither tracked epoch can authenticate the first boundary now.
    let retry = target.sign(&payer(), [first.clone()], 4_999);
    assert_eq!(target.commit_at(5_000, vec![retry]), vec![false]);
    let mut corrupted = first
        .as_any()
        .downcast_ref::<RelayGlobalAmxHandoffV1>()
        .unwrap()
        .clone();
    corrupted.proof.block.result_preimage.push(0);
    let corrupted: InstructionBox = corrupted.into();
    let invalid = target.sign(&payer(), [corrupted.clone()], 5_999);
    assert_eq!(target.commit_at(6_000, vec![invalid]), vec![false]);
    let mut restored = CertifiedTestChain::start(private_config(&global, FIRST)).unwrap();
    restored.replay_from(&target).unwrap();
    assert_eq!(participant_epoch(&restored), 2);

    // A fresh owner has no local successful carrier/journal. It independently verifies
    // the exact earlier successful effects and never dispatches the rejected old proof.
    let ledger = recovery_ledger(&restored, 2);
    ledger.begin_test_handoff(&first).unwrap();
    assert!(
        ledger.recover_handoff(&first).await.unwrap(),
        "fresh relayer must recover the original independent successful handoff after its source epoch is no longer tracked"
    );
    // Reopen original signed custody with independently reconstructed genesis.
    ledger.test_lease.lock().unwrap().take();
    let mut restarted = recovery_ledger(&restored, 2);
    restarted.custody = ledger.custody.reopen_for_test();
    restarted.begin_test_handoff(&first).unwrap();
    assert!(restarted.recover_handoff(&first).await.unwrap());
    {
        let lease = restarted
            .test_lease
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .clone();
        restarted.finish_observation(&lease).await.unwrap();
    }
    let mut second_complete = false;
    for _ in 0..restored.height() {
        restarted.begin_test_handoff(&second).unwrap();
        if let Ok(found) = restarted.recover_handoff(&second).await {
            second_complete = found;
            break;
        }
    }
    assert!(
        second_complete,
        "later route authority work must progress after authenticated recovery"
    );
    {
        let lease = restarted
            .test_lease
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .clone();
        restarted.finish_observation(&lease).await.unwrap();
    }
    // This deliberately rejected public lookup remains unresolved in its own custody.
    // It cannot consume or retire the original source's separate handoff admission.
    let corrupted_ledger = recovery_ledger(&restored, 2);
    corrupted_ledger.begin_test_handoff(&corrupted).unwrap();
    assert!(
        corrupted_ledger.recover_handoff(&corrupted).await.is_err(),
        "bounded unfinished scan is never effect absence or completion"
    );
    let mut completed = false;
    for _ in 0..restored.height() {
        corrupted_ledger.begin_test_handoff(&corrupted).unwrap();
        match corrupted_ledger.recover_handoff(&corrupted).await {
            Ok(found) => {
                assert!(
                    !found,
                    "included but rejected handoff never grants delivery"
                );
                completed = true;
                break;
            }
            Err(error) => assert!(
                error.to_string().contains("proof-read budget exhausted"),
                "unexpected recovery refusal: {error}"
            ),
        }
    }
    assert!(
        completed,
        "bounded scan must retain progress across observations"
    );
    restarted.begin_test_handoff(&first).unwrap();
    assert!(restarted.recover_handoff(&first).await.unwrap());
    // Original signed custody authenticates the retained prefix independently of
    // later HTTP substitution; a fresh owner must still reject the foreign proof.
    let mut foreign =
        iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture::start(
            "foreign-native-handoff",
        );
    let body = foreign.block_with_submitted_work(foreign.next_header());
    let bad = foreign.certify(body);
    assert_eq!(bad.height(), 2);
    let mut substituted = recovery_ledger(&restored, 8);
    substituted.begin_test_handoff(&first).unwrap();
    assert!(substituted.recover_handoff(&first).await.unwrap());
    substituted.source = Arc::new(NativeSource([(2, bad.clone())].into()));
    substituted.begin_test_handoff(&first).unwrap();
    assert!(
        substituted.recover_handoff(&first).await.unwrap(),
        "authenticated local native custody does not borrow authority from a substituted peer"
    );
    let mut fresh = recovery_ledger(&restored, 8);
    let genesis = build_proof(&restored.state().view(), 1).unwrap();
    fresh.source = Arc::new(NativeSource([(1, genesis), (2, bad)].into()));
    fresh.begin_test_handoff(&first).unwrap();
    assert!(fresh.recover_handoff(&first).await.is_err());
    assert_eq!(global.height(), 20);
    assert_eq!(
        restored.height(),
        5,
        "recovery requires no unrelated successor block"
    );
}

#[tokio::test]
async fn cold_later_reservation_allows_read_only_reauthentication_of_prior_handoff() {
    use crate::amx_relay::{CustodyError, HandoffOrder, ScanPosition};

    let (mut global, mut target) = roots();
    let original = |chain: &CertifiedTestChain, height| {
        let view = chain.state().view();
        let mut job = amx_relays(&view, height).unwrap();
        let intent = job.complete_next().unwrap().unwrap();
        let hash = instruction_digest(intent.instruction()).unwrap();
        let position = ScanPosition::from_descriptor(intent.descriptor(), hash).unwrap();
        assert!(position.boundary);
        (position, hash, intent.into_parts().1)
    };
    let (early, early_hash, first) = original(&global, 10);
    let signed = target.sign(&payer(), [first.clone()], 2_999);
    assert_eq!(target.commit_at(3_000, vec![signed]), vec![true]);
    global.advance_to_npos_pre_boundary_fixture();
    global.commit(Vec::new());
    let (late, late_hash, second) = original(&global, 20);
    let early_effect = handoff_effect(&first).unwrap();
    let late_effect = handoff_effect(&second).unwrap();
    // Interrupt after reserving both slots for the later boundary, before its
    // workflow has signed anything. Neither slot can be evicted on cold start.
    let writer = recovery_ledger(&target, 1);
    drop(
        writer
            .begin_observation(
                late.identity,
                late_hash,
                None,
                late_effect,
                Observation::Admit,
            )
            .unwrap(),
    );
    let mut reader = recovery_ledger(&target, 1);
    reader.custody = writer.custody.reopen_for_test();
    drop(writer);
    let later_records = || {
        let effect = late_effect.unwrap();
        [
            PendingKind::HandoffCarrier(effect),
            PendingKind::Handoff(effect),
        ]
        .map(|kind| {
            let key = PendingKey {
                source_plan: late.identity,
                instruction: late_hash,
                kind,
            };
            let record = reader.custody.load(&Slot::Pending(key)).unwrap().unwrap();
            assert_eq!(record.progress, Progress::Reserved);
            record.digest
        })
    };
    let saved = later_records();
    let mut order = HandoffOrder::default();
    let mut scan = HistoricalHandoff::default();
    // The first read authenticates only genesis. The next pass authenticates
    // the original successful transaction at height two under the same genesis.
    for observed in [false, true] {
        order.restart_scan();
        assert!(order.permits(early));
        assert!(
            !reader
                .has_pending(early.identity, early_hash, early_effect)
                .unwrap()
        );
        let refused = reader
            .begin_observation(
                early.identity,
                early_hash,
                None,
                early_effect,
                Observation::Admit,
            )
            .err()
            .expect("later handoff occupies both slots");
        assert!(matches!(
            refused.downcast_ref::<CustodyError>(),
            Some(CustodyError::Capacity)
        ));
        let applied = scan.applied(&reader, early.identity, &first).await.unwrap();
        assert_eq!(
            applied, observed,
            "cold route must reauthenticate the earlier successful handoff without evicting the later pair"
        );
        order.observed(early, applied);
        assert_eq!(order.permits(late), observed);
        assert_eq!(later_records(), saved);
        assert!(reader.source_plan.lock().unwrap().is_none());
    }
    assert!(scan.0.is_none());
    assert!(
        !reader
            .has_pending(early.identity, early_hash, early_effect)
            .unwrap()
    );
    assert!(!scan.applied(&reader, late.identity, &second).await.unwrap());
    let resumed = reader
        .begin_observation(
            late.identity,
            late_hash,
            None,
            late_effect,
            Observation::Reopen,
        )
        .unwrap();
    assert!(
        scan.applied(&reader, early.identity, &first).await.is_err(),
        "an active original owner excludes a second observer"
    );
    drop(resumed);
    assert_eq!(later_records(), saved);
    assert_eq!(
        participant_epoch(&target),
        1,
        "observation never submits the later carrier"
    );
    assert_eq!(target.height(), 2);

    // A fresh volatile scan must not infer a successful effect from an unrelated
    // certified height, from the upper scan bound or from the local reservation.
    let mut foreign =
        iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture::start(
            "foreign-prior-handoff",
        );
    let body = foreign.block_with_submitted_work(foreign.next_header());
    let bad = foreign.certify(body);
    let genesis = build_proof(&target.state().view(), 1).unwrap();
    reader.source = Arc::new(NativeSource([(1, genesis), (2, bad)].into()));
    assert!(!scan.applied(&reader, early.identity, &first).await.unwrap());
    assert!(scan.applied(&reader, early.identity, &first).await.is_err());
    assert!(scan.0.is_none());
}

// Use real source coordinates for the interrupted Settle and the earlier Prepare
// competing for its slot. A target filter must yield exactly one delivery per cut.
fn delivery(
    source: &CertifiedTestChain,
    height: u64,
    target: &CertifiedTestChain,
) -> iroha_core::query::native_receipts::NativeAmxRelayIntentV1 {
    let view = source.state().view();
    let mut read =
        iroha_core::query::native_receipts::amx_relays_to(&view, height, target.network_id())
            .unwrap();
    let intent = read.complete_next().unwrap().unwrap();
    assert_eq!(intent.descriptor().target_instance(), target.instance().0);
    assert!(read.complete_next().unwrap().is_none());
    intent
}

const BANKS: [DataSpaceId; 2] = [FIRST, DataSpaceId::new((1_u64 << 40) + 118)];

#[inline(never)]
fn paid_decision() -> (CertifiedTestChain, [CertifiedTestChain; 2]) {
    use iroha_data_model::{
        isi::{Log, sumeragi_amx::BeginAmxV1},
        sumeragi_amx::{AmxLegV1, AmxTransactionV1, AmxTransferLegV1},
    };
    let owner = global_config().genesis_key;
    let mut global = CertifiedTestChain::start(global_config()).unwrap();
    let bootstrap = global.sign(
        &owner,
        [Log::new(
            iroha_logger::Level::INFO,
            "authenticate Global genesis".into(),
        )
        .into()],
        1_499,
    );
    assert_eq!(global.commit_at(1_500, vec![bootstrap]), vec![true]);
    let mut banks = BANKS.map(|id| CertifiedTestChain::start(private_config(&global, id)).unwrap());
    assert_ne!(banks[0].network_id(), banks[1].network_id());
    let registrations = BANKS.into_iter().zip(&banks).map(|(dataspace, bank)| {
        RegisterAmxDataspaceV1 {
            dataspace,
            instance: bank.instance().0,
            anchor: norito::encode_canonical(
                &authenticated_genesis(bank.genesis())
                    .unwrap()
                    .into_parts()
                    .0,
            )
            .unwrap(),
        }
        .into()
    });
    let register = global.sign(&owner, registrations, 1_999);
    assert_eq!(global.commit_at(2_000, vec![register]), vec![true]);

    let asset = |id| {
        AssetId::with_scope(
            principal(),
            account(&payer()),
            AssetBalanceScope::Dataspace(id),
        )
    };
    let transaction = AmxTransactionV1 {
        legs: BANKS
            .into_iter()
            .map(|dataspace| AmxLegV1 {
                dataspace,
                payload: norito::encode_canonical(&AmxTransferLegV1 {
                    source: asset(dataspace),
                    destination: account(&receiver()),
                    retail_assessment: None,
                    amount: 100_u32.into(),
                })
                .unwrap(),
            })
            .collect(),
        deadline: global.height() + 20,
        expires_at_ms: global
            .committed(global.height())
            .block_time_ms()
            .checked_add(
                iroha_data_model::sumeragi_amx::amx_max_time_window_ms(
                    global
                        .state()
                        .view()
                        .world()
                        .parameters()
                        .sumeragi()
                        .block_cadence_ms()
                        .get(),
                )
                .unwrap(),
            )
            .unwrap(),
        nonce: [0xA9; 32],
    };
    let transaction_id = transaction.id().unwrap();
    for (dataspace, bank) in BANKS.into_iter().zip(&mut banks) {
        let approval = AmxDebitApprovalV1 {
            global_network: global.network_id(),
            participant_network: bank.network_id(),
            participant_instance: bank.instance().0,
            dataspace,
            transaction_id,
            debited_asset: asset(dataspace),
        };
        let grant = Grant::account_permission(approval.permission().unwrap(), account(&receiver()));
        let signed = bank.sign(&payer(), [grant.into()], 2_499);
        assert_eq!(bank.commit_at(2_500, vec![signed]), vec![true]);
    }
    let begin = global.sign(&owner, [BeginAmxV1 { transaction }.into()], 2_999);
    assert_eq!(
        global.commit_at(3_000, vec![begin]),
        vec![true],
        "Global Begin: {:?}",
        global
            .committed(4)
            .block()
            .network_output_at(0)
            .map(|(_, output)| &output.result)
    );
    for bank in &mut banks {
        let prepare = delivery(&global, 4, bank);
        let signed = bank.sign(&receiver(), [prepare.into_parts().1], 3_999);
        assert_eq!(
            bank.commit_at(4_000, vec![signed]),
            vec![true],
            "Prepare: {:?}",
            bank.committed(3)
                .block()
                .network_output_at(0)
                .map(|(_, output)| &output.result)
        );
    }
    let prepared = banks
        .iter()
        .map(|bank| delivery(bank, 3, &global).into_parts().1);
    let decision = global.sign(&owner, prepared, 4_999);
    assert_eq!(
        global.commit_at(5_000, vec![decision]),
        vec![true],
        "Global Decision: {:?}",
        global
            .committed(5)
            .block()
            .network_output_at(0)
            .map(|(_, output)| &output.result)
    );
    (global, banks)
}

// Both the locator and the reported tip are hints. Only the independent native
// proof stream establishes an outcome, one certified block at a time.
struct CarrierHistory {
    history: Arc<dyn Source>,
    carrier: HashOf<SignedTransaction>,
    location: Location,
    reported_tip: u64,
    reads: Arc<Mutex<Vec<u64>>>,
}
impl Source for CarrierHistory {
    fn locate(&self, hash: HashOf<SignedTransaction>) -> WorkflowFuture<'_, Result<Location>> {
        assert_eq!(hash, self.carrier);
        Box::pin(async { Ok(self.location) })
    }
    fn applied_height(&self) -> WorkflowFuture<'_, Result<u64>> {
        Box::pin(async { Ok(self.reported_tip) })
    }
    fn proof(&self, height: NonZeroU64) -> WorkflowFuture<'_, Result<ProofInput>> {
        self.reads.lock().unwrap().push(height.get());
        self.history.proof(height)
    }
}

#[tokio::test]
async fn independent_handoff_advances_authority_without_retiring_absent_local_carrier() {
    use crate::amx_relay::{HandoffOrder, ScanPosition};

    let (global, mut target) = roots();
    let intent = delivery(&global, 10, &target);
    let instruction = intent.instruction();
    let digest = instruction_digest(instruction).unwrap();
    let position = ScanPosition::from_descriptor(intent.descriptor(), digest).unwrap();
    let effect = handoff_effect(instruction).unwrap().unwrap();
    let local = target.sign(&receiver(), [instruction.clone()], 2_998);
    let id = TransactionIdentityV1 {
        signed_transaction_hash: *Hash::from(local.hash()).as_ref(),
        entrypoint_hash: *Hash::from(local.hash_as_entrypoint()).as_ref(),
    };
    // Only the other relayer submits. Its paid transaction advances the bank's
    // authority but cannot prove an outcome for this separate signed identity.
    let other = target.sign(&payer(), [instruction.clone()], 2_999);
    assert_ne!(local.hash(), other.hash());
    assert_eq!(target.commit_at(3_000, vec![other]), vec![true]);
    let mut writer = recovery_ledger(&target, 4);
    writer.fee_payment = local.fee_payment_intent().clone();
    let lease = writer
        .begin_observation(
            position.identity,
            digest,
            None,
            Some(effect),
            Observation::Admit,
        )
        .unwrap();
    writer
        .check_signed(&local.encode_wire_v1().unwrap(), &id)
        .unwrap();
    writer.select_carrier_identity(&id).await.unwrap();
    drop(lease);
    let mut custody = writer.custody.reopen_for_test();
    drop(writer);

    for restart in 0..2 {
        let mut ledger = recovery_ledger(&target, 4);
        ledger.custody = custody;
        ledger.fee_payment = local.fee_payment_intent().clone();
        let reads = Arc::new(Mutex::new(Vec::new()));
        ledger.source = Arc::new(CarrierHistory {
            history: ledger.source,
            carrier: local.hash(),
            location: Location::Absent,
            reported_tip: target.height(),
            reads: reads.clone(),
        });
        let lease = ledger
            .begin_observation(
                position.identity,
                digest,
                None,
                Some(effect),
                Observation::Reopen,
            )
            .unwrap();
        let mut order = HandoffOrder::default();
        let later = ScanPosition {
            boundary: false,
            height: position.height + 1,
            ..position
        };
        let pending = Err(eyre!("local carrier remains unresolved"));
        order.observed(position, ledger.handoff_applied(&lease, &pending));
        assert!(
            !order.permits(later),
            "a new lease must first authenticate the effect"
        );
        order.restart_scan();
        assert!(order.permits(position));
        assert!(ledger.recover_handoff(instruction).await.unwrap());
        assert_eq!(
            ledger.committed_outcome(&id).await,
            CommittedOutcome::ExactAbsence
        );
        let result = ledger.finish_observation(&lease).await;
        assert!(
            result.is_err(),
            "independent success cannot retire the local fee identity"
        );
        let mut foreign = lease.clone();
        foreign.handoff_effect = Some(Hash::new(b"different boundary"));
        assert!(!ledger.handoff_applied(&foreign, &result));
        assert!(!ledger.handoff_applied(&foreign, &Ok(())));
        drop(foreign);
        order.observed(position, ledger.handoff_applied(&lease, &result));
        assert!(
            order.permits(later),
            "the authenticated handoff must unblock later ordinary delivery"
        );
        assert_eq!(
            order.completed_height(position.target),
            Some(position.height)
        );
        assert!(ledger.authorize_new_identity().await.is_err());
        let carrier = ledger
            .custody
            .load(&Slot::Pending(ledger.carrier_key().unwrap()))
            .unwrap()
            .unwrap();
        assert_eq!(
            carrier.progress,
            Progress::Carrier {
                identity: id,
                target_height: 2
            }
        );
        assert_eq!(carrier.tip.unwrap().height(), 2);
        let effect_slot = Slot::Pending(PendingKey {
            source_plan: position.identity,
            instruction: digest,
            kind: PendingKind::Handoff(effect),
        });
        let saved = ledger.custody.load(&effect_slot).unwrap().unwrap();
        assert_eq!(saved.tip.unwrap().height(), 2);
        if restart == 0 {
            assert_eq!(*reads.lock().unwrap(), [1, 2, 1, 2]);
        } else {
            assert!(
                reads.lock().unwrap().is_empty(),
                "both original authenticated cuts survive restart"
            );
        }
        drop(lease);
        custody = ledger.custody.reopen_for_test();
    }
    assert_eq!(participant_epoch(&target), 1);
    assert_eq!(target.height(), 2);
}

#[tokio::test]
async fn corrected_handoff_tip_resumes_at_verified_idle_prefix() {
    let (global, mut target) = roots();
    let first = boundary_instruction(&global, 10);
    let signed = target.sign(&payer(), [first.clone()], 2_999);
    let mut ledger = recovery_ledger(&target, 2);
    let reads = Arc::new(Mutex::new(Vec::new()));
    // An inflated hint persists across a failed read and a cold restart. Even
    // a lowered hint below the authenticated prefix cannot establish a miss.
    let mut initial = None;
    for reported_tip in [3, 0, 1] {
        ledger.source = Arc::new(CarrierHistory {
            history: ledger.source,
            carrier: signed.hash(),
            location: Location::Absent,
            reported_tip,
            reads: reads.clone(),
        });
        ledger.begin_test_handoff(&first).unwrap();
        let observed = ledger.recover_handoff(&first).await;
        if reported_tip == 1 {
            assert!(
                matches!(observed, Ok(false)),
                "a corrected idle tip must resume the ordinary workflow at the authenticated prefix"
            );
            assert!(reads.lock().unwrap().is_empty());
        } else {
            assert_eq!(observed.unwrap_err().to_string(), "no successor");
            let expected: &[u64] = if reported_tip == 3 { &[1, 2] } else { &[2] };
            assert_eq!(reads.lock().unwrap().as_slice(), expected);
        }
        reads.lock().unwrap().clear();
        let (key, applied) = ledger.handoff.lock().unwrap().clone().unwrap();
        assert!(!applied);
        let saved = ledger.custody.load(&Slot::Pending(key)).unwrap().unwrap();
        assert_eq!(
            saved.progress,
            Progress::Handoff {
                inspected_height: 1,
                captured_tip: 3
            }
        );
        assert_eq!(*initial.get_or_insert(saved.digest), saved.digest);
        let lease = ledger.test_lease.lock().unwrap().take().unwrap();
        assert!(ledger.finish_observation(&lease).await.is_err());
        drop(lease);
        let custody = ledger.custody.reopen_for_test();
        ledger = recovery_ledger(&target, 2);
        ledger.custody = custody;
    }
    // Only the original funded handoff is needed. H3 still does not exist.
    assert_eq!(target.height(), 1);
    assert_eq!(target.commit_at(3_000, vec![signed]), vec![true]);
    ledger.source = recovery_ledger(&target, 2).source;
    ledger.begin_test_handoff(&first).unwrap();
    assert!(ledger.recover_handoff(&first).await.unwrap());
    let lease = ledger.test_lease.lock().unwrap().take().unwrap();
    let result = ledger.finish_observation(&lease).await;
    assert!(result.is_ok());
    assert!(ledger.handoff_applied(&lease, &result));
    assert_eq!(target.height(), 2);
}

#[tokio::test]
async fn one_read_growing_handoff_recovers_exact_rejected_carrier_across_restart() {
    use crate::amx_relay::ScanPosition;

    let (mut global, mut target) = roots();
    global.advance_to_npos_pre_boundary_fixture();
    global.commit(Vec::new());
    let intent = delivery(&global, 20, &target);
    let second = intent.instruction();
    assert!(crate::amx_relay::recovery_instruction(second));
    let digest = instruction_digest(second).unwrap();
    let plan = ScanPosition::from_descriptor(intent.descriptor(), digest)
        .unwrap()
        .identity;
    let effect = handoff_effect(second).unwrap();
    // The bank cannot install the second boundary before the first. Authentic
    // rejections therefore exercise exact recovery without a successful effect.
    let signed = target.sign(&receiver(), [second.clone()], 2_999);
    let id = TransactionIdentityV1 {
        signed_transaction_hash: *Hash::from(signed.hash()).as_ref(),
        entrypoint_hash: *Hash::from(signed.hash_as_entrypoint()).as_ref(),
    };
    let mut writer = recovery_ledger(&target, 1);
    writer.fee_payment = signed.fee_payment_intent().clone();
    let lease = writer
        .begin_observation(plan, digest, None, effect, Observation::Admit)
        .unwrap();
    writer
        .check_signed(&signed.encode_wire_v1().unwrap(), &id)
        .unwrap();
    writer.select_carrier_identity(&id).await.unwrap();
    drop(lease);
    let mut custody = writer.custody.reopen_for_test();
    drop(writer);
    assert_eq!(target.commit_at(3_000, vec![signed.clone()]), vec![false]);

    for (reported_tip, expected_read, inspected_height, captured_tip) in [
        (2, 1, 1, 2),
        (2, 2, 2, 2),
        (3, 1, 2, 3),
        (4, 3, 3, 3),
        (5, 2, 3, 5),
        (5, 4, 4, 5),
        (5, 5, 5, 5),
    ] {
        if target.height() < reported_tip {
            let at = 1_000 * (reported_tip + 1);
            let other = target.sign(&payer(), [second.clone()], at - 1);
            assert_eq!(target.commit_at(at, vec![other]), vec![false]);
        }
        let mut ledger = recovery_ledger(&target, 1);
        ledger.custody = custody;
        ledger.fee_payment = signed.fee_payment_intent().clone();
        let reads = Arc::new(Mutex::new(Vec::new()));
        ledger.source = Arc::new(CarrierHistory {
            history: ledger.source,
            carrier: signed.hash(),
            location: Location::Observed(Some(2)),
            reported_tip,
            reads: reads.clone(),
        });
        let lease = ledger
            .begin_observation(plan, digest, None, effect, Observation::Reopen)
            .unwrap();
        let observed = ledger.recover_handoff(second).await;
        assert_eq!(
            *reads.lock().unwrap(),
            [expected_read],
            "a growing handoff must give the exact signed carrier a proof turn"
        );
        if inspected_height == captured_tip {
            assert!(!observed.unwrap());
        } else {
            assert!(
                observed
                    .unwrap_err()
                    .to_string()
                    .contains("proof-read budget exhausted")
            );
        }
        let (key, applied) = ledger.handoff.lock().unwrap().clone().unwrap();
        assert!(!applied);
        let saved = ledger.custody.load(&Slot::Pending(key)).unwrap().unwrap();
        assert_eq!(
            saved.progress,
            Progress::Handoff {
                inspected_height,
                captured_tip
            }
        );
        if reported_tip == 5 {
            assert!(matches!(
                ledger.committed_outcome(&id).await,
                CommittedOutcome::Rejected { .. }
            ));
            ledger.authorize_new_identity().await.unwrap();
        } else {
            assert!(ledger.authorize_new_identity().await.is_err());
        }
        let result = ledger.finish_observation(&lease).await;
        assert!(result.is_err());
        assert!(!ledger.handoff_applied(&lease, &result));
        assert_eq!(*reads.lock().unwrap(), [expected_read]);
        drop(lease);
        custody = ledger.custody.reopen_for_test();
    }
    assert_eq!(participant_epoch(&target), 0);
}

fn assert_payment(bank: &CertifiedTestChain, dataspace: DataSpaceId, settled: bool) {
    use iroha_core::state::StorageReadOnly;
    use iroha_data_model::{nexus::FeeDebitSource, sumeragi_amx::AmxOutcomeV1};
    let view = bank.state().view();
    let world = view.world();
    let native = norito::encode_canonical(world.sumeragi_amx_participant()).unwrap();
    let native = norito::decode_canonical::<Option<NativeAmxParticipantStateV1>>(&native)
        .unwrap()
        .unwrap();
    assert_eq!(native.escrows.len(), 1);
    assert_eq!(
        native.escrows[0].settled,
        settled.then_some(AmxOutcomeV1::Commit)
    );
    let balance = |definition, owner| {
        let id = AssetId::with_scope(definition, owner, AssetBalanceScope::Dataspace(dataspace));
        world
            .assets()
            .get(&id)
            .map_or_else(Quantity::zero, |a| a.as_ref().clone())
    };
    assert_eq!(balance(principal(), account(&payer())), 900_u32.into());
    assert_eq!(
        balance(principal(), native.custody),
        Quantity::from(if settled { 0_u32 } else { 100 })
    );
    assert_eq!(
        balance(principal(), account(&receiver())),
        Quantity::from(if settled { 100_u32 } else { 0 })
    );
    assert_eq!(bank.height(), if settled { 4 } else { 3 });
    // The receiver carries Prepare and Settle. Only the owner pays for the grant.
    let mut expected = Quantity::from(1_000_000_u32);
    for height in 3..=bank.height() {
        let block = bank.committed(height);
        let (_, output) = block.block().network_output_at(0).unwrap();
        let fee = output.result.nexus_fee_receipt().unwrap();
        fee.validate_for_network_input(block.block().network_entrypoint_at(0).unwrap(), height)
            .unwrap();
        assert_eq!(
            fee.debit_source,
            FeeDebitSource::Account(account(&receiver()))
        );
        assert_eq!(fee.fee_asset_id, fee_asset());
        let charge = Quantity::from(2_u64.checked_add(fee.schedule.gas_used).unwrap());
        assert_eq!(fee.fee_amount, charge);
        expected = expected.checked_sub(&charge).unwrap();
    }
    assert_eq!(balance(fee_asset(), account(&receiver())), expected);
}

#[test]
fn private_relay_uses_the_destination_address_profile_for_signed_genesis_only() {
    use crate::amx_relay::trust;
    use iroha_config::parameters::actual::AmxRelayRoute;
    use iroha_data_model::{
        account::address::{ChainDiscriminantGuard, chain_discriminant},
        transaction::{FeeChargeKind, FeeChargeLimit},
    };
    use sha2::{Digest as _, Sha256};

    let destination = chain_discriminant();
    let (_, bank) = roots();
    let bundle = bank.validated_genesis();
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("genesis.signed.nrt");
    std::fs::write(&path, bundle.canonical_wire()).unwrap();
    let route = AmxRelayRoute {
        network_id: bank.network_id(),
        chain_id: bank.state().chain_id_ref().clone(),
        scope: bank.root_scope(),
        authority: account(&receiver()),
        account_config: root.path().join("primary.toml"),
        recovery_account: Some((
            account(&KeyPair::from_seed(vec![0xCC; 32], Algorithm::Ed25519)),
            root.path().join("recovery.toml"),
        )),
        signed_genesis: path,
        signed_genesis_sha256: Sha256::digest(bundle.canonical_wire()).into(),
        genesis_public_key: bundle.public_key().clone(),
        fee_payment: FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                fee_asset(),
                500u32.into(),
            )],
            None,
        ),
    };
    let source = if destination == 369 { 753 } else { 369 };
    let _source = ChainDiscriminantGuard::enter(source);
    assert!(trust(&route, source).is_err());
    assert_eq!(
        trust(&route, destination).unwrap().instance(),
        bank.instance()
    );
    assert_eq!(chain_discriminant(), source);
    let mut wrong = route;
    wrong.genesis_public_key = receiver().public_key().clone();
    assert!(trust(&wrong, destination).is_err());
    assert_eq!(chain_discriminant(), source);
}

#[tokio::test]
async fn private_recovery_account_funds_settlement_while_prepare_custody_is_full() {
    use crate::amx_relay::{debit_approval, plan, recovery_instruction};
    use iroha_core::state::StorageReadOnly;
    use iroha_data_model::nexus::FeeDebitSource;

    let (global, [mut bank, _]) = paid_decision();
    let prepare = delivery(&global, 4, &bank);
    let settle = delivery(&global, 5, &bank);
    assert!(!recovery_instruction(prepare.instruction()));
    assert!(recovery_instruction(settle.instruction()));
    let mut ordinary = recovery_ledger(&bank, 1);
    ordinary.custody =
        PendingCustody::for_test_with_capacity(&ordinary.original, ordinary.authority.clone(), 1);
    // This independent funded fixture account has no Prepare grant.
    let recovery_key = KeyPair::from_seed(vec![0xCC; 32], Algorithm::Ed25519);
    let mut recovery = recovery_ledger(&bank, 1);
    recovery.authority = account(&recovery_key);
    recovery.custody =
        PendingCustody::for_test_with_capacity(&recovery.original, recovery.authority.clone(), 1);
    let admit =
        |ledger: &RelayLedger,
         intent: &iroha_core::query::native_receipts::NativeAmxRelayIntentV1| {
            let instruction = instruction_digest(intent.instruction()).unwrap();
            let id = plan(intent.descriptor(), instruction)
                .unwrap()
                .request_context_digest;
            let approval = debit_approval(intent.descriptor(), intent.instruction()).unwrap();
            ledger.begin_observation(id, instruction, approval, None, Observation::Admit)
        };
    drop(admit(&ordinary, &prepare).unwrap());
    let refused = admit(&ordinary, &settle).unwrap_err();
    assert!(matches!(
        refused.downcast_ref::<crate::amx_relay::CustodyError>(),
        Some(crate::amx_relay::CustodyError::Capacity)
    ));
    let _lease = admit(&recovery, &settle).unwrap();
    let balance = |bank: &CertifiedTestChain, id: &AccountId| {
        let asset =
            AssetId::with_scope(fee_asset(), id.clone(), AssetBalanceScope::Dataspace(FIRST));
        bank.state()
            .view()
            .world()
            .assets()
            .get(&asset)
            .unwrap()
            .as_ref()
            .clone()
    };
    let before = balance(&bank, &recovery.authority);
    let ordinary_before = balance(&bank, &ordinary.authority);
    let signed = bank.sign(&recovery_key, [settle.into_parts().1], 5_999);
    recovery.fee_payment = signed.fee_payment_intent().clone();
    let identity = TransactionIdentityV1 {
        signed_transaction_hash: *Hash::from(signed.hash()).as_ref(),
        entrypoint_hash: *Hash::from(signed.hash_as_entrypoint()).as_ref(),
    };
    recovery
        .check_signed(&signed.encode_wire_v1().unwrap(), &identity)
        .unwrap();
    recovery.select_carrier_identity(&identity).await.unwrap();
    assert_eq!(bank.commit_at(6_000, vec![signed]), vec![true]);
    let block = bank.committed(4);
    let (_, output) = block.block().network_output_at(0).unwrap();
    let fee = output.result.nexus_fee_receipt().unwrap();
    assert_eq!(
        fee.debit_source,
        FeeDebitSource::Account(recovery.authority.clone())
    );
    assert!(!fee.fee_amount.is_zero());
    assert_eq!(
        balance(&bank, &recovery.authority),
        before.checked_sub(&fee.fee_amount).unwrap()
    );
    assert_eq!(balance(&bank, &ordinary.authority), ordinary_before);
}

#[tokio::test]
async fn paid_settlement_reopens_under_single_slot_backpressure() {
    use crate::amx_relay::{CustodyError, debit_approval, plan};
    let (global, [mut first, mut second]) = paid_decision();
    assert_payment(&first, FIRST, false);
    assert_payment(&second, BANKS[1], false);
    let original = |height| {
        let intent = delivery(&global, height, &first);
        let digest = instruction_digest(intent.instruction()).unwrap();
        let id = plan(intent.descriptor(), digest)
            .unwrap()
            .request_context_digest;
        let approval = debit_approval(intent.descriptor(), intent.instruction()).unwrap();
        (id, digest, approval, intent.into_parts().1)
    };
    let (pending, prepare, approval, _) = original(4);
    assert!(approval.is_some());
    let (plan_id, settle, none, instruction) = original(5);
    assert!(none.is_none());
    let mut writer = recovery_ledger(&first, 1);
    writer.custody =
        PendingCustody::for_test_with_capacity(&writer.original, writer.authority.clone(), 1);
    let lease = writer
        .begin_observation(plan_id, settle, None, None, Observation::Admit)
        .unwrap();
    let signed = first.sign(&receiver(), [instruction], 5_999);
    writer.fee_payment = signed.fee_payment_intent().clone();
    let identity = |tx: &SignedTransaction| TransactionIdentityV1 {
        signed_transaction_hash: *Hash::from(tx.hash()).as_ref(),
        entrypoint_hash: *Hash::from(tx.hash_as_entrypoint()).as_ref(),
    };
    let id = identity(&signed);
    writer
        .check_signed(&signed.encode_wire_v1().unwrap(), &id)
        .unwrap();
    writer.select_carrier_identity(&id).await.unwrap();
    assert_eq!(first.commit_at(6_000, vec![signed]), vec![true]);
    // Interrupt after actual execution, before a single destination proof reaches the owner.
    drop(lease);
    let mut custody = writer.custody.reopen_for_test();
    drop(writer);

    // The other participant can finish while the first route's only slot is held.
    let other = delivery(&global, 5, &second);
    let signed = second.sign(&receiver(), [other.into_parts().1], 5_999);
    assert_eq!(second.commit_at(6_000, vec![signed]), vec![true]);
    assert_payment(&second, BANKS[1], true);

    let mut restored = CertifiedTestChain::start(private_config(&global, FIRST)).unwrap();
    restored.replay_from(&first).unwrap();
    assert_payment(&restored, FIRST, true);
    // The older Prepare was independently delivered. Re-observe it only after
    // the original Settle has authenticated and retired its own signed slot.
    for (height, key, instruction, consent) in [
        (4, plan_id, settle, None),
        (3, pending, prepare, approval.clone()),
    ] {
        let committed = restored.committed(height);
        let carrier = committed.block().external_transactions().next().unwrap();
        let expected = identity(carrier);
        if height == 4 {
            assert_eq!(expected, id);
        }
        for next in 1..=height {
            let mut ledger = recovery_ledger(&restored, 1);
            ledger.custody = custody;
            ledger.fee_payment = carrier.fee_payment_intent().clone();
            let reads = Arc::new(Mutex::new(Vec::new()));
            ledger.source = Arc::new(CarrierHistory {
                history: ledger.source,
                carrier: carrier.hash(),
                location: Location::Observed(Some(height)),
                reported_tip: restored.height(),
                reads: reads.clone(),
            });
            if height == 4 {
                let error = ledger
                    .begin_observation(pending, prepare, approval.clone(), None, Observation::Admit)
                    .unwrap_err();
                assert!(matches!(
                    error.downcast_ref::<CustodyError>(),
                    Some(CustodyError::Capacity)
                ));
                assert!(!ledger.has_pending(pending, prepare, None).unwrap());
            }
            let mode = if height == 3 && next == 1 {
                Observation::Admit
            } else {
                Observation::Reopen
            };
            let lease = ledger
                .begin_observation(key, instruction, consent.clone(), None, mode)
                .unwrap();
            let outcome = ledger.committed_outcome(&expected).await;
            assert_eq!(*reads.lock().unwrap(), [next], "{outcome:?}");
            assert_eq!(
                ledger.authorize_new_identity().await.unwrap_err().code,
                WorkflowErrorCode::EvidenceUnavailable
            );
            if next < height {
                assert!(
                    matches!(outcome, CommittedOutcome::ReadFailed { .. }),
                    "{outcome:?}"
                );
                assert!(ledger.finish_observation(&lease).await.is_err());
                assert!(ledger.has_pending(key, instruction, None).unwrap());
            } else {
                assert_eq!(
                    outcome,
                    CommittedOutcome::Applied {
                        block_height: Some(height)
                    }
                );
                ledger.finish_observation(&lease).await.unwrap();
                assert!(!ledger.has_pending(key, instruction, None).unwrap());
            }
            drop(lease);
            custody = ledger.custody.reopen_for_test();
        }
    }
    assert_payment(&restored, FIRST, true);
    assert_eq!(global.height(), 5);
}
