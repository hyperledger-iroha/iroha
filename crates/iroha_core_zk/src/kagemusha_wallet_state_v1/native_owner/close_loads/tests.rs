//! Durable closure publication with explicit mock relation authority and real control signatures.
use super::*;
use crate::kagemusha_wallet_state_v1::tests::{
    MemoryArchive, TestCustody, TestProofs, bootstrap, field, frozen, signer, wallet,
};
use p256::ecdsa::{Signature, signature::Signer as _};
type Wallet = Coordinator<TestCustody, MemoryArchive, TestProofs>;
// The explicit mock relation leaves all original/map commitments unchanged. Retain the
// same authenticated descriptor before committing; never weaken the production lookup.
fn commit_preserving_source(wallet: &mut Wallet, next: FrozenTransition) {
    let (_, manifest) = wallet.manifest().unwrap();
    let previous = wallet
        .indexed_step(&manifest, manifest.indexed.unwrap())
        .unwrap();
    let source = wallet.source_custody(&manifest, &previous).unwrap();
    source
        .require(&mut wallet.archive, &next.capsule.body().successor_state)
        .unwrap();
    wallet
        .retain_source_custody(next.capsule.custody_digest(), &source)
        .unwrap();
    wallet.commit(next).unwrap();
}
fn retiring() -> Wallet {
    let mut w = wallet();
    let boot = bootstrap();
    w.commit(boot.clone()).unwrap();
    w.scheduler().set_activity(true, false);
    w.fold_once().unwrap();
    w.fold_once().unwrap();
    retire_folded(w, boot)
}
fn retire_folded(mut w: Wallet, previous: FrozenTransition) -> Wallet {
    let step = w.released_steps().unwrap().pop().unwrap();
    let fold = w.read_fold(&step).unwrap().unwrap();
    let mut next = frozen(Some(&previous), KagemushaWalletEffectV1::Retiring);
    let mut c = next.capsule.body().clone();
    c.predecessor_lineage = KagemushaWalletLineageSlotV1::Present {
        lineage: fold.record.lineage.clone(),
    };
    c.statement.lineage_burned_total = fold.record.lineage.public.burned_total;
    c.statement.lineage_pending_outgoing_root = fold.record.lineage.public.pending_outgoing_root;
    c.successor_state.core.burned_total = c.statement.lineage_burned_total;
    c.statement.successor = c.successor_state.commitment().unwrap();
    c.operation_id = c.statement.operation_id(&c.wallet_id).unwrap();
    c.output = KagemushaWalletOutputDescriptorV1::for_transition(
        &c.statement,
        &c.proof_digest().unwrap(),
        &c.payment_digest,
    )
    .unwrap();
    next.capsule = c
        .freeze()
        .expect("valid synthetic body")
        .seal([0; 32])
        .expect("synthetic opening");
    next.validate().unwrap();
    commit_preserving_source(&mut w, next);
    w
}
fn output(plan: &Plan) -> Vec<u8> {
    let body = plan.body().unwrap();
    let raw: Signature = signer(&plan.credential).sign(&body.signing_message());
    let control = KagemushaWalletLedgerControlV1::sign(
        body,
        &plan.credential.body.payment_key,
        KagemushaWalletSignerOutputV1::Raw(raw.to_bytes().into()),
    )
    .unwrap();
    KagemushaWalletCloseLoadsV1 {
        version: 1,
        control,
        credential: plan.credential,
        package: plan.package.clone(),
        certificates: plan.certificates.clone(),
    }
    .to_canonical_bytes()
    .unwrap()
}
#[test]
fn closure_uses_released_retiring_source_and_rejects_active_or_rebound_originals() {
    let mut active = wallet();
    active.commit(bootstrap()).unwrap();
    assert!(active.close_loads_plan([1; 32]).is_err());
    let (_, manifest) = active.manifest().unwrap();
    assert!(
        manifest
            .close_loads
            .get(&mut active.archive, &[1; 32])
            .unwrap()
            .is_none()
    );
    let mut w = retiring();
    let plan = w.close_loads_plan([1; 32]).unwrap();
    w.custody.refuse_payment_export = true;
    plan.require_publication(&mut w.custody).unwrap();
    w.custody.refuse_payment_export = false;
    let (_, manifest) = w.manifest().unwrap();
    assert_eq!(plan.capsule, manifest.capsule);
    assert_eq!(plan.package.statement.sequence, manifest.indexed.unwrap());
    let body = plan.body().unwrap();
    assert!(matches!(
        body.action,
        KagemushaWalletLedgerControlActionV1::CloseLoads { next_load: 0, .. }
    ));
    let bytes = output(&plan);
    plan.output(&bytes).unwrap();
    let mut altered = plan.clone();
    altered.nonce = [6; 32];
    assert!(altered.output(&bytes).is_err());
    altered = plan.clone();
    altered.capsule = field(7);
    assert!(
        altered
            .require_source(
                &w.step_entry(&manifest, plan.package.statement.sequence)
                    .unwrap()
            )
            .is_err()
    );
    assert!(w.finish_close_loads(&altered, &bytes).is_err());
    altered = plan.clone();
    altered.capsule_commitment[0] ^= 1;
    assert!(altered.require(&w.scheme_id, &w.wallet_id).is_err());
    altered = plan.clone();
    altered.package.statement.next_load += 1;
    assert!(altered.output(&bytes).is_err());
    assert!(plan.require(&field(4), &w.wallet_id).is_err());
    let mut trailing = bytes;
    trailing.push(0);
    assert!(w.finish_close_loads(&plan, &trailing).is_err());
}
#[test]
fn closure_uncertainty_restart_and_later_head_preserve_exact_selected_output() {
    for after in [false, true] {
        let mut w = retiring();
        let plan = w.close_loads_plan([1; 32]).unwrap();
        let bytes = output(&plan);
        w.custody.fail_publication = Some(after);
        assert!(w.finish_close_loads(&plan, &bytes).is_err());
        let mut w =
            Coordinator::new(w.custody, w.archive, w.proofs, w.scheme_id, w.wallet_id).unwrap();
        let selected = w.close_loads_plan([1; 32]).unwrap();
        assert_eq!(selected.nonce, plan.nonce);
        if !after {
            w.finish_close_loads(&selected, &bytes).unwrap();
        }
        let selected = w.close_loads_plan([1; 32]).unwrap();
        assert_eq!(
            w.retained_close_loads(&selected).unwrap(),
            Some(bytes.clone())
        );
        // Explicit mock relation permits a later test step; production lifecycle restrictions
        // remain in native preparation. The journal must never replace this older exact output.
        let (_, manifest) = w.manifest().unwrap();
        let pred = w.indexed_step(&manifest, 1).unwrap();
        w.commit(frozen(
            Some(&pred.ordinary_parts().0),
            KagemushaWalletEffectV1::Load {
                load_ordinal: 0,
                receipt_digest: field(31),
                amount: 1,
                online_charge: 0,
            },
        ))
        .unwrap();
        let later = w.close_loads_plan([1; 32]).unwrap();
        assert_eq!(later.capsule, plan.capsule);
        assert_eq!(later.nonce, plan.nonce);
        assert_eq!(w.retained_close_loads(&later).unwrap(), Some(bytes));
        assert!(w.finish_close_loads(&plan, &output(&plan)).is_err());
        w.archive
            .remove(ArchiveKey::Object(later.output.unwrap()))
            .unwrap();
        assert!(matches!(
            w.retained_close_loads(&later),
            Err(Error::WitnessLost(_))
        ));
    }
}

