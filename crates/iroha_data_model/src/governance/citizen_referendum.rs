//! Standalone public referenda that a citizen creates.
//!
//! A row here says who asked the question and in which words. The voting window, frozen policy,
//! tally and decision stay in the ordinary standalone referendum with the same selector. A row
//! also changes who may vote: every citizen can, without a permission that names the selector.

use iroha_crypto::Hash;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use super::{decode_governance_proposal_selector_alias_v1, is_valid_governance_selector_v1};
use crate::account::AccountId;

/// Longest title in UTF-8 bytes.
pub const CITIZEN_REFERENDUM_TITLE_MAX_BYTES_V1: usize = 160;
/// Longest question in UTF-8 bytes.
pub const CITIZEN_REFERENDUM_QUESTION_MAX_BYTES_V1: usize = 2_000;

/// A referendum's author and its immutable words.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(name = "iroha_data_model::governance::citizen_referendum::CitizenReferendumV1")]
pub struct CitizenReferendumV1 {
    /// Citizen who created the referendum.
    pub proposer: AccountId,
    /// One-line title.
    pub title: String,
    /// The question that Aye and Nay answer.
    pub question: String,
    /// Digest of a longer document kept off the ledger.
    #[norito(required)]
    pub details_digest: Option<Hash>,
    /// Height of the block that created the referendum.
    pub created_at_height: u64,
}

/// Why the selector or the words of a new referendum are not acceptable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CitizenReferendumTextErrorV1 {
    /// The selector is outside the governance selector grammar.
    #[error("referendum_id is not a governance selector")]
    Selector,
    /// The selector has the shape of a typed proposal identifier.
    #[error("referendum_id must not have the shape of a proposal identifier")]
    ProposalAlias,
    /// The title is empty or too long.
    #[error("title must have 1 to 160 UTF-8 bytes")]
    TitleLength,
    /// The question is empty or too long.
    #[error("question must have 1 to 2000 UTF-8 bytes")]
    QuestionLength,
    /// A text starts or ends with a space or a line break.
    #[error("title and question must not start or end with a space or line break")]
    Padding,
    /// A text holds a control or bidirectional override character.
    #[error("title and question must not hold control or text-direction characters")]
    Character,
}

/// Check the selector and the words of a new referendum.
///
/// The character rules use fixed code point ranges, so every validator reaches the same answer
/// whatever Unicode version it was built with.
///
/// # Errors
/// Returns the first rule that the input breaks.
pub fn validate_citizen_referendum_text_v1(
    referendum_id: &str,
    title: &str,
    question: &str,
) -> Result<(), CitizenReferendumTextErrorV1> {
    use CitizenReferendumTextErrorV1 as E;

    if !is_valid_governance_selector_v1(referendum_id) {
        return Err(E::Selector);
    }
    if decode_governance_proposal_selector_alias_v1(referendum_id).is_some() {
        return Err(E::ProposalAlias);
    }
    if title.is_empty() || title.len() > CITIZEN_REFERENDUM_TITLE_MAX_BYTES_V1 {
        return Err(E::TitleLength);
    }
    if question.is_empty() || question.len() > CITIZEN_REFERENDUM_QUESTION_MAX_BYTES_V1 {
        return Err(E::QuestionLength);
    }
    for (text, multiline) in [(title, false), (question, true)] {
        if text.starts_with([' ', '\n']) || text.ends_with([' ', '\n']) {
            return Err(E::Padding);
        }
        if !text.chars().all(|c| is_displayable(c, multiline)) {
            return Err(E::Character);
        }
    }
    Ok(())
}

