package org.hyperledger.iroha.sdk.explorer

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import org.hyperledger.iroha.sdk.address.AccountIdBytes
import org.hyperledger.iroha.sdk.client.JsonEncoder
import org.hyperledger.iroha.sdk.client.JsonParser

/** Build Torii responses from the Rust-produced QR module matrices for both JVM languages. */
object ExplorerAccountQrFixtures {
    private val fixture = generateSequence(File(".").canonicalFile) { it.parentFile }
        .map { File(it, "fixtures/account/id_commitment_qr_vectors.json") }
        .first(File::isFile).let { JsonParser.parse(it.readText()) as Map<*, *> }
    private val sample = fixture["svg_sample"] as Map<*, *>
    val sampleSvg = sample["svg"] as String
    val symbols = (fixture["symbols"] as List<*>).map { it as Map<*, *> }
    val sampleSymbol = symbols.single {
        it["case_id"] == sample["case_id"] && it["sentinel"] == sample["sentinel"]
    }

    fun response(symbol: Map<*, *>, svg: String): Map<String, Any?> {
        val prefix = when (val sentinel = symbol["sentinel"] as String) {
            "dev" -> 0
            "sora" -> 753
            "test" -> 369
            else -> sentinel.removePrefix("n").toInt()
        }
        return mapOf(
            "canonical_id" to symbol["literal"], "literal" to symbol["literal"],
            "network_prefix" to prefix, "modules" to 192, "qr_version" to symbol["version"],
            "error_correction" to fixture["error_correction"], "svg" to svg,
        )
    }

    fun render(symbol: Map<*, *>): String {
        val width = (symbol["width"] as Number).toInt()
        val path = buildString {
            for ((y, row) in (symbol["modules"] as List<*>).withIndex()) {
                val bytes = (row as String).chunked(2).map { it.toInt(16) }
                for (x in 0 until width) {
                    if (bytes[x / 8] and (0x80 shr (x % 8)) != 0) append("M${x + 4},${y + 4}h1v1h-1z")
                }
            }
        }
        val total = width + 8
        return """<svg xmlns="http://www.w3.org/2000/svg" width="192" height="192" """ +
            """viewBox="0 0 $total $total" shape-rendering="crispEdges">""" +
            """<rect width="100%" height="100%" fill="#FFFFFF"/><path d="$path" fill="#000000"/></svg>"""
    }

    @JvmStatic
    fun responseFor(caseId: String, sentinel: String): Map<String, Any?> {
        val symbol = symbols.single { it["case_id"] == caseId && it["sentinel"] == sentinel }
        return response(symbol, render(symbol))
    }
}

/** Exercise the shared Rust level-M symbols and Torii's seven-field response. */
class ExplorerAccountQrSnapshotTest {
    private val sampleSvg = ExplorerAccountQrFixtures.sampleSvg
    private val sampleSymbol = ExplorerAccountQrFixtures.sampleSymbol
    private val address = sampleSymbol["literal"] as String

    @Test
    fun everySharedSymbolAcceptsItsExactAddressAndVersionIncludingDev() {
        val symbols = ExplorerAccountQrFixtures.symbols
        assertEquals(50, symbols.size)
        assertEquals(sampleSvg, ExplorerAccountQrFixtures.render(sampleSymbol))
        for (symbol in symbols) {
            val svg = ExplorerAccountQrFixtures.render(symbol)
            val record = ExplorerAccountQrFixtures.response(symbol, svg)
            val literal = symbol["literal"] as String
            val qr = ExplorerAccountQrSnapshot.decode(JsonEncoder.encode(record).toByteArray(), literal)
            assertEquals(literal, qr.canonicalId)
            assertEquals(literal, qr.literal)
            assertEquals(record["network_prefix"], qr.networkPrefix)
            assertEquals(192, qr.modules)
            assertEquals((symbol["version"] as Number).toInt(), qr.qrVersion)
            assertEquals("M", qr.errorCorrection)
            assertEquals(svg, qr.svg)
        }
    }

    @Test
    fun refusesAlternateContractsAndWrongRequestedAccount() {
        val body = ExplorerAccountQrFixtures.response(sampleSymbol, sampleSvg)
        for (record in listOf(
            body - "literal", body + ("address_format" to "i105"), body + ("network_prefix" to 0),
            body + ("network_prefix" to 753.0), body + ("network_prefix" to 4294968049L),
            body + ("canonical_id" to " $address"), body + ("literal" to "$address "),
            body + ("qr_version" to 8), body + ("qr_version" to "7"),
            body + ("modules" to 191), body + ("error_correction" to "L"), body + ("svg" to null),
        )) {
            assertFailsWith<IllegalArgumentException> {
                ExplorerAccountQrSnapshot.decode(JsonEncoder.encode(record).toByteArray(), address)
            }
        }
        val json = JsonEncoder.encode(body)
        assertFailsWith<IllegalArgumentException> { ExplorerAccountQrSnapshot.decode(json.toByteArray(), "other") }
        val duplicate = """{"literal":"$address",""" + json.drop(1)
        assertFailsWith<IllegalArgumentException> { ExplorerAccountQrSnapshot.decode(duplicate.toByteArray(), address) }
        assertFailsWith<IllegalArgumentException> { ExplorerAccountQrSnapshot.decode(byteArrayOf(-1), address) }
    }

    @Test
    fun directConstructionChecksAddressVersionAndSvg() {
        fun snapshot(id: String = address, literal: String = id, prefix: Int = 753, svg: String = sampleSvg) =
            ExplorerAccountQrSnapshot(id, literal, prefix, 192, 7, "M", svg)
        assertFailsWith<IllegalArgumentException> { snapshot(literal = address + " ") }
        assertFailsWith<IllegalArgumentException> { snapshot(id = "alice@domain") }
        assertFailsWith<IllegalArgumentException> { snapshot(id = address.dropLast(1)) }
        assertFailsWith<IllegalArgumentException> { snapshot(prefix = 65536) }
        // Version 7-M fits 122 raw bytes, but only 121 bytes with the UTF-8 ECI marker.
        val boundary = "devQｺK1ｽevヰhﾄヰKｱCﾀｲﾂｽｾtGiｿnヱpmﾀﾂｷmfSPVdYxﾓｿRFtｱrﾚｼZﾑQ4Lﾎｶcｶﾀ2ｷSSG1QS"
        assertEquals(122, boundary.toByteArray().size)
        assertEquals(boundary, AccountIdBytes.fromI105ForDiscriminant(boundary, 0).toI105(0))
        assertFailsWith<IllegalArgumentException> { snapshot(id = boundary, prefix = 0) }
        for (bad in listOf(
            "<svg/>", sampleSvg + " ", sampleSvg.replace("53 53", "57 57"), sampleSvg.replace("#000000", "#FFFFFF"),
            sampleSvg.replace("M4,4", "M3,4"), sampleSvg.replace("M4,4", "M4,4h1v1h-1zM4,4"),
            sampleSvg.replace("M4,4", "L4,4"), sampleSvg.replace("<path", "<foreignObject/><path"),
        )) {
            assertFailsWith<IllegalArgumentException> { snapshot(svg = bad) }
        }
    }
}
