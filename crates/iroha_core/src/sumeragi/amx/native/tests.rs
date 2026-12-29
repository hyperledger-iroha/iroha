//! Paid native participants over independent signed roots, genuine record archives and replay.

use super::*;
use crate::{
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::Account,
    asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    isi::{
        Grant, InstructionBox, Mint, Register, Transfer, Unregister,
        sumeragi_amx::{BeginAmxV1, RegisterAmxDataspaceV1, RelayAmxPreparedV1},
    },
    nexus::{DataSpaceCatalog, DataSpaceMetadata, LaneCatalog, LaneConfig},
    sumeragi_amx::{AmxRecordKind, AmxTransactionV1, AmxTransferLegV1, AmxVoteV1},
    sumeragi_finality::authenticated_genesis,
};
use iroha_model_base::{chain::ChainId, domain::DomainId};
use iroha_primitives::numeric::{Numeric, Quantity};

const FIRST: DataSpaceId = DataSpaceId::new((1_u64 << 40) + 117);
const SECOND: DataSpaceId = DataSpaceId::new((1_u64 << 40) + 118);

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
    let gas = iroha_config::parameters::actual::Gas {
        tech_account_id: account(&config.genesis_key).to_string(),
        accepted_assets: vec![fee_asset().canonical_address()],
        units_per_gas: vec![iroha_config::parameters::actual::GasRate {
            asset: fee_asset().canonical_address(),
            units_per_gas: 1,
            twap_local_per_xor: Numeric::one(),
            liquidity: iroha_config::parameters::actual::GasLiquidity::Tier2,
            volatility: iroha_config::parameters::actual::GasVolatility::Stable,
        }],
    };
    config
        .genesis_parameters
        .extend(crate::pipeline_gas_policy::parameters_for_testing(gas));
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

struct Roots {
    global: CertifiedTestChain,
    participants: [CertifiedTestChain; 2],
}
impl Roots {
    fn new() -> Self {
        Self::new_with_optional_time_source(None)
    }

    fn new_with_time_source(time_source: &iroha_primitives::time::TimeSource) -> Self {
        Self::new_with_optional_time_source(Some(time_source))
    }

