//! Read-only admission for a direct SoraSwap sale into the network's global XOR.
//! The queue can reserve the signed input. Only execution can establish the proceeds.

use super::*;
use crate::execution_attempt::{ExecutionAttemptError as Attempt, vm_attempt_error_with_rejection};
use iroha_data_model::smart_contract::{
    ContractAddress,
    entrypoint::{
        EntrypointArgumentFieldV1, EntrypointArgumentSchemaV1, EntrypointValueAtomV1 as Atom,
        EntrypointValueKindV1 as Kind, EntrypointValueTypeNodeV1, EntrypointValueTypeV1,
    },
    manifest::EntryPointKind,
};
use iroha_primitives::numeric_abi::{IntValueV1, QuantityValueV1};
use ivm_abi::{
    codec::{decode_canonical_norito, encode_canonical_norito},
    pointer_abi::validate_tlv_bytes,
    state_value::{
        StateValueAtomV1, StateValueKindV1 as Leaf, StateValueNodeV1, StateValueRecordV1,
        StateValueSchemaV1, state_value_schema_hash_v1,
    },
};

// The SoraSwap production dlmm_router.to manifest code_hash. The instance alias
// alone cannot authorize deferred payment. A new router image requires review
// of the transfer path, state fields and ABI before updating the runtime pin.
const ROUTER_HASH: &str = "D03C5FE7B438113D430F058F92772BFD2C407A60C7DC8E908E7DEE2799888E77";
const ROUTER_ALIAS: &str = "dlmm_router::dlmm.universal";

// Each admitted argument is a single bounded numeric leaf. State reads are
// single scalar records. Refuse larger records before decoding their contents.
const MAX_RECORD_BYTES: usize = 1024;

type Check<T> = Result<T, Attempt<()>>;

fn vm<T>(value: Result<T, VMError>) -> Check<T> {
    value.map_err(|error| vm_attempt_error_with_rejection(error, |_| ()))
}

fn schema(selector: &str) -> Check<EntrypointArgumentSchemaV1> {
    let field = |name: &str, kind| EntrypointArgumentFieldV1 {
        name: name.into(),
        ty: EntrypointValueTypeV1 {
            nodes: vec![EntrypointValueTypeNodeV1::Leaf(kind)],
        },
    };
    let mut fields = vec![field("amount_in", Kind::Quantity)];
    match selector {
        "route_swap" => fields.push(field("input_is_base", Kind::Int)),
        "route_exact_in_quote" => {}
        _ => return Err(().into()),
    }
    fields.push(field("min_out", Kind::Quantity));
    Ok(EntrypointArgumentSchemaV1 { fields })
}

fn input(call: &ContractInvocation) -> Check<Quantity> {
    let bytes = call.arguments.as_deref().ok_or(())?;
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(().into());
    }
    let record = vm(ivm::validate_argument_record(
        &schema(&call.entrypoint)?,
        bytes,
    ))?;
    let amount = match record.atoms.as_slice() {
        [Atom::Pointer(amount), Atom::Pointer(direction), _] => {
            let direction = IntValueV1::decode_frame(vm(validate_tlv_bytes(direction))?.payload)
                .map_err(|_| ())?;
            if !direction.as_int().is_zero() {
                return Err(().into());
            }
            amount
        }
        [Atom::Pointer(amount), _] => amount,
        _ => return Err(().into()),
    };
    let amount = QuantityValueV1::decode_frame(vm(validate_tlv_bytes(amount))?.payload)
        .map_err(|_| ())?
        .into_quantity();
    if amount.is_zero() {
        return Err(().into());
    }
    Ok(amount)
}

fn state_key(address: &ContractAddress, field: &str) -> Check<StatePath> {
    let digest = hex::encode(Hash::new(address.as_str().as_bytes()).as_ref());
    format!("sc/{digest}/{field}")
        .parse()
        .map_err(|_| ().into())
}

fn leaf_hash(kind: Leaf) -> Check<[u8; 32]> {
    let schema = StateValueSchemaV1 {
        nodes: vec![StateValueNodeV1::Leaf(kind)],
    };
    Ok(state_value_schema_hash_v1(&vm(encode_canonical_norito(
        &schema,
    ))?))
}

