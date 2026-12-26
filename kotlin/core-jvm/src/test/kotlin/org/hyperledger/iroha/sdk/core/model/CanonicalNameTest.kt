package org.hyperledger.iroha.sdk.core.model

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

/** Same cases as the Rust `Name` tests in `crates/iroha_model_base/src/name.rs`. */
class CanonicalNameTest {
    @Test
    fun acceptsEveryCanonicalSpelling() {
        val names = listOf("lookup", "identifier_lookup_retail", "a/b", "\u00e9", "emoji\ud83d\ude00", "\u200b",
            "a".repeat(255), "\u00e9".repeat(127) + "a")
        for (name in names) assertNull(CanonicalName.violation(name), name)
    }

    @Test
    fun namesWhatIsWrongWithEveryOtherSpelling() {
        val whitespace = listOf(0x20, 0xA0, 0x1680, 0x2028, 0x2029, 0x202F, 0x205F, 0x3000) + (0x2000..0x200A)
        val control = (0x00..0x1F) + (0x7F..0x9F)
        val bidi = listOf(0x061C, 0x200E, 0x200F) + (0x202A..0x202E) + (0x2066..0x2069)
        val expected = LinkedHashMap<String, String>()
        expected[""] = "must not be empty"
        expected["a".repeat(256)] = "exceeds the 255-byte UTF-8 limit"
        expected["\u00e9".repeat(128)] = "exceeds the 255-byte UTF-8 limit"
        for (code in control) expected["a${code.toChar()}b"] = "must not contain Unicode control characters"
        for (code in bidi) expected["a${code.toChar()}b"] = "must not contain Unicode bidirectional control characters"
        for (code in whitespace) expected["a${code.toChar()}b"] = "must not contain whitespace"
        for (reserved in "@#$") expected["a${reserved}b"] = "contains a reserved character"
        expected["e\u0301"] = "must use NFC normalization"
        for (lone in listOf("a\ud800", "\ud800b", "\udc00")) expected[lone] = "must contain only Unicode scalar values"
        for ((name, violation) in expected) {
            assertEquals(violation, CanonicalName.violation(name), name.map { it.code.toString(16) }.joinToString(" "))
        }
    }
}
