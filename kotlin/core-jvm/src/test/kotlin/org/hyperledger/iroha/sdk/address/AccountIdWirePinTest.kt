package org.hyperledger.iroha.sdk.address

import java.io.File
import java.security.MessageDigest
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.core.model.Executable
import org.hyperledger.iroha.sdk.core.model.FeePaymentIntent
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.TransactionPayload
import org.hyperledger.iroha.sdk.core.model.instructions.TransferWirePayloadEncoder
import org.hyperledger.iroha.sdk.tx.norito.NoritoJavaCodecAdapter
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/**
 * Pins the bytes the SDK writes for an account id at both of its codecs: the transaction payload
 * authority and the instruction `AccountId` payload. The digests were taken from the codecs as
 * they stood before the account-id codec had one owner, so moving that code cannot change a byte.
 *
 * Accounts come from `fixtures/account/address_vectors.json` and from the controllers of
 * `fixtures/account/id_commitment_vectors.json`, which cover every account class and the
 * ed25519, secp256k1, ML-DSA-65, ML-DSA-87, SM2 and Aigis curves. Needs the native address
 * validator.
 */
class AccountIdWirePinTest {
    @Test
    fun instructionAccountIdPayloadsKeepTheirBytes() {
        val actual = accounts().mapValues { (_, literal) ->
            val payload = TransferWirePayloadEncoder.encodeAccountIdPayload(literal)
            assertEquals(literal, TransferWirePayloadEncoder.decodeAccountIdPayload(payload, CHAIN))
            sha256(payload)
        }
        assertEquals(INSTRUCTION_PINS, actual)
    }

    @Test
    fun transactionAuthoritiesKeepTheirBytes() {
        val adapter = NoritoJavaCodecAdapter(CHAIN)
        val actual = accounts().mapValues { (_, literal) ->
            val payload = TransactionPayload(
                networkId = NETWORK_ID,
                authority = literal,
                creationTimeMs = 1_000L,
                executable = Executable.instructions(emptyList()),
                timeToLiveMs = 100_000L,
                nonce = 7L,
                feePayment = FeePaymentIntent.authority(emptyList()),
            )
            val encoded = adapter.encodeTransaction(payload)
            assertEquals(literal, adapter.decodeTransaction(encoded).authority)
            sha256(encoded)
        }
        assertEquals(TRANSACTION_PINS, actual)
    }

    private fun accounts(): Map<String, String> {
        val accounts = LinkedHashMap<String, String>()
        val addresses = loadJson("fixtures/account/address_vectors.json")
        for (vector in ((addresses["cases"] as Map<*, *>)["positive"] as List<*>).map { it as Map<*, *> }) {
            val i105 = (vector["encodings"] as Map<*, *>)["i105"] as Map<*, *>
            assertEquals(CHAIN, (i105["prefix"] as Number).toInt())
            accounts[vector["case_id"] as String] = i105["string"] as String
        }
        val commitments = loadJson("fixtures/account/id_commitment_vectors.json")
        for (vector in (commitments["positive"] as List<*>).map { it as Map<*, *> }) {
            // The protocol-account vector has no controller.
            val controller = vector["controller"] as? Map<*, *> ?: continue
            val address = when (controller["kind"]) {
                "single" -> AccountAddress.fromAccount(
                    hex(controller["public_key_hex"] as String),
                    controller["algorithm"] as String,
                )
                "multisig" -> AccountAddress.fromMultisigPolicy(
                    MultisigPolicyPayload.of(
                        (controller["version"] as Number).toInt(),
                        (controller["threshold"] as Number).toInt(),
                        (controller["members"] as List<*>).map {
                            val member = it as Map<*, *>
                            MultisigMemberPayload(
                                (member["curve_id"] as Number).toInt(),
                                (member["weight"] as Number).toInt(),
                                hex(member["public_key_hex"] as String),
                            )
                        },
                    ),
                )
                else -> continue
            }
            accounts[vector["case_id"] as String] = address.toI105(CHAIN)
        }
        assertTrue(accounts.size >= 14, "expected every fixture account: ${accounts.keys}")
        return accounts
    }

    private fun loadJson(path: String): Map<*, *> {
        val file = generateSequence(File(".").canonicalFile) { it.parentFile }
            .map { File(it, path) }.first(File::isFile)
        return JsonParser.parse(file.readText(Charsets.UTF_8)) as Map<*, *>
    }

    private fun hex(text: String): ByteArray {
        val digits = text.removePrefix("0x")
        return ByteArray(digits.length / 2) { digits.substring(2 * it, 2 * it + 2).toInt(16).toByte() }
    }