fn rebind(value: &mut FrozenTransition, mut c: KagemushaWalletRecoveryBodyV1) {
    c.statement.successor = c.successor_state.commitment().unwrap();
    c.operation_id = c.statement.operation_id(&c.wallet_id).unwrap();
    c.output = KagemushaWalletOutputDescriptorV1::for_transition(
        &c.statement,
        &c.proof_digest().unwrap(),
        &c.payment_digest,
    )
    .unwrap();
    value.capsule = c
        .freeze()
        .expect("valid synthetic body")
        .seal([0; 32])
        .expect("synthetic opening");
    value.validate().unwrap();
}
#[test]
fn preissued_load_then_complete_consumer_can_select_new_closure_and_replay_both_attempts() {
    let mut w = retiring();
    let first = w.close_loads_plan([1; 32]).unwrap();
    let first_bytes = output(&first);
    w.finish_close_loads(&first, &first_bytes).unwrap();
    // The first next_load=0 cannot close a ledger that has already issued ordinal0.
    assert!(matches!(
        first.body().unwrap().action,
        KagemushaWalletLedgerControlActionV1::CloseLoads { next_load: 0, .. }
    ));
    let (_, manifest) = w.manifest().unwrap();
    let previous = w.indexed_step(&manifest, 1).unwrap();
    let mut load = frozen(
        Some(&previous.ordinary_parts().0),
        KagemushaWalletEffectV1::Load {
            load_ordinal: 0,
            receipt_digest: field(31),
            amount: 1,
            online_charge: 0,
        },
    );
    let mut body = load.capsule.body().clone();
    body.statement.lifecycle = KagemushaWalletLifecycleV1::Retiring;
    body.successor_state.core.lifecycle = KagemushaWalletLifecycleV1::Retiring;
    rebind(&mut load, body);
    commit_preserving_source(&mut w, load.clone());
    assert!(
        w.close_loads_plan([2; 32]).is_err(),
        "Load alone is not a complete lineage consumer"
    );
    while !matches!(w.fold_once().unwrap(), FoldStatus::CaughtUp) {}
    let (_, manifest) = w.manifest().unwrap();
    let loaded = w.indexed_step(&manifest, 2).unwrap();
    let fold = w.read_fold(&loaded).unwrap().unwrap();
    let mut unload = frozen(
        Some(&load),
        KagemushaWalletEffectV1::Unload {
            nullifier: kagemusha_wallet_unload_nullifier_v1(&w.scheme_id, &w.wallet_id, 0),
            redeem_ordinal: 0,
            amount: 1,
            online_charge: 0,
            charge_quote: [0; 32],
        },
    );
    let mut c = unload.capsule.body().clone();
    c.predecessor_lineage = KagemushaWalletLineageSlotV1::Present {
        lineage: fold.record.lineage.clone(),
    };
    c.statement.lifecycle = KagemushaWalletLifecycleV1::Retiring;
    c.successor_state.core.lifecycle = KagemushaWalletLifecycleV1::Retiring;
    c.statement.lineage_burned_total = fold.record.lineage.public.burned_total;
    c.statement.lineage_pending_outgoing_root = fold.record.lineage.public.pending_outgoing_root;
    c.successor_state.core.burned_total = c.statement.lineage_burned_total;
    rebind(&mut unload, c);
    commit_preserving_source(&mut w, unload);
    let second = w.close_loads_plan([2; 32]).unwrap();
    assert!(matches!(
        second.body().unwrap().action,
        KagemushaWalletLedgerControlActionV1::CloseLoads { next_load: 1, .. }
    ));
    assert_ne!(second.capsule, first.capsule);
    let second_bytes = output(&second);
    w.finish_close_loads(&second, &second_bytes).unwrap();
    let mut w = Coordinator::new(w.custody, w.archive, w.proofs, w.scheme_id, w.wallet_id).unwrap();
    let first = w.close_loads_plan([1; 32]).unwrap();
    let second = w.close_loads_plan([2; 32]).unwrap();
    assert_eq!(w.retained_close_loads(&first).unwrap(), Some(first_bytes));
    assert_eq!(w.retained_close_loads(&second).unwrap(), Some(second_bytes));
}

