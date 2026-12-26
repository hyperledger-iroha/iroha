package org.hyperledger.iroha.sdk.core.model.instructions

import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.core.model.WirePayload
import org.hyperledger.iroha.sdk.norito.CRC64
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs

/**
 * Parity test for [RegisterAccountWirePayloadEncoder].
 *
 * Runs the Rust `kotlin-fixture-gen register-account` binary that encodes the
 * same `RegisterBox::Account` instruction using the current Rust data model.
 * If either side changes the struct layout, this test fails.
 */
class RegisterAccountWirePayloadEncoderParityTest {

    private val parityPublicKeyHex =
        "CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"

    @Test
    fun `register account encoding matches Rust fixture generator`() {
        val lines = FixtureGeneratorRunner.run("register-account")
        val rustHex = lines[0]

        val rawPublicKey = FixtureGeneratorRunner.hexToBytes(parityPublicKeyHex)
        val address = AccountAddress.fromAccount(rawPublicKey, "ed25519")
        val accountId = address.toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT)

        val instruction = RegisterAccountWirePayloadEncoder.encodeRegisterAccount(accountId)

        assertEquals("iroha.register", instruction.name)
        val wirePayload = assertIs<WirePayload>(instruction.payload)
        val kotlinHex = FixtureGeneratorRunner.bytesToHex(wirePayload.payloadBytes)
        val decodedAccountId = RegisterAccountWirePayloadEncoder.decodeRegisterAccountPayload(
            wirePayload.payloadBytes,
            AccountAddress.DEFAULT_I105_DISCRIMINANT,
        )

        assertEquals(accountId, decodedAccountId)

        assertContentEquals(
            FixtureGeneratorRunner.hexToBytes(rustHex),
            wirePayload.payloadBytes,
            "Kotlin RegisterBox encoding must match Rust. " +
                "If Rust data model changed, update RegisterAccountWirePayloadEncoder.\n" +
                "  Rust:   $rustHex\n" +
                "  Kotlin: $kotlinHex",
        )

        assertFailsWith<IllegalArgumentException> {
            RegisterAccountWirePayloadEncoder.decodeRegisterAccountPayload(
                wirePayload.payloadBytes.copyOf(12),
                AccountAddress.DEFAULT_I105_DISCRIMINANT,
            )
        }
        val mutated = wirePayload.payloadBytes.copyOf()
        mutated[mutated.lastIndex] = (mutated.last().toInt() xor 0x01).toByte()
        assertFailsWith<IllegalArgumentException> {
            RegisterAccountWirePayloadEncoder.decodeRegisterAccountPayload(
                mutated,
                AccountAddress.DEFAULT_I105_DISCRIMINANT,
            )
        }
    }

    @Test
    fun `self registration rejects a nonempty controller option tag even with a valid checksum`() {
        val prefix = AccountAddress.DEFAULT_I105_DISCRIMINANT
        val accountId = AccountAddress.fromAccount(
            FixtureGeneratorRunner.hexToBytes(parityPublicKeyHex),
            "ed25519",
        ).toI105(prefix)
        val instruction = RegisterAccountWirePayloadEncoder.encodeRegisterAccount(accountId)
        val (header, payload) = NoritoHeader.decode(assertIs<WirePayload>(instruction.payload).payloadBytes, null)
        val decoder = NoritoDecoder(payload, header.flags)
        val compact = (header.flags and NoritoHeader.COMPACT_LEN) != 0
        assertEquals(2L, decoder.readUInt(32))
        assertEquals(decoder.readLength(compact), decoder.remaining().toLong()) // Register<Account>
        assertEquals(decoder.readLength(compact), decoder.remaining().toLong()) // NewAccount
        decoder.readBytes(decoder.readLength(compact).toInt()) // AccountId
        assertEquals(1L, decoder.readLength(compact))
        val controllerOffset = payload.size - decoder.remaining()
        assertEquals(0, payload[controllerOffset].toInt())
        payload[controllerOffset] = 1
        val frame = NoritoHeader(
            header.schemaHash,
            payload.size,
            CRC64.compute(payload),
            header.flags,
            header.compression,
            header.minor,
        ).encode() + payload
        val error = assertFailsWith<IllegalArgumentException> {
            RegisterAccountWirePayloadEncoder.decodeRegisterAccountPayload(frame, prefix)
        }
        assertEquals("NewAccount.controller must be Option::None", error.message)
    }
}
