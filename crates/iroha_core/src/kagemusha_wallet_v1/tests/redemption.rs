//! Funded redemption, replay and restoration under a governed ledger selection.
use super::*;
use crate::kagemusha_wallet_v1::redemption as index;
use crate::runtime::{obligations, release_catalog};
use iroha_data_model::{
    isi::kagemusha_wallet::KagemushaWalletLedgerV1,
    runtime::definition::{RestrictionEntryV1, RestrictionV1, SelectionError},
};

pub(super) fn successor(state: &State) -> iroha_data_model::runtime::definition::RootSelectionV1 {
    let catalog = release_catalog().unwrap();
    let before = state.view().world.runtime_selection().clone();
    catalog
        .activation(
            crate::runtime::catalog::additions::KAGEMUSHA_REDEMPTION.module,
            &before,
            &catalog.definitions,
            state.network_id,
            25,
            [9; 32],
        )
        .unwrap()
        .apply(&before, &catalog.definitions)
        .unwrap()
        .selection
}

pub(super) fn funded(
    tx: &mut StateTransaction<'_, '_>,
    memory: &Memory,
    selected: iroha_data_model::runtime::definition::RootSelectionV1,
    command: &LoadCommand,
) -> Result<()> {
    index::check_transition(&tx.world, &selected, 25)?;
    spartan_registry::select_published(tx, selected);
    let mut ledger = wsv::WsvLedger::new(tx, &memory.authority)?;
    issue_load(&mut ledger, command)?;
    assert!(index::live(&tx.world));
    Ok(())
}

pub(super) fn check(state: &State, command: &LoadCommand, remaining: u128) {
    let view = state.view();
    let bucket = storage::key(index::OUTSTANDING, command.scheme, command.asset);
    let rows = view.world.kagemusha_wallet_ledger();
    assert_eq!(
        storage::decode::<u128>(rows.get(&bucket).unwrap(), 256).unwrap(),
        remaining
    );
    assert_eq!(index::live(view.world()), remaining > 0);
    // These orchestration fixtures use a local verifier. Restore separately
    // requires the original installed pack whenever a funded bucket survives.
    index::validate_producer(view.world()).unwrap();
    storage::validate_snapshot(rows.iter(), |k| rows.get(k).map(Vec::as_slice)).unwrap();
}

// A structurally closed selection can still forbid execution. Check that
// restoration distinguishes ordinary completion from new admission.
fn check_funded_restrictions(state: &mut State, installed: bool) {
    let catalog = release_catalog().unwrap();
    let mut block = state.world.block();
    let mut tx = block.transaction_without_telemetry(Default::default(), 0);
    let selected = tx.runtime_selection().clone();
    let binding = selected
        .bindings
        .iter()
        .find(|binding| binding.wire_id == KagemushaWalletLedgerV1::WIRE_ID)
        .unwrap();
    for definition in [binding.interface, binding.implementation] {
        let mut restricted = selected.clone();
        restricted.restrictions = vec![RestrictionEntryV1 {
            definition,
            restriction: RestrictionV1::CompletionOnly(4),
        }];
        restricted.check_closure(&catalog.definitions).unwrap();
        *tx.runtime_selection.get_mut() = restricted.clone();
        let recovered = index::validate_generation(&*tx);
        if installed {
            recovered.unwrap();
        } else {
            assert!(matches!(recovered, Err(Error::ArtifactsUnavailable)));
        }
        restricted.restrictions[0].restriction = RestrictionV1::Disabled(4);
        restricted.check_closure(&catalog.definitions).unwrap();
        *tx.runtime_selection.get_mut() = restricted;
        assert!(
            matches!(index::validate_generation(&*tx), Err(Error::Lifecycle)),
            "a funded cut cannot restore a disabled redemption path"
        );
    }
}

