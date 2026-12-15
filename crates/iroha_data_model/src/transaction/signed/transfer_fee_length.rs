//! Reuse the exact measured compact frame length of ordinary paid transfers.
//!
//! A fixed tree of compact fields with equal leaf lengths has equal subtree
//! lengths, including every varint prefix. No encoded bytes or identities can
//! be reused from this observation. The caller always measures the witness.

use super::{Executable, FeeChargeKind, FeePaymentIntent, TransactionDomain, TransactionPayload};
use crate::{
    asset::{AssetBalanceScope, instructions::TransferAsset},
    isi::{
        InstructionBox, installed_instruction_registry, instruction_wire_id, transfer::TransferBox,
    },
};
use iroha_primitives::numeric::Quantity;
use std::{cell::Cell, sync::Arc};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Shape {
    wire_id_bytes: usize,
    boxed: bool,
    scoped: bool,
    nonce: bool,
    ttl: bool,
    amount_bytes: u8,
    limit_bytes: u8,
}

thread_local! {
    static LAST: Cell<Option<(Shape, usize)>> = const { Cell::new(None) };
}

// Quantity's compact unsigned-limb encoding has fixed width and scale fields.
// The signed magnitude is empty at zero and needs one extra sign bit otherwise.
fn magnitude_bytes(amount: &Quantity) -> Option<u8> {
    let mantissa = amount.mantissa();
    mantissa.try_to_u64()?;
    u8::try_from(mantissa.twos_byte_len()).ok()
}

fn classify(payload: &TransactionPayload) -> Option<(Shape, &InstructionBox)> {
    // Network hashes, committed account IDs, asset UUIDs, timestamps and the
    // contents of present nonce, lifetime and data space fields are fixed width.
    let TransactionPayload {
        domain: TransactionDomain::Network(_),
        authority: _,
        creation_time_ms: _,
        instructions: Executable::Instructions(instructions),
        time_to_live_ms,
        nonce,
        fee_payment: FeePaymentIntent::Authority(fee),
        metadata,
        attachments: None,
    } = payload
    else {
        return None;
    };
    let [instruction] = instructions.as_ref() else {
        return None;
    };
    let [limit] = fee.charge_limits.as_slice() else {
        return None;
    };
    if fee.gas_limit.is_some() || limit.kind != FeeChargeKind::Nexus || !metadata.is_empty() {
        return None;
    }
    let (transfer, boxed) = match instruction.as_any().downcast_ref::<TransferBox>() {
        Some(TransferBox::Asset(transfer)) => (transfer, true),
        Some(_) => return None,
        None => (instruction.as_any().downcast_ref::<TransferAsset>()?, false),
    };
    let scoped = match transfer.source.scope() {
        AssetBalanceScope::Global => false,
        AssetBalanceScope::Dataspace(_) => true,
    };
    Some((
        Shape {
            wire_id_bytes: instruction_wire_id(instruction)?.len(),
            boxed,
            scoped,
            nonce: nonce.is_some(),
            ttl: time_to_live_ms.is_some(),
            amount_bytes: magnitude_bytes(&transfer.object)?,
            limit_bytes: magnitude_bytes(&limit.max_amount)?,
        },
        instruction,
    ))
}

