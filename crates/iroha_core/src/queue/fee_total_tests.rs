//! Decimal capacity and rollback of the queue's fee reservation totals.

use super::*;

#[test]
fn fee_totals_match_hash_order_when_live_holds_change() {
    let mut totals = LiveFeeTotals::default();
    let a = BTreeMap::from([(1, "0.25".parse::<Quantity>().unwrap())]);
    let b = BTreeMap::from([(1, Quantity::from(3u32)), (2, Quantity::zero())]);
    totals.add(&a);
    totals.add(&b);
    let never_scan = || std::iter::from_fn(|| panic!("ordinary fee lookup scanned live holds"));
    assert_eq!(
        totals
            .required(&1, &Quantity::one(), never_scan(), "test")
            .unwrap(),
        "4.25".parse::<Quantity>().unwrap()
    );
    assert!(!totals.0.contains_key(&2));
    totals.release(&a);
    assert_eq!(
        totals
            .required(&1, &Quantity::one(), never_scan(), "test")
            .unwrap(),
        4u32.into()
    );
    totals.release(&b);
    assert!(totals.0.is_empty());

    // The exact largest signed mantissa cannot absorb a fractional charge.
    let maximum: Quantity = "6703903964971298549787012499102923063739682910296196688861780721860882015036773488400937149083451713845015929093243025426876941405973284973216824503042047".parse().unwrap();
    let wide = BTreeMap::from([(1, maximum.clone())]);
    totals.add(&wide);
    assert!(totals.0[&1].1.is_none());
    assert!(matches!(
        totals.required(&1, &a[&1], std::iter::once(&maximum), "test"),
        Err(Error::NexusFeeAdmissionConfigInvalid {
            code: FeeRejectionCode::InvalidProgramConfiguration,
            ..
        })
    ));
    assert_eq!(
        totals
            .required(&1, &Quantity::zero(), std::iter::once(&maximum), "test")
            .unwrap(),
        maximum
    );
    totals.release(&wide);
    assert!(totals.0.is_empty());
}

