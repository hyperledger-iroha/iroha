//! Ordinary wallet recovery at the ledger transaction boundary. Held originals
//! are DATA. Only a verified payout can discharge a funded credit. The package
//! verifier double exercises orchestration after a real unavailable-pack refusal.

use super::*;
use crate::{
    kagemusha_wallet_v1::redemption as index,
    runtime::{obligations, release_catalog, resolve_executing},
    smartcontracts::isi::kagemusha_wallet::execute_with_verifier,
};
use iroha_core_zk::kagemusha_wallet_state_v1::RetainedFeeClaim;
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    isi::kagemusha_wallet::{KagemushaWalletLedgerActionV1 as Action, KagemushaWalletLedgerV1},
    runtime::definition::{RestrictionEntryV1, RestrictionV1},
};

fn recovered_claim(scheme: &Digest) -> KagemushaWalletFeeClaimV1 {
    let expected: KagemushaWalletFeeClaimV1 = fixture("KagemushaWalletFeeClaimV1");
    let capsule: KagemushaWalletRecoveryCapsuleV1 = fixture("KagemushaWalletRecoveryCapsuleV1");
    let original = |role| {
        capsule
            .body()
            .retained_inputs
            .iter()
            .find(|i| i.role == role)
            .unwrap()
            .bytes
            .clone()
    };
    let held = RetainedFeeClaim {
        payment: original(KagemushaWalletRetainedInputRoleV1::Payment),
        request: original(KagemushaWalletRetainedInputRoleV1::Request),
    };
    let bytes = held.to_canonical_bytes(scheme).unwrap();
    drop(held);
    let reopened = RetainedFeeClaim::decode_canonical(&bytes, scheme).unwrap();
    let beneficiary = norito::encode_canonical(&expected.beneficiary).unwrap();
    let claim = reopened.ledger_claim_bytes(scheme, &beneficiary).unwrap();
    assert_eq!(claim, expected.to_canonical_bytes().unwrap());
    KagemushaWalletFeeClaimV1::decode_canonical(&claim, scheme).unwrap()
}

