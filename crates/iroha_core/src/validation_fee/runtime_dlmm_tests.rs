//! Production DLMM math, authenticated precision queries and exact ledger transfers.
use super::*;
use crate::{
    executor::ContractEntrypointAuthorizationSnapshot,
    smartcontracts::ivm::host::{CoreHostImpl, HostExecutionArtifacts},
};
use iroha_data_model::{IntoKeyValue, smart_contract::ContractAddress};
use iroha_model_base::topology::DataSpaceId;

pub(super) fn execute_pool(
    stx: &mut StateTransaction<'_, '_>,
    pool: &ContractAddress,
    code: &[u8],
    authority: &AccountId,
    entrypoint: &str,
    arguments: &Json,
) -> Result<HostExecutionArtifacts, ivm::VMError> {
    let parsed = crate::ivm_test_support::parse_declared(code).unwrap();
    let descriptor = parsed
        .contract_interface
        .as_ref()
        .unwrap()
        .entrypoints
        .iter()
        .find(|entry| entry.name == entrypoint)
        .unwrap();
    let schema = descriptor.argument_schema.as_ref().unwrap();
    let encoded = ivm_abi::arguments::encode_argument_record_from_json(schema, arguments).unwrap();
    let arguments = ivm::prepare_argument_record_with_gas_limit(
        schema,
        std::sync::Arc::from(encoded),
        100_000_000,
    )
    .unwrap();
    let context = crate::executor::ContractRuntimeExecutionContext {
        contract_address: pool.clone(),
        contract_subject: pool.subject_id(),
        contract_alias: None,
        entrypoint: entrypoint.to_owned(),
    };
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(stx);
    host.set_durable_state_snapshot_from_world(&stx.world);
    host.set_entrypoint_argument_record(Some(arguments.clone()));
    host.set_contract_runtime_context(Some(context.clone()));
    host.set_contract_entrypoint_authorization(Some(ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        entrypoint.to_owned(),
        descriptor.authorization.clone(),
        &crate::smartcontracts::code::BoundContractIdentity {
            lifecycle_revision: 1,
            contract_address: pool.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash: ivm::contract_code_hash(code),
        },
    )));
    let mut vm = ivm::IVM::new(100_000_000);
    vm.load_program_for_profile(code, crate::ivm_test_support::declared_profile(code))
        .unwrap();
    vm.set_program_counter(parsed.prefix_len() as u64 + descriptor.entry_pc)
        .unwrap();
    arguments.precharge_vm(&mut vm).unwrap();
    vm.run_with_host(&mut host)?;
    Ok(host.into_execution_artifacts(Some(context)).unwrap())
}

/// Run one exact signed body and publish its effects only after successful execution.
/// Failed VM work is discarded with the actual transaction overlay.
pub(super) fn execute_signed_body(
    block: &mut crate::state::StateBlock<'_>,
    signer: &KeyPair,
    executable: Executable,
) -> Result<
    iroha_data_model::transaction::DataTriggerSequence,
    crate::execution_attempt::ExecutionAttemptError<TransactionRejectionReason>,
> {
    use iroha_data_model::transaction::{FeePaymentIntent, TransactionBuilder};
    let authority = AccountId::new(signer.public_key().clone());
    let signed_payload = TransactionBuilder::new(
        block.network_id,
        authority.clone(),
        FeePaymentIntent::authority(Vec::new(), std::num::NonZeroU64::new(100_000_000)),
    )
    .with_executable(executable)
    .sign(signer.private_key());
    let call = Hash::from(signed_payload.hash_as_entrypoint());
    let fragments_before = block.committed_fragment_count();
    let mut stx = block.transaction_for_fastpq_testing(call);
    stx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    stx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    let executor = stx.world.executor.clone();
    executor
        .execute_transaction(
            &mut stx,
            &authority,
            &signed_payload,
            &mut crate::smartcontracts::ivm::cache::IvmCache::new(),
        )
        .map_err(|error| error.map_rejection(TransactionRejectionReason::Validation))?;
    // Consume the actual journal once before applying. An unconsumed callback
    // journal correctly refuses State publication even if the VM completed.
    let callbacks = stx.complete_direct_callbacks(call)?;
    stx.apply();
    assert_eq!(
        block.committed_fragment_count(),
        fragments_before + 1,
        "the exact successful signed execution must publish its fragment"
    );
    Ok(callbacks)
}

