//! JNI projections of the same authenticated experimental native owner.
use super::kagemusha_wallet_advance::{fixed, read, response_class};
use crate::kagemusha_wallet_ffi::{
    self as wallet,
    spartan::{self, Action, PqTransfer},
};
use iroha_core_zk::kagemusha_spartan_native::native;
use jni::{
    Env,
    objects::{JByteArray, JClass},
    sys::{jint, jlong, jobject},
};
fn reply(env: &mut Env<'_>, result: wallet::Result<wallet::Response>) -> jobject {
    response_class(
        env,
        result,
        jni::jni_str!("org/hyperledger/iroha/sdk/offline/wallet/KagemushaSpartanReplyV1"),
    )
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_install(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    bundle: JByteArray<'_>,
    manifest: JByteArray<'_>,
    signature: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            // Three empty arrays are the buffer-free open of the owner's own installed
            // programs; three complete originals are a raw offer. The shared classifier
            // refuses every partial tuple before any owner is looked up.
            let signature = read(env, &signature, 64)?;
            let manifest = read(env, &manifest, 16384)?;
            let bundle = read(env, &bundle, native::MAX_PROGRAM_BUNDLE_BYTES)?;
            spartan::call(
                handle as u64,
                spartan::install_action(&bundle, &manifest, &signature)?,
            )
        });
        reply(env, result)
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_prepare(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    slot: JByteArray<'_>,
    witness: JByteArray<'_>,
    head: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            let slot = fixed(env, &slot)?;
            let witness = zeroize::Zeroizing::new(read(env, &witness, native::MAX_RECOVERY_BYTES)?);
            let head = read(env, &head, native::MAX_OUTPUT_BYTES)?;
            spartan::call(
                handle as u64,
                Action::Prepare {
                    slot,
                    witness: &witness,
                    head: &head,
                },
            )
        });
        reply(env, result)
    })
}
// Deliberately explicit direction. Missing Receive data never selects Send.
fn pq_transfer<'a>(
    kind: jint,
    request_id: &[u8],
    payment: &'a [u8],
    signature: &'a [u8],
) -> wallet::Result<PqTransfer<'a>> {
    match kind {
        3 if request_id.is_empty() && payment.is_empty() && signature.is_empty() => {
            Ok(PqTransfer::Send)
        }
        4 if request_id.len() == 32
            && request_id != [0; 32]
            && (1..=native::MAX_EXCHANGE_REPORT_PAYMENT_BYTES).contains(&payment.len())
            && signature.len() == 3309 =>
        {
            Ok(PqTransfer::Receive {
                id: request_id
                    .try_into()
                    .map_err(|_| wallet::Failure::code(wallet::INVALID))?,
                payment: (payment, signature),
            })
        }
        _ => Err(wallet::Failure::code(wallet::INVALID)),
    }
}

/// Bound all arrays before entering the installed native owner. The additional
/// authentication has a distinct JNI method and cannot change the IPM1 decoder.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_preparePq(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    slot: JByteArray<'_>,
    kind: jint,
    policy: JByteArray<'_>,
    issuer: JByteArray<'_>,
    receiver: JByteArray<'_>,
    receiver_key: JByteArray<'_>,
    receiver_authorization: JByteArray<'_>,
    payer: JByteArray<'_>,
    payer_key: JByteArray<'_>,
    payer_authorization: JByteArray<'_>,
    request: JByteArray<'_>,
    request_signature: JByteArray<'_>,
    request_id: JByteArray<'_>,
    payment: JByteArray<'_>,
    payment_signature: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            let slot = fixed(env, &slot)?;
            let policy = fixed(env, &policy)?;
            let issuer = read(env, &issuer, 1952)?;
            let receiver = read(env, &receiver, 596)?;
            let receiver_key = read(env, &receiver_key, 1952)?;
            let receiver_authorization = read(env, &receiver_authorization, 3309)?;
            let payer = read(env, &payer, 596)?;
            let payer_key = read(env, &payer_key, 1952)?;
            let payer_authorization = read(env, &payer_authorization, 3309)?;
            let request = read(env, &request, native::MAX_EXCHANGE_REPORT_REQUEST_BYTES)?;
            let request_signature = read(env, &request_signature, 3309)?;
            let request_id = read(env, &request_id, 32)?;
            let payment = read(env, &payment, native::MAX_EXCHANGE_REPORT_PAYMENT_BYTES)?;
            let payment_signature = read(env, &payment_signature, 3309)?;
            let transfer = pq_transfer(kind, &request_id, &payment, &payment_signature)?;
            if receiver.len() != 596
                || payer.len() != 596
                || issuer.len() != 1952
                || receiver_authorization.len() != 3309
                || payer_authorization.len() != 3309
                || receiver_key.len() != 1952
                || payer_key.len() != 1952
                || request.is_empty()
                || request_signature.len() != 3309
            {
                return Err(wallet::Failure::code(wallet::INVALID));
            }
            spartan::call(
                handle as u64,
                Action::PreparePq {
                    slot,
                    policy,
                    issuer: &issuer,
                    receiver: (&receiver, &receiver_key, &receiver_authorization),
                    payer: (&payer, &payer_key, &payer_authorization),
                    request: (&request, &request_signature),
                    transfer,
                },
            )
        });
        reply(env, result)
    })
}

