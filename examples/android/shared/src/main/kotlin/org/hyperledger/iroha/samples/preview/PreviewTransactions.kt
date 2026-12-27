package org.hyperledger.iroha.samples.preview

import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.core.model.Executable
import org.hyperledger.iroha.sdk.core.model.FeePaymentIntent
import org.hyperledger.iroha.sdk.core.model.JsonValue
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.TransactionPayload
import org.hyperledger.iroha.sdk.crypto.Signer
import org.hyperledger.iroha.sdk.tx.SignedTransaction
import org.hyperledger.iroha.sdk.tx.TransactionBuilder
import org.hyperledger.iroha.sdk.tx.norito.NoritoJavaCodecAdapter

/** Offline sample previews use a synthetic network identity and are never submitted to Torii. */
object PreviewTransactions {
    private val network = NetworkId.fromBytes(ByteArray(32).also { it[31] = 1 })

    /** Bind the preview authority to the actual software signer and retain the explicit fee intent. */
    fun sign(signer: Signer, alias: String, message: String): SignedTransaction {
        require(signer.algorithm() == "Ed25519") { "sample preview requires Ed25519" }
        val publicKey = signer.publicKey()
        require(publicKey.size == 32) { "sample signer must provide the raw 32-byte Ed25519 public key" }
        val authority = AccountAddress.fromAccount(publicKey, "ed25519").toI105Default()
        val payload = TransactionPayload(
            networkId = network,
            authority = authority,
            executable = Executable.instructions(listOf(NoritoJavaCodecAdapter.logInstruction(2L, message))),
            feePayment = FeePaymentIntent.authority(emptyList()),
            metadata = mapOf("sample" to JsonValue.string(alias))
        )
        return TransactionBuilder(NoritoJavaCodecAdapter(AccountAddress.DEFAULT_I105_DISCRIMINANT))
            .encodeAndSign(payload, signer, alias)
    }
}