#[test]
fn restored_load_history_must_match_wallet_and_retained_event_counts() {
    let mut memory = Memory::new();
    let command = memory.active();
    let mut state = world_state(&memory, true);
    register(&mut state, &memory, 1).unwrap();
    let activation = fixture("KagemushaWalletActivationV1");
    let issued = transact(&mut state, 2, |tx| {
        let mut ledger = wsv::WsvLedger::new(tx, &memory.authority)?;
        activate(&mut ledger, &Verifier::new(true), &activation)?;
        issue_load(&mut ledger, &command)
    })
    .unwrap();
    let mut rows: BTreeMap<_, _> = state
        .view()
        .world
        .kagemusha_wallet_ledger()
        .iter()
        .map(|(key, bytes)| (*key, bytes.clone()))
        .collect();
    let verify = |rows: &BTreeMap<_, Vec<u8>>| {
        storage::validate_snapshot(rows.iter(), |k| rows.get(k).map(Vec::as_slice))
    };
    verify(&rows).unwrap();
    let wallet = storage::key(storage::WALLET, command.scheme, command.wallet);
    let mut record: WalletRecord = storage::decode(&rows[&wallet], rows[&wallet].len()).unwrap();
    assert_eq!(record.next_load, 1);
    record.next_load = 2;
    rows.insert(wallet, storage::encode(&record).unwrap());
    assert!(
        verify(&rows).is_err(),
        "the second promised Load is missing"
    );
    record.next_load = 1;
    rows.insert(wallet, storage::encode(&record).unwrap());
    let key = storage::issuance_key(command.scheme, command.wallet, command.request_id);
    let original = rows.remove(&key).unwrap();
    let path =
        crate::kagemusha_wallet_v1::event_evidence::key(issued.body.receipt_digest().unwrap());
    let evidence = rows.remove(&path).unwrap();
    assert!(verify(&rows).is_err(), "a vanished history is not a drain");
    record.next_load = 0;
    rows.insert(wallet, storage::encode(&record).unwrap());
    rows.insert(path, evidence);
    assert!(verify(&rows).is_err(), "event path without its issuance");
    record.next_load = 1;
    rows.insert(wallet, storage::encode(&record).unwrap());
    rows.insert(key, original);
    verify(&rows).unwrap();
}

#[test]
fn restored_loads_require_distinct_ordinals_even_when_all_counts_balance() {
    let mut memory = Memory::new();
    let first = memory.active();
    let mut other = first.clone();
    other.request_id = [9; 32]; // sorts before the first request
    let seed = |command: &LoadCommand| {
        let mut state = world_state(&memory, true);
        register(&mut state, &memory, 1).unwrap();
        let activation = fixture("KagemushaWalletActivationV1");
        let issued = transact(&mut state, 2, |tx| {
            let mut ledger = wsv::WsvLedger::new(tx, &memory.authority)?;
            activate(&mut ledger, &Verifier::new(true), &activation)?;
            issue_load(&mut ledger, command)
        })
        .unwrap();
        (state, issued)
    };
    let (mut state, _) = seed(&first);
    let (alternate, duplicate) = seed(&other);
    other.ordinal = 1;
    let second = transact(&mut state, 3, |tx| {
        issue_load(&mut wsv::WsvLedger::new(tx, &memory.authority)?, &other)
    })
    .unwrap();
    let mut rows: BTreeMap<_, _> = state
        .view()
        .world
        .kagemusha_wallet_ledger()
        .iter()
        .map(|(key, bytes)| (*key, bytes.clone()))
        .collect();
    let verify = |rows: &BTreeMap<_, Vec<u8>>| {
        storage::validate_snapshot(rows.iter(), |k| rows.get(k).map(Vec::as_slice))
    };
    // Valid request ordering is the reverse of ordinal order.
    verify(&rows).unwrap();
    // Use a second genuine ordinal-zero receipt and its own valid event path
    // in place of ordinal one. The wallet and event totals still both equal two.
    let path = |row: &Issuance| {
        super::super::super::event_evidence::key(row.body.receipt_digest().unwrap())
    };
    let key = storage::issuance_key(other.scheme, other.wallet, other.request_id);
    rows.remove(&path(&second)).unwrap();
    let view = alternate.view();
    let original = view.world.kagemusha_wallet_ledger();
    for k in [key, path(&duplicate)] {
        let bytes = original.get(&k).unwrap();
        storage::validate_row(&k, bytes).unwrap();
        rows.insert(k, bytes.clone());
    }
    assert!(matches!(verify(&rows), Err(Error::Binding)));
}

