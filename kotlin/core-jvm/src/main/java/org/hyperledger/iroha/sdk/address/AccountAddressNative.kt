package org.hyperledger.iroha.sdk.address

import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge

/** Native admission for commitment IDs and the keys used to construct them. */
internal object AccountAddressNative {
    const val MAX_PUBLIC_KEY_BYTES = 0xffff

    fun requireCanonicalSize(size: Int) {
        if (size != AccountIdCommitment.ID_LENGTH) {
            throw AccountAddressException(AccountAddressErrorCode.INVALID_LENGTH, "canonical address must be exactly 50 bytes")
        }
    }

    fun validateCanonical(canonical: ByteArray) {
        requireCanonicalSize(canonical.size)
        translateNative { NativeSignerBridge.validateAccountAddressCanonical(canonical) }
    }

    private inline fun translateNative(admit: () -> Unit) {
        try {
            admit()
        } catch (error: AccountAddressNativeException) {
            throw error.toAccountAddressException()
        } catch (error: UnsatisfiedLinkError) {
            throw unavailable()
        } catch (error: IllegalStateException) {
            throw unavailable()
        } catch (error: IllegalArgumentException) {
            throw AccountAddressException(AccountAddressErrorCode.INVALID_PUBLIC_KEY,
                error.message ?: "Rust rejected the account controller")
        }
    }

    fun requireSingleSize(curveId: Int, size: Int) {
        if (algorithmForCurveId(curveId) == null) {
            throw AccountAddressException(AccountAddressErrorCode.UNKNOWN_CURVE, "unknown curve id $curveId")
        }
        if (size !in 1..MAX_PUBLIC_KEY_BYTES) {
            throw AccountAddressException(AccountAddressErrorCode.INVALID_PUBLIC_KEY, "invalid canonical public-key envelope")
        }
    }

    /**
     * Admits one controller key through Rust's `CurveId::admit_public_key`, without building an
     * account (`specs/account_id_commitment.md` section 6.7).
     */
    fun validateSingle(curveId: Int, keyBytes: ByteArray) {
        requireSingleSize(curveId, keyBytes.size)
        if (keyBytes.size > NativeSignerBridge.MAX_ACCOUNT_PUBLIC_KEY_BYTES) {
            throw AccountAddressException(AccountAddressErrorCode.INVALID_PUBLIC_KEY, "invalid canonical public-key envelope")
        }
        translateNative { NativeSignerBridge.admitAccountPublicKey(curveId, keyBytes) }
    }

    private fun unavailable() = AccountAddressException(
        AccountAddressErrorCode.NATIVE_BRIDGE_UNAVAILABLE,
        "Account addresses require the complete ABI-34 Rust address validator from connect_norito_bridge",
    )
}