    private fun sha256(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

    private companion object {
        const val CHAIN = AccountAddress.DEFAULT_I105_DISCRIMINANT
        val NETWORK_ID: NetworkId = NetworkId.parse(
            "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0",
        )

        /** SHA-256 of `TransferWirePayloadEncoder.encodeAccountIdPayload`, chain 753. */
        val INSTRUCTION_PINS: Map<String, String> = mapOf(
            "addr-single-default-ed25519" to
                "82dfcc376ad8ac1a7425be7f367509b0f1e75553aa97a4a345d0687597256d43",
            "addr-single-treasury-ed25519" to
                "834ed327c64b451341229b7438d5c8788355ad484ee220695e11b0949538a34c",
            "addr-multisig-council-threshold3" to
                "50fd03fcce15910ccf6d75b0f2ad75be58d34a49cb84f4042726e3d374758ec2",
            "addr-multisig-wonderland-threshold2" to
                "55e33883c283c5eb59ffcf814b9272c3afd9148467277f20d5bbbab192ad870b",
            "addr-multisig-default-quorum3" to
                "96ba1bc2c6557efbd9db816028c663071ef5ab464c304be04912fbcfb15ee851",
            "V1" to
                "0c0c17c0d010c5e8c58f160ab4b4f475668945f40f934e0468cb985c1c3318b3",
            "V2" to
                "25253c7aab3614f0dccba739b75414c9a8691fc1a6849b0854b320c15ed93508",
            "V3" to
                "38862527d650d2859a6214df0bfb8f352ae2cc33f2127fa348375a350858d817",
            "V4" to
                "d15eacb2c6cfa6713b5464933356df4bb36c03f332681f23698a384e21bb59e1",
            "V5" to
                "1986d48a05d44d32ece5ac26a1be522a489bd0aa2d094df1105be40cf78dd6e0",
            "V6" to
                "61b1eea4d51ffd64a4624076acf97c4b79498c098cdd055db3db7be317e5ee6d",
            "V8" to
                "e5feba0f84e73c980d6df46fd4f0e01375ea6e9216bf38af41cf74c9ef183fda",
            "V9" to
                "df98338834d02cd2d644c68b78b680850644341469f6ce3851a06d271915dae4",
            "V10" to
                "df3426e523d0a001c41dd067f36ef4445ef3fe05a43887f4e8e40e9ad82e056a",
        )
        /** SHA-256 of the compact transaction payload with each account as its authority. */
        val TRANSACTION_PINS: Map<String, String> = mapOf(
            "addr-single-default-ed25519" to
                "6a44df9ec86d08147cf7967c82bb2a3d64c120b1f3e9a5bbe6bb9f788553b725",
            "addr-single-treasury-ed25519" to
                "d053982f6b1946f2c8e0cc27a6988e08e79a479ca7d1d90871570036ab654278",
            "addr-multisig-council-threshold3" to
                "a8387bd06c9db2bffd21d1712c67f2dfe6a83026124acd543dfc30b93e613760",
            "addr-multisig-wonderland-threshold2" to
                "be78ca8d3fa1af6d6cd7cfc463ef0013b37105493bee583422bd102417030600",
            "addr-multisig-default-quorum3" to
                "d9e4f1f3679fb47fd2f312873e9e99e94470853316db2a3d2f6dbd847a6119bf",
            "V1" to
                "a37561972e3bc91bc074095cff15bb0537b557af8f0693cea2d2b5a050209b88",
            "V2" to
                "4431d6e6dad62790a970ea6fb2c57b3b2a5740941c25141d89aabd5c1a35af2e",
            "V3" to
                "655639d5209f366cf04cde5704254b638adfd294d98210eec1af44b7e4402893",
            "V4" to
                "f74c3ec10b7faf32fdda0866d99288ef882144b80b2c641b79261b929b87c94e",
            "V5" to
                "69f9ac795e806ba4b3c69501ad5b0f1db0aaa9eed5092726c64bb3ee94e69e15",
            "V6" to
                "ab948f38ad17696f6af8db5d5bb08a3924daaaf94b7cb5779df29cc07960a652",
            "V8" to
                "05fc3d7cf871b8ffaf46cad235926f3f1ce42dc281be6eeac1cb96cb7f9ea2fc",
            "V9" to
                "d7a88e7cd126b36a4e079adbf93acc2e379454adbd9781505c72e886a5386420",
            "V10" to
                "495a9682a94e7af172d25038c812839e5916b0b690f0468e30893522c029997d",
        )
    }
}