#[test]
fn unindexed_issuance_requires_an_executable_ledger_in_each_generation() {
    let mut memory = Memory::new();
    let command = memory.active();
    let mut state = world_state(&memory, true);
    register(&mut state, &memory, 1).unwrap();
    let original = state.view().world.runtime_selection().clone();
    let catalog = release_catalog().unwrap();
    let binding = original
        .bindings
        .iter()
        .find(|b| b.wire_id == KagemushaWalletLedgerV1::WIRE_ID)
        .unwrap();
    let restrict = |definition, restriction| {
        let mut cut = original.clone();
        cut.restrictions = vec![RestrictionEntryV1 {
            definition,
            restriction,
        }];
        cut.check_closure(&catalog.definitions).unwrap();
        cut
    };

    // Registration and an existing deposit do not create a liability.
    {
        let mut block = state.world.block();
        let mut tx = block.transaction_without_telemetry(Default::default(), 0);
        *tx.runtime_selection.get_mut() = restrict(binding.interface, RestrictionV1::Disabled(1));
        index::validate_generation(&*tx).unwrap();
    }
    let selected = successor(&state);
    let activation = fixture("KagemushaWalletActivationV1");
    transact(&mut state, 2, |tx| {
        let mut ledger = wsv::WsvLedger::new(tx, &memory.authority)?;
        activate(&mut ledger, &Verifier::new(true), &activation)?;
        issue_load(&mut ledger, &command)?;
        Ok(())
    })
    .unwrap();
    assert!(index::live(&state.world.view()));
    index::validate_generation(&state.world.view()).unwrap();
    assert!(matches!(
        index::check_transition(&state.world.view(), &selected, 25),
        Err(Error::Unavailable)
    ));

    // Inject a structurally valid cut that the live obligation would prevent
    // at activation. Its successor cannot repair the prior generation.
    transact(&mut state, 3, |tx| {
        *tx.world.runtime_selection.get_mut() =
            restrict(binding.interface, RestrictionV1::Disabled(3));
        Ok(())
    })
    .unwrap();
    assert!(matches!(
        index::validate_generation(&state.world.view()),
        Err(Error::Lifecycle)
    ));
    index::validate_generation(&state.world.block_and_revert()).unwrap();
    transact(&mut state, 4, |tx| {
        *tx.world.runtime_selection.get_mut() =
            restrict(binding.interface, RestrictionV1::CompletionOnly(4));
        Ok(())
    })
    .unwrap();
    index::validate_generation(&state.world.view()).unwrap();
    assert!(matches!(
        index::validate_generation(&state.world.block_and_revert()),
        Err(Error::Lifecycle)
    ));

    let mut block = state.world.block();
    let mut tx = block.transaction_without_telemetry(Default::default(), 0);
    *tx.runtime_selection.get_mut() = restrict(binding.implementation, RestrictionV1::Disabled(4));
    assert!(matches!(
        index::validate_generation(&*tx),
        Err(Error::Lifecycle)
    ));
    *tx.runtime_selection.get_mut() =
        restrict(binding.implementation, RestrictionV1::AdmissionClosed(4));
    index::validate_generation(&*tx).unwrap();
    let other = original
        .bindings
        .iter()
        .find(|b| b.interface != binding.interface)
        .unwrap();
    *tx.runtime_selection.get_mut() = restrict(other.interface, RestrictionV1::Disabled(1));
    index::validate_generation(&*tx).unwrap();
    tx.runtime_selection
        .get_mut()
        .bindings
        .retain(|b| b.wire_id != KagemushaWalletLedgerV1::WIRE_ID);
    assert!(matches!(
        index::validate_generation(&*tx),
        Err(Error::Lifecycle)
    ));
}

