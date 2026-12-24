//! Convert Rust identifiers with the `rename_all` naming rules.

use syn::LitStr;

#[derive(Clone, Copy)]
pub enum RenameRule {
    Lowercase,
    Uppercase,
    SnakeCase,
    ScreamingSnakeCase,
    KebabCase,
    ScreamingKebabCase,
    CamelCase,
    PascalCase,
}

impl RenameRule {
    pub fn parse(name: &LitStr) -> syn::Result<Self> {
        Ok(match name.value().as_str() {
            "lowercase" => Self::Lowercase,
            "UPPERCASE" => Self::Uppercase,
            "snake_case" => Self::SnakeCase,
            "SCREAMING_SNAKE_CASE" => Self::ScreamingSnakeCase,
            "kebab-case" => Self::KebabCase,
            "SCREAMING-KEBAB-CASE" => Self::ScreamingKebabCase,
            "camelCase" => Self::CamelCase,
            "PascalCase" => Self::PascalCase,
            other => {
                return Err(syn::Error::new_spanned(
                    name,
                    format!("unsupported rename_all value `{other}`"),
                ));
            }
        })
    }

    pub fn apply(self, ident: &str) -> String {
        match self {
            Self::Lowercase => ident.to_ascii_lowercase(),
            Self::Uppercase => ident.to_ascii_uppercase(),
            Self::SnakeCase => words(ident).join("_"),
            Self::ScreamingSnakeCase => words(ident).join("_").to_ascii_uppercase(),
            Self::KebabCase => words(ident).join("-"),
            Self::ScreamingKebabCase => words(ident).join("-").to_ascii_uppercase(),
            Self::CamelCase => {
                let mut words = words(ident).into_iter();
                let first = words.next().unwrap_or_default();
                words.fold(first, push_capitalized)
            }
            Self::PascalCase => words(ident)
                .into_iter()
                .fold(String::new(), push_capitalized),
        }
    }
}

fn push_capitalized(mut name: String, word: String) -> String {
    let mut chars = word.chars();
    name.extend(chars.next().into_iter().flat_map(char::to_uppercase));
    name.push_str(chars.as_str());
    name
}

/// Split an identifier into lowercase words at separators and case changes.
fn words(ident: &str) -> Vec<String> {
    let mut chars = ident.chars().peekable();
    let mut result = Vec::new();
    let mut current = String::new();
    let mut previous: Option<char> = None;

    while let Some(ch) = chars.next() {
        if matches!(ch, '_' | '-') {
            if !current.is_empty() {
                result.push(std::mem::take(&mut current));
            }
            previous = None;
            continue;
        }
        // `fooBar`, `v2Next`, and the last capital of `HTTPServer` start a word.
        let starts_word = ch.is_uppercase()
            && previous.is_some_and(|previous| {
                previous.is_lowercase()
                    || previous.is_ascii_digit()
                    || (previous.is_uppercase()
                        && chars.peek().is_some_and(|next| next.is_lowercase()))
            });
        if starts_word {
            result.push(std::mem::take(&mut current));
        }
        if ch.is_uppercase() {
            current.extend(ch.to_lowercase());
        } else {
            current.push(ch);
        }
        previous = Some(ch);
    }
    if !current.is_empty() {
        result.push(current);
    }
    result
}

#[cfg(test)]
mod tests {
    use syn::parse_quote;

    use super::RenameRule;

    #[test]
    fn every_rule_splits_words_at_separators_and_case_changes() {
        for (ident, snake, camel, pascal) in [
            ("field_name", "field_name", "fieldName", "FieldName"),
            (
                "_leading__twice_",
                "leading_twice",
                "leadingTwice",
                "LeadingTwice",
            ),
            ("NewView", "new_view", "newView", "NewView"),
            ("HTTPServer", "http_server", "httpServer", "HttpServer"),
            ("parseHTTP", "parse_http", "parseHttp", "ParseHttp"),
            ("v2Next", "v2_next", "v2Next", "V2Next"),
            ("ID", "id", "id", "Id"),
            ("", "", "", ""),
        ] {
            let expected = [
                ("lowercase", ident.to_lowercase()),
                ("UPPERCASE", ident.to_uppercase()),
                ("snake_case", snake.to_owned()),
                ("SCREAMING_SNAKE_CASE", snake.to_uppercase()),
                ("kebab-case", snake.replace('_', "-")),
                (
                    "SCREAMING-KEBAB-CASE",
                    snake.replace('_', "-").to_uppercase(),
                ),
                ("camelCase", camel.to_owned()),
                ("PascalCase", pascal.to_owned()),
            ];
            for (name, expected) in expected {
                let rule = RenameRule::parse(&parse_quote!(#name)).expect("supported rule");
                assert_eq!(rule.apply(ident), expected, "{name} of `{ident}`");
            }
        }
    }
}
