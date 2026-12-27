// JNI projections for fail-closed private-settlement response verification.

fn read_java_private_settlement_bytes(
    env: &mut jni::Env<'_>,
    array: &jni::objects::JByteArray<'_>,
    maximum: usize,
) -> Option<Vec<u8>> {
    let length = array.len(env).ok()?;
    if length > maximum {
        return None;
    }
    env.convert_byte_array(array).ok()
}

fn java_private_settlement_status(body: impl FnOnce() -> Option<libc::c_int>) -> jni::sys::jint {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(body))
        .ok()
        .flatten()
        .unwrap_or(ERR_PRIVATE_SETTLEMENT_RESPONSE) as jni::sys::jint
}

fn java_native_private_settlement_committee_proof_response_verify_v1(
    env: &mut jni::Env<'_>,
    response_json: jni::objects::JByteArray<'_>,
    expected_network_id: jni::objects::JByteArray<'_>,
    requested_payload_digest: jni::objects::JByteArray<'_>,
) -> jni::sys::jint {
    let response = read_java_private_settlement_bytes(
        env,
        &response_json,
        CONNECT_NORITO_PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1,
    );
    let network = read_java_private_settlement_bytes(env, &expected_network_id, 32);
    let payload = read_java_private_settlement_bytes(env, &requested_payload_digest, 32);
    java_private_settlement_status(|| {
        let response = response?;
        let network = network?;
        let payload = payload?;
        Some(unsafe {
            connect_norito_private_settlement_committee_proof_response_verify_v1(
                response.as_ptr(),
                response.len() as libc::c_ulong,
                network.as_ptr(),
                network.len() as libc::c_ulong,
                payload.as_ptr(),
                payload.len() as libc::c_ulong,
            )
        })
    })
}

fn java_native_private_settlement_auditor_capsule_response_verify_with_request_v1(
    env: &mut jni::Env<'_>,
    response_json: jni::objects::JByteArray<'_>,
    request_json: jni::objects::JByteArray<'_>,
    expected_network_id: jni::objects::JByteArray<'_>,
    requested_payload_digest: jni::objects::JByteArray<'_>,
    auditor_public_key_utf8: jni::objects::JByteArray<'_>,
) -> jni::sys::jint {
    let response = read_java_private_settlement_bytes(
        env,
        &response_json,
        CONNECT_NORITO_PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1,
    );
    let request = read_java_private_settlement_bytes(
        env,
        &request_json,
        CONNECT_NORITO_PRIVATE_SETTLEMENT_REQUEST_MAX_BYTES_V1,
    );
    let network = read_java_private_settlement_bytes(env, &expected_network_id, 32);
    let payload = read_java_private_settlement_bytes(env, &requested_payload_digest, 32);
    let auditor_key = read_java_private_settlement_bytes(env, &auditor_public_key_utf8, 1024);
    java_private_settlement_status(|| {
        let response = response?;
        let request = request?;
        let network = network?;
        let payload = payload?;
        let auditor_key = auditor_key?;
        Some(unsafe {
            connect_norito_private_settlement_auditor_capsule_response_verify_with_request_v1(
                response.as_ptr(),
                response.len() as libc::c_ulong,
                request.as_ptr(),
                request.len() as libc::c_ulong,
                network.as_ptr(),
                network.len() as libc::c_ulong,
                payload.as_ptr(),
                payload.len() as libc::c_ulong,
                auditor_key.as_ptr().cast(),
                auditor_key.len() as libc::c_ulong,
            )
        })
    })
}