pub(super) fn execute_signed_pool(
    block: &mut crate::state::StateBlock<'_>,
    pool: &ContractAddress,
    code: &[u8],
    signer: &KeyPair,
    entrypoint: &str,
    arguments: &Json,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<TransactionRejectionReason>> {
    let prepared =
        crate::ivm_test_support::prepare_declared(std::sync::Arc::<[u8]>::from(code)).unwrap();
    let arguments = prepared
        .entrypoint_descriptor(entrypoint)
        .unwrap()
        .argument_schema
        .as_ref()
        .map(|schema| {
            let encoded =
                ivm_abi::arguments::encode_argument_record_from_json(schema, arguments).unwrap();
            iroha_data_model::transaction::executable::ContractArgumentRecord::try_new(encoded)
                .unwrap()
        });
    execute_signed_body(
        block,
        signer,
        Executable::ContractCall(ContractInvocation {
            contract_address: pool.clone(),
            expected_code_hash: ivm::contract_code_hash(code),
            entrypoint: entrypoint.to_owned(),
            arguments,
        }),
    )
    .map(drop)
}

fn balance(
    stx: &StateTransaction<'_, '_>,
    asset: &AssetDefinitionId,
    owner: &AccountId,
) -> Quantity {
    stx.world
        .assets
        .get(&AssetId::new(asset.clone(), owner.clone()))
        .map_or_else(Quantity::zero, |entry| entry.as_ref().clone())
}

fn pool_bin_quantity(
    stx: &StateTransaction<'_, '_>,
    pool: &ContractAddress,
    field: &str,
    bin: i128,
) -> Quantity {
    let scope = hex::encode(Hash::new(pool.to_string().as_bytes()).as_ref());
    let key = encode_fixture_int_map_key(bin);
    let relative = ivm::host::canonical_state_map_path(&field.parse().unwrap(), &key).unwrap();
    let key: iroha_model_base::state_path::StatePath =
        format!("sc/{scope}/{relative}").parse().unwrap();
    let bytes = stx.world.smart_contract_state.get(&key).unwrap();
    let record: StateValueRecordV1 = norito::decode_from_bytes(bytes).unwrap();
    let StateValueAtomV1::Pointer(pointer) = &record.atoms[0] else {
        panic!("quantity atom")
    };
    let tlv = ivm::pointer_abi::validate_tlv_bytes(pointer).unwrap();
    iroha_primitives::numeric_abi::QuantityValueV1::decode_frame(tlv.payload)
        .unwrap()
        .into_quantity()
}

/// Cargo runs these tests from the crate directory. The signed harness can also
/// replay an archived fixture from a separate directory with the same layout.
pub(super) fn production_pool_source() -> String {
    std::fs::read_to_string("src/validation_fee/fixtures/dlmm_pool.ko")
        .expect("read DLMM contract fixture")
}

fn with_pool(
    base_scale: u32,
    active: i128,
    step: i32,
    visits: u32,
    cap: &str,
    min_quote: &str,
    test: impl FnOnce(
        &mut crate::state::StateBlock<'_>,
        &AccountId,
        &ContractAddress,
        &[u8],
        &AssetDefinitionId,
        &AssetDefinitionId,
    ),
) {
    static CODE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let code = CODE.get_or_init(|| {
        kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(&production_pool_source())
            .expect("compile production DLMM")
            .0
    });
    let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
    with_validation_fee_payout_block_at_time(10, 0, |block, deployer, _, _| {
        let mut setup = block.transaction_for_callback_testing();
        let stx = &mut setup;
        let pool = ContractAddress::derive(&stx.network_id, deployer, 220, DataSpaceId::UNIVERSAL)
            .unwrap();
        let verified = ivm::verify_contract_artifact_with_declared_profile(&code).unwrap();
        let hash = crate::smartcontracts::code::register_code_bytes(
            deployer,
            DataSpaceId::UNIVERSAL,
            code.to_vec(),
            stx,
        )
        .unwrap();
        crate::smartcontracts::code::register_manifest(
            deployer,
            DataSpaceId::UNIVERSAL,
            verified
                .manifest
                .try_signed(
                    manifest_signing.context(),
                    manifest_signing.max_frame_bytes(),
                    &key_pair(55),
                )
                .expect("sign bounded fixture manifest"),
            stx,
        )
        .unwrap();
        stx.world
            .bind_inactive_contract_subject_for_testing(pool.clone(), deployer.clone());
        crate::smartcontracts::code::activate_instance(deployer, pool.clone(), 1, hash, stx)
            .unwrap();
        let base = asset_definition("dlmm_precision_test_base");
        let quote = fee_asset();
        let definition = iroha_data_model::asset::AssetDefinition::new(
            base.clone(),
            "dlmm_precision_test_base",
            NumericSpec::fractional(base_scale),
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        )
        .build(deployer);
        stx.world.asset_definitions.insert(base.clone(), definition);
        let trader = account(2);
        for asset in [&base, &quote] {
            for (owner, amount) in [(deployer.clone(), 2000u64), (trader.clone(), 200u64)] {
                let id = AssetId::new(asset.clone(), owner);
                let (key, value) = Asset::new(id.clone(), Quantity::from(amount)).into_key_value();
                stx.world.assets.insert(key, value);
                stx.world.add_account_permission(
                    &pool.subject_id(),
                    iroha_executor_data_model::permission::asset::CanTransferAsset { asset: id }
                        .into(),
                );
            }
        }
        for (who, entrypoint) in [
            (deployer, "hajimari"),
            (deployer, "seed_bin"),
            (&trader, "swap_exact_in_quote_public"),
        ] {
            stx.world.add_account_permission(who,
                    if entrypoint == "hajimari" {
                        iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
                            contract: pool.clone(), entrypoint: entrypoint.into(),
                        }.into()
                    } else {
                        iroha_executor_data_model::permission::smart_contract::CanUseContractPermission {
                            contract: pool.clone(), permission: if entrypoint == "seed_bin" { "OperatePool" } else { "SwapQuotePublic" }.parse().unwrap(),
                        }.into()
                    });
        }
        stx.world.add_account_permission(
            &trader,
            iroha_executor_data_model::permission::smart_contract::CanUseContractPermission {
                contract: pool.clone(),
                permission: "AssetOps".parse().unwrap(),
            }
            .into(),
        );
        for permission in ["Admin", "AssetOps"] {
            stx.world.add_account_permission(
                deployer,
                iroha_executor_data_model::permission::smart_contract::CanUseContractPermission {
                    contract: pool.clone(),
                    permission: permission.parse().unwrap(),
                }
                .into(),
            );
        }
        let initialize = Json::from(norito::json!({
            "base_asset": (base.to_string()), "quote_asset": (quote.to_string()),
            "vault_account": (pool.subject_id().to_string()), "fee_pips": "3000",
            "bin_step": (step.to_string()), "active_bin": (active.to_string()), "impact_cap_bps": "10000",
            "min_reserve_base": "0", "min_reserve_quote": min_quote, "max_bins_per_swap": (visits.to_string()),
            "bin_liquidity_cap": cap,
        }));
        setup.apply();
        execute_signed_pool(block, &pool, &code, &key_pair(55), "hajimari", &initialize)
            .expect("signed production initialization consumes the pending lifecycle");
        test(block, deployer, &pool, code, &base, &quote);
    });
}

