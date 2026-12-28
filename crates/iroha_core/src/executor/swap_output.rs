//! Direct SoraSwap input consent and read-only fee admission for sales into global XOR.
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

// Review the transfer path, state fields and ABI before updating either image.
// An alias or entrypoint name alone never authorizes a debit or deferred payment.
const ROUTER_HASH: &str = "91A06374EF56B6BAFD83FA6C44A5CF9E8E0758638BABE8E5C420A5182E031ED3";
const ROUTER_ALIAS: &str = "dlmm_router::dlmm.universal";
const POOL_HASH: &str = "D8DD8A89DB8B1411A1A86CAEC604904D3FC61B597E81723055E39CFAD5CE2FB7";
const POOL_ALIAS: &str = "dlmm_pool::dlmm.universal";

// Each admitted argument is a single bounded leaf. State reads are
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
        "swap_exact_in" => fields.insert(0, field("input_asset", Kind::AssetDefinitionId)),
        "route_exact_in_quote"
        | "route_exact_in_base"
        | "swap_exact_in_quote"
        | "swap_exact_in_base" => {}
        _ => return Err(().into()),
    }
    fields.push(field("min_out", Kind::Quantity));
    Ok(EntrypointArgumentSchemaV1 { fields })
}

fn input(
    call: &ContractInvocation,
    base: &AssetDefinitionId,
    quote: &AssetDefinitionId,
) -> Check<(bool, Quantity)> {
    let bytes = call.arguments.as_deref().ok_or(())?;
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(().into());
    }
    let record = vm(ivm::validate_argument_record(
        &schema(&call.entrypoint)?,
        bytes,
    ))?;
    let (input_is_base, amount) = match (call.entrypoint.as_str(), record.atoms.as_slice()) {
        ("route_swap", [Atom::Pointer(amount), Atom::Pointer(direction), _]) => {
            let direction = IntValueV1::decode_frame(vm(validate_tlv_bytes(direction))?.payload)
                .map_err(|_| ())?;
            let base = match direction.as_int().try_to_u64() {
                Some(0) => false,
                Some(1) => true,
                _ => return Err(().into()),
            };
            (base, amount)
        }
        ("swap_exact_in", [Atom::Pointer(asset), Atom::Pointer(amount), _]) => {
            let id: AssetDefinitionId = vm(decode_canonical_norito(
                vm(validate_tlv_bytes(asset))?.payload,
            ))?;
            if &id != base && &id != quote {
                return Err(().into());
            }
            (&id == base, amount)
        }
        ("route_exact_in_base" | "swap_exact_in_base", [Atom::Pointer(amount), _]) => {
            (true, amount)
        }
        ("route_exact_in_quote" | "swap_exact_in_quote", [Atom::Pointer(amount), _]) => {
            (false, amount)
        }
        _ => return Err(().into()),
    };
    let amount = QuantityValueV1::decode_frame(vm(validate_tlv_bytes(amount))?.payload)
        .map_err(|_| ())?
        .into_quantity();
    if amount.is_zero() {
        return Err(().into());
    }
    Ok((input_is_base, amount))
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

/// Single-use consent to one transfer from the signer to the invoked subject.
/// It is never persisted, cloned, or propagated to a child invocation.
#[derive(Debug)]
pub(crate) struct SignedSwapDebit {
    address: ContractAddress,
    selector: String,
    asset: AssetId,
    amount: Quantity,
}

impl SignedSwapDebit {
    pub(super) fn authorizes(
        self,
        authority: &AccountId,
        context: Option<&ContractRuntimeExecutionContext>,
        transfer: &Transfer<Asset, Quantity, Account>,
    ) -> bool {
        context.is_some_and(|ctx| {
            ctx.contract_address == self.address
                && ctx.entrypoint == self.selector
                && &ctx.contract_subject == authority
        }) && authority == &self.address.subject_id()
            && transfer.source() == &self.asset
            && transfer.destination() == authority
            && !transfer.object().is_zero()
            && (transfer.object() == &self.amount
                || (self.selector == "swap_exact_in" && transfer.object() < &self.amount))
    }
}

struct Swap {
    debit: SignedSwapDebit,
    xor_candidate: Option<AssetDefinitionId>,
}