#[test]
fn indexed_restore_rejects_depletion_missing_installation_and_substitution() {
    use iroha_data_model::IntoKeyValue as _;

    let mut memory = Memory::new();
    let command = memory.active();
    let mut state = world_state(&memory, true);
    register(&mut state, &memory, 1).unwrap();
    let selected = successor(&state);
    let activation = fixture("KagemushaWalletActivationV1");
    transact(&mut state, 2, |tx| {
        activate(
            &mut wsv::WsvLedger::new(tx, &memory.authority)?,
            &Verifier::new(true),
            &activation,
        )?;
        funded(tx, &memory, selected, &command)
    })
    .unwrap();

    // Exact receipt, event path, producer and totals, but the local test verifier
    // installed no original. The preceding registration-only cut is valid.
    check(&state, &command, command.amount);
    assert!(matches!(
        index::validate_generation(&state.world.view()),
        Err(Error::ArtifactsUnavailable)
    ));
    index::validate_generation(&state.world.block_and_revert()).unwrap();

    check_funded_restrictions(&mut state, false);

    // Modify a disposable overlay only. The payer still has more than the debt.
    // Neither those funds nor the historical receipt can replace this reserve.
    let reserve = custody::reserve_id(&memory.registration);
    let mut block = state.world.block();
    let mut tx = block.transaction_without_telemetry(Default::default(), 0);
    let original = tx.assets.remove(reserve.clone()).unwrap();
    assert!(matches!(
        index::validate_generation(&*tx),
        Err(Error::InsufficientFunds)
    ));
    let quantity = |amount: u128| {
        Quantity::try_from_numeric(Numeric::new(amount, memory.registration.asset.scale)).unwrap()
    };
    for amount in [command.amount - 1, command.amount] {
        let (id, value) = Asset::new(reserve.clone(), quantity(amount)).into_key_value();
        tx.assets.insert(id, value);
        let restored = index::validate_generation(&*tx);
        if amount < command.amount {
            assert!(matches!(restored, Err(Error::InsufficientFunds)));
        } else {
            assert!(matches!(restored, Err(Error::ArtifactsUnavailable)));
        }
    }
    tx.assets.insert(reserve, original);
    let definition = &memory.registration.asset.asset;
    let mut changed = memory.registration.asset.asset_incarnation;
    changed[0] ^= 1;
    let prior = tx
        .axt_asset_incarnations
        .insert(
            definition.clone(),
            AxtAssetIncarnationV1::try_from_bytes(changed).unwrap(),
        )
        .unwrap();
    assert!(matches!(
        index::validate_generation(&*tx),
        Err(Error::Binding)
    ));
    tx.axt_asset_incarnations.insert(definition.clone(), prior);

    // A row at the expected key cannot substitute for the signed verifier.
    tx.kagemusha_wallet_ledger.insert(
        artifacts::key(command.scheme),
        storage::encode(&memory.registration).unwrap(),
    );
    assert!(matches!(
        index::validate_generation(&*tx),
        Err(Error::Binding)
    ));
}

#[test]
#[ignore = "generates the complete signed native verifier inventory, run optimized"]
fn indexed_restore_accepts_funded_reserve_with_authenticated_installation() {
    use iroha_core_zk::kagemusha_wallet_artifacts_v1::engineering_fixture;

    let (pack, installation) = engineering_fixture::signed_inventory();
    let mut memory = Memory::new();
    let mut command = memory.active();
    memory.registration.scheme =
        KagemushaWalletSchemeV1::decode_canonical(&pack.scheme, &installation.scheme_id).unwrap();
    command.scheme = installation.scheme_id;
    let mut state = world_state(&memory, true);
    register(&mut state, &memory, 1).unwrap();
    let selected = successor(&state);
    transact(&mut state, 2, |tx| {
        wsv::WsvLedger::new(tx, &memory.registration.reserve)?.install_verifier_pack(
            command.scheme,
            command.asset,
            installation.manifest_digest,
            pack.to_canonical_bytes().unwrap(),
        )?;
        // The engineering pack supplies real installation authority for this
        // fixture only. Seed the lifecycle row without claiming a Bootstrap proof.
        tx.world.kagemusha_wallet_ledger.insert(
            storage::key(storage::WALLET, command.scheme, command.wallet),
            storage::encode(&WalletRecord {
                asset: command.asset,
                phase: Phase::Active,
                activation: [1; 32],
                next_load: 0,
            })?,
        );
        funded(tx, &memory, selected, &command)
    })
    .unwrap();
    index::validate_generation(&state.world.view()).unwrap();
    check_funded_restrictions(&mut state, true);
    transact(&mut state, 3, |_| Ok(())).unwrap();
    index::validate_generation(&state.world.block_and_revert()).unwrap();
}

