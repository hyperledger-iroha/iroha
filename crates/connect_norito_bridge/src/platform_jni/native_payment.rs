//! JNI marshalling for the same original C payment owners; no managed workflow engine.
use iroha_mobile_payment as payment;
use jni::{
    Env, EnvUnowned,
    objects::{JByteArray, JClass, JThrowable, JValue},
    sys::{jbyteArray, jint, jlong},
};
use zeroize::Zeroizing;
fn run<T>(f: impl FnOnce() -> payment::Result<T>) -> Result<T, jint> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .map_err(|_| payment::INTERNAL)?
        .map_err(|original| payment::code(&original))
}
fn read(
    env: &mut Env<'_>,
    value: &JByteArray<'_>,
    maximum: usize,
) -> payment::Result<Zeroizing<Vec<u8>>> {
    let len = value.len(env).map_err(|_| payment::Error::INVALID_INPUT)?;
    if len > maximum {
        return Err(payment::Error::INVALID_INPUT);
    }
    env.convert_byte_array(value)
        .map(Zeroizing::new)
        .map_err(|_| payment::Error::INVALID_INPUT)
}
fn handle(result: Result<u64, jint>) -> jlong {
    result.map(|id| id as jlong).unwrap_or_else(i64::from)
}
fn status(result: Result<(), jint>) -> jint {
    result.err().unwrap_or(0)
}
fn throw_code(env: &mut Env<'_>, code: jint) {
    match env.new_object(
        jni::jni_str!("org/hyperledger/iroha/sdk/client/NativePaymentException"),
        jni::jni_sig!("(I)V"),
        &[JValue::Int(code)],
    ) {
        Ok(value) => {
            if let Ok(throwable) = JThrowable::cast_local(env, value) {
                let _ = env.throw(throwable);
            }
        }
        Err(_) => {
            let _ = env.throw_new(
                jni::jni_str!("java/lang/IllegalStateException"),
                jni::jni_str!("native payment boundary unavailable"),
            );
        }
    }
}
/// Current mandatory payment ABI revision.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_revision(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jint {
    1
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_sessionOpen(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    config: JByteArray<'_>,
    genesis: JByteArray<'_>,
    pins: JByteArray<'_>,
    key: JByteArray<'_>,
    token: JByteArray<'_>,
    finality_key: JByteArray<'_>,
) -> jlong {
    super::with_java_env(env, |env| {
        handle(run(|| {
            let key = read(env, &key, 16384)?;
            let token = read(env, &token, 65536)?;
            let finality_key = read(env, &finality_key, 32)?;
            let config = read(env, &config, 1024 * 1024)?;
            let genesis = read(env, &genesis, 8 * 1024 * 1024)?;
            let pins = read(env, &pins, 1024 * 1024)?;
            payment::session_open(&config, &genesis, &pins, &key, &token, &finality_key)
        }))
    })
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_operationCreate(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
    intent: JByteArray<'_>,
    fees: JByteArray<'_>,
) -> jlong {
    super::with_java_env(env, |env| {
        handle(run(|| {
            let intent = read(env, &intent, 1024 * 1024)?;
            let fees = read(env, &fees, 1024 * 1024)?;
            payment::operation_create(id as u64, &intent, &fees)
        }))
    })
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_operationId(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jlong {
    handle(run(|| payment::operation_id(id as u64)))
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_callWait(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jlong {
    handle(run(|| payment::call_wait(id as u64)))
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_outcomeInfo(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jlong {
    handle(run(|| payment::outcome_info(id as u64)))
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_outcomeReceipt(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jlong {
    handle(run(|| payment::outcome_receipt(id as u64)))
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_startSubmit(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
    options: JByteArray<'_>,
) -> jlong {
    super::with_java_env(env, |env| {
        handle(run(|| {
            payment::start(id as u64, 0, &read(env, &options, 4096)?)
        }))
    })
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_startResume(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
    options: JByteArray<'_>,
) -> jlong {
    super::with_java_env(env, |env| {
        handle(run(|| {
            payment::start(id as u64, 1, &read(env, &options, 4096)?)
        }))
    })
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_startRecover(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
    options: JByteArray<'_>,
) -> jlong {
    super::with_java_env(env, |env| {
        handle(run(|| {
            payment::start(id as u64, 2, &read(env, &options, 4096)?)
        }))
    })
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_callCancel(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jint {
    status(run(|| payment::call_cancel(id as u64)))
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_receiptBytes(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
    projection: jint,
) -> jlong {
    handle(run(|| {
        payment::receipt_bytes(
            id as u64,
            u8::try_from(projection).map_err(|_| payment::Error::INVALID_INPUT)?,
        )
    }))
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_receiverOpen(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    options: JByteArray<'_>,
    genesis: JByteArray<'_>,
    pins: JByteArray<'_>,
    intent: JByteArray<'_>,
) -> jlong {
    super::with_java_env(env, |env| {
        handle(run(|| {
            let options = read(env, &options, 4096)?;
            let genesis = read(env, &genesis, 8 * 1024 * 1024)?;
            let pins = read(env, &pins, 1024 * 1024)?;
            let intent = read(env, &intent, 1024 * 1024)?;
            payment::receiver_open(&options, &genesis, &pins, &intent)
        }))
    })
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_receiverVerifyNext(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
    evidence: JByteArray<'_>,
) -> jlong {
    super::with_java_env(env, |env| {
        handle(run(|| {
            payment::receiver_verify(id as u64, &read(env, &evidence, 36 * 1024 * 1024)?, false)
        }))
    })
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_receiverReceipt(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
    evidence: JByteArray<'_>,
) -> jlong {
    super::with_java_env(env, |env| {
        handle(run(|| {
            payment::receiver_verify(id as u64, &read(env, &evidence, 36 * 1024 * 1024)?, true)
        }))
    })
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_inboxOpen(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    options: JByteArray<'_>,
) -> jlong {
    super::with_java_env(env, |env| {
        handle(run(|| payment::inbox_open(&read(env, &options, 8192)?)))
    })
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_inboxCredit(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
    proof: jlong,
    customer: JByteArray<'_>,
    destination: JByteArray<'_>,
) -> jint {
    super::with_java_env(env, |env| {
        run(|| {
            let customer = read(env, &customer, 1024)?;
            let destination = read(env, &destination, 16384)?;
            payment::inbox_credit(id as u64, proof as u64, &customer, &destination)
        })
        .map(i32::from)
        .unwrap_or_else(|code| code)
    })
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_inboxNotification(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
    proof: jlong,
    customer: JByteArray<'_>,
    destination: JByteArray<'_>,
) -> jlong {
    super::with_java_env(env, |env| {
        handle(run(|| {
            let customer = read(env, &customer, 1024)?;
            let destination = read(env, &destination, 16384)?;
            payment::inbox_notification(id as u64, proof as u64, &customer, &destination)
        }))
    })
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_inboxAcknowledge(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
    proof: jlong,
    customer: JByteArray<'_>,
    destination: JByteArray<'_>,
) -> jint {
    super::with_java_env(env, |env| {
        status(run(|| {
            let customer = read(env, &customer, 1024)?;
            let destination = read(env, &destination, 16384)?;
            payment::inbox_acknowledge(id as u64, proof as u64, &customer, &destination)
        }))
    })
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_close(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
    kind: jint,
) -> jint {
    status(run(|| {
        payment::close(
            id as u64,
            u8::try_from(kind).map_err(|_| payment::Error::INVALID_INPUT)?,
        )
    }))
}

/// Marshal bounded originals into the shared native payment owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_bytesRead(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jbyteArray {
    super::with_java_env(env, |env| match run(|| payment::bytes(id as u64)) {
        Ok(original) => match env.byte_array_from_slice(original.as_ref()) {
            Ok(value) => value.into_raw(),
            Err(_) => {
                throw_code(env, payment::RESOURCE);
                std::ptr::null_mut()
            }
        },
        Err(code) => {
            throw_code(env, code);
            std::ptr::null_mut()
        }
    })
}

/// Marshal to the existing native linked full-return owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_fullReturnCreate(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
    original: jlong,
    expiry: JByteArray<'_>,
    fees: JByteArray<'_>,
) -> jlong {
    super::with_java_env(env, |env| {
        handle(run(|| {
            let expiry = read(env, &expiry, 20)?;
            let fees = read(env, &fees, 1024 * 1024)?;
            payment::full_return_create(id as u64, original as u64, &expiry, &fees)
        }))
    })
}

/// Marshal to the existing native linked full-return owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_operationReturnTerms(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jlong {
    handle(run(|| payment::operation_return_terms(id as u64)))
}

/// Marshal to the existing native linked full-return owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_outcomeLinkedReturn(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jlong {
    handle(run(|| payment::outcome_linked_return(id as u64)))
}

/// Marshal to the existing native linked full-return owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_linkedReturnOriginal(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jlong {
    handle(run(|| payment::linked_return_receipt(id as u64, true)))
}

/// Marshal to the existing native linked full-return owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_linkedReturnReverse(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jlong {
    handle(run(|| payment::linked_return_receipt(id as u64, false)))
}

/// Marshal to the existing native linked full-return owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_linkedReturnLink(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jlong {
    handle(run(|| payment::linked_return_link(id as u64)))
}

/// Marshal to the existing native linked full-return owner.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_NativePaymentNative_fullReturnVerify(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    original: jlong,
    reverse: jlong,
    expiry: JByteArray<'_>,
    fees: JByteArray<'_>,
) -> jlong {
    super::with_java_env(env, |env| {
        handle(run(|| {
            let expiry = read(env, &expiry, 20)?;
            let fees = read(env, &fees, 1024 * 1024)?;
            payment::full_return_verify(original as u64, reverse as u64, &expiry, &fees)
        }))
    })
}
