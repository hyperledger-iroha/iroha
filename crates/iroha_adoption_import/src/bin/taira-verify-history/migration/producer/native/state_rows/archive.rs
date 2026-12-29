//! The native rows that stay in the archive, with their owner as far as a row names one.
//!
//! None of them holds money or a right. A row that cannot be read stays there as well: then it
//! has no owner, and nobody can use it on the original network either.
use super::{Checked, Rekey, UPLOADS, paths, sorafs};
use crate::migration::producer::native::TAIRA_DISCRIMINANT;
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId, account::AccountController, asset::retail_daily_limit::RetailIdentityAttestationV1,
    isi::retail_daily_limit::RetailMonetaryMovementV1,
};
use iroha_model_base::state_path::StatePath;
use iroha_primitives::json::Json;
use norito::json;
use std::num::NonZeroU64;

const SEALED: &str = "sealed_tx_commitment_";
const LEASE: &str = "pkdeploy_verified_fee_sponsor_vault_allocation_";
const LEASE_USE: &str = "pkdeploy_fee_sponsor_vault_allocation_";
const REPAIR: &str = "sorafs_repair_";
const IDENTITY: &str = "retail_day_identity_v1/";
const MOVEMENT: &str = "retail_day_monetary_operation_v1/";

/// A row that does not go on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::migration::producer::native) struct Stay {
    /// The account of the row in its old text form. Empty if the row names nobody.
    pub owner: String,
    /// One of the fixed texts in this file.
    pub why: &'static str,
    /// Whether the original network checked the signature of `owner` for this row.
    pub signed: bool,
    /// Values of the row that a person needs, as `name=value`.
    pub detail: String,
}

// Mirrors the private record in iroha_core's tx.rs.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::tx::PendingSealedTransactionCommitment")]
struct Pending {
    payload: Sealed,
    commit_height: u64,
    commit_index: u64,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::transaction::signed::model::SealedTransactionCommitmentPayload"
)]
struct Sealed {
    network_id: NetworkId,
    authority: AccountController,
    commitment: Hash,
    reveal_after_height: u64,
    reveal_deadline_height: u64,
    nonce: Option<NonZeroU64>,
}

impl Rekey<'_> {
    /// Whether a row stays in the archive, and why. A row without an answer goes on by
    /// [`Self::row`], or that refuses it.
    ///
    /// # Errors
    ///
    /// Refuses an address table that cannot be read.
    pub(in crate::migration::producer::native) fn stays(
        &mut self,
        path: &StatePath,
        raw: &[u8],
    ) -> Checked<Option<Stay>> {
        let text = path.as_ref();
        if paths::rule(path) == Some(paths::Rule::Archive) {
            return Ok(Some(archived(text, raw)));
        }
        if text.starts_with(MOVEMENT) {
            return Ok(retail_movement(raw));
        }
        let mut parts = text.split('/');
        if (parts.next(), parts.next()) == (Some(UPLOADS), Some("authority"))
            && self.counter_path(path)?.is_none()
        {
            // The account stored something and was removed. No such case exists for a pin: its
            // manifest stays, and names the account.
            return Ok(Some(nobody(
                "a counter of stored data of an account that the State does not name",
            )));
        }
        Ok(None)
    }
}

fn nobody(why: &'static str) -> Stay {
    Stay {
        owner: String::new(),
        why,
        signed: false,
        detail: String::new(),
    }
}

/// The owner of a row, and what else a person needs to know about it.
type Found = Option<(String, String)>;

fn archived(path: &str, raw: &[u8]) -> Stay {
    let (why, signed, found): (_, _, Found) = if path.starts_with(SEALED) {
        (
            "a sealed transaction that nobody revealed; it is signed for the original network",
            true,
            sealed(raw),
        )
    } else if path.starts_with(LEASE) {
        (
            "a fee sponsor locked a part of its own vault for a data space; it can do so again",
            true,
            lease(raw),
        )
    } else if path.starts_with(LEASE_USE) {
        (
            "what a data space used of a fee sponsor's vault",
            false,
            None,
        )
    } else if path.starts_with(REPAIR) {
        (
            "the journal of repairs in SoraFS; it moves no money, and it begins again",
            false,
            None,
        )
    } else if path.starts_with(IDENTITY) {
        // The issuer signed the row, not the account.
        (
            "a retail identity; its issuer signed the original account ID and binds it again",
            false,
            identity(raw),
        )
    } else {
        ("a row that the conversion does not carry", false, None)
    };
    let Some((owner, detail)) = found else {
        return nobody(why);
    };
    Stay {
        owner,
        why,
        signed,
        detail,
    }
}

/// The original text address of an account.
fn address(old: &AccountController) -> Option<String> {
    let bytes = predecessor_id_bytes(old).ok()?;
    retired_literal(&bytes, TAIRA_DISCRIMINANT).ok()
}

fn sealed(raw: &[u8]) -> Found {
    let limits = norito::canonical_decode_limits(raw.len());
    let row: Pending = norito::decode_canonical_with_limits(raw, limits).ok()?;
    Some((
        address(&row.payload.authority)?,
        format!(
            "reveal_deadline_height={}",
            row.payload.reveal_deadline_height
        ),
    ))
}

fn lease(raw: &[u8]) -> Found {
    let limits = norito::canonical_decode_limits(raw.len());
    let row: Json = norito::decode_canonical_with_limits(raw, limits).ok()?;
    let row: json::Value = json::from_str(row.get()).ok()?;
    let owner = row.get("program_id")?.get("sponsor")?.as_str()?;
    let end = row.get("expires_at_height")?.as_u64()?;
    Some((owner.to_owned(), format!("expires_at_height={end}")))
}

fn identity(raw: &[u8]) -> Found {
    let raw = sorafs::payload::<RetailIdentityAttestationV1>(raw).ok()?;
    let [body, _signature] = sorafs::split::<2>(raw).ok()?;
    let [_, _, _, _, account, _, _] = sorafs::split::<7>(&body).ok()?;
    Some((address(&account_field(&account)?)?, String::new()))
}

/// A credit to a retail account or a debit of one, and nothing for a mint or a burn.
///
/// Every opening of the State asks for the signed identity of this account, and that stays in
/// the archive. The money moved in the block of the row. The row only says that this order of
/// the issuer is done.
fn retail_movement(raw: &[u8]) -> Option<Stay> {
    let raw = sorafs::payload::<RetailMonetaryMovementV1>(raw).ok()?;
    let [_, _, account, _, _] = sorafs::split::<5>(raw).ok()?;
    let [1, account @ ..] = account.as_slice() else {
        return None;
    };
    let [account] = sorafs::split::<1>(account).ok()?;
    Some(Stay {
        owner: address(&account_field(&account)?)?,
        ..nobody("a finished movement of a retail account; it needs the signed identity")
    })
}

fn account_field(raw: &[u8]) -> Option<AccountController> {
    super::exact(raw, 1614).ok()
}