fn scalar<T>(
    world: &impl WorldReadOnly,
    address: &ContractAddress,
    field: &str,
    kind: Leaf,
    decode: impl FnOnce(&[u8]) -> Check<T>,
) -> Check<T> {
    let bytes = world
        .smart_contract_state()
        .get(&state_key(address, field)?)
        .ok_or(())?;
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(().into());
    }
    let record: StateValueRecordV1 = vm(decode_canonical_norito(bytes))?;
    let [StateValueAtomV1::Pointer(envelope)] = record.atoms.as_slice() else {
        return Err(().into());
    };
    let tlv = vm(validate_tlv_bytes(envelope))?;
    if record.schema_hash != leaf_hash(kind)? || kind.pointer_type() != Some(tlv.type_id) {
        return Err(().into());
    }
    decode(tlv.payload)
}

fn qualify(
    world: &impl WorldReadOnly,
    payload: &TransactionPayload,
    xor: &AssetDefinitionId,
    observation_time_ms: u64,
    next_block_height: u64,
) -> Check<SwapInputReservation> {
    let Executable::ContractCall(call) = &payload.instructions else {
        return Err(().into());
    };
    let address = &call.contract_address;
    if !matches!(payload.fee_payment, FeePaymentIntent::Authority(_))
        || payload.fee_payment.gas_limit().is_none()
        || payload.attachments.is_some()
        || address.dataspace_id().ok() != Some(DataSpaceId::UNIVERSAL)
        || ROUTER_HASH.parse::<Hash>().ok() != Some(call.expected_code_hash)
        || world
            .contract_address_by_alias_at(
                &ROUTER_ALIAS.parse().map_err(|_| ())?,
                observation_time_ms,
            )
            .as_ref()
            != Some(address)
    {
        return Err(().into());
    }
    code::ensure_contract_execution_allowed(world, address, next_block_height).map_err(|_| ())?;
    code::validate_contract_lifecycle_call(
        world,
        address,
        call.expected_code_hash,
        EntryPointKind::Kotoage,
    )
    .map_err(|_| ())?;
    let subject = code::try_borrow_bound_contract_subject_from_world(world, address)
        .map_err(|error| error.map_rejection(|_| ()))?
        .ok_or(())?;
    let amount = input(call)?;
    // Use the global fee identity even on permissioned roots without staking
    // parameters. A present, invalid NPoS pin never selects the network default.
    if crate::block::committed_network_xor_asset_definition(world)
        .map_err(Attempt::Deferred)?
        .as_ref()
        != Some(xor)
    {
        return Err(().into());
    }
    crate::state::validate_xor_definition_shape(world, xor).map_err(|_| ())?;
    let asset_field = |field| {
        scalar(world, address, field, Leaf::AssetDefinitionId, |bytes| {
            vm(decode_canonical_norito::<AssetDefinitionId>(bytes))
        })
    };
    if &asset_field("BaseAsset")? != xor
        || !scalar(world, address, "RouterPaused", Leaf::Int, |bytes| {
            Ok(IntValueV1::decode_frame(bytes)
                .map_err(|_| ())?
                .as_int()
                .is_zero())
        })?
    {
        return Err(().into());
    }
    let quote = asset_field("QuoteAsset")?;
    let definition = world.asset_definition(&quote).map_err(|_| ())?;
    if &quote == xor
        || definition.balance_scope_policy() != AssetBalancePolicy::Global
        || definition.spec().check(amount.as_numeric()).is_err()
    {
        return Err(().into());
    }
    let asset = AssetId::new(quote, payload.authority.clone());
    // Both exact grants are required by the pinned router. Execution still
    // checks all live authorizations, including those of its nested pool call.
    let use_router = executor_permission::smart_contract::CanUseContractPermission {
        contract: address.clone(),
        permission: "AssetOps".parse().map_err(|_| ())?,
    };
    let debit = executor_permission::asset::CanTransferAsset {
        asset: asset.clone(),
    };
    if !authority_has_permission(world, &payload.authority, &use_router.into()).map_err(|_| ())?
        || !authority_has_permission(world, subject, &debit.into()).map_err(|_| ())?
    {
        return Err(().into());
    }
    let balance = world.assets().get(&asset).ok_or(())?;
    let reserve = crate::smartcontracts::isi::staking::public_lane_reserve_floor(world, &asset)
        .map_err(|error| error.map_rejection(|_| ()))?;
    let available = balance.as_ref().checked_sub(&reserve).map_err(|_| ())?;
    if available < amount {
        return Err(().into());
    }
    Ok(SwapInputReservation {
        asset,
        amount,
        available,
    })
}