    fn new_with_optional_time_source(
        time_source: Option<&iroha_primitives::time::TimeSource>,
    ) -> Self {
        let start = |config| {
            let prepared = CertifiedTestChain::prepare(config).unwrap();
            if let Some(source) = time_source {
                CertifiedTestChain::from_prepared_with_time_source(prepared, source.clone())
            } else {
                CertifiedTestChain::from_prepared(prepared)
            }
            .unwrap()
        };
        Self::new_with_start(start)
    }
    fn new_with_start(mut start: impl FnMut(TestChainConfig) -> CertifiedTestChain) -> Self {
        let mut global = start(global_config());
        let first = global.sign(
            &global_config().genesis_key,
            [iroha_data_model::isi::Log::new(
                iroha_logger::Level::INFO,
                "authenticate native AMX global genesis".into(),
            )
            .into()],
            1_499,
        );
        assert_eq!(global.commit_at(1_500, vec![first]), vec![true]);
        let participants = [FIRST, SECOND].map(|id| start(private_config(&global, id)));
        assert_ne!(participants[0].network_id(), participants[1].network_id());
        assert!(
            !participants[0]
                .state()
                .ivm_execution_budget()
                .same_pool(&participants[1].state().ivm_execution_budget())
        );
        assert_ne!(
            participants[0].kura().store_root(),
            participants[1].kura().store_root()
        );
        let registrations = [FIRST, SECOND]
            .into_iter()
            .zip(&participants)
            .map(|(id, chain)| {
                RegisterAmxDataspaceV1 {
                    dataspace: id,
                    instance: chain.instance().0,
                    anchor: norito::encode_canonical(
                        &authenticated_genesis(chain.genesis())
                            .map(|genesis| genesis.into_parts().0)
                            .unwrap(),
                    )
                    .unwrap(),
                }
                .into()
            })
            .collect::<Vec<InstructionBox>>();
        let signed_payload = global.sign(&global_config().genesis_key, registrations, 1_999);
        assert_eq!(global.commit_at(2_000, vec![signed_payload]), vec![true]);
        Self {
            global,
            participants,
        }
    }
    fn transaction(&self, amount: u32, nonce: u8) -> AmxTransactionV1 {
        AmxTransactionV1 {
            legs: [FIRST, SECOND]
                .into_iter()
                .map(|id| AmxLegV1 {
                    dataspace: id,
                    payload: norito::encode_canonical(&AmxTransferLegV1 {
                        source: AssetId::with_scope(
                            principal(),
                            account(&payer()),
                            AssetBalanceScope::Dataspace(id),
                        ),
                        destination: account(&receiver()),
                        retail_assessment: None,
                        amount: amount.into(),
                    })
                    .unwrap(),
                })
                .collect(),
            deadline: self.global.height() + 20,
            // The original signed-genesis cadence bounds this exact intent; later handoffs
            // authenticate its historical decision rather than extending the deadline.
            expires_at_ms: self
                .global
                .committed(self.global.height())
                .block_time_ms()
                .checked_add(
                    iroha_data_model::sumeragi_amx::amx_max_time_window_ms(
                        self.global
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
            nonce: [nonce; 32],
        }
    }
    fn approval(
        &self,
        index: usize,
        transaction: &AmxTransactionV1,
    ) -> iroha_data_model::sumeragi_amx::AmxDebitApprovalV1 {
        let dataspace = [FIRST, SECOND][index];
        let transfer: AmxTransferLegV1 =
            norito::decode_canonical(&transaction.leg(dataspace).unwrap().payload).unwrap();
        iroha_data_model::sumeragi_amx::AmxDebitApprovalV1 {
            global_network: self.global.network_id(),
            participant_network: self.participants[index].network_id(),
            participant_instance: self.participants[index].instance().0,
            dataspace,
            transaction_id: transaction.id().unwrap(),
            debited_asset: transfer.source,
        }
    }
    // Real owner-signed work precedes the final Begin. A carrier signature alone is never consent.
    fn approve(
        &mut self,
        index: usize,
        transaction: &AmxTransactionV1,
        relay: AccountId,
        timestamp_ms: u64,
    ) {
        let approval = self.approval(index, transaction);
        assert_eq!(approval.debited_asset.account(), &account(&payer()));
        let chain = &mut self.participants[index];
        let timestamp_ms = timestamp_ms.max(chain.committed(chain.height()).block_time_ms() + 1);
        let signed = chain.sign(
            &payer(),
            [iroha_data_model::isi::Grant::account_permission(
                approval.permission().unwrap(),
                relay,
            )
            .into()],
            timestamp_ms - 1,
        );
        let outcomes = chain.commit_at(timestamp_ms, vec![signed]);
        assert_eq!(
            outcomes,
            vec![true],
            "actual debit owner grants the exact native AMX intent: {:?}",
            chain
                .committed(chain.height())
                .block()
                .network_output_at(0)
                .map(|(_, output)| &output.result)
        );
    }
    fn approve_all(&mut self, transaction: &AmxTransactionV1) {
        for index in 0..2 {
            self.approve(index, transaction, account(&payer()), 2_500);
        }
    }
    fn begin(
        &mut self,
        transaction: &AmxTransactionV1,
    ) -> iroha_data_model::sumeragi_amx::AllocatedAmxRecordProofV1 {
        self.approve_all(transaction);
        let time = 3_000.max(self.global.committed(self.global.height()).block_time_ms() + 1);
        let signed_payload = self.global.sign(
            &global_config().genesis_key,
            [BeginAmxV1 {
                transaction: transaction.clone(),
            }
            .into()],
            time - 1,
        );
        assert_eq!(
            self.global.commit_at(time, vec![signed_payload]),
            vec![true]
        );
        super::super::amx_record_proof(
            &self.global.state().view(),
            self.global.height(),
            AmxRecordKind::Begin,
            transaction.id().unwrap(),
        )
        .complete()
        .unwrap()
        .unwrap()
    }
    fn prepare(
        &mut self,
        index: usize,
        transaction: &AmxTransactionV1,
        begin: &iroha_data_model::sumeragi_amx::AllocatedAmxRecordProofV1,
    ) -> iroha_data_model::sumeragi_amx::AllocatedAmxRecordProofV1 {
        self.prepare_at(index, transaction, begin, 4_000)
    }
    fn prepare_at(
        &mut self,
        index: usize,
        transaction: &AmxTransactionV1,
        begin: &iroha_data_model::sumeragi_amx::AllocatedAmxRecordProofV1,
        timestamp_ms: u64,
    ) -> iroha_data_model::sumeragi_amx::AllocatedAmxRecordProofV1 {
        let id = [FIRST, SECOND][index];
        let chain = &mut self.participants[index];
        let signed_payload = chain.sign(
            &payer(),
            [begin
                .try_copy(&self.global.state().ivm_execution_budget())
                .unwrap()
                .into_prepare(id, transaction)
                .complete(&self.global.state().ivm_execution_budget())
                .unwrap()],
            timestamp_ms.checked_sub(1).unwrap(),
        );
        assert_eq!(
            chain.commit_at(timestamp_ms, vec![signed_payload]),
            vec![true]
        );
        let proof = super::super::amx_record_proof(
            &chain.state().view(),
            chain.height(),
            AmxRecordKind::Prepared,
            transaction.id().unwrap(),
        )
        .complete()
        .unwrap()
        .unwrap();
        assert!(
            !proof.canonical().block.commit_qc.is_empty(),
            "original signed certificate"
        );
        proof
    }
    fn decide(
        &mut self,
        proofs: impl IntoIterator<Item = iroha_data_model::sumeragi_amx::AllocatedAmxRecordProofV1>,
        tx: [u8; 32],
    ) -> iroha_data_model::sumeragi_amx::AllocatedAmxRecordProofV1 {
        let signed_payload = self.global.sign(
            &global_config().genesis_key,
            proofs.into_iter().map(|proof| {
                let AmxRecordV1::Prepared(record) = &proof.canonical().record else {
                    panic!("original participant Prepared proof");
                };
                let index = [FIRST, SECOND]
                    .iter()
                    .position(|id| *id == record.participant)
                    .unwrap();
                proof
                    .into_relay()
                    .complete(&self.participants[index].state().ivm_execution_budget())
                    .unwrap()
            }),
            4_999,
        );
        assert_eq!(
            self.global.commit_at(5_000, vec![signed_payload]),
            vec![true]
        );
        super::super::amx_record_proof(
            &self.global.state().view(),
            self.global.height(),
            AmxRecordKind::Decision,
            tx,
        )
        .complete()
        .unwrap()
        .unwrap()
    }
}

fn balance(
    chain: &CertifiedTestChain,
    id: DataSpaceId,
    definition: AssetDefinitionId,
    owner: AccountId,
) -> Quantity {
    chain
        .state()
        .view()
        .world()
        .assets()
        .get(&AssetId::with_scope(
            definition,
            owner,
            AssetBalanceScope::Dataspace(id),
        ))
        .map_or_else(Quantity::zero, |value| value.as_ref().clone())
}
fn native(chain: &CertifiedTestChain) -> NativeAmxParticipantStateV1 {
    chain
        .state()
        .view()
        .world()
        .sumeragi_amx_participant()
        .canonical()
        .unwrap()
        .clone()
}

#[inline(never)]
fn check_paid_effects_at_original_pool_capacity(chain: &CertifiedTestChain) {
    // The actual signed Prepare left this authenticated escrow in its original State pool.
    let view = chain.state().view();
    let owner = view.world().sumeragi_amx_participant();
    let budget = chain.state().ivm_execution_budget();
    assert!(owner.is_authenticated());
    assert!(owner.belongs_to(&budget));
    let original = owner.canonical().unwrap();
    assert_eq!(original.escrows.len(), 1);
    let record = &original.escrows[0];
    assert_eq!(record.leg.amount, Quantity::from(100_u32));
    let pointer = std::ptr::from_ref(&record.leg);
    let frame = norito::encode_canonical(&record.leg).unwrap();
    let expected: [u8; 32] =
        iroha_crypto::Hash::new_from_chunks(&[b"iroha:native-amx-transfer:v1", &[0], &frame])
            .into();
    let reader = owner.clone();
    assert!(std::ptr::eq(reader.canonical().unwrap(), original));
    let retained = budget.reserved_bytes();
    let limit = budget.limit_bytes();
    budget.set_limit_bytes(retained);
    let actual = iroha_data_model::sumeragi_amx::native_transfer_effects_hash(&record.leg);
    budget.set_limit_bytes(limit);
    assert_eq!(actual.unwrap(), expected);
    assert_eq!(expected, record.effects_hash);
    assert_eq!(budget.reserved_bytes(), retained);
    assert_eq!(
        std::ptr::from_ref(&reader.canonical().unwrap().escrows[0].leg),
        pointer
    );
    drop(reader);
    assert_eq!(budget.reserved_bytes(), retained);
}

#[test]
fn native_amx_paid_commit_survives_certified_restart_and_rejects_bypass() {
    // Keep fixture State generations in the exact pool baseline; unrelated epoch
    // reclamation must not appear to refund this operation's original custody.
    let retirement_pin = crossbeam_epoch::pin();
    let mut roots = Roots::new();
    let transaction = roots.transaction(100, 1);
    let begin = roots.begin(&transaction);
    // HC95: a valid foreign Begin never authorizes a different signed debit source.
    let thief = roots.participants[0].sign(
        &receiver(),
        [PrepareAmxV1 {
            dataspace: FIRST,
            transaction: transaction.clone(),
            begin: begin.canonical().clone(),
        }
        .into()],
        3_500,
    );
    assert_eq!(
        roots.participants[0].commit_at(3_600, vec![thief]),
        vec![false]
    );
    assert_eq!(
        balance(
            &roots.participants[0],
            FIRST,
            principal(),
            account(&payer())
        ),
        1_000_u32.into()
    );
    assert!(native(&roots.participants[0]).escrows.is_empty());
    let first = roots.prepare(0, &transaction, &begin);
    let second = roots.prepare(1, &transaction, &begin);
    // The original owner grants are real committed work. Capture each actual Prepare
    // height and proof now, before relay consumes its admitted source.
    let prepared_heights = roots
        .participants
        .each_ref()
        .map(CertifiedTestChain::height);
    let prepared_proofs =
        [&first, &second].map(|proof| norito::encode_canonical(proof.canonical()).unwrap());
    for (id, chain) in [FIRST, SECOND].into_iter().zip(&roots.participants) {
        let native = native(chain);
        assert_eq!(
            balance(chain, id, principal(), account(&payer())),
            900_u32.into()
        );
        assert_eq!(
            balance(chain, id, principal(), native.custody),
            100_u32.into()
        );
        assert_eq!(
            balance(chain, id, principal(), account(&receiver())),
            Quantity::zero()
        );
        assert!(
            balance(chain, id, fee_asset(), account(&payer())) < 1_000_000_u32.into(),
            "actual positive private fee debit"
        );
        check_paid_effects_at_original_pool_capacity(chain);
    }
    drop(retirement_pin);
    let custody = native(&roots.participants[0]).custody;
    let bypass = roots.participants[0].sign(
        &payer(),
        [Transfer::asset_quantity(
            AssetId::with_scope(
                principal(),
                custody.clone(),
                AssetBalanceScope::Dataspace(FIRST),
            ),
            100_u32,
            account(&receiver()),
        )
        .into()],
        4_199,
    );
    assert_eq!(
        roots.participants[0].commit_at(4_200, vec![bypass]),
        vec![false]
    );
    let remove = roots.participants[0].sign(
        &global_config().genesis_key,
        [Unregister::account(custody).into()],
        4_299,
    );
    assert_eq!(
        roots.participants[0].commit_at(4_300, vec![remove]),
        vec![false]
    );
    for instruction in [
        Unregister::account(account(&receiver())).into(),
        Unregister::asset_definition(principal()).into(),
        Unregister::domain(DomainId::try_new("amx", "private-amx").unwrap()).into(),
    ] {
        let signed_payload =
            roots.participants[0].sign(&global_config().genesis_key, [instruction], 4_399);
        assert_eq!(
            roots.participants[0].commit_at(4_400, vec![signed_payload]),
            vec![false],
            "original pending parties and monetary definitions cannot be retired"
        );
    }
    let decision = roots.decide([first, second], transaction.id().unwrap());
    assert!(
        matches!(decision.canonical().record,AmxRecordV1::Decision(value) if value.outcome==AmxOutcomeV1::Commit)
    );
    // Deliberately malformed ordinary DTO fixture, separately owned from the immutable
    // funded source. It grants no funding/authority and must be rejected by the real host.
    let mut forged = decision.canonical().clone();
    if let AmxRecordV1::Decision(value) = &mut forged.record {
        value.outcome = AmxOutcomeV1::Abort;
    }
    let counterfeit = roots.participants[0].sign(
        &payer(),
        [SettleAmxV1 {
            dataspace: FIRST,
            decision: forged,
        }
        .into()],
        5_099,
    );
    assert_eq!(
        roots.participants[0].commit_at(5_100, vec![counterfeit]),
        vec![false]
    );
    assert!(native(&roots.participants[0]).escrows[0].settled.is_none());
    for (id, chain) in [FIRST, SECOND].into_iter().zip(&mut roots.participants) {
        let signed_payload = chain.sign(
            &payer(),
            [decision
                .try_copy(&roots.global.state().ivm_execution_budget())
                .unwrap()
                .into_settle(id)
                .complete(&roots.global.state().ivm_execution_budget())
                .unwrap()],
            5_999,
        );
        assert_eq!(chain.commit_at(6_000, vec![signed_payload]), vec![true]);
        let native = native(chain);
        assert_eq!(native.escrows[0].settled, Some(AmxOutcomeV1::Commit));
        assert_eq!(
            balance(chain, id, principal(), native.custody),
            Quantity::zero()
        );
        assert_eq!(
            balance(chain, id, principal(), account(&receiver())),
            100_u32.into()
        );
        let repeated = chain.sign(
            &payer(),
            [decision
                .try_copy(&roots.global.state().ivm_execution_budget())
                .unwrap()
                .into_settle(id)
                .complete(&roots.global.state().ivm_execution_budget())
                .unwrap()],
            6_099,
        );
        assert_eq!(chain.commit_at(6_100, vec![repeated]), vec![false]);
    }
    for (index, (id, source)) in [FIRST, SECOND]
        .into_iter()
        .zip(&roots.participants)
        .enumerate()
    {
        let mut restored = CertifiedTestChain::start(private_config(&roots.global, id)).unwrap();
        restored.replay_from(source).unwrap();
        assert_eq!(native(&restored), native(source));
        assert_eq!(
            balance(&restored, id, principal(), account(&payer())),
            900_u32.into()
        );
        assert_eq!(
            balance(&restored, id, principal(), account(&receiver())),
            100_u32.into()
        );
        assert_eq!(
            balance(&restored, id, fee_asset(), account(&payer())),
            balance(source, id, fee_asset(), account(&payer()))
        );
        let proof = super::super::amx_record_proof(
            &restored.state().view(),
            prepared_heights[index],
            AmxRecordKind::Prepared,
            transaction.id().unwrap(),
        )
        .complete()
        .unwrap()
        .expect("each original Prepare archive survives all subsequent work and replay");
        assert_eq!(
            norito::encode_canonical(proof.canonical()).unwrap(),
            prepared_proofs[index],
            "restoration retains the exact original Prepare certificate, result and witness"
        );
        assert!(
            super::super::amx_record_proof(
                &restored.state().view(),
                prepared_heights[index] - 1,
                AmxRecordKind::Prepared,
                transaction.id().unwrap(),
            )
            .complete()
            .unwrap()
            .is_none(),
            "the preceding owner grant or rejected debit cannot stand in for Prepare"
        );
    }
}

fn roots_with_holding_limits() -> Roots {
    use iroha_data_model::isi::SetAssetHoldingLimit;

    Roots::new_with_start(|mut config| {
        if let SumeragiRootScope::Dataspace { dataspace_id, .. } = config.root_scope {
            let destination = AssetId::with_scope(
                principal(),
                account(&receiver()),
                AssetBalanceScope::Dataspace(dataspace_id),
            );
            // Both banks begin with exactly enough room for the proposed delivery.
            config
                .genesis_instructions
                .push(Mint::asset_quantity(200_u32, destination).into());
            for (owner, limit) in [(payer(), 1_000_u32), (receiver(), 300)] {
                config.genesis_instructions.push(
                    SetAssetHoldingLimit::new(account(&owner), principal(), Some(limit.into()))
                        .into(),
                );
            }
        }
        CertifiedTestChain::start(config).unwrap()
    })
}

fn assert_principal_balances(world: &impl WorldReadOnly, id: DataSpaceId, expected: [u32; 3]) {
    let custody = world
        .sumeragi_amx_participant()
        .canonical()
        .unwrap()
        .custody
        .clone();
    let owners = [account(&payer()), account(&receiver()), custody];
    assert_eq!(
        owners.map(|owner| {
            let asset = AssetId::with_scope(principal(), owner, AssetBalanceScope::Dataspace(id));
            world
                .assets()
                .get(&asset)
                .map_or_else(Quantity::zero, |value| value.as_ref().clone())
        }),
        expected.map(Quantity::from),
        "payer, receiver and custody balances on {id:?}"
    );
    assert_eq!(expected.into_iter().sum::<u32>(), 1_200);
}

fn assert_reserved_capacity(chain: &mut CertifiedTestChain) {
    let asset = |key: &KeyPair| {
        AssetId::with_scope(
            principal(),
            account(key),
            AssetBalanceScope::Dataspace(FIRST),
        )
    };
    let mut time = 4_100;
    for (from, to) in [(payer(), receiver()), (receiver(), payer())] {
        for (signer, instruction) in [
            (
                &from,
                Transfer::asset_quantity(asset(&from), 1_u32, account(&to)).into(),
            ),
            (
                &global_config().genesis_key,
                Mint::asset_quantity(1_u32, asset(&to)).into(),
            ),
        ] {
            let signed = chain.sign(signer, [instruction], time - 1);
            assert_eq!(
                chain.commit_at(time, vec![signed]),
                vec![false],
                "pending Yes must reserve delivery and refund capacity"
            );
            assert_principal_balances(chain.state().view().world(), FIRST, [900, 200, 100]);
            assert!(native(chain).escrows[0].settled.is_none());
            time += 100;
        }
    }
}

fn check_tighter_limit(
    chain: &CertifiedTestChain,
    settle: &InstructionBox,
    outcome: AmxOutcomeV1,
    balances: [u32; 3],
) {
    use iroha_data_model::{
        ValidationFail,
        block::BlockHeader,
        isi::{
            SetAssetHoldingLimit,
            error::{AssetTransferAdmissionError, InstructionExecutionError},
        },
    };

    // The private root does not route ordinary control edits. Exercise the definition
    // owner's actual handler in a disposable overlay on the original certified Yes.
    let mut block = chain.state().block(BlockHeader::new(
        std::num::NonZeroU64::new(chain.height() + 1).unwrap(),
        Some(chain.committed(chain.height()).block().hash()),
        None,
        6_000,
        0,
    ));
    let mut tx =
        block.transaction_for_fastpq_testing(iroha_crypto::Hash::new(b"amx-tighter-limit"));
    tx.current_dataspace_id = Some(FIRST);
    tx.world.current_dataspace_id = Some(FIRST);
    let (payee, limit) = match outcome {
        AmxOutcomeV1::Commit => (receiver(), 200_u32),
        AmxOutcomeV1::Abort => (payer(), 900_u32),
    };
    let owner = tx
        .world
        .asset_definition(&principal())
        .unwrap()
        .owned_by()
        .clone();
    SetAssetHoldingLimit::new(account(&payee), principal(), Some(limit.into()))
        .execute(&owner, &mut tx)
        .unwrap();
    assert_principal_balances(tx.world(), FIRST, [900, 200, 100]);
    let delivery =
        tx.world
            .executor
            .clone()
            .execute_instruction(&mut tx, &account(&payer()), settle);
    assert!(
        !matches!(
            &delivery,
            Err(ValidationFail::InstructionFailed(
                InstructionExecutionError::AssetTransferAdmission(
                    AssetTransferAdmissionError::HoldingLimitExceeded(_)
                )
            ))
        ),
        "a tighter holding limit cannot veto an original certified settlement"
    );
    delivery.expect("the independently certified settlement must execute");
    assert_principal_balances(tx.world(), FIRST, balances);
    assert_eq!(
        tx.world
            .sumeragi_amx_participant()
            .canonical()
            .unwrap()
            .escrows[0]
            .settled,
        Some(outcome)
    );
}

fn settle_once_and_retry(
    chain: &mut CertifiedTestChain,
    id: DataSpaceId,
    global: &CertifiedTestChain,
    decision: &iroha_data_model::sumeragi_amx::AllocatedAmxRecordProofV1,
    balances: [u32; 3],
) {
    let AmxRecordV1::Decision(record) = &decision.canonical().record else {
        panic!("expected a certified decision");
    };
    let budget = global.state().ivm_execution_budget();
    for (time, admitted) in [(6_000, true), (6_100, false)] {
        let settle = decision
            .try_copy(&budget)
            .unwrap()
            .into_settle(id)
            .complete(&budget)
            .unwrap();
        if id == FIRST && admitted {
            check_tighter_limit(chain, &settle, record.outcome, balances);
            assert_principal_balances(chain.state().view().world(), id, [900, 200, 100]);
        }
        let signed = chain.sign(&payer(), [settle], time - 1);
        assert_eq!(chain.commit_at(time, vec![signed]), vec![admitted]);
        let state = native(chain);
        assert_eq!(state.escrows.len(), 1);
        assert_eq!(state.escrows[0].tx, record.tx);
        assert_eq!(state.escrows[0].settled, Some(record.outcome));
        assert_principal_balances(chain.state().view().world(), id, balances);
    }
}

#[test]
fn native_amx_certified_commit_reserves_receiver_capacity_and_survives_tighter_limit() {
    let mut roots = roots_with_holding_limits();
    let transaction = roots.transaction(100, 0x78);
    let begin = roots.begin(&transaction);
    let first = roots.prepare(0, &transaction, &begin);
    let second = roots.prepare(1, &transaction, &begin);
    for (id, chain) in [FIRST, SECOND].into_iter().zip(&roots.participants) {
        assert_principal_balances(chain.state().view().world(), id, [900, 200, 100]);
    }
    assert_reserved_capacity(&mut roots.participants[0]);
    let competing = roots.transaction(1, 0x7A);
    let competing_begin = roots.begin(&competing);
    let refused = roots.prepare_at(0, &competing, &competing_begin, 4_600);
    assert!(matches!(
        refused.canonical().record,
        AmxRecordV1::Prepared(record) if record.vote == AmxVoteV1::No
    ));
    assert_eq!(native(&roots.participants[0]).escrows.len(), 1);
    assert_principal_balances(
        roots.participants[0].state().view().world(),
        FIRST,
        [900, 200, 100],
    );
    let decision = roots.decide([first, second], transaction.id().unwrap());
    assert!(matches!(
        decision.canonical().record,
        AmxRecordV1::Decision(record) if record.outcome == AmxOutcomeV1::Commit
    ));
    // Probe the tighter limit before the other leg can fail on a double-counted
    // reservation. A refusal at the other bank cannot establish this control.
    settle_once_and_retry(
        &mut roots.participants[0],
        FIRST,
        &roots.global,
        &decision,
        [900, 300, 0],
    );
    settle_once_and_retry(
        &mut roots.participants[1],
        SECOND,
        &roots.global,
        &decision,
        [900, 300, 0],
    );
}

#[test]
fn native_amx_full_receiver_votes_no_and_certified_abort_reserves_refund_capacity() {
    let mut roots = roots_with_holding_limits();
    let transaction = roots.transaction(100, 0x79);
    let begin = roots.begin(&transaction);
    let chain = &mut roots.participants[1];
    let source = AssetId::with_scope(
        principal(),
        account(&payer()),
        AssetBalanceScope::Dataspace(SECOND),
    );
    let transfer = chain.sign(
        &payer(),
        [Transfer::asset_quantity(source, 100_u32, account(&receiver())).into()],
        3_499,
    );
    assert_eq!(chain.commit_at(3_500, vec![transfer]), vec![true]);
    assert_principal_balances(chain.state().view().world(), SECOND, [900, 300, 0]);
    let first = roots.prepare(0, &transaction, &begin);
    let second = roots.prepare(1, &transaction, &begin);
    assert!(
        matches!(
            second.canonical().record,
            AmxRecordV1::Prepared(record) if record.vote == AmxVoteV1::No
        ),
        "a full receiver must refuse the leg before escrow"
    );
    assert!(native(&roots.participants[1]).escrows.is_empty());
    assert_principal_balances(
        roots.participants[1].state().view().world(),
        SECOND,
        [900, 300, 0],
    );
    assert_reserved_capacity(&mut roots.participants[0]);
    let decision = roots.decide([first, second], transaction.id().unwrap());
    assert!(matches!(
        decision.canonical().record,
        AmxRecordV1::Decision(record) if record.outcome == AmxOutcomeV1::Abort
    ));
    settle_once_and_retry(
        &mut roots.participants[0],
        FIRST,
        &roots.global,
        &decision,
        [1_000, 200, 0],
    );
    assert_principal_balances(
        roots.participants[1].state().view().world(),
        SECOND,
        [900, 300, 0],
    );
}

#[test]
fn native_amx_certified_abort_returns_yes_escrow_and_held_decision_never_debits() {
    let mut roots = Roots::new();
    let mut transaction = roots.transaction(100, 2);
    let second: AmxTransferLegV1 = norito::decode_canonical(&transaction.legs[1].payload).unwrap();
    transaction.legs[1].payload = norito::encode_canonical(&AmxTransferLegV1 {
        amount: 2_000_u32.into(),
        ..second
    })
    .unwrap();
    let begin = roots.begin(&transaction);
    let first = roots.prepare(0, &transaction, &begin);
    let second = roots.prepare(1, &transaction, &begin);
    assert!(
        matches!(second.canonical().record,AmxRecordV1::Prepared(value) if value.vote==AmxVoteV1::No)
    );
    assert!(native(&roots.participants[1]).escrows.is_empty());
    let decision = roots.decide([first, second], transaction.id().unwrap());
    assert!(
        matches!(decision.canonical().record,AmxRecordV1::Decision(value) if value.outcome==AmxOutcomeV1::Abort)
    );
    let budget = roots.global.state().ivm_execution_budget();
    let settle = decision
        .try_copy(&budget)
        .unwrap()
        .into_settle(FIRST)
        .complete(&budget)
        .unwrap();
    assert!(settle.amx_proof_admitted_to(&budget));
    let signed_payload = roots.participants[0].sign(&payer(), [settle], 5_999);
    assert_eq!(
        roots.participants[0].commit_at(6_000, vec![signed_payload]),
        vec![true]
    );
    assert_eq!(
        balance(
            &roots.participants[0],
            FIRST,
            principal(),
            account(&payer())
        ),
        1_000_u32.into()
    );
    assert_eq!(
        native(&roots.participants[0]).escrows[0].settled,
        Some(AmxOutcomeV1::Abort)
    );
    // A separately authenticated root holds the decision before its first Prepare.
    let mut fresh = CertifiedTestChain::start(private_config(&roots.global, FIRST)).unwrap();
    let signed_payload = fresh.sign(
        &payer(),
        [decision
            .into_settle(FIRST)
            .complete(&roots.global.state().ivm_execution_budget())
            .unwrap()],
        6_999,
    );
    assert_eq!(fresh.commit_at(7_000, vec![signed_payload]), vec![true]);
    // This fresh root has not received the original participants' owner-signed approvals.
    let transfer: AmxTransferLegV1 =
        norito::decode_canonical(&transaction.leg(FIRST).unwrap().payload).unwrap();
    let approval = iroha_data_model::sumeragi_amx::AmxDebitApprovalV1 {
        global_network: roots.global.network_id(),
        participant_network: fresh.network_id(),
        participant_instance: fresh.instance().0,
        dataspace: FIRST,
        transaction_id: transaction.id().unwrap(),
        debited_asset: transfer.source,
    };
    assert_eq!(approval.debited_asset.account(), &account(&payer()));
    let signed_approval = fresh.sign(
        &payer(),
        [Grant::account_permission(approval.permission().unwrap(), account(&payer())).into()],
        7_499,
    );
    assert_eq!(
        fresh.commit_at(7_500, vec![signed_approval]),
        vec![true],
        "fresh-root debit owner grants the exact native AMX intent: {:?}",
        fresh
            .committed(fresh.height())
            .block()
            .network_output_at(0)
            .map(|(_, output)| &output.result)
    );
    let prepare = begin
        .into_prepare(FIRST, &transaction)
        .complete(&budget)
        .unwrap();
    assert!(prepare.amx_proof_admitted_to(&budget));
    let signed_payload = fresh.sign(&payer(), [prepare], 7_999);
    assert_eq!(
        fresh.commit_at(8_000, vec![signed_payload]),
        vec![true],
        "approved Prepare must observe the held Abort without debiting: {:?}",
        fresh
            .committed(fresh.height())
            .block()
            .network_output_at(0)
            .map(|(_, output)| &output.result)
    );
    assert!(native(&fresh).escrows.is_empty());
    assert_eq!(
        native(&fresh)
            .participant
            .entry(&transaction.id().unwrap())
            .unwrap()
            .vote,
        AmxVoteV1::No
    );
    assert_eq!(
        balance(&fresh, FIRST, principal(), account(&payer())),
        1_000_u32.into()
    );
}

#[test]
fn native_amx_pruning_retires_only_closed_records_and_preserves_late_delivery() {
    let mut roots = Roots::new();
    let mut first = roots.transaction(100, 0x71);
    first.deadline = roots.global.height() + 2;
    let tx = first.id().unwrap();
    let begin = roots.begin(&first);
    let votes = [0, 1].map(|index| roots.prepare(index, &first, &begin));
    let decision = roots.decide(votes, tx);
    assert_eq!(roots.global.height(), first.deadline);
    let budget = roots.global.state().ivm_execution_budget();
    let delivery = |id| {
        decision
            .try_copy(&budget)
            .unwrap()
            .into_settle(id)
            .complete(&budget)
            .unwrap()
    };
    // Both banks hold the same decision. Only FIRST sees it before the
    // next certified Begin advances their authenticated Global heights.
    let bank = &mut roots.participants[0];
    let signed = bank.sign(&payer(), [delivery(FIRST)], 5_099);
    assert_eq!(bank.commit_at(5_100, vec![signed]), vec![true]);
    let closed = native(bank);
    assert_eq!(closed.escrows[0].settled, Some(AmxOutcomeV1::Commit));
    let mut orphan = closed.clone();
    orphan.participant.prepared.clear();
    assert!(orphan.validate().is_err());
    assert!(RetainedNativeAmx::admit(&orphan, &bank.state().ivm_execution_budget()).is_err());
    let next = roots.transaction(25, 0x72);
    let second_tx = next.id().unwrap();
    let later = roots.begin(&next);
    assert!(roots.global.height() > first.deadline);
    for index in 0..2 {
        let id = [FIRST, SECOND][index];
        let instruction = later
            .try_copy(&budget)
            .unwrap()
            .into_prepare(id, &next)
            .complete(&budget)
            .unwrap();
        let bank = &mut roots.participants[index];
        let signed = bank.sign(&payer(), [instruction], 5_999);
        assert_eq!(
            bank.commit_at(6_000, vec![signed]),
            vec![true],
            "authenticated pruning must reclaim a closed monetary record with its vote"
        );
        let current = native(bank);
        assert_eq!(current.escrows.len(), 1 + index);
        assert_eq!(current.participant.entry(&tx).is_some(), index == 1);
        assert!(current.escrows.iter().all(|entry| entry.settled.is_none()));
        let mut restored = CertifiedTestChain::start(private_config(&roots.global, id)).unwrap();
        restored.replay_from(bank).unwrap();
        assert_eq!(native(&restored), current);
        if index == 1 {
            assert_eq!(
                balance(&restored, id, principal(), current.custody),
                125_u32.into()
            );
            let signed = restored.sign(&payer(), [delivery(id)], 6_099);
            assert_eq!(restored.commit_at(6_100, vec![signed]), vec![true]);
        }
        let final_state = native(&restored);
        assert_eq!(final_state.escrows.len(), 1);
        assert_eq!(final_state.escrows[0].tx, second_tx);
        assert!(final_state.participant.entry(&tx).is_none());
        assert_eq!(
            balance(&restored, id, principal(), final_state.custody),
            25_u32.into()
        );
        assert_eq!(
            balance(&restored, id, principal(), account(&receiver())),
            100_u32.into()
        );
        assert_eq!(
            balance(&restored, id, principal(), account(&payer())),
            875_u32.into()
        );
    }
}

#[test]
fn native_amx_full_tables_reuse_the_exact_original_graph_budget() {
    use iroha_data_model::sumeragi_amx::{
        AmxDecisionV1, AmxHeldDecisionV1, AmxPreparedEntryV1, MAX_AMX_PENDING,
    };

    let _retirement_pin = crossbeam_epoch::pin();
    let roots = Roots::new();
    let mut source = native(&roots.participants[0]);
    let budget = roots.participants[0].state().ivm_execution_budget();
    let limit = budget.limit_bytes();
    let retained = budget.reserved_bytes();
    source.participant.global_height = 3;
    for index in 0..MAX_AMX_PENDING {
        let mut tx = [0; 32];
        tx[1..5].copy_from_slice(&u32::try_from(index).unwrap().to_be_bytes());
        source.participant.prepared.push(AmxPreparedEntryV1 {
            tx,
            begun_at: 2,
            begun_time_ms: 1,
            deadline: 3,
            expires_at_ms: 2,
            vote: AmxVoteV1::No,
            settled: None,
        });
        tx[0] = 1;
        source.participant.held.push(AmxHeldDecisionV1 {
            decision: AmxDecisionV1 {
                tx,
                outcome: AmxOutcomeV1::Abort,
            },
            height: 3,
        });
    }
    let original = Candidate::copy(&source, &budget, 0, 0, None, None).unwrap();
    let full = budget.reserved_bytes();
    drop(original);
    assert_eq!(budget.reserved_bytes(), retained);
    budget.set_limit_bytes(full);
    for (prepare, hold) in [(1, 0), (0, 1)] {
        let next = Candidate::copy(&source, &budget, prepare, hold, None, None).unwrap();
        assert_eq!(next.value.as_ref(), Some(&source));
        assert_eq!(budget.reserved_bytes(), full);
        drop(next);
        assert_eq!(budget.reserved_bytes(), retained);
    }
    budget.set_limit_bytes(limit);
}

#[test]
fn native_amx_original_graph_refusal_preserves_committed_owner_and_exact_retry_capacity() {
    // Keep fixture State generations in the exact pool baseline; unrelated epoch
    // reclamation must not appear to refund this operation's original custody.
    let _retirement_pin = crossbeam_epoch::pin();
    let roots = Roots::new();
    let source = native(&roots.participants[0]);
    let budget = roots.participants[0].state().ivm_execution_budget();
    let limit = budget.limit_bytes();
    let retained = budget.reserved_bytes();
    let owner = RetainedNativeAmx::admit(&source, &budget).unwrap();
    let copied = &owner.canonical().unwrap().participant.global.current;
    assert_eq!(copied, &source.participant.global.current);
    assert_eq!(
        copied.generation().generation_id().unwrap(),
        copied.authorization.authority_id,
        "the retained sole BLS roster preserves its exact authorized generation"
    );
    assert!(
        !owner.is_authenticated(),
        "admitting an exact graph does not authenticate its history"
    );
    assert_eq!(
        norito::encode_canonical(&owner).unwrap(),
        norito::encode_canonical(&Some(source.clone())).unwrap(),
        "borrowed funded graph keeps the owned Option wire"
    );
    assert_eq!(
        norito::encode_canonical(&RetainedNativeAmx::default()).unwrap(),
        norito::encode_canonical(&None::<NativeAmxParticipantStateV1>).unwrap()
    );
    drop(owner);
    assert_eq!(budget.reserved_bytes(), retained);
    budget.set_limit_bytes(retained);
    assert!(matches!(
        Candidate::copy(&source, &budget, 1, 0, None, None),
        Err(GraphError::Admission(_))
    ));
    assert_eq!(budget.reserved_bytes(), retained);
    assert_eq!(native(&roots.participants[0]), source);
    for mutation in 0..6 {
        let mut malformed = source.clone();
        let current = &mut malformed.participant.global.current;
        match mutation {
            0 => current.authorization.authority_generation += 1,
            1 => current.authorization.authority_id[0] ^= 1,
            2 => current.committee.swap(0, 1),
            3 => current.committee[0].proof_of_possession[0] ^= 1,
            4 => current.network_id = roots.participants[0].network_id(),
            5 => current.leader_seed = [0; 32],
            _ => unreachable!(),
        }
        assert!(matches!(
            RetainedNativeAmx::admit(&malformed, &budget),
            Err(GraphError::Invalid(_))
        ));
        assert_eq!(
            budget.reserved_bytes(),
            retained,
            "malformed epoch mutation {mutation} is rejected before the occupied pool is charged"
        );
        assert_eq!(native(&roots.participants[0]), source);
    }
    budget.set_limit_bytes(limit);
    let candidate = Candidate::copy(&source, &budget, 1, 0, None, None).unwrap();
    assert!(budget.reserved_bytes() > retained);
    assert_eq!(
        candidate.value.as_ref().unwrap().participant.global.current,
        source.participant.global.current
    );
    drop(candidate);
    assert_eq!(budget.reserved_bytes(), retained);
}

#[test]
fn native_amx_decision_context_archive_keeps_original_pool_custody_through_copy_and_refusal() {
    use iroha_data_model::sumeragi::epoch::{
        BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, ValidatorEpochContextV1,
        ValidatorEpochDecisionV1,
    };

    // Synthetic successor bodies exercise graph admission only. Admission must
    // never authenticate these bodies; signed sequential handoffs are tested by
    // the participant protocol and the native handoff execution controls.
    fn successor(previous: &ValidatorEpochContextV1) -> ValidatorEpochContextV1 {
        let mut next = previous.clone();
        next.authorization.epoch += 1;
        next.authorization.first_height = previous.authorization.last_height + 1;
        next.authorization.last_height = next.authorization.first_height + 9;
        next.authorization.previous_authorization_id =
            previous.authorization.authorization_id().unwrap();
        next.authorization.decision = ValidatorEpochDecisionV1::Retain;
        next.authorization.beacon =
            BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
                session_id: [0x41; 32],
                transcript_hash: [0x51; 32],
            });
        next.leader_seed = [0x32; 32];
        next.validate_successor(previous).unwrap();
        next
    }

