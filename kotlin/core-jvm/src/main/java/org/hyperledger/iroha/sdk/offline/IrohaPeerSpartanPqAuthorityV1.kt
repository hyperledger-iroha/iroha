// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.offline

import java.security.MessageDigest
import org.hyperledger.iroha.sdk.crypto.MlDsaPublicKeyAdmission

/**
 * Verifies the issuer's authorization of an exact Spartan credential and ML-DSA-65 device key.
 *
 * Provision all three inputs independently of the peer. The caller must obtain [parameterId]
 * from the installed native program and [issuerKey] and [policyDigest] from current authenticated
 * governance state. That digest must change on authorization changes, rotation and revocation.
 * Replace this snapshot on every such change and refuse operation without current policy.
 * A signature alone cannot establish policy freshness or hardware provenance.
 */
class IrohaPeerSpartanPqAuthorityV1(
    parameterId: ByteArray,
    policyDigest: ByteArray,
    issuerKey: ByteArray,
) {
    private val parameters: ByteArray
    private val policy: ByteArray
    private val issuer: ByteArray

    init {
        require(parameterId.size == 32 && policyDigest.size == 32 &&
            issuerKey.size == MlDsaPublicKeyAdmission.PUBLIC_KEY_LENGTH) {
            "Invalid Spartan parameter, policy or issuer key length"
        }
        parameters = parameterId.copyOf()
        policy = policyDigest.copyOf()
        issuer = issuerKey.copyOf()
        require(parameters.any { it.toInt() != 0 }) { "Missing Spartan parameters" }
        require(policy.any { it.toInt() != 0 }) { "Missing issuer policy" }
        require(MlDsaPublicKeyAdmission.isValid(issuer)) { "Invalid ML-DSA-65 issuer key" }
    }

    /** The externally authenticated native parameter identity for this authorization. */
    fun parameterId(): ByteArray = parameters.copyOf()

    /** The authenticated policy snapshot against which the issuer signed. */
    fun policyDigest(): ByteArray = policy.copyOf()

    /** The independently pinned issuer's raw ML-DSA-65 public key. */
    fun issuerKey(): ByteArray = issuer.copyOf()

    /** Device proof of possession bound to this exact authorization and a fresh issuer challenge. */
    fun possessionDigest(pin: IrohaPeerSpartanPqPinV1, challenge: ByteArray): ByteArray {
        require(challenge.size == 32)
        val nonce = challenge.copyOf()
        require(nonce.any { it.toInt() != 0 })
        return MessageDigest.getInstance("SHA-384").run {
            update(POSSESSION)
            update(nonce)
            digest(authorizationDigest(pin))
        }
    }

    /**
     * Verify the device's response. The issuer must separately validate the original
     * attestation and consume the matching outstanding challenge exactly once.
     * Throws [IllegalArgumentException] on rejection. An issuer service must ship the native
     * bridge: without it every call throws [IllegalStateException] and admits nothing.
     */
    fun verifyPossession(pin: IrohaPeerSpartanPqPinV1, challenge: ByteArray, proof: ByteArray) {
        verifySpartanPqSignatureV1(pin.publicKey(), proof) { possessionDigest(pin, challenge) }
    }

    /**
     * Return the 48 bytes an authorized issuer signs with pure ML-DSA-65 and empty context.
     * Before signing, the issuer must independently verify the current credential, the device's
     * hardware attestation and proof of possession, and its own signing authority under this policy.
     * This function only constructs the digest and never accesses signing material.
     */
    fun authorizationDigest(pin: IrohaPeerSpartanPqPinV1): ByteArray {
        val key = pin.publicKey()
        require(!key.contentEquals(issuer)) { "The issuer cannot authorize its own key as a device" }
        val parts = MessageDigest.getInstance("SHA-384")
        return MessageDigest.getInstance("SHA-384").run {
            update(DOMAIN)
            update(parameters)
            update(policy)
            update(parts.digest(issuer))
            update(parts.digest(pin.credential()))
            digest(parts.digest(key))
        }
    }

    /**
     * Require the issuer's detached signature for this precise binding under the pinned policy.
     * Throws [IllegalArgumentException] on rejection, or [IllegalStateException] without the
     * native bridge. All native monetary checks remain mandatory.
     */
    fun verify(pin: IrohaPeerSpartanPqPinV1, authorization: ByteArray) {
        verifySpartanPqSignatureV1(issuer, authorization) { authorizationDigest(pin) }
    }

    override fun toString() = "IrohaPeerSpartanPqAuthorityV1(originals=[REDACTED])"

    private companion object {
        val POSSESSION = "IROHA-KAGEMUSHA-SPARTAN-PQ-POSSESSION-V1\u0000".toByteArray(Charsets.US_ASCII)
        val DOMAIN = "IROHA-KAGEMUSHA-SPARTAN-PQ-ENROLLMENT-V1\u0000".toByteArray(Charsets.US_ASCII)
    }
}
