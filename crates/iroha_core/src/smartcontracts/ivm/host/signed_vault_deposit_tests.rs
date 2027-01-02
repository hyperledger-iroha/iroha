//! Signed mixed-batch dispatcher through the production IVM public-input syscall.
//! The signed genesis, runtime selection and Network entry position are fixtures.
//! This does not exercise governance, block admission or finality.

use super::tests::{contract_test_state_with_world, install_contract};
use crate::{
    executor::Executor,
    runtime::{
        catalog::additions::{
            ACCOUNT_SIGNING_KEYS, CITIZEN_REFERENDA_KEYLESS, PARLIAMENT_ANONYMOUS,
        },
        change_set::PublishedDefinitions,
        release_catalog, vault_deposit_query,
    },
    smartcontracts::ivm::cache::IvmCache,
    state::{StateReadOnly, StateTransaction, World, WorldReadOnly},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    ValidationFail, asset::AssetBalancePolicy, executor::fault::IvmFaultKindV1, isi::Transfer,
    prelude::*, transaction::executable::ContractInvocation,
};
use iroha_model_base::{domain::DomainId, topology::DataSpaceId};
use iroha_primitives::{nonzero, numeric::Quantity};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

fn select_vault_deposit(tx: &mut StateTransaction<'_, '_>, keyless: bool) {
    let catalog = release_catalog().unwrap();
    assert_eq!(tx.world.runtime_selection(), &catalog.baseline);
    let mut sequence = vec![PARLIAMENT_ANONYMOUS.module, ACCOUNT_SIGNING_KEYS.module];
    if keyless {
        sequence.push(CITIZEN_REFERENDA_KEYLESS.module);
    }
    sequence.push(vault_deposit_query::MODULE);
    for (height, module) in (2_u64..).zip(sequence) {
        assert!(tx.block_height() >= height);
        let current = tx.world.runtime_selection().clone();
        let published = PublishedDefinitions(&tx.world.runtime_definitions);
        let change = catalog
            .activation(
                module,
                &current,
                &published,
                *tx.network_id(),
                height,
                [1; 32],
            )
            .unwrap();
        let applied = change.apply(&current, &published).unwrap();
        for (id, descriptor) in applied.published {
            tx.world.runtime_definitions.insert(id, descriptor);
        }
        *tx.world.runtime_selection.get_mut() = applied.selection;
    }
    assert_eq!(
        vault_deposit_query::access(tx.world.runtime_selection(), tx.block_height()),
        vault_deposit_query::Access::Enabled
    );
}

fn balance(world: &impl WorldReadOnly, id: &AssetId) -> Quantity {
    world.asset(id).map_or_else(
        |_| Quantity::zero(),
        |asset| asset.value().clone().into_inner(),
    )
}

#[test]
fn signed_vault_deposit_dispatches_once_and_rolls_back_rejected_payments() {
    exercise_dispatch(false);
}

#[test]
fn signed_vault_deposit_after_keyless_referenda_preserves_payment_rollback() {
    exercise_dispatch(true);
}

