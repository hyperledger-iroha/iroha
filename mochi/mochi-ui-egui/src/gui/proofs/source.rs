//! Source excerpts and Lean statements: light syntax coloring and the span of one clause.
//!
//! Coloring is presentation only; the compiler and Lean own the languages.

use crate::gui::theme::Palette;
use eframe::egui::{Color32, FontId, Stroke, TextFormat, text::LayoutJob};
use mochi_core::proofs::SourceLocation;
use std::ops::Range;

/// Lines shown before and after the highlighted clause.
const CONTEXT: usize = 4;
/// Most lines of one excerpt.
const MAX_LINES: usize = 24;
/// Longest clause highlighted, in bytes.
const MAX_CLAUSE: usize = 8 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Language {
    Kotodama,
    Lean,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Token {
    Plain,
    /// A contract clause or a quantifier.
    Pledge,
    Keyword,
    Type,
    Literal,
    Comment,
}

/// Keywords whose parenthesized condition is one clause.
const CLAUSES: &[&str] = &["requires", "ensures", "invariant", "prove"];

const PLEDGES: &[&str] = &[
    "requires",
    "ensures",
    "invariant",
    "prove",
    "forall",
    "exists",
    "old",
    "result",
    "sum",
    "implies",
    "verified",
];

/// The branded keywords are the developer's own spelling; both scripts are the same token.
const KOTODAMA: &[&str] = &[
    "seiyaku",
    "誓約",
    "kotoage",
    "言挙げ",
    "hajimari",
    "始まり",
    "kaizen",
    "改善",
    "view",
    "fn",
    "state",
    "permission",
    "authorize",
    "error",
    "enum",
    "struct",
    "let",
    "if",
    "else",
    "for",
    "in",
    "match",
    "return",
    "true",
    "false",
    "anyone",
    "const",
    "use",
    "require",
    "expect",
];

const LEAN: &[&str] = &[
    "theorem", "def", "fun", "let", "if", "then", "else", "match", "with", "do", "some", "none",
    "True", "False",
];

const KOTODAMA_TYPES: &[&str] = &[
    "int", "decimal", "quantity", "bool", "string", "bytes", "Unit",
];

fn word_token(language: Language, word: &str) -> Token {
    let capitalized = word.chars().next().is_some_and(char::is_uppercase);
    match language {
        Language::Kotodama if PLEDGES.contains(&word) => Token::Pledge,
        Language::Kotodama if KOTODAMA.contains(&word) => Token::Keyword,
        Language::Kotodama if KOTODAMA_TYPES.contains(&word) || capitalized => Token::Type,
        Language::Lean if LEAN.contains(&word) => Token::Keyword,
        Language::Lean if capitalized => Token::Type,
        _ => Token::Plain,
    }
}

/// Split one line into colored byte ranges that cover it exactly.
fn tokens(language: Language, line: &str) -> Vec<(Range<usize>, Token)> {
    let mut out: Vec<(Range<usize>, Token)> = Vec::new();
    let mut push = |range: Range<usize>, token: Token| {
        if let Some((last, kind)) = out.last_mut()
            && *kind == token
        {
            last.end = range.end;
            return;
        }
        out.push((range, token));
    };
    let comment = if language == Language::Kotodama {
        "//"
    } else {
        "--"
    };
    let mut rest = line.char_indices().peekable();
    while let Some((start, character)) = rest.next() {
        if line[start..].starts_with(comment) {
            push(start..line.len(), Token::Comment);
            break;
        }
        if character == '"' {
            let mut end = line.len();
            let mut escaped = false;
            for (index, inner) in rest.by_ref() {
                if inner == '"' && !escaped {
                    end = index + 1;
                    break;
                }
                escaped = inner == '\\' && !escaped;
            }
            push(start..end, Token::Literal);
            continue;
        }
        let in_word = |c: char| c.is_alphanumeric() || c == '_' || c == '\'';
        if character.is_alphanumeric() || character == '_' {
            let mut end = start + character.len_utf8();
            while let Some((index, next)) = rest.peek().copied() {
                if !in_word(next) {
                    break;
                }
                end = index + next.len_utf8();
                rest.next();
            }
            let word = &line[start..end];
            let token = if character.is_ascii_digit() {
                Token::Literal
            } else {
                word_token(language, word)
            };
            push(start..end, token);
            continue;
        }
        let token = match character {
            '∀' | '∃' | '→' | '↔' | '∧' | '∨' | '¬' | 'λ' if language == Language::Lean => {
                Token::Pledge
            }
            '#' if language == Language::Kotodama => Token::Pledge,
            _ => Token::Plain,
        };
        push(start..start + character.len_utf8(), token);
    }
    out
}

fn color(palette: &Palette, token: Token) -> Color32 {
    match token {
        Token::Plain => palette.text,
        Token::Pledge => palette.sakura,
        Token::Keyword => palette.fuji,
        Token::Type => palette.sky,
        Token::Literal => palette.matcha,
        Token::Comment => palette.muted,
    }
}

/// One line of code as a layout job; `marked` bytes get a tinted background.
pub(super) fn line_job(
    palette: &Palette,
    language: Language,
    line: &str,
    marked: Option<Range<usize>>,
    size: f32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font = FontId::monospace(size);
    for (range, token) in tokens(language, line) {
        let mut cuts = vec![range.start, range.end];
        if let Some(marked) = &marked {
            cuts.extend(
                [marked.start, marked.end]
                    .into_iter()
                    .filter(|cut| range.contains(cut)),
            );
        }
        cuts.sort_unstable();
        cuts.dedup();
        for pair in cuts.windows(2) {
            let inside = marked
                .as_ref()
                .is_some_and(|marked| marked.start <= pair[0] && pair[1] <= marked.end);
            job.append(
                &line[pair[0]..pair[1]],
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    color: color(palette, token),
                    background: if inside {
                        palette.sakura_soft
                    } else {
                        Color32::TRANSPARENT
                    },
                    underline: if inside {
                        Stroke::new(1.0, palette.sakura.gamma_multiply(0.45))
                    } else {
                        Stroke::NONE
                    },
                    ..TextFormat::default()
                },
            );
        }
    }
    job
}

