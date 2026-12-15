//! JNI validation of canonical account IDs and admission of controller keys through the Rust model.

use super::{catch_unwind_to_java, read_java_byte_array_bounded, throw_java_illegal_state};
use iroha_data_model::account::{
    address::{AccountAddress, AccountAddressError},
    curve::CurveId,
};
use jni::objects::{JThrowable, JValue};

/// Maximum raw account-address input accepted by the SDK JNI resource boundary.
const MAX_CANONICAL_ADDRESS_BYTES_V1: usize = 64 * 1024 * 1024;

#[derive(Debug)]
enum AddressAdmissionError {
    InputBound,
    NonCanonical,
    /// A JNI curve identifier outside `0..=255`.
    CurveRange,
    Model(AccountAddressError),
}
impl AddressAdmissionError {
    fn code(&self) -> &'static str {
        match self {
            Self::InputBound => "ERR_INVALID_LENGTH",
            Self::CurveRange => "ERR_UNKNOWN_CURVE",
            Self::NonCanonical => "ERR_INVALID_PUBLIC_KEY",
            Self::Model(original) => original.code_str(),
        }
    }
    fn capability(&self) -> Option<iroha_crypto::UnsupportedImplementation> {
        match self {
            Self::Model(AccountAddressError::UnsupportedImplementation(original)) => {
                Some(*original)
            }
            _ => None,
        }
    }
    fn message(&self) -> String {
        match self {
            Self::InputBound => "canonical account address exceeds the JNI input bound".to_owned(),
            Self::NonCanonical => {
                "account address is not its exact canonical representation".to_owned()
            }
            Self::CurveRange => "curve identifier is outside 0..=255".to_owned(),
            Self::Model(original) => original.to_string(),
        }
    }
}

fn validate_canonical_address(bytes: &[u8]) -> Result<(), AddressAdmissionError> {
    if bytes.is_empty() || bytes.len() > MAX_CANONICAL_ADDRESS_BYTES_V1 {
        return Err(AddressAdmissionError::InputBound);
    }
    let address =
        AccountAddress::from_canonical_bytes(bytes).map_err(AddressAdmissionError::Model)?;
    let encoded = address
        .canonical_hex()
        .map_err(AddressAdmissionError::Model)?;
    let expected_len = 2 + bytes.len() * 2;
    let hex = b"0123456789abcdef";
    if encoded.len() != expected_len
        || !encoded.starts_with("0x")
        || !encoded.as_bytes()[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .zip(bytes)
            .all(|(pair, byte)| {
                pair[0] == hex[usize::from(byte >> 4)] && pair[1] == hex[usize::from(byte & 0x0f)]
            })
    {
        return Err(AddressAdmissionError::NonCanonical);
    }
    Ok(())
}

fn throw_address_error(env: &mut jni::Env<'_>, original: AddressAdmissionError) {
    let code = original.code();
    let capability = original.capability();
    let message = original.message();
    let algorithm = capability.map_or("", |cause| cause.algorithm.as_static_str());
    let operation = capability.map_or_else(String::new, |cause| cause.operation.to_string());
    let result = (|| -> jni::errors::Result<()> {
        let code = env.new_string(code)?;
        let message = env.new_string(message)?;
        let algorithm = env.new_string(algorithm)?;
        let operation = env.new_string(operation)?;
        let throwable = env.new_object(
            jni::jni_str!("org/hyperledger/iroha/sdk/address/AccountAddressNativeException"),
            jni::jni_sig!(
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"
            ),
            &[
                JValue::Object(code.as_ref()),
                JValue::Object(message.as_ref()),
                JValue::Object(algorithm.as_ref()),
                JValue::Object(operation.as_ref()),
            ],
        )?;
        let throwable = JThrowable::cast_local(env, throwable)?;
        env.throw(throwable)
    })();
    if result.is_err() {
        // JNI allocation/class loading can already have raised its original exception.
        // Never erase that pending cause with an address-invalid replacement.
        if !env.exception_check() {
            throw_java_illegal_state(
                env,
                "structured address exception could not be constructed".to_owned(),
            );
        }
    }
}

/// Validate the fixed-size account ID and return its exact bytes. Key admission is separate.
///
/// # Safety
/// The JVM must provide the native environment and a valid byte-array handle for this call.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeValidateAccountAddressCanonical(
    env: jni::EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    input: jni::objects::JByteArray<'_>,
) -> jni::sys::jbyteArray {
    crate::platform_jni::with_java_env(env, |env| {
        let Some(bytes) = read_java_byte_array_bounded(
            env,
            &input,
            "canonicalAccountAddress",
            MAX_CANONICAL_ADDRESS_BYTES_V1,
        ) else {
            return std::ptr::null_mut();
        };
        let Some(result) = catch_unwind_to_java(env, "canonical account validation", || {
            validate_canonical_address(&bytes)
        }) else {
            return std::ptr::null_mut();
        };
        if let Err(original) = result {
            throw_address_error(env, original);
            return std::ptr::null_mut();
        }
        match env.byte_array_from_slice(&bytes) {
            Ok(value) => value.into_raw(),
            Err(error) => {
                super::throw_java_illegal_state(
                    env,
                    format!("canonical account output allocation failed: {error}"),
                );
                std::ptr::null_mut()
            }
        }
    })
}

