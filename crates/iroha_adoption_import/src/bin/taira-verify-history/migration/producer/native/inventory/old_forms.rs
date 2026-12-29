//! The search for an account of the old release in bytes that no rule can read.
//!
//! The author of a contract can store any text and any bytes. If they hold an old account, this
//! release would not find it there. Such a row goes on as it is, and the operators see it in the
//! list of the archive. So both sides of the comparison must find the same rows. The search is:
//!
//! - an account that the State or the row of a contract names, as its address in text, as the
//!   bytes of the address, or as the encoded controller;
//! - three digests of each of these forms and of the framed account: BLAKE2b, SHA-256, BLAKE3;
//! - any other old address, if its text begins a word at the first `test` of that word.

use super::{TAIRA_DISCRIMINANT, network_accounts::OldAccount};
use iroha_adoption_import::{decode_retired_literal, retired_controller};
use iroha_crypto::{Hash, blake3_256};
use norito::codec::Encode as _;
use sha2::{Digest as _, Sha256};
use std::collections::HashMap;

/// Accounts of one kind begin with the same bytes, but nearly all of them end in another way. So
/// the last bytes of a form say which form can end at a place.
const END: usize = 8;
/// The longest part of a text that is read as one address.
const LONGEST: usize = 4 << 10;

pub(super) struct Forms(HashMap<[u8; END], Vec<Vec<u8>>>);

impl Forms {
    /// The forms of the accounts with these old addresses. `None`: a text is no old address.
    pub(super) fn of<'a>(addresses: impl IntoIterator<Item = &'a str>) -> Option<Self> {
        let mut forms = Self(HashMap::new());
        for address in addresses {
            forms.add(address)?;
        }
        Some(forms)
    }

    fn add(&mut self, address: &str) -> Option<()> {
        let bytes = decode_retired_literal(address, TAIRA_DISCRIMINANT).ok()?;
        let controller = retired_controller(&bytes).ok()?;
        let encoded = controller.encode();
        let framed = norito::encode_canonical(&OldAccount(controller)).ok()?;
        let own: [&[u8]; 3] = [address.as_bytes(), &bytes, &encoded];
        // A frame ends with the encoded controller, so the frame itself needs no entry.
        for form in own.into_iter().chain([framed.as_slice()]) {
            let digests: [[u8; 32]; 3] = [
                Hash::new(form).into(),
                Sha256::digest(form).into(),
                blake3_256(form),
            ];
            digests.iter().try_for_each(|digest| self.insert(digest))?;
        }
        own.into_iter().try_for_each(|form| self.insert(form))
    }

    fn insert(&mut self, form: &[u8]) -> Option<()> {
        let forms = self.0.entry(*form.last_chunk()?).or_default();
        if !forms.iter().any(|own| own == form) {
            forms.push(form.to_vec());
        }
        Some(())
    }

    /// Whether an old account stands somewhere in the bytes.
    pub(super) fn within(&self, bytes: &[u8]) -> bool {
        let known = bytes.windows(END).enumerate().any(|(at, end)| {
            let ends = |form: &Vec<u8>| bytes[..at + END].ends_with(form);
            self.0.get(end).is_some_and(|forms| forms.iter().any(ends))
        });
        known || address_within(bytes)
    }

    /// Whether an old account stands in the path of a row, or in bytes that the path has as
    /// hexadecimal text.
    pub(super) fn in_path(&self, path: &str) -> bool {
        let mut parts = path.split(['/', '_']);
        self.within(path.as_bytes())
            || parts.any(|part| hex::decode(part).is_ok_and(|part| self.within(&part)))
    }
}

/// Whether one of the words is an old address, also of an account that nobody knows. A program
/// compares such a text with the new text of the account, and they differ.
fn address_within(mut bytes: &[u8]) -> bool {
    const START: &[u8] = b"test";
    while let Some(at) = bytes.windows(START.len()).position(|part| part == START) {
        bytes = &bytes[at..];
        let part = &bytes[..bytes.len().min(LONGEST)];
        let text = part.utf8_chunks().next().map_or("", |chunk| chunk.valid());
        let end = text.find(|c: char| !c.is_alphanumeric());
        let word = &text[..end.unwrap_or(text.len())];
        if decode_retired_literal(word, TAIRA_DISCRIMINANT).is_ok() {
            return true;
        }
        bytes = &bytes[word.len()..];
    }
    false
}
