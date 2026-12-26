//! `Debug` text in committed rejections that does not depend on the compiler.
//!
//! Several rejections commit a message that formats a transaction-controlled
//! value with `Debug`. Rust escapes a character in `str` and `char` `Debug`
//! output according to the Unicode tables of the compiler that built the node:
//! Rust 1.95 writes U+FF9E as `\u{ff9e}` and U+3164 as itself, Rust 1.99.1 the
//! other way round. Two validators built from the same source with different
//! compilers would then commit different results for the same transaction.
//!
//! [`Ascii`] writes the value's `Debug` output with every non-ASCII character
//! replaced by `\u{h}`: lowercase hexadecimal digits of its scalar value without
//! leading zeros, the form Rust itself uses for the characters it escapes. ASCII
//! output is left as it is, so a value whose text is ASCII prints exactly as
//! before. A character that one compiler escapes and another writes raw prints
//! the same under both. The rule is stated in `specs/stable_rejection_text.md`.
//!
//! [`Ascii`]: crate::stable_debug::Ascii

use core::fmt;

/// `Debug` of the wrapped value with every non-ASCII character written as
/// `\u{h}`. The alternate flag (`{:#?}`) is passed through.
pub struct Ascii<'a, T: ?Sized>(pub &'a T);

impl<T: fmt::Debug + ?Sized> fmt::Debug for Ascii<'_, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = if formatter.alternate() {
            format!("{:#?}", self.0)
        } else {
            format!("{:?}", self.0)
        };
        write_ascii(formatter, &text)
    }
}

/// Write `text` with every non-ASCII character as `\u{h}`.
fn write_ascii(out: &mut impl fmt::Write, text: &str) -> fmt::Result {
    for character in text.chars() {
        if character.is_ascii() {
            out.write_char(character)?;
        } else {
            write!(out, "\\u{{{:x}}}", u32::from(character))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Ascii;

    /// The characters whose `str` `Debug` form differs between Rust 1.95 and
    /// Rust 1.99.1 (Unicode 16 and 17 tables), found by printing every scalar
    /// value under both compilers, with the text each compiler writes.
    const CHANGED: [(char, &str, &str); 6] = [
        ('\u{115f}', "\u{115f}", "\\u{115f}"),
        ('\u{1160}', "\u{1160}", "\\u{1160}"),
        ('\u{3164}', "\u{3164}", "\\u{3164}"),
        ('\u{ff9e}', "\\u{ff9e}", "\u{ff9e}"),
        ('\u{ff9f}', "\\u{ff9f}", "\u{ff9f}"),
        ('\u{ffa0}', "\u{ffa0}", "\\u{ffa0}"),
    ];

    #[test]
    fn characters_the_compilers_disagree_on_print_one_way() {
        for (character, rust_195, rust_1991) in CHANGED {
            let value = format!("a{character}b");
            let expected = format!("\"a\\u{{{:x}}}b\"", u32::from(character));
            assert_eq!(format!("{:?}", Ascii(value.as_str())), expected);
            // Either compiler's raw Debug output maps to the same text.
            for written in [rust_195, rust_1991] {
                let mut mapped = String::new();
                super::write_ascii(&mut mapped, &format!("\"a{written}b\"")).unwrap();
                assert_eq!(mapped, expected, "{character:?}");
            }
        }
    }

    #[test]
    fn ascii_debug_output_is_unchanged_and_escapes_are_kept() {
        let text = "tab\t \"quote\" back\\slash nul\0 del\u{7f} it's";
        assert_eq!(format!("{:?}", Ascii(text)), format!("{text:?}"));
        assert_eq!(
            format!("{:?}", Ascii(text)),
            "\"tab\\t \\\"quote\\\" back\\\\slash nul\\0 del\\u{7f} it's\""
        );
        // A literal backslash-u sequence in the value stays distinguishable.
        assert_eq!(format!("{:?}", Ascii("\\u{ff9e}")), "\"\\\\u{ff9e}\"");
        // Printable non-ASCII text, which every compiler writes raw, is escaped too.
        assert_eq!(format!("{:?}", Ascii("é日")), "\"\\u{e9}\\u{65e5}\"");
    }

    #[test]
    fn structures_keep_their_shape_and_the_alternate_form() {
        #[derive(Debug)]
        #[expect(dead_code, reason = "the fields are read only through Debug")]
        struct Alias<'a> {
            label: &'a str,
            domain: Option<&'a str>,
        }
        let alias = Alias {
            label: "x\u{ff9e}",
            domain: Some("d"),
        };
        assert_eq!(
            format!("{:?}", Ascii(&alias)),
            "Alias { label: \"x\\u{ff9e}\", domain: Some(\"d\") }"
        );
        assert_eq!(
            format!("{:#?}", Ascii(&alias)),
            "Alias {\n    label: \"x\\u{ff9e}\",\n    domain: Some(\n        \"d\",\n    ),\n}"
        );
    }
}