/// Byte offset of a one-based line and column, clamped to the line.
fn offset(text: &str, location: &SourceLocation) -> Option<usize> {
    let mut start = 0;
    for _ in 1..location.line {
        start += text[start..].find('\n')? + 1;
    }
    let line = text[start..].split('\n').next().unwrap_or("");
    Some(
        line.char_indices()
            .nth(location.column - 1)
            .map_or(start + line.len(), |(index, _)| start + index),
    )
}

/// Find the clause whose opening parenthesis encloses the verifier's source position.
fn enclosing_clause(text: &str, offset: usize) -> Option<usize> {
    let first = text.ceil_char_boundary(offset.saturating_sub(MAX_CLAUSE));
    let prefix = &text[first..offset];
    let identifier = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut closed = 0_usize;
    for (at, ch) in prefix.char_indices().rev() {
        match ch {
            ';' | '{' | '}' => break,
            ')' => closed += 1,
            '(' if closed > 0 => closed -= 1,
            '(' => {
                let before = prefix[..at].trim_end();
                let head = before.trim_end_matches(identifier);
                let word = &before[head.len()..];
                if CLAUSES.contains(&word) {
                    return Some(first + head.len());
                }
                // A named invariant places its name between the keyword and the condition.
                let before_name = head.trim_end();
                let head = before_name.trim_end_matches(identifier);
                if !word.is_empty() && &before_name[head.len()..] == "invariant" {
                    return Some(first + head.len());
                }
            }
            _ => {}
        }
    }
    None
}

/// Bytes of the clause or expression a location points at: `ensures( … )` including its balanced
/// parentheses, whether the location names the keyword or the condition inside, `invariant
/// name( … )`, or the rest of the statement.
pub(super) fn clause(text: &str, location: &SourceLocation) -> Option<Range<usize>> {
    let start = offset(text, location)?;
    let start = enclosing_clause(text, start).unwrap_or(start);
    let tail = &text[start..];
    let mut depth = 0_usize;
    let word = tail
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .map_or(tail, |end| &tail[..end]);
    let pledge = CLAUSES.contains(&word);
    for (index, character) in tail.char_indices() {
        if index > MAX_CLAUSE {
            return Some(start..start + index);
        }
        match character {
            '{' | ';' if depth == 0 => return Some(start..start + index),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                let Some(inner) = depth.checked_sub(1) else {
                    return Some(start..start + index);
                };
                depth = inner;
                if depth == 0 && pledge {
                    return Some(start..start + index + 1);
                }
            }
            '\n' if depth == 0 && !pledge => return Some(start..start + index),
            _ => {}
        }
    }
    Some(start..text.len())
}

