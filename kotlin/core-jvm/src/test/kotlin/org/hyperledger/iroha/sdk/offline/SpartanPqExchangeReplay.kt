// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.offline

import java.io.DataInputStream
import java.io.File
import kotlin.test.assertContentEquals
import kotlin.test.assertFailsWith

/**
 * Replay the public files from Rust's signed_spartan_exchange. Only use a trusted local
 * test directory, which supplies the fixture issuer and policy. Rust owns the proof check.
 */
object SpartanPqExchangeReplay {
    @JvmStatic
    fun main(args: Array<String>) {
        val directory = File(args.single())
        require(directory.isDirectory)
        fun read(name: String, maximum: Int): ByteArray {
            val file = directory.resolve(name)
            val length = file.length()
            require(length in 1L..maximum.toLong()) { "Invalid test file length for $name" }
            return DataInputStream(file.inputStream()).use { stream ->
                ByteArray(length.toInt()).also {
                    stream.readFully(it)
                    require(stream.read() == -1)
                }
            }
        }

        val parameters = read("parameter-id.bin", 32)
        val authority = IrohaPeerSpartanPqAuthorityV1(
            parameters, read("policy-digest.bin", 32), read("issuer.pub", 1952),
        )
        fun pin(role: String) = IrohaPeerSpartanPqPinV1(
            read("$role.credential", 596), read("$role.pub", 1952),
        ).also { authority.verify(it, read("$role.authorization", 3309)) }

        val receiver = pin("receiver")
        val payer = pin("payer")
        assertFailsWith<IllegalArgumentException> {
            authority.verify(receiver, read("payer.authorization", 3309))
        }
        val exchange = IrohaPeerSpartanPqV1(authority, receiver, payer)
        fun record(name: String, kind: IrohaPeerPayloadKind): IrohaPeerSpartanPqMessageV1 {
            val original = read("$name.bin", 12182)
            val bytes = IrohaPeerWireMessageV1.decode(
                original, IrohaPeerPayloadProfile.KAGEMUSHA_SPARTAN_PAYMENT_V3, kind,
            )
            val signed = IrohaPeerSpartanPqMessageV1(bytes, read("$name.sig", 3309))
            val encoded = signed.encode()
            val parsed = IrohaPeerSpartanPqMessageV1.decode(encoded, kind)
            assertContentEquals(original, parsed.original())
            assertContentEquals(encoded, parsed.encode())
            assertFailsWith<IllegalArgumentException> {
                IrohaPeerSpartanPqMessageV1.decode(encoded + 0.toByte(), kind)
            }
            println("$name original=${original.size} signed=${encoded.size} bytes")
            return parsed
        }

        val request = record("request", IrohaPeerPayloadKind.REQUEST)
        exchange.verify(request.signature(), request.message)
        val payment = record("payment", IrohaPeerPayloadKind.PAYMENT)
        exchange.verify(payment.signature(), request.message, payment.message)
        val status = record("credit-status", IrohaPeerPayloadKind.CREDITED)
        exchange.verify(status.signature(), request.message, payment.message, status.message)
        assertFailsWith<IllegalArgumentException> {
            exchange.verify(payment.signature(), request.message, payment.message, status.message)
        }
        println("Verified both issuer authorizations and all three Rust endorsements")
    }
}