#[test]
fn production_dlmm_rounds_at_native_asset_precision_and_conserves_both_directions() {
    for (base_scale, bin, quote_input, input_amount, liquidity, expected_input, expected) in [
        (2u32, 1000i128, true, "10", "1000", "10", "9.96"),
        (2, 1000, false, "10", "1000", "10", "9.97"),
        (2, -1000, true, "10", "1000", "10", "9.97"),
        (2, -1000, false, "10", "1000", "10", "9.96"),
        (2, 1000, true, "100", "10.02", "10.07", "10.02"),
        (2, 1000, false, "100", "10.02", "10.05", "10.02"),
        // An unrelated precision-test asset exercises recurring output and
        // input rounding at 18 places against a two-place quote asset.
        (18, 1000, true, "10", "1000", "10", "9.960034988318762839"),
        (18, 1000, false, "10", "1000", "10", "9.97"),
        (18, -1000, true, "10", "1000", "10", "9.979974981672098001"),
        (18, -1000, false, "10", "1000", "10", "9.96"),
        (18, 1000, true, "100", "10.02", "10.07", "10.02"),
        (
            18,
            1000,
            false,
            "100",
            "10.02",
            "10.040105329323376716",
            "10.02",
        ),
    ] {
        with_pool(
            base_scale,
            bin,
            1,
            32,
            "0",
            "0",
            |block, _, pool, code, base, quote| {
                let trader = account(2);
                execute_signed_pool(
                    block,
                    pool,
                    code,
                    &key_pair(55),
                    "seed_bin",
                    &Json::from(norito::json!({
                        "position_id": "precision-liquidity", "bin_id": (bin.to_string()),
                        "base_amount": liquidity, "quote_amount": liquidity,
                    })),
                )
                .expect("signed production liquidity seeding");
                let snapshot = block.transaction();
                let stx = &snapshot;
                let (input, output, field, output_scale) = if quote_input {
                    (quote, base, "BinReserveBase", base_scale)
                } else {
                    (base, quote, "BinReserveQuote", 2)
                };
                let input_before = balance(stx, input, &trader);
                let output_before = balance(stx, output, &trader);
                let vault_input_before = balance(stx, input, &pool.subject_id());
                let vault_output_before = balance(stx, output, &pool.subject_id());
                let bin_before = pool_bin_quantity(stx, pool, field, bin);
                drop(snapshot);
                if base_scale == 18 && bin == 1000 && quote_input {
                    // Failure cannot leak contract reserve writes or queued input
                    // transfers into the transaction, including a full-fill call
                    // against the same partial liquidity used below.
                    for (bad_input, bad_minimum) in [("10.001", "0"), (input_amount, "1000")] {
                        execute_signed_pool(
                        block,
                        pool,
                        code,
                        &key_pair(2),
                        "swap_exact_in_quote_public",
                        &Json::from(norito::json!({
                            "amount_in": bad_input,
                            "min_out": bad_minimum,
                        })),
                    )
                    .map_err(crate::execution_attempt::expect_completed_rejection)
                    .expect_err(
                        "unrepresentable input, unmet minimum, or partial full-fill must reject",
                    );
                        let snapshot = block.transaction();
                        let stx = &snapshot;
                        assert_eq!(balance(stx, input, &trader), input_before);
                        assert_eq!(balance(stx, output, &trader), output_before);
                        assert_eq!(balance(stx, input, &pool.subject_id()), vault_input_before);
                        assert_eq!(
                            balance(stx, output, &pool.subject_id()),
                            vault_output_before
                        );
                        assert_eq!(pool_bin_quantity(stx, pool, field, bin), bin_before);
                    }
                }
                let entrypoint = if quote_input {
                    if input_amount == "100" {
                        "swap_exact_in_quote"
                    } else {
                        "swap_exact_in_quote_public"
                    }
                } else {
                    "swap_exact_in_base"
                };
                // Inspect a read-only preview, then execute the identical bound call
                // through the real signed root. Preview effects are never applied.
                let arguments =
                    Json::from(norito::json!({"amount_in": input_amount, "min_out": expected}));
                let mut preview = block.transaction();
                let artifacts =
                    execute_pool(&mut preview, pool, code, &trader, entrypoint, &arguments)
                        .expect("full real pool execution at a non-integral bin price");
                let instructions = artifacts.queued_instructions_with_authority();
                assert_eq!(instructions.len(), 2);
                assert!(
                    instructions
                        .iter()
                        .all(|(owner, _)| owner == &pool.subject_id())
                );
                let expected: Quantity = expected.parse().unwrap();
                let expected_input: Quantity = expected_input.parse().unwrap();
                let output_leg = direct_conversion_transfer(&instructions[1].1).unwrap();
                assert_eq!(&output_leg.object, &expected);
                assert_eq!(
                    crate::validation_fee_rewards::minor_units(&output_leg.object, output_scale)
                        .unwrap(),
                    crate::validation_fee_rewards::minor_units(&expected, output_scale).unwrap()
                );
                drop(artifacts);
                drop(preview);
                execute_signed_pool(block, pool, code, &key_pair(2), entrypoint, &arguments)
                    .expect("signed execution accepts the exact native asset output");
                let snapshot = block.transaction();
                let stx = &snapshot;
                assert_eq!(
                    balance(stx, input, &trader),
                    input_before.checked_sub(&expected_input).unwrap()
                );
                assert_eq!(
                    balance(stx, output, &trader),
                    output_before.checked_add(&expected).unwrap()
                );
                assert_eq!(
                    balance(stx, input, &pool.subject_id()),
                    vault_input_before.checked_add(&expected_input).unwrap()
                );
                assert_eq!(
                    balance(stx, output, &pool.subject_id()),
                    vault_output_before.checked_sub(&expected).unwrap()
                );
                assert_eq!(
                    pool_bin_quantity(stx, pool, field, bin),
                    bin_before.checked_sub(&expected).unwrap()
                );
                let (reserve, pot) = if quote_input {
                    ("BinReserveQuote", "BinFeePotQuote")
                } else {
                    ("BinReserveBase", "BinFeePotBase")
                };
                assert!(
                    pool_bin_quantity(stx, pool, reserve, bin)
                        < balance(stx, input, &pool.subject_id()),
                    "input-side trading reserve excludes the fee"
                );
                let fees = pool_bin_quantity(stx, pool, pot, bin);
                assert!(fees > Quantity::zero());
                assert_eq!(
                    pool_bin_quantity(stx, pool, reserve, bin)
                        .checked_add(&fees)
                        .unwrap(),
                    balance(stx, input, &pool.subject_id())
                );
                // Both the bin reserve and real custody retain the theoretical
                // fraction; neither state accounts for an untransferable amount.
                assert_eq!(
                    pool_bin_quantity(stx, pool, field, bin),
                    balance(stx, output, &pool.subject_id())
                );
            },
        );
    }
}

