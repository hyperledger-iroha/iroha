package org.hyperledger.iroha.sdk.core.model

import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.address.AccountIdBytes
import org.hyperledger.iroha.sdk.address.AccountIdClass
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

class ContractAddressValidatorTest {
    /**
     * The subject is the protocol commitment over the address text (spec section 6.10). The ID
     * was computed independently with Python `hashlib.blake2b(digest_size=48,
     * person=b"iroha:acct:id:v1")` over `0x14 · frame("iroha:contract-subject:v1") · u64(1) ·
     * frame(address)` and rendered with `scripts/account_id_commitment_vectors.py` `i105_encode`.
     */
    @Test
    fun `contract subject is the protocol commitment of the address text`() {
        val address = "irohac1qyqqqqqqqqqqqqz6putm9wv6wkf4r22v02ktg4af7n3n7egd607g2"
        val subject = contractSubjectAccountIdV1(address)
        assertEquals("sora2F8ﾁzFﾌﾜwｹ4dGﾇYﾒUyヰTﾙｿヱJyﾚｷXw7yfKrrﾓdﾒﾑﾂZｴﾚｦn7mﾚjﾃ3ﾛｴ9W9ﾛtyRKWJTXC", subject)
        val id = AccountIdBytes.fromI105ForDiscriminant(subject, AccountAddress.DEFAULT_I105_DISCRIMINANT)
        assertEquals(AccountIdClass.PROTOCOL, id.accountClass)
        assertEquals(
            "0x140008d776a86af6ed7068b0da5be3eff3967d85d1bffaebde2bfd54e4931bd9add0c01e1d2a0b33c8b1bd9718e53da73ee7",
            id.canonicalHex(),
        )
    }

    @Test
    fun `contract subject derivation rejects noncanonical addresses`() {
        for (literal in listOf(
            "",
            "not-a-contract",
            " SORAC1INVALID ",
            "sorac1qyqqqqqqqqqqqqz6putm9wv6wkf4r22v02ktg4af7n3n7egq20h5l",
        )) {
            assertFailsWith<IllegalArgumentException>(literal) {
                contractSubjectAccountIdV1(literal)
            }
        }
    }
}
