package org.hyperledger.iroha.sdk.crypto

import java.nio.charset.StandardCharsets
import org.hyperledger.iroha.sdk.address.AccountIdCommitment
import org.hyperledger.iroha.sdk.client.JsonEncoder
import org.hyperledger.iroha.sdk.core.model.FeePaymentIntent
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.instructions.RegisterZkAssetInstruction

/** Thin JVM/JNI wrapper around `connect_norito_bridge` signing helpers. */
class NativeSignerBridge private constructor() {
    companion object {
        private const val LIBRARY_NAME = "connect_norito_bridge"
        const val REQUIRED_BRIDGE_ABI_VERSION: Int = 34
        const val REQUIRED_NATIVE_SIGNER_CONTRACT_REVISION: Int = 7
        private const val HASH_BYTES = 32

        /** Rust's `MAX_PUBLIC_KEY_PAYLOAD_BYTES`: the largest key the admission export reads. */
        internal const val MAX_ACCOUNT_PUBLIC_KEY_BYTES = 8_258

        /** Largest canonical `MultisigPolicy` frame the read-permission exports accept. */
        const val ACCOUNT_READ_PERMISSION_POLICY_MAX_BYTES: Int = 4_096
        private val nativeAvailable: Boolean = loadLibrary()

        @JvmStatic
        fun isNativeAvailable(): Boolean = nativeAvailable

        /** Decode and review the exact native bytes; never trust a server-supplied digest alone. */
        @JvmStatic
        fun inspectDetachedTransactionScaffold(scaffold: ByteArray): org.hyperledger.iroha.sdk.tx.DetachedTransactionInspection {
            require(scaffold.isNotEmpty() && scaffold.size <= org.hyperledger.iroha.sdk.tx.DetachedTransactionInspection.MAX_BYTES) {
                "Transaction scaffold exceeds the native inspection bound"
            }
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            val output = checkNotNull(nativeInspectDetachedTransactionScaffold(scaffold.copyOf())) {
                "Native transaction inspection returned no review"
            }
            return org.hyperledger.iroha.sdk.tx.DetachedTransactionInspection.fromNativeJSON(output)
        }

        @JvmStatic private external fun nativeInspectDetachedTransactionScaffold(scaffold: ByteArray): ByteArray?

        /** Verify the retained Ed25519 signature and finalize this exact scaffold without signing. */
        @JvmStatic
        fun finalizeDetachedTransactionScaffold(
            scaffold: ByteArray,
            publicKey: ByteArray,
            signature: ByteArray,
        ): org.hyperledger.iroha.sdk.tx.DetachedTransactionFinalization {
            require(scaffold.isNotEmpty() && scaffold.size <= org.hyperledger.iroha.sdk.tx.DetachedTransactionInspection.MAX_BYTES) {
                "Transaction scaffold exceeds the native finalization bound"
            }
            require(publicKey.size == 32) { "Detached finalization requires a 32-byte Ed25519 public key" }
            require(signature.size == 64) { "Detached finalization requires a 64-byte Ed25519 signature" }
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            val result = checkNotNull(nativeFinalizeDetachedTransactionScaffold(
                scaffold.copyOf(), publicKey.copyOf(), signature.copyOf(),
            )) { "Native transaction finalization returned no result" }
            check(result.size == 2) { "Native transaction finalization returned an invalid result" }
            return org.hyperledger.iroha.sdk.tx.DetachedTransactionFinalization.fromNative(
                checkNotNull(result[0]) { "Native transaction finalization returned no signed wire" },
                checkNotNull(result[1]) { "Native transaction finalization returned no metadata" },
            )
        }

        @JvmStatic private external fun nativeFinalizeDetachedTransactionScaffold(
            scaffold: ByteArray, publicKey: ByteArray, signature: ByteArray,
        ): Array<ByteArray?>?

        /** Admit the fixed-width account commitment through the ABI-34 Rust owner. */
        @JvmStatic
        internal fun validateAccountAddressCanonical(canonical: ByteArray) {
            require(canonical.size == AccountIdCommitment.ID_LENGTH) { "canonical address must be exactly 50 bytes" }
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            val owned = canonical.copyOf()
            val admitted = checkNotNull(nativeValidateAccountAddressCanonical(owned)) {
                "native account validation returned null"
            }
            check(admitted.contentEquals(owned)) { "native account validation changed canonical bytes" }
        }

        /**
         * Admit one account controller key through the Rust owner (`CurveId::admit_public_key`)
         * without building an account (`specs/account_id_commitment.md` section 6.7). Refusals
         * surface as the address error the key would give inside an account.
         */
        @JvmStatic
        internal fun admitAccountPublicKey(curveId: Int, publicKey: ByteArray) {
            require(publicKey.size in 1..MAX_ACCOUNT_PUBLIC_KEY_BYTES) {
                "account public key exceeds the JNI input bound"
            }
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            val owned = publicKey.copyOf()
            val admitted = checkNotNull(nativeAdmitAccountPublicKey(curveId, owned)) {
                "native account public key admission returned null"
            }
            check(admitted.contentEquals(owned)) { "native account public key admission changed the key bytes" }
        }

        // Connect owns the output arrays so it can clear secret scratch space on every exit.
        // An older library can report the same ABI while lacking these newly named exports.
        private inline fun connectOperation(call: () -> Boolean): Boolean {
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            return try {
                call()
            } catch (ex: UnsatisfiedLinkError) {
                throw IllegalStateException("Native Connect ML-KEM-768 support is unavailable", ex)
            }
        }

        internal fun connectMlKemKeyPair(publicKey: ByteArray, privateKey: ByteArray): Boolean =
            connectOperation { nativeConnectMlKemKeyPair(publicKey, privateKey) }

        internal fun validateConnectAppPublicKey(publicKey: ByteArray): Boolean =
            connectOperation { nativeValidateConnectAppPublicKey(publicKey) }

        internal fun connectMlKemEncapsulate(
            publicKey: ByteArray, sessionId: ByteArray, ciphertext: ByteArray,
            appToWallet: ByteArray, walletToApp: ByteArray,
        ): Boolean = connectOperation {
            nativeConnectMlKemEncapsulate(publicKey, sessionId, ciphertext, appToWallet, walletToApp)
        }

        internal fun connectMlKemDecapsulate(
            privateKey: ByteArray, ciphertext: ByteArray, sessionId: ByteArray,
            appToWallet: ByteArray, walletToApp: ByteArray,
        ): Boolean = connectOperation {
            nativeConnectMlKemDecapsulate(privateKey, ciphertext, sessionId, appToWallet, walletToApp)
        }

        /** Native occurrence identity; the instruction commitment remains separate. */
        @JvmStatic
        fun deriveMultisigProposalId(networkId: NetworkId, accountId: String, proposalNonce: String): String {
            require(Regex("[0-9a-f]{64}").matches(proposalNonce) && proposalNonce.any { it != '0' }) { "proposalNonce must be nonzero canonical 32-byte hex" }
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            val input = JsonEncoder.encode(linkedMapOf("network_id" to networkId.toString(), "account_id" to accountId, "proposal_nonce" to proposalNonce)).toByteArray(StandardCharsets.UTF_8)
            require(input.size <= 4096) { "Multisig occurrence input exceeds bound" }
            val output = checkNotNull(nativeDeriveMultisigProposalId(input)) { "Native multisig occurrence returned no identity" }
            val literal = String(output, StandardCharsets.UTF_8)
            check(Regex("[0-9a-f]{64}").matches(literal) && literal.any { it != '0' }) { "Invalid native multisig occurrence identity" }
            return literal
        }
        @JvmStatic private external fun nativeDeriveMultisigProposalId(input: ByteArray): ByteArray?

        @JvmStatic
        fun publicKeyFromPrivate(algorithm: SigningAlgorithm, privateKey: ByteArray): ByteArray {
            require(privateKey.isNotEmpty()) { "privateKey must not be empty" }
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            return checkNotNull(
                nativePublicKeyFromPrivate(algorithm.bridgeCode, privateKey)
            ) { "nativePublicKeyFromPrivate returned null" }
        }

        @JvmStatic
        fun keypairFromSeed(
            algorithm: SigningAlgorithm,
            seed: ByteArray,
        ): Pair<ByteArray, ByteArray> {
            require(seed.isNotEmpty()) { "seed must not be empty" }
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            val pair = checkNotNull(
                nativeKeypairFromSeed(algorithm.bridgeCode, seed)
            ) { "nativeKeypairFromSeed returned null" }
            require(pair.size == 2) { "nativeKeypairFromSeed must return private/public bytes" }
            val privateKey = pair[0] ?: ByteArray(0)
            val publicKey = pair[1] ?: ByteArray(0)
            require(privateKey.isNotEmpty()) { "nativeKeypairFromSeed returned empty private key" }
            require(publicKey.isNotEmpty()) { "nativeKeypairFromSeed returned empty public key" }
            return privateKey to publicKey
        }

        @JvmStatic
        fun signDetached(
            algorithm: SigningAlgorithm,
            privateKey: ByteArray,
            message: ByteArray,
        ): ByteArray {
            require(privateKey.isNotEmpty()) { "privateKey must not be empty" }
            require(message.isNotEmpty()) { "message must not be empty" }
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            return checkNotNull(
                nativeSignDetached(algorithm.bridgeCode, privateKey, message)
            ) { "nativeSignDetached returned null" }
        }

        @JvmStatic
        fun verifyDetached(
            algorithm: SigningAlgorithm,
            publicKey: ByteArray,
            message: ByteArray,
            signature: ByteArray,
        ): Boolean {
            require(publicKey.isNotEmpty()) { "publicKey must not be empty" }
            require(message.isNotEmpty()) { "message must not be empty" }
            require(signature.isNotEmpty()) { "signature must not be empty" }
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            return nativeVerifyDetached(algorithm.bridgeCode, publicKey, message, signature)
        }

        /**
         * Prehash of the sole native CanReadAccountData change signed by a 1-of-1 wallet.
         * [authorityPolicy] is the authority's `MultisigPolicy` as one canonical Norito frame
         * (at most [ACCOUNT_READ_PERMISSION_POLICY_MAX_BYTES]); Rust binds it to [authority]
         * before anything is hashed or signed (`specs/account_id_commitment.md` section 6.7).
         */
        @JvmStatic
        fun accountReadPermissionMultisigPayloadHash(
            networkId: NetworkId,
            authority: String,
            authorityPolicy: ByteArray,
            reportingAccount: String,
            change: Int,
            creationTimeMs: Long,
            feePaymentJson: ByteArray,
        ): ByteArray {
            require(change == 1 || change == 2) { "change must be grant (1) or revoke (2)" }
            requireCreationTime(creationTimeMs)
            requireAuthorityPolicy(authorityPolicy)
            require(feePaymentJson.isNotEmpty()) { "Explicit fee payment is required" }
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            val hash = checkNotNull(nativeAccountReadPermissionMultisigPayloadHash(
                textBytes(networkId.literal, "networkId"), textBytes(authority, "authority"),
                authorityPolicy.copyOf(),
                textBytes(reportingAccount, "reportingAccount"), change, creationTimeMs,
                feePaymentJson.copyOf(),
            )) { "native account permission prehash returned null" }
            require(hash.size == HASH_BYTES) { "native account permission prehash has invalid size" }
            return hash
        }

        /**
         * Finalize the same one-instruction transaction from an external Ed25519 prehash signature
         * by member 0 of [authorityPolicy] (see [accountReadPermissionMultisigPayloadHash]).
         */
        @JvmStatic
        fun finalizeAccountReadPermissionMultisig(
            networkId: NetworkId,
            authority: String,
            authorityPolicy: ByteArray,
            reportingAccount: String,
            change: Int,
            creationTimeMs: Long,
            feePaymentJson: ByteArray,
            signature: ByteArray,
        ): NativeSignedTransaction {
            require(change == 1 || change == 2) { "change must be grant (1) or revoke (2)" }
            requireCreationTime(creationTimeMs)
            requireAuthorityPolicy(authorityPolicy)
            require(signature.size == 64) { "signature must be 64-byte Ed25519" }
            require(feePaymentJson.isNotEmpty()) { "Explicit fee payment is required" }
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            return requireNativeSignedOutput(nativeFinalizeAccountReadPermissionMultisig(
                textBytes(networkId.literal, "networkId"), textBytes(authority, "authority"),
                authorityPolicy.copyOf(),
                textBytes(reportingAccount, "reportingAccount"), change, creationTimeMs,
                feePaymentJson.copyOf(),
                signature.copyOf(),
            ), "finalizeAccountReadPermissionMultisig")
        }

        @JvmStatic
        fun encodeRegisterZkAssetSignedTransaction(
            algorithm: SigningAlgorithm,
            networkId: NetworkId,
            chainDiscriminant: Int,
            authority: String?,
            creationTimeMs: Long,
            ttlMs: Long? = null,
            instruction: RegisterZkAssetInstruction?,
            privateKey: ByteArray?,
            feePayment: FeePaymentIntent,
        ): NativeSignedTransaction {
            requireCreationTime(creationTimeMs)
            val validatedChainDiscriminant = requireChainDiscriminant(chainDiscriminant)
            val selected = requireNotNull(instruction) { "instruction must be provided" }
            val key = requirePrivateKey(privateKey)
            val feePaymentJson = feePaymentJson(feePayment)
            val networkIdBytes = networkId.bytes()
            val authorityBytes = textBytes(authority, "authority")
            val assetBytes = textBytes(selected.asset, "asset")
            val unshieldBytes = optionalTextBytes(selected.unshieldVerifyingKey)
            val ttl = ttlValue(ttlMs)
            val hasTtl = ttlPresent(ttlMs)
            check(nativeAvailable) { "$LIBRARY_NAME is not available in this runtime" }
            return requireNativeSignedOutput(
                nativeEncodeRegisterZkAssetSignedTransaction(
                    algorithm.bridgeCode,
                    networkIdBytes,
                    validatedChainDiscriminant,
                    authorityBytes,
                    creationTimeMs,
                    ttl,
                    hasTtl,
                    assetBytes,
                    unshieldBytes,
                    selected.unshieldVerifyingKey != null,
                    key,
                    feePaymentJson,
                ),
                "encodeRegisterZkAssetSignedTransaction",
            )
        }

        private fun loadLibrary(): Boolean =
            try {
                System.loadLibrary(LIBRARY_NAME)
                nativeBridgeAbiVersion() == REQUIRED_BRIDGE_ABI_VERSION &&
                    nativeSignerContractRevision() == REQUIRED_NATIVE_SIGNER_CONTRACT_REVISION
            } catch (_: UnsatisfiedLinkError) {
                false
            } catch (_: SecurityException) {
                false
            }

        private fun requireNativeSignedOutput(
            output: Array<ByteArray?>?,
            context: String,
        ): NativeSignedTransaction {
            require(output != null && output.size == 2) { "$context returned invalid output" }
            val versioned = output[0]
            val hash = output[1]
            require(versioned != null && versioned.isNotEmpty()) { "$context returned empty transaction bytes" }
            require(hash != null && hash.size == HASH_BYTES) { "$context returned invalid hash bytes" }
            return NativeSignedTransaction(versioned, hash)
        }

        private fun textBytes(value: String?, name: String): ByteArray {
            require(value != null) { "$name must be provided" }
            require(value.isNotBlank()) { "$name must not be blank" }
            require(value.trim() == value) { "$name must not contain surrounding whitespace" }
            require(value.indexOf('\u0000') < 0) { "$name must not contain NUL" }
            return value.toByteArray(StandardCharsets.UTF_8)
        }

        private fun optionalTextBytes(value: String?): ByteArray =
            value?.toByteArray(StandardCharsets.UTF_8) ?: ByteArray(0)

        private fun feePaymentJson(value: FeePaymentIntent): ByteArray =
            JsonEncoder.encode(value.toJsonMap()).toByteArray(StandardCharsets.UTF_8)

        private fun requireCreationTime(creationTimeMs: Long) {
            require(creationTimeMs >= 0) { "creationTimeMs must be non-negative" }
        }

        private fun requireAuthorityPolicy(authorityPolicy: ByteArray) {
            require(authorityPolicy.size in 1..ACCOUNT_READ_PERMISSION_POLICY_MAX_BYTES) {
                "authorityPolicy must be one canonical MultisigPolicy frame of at most " +
                    "$ACCOUNT_READ_PERMISSION_POLICY_MAX_BYTES bytes"
            }
        }

        private fun ttlValue(ttlMs: Long?): Long {
            if (ttlMs == null) return 0L
            require(ttlMs > 0) { "ttlMs must be positive when provided" }
            return ttlMs
        }

        private fun ttlPresent(ttlMs: Long?): Boolean = ttlMs != null

        private fun requireChainDiscriminant(value: Int): Int {
            require(value in 0..0xffff) { "chainDiscriminant must fit in u16" }
            return value
        }

        private fun requirePrivateKey(privateKey: ByteArray?): ByteArray {
            require(privateKey != null && privateKey.isNotEmpty()) { "privateKey must not be empty" }
            return privateKey.copyOf()
        }

        @JvmStatic
        private external fun nativeBridgeAbiVersion(): Int

        @JvmStatic
        private external fun nativeSignerContractRevision(): Int

        @JvmStatic
        private external fun nativeConnectMlKemKeyPair(publicKey: ByteArray, privateKey: ByteArray): Boolean

        @JvmStatic
        private external fun nativeValidateConnectAppPublicKey(publicKey: ByteArray): Boolean

        @JvmStatic
        private external fun nativeConnectMlKemEncapsulate(
            publicKey: ByteArray, sessionId: ByteArray, ciphertext: ByteArray,
            appToWallet: ByteArray, walletToApp: ByteArray,
        ): Boolean

        @JvmStatic
        private external fun nativeConnectMlKemDecapsulate(
            privateKey: ByteArray, ciphertext: ByteArray, sessionId: ByteArray,
            appToWallet: ByteArray, walletToApp: ByteArray,
        ): Boolean

        @JvmStatic
        private external fun nativeValidateAccountAddressCanonical(canonical: ByteArray): ByteArray?

        @JvmStatic
        private external fun nativePublicKeyFromPrivate(
            algorithmCode: Int,
            privateKey: ByteArray,
        ): ByteArray?

        @JvmStatic
        private external fun nativeKeypairFromSeed(
            algorithmCode: Int,
            seed: ByteArray,
        ): Array<ByteArray?>?

        @JvmStatic
        private external fun nativeSignDetached(
            algorithmCode: Int,
            privateKey: ByteArray,
            message: ByteArray,
        ): ByteArray?

        @JvmStatic
        private external fun nativeVerifyDetached(
            algorithmCode: Int,
            publicKey: ByteArray,
            message: ByteArray,
            signature: ByteArray,
        ): Boolean

        @JvmStatic
        private external fun nativeAdmitAccountPublicKey(curveId: Int, publicKey: ByteArray): ByteArray?

        @JvmStatic
        private external fun nativeAccountReadPermissionMultisigPayloadHash(
            networkId: ByteArray, authority: ByteArray, authorityPolicy: ByteArray, reportingAccount: ByteArray,
            change: Int, creationTimeMs: Long, feePaymentJson: ByteArray,
        ): ByteArray?

        @JvmStatic
        private external fun nativeFinalizeAccountReadPermissionMultisig(
            networkId: ByteArray, authority: ByteArray, authorityPolicy: ByteArray, reportingAccount: ByteArray,
            change: Int, creationTimeMs: Long, feePaymentJson: ByteArray, signature: ByteArray,
        ): Array<ByteArray?>?

        @JvmStatic
        private external fun nativeEncodeRegisterZkAssetSignedTransaction(
            algorithmCode: Int,
            networkId: ByteArray,
            chainDiscriminant: Int,
            authority: ByteArray,
            creationTimeMs: Long,
            ttlMs: Long,
            ttlPresent: Boolean,
            asset: ByteArray,
            unshieldVerifyingKey: ByteArray,
            unshieldVerifyingKeyPresent: Boolean,
            privateKey: ByteArray,
            feePaymentJson: ByteArray,
        ): Array<ByteArray?>?
    }
}

/** Canonical versioned transaction bytes and native transaction hash returned by zk signers. */
class NativeSignedTransaction(
    versionedSignedTransaction: ByteArray,
    transactionHash: ByteArray,
) {
    private val _versionedSignedTransaction = versionedSignedTransaction.copyOf()
    private val _transactionHash = transactionHash.copyOf()

    init {
        require(_versionedSignedTransaction.isNotEmpty()) {
            "versionedSignedTransaction must not be empty"
        }
        require(_transactionHash.size == 32) { "transactionHash must be exactly 32 bytes" }
    }

    val versionedSignedTransaction: ByteArray get() = _versionedSignedTransaction.copyOf()

    val transactionHash: ByteArray get() = _transactionHash.copyOf()

    fun versionedSignedTransactionBytes(): ByteArray = versionedSignedTransaction

    fun transactionHashBytes(): ByteArray = transactionHash
}
