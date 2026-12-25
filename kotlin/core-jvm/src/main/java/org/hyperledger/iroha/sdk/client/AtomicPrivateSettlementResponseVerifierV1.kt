// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.client

import java.nio.charset.StandardCharsets

/**
 * Cryptographically verifies restricted atomic-private-settlement Torii responses.
 *
 * Implementations must validate the exact response bytes received from Torii. The approval
 * and retained-leg verifiers additionally receive the exact request bytes sent to Torii. A verifier reports
 * rejection by throwing; callers never treat a missing verifier or a verifier failure as a
 * successful restricted response.
 */
interface AtomicPrivateSettlementResponseVerifierV1 {
    /** Fail unless this verifier can perform production-strength verification now. */
    fun requireAvailable()

    /** Fail before requesting retained leg material when its verification is unavailable. */
    fun requireRetainedReadsAvailable() = requireAvailable()

    /** Verify a committee proof against the configured network and requested payload digest. */
    fun verifyCommitteeProofResponse(
        responseJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    )

    /** Verify the retained proof and encrypted capsule digest against the exact signed request. */
    fun verifyRetainedProofResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    )

    /** Verify the retained encrypted capsule and access policy against the exact signed request. */
    fun verifyRetainedCapsuleResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    )

    /** Verify an auditor capsule against the exact governed auditor signing key. */
    fun verifyAuditorCapsuleResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
        auditorPublicKey: String,
    )

    /** Verify an approval acknowledgement against its exact request and auditor signing key. */
    fun verifyAuditApprovalResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
        auditorPublicKey: String,
    )
}

/**
 * Production JNI-backed restricted-response verifier.
 *
 * The native bridge performs typed Norito JSON decoding, digest recomputation, authority-roster
 * checks (with proofs of possession for BLS-Normal rosters), verification of the responder's
 * signature in its committee's suite (BLS-Normal or ML-DSA-65), auditor-key binding, and approval
 * signature verification. Missing native code, an ABI mismatch, or any nonzero native status
 * fails closed.
 */
