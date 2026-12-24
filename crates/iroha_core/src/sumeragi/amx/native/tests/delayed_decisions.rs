//! Withheld native decisions across authenticated Global handoffs and private State replay.

use super::*;
use crate::query::native_receipts::{amx_relays_to, decision_amx_relay};

fn relay_boundary(global: &CertifiedTestChain, bank: &mut CertifiedTestChain, height: u64) {
    let instruction = {
        let view = global.state().view();
        let mut reader = amx_relays_to(&view, height, bank.network_id()).unwrap();
        let intent = reader.complete_next().unwrap().unwrap();
        assert!(reader.complete_next().unwrap().is_none());
        let descriptor = intent.descriptor();
        assert_eq!(
            descriptor.source_carrier(),
            global.committed(height).block().hash()
        );
        assert_eq!(descriptor.target_network(), bank.network_id());
        assert_eq!(descriptor.target_instance(), bank.instance().0);
        intent.into_parts().1
    };
    assert!(instruction.amx_proof_admitted_to(&global.state().ivm_execution_budget()));
    let creation = bank
        .committed(bank.height())
        .block_time_ms()
        .max(global.committed(global.height()).block_time_ms())
        + 1;
    let signed = bank.sign(&payer(), [instruction], creation);
    assert_eq!(bank.commit(vec![signed]), [true]);
    assert_eq!(native(bank).participant.global_height, height);
}

fn assert_principal(bank: &CertifiedTestChain, expected: [u32; 3]) {
    let actual = [
        account(&payer()),
        native(bank).custody,
        account(&receiver()),
    ]
    .map(|owner| balance(bank, FIRST, principal(), owner));
    let total = actual[0]
        .checked_add(&actual[1])
        .unwrap()
        .checked_add(&actual[2])
        .unwrap();
    assert_eq!(total, Quantity::from(1_000_u32));
    assert_eq!(actual, expected.map(Quantity::from));
}