pub(super) fn measure(payload: &TransactionPayload) -> Result<usize, norito::Error> {
    if !norito::core::unmetered_encode_root()
        || norito::core::default_encode_flags() != norito::core::header_flags::COMPACT_LEN
    {
        return norito::canonical_frame_len(payload);
    }
    let Some((shape, instruction)) = classify(payload) else {
        return norito::canonical_frame_len(payload);
    };
    if let Some((previous, bytes)) = LAST.get()
        && previous == shape
    {
        return Ok(bytes);
    }
    // Never keep a registry lock around the codec. Its own lookup can race
    // an install between classification and measurement, or during either.
    let before = installed_instruction_registry();
    let bytes = norito::canonical_frame_len(payload)?;
    let binding = instruction_wire_id(instruction).map(str::len);
    let unchanged = match (before, installed_instruction_registry()) {
        (Some(a), Some(b)) => Arc::ptr_eq(&a, &b),
        (None, None) => true,
        _ => false,
    };
    if unchanged && binding == Some(shape.wire_id_bytes) {
        LAST.set(Some((shape, bytes)));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        account::AccountId,
        asset::{AssetDefinitionId, AssetId},
        isi::{Instruction, InstructionRegistry, set_instruction_registry, transfer::Transfer},
        transaction::{FeeChargeLimit, TransactionBuilder},
    };
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_model_base::topology::DataSpaceId;
    use std::num::NonZeroU32;

    fn draft(amount: Quantity, max: Quantity, scoped: bool) -> TransactionPayload {
        let key = KeyPair::from_seed(vec![17; 32], Algorithm::Ed25519);
        let payer = AccountId::new(key.public_key().clone());
        let asset: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
        let source = AssetId::with_scope(
            asset.clone(),
            payer.clone(),
            if scoped {
                AssetBalanceScope::Dataspace(DataSpaceId::new(13))
            } else {
                AssetBalanceScope::Global
            },
        );
        let fee = FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(FeeChargeKind::Nexus, asset, max)],
            None,
        );
        let mut tx = TransactionBuilder::new(super::super::test_network_id(47), payer.clone(), fee)
            .with_instructions([Transfer::asset_quantity(source, amount, payer)]);
        tx.set_nonce(NonZeroU32::MIN);
        tx.payload().clone()
    }

    #[test]
    fn compact_transfer_lengths_follow_every_sign_boundary_and_presence_bit() {
        LAST.set(None);
        for n in std::iter::once(0)
            .chain((7..64).step_by(8).flat_map(|bit| {
                let edge = 1_u64 << bit;
                [edge - 1, edge, edge + 1]
            }))
            .chain([u64::MAX])
        {
            for scoped in [true, false] {
                let mut payload = draft(n.into(), (u64::MAX - n).into(), scoped);
                for nonce in [None, NonZeroU32::new(9)] {
                    payload.nonce = nonce;
                    let bytes = norito::encode_canonical(&payload).unwrap();
                    let shape = classify(&payload).unwrap().0;
                    assert_eq!(measure(&payload).unwrap(), bytes.len());
                    assert!(
                        LAST.get()
                            .is_some_and(|(key, len)| key == shape && len == bytes.len())
                    );
                    payload.creation_time_ms = payload.creation_time_ms.wrapping_add(100);
                    assert_eq!(
                        measure(&payload).unwrap(),
                        norito::canonical_frame_len(&payload).unwrap()
                    );
                }
            }
        }
        let wide = Quantity::from(u128::from(u64::MAX) + 1);
        let mut payload = draft(wide, 1_u64.into(), false);
        assert!(classify(&payload).is_none());
        assert_eq!(
            measure(&payload).unwrap(),
            norito::canonical_frame_len(&payload).unwrap()
        );
        payload.instructions = Executable::Instructions(Vec::<InstructionBox>::new().into());
        assert!(classify(&payload).is_none());
    }

    #[test]
    fn compact_transfer_lengths_ignore_only_fixed_width_contents() {
        use iroha_primitives::numeric::Numeric;
        let a = draft(1_u64.into(), 10_u64.into(), false);
        let fractional = Quantity::try_from_numeric(Numeric::new(13_u64, 2)).unwrap();
        let mut b = draft(fractional, 99_u64.into(), false);
        b.domain = TransactionDomain::Network(super::super::test_network_id(98));
        b.creation_time_ms = u64::MAX;
        assert!(classify(&a).unwrap().0 == classify(&b).unwrap().0);
        assert_eq!(
            measure(&a).unwrap(),
            norito::encode_canonical(&b).unwrap().len()
        );
        assert_eq!(
            measure(&b).unwrap(),
            norito::canonical_frame_len(&b).unwrap()
        );
        b.time_to_live_ms = None;
        assert_eq!(
            measure(&b).unwrap(),
            norito::canonical_frame_len(&b).unwrap()
        );
        b.metadata.insert(
            "extra".parse().unwrap(),
            iroha_primitives::json::Json::new(42_u64),
        );
        assert!(classify(&b).is_none());
        assert_eq!(
            measure(&b).unwrap(),
            norito::canonical_frame_len(&b).unwrap()
        );
    }

    #[test]
    fn warmed_measurement_observes_registry_replacement_and_work_refusal() {
        // Keep the test registry confined to a disposable thread.
        std::thread::spawn(|| {
            let tx = draft(1_u64.into(), 10_u64.into(), false);
            let original = measure(&tx).unwrap();
            assert!(LAST.get().is_some());
            let mut refused = false;
            let _ = norito::core::with_bounded_encode_work(
                norito::core::EncodeWorkLimits {
                    max_operations: 0,
                    max_frame_bytes: usize::MAX,
                    max_byte_visits: usize::MAX,
                    max_depth: usize::MAX,
                },
                || {
                    refused = measure(&tx).is_err();
                    Ok(())
                },
            );
            assert!(refused);
            set_instruction_registry(InstructionRegistry::new());
            assert!(measure(&tx).is_err());
            set_instruction_registry(
                InstructionRegistry::new()
                    .register_with_id::<TransferBox>("renamed.transfer.boxed.for.fee.measurement")
                    .register_with_id::<TransferAsset>(
                        "renamed.transfer.asset.for.fee.measurement",
                    ),
            );
            let remapped = norito::canonical_frame_len(&tx).unwrap();
            assert_ne!(original, remapped);
            assert_eq!(measure(&tx).unwrap(), remapped);
            assert_eq!(measure(&tx).unwrap(), remapped);
            // Identical ID widths still require different enum framing.
            let (boxed, instruction) = classify(&tx).unwrap();
            let Some(TransferBox::Asset(transfer)) = instruction.as_any().downcast_ref() else {
                panic!("expected a boxed transfer");
            };
            let mut direct = tx.clone();
            direct.instructions = Executable::Instructions(
                vec![Box::new(transfer.clone()).into_instruction_box()].into(),
            );
            let (plain, _) = classify(&direct).unwrap();
            assert!(
                boxed.boxed
                    && !plain.boxed
                    && plain
                        == Shape {
                            boxed: false,
                            ..boxed
                        }
            );
            let plain_bytes = norito::canonical_frame_len(&direct).unwrap();
            assert_ne!(plain_bytes, remapped);
            assert_eq!(measure(&direct).unwrap(), plain_bytes);
            assert_eq!(measure(&tx).unwrap(), remapped);
        })
        .join()
        .unwrap();
    }
}