object AtomicPrivateSettlementNativeResponseVerifierV1 :
    AtomicPrivateSettlementResponseVerifierV1 {
    private const val LIBRARY_NAME = "connect_norito_bridge"
    private const val REQUIRED_BRIDGE_ABI_VERSION = 34
    private const val HASH_BYTES = 32
    private const val RESPONSE_MAX_BYTES = 32 * 1024 * 1024
    private const val APPROVAL_REQUEST_MAX_BYTES = 1024 * 1024
    private const val PUBLIC_KEY_MAX_BYTES = 1024
    private const val PRIVATE_SETTLEMENT_REJECTED_STATUS = -507

    /**
     * Purpose domain that begins every approval signing preimage. A bridge built before approvals
     * carried it verified a bare body hash and has no domain export, so it is refused.
     *
     * TODO: rebuild and pin the Android and JVM `connect_norito_bridge` JNI libraries from this
     * source; artifacts built before the domain export fail [requireAvailable].
     */
    private val AUDIT_APPROVAL_SIGNATURE_DOMAIN: ByteArray =
        "iroha:nexus:private-settlement:audit-approval-signature:v1\u0000"
            .toByteArray(StandardCharsets.US_ASCII)

    private val nativeLoadResult: Result<Unit> by lazy {
        runCatching {
            System.loadLibrary(LIBRARY_NAME)
            check(nativeBridgeAbiVersion() == REQUIRED_BRIDGE_ABI_VERSION) {
                "native private settlement response verifier ABI mismatch"
            }
            val invalid = ByteArray(0)
            check(
                nativeVerifyCommitteeProofResponseV1(
                    invalid,
                    invalid,
                    invalid,
                ) == PRIVATE_SETTLEMENT_REJECTED_STATUS &&
                    nativeVerifyAuditorCapsuleResponseWithRequestV1(
                        invalid,
                        invalid,
                        invalid,
                        invalid,
                        invalid,
                    ) == PRIVATE_SETTLEMENT_REJECTED_STATUS &&
                    nativeVerifyAuditApprovalResponseV1(
                        invalid,
                        invalid,
                        invalid,
                        invalid,
                        invalid,
                    ) == PRIVATE_SETTLEMENT_REJECTED_STATUS,
            ) { "native private settlement response verifier rejected its linkage probe" }
            val expectedDomain = AUDIT_APPROVAL_SIGNATURE_DOMAIN.copyOf()
            check(
                nativeAuditApprovalSignatureDomainMatchesV1(expectedDomain) == 0 &&
                    nativeAuditApprovalSignatureDomainMatchesV1(ByteArray(1)) ==
                    PRIVATE_SETTLEMENT_REJECTED_STATUS,
            ) { "native private settlement approval verifier uses another signature domain" }
        }
    }

    private val retainedMethods: Result<Unit> by lazy {
        runCatching {
            requireAvailable()
            val invalid = ByteArray(0)
            check(
                nativeVerifyRetainedProofResponseV1(invalid, invalid, invalid, invalid) ==
                    PRIVATE_SETTLEMENT_REJECTED_STATUS &&
                    nativeVerifyRetainedCapsuleResponseV1(invalid, invalid, invalid, invalid) ==
                    PRIVATE_SETTLEMENT_REJECTED_STATUS,
            ) { "native retained private settlement verifier rejected its linkage probe" }
        }
    }

    override fun requireRetainedReadsAvailable() {
        retainedMethods.getOrElse { failure ->
            throw IllegalStateException("native retained private settlement verifier is unavailable", failure)
        }
    }

    override fun requireAvailable() {
        nativeLoadResult.getOrElse { failure ->
            throw IllegalStateException(
                "native private settlement response verifier is unavailable",
                failure,
            )
        }
    }

    override fun verifyCommitteeProofResponse(
        responseJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ) {
        requireCommonInputs(responseJson, expectedNetworkId, requestedPayloadDigest)
        invokeRequiredNative("nativeVerifyCommitteeProofResponseV1") {
            nativeVerifyCommitteeProofResponseV1(
                responseJson.copyOf(),
                expectedNetworkId.copyOf(),
                requestedPayloadDigest.copyOf(),
            )
        }
    }

    override fun verifyRetainedProofResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ) {
        requireCommonInputs(responseJson, expectedNetworkId, requestedPayloadDigest)
        require(requestJson.isNotEmpty() && requestJson.size <= AtomicPrivateSettlementOperationV1.RETAINED_PROOF.maximumRequestBytes) {
            "private settlement retained request is outside the native verification bound"
        }
        invokeRequiredNative("nativeVerifyRetainedProofResponseV1") {
            nativeVerifyRetainedProofResponseV1(
                responseJson.copyOf(),
                requestJson.copyOf(),
                expectedNetworkId.copyOf(),
                requestedPayloadDigest.copyOf(),
            )
        }
    }

    override fun verifyRetainedCapsuleResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ) {
        requireCommonInputs(responseJson, expectedNetworkId, requestedPayloadDigest)
        require(requestJson.isNotEmpty() && requestJson.size <= AtomicPrivateSettlementOperationV1.RETAINED_CAPSULE.maximumRequestBytes) {
            "private settlement retained request is outside the native verification bound"
        }
        invokeRequiredNative("nativeVerifyRetainedCapsuleResponseV1") {
            nativeVerifyRetainedCapsuleResponseV1(
                responseJson.copyOf(),
                requestJson.copyOf(),
                expectedNetworkId.copyOf(),
                requestedPayloadDigest.copyOf(),
            )
        }
    }

    override fun verifyAuditorCapsuleResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
        auditorPublicKey: String,
    ) {
        requireCommonInputs(responseJson, expectedNetworkId, requestedPayloadDigest)
        require(requestJson.isNotEmpty() && requestJson.size <= APPROVAL_REQUEST_MAX_BYTES) {
            "private settlement auditor capsule request is outside the native verification bound"
        }
        val auditorKeyUtf8 = requireAuditorPublicKey(auditorPublicKey)
        invokeRequiredNative("nativeVerifyAuditorCapsuleResponseWithRequestV1") {
            nativeVerifyAuditorCapsuleResponseWithRequestV1(
                responseJson.copyOf(),
                requestJson.copyOf(),
                expectedNetworkId.copyOf(),
                requestedPayloadDigest.copyOf(),
                auditorKeyUtf8,
            )
        }
    }

    override fun verifyAuditApprovalResponse(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
        auditorPublicKey: String,
    ) {
        requireCommonInputs(responseJson, expectedNetworkId, requestedPayloadDigest)
        require(requestJson.isNotEmpty() && requestJson.size <= APPROVAL_REQUEST_MAX_BYTES) {
            "private settlement approval request is outside the native verification bound"
        }
        val auditorKeyUtf8 = requireAuditorPublicKey(auditorPublicKey)
        invokeRequiredNative("nativeVerifyAuditApprovalResponseV1") {
            nativeVerifyAuditApprovalResponseV1(
                responseJson.copyOf(),
                requestJson.copyOf(),
                expectedNetworkId.copyOf(),
                requestedPayloadDigest.copyOf(),
                auditorKeyUtf8,
            )
        }
    }

    private fun requireCommonInputs(
        responseJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ) {
        require(responseJson.isNotEmpty() && responseJson.size <= RESPONSE_MAX_BYTES) {
            "private settlement response is outside the native verification bound"
        }
        require(expectedNetworkId.size == HASH_BYTES) {
            "private settlement network identity must contain exactly $HASH_BYTES bytes"
        }
        require(requestedPayloadDigest.size == HASH_BYTES) {
            "private settlement payload digest must contain exactly $HASH_BYTES bytes"
        }
    }

    private fun requireAuditorPublicKey(value: String): ByteArray {
        require(value.isNotEmpty() && value == value.trim()) {
            "private settlement auditor public key must be exact and non-empty"
        }
        require(value.all { it.code in 0x21..0x7e }) {
            "private settlement auditor public key must be printable ASCII"
        }
        val utf8 = value.toByteArray(StandardCharsets.UTF_8)
        require(utf8.size <= PUBLIC_KEY_MAX_BYTES) {
            "private settlement auditor public key exceeds the native verification bound"
        }
        return utf8
    }

    private fun invokeRequiredNative(method: String, invocation: () -> Int) {
        requireAvailable()
        val status = try {
            invocation()
        } catch (failure: UnsatisfiedLinkError) {
            throw IllegalStateException(
                "native private settlement response verifier is unavailable: " +
                    "required ABI-34 method $method is missing",
                failure,
            )
        }
        check(status == 0) { "native private settlement response verification rejected" }
    }

    @JvmStatic
    private external fun nativeBridgeAbiVersion(): Int

    @JvmStatic
    private external fun nativeAuditApprovalSignatureDomainMatchesV1(expectedDomain: ByteArray): Int

    @JvmStatic
    private external fun nativeVerifyCommitteeProofResponseV1(
        responseJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ): Int

    @JvmStatic
    private external fun nativeVerifyRetainedProofResponseV1(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ): Int

    @JvmStatic
    private external fun nativeVerifyRetainedCapsuleResponseV1(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
    ): Int

    @JvmStatic
    private external fun nativeVerifyAuditorCapsuleResponseWithRequestV1(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
        auditorPublicKeyUtf8: ByteArray,
    ): Int

    @JvmStatic
    private external fun nativeVerifyAuditApprovalResponseV1(
        responseJson: ByteArray,
        requestJson: ByteArray,
        expectedNetworkId: ByteArray,
        requestedPayloadDigest: ByteArray,
        auditorPublicKeyUtf8: ByteArray,
    ): Int
}
