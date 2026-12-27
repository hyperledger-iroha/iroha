//! One committed root fee policy; execution consumes only its captured predecessor projection.

use super::*;
use crate::execution_attempt::ExecutionAttemptError;
use iroha_data_model::account::{address::chain_discriminant, commitment::AccountIdBytes};
use iroha_data_model::block::consensus::{RootFeePolicy, SumeragiRootScope};

/// Public event text only. No receipt, monetary value or permission is retained.
/// Each worker keeps at most 256 fixed-width IDs with their bounded I105 strings
/// and the most recent asset literal. A profile change retires both together.
#[derive(Default)]
struct PublicEventLabels {
    profile: Option<(iroha_data_model::NetworkId, u16)>,
    payers: Vec<[Option<(AccountIdBytes, String)>; 4]>,
    asset: Option<(AssetDefinitionId, String)>,
}

/// Render the event from the exact identifiers selected by settlement.
/// The digest byte selects a bucket only. Every hit requires all 50 ID bytes,
/// and the formatter uses the same discriminant sampled for the lookup.
pub(super) fn public_event_labels(
    network: &iroha_data_model::NetworkId,
    authority: &AccountId,
    definition: &AssetDefinitionId,
) -> (String, String) {
    const BUCKETS: usize = 64;
    thread_local! {
        static LABELS: std::cell::RefCell<PublicEventLabels> = std::cell::RefCell::default();
    }
    let prefix = chain_discriminant();
    let id = *authority.id_bytes();
    LABELS.with(|labels| {
        let mut labels = labels.borrow_mut();
        let profile = (*network, prefix);
        if labels.profile != Some(profile) {
            labels.profile = None;
            labels.payers.clear();
            labels.asset = None;
            if labels.payers.try_reserve_exact(BUCKETS).is_err() {
                return (id.to_i105(prefix), definition.to_string());
            }
            labels.payers.resize_with(BUCKETS, Default::default);
            labels.profile = Some(profile);
        }
        let bucket = &mut labels.payers[usize::from(id.as_bytes()[2]) % BUCKETS];
        let payer = if let Some((_, text)) = bucket.iter().flatten().find(|(key, _)| *key == id) {
            text.clone()
        } else {
            let text = id.to_i105(prefix);
            bucket.rotate_right(1);
            bucket[0] = Some((id, text.clone()));
            text
        };
        let asset = if let Some((key, text)) = &labels.asset
            && key == definition
        {
            text.clone()
        } else {
            let text = definition.to_string();
            labels.asset = Some((definition.clone(), text.clone()));
            text
        };
        (payer, asset)
    })
}

/// Whether this World has activated the governed private sponsorship owner.
/// Only authenticated child roots may install it. Fee admission independently
/// checks the immutable scope, exact route, currency and containment at height.
pub fn private_sponsorship_enabled(world: &impl WorldReadOnly) -> bool {
    crate::runtime::catalog::private_sponsorship::selected(world.runtime_selection())
}

#[cfg(test)]
pub(crate) use tests::{private_sponsor_before_selection, private_sponsor_fixture};

fn invalid(reason: impl Into<String>) -> NexusFeeAdmissionError {
    NexusFeeAdmissionError::ConfigInvalid(reason.into())
}

fn scope(
    world: &impl WorldReadOnly,
) -> Result<SumeragiRootScope, ExecutionAttemptError<NexusFeeAdmissionError>> {
    crate::sumeragi::lanes::routing::read_routing_root_scope(world)
        .map_err(ExecutionAttemptError::Deferred)?
        .ok_or_else(|| invalid("fee admission requires immutable root scope").into())
}

/// One positive global scope read for the lifetime of a signed execution.
/// The retained graph also owns the exact captured policy. A private scope
/// depends on live asset and domain records and can never populate this slot.
pub(super) struct GlobalFeeRead {
    owner: crate::pipeline_gas_policy::RetainedStateParameters,
    // Whole fees only. Keep no decimal backing or debit/eligibility decision.
    amount: std::cell::Cell<Option<(usize, usize, u64, u64)>>,
}

impl ExecutionFeeInput<'_> {
    fn global_read(&self, world: &impl WorldReadOnly) -> Option<&GlobalFeeRead> {
        self.global_fees.get().filter(|read| {
            norito::core::unmetered_encode_root() && read.owner.same_version(world.parameters())
        })
    }

    pub(super) fn permits_public_exemption(
        &self,
        world: &impl WorldReadOnly,
    ) -> Result<bool, crate::execution_attempt::ExecutionDeferred> {
        if self.global_read(world).is_some() {
            return Ok(true);
        }
        permits_public_exemption(world)
    }
}

/// Fee policy and scope checked against the same borrowed World.
pub(super) struct EffectiveRootFees<'a, W> {
    world: &'a W,
    policy: &'a RootFeePolicy,
    scope: SumeragiRootScope,
    global: Option<&'a GlobalFeeRead>,
}

/// Share only the immutable global projection between repeated reads. Even
/// equal replacement parameters, scoped codec work and a different predecessor
/// must go through the original reader. Currency and funding stay live.
pub(super) fn effective_for_input<'a, W: WorldReadOnly>(
    world: &'a W,
    captured: &'a RootFeePolicy,
    input: Option<&'a ExecutionFeeInput<'_>>,
) -> Result<EffectiveRootFees<'a, W>, ExecutionAttemptError<NexusFeeAdmissionError>> {
    let Some(input) = input else {
        return effective(world, captured);
    };
    let current = world.parameters();
    if !current
        .root_fees()
        .is_some_and(|policy| core::ptr::eq(policy, captured))
        || !norito::core::unmetered_encode_root()
    {
        return effective(world, captured);
    }
    if let Some(read) = input.global_fees.get() {
        if !read.owner.same_version(current) {
            return effective(world, captured);
        }
        return Ok(EffectiveRootFees {
            world,
            policy: captured,
            scope: SumeragiRootScope::Global,
            global: Some(read),
        });
    }
    let mut fees = effective(world, captured)?;
    if fees.scope == SumeragiRootScope::Global {
        fees.global = Some(input.global_fees.get_or_init(|| GlobalFeeRead {
            owner: current.clone(),
            amount: std::cell::Cell::new(None),
        }));
    }
    Ok(fees)
}

/// Validate the captured predecessor policy without reading a later parameter value.
/// Presence is mandatory; the only unconfigured context is H1, whose caller skips fees.
pub(super) fn effective<'a, W: WorldReadOnly>(
    world: &'a W,
    captured: &'a RootFeePolicy,
) -> Result<EffectiveRootFees<'a, W>, ExecutionAttemptError<NexusFeeAdmissionError>> {
    if world.parameters().root_fees().is_none() {
        return Err(invalid("committed root fee policy is absent").into());
    }
    let scope = scope(world)?;
    captured
        .validate_for_scope(&scope)
        .map_err(|error| invalid(format!("invalid committed root fee policy: {error}")))?;
    if let SumeragiRootScope::Dataspace { dataspace_id, .. } = scope {
        let definition = world
            .asset_definition(&captured.fee_asset_id)
            .map_err(|_| invalid("private fee asset is not registered"))?;
        let domain = definition
            .owning_domain
            .as_ref()
            .ok_or_else(|| invalid("private fee asset requires an owning domain"))?;
        if definition.balance_scope_policy() != AssetBalancePolicy::DataspaceRestricted
            || world
                .dataspace_catalog()
                .by_alias(domain.dataspace().as_ref())
                .map(|entry| entry.id)
                != Some(dataspace_id)
            || world.domain(domain).is_err()
        {
            return Err(invalid(
                "private fee asset must belong to the exact signed root dataspace",
            )
            .into());
        }
    }
    Ok(EffectiveRootFees {
        world,
        policy: captured,
        scope,
        global: None,
    })
}

/// Borrow execution custody from the authored H1 policy or the frozen predecessor policy.
/// Initial genesis has no committed predecessor policy, so its funding must consume the
/// original policy already installed in this World. Ordinary execution never refreshes
/// its captured monetary policy after a transaction-local parameter write.
///
/// # Errors
/// Initial genesis must install its explicit root fee policy before using monetary custody.
pub fn execution_custody_policy<'a>(
    state_transaction: &'a StateTransaction<'_, '_>,
) -> Result<&'a RootFeePolicy, InstructionExecutionError> {
    let policy = if is_initial_genesis_context(state_transaction) {
        state_transaction
            .world
            .parameters()
            .root_fees()
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    "initial genesis execution custody requires its authored root fee policy"
                        .into(),
                )
            })?
    } else {
        execution_policy(state_transaction)
            .map_err(|reason| InstructionExecutionError::InvariantViolation(reason.into()))?
    };
    Ok(policy)
}