fn resolve(
    world: &impl WorldReadOnly,
    payload: &TransactionPayload,
    observation_time_ms: u64,
    next_block_height: u64,
) -> Check<Swap> {
    let Executable::ContractCall(call) = &payload.instructions else {
        return Err(().into());
    };
    let (hash, alias) = match call.entrypoint.as_str() {
        "route_swap" | "route_exact_in_base" | "route_exact_in_quote" => {
            (ROUTER_HASH, ROUTER_ALIAS)
        }
        "swap_exact_in" | "swap_exact_in_base" | "swap_exact_in_quote" => (POOL_HASH, POOL_ALIAS),
        _ => return Err(().into()),
    };
    let address = &call.contract_address;
    if payload.attachments.is_some()
        || address.dataspace_id().ok() != Some(DataSpaceId::UNIVERSAL)
        || hash.parse::<Hash>().ok() != Some(call.expected_code_hash)
        || world
            .contract_address_by_alias_at(&alias.parse().map_err(|_| ())?, observation_time_ms)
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
    let custody = if alias == POOL_ALIAS {
        "VaultAccount"
    } else {
        "RouterContractAccount"
    };
    if subject != &address.subject_id()
        || subject
            != &scalar(world, address, custody, Leaf::AccountId, |bytes| {
                vm(decode_canonical_norito::<AccountId>(bytes))
            })?
    {
        return Err(().into());
    }
    let asset_field = |field| {
        scalar(world, address, field, Leaf::AssetDefinitionId, |bytes| {
            vm(decode_canonical_norito::<AssetDefinitionId>(bytes))
        })
    };
    let base = asset_field("BaseAsset")?;
    let quote = asset_field("QuoteAsset")?;
    if base == quote
        || (alias == ROUTER_ALIAS
            && !scalar(world, address, "RouterPaused", Leaf::Int, |bytes| {
                Ok(IntValueV1::decode_frame(bytes)
                    .map_err(|_| ())?
                    .as_int()
                    .is_zero())
            })?)
    {
        return Err(().into());
    }
    let (input_is_base, amount) = input(call, &base, &quote)?;
    let (sold, output) = if input_is_base {
        (base, quote)
    } else {
        (quote, base)
    };
    let definition = world.asset_definition(&sold).map_err(|_| ())?;
    if definition.balance_scope_policy() != AssetBalancePolicy::Global
        || definition.spec().check(amount.as_numeric()).is_err()
    {
        return Err(().into());
    }
    Ok(Swap {
        debit: SignedSwapDebit {
            address: address.clone(),
            selector: call.entrypoint.clone(),
            asset: AssetId::new(sold, payload.authority.clone()),
            amount,
        },
        xor_candidate: (!input_is_base).then_some(output),
    })
}

/// Only the original signed direct call can supply consent. Replay the same
/// binding and argument checks even when the wallet can already pay its fee.
pub(super) fn signed_debit(
    tx: &mut StateTransaction<'_, '_>,
    transaction: &SignedTransaction,
    call: &ContractInvocation,
) -> Result<Option<SignedSwapDebit>, ValidationFail> {
    if !matches!(transaction.instructions(), Executable::ContractCall(signed) if signed == call) {
        return Ok(None);
    }
    match resolve(
        &tx.world,
        transaction.payload(),
        tx.block_unix_timestamp_ms(),
        tx.block_height(),
    ) {
        Ok(swap) => Ok(Some(swap.debit)),
        Err(Attempt::Rejected(())) => Ok(None),
        Err(Attempt::Deferred(reason)) => Err(tx.defer_execution(reason)),
    }
}

