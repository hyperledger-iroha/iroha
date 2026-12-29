//! Match the model's scalar values and logical charges while observing actual heap calls.

use super::*;
use crate::test_allocations::allocations_during;
use iroha_crypto::{Hash, HashOf};
use norito::{DecodeLimits, core::active_decode_limits_remaining, with_decode_limits_scope};

fn checked<T>(source: T, read: fn(&mut Parser<'_>) -> Result<T, json::Error>)
where
    T: JsonSerialize + JsonDeserialize + std::fmt::Debug + Eq,
{
    let raw = json::to_json(&source).unwrap();
    let limits = |bytes| DecodeLimits::new(1024, 1024, 4096, bytes, 64);
    let ordinary = with_decode_limits_scope(limits(4096), || {
        let mut parser = Parser::new(&raw);
        assert_eq!(T::json_deserialize(&mut parser).unwrap(), source);
        parser.finish_document().unwrap();
        active_decode_limits_remaining().unwrap()
    });
    let actual = with_decode_limits_scope(limits(4096), || {
        let mut parser = Parser::new(&raw);
        let count = allocations_during(|| {
            assert_eq!(read(&mut parser).unwrap(), source);
            parser.finish_document().unwrap();
        });
        assert_eq!(
            count, 0,
            "fixed AMX fields must not allocate parser backing"
        );
        active_decode_limits_remaining().unwrap()
    });
    assert_eq!(actual, ordinary);
    let charged = 4096 - ordinary.max_total_allocated_bytes();
    if charged != 0 {
        with_decode_limits_scope(limits(charged - 1), || {
            let error = read(&mut Parser::new(&raw)).unwrap_err();
            assert!(error.is_decode_resource_limit(), "{error}");
        });
        with_decode_limits_scope(limits(charged), || {
            assert_eq!(read(&mut Parser::new(&raw)).unwrap(), source);
            assert_eq!(
                active_decode_limits_remaining()
                    .unwrap()
                    .max_total_allocated_bytes(),
                0
            );
        });
    }
}

#[test]
fn amx_snapshot_inline_fields_keep_model_values_and_logical_costs_without_heap_scratch() {
    for value in [ConsensusMode::Permissioned, ConsensusMode::Npos] {
        checked(value, mode);
    }
    for value in [
        CertifiedResultScope::TairaGlobal,
        CertifiedResultScope::NonGlobal,
    ] {
        checked(value, scope);
    }
    checked(None, decision);
    for outcome in [AmxOutcomeV1::Commit, AmxOutcomeV1::Abort] {
        checked(
            Some(AmxDecidedV1 {
                outcome,
                height: u64::MAX,
                time_ms: 1,
            }),
            decision,
        );
    }

    let network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"AMX fixed destinations",
    )));
    checked(network_id, network);
    for beacon in [
        BeaconEpochBindingV1::Bootstrap,
        BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
            session_id: [7; 32],
            transcript_hash: [8; 32],
        }),
        BeaconEpochBindingV1::PqV1,
    ] {
        for decision in [
            ValidatorEpochDecisionV1::Genesis,
            ValidatorEpochDecisionV1::Activate,
            ValidatorEpochDecisionV1::Retain,
            ValidatorEpochDecisionV1::RetainAndCancel,
        ] {
            // Decoding is independent of the epoch succession proof. State
            // checks the latter only once both complete contexts are available.
            checked(
                ValidatorEpochAuthorizationV1 {
                    version: 1,
                    network_id,
                    epoch: 2,
                    first_height: 5,
                    last_height: 6,
                    authority_generation: 3,
                    authority_id: [1; 32],
                    beacon,
                    previous_authorization_id: [2; 32],
                    transition_id: [255; 32],
                    decision,
                },
                authorization,
            );
        }
    }
}

#[test]
fn amx_snapshot_inline_destinations_reject_malformed_values_before_publication() {
    for count in [0, 31, 33, 512] {
        let raw = json::to_json(&vec![1_u8; count]).unwrap();
        let count = allocations_during(|| assert!(bytes(&mut Parser::new(&raw)).is_err()));
        assert_eq!(count, 0);
    }
    for bad in [
        r#"{"kind":"bootstrap","value":{}}"#,
        r#"{"kind":"installed","value":null}"#,
        r#"{"kind":"installed","value":{"session_id":[1],"transcript_hash":[]}}"#,
        r#"{"kind":"pq_v1","kind":"installed","value":null}"#,
        r#"{"kind":"pq_v1","value":null,"value":null}"#,
        r#"{"kind":"pq_v1","value":null,"unknown":true}"#,
        r#"{"kind":"pq_v1"}"#,
        r#"{"kind":"this_is_too_long_to_be_a_tag","value":null}"#,
    ] {
        assert!(beacon(&mut Parser::new(bad)).is_err(), "{bad}");
    }
    assert_eq!(
        beacon(&mut Parser::new(r#"{"value":null,"kind":"pq_v1"}"#)).unwrap(),
        BeaconEpochBindingV1::PqV1
    );
    assert!(
        decision(&mut Parser::new(
            r#"{"outcome":{"outcome":"Commit","value":null},"height":1,"height":2,"time_ms":1}"#
        ))
        .is_err()
    );
    assert!(network(&mut Parser::new(r#""hash:0000#0000""#)).is_err());
}
