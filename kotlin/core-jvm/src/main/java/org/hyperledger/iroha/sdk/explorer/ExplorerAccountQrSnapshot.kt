package org.hyperledger.iroha.sdk.explorer

import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.client.JsonParser

/** Torii's QR metadata bound to the requested canonical I105 account. */
class ExplorerAccountQrSnapshot private constructor(
    @JvmField val canonicalId: String,
    @JvmField val literal: String,
    @JvmField val networkPrefix: Int,
    @JvmField val modules: Int,
    @JvmField val qrVersion: Int,
    @JvmField val errorCorrection: String,
    @JvmField val svg: String,
) {
    internal companion object {
        private val fields = setOf(
            "canonical_id", "literal", "network_prefix", "modules", "qr_version", "error_correction", "svg",
        )
        private val svgRoot = Regex("""^<svg(?:[ \t\r\n>]|/>)""")

        /** [requested] has been admitted as an exact I105 literal before dispatch. */
        fun decode(body: ByteArray, requested: String): ExplorerAccountQrSnapshot {
            val record = JsonParser.parse(body.decodeToString(throwOnInvalidSequence = true))
            require(record is Map<*, *> && record.keys == fields) { "Invalid account QR response fields" }
            require(record["canonical_id"] == requested && record["literal"] == requested) {
                "Account QR response does not match the requested account"
            }
            val prefix = requireNotNull(AccountAddress.detectI105Discriminant(requested))
            require(record["network_prefix"] == prefix.toLong()) { "Account QR network prefix mismatch" }
            val version = record["qr_version"]
            require(record["error_correction"] == "M" && record["modules"] == 192L &&
                version is Long && version in 1L..40L) { "Invalid account QR parameters" }
            val svg = record["svg"]
            require(svg is String && svgRoot.containsMatchIn(svg)) { "Expected account QR SVG root" }
            return ExplorerAccountQrSnapshot(requested, requested, prefix, 192, version.toInt(), "M", svg)
        }
    }
}
