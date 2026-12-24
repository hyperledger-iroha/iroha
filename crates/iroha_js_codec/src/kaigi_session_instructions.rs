//! Strict native JSON projections for the instructions of typed Kaigi calls.
//!
//! The model owns every hash, quantity, key and signature. Times and serials are full `u64`
//! values and stay raw JSON integer tokens, as in the staking family.

use iroha_data_model::isi::{
    InstructionBox,
    kaigi_session::{
        ClaimKaigiUsageV1, FundKaigiUsageV1, PruneKaigiV1, RefundKaigiUsageV1, SetKaigiMediaKeyV1,
        SetKaigiTariffV1,
    },
};
use norito::json::{self, Value};

use crate::CodecResult;

macro_rules! kaigi_session_codec {
    ($($ty:ident),+ $(,)?) => {
        pub fn from_json(value: &Value) -> Option<CodecResult<InstructionBox>> {
            let Value::Object(fields) = value else { return None; };
            $(if let Some(payload) = fields.get(stringify!($ty)) {
                return Some((|| {
                    crate::exact_json_object_fields(value, &[stringify!($ty)], "Kaigi session instruction envelope")?;
                    let instruction: $ty = crate::strict_typed_instruction(payload, stringify!($ty))?;
                    Ok(instruction.into())
                })());
            })+
            None
        }
        pub fn to_json(instruction: &InstructionBox) -> Option<CodecResult<Value>> {
            $(if let Some(typed) = instruction.as_any().downcast_ref::<$ty>() {
                return Some(
                    json::to_value(typed)
                        .map(|payload| crate::instruction_envelope(stringify!($ty), payload))
                        .map_err(crate::codec_error),
                );
            })+
            None
        }
    };
}
kaigi_session_codec!(
    SetKaigiMediaKeyV1,
    SetKaigiTariffV1,
    FundKaigiUsageV1,
    ClaimKaigiUsageV1,
    RefundKaigiUsageV1,
    PruneKaigiV1,
);

