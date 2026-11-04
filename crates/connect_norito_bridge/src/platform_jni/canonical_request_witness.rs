//! JNI adapter for the maintained Native one-member canonical HTTP witness owner.
use super::{
    catch_unwind_to_java, read_java_byte_array_bounded, throw_java_illegal_argument,
    throw_java_illegal_state,
};
use jni::{
    objects::JByteArray,
    sys::{jbyteArray, jlong},
};

const MAX_SUBJECT: usize = 36 * 1024;
const MAX_NETWORK_MESSAGE: usize = 4 * 64 * 1024 + 1024;
const MAX_NONCE: usize = 256;
const MAX_OUTPUT: usize = 4096;

struct Inputs {
    subject: Vec<u8>,
    message: Vec<u8>,
    timestamp: u64,
    nonce: Vec<u8>,
}

fn read_inputs(
    env: &mut jni::Env<'_>,
    subject: &JByteArray<'_>,
    message: &JByteArray<'_>,
    timestamp: jlong,
    nonce: &JByteArray<'_>,
) -> Option<Inputs> {
    let Ok(timestamp) = u64::try_from(timestamp) else {
        throw_java_illegal_argument(env, "Canonical witness timestamp is negative".to_owned());
        return None;
    };
    let subject = read_java_byte_array_bounded(env, subject, "canonicalSubject", MAX_SUBJECT)?;
    let message =
        read_java_byte_array_bounded(env, message, "canonicalNetworkMessage", MAX_NETWORK_MESSAGE)?;
    let nonce = read_java_byte_array_bounded(env, nonce, "nonce", MAX_NONCE)?;
    if subject.is_empty() || message.is_empty() || nonce.is_empty() {
        throw_java_illegal_argument(env, "Canonical witness input is empty".to_owned());
        return None;
    }
    Some(Inputs {
        subject,
        message,
        timestamp,
        nonce,
    })
}

#[derive(Debug)]
enum Failure {
    Native(i32),
    Output,
}

fn invoke(inputs: &Inputs, signature: Option<&[u8]>) -> Result<Vec<u8>, Failure> {
    struct Output(*mut std::os::raw::c_uchar);
    impl Drop for Output {
        fn drop(&mut self) {
            crate::connect_norito_free(self.0);
        }
    }
    let mut output = Output(std::ptr::null_mut());
    let mut length: std::os::raw::c_ulong = 0;
    let code = unsafe {
        match signature {
            None => crate::connect_norito_canonical_request_witness_prepare_v1(
                inputs.subject.as_ptr(),
                inputs.subject.len() as _,
                inputs.message.as_ptr(),
                inputs.message.len() as _,
                inputs.timestamp,
                inputs.nonce.as_ptr(),
                inputs.nonce.len() as _,
                &mut output.0,
                &mut length,
            ),
            Some(signature) => crate::connect_norito_canonical_request_witness_finalize_v1(
                inputs.subject.as_ptr(),
                inputs.subject.len() as _,
                inputs.message.as_ptr(),
                inputs.message.len() as _,
                inputs.timestamp,
                inputs.nonce.as_ptr(),
                inputs.nonce.len() as _,
                signature.as_ptr(),
                signature.len() as _,
                &mut output.0,
                &mut length,
            ),
        }
    };
    if code != 0 {
        return Err(Failure::Native(code));
    }
    let length = usize::try_from(length).map_err(|_| Failure::Output)?;
    if output.0.is_null() || length == 0 || length > MAX_OUTPUT {
        return Err(Failure::Output);
    }
    // C owns this bounded allocation until Output drops after copying. The JVM
    // receives no borrowed pointer and no app-owned private key crosses Native.
    Ok(unsafe { std::slice::from_raw_parts(output.0, length) }.to_vec())
}

fn java_output(env: &mut jni::Env<'_>, result: Result<Vec<u8>, Failure>) -> jbyteArray {
    let bytes = match result {
        Ok(value) => value,
        Err(Failure::Native(code @ (1 | -1 | -2))) => {
            throw_java_illegal_argument(
                env,
                format!("Native canonical witness refused input/signature ({code})"),
            );
            return std::ptr::null_mut();
        }
        Err(error) => {
            throw_java_illegal_state(env, format!("Native canonical witness failed: {error:?}"));
            return std::ptr::null_mut();
        }
    };
    match env.byte_array_from_slice(&bytes) {
        Ok(value) => value.into_raw(),
        Err(_) => {
            throw_java_illegal_state(
                env,
                "Canonical witness JNI output allocation failed".to_owned(),
            );
            std::ptr::null_mut()
        }
    }
}

/// Prepare a Native frame for exactly one Ed25519 member of a threshold-one wallet.
///
/// # Safety
/// The JVM supplies a valid environment, class, and bounded byte-array handles.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativePrepareCanonicalRequestWitnessV1(
    env: jni::EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    subject: JByteArray<'_>,
    message: JByteArray<'_>,
    timestamp: jlong,
    nonce: JByteArray<'_>,
) -> jbyteArray {
    crate::platform_jni::with_java_env(env, |env| {
        let Some(inputs) = read_inputs(env, &subject, &message, timestamp, &nonce) else {
            return std::ptr::null_mut();
        };
        let Some(result) = catch_unwind_to_java(env, "canonical witness preparation", || {
            invoke(&inputs, None)
        }) else {
            return std::ptr::null_mut();
        };
        java_output(env, result)
    })
}

/// Verify a detached app-owned signature and return the Native canonical witness bytes.
///
/// # Safety
/// The JVM supplies a valid environment, class, and bounded byte-array handles.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_hyperledger_iroha_sdk_crypto_NativeSignerBridge_nativeFinalizeCanonicalRequestWitnessV1(
    env: jni::EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    subject: JByteArray<'_>,
    message: JByteArray<'_>,
    timestamp: jlong,
    nonce: JByteArray<'_>,
    signature: JByteArray<'_>,
) -> jbyteArray {
    crate::platform_jni::with_java_env(env, |env| {
        let Some(inputs) = read_inputs(env, &subject, &message, timestamp, &nonce) else {
            return std::ptr::null_mut();
        };
        let Some(signature) = read_java_byte_array_bounded(env, &signature, "signature", 64) else {
            return std::ptr::null_mut();
        };
        if signature.len() != 64 {
            throw_java_illegal_argument(
                env,
                "Canonical witness requires one 64-byte signature".to_owned(),
            );
            return std::ptr::null_mut();
        }
        let Some(result) = catch_unwind_to_java(env, "canonical witness finalization", || {
            invoke(&inputs, Some(&signature))
        }) else {
            return std::ptr::null_mut();
        };
        java_output(env, result)
    })
}