#[cfg(test)]
#[test]
fn pq_transfer_requires_an_explicit_complete_role() {
    let id = [1; 32];
    let sig = [2; 3309];
    assert!(matches!(
        pq_transfer(3, &[], &[], &[]),
        Ok(PqTransfer::Send)
    ));
    assert!(matches!(
        pq_transfer(4, &id, &[1], &sig),
        Ok(PqTransfer::Receive { .. })
    ));
    for kind in [0, 3, 4, 5] {
        assert!(pq_transfer(kind, &id, &[], &sig).is_err());
        assert!(pq_transfer(kind, &id, &[1], &sig[..3308]).is_err());
        assert!(pq_transfer(kind, &[0; 32], &[1], &sig).is_err());
    }
    assert!(pq_transfer(3, &id, &[1], &sig).is_err());
    assert!(pq_transfer(4, &[], &[], &[]).is_err());
    assert!(pq_transfer(4, &id, &[1; 12183], &sig).is_err());
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_execute(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    token: jlong,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        reply(
            env,
            wallet::run(|| spartan::call(handle as u64, Action::Execute(token as u64))),
        )
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_output(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    slot: JByteArray<'_>,
    operation: JByteArray<'_>,
    part: jint,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            spartan::call(
                handle as u64,
                Action::Output {
                    slot: fixed(env, &slot)?,
                    operation: fixed(env, &operation)?,
                    part: part as u32,
                },
            )
        });
        reply(env, result)
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_verifyPayment(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    payment: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            let payment = read(env, &payment, native::MAX_OUTPUT_BYTES)?;
            spartan::call(handle as u64, Action::VerifyPayment(&payment))
        });
        reply(env, result)
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_verifyPqPayment(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    slot: JByteArray<'_>,
    kind: jint,
    origin_id: JByteArray<'_>,
    request: JByteArray<'_>,
    payment: JByteArray<'_>,
    payer: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            use iroha_core_zk::kagemusha_spartan_native::pq::PaymentOrigin;
            let slot = fixed(env, &slot)?;
            let id = fixed(env, &origin_id)?;
            let origin = match kind {
                3 => PaymentOrigin::Send(id),
                4 => PaymentOrigin::Request(id),
                _ => return Err(wallet::Failure::code(wallet::INVALID)),
            };
            let request = read(env, &request, native::MAX_EXCHANGE_REPORT_REQUEST_BYTES)?;
            let payment = read(env, &payment, native::MAX_EXCHANGE_REPORT_PAYMENT_BYTES)?;
            let payer = read(env, &payer, 596)?;
            if id == [0; 32] || payer.len() != 596 || payment.is_empty() || request.is_empty() {
                return Err(wallet::Failure::code(wallet::INVALID));
            }
            spartan::call(
                handle as u64,
                Action::VerifyPqPayment {
                    slot,
                    origin,
                    request: &request,
                    payment: &payment,
                    payer: &payer,
                },
            )
        });
        reply(env, result)
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_discard(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    token: jlong,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        reply(
            env,
            wallet::run(|| spartan::call(handle as u64, Action::Discard(token as u64))),
        )
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_beginAccountWithAccountKey__J_3B_3B_3B_3B_3B(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    credential: JByteArray<'_>,
    certificate: JByteArray<'_>,
    account: JByteArray<'_>,
    account_public_key: JByteArray<'_>,
    asset: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            // The same two argument forms as the C entry. Four originals are the split
            // credential, certificate, account and asset. An empty certificate and an empty
            // asset make the first array one complete E6 result: the signed selected owner
            // supplies its own asset and Enrollment certificate. The shared classifier
            // refuses every other tuple before any owner is looked up.
            let certificate = read(env, &certificate, 172)?;
            let account = read(env, &account, wallet::open::BOUNDS[2])?;
            // Both forms take the account's 32-byte key; Native runs the section 6.5 checks.
            let account_public_key = fixed(env, &account_public_key)?;
            let asset = read(env, &asset, wallet::open::BOUNDS[3])?;
            let credential = read(
                env,
                &credential,
                spartan::begin_account_first_bound(certificate.len(), asset.len()),
            )?;
            spartan::call(
                handle as u64,
                spartan::begin_account_action(
                    [&credential, &certificate, &account, &asset],
                    &account_public_key,
                )?,
            )
        });
        reply(env, result)
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_authorizeAccountWithAccountKey__J_3B_3B(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    account_public_key: JByteArray<'_>,
    signature: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            let account_public_key = fixed(env, &account_public_key)?;
            let signature = read(env, &signature, 4096)?;
            spartan::call(
                handle as u64,
                Action::AuthorizeAccount(&account_public_key, &signature),
            )
        });
        reply(env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_time(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    slot: JByteArray<'_>,
    selector: jint,
    token: jlong,
    first: JByteArray<'_>,
    second: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            let slot = fixed(env, &slot)?;
            let first = read(env, &first, 512)?;
            let second = read(env, &second, 512)?;
            spartan::call(
                handle as u64,
                Action::DirectTime {
                    slot,
                    selector: selector as u32,
                    token: token as u64,
                    first: &first,
                    second: &second,
                },
            )
        });
        reply(env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_confirm(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    token: jlong,
    message: JByteArray<'_>,
    der: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            let message = read(env, &message, 32)?;
            let der = read(env, &der, 72)?;
            spartan::call(
                handle as u64,
                Action::Confirm {
                    token: token as u64,
                    message: &message,
                    der: &der,
                },
            )
        });
        reply(env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_creditStatus(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    slot: JByteArray<'_>,
    selector: jint,
    operation: JByteArray<'_>,
    request: JByteArray<'_>,
    status: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            let slot = fixed(env, &slot)?;
            let operation = fixed(env, &operation)?;
            let (request_max, status_max) = spartan::credit_status_input_limits(selector as u32)?;
            let request = read(env, &request, request_max)?;
            let status = read(env, &status, status_max)?;
            spartan::call(
                handle as u64,
                Action::CreditStatus {
                    slot,
                    selector: selector as u32,
                    operation,
                    request: &request,
                    status: &status,
                },
            )
        });
        reply(env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_issueOpenRequest(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    slot: JByteArray<'_>,
    request_id: JByteArray<'_>,
    amount: JByteArray<'_>,
    fee: JByteArray<'_>,
    issuer: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            let slot = fixed(env, &slot)?;
            let id = fixed(env, &request_id)?;
            let amount = u128::from_le_bytes(
                read(env, &amount, 16)?
                    .try_into()
                    .map_err(|_| wallet::Failure::code(wallet::INVALID))?,
            );
            let fee = read(env, &fee, 255)?;
            let issuer = read(env, &issuer, 172)?;
            spartan::call(
                handle as u64,
                Action::IssueOpenRequest {
                    slot,
                    id,
                    amount,
                    fee: &fee,
                    issuer: &issuer,
                },
            )
        });
        reply(env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_installBlacklist(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    slot: JByteArray<'_>,
    original: JByteArray<'_>,
    certificates: JByteArray<'_>,
) -> jobject {
    use iroha_data_model::kagemusha::{
        KAGEMUSHA_WALLET_BLACKLIST_MAX_BYTES_V1, KAGEMUSHA_WALLET_MESSAGE_MAX_BYTES_V1,
    };
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            let slot = fixed(env, &slot)?;
            let original = read(env, &original, KAGEMUSHA_WALLET_BLACKLIST_MAX_BYTES_V1)?;
            let certificates = read(env, &certificates, KAGEMUSHA_WALLET_MESSAGE_MAX_BYTES_V1)?;
            spartan::call(
                handle as u64,
                Action::InstallBlacklist {
                    slot,
                    original: &original,
                    certificates: &certificates,
                },
            )
        });
        reply(env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_unloadSettlement(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    slot: JByteArray<'_>,
    operation: JByteArray<'_>,
    signed: JByteArray<'_>,
    proof: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            let slot = fixed(env, &slot)?;
            let operation = fixed(env, &operation)?;
            let signed = read(env, &signed, 64 * 1024)?;
            let proof = read(
                env,
                &proof,
                iroha_data_model::kagemusha::KAGEMUSHA_WALLET_LEDGER_FINALITY_MAX_BYTES_V1,
            )?;
            spartan::call(
                handle as u64,
                Action::UnloadSettlement {
                    slot,
                    operation,
                    signed: &signed,
                    proof: &proof,
                },
            )
        });
        reply(env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_activationSettlement(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    slot: JByteArray<'_>,
    signed: JByteArray<'_>,
    proof: JByteArray<'_>,
) -> jobject {
    use iroha_data_model::kagemusha::KAGEMUSHA_WALLET_LEDGER_FINALITY_MAX_BYTES_V1;
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            let slot = fixed(env, &slot)?;
            let signed = read(env, &signed, 64 * 1024)?;
            let proof = read(env, &proof, KAGEMUSHA_WALLET_LEDGER_FINALITY_MAX_BYTES_V1)?;
            spartan::call(
                handle as u64,
                Action::ActivationSettlement {
                    slot,
                    signed: &signed,
                    proof: &proof,
                },
            )
        });
        reply(env, result)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_hyperledger_iroha_sdk_offline_wallet_NativeSpartanBridge_epoch(
    env: jni::EnvUnowned<'_>,
    _class: JClass<'_>,
    handle: jlong,
    slot: JByteArray<'_>,
    expected: jlong,
    boundary: JByteArray<'_>,
) -> jobject {
    crate::platform_jni::with_java_env(env, |env| {
        let result = wallet::run(|| {
            let slot = fixed(env, &slot)?;
            let boundary = read(
                env,
                &boundary,
                iroha_data_model::sumeragi_finality::MAX_COMMIT_CERTIFICATE_BYTES_V1,
            )?;
            spartan::call(
                handle as u64,
                Action::Epoch {
                    slot,
                    expected: expected as u64,
                    boundary: &boundary,
                },
            )
        });
        reply(env, result)
    })
}