fn exercise_dispatch(keyless: bool) {
    let authority = ALICE_ID.clone();
    let domain = DomainId::try_new("wonderland", "universal").unwrap();
    let definition =
        AssetDefinitionId::derive_from_components(domain.clone(), "collateral".parse().unwrap());
    let source = AssetId::new(definition.clone(), authority.clone());
    let mut asset = AssetDefinition::numeric(
        definition.clone(),
        "Collateral".to_owned(),
        AssetBalancePolicy::Global,
        None,
    )
    .build(&authority);
    asset.total_quantity = Quantity::from(20_u32);
    let world = World::with_assets(
        [Domain::new(domain).build(&authority)],
        [Account::new(authority.clone()).build(&authority)],
        [asset],
        [Asset::new(source.clone(), Quantity::from(20_u32))],
        [],
    );
    let state = Box::new(contract_test_state_with_world(&authority, world));
    // Compare the Blob at the guest ABI, as a funded contract does. The asset
    // and quantity on the right are independent of the signed transaction.
    let guest = format!(
        r#"
seiyaku VaultProbe {{
  error enum DepositError {{ WrongReceipt = 1, WrongBalance = 2 }}
  fn check_deposit() {{
    let asset = AssetDefinitionId::parse("{definition}");
    let amount = quantity::try_from_int(7).unwrap_or(0);
    let receipt = context::public_input(name: Name::parse("signed_vault_deposit_v1"));
    require(receipt == codec::encode(value: (asset, amount)), DepositError::WrongReceipt);
    let balance = ledger::asset::balance(
      account: context::seiyaku_subject(),
      asset_definition: asset,
    );
    require(balance == amount, DepositError::WrongBalance);
  }}
  kotoage fn bind_probe() authorize(anyone) {{
    let observed = ledger::asset::balance(
      account: context::seiyaku_subject(),
      asset_definition: AssetDefinitionId::parse("{definition}"),
    );
    require(observed == quantity::try_from_int(0).unwrap_or(0), DepositError::WrongBalance);
  }}
  kotoage fn accept() authorize(anyone) {{ check_deposit(); }}
  kotoage fn twice() authorize(anyone) {{ check_deposit(); check_deposit(); }}
}}
"#
    );
    let address = install_contract(&state, &authority, &guest, 17);
    let vault = AssetId::new(definition, address.subject_id());
    let code_hash = *state
        .view()
        .world()
        .contract_instances
        .get(&address)
        .unwrap();
    let mut block = state.block(BlockHeader::new(
        if keyless {
            nonzero!(5_u64)
        } else {
            nonzero!(4_u64)
        },
        state.view().latest_block_hash(),
        None,
        0,
        0,
    ));
    // Query the bound contract's own absent global holding without a
    // receipt, as Uranai does when it binds the settlement asset. The
    // historical selection must preserve the caller's normal read policy.
    let mut cache = IvmCache::new();
    let bind = TransactionBuilder::new(
        *state.network_id_ref(),
        authority.clone(),
        FeePaymentIntent::authority(Vec::new(), Some(nonzero!(50_000_000_u64))),
    )
    .with_executable(Executable::ContractCall(ContractInvocation {
        contract_address: address.clone(),
        expected_code_hash: code_hash,
        entrypoint: "bind_probe".to_owned(),
        arguments: None,
    }))
    .sign(ALICE_KEYPAIR.private_key());
    for enabled in [false, true] {
        if enabled {
            let mut setup = block.transaction();
            select_vault_deposit(&mut setup, keyless);
            setup.apply();
        }
        let hash = bind.hash_as_entrypoint();
        let mut tx = block.transaction_for_fastpq_testing(Hash::from(hash));
        tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        tx.current_network_entrypoint_hash = Some(hash);
        tx.current_entrypoint_index = Some(0);
        let outcome = Executor::Initial
            .execute_transaction(&mut tx, &authority, &bind, &mut cache)
            .map_err(crate::execution_attempt::expect_completed_rejection);
        if enabled {
            outcome.expect("activated root can bind against its own empty global vault");
        } else {
            assert!(
                matches!(&outcome, Err(ValidationFail::IvmFault(f))
                    if f.kind == IvmFaultKindV1::PermissionDenied && f.site.code_hash == code_hash),
                "historical caller must not inherit a subject read: {outcome:?}"
            );
        }
        assert_eq!(balance(&tx.world, &source), Quantity::from(20_u32));
        assert_eq!(balance(&tx.world, &vault), Quantity::zero());
    }

    for (entrypoint, amount) in [("accept", 6_u32), ("twice", 7), ("accept", 7)] {
        let call = ContractInvocation {
            contract_address: address.clone(),
            expected_code_hash: code_hash,
            entrypoint: entrypoint.to_owned(),
            arguments: None,
        };
        let payment = Transfer::asset_quantity(source.clone(), amount, address.subject_id());
        let signed = TransactionBuilder::new(
            *state.network_id_ref(),
            authority.clone(),
            FeePaymentIntent::authority(Vec::new(), Some(nonzero!(50_000_000_u64))),
        )
        .with_executable(Executable::Batch(
            vec![
                ExecutableBatchItem::Instruction(payment.into()),
                ExecutableBatchItem::ContractCall(call),
            ]
            .into(),
        ))
        .sign(ALICE_KEYPAIR.private_key());
        let identity = signed.hash_as_entrypoint();
        let mut tx = block.transaction_for_fastpq_testing(Hash::from(identity));
        tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        tx.current_network_entrypoint_hash = Some(identity);
        tx.current_entrypoint_index = Some(0);
        assert_eq!(balance(&tx.world, &source), Quantity::from(20_u32));
        assert_eq!(balance(&tx.world, &vault), Quantity::zero());
        let result = Executor::Initial
            .execute_transaction(&mut tx, &authority, &signed, &mut cache)
            .map_err(crate::execution_attempt::expect_completed_rejection);
        match (entrypoint, amount) {
            ("accept", 6) => {
                let error = result.expect_err("the signed amount must reach the guest");
                assert!(
                    matches!(&error, ValidationFail::ContractRejected(e)
                        if e.code == 1 && e.name == "WrongReceipt"),
                    "unexpected rejection: {error:?}"
                );
            }
            ("twice", _) => {
                let error = result.expect_err("the receipt must already be consumed");
                assert!(
                    matches!(&error, ValidationFail::IvmFault(f)
                        if f.kind == IvmFaultKindV1::PermissionDenied && f.site.code_hash == code_hash),
                    "unexpected replay failure: {error:?}"
                );
            }
            _ => {
                result.expect("a single matching receipt must pass the guest checks");
                tx.apply();
            }
        }
        // Rejected transaction overlays are dropped. The next iteration starts
        // with the entire original balance even after a successful item zero.
    }
    let committed = block.transaction();
    assert_eq!(balance(&committed.world, &source), Quantity::from(13_u32));
    assert_eq!(balance(&committed.world, &vault), Quantity::from(7_u32));
}