fn seed(bin: i128, name: &str, base: &str, quote: &str) -> Json {
    Json::from(
        norito::json!({"position_id": name, "bin_id": (bin.to_string()),
        "base_amount": base, "quote_amount": quote}),
    )
}

fn pool_integer(stx: &StateTransaction<'_, '_>, pool: &ContractAddress, field: &str) -> i128 {
    let scope = hex::encode(Hash::new(pool.to_string().as_bytes()).as_ref());
    let path: iroha_model_base::state_path::StatePath =
        format!("sc/{scope}/{field}").parse().unwrap();
    let bytes = stx.world.smart_contract_state.get(&path).unwrap();
    let record: StateValueRecordV1 = norito::decode_from_bytes(bytes).unwrap();
    let StateValueAtomV1::Pointer(pointer) = &record.atoms[0] else {
        panic!("integer state")
    };
    let tlv = ivm::pointer_abi::validate_tlv_bytes(pointer).unwrap();
    iroha_primitives::numeric_abi::IntValueV1::decode_frame(tlv.payload)
        .unwrap()
        .as_int()
        .to_string()
        .parse()
        .unwrap()
}

#[test]
fn deposits_obey_initial_pointer_and_price_domain() {
    with_pool(2, 0, 100_000, 4, "0", "0", |block, _, pool, code, _, _| {
        for args in [
            seed(-1, "low", "1", "0"),
            seed(1, "high", "0", "1"),
            seed(104, "range", "1", "0"),
        ] {
            execute_signed_pool(block, pool, code, &key_pair(55), "seed_bin", &args)
                .expect_err("invalid deposit");
        }
        assert_eq!(
            pool_integer(&block.transaction(), pool, "IndexedBinCount"),
            0
        );
    });
}

