package org.hyperledger.iroha.sdk.address

/**
 * One signing key: its account curve identifier and canonical key bytes. An account ID holds no
 * key (`specs/account_id_commitment.md` section 2.2); this is a key a caller holds or a signed
 * object carries, checked against an ID by rebuilding the ID with [AccountAddress.fromAccount].
 */
class SingleKeyPayload(
    @JvmField val curveId: Int,
    publicKey: ByteArray,
) {
    private val _publicKey: ByteArray = publicKey.copyOf()

    val publicKey: ByteArray get() = _publicKey.copyOf()
}
