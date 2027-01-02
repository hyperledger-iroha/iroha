//! Signed mixed-batch dispatcher through the production IVM public-input syscall.
//! The signed genesis, runtime selection and Network entry position are fixtures.
//! This does not exercise governance, block admission or finality.

use super::tests::{
    compile_bound_contract_import, contract_test_state_with_world, install_contract,
    install_contract_artifact_with_interface_and_lifecycle,
};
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
    state::{StateBlock, StateReadOnly, StateTransaction, World, WorldReadOnly},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    ValidationFail, asset::AssetBalancePolicy, executor::fault::IvmFaultKindV1, isi::Transfer,
    prelude::*, smart_contract::ContractAddress, transaction::executable::ContractInvocation,
};
use iroha_model_base::{domain::DomainId, topology::DataSpaceId};
use iroha_primitives::{nonzero, numeric::Quantity};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
use mv::storage::StorageReadOnly as _;

/// Which rules hold when the signed vault deposit is enabled.
#[derive(Clone, Copy, PartialEq)]
enum Rules {
    /// The query after the anonymous Parliament and the signing keys.
    Parliament,
    /// The same after the keyless referenda.
    KeylessReferenda,
    /// The recipe that Taira signs, with private payments and its poll owner.
    Taira,
}

fn select_vault_deposit(tx: &mut StateTransaction<'_, '_>, rules: Rules) {
    let catalog = release_catalog().unwrap();
    assert_eq!(tx.world.runtime_selection(), &catalog.baseline);
    if rules == Rules::Taira {
        let marker =
            crate::runtime::catalog::sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1()
                .unwrap();
        let founded = catalog.global_foundation(marker.id()).unwrap();
        for (id, descriptor) in &founded.definitions {
            tx.world.runtime_definitions.insert(*id, descriptor.clone());
        }
        *tx.world.runtime_selection.get_mut() = founded.selection.clone();
        assert!(crate::runtime::ironwood::enabled(
            tx.world.runtime_selection()
        ));
        assert_eq!(
            vault_deposit_query::access(tx.world.runtime_selection(), tx.block_height()),
            vault_deposit_query::Access::Enabled
        );
        return;
    }
    let mut sequence = vec![PARLIAMENT_ANONYMOUS.module, ACCOUNT_SIGNING_KEYS.module];
    if rules == Rules::KeylessReferenda {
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

/// Alice holds 20 units of one global asset. Bob holds nothing.
fn funded_world() -> (World, AssetId) {
    let authority = ALICE_ID.clone();
    let domain = DomainId::try_new("wonderland", "universal").unwrap();
    let definition =
        AssetDefinitionId::derive_from_components(domain.clone(), "collateral".parse().unwrap());
    let source = AssetId::new(definition.clone(), authority.clone());
    let mut asset = AssetDefinition::numeric(
        definition,
        "Collateral".to_owned(),
        AssetBalancePolicy::Global,
        None,
    )
    .build(&authority);
    asset.total_quantity = Quantity::from(20_u32);
    let world = World::with_assets(
        [Domain::new(domain).build(&authority)],
        [&authority, &*BOB_ID].map(|account| Account::new(account.clone()).build(&authority)),
        [asset],
        [Asset::new(source.clone(), Quantity::from(20_u32))],
        [],
    );
    (world, source)
}

fn sign(network: NetworkId, executable: Executable) -> SignedTransaction {
    TransactionBuilder::new(
        network,
        ALICE_ID.clone(),
        FeePaymentIntent::authority(Vec::new(), Some(nonzero!(50_000_000_u64))),
    )
    .with_executable(executable)
    .sign(ALICE_KEYPAIR.private_key())
}

/// Open a disposable transaction with the Network entry position of `signed`.
fn enter<'block, 'state>(
    block: &'block mut StateBlock<'state>,
    signed: &SignedTransaction,
) -> StateTransaction<'block, 'state> {
    let identity = signed.hash_as_entrypoint();
    let mut tx = block.transaction_for_fastpq_testing(Hash::from(identity));
    tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    tx.current_network_entrypoint_hash = Some(identity);
    tx.current_entrypoint_index = Some(0);
    tx
}

/// A contract that reads neither a receipt nor its own balance cannot notice the rule: the same
/// signed transactions give the same results, gas, events, stored values and balances without it.
#[test]
fn transactions_without_a_receipt_are_identical_with_and_without_the_rule() {
    let authority = ALICE_ID.clone();
    let (world, source) = funded_world();
    let state = Box::new(contract_test_state_with_world(&authority, world));
    let definition = source.definition().clone();
    let address = install_contract(
        &state,
        &authority,
        &format!(
            r#"
seiyaku PlainCalls {{
  state int Counter;
  hajimari() {{ Counter = 0; }}
  fn asset() -> AssetDefinitionId {{ return AssetDefinitionId::parse("{definition}"); }}
  kotoage fn count() authorize(anyone) {{ Counter = 5; }}
  kotoage fn pay_back() authorize(anyone) {{
    ledger::asset::transfer(
      source: context::seiyaku_subject(),
      destination: context::authority(),
      asset_definition: asset(),
      amount: quantity::try_from_int(2).unwrap_or(0),
    );
  }}
  kotoage fn read_caller() authorize(anyone) -> quantity {{
    return ledger::asset::balance(account: context::authority(), asset_definition: asset());
  }}
  kotoage fn decline() authorize(anyone) -> Result<int, int> {{
    Counter = 6;
    return Result::err(7);
  }}
  kotoage fn read_receipt() authorize(anyone) -> bytes {{
    return context::public_input(name: Name::parse("signed_vault_deposit_v1"));
  }}
}}
"#
        ),
        16,
    );
    let code_hash = *state
        .view()
        .world()
        .contract_instances
        .get(&address)
        .unwrap();
    let vault = AssetId::new(definition.clone(), address.subject_id());
    let other = AssetId::new(definition, BOB_ID.clone());
    let call = |entrypoint: &str| ContractInvocation {
        contract_address: address.clone(),
        expected_code_hash: code_hash,
        entrypoint: entrypoint.to_owned(),
        arguments: None,
    };
    let run = |entrypoint: &str| ExecutableBatchItem::ContractCall(call(entrypoint));
    let pay = |to: &AssetId| {
        ExecutableBatchItem::Instruction(
            Transfer::asset_quantity(source.clone(), 7_u32, to.account().clone()).into(),
        )
    };
    let batch = |items: Vec<ExecutableBatchItem>| Executable::Batch(items.into());
    let cases = [
        ("single call", Executable::ContractCall(call("count")), true),
        (
            "unpaid returned error",
            Executable::ContractCall(call("decline")),
            true,
        ),
        (
            "receipt without a payment",
            Executable::ContractCall(call("read_receipt")),
            false,
        ),
        ("one item", batch(vec![run("read_caller")]), true),
        (
            "payment to another account",
            batch(vec![pay(&other), run("read_caller")]),
            true,
        ),
        (
            "payment to another account, returned error",
            batch(vec![pay(&other), run("decline")]),
            true,
        ),
        (
            "payment to another account, receipt",
            batch(vec![pay(&other), run("read_receipt")]),
            false,
        ),
        ("call first", batch(vec![run("count"), pay(&vault)]), true),
        (
            "two calls after the payment",
            batch(vec![pay(&vault), run("pay_back"), run("count")]),
            true,
        ),
        (
            "two payments",
            batch(vec![pay(&vault), pay(&vault), run("pay_back")]),
            true,
        ),
        (
            "issued but unread",
            batch(vec![pay(&vault), run("pay_back")]),
            true,
        ),
    ]
    .map(|(case, executable, accepted)| {
        (case, sign(*state.network_id_ref(), executable), accepted)
    });
    let mut block = state.block(BlockHeader::new(
        nonzero!(4_u64),
        state.view().latest_block_hash(),
        None,
        0,
        0,
    ));
    let mut observe = |enabled: bool| {
        if enabled {
            let mut setup = block.transaction();
            select_vault_deposit(&mut setup, Rules::Parliament);
            setup.apply();
        }
        let mut cache = IvmCache::new();
        cases
            .iter()
            .map(|(case, signed, accepted)| {
                let mut tx = enter(&mut block, signed);
                let result = Executor::Initial
                    .execute_transaction(&mut tx, &authority, signed, &mut cache)
                    .map_err(crate::execution_attempt::expect_completed_rejection);
                assert_eq!(result.is_ok(), *accepted, "{case}: {result:?}");
                if *accepted {
                    assert!(tx.last_tx_gas_used > 0, "{case} reports its gas");
                }
                let stored = tx
                    .world
                    .smart_contract_state
                    .iter()
                    .map(|(path, value)| (path.clone(), value.clone()))
                    .collect::<Vec<_>>();
                (
                    *case,
                    result,
                    tx.last_tx_gas_used,
                    tx.world.external_event_buf.clone(),
                    stored,
                    [&source, &vault, &other].map(|asset| balance(&tx.world, asset)),
                )
            })
            .collect::<Vec<_>>()
    };
    let (without, with) = (observe(false), observe(true));
    for (before, after) in without.iter().zip(&with) {
        assert_eq!(before, after);
    }
    // The comparison sees real effects: a payment, a payout and a stored value.
    let effects = |case: &str| without.iter().find(|seen| seen.0 == case).unwrap();
    assert!(!effects("issued but unread").3.is_empty());
    assert_eq!(
        effects("issued but unread").5,
        [15_u32, 5, 0].map(Quantity::from)
    );
    assert_ne!(effects("single call").4, effects("one item").4);
}

#[test]
fn signed_vault_deposit_dispatches_once_and_rolls_back_rejected_payments() {
    exercise_dispatch(Rules::Parliament);
}

#[test]
fn signed_vault_deposit_after_keyless_referenda_preserves_payment_rollback() {
    exercise_dispatch(Rules::KeylessReferenda);
}

#[test]
fn signed_vault_deposit_under_taira_recipe_reads_once_and_rolls_back_rejected_payments() {
    exercise_dispatch(Rules::Taira);
}

fn exercise_dispatch(rules: Rules) {
    let authority = ALICE_ID.clone();
    let (world, source) = funded_world();
    let definition = source.definition().clone();
    let state = Box::new(contract_test_state_with_world(&authority, world));
    // Another contract can never read this contract's receipt, called directly or nested.
    let reader = install_contract(
        &state,
        &authority,
        r#"
seiyaku DepositReader {
  kotoage fn read() authorize(anyone) -> bytes {
    return context::public_input(name: Name::parse("signed_vault_deposit_v1"));
  }
}
"#,
        16,
    );
    // Compare the Blob at the guest ABI, as a funded contract does. The asset
    // and quantity on the right are independent of the signed transaction.
    let guest = format!(
        r#"
seiyaku VaultProbe {{
  import seiyaku "reader.to" as DepositReader;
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
  kotoage fn decline() authorize(anyone) -> Result<int, int> {{
    check_deposit();
    return Result::err(7);
  }}
  kotoage fn decline_unread() authorize(anyone) -> Result<int, int> {{ return Result::err(7); }}
  kotoage fn delegate() authorize(anyone) {{
    let reader = DepositReader::at(address: b"{reader}");
    let receipt = reader.read();
    require(receipt == receipt, DepositError::WrongReceipt);
  }}
}}
"#
    );
    let guest = compile_bound_contract_import(&state, &reader, "reader.to", &guest);
    let address = install_contract_artifact_with_interface_and_lifecycle(
        &state,
        &authority,
        guest,
        17,
        false,
        |_| {},
    );
    let vault = AssetId::new(definition, address.subject_id());
    let installed = |address: &ContractAddress| {
        *state
            .view()
            .world()
            .contract_instances
            .get(address)
            .unwrap()
    };
    let (code_hash, reader_hash) = (installed(&address), installed(&reader));
    let call = |entrypoint: &str| ContractInvocation {
        contract_address: address.clone(),
        expected_code_hash: code_hash,
        entrypoint: entrypoint.to_owned(),
        arguments: None,
    };
    let mut block = state.block(BlockHeader::new(
        if rules == Rules::KeylessReferenda {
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
    let bind = sign(
        *state.network_id_ref(),
        Executable::ContractCall(call("bind_probe")),
    );
    for enabled in [false, true] {
        if enabled {
            let mut setup = block.transaction();
            select_vault_deposit(&mut setup, rules);
            setup.apply();
        }
        let mut tx = enter(&mut block, &bind);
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

    let read = ContractInvocation {
        contract_address: reader.clone(),
        expected_code_hash: reader_hash,
        entrypoint: "read".to_owned(),
        arguments: None,
    };
    let denied = |error: &ValidationFail, at: Hash| {
        matches!(error, ValidationFail::IvmFault(f)
            if f.kind == IvmFaultKindV1::PermissionDenied && f.site.code_hash == at)
    };
    for (case, amount, calls) in [
        ("wrong amount", 6_u32, vec![call("accept")]),
        ("read twice", 7, vec![call("twice")]),
        ("declined after reading", 7, vec![call("decline")]),
        ("declined unread", 7, vec![call("decline_unread")]),
        ("read by a nested contract", 7, vec![call("delegate")]),
        ("read by an unpaid contract", 7, vec![read.clone()]),
        ("two calls", 7, vec![call("accept"), call("accept")]),
        (
            "unpaid contract first",
            7,
            vec![read.clone(), call("accept")],
        ),
        ("unpaid contract second", 7, vec![call("accept"), read]),
        ("accepted", 7, vec![call("accept")]),
    ] {
        let payment = Transfer::asset_quantity(source.clone(), amount, address.subject_id());
        let signed = sign(
            *state.network_id_ref(),
            Executable::Batch(
                std::iter::once(ExecutableBatchItem::Instruction(payment.into()))
                    .chain(calls.into_iter().map(ExecutableBatchItem::ContractCall))
                    .collect::<Vec<_>>()
                    .into(),
            ),
        );
        let mut tx = enter(&mut block, &signed);
        assert_eq!(balance(&tx.world, &source), Quantity::from(20_u32));
        assert_eq!(balance(&tx.world, &vault), Quantity::zero());
        let result = Executor::Initial
            .execute_transaction(&mut tx, &authority, &signed, &mut cache)
            .map_err(crate::execution_attempt::expect_completed_rejection);
        if case == "accepted" {
            result.expect("a single matching receipt must pass the guest checks");
            tx.apply();
            continue;
        }
        let error = result.expect_err(case);
        let expected = match case {
            "wrong amount" => matches!(&error, ValidationFail::ContractRejected(e)
                if e.code == 1 && e.name == "WrongReceipt"),
            // The payment must not outlive a call that returned an error instead of trapping.
            "declined after reading" | "declined unread" => {
                matches!(&error, ValidationFail::NotPermitted(reason)
                    if reason.contains("signed vault deposit"))
            }
            // The fault sits in the reader, so the nested call itself was admitted.
            "read by a nested contract"
            | "read by an unpaid contract"
            | "unpaid contract first" => denied(&error, reader_hash),
            _ => denied(&error, code_hash),
        };
        assert!(expected, "{case}: {error:?}");
        // Rejected transaction overlays are dropped. The next iteration starts
        // with the entire original balance even after a successful item zero.
    }
    // Without a payment, a returned error still completes its transaction as before.
    let declined = sign(
        *state.network_id_ref(),
        Executable::ContractCall(call("decline_unread")),
    );
    let mut tx = enter(&mut block, &declined);
    Executor::Initial
        .execute_transaction(&mut tx, &authority, &declined, &mut cache)
        .map_err(crate::execution_attempt::expect_completed_rejection)
        .expect("an unpaid returned error is an ordinary result");
    drop(tx);
    let committed = block.transaction();
    assert_eq!(balance(&committed.world, &source), Quantity::from(13_u32));
    assert_eq!(balance(&committed.world, &vault), Quantity::from(7_u32));
}