const fn is_displayable(c: char, multiline: bool) -> bool {
    match c {
        '\n' => multiline,
        // C0 and C1 controls, line and paragraph separators, and every character that changes
        // the direction of the text around it.
        '\u{0}'..='\u{1f}'
        | '\u{7f}'..='\u{9f}'
        | '\u{061c}'
        | '\u{200e}'..='\u{200f}'
        | '\u{2028}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}' => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::{CitizenReferendumTextErrorV1 as E, *};
    use iroha_crypto::{Algorithm, KeyPair};

    fn check(id: &str, title: &str, question: &str) -> Result<(), E> {
        validate_citizen_referendum_text_v1(id, title, question)
    }

    #[test]
    fn ordinary_text_in_any_script_is_accepted() {
        assert_eq!(
            check("park-lights.2026", "Lights", "On?\nUntil midnight?"),
            Ok(())
        );
        assert_eq!(
            check(
                "公園".len().to_string().as_str(),
                "公園の灯り",
                "点灯しますか"
            ),
            Ok(())
        );
        assert_eq!(check("rtl", "أضواء الحديقة", "هل نبقيها؟"), Ok(()));
        // Joiners shape Persian text and emoji.
        assert_eq!(check("zwj", "می\u{200c}خواهم", "👩\u{200d}🚀?"), Ok(()));
        let title = "t".repeat(CITIZEN_REFERENDUM_TITLE_MAX_BYTES_V1);
        let question = "q".repeat(CITIZEN_REFERENDUM_QUESTION_MAX_BYTES_V1);
        assert_eq!(check("bounds", &title, &question), Ok(()));
    }

    #[test]
    fn selectors_outside_the_grammar_or_shaped_like_a_proposal_are_refused() {
        for id in ["", ".hidden", "a/b", "a b", "é", &"x".repeat(129)] {
            assert_eq!(check(id, "t", "q"), Err(E::Selector), "{id}");
        }
        for id in [
            "ab".repeat(32),
            "AB".repeat(32),
            format!("0x{}", "ab".repeat(32)),
        ] {
            assert_eq!(check(&id, "t", "q"), Err(E::ProposalAlias), "{id}");
        }
    }

    #[test]
    fn empty_and_oversized_text_is_refused() {
        // Bounds count bytes: 54 three-byte characters exceed 160 bytes.
        for title in [String::new(), "t".repeat(161), "灯".repeat(54)] {
            assert_eq!(check("id", &title, "q"), Err(E::TitleLength));
        }
        for question in [String::new(), "q".repeat(2_001)] {
            assert_eq!(check("id", "t", &question), Err(E::QuestionLength));
        }
    }

    #[test]
    fn padding_controls_and_direction_overrides_are_refused() {
        for text in [" t", "t ", "\nt", "t\n"] {
            assert_eq!(check("id", text, "q"), Err(E::Padding), "{text:?}");
            assert_eq!(check("id", "t", text), Err(E::Padding), "{text:?}");
        }
        assert_eq!(check("id", "a\nb", "q"), Err(E::Character));
        for c in [
            '\0', '\t', '\r', '\u{7f}', '\u{85}', '\u{61c}', '\u{200e}', '\u{200f}', '\u{2028}',
            '\u{2029}', '\u{202a}', '\u{202e}', '\u{2066}', '\u{2069}',
        ] {
            let text = format!("a{c}b");
            assert_eq!(check("id", &text, "q"), Err(E::Character), "{c:?}");
            assert_eq!(check("id", "t", &text), Err(E::Character), "{c:?}");
        }
    }

    #[test]
    fn a_stored_row_round_trips() {
        let key = KeyPair::try_from_seed(vec![7; 32], Algorithm::Ed25519).expect("key pair");
        for details_digest in [None, Some(Hash::new(b"details"))] {
            let row = CitizenReferendumV1 {
                proposer: AccountId::new(key.public_key().clone()),
                title: "Lights".to_owned(),
                question: "On?".to_owned(),
                details_digest,
                created_at_height: u64::MAX,
            };
            let bytes = norito::encode_canonical(&row).expect("encode");
            assert_eq!(
                norito::decode_canonical::<CitizenReferendumV1>(&bytes).expect("decode"),
                row
            );
            let json = norito::json::to_json(&row).expect("JSON");
            assert_eq!(
                norito::json::from_str::<CitizenReferendumV1>(&json).expect("from JSON"),
                row
            );
        }
    }
}