/// Largest canonical public key the SDK JNI key-admission boundary reads.
const MAX_PUBLIC_KEY_BYTES_V1: usize = iroha_crypto::MAX_PUBLIC_KEY_PAYLOAD_BYTES;

fn admit_public_key(curve_id: jni::sys::jint, key: &[u8]) -> Result<(), AddressAdmissionError> {
    let curve_id = u8::try_from(curve_id).map_err(|_| AddressAdmissionError::CurveRange)?;
    CurveId::try_from(curve_id)
        .map_err(AccountAddressError::from)
        .and_then(|curve| curve.admit_public_key(key))
        .map(|_| ())
        .map_err(AddressAdmissionError::Model)
}

/// Admit one account controller key and return its exact bytes, without building an account.
///
/// # Safety
/// The JVM must provide the native environment and a valid byte-array handle for this call.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeAdmitAccountPublicKey(
    env: jni::EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    curve_id: jni::sys::jint,
    key: jni::objects::JByteArray<'_>,
) -> jni::sys::jbyteArray {
    crate::platform_jni::with_java_env(env, |env| {
        let Some(bytes) =
            read_java_byte_array_bounded(env, &key, "publicKey", MAX_PUBLIC_KEY_BYTES_V1)
        else {
            return std::ptr::null_mut();
        };
        let Some(result) = catch_unwind_to_java(env, "account public key admission", || {
            admit_public_key(curve_id, &bytes)
        }) else {
            return std::ptr::null_mut();
        };
        if let Err(original) = result {
            throw_address_error(env, original);
            return std::ptr::null_mut();
        }
        match env.byte_array_from_slice(&bytes) {
            Ok(value) => value.into_raw(),
            Err(error) => {
                super::throw_java_illegal_state(
                    env,
                    format!("account public key output allocation failed: {error}"),
                );
                std::ptr::null_mut()
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_admission_jni_classifies_curve_range_unknown_curve_and_bad_material() {
        let pair =
            iroha_crypto::KeyPair::try_from_seed(vec![0x42; 32], iroha_crypto::Algorithm::Ed25519)
                .expect("Ed25519 seed");
        let (_, key) = pair.public_key().to_bytes();
        admit_public_key(1, key).unwrap();
        assert_eq!(
            admit_public_key(256, key).unwrap_err().code(),
            "ERR_UNKNOWN_CURVE"
        );
        assert_eq!(
            admit_public_key(-1, key).unwrap_err().code(),
            "ERR_UNKNOWN_CURVE"
        );
        assert_eq!(
            admit_public_key(255, key).unwrap_err().code(),
            "ERR_UNKNOWN_CURVE"
        );
        assert_eq!(
            admit_public_key(1, &[0; 32]).unwrap_err().code(),
            "ERR_INVALID_PUBLIC_KEY"
        );
        assert!(admit_public_key(1, &key[..31]).is_err());
    }

    #[test]
    fn address_jni_separates_commitment_parsing_from_key_admission() {
        // The digest is opaque and an unassigned nonzero curve is valid in an ID.
        let mut id = [0; iroha_data_model::account::commitment::ACCOUNT_ID_LEN];
        id[0] = 0x04;
        assert_eq!(
            validate_canonical_address(&id).unwrap_err().code(),
            "ERR_INVALID_CURVE_BYTE"
        );
        id[1] = 255;
        validate_canonical_address(&id).unwrap();
        assert_eq!(
            validate_canonical_address(&[2, 0, 255, 1, 1])
                .unwrap_err()
                .code(),
            "ERR_INVALID_NORM_VERSION"
        );
        let unknown = admit_public_key(255, &[1]).unwrap_err();
        assert_eq!(unknown.code(), "ERR_UNKNOWN_CURVE");
        assert!(unknown.capability().is_none());
        let error = admit_public_key(1, &[0; 32]).unwrap_err();
        assert_eq!(error.code(), "ERR_INVALID_PUBLIC_KEY");
        assert!(error.capability().is_none());
        assert_eq!(
            validate_canonical_address(&[]).unwrap_err().code(),
            "ERR_INVALID_LENGTH"
        );
    }

    #[test]
    fn multisig_id_fixture_is_accepted_without_byte_normalization() {
        let fixture: norito::json::Value = norito::json::from_str(include_str!(
            "../../../../fixtures/account/multisig_wire_v1.json"
        ))
        .unwrap();
        let cases = fixture.get("positive").unwrap().as_array().unwrap();
        assert_eq!(cases.len(), 16);
        for case in cases {
            let encoded = case.get("canonical_address_hex").unwrap().as_str().unwrap();
            let bytes = hex::decode(encoded.strip_prefix("0x").unwrap_or(encoded)).unwrap();
            validate_canonical_address(&bytes).unwrap();
            let mut trailing = bytes.clone();
            trailing.push(0);
            assert!(validate_canonical_address(&trailing).is_err());
        }
    }

    #[test]
    fn malformed_points_are_rejected_for_every_controller_algorithm() {
        let mut vectors = vec![
            (1, [vec![1], vec![0; 31]].concat()),
            (1, vec![0xff; 32]),
            (4, [vec![2], vec![0xff; 32]].concat()),
            (3, vec![0xff; 48]),
            (5, vec![0xff; 96]),
            (2, vec![0; 1952]),
            (15, [vec![0, 0, 4], vec![0xff; 64]].concat()),
        ];
        for curve in [10, 11, 12, 13, 14] {
            vectors.push((curve, vec![0xff; if curve < 13 { 64 } else { 128 }]));
        }
        assert_eq!(vectors.len(), 12);
        vectors.extend([
            (16, vec![0; iroha_crypto::ML_DSA_87_PUBLIC_KEY_BYTES]),
            (17, vec![0; iroha_crypto::AIGIS_SIG2_PUBLIC_KEY_BYTES]),
        ]);
        for &algorithm in iroha_crypto::Algorithm::ALL {
            let curve = CurveId::from_algorithm(algorithm).as_u8();
            assert!(vectors.iter().any(|(id, _)| *id == curve), "{algorithm}");
        }
        for (curve, key) in vectors {
            let algorithm = CurveId::try_from(curve).unwrap().try_algorithm().unwrap();
            let error = admit_public_key(i32::from(curve), &key).unwrap_err();
            if let Err(expected) =
                algorithm.require_implementation(iroha_crypto::CryptoOperation::ParsePublicKey)
            {
                assert_eq!(error.code(), "ERR_UNSUPPORTED_IMPLEMENTATION");
                assert_eq!(error.capability(), Some(expected));
            } else {
                assert_eq!(error.code(), "ERR_INVALID_PUBLIC_KEY", "curve {curve}");
                assert!(error.capability().is_none());
            }
            // Retired embedded-key addresses fail at the header even for a known curve.
            let mut encoded = vec![2, if key.len() <= 255 { 0 } else { 2 }, curve];
            if key.len() <= 255 {
                encoded.push(u8::try_from(key.len()).unwrap());
            } else {
                encoded.extend_from_slice(&u16::try_from(key.len()).unwrap().to_be_bytes());
            }
            encoded.extend_from_slice(&key);
            assert_eq!(
                validate_canonical_address(&encoded).unwrap_err().code(),
                "ERR_INVALID_NORM_VERSION",
                "curve {curve}"
            );
        }
        assert!(validate_canonical_address(&[]).is_err());
        assert!(validate_canonical_address(&vec![0; MAX_CANONICAL_ADDRESS_BYTES_V1 + 1]).is_err());
    }
}
