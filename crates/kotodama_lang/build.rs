//! Generate Kotodama V1 lexical tables and compact localized message data.

use std::{
    collections::BTreeSet,
    env,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

const MESSAGE_SPEC_PATH: &str = "i18n/messages.v1.tsv";
const MESSAGE_SPEC_MAGIC: &str = "# kotodama-messages-v1";
const MESSAGE_LANGUAGE_COUNT: usize = 76;
const MESSAGE_FIELDS: [(&str, &str); 15] = [
    ("no_functions", "NoFunctions"),
    ("unsupported_binary_op", "UnsupportedBinaryOp"),
    ("unknown_param", "UnknownParam"),
    ("read_file", "ReadFile"),
    ("parser_error", "ParserError"),
    ("semantic_error", "SemanticError"),
    ("lint_unused_state", "LintUnusedState"),
    ("lint_state_shadowed_param", "LintStateShadowedParam"),
    ("lint_state_shadowed_binding", "LintStateShadowedBinding"),
    (
        "lint_state_shadowed_map_binding",
        "LintStateShadowedMapBinding",
    ),
    ("lint_unused_parameter", "LintUnusedParameter"),
    (
        "lint_unreachable_after_return",
        "LintUnreachableAfterReturn",
    ),
    ("lint_ok", "LintOk"),
    ("lint_usage", "LintUsage"),
    ("lint_usage_help", "LintUsageHelp"),
];

fn message_placeholders(message: &str, language: &str, field: &str) -> BTreeSet<String> {
    let bytes = message.as_bytes();
    let mut placeholders = BTreeSet::new();
    let mut cursor = 0;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'{' => {
                let name_start = cursor + 1;
                let Some(relative_end) = bytes[name_start..].iter().position(|byte| *byte == b'}')
                else {
                    panic!("unclosed placeholder in {language}.{field}");
                };
                let name_end = name_start + relative_end;
                assert!(
                    !bytes[name_start..name_end].contains(&b'{'),
                    "nested placeholder in {language}.{field}"
                );
                let name = &message[name_start..name_end];
                let mut characters = name.chars();
                assert!(
                    characters
                        .next()
                        .is_some_and(|character| character.is_ascii_lowercase())
                        && characters.all(|character| {
                            character.is_ascii_lowercase() || character == '_'
                        }),
                    "invalid placeholder `{{{name}}}` in {language}.{field}"
                );
                placeholders.insert(name.to_owned());
                cursor = name_end + 1;
            }
            b'}' => panic!("unmatched closing brace in {language}.{field}"),
            _ => cursor += 1,
        }
    }
    placeholders
}