#[test]
fn funded_ordinary_load_needs_its_completion_closure_until_drain() {
    let mut memory = Memory::new();
    let mut command = memory.active();
    let claim: KagemushaWalletUnloadClaimV1 = fixture("KagemushaWalletUnloadClaimV1");
    command.amount = claim.verify(&memory.registration.scheme).unwrap().amount;
    let KagemushaWalletUnloadChargeV1::Quoted { quote, beneficiary } = &claim.charge else {
        panic!("expected the charged Unload fixture")
    };
    let charge = quote.body.online_charge;
    assert!(charge > 0 && charge < command.amount);
    memory.balances.entry(beneficiary.clone()).or_insert(0);
    let scale = memory.registration.asset.scale;
    let quantity =
        |amount: u128| Quantity::from_canonical_numeric(Numeric::new(amount, scale)).unwrap();
    let mut state = world_state(&memory, true);
    register(&mut state, &memory, 1).unwrap();
    let catalog = release_catalog().unwrap();
    let before = state.view().world.runtime_selection().clone();
    let current = &successor(&state);
    let reserve = &memory.registration.reserve;
    let unrelated = balance(&state, &memory, reserve);
    assert!(!unrelated.is_zero());
    let payer_before = balance(&state, &memory, &memory.authority);
    let beneficiary_before = balance(&state, &memory, beneficiary);
    assert_eq!(claim.account, memory.authority);
    assert_ne!(&claim.account, beneficiary);
    let activation = fixture("KagemushaWalletActivationV1");
    transact(&mut state, 2, |tx| {
        index::check_transition(&tx.world, current, 25)?;
        spartan_registry::select_published(tx, current.clone());
        assert!(!index::live(&tx.world));
        activate(
            &mut wsv::WsvLedger::new(tx, &memory.authority)?,
            &Verifier::new(true),
            &activation,
        )
    })
    .unwrap();
    let issued = transact(&mut state, 3, |tx| {
        let mut ledger = wsv::WsvLedger::new(tx, &memory.authority)?;
        let first = issue_load(&mut ledger, &command)?;
        assert_eq!(issue_load(&mut ledger, &command)?, first);
        Ok(first)
    })
    .unwrap();
    assert_eq!(issued.body.amount, command.amount);
    let bucket = storage::key(index::OUTSTANDING, command.scheme, command.asset);
    let outstanding = |state: &State| {
        let view = state.view();
        let bytes = view.world.kagemusha_wallet_ledger().get(&bucket).unwrap();
        storage::decode::<u128>(bytes, 256).unwrap()
    };
    assert_eq!(outstanding(&state), command.amount);
    let principal = quantity(command.amount);
    let payer_after_load = payer_before.checked_sub(&principal).unwrap();
    assert_eq!(
        balance(&state, &memory, &memory.authority),
        payer_after_load
    );
    assert_eq!(
        balance(&state, &memory, reserve),
        unrelated.checked_add(&principal).unwrap()
    );
    assert_eq!(balance(&state, &memory, beneficiary), beneficiary_before);
    let wire = KagemushaWalletLedgerV1::WIRE_ID;
    let bound = current.bindings.iter().find(|b| b.wire_id == wire).unwrap();
    let mut removed = current.clone();
    removed.bindings.retain(|b| b.wire_id != wire);
    // Removing just the binding already violates structural closure. Use a
    // well-formed disable below to isolate the missing obligation check.
    assert!(matches!(
        removed.check_closure(&catalog.definitions),
        Err(SelectionError::Unbound(name)) if name == wire
    ));
    let mut completing = current.clone();
    completing.restrictions = vec![RestrictionEntryV1 {
        definition: bound.interface,
        restriction: RestrictionV1::CompletionOnly(4),
    }];
    let mut disabled = completing.clone();
    disabled.restrictions[0].restriction = RestrictionV1::Disabled(4);
    completing.check_closure(&catalog.definitions).unwrap();
    disabled.check_closure(&catalog.definitions).unwrap();
    let paid = transact(&mut state, 4, |tx| {
        assert!(index::live(&tx.world));
        assert!(matches!(
            index::validate_generation(&tx.world),
            Err(Error::ArtifactsUnavailable)
        ));
        assert!(index::check_transition(&tx.world, &before, 25).is_err());
        let live = obligations::LiveObligations::of(&tx.world).with_registered(&tx.world, 4_000);
        for next in [&removed, &disabled] {
            assert!(obligations::stranded(current, next, &catalog.definitions, &live).is_some());
        }
        assert!(obligations::stranded(current, &completing, &catalog.definitions, &live).is_none());
        index::check_transition(&tx.world, &completing, 25)?;
        spartan_registry::select_published(tx, completing.clone());
        pay_unload(
            &mut wsv::WsvLedger::new(tx, &memory.authority)?,
            &Verifier::new(true),
            &claim,
        )
    })
    .unwrap();
    assert_eq!(outstanding(&state), 0);
    // The drained cut is valid without a verifier. Its immediate predecessor
    // still has principal backed only by the test double and must fail restore.
    index::validate_generation(&state.world.view()).unwrap();
    assert!(matches!(
        index::validate_generation(&state.world.block_and_revert()),
        Err(Error::ArtifactsUnavailable)
    ));
    let paid_once = |state: &State| {
        assert_eq!(balance(state, &memory, reserve), unrelated);
        assert_eq!(
            balance(state, &memory, &claim.account),
            payer_after_load
                .checked_add(&quantity(command.amount - charge))
                .unwrap()
        );
        assert_eq!(
            balance(state, &memory, beneficiary),
            beneficiary_before.checked_add(&quantity(charge)).unwrap()
        );
    };
    paid_once(&state);
    let retry = transact(&mut state, 5, |tx| {
        assert!(!index::live(&tx.world));
        index::validate_generation(&tx.world)?;
        let live = obligations::LiveObligations::of(&tx.world).with_registered(&tx.world, 5_000);
        assert!(
            obligations::stranded(&completing, &disabled, &catalog.definitions, &live).is_none()
        );
        index::check_transition(&tx.world, &disabled, 25)?;
        pay_unload(
            &mut wsv::WsvLedger::new(tx, &memory.authority)?,
            &Verifier::new(true),
            &claim,
        )
    })
    .unwrap();
    assert_eq!(retry, paid);
    paid_once(&state);
    // The last claim has been discharged. Restoring a disabled producer
    // must now succeed for both the current and preceding generation.
    transact(&mut state, 6, |tx| {
        spartan_registry::select_published(tx, disabled.clone());
        index::validate_generation(&tx.world)
    })
    .unwrap();
    index::validate_generation(&state.world.view()).unwrap();
    index::validate_generation(&state.world.block_and_revert()).unwrap();
    paid_once(&state);
    let snapshot: BTreeMap<_, _> = state
        .view()
        .world
        .kagemusha_wallet_ledger()
        .iter()
        .map(|(key, bytes)| (*key, bytes.clone()))
        .collect();
    storage::validate_snapshot(snapshot.iter(), |k| snapshot.get(k).map(Vec::as_slice)).unwrap();
    let (_, scheme, id, _) = paid.key.ledger_key(command.scheme).components();
    let attribution = storage::key(index::PAID_UNLOAD, scheme, id);
    let mut corrupted = snapshot.clone();
    let record = corrupted.remove(&attribution).unwrap();
    let verify = |rows: &BTreeMap<_, Vec<u8>>| {
        storage::validate_snapshot(rows.iter(), |k| rows.get(k).map(Vec::as_slice))
    };
    assert!(verify(&corrupted).is_err());
    corrupted.insert(attribution, index::substitute_reserve(&record));
    assert!(verify(&corrupted).is_err());
    corrupted.insert(attribution, record);
    let replay = paid.key.ledger_key(command.scheme);
    let mut rebound = paid;
    rebound.transaction[0] ^= 1;
    corrupted.insert(replay, storage::encode(&rebound).unwrap());
    assert!(verify(&corrupted).is_err());
    corrupted.insert(replay, snapshot[&replay].clone());
    corrupted.insert(bucket, storage::encode(&1u128).unwrap());
    assert!(verify(&corrupted).is_err());
    let mut corrupted = snapshot;
    let count = *corrupted
        .keys()
        .find(|key| key.components().0 == index::POSITIVE)
        .unwrap();
    corrupted.insert(count, storage::encode(&1u64).unwrap());
    assert!(verify(&corrupted).is_err());
    corrupted.remove(&count);
    assert!(verify(&corrupted).is_err());
}
