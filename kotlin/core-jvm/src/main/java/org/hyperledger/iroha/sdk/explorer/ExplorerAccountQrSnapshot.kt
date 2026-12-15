package org.hyperledger.iroha.sdk.explorer

import java.nio.charset.CharacterCodingException
import org.hyperledger.iroha.sdk.address.AccountIdBytes
import org.hyperledger.iroha.sdk.address.AccountIdCommitmentException
import org.hyperledger.iroha.sdk.client.JsonParser

/**
 * The seven fields returned by `/v1/explorer/accounts/{account_id}/qr`.
 * Checks the metadata and Torii's SVG layout. Read the symbol independently
 * before relying on the contents of an untrusted image.
 */
class ExplorerAccountQrSnapshot(
    @JvmField val canonicalId: String,
    @JvmField val literal: String,
    @JvmField val networkPrefix: Int,
    @JvmField val modules: Int,
    @JvmField val qrVersion: Int,
    @JvmField val errorCorrection: String,
    @JvmField val svg: String,
) {
    init {
        // At most six sentinel characters, 60 body symbols and six checksum symbols.
        require(literal == canonicalId && literal.length <= 72) { "Account QR literal mismatch" }
        val id = try {
            AccountIdBytes.fromI105ForDiscriminant(literal, networkPrefix)
        } catch (error: AccountIdCommitmentException) {
            throw IllegalArgumentException("Invalid account QR address or network prefix", error)
        }
        require(id.toI105(networkPrefix) == literal) { "Noncanonical account QR address" }
        val bytes = literal.toByteArray(Charsets.UTF_8).size
        val version = utf8CapacitiesM.indexOfFirst { bytes <= it } + 1
        require(errorCorrection == "M" && modules == 192 && version != 0 && qrVersion == version) {
            "Invalid account QR parameters"
        }
        checkSvg(svg, 17 + 4 * version)
    }

    companion object {
        private val fields = setOf(
            "canonical_id", "literal", "network_prefix", "modules", "qr_version", "error_correction", "svg",
        )

        // Level M capacities for versions 1–10 after the 12-bit UTF-8 ECI 26 marker.
        // The longest canonical I105 fits in version 10.
        private val utf8CapacitiesM = intArrayOf(13, 25, 41, 61, 83, 105, 121, 151, 179, 212)
        private val square = Regex("""M([1-9][0-9]?),([1-9][0-9]?)h1v1h-1z""")

        /** Decode a strict UTF-8 JSON response and bind it to the exact requested I105 address. */
        @JvmStatic
        fun decode(body: ByteArray, requested: String): ExplorerAccountQrSnapshot {
            val record = try {
                JsonParser.parse(body.decodeToString(throwOnInvalidSequence = true))
            } catch (error: CharacterCodingException) {
                throw IllegalArgumentException("Invalid account QR UTF-8", error)
            } catch (error: IllegalStateException) {
                throw IllegalArgumentException("Invalid account QR JSON", error)
            }
            require(record is Map<*, *> && record.keys == fields) { "Invalid account QR response fields" }
            require(record["canonical_id"] == requested && record["literal"] == requested) {
                "Account QR response does not match the requested account"
            }
            val prefix = record["network_prefix"]
            val version = record["qr_version"]
            val svg = record["svg"]
            require(prefix is Long && prefix in 0..65535 && version is Long && version in 1..10 &&
                record["modules"] == 192L && record["error_correction"] == "M" && svg is String
            ) { "Invalid account QR response values" }
            return ExplorerAccountQrSnapshot(requested, requested, prefix.toInt(), 192, version.toInt(), "M", svg)
        }

        private fun checkSvg(svg: String, width: Int) {
            // The renderer draws black unit squares in row order with a four-module quiet zone.
            val total = width + 8
            val start = """<svg xmlns="http://www.w3.org/2000/svg" width="192" height="192" """ +
                """viewBox="0 0 $total $total" shape-rendering="crispEdges">""" +
                """<rect width="100%" height="100%" fill="#FFFFFF"/><path d=""""
            val end = """" fill="#000000"/></svg>"""
            require(svg.startsWith(start) && svg.endsWith(end)) { "Invalid account QR SVG" }
            var offset = start.length
            var last = -1
            while (offset < svg.length - end.length) {
                val module = requireNotNull(square.matchAt(svg, offset)) { "Invalid account QR module" }
                val x = module.groupValues[1].toInt() - 4
                val y = module.groupValues[2].toInt() - 4
                val index = y * width + x
                require(x in 0 until width && y in 0 until width && index > last) { "Invalid account QR layout" }
                last = index
                offset = module.range.last + 1
            }
            require(last >= 0) { "Empty account QR path" }
        }
    }
}