fn generate_messages(out_dir: &Path) {
    println!("cargo:rerun-if-changed={MESSAGE_SPEC_PATH}");
    let spec = fs::read_to_string(MESSAGE_SPEC_PATH)
        .expect("read versioned Kotodama translation messages");
    assert!(
        spec.ends_with('\n'),
        "{MESSAGE_SPEC_PATH} must end with a newline"
    );
    assert!(
        !spec.contains('\r'),
        "{MESSAGE_SPEC_PATH} must use LF line endings"
    );

    let expected_header = format!(
        "language\t{}",
        MESSAGE_FIELDS
            .iter()
            .map(|(field, _)| *field)
            .collect::<Vec<_>>()
            .join("\t")
    );
    let mut lines = spec.lines();
    assert_eq!(
        lines.next(),
        Some(MESSAGE_SPEC_MAGIC),
        "invalid translation asset version marker"
    );
    assert_eq!(
        lines.next(),
        Some(expected_header.as_str()),
        "invalid translation asset field header"
    );

    let mut seen_languages = BTreeSet::new();
    let mut languages = Vec::new();
    let mut english_placeholders: Option<Vec<BTreeSet<String>>> = None;
    let mut blob = Vec::new();
    let mut offsets = vec![0_u32];

    for (record_index, line) in lines.enumerate() {
        let line_number = record_index + 3;
        assert!(
            !line.is_empty(),
            "empty translation record on line {line_number}"
        );
        let columns = line.split('\t').collect::<Vec<_>>();
        assert_eq!(
            columns.len(),
            MESSAGE_FIELDS.len() + 1,
            "invalid translation record on line {line_number}: expected {} tab-separated columns",
            MESSAGE_FIELDS.len() + 1
        );

        let language = columns[0];
        let mut language_characters = language.chars();
        assert!(
            language_characters
                .next()
                .is_some_and(|character| character.is_ascii_uppercase())
                && language_characters.all(|character| character.is_ascii_alphanumeric()),
            "invalid Language variant `{language}` on line {line_number}"
        );
        assert!(
            seen_languages.insert(language.to_owned()),
            "duplicate Language variant `{language}` on line {line_number}"
        );
        if record_index == 0 {
            assert_eq!(
                language, "English",
                "English must be the first translation record"
            );
        }

        let messages = &columns[1..];
        let row_placeholders = MESSAGE_FIELDS
            .iter()
            .zip(messages)
            .map(|((field, _), message)| {
                assert!(
                    !message.is_empty(),
                    "empty translation message in {language}.{field}"
                );
                message_placeholders(message, language, field)
            })
            .collect::<Vec<_>>();
        if let Some(expected) = english_placeholders.as_ref() {
            assert_eq!(
                row_placeholders, *expected,
                "placeholder drift in Language::{language}"
            );
        } else {
            english_placeholders = Some(row_placeholders);
        }

        languages.push(language.to_owned());
        for message in messages {
            blob.extend_from_slice(message.as_bytes());
            offsets.push(
                u32::try_from(blob.len()).expect("Kotodama translation blob must fit in u32"),
            );
        }
    }

    assert_eq!(
        languages.len(),
        MESSAGE_LANGUAGE_COUNT,
        "translation asset must contain exactly {MESSAGE_LANGUAGE_COUNT} languages"
    );
    assert_eq!(
        offsets.len(),
        MESSAGE_LANGUAGE_COUNT * MESSAGE_FIELDS.len() + 1,
        "translation offset count drifted"
    );

    let mut generated = String::from(
        "// @generated by crates/kotodama_lang/build.rs from i18n/messages.v1.tsv.\n\
         // Do not edit this file directly.\n\n",
    );
    writeln!(
        &mut generated,
        "const KOTODAMA_MESSAGE_LANGUAGE_COUNT: usize = {};",
        languages.len()
    )
    .expect("write generated translation language count");
    writeln!(
        &mut generated,
        "const KOTODAMA_MESSAGE_FIELD_COUNT: usize = {};",
        MESSAGE_FIELDS.len()
    )
    .expect("write generated translation field count");
    generated.push_str("#[derive(Clone, Copy)]\n#[repr(u8)]\nenum MessageSlot {");
    for (_, variant) in MESSAGE_FIELDS {
        write!(&mut generated, "{variant},").expect("write generated translation field variant");
    }
    generated.push_str("}\n");
    generated.push_str(
        "static KOTODAMA_MESSAGE_BLOB: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/kotodama_messages_v1.bin\"));\n",
    );
    writeln!(
        &mut generated,
        "const KOTODAMA_MESSAGE_OFFSETS: [u32; {}] = [",
        offsets.len()
    )
    .expect("write generated translation offset declaration");
    for chunk in offsets.chunks(16) {
        generated.push_str("    ");
        for offset in chunk {
            write!(&mut generated, "{offset}, ").expect("write generated translation offset");
        }
        generated.push('\n');
    }
    generated.push_str(
        "];\n\nfn kotodama_message_language_index(language: Language) -> usize {\n    match language {\n",
    );
    for (index, language) in languages.iter().enumerate() {
        writeln!(&mut generated, "        Language::{language} => {index},")
            .expect("write generated translation language index");
    }
    generated.push_str("    }\n}\n");

    fs::write(out_dir.join("kotodama_messages_v1.bin"), blob)
        .expect("write generated Kotodama translation blob");
    fs::write(out_dir.join("kotodama_messages_v1.rs"), generated)
        .expect("write generated Kotodama translation lookup table");
}

