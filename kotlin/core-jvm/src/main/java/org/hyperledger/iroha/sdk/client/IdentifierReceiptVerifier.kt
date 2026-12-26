package org.hyperledger.iroha.sdk.client

import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.hyperledger.iroha.sdk.crypto.SignatureAdmission
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm

/** Checks the ML-DSA-87 resolver signature under an independently selected active policy. */
object IdentifierReceiptVerifier {
    @JvmStatic
    fun verifyResolverSignature(receipt: IdentifierResolutionReceipt, policy: IdentifierPolicySummary, intendedNetworkId: NetworkId): Boolean {
        require(receipt.payload.networkId == intendedNetworkId) { "receipt network differs from the independently intended network" }
        requireExactPolicyId(policy.policyId)
        require(receipt.policyId == policy.policyId) {
            "receipt policyId does not match the supplied policy"
        }
        require(receipt.attestation.kind == "signed") {
            "only signed identifier receipt attestations can be verified with a resolver public key"
        }
        val payload = receipt.payload
        val message = resolutionMessage(payload)
        val signature = hexToBytes(
            requireNotNull(receipt.attestation.signature) { "signed attestation is missing signature" },
            "attestation.signature",
        )
        if (!policy.active || policy.backend != IdentifierOwnerInputV1.BACKEND ||
            payload.execution.backend != policy.backend || payload.execution.verificationMode != "signed" ||
            payload.execution.programId != policy.programId || payload.opening.payload.programId != policy.programId
        ) return false
        val resolver = IdentifierOwnerInputV1.resolverKey(policy) ?: return false
        return verify(resolver, message, signature)
    }

    internal fun verifyExecutionResolverSignature(response: RamLfeExecuteResponse, policy: RamLfeProgramPolicySummary): Boolean {
        require(policy.active && policy.programId == response.programId && policy.backend == IdentifierOwnerInputV1.BACKEND && policy.verificationMode == "signed") { "Execute receipt differs from the independently selected current program policy" }
        val signature = hexToBytes(
            IdentifierOwnerInputV1.rawSignature(requireNotNull(response.attestation.signature), "attestation.signature"),
            "attestation.signature",
        )
        val resolver = IdentifierOwnerInputV1.attestationKey(policy.resolverPublicKey) ?: return false
        if (IdentifierOwnerInputV1.attestationKey(policy.outputOpeningPublicKey) == null) return false
        return verify(resolver, executionMessage(response.execution), signature)
    }

    // Match RamLfeAttestationPayload. Pure ML-DSA signs the complete bare Norito frame
    // with a statement-specific domain and a NUL separator, using an empty FIPS context.
    internal fun executionMessage(payload: IdentifierResolutionExecutionPayload): ByteArray =
        "iroha.ram_lfe.execution.v1\u0000".toByteArray(Charsets.US_ASCII) +
            IdentifierReceiptCanonicalEncoder.encodeExecution(payload)

    internal fun resolutionMessage(payload: IdentifierResolutionPayload): ByteArray =
        "iroha.identifier.resolution.v1\u0000".toByteArray(Charsets.US_ASCII) +
            IdentifierReceiptCanonicalEncoder.encodePayload(payload)

    private fun requireExactPolicyId(literal: String): String {
        require(literal.isNotBlank()) { "policy.policy_id must not be empty" }
        require(literal.trim() == literal) { "policy.policy_id must not contain surrounding whitespace" }
        return literal
    }

    private fun verify(publicKey: ByteArray, message: ByteArray, signature: ByteArray): Boolean {
        val algorithm = SigningAlgorithm.ML_DSA_87
        if (!SignatureAdmission.isValid(algorithm, signature) || !NativeSignerBridge.isNativeAvailable()) return false
        return try {
            NativeSignerBridge.verifyDetached(algorithm, publicKey, message, signature)
        } catch (_: RuntimeException) {
            false
        }
    }

    private fun hexToBytes(hex: String, field: String): ByteArray {
        // Model Signature JSON and the shared Rust receipt vectors use uppercase
        // hex. Owner execution carriers retain their separate lowercase grammar.
        require(hex.isNotEmpty() &&
            hex.length <= 2 * SignatureAdmission.ML_DSA_87_SIGNATURE_LENGTH &&
            hex.length % 2 == 0 &&
            hex.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }) {
            "$field must be exact signature hex"
        }
        return ByteArray(hex.length / 2) { index -> hex.substring(index * 2, index * 2 + 2).toInt(16).toByte() }
    }
}