/// A completed mismatch leaves ordinary fee admission unchanged. An unfinished
/// local read must defer the original attempt even if the payer has zero XOR.
pub(super) fn eligible(
    world: &impl WorldReadOnly,
    payload: &TransactionPayload,
    xor: &AssetDefinitionId,
    observation_time_ms: u64,
    next_block_height: u64,
) -> Result<Option<SwapInputReservation>, Attempt<NexusFeeAdmissionError>> {
    match qualify(world, payload, xor, observation_time_ms, next_block_height) {
        Ok(input) => Ok(Some(input)),
        Err(Attempt::Rejected(())) => Ok(None),
        Err(Attempt::Deferred(original)) => Err(Attempt::Deferred(original)),
    }
}

#[cfg(test)]
pub(super) use tests::fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::World;
    use iroha_config::parameters::actual::Nexus;
    use iroha_data_model::{
        NetworkId, Registrable,
        parameter::{Parameter, system::SumeragiNposParameters},
        transaction::{TransactionBuilder, executable::ContractArgumentRecord},
    };
    use iroha_primitives::{bigint::BigInt, numeric::NumericSpec};
    use iroha_test_samples::{ALICE_ID, BOB_ID};
    use ivm_abi::pointer_abi::{PointerType, encode_tlv};

    fn invocation(
        address: ContractAddress,
        name: &str,
        amount: &str,
        direction: &str,
    ) -> Executable {
        let args = if name == "route_swap" {
            norito::json!({"amount_in": amount, "input_is_base": direction, "min_out": "0"})
        } else {
            norito::json!({"amount_in": amount, "min_out": "0"})
        };
        let bytes = ivm_abi::arguments::encode_argument_record_from_json(
            &schema(name).unwrap(),
            &Json::from(args),
        )
        .unwrap();
        Executable::ContractCall(ContractInvocation {
            contract_address: address,
            expected_code_hash: ROUTER_HASH.parse().unwrap(),
            entrypoint: name.into(),
            arguments: Some(ContractArgumentRecord::try_new(bytes).unwrap()),
        })
    }

    fn stored(kind: Leaf, pointer: Vec<u8>) -> Vec<u8> {
        norito::encode_canonical(&StateValueRecordV1 {
            schema_hash: leaf_hash(kind).unwrap(),
            atoms: vec![StateValueAtomV1::Pointer(pointer)],
        })
        .unwrap()
    }

    /// A registered input bucket and router binding for fee quotes. The fixture
    /// has no pool or executable bytecode and does not simulate a successful swap.
    pub(in crate::executor) fn fixture() -> (World, Nexus, Pipeline, TransactionPayload) {
        fixture_for_root(true)
    }

    fn fixture_for_root(npos: bool) -> (World, Nexus, Pipeline, TransactionPayload) {
        let network: NetworkId =
            "hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .unwrap();
        let address =
            ContractAddress::derive(&network, &BOB_ID, 7, DataSpaceId::UNIVERSAL).unwrap();
        let domain = DomainId::try_new("dlmm", "universal").unwrap();
        let xor = if npos {
            AssetDefinitionId::derive_from_components(domain.clone(), "xor".parse().unwrap())
        } else {
            AssetDefinitionId::parse_address_literal(
                &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
            )
            .unwrap()
        };
        let quote =
            AssetDefinitionId::derive_from_components(domain.clone(), "quote".parse().unwrap());
        let source = AssetId::new(quote.clone(), ALICE_ID.clone());
        let world = World::with_assets(
            [Domain::new(domain).build(&BOB_ID)],
            [
                Account::new(ALICE_ID.clone()).build(&ALICE_ID),
                Account::new(BOB_ID.clone()).build(&BOB_ID),
            ],
            [
                AssetDefinition::new(
                    xor.clone(),
                    "XOR",
                    NumericSpec::fractional(9),
                    AssetBalancePolicy::Global,
                    None,
                )
                .build(&BOB_ID),
                AssetDefinition::new(
                    quote.clone(),
                    "Quote",
                    NumericSpec::fractional(2),
                    AssetBalancePolicy::Global,
                    None,
                )
                .build(&BOB_ID),
            ],
            [Asset::new(source.clone(), Quantity::from(10_u32))],
            [],
        );
        let mut nexus = Nexus::default();
        nexus.fees.fee_asset_id = xor.clone();
        nexus.fees.fee_sink_account_id = BOB_ID.clone();
        nexus.fees.base_fee = Quantity::from(2_u32);
        nexus.fees.per_instruction_fee = Quantity::zero();
        nexus.fees.per_byte_fee = Quantity::zero();
        nexus.fees.per_gas_unit_fee = Quantity::zero();
        let mut pipeline = Pipeline::default();
        pipeline.gas.accepted_assets.clear();
        let currency = SumeragiNposParameters {
            xor_asset_definition_id: xor.clone(),
            ..Default::default()
        };
        let mut params = crate::state::parameter_cell_block_for_testing(&world).unwrap();
        let mut parameters = vec![
            crate::sumeragi::lanes::routing::test_support::metadata(
                iroha_data_model::block::consensus::SumeragiRootScope::Global,
            ),
            Parameter::Custom(nexus.fees.clone().into_custom_parameter().unwrap()),
        ];
        if npos {
            parameters.push(Parameter::Custom(currency.into_custom_parameter()));
        }
        for parameter in parameters {
            crate::state::set_parameter_cell_for_testing(
                &mut params,
                parameter,
                world.sccp_committee_generations.allocation_budget(),
            )
            .unwrap();
        }
        params.commit();
        let mut block = world.block();
        let mut tx = block.transaction_without_telemetry(Default::default(), 0);
        tx.bind_active_contract_subject_for_testing(address.clone(), ROUTER_HASH.parse().unwrap());
        tx.bind_contract_alias(&address, ROUTER_ALIAS.parse().unwrap(), None, None, 0)
            .unwrap();
        tx.add_account_permission(
            &ALICE_ID,
            executor_permission::smart_contract::CanUseContractPermission {
                contract: address.clone(),
                permission: "AssetOps".parse().unwrap(),
            }
            .into(),
        );
        tx.add_account_permission(
            &address.subject_id(),
            executor_permission::asset::CanTransferAsset { asset: source }.into(),
        );
        for (field, id) in [("BaseAsset", &xor), ("QuoteAsset", &quote)] {
            let pointer = encode_tlv(
                PointerType::AssetDefinitionId,
                &norito::encode_canonical(id).unwrap(),
            )
            .unwrap();
            tx.smart_contract_state.insert(
                state_key(&address, field).unwrap(),
                stored(Leaf::AssetDefinitionId, pointer),
            );
        }
        tx.smart_contract_state.insert(
            state_key(&address, "RouterPaused").unwrap(),
            stored(
                Leaf::Int,
                ivm_abi::numeric_tlv::encode_int(&BigInt::from_i128(0)).unwrap(),
            ),
        );
        tx.apply();
        block.commit();
        let intent = FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                xor,
                Quantity::from(2_u32),
            )],
            std::num::NonZeroU64::new(1_500_000),
        );
        let payload = TransactionBuilder::new(network, ALICE_ID.clone(), intent)
            .with_executable(invocation(address, "route_swap", "5", "0"))
            .into_payload()
            .unwrap();
        (world, nexus, pipeline, payload)
    }

    #[test]
    fn permissioned_sale_uses_global_fee_identity_without_staking_parameters() {
        let (world, nexus, _, payload) = fixture_for_root(false);
        let view = world.view();
        let xor = &nexus.fees.fee_asset_id;
        assert!(view.sumeragi_npos_parameters().unwrap().is_none());
        assert!(eligible(&view, &payload, xor, 0, 1).unwrap().is_some());
    }

    #[test]
    fn only_exact_funded_sales_into_xor_qualify() {
        let (world, nexus, _, mut payload) = fixture();
        let view = world.view();
        let xor = &nexus.fees.fee_asset_id;
        let check = |tx: &TransactionPayload| eligible(&view, tx, xor, 0, 1).unwrap();
        let input = check(&payload).unwrap();
        assert_eq!(input.asset.account(), &payload.authority);
        assert_ne!(input.asset.definition(), xor);
        assert_eq!(input.amount, Quantity::from(5_u32));
        assert_eq!(input.available, Quantity::from(10_u32));
        assert!(
            eligible(&view, &payload, input.asset.definition(), 0, 1)
                .unwrap()
                .is_none()
        );
        let Executable::ContractCall(call) = &payload.instructions else {
            unreachable!()
        };
        let address = call.contract_address.clone();
        for (amount, direction) in [
            ("0", "0"),
            ("5", "1"),
            ("5", "2"),
            ("10.01", "0"),
            ("1.001", "0"),
        ] {
            payload.instructions = invocation(address.clone(), "route_swap", amount, direction);
            assert!(
                check(&payload).is_none(),
                "amount {amount}, direction {direction}"
            );
        }
        payload.instructions = invocation(address, "route_exact_in_quote", "10", "0");
        assert_eq!(check(&payload).unwrap().amount, input.available);
        drop(view);
        let mut block = world.block();
        let mut tx = block.transaction_without_telemetry(Default::default(), 0);
        tx.public_lane_stake_reserves
            .insert(input.asset, Quantity::from(1_u32));
        assert!(eligible(&*tx, &payload, xor, 0, 1).unwrap().is_none());
    }

    #[test]
    fn reject_substitution_and_preserve_local_read_refusals() {
        let (world, nexus, _, payload) = fixture();
        let xor = &nexus.fees.fee_asset_id;
        let check = |tx: &TransactionPayload| eligible(&world.view(), tx, xor, 0, 1);
        for case in 0..4 {
            let mut changed = payload.clone();
            let Executable::ContractCall(call) = &mut changed.instructions else {
                unreachable!()
            };
            match case {
                0 => call.expected_code_hash = Hash::new(b"substitution"),
                1 => call.entrypoint = "route_exact_in_base".into(),
                2 => call.arguments.as_mut().unwrap().as_mut_bytes()[0] ^= 1,
                _ => call.arguments = None,
            }
            assert!(check(&changed).unwrap().is_none());
        }
        let error = norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 32),
            || check(&payload),
        );
        assert!(matches!(error, Err(Attempt::Deferred(_))));
        let funded_input = check(&payload).unwrap().unwrap();
        let Executable::ContractCall(call) = &payload.instructions else {
            unreachable!()
        };
        let address = &call.contract_address;
        let mut block = world.block();
        for defect in 0..7 {
            let mut tx = block.transaction_without_telemetry(Default::default(), 0);
            match defect {
                0 => tx.clear_contract_alias(address),
                1 => {
                    tx.contract_instances
                        .insert(address.clone(), Hash::new(b"rebound"));
                }
                2 => {
                    tx.smart_contract_state
                        .remove(state_key(address, "QuoteAsset").unwrap());
                }
                3 => {
                    tx.smart_contract_state.insert(
                        state_key(address, "RouterPaused").unwrap(),
                        stored(
                            Leaf::Int,
                            ivm_abi::numeric_tlv::encode_int(&BigInt::from_i128(1)).unwrap(),
                        ),
                    );
                }
                4 => {
                    tx.smart_contract_state.insert(
                        state_key(address, "BaseAsset").unwrap(),
                        vec![0; MAX_RECORD_BYTES + 1],
                    );
                }
                5 => {
                    let grant = executor_permission::smart_contract::CanUseContractPermission {
                        contract: address.clone(),
                        permission: "AssetOps".parse().unwrap(),
                    };
                    assert!(tx.remove_account_permission(&payload.authority, &grant.into()));
                }
                _ => {
                    let grant = executor_permission::asset::CanTransferAsset {
                        asset: funded_input.asset.clone(),
                    };
                    assert!(tx.remove_account_permission(&address.subject_id(), &grant.into()));
                }
            }
            assert!(
                eligible(&*tx, &payload, xor, 0, 1).unwrap().is_none(),
                "defect {defect}"
            );
        }
    }
}