#[test]
fn native_amx_delayed_decisions_close_once_after_three_handoffs_and_certified_replay() {
    for outcome in [AmxOutcomeV1::Commit, AmxOutcomeV1::Abort] {
        // The fixture seeds a proved DKG before H9. The retained committees sign
        // actual epoch transitions. The network test exercises changing seats.
        let mut roots = Roots::new_with_start(|config| match config.root_scope {
            SumeragiRootScope::Global => CertifiedTestChain::npos_amx_boundary_fixture(),
            SumeragiRootScope::Dataspace { .. } => CertifiedTestChain::start(config).unwrap(),
        });
        // Both immutable registrations entered at H11. A new participant must
        // still recover H10 from its own G1/H2 anchor and the current registry.
        assert_eq!(roots.global.height(), 11);
        for bank in &mut roots.participants {
            relay_boundary(&roots.global, bank, 10);
        }
        let mut transaction = roots.transaction(100, 0xD3);
        transaction.deadline = 17;
        if outcome == AmxOutcomeV1::Abort {
            let mut leg: AmxTransferLegV1 =
                norito::decode_canonical(&transaction.legs[1].payload).unwrap();
            leg.amount = 2_000_u32.into();
            transaction.legs[1].payload = norito::encode_canonical(&leg).unwrap();
        }
        let tx = transaction.id().unwrap();
        let begin = roots.begin(&transaction);
        let begun_at = roots.global.height();
        let first = roots.prepare(0, &transaction, &begin);
        let second = roots.prepare(1, &transaction, &begin);
        let decision = roots.decide([first, second], tx);
        let decided_at = roots.global.height();
        let created = roots.global.committed(decided_at).block_time_ms();
        assert!(created < transaction.expires_at_ms);
        assert!(matches!(&decision.canonical().record,
            AmxRecordV1::Decision(record) if record.tx == tx && record.outcome == outcome));
        let budget = roots.global.state().ivm_execution_budget();
        let peer = decision
            .try_copy(&budget)
            .unwrap()
            .into_settle(SECOND)
            .complete(&budget)
            .unwrap();
        let signed = roots.participants[1].sign(&payer(), [peer], created);
        assert_eq!(roots.participants[1].commit(vec![signed]), [true]);

        let bank = &mut roots.participants[0];
        let before = native(bank);
        let original = decision.into_settle(FIRST).complete(&budget).unwrap();
        let original_wire = norito::encode_canonical(&original).unwrap();
        let signed = bank.sign(&payer(), [original], created);
        let signed_wire = norito::encode_canonical(&signed).unwrap();
        assert_principal(bank, [900, 100, 0]);
        for height in [20, 30, 40] {
            // Only advance the epoch fixture after Global has certified its decision.
            roots.global.advance_to_npos_pre_boundary_fixture();
            let work = roots
                .global
                .tick(roots.global.committed(height - 1).block_time_ms());
            assert_eq!(roots.global.commit(vec![work]), [true]);
            relay_boundary(&roots.global, bank, height);
            assert_eq!(native(bank).escrows, before.escrows);
            assert_principal(bank, [900, 100, 0]);
        }
        assert!(
            roots
                .global
                .state()
                .view()
                .world()
                .sumeragi_amx()
                .transaction(&tx)
                .is_none()
        );
        let frozen = native(bank);
        assert!(frozen.participant.global_height > transaction.deadline);
        assert_eq!(frozen.escrows.len(), 1);
        assert_eq!(frozen.escrows[0].tx, tx);
        assert_eq!(frozen.escrows[0].settled, None);
        assert_eq!(
            frozen.participant.decision_contexts,
            [before.participant.global.current]
        );
        let mut restored = CertifiedTestChain::start(private_config(&roots.global, FIRST)).unwrap();
        restored.replay_from(bank).unwrap();
        assert_eq!(native(&restored), frozen);
        let fee_before = balance(bank, FIRST, fee_asset(), account(&payer()));
        assert_eq!(
            balance(&restored, FIRST, fee_asset(), account(&payer())),
            fee_before
        );
        assert_principal(&restored, [900, 100, 0]);

        let recovered = decision_amx_relay(
            &roots.global.state().view(),
            begun_at,
            decided_at,
            tx,
            FIRST,
        )
        .unwrap()
        .complete()
        .unwrap()
        .into_parts()
        .1;
        assert!(recovered.amx_proof_admitted_to(&budget));
        assert_eq!(norito::encode_canonical(&recovered).unwrap(), original_wire);
        assert_eq!(restored.commit(vec![signed]), [true]);
        let published = restored.committed(restored.height());
        assert_eq!(published.block().network_entrypoints().len(), 1);
        // Entrypoint identity excludes the authorization proof. Compare the full carrier.
        let submitted = published
            .block()
            .external_signed_transaction_ref_at(0)
            .unwrap();
        assert!(norito::encode_canonical(submitted).unwrap() == signed_wire);
        assert!(balance(&restored, FIRST, fee_asset(), account(&payer())) < fee_before);
        let closed = native(&restored);
        // The authenticated height already passed the deadline. The exact
        // signed payment above remains in the certified block. This transition
        // retires both resident records without moving that height backwards.
        assert_eq!(
            closed.participant.global_height,
            frozen.participant.global_height
        );
        assert!(closed.participant.entry(&tx).is_none());
        assert!(closed.escrows.is_empty());
        assert!(closed.participant.decision_contexts.is_empty());
        let expected = match outcome {
            AmxOutcomeV1::Commit => [900, 0, 100],
            AmxOutcomeV1::Abort => [1_000, 0, 0],
        };
        assert_principal(&restored, expected);
        let replay = restored.sign(&payer(), [recovered], 6_099);
        assert_eq!(restored.commit(vec![replay]), [false]);
        assert_eq!(native(&restored), closed);
        assert_principal(&restored, expected);
        // Replay only the newly certified suffix into the original bank.
        bank.replay_from(&restored).unwrap();
        assert_eq!(native(bank), closed);
        assert_eq!(
            balance(bank, FIRST, fee_asset(), account(&payer())),
            balance(&restored, FIRST, fee_asset(), account(&payer()))
        );
        assert_principal(bank, expected);
    }
}
