pub use iroha_i18n::Language;
use iroha_i18n::wrap_placeholder;

include!(concat!(env!("OUT_DIR"), "/kotodama_messages_v1.rs"));

/// Detect the best-fit language from overrides and environment.
pub fn detect_language() -> Language {
    iroha_i18n::detect_language(None)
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

#[derive(Clone, Copy)]
struct Messages(usize);

impl Messages {
    fn get(self, slot: MessageSlot) -> &'static str {
        let index = self.0 * KOTODAMA_MESSAGE_FIELD_COUNT + slot as usize;
        let start = KOTODAMA_MESSAGE_OFFSETS[index] as usize;
        let end = KOTODAMA_MESSAGE_OFFSETS[index + 1] as usize;
        std::str::from_utf8(&KOTODAMA_MESSAGE_BLOB[start..end])
            .expect("build-validated Kotodama translation UTF-8")
    }
}

fn messages_for(lang: Language) -> Messages {
    let index = kotodama_message_language_index(lang);
    debug_assert!(index < KOTODAMA_MESSAGE_LANGUAGE_COUNT);
    Messages(index)
}

fn render_template(
    template: &str,
    replacements: &[(&str, &str)],
    language: Language,
) -> Option<String> {
    let mut result = template.to_string();
    let mut template_remainder = template.to_string();
    for (key, value) in replacements {
        let marker = format!("{{{key}}}");
        if !template_remainder.contains(&marker) {
            return None;
        }
        let replacement = wrap_placeholder(language, value);
        result = result.replace(&marker, replacement.as_ref());
        template_remainder = template_remainder.replace(&marker, "");
    }
    if !replacements.is_empty()
        && !template_remainder.contains('{')
        && !template_remainder.contains('}')
    {
        Some(result)
    } else {
        None
    }
}

pub fn translate(lang: Language, msg: Message) -> String {
    let msgs = messages_for(lang);
    match msg {
        Message::NoFunctions => msgs.get(MessageSlot::NoFunctions).to_string(),
        Message::UnsupportedBinaryOp(op) => {
            let template = msgs.get(MessageSlot::UnsupportedBinaryOp);
            render_template(template, &[("op", op)], lang)
                .unwrap_or_else(|| format!("{} {}", template, wrap_placeholder(lang, op)))
        }
        Message::UnknownParam(name) => {
            let template = msgs.get(MessageSlot::UnknownParam);
            render_template(template, &[("name", name)], lang)
                .unwrap_or_else(|| format!("{} {}", template, wrap_placeholder(lang, name)))
        }
        Message::ReadFile(path, err) => {
            let template = msgs.get(MessageSlot::ReadFile);
            render_template(template, &[("path", path), ("error", err)], lang).unwrap_or_else(
                || {
                    format!(
                        "{} {}: {}",
                        template,
                        wrap_placeholder(lang, path),
                        wrap_placeholder(lang, err)
                    )
                },
            )
        }
        Message::ParserError(e) => {
            let template = msgs.get(MessageSlot::ParserError);
            render_template(template, &[("error", e)], lang)
                .unwrap_or_else(|| format!("{}: {}", template, wrap_placeholder(lang, e)))
        }
        Message::SemanticError(e) => {
            let template = msgs.get(MessageSlot::SemanticError);
            render_template(template, &[("error", e)], lang)
                .unwrap_or_else(|| format!("{}: {}", template, wrap_placeholder(lang, e)))
        }
        Message::LintUnusedState { name } => {
            let template = msgs.get(MessageSlot::LintUnusedState);
            render_template(template, &[("name", name)], lang).unwrap_or_else(|| {
                format!(
                    "state {} is declared but never used",
                    wrap_placeholder(lang, name)
                )
            })
        }
        Message::LintStateShadowed {
            func,
            name,
            context,
        } => {
            let template = match context {
                StateShadowContext::Parameter => msgs.get(MessageSlot::LintStateShadowedParam),
                StateShadowContext::Binding => msgs.get(MessageSlot::LintStateShadowedBinding),
                StateShadowContext::MapBinding => {
                    msgs.get(MessageSlot::LintStateShadowedMapBinding)
                }
            };
            render_template(template, &[("func", func), ("name", name)], lang).unwrap_or_else(
                || {
                    format!(
                        "state shadowed: {} in {}",
                        wrap_placeholder(lang, name),
                        wrap_placeholder(lang, func),
                    )
                },
            )
        }
        Message::LintUnusedParameter { func, name } => {
            let template = msgs.get(MessageSlot::LintUnusedParameter);
            render_template(template, &[("func", func), ("name", name)], lang).unwrap_or_else(
                || {
                    format!(
                        "unused parameter {} in {}",
                        wrap_placeholder(lang, name),
                        wrap_placeholder(lang, func)
                    )
                },
            )
        }
        Message::LintUnreachableAfterReturn { context } => {
            let template = msgs.get(MessageSlot::LintUnreachableAfterReturn);
            render_template(template, &[("context", context)], lang).unwrap_or_else(|| {
                format!(
                    "unreachable statement after return in {}",
                    wrap_placeholder(lang, context)
                )
            })
        }
        Message::LintOk => msgs.get(MessageSlot::LintOk).to_string(),
        Message::LintUsage => msgs.get(MessageSlot::LintUsage).to_string(),
        Message::LintUsageHelp => msgs.get(MessageSlot::LintUsageHelp).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_messages_cover_every_language_and_field() {
        let slots = [
            MessageSlot::NoFunctions,
            MessageSlot::UnsupportedBinaryOp,
            MessageSlot::UnknownParam,
            MessageSlot::ReadFile,
            MessageSlot::ParserError,
            MessageSlot::SemanticError,
            MessageSlot::LintUnusedState,
            MessageSlot::LintStateShadowedParam,
            MessageSlot::LintStateShadowedBinding,
            MessageSlot::LintStateShadowedMapBinding,
            MessageSlot::LintUnusedParameter,
            MessageSlot::LintUnreachableAfterReturn,
            MessageSlot::LintOk,
            MessageSlot::LintUsage,
            MessageSlot::LintUsageHelp,
        ];

        assert_eq!(Language::ALL.len(), KOTODAMA_MESSAGE_LANGUAGE_COUNT);
        assert_eq!(slots.len(), KOTODAMA_MESSAGE_FIELD_COUNT);
        assert_eq!(
            KOTODAMA_MESSAGE_OFFSETS.len(),
            Language::ALL.len() * slots.len() + 1
        );
        assert_eq!(
            KOTODAMA_MESSAGE_OFFSETS
                .last()
                .copied()
                .map(|offset| offset as usize),
            Some(KOTODAMA_MESSAGE_BLOB.len())
        );
        for &language in Language::ALL {
            let messages = messages_for(language);
            for &slot in &slots {
                assert!(!messages.get(slot).is_empty());
            }
        }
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
    fn template_rendering_rejects_missing_or_unknown_markers() {
        assert!(
            render_template(
                "semantic error",
                &[("error", "invalid JSON")],
                Language::English,
            )
            .is_none()
        );
        assert!(
            render_template(
                "semantic error: {error} {unknown}",
                &[("error", "invalid JSON")],
                Language::English,
            )
            .is_none()
        );
    }
}
