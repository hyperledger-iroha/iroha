package org.hyperledger.iroha.sdk.alias

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer
import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.crypto.IrohaHash
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.tx.AuthorityWitness
import org.hyperledger.iroha.sdk.tx.AuthorityWitnessMember
import org.hyperledger.iroha.sdk.tx.MultisigSignature
import org.hyperledger.iroha.sdk.tx.MultisigSignatures
import org.hyperledger.iroha.sdk.tx.SignedTransaction

/**
 * A prepared transaction's signature is checked under its authority witness's key, after the
 * witness binds the prepared authority (`specs/account_id_commitment.md` sections 5.1 and 5.2).
 * Needs the native account validator.
 */
class PreparedTransactionWitnessSignatureTest {
    @Test
    fun theSignatureIsVerifiedUnderTheBoundWitnessKey() {
        val signed = signedBy(KEY, AuthorityWitness.single(SigningAlgorithm.ED25519, PUBLIC_KEY))
        assertTrue(AccountOnboardingReceiptVerifier.verifyTransactionSignature(AUTHORITY, signed))
    }

    @Test
    fun aWitnessThatDoesNotBindTheAuthorityIsRefused() {
        val other = Ed25519PrivateKeyParameters(ByteArray(32) { 0x22 }, 0)
        val otherKey = other.generatePublicKey().encoded
        // Signed correctly by the other key, whose witness builds another account.
        val signed = signedBy(other, AuthorityWitness.single(SigningAlgorithm.ED25519, otherKey))
        assertFalse(AccountOnboardingReceiptVerifier.verifyTransactionSignature(AUTHORITY, signed))
        val otherAuthority = AccountAddress.fromAccount(otherKey, "ed25519")
            .toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT)
        assertTrue(AccountOnboardingReceiptVerifier.verifyTransactionSignature(otherAuthority, signed))
    }

    @Test
    fun aBadSignatureOrAMultisigWitnessIsRefused() {
        val signed = signedBy(KEY, AuthorityWitness.single(SigningAlgorithm.ED25519, PUBLIC_KEY))
        val tampered = signed.toBuilder().setEncodedPayload(byteArrayOf(9, 9, 9)).build()
        assertFalse(AccountOnboardingReceiptVerifier.verifyTransactionSignature(AUTHORITY, tampered))

        val witness = AuthorityWitness.multisig(
            1,
            1,
            listOf(AuthorityWitnessMember(SigningAlgorithm.ED25519, PUBLIC_KEY, 1)),
        )
        val primary = signed.signature()
        val multisig = signed.toBuilder()
            .setAuthorityWitness(witness)
            .setMultisigSignatures(MultisigSignatures.of(MultisigSignature(0, primary)))
            .build()
        val multisigAuthority = witness.account().toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT)
        assertFalse(AccountOnboardingReceiptVerifier.verifyTransactionSignature(multisigAuthority, multisig))
    }

    private fun signedBy(key: Ed25519PrivateKeyParameters, witness: AuthorityWitness): SignedTransaction {
        val payload = byteArrayOf(1, 2, 3, 4)
        val message = IrohaHash.prehash(payload)
        val signer = Ed25519Signer()
        signer.init(true, key)
        signer.update(message, 0, message.size)
        return SignedTransaction.builder()
            .setEncodedPayload(payload)
            .setSignature(signer.generateSignature())
            .setAuthorityWitness(witness)
            .setSchemaName("iroha.test.SignedTransaction")
            .build()
    }

    private companion object {
        val KEY = Ed25519PrivateKeyParameters(ByteArray(32) { 0x11 }, 0)
        val PUBLIC_KEY: ByteArray = KEY.generatePublicKey().encoded
        val AUTHORITY: String = AccountAddress.fromAccount(PUBLIC_KEY, "ed25519")
            .toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT)
    }
}
