//! JNI entry points for the same handle registry as the C callers.
use jni::{
    Env, EnvUnowned,
    objects::{JByteArray, JClass},
    sys::{jboolean, jbyteArray, jint, jlong},
};

use super::{
    ACCOUNT, ASSIGNMENT, BOARD, BODY, CHOICE, DIRECTORY, DISCLOSURE, NETWORK, REGISTRATION_JSON,
    guarded, local,
};
use crate::platform_jni::{read_java_byte_array_bounded, with_java_env};

fn read(env: &mut Env<'_>, bytes: &JByteArray<'_>, max: usize) -> Option<Vec<u8>> {
    read_java_byte_array_bounded(env, bytes, "wallet input", max)
}
fn output(env: &mut Env<'_>, result: Option<Vec<u8>>) -> jbyteArray {
    result
        .and_then(|bytes| env.byte_array_from_slice(&bytes).ok())
        .map_or(std::ptr::null_mut(), JByteArray::into_raw)
}

/// Verify additive local wallet support after native ABI authentication.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_AnonymousBallotWalletNative_revision(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) -> jint {
    super::connect_norito_parliament_wallet_revision_v1() as jint
}

/// Begin local seat enrollment.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_AnonymousBallotWalletNative_register(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    directory: JByteArray<'_>,
    network: JByteArray<'_>,
    account: JByteArray<'_>,
    body: JByteArray<'_>,
    assignment: JByteArray<'_>,
) -> jlong {
    with_java_env(env, |env| {
        guarded(|| {
            super::registration(
                &read(env, &directory, DIRECTORY)?,
                &read(env, &network, NETWORK)?,
                &read(env, &account, ACCOUNT)?,
                &read(env, &body, BODY)?,
                &read(env, &assignment, ASSIGNMENT)?,
            )
        })
    })
}

/// Encode the trusted native registration to compare with the signed draft route's reply.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_AnonymousBallotWalletNative_registrationFrame(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    json: JByteArray<'_>,
) -> jbyteArray {
    with_java_env(env, |env| {
        let result =
            read(env, &json, REGISTRATION_JSON).and_then(|v| local::registration_frame_v1(&v).ok());
        output(env, result)
    })
}

/// Render the disclosure for an authenticated seal and peer board.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_AnonymousBallotWalletNative_disclosure(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    network: JByteArray<'_>,
    seal: JByteArray<'_>,
    board: JByteArray<'_>,
) -> jbyteArray {
    with_java_env(env, |env| {
        let result = (|| {
            super::disclosure(
                &read(env, &network, NETWORK)?,
                &read(env, &seal, BOARD)?,
                &read(env, &board, BOARD)?,
            )
        })();
        output(env, result)
    })
}

/// Begin local choice locking, proof generation and stamp mining.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_AnonymousBallotWalletNative_vote(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    directory: JByteArray<'_>,
    network: JByteArray<'_>,
    seal: JByteArray<'_>,
    board: JByteArray<'_>,
    choice: JByteArray<'_>,
    ack: JByteArray<'_>,
) -> jlong {
    with_java_env(env, |env| {
        guarded(|| {
            super::ballot(
                &read(env, &directory, DIRECTORY)?,
                &read(env, &network, NETWORK)?,
                &read(env, &seal, BOARD)?,
                &read(env, &board, BOARD)?,
                &read(env, &choice, CHOICE)?,
                &read(env, &ack, DISCLOSURE)?,
            )
        })
    })
}

/// Wait for the worker and consume its public result once.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_AnonymousBallotWalletNative_finish(
    env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jbyteArray {
    with_java_env(env, |env| output(env, super::finish(id)))
}

/// Cancellation competes with publication inside the native wallet.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_AnonymousBallotWalletNative_cancel(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) -> jboolean {
    super::connect_norito_parliament_wallet_cancel_v1(id) != 0
}

/// Discard the handle even if its result was never collected.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_client_AnonymousBallotWalletNative_close(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    id: jlong,
) {
    super::connect_norito_parliament_wallet_close_v1(id);
}