#[test]
fn sparse_walk_starts_at_nearest_bin_and_preserves_last_fill() {
    for (selector, direction) in [("swap_exact_in_base", -1), ("swap_exact_in_quote", 1)] {
        with_pool(
            2,
            0,
            10_000,
            1,
            "0",
            "0.001",
            |block, _, pool, code, _, _| {
                for k in [2, 4] {
                    let (b, q) = if direction == -1 {
                        ("0", "1.01")
                    } else {
                        ("1", "0")
                    };
                    execute_signed_pool(
                        block,
                        pool,
                        code,
                        &key_pair(55),
                        "seed_bin",
                        &seed(direction * k, if k == 2 { "near" } else { "far" }, b, q),
                    )
                    .unwrap();
                }
                execute_signed_pool(
                    block,
                    pool,
                    code,
                    &key_pair(2),
                    selector,
                    &Json::from(norito::json!({"amount_in":"10","min_out":"1"})),
                )
                .unwrap();
                assert_eq!(
                    pool_integer(&block.transaction(), pool, "ActiveBin"),
                    direction * 2
                );
            },
        );
    }
}

#[test]
fn input_cap_stops_at_partially_filled_active_bin() {
    with_pool(2, 0, 1000, 4, "10", "0", |block, _, pool, code, _, _| {
        for args in [
            seed(0, "current", "9", "10"),
            seed(-1, "lower", "0", "10"),
            seed(1, "higher", "10", "0"),
        ] {
            execute_signed_pool(block, pool, code, &key_pair(55), "seed_bin", &args).unwrap();
        }
        execute_signed_pool(
            block,
            pool,
            code,
            &key_pair(2),
            "swap_exact_in_base",
            &Json::from(norito::json!({"amount_in":"5","min_out":"0.99"})),
        )
        .unwrap();
        let tx = block.transaction();
        assert_eq!(pool_integer(&tx, pool, "ActiveBin"), 0);
        assert_eq!(
            pool_bin_quantity(&tx, pool, "BinReserveQuote", -1),
            Quantity::from(10u64)
        );
    });
}