#[test]
fn close_loads_read_refusal_preserves_nonce_and_exact_publication_retry() {
    let mut w = retiring();
    let plan = w.close_loads_plan([1; 32]).unwrap();
    let exact = output(&plan);
    let root = w.manifest().unwrap().0;
    let signatures = w.custody.signatures;
    for limits in [
        norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, 64),
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
    ] {
        let direct = norito::with_decode_limits_scope(limits, || plan.output(&exact));
        assert!(matches!(direct, Err(Error::DecodeResource(ref cause))
            if cause.kind() == norito::core::DecodeLocalRefusalKind::EnclosingLimit));
        let public =
            norito::with_decode_limits_scope(limits, || w.finish_close_loads(&plan, &exact));
        assert!(matches!(public, Err(Error::DecodeResource(ref cause))
            if cause.kind() == norito::core::DecodeLocalRefusalKind::EnclosingLimit));
        assert_eq!(w.manifest().unwrap().0, root);
        assert_eq!(
            archive::encode(&w.close_loads_plan([1; 32]).unwrap()).unwrap(),
            archive::encode(&plan).unwrap()
        );
        assert_eq!(w.custody.signatures, signatures);
    }
    w.finish_close_loads(&plan, &exact).unwrap();
    let selected = w.close_loads_plan([1; 32]).unwrap();
    assert_eq!(selected.nonce, plan.nonce);
    assert_eq!(w.retained_close_loads(&selected).unwrap(), Some(exact));
    assert_eq!(w.custody.signatures, signatures);
}

