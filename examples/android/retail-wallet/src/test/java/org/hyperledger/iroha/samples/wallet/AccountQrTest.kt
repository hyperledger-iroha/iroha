package org.hyperledger.iroha.samples.wallet

import com.google.zxing.BinaryBitmap
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import com.google.zxing.qrcode.decoder.Decoder
import java.io.File
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import org.json.JSONObject
import org.junit.Test

class AccountQrTest {
    @Test fun zxingScansRustAddressAndPaymentSymbolsAtDisplaySizes() {
        val root = File(requireNotNull(System.getProperty("iroha.qrFixtures")))
        val addresses = JSONObject(File(root, "account/id_commitment_qr_vectors.json").readText())
        val payments = JSONObject(File(root, "sdk/payment_qr_v1.json").readText())
        for ((cases, key) in listOf(addresses.getJSONArray("symbols") to "literal", payments.getJSONArray("valid") to "digits")) {
            for (index in 0 until cases.length()) {
                val case = cases.getJSONObject(index)
                val rows = case.getJSONArray("modules")
                val width = rows.length()
                val packed = Array(width) { y -> rows.getString(y).chunked(2).map { it.toInt(16) } }
                for (size in listOf(192, 384, 576)) {
                    // Sample the center of each pixel, including the four-module quiet zone.
                    val offsets = IntArray(size) { ((2 * it + 1) * (width + 8)) / (2 * size) - 4 }
                    val pixels = IntArray(size * size) { i ->
                        val x = offsets[i % size]
                        val y = offsets[i / size]
                        val dark = x in 0 until width && y in 0 until width &&
                            packed[y][x / 8] and (0x80 ushr (x % 8)) != 0
                        if (dark) 0 else 0xffffff
                    }
                    val bitmap = BinaryBitmap(HybridBinarizer(RGBLuminanceSource(size, size, pixels)))
                    assertEquals(case.getString(key), QRCodeReader().decode(bitmap).text, "$key $index at $size px")
                }
            }
        }
    }

    @Test fun preservesExactI105AndDeclaresUtf8() {
        // ML-DSA-65 vector V3. Request the native module grid with four quiet modules per edge.
        val literal = "soraQﾃeﾂ1ivｳ6ｿnnDPｲnｷzGﾎﾌｾYﾋSｶfﾄTWﾁjヱｽｹKﾕpZ9jaNﾗﾄfﾋﾃﾔJﾗaﾀzVEbヰCAME7PF"
        val symbol = accountQrMatrix(literal, 0)
        val width = symbol.width - 8
        val raw = Array(width) { y -> BooleanArray(width) { x -> symbol[x + 4, y + 4] } }
        val result = Decoder().decode(raw)
        assertEquals("M", result.ecLevel)
        assertEquals(literal, result.text)
        assertContentEquals(literal.toByteArray(), result.byteSegments.single())
        assertContentEquals(byteArrayOf(0x71, 0xa4.toByte()), result.rawBytes.copyOf(2))
    }
}
