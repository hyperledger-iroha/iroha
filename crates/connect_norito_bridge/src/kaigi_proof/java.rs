//! JNI entry points for the same Kaigi operations as the C callers.
use jni::{
    Env, EnvUnowned,
    objects::{JByteArray, JClass, JThrowable, JValue},
    sys::{jbyteArray, jint},
};
use zeroize::Zeroizing;

use super::{
    ARTIFACTS, Error, Failure, PUBLIC_KEY, STATEMENT, VOUCHER, WORD, generate_kaigi_blinding_v1,
    kaigi_media_key_id_bytes_v1, kaigi_voucher_digest_bytes_v1, run,
    verify_kaigi_artifacts_bytes_v1, verify_kaigi_voucher_bytes_v1,
};
use crate::platform_jni::with_java_env;

fn read(
    env: &mut Env<'_>,
    bytes: &JByteArray<'_>,
    max: usize,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    let bounded = !bytes.is_null()
        && bytes
            .len(env)
            .is_ok_and(|length| length != 0 && length <= max);
    let copied = if bounded {
        env.convert_byte_array(bytes).ok()
    } else {
        None
    };
    copied
        .map(Zeroizing::new)
        .ok_or(Error::Input("Kaigi input is null, empty or oversized"))
}

fn throw(env: &mut Env<'_>, failure: &Failure) {
    // Preserve an already pending JVM allocation or array exception.
    if env.exception_check() {
        return;
    }
    let thrown = (|| -> jni::errors::Result<()> {
        let text = env.new_string(&failure.text)?;
        let exception = env.new_object(
            jni::jni_str!("org/hyperledger/iroha/sdk/kaigi/KaigiProofExceptionV1"),
            jni::jni_sig!("(ILjava/lang/String;)V"),
            &[JValue::Int(failure.code), JValue::Object(text.as_ref())],
        )?;
        let exception = JThrowable::cast_local(env, exception)?;
        env.throw(exception)
    })();
    if thrown.is_err() && !env.exception_check() {
        let _ = env.throw_new(
            jni::jni_str!("java/lang/IllegalStateException"),
            jni::jni_str!("native Kaigi boundary failed"),
        );
    }
}

fn output(env: &mut Env<'_>, result: Result<Zeroizing<Vec<u8>>, Failure>) -> jbyteArray {
    match result {
        Ok(bytes) => env
            .byte_array_from_slice(&bytes)
            .map_or(std::ptr::null_mut(), JByteArray::into_raw),
        Err(failure) => {
            throw(env, &failure);
            std::ptr::null_mut()
        }
    }
}

/// Verify additive private Kaigi support after native ABI authentication.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_kaigi_KaigiProofNativeV1_revision(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jint {
    super::connect_norito_kaigi_proof_revision_v1() as jint
}

/// Sample one canonical nonzero blinding.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_kaigi_KaigiProofNativeV1_generateBlinding(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jbyteArray {
    with_java_env(env, |env| {
        let result = run(|| Ok(Zeroizing::new(generate_kaigi_blinding_v1()?.to_vec())));
        output(env, result)
    })
}

/// Return the authorization and usage verifying-key hashes of this build.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_kaigi_KaigiProofNativeV1_verifyingKeyHashes(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jbyteArray {
    with_java_env(env, |env| {
        let result = run(|| super::verifying_key_hashes().map(Zeroizing::new));
        output(env, result)
    })
}

/// Derive the public outputs of a statement.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_kaigi_KaigiProofNativeV1_derive(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    statement: JByteArray<'_>,
    blinding: JByteArray<'_>,
) -> jbyteArray {
    with_java_env(env, |env| {
        let result = run(|| {
            let blinding = read(env, &blinding, WORD)?;
            super::derive(&read(env, &statement, STATEMENT)?, blinding).map(Zeroizing::new)
        });
        output(env, result)
    })
}

/// Prove and self-verify a statement.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_kaigi_KaigiProofNativeV1_prove(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    statement: JByteArray<'_>,
    blinding: JByteArray<'_>,
) -> jbyteArray {
    with_java_env(env, |env| {
        let result = run(|| {
            let blinding = read(env, &blinding, WORD)?;
            super::prove(&read(env, &statement, STATEMENT)?, blinding).map(Zeroizing::new)
        });
        output(env, result)
    })
}

/// Verify artifacts under a pinned verifying-key hash, throwing on every refusal.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_kaigi_KaigiProofNativeV1_verify(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    statement: JByteArray<'_>,
    artifacts: JByteArray<'_>,
    verifying_key_hash: JByteArray<'_>,
) {
    with_java_env(env, |env| {
        let result = run(|| {
            verify_kaigi_artifacts_bytes_v1(
                &read(env, &statement, STATEMENT)?,
                &read(env, &artifacts, ARTIFACTS)?,
                &read(env, &verifying_key_hash, WORD)?,
            )
        });
        if let Err(failure) = result {
            throw(env, &failure);
        }
    });
}

/// Identify a media key by the hash of its canonical multihash text.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_kaigi_KaigiProofNativeV1_mediaKeyId(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    public_key: JByteArray<'_>,
) -> jbyteArray {
    with_java_env(env, |env| {
        let result = run(|| {
            let id = kaigi_media_key_id_bytes_v1(&read(env, &public_key, PUBLIC_KEY)?)?;
            Ok(Zeroizing::new(id.to_vec()))
        });
        output(env, result)
    })
}

/// Return the public half of a voucher key.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_kaigi_KaigiProofNativeV1_voucherPublicKey(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    seed: JByteArray<'_>,
) -> jbyteArray {
    with_java_env(env, |env| {
        let result = run(|| super::voucher_key(read(env, &seed, WORD)?).map(Zeroizing::new));
        output(env, result)
    })
}

/// Return the digest that a voucher body frame is signed over.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_kaigi_KaigiProofNativeV1_voucherDigest(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    body: JByteArray<'_>,
) -> jbyteArray {
    with_java_env(env, |env| {
        let result = run(|| {
            let digest = kaigi_voucher_digest_bytes_v1(&read(env, &body, VOUCHER)?)?;
            Ok(Zeroizing::new(digest.to_vec()))
        });
        output(env, result)
    })
}

/// Sign a voucher body frame and return the voucher frame.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_kaigi_KaigiProofNativeV1_signVoucher(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    body: JByteArray<'_>,
    seed: JByteArray<'_>,
) -> jbyteArray {
    with_java_env(env, |env| {
        let result = run(|| {
            let seed = read(env, &seed, WORD)?;
            super::sign_voucher(&read(env, &body, VOUCHER)?, seed).map(Zeroizing::new)
        });
        output(env, result)
    })
}

/// Verify a voucher frame under a voucher key, throwing on every refusal.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_kaigi_KaigiProofNativeV1_verifyVoucher(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    voucher: JByteArray<'_>,
    voucher_key: JByteArray<'_>,
) {
    with_java_env(env, |env| {
        let result = run(|| {
            verify_kaigi_voucher_bytes_v1(
                &read(env, &voucher, VOUCHER)?,
                &read(env, &voucher_key, WORD)?,
            )
        });
        if let Err(failure) = result {
            throw(env, &failure);
        }
    });
}