#[test]
fn held_fee_survives_charged_unload_rollback_and_lost_reply() {
    let mut memory = Memory::new();
    memory.history = true;
    let mut command = memory.active();
    let scheme = command.scheme;
    let claim = recovered_claim(&scheme);
    let history = memory.fee_inputs(&claim).unwrap();
    let fee = claim
        .verify(
            &memory.registration.scheme,
            &history.request,
            &history.payer,
            &history.certificates,
        )
        .unwrap();
    let unload: KagemushaWalletUnloadClaimV1 = fixture("KagemushaWalletUnloadClaimV1");
    let principal = unload.verify(&memory.registration.scheme).unwrap();
    let KagemushaWalletUnloadChargeV1::Quoted { quote, beneficiary } = &unload.charge else {
        panic!("charged Unload fixture")
    };
    assert_eq!(&claim.beneficiary, beneficiary);
    assert_eq!(unload.account, memory.authority);
    let charge = quote.body.online_charge;
    assert!(charge > 0 && charge < principal.amount && fee.fee > 0);
    command.amount = principal.amount.checked_add(fee.fee).unwrap();
    memory.balances.insert(beneficiary.clone(), 0);
    let mut state = world_state(&memory, true);
    let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world).unwrap();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        crate::sumeragi::lanes::routing::test_support::metadata(SumeragiRootScope::Global),
        state.world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    parameters.commit();
    register(&mut state, &memory, 1).unwrap();
    let selected = redemption::successor(&state);
    let reserve = &memory.registration.reserve;
    let initial = balance(&state, &memory, reserve);
    let payer = balance(&state, &memory, &memory.authority);
    let amount = |n| {
        Quantity::from_canonical_numeric(Numeric::new(n, memory.registration.asset.scale)).unwrap()
    };
    let mut completing = selected.clone();
    let binding = selected
        .bindings
        .iter()
        .find(|b| b.wire_id == KagemushaWalletLedgerV1::WIRE_ID)
        .unwrap();
    completing.restrictions = vec![RestrictionEntryV1 {
        definition: binding.interface,
        restriction: RestrictionV1::CompletionOnly(3),
    }];
    let mut disabled = completing.clone();
    disabled.restrictions[0].restriction = RestrictionV1::Disabled(3);
    let catalog = release_catalog().unwrap();
    completing.check_closure(&catalog.definitions).unwrap();
    disabled.check_closure(&catalog.definitions).unwrap();
    transact(&mut state, 2, |tx| {
        activate(
            &mut wsv::WsvLedger::new(tx, &memory.authority)?,
            &Verifier::new(true),
            &fixture("KagemushaWalletActivationV1"),
        )?;
        redemption::funded(tx, &memory, selected.clone(), &command)?;
        let mut ledger = wsv::WsvLedger::new(tx, &memory.authority)?;
        ledger.retain_credential(&CredentialRecord {
            credential: history.payer,
            certificates: history.certificates,
        })?;
        ledger.retain_request(history.request)
    })
    .unwrap();

    let fee_action = KagemushaWalletLedgerV1::new(
        scheme,
        Action::ClaimFee(claim.to_canonical_bytes().unwrap()),
    );
    let unload_action =
        KagemushaWalletLedgerV1::new(scheme, Action::Unload(unload.to_canonical_bytes().unwrap()));
    let verifier = Verifier::new(true);
    let apply = |tx: &mut StateTransaction<'_, '_>, action: &KagemushaWalletLedgerV1| {
        assert_eq!(
            resolve_executing(tx, &action.clone().into())?,
            Some(binding.implementation)
        );
        execute_with_verifier(action.clone(), &memory.authority, tx, &verifier)
    };
    transact(&mut state, 3, |tx| {
        index::check_transition(&tx.world, &completing, 3)?;
        spartan_registry::select_published(tx, completing.clone());
        apply(tx, &unload_action)
    })
    .unwrap();
    let fee_key = KagemushaWalletPayoutKeyV1::Fee(fee.credit_id).ledger_key(scheme);
    let unload_key = KagemushaWalletPayoutKeyV1::Unload(principal.nullifier).ledger_key(scheme);
    let check_open = |state: &State| {
        redemption::check(state, &command, fee.fee);
        assert_eq!(
            balance(state, &memory, reserve),
            initial.checked_add(&amount(fee.fee)).unwrap()
        );
        assert_eq!(balance(state, &memory, beneficiary), amount(charge));
        assert_eq!(
            balance(state, &memory, &memory.authority),
            payer.checked_sub(&amount(charge + fee.fee)).unwrap()
        );
        let view = state.view();
        let rows = view.world.kagemusha_wallet_ledger();
        assert!(rows.get(&unload_key).is_some() && rows.get(&fee_key).is_none());
    };
    check_open(&state);
    // The production handler must still request its installed verifier. No
    // conversion of held bytes or prior successful Unload grants that authority.
    let refused: Result<()> = transact(&mut state, 4, |tx| {
        let live = obligations::LiveObligations::of(&tx.world).with_registered(&tx.world, 4_000);
        assert!(
            obligations::stranded(&completing, &disabled, &catalog.definitions, &live).is_some()
        );
        let boxed: iroha_data_model::isi::InstructionBox = fee_action.clone().into();
        assert!(boxed.execute(&memory.authority, tx).is_err());
        assert_eq!(
            tx.borrow_execution_deferral().unwrap().reason(),
            ivm::error::ExecutionDeferral::VerifierArtifactsUnavailable
        );
        Err(Error::ArtifactsUnavailable)
    });
    assert!(matches!(refused, Err(Error::ArtifactsUnavailable)));
    check_open(&state);
    // Drop the entire speculative transaction after the fee transfer and replay
    // rows have been staged. The identical retry must still win the credit.
    let dropped: Result<()> = transact(&mut state, 4, |tx| {
        apply(tx, &fee_action)?;
        assert!(!index::live(&tx.world));
        assert!(tx.world.kagemusha_wallet_ledger.get(&fee_key).is_some());
        Err(Error::Unavailable)
    });
    assert!(matches!(dropped, Err(Error::Unavailable)));
    check_open(&state);
    transact(&mut state, 4, |tx| apply(tx, &fee_action)).unwrap();
    assert!(matches!(
        index::validate_generation(&state.world.block_and_revert()),
        Err(Error::ArtifactsUnavailable)
    ));

    let drained = |state: &State| {
        redemption::check(state, &command, 0);
        assert_eq!(balance(state, &memory, reserve), initial);
        assert_eq!(
            balance(state, &memory, beneficiary),
            amount(charge + fee.fee)
        );
        assert_eq!(
            balance(state, &memory, &memory.authority),
            payer.checked_sub(&amount(charge + fee.fee)).unwrap()
        );
        let view = state.view();
        index::validate_generation(view.world()).unwrap();
        let rows = view.world.kagemusha_wallet_ledger();
        assert!(rows.get(&fee_key).is_some() && rows.get(&unload_key).is_some());
        rows.iter()
            .map(|(k, v)| (*k, v.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    let original = drained(&state);
    // Neither reply survives. Both retries use fresh transaction identities.
    transact(&mut state, 5, |tx| apply(tx, &fee_action)).unwrap();
    assert_eq!(drained(&state), original);
    index::validate_generation(&state.world.block_and_revert()).unwrap();
    transact(&mut state, 6, |tx| apply(tx, &unload_action)).unwrap();
    assert_eq!(drained(&state), original);
    assert_eq!(verifier.calls.get(), 5);
}