fn java_native_private_settlement_audit_approval_response_verify_v1(
    env: &mut jni::Env<'_>,
    response_json: jni::objects::JByteArray<'_>,
    request_json: jni::objects::JByteArray<'_>,
    expected_network_id: jni::objects::JByteArray<'_>,
    requested_payload_digest: jni::objects::JByteArray<'_>,
    auditor_public_key_utf8: jni::objects::JByteArray<'_>,
) -> jni::sys::jint {
    let response = read_java_private_settlement_bytes(
        env,
        &response_json,
        CONNECT_NORITO_PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1,
    );
    let request = read_java_private_settlement_bytes(
        env,
        &request_json,
        CONNECT_NORITO_PRIVATE_SETTLEMENT_REQUEST_MAX_BYTES_V1,
    );
    let network = read_java_private_settlement_bytes(env, &expected_network_id, 32);
    let payload = read_java_private_settlement_bytes(env, &requested_payload_digest, 32);
    let auditor_key = read_java_private_settlement_bytes(env, &auditor_public_key_utf8, 1024);
    java_private_settlement_status(|| {
        let response = response?;
        let request = request?;
        let network = network?;
        let payload = payload?;
        let auditor_key = auditor_key?;
        Some(unsafe {
            connect_norito_private_settlement_audit_approval_response_verify_v1(
                response.as_ptr(),
                response.len() as libc::c_ulong,
                request.as_ptr(),
                request.len() as libc::c_ulong,
                network.as_ptr(),
                network.len() as libc::c_ulong,
                payload.as_ptr(),
                payload.len() as libc::c_ulong,
                auditor_key.as_ptr().cast(),
                auditor_key.len() as libc::c_ulong,
            )
        })
    })
}

