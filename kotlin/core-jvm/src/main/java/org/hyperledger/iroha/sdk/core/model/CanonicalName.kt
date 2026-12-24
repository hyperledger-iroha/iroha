package org.hyperledger.iroha.sdk.core.model

import java.nio.charset.StandardCharsets
import java.text.Normalizer

/** Spelling rule of Rust's `Name`: one exact NFC string of at most 255 UTF-8 bytes. */
internal object CanonicalName {
    private const val MAX_UTF8_BYTES = 255

    /** What makes [name] an invalid `Name`, as the end of a sentence about it, or null when it is valid. */
    fun violation(name: String): String? {
        if (name.isEmpty()) return "must not be empty"
        if (name.toByteArray(StandardCharsets.UTF_8).size > MAX_UTF8_BYTES) return "exceeds the 255-byte UTF-8 limit"
        var offset = 0
        while (offset < name.length) {
            val codePoint = name.codePointAt(offset)
            if (codePoint in 0xD800..0xDFFF) return "must contain only Unicode scalar values"
            if (Character.isISOControl(codePoint)) return "must not contain Unicode control characters"
            if (isBidiControl(codePoint)) return "must not contain Unicode bidirectional control characters"
            if (isUnicodeWhitespace(codePoint)) return "must not contain whitespace"
            if (codePoint == '@'.code || codePoint == '#'.code || codePoint == '$'.code) return "contains a reserved character"
            offset += Character.charCount(codePoint)
        }
        if (Normalizer.normalize(name, Normalizer.Form.NFC) != name) return "must use NFC normalization"
        return null
    }

    private fun isBidiControl(codePoint: Int): Boolean =
        codePoint == 0x061C ||
            codePoint == 0x200E ||
            codePoint == 0x200F ||
            codePoint in 0x202A..0x202E ||
            codePoint in 0x2066..0x2069

    private fun isUnicodeWhitespace(codePoint: Int): Boolean =
        codePoint in 0x0009..0x000D ||
            codePoint == 0x0020 ||
            codePoint == 0x0085 ||
            codePoint == 0x00A0 ||
            codePoint == 0x1680 ||
            codePoint in 0x2000..0x200A ||
            codePoint == 0x2028 ||
            codePoint == 0x2029 ||
            codePoint == 0x202F ||
            codePoint == 0x205F ||
            codePoint == 0x3000
}