#[test]
fn composition_fee_belongs_to_incumbents_and_principal_is_redeemable() {
    with_pool(2, 0, 1, 4, "0", "0", |block, _, pool, code, base, _| {
        for args in [
            seed(0, "first", "100", "100"),
            seed(0, "second", "100", "0"),
        ] {
            execute_signed_pool(block, pool, code, &key_pair(55), "seed_bin", &args).unwrap();
        }
        assert_eq!(
            pool_bin_quantity(&block.transaction(), pool, "BinShareSupply", 0),
            "299.89".parse().unwrap(),
            "the second mint uses the net contribution"
        );
        let pot = pool_bin_quantity(&block.transaction(), pool, "BinFeePotBase", 0);
        assert_eq!(pot, "0.11".parse().unwrap());
        let removal = Json::from(norito::json!({"position_id":"first","shares":"100"}));
        execute_signed_pool(
            block,
            pool,
            code,
            &key_pair(55),
            "remove_position_liquidity",
            &removal,
        )
        .unwrap();
        let tx = block.transaction();
        let reserve = pool_bin_quantity(&tx, pool, "BinReserveBase", 0);
        assert_eq!(
            reserve.checked_add(&pot).unwrap(),
            balance(&tx, base, &pool.subject_id())
        );
        drop(tx);
        execute_signed_pool(
            block,
            pool,
            code,
            &key_pair(55),
            "collect_position_fees",
            &Json::from(norito::json!({"position_id":"first"})),
        )
        .unwrap();
        assert_eq!(
            pool_bin_quantity(&block.transaction(), pool, "BinFeePotBase", 0),
            Quantity::zero()
        );
    });
}

#[test]
fn ledger_rejects_subscale_transfer_and_removal_retains_fractional_fee_credit() {
    with_pool(2, 0, 1, 4, "0", "0", |block, owner, pool, code, base, _| {
        let transfer = iroha_data_model::isi::Transfer::asset_quantity(
            AssetId::new(base.clone(), owner.clone()),
            "0.001".parse::<Quantity>().unwrap(),
            account(2),
        );
        execute_signed_body(
            block,
            &key_pair(55),
            Executable::Instructions(vec![transfer.into()].into()),
        )
        .expect_err("the ledger rejects a transfer finer than its native scale");
        let payable = iroha_data_model::isi::Transfer::asset_quantity(
            AssetId::new(base.clone(), owner.clone()),
            "0.01".parse::<Quantity>().unwrap(),
            account(2),
        );
        execute_signed_body(
            block,
            &key_pair(55),
            Executable::Instructions(vec![payable.into()].into()),
        )
        .unwrap();
        execute_signed_pool(
            block,
            pool,
            code,
            &key_pair(55),
            "seed_bin",
            &seed(0, "holder", "10", "10"),
        )
        .unwrap();
        execute_signed_pool(
            block,
            pool,
            code,
            &key_pair(2),
            "swap_exact_in_base",
            &Json::from(norito::json!({"amount_in":"1","min_out":"0.99"})),
        )
        .unwrap();
        execute_signed_pool(
            block,
            pool,
            code,
            &key_pair(55),
            "remove_position_liquidity",
            &Json::from(norito::json!({"position_id":"holder","shares":"7"})),
        )
        .unwrap();
        execute_signed_pool(
            block,
            pool,
            code,
            &key_pair(55),
            "collect_position_fees",
            &Json::from(norito::json!({"position_id":"holder"})),
        )
        .unwrap();
        assert_eq!(
            pool_bin_quantity(&block.transaction(), pool, "BinFeePotBase", 0),
            "0.003".parse().unwrap()
        );
    });
}