    // Keep fixture State generations in the exact pool baseline; unrelated epoch
    // reclamation must not appear to refund this operation's original custody.
    let _retirement_pin = crossbeam_epoch::pin();
    let mut roots = Roots::new();
    let transaction = roots.transaction(25, 0xE4);
    let begin = roots.begin(&transaction);
    roots.prepare(0, &transaction, &begin);
    let mut source = native(&roots.participants[0]);
    let original = source.clone();
    let mut first = source.participant.global.current.clone();
    first.authorization.last_height = 10;
    first.validate().unwrap();
    let second = successor(&first);
    let third = successor(&second);
    source.participant.global.current = second;
    source.participant.global.previous = Some(first.clone());
    source.validate().unwrap();
    assert!(source.participant.needs_decision_context(&first));

    let budget = roots.participants[0].state().ivm_execution_budget();
    let limit = budget.limit_bytes();
    let retained = budget.reserved_bytes();
    budget.set_limit_bytes(retained);
    assert!(matches!(
        Candidate::copy(&source, &budget, 0, 0, None, Some(&third)),
        Err(GraphError::Admission(_))
    ));
    assert_eq!(budget.reserved_bytes(), retained);
    assert_eq!(native(&roots.participants[0]), original);
    budget.set_limit_bytes(limit);

