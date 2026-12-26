//! Localized Kotodama compiler and lint diagnostics.
#[cfg(test)]
mod generator;

pub use iroha_i18n::Language;
use iroha_i18n::wrap_placeholder;

include!(concat!(env!("OUT_DIR"), "/kotodama_i18n_v1.rs"));

/// Detect the best-fit language from overrides and environment.
pub fn detect_language() -> Language {
    iroha_i18n::detect_language(None)
}
/// Attach a translated message to a diagnostic whose `message` is the
/// canonical English text.
///
/// Machine-readable output keeps the English message; the translation is
/// shown to humans only when it covers all of the diagnostic's prose (see
/// [`crate::diagnostic::Diagnostic::presented_text`]). Nothing is attached for
/// English or when the translation fell back to the English text.
#[must_use]
pub fn with_translation(
    diagnostic: crate::diagnostic::Diagnostic,
    language: Language,
    translated: String,
) -> crate::diagnostic::Diagnostic {
    if language == Language::English || translated == diagnostic.message {
        return diagnostic;
    }
    diagnostic.with_localized(language.tag(), translated, None)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateShadowContext {
    Parameter,
    Binding,
    MapBinding,
}
pub enum Message<'a> {
    NoFunctions,
    UnsupportedBinaryOp(&'a str),
    UnknownParam(&'a str),
    ReadFile(&'a str, &'a str),
    ParserError(&'a str),
    SemanticError(&'a str),
    LintUnusedState {
        name: &'a str,
    },
    LintStateShadowed {
        func: &'a str,
        name: &'a str,
        context: StateShadowContext,
    },
    LintUnusedParameter {
        func: &'a str,
        name: &'a str,
    },
    LintUnreachableAfterReturn {
        context: &'a str,
    },
    LintOk,
    LintUsage,
    LintUsageHelp,
}
/// Render a message using the placeholders checked by the translation generator.
pub fn translate(lang: Language, msg: Message) -> String {
    let messages = messages_for(lang);
    let value = |text| wrap_placeholder(lang, text);
    match msg {
        Message::NoFunctions => messages.no_functions.to_owned(),
        Message::UnsupportedBinaryOp(op) => {
            messages.unsupported_binary_op.replace("{op}", &value(op))
        }
        Message::UnknownParam(name) => messages.unknown_param.replace("{name}", &value(name)),
        Message::ReadFile(path, error) => messages
            .read_file
            .replace("{path}", &value(path))
            .replace("{error}", &value(error)),
        Message::ParserError(error) => messages.parser_error.replace("{error}", &value(error)),
        Message::SemanticError(error) => messages.semantic_error.replace("{error}", &value(error)),
        Message::LintUnusedState { name } => {
            messages.lint_unused_state.replace("{name}", &value(name))
        }
        Message::LintStateShadowed {
            func,
            name,
            context,
        } => {
            let template = match context {
                StateShadowContext::Parameter => messages.lint_state_shadowed_param,
                StateShadowContext::Binding => messages.lint_state_shadowed_binding,
                StateShadowContext::MapBinding => messages.lint_state_shadowed_map_binding,
            };
            template
                .replace("{func}", &value(func))
                .replace("{name}", &value(name))
        }
        Message::LintUnusedParameter { func, name } => messages
            .lint_unused_parameter
            .replace("{func}", &value(func))
            .replace("{name}", &value(name)),
        Message::LintUnreachableAfterReturn { context } => messages
            .lint_unreachable_after_return
            .replace("{context}", &value(context)),
        Message::LintOk => messages.lint_ok.to_owned(),
        Message::LintUsage => messages.lint_usage.to_owned(),
        Message::LintUsageHelp => messages.lint_usage_help.to_owned(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostic::{Diagnostic, DiagnosticBundle, DiagnosticPhase};
    #[test]
    fn translations_never_replace_the_canonical_message_or_mix_languages() {
        let english = translate(
            Language::English,
            Message::LintUnusedParameter {
                func: "run",
                name: "unused",
            },
        );
        let japanese = translate(
            Language::Japanese,
            Message::LintUnusedParameter {
                func: "run",
                name: "unused",
            },
        );
        assert_ne!(english, japanese);
        let base = Diagnostic::warning("K5003", DiagnosticPhase::Semantic, english.clone(), None);
        let localized = with_translation(base.clone(), Language::Japanese, japanese.clone());
        assert_eq!(localized.message, english);
        assert_eq!(
            localized
                .localized
                .as_ref()
                .map(|text| text.language.as_str()),
            Some(Language::Japanese.tag())
        );
        // The registry help is English and untranslated, so humans see the
        // English pair rather than a Japanese message with English help.
        assert_eq!(localized.presented_text().0, english);
        let without_help = Diagnostic {
            help: None,
            ..localized.clone()
        };
        assert_eq!(without_help.presented_text(), (japanese.as_str(), None));
        let rendered = DiagnosticBundle::single(without_help)
            .render_json()
            .expect("JSON");
        assert!(rendered.contains(&format!("\"message\": \"{english}\"")));
        assert!(rendered.contains("\"localized\""));
        assert!(
            with_translation(base.clone(), Language::English, japanese)
                .localized
                .is_none()
        );
        assert!(
            with_translation(base, Language::Japanese, english)
                .localized
                .is_none()
        );
    }
    #[test]
    fn semantic_error_templates_preserve_braces_in_replacement_values() {
        let rendered = translate(
            Language::English,
            Message::SemanticError(r#"invalid JSON literal `{"owner":1}`"#),
        );
        assert_eq!(
            rendered,
            r#"semantic error: invalid JSON literal `{"owner":1}`"#
        );
        assert!(!rendered.contains("{error}"));
    }
    #[test]
    fn every_language_renders_all_columns_of_its_translation_row() {
        use Message::*;
        let table = include_str!("translations/messages.v1.tsv");
        let rows = table
            .lines()
            .skip(2)
            .map(|row| row.split_once('\t').expect("language column"))
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(rows.len(), Language::ALL.len());
        for &language in Language::ALL {
            let row = rows[format!("{language:?}").as_str()];
            let shadow = |context| LintStateShadowed {
                func: "F",
                name: "N",
                context,
            };
            let messages = [
                NoFunctions,
                UnsupportedBinaryOp("O"),
                UnknownParam("N"),
                ReadFile("P", "E"),
                ParserError("E"),
                SemanticError("E"),
                LintUnusedState { name: "N" },
                shadow(StateShadowContext::Parameter),
                shadow(StateShadowContext::Binding),
                shadow(StateShadowContext::MapBinding),
                LintUnusedParameter {
                    func: "F",
                    name: "N",
                },
                LintUnreachableAfterReturn { context: "C" },
                LintOk,
                LintUsage,
                LintUsageHelp,
            ];
            let mut expected = row.to_owned();
            for (key, value) in [
                ("op", "O"),
                ("name", "N"),
                ("path", "P"),
                ("error", "E"),
                ("func", "F"),
                ("context", "C"),
            ] {
                expected =
                    expected.replace(&format!("{{{key}}}"), &wrap_placeholder(language, value));
            }
            let actual = messages
                .map(|message| translate(language, message))
                .join("\t");
            assert_eq!(actual, expected, "{language:?}");
        }
    }
}