#[test]
fn governor_keeps_pointer_behind_live_inventory() {
    with_pool(2, 0, 1, 4, "0", "0", |block, _, pool, code, _, _| {
        for args in [seed(0, "active", "10", "10"), seed(2, "high", "10", "0")] {
            execute_signed_pool(block, pool, code, &key_pair(55), "seed_bin", &args).unwrap();
        }
        let mut setup = block.transaction_for_callback_testing();
        let trigger: iroha_data_model::trigger::TriggerId =
            "soraswap_range_governor_tick".parse().unwrap();
        // Activation installed the manifest's pre-commit trigger.
        setup.world.add_account_permission(
            &pool.subject_id(),
            iroha_executor_data_model::permission::smart_contract::CanUseContractPermission {
                contract: pool.clone(),
                permission: "Admin".parse().unwrap(),
            }
            .into(),
        );
        setup.world.add_account_permission(
            &pool.subject_id(),
            iroha_executor_data_model::permission::trigger::CanModifyTriggerMetadata { trigger }
                .into(),
        );
        setup.apply();
        execute_signed_pool(block,pool,code,&key_pair(55),"configure_range_governor",
            &Json::from(norito::json!({"cadence_slots":"0","max_fee_pips":"2000","target_active_bin":"2","max_active_bin_drift":"1","enabled":"1"}))).unwrap();
        execute_signed_pool(
            block,
            pool,
            code,
            &key_pair(55),
            "native_range_governor_tick",
            &Json::from(norito::json!({})),
        )
        .unwrap();
        let tx = block.transaction();
        assert_eq!(pool_integer(&tx, pool, "ActiveBin"), 0);
        assert_eq!(pool_integer(&tx, pool, "RangeGovernorLastAction"), 5);
        assert_eq!(pool_integer(&tx, pool, "FeePips"), 2000);
    });
}

#[test]
fn production_bin_price_compounds_each_percentage_step() {
    with_pool(2, 2, 100_000, 1, "0", "0", |block, _, pool, code, _, _| {
        execute_signed_pool(
            block,
            pool,
            code,
            &key_pair(55),
            "seed_bin",
            &seed(2, "price", "100", "100"),
        )
        .unwrap();
        assert_eq!(
            pool_bin_quantity(&block.transaction(), pool, "BinShareSupply", 2),
            Quantity::from(221u64)
        );
    });
}

#[test]
fn collection_transfers_only_whole_native_atoms() {
    with_pool(2, 0, 1, 1, "0", "0", |block, owner, pool, code, base, _| {
        execute_signed_pool(
            block,
            pool,
            code,
            &key_pair(55),
            "seed_bin",
            &seed(0, "lp", "50", "50"),
        )
        .unwrap();
        execute_signed_pool(
            block,
            pool,
            code,
            &key_pair(2),
            "swap_exact_in_base",
            &Json::from(norito::json!({"amount_in":"5","min_out":"4.98"})),
        )
        .unwrap();
        let before = balance(&block.transaction(), base, owner);
        execute_signed_pool(
            block,
            pool,
            code,
            &key_pair(55),
            "collect_position_fees",
            &Json::from(norito::json!({"position_id":"lp"})),
        )
        .unwrap();
        let tx = block.transaction();
        assert_eq!(
            balance(&tx, base, owner),
            before.checked_add(&"0.01".parse().unwrap()).unwrap()
        );
        assert_eq!(
            pool_bin_quantity(&tx, pool, "BinFeePotBase", 0),
            "0.005".parse().unwrap()
        );
    });
}

#[test]
fn proportional_base_deposit_mints_exact_shares_at_subscale_quote_value() {
    with_pool(28, 1, 100_000, 1, "0", "0", |block, _, pool, code, _, _| {
        for args in [
            seed(1, "initial", "0.0000000000000000000000000001", "0"),
            seed(1, "next", "1", "0"),
        ] {
            execute_signed_pool(block, pool, code, &key_pair(55), "seed_bin", &args).unwrap();
        }
        assert_eq!(
            pool_bin_quantity(&block.transaction(), pool, "BinShareSupply", 1),
            "1.0000000000000000000000000001"
                .parse::<Quantity>()
                .unwrap()
        );
    });
}