fn retiring_send() -> (Wallet, FrozenTransition) {
    let (w, policy) = crate::kagemusha_wallet_state_v1::tests::folded_send_policy();
    let mut w = retire_folded(w, policy);
    while !matches!(w.fold_once().unwrap(), FoldStatus::CaughtUp) {}
    let (_, manifest) = w.manifest().unwrap();
    let prior = w
        .indexed_step(&manifest, manifest.indexed.unwrap())
        .unwrap();
    let fold = w.read_fold(&prior).unwrap().unwrap();
    let payment: KagemushaWalletPaymentV1 =
        crate::kagemusha_wallet_state_v1::tests::fixture("KagemushaWalletPaymentV1");
    let mut send = frozen(
        Some(&prior.ordinary_parts().0),
        payment.send.statement.effect,
    );
    let mut body = send.capsule.body().clone();
    body.predecessor_lineage = KagemushaWalletLineageSlotV1::Present {
        lineage: fold.record.lineage.clone(),
    };
    body.statement.lifecycle = KagemushaWalletLifecycleV1::Retiring;
    body.successor_state.core.lifecycle = KagemushaWalletLifecycleV1::Retiring;
    body.statement.lineage_burned_total = fold.record.lineage.public.burned_total;
    body.statement.lineage_pending_outgoing_root = fold.record.lineage.public.pending_outgoing_root;
    body.successor_state.core.burned_total = body.statement.lineage_burned_total;
    rebind(&mut send, body);
    (w, send)
}