/// Borrow sponsor custody from the same original execution policy as other monetary consumers.
///
/// # Errors
/// Refuses missing authored genesis policy or missing original ordinary policy.
pub fn sponsor_vault_custody<'a>(
    state_transaction: &'a StateTransaction<'_, '_>,
) -> Result<&'a AccountId, InstructionExecutionError> {
    Ok(&execution_custody_policy(state_transaction)?.sponsor_vault_custody_account_id)
}

/// Validate the complete committed policy for executed-genesis schedule admission.
/// This borrows the existing projection; it never decodes parameters or selects local defaults.
pub fn validate_committed(
    world: &impl WorldReadOnly,
) -> Result<(), ExecutionAttemptError<NexusFeeAdmissionError>> {
    let policy = world
        .parameters()
        .root_fees()
        .ok_or_else(|| invalid("committed root fee policy is absent"))?;
    effective(world, policy).map(|_| ())
}

/// Borrow the exact immutable original parameter owner selected for ordinary execution.
/// A retained handle clone may extend this lifetime across disjoint transaction writes;
/// it shares the already funded graph and never clones a monetary projection.
pub(super) fn execution_parameters<'a>(
    transaction: &'a StateTransaction<'_, '_>,
) -> &'a crate::pipeline_gas_policy::RetainedStateParameters {
    if cfg!(all(test, sumeragi_core_mutation = "HC397")) {
        transaction.world.parameters.get()
    } else {
        transaction.world.parameters.get_before_block()
    }
}

/// Borrow original fees; a later current policy cannot repair original absence.
pub(super) fn execution_policy<'a>(
    transaction: &'a StateTransaction<'_, '_>,
) -> Result<&'a RootFeePolicy, &'static str> {
    captured_execution_policy(execution_parameters(transaction), &transaction.nexus.fees)
}

/// Select the same policy for admission and charging while borrowing existing owners.
/// The retained original keeps its funded graph alive across transaction writes;
/// the process-local owner is used only by the named test mutation.
pub(super) fn captured_execution_policy<'a>(
    original: &'a crate::pipeline_gas_policy::RetainedStateParameters,
    local: &'a RootFeePolicy,
) -> Result<&'a RootFeePolicy, &'static str> {
    // SPEC: §13.4 HC396 substitutes process-local terms for the committed projection.
    if cfg!(all(test, sumeragi_core_mutation = "HC396")) {
        return Ok(local);
    }
    original
        .root_fees()
        .ok_or("original committed root fee policy is absent")
}

/// Public quotes borrow monetary policy from the exact supplied committed World.
/// Node-local configuration is used only for nonmonetary sponsor admission settings.
pub(super) fn quote_policy(
    world: &impl WorldReadOnly,
) -> Result<&RootFeePolicy, ExecutionAttemptError<NexusFeeAdmissionError>> {
    let policy = world
        .parameters()
        .root_fees()
        .ok_or_else(|| invalid("committed root fee policy is absent"))?;
    effective(world, policy).map(|fees| fees.policy)
}

impl<W: WorldReadOnly> EffectiveRootFees<'_, W> {
    /// The same schedule may be priced at different gas totals during
    /// admission and settlement, particularly for controller record writes.
    pub(super) fn amount(
        &self,
        bytes: usize,
        instructions: usize,
        gas: u64,
    ) -> Result<Quantity, ValidationFail> {
        if let Some(read) = self.global
            && let Some((length, count, used, amount)) = read.amount.get()
            && (length, count, used) == (bytes, instructions, gas)
        {
            return Ok(Quantity::from(amount));
        }
        let amount = compute_nexus_fee_amount(self.policy, bytes, instructions, gas)?;
        if let Some(read) = self.global
            && amount.scale() == 0
            && let Some(units) = amount.mantissa().try_to_u64()
        {
            read.amount.set(Some((bytes, instructions, gas, units)));
        }
        Ok(amount)
    }

    pub(super) fn currency(
        &self,
    ) -> Result<AssetDefinitionId, ExecutionAttemptError<NexusFeeAdmissionError>> {
        if matches!(self.scope, SumeragiRootScope::Dataspace { .. }) {
            return Ok(self.policy.fee_asset_id.clone());
        }
        crate::block::committed_network_xor_asset_definition(self.world)
            .map_err(ExecutionAttemptError::Deferred)?
            .filter(|pin| pin == &self.policy.fee_asset_id)
            .ok_or_else(|| {
                invalid("invalid Nexus fee asset; expected the committed global XOR identity")
                    .into()
            })
    }

    pub(super) fn private_scope(
        &self,
        route: Option<DataSpaceId>,
    ) -> Result<Option<DataSpaceId>, NexusFeeAdmissionError> {
        let SumeragiRootScope::Dataspace { dataspace_id, .. } = self.scope else {
            return Ok(None);
        };
        if route != Some(dataspace_id) {
            return Err(invalid(
                "private fee debit requires the exact captured root dataspace",
            ));
        }
        Ok(Some(dataspace_id))
    }
}

