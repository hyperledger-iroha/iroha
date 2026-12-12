//! JSON and Norito round-trip tests for the `Mintable` enum and helpers.
use iroha_data_model::{
    asset::definition::{MintabilityTokens, Mintable},
    isi::error::MintabilityError,
};
use norito::{
    codec::{Decode, Encode},
    json::{self, Value},
};
fn limited_tokens(count: u32) -> MintabilityTokens {
    MintabilityTokens::try_new(count).expect("non-zero tokens")
}
#[test]
fn mintable_basic_variants_serialize_as_strings() {
    let variants = [
        (Mintable::Infinitely, "Infinitely"),
        (Mintable::Once, "Once"),
        (Mintable::Not, "Not"),
    ];
    for (variant, expected) in variants {
        let json_value = json::to_value(&variant).expect("serialize");
        assert_eq!(
            json_value,
            Value::String(expected.to_owned()),
            "unexpected JSON for {expected}"
        );
        let decoded: Mintable = json::from_value(json_value).expect("deserialize");
        assert_eq!(decoded, variant);
    }
}
#[test]
fn mintable_limited_serialize_as_string_label() {
    let mintable = Mintable::limited(limited_tokens(7));
    let json_value = json::to_value(&mintable).expect("serialize");
    assert_eq!(
        json_value,
        Value::String("Limited(7)".to_owned()),
        "limited variant should encode as string label"
    );
    let decoded: Mintable = json::from_value(json_value).expect("deserialize");
    assert!(matches!(decoded, Mintable::Limited(tokens) if tokens.value() == 7));
}
#[test]
fn mintable_rejects_noncanonical_object_representations() {
    for object in [
        norito::json!({"kind": "Limited", "tokens": 5}),
        norito::json!({"kind": "Limited", "value": "3"}),
        norito::json!({"kind": "Infinitely"}),
    ] {
        json::from_value::<Mintable>(object)
            .expect_err("mintability must use the canonical string representation");
    }
}
#[test]
fn mintability_tokens_constructor_handles_zero() {
    assert!(MintabilityTokens::new(1).is_some());
    assert!(MintabilityTokens::new(0).is_none());
    let err = MintabilityTokens::try_new(0).expect_err("zero value rejected");
    assert!(matches!(err, MintabilityError::InvalidMintabilityTokens(0)));
}
#[test]
fn mintable_consume_sequence_for_once_and_limited() {
    let mut once = Mintable::Once;
    let consumed = once.consume_one().expect("first mint ok");
    assert!(consumed, "Once should report consumption");
    assert!(matches!(once, Mintable::Not));
    let err = once.consume_one().expect_err("second mint forbidden");
    assert!(matches!(err, MintabilityError::MintUnmintable));
    let mut limited = Mintable::limited(limited_tokens(2));
    assert_eq!(limited.remaining_tokens().map(Into::into), Some(2));
    let consumed = limited.consume_one().expect("first limited mint ok");
    assert!(!consumed, "budget should remain after first mint");
    assert_eq!(limited.remaining_tokens().map(Into::into), Some(1));
    let consumed = limited.consume_one().expect("second limited mint ok");
    assert!(consumed, "budget exhausted after final mint");
    assert!(matches!(limited, Mintable::Not));
    let err = limited.consume_one().expect_err("limited exhausted");
    assert!(matches!(err, MintabilityError::MintUnmintable));
}
#[test]
fn mintable_rejects_zero_limited_budget() {
    let err = Mintable::limited_from_u32(0).expect_err("zero budget");
    assert!(matches!(err, MintabilityError::InvalidMintabilityTokens(0)));
}
#[test]
fn mintable_limited_roundtrip_via_norito() {
    let original = Mintable::limited(limited_tokens(7));
    let encoded = Mintable::encode(&original);
    let mut cursor = &encoded[..];
    let decoded = Mintable::decode(&mut cursor).expect("decode Norito payload");
    assert_eq!(decoded, original);
    assert!(
        cursor.is_empty(),
        "decoder should consume entire payload (remaining {cursor:?})"
    );
}

#[test]
fn zero_budget_is_rejected_before_issuance() {
    assert!(json::from_json::<MintabilityTokens>(r#"{"value":0}"#).is_err());
    assert!(json::from_json::<Mintable>(r#""Limited(0)""#).is_err());

    let mut bare = limited_tokens(1).encode();
    let end = bare.len();
    assert_eq!(&bare[end - 4..], &1u32.to_le_bytes());
    bare[end - 4..].fill(0);
    assert!(MintabilityTokens::decode(&mut bare.as_slice()).is_err());

    let mut variant = Mintable::limited(limited_tokens(1)).encode();
    let end = variant.len();
    assert_eq!(&variant[end - 4..], &1u32.to_le_bytes());
    variant[end - 4..].fill(0);
    assert!(Mintable::decode(&mut variant.as_slice()).is_err());
}

#[test]
fn positive_budgets_round_trip_and_consume_one_operation() {
    for count in [1, 2, u32::MAX] {
        let tokens = limited_tokens(count);
        let json = json::to_json(&tokens).expect("token JSON");
        assert_eq!(json::from_json::<MintabilityTokens>(&json).unwrap(), tokens);
        let encoded = Mintable::limited(tokens).encode();
        let mut input = encoded.as_slice();
        let mut decoded = Mintable::decode(&mut input).expect("positive mint budget");
        assert!(input.is_empty());
        assert_eq!(decoded, Mintable::limited(tokens));
        assert_eq!(decoded.consume_one().unwrap(), count == 1);
        assert_eq!(
            decoded.remaining_tokens(),
            MintabilityTokens::new(count - 1)
        );
        if count == 1 {
            assert_eq!(decoded, Mintable::Not);
        }
    }
}
