//! The stored bytes of an old row with the new ID of each account in them.
//!
//! A row in the storage of the release itself is one encoded value. Nothing here decodes its
//! type. A [`Shape`] says where the old layout has an account. The value is taken apart there,
//! the new ID goes in, and every other byte is copied. So this side has no part of the
//! converter, and it does not use the types of this release for these rows either.

use super::{
    TAIRA_DISCRIMINANT,
    network_accounts::OldAccount,
    old_stakes::decoded,
    source::{Names, literal},
};
use iroha_adoption_import::{decode_retired_literal, retired_controller, retired_literal};
use iroha_crypto::{Hash, blake3_256};
use iroha_data_model::account::{AccountController, AccountId};
use norito::{
    codec::Encode as _,
    core::{
        Header, WireLayout, hardware_crc64, read_len_from_slice_with_flags, write_varint_len_to_vec,
    },
};
use std::collections::{BTreeMap, BTreeSet};

/// Where an encoded value of the old release has an account.
pub(super) enum Shape {
    /// No account and no digest of one.
    Same,
    /// An account. The old release stored its controller, this one stores its ID.
    Account,
    /// The bytes of an old address. The bytes of the ID take their place.
    Address,
    /// Different accounts, in the order of their IDs.
    Accounts,
    /// The digest of rules that name accounts, for storage reserves or for a daily limit.
    Rules,
    /// Nothing, or this value.
    Maybe(&'static Self),
    /// A list of these values.
    Each(&'static Self),
    /// A struct: the number of its members, and those that are not [`Shape::Same`].
    Members(usize, &'static [(usize, Self)]),
    /// A choice: the numbers of the variants with an account, each with the shape of its value.
    /// Every other variant is [`Shape::Same`].
    OneOf(&'static [(u32, Self)]),
}

/// The accounts of the old State, and what each of their digests becomes.
///
/// A path holds the digest of an account as hexadecimal text. Two forms exist: over the text of
/// the address, and over the framed account.
pub(super) struct Accounts<'a> {
    names: &'a Names<'a>,
    ids: BTreeMap<String, AccountId>,
    /// The digest over the text of an old address, and the same digest of the new ID.
    pub(super) texts: BTreeMap<String, String>,
    /// The digest over the frame of an old account, and the same digest of the new ID.
    pub(super) frames: BTreeMap<String, String>,
    /// The digest of each set of rules, and the digest under the new IDs.
    pub(super) rules: BTreeMap<Vec<u8>, Vec<u8>>,
}

fn of_text(address: &str) -> String {
    hex::encode(Hash::new(address).as_ref())
}

fn of_frame<T: norito::NoritoSerialize>(account: &T) -> Option<String> {
    let frame = norito::encode_canonical(account).ok()?;
    Some(hex::encode(blake3_256(frame)))
}

impl<'a> Accounts<'a> {
    pub(super) fn new(names: &'a Names<'a>) -> Self {
        Self {
            names,
            ids: BTreeMap::new(),
            texts: BTreeMap::new(),
            frames: BTreeMap::new(),
            rules: BTreeMap::new(),
        }
    }

    /// The new ID of an old address. The account may be gone.
    pub(super) fn id(&mut self, old: &str) -> Option<AccountId> {
        if let Some(id) = self.ids.get(old) {
            return Some(id.clone());
        }
        let new = self.names.of(old)?;
        let id = AccountId::parse_encoded(&new).ok()?;
        let retired = decode_retired_literal(old, TAIRA_DISCRIMINANT).ok()?;
        let controller = retired_controller(&retired).ok()?;
        self.texts.insert(of_text(old), of_text(&new));
        self.frames
            .insert(of_frame(&OldAccount(controller))?, of_frame(&id)?);
        self.ids.insert(old.to_owned(), id.clone());
        Some(id)
    }

    /// The old addresses of all accounts so far.
    pub(super) fn named(self) -> BTreeSet<String> {
        self.ids.into_keys().collect()
    }

    fn account(&mut self, old: &[u8]) -> Option<AccountId> {
        let controller: AccountController = decoded(old)?;
        self.id(&literal(&controller)?)
    }
}

/// The values of a list or of a struct. Each stands behind its length, and nothing follows them.
pub(super) fn split(mut bytes: &[u8]) -> Option<Vec<&[u8]>> {
    let mut values = Vec::new();
    while !bytes.is_empty() {
        let (length, skip) =
            read_len_from_slice_with_flags(bytes, WireLayout::Compact.code()).ok()?;
        let (value, rest) = bytes.get(skip..)?.split_at_checked(length)?;
        values.push(value);
        bytes = rest;
    }
    Some(values)
}

pub(super) fn join<T: AsRef<[u8]>>(values: &[T]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for value in values.iter().map(AsRef::as_ref) {
        write_varint_len_to_vec(&mut bytes, value.len() as u64);
        bytes.extend_from_slice(value);
    }
    bytes
}

/// The number at the beginning of a list, and the rest.
pub(super) fn counted(bytes: &[u8]) -> Option<(usize, &[u8])> {
    let (count, rest) = bytes.split_first_chunk::<8>()?;
    Some((usize::try_from(u64::from_le_bytes(*count)).ok()?, rest))
}

/// The elements of a list with their number in front.
pub(super) fn elements(bytes: &[u8]) -> Option<Vec<&[u8]>> {
    let (count, rest) = counted(bytes)?;
    split(rest).filter(|values| values.len() == count)
}

/// A list of these encoded elements.
pub(super) fn list(values: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = (values.len() as u64).to_le_bytes().to_vec();
    bytes.extend(join(values));
    bytes
}

impl Shape {
    /// The value with the new IDs. `None`: the old release did not write these bytes.
    pub(super) fn renamed(&self, old: &[u8], by: &mut Accounts<'_>) -> Option<Vec<u8>> {
        Some(match self {
            Self::Same => old.to_vec(),
            Self::Account => by.account(old)?.encode(),
            Self::Address => {
                let (count, address) = counted(old)?;
                let known = count == address.len();
                let text = retired_literal(address, TAIRA_DISCRIMINANT).ok()?;
                known.then(|| by.id(&text))??.encode()
            }
            Self::Accounts => {
                let accounts = elements(old)?;
                let ids: BTreeSet<_> = accounts
                    .iter()
                    .map(|account| by.account(account))
                    .collect::<Option<_>>()?;
                if ids.len() != accounts.len() {
                    return None;
                }
                list(&ids.iter().map(|id| id.encode()).collect::<Vec<_>>())
            }
            // A digest of earlier rules stays. Nothing compares it with an account.
            Self::Rules => by.rules.get(old).cloned().unwrap_or_else(|| old.to_vec()),
            Self::Maybe(value) => match old {
                [0] => old.to_vec(),
                [1, rest @ ..] => {
                    let [inner] = split(rest)?[..] else {
                        return None;
                    };
                    let mut new = vec![1];
                    new.extend(join(&[value.renamed(inner, by)?]));
                    new
                }
                _ => return None,
            },
            Self::Each(value) => {
                let values = elements(old)?;
                let values = values.iter().map(|old| value.renamed(old, by));
                list(&values.collect::<Option<Vec<_>>>()?)
            }
            Self::Members(number, shapes) => {
                let values = split(old)?;
                if values.len() != *number {
                    return None;
                }
                let mut values: Vec<_> = values.iter().map(|value| value.to_vec()).collect();
                for (at, shape) in *shapes {
                    let value = values.get_mut(*at)?;
                    *value = shape.renamed(value, by)?;
                }
                join(&values)
            }
            Self::OneOf(variants) => {
                let (number, rest) = old.split_first_chunk::<4>()?;
                let number = u32::from_le_bytes(*number);
                let variant = variants.iter().find(|(own, _)| *own == number);
                if let Some((_, value)) = variant {
                    let [inner] = split(rest)?[..] else {
                        return None;
                    };
                    let mut new = number.to_le_bytes().to_vec();
                    new.extend(join(&[value.renamed(inner, by)?]));
                    new
                } else {
                    old.to_vec()
                }
            }
        })
    }
}

/// Another payload of the same type and layout behind the header of a frame.
fn framed(header: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut frame = header.to_vec();
    frame[23..31].copy_from_slice(&(payload.len() as u64).to_le_bytes());
    frame[31..39].copy_from_slice(&hardware_crc64(payload).to_le_bytes());
    frame.extend_from_slice(payload);
    frame
}

/// The payload of a frame. `None`: its header does not belong to it.
pub(super) fn payload(frame: &[u8]) -> Option<&[u8]> {
    let (header, payload) = frame.split_at_checked(Header::SIZE)?;
    let own = header.starts_with(b"NRT0") && header[39] == WireLayout::Compact.code();
    (own && framed(header, payload) == frame).then_some(payload)
}

/// The frame with another payload.
pub(super) fn reframed(
    frame: &[u8],
    change: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let new = change(payload(frame)?)?;
    Some(framed(&frame[..Header::SIZE], &new))
}