pub(super) fn permits_public_exemption(
    world: &impl WorldReadOnly,
) -> Result<bool, crate::execution_attempt::ExecutionDeferred> {
    Ok(
        crate::sumeragi::lanes::routing::read_routing_root_scope(world)?
            == Some(SumeragiRootScope::Global),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        query::store::LiveQueryStore,
        state::{State, World},
    };
    use iroha_data_model::{
        Registrable,
        account::Account,
        asset::{Asset, AssetDefinition},
        block::BlockHeader,
        domain::Domain,
        nexus::{DataSpaceCatalog, DataSpaceMetadata, LaneCatalog, LaneConfig, LaneVisibility},
        parameter::{CustomParameter, Parameter},
        transaction::TransactionBuilder,
    };
    use iroha_model_base::domain::DomainId;
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};
    use ivm_abi::error::VmDeferral;

    #[test]
    fn public_fee_event_text_tracks_colliding_ids_asset_and_chain_profile() {
        use iroha_data_model::account::address::ChainDiscriminantGuard;

        let network = |seed: u8| {
            iroha_data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(Hash::new([seed])),
            )
        };
        let definition = |name: &str| {
            AssetDefinitionId::derive_from_components(
                DomainId::parse_fully_qualified("app.publicfees").unwrap(),
                name.parse().unwrap(),
            )
        };
        let assets = [definition("rose"), definition("lily")];
        for (lineage, prefix) in [(1, 753), (1, 369), (2, 369), (1, 753)] {
            let _guard = ChainDiscriminantGuard::enter(prefix);
            for index in [0, 1, 2, 3, 4, 0, 0] {
                let mut bytes = ALICE_ID.id_bytes().to_array();
                *bytes.last_mut().unwrap() ^= index;
                let authority = AccountId::from_id_bytes(AccountIdBytes::parse(&bytes).unwrap());
                for asset in [&assets[0], &assets[0], &assets[1]] {
                    assert_eq!(
                        public_event_labels(&network(lineage), &authority, asset),
                        (authority.to_string(), asset.to_string())
                    );
                }
            }
        }
    }

    #[test]
    fn signed_fee_limits_match_full_decimal_order_at_every_scale() {
        let mut amounts = vec![
            Quantity::zero(),
            Quantity::one(),
            Quantity::from(u64::MAX),
            Quantity::from(u128::MAX),
            format!("1{}", "0".repeat(153)).parse().unwrap(),
            "34028236692093846346337460743176821145.6".parse().unwrap(),
        ];
        for scale in 1..=iroha_primitives::numeric::MAX_DECIMAL_SCALE {
            for mantissa in [1_u64, u64::MAX] {
                amounts.push(
                    Quantity::from_canonical_numeric(Numeric::try_new(mantissa, scale).unwrap())
                        .unwrap(),
                );
            }
        }
        let asset = iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id;
        for maximum in &amounts {
            let intent = FeePaymentIntent::authority(
                vec![FeeChargeLimit::new(
                    FeeChargeKind::Nexus,
                    asset.clone(),
                    maximum.clone(),
                )],
                None,
            );
            for amount in &amounts {
                let expected = amount > maximum;
                assert_eq!(fee_exceeds_limit(amount, maximum), expected);
                let charge = FeeChargeBound {
                    kind: FeeChargeKind::Nexus,
                    asset_definition_id: asset.clone(),
                    max_bound: amount.clone(),
                };
                let result = validate_signed_charge_limits(&intent, &[charge]);
                if expected {
                    assert!(matches!(
                        result,
                        Err(NexusFeeAdmissionError::Rejected {
                            code: FeeRejectionCode::SignedLimitExceeded,
                            ..
                        })
                    ));
                } else {
                    assert_eq!(result, Ok(()));
                }
            }
        }
    }

    #[test]
    fn global_fee_calculation_requires_exact_version_and_all_meter_inputs() {
        let world = World::new();
        let mut policy = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
        policy.base_fee = 1_u32.into();
        policy.per_byte_fee = "0.5".parse().unwrap();
        policy.per_instruction_fee = 3_u32.into();
        policy.per_gas_unit_fee = 4_u32.into();
        let mut parameters = crate::state::parameter_cell_block_for_testing(&world).unwrap();
        for parameter in [
            crate::sumeragi::lanes::routing::test_support::metadata(SumeragiRootScope::Global),
            Parameter::Custom(policy.clone().into_custom_parameter().unwrap()),
        ] {
            crate::state::set_parameter_cell_for_testing(
                &mut parameters,
                parameter,
                world.sccp_committee_generations.allocation_budget(),
            )
            .unwrap();
        }
        parameters.commit();
        let transaction = TransactionBuilder::new(
            iroha_data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"fee inputs")),
            ),
            ALICE_ID.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([iroha_data_model::isi::Transfer::asset_quantity(
            AssetId::new(policy.fee_asset_id.clone(), ALICE_ID.clone()),
            1_u32,
            iroha_test_samples::BOB_ID.clone(),
        )])
        .sign(ALICE_KEYPAIR.private_key());
        let input = ExecutionFeeInput::new(&transaction);
        let original = world.view();
        let captured = original.parameters().root_fees().unwrap();
        let fees = effective_for_input(&original, captured, Some(&input)).unwrap();
        let read = fees.global.unwrap();
        assert!(read.amount.get().is_none());
        for (bytes, count, gas) in [
            (400, 1, 42),
            (400, 1, 42),
            (401, 1, 42),
            (400, 2, 42),
            (400, 2, 41),
            (400, 2, u64::MAX),
        ] {
            assert_eq!(
                fees.amount(bytes, count, gas).unwrap().encode(),
                compute_nexus_fee_amount(captured, bytes, count, gas)
                    .unwrap()
                    .encode(),
            );
        }
        assert_eq!(read.amount.get(), Some((400, 2, 41, 371)));
        // An equal, separately owned schedule cannot identify the captured graph.
        assert!(
            effective_for_input(&original, &policy, Some(&input))
                .unwrap()
                .global
                .is_none()
        );
        let mut next = crate::state::parameter_cell_block_for_testing(&world).unwrap();
        policy.base_fee = 7_u32.into();
        crate::state::set_parameter_cell_for_testing(
            &mut next,
            Parameter::Custom(policy.into_custom_parameter().unwrap()),
            world.sccp_committee_generations.allocation_budget(),
        )
        .unwrap();
        next.commit();
        let replacement = world.view();
        assert!(input.global_read(&replacement).is_none());
        let current = replacement.parameters().root_fees().unwrap();
        let repriced = effective_for_input(&replacement, current, Some(&input)).unwrap();
        assert!(repriced.global.is_none());
        assert_eq!(
            repriced.amount(400, 2, 41).unwrap(),
            Quantity::from(377_u32)
        );
        let frozen = effective_for_input(&replacement, captured, Some(&input)).unwrap();
        assert!(frozen.global.is_none());
        assert_eq!(frozen.amount(400, 2, 41).unwrap(), Quantity::from(371_u32));
    }

    #[test]
    fn compact_fee_matches_ordered_decimal_charges_and_falls_back_on_wide_terms() {
        let mut policy = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
        for (base, bytes, instruction, gas, gas_used, fits) in [
            ("0", "0", "0", "0", 0, true),
            ("1", "2", "3", "4", 50, true),
            ("0.001", "0.1", "0.009", "0.00005", 19_800, true),
            ("0.2", "0", "0.8", "0.0000000000000000000000000001", 0, true),
            ("1", "0", "0", "0.00005", u64::MAX, true),
            (
                "340282366920938463463374607431768211455",
                "0",
                "0",
                "1",
                1,
                false,
            ),
            (
                "0",
                "0",
                "0",
                "340282366920938463463374607431768211455",
                2,
                false,
            ),
            (
                "340282366920938463463374607431768211456",
                "0",
                "0",
                "0",
                0,
                false,
            ),
            (
                "340282366920938463463374607431768211455",
                "0",
                "0.1",
                "0",
                0,
                false,
            ),
        ] {
            policy.base_fee = base.parse().unwrap();
            policy.per_byte_fee = bytes.parse().unwrap();
            policy.per_instruction_fee = instruction.parse().unwrap();
            policy.per_gas_unit_fee = gas.parse().unwrap();
            let terms = [
                (&policy.base_fee, 1),
                (&policy.per_byte_fee, 421),
                (&policy.per_instruction_fee, 1),
                (&policy.per_gas_unit_fee, gas_used),
            ];
            let mut expected = policy.base_fee.clone();
            for (rate, count) in &terms[1..] {
                let delta = rate.try_mul_decimal(&Numeric::from(*count)).unwrap();
                expected = expected.checked_add(&delta).unwrap();
            }
            let compact = compact_nexus_fee_amount(terms);
            assert_eq!(compact.as_ref(), fits.then_some(&expected));
            let actual = compute_nexus_fee_amount(&policy, 421, 1, gas_used).unwrap();
            assert_eq!(actual.encode(), expected.encode());
        }
        policy.per_byte_fee = format!("1{}", "0".repeat(153)).parse().unwrap();
        assert!(matches!(
            compute_nexus_fee_amount(&policy, 421, 1, 1),
            Err(ValidationFail::NotPermitted(reason)) if reason == "fee amount exceeds supported numeric bounds"
        ));
    }

    pub(crate) fn private_sponsor_before_selection() -> (
        State,
        DataSpaceId,
        AssetDefinitionId,
        Vec<iroha_crypto::KeyPair>,
    ) {
        let (state, ds, asset) = make_fixture(true, true, true);
        let scope = scope(&state.world_view()).unwrap();
        let keys = crate::runtime::child_admin::tests::install_foundation(&state, scope, true);
        (state, ds, asset, keys)
    }

    pub(crate) fn private_sponsor_fixture() -> (State, DataSpaceId, AssetDefinitionId) {
        let (state, ds, asset, _) = private_sponsor_before_selection();
        let change = crate::runtime::draft_addition(
            &state.world_view(),
            state.network_id,
            crate::runtime::catalog::additions::PRIVATE_SPONSORSHIP.module,
            4,
            [6; 32],
        )
        .expect("a signed child with clean custody can propose private sponsorship");
        assert_eq!(
            change.root,
            iroha_data_model::runtime::lifecycle::RootScopeV1::DataSpace(ds)
        );
        let catalog = state.world_view().dataspace_catalog().clone();
        let mut block = state.world.block();
        block.dataspace_catalog = catalog;
        let current = block.runtime_selection.get();
        let published =
            crate::runtime::change_set::PublishedDefinitions(&block.runtime_definitions);
        let applied = change.apply(current, &published).unwrap();
        crate::runtime::catalog::private_sponsorship::check_transition(
            &block,
            current,
            &applied.selection,
        )
        .unwrap();
        for (id, definition) in applied.published {
            block.runtime_definitions.insert(id, definition);
        }
        *block.runtime_selection.get_mut() = applied.selection;
        block.commit();
        (state, ds, asset)
    }

    #[test]
    fn private_fee_sponsor_cutover_requires_empty_separate_custody() {
        use iroha_test_samples::CARPENTER_ID;
        let (state, _, _) = make_fixture(true, true, true);
        let scope = scope(&state.world_view()).unwrap();
        crate::runtime::child_admin::tests::install_foundation(&state, scope, true);
        let module = crate::runtime::catalog::additions::PRIVATE_SPONSORSHIP.module;
        let catalog = state.world_view().dataspace_catalog().clone();
        let mut block = state.world.block();
        block.dataspace_catalog = catalog;
        let fees = block.parameters().root_fees().unwrap().clone();
        assert!(
            crate::runtime::draft_addition(&block, state.network_id, module, 4, [6; 32]).is_ok()
        );
        for (account, sink) in [
            (ALICE_ID.clone(), CARPENTER_ID.clone()),
            (CARPENTER_ID.clone(), CARPENTER_ID.clone()),
        ] {
            let next = RootFeePolicy {
                sponsor_vault_custody_account_id: account,
                fee_sink_account_id: sink,
                ..fees.clone()
            };
            block
                .set_parameter_for_testing(Parameter::Custom(next.into_custom_parameter().unwrap()))
                .unwrap();
            assert!(
                crate::runtime::draft_addition(&block, state.network_id, module, 4, [6; 32])
                    .is_err()
            );
        }
    }

    fn fixture(with_policy: bool, restricted: bool) -> (State, DataSpaceId, AssetDefinitionId) {
        make_fixture(with_policy, restricted, false)
    }

    fn make_fixture(
        with_policy: bool,
        restricted: bool,
        sponsored: bool,
    ) -> (State, DataSpaceId, AssetDefinitionId) {
        use iroha_test_samples::{BOB_ID, CARPENTER_ID, SAMPLE_GENESIS_ACCOUNT_ID};
        let ds = DataSpaceId::new(u64::MAX - 19);
        let domain = DomainId::parse_fully_qualified("app.privatefees").unwrap();
        let asset =
            AssetDefinitionId::derive_from_components(domain.clone(), "gas".parse().unwrap());
        let mut definition = AssetDefinition::numeric(
            asset.clone(),
            "Private gas",
            if restricted {
                AssetBalancePolicy::DataspaceRestricted
            } else {
                AssetBalancePolicy::Global
            },
            Some(domain.clone()),
        )
        .build(&ALICE_ID);
        definition.total_quantity = Quantity::from(1000_u32);
        let mut accounts = vec![Account::new(ALICE_ID.clone()).build(&ALICE_ID)];
        if sponsored {
            for id in [&*BOB_ID, &*CARPENTER_ID, &*SAMPLE_GENESIS_ACCOUNT_ID] {
                accounts.push(Account::new(id.clone()).build(&ALICE_ID));
            }
        }
        let world = World::with_assets(
            [Domain::new(domain).build(&ALICE_ID)],
            accounts,
            [definition],
            [Asset::new(
                AssetId::with_scope(
                    asset.clone(),
                    ALICE_ID.clone(),
                    if restricted {
                        AssetBalanceScope::Dataspace(ds)
                    } else {
                        AssetBalanceScope::Global
                    },
                ),
                Quantity::from(1000_u32),
            )],
            [],
        );
        let scope = SumeragiRootScope::Dataspace {
            parent_network_id: iroha_data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"fee parent")),
            ),
            dataspace_id: ds,
        };
        let mut parameters = crate::state::parameter_cell_block_for_testing(&world).unwrap();
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            crate::sumeragi::lanes::routing::test_support::metadata(scope),
            world.sccp_committee_generations.allocation_budget(),
        )
        .expect("valid fixture parameters");
        if with_policy {
            crate::state::set_parameter_cell_for_testing(
                &mut parameters,
                Parameter::Custom(
                    RootFeePolicy {
                        fee_asset_id: asset.clone(),
                        // The sponsor may rekey after closure. The fee sink
                        // must retain its identity independently of programs.
                        fee_sink_account_id: if sponsored {
                            SAMPLE_GENESIS_ACCOUNT_ID.clone()
                        } else {
                            iroha_config::parameters::defaults::nexus::fees::genesis_policy()
                                .fee_sink_account_id
                        },
                        sponsor_vault_custody_account_id: if sponsored {
                            CARPENTER_ID.clone()
                        } else {
                            iroha_config::parameters::defaults::nexus::fees::genesis_policy()
                                .sponsor_vault_custody_account_id
                        },
                        base_fee: 2_u32.into(),
                        per_byte_fee: Quantity::zero(),
                        per_instruction_fee: 3_u32.into(),
                        per_gas_unit_fee: 4_u32.into(),
                        ..iroha_config::parameters::defaults::nexus::fees::genesis_policy()
                    }
                    .into_custom_parameter()
                    .unwrap(),
                ),
                world.sccp_committee_generations.allocation_budget(),
            )
            .expect("valid fixture parameters");
        }
        parameters.commit();
        let mut nexus = iroha_config::parameters::actual::Nexus::default();
        nexus.dataspace_catalog = DataSpaceCatalog::new(vec![DataSpaceMetadata {
            id: ds,
            alias: "privatefees".into(),
            description: None,
            fault_tolerance: 1,
        }])
        .unwrap();
        nexus.configured_dataspace_catalog = nexus.dataspace_catalog.clone();
        nexus.lane_catalog = LaneCatalog::new(
            std::num::NonZeroU32::new(1).unwrap(),
            vec![LaneConfig {
                dataspace_id: ds,
                visibility: LaneVisibility::Restricted,
                ..LaneConfig::default()
            }],
        )
        .unwrap();
        nexus.configured_lane_catalog = nexus.lane_catalog.clone();
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
        nexus.routing_policy.default_dataspace = ds;
        nexus.fees.fee_asset_id = asset.clone();
        let state = State::new_with_nexus_for_testing(world, nexus, LiveQueryStore::start_test());
        if !with_policy {
            let mut parameters =
                crate::state::parameter_cell_block_for_testing(&state.world).unwrap();
            let mut malformed = parameters.get().get().clone();
            malformed
                .remove_custom_parameter(&RootFeePolicy::parameter_id())
                .expect("root fee policy removal is permitted")
                .expect("fixture authors the removed root fee policy");
            let retained =
                crate::pipeline_gas_policy::RetainedStateParameters::try_copy_for_testing(
                    &malformed,
                    state.world.sccp_committee_generations.allocation_budget(),
                )
                .expect("funded malformed original fee-policy fixture");
            *parameters.get_mut() = retained;
            parameters.commit();
        }
        (state, ds, asset)
    }

    #[test]
    fn exact_original_fee_owner_survives_pending_and_applied_siblings_without_allocation() {
        let (state, _, _) = fixture(true, true);
        let original_view = state.world.parameters.view();
        let original = original_view.get().clone();
        let before = original.root_fees().unwrap();
        let mut next = before.clone();
        next.base_fee = Quantity::from(17_u32);
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
        {
            let mut tx = block.transaction();
            tx.world
                .set_parameter_for_testing(Parameter::Custom(
                    next.clone().into_custom_parameter().unwrap(),
                ))
                .unwrap();
            assert_eq!(tx.world.parameters().root_fees(), Some(&next));
            assert_eq!(
                crate::test_allocations::allocations_during(|| {
                    let retained = execution_parameters(&tx).clone();
                    assert!(retained.same_version(&original));
                    assert!(std::ptr::eq(
                        captured_execution_policy(&retained, &tx.nexus.fees).unwrap(),
                        before
                    ));
                    assert!(std::ptr::eq(execution_policy(&tx).unwrap(), before));
                }),
                0
            );
            tx.apply();
        }
        {
            let sibling = block.transaction();
            assert_eq!(sibling.world.parameters().root_fees(), Some(&next));
            assert!(std::ptr::eq(execution_policy(&sibling).unwrap(), before));
            assert!(std::ptr::eq(
                quote_policy(&sibling.world).unwrap(),
                sibling.world.parameters().root_fees().unwrap()
            ));
        }
        drop(block);
        assert!(original.same_version(state.world.parameters.view().get()));
        // Explicitly publish the same complete policy in a new parameter-only fixture
        // generation. The old snapshot must remain exact while the new block borrows it.
        let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world).unwrap();
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            Parameter::Custom(next.clone().into_custom_parameter().unwrap()),
            state.world.sccp_committee_generations.allocation_budget(),
        )
        .unwrap();
        parameters.commit();
        let mut next_block =
            state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
        let tx = next_block.transaction();
        assert_eq!(execution_policy(&tx).unwrap(), &next);
        assert_eq!(original_view.get().root_fees(), Some(before));
    }

    #[test]
    fn initial_genesis_sponsor_custody_requires_the_authored_policy() {
        let (state, _, _) = fixture(true, true);
        let mut block = state.block(BlockHeader::new(1.try_into().unwrap(), None, None, 0, 0));
        let mut tx = block.transaction();
        assert!(is_initial_genesis_context(&tx));
        let frozen = execution_policy(&tx).unwrap().clone();
        let mut authored = frozen.clone();
        authored.sponsor_vault_custody_account_id = ALICE_ID.clone();
        assert_ne!(
            authored.sponsor_vault_custody_account_id,
            frozen.sponsor_vault_custody_account_id
        );
        tx.world
            .set_parameter_for_testing(Parameter::Custom(
                authored.clone().into_custom_parameter().unwrap(),
            ))
            .unwrap();
        assert_eq!(
            sponsor_vault_custody(&tx).unwrap(),
            &authored.sponsor_vault_custody_account_id
        );
        assert!(std::ptr::eq(
            execution_custody_policy(&tx).unwrap(),
            tx.world.parameters().root_fees().unwrap(),
        ));
        assert_eq!(*execution_policy(&tx).unwrap(), frozen);
        let mut malformed = tx.world.parameters.get().get().clone();
        malformed
            .remove_custom_parameter(&RootFeePolicy::parameter_id())
            .expect("root fee policy removal is permitted")
            .expect("fixture authors the removed root fee policy");
        let retained = crate::pipeline_gas_policy::RetainedStateParameters::try_copy_for_testing(
            &malformed,
            tx.world.sccp_committee_generations.allocation_budget(),
        )
        .expect("funded malformed original fee-policy fixture");
        *tx.world.parameters.get_mut() = retained;
        let error = execution_custody_policy(&tx).unwrap_err();
        assert!(matches!(
            &error,
            InstructionExecutionError::InvariantViolation(_)
        ));
        assert!(
            error.to_string().contains(
                "initial genesis execution custody requires its authored root fee policy"
            )
        );
        assert!(sponsor_vault_custody(&tx).is_err());
        assert_eq!(*execution_policy(&tx).unwrap(), frozen);
    }
    #[test]
    fn ordinary_sponsor_custody_keeps_the_captured_predecessor() {
        let (state, _, _) = fixture(true, true);
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
        let mut tx = block.transaction();
        assert!(!is_initial_genesis_context(&tx));
        let frozen = execution_policy(&tx).unwrap().clone();
        let mut different = frozen.clone();
        different.sponsor_vault_custody_account_id = ALICE_ID.clone();
        assert_ne!(
            different.sponsor_vault_custody_account_id,
            frozen.sponsor_vault_custody_account_id
        );
        // Direct fixture mutation deliberately differs from the predecessor. A normal
        // SetParameter rejects post-genesis custody changes before reaching this state.
        tx.world
            .set_parameter_for_testing(Parameter::Custom(
                different.into_custom_parameter().unwrap(),
            ))
            .unwrap();
        assert_eq!(
            sponsor_vault_custody(&tx).unwrap(),
            &frozen.sponsor_vault_custody_account_id
        );
        assert_eq!(*execution_policy(&tx).unwrap(), frozen);
    }

    #[test]
    fn execution_custody_policy_refuses_original_absence_despite_pending_policy() {
        let (state, _, _) = fixture(false, true);
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
        let mut tx = block.transaction();
        assert!(!is_initial_genesis_context(&tx));
        assert!(execution_policy(&tx).is_err());
        let authored = tx.nexus.fees.clone();
        tx.world
            .set_parameter_for_testing(Parameter::Custom(authored.into_custom_parameter().unwrap()))
            .unwrap();
        assert!(tx.world.parameters().root_fees().is_some());
        let error = execution_custody_policy(&tx).unwrap_err();
        assert!(matches!(
            &error,
            InstructionExecutionError::InvariantViolation(_)
        ));
        assert!(
            error
                .to_string()
                .contains("original committed root fee policy is absent")
        );
        assert!(sponsor_vault_custody(&tx).is_err());
    }
    #[test]
    fn committed_policy_validation_uses_exact_world_projection() {
        let (state, _, _) = fixture(true, true);
        let view = state.view();
        let world = view.world();
        assert!(std::ptr::eq(world.parameters(), world.parameters.get()));
        assert!(std::ptr::eq(
            world.parameters().get(),
            world.parameters.get().get()
        ));
        validate_committed(world).unwrap();

        let (missing, _, _) = fixture(false, true);
        assert!(validate_committed(missing.view().world()).is_err());
        let (wrong_scope, _, _) = fixture(true, false);
        assert!(validate_committed(wrong_scope.view().world()).is_err());
        assert!(validate_committed(&World::new().view()).is_err());
    }

    #[test]
    fn private_fee_policy_is_frozen_before_transaction_parameter_writes() {
        let (state, _, asset) = fixture(true, true);
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
        let mut tx = block.transaction();
        let before = execution_policy(&tx).unwrap().clone();
        let frozen_gas = tx.pipeline.gas.clone();
        let mut next = before.clone();
        next.base_fee = 7_u32.into();
        next.per_gas_unit_fee = 9_u32.into();
        tx.world
            .set_parameter_for_testing(Parameter::Custom(
                next.clone().into_custom_parameter().unwrap(),
            ))
            .unwrap();
        Executor::validate_root_fee_policy(&mut tx, None).unwrap();
        assert_eq!(tx.world.parameters().root_fees(), Some(&next));
        assert_eq!(*execution_policy(&tx).unwrap(), before);
        assert_eq!(execution_policy(&tx).unwrap().fee_asset_id, asset);
        assert_eq!(tx.pipeline.gas, frozen_gas);
        let original_parameters = tx.world.parameters().clone();
        assert!(
            tx.world
                .set_parameter_for_testing(Parameter::Custom(CustomParameter::new(
                    RootFeePolicy::parameter_id(),
                    iroha_primitives::json::Json::new("malformed policy"),
                )))
                .is_err()
        );
        assert_eq!(tx.world.parameters(), &original_parameters);
        assert_eq!(*execution_policy(&tx).unwrap(), before);
        assert_eq!(tx.pipeline.gas, frozen_gas);
    }

    #[test]
    fn committed_private_schedule_ignores_local_zero_rates_and_quotes_exact_scoped_asset() {
        let (state, ds, asset) = fixture(true, true);
        let view = state.view();
        let mut nexus = view.nexus().clone();
        nexus.fees.base_fee = Quantity::zero();
        nexus.fees.per_gas_unit_fee = Quantity::zero();
        nexus.fees.fee_asset_id =
            iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id;
        let transaction = TransactionBuilder::new(
            *view.network_id(),
            ALICE_ID.clone(),
            FeePaymentIntent::authority(vec![], None),
        )
        .with_instructions([iroha_data_model::isi::Log::new(
            iroha_logger::Level::INFO,
            "private paid work".into(),
        )])
        .sign(ALICE_KEYPAIR.private_key());
        let quote = quote_nexus_fee_admission_draft(
            view.world(),
            &nexus,
            &Pipeline::default(),
            &crate::gas::DEFAULT_ZK_GAS,
            transaction.payload(),
            &iroha_data_model::account::AuthorityWitness::try_from_key(ALICE_KEYPAIR.public_key())
                .expect("signer witness"),
            0,
            crate::smartcontracts::isi::sccp::hold::committed_time_ms(&view)
                .expect("original committed fixture time"),
            2,
            Some(ds),
        )
        .unwrap();
        assert_eq!(quote.quote.charges.len(), 1);
        assert_eq!(quote.quote.charges[0].asset_definition_id, asset);
        assert!(!quote.quote.charges[0].max_bound.is_zero());
        assert_eq!(
            quote.quote.authority_charge_assets[&FeeChargeKind::Nexus].scope,
            AssetBalanceScope::Dataspace(ds)
        );
        let checked =
            effective(view.world(), view.world().parameters().root_fees().unwrap()).unwrap();
        assert!(checked.private_scope(None).is_err());
        assert!(checked.private_scope(Some(DataSpaceId::UNIVERSAL)).is_err());
        assert!(!permits_public_exemption(view.world()).unwrap());
    }

    #[test]
    fn private_fee_readers_preserve_local_scope_decode_refusal_and_retry() {
        let (state, ds, asset) = fixture(true, true);
        let view = state.view();
        let captured = view
            .world()
            .parameters()
            .root_fees()
            .expect("the fixture authors its committed private fee policy");
        let original = effective(view.world(), captured).unwrap();
        for reader in 0..4 {
            let refused = norito::with_decode_limits_scope(
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
                || {
                    match reader {
                        0 => quote_policy(view.world()).map(|_| ()),
                        1 => effective(view.world(), captured).map(|_| ()),
                        2 => effective(view.world(), captured)
                            .and_then(|fees| fees.currency())
                            .map(|_| ()),
                        _ => effective(view.world(), captured)
                            .and_then(|fees| fees.private_scope(Some(ds)).map_err(Into::into))
                            .map(|_| ()),
                    }
                    .unwrap_err()
                },
            );
            assert!(
                matches!(refused, ExecutionAttemptError::Deferred(_)),
                "reader {reader}: {refused:?}"
            );
        }
        let retried = effective(view.world(), captured).unwrap();
        assert_eq!(retried.scope, original.scope);
        assert_eq!(retried.policy, original.policy);
        // The original successful read funds every use against the same borrowed World.
        let no_new_read = original_fee_decode_context(&state.ivm_execution_budget(), 0);
        no_new_read.with(|| {
            assert_eq!(retried.currency().unwrap(), asset);
            assert_eq!(retried.private_scope(Some(ds)).unwrap(), Some(ds));
            assert!(retried.private_scope(None).is_err());
        });
        assert_eq!(no_new_read.consumed_allocated_bytes(), 0);
        assert!(!permits_public_exemption(view.world()).unwrap());
    }

    fn original_fee_decode_context(
        pool: &iroha_allocation::AllocationBudget,
        bytes: usize,
    ) -> norito::core::DecodeBudgetContext {
        norito::core::DecodeBudgetContext::try_new_owned(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, 128),
            pool,
        )
        .expect("actual State pool funds the original decode counter")
    }

    fn original_private_root_demand(
        world: &impl WorldReadOnly,
        pool: &iroha_allocation::AllocationBudget,
    ) -> usize {
        let calibration = original_fee_decode_context(pool, usize::MAX);
        assert!(matches!(
            calibration
                .with(|| crate::sumeragi::lanes::routing::read_routing_root_scope(world))
                .unwrap(),
            Some(SumeragiRootScope::Dataspace { .. })
        ));
        let bytes = usize::try_from(calibration.consumed_allocated_bytes()).unwrap();
        assert!(
            bytes > 0,
            "the real root prelude must be measured before policy refusal"
        );
        bytes
    }

    #[test]
    fn committed_policy_projection_preserves_original_decode_refusal_and_retry() {
        let (state, _, _) = fixture(true, true);
        let view = state.view();
        let pool = state.ivm_execution_budget();
        let parameter = view
            .world()
            .parameters()
            .custom()
            .get(&RootFeePolicy::parameter_id())
            .unwrap()
            .clone();
        // This component fixture exercises the mutable authoring projection;
        // committed readers retain the immutable original-pool wrapper above it.
        let original = view.world().parameters().get().clone();
        for restore in [false, true] {
            let baseline = pool.reserved_bytes();
            let context = original_fee_decode_context(&pool, 0);
            let funded = pool.reserved_bytes();
            assert!(funded > baseline);
            let mut owner = original.clone();
            let error = context
                .with(|| {
                    norito::core::classify_decode_attempt(|| {
                        if restore {
                            crate::pipeline_gas_policy::StateParameters::try_from(
                                (**view.world().parameters().get()).clone(),
                            )
                            .map(|_| ())
                        } else {
                            owner.set_parameter(Parameter::Custom(parameter.clone()))
                        }
                    })
                })
                .unwrap_err();
            assert_eq!(
                owner, original,
                "refused source and cached projection remain atomic"
            );
            let refused = crate::execution_attempt::canonical_decode_attempt_error(
                error,
                std::convert::identity,
            );
            let ExecutionAttemptError::Deferred(owner) = refused else {
                panic!("actual policy producer must retain decoder cause: {refused:?}");
            };
            let original_cause = owner
                .decode_refusal()
                .expect("original policy parser owner")
                .clone();
            assert_eq!(
                original_cause.kind(),
                norito::core::DecodeLocalRefusalKind::EnclosingLimit
            );
            assert!(
                matches!(original_cause.resource_error(), norito::core::DecodeResourceError::TotalAllocationExceeded { attempted, limit } if attempted > limit && limit == 0)
            );
            assert!(owner.allocation_refusal().is_none());
            assert!(owner.allocator_refusal().is_none());
            drop(context);
            assert_eq!(
                pool.reserved_bytes(),
                funded,
                "the exported cause keeps its original counter funded"
            );
            let mut exported = None;
            let allocations = crate::test_allocations::allocations_during(|| {
                exported = Some(owner.into_vm_error())
            });
            assert_eq!(allocations, 0);
            let ivm::VMError::Deferred(VmDeferral::DecodeDeferred(exported)) = exported.unwrap()
            else {
                panic!("preserve actual decoder owner");
            };
            assert_eq!(exported, original_cause);
            let mut retry = original.clone();
            retry
                .set_parameter(Parameter::Custom(parameter.clone()))
                .unwrap();
            assert_eq!(retry, original);
            assert_eq!(
                crate::pipeline_gas_policy::StateParameters::try_from(
                    (**view.world().parameters().get()).clone()
                )
                .unwrap(),
                original
            );
            drop((exported, original_cause));
            assert_eq!(pool.reserved_bytes(), baseline);
        }
    }

    #[test]
    fn committed_parameter_install_preserves_original_policy_decode_refusal() {
        use crate::smartcontracts::Execute as _;
        use iroha_data_model::isi::SetParameter;

        let (state, _, _) = fixture(true, true);
        let pool = state.ivm_execution_budget();
        let view = state.view();
        // Fund the complete signed-root prelude, so the first unfunded allocation
        // belongs to the actual custom-policy parser in SetParameter::execute.
        let root_bytes = original_private_root_demand(view.world(), &pool);
        let before = view.world().parameters().clone();
        let mut next = before.root_fees().unwrap().clone();
        next.base_fee = 7_u32.into();
        let parameter = next.clone().into_custom_parameter().unwrap();
        let instruction = SetParameter::new(Parameter::Custom(parameter.clone()));
        drop(view);
        {
            let mut block =
                state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
            let mut tx = block.transaction();
            let context = original_fee_decode_context(&pool, root_bytes);
            assert!(
                context
                    .with(|| instruction.clone().execute(&ALICE_ID, &mut tx))
                    .is_err()
            );
            assert_eq!(
                context.consumed_allocated_bytes(),
                u64::try_from(root_bytes).unwrap()
            );
            assert_eq!(
                tx.world.parameters(),
                &before,
                "refused input and projection remain atomic"
            );
            assert_eq!(
                *execution_policy(&tx).unwrap(),
                *before.root_fees().unwrap()
            );
            let original = tx
                .borrow_execution_deferral()
                .expect("actual parameter installer records a local refusal")
                .decode_refusal()
                .expect("actual policy parser retains its original owner")
                .clone();
            assert_eq!(
                original.kind(),
                norito::core::DecodeLocalRefusalKind::EnclosingLimit
            );
            assert!(matches!(original.resource_error(),
                norito::core::DecodeResourceError::TotalAllocationExceeded { attempted, limit }
                if attempted > limit && limit == u64::try_from(root_bytes).unwrap()));
            drop(context);
            let moved = tx.ensure_execution_ready().unwrap_err();
            assert_eq!(moved.decode_refusal(), Some(&original));
            assert!(moved.allocation_refusal().is_none());
            assert!(moved.allocator_refusal().is_none());
            assert!(tx.is_execution_deferred());
        }
        // The same signed policy bytes succeed only in a new, fully funded attempt.
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
        let mut retry = block.transaction();
        instruction.execute(&ALICE_ID, &mut retry).unwrap();
        assert!(!retry.is_execution_deferred());
        assert_eq!(retry.world.parameters().root_fees(), Some(&next));
        assert_eq!(
            retry
                .world
                .parameters()
                .custom()
                .get(&RootFeePolicy::parameter_id()),
            Some(&parameter)
        );
        assert_eq!(
            *execution_policy(&retry).unwrap(),
            *before.root_fees().unwrap(),
            "the current block keeps predecessor fees"
        );

        let malformed = SetParameter::new(Parameter::Custom(CustomParameter::new(
            RootFeePolicy::parameter_id(),
            "{}".parse::<iroha_primitives::json::Json>().unwrap(),
        )));
        assert!(malformed.execute(&ALICE_ID, &mut retry).is_err());
        assert!(
            !retry.is_execution_deferred(),
            "invalid source bytes remain a deterministic rejection"
        );
        assert_eq!(retry.world.parameters().root_fees(), Some(&next));
        assert_eq!(
            retry
                .world
                .parameters()
                .custom()
                .get(&RootFeePolicy::parameter_id()),
            Some(&parameter)
        );
    }

    #[test]
    fn private_fee_validation_retains_original_scope_refusal_before_changing_fees_or_gas() {
        let (state, ds, asset) = fixture(true, true);
        let pool = state.ivm_execution_budget();
        let view = state.view();
        let root_bytes = original_private_root_demand(view.world(), &pool) - 1;
        let id = RootFeePolicy::parameter_id();
        let source = view
            .world()
            .parameters()
            .custom()
            .get(&id)
            .unwrap()
            .payload()
            .get()
            .to_owned();
        drop(view);
        {
            let mut block =
                state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
            let mut tx = block.transaction();
            let before = execution_policy(&tx).unwrap().clone();
            let gas = tx.pipeline.gas.clone();
            let context = original_fee_decode_context(&pool, root_bytes);
            assert!(
                context
                    .with(|| Executor::validate_root_fee_policy(&mut tx, None))
                    .is_err()
            );
            assert!(context.consumed_allocated_bytes() <= u64::try_from(root_bytes).unwrap());
            let original = tx
                .borrow_execution_deferral()
                .expect("live State bridge keeps original")
                .decode_refusal()
                .expect("actual policy scope")
                .clone();
            assert!(
                matches!(original.resource_error(), norito::core::DecodeResourceError::TotalAllocationExceeded { attempted, limit } if attempted > limit && limit == u64::try_from(root_bytes).unwrap())
            );
            drop(context);
            let moved = tx.ensure_execution_ready().unwrap_err();
            assert_eq!(moved.decode_refusal(), Some(&original));
            assert!(tx.is_execution_deferred());
            assert!(tx.borrow_execution_deferral().is_none());
            assert_eq!(
                execution_policy(&tx).unwrap().fee_asset_id,
                before.fee_asset_id
            );
            assert_eq!(
                execution_policy(&tx).unwrap().fee_sink_account_id,
                before.fee_sink_account_id
            );
            assert_eq!(execution_policy(&tx).unwrap().base_fee, before.base_fee);
            assert_eq!(
                execution_policy(&tx).unwrap().per_byte_fee,
                before.per_byte_fee
            );
            assert_eq!(
                execution_policy(&tx).unwrap().per_instruction_fee,
                before.per_instruction_fee
            );
            assert_eq!(
                execution_policy(&tx).unwrap().per_gas_unit_fee,
                before.per_gas_unit_fee
            );
            assert_eq!(
                execution_policy(&tx)
                    .unwrap()
                    .sponsor_vault_custody_account_id,
                before.sponsor_vault_custody_account_id
            );
            assert_eq!(
                execution_policy(&tx)
                    .unwrap()
                    .successful_claim_fee_exempt_authorities,
                before.successful_claim_fee_exempt_authorities
            );
            assert_eq!(tx.pipeline.gas, gas);
            let scoped = AssetId::with_scope(
                asset.clone(),
                ALICE_ID.clone(),
                AssetBalanceScope::Dataspace(ds),
            );
            assert_eq!(
                tx.world.assets().get(&scoped).unwrap().as_ref(),
                &Quantity::from(1000_u32)
            );
            assert_eq!(
                tx.world.asset_definition(&asset).unwrap().total_quantity(),
                &Quantity::from(1000_u32)
            );
            assert_eq!(
                tx.world
                    .parameters()
                    .custom()
                    .get(&id)
                    .unwrap()
                    .payload()
                    .get(),
                &source
            );
        }
        // Retry the identical immutable source in a fresh transaction: refused State is sticky.
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
        let mut retry = block.transaction();
        let gas = retry.pipeline.gas.clone();
        Executor::validate_root_fee_policy(&mut retry, None).unwrap();
        assert!(!retry.is_execution_deferred());
        assert_eq!(
            execution_policy(&retry).unwrap().base_fee,
            Quantity::from(2_u32)
        );
        assert_eq!(
            execution_policy(&retry).unwrap().per_gas_unit_fee,
            Quantity::from(4_u32)
        );
        assert_eq!(retry.pipeline.gas, gas);
        assert_eq!(
            retry
                .world
                .parameters()
                .custom()
                .get(&id)
                .unwrap()
                .payload()
                .get(),
            &source
        );
    }

    #[test]
    fn private_fee_burn_debits_local_balance_and_supply_with_signed_limits() {
        let (state, ds, asset) = fixture(true, true);
        let transaction = TransactionBuilder::new(
            *state.view().network_id(),
            ALICE_ID.clone(),
            FeePaymentIntent::authority(
                vec![FeeChargeLimit::new(
                    FeeChargeKind::Nexus,
                    asset.clone(),
                    Quantity::from(9_u32),
                )],
                None,
            ),
        )
        .with_instructions([iroha_data_model::isi::Log::new(
            iroha_logger::Level::INFO,
            "charge".into(),
        )])
        .sign(ALICE_KEYPAIR.private_key());
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
        let mut tx = block.transaction();
        tx.current_dataspace_id = Some(ds);
        tx.world.current_dataspace_id = Some(ds);
        // Supply the exact signed owner captured by Network execution before fee settlement.
        tx.current_entrypoint_index = Some(0);
        tx.current_network_entrypoint_hash = Some(transaction.hash_as_entrypoint());
        tx.current_tx_hash = Some(transaction.hash());
        tx.tx_call_hash = Some(Hash::from(transaction.hash_as_entrypoint()));
        tx.current_lane_id = Some(iroha_model_base::topology::LaneId::SINGLE);
        let tx_bytes_len = iroha_data_model::transaction::fee_metered_bytes(&transaction).unwrap();
        Executor::charge_nexus_fees(&mut tx, &ALICE_ID, &transaction, None, tx_bytes_len, 1, 1)
            .unwrap();
        let scoped = AssetId::with_scope(
            asset.clone(),
            ALICE_ID.clone(),
            AssetBalanceScope::Dataspace(ds),
        );
        assert_eq!(
            tx.world.assets().get(&scoped).unwrap().as_ref(),
            &Quantity::from(991_u32)
        );
        assert_eq!(
            tx.world.asset_definition(&asset).unwrap().total_quantity(),
            &Quantity::from(991_u32)
        );
        assert!(
            tx.world
                .assets()
                .get(&AssetId::new(asset, ALICE_ID.clone()))
                .is_none()
        );
        assert_eq!(tx.current_dataspace_id, Some(ds));
        assert_eq!(tx.world.current_dataspace_id, Some(ds));
    }

    /// The Nexus fee receipt accepts only the transaction's `fee_metered_bytes` as its byte
    /// input (`specs/account_id_commitment.md` section 5.8). Omitting the witness or adding
    /// one byte is refused before any debit, even under a zero per-byte rate.
    #[test]
    fn nexus_fee_receipt_requires_the_fee_metered_bytes() {
        let (state, ds, asset) = fixture(true, true);
        let transaction = TransactionBuilder::new(
            *state.view().network_id(),
            ALICE_ID.clone(),
            FeePaymentIntent::authority(
                vec![FeeChargeLimit::new(
                    FeeChargeKind::Nexus,
                    asset.clone(),
                    Quantity::from(9_u32),
                )],
                None,
            ),
        )
        .with_instructions([iroha_data_model::isi::Log::new(
            iroha_logger::Level::INFO,
            "metered receipt".into(),
        )])
        .sign(ALICE_KEYPAIR.private_key());
        let metered = iroha_data_model::transaction::fee_metered_bytes(&transaction).unwrap();
        let payload_bytes = norito::canonical_frame_len(transaction.payload()).unwrap();
        let witness_bytes = transaction.carried_authority_witness().encode().len();
        assert_eq!(metered, payload_bytes + witness_bytes);
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
        let mut tx = block.transaction();
        tx.current_dataspace_id = Some(ds);
        tx.world.current_dataspace_id = Some(ds);
        tx.current_entrypoint_index = Some(0);
        tx.current_network_entrypoint_hash = Some(transaction.hash_as_entrypoint());
        tx.current_tx_hash = Some(transaction.hash());
        tx.tx_call_hash = Some(Hash::from(transaction.hash_as_entrypoint()));
        tx.current_lane_id = Some(iroha_model_base::topology::LaneId::SINGLE);
        let scoped = AssetId::with_scope(
            asset.clone(),
            ALICE_ID.clone(),
            AssetBalanceScope::Dataspace(ds),
        );
        for invalid in [payload_bytes, metered + 1] {
            let error =
                Executor::charge_nexus_fees(&mut tx, &ALICE_ID, &transaction, None, invalid, 1, 1)
                    .unwrap_err();
            assert_eq!(
                error,
                ValidationFail::InternalError(
                    "actual Nexus receipt has invalid amount, metering or bound".to_owned()
                )
            );
            assert_eq!(
                tx.world.assets().get(&scoped).unwrap().as_ref(),
                &Quantity::from(1000_u32)
            );
        }
        Executor::charge_nexus_fees(&mut tx, &ALICE_ID, &transaction, None, metered, 1, 1).unwrap();
        assert_eq!(
            tx.world.assets().get(&scoped).unwrap().as_ref(),
            &Quantity::from(991_u32)
        );
    }

    #[test]
    fn warm_transfer_fee_receipt_checks_owner_and_billed_length_before_debit() {
        let (state, ds, asset) = fixture(true, true);
        let scoped = AssetId::with_scope(
            asset.clone(),
            ALICE_ID.clone(),
            AssetBalanceScope::Dataspace(ds),
        );
        let transaction = TransactionBuilder::new(
            *state.view().network_id(),
            ALICE_ID.clone(),
            FeePaymentIntent::authority(
                vec![FeeChargeLimit::new(
                    FeeChargeKind::Nexus,
                    asset,
                    Quantity::from(9_u32),
                )],
                None,
            ),
        )
        .with_instructions([iroha_data_model::isi::Transfer::asset_quantity(
            scoped.clone(),
            1_u32,
            iroha_test_samples::BOB_ID.clone(),
        )])
        .sign(ALICE_KEYPAIR.private_key());
        let input = ExecutionFeeInput::new(&transaction);
        let metered = fee_metered_bytes(&transaction).unwrap();
        assert_eq!(input.metered_bytes().unwrap(), metered);
        assert_eq!(input.bytes.get().unwrap().1, metered);

        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
        let mut tx = block.transaction();
        tx.current_dataspace_id = Some(ds);
        tx.world.current_dataspace_id = Some(ds);
        tx.current_entrypoint_index = Some(0);
        tx.current_network_entrypoint_hash = Some(transaction.hash_as_entrypoint());
        tx.current_tx_hash = Some(transaction.hash());
        tx.tx_call_hash = Some(Hash::from(transaction.hash_as_entrypoint()));
        tx.current_lane_id = Some(iroha_model_base::topology::LaneId::SINGLE);
        let mut settle = |authority: &AccountId, bytes| {
            let result =
                Executor::charge_nexus_fee_input(&mut tx, authority, &input, None, bytes, 1, 1);
            assert!(input.global_fees.get().is_none());
            if result.is_err() {
                assert!(tx.pending_nexus_fee_receipt.is_none());
                assert_eq!(
                    tx.world.assets().get(&scoped).unwrap().as_ref(),
                    &Quantity::from(1000_u32)
                );
            }
            result
        };
        assert!(matches!(
            settle(&iroha_test_samples::BOB_ID, metered),
            Err(ValidationFail::InternalError(reason)) if reason.contains("signed execution owner")
        ));
        for wrong in [
            norito::canonical_frame_len(transaction.payload()).unwrap(),
            metered + 1,
        ] {
            assert!(matches!(
                settle(&ALICE_ID, wrong),
                Err(ValidationFail::InternalError(reason)) if reason.contains("invalid amount, metering or bound")
            ));
        }
        settle(&ALICE_ID, metered).unwrap();
        assert!(tx.pending_nexus_fee_receipt.is_some());
        assert_eq!(
            tx.world.assets().get(&scoped).unwrap().as_ref(),
            &Quantity::from(991_u32)
        );
    }

    #[test]
    fn private_fee_limits_and_funding_reject_before_any_balance_or_supply_change() {
        for (limit, gas) in [(8_u32, 1_u64), (2000, 300)] {
            let (state, ds, asset) = fixture(true, true);
            let signed = TransactionBuilder::new(
                *state.view().network_id(),
                ALICE_ID.clone(),
                FeePaymentIntent::authority(
                    vec![FeeChargeLimit::new(
                        FeeChargeKind::Nexus,
                        asset.clone(),
                        limit.into(),
                    )],
                    None,
                ),
            )
            .with_instructions([iroha_data_model::isi::Log::new(
                iroha_logger::Level::INFO,
                "bounded paid work".into(),
            )])
            .sign(ALICE_KEYPAIR.private_key());
            let mut block =
                state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
            let mut tx = block.transaction();
            tx.current_dataspace_id = Some(ds);
            tx.world.current_dataspace_id = Some(ds);
            tx.current_entrypoint_index = Some(0);
            tx.current_network_entrypoint_hash = Some(signed.hash_as_entrypoint());
            tx.current_tx_hash = Some(signed.hash());
            tx.tx_call_hash = Some(Hash::from(signed.hash_as_entrypoint()));
            tx.current_lane_id = Some(iroha_model_base::topology::LaneId::SINGLE);
            let tx_bytes_len = iroha_data_model::transaction::fee_metered_bytes(&signed).unwrap();
            assert!(
                Executor::charge_nexus_fees(
                    &mut tx,
                    &ALICE_ID,
                    &signed,
                    None,
                    tx_bytes_len,
                    1,
                    gas
                )
                .is_err()
            );
            let scoped = AssetId::with_scope(
                asset.clone(),
                ALICE_ID.clone(),
                AssetBalanceScope::Dataspace(ds),
            );
            assert_eq!(
                tx.world.assets().get(&scoped).unwrap().as_ref(),
                &Quantity::from(1000_u32)
            );
            assert_eq!(
                tx.world.asset_definition(&asset).unwrap().total_quantity(),
                &Quantity::from(1000_u32)
            );
            assert_eq!(tx.current_dataspace_id, Some(ds));
            assert_eq!(tx.world.current_dataspace_id, Some(ds));
        }
    }

    #[test]
    fn private_fee_sponsor_cannot_select_an_unscoped_public_vault() {
        let (state, ds, _) = fixture(true, true);
        let view = state.view();
        let transaction = TransactionBuilder::new(
            *view.network_id(),
            ALICE_ID.clone(),
            FeePaymentIntent::sponsor(
                FeeSponsorProgramId::new(ALICE_ID.clone(), "public_vault".parse().unwrap()),
                1,
                vec![],
                None,
            ),
        )
        .with_instructions([iroha_data_model::isi::Log::new(
            iroha_logger::Level::INFO,
            "sponsored work".into(),
        )])
        .sign(ALICE_KEYPAIR.private_key());
        let error = quote_nexus_fee_admission_draft(
            view.world(),
            view.nexus(),
            &Pipeline::default(),
            &crate::gas::DEFAULT_ZK_GAS,
            transaction.payload(),
            &iroha_data_model::account::AuthorityWitness::try_from_key(ALICE_KEYPAIR.public_key())
                .expect("signer witness"),
            0,
            crate::smartcontracts::isi::sccp::hold::committed_time_ms(&view)
                .expect("original committed fixture time"),
            2,
            Some(ds),
        )
        .unwrap_err();
        assert_eq!(
            crate::execution_attempt::expect_completed_rejection(error),
            NexusFeeAdmissionError::rejected(
                FeeRejectionCode::InvalidFeeIntent,
                "private fee sponsorship is not active on this root",
            )
        );
    }

    #[test]
    fn private_policy_refuses_missing_malformed_global_assets_and_unbound_roots() {
        let (missing, _, _) = fixture(false, true);
        let missing_view = missing.view();
        assert!(effective(missing_view.world(), &missing_view.nexus().fees).is_err());
        let (global_asset, _, _) = fixture(true, false);
        let global_view = global_asset.view();
        assert!(effective(global_view.world(), &global_view.nexus().fees).is_err());
        assert!(
            effective(
                &World::new().view(),
                &iroha_config::parameters::defaults::nexus::fees::genesis_policy()
            )
            .is_err()
        );
        let (state, _, _) = fixture(true, true);
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
        let mut tx = block.transaction();
        let original = tx.world.parameters().clone();
        assert!(
            tx.world
                .set_parameter_for_testing(Parameter::Custom(CustomParameter::new(
                    RootFeePolicy::parameter_id(),
                    iroha_primitives::json::Json::new(false),
                )))
                .is_err()
        );
        assert_eq!(tx.world.parameters(), &original);
        Executor::validate_root_fee_policy(&mut tx, None).unwrap();
    }
}