#[cfg(test)]
mod tests {
    use core::num::NonZeroU64;

    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId,
        account::AccountId,
        asset::AssetDefinitionId,
        kaigi::{
            KaigiId,
            session::{KaigiTariffV1, KaigiUsageVoucherBodyV1},
        },
    };
    use iroha_model_base::domain::DomainId;
    use iroha_primitives::numeric::Quantity;
    use norito::json;

    use super::*;

    fn instructions() -> Vec<(&'static str, InstructionBox)> {
        let key = KeyPair::try_from_seed(vec![0x31; 32], Algorithm::Ed25519).unwrap();
        let payer = AccountId::new(key.public_key().clone());
        let domain = DomainId::try_new("kaigi", "universal").unwrap();
        let call_id = KaigiId::new(domain.clone(), "typed-room".parse().unwrap());
        let instance = Hash::new(b"codec-kaigi-instance");
        let tariff = KaigiTariffV1 {
            asset: AssetDefinitionId::derive_from_components(domain, "credit".parse().unwrap()),
            price_per_minute: Quantity::one(),
            claim_window_ms: 600_000,
        };
        let voucher = KaigiUsageVoucherBodyV1 {
            network: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
                b"codec-kaigi-network",
            ))),
            instance,
            payer: payer.clone(),
            serial: u64::MAX,
            cumulative_ms: NonZeroU64::MAX,
        }
        .sign(key.private_key())
        .unwrap();
        vec![
            (
                "SetKaigiMediaKeyV1",
                SetKaigiMediaKeyV1::install(call_id.clone(), key.public_key()).into(),
            ),
            (
                "SetKaigiMediaKeyV1",
                SetKaigiMediaKeyV1::withdraw(call_id.clone()).into(),
            ),
            (
                "SetKaigiTariffV1",
                SetKaigiTariffV1 {
                    call_id: call_id.clone(),
                    tariff: tariff.clone(),
                }
                .into(),
            ),
            (
                "FundKaigiUsageV1",
                FundKaigiUsageV1 {
                    call_id: call_id.clone(),
                    instance,
                    tariff,
                    voucher_key: [5; 32],
                    amount: Quantity::one(),
                }
                .into(),
            ),
            (
                "ClaimKaigiUsageV1",
                ClaimKaigiUsageV1 {
                    call_id: call_id.clone(),
                    voucher,
                }
                .into(),
            ),
            (
                "RefundKaigiUsageV1",
                RefundKaigiUsageV1 {
                    call_id: call_id.clone(),
                    payer,
                }
                .into(),
            ),
            ("PruneKaigiV1", PruneKaigiV1 { call_id }.into()),
        ]
    }

    fn payload(name: &str, index: usize) -> (Value, json::Map) {
        let (found, instruction) = instructions().swap_remove(index);
        assert_eq!(found, name);
        let value = crate::instruction_to_json_value(&instruction).unwrap();
        let payload = value[name].as_object().unwrap().clone();
        (value, payload)
    }

    fn admitted(name: &str, payload: json::Map) -> bool {
        crate::value_to_instruction(crate::instruction_envelope(name, Value::Object(payload)))
            .is_ok()
    }

    #[test]
    fn every_session_instruction_roundtrips_through_its_named_json() {
        for (name, original) in instructions() {
            let value = crate::instruction_to_json_value(&original).unwrap();
            let Value::Object(fields) = &value else {
                panic!("{name}: envelope must be an object");
            };
            assert_eq!(
                fields.keys().map(String::as_str).collect::<Vec<_>>(),
                [name]
            );
            let frame = norito::encode_canonical(&original).unwrap();
            let restored = crate::value_to_instruction(value.clone()).unwrap();
            assert_eq!(norito::encode_canonical(&restored).unwrap(), frame);
            let text = json::to_json(&value).unwrap();
            assert_eq!(crate::encode_instruction_frame(&text, 753).unwrap(), frame);
            let decoded = crate::decode_instruction_frame(&frame, 753).unwrap();
            assert_eq!(json::from_str::<Value>(&decoded).unwrap(), value);
        }
    }

    #[test]
    fn unknown_missing_and_mistyped_fields_are_refused() {
        for (index, (name, _)) in instructions().into_iter().enumerate() {
            let (value, original) = payload(name, index);
            assert!(admitted(name, original.clone()));

            let mut unknown = original.clone();
            unknown.insert("unexpected".to_owned(), Value::Bool(true));
            assert!(!admitted(name, unknown), "{name}: unknown field");

            for field in original.keys() {
                let mut missing = original.clone();
                missing.remove(field);
                assert!(!admitted(name, missing), "{name}: missing {field}");
                let mut mistyped = original.clone();
                mistyped.insert(field.clone(), Value::Bool(true));
                assert!(!admitted(name, mistyped), "{name}: mistyped {field}");
            }

            let Value::Object(mut mixed) = value else {
                panic!("{name}: envelope must be an object");
            };
            mixed.insert("PruneKaigi".to_owned(), Value::Null);
            assert!(crate::value_to_instruction(Value::Object(mixed)).is_err());
            assert!(
                crate::value_to_instruction(crate::instruction_envelope(name, Value::Null))
                    .is_err()
            );
        }
    }

    #[test]
    fn nested_values_keep_one_exact_spelling() {
        let (_, tariff) = payload("SetKaigiTariffV1", 2);
        let (_, claim) = payload("ClaimKaigiUsageV1", 4);
        let (_, fund) = payload("FundKaigiUsageV1", 3);
        let nested = |payload: &json::Map, path: &[&str], replacement: Value| {
            let mut value = Value::Object(payload.clone());
            let (last, parents) = path.split_last().unwrap();
            let mut target = &mut value;
            for key in parents {
                target = target.as_object_mut().unwrap().get_mut(*key).unwrap();
            }
            target
                .as_object_mut()
                .unwrap()
                .insert((*last).to_owned(), replacement);
            value.as_object().unwrap().clone()
        };
        for (path, replacement) in [
            (&["tariff", "claim_window_ms"][..], json!("600000")),
            (&["tariff", "claim_window_ms"], json!(-1)),
            (&["tariff", "price_per_minute"], json!("1.0")),
            (&["tariff", "unexpected"], json!(1)),
        ] {
            assert!(!admitted(
                "SetKaigiTariffV1",
                nested(&tariff, path, replacement)
            ));
        }
        for (path, replacement) in [
            (&["voucher", "body", "cumulative_ms"][..], json!(0)),
            (&["voucher", "body", "serial"], json!("1")),
            (&["voucher", "signature"], json!("00")),
            (&["voucher", "body", "unexpected"], json!(1)),
        ] {
            assert!(!admitted(
                "ClaimKaigiUsageV1",
                nested(&claim, path, replacement)
            ));
        }
        for key in ["00".to_owned(), "AB".repeat(32), "05".repeat(33)] {
            let altered = nested(&fund, &["voucher_key"], json!(key));
            assert!(!admitted("FundKaigiUsageV1", altered));
        }
    }
}
