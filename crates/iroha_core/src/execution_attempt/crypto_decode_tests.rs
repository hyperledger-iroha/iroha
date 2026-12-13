//! Exact unavailable-parser deferral without relabeling malformed or resource errors.

use super::*;
use iroha_crypto::{Algorithm, CryptoOperation};

#[test]
fn only_an_actually_unavailable_canonical_parser_is_deferred() {
    for &algorithm in Algorithm::ALL {
        let error = norito::Error::UnsupportedFeature(algorithm.as_static_str());
        let actual = crypto_public_key_decode_deferred(&error);
        match algorithm.require_implementation(CryptoOperation::ParsePublicKey) {
            Ok(()) => assert!(actual.is_none()),
            Err(original) => assert_eq!(
                actual.unwrap().reason(),
                ExecutionDeferral::CryptoImplementationUnavailable(original)
            ),
        }
    }
    for error in [
        norito::Error::UnsupportedFeature("unknown-cryptographic-algorithm"),
        norito::Error::UnsupportedFeature("Ed25519"),
        norito::Error::LengthMismatch,
        norito::Error::AllocationFailed { bytes: 17 },
    ] {
        assert!(crypto_public_key_decode_deferred(&error).is_none());
    }
}

#[test]
fn actual_gost_key_decoder_preserves_actual_parser_outcome() {
    use iroha_crypto::PublicKey;
    let algorithm = Algorithm::Gost3410_2012_256ParamSetA;
    let key =
        hex::decode(include_str!("../../../../fixtures/account/gost256a_public_key.hex").trim())
            .unwrap();
    let decoded = PublicKey::from_bytes_for_decode(algorithm, &key);
    match algorithm.require_implementation(CryptoOperation::ParsePublicKey) {
        Ok(()) => {
            let decoded =
                decoded.expect("available GOST parser accepts the original valid fixture");
            assert_eq!(decoded.try_to_bytes().unwrap(), (algorithm, key.as_slice()));
            eprintln!("actual GOST parser: available; exact original fixture decoded");
        }
        Err(original) => {
            let error = decoded.unwrap_err();
            assert!(matches!(&error, norito::Error::UnsupportedFeature(name)
                if *name == algorithm.as_static_str()));
            let deferred = crypto_public_key_decode_deferred(&error).unwrap();
            assert_eq!(
                deferred.reason(),
                ExecutionDeferral::CryptoImplementationUnavailable(original)
            );
            assert!(deferred.decode_refusal().is_none());
            assert!(deferred.allocation_refusal().is_none());
            eprintln!("actual GOST parser: absent; original backend identity deferred");
        }
    }
}

#[test]
fn proposal_pins_and_json_operators_need_the_original_key_parser() {
    use iroha_data_model::{
        block::PreparedSignatureBlockError, da::pin_intent::DaPinIntentCustodyError,
    };
    let missing = iroha_crypto::UnsupportedImplementation {
        algorithm: Algorithm::Gost3410_2012_256ParamSetA,
        operation: CryptoOperation::ParsePublicKey,
    };
    let name = missing.algorithm.as_static_str();
    let reason = ExecutionDeferral::CryptoImplementationUnavailable(missing);
    // The production build has all parsers. Substitute only the capability
    // lookup and require the unmodified error to reach it in either format.
    let unavailable = |error: &norito::Error| {
        assert!(matches!(error, norito::Error::UnsupportedFeature(found) if *found == name));
        Some(ExecutionDeferred::from(reason))
    };
    let canonical = |name| {
        norito::core::classify_decode_attempt(|| {
            Err::<(), _>(norito::Error::UnsupportedFeature(name))
        })
        .unwrap_err()
    };
    let original = canonical(name);
    assert_eq!(
        original.kind(),
        norito::core::DecodeAttemptErrorKind::Invalid
    );
    let local = classify_canonical_decode_deferral(&original, unavailable).unwrap();
    assert_eq!(local.reason(), reason);
    assert!(local.decode_refusal().is_none());
    let json = classify_json_decode_attempt_error::<()>(
        norito::json::Error::UnsupportedFeature(name),
        |_| panic!("the operator is undecided"),
        unavailable,
    );
    assert!(matches!(json, ExecutionAttemptError::Deferred(local) if local.reason() == reason));

    // Follow the prepared payload and ordinary JSON callers with the real
    // capability owner. An unknown layout remains malformed in every build.
    for feature in [name, "layout flag"] {
        let pin = PreparedSignatureBlockError::PinIntents(DaPinIntentCustodyError::Decode(
            canonical(feature),
        ));
        let payload = prepared_signature_block_attempt_error(pin, |_| ());
        let operator = json_decode_attempt_error(
            norito::json::Error::UnsupportedFeature(feature),
            std::convert::identity,
        );
        match (payload, operator) {
            (ExecutionAttemptError::Deferred(pin), ExecutionAttemptError::Deferred(json)) => {
                assert_eq!(feature, name);
                assert_eq!(pin.reason(), reason);
                assert_eq!(json.reason(), reason);
                assert!(
                    missing
                        .algorithm
                        .require_implementation(missing.operation)
                        .is_err()
                );
            }
            (
                ExecutionAttemptError::Rejected(()),
                ExecutionAttemptError::Rejected(norito::json::Error::UnsupportedFeature(original)),
            ) => {
                assert_eq!(feature, original);
                assert!(
                    feature != name
                        || missing
                            .algorithm
                            .require_implementation(missing.operation)
                            .is_ok()
                );
            }
            other => panic!("inconsistent parser outcomes: {other:?}"),
        }
    }
}

#[test]
fn canonical_accounts_and_routing_patterns_do_not_treat_a_missing_parser_as_absence() {
    use iroha_data_model::account::address::AccountAddressError;
    let missing = iroha_crypto::UnsupportedImplementation {
        algorithm: Algorithm::Gost3410_2012_256ParamSetA,
        operation: CryptoOperation::ParsePublicKey,
    };
    let cause = || AccountAddressError::UnsupportedImplementation(missing);
    let expected = ExecutionDeferral::CryptoImplementationUnavailable(missing);
    assert!(matches!(crate::block::account_literal_refusal(cause()),
        Err(crate::sns::SnsError::Deferred(original)) if original.reason() == expected));
    assert!(matches!(crate::queue::account_pattern_refusal(cause()),
        Err(original) if original.reason() == expected));
    assert!(
        crate::block::account_literal_refusal(AccountAddressError::UnsupportedAddressFormat)
            .is_ok()
    );
    assert!(
        !crate::queue::account_pattern_refusal(AccountAddressError::UnsupportedAddressFormat)
            .unwrap()
    );
}