fn qualify(
    world: &impl WorldReadOnly,
    payload: &TransactionPayload,
    xor: &AssetDefinitionId,
    observation_time_ms: u64,
    next_block_height: u64,
) -> Check<SwapInputReservation> {
    if !matches!(payload.fee_payment, FeePaymentIntent::Authority(_))
        || payload.fee_payment.gas_limit().is_none()
    {
        return Err(().into());
    }
    let swap = resolve(world, payload, observation_time_ms, next_block_height)?;
    if swap.xor_candidate.as_ref() != Some(xor) {
        return Err(().into());
    }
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
    let SignedSwapDebit { asset, amount, .. } = swap.debit;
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
        } else if name == "swap_exact_in" {
            norito::json!({"input_asset": direction, "amount_in": amount, "min_out": "0"})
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
            expected_code_hash: if name.starts_with("swap_") {
                POOL_HASH
            } else {
                ROUTER_HASH
            }
            .parse()
            .unwrap(),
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
        fixture_for_instance(npos, ROUTER_ALIAS)
    }

    fn fixture_for_instance(
        npos: bool,
        alias: &str,
    ) -> (World, Nexus, Pipeline, TransactionPayload) {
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
            [Asset::new(source, Quantity::from(10_u32))],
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
        let (hash, custody, entrypoint) = if alias == ROUTER_ALIAS {
            (ROUTER_HASH, "RouterContractAccount", "route_swap")
        } else {
            (POOL_HASH, "VaultAccount", "swap_exact_in_quote")
        };
        tx.bind_active_contract_subject_for_testing(address.clone(), hash.parse().unwrap());
        tx.bind_contract_alias(&address, alias.parse().unwrap(), None, None, 0)
            .unwrap();
        tx.smart_contract_state.insert(
            state_key(&address, custody).unwrap(),
            stored(
                Leaf::AccountId,
                encode_tlv(
                    PointerType::AccountId,
                    &norito::encode_canonical(&address.subject_id()).unwrap(),
                )
                .unwrap(),
            ),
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
            .with_executable(invocation(address, entrypoint, "5", "0"))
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
    fn grant_free_debit_is_limited_to_the_signed_wallet_and_invoked_subject() {
        for alias in [ROUTER_ALIAS, POOL_ALIAS] {
            let (world, nexus, _, mut payload) = fixture_for_instance(true, alias);
            let view = world.view();
            let xor = &nexus.fees.fee_asset_id;
            let sale = eligible(&view, &payload, xor, 0, 1).unwrap().unwrap();
            let Executable::ContractCall(call) = &payload.instructions else {
                unreachable!()
            };
            let address = call.contract_address.clone();
            let subject = address.subject_id();
            let mut context = ContractRuntimeExecutionContext {
                contract_address: address.clone(),
                contract_subject: subject.clone(),
                contract_alias: Some(alias.parse().unwrap()),
                entrypoint: call.entrypoint.clone(),
            };
            let debit = || resolve(&view, &payload, 0, 1).unwrap().debit;
            let transfer = |quantity: u32| {
                Transfer::asset_quantity(sale.asset.clone(), quantity, subject.clone())
            };
            assert!(!can_transfer_asset(&view, &subject, Some(&context), &transfer(5)).unwrap());
            assert!(debit().authorizes(&subject, Some(&context), &transfer(5)));
            for amount in [0, 4, 6] {
                assert!(!debit().authorizes(&subject, Some(&context), &transfer(amount)));
            }
            assert!(!debit().authorizes(&subject, None, &transfer(5)));
            assert!(!debit().authorizes(&BOB_ID, Some(&context), &transfer(5)));
            for wrong in [
                Transfer::asset_quantity(sale.asset.clone(), 5u32, BOB_ID.clone()),
                Transfer::asset_quantity(
                    AssetId::new(xor.clone(), ALICE_ID.clone()),
                    5u32,
                    subject.clone(),
                ),
                Transfer::asset_quantity(
                    AssetId::new(sale.asset.definition().clone(), BOB_ID.clone()),
                    5u32,
                    subject.clone(),
                ),
            ] {
                assert!(!debit().authorizes(&subject, Some(&context), &wrong));
            }
            context.entrypoint = "other".into();
            assert!(!debit().authorizes(&subject, Some(&context), &transfer(5)));
            if alias == POOL_ALIAS {
                context.entrypoint = "swap_exact_in".into();
                payload.instructions = invocation(
                    address.clone(),
                    "swap_exact_in",
                    "5",
                    &sale.asset.definition().to_string(),
                );
                let partial = || resolve(&view, &payload, 0, 1).unwrap().debit;
                assert!(partial().authorizes(&subject, Some(&context), &transfer(4)));
                assert!(!partial().authorizes(&subject, Some(&context), &transfer(6)));
            }
            let selector = if alias == ROUTER_ALIAS {
                "route_exact_in_base"
            } else {
                "swap_exact_in_base"
            };
            payload.instructions = invocation(address.clone(), selector, "5", "1");
            assert_eq!(
                resolve(&view, &payload, 0, 1)
                    .unwrap()
                    .debit
                    .asset
                    .definition(),
                xor
            );
            assert!(eligible(&view, &payload, xor, 0, 1).unwrap().is_none());
            if alias == ROUTER_ALIAS {
                payload.instructions = invocation(address, "route_swap", "5", "1");
                assert_eq!(
                    resolve(&view, &payload, 0, 1)
                        .unwrap()
                        .debit
                        .asset
                        .definition(),
                    xor
                );
            }
        }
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
        assert!(check(&payload).unwrap().is_some());
        let Executable::ContractCall(call) = &payload.instructions else {
            unreachable!()
        };
        let address = &call.contract_address;
        let mut block = world.block();
        for defect in 0..6 {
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
                    tx.smart_contract_state
                        .remove(state_key(address, "RouterContractAccount").unwrap());
                }
                _ => {
                    tx.smart_contract_state.insert(
                        state_key(address, "BaseAsset").unwrap(),
                        vec![0; MAX_RECORD_BYTES + 1],
                    );
                }
            }
            assert!(
                eligible(&*tx, &payload, xor, 0, 1).unwrap().is_none(),
                "defect {defect}"
            );
        }
    }
}