    let owner = Candidate::copy(&source, &budget, 0, 0, None, Some(&third))
        .unwrap()
        .finish()
        .unwrap();
    assert!(!owner.is_authenticated());
    assert!(owner.belongs_to(&budget));
    let archived = owner.canonical().unwrap();
    assert_eq!(archived.participant.decision_contexts, vec![first]);
    assert_eq!(archived.participant.global.current, third);
    let with_archive_bytes = budget.reserved_bytes();
    let mut missing = archived.clone();
    missing.participant.decision_contexts.clear();
    assert!(matches!(
        RetainedNativeAmx::admit(&missing, &budget),
        Err(GraphError::Invalid(_))
    ));
    assert_eq!(budget.reserved_bytes(), with_archive_bytes);
    let copy = RetainedNativeAmx::admit(archived, &budget).unwrap();
    assert!(!copy.is_authenticated());
    assert!(copy.belongs_to(&budget));
    assert_eq!(copy.canonical(), Some(archived));
    assert_eq!(
        norito::encode_canonical(&copy).unwrap(),
        norito::encode_canonical(&owner).unwrap()
    );
    drop(copy);
    // Emulate observation after the sole delayed decision for the memory
    // accounting check. Only execution of the actual proof can authenticate it.
    let mut completed = Candidate::copy(archived, &budget, 0, 0, None, None).unwrap();
    let value = completed.value.as_mut().unwrap();
    value.escrows[0].settled = Some(AmxOutcomeV1::Commit);
    value.participant.prepared.clear();
    value.participant.prune_decision_contexts();
    let full = budget.reserved_bytes();
    let compacted = completed.finish().unwrap();
    assert!(!compacted.is_authenticated());
    assert!(compacted.canonical().unwrap().escrows.is_empty());
    assert!(
        compacted
            .canonical()
            .unwrap()
            .participant
            .decision_contexts
            .is_empty()
    );
    assert!(budget.reserved_bytes() < full);
    assert_eq!(
        budget.reserved_bytes() - with_archive_bytes,
        compacted.allocation_bytes().unwrap()
    );
    drop(compacted);
    assert_eq!(budget.reserved_bytes(), with_archive_bytes);
    drop(owner);
    assert_eq!(budget.reserved_bytes(), retained);
    assert_eq!(native(&roots.participants[0]), original);
}

