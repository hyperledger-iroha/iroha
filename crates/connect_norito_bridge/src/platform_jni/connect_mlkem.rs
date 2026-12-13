//! Kotlin Connect ML-KEM-768 uses the same key admission and session KDF as the C bridge.
//! The JVM allocates exact-size outputs and clears temporary secrets in a finally block.

use iroha_torii_shared::{
    connect::{AppPublicKey, WalletCiphertext},
    connect_sdk,
};
use jni::{
    Env, EnvUnowned,
    objects::{JByteArray, JClass},
    sys::jboolean,
};
use zeroize::Zeroizing;

use super::with_java_env;

const PRIVATE_KEY_BYTES: usize = 2400;
const SESSION_ID_BYTES: usize = 32;

fn read_exact(
    env: &mut Env<'_>,
    input: &JByteArray<'_>,
    width: usize,
) -> Option<Zeroizing<Vec<u8>>> {
    if input.is_null() || input.len(env).ok()? != width {
        return None;
    }
    env.convert_byte_array(input).ok().map(Zeroizing::new)
}

fn read_session_id(env: &mut Env<'_>, input: &JByteArray<'_>) -> Option<[u8; SESSION_ID_BYTES]> {
    read_exact(env, input, SESSION_ID_BYTES)?
        .as_slice()
        .try_into()
        .ok()
}

fn write_exact(env: &Env<'_>, output: &JByteArray<'_>, bytes: &[u8]) -> bool {
    if output.is_null() || output.len(env).ok() != Some(bytes.len()) {
        return false;
    }
    // JNI represents the exact octets as signed Java bytes. Clear this copy on every exit.
    let signed = Zeroizing::new(
        bytes
            .iter()
            .copied()
            .map(u8::cast_signed)
            .collect::<Vec<_>>(),
    );
    output.set_region(env, 0, &signed).is_ok()
}

/// Generate an ephemeral application key pair with the native OS entropy source.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeConnectMlKemKeyPair(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    public_key: JByteArray<'_>,
    private_key: JByteArray<'_>,
) -> jboolean {
    with_java_env(env, |env| {
        let Ok(pair) = connect_sdk::mlkem_keypair() else {
            return false;
        };
        write_exact(env, &public_key, pair.public_key())
            && write_exact(env, &private_key, pair.secret_key())
    })
}

/// Admit the application key before deriving a session ID or accepting an Open or approval.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeValidateConnectAppPublicKey(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    public_key: JByteArray<'_>,
) -> jboolean {
    with_java_env(env, |env| {
        read_exact(env, &public_key, size_of::<AppPublicKey>())
            .is_some_and(|pk| connect_sdk::validate_app_public_key(&pk).is_ok())
    })
}

/// Encapsulate as the wallet and return only the ciphertext and session-bound direction keys.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeConnectMlKemEncapsulate(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    public_key: JByteArray<'_>,
    session_id: JByteArray<'_>,
    ciphertext: JByteArray<'_>,
    app_to_wallet: JByteArray<'_>,
    wallet_to_app: JByteArray<'_>,
) -> jboolean {
    with_java_env(env, |env| {
        let Some(pk) = read_exact(env, &public_key, size_of::<AppPublicKey>()) else {
            return false;
        };
        let Some(sid) = read_session_id(env, &session_id) else {
            return false;
        };
        let Ok(result) = connect_sdk::mlkem_encapsulate_keys(&pk, &sid).map(Zeroizing::new) else {
            return false;
        };
        let (ct, app, wallet) = &*result;
        write_exact(env, &ciphertext, ct)
            && write_exact(env, &app_to_wallet, app)
            && write_exact(env, &wallet_to_app, wallet)
    })
}

/// Decapsulate as the application. Native validation errors must never expose private coefficients.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeConnectMlKemDecapsulate(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    private_key: JByteArray<'_>,
    ciphertext: JByteArray<'_>,
    session_id: JByteArray<'_>,
    app_to_wallet: JByteArray<'_>,
    wallet_to_app: JByteArray<'_>,
) -> jboolean {
    with_java_env(env, |env| {
        let Some(sk) = read_exact(env, &private_key, PRIVATE_KEY_BYTES) else {
            return false;
        };
        let Some(ct) = read_exact(env, &ciphertext, size_of::<WalletCiphertext>()) else {
            return false;
        };
        let Some(sid) = read_session_id(env, &session_id) else {
            return false;
        };
        let Ok(result) = connect_sdk::mlkem_decapsulate_keys(&sk, &ct, &sid).map(Zeroizing::new)
        else {
            return false;
        };
        let (app, wallet) = &*result;
        write_exact(env, &app_to_wallet, app) && write_exact(env, &wallet_to_app, wallet)
    })
}