fn regex_escape_literal(spelling: &str) -> String {
    let mut escaped = String::with_capacity(spelling.len().saturating_mul(2));
    for character in spelling.chars() {
        if matches!(
            character,
            '\\' | '.' | '^' | '$' | '|' | '?' | '*' | '+' | '(' | ')' | '[' | ']' | '{' | '}'
        ) {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn markdown_code(spelling: &str) -> String {
    format!("`{}`", spelling.replace('|', "\\|"))
}

fn main() {
    const SPEC_PATH: &str = "grammar/v1.lex";
    println!("cargo:rerun-if-changed={SPEC_PATH}");
    let spec = fs::read_to_string(SPEC_PATH).expect("read normative Kotodama V1 lexical grammar");
    let mut keywords = Vec::<(String, String)>::new();
    let mut operators = Vec::<(String, String)>::new();
    let mut seen_spellings = BTreeSet::new();

    for (line_index, raw_line) in spec.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let columns = raw_line.split('\t').collect::<Vec<_>>();
        match columns.as_slice() {
            ["keyword", spelling, variant] => {
                assert!(
                    !spelling.is_empty(),
                    "empty keyword on line {}",
                    line_index + 1
                );
                assert!(
                    variant
                        .chars()
                        .all(|character| character.is_ascii_alphanumeric())
                        && variant
                            .chars()
                            .next()
                            .is_some_and(|character| character.is_ascii_uppercase()),
                    "invalid token variant `{variant}` on line {}",
                    line_index + 1
                );
                assert!(
                    seen_spellings.insert((*spelling).to_owned()),
                    "duplicate lexical spelling `{spelling}` on line {}",
                    line_index + 1
                );
                keywords.push(((*spelling).to_owned(), (*variant).to_owned()));
            }
            ["operator", spelling, variant] => {
                assert!(
                    !spelling.is_empty(),
                    "empty operator on line {}",
                    line_index + 1
                );
                assert!(
                    variant
                        .chars()
                        .all(|character| character.is_ascii_alphanumeric())
                        && variant
                            .chars()
                            .next()
                            .is_some_and(|character| character.is_ascii_uppercase()),
                    "invalid syntax kind `{variant}` on line {}",
                    line_index + 1
                );
                assert!(
                    seen_spellings.insert((*spelling).to_owned()),
                    "duplicate lexical spelling `{spelling}` on line {}",
                    line_index + 1
                );
                operators.push(((*spelling).to_owned(), (*variant).to_owned()));
            }
            _ => panic!(
                "invalid lexical grammar record on line {}: expected tab-separated `keyword<TAB>spelling<TAB>TokenVariant` or `operator<TAB>spelling<TAB>SyntaxKind`",
                line_index + 1
            ),
        }
    }

    for (variant, expected) in [
        ("Seiyaku", ["seiyaku", "誓約"]),
        ("Kotoage", ["kotoage", "言挙げ"]),
        ("Hajimari", ["hajimari", "始まり"]),
        ("Kaizen", ["kaizen", "改善"]),
    ] {
        let actual = keywords
            .iter()
            .filter_map(|(spelling, current_variant)| {
                (current_variant == variant).then_some(spelling.as_str())
            })
            .collect::<Vec<_>>();
        assert_eq!(
            actual.as_slice(),
            expected.as_slice(),
            "the `{variant}` feature must have exactly its romanized and Japanese spellings"
        );
    }
    for forbidden in ["contract", "entry", "init", "upgrade"] {
        assert!(
            !keywords.iter().any(|(spelling, _)| spelling == forbidden),
            "English compatibility alias `{forbidden}` must not enter Kotodama V1"
        );
    }

    let mut generated = String::from(
        "// @generated by crates/kotodama_lang/build.rs from grammar/v1.lex.\n\
         // Do not edit this file directly.\n\n\
         define_v1_keywords! {\n",
    );
    for (spelling, variant) in &keywords {
        writeln!(&mut generated, "    {spelling:?} => {variant},")
            .expect("write generated keyword table");
    }
    generated.push_str("}\n\n");
    generated.push_str(
        "/// Canonical V1 operator and punctuation spellings generated for language tooling.\n\
         pub const V1_OPERATORS: &[&str] = &[\n",
    );
    for (spelling, _) in &operators {
        writeln!(&mut generated, "    {spelling:?},").expect("write generated operator table");
    }
    generated.push_str("];\n\n");

    let mut sorted_operator_kinds = operators.clone();
    sorted_operator_kinds.sort_unstable_by(|left, right| {
        right
            .0
            .len()
            .cmp(&left.0.len())
            .then_with(|| left.0.cmp(&right.0))
    });
    generated.push_str(
        "/// Longest-first scanner table generated from the normative V1 grammar.\n\
         pub(crate) const V1_PUNCTUATION_KINDS: &[(&str, SyntaxKind)] = &[\n",
    );
    for (spelling, variant) in &sorted_operator_kinds {
        writeln!(&mut generated, "    ({spelling:?}, SyntaxKind::{variant}),")
            .expect("write generated punctuation scanner table");
    }
    generated.push_str("];\n\n");

    let keyword_pattern = format!(
        r"(?<![\p{{L}}\p{{N}}_])(?:{})(?![\p{{L}}\p{{N}}_])",
        keywords
            .iter()
            .map(|(spelling, _)| regex_escape_literal(spelling))
            .collect::<Vec<_>>()
            .join("|")
    );
    let operator_pattern = format!(
        "(?:{})",
        sorted_operator_kinds
            .iter()
            .map(|(spelling, _)| regex_escape_literal(spelling))
            .collect::<Vec<_>>()
            .join("|")
    );
    writeln!(
        &mut generated,
        "/// Generated TextMate/LSP matcher for canonical V1 keywords.\npub const V1_KEYWORD_EDITOR_PATTERN: &str = {keyword_pattern:?};"
    )
    .expect("write generated keyword editor pattern");
    writeln!(
        &mut generated,
        "/// Generated TextMate/LSP matcher for canonical V1 operators.\npub const V1_OPERATOR_EDITOR_PATTERN: &str = {operator_pattern:?};"
    )
    .expect("write generated operator editor pattern");

    let mut keyword_docs = String::from("| Spelling | Token |\n| --- | --- |\n");
    for (spelling, variant) in &keywords {
        writeln!(
            &mut keyword_docs,
            "| {} | `{variant}` |",
            markdown_code(spelling)
        )
        .expect("write generated keyword documentation");
    }
    let mut operator_docs = String::from("| Spelling |\n| --- |\n");
    for (spelling, _) in &operators {
        writeln!(&mut operator_docs, "| {} |", markdown_code(spelling))
            .expect("write generated operator documentation");
    }
    writeln!(
        &mut generated,
        "/// Generated normative Markdown keyword table.\npub const V1_KEYWORD_DOC_TABLE: &str = {keyword_docs:?};"
    )
    .expect("write generated keyword documentation constant");
    writeln!(
        &mut generated,
        "/// Generated normative Markdown operator table.\npub const V1_OPERATOR_DOC_TABLE: &str = {operator_docs:?};"
    )
    .expect("write generated operator documentation constant");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo supplies OUT_DIR"));
    fs::write(out_dir.join("kotodama_v1_lexical.rs"), generated)
        .expect("write generated Kotodama lexical tables");
    generate_messages(&out_dir);
}