#[test]
fn native_amx_enrolled_receiver_records_certified_no_without_monetary_or_maintenance_effects() {
    use iroha_data_model::validation_fee::RetailFeeAccountStateV1;
    let (local_clock, time_source) =
        iroha_primitives::time::TimeSource::new_mock(std::time::Duration::from_millis(3_000));
    let mut roots = Roots::new_with_time_source(&time_source);
    let transaction = roots.transaction(100, 0x77);
    let begin = roots.begin(&transaction);
    let enrolled = account(&receiver());
    let enrollment_ms = 1_793_451_600_000;
    let clock = roots.participants[0].sign(
        &payer(),
        [iroha_data_model::isi::Log::new(
            iroha_logger::Level::INFO,
            "advance the original private root into the retail calendar".into(),
        )
        .into()],
        enrollment_ms - 1,
    );
    local_clock.set(std::time::Duration::from_millis(enrollment_ms));
    assert_eq!(
        roots.participants[0].commit_at(enrollment_ms, vec![clock]),
        vec![true]
    );
    let record = RetailFeeAccountStateV1::enroll(enrolled.clone(), enrollment_ms, 0).unwrap();
    let bytes = norito::to_bytes(&record).unwrap();
    let key: iroha_model_base::state_path::StatePath = format!(
        "retail_fee_v1/{}",
        hex::encode(iroha_crypto::Hash::new(enrolled.to_string().as_bytes()).as_ref())
    )
    .parse()
    .unwrap();
    let chain = &roots.participants[0];
    {
        // Controlled negative business-state fixture only: the enrollment cannot authorize
        // any movement. The real signed Prepare and its actual record archive still run below.
        let budget = chain.state().ivm_execution_budget();
        let mut world = chain.state().world.try_block(&budget).unwrap();
        world
            .smart_contract_state
            .insert(key.clone(), bytes.clone());
        world.commit();
    }
    let fee_before = balance(chain, FIRST, fee_asset(), account(&payer()));
    local_clock.set(std::time::Duration::from_millis(enrollment_ms + 1_000));
    let proof = roots.prepare_at(0, &transaction, &begin, enrollment_ms + 1_000);
    let AmxRecordV1::Prepared(prepared) = &proof.canonical().record else {
        panic!("actual certified Prepared")
    };
    assert_eq!(prepared.vote, AmxVoteV1::No);
    let chain = &roots.participants[0];
    assert!(native(chain).escrows.is_empty());
    assert!(balance(chain, FIRST, fee_asset(), account(&payer())) < fee_before);
    assert_eq!(
        balance(chain, FIRST, principal(), account(&payer())),
        1_000_u32.into()
    );
    assert_eq!(
        balance(chain, FIRST, principal(), enrolled),
        Quantity::zero()
    );
    assert_eq!(
        chain
            .state()
            .view()
            .world()
            .smart_contract_state()
            .get(&key),
        Some(&bytes)
    );
}

#[test]
fn native_amx_global_source_requires_signed_parent_real_h2_and_exact_instance() {
    use crate::sumeragi::commitment::CertifiedResultV1;
    use iroha_data_model::block::CommitCertificate;
    // Keep fixture State generations in the exact pool baseline; unrelated epoch
    // reclamation must not appear to refund this operation's original custody.
    let _retirement_pin = crossbeam_epoch::pin();
    let config = global_config();
    let chain_id = config.chain_id.clone();
    let key = config.genesis_key.clone();
    let mut global = CertifiedTestChain::start(config).unwrap();
    let transaction = global.sign(
        &key,
        [iroha_data_model::isi::Log::new(iroha_logger::Level::INFO, "real H2".into()).into()],
        1_499,
    );
    assert_eq!(global.commit_at(1_500, vec![transaction]), vec![true]);
    let genesis = global.committed(1).block().as_ref().clone();
    let successor = global.committed(2).block().as_ref().clone();
    let genesis_wire = genesis.encode_wire().unwrap();
    let successor_wire = successor.encode_wire().unwrap();
    let budget = global.state().ivm_execution_budget();
    let mut registration = crate::unit_test_support::release_registration(&budget);
    let authenticated_global_source = |chain: &ChainId,
                                       parent,
                                       genesis: &[u8],
                                       successor: &[u8]| {
        let before = budget.reserved_bytes();
        let result = super::authenticated_global_source(chain, parent, genesis, successor, &budget);
        assert_eq!(
            budget.reserved_bytes(),
            before
                + result
                    .as_ref()
                    .ok()
                    .and_then(super::retained::RetainedGlobalSource::allocation_bytes)
                    .unwrap_or(0),
            "completed scratch retires while the returned context retains its exact original graph charge"
        );
        result
    };
    let authenticated = authenticated_global_source(
        &chain_id,
        global.network_id(),
        &genesis_wire,
        &successor_wire,
    )
    .unwrap();
    assert_eq!(authenticated.canonical().instance, global.instance().0);
    assert_eq!(
        authenticated.canonical().current,
        authenticated_genesis(global.genesis())
            .map(|genesis| genesis.into_parts().0)
            .unwrap()
    );
    // A separate test oracle preserves the original canonical equality while the
    // returned funded owner retires before subsequent scratch/refusal controls.
    let expected = authenticated.canonical().clone();
    drop(authenticated);
    let before = budget.reserved_bytes();
    let original_limit = budget.limit_bytes();
    budget.set_limit_bytes(before);
    let expected_slot_refusal =
        match budget.try_reserve(iroha_data_model::block::SharedSignedBlock::allocation_layout()) {
            Ok(_) => panic!("the occupied original pool must refuse the original block control"),
            Err(original) => original,
        };
    let refused_slot = authenticated_global_source(
        &chain_id,
        global.network_id(),
        &genesis_wire,
        &successor_wire,
    )
    .unwrap_err();
    assert!(
        matches!(&refused_slot, crate::execution_attempt::ExecutionAttemptError::Deferred(reason)
        if reason.allocation_refusal() == Some(&expected_slot_refusal)),
        "the exact source block control must retain its original pool refusal: {refused_slot:?}"
    );
    assert_eq!(budget.reserved_bytes(), before);
    budget.set_limit_bytes(original_limit);
    let prefix_bytes =
        std::alloc::Layout::new::<crate::sumeragi::certified_chain::CertifiedPrefix>().size();
    let shared_bytes = iroha_data_model::block::SharedSignedBlock::allocation_layout().size();
    let frame_bytes =
        std::alloc::Layout::new::<crate::sumeragi::certified_chain::CommittedBlock>().size();
    let result_bytes = std::alloc::Layout::new::<CertifiedResultV1>().size();
    let controls = norito::core::PreparedDecodeWorkspace::allocation_layouts()
        .iter()
        .map(std::alloc::Layout::size)
        .sum::<usize>();
    let slots = shared_bytes + prefix_bytes + frame_bytes + result_bytes;
    for (prior_slots, requested_slot_bytes) in [
        (shared_bytes, prefix_bytes),
        (shared_bytes + prefix_bytes, frame_bytes),
        (shared_bytes + prefix_bytes + frame_bytes, result_bytes),
        (slots, genesis_wire.len()),
        (slots + genesis_wire.len(), controls),
    ] {
        budget.set_limit_bytes(before + prior_slots);
        let refused_frame = authenticated_global_source(
            &chain_id,
            global.network_id(),
            &genesis_wire,
            &successor_wire,
        )
        .unwrap_err();
        let release = match &refused_frame {
            crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                match reason.allocation_refusal() {
                    Some(iroha_allocation::AllocationRefusal::Capacity {
                        requested_bytes,
                        reserved_bytes,
                        limit_bytes,
                        release,
                    }) => {
                        assert_eq!(*requested_bytes, requested_slot_bytes);
                        assert_eq!(*reserved_bytes, before + prior_slots);
                        assert_eq!(*limit_bytes, before + prior_slots);
                        release.clone()
                    }
                    refusal => {
                        panic!(
                            "the prepaid slots must preserve the next exact refusal: {refusal:?}"
                        )
                    }
                }
            }
            rejected => panic!("each physical slot refusal must remain local: {rejected:?}"),
        };
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(
            registration.poll_wait(&release, &mut context).is_ready(),
            "dropping the failed original slots must wake their exact original result/frame refusal"
        );
        registration.cancel();
        assert_eq!(budget.reserved_bytes(), before);
        budget.set_limit_bytes(original_limit);
    }
    // Unlike a slot refusal, the captured decoder error keeps one prepared
    // counter alive after the scratch and the other counter have retired.
    let refused = norito::core::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, usize::MAX),
        || {
            super::authenticated_global_source(
                &chain_id,
                global.network_id(),
                &genesis_wire,
                &successor_wire,
                &budget,
            )
        },
    )
    .unwrap_err();
    let crate::execution_attempt::ExecutionAttemptError::Deferred(reason) = &refused else {
        panic!("original source decoder refusal must remain local: {refused:?}");
    };
    let original = reason.decode_refusal().expect("original decoder refusal");
    assert_eq!(
        original.kind(),
        norito::core::DecodeLocalRefusalKind::EnclosingLimit
    );
    assert!(matches!(
        original.resource_error(),
        norito::core::DecodeResourceError::FieldLengthExceeded { limit: 0, .. }
    ));
    let counter_bytes = norito::core::PreparedDecodeWorkspace::allocation_layouts()[0].size();
    assert_eq!(budget.reserved_bytes(), before + counter_bytes);
    drop(refused);
    assert_eq!(budget.reserved_bytes(), before);
    assert_eq!(
        authenticated_global_source(
            &chain_id,
            global.network_id(),
            &genesis_wire,
            &successor_wire
        )
        .unwrap()
        .canonical(),
        &expected
    );
    let private = CertifiedTestChain::start(private_config(&global, FIRST)).unwrap();
    assert!(
        authenticated_global_source(
            &chain_id,
            private.network_id(),
            &private.committed(1).block().encode_wire().unwrap(),
            &successor_wire
        )
        .is_err(),
        "a signed private genesis is never Global parent authority"
    );
    assert!(
        authenticated_global_source(
            &ChainId::from("foreign-global-instance"),
            global.network_id(),
            &genesis_wire,
            &successor_wire
        )
        .is_err()
    );
    assert!(
        authenticated_global_source(&chain_id, global.network_id(), &genesis_wire, &genesis_wire)
            .is_err()
    );
    assert!(
        authenticated_global_source(
            &chain_id,
            roots_foreign_network(),
            &genesis_wire,
            &successor_wire
        )
        .is_err()
    );
    let certificate = genesis.commit_certificate().unwrap();
    let (original_x, mut result) = iroha_data_model::sumeragi_finality::CertifiedResultV1::decode(
        certificate.result_preimage(),
        global.root_scope().into(),
    )
    .unwrap()
    .into_parts();
    result.execution.world_state_root =
        iroha_crypto::Hash::new(b"unsigned AMX genesis R substitution").into();
    let changed =
        genesis
            .clone()
            .with_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
                Vec::new(),
                Vec::new(),
                iroha_data_model::sumeragi_finality::CertifiedResultV1::from_parts_unvalidated(
                    original_x, result,
                )
                .preimage()
                .unwrap(),
                Vec::new(),
            )));
    assert_eq!(
        changed.hash(),
        genesis.hash(),
        "genesis signatures do not authenticate R"
    );
    assert!(
        authenticated_global_source(
            &chain_id,
            global.network_id(),
            &changed.encode_wire().unwrap(),
            &successor_wire
        )
        .is_err()
    );
    let certificate = successor.commit_certificate().unwrap();
    let mut qc: iroha_sumeragi::message::Qc =
        norito::decode_canonical(certificate.commit_qc()).unwrap();
    qc.agg_sig.0[0] ^= 1;
    let changed =
        successor
            .clone()
            .with_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
                certificate.consensus_header().to_vec(),
                norito::encode_canonical(&qc).unwrap(),
                certificate.result_preimage().to_vec(),
                certificate.availability().to_vec(),
            )));
    assert!(
        authenticated_global_source(
            &chain_id,
            global.network_id(),
            &genesis_wire,
            &changed.encode_wire().unwrap()
        )
        .is_err()
    );
}

fn roots_foreign_network() -> iroha_data_model::NetworkId {
    iroha_data_model::NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new(b"foreign AMX parent"),
    ))
}

