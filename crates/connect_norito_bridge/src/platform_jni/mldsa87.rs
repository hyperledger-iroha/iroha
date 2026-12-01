//! JNI transport for the standalone native FIPS 204 ML-DSA-87 signer.

use iroha_crypto::mldsa87::{self, KeyPair, PublicKey, Signature, VerificationError};
use jni::{
    Env, EnvUnowned,
    objects::{JByteArray, JClass},
    sys::{jboolean, jbyteArray},
};
use zeroize::Zeroizing;

fn with_result<'local, T: Default>(
    env: EnvUnowned<'local>,
    call: impl FnOnce(&mut Env<'local>) -> Result<T, String>,
) -> T {
    super::with_java_env(env, |env| match call(env) {
        Ok(value) => value,
        Err(error) => {
            super::throw_java_illegal_argument(env, error);
            T::default()
        }
    })
}

fn read_bounded(
    env: &mut Env<'_>,
    array: &JByteArray<'_>,
    max: usize,
    name: &str,
) -> Result<Vec<u8>, String> {
    if array.len(env).map_err(|error| error.to_string())? > max {
        return Err(format!("{name} exceeds its {max}-byte limit"));
    }
    env.convert_byte_array(array)
        .map_err(|error| error.to_string())
}

fn key_from_seed(env: &mut Env<'_>, seed: &JByteArray<'_>) -> Result<KeyPair, String> {
    let seed = Zeroizing::new(read_bounded(env, seed, 32, "FIPS seed")?);
    KeyPair::from_fips_seed(
        seed.as_slice()
            .try_into()
            .map_err(|_| "expected a 32-byte FIPS seed")?,
    )
    .map_err(|error| error.to_string())
}

/// Derive a public key from the exact FIPS seed.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_crypto_MlDsa87KeyPair_nativePublicKeyFromFipsSeed(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    seed: JByteArray<'_>,
) -> jbyteArray {
    with_result(env, |env| {
        let key = key_from_seed(env, &seed)?;
        env.byte_array_from_slice(key.public_key().as_bytes())
            .map(|array| array.into_raw())
            .map_err(|error| error.to_string())
    })
}

/// Sign the supplied message with the native implementation and explicit FIPS context.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_crypto_MlDsa87KeyPair_nativeSign(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    seed: JByteArray<'_>,
    context: JByteArray<'_>,
    message: JByteArray<'_>,
) -> jbyteArray {
    with_result(env, |env| {
        let key = key_from_seed(env, &seed)?;
        let context = read_bounded(env, &context, 255, "FIPS context")?;
        let message = env
            .convert_byte_array(&message)
            .map_err(|error| error.to_string())?;
        let signature = key
            .sign(&context, &message)
            .map_err(|error| error.to_string())?;
        env.byte_array_from_slice(signature.as_bytes())
            .map(|array| array.into_raw())
            .map_err(|error| error.to_string())
    })
}

/// Verify a detached native signature using only the raw public key.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_crypto_MlDsa87KeyPair_nativeVerify(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    public_key: JByteArray<'_>,
    context: JByteArray<'_>,
    message: JByteArray<'_>,
    signature: JByteArray<'_>,
) -> jboolean {
    with_result(env, |env| {
        let key = read_bounded(
            env,
            &public_key,
            mldsa87::PUBLIC_KEY_BYTES,
            "FIPS public key",
        )?;
        let key = PublicKey::from_bytes(&key).map_err(|error| error.to_string())?;
        let context = read_bounded(env, &context, 255, "FIPS context")?;
        if signature.len(env).map_err(|error| error.to_string())? != mldsa87::SIGNATURE_BYTES {
            return Ok(false);
        }
        let signature = env
            .convert_byte_array(&signature)
            .map_err(|error| error.to_string())?;
        let message = env
            .convert_byte_array(&message)
            .map_err(|error| error.to_string())?;
        match Signature::from_bytes(&signature)
            .and_then(|signature| key.verify(&context, &message, signature))
        {
            Ok(()) => Ok(true),
            Err(VerificationError::Signature) => Ok(false),
            Err(error) => Err(error.to_string()),
        }
    })
}