/// One line of an excerpt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ExcerptLine {
    pub(super) number: usize,
    pub(super) text: String,
    /// Highlighted bytes of this line.
    pub(super) marked: Option<Range<usize>>,
}

/// The lines around a location with its clause marked.
pub(super) fn excerpt(text: &str, location: &SourceLocation) -> Vec<ExcerptLine> {
    let Some(marked) = clause(text, location) else {
        return Vec::new();
    };
    let first_marked = 1 + text[..marked.start].matches('\n').count();
    let last = first_marked + text[marked.clone()].matches('\n').count();
    let first = first_marked.saturating_sub(CONTEXT).max(1);
    let mut start = 0;
    let mut out = Vec::new();
    for (index, line) in text.split('\n').enumerate() {
        let number = index + 1;
        let end = start + line.len();
        if number > last + CONTEXT || out.len() >= MAX_LINES {
            break;
        }
        if number >= first {
            let from = marked.start.max(start);
            let to = marked.end.min(end);
            // Leading indentation inside a multi-line clause stays unmarked.
            let from =
                from + text[from.min(to)..to].len() - text[from.min(to)..to].trim_start().len();
            out.push(ExcerptLine {
                number,
                text: line.trim_end_matches('\r').to_owned(),
                marked: (from < to).then(|| from - start..to - start),
            });
        }
        start = end + 1;
    }
    // A file's trailing newline is not a line worth showing.
    while out
        .last()
        .is_some_and(|line| line.text.trim().is_empty() && line.number > last)
    {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVINGS: &str = include_str!("../../../../fixtures/proofs/savings.ko");
    const AUCTION: &str = include_str!("../../../../fixtures/proofs/auction.ko");
    const TWO_LINE_PLEDGE: &str = "ensures(ledger::asset::balance(account: seller, asset_definition: currency) ==\n            old(ledger::asset::balance(account: seller, asset_definition: currency)) + old(highest))";

    fn at(text: &str, needle: &str) -> SourceLocation {
        let offset = text.find(needle).unwrap();
        let line = text[..offset].matches('\n').count() + 1;
        let column = offset - text[..offset].rfind('\n').map_or(0, |index| index + 1) + 1;
        SourceLocation {
            file: "x.ko".into(),
            line,
            column,
        }
    }

    #[test]
    fn clauses_span_their_balanced_parentheses() {
        let marked = |text: &str, needle: &str| {
            let range = clause(text, &at(text, needle)).unwrap();
            text[range].to_owned()
        };
        assert_eq!(
            marked(SAVINGS, "ensures(total == old(total) + amount)"),
            "ensures(total == old(total) + amount)"
        );
        assert_eq!(
            marked(SAVINGS, "invariant backed"),
            "invariant backed(sum(balances) == total)"
        );
        assert_eq!(
            marked(SAVINGS, "total = total - amount"),
            "total = total - amount"
        );
        assert_eq!(marked(AUCTION, "size * days * days"), "size * days * days");
        // The verifier points at the condition; the whole clause around it is marked.
        for needle in ["ensures(ledger", "ledger::asset::balance("] {
            assert_eq!(marked(TWO_LINE_PLEDGE, needle), TWO_LINE_PLEDGE);
        }
        let formatted = marked(AUCTION, "ensures(\n");
        assert!(
            formatted.starts_with("ensures(\n")
                && formatted.ends_with("+ old(highest),\n        )")
        );
        assert_eq!(formatted.lines().count(), 5);
        for needle in ["ledger::asset::balance(", "old(highest),"] {
            assert_eq!(marked(AUCTION, needle), formatted);
        }
        assert_eq!(marked("my_ensures(\n    owed\n)", "owed"), "owed");
        assert_eq!(
            marked("requires(ok) {\n    return balance(owner);\n}", "balance"),
            "balance(owner)"
        );
        assert_eq!(
            marked(SAVINGS, "sum(balances) == total"),
            "invariant backed(sum(balances) == total)"
        );
        assert_eq!(
            marked(SAVINGS, "SavingsError::Insufficient)"),
            "requires(balances.get(owner).unwrap_or(0) >= amount, SavingsError::Insufficient)"
        );
    }

    #[test]
    fn locations_outside_the_text_yield_no_excerpt() {
        let missing = SourceLocation {
            file: "x.ko".into(),
            line: 9_999,
            column: 1,
        };
        assert!(clause(SAVINGS, &missing).is_none());
        assert!(excerpt(SAVINGS, &missing).is_empty());
        let wide = SourceLocation {
            file: "x.ko".into(),
            line: 1,
            column: 9_999,
        };
        assert!(clause(SAVINGS, &wide).is_some_and(|range| range.is_empty() || range.end > 0));
        assert!(excerpt("", &wide).len() <= 1);
    }

    #[test]
    fn excerpts_keep_context_and_mark_only_the_clause() {
        let lines = excerpt(TWO_LINE_PLEDGE, &at(TWO_LINE_PLEDGE, "ensures(ledger"));
        let marked = lines
            .iter()
            .filter(|line| line.marked.is_some())
            .collect::<Vec<_>>();
        assert_eq!(marked.len(), 2);
        assert!(marked[0].text.trim_start().starts_with("ensures(ledger"));
        let second = marked[1].marked.clone().unwrap();
        assert_eq!(
            &marked[1].text[second],
            "old(ledger::asset::balance(account: seller, asset_definition: currency)) + old(highest))"
        );
        let lines = excerpt(AUCTION, &at(AUCTION, "ledger::asset::balance("));
        assert_eq!(lines, excerpt(AUCTION, &at(AUCTION, "ensures(\n")));
        let marked: Vec<_> = lines
            .iter()
            .filter_map(|line| line.marked.as_ref().map(|range| &line.text[range.clone()]))
            .collect();
        assert_eq!(marked.len(), 5);
        assert_eq!(marked[0], "ensures(");
        assert_eq!(marked[3], "+ old(highest),");
        assert_eq!(marked[4], ")");
        assert!(lines.len() <= MAX_LINES && lines.len() > 6);
        assert!(
            lines
                .windows(2)
                .all(|pair| pair[1].number == pair[0].number + 1)
        );
    }

    #[test]
    fn tokens_cover_every_byte_of_every_line() {
        for (language, text) in [
            (Language::Kotodama, SAVINGS),
            (Language::Kotodama, AUCTION),
            (
                Language::Kotodama,
                "誓約 Café { // 言挙げ\n let x = \"a\\\"b\";",
            ),
            (
                Language::Lean,
                "∀ (w w' : World State), exec.run w = .ok ((), w') ↔ w.fam = s -- note",
            ),
        ] {
            for line in text.split('\n') {
                let tokens = tokens(language, line);
                let mut end = 0;
                for (range, _) in &tokens {
                    assert_eq!(range.start, end, "{line}");
                    end = range.end;
                }
                assert_eq!(end, line.len(), "{line}");
            }
        }
        let keyword = tokens(Language::Kotodama, "誓約 Savings");
        assert_eq!(keyword[0].1, Token::Keyword);
        assert_eq!(tokens(Language::Kotodama, "ensures(x)")[0].1, Token::Pledge);
        assert_eq!(tokens(Language::Lean, "∀ x")[0].1, Token::Pledge);
    }

    #[test]
    fn marked_bytes_keep_the_line_text_intact() {
        let line = "        ensures(total == old(total))";
        let job = line_job(
            &crate::gui::theme::LIGHT,
            Language::Kotodama,
            line,
            Some(8..line.len()),
            12.0,
        );
        assert_eq!(job.text, line);
        assert!(
            job.sections
                .iter()
                .any(|section| section.format.background == crate::gui::theme::LIGHT.sakura_soft)
        );
        assert!(
            job.sections[0].format.background == Color32::TRANSPARENT,
            "indentation stays unmarked"
        );
    }
}