#[test]
fn native_amx_funds_reviewed_retail_payment_and_certified_abort_refunds_entire_debit() {
    use crate::{
        retail_fee as fees,
        retail_fee_tests::START,
        smartcontracts::code,
        validation_fee::{self, tests as pricing},
    };
    use iroha_data_model::{
        Identifiable, Registrable,
        block::BlockHeader,
        isi::SetAssetHoldingLimit,
        parameter::{Parameter, system::SumeragiNposParameters},
        smart_contract::ContractAddress,
        validation_fee::*,
    };
    use iroha_primitives::numeric::NumericSpec;

    // Only the retail bank uses the exact two-decimal monetary definition.
    let mut roots = Roots::new_with_start(|mut config| {
        if matches!(
            config.root_scope,
            SumeragiRootScope::Dataspace {
                dataspace_id: FIRST,
                ..
            }
        ) {
            let domain = DomainId::try_new("amx", "private-amx").unwrap();
            let registration = config
                .genesis_instructions
                .iter_mut()
                .find(|instruction| {
                    crate::executor::extract_register_asset_definition(instruction)
                        .is_some_and(|registration| registration.object().id() == &principal())
                })
                .expect("original bank principal registration");
            *registration = Register::asset_definition(AssetDefinition::new(
                principal(),
                "AMX principal",
                NumericSpec::fractional(2),
                AssetBalancePolicy::DataspaceRestricted,
                Some(domain),
            ))
            .into();
        }
        CertifiedTestChain::start(config).unwrap()
    });
    let owner = account(&payer());
    let merchant = account(&receiver());
    let network = roots.participants[0].network_id();
    let now = START + 1_000;
    let contract = ContractAddress::derive(&network, &owner, 73, FIRST).unwrap();
    // Reuse the canonical payout wrapper and pool artifact. Its original
    // Universal deployment grants no authority on this independent bank.
    let mut program = None;
    pricing::with_validation_fee_payout_block_at_time(2, START, |_, _, bytes, _| {
        program = Some(bytes.to_vec());
    });
    let program = program.unwrap();
    let mut binding = pricing::treasury_payout_binding(contract, &program);
    binding.ds_asset_id = principal();
    binding.pool_contract_address = ContractAddress::derive(&network, &owner, 74, FIRST).unwrap();
    binding.pool_vault_account_id = binding.pool_contract_address.subject_id();
    binding.pool_code_hash = binding.code_hash;
    // This component has a separate bank gas asset. Give the payout policy
    // its own exact scale-nine Global XOR definition in the disposable overlay.
    let mut npos = SumeragiNposParameters::default();
    npos.xor_asset_definition_id = AssetDefinitionId::derive_from_components(
        DomainId::try_new("amx", "private-amx").unwrap(),
        "rewards".parse().unwrap(),
    );
    binding.xor_asset_id = npos.xor_asset_definition_id.clone();
    let policy = ValidationFeePolicyV1 {
        schema_version: VALIDATION_FEE_POLICY_SCHEMA_VERSION,
        network_id: network,
        policy_version: 1,
        previous_policy_hash: None,
        ds_asset_id: principal(),
        ds_scale: 2,
        fee: "0.10".parse().unwrap(),
        treasury_account_id: binding.treasury_account_id.clone(),
        charging_mode: ValidationFeeChargingMode::RetailMonthlyAllowance,
        retail_schedule: RetailFeeScheduleV1::default(),
        effective_from_ms: START,
        notice_published_at_ms: START - RETAIL_FEE_NOTICE_MS,
        exemption_classes: vec![VALIDATION_FEE_TREASURY_PAYOUT_EXEMPTION_CLASS.into()],
        reward_custody: binding.custody(),
    };
    let registry = pricing::policy_registry(
        std::slice::from_ref(&policy),
        std::slice::from_ref(&binding),
    );
    registry.validate().unwrap();
    let mut wallet = RetailFeeAccountStateV1::enroll(owner.clone(), START, 100_000).unwrap();
    wallet.payments_used = 50;
    let request = RetailFeeQuoteRequestV1 {
        account_id: owner.clone(),
        asset_definition_id: principal(),
        transfers: vec![RetailFeePaymentLegV1 {
            destination_account_id: merchant.clone(),
            amount_minor_units: 100,
        }],
    };
    let assessment = RetailFeeAssessmentV1 {
        account_id: owner.clone(),
        retail_enrolled: true,
        billing_month_start_ms: START,
        policy_revision: 1,
        payments_used_before: 50,
        qualifying_payments: 1,
        fee_minor: 10,
        state_commitment: wallet
            .state_commitment(policy.policy_hash().unwrap(), true)
            .unwrap(),
        intent_hash: request.intent_hash().unwrap(),
        expires_at_ms: now + RETAIL_FEE_QUOTE_TTL_MS,
    };

    // An actual owner grant and certified Begin bind this exact reviewed quote.
    // The second participant cannot fund its leg and supplies a certified No.
    let mut transaction = roots.transaction(2_000, 0x72);
    let mut leg: AmxTransferLegV1 = norito::decode_canonical(&transaction.legs[0].payload).unwrap();
    leg.amount = 1_u32.into();
    leg.retail_assessment = Some(assessment.clone());
    transaction.legs[0].payload = norito::encode_canonical(&leg).unwrap();
    let begin = roots.begin(&transaction);
    roots.approve(0, &transaction, merchant.clone(), 2_600);
    let second = roots.prepare(1, &transaction, &begin);
    assert!(
        matches!(second.canonical().record, AmxRecordV1::Prepared(value) if value.vote == AmxVoteV1::No)
    );
    let decision = roots.decide([second], transaction.id().unwrap());
    assert!(
        matches!(decision.canonical().record, AmxRecordV1::Decision(value) if value.outcome == AmxOutcomeV1::Abort)
    );
    let budget = roots.global.state().ivm_execution_budget();
    let prepare = begin
        .into_prepare(FIRST, &transaction)
        .complete(&budget)
        .unwrap();
    let settle = decision.into_settle(FIRST).complete(&budget).unwrap();

    // Exercise the actual participant handlers on the authenticated bank and
    // its original allocation pool. The contract deployments, policy and
    // enrollment are component-local, after the test enactments at H20.
    let chain = &roots.participants[0];
    let mut block = chain.state().block(BlockHeader::new(
        std::num::NonZeroU64::new(21).unwrap(),
        Some(chain.committed(chain.height()).block().hash()),
        None,
        now,
        0,
    ));
    let mut stx =
        block.transaction_for_fastpq_testing(iroha_crypto::Hash::new(b"retail-amx-funding"));
    stx.current_dataspace_id = Some(FIRST);
    stx.world.current_dataspace_id = Some(FIRST);
    stx.world.asset_definitions.insert(
        npos.xor_asset_definition_id.clone(),
        AssetDefinition::new(
            npos.xor_asset_definition_id.clone(),
            "rewards",
            NumericSpec::fractional(9),
            AssetBalancePolicy::Global,
            None,
        )
        .build(&owner),
    );
    stx.world
        .set_parameter_for_testing(Parameter::Custom(npos.into_custom_parameter()))
        .unwrap();
    let signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
    let manifest = ivm::verify_contract_artifact_with_declared_profile(&program)
        .unwrap()
        .manifest
        .try_signed(signing.context(), signing.max_frame_bytes(), &payer())
        .unwrap();
    let hash = code::register_code_bytes(&owner, FIRST, program, &mut stx).unwrap();
    code::register_manifest(&owner, FIRST, manifest, &mut stx).unwrap();
    assert_eq!(<[u8; 32]>::from(hash), binding.code_hash);
    for address in [&binding.contract_address, &binding.pool_contract_address] {
        stx.world
            .bind_inactive_contract_subject_for_testing(address.clone(), owner.clone());
        code::activate_instance(&owner, address.clone(), 1, hash, &mut stx).unwrap();
        let instance = code::fetch_bound_contract_record(&stx, address)
            .unwrap()
            .unwrap();
        assert_eq!(instance.contract_subject, address.subject_id());
        assert_eq!(instance.code_hash, hash);
    }
    pricing::install_policy_registry_fixture(&registry, &mut stx);
    assert_eq!(
        validation_fee::active_policy(&stx).unwrap().as_ref(),
        Some(&policy)
    );
    assert_eq!(
        validation_fee::active_payout_binding_at_height(&stx, stx.block_height()).unwrap(),
        Some(binding)
    );
    fees::write_account(&mut stx.world, &wallet).unwrap();
    assert_eq!(
        fees::quote(&stx.world, stx.block_height(), now, &request).unwrap(),
        assessment
    );
    let treasury = fees::payment_asset(&stx.world, &principal(), &policy.treasury_account_id);
    let bank = stx.world.sumeragi_amx_participant().canonical().unwrap();
    let custody = fees::payment_asset(&stx.world, &principal(), &bank.custody);
    let source = leg.source.clone();
    assert_eq!(source.scope(), treasury.scope());
    assert_eq!(source.scope(), custody.scope());
    let issuer = stx
        .world
        .asset_definition(&principal())
        .unwrap()
        .owned_by()
        .clone();
    for (limit, permitted) in [("0.09", false), ("0.10", true)] {
        SetAssetHoldingLimit::new(
            policy.treasury_account_id.clone(),
            principal(),
            Some(limit.parse().unwrap()),
        )
        .execute(&issuer, &mut stx)
        .unwrap();
        assert_eq!(
            fees::admit_native_amx_fee(&stx.world, &leg).unwrap(),
            permitted
        );
    }

    let executor = stx.world.executor.clone();
    executor
        .execute_instruction(&mut stx, &merchant, &prepare)
        .expect("authorized third-party carrier");
    let participant = stx.world.sumeragi_amx_participant().canonical().unwrap();
    assert_eq!(participant.escrows.len(), 1);
    assert_eq!(participant.escrows[0].leg, leg);
    assert_eq!(participant.escrows[0].settled, None);
    assert_eq!(
        stx.world.assets.get(&source).unwrap().as_ref(),
        &"998.90".parse::<Quantity>().unwrap()
    );
    assert_eq!(
        stx.world.assets.get(&custody).unwrap().as_ref(),
        &"1.10".parse::<Quantity>().unwrap()
    );
    assert!(fees::quote(&stx.world, stx.block_height(), now, &request).is_err());
    assert!(fees::close_account(&mut stx, &owner).is_err());
    assert!(fees::prepare_rekey(&mut stx, &owner, &merchant).is_err());
    assert!(
        stx.world
            .precheck_numeric_asset_credit_exact(&treasury, &"0.01".parse().unwrap())
            .is_err()
    );
    assert_eq!(
        fees::pending_native_amx_fees(&stx.world, &source).unwrap(),
        Some("0.10".parse().unwrap())
    );
    assert_eq!(
        fees::pending_native_amx_fees(&stx.world, &treasury).unwrap(),
        Some("0.10".parse().unwrap())
    );
    assert_eq!(
        fees::pending_native_amx_fees(
            &stx.world,
            &AssetId::new(principal(), policy.treasury_account_id)
        )
        .unwrap(),
        None
    );
    let next = honiara_month_bounds(START).unwrap().1;
    assert_eq!(
        fees::oldest_unsettled_policy_month(&stx.world, next).unwrap(),
        START
    );

    executor
        .execute_instruction(&mut stx, &owner, &settle)
        .expect("certified Abort returns principal and fee");
    assert_eq!(
        stx.world
            .sumeragi_amx_participant()
            .canonical()
            .unwrap()
            .escrows[0]
            .settled,
        Some(AmxOutcomeV1::Abort)
    );
    assert_eq!(
        stx.world.assets.get(&source).unwrap().as_ref(),
        &Quantity::from(1_000_u32)
    );
    assert!(stx.world.assets.get(&custody).is_none());
    assert!(stx.world.assets.get(&treasury).is_none());
    assert_eq!(
        fees::quote(&stx.world, stx.block_height(), now, &request).unwrap(),
        assessment
    );
    assert!(
        fees::receipts(&stx.world, &owner, None, 10)
            .unwrap()
            .is_empty()
    );
    assert!(stx.world.retail_fee_pending_credits.is_empty());
    assert!(stx.world.retail_fee_observed_payments.is_empty());
    assert!(
        fees::pending_native_amx_fees(&stx.world, &treasury)
            .unwrap()
            .is_none()
    );
}