#[test]
fn pending_closure_replays_only_signed_non_send_original_and_preserves_selection() {
    let (mut w, send) = retiring_send();
    let plan = w.close_loads_plan([1; 32]).unwrap();
    let bytes = output(&plan);
    w.finish_close_loads(&plan, &bytes).unwrap();
    let held = w.close_loads_plan([1; 32]).unwrap().output.unwrap();
    let older = w.custody.checkpoint.clone();
    w.close_loads_plan([2; 32]).unwrap();
    assert!(matches!(
        w.replay_pending_close_loads([1; 32], |_, _| unreachable!()),
        Err(Error::OperationConflict)
    ));
    w.custody.pause = true;
    commit_preserving_source(&mut w, send);
    w.custody.refuse_payment_export = true;
    let mut w = Coordinator::new(w.custody, w.archive, w.proofs, w.scheme_id, w.wallet_id).unwrap();
    let status = w.status().unwrap();
    assert!(matches!(status, SlotStatus::Pending(_)));
    let root = w.manifest().unwrap().0;
    let archive = w.archive.records.lock().unwrap().clone();
    let publications = w.custody.publication_calls;
    let signatures = w.custody.signatures;
    for _ in 0..2 {
        assert_eq!(
            w.replay_pending_close_loads([1; 32], |_, selected| {
                assert_eq!(selected.nonce, plan.nonce);
                assert_eq!(selected.request_id, plan.request_id);
                Ok(())
            })
            .unwrap(),
            bytes
        );
    }
    for id in [[2; 32], [3; 32]] {
        assert!(matches!(
            w.replay_pending_close_loads(id, |_, _| unreachable!()),
            Err(Error::Pending)
        ));
    }
    assert!(matches!(
        w.replay_pending_close_loads([1; 32], |_, _| Err(Error::Proof("test"))),
        Err(Error::Proof("test"))
    ));
    w.custody
        .replace_second_payout_checkpoint(older.clone().unwrap());
    assert!(matches!(
        w.replay_pending_close_loads([1; 32], |_, _| Err(Error::Pending)),
        Err(Error::Pending)
    ));
    w.custody
        .replace_second_payout_checkpoint(older.clone().unwrap());
    assert!(matches!(
        w.replay_pending_close_loads([1; 32], |_, _| Err(Error::Proof("test"))),
        Err(Error::WitnessLost("CloseLoads pending source changed"))
    ));
    // An older valid checkpoint containing the same signed bytes is still the wrong source.
    let current = std::mem::replace(&mut w.custody.checkpoint, older);
    assert!(matches!(
        w.replay_pending_close_loads([1; 32], |_, _| unreachable!()),
        Err(Error::WitnessLost("CloseLoads pending checkpoint"))
    ));
    w.custody.checkpoint = current;
    assert_eq!(*w.archive.records.lock().unwrap(), archive);
    w.archive.remove(ArchiveKey::Object(held)).unwrap();
    assert!(matches!(
        w.replay_pending_close_loads([1; 32], |_, _| unreachable!()),
        Err(Error::WitnessLost(_))
    ));
    assert_eq!(w.status().unwrap(), status);
    assert_eq!(w.manifest().unwrap().0, root);
    assert_eq!(w.custody.publication_calls, publications);
    assert_eq!(w.custody.signatures, signatures);
}

#[test]
fn pending_closure_refuses_a_rebound_predecessor_even_at_the_same_checkpoint() {
    let (mut w, send) = retiring_send();
    let plan = w.close_loads_plan([1; 32]).unwrap();
    w.finish_close_loads(&plan, &output(&plan)).unwrap();
    let mut changed = send.capsule.head_marker_state();
    let KagemushaWalletMarkerStateV1::Head {
        predecessor_capsule_digest,
        ..
    } = &mut changed
    else {
        panic!("pending head")
    };
    predecessor_capsule_digest[0] ^= 1;
    w.custody.select_pending_payout_head(changed, false);
    let root = w.custody.checkpoint.clone();
    let publications = w.custody.publication_calls;
    let signatures = w.custody.signatures;
    assert!(matches!(
        w.replay_pending_close_loads(plan.request_id, |_, _| Ok(())),
        Err(Error::WitnessLost("CloseLoads pending checkpoint"))
    ));
    assert_eq!(w.custody.checkpoint, root);
    assert_eq!(w.custody.publication_calls, publications);
    assert_eq!(w.custody.signatures, signatures);
}

#[test]
fn closure_refusal_preserves_request_identity_and_prior_send_plan() {
    let (mut w, send) = retiring_send();
    commit_preserving_source(&mut w, send);

    // A closure selected before the authority loss must remain intact but private.
    let selected = w.close_loads_plan([1; 32]).unwrap();
    let bytes = output(&selected);
    w.finish_close_loads(&selected, &bytes).unwrap();
    let (root, manifest) = w.manifest().unwrap();
    let publications = w.custody.publication_calls;
    w.custody.refuse_payment_export = true;
    for id in [[2; 32], [1; 32]] {
        assert!(matches!(
            w.close_loads_plan(id),
            Err(Error::Provider(ProviderError::Invalid {
                field: "offline Payment requires irreversible custody"
            }))
        ));
        assert_eq!(w.manifest().unwrap().0, root);
        assert_eq!(w.custody.publication_calls, publications);
    }
    assert!(
        manifest
            .close_loads
            .get(&mut w.archive, &[2; 32])
            .unwrap()
            .is_none()
    );
    w.custody.refuse_payment_export = false;
    let held = w.close_loads_plan([1; 32]).unwrap();
    assert_eq!(held.nonce, selected.nonce);
    assert_eq!(w.retained_close_loads(&held).unwrap(), Some(bytes));
}