#[test]
fn fee_totals_release_only_admitted_holds_across_all_resources() {
    use iroha_model_base::domain::DomainId;
    let payer = iroha_data_model::account::AccountId::new(
        iroha_crypto::KeyPair::try_from_seed(vec![1; 32], iroha_crypto::Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .clone(),
    );
    let definition = AssetDefinitionId::derive_from_components(
        DomainId::try_new("fees", "universal").unwrap(),
        "asset".parse().unwrap(),
    );
    let asset =
        FeeReservationAssetSource::Authority(AssetId::of(definition.clone(), payer.clone()));
    let window = FeeSponsorBudgetCounterKey {
        program_id: FeeSponsorProgramId::new(payer.clone(), "program".parse().unwrap()),
        asset_definition_id: definition,
        window: FeeSponsorBudgetWindow::Block(FeeSponsorBlockBudgetWindow { height: 5 }),
    };
    let lease = Hash::new(b"test fee lease");
    let hold = FeeAdmissionReservation {
        program_revision: Some(1),
        beneficiary: payer,
        asset_charges: BTreeMap::from([(asset.clone(), Quantity::one())]),
        asset_remaining: BTreeMap::from([(asset, 3u32.into())]),
        window_charges: BTreeMap::from([(window.clone(), Quantity::one())]),
        window_remaining: BTreeMap::from([(window, 3u32.into())]),
        relay_lease_charges: BTreeMap::from([(lease, Quantity::one())]),
        relay_lease_remaining: BTreeMap::from([(lease, Quantity::one())]),
    };
    let first = EntrypointHash::from_untyped_unchecked(Hash::new(b"first"));
    let second = EntrypointHash::from_untyped_unchecked(Hash::new(b"second"));
    let mut store = FeeAdmissionReservationStore::default();
    store.reserve(first, hold.clone()).unwrap();
    assert!(matches!(
        store.reserve(first, hold.clone()),
        Err(Error::IsInQueue)
    ));
    assert!(matches!(
        store.reserve(second, hold.clone()),
        Err(Error::NexusFeeAdmissionRejected {
            code: FeeRejectionCode::RelayCapacityUnavailable,
            ..
        })
    ));
    store.release(&second);
    store.release(&first);
    store.release(&first);
    assert!(store.assets.0.is_empty() && store.windows.0.is_empty() && store.leases.0.is_empty());
    store.reserve(second, hold).unwrap();
}

pub(crate) fn check_private_sponsor_reservation(
    world: &impl WorldReadOnly,
    beneficiary: &AccountId,
    ds: DataSpaceId,
    quote: FeeAdmissionQuote,
) {
    let mut hold = Queue::fee_admission_reservation_from_quote(world, beneficiary, quote).unwrap();
    assert!(matches!(hold.asset_charges.keys().next(),
        Some(FeeReservationAssetSource::SponsorProgram {
            scope: iroha_data_model::asset::AssetBalanceScope::Dataspace(id), ..
        }) if *id == ds));
    assert_eq!(hold.window_charges.len(), 3);
    // Exercise concurrent reservation and exact release at the available limit.
    hold.asset_remaining.clone_from(&hold.asset_charges);
    let first = EntrypointHash::from_untyped_unchecked(Hash::new(b"private hold 1"));
    let second = EntrypointHash::from_untyped_unchecked(Hash::new(b"private hold 2"));
    let mut store = FeeAdmissionReservationStore::default();
    store.reserve(first, hold.clone()).unwrap();
    assert!(
        matches!(store.reserve(second,hold.clone()), Err(Error::NexusFeeAdmissionRejected {
        code: FeeRejectionCode::ProgramTransactionLimitExceeded, reason
    }) if reason == "private sponsor cannot cover this draft")
    );
    store.release(&first);
    hold.asset_remaining
        .values_mut()
        .for_each(|value| *value = 500u32.into());
    hold.window_remaining.clone_from(&hold.window_charges);
    store.reserve(first, hold.clone()).unwrap();
    assert!(
        matches!(store.reserve(second, hold.clone()), Err(Error::NexusFeeAdmissionRejected {
        code: FeeRejectionCode::ProgramTransactionLimitExceeded, reason
    }) if reason == "private sponsor cannot cover this draft")
    );
    store.release(&first);
    store.reserve(second, hold).unwrap();
}

/// A payment admitted for height 2 must keep holding its budget at any later height until it
/// leaves the queue: it settles in the block that includes it, not the one it was quoted for.
pub(crate) fn check_private_sponsor_hold_outlives_its_window(
    world: &impl WorldReadOnly,
    nexus: &Nexus,
    ds: DataSpaceId,
    signed: iroha_data_model::transaction::SignedTransaction,
) {
    let queue = Queue::test(Config::default(), &TimeSource::new_system());
    let payment = AcceptedTransaction::new_unchecked(std::borrow::Cow::Owned(signed));
    let hold_at = |height| {
        queue
            .recheck_external_nexus_fee_admission(
                &payment,
                world,
                nexus,
                &Pipeline::default(),
                &crate::gas::DEFAULT_ZK_GAS,
                height,
                Some(ds),
                None,
                None,
            )
            .unwrap()
            .unwrap()
    };
    let waiting = EntrypointHash::from_untyped_unchecked(Hash::new(b"waiting payment"));
    let next = EntrypointHash::from_untyped_unchecked(Hash::new(b"next payment"));
    let mut store = FeeAdmissionReservationStore::default();
    store.reserve(waiting, hold_at(2)).unwrap();
    // Height 3 is a new block in the same epoch. Height 7 is also in the next epoch.
    for (height, exhausted) in [(3, [true, false, false]), (7, [true; 3])] {
        let quoted = hold_at(height);
        for key in quoted.window_charges.keys() {
            let kind = match key.window {
                FeeSponsorBudgetWindow::Block(_) => 0,
                FeeSponsorBudgetWindow::ProgramEpoch(_) => 1,
                FeeSponsorBudgetWindow::BeneficiaryEpoch(_) => 2,
            };
            if !exhausted[kind] {
                continue;
            }
            // This window can pay for one payment, and one is already waiting.
            let mut tight = quoted.clone();
            tight
                .window_remaining
                .insert(key.clone(), quoted.window_charges[key].clone());
            assert!(
                store.ensure_capacity(&tight).is_err(),
                "height {height} forgot the waiting payment in {:?}",
                key.window
            );
        }
        // Two payments fit when the windows have room for both.
        store.ensure_capacity(&quoted).unwrap();
    }
    store.release(&waiting);
    assert!(store.windows.0.is_empty());
    store.reserve(next, hold_at(7)).unwrap();
}