#[test]
fn native_amx_edited_snapshot_admission_cannot_settle_without_original_replay() {
    let mut roots = Roots::new();
    let transaction = roots.transaction(100, 0x76);
    let begin = roots.begin(&transaction);
    let first = roots.prepare(0, &transaction, &begin);
    let second = roots.prepare(1, &transaction, &begin);
    let decision = roots.decide([first, second], transaction.id().unwrap());
    let chain = &mut roots.participants[0];
    let source = native(chain);
    let decoded: NativeAmxParticipantStateV1 =
        norito::json::from_str(&norito::json::to_json(&source).unwrap()).unwrap();
    let budget = chain.state().ivm_execution_budget();
    let restored = RetainedNativeAmx::admit(&decoded, &budget).unwrap();
    assert!(
        !restored.is_authenticated(),
        "allocation admission is never execution authority"
    );
    let mut edited = decoded.clone();
    edited.participant.global.instance = [0x91; 32];
    let edited = RetainedNativeAmx::admit(&edited, &budget).unwrap();
    assert!(
        !edited.is_authenticated(),
        "edited decoded authority cannot acquire provenance"
    );
    {
        let mut world = chain.state().world.try_block(&budget).unwrap();
        *world.sumeragi_amx_participant.get_mut() = restored;
        world.commit();
    }
    let signed_payload = chain.sign(
        &payer(),
        [decision
            .into_settle(FIRST)
            .complete(&roots.global.state().ivm_execution_budget())
            .unwrap()],
        5_999,
    );
    assert_eq!(chain.commit_at(6_000, vec![signed_payload]), vec![false]);
    assert_eq!(native(chain).escrows[0].settled, None);
    assert_eq!(
        balance(chain, FIRST, principal(), account(&receiver())),
        Quantity::zero()
    );
    assert_eq!(
        balance(chain, FIRST, principal(), source.custody),
        100_u32.into()
    );
}

#[test]
fn native_amx_new_state_cannot_inherit_live_authority_without_certified_replay() {
    let mut roots = Roots::new();
    let transaction = roots.transaction(100, 0x77);
    let begin = roots.begin(&transaction);
    let first = roots.prepare(0, &transaction, &begin);
    let second = roots.prepare(1, &transaction, &begin);
    let decision = roots.decide([first, second], transaction.id().unwrap());
    let chain = &mut roots.participants[0];
    let source = chain.state().world.sumeragi_amx_participant.view().clone();
    assert!(source.is_authenticated());
    let budget = chain.state().ivm_execution_budget();
    // The constructor must strip execution authority even when every retained
    // graph and the new World use the exact original physical allocation pool.
    let world = World::try_with_execution_budget([], [], [], &budget).unwrap();
    {
        let mut block = world.try_block(&budget).unwrap();
        *block.sumeragi_amx_participant.get_mut() = source.clone();
        block.commit();
    }
    let constructed =
        crate::state::State::try_new_with_chain_and_network_id_with_default_telemetry(
            budget.clone(),
            world,
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
            private_config(&roots.global, FIRST).chain_id,
            chain.network_id(),
        )
        .unwrap();
    let admitted = constructed.world.sumeragi_amx_participant.view().clone();
    assert_eq!(admitted.canonical(), source.canonical());
    assert!(admitted.belongs_to(&budget));
    assert!(
        !admitted.is_authenticated(),
        "a new State never inherits a different State's certified execution capability"
    );
    assert!(
        source.is_authenticated(),
        "the original owner remains usable"
    );
    // Use the original signed private root and the same physical pool. This actual settlement
    // must fail specifically because construction stripped provenance, not a root/pool mismatch.
    {
        let mut block = chain.state().world.try_block(&budget).unwrap();
        *block.sumeragi_amx_participant.get_mut() = admitted;
        block.commit();
    }
    let signed_payload = chain.sign(
        &payer(),
        [decision
            .into_settle(FIRST)
            .complete(&roots.global.state().ivm_execution_budget())
            .unwrap()],
        5_999,
    );
    assert_eq!(chain.commit_at(6_000, vec![signed_payload]), vec![false]);
    assert_eq!(native(chain).escrows[0].settled, None);
    assert_eq!(
        balance(chain, FIRST, principal(), account(&receiver())),
        Quantity::zero()
    );
    assert_eq!(
        balance(chain, FIRST, principal(), native(chain).custody),
        100_u32.into()
    );
}

#[test]
fn native_amx_global_handoff_requires_real_boundary_and_preserves_original_sources() {
    use iroha_data_model::sumeragi_amx::{AmxCertifiedBlockV1, AmxHandoffProofV1};
    let mut global = CertifiedTestChain::npos_boundary_fixture();
    let mut participant = CertifiedTestChain::start(private_config(&global, FIRST)).unwrap();
    let original = native(&participant);
    assert_eq!(original.participant.global.epoch(), 0);
    let early = AmxHandoffProofV1 {
        block: AmxCertifiedBlockV1::from_certificate(
            global.committed(9).block().commit_certificate().unwrap(),
        ),
    };
    let signed_payload = participant.sign(
        &payer(),
        [RelayGlobalAmxHandoffV1 {
            dataspace: FIRST,
            proof: early.clone(),
        }
        .into()],
        1_999,
    );
    assert_eq!(
        participant.commit_at(2_000, vec![signed_payload]),
        vec![false]
    );
    assert_eq!(native(&participant), original);
    global.commit(Vec::new());
    assert_eq!(global.height(), 10);
    let boundary = AmxHandoffProofV1 {
        block: AmxCertifiedBlockV1::from_certificate(
            global.committed(10).block().commit_certificate().unwrap(),
        ),
    };
    let mut corrupt = boundary.clone();
    corrupt.block.commit_qc[0] ^= 1;
    let signed_payload = participant.sign(
        &payer(),
        [RelayGlobalAmxHandoffV1 {
            dataspace: FIRST,
            proof: corrupt,
        }
        .into()],
        2_099,
    );
    assert_eq!(
        participant.commit_at(2_100, vec![signed_payload]),
        vec![false]
    );
    assert_eq!(native(&participant), original);
    let signed_payload = participant.sign(
        &payer(),
        [RelayGlobalAmxHandoffV1 {
            dataspace: FIRST,
            proof: boundary.clone(),
        }
        .into()],
        2_999,
    );
    assert_eq!(
        participant.commit_at(3_000, vec![signed_payload]),
        vec![true]
    );
    let next = native(&participant);
    assert_eq!(next.participant.global.epoch(), 1);
    assert_eq!(
        next.participant.global.previous,
        Some(original.participant.global.current.clone())
    );
    for context in [
        &next.participant.global.current,
        next.participant.global.previous.as_ref().unwrap(),
    ] {
        context.validate().unwrap();
        assert_eq!(
            context.generation().generation_id().unwrap(),
            context.authorization.authority_id,
            "both prepaid handoff contexts retain their complete original BLS generation"
        );
    }
    assert_eq!(next.global_genesis, original.global_genesis);
    assert_eq!(next.global_successor, original.global_successor);
    assert_eq!(next.global_chain_label, original.global_chain_label);
    // Both blocks still verify under the previous committee. Only H10
    // certified the installed successor. Sign fresh carriers to exercise
    // handoff verification even for the previously rejected H9 proof.
    for (time, proof, accepted) in [(3_100, early, false), (3_200, boundary, true)] {
        let signed_payload = participant.sign(
            &payer(),
            [RelayGlobalAmxHandoffV1 {
                dataspace: FIRST,
                proof,
            }
            .into()],
            time - 1,
        );
        assert_eq!(
            participant.commit_at(time, vec![signed_payload]),
            vec![accepted],
            "only the certified boundary may succeed as a stale handoff"
        );
        assert_eq!(native(&participant), next);
    }
    let mut restored = CertifiedTestChain::start(private_config(&global, FIRST)).unwrap();
    restored.replay_from(&participant).unwrap();
    assert_eq!(native(&restored), next);
}

#[test]
fn native_amx_caught_completed_failure_cannot_publish_partial_world_effects() {
    use iroha_data_model::{ValidationFail, block::BlockHeader, isi::SetKeyValue};
    let chain = CertifiedTestChain::start(global_config()).unwrap();
    let signer = global_config().genesis_key;
    let key = "caught_native_amx_effect".parse().unwrap();
    let write: InstructionBox = SetKeyValue::account(
        account(&signer),
        key,
        iroha_primitives::json::Json::new(true),
    )
    .into();
    let signed_payload = chain.sign(&signer, [write.clone()], 1_499);
    let mut block = chain.state().block(BlockHeader::new(
        core::num::NonZeroU64::new(2).unwrap(),
        Some(chain.genesis().hash()),
        None,
        1_500,
        0,
    ));
    let fragments = block.committed_fragment_count();
    let mut attempt = block.transaction();
    attempt.current_entrypoint_index = Some(0);
    attempt.current_tx_hash = Some(signed_payload.hash());
    attempt.tx_call_hash = Some(iroha_crypto::Hash::from(
        signed_payload.hash_as_entrypoint(),
    ));
    attempt.current_lane_id = Some(iroha_model_base::topology::LaneId::SINGLE);
    attempt.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    attempt.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    attempt
        .begin_execution_effect_budget(&signed_payload)
        .unwrap();
    attempt
        .admit_authored_execution_effects(std::slice::from_ref(&write).iter())
        .unwrap();
    write.execute(&account(&signer), &mut attempt).unwrap();
    // Exercise the local failure-owner contract after a real staged effect. This unit control
    // never claims that a fabricated error or manually bound source authorizes monetary work.
    let error = invalid("completed native AMX monetary policy rejection");
    attempt.reject_native_amx_effects(error.clone());
    assert_eq!(
        attempt.finish_execution_effect_budget(),
        Err(ValidationFail::InstructionFailed(error))
    );
    assert!(!attempt.execution_effects_allow_apply());
    attempt.apply();
    assert_eq!(block.committed_fragment_count(), fragments);
    assert!(
        block
            .world
            .account(&account(&signer))
            .unwrap()
            .metadata()
            .get("caught_native_amx_effect")
            .is_none()
    );
}