fn java_native_private_settlement_retained_response_v1(
    env: &mut jni::Env<'_>,
    response_json: jni::objects::JByteArray<'_>,
    request_json: jni::objects::JByteArray<'_>,
    expected_network_id: jni::objects::JByteArray<'_>,
    requested_payload_digest: jni::objects::JByteArray<'_>,
    verify: unsafe extern "C" fn(
        *const u8,
        libc::c_ulong,
        *const u8,
        libc::c_ulong,
        *const u8,
        libc::c_ulong,
        *const u8,
        libc::c_ulong,
    ) -> libc::c_int,
) -> jni::sys::jint {
    java_private_settlement_status(|| {
        let response = read_java_private_settlement_bytes(
            env,
            &response_json,
            CONNECT_NORITO_PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1,
        )?;
        let request = read_java_private_settlement_bytes(
            env,
            &request_json,
            CONNECT_NORITO_PRIVATE_SETTLEMENT_RETAINED_REQUEST_MAX_BYTES_V1,
        )?;
        let network = read_java_private_settlement_bytes(env, &expected_network_id, 32)?;
        let payload = read_java_private_settlement_bytes(env, &requested_payload_digest, 32)?;
        Some(unsafe {
            verify(
                response.as_ptr(),
                response.len() as libc::c_ulong,
                request.as_ptr(),
                request.len() as libc::c_ulong,
                network.as_ptr(),
                network.len() as libc::c_ulong,
                payload.as_ptr(),
                payload.len() as libc::c_ulong,
            )
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_hyperledger_iroha_sdk_client_AtomicPrivateSettlementNativeResponseVerifierV1_nativeVerifyRetainedProofResponseV1(
    env: jni::EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    response_json: jni::objects::JByteArray<'_>,
    request_json: jni::objects::JByteArray<'_>,
    expected_network_id: jni::objects::JByteArray<'_>,
    requested_payload_digest: jni::objects::JByteArray<'_>,
) -> jni::sys::jint {
    crate::platform_jni::with_java_env(env, |env| {
        java_native_private_settlement_retained_response_v1(
            env,
            response_json,
            request_json,
            expected_network_id,
            requested_payload_digest,
            connect_norito_private_settlement_retained_proof_response_verify_v1,
        )
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_hyperledger_iroha_sdk_client_AtomicPrivateSettlementNativeResponseVerifierV1_nativeVerifyRetainedCapsuleResponseV1(
    env: jni::EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    response_json: jni::objects::JByteArray<'_>,
    request_json: jni::objects::JByteArray<'_>,
    expected_network_id: jni::objects::JByteArray<'_>,
    requested_payload_digest: jni::objects::JByteArray<'_>,
) -> jni::sys::jint {
    crate::platform_jni::with_java_env(env, |env| {
        java_native_private_settlement_retained_response_v1(
            env,
            response_json,
            request_json,
            expected_network_id,
            requested_payload_digest,
            connect_norito_private_settlement_retained_capsule_response_verify_v1,
        )
    })
}

/// Compare the caller's expected approval-signature domain with the one the C
/// export reports; 0 means the bytes are identical.
fn java_native_private_settlement_audit_approval_signature_domain_matches_v1(
    env: &mut jni::Env<'_>,
    expected_domain: jni::objects::JByteArray<'_>,
) -> jni::sys::jint {
    const DOMAIN_CAPACITY: usize = 256;
    let expected = read_java_private_settlement_bytes(env, &expected_domain, DOMAIN_CAPACITY);
    java_private_settlement_status(|| {
        let expected = expected?;
        let mut reported = [0_u8; DOMAIN_CAPACITY];
        let length = unsafe {
            connect_norito_private_settlement_audit_approval_signature_domain_v1(
                reported.as_mut_ptr(),
                reported.len() as libc::c_ulong,
            )
        };
        let reported = reported.get(..usize::try_from(length).ok()?)?;
        Some(if reported == expected.as_slice() {
            0
        } else {
            ERR_PRIVATE_SETTLEMENT_RESPONSE
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_hyperledger_iroha_sdk_client_AtomicPrivateSettlementNativeResponseVerifierV1_nativeAuditApprovalSignatureDomainMatchesV1(
    env: jni::EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    expected_domain: jni::objects::JByteArray<'_>,
) -> jni::sys::jint {
    crate::platform_jni::with_java_env(env, |env| {
        java_native_private_settlement_audit_approval_signature_domain_matches_v1(
            env,
            expected_domain,
        )
    })
}
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_hyperledger_iroha_sdk_client_AtomicPrivateSettlementNativeResponseVerifierV1_nativeBridgeAbiVersion(
    _env: jni::EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
) -> jni::sys::jint {
    CONNECT_NORITO_BRIDGE_ABI_VERSION as jni::sys::jint
}
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_hyperledger_iroha_sdk_client_AtomicPrivateSettlementNativeResponseVerifierV1_nativeVerifyCommitteeProofResponseV1(
    env: jni::EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    response_json: jni::objects::JByteArray<'_>,
    expected_network_id: jni::objects::JByteArray<'_>,
    requested_payload_digest: jni::objects::JByteArray<'_>,
) -> jni::sys::jint {
    crate::platform_jni::with_java_env(env, |env| {
        java_native_private_settlement_committee_proof_response_verify_v1(
            env,
            response_json,
            expected_network_id,
            requested_payload_digest,
        )
    })
}
#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_hyperledger_iroha_sdk_client_AtomicPrivateSettlementNativeResponseVerifierV1_nativeVerifyAuditorCapsuleResponseWithRequestV1(
    env: jni::EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    response_json: jni::objects::JByteArray<'_>,
    request_json: jni::objects::JByteArray<'_>,
    expected_network_id: jni::objects::JByteArray<'_>,
    requested_payload_digest: jni::objects::JByteArray<'_>,
    auditor_public_key_utf8: jni::objects::JByteArray<'_>,
) -> jni::sys::jint {
    crate::platform_jni::with_java_env(env, |env| {
        java_native_private_settlement_auditor_capsule_response_verify_with_request_v1(
            env,
            response_json,
            request_json,
            expected_network_id,
            requested_payload_digest,
            auditor_public_key_utf8,
        )
    })
}
#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub unsafe extern "system" fn Java_org_hyperledger_iroha_sdk_client_AtomicPrivateSettlementNativeResponseVerifierV1_nativeVerifyAuditApprovalResponseV1(
    env: jni::EnvUnowned<'_>,
    _class: jni::objects::JClass<'_>,
    response_json: jni::objects::JByteArray<'_>,
    request_json: jni::objects::JByteArray<'_>,
    expected_network_id: jni::objects::JByteArray<'_>,
    requested_payload_digest: jni::objects::JByteArray<'_>,
    auditor_public_key_utf8: jni::objects::JByteArray<'_>,
) -> jni::sys::jint {
    crate::platform_jni::with_java_env(env, |env| {
        java_native_private_settlement_audit_approval_response_verify_v1(
            env,
            response_json,
            request_json,
            expected_network_id,
            requested_payload_digest,
            auditor_public_key_utf8,
        )
    })
}