// The original signed-root AMX fixture retains the exact shared State graph.
struct NativeCheckedJsonSink {
    output: String,
    limit: usize,
    depth: usize,
    depth_ceiling: Option<usize>,
}
impl NativeCheckedJsonSink {
    fn new(limit: usize) -> Self {
        Self {
            output: String::new(),
            limit,
            depth: 5,
            depth_ceiling: None,
        }
    }
}
impl norito::json::JsonWriteSink for NativeCheckedJsonSink {
    fn push(&mut self, value: char) -> Result<(), norito::json::BoundedJsonError> {
        <Self as norito::json::JsonWriteSink>::push_str(self, value.encode_utf8(&mut [0; 4]))
    }
    fn push_str(&mut self, value: &str) -> Result<(), norito::json::BoundedJsonError> {
        if self
            .output
            .len()
            .checked_add(value.len())
            .is_none_or(|n| n > self.limit)
        {
            return Err(norito::json::BoundedJsonError::BodyTooLarge);
        }
        self.output.push_str(value);
        Ok(())
    }
    fn begin_container(&mut self) -> Result<(), norito::json::BoundedJsonError> {
        let next = self
            .depth
            .checked_add(1)
            .ok_or(norito::json::BoundedJsonError::Unsupported)?;
        if self.depth_ceiling.is_some_and(|ceiling| next > ceiling) {
            return Err(norito::json::BoundedJsonError::Unsupported);
        }
        self.depth = next;
        Ok(())
    }
    fn end_container(&mut self) {
        assert!(
            self.depth > 5,
            "native AMX writer cannot release caller depth"
        );
        self.depth -= 1;
    }
}
#[test]
fn original_empty_native_amx_checked_refusal_preserves_inherited_depth() {
    use norito::json::{BoundedJsonError, JsonSerialize as _};
    let owner = RetainedNativeAmx::default();
    let mut sink = NativeCheckedJsonSink::new(0);
    assert_eq!(
        owner.json_serialize_to(&mut sink),
        Err(BoundedJsonError::BodyTooLarge)
    );
    assert_eq!(
        sink.depth, 5,
        "empty native AMX refusal preserves original caller depth"
    );
    assert!(owner.canonical().is_none());
    assert!(!owner.is_authenticated());
    assert!(sink.output.is_empty());
    let mut sink = NativeCheckedJsonSink::new(usize::MAX);
    assert_eq!(owner.json_serialize_to(&mut sink), Ok(()));
    assert_eq!(sink.depth, 5);
    assert_eq!(sink.output, "{\"value\":null}");
}
#[test]
fn original_authenticated_native_amx_checked_refusals_keep_graph_pool_and_depth() {
    use norito::json::{BoundedJsonError, JsonSerialize as _};
    // Keep fixture State generations in the exact pool baseline; unrelated epoch
    // reclamation must not appear to refund this operation's original custody.
    let _retirement_pin = crossbeam_epoch::pin();
    let roots = Roots::new();
    let view = roots.participants[0].state().view();
    let original = view.world().sumeragi_amx_participant();
    let owner = original.clone();
    let pointer = std::ptr::from_ref(owner.canonical().unwrap());
    assert_eq!(pointer, std::ptr::from_ref(original.canonical().unwrap()));
    assert!(owner.is_authenticated());
    let budget = roots.participants[0].state().ivm_execution_budget();
    let retained_bytes = budget.reserved_bytes();
    assert!(owner.belongs_to(&budget));
    let ordinary = norito::json::to_json(&owner).unwrap();
    for limit in [0, 1, 7, ordinary.len() - 1] {
        let mut sink = NativeCheckedJsonSink::new(limit);
        assert_eq!(
            owner.json_serialize_to(&mut sink),
            Err(BoundedJsonError::BodyTooLarge)
        );
        assert_eq!(
            sink.depth, 5,
            "native AMX returned error restores caller depth"
        );
        assert!(ordinary.starts_with(&sink.output));
        assert_eq!(std::ptr::from_ref(owner.canonical().unwrap()), pointer);
        assert!(owner.belongs_to(&budget));
        assert!(owner.is_authenticated());
        assert_eq!(budget.reserved_bytes(), retained_bytes);
    }
    let mut sink = NativeCheckedJsonSink::new(usize::MAX);
    sink.depth_ceiling = Some(6);
    assert_eq!(
        owner.json_serialize_to(&mut sink),
        Err(BoundedJsonError::Unsupported)
    );
    assert_eq!(sink.depth, 5);
    assert_eq!(sink.output, "{\"value\":");
    assert_eq!(std::ptr::from_ref(owner.canonical().unwrap()), pointer);
    assert_eq!(budget.reserved_bytes(), retained_bytes);
    let mut sink = NativeCheckedJsonSink::new(ordinary.len());
    assert_eq!(owner.json_serialize_to(&mut sink), Ok(()));
    assert_eq!(sink.output, ordinary);
    assert_eq!(sink.depth, 5);
    assert_eq!(std::ptr::from_ref(owner.canonical().unwrap()), pointer);
    assert_eq!(budget.reserved_bytes(), retained_bytes);
}
#[test]
fn original_authenticated_native_amx_mv_cell_refusal_keeps_original_cut_graph_and_pool() {
    use norito::json::{BoundedJsonError, JsonSerialize as _};
    // Keep fixture State generations in the exact pool baseline; unrelated epoch
    // reclamation must not appear to refund this operation's original custody.
    let _retirement_pin = crossbeam_epoch::pin();
    let roots = Roots::new();
    let view = roots.participants[0].state().view();
    let slot = &view.world().sumeragi_amx_participant;
    let original = view.world().sumeragi_amx_participant();
    let pointer = std::ptr::from_ref(original.canonical().unwrap());
    let budget = roots.participants[0].state().ivm_execution_budget();
    let retained_bytes = budget.reserved_bytes();
    let ordinary = norito::json::to_json(slot.get()).unwrap();
    let original_leaf = "\"global_genesis\":";
    let original_leaf_start = ordinary
        .find(original_leaf)
        .expect("native AMX retains the original global-genesis source leaf")
        + original_leaf.len();
    for limit in [
        original_leaf_start,
        original_leaf_start + 1,
        ordinary.len() - 1,
    ] {
        let mut sink = NativeCheckedJsonSink::new(limit);
        assert_eq!(
            slot.json_serialize_to(&mut sink),
            Err(BoundedJsonError::BodyTooLarge)
        );
        assert_eq!(
            sink.depth, 5,
            "an original native AMX MV leaf cannot strand caller depth"
        );
        assert!(ordinary.starts_with(&sink.output));
        assert_eq!(std::ptr::from_ref(original.canonical().unwrap()), pointer);
        assert!(original.belongs_to(&budget));
        assert!(original.is_authenticated());
        assert_eq!(budget.reserved_bytes(), retained_bytes);
    }
    let mut sink = NativeCheckedJsonSink::new(ordinary.len());
    assert_eq!(slot.json_serialize_to(&mut sink), Ok(()));
    assert_eq!(sink.output, ordinary);
    assert_eq!(sink.depth, 5);
    assert_eq!(std::ptr::from_ref(original.canonical().unwrap()), pointer);
    assert_eq!(budget.reserved_bytes(), retained_bytes);
}

#[path = "tests/delayed_decisions.rs"]
mod delayed_decisions;
#[path = "tests/paid_borrowed_custody.rs"]
mod paid_borrowed_custody;

#[test]
fn native_leg_decode_refuses_occupied_original_pool_before_any_copy_and_retries_exact_source() {
    use iroha_allocation::{AllocationRefusal, ChargedBufferError};

    let transfer = AmxTransferLegV1 {
        source: AssetId::with_scope(
            principal(),
            account(&payer()),
            AssetBalanceScope::Dataspace(FIRST),
        ),
        destination: account(&receiver()),
        retail_assessment: None,
        amount: Quantity::from(17_u32),
    };
    let bytes = norito::encode_canonical(&transfer).unwrap();
    let source = (bytes.as_ptr(), bytes.len());
    let controls = norito::core::PreparedDecodeWorkspace::allocation_layouts();
    let control_bytes = controls.iter().map(std::alloc::Layout::size).sum::<usize>();
    // Both account commitments are inline. Only the nonzero Quantity digits
    // outlive this one-shot decoder's canonical workspace.
    let exact_retained = transfer.amount.admission_clone_layout().unwrap().size();
    assert!(exact_retained > 0);
    let peak = control_bytes + exact_retained;
    let budget = AllocationBudget::new(control_bytes);
    let blocker = iroha_allocation::ChargedBuffer::<u8>::new(control_bytes, &budget).unwrap();
    let expected = budget.try_reserve_layouts(controls).unwrap_err();
    assert!(matches!(expected, AllocationRefusal::Capacity { .. }));
    let mut result = None;
    let allocations = crate::test_allocations::allocations_during(|| {
        result = Some(decode_leg(&bytes, &budget));
    });
    let result = result.expect("actual production decoder was called once");
    let refusal =
        result.expect_err("occupied original pool must refuse before copying a canonical leg");
    assert_eq!(refusal.to_string(), expected.to_string());
    let AmxLegDecodeErrorV1::Allocation(ChargedBufferError::Admission(actual)) = refusal else {
        panic!("original pool refusal was erased");
    };
    assert_eq!(actual, expected, "includes the original release generation");
    assert_eq!(
        allocations, 0,
        "no alignment, quantity or graph copy may precede original pool refusal"
    );
    assert_eq!(budget.reserved_bytes(), control_bytes);
    assert_eq!((bytes.as_ptr(), bytes.len()), source);
    drop(blocker);
    assert_eq!(budget.reserved_bytes(), 0);

    budget.set_limit_bytes(peak - 1);
    let shortage = decode_leg(&bytes, &budget).expect_err("the last digit allocation must refuse");
    let AmxLegDecodeErrorV1::Allocation(ChargedBufferError::Admission(
        AllocationRefusal::Capacity {
            requested_bytes,
            reserved_bytes,
            limit_bytes,
            ..
        },
    )) = shortage
    else {
        panic!("expected capacity refusal for the original Quantity digits");
    };
    assert_eq!(requested_bytes, exact_retained);
    assert_eq!(reserved_bytes, control_bytes);
    assert_eq!(limit_bytes, peak - 1);
    assert_eq!(
        budget.reserved_bytes(),
        0,
        "one-shot controls retire on refusal"
    );
    assert_eq!((bytes.as_ptr(), bytes.len()), source);

    budget.set_limit_bytes(peak);
    let retry = decode_leg(&bytes, &budget).unwrap_or_else(|error| panic!("{error}"));
    assert!(retry.belongs_to(&budget));
    assert_eq!(retry.canonical(), &transfer);
    assert_eq!(retry.allocation_bytes(), Some(exact_retained));
    assert_eq!(
        budget.reserved_bytes(),
        exact_retained,
        "the native digits remain funded by the original pool"
    );
    assert_eq!((bytes.as_ptr(), bytes.len()), source);
    budget.set_limit_bytes(0);
    drop(retry);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn native_leg_destination_and_scope_invariants_defer_without_protocol_rejection() {
    use crate::{kura::Kura, query::store::LiveQueryStore, state::State};
    use iroha_data_model::block::BlockHeader;
    use std::num::NonZeroU64;
    for cause in [
        AmxLegDecodeErrorV1::Invariant("populated native AMX leg destination"),
        AmxLegDecodeErrorV1::Scope(norito::core::PreparedDecodeScopeError::ForeignPool),
        AmxLegDecodeErrorV1::Scope(norito::core::PreparedDecodeScopeError::AttemptExhausted),
    ] {
        let state = State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state
            .try_block(BlockHeader::new(NonZeroU64::MIN, None, None, 1, 0))
            .unwrap();
        let mut attempt = block.try_transaction().unwrap();
        assert!(!attempt.is_execution_deferred());
        let diagnostic = leg_decode_error(cause, &mut attempt);
        assert!(
            matches!(diagnostic, Error::InvariantViolation(_)),
            "model API carrier remains unchanged"
        );
        assert_eq!(
            attempt.borrow_execution_deferral().unwrap().reason(),
            ivm::error::ExecutionDeferral::LocalInvariantViolation
        );
        drop(attempt);
        drop(block);
        assert_eq!(
            state.view().height(),
            0,
            "local bookkeeping failure grants no execution output"
        );
    }
}

pub(super) fn with_paid_prepare_retry_fixture(
    test: impl FnOnce(&CertifiedTestChain, InstructionBox, KeyPair),
) {
    paid_borrowed_custody::with_paid_prepare_retry_fixture(test);
}

pub(super) fn with_paid_prepare_pruning_fixture(
    test: impl FnOnce(&CertifiedTestChain, [InstructionBox; 3], KeyPair, [[u8; 32]; 2]),
) {
    paid_borrowed_custody::with_paid_prepare_pruning_fixture(test);
}

mod returned_context;

mod fixture_clock;

pub(super) fn with_paid_global_begin_fixture(
    test: impl FnOnce(&CertifiedTestChain, iroha_data_model::transaction::SignedTransaction),
) {
    paid_borrowed_custody::with_paid_global_begin_fixture(test);
}

mod captured;
