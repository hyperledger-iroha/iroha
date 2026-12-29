//! Tables of the network whose rows name accounts, read from the old State a second time.
//!
//! Guardians who can recover an account, the providers of storage with their pins and orders, and
//! the sponsors who pay fees for others. The converter moves these tables with a rule for each
//! type. Here every member that holds an address is named once more, from the layouts of the old
//! release, and all other members must stay. The new rows are never read with a type.
//!
//! `old_rows` has the same form for the rows that anybody can leave behind. No row of the tables
//! here stays in the archive.

use super::{
    Parts, Refusal,
    old_rows::{Key, Reader, Rule, plain},
    source::Names,
    wire::{elements, join, list, reframed, split},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use norito::json::Value;

/// The guardians of an alias. Their order stays.
const GUARDIANS: Rule = Rule {
    key: Key::Document,
    ..plain("account_recovery_policies", &["account"], &[])
};
const REQUESTS: Rule = Rule {
    key: Key::Document,
    sets: &["approvals", "cancellation_approvals"],
    ..plain(
        "account_recovery_requests",
        &[
            "active_account_id_at_proposal",
            "approvals",
            "cancellation_approvals",
            "proposed_by",
        ],
        &["proposed_controller"],
    )
};

const PROVIDERS: Rule = Rule {
    more: Some(address),
    ..plain("provider_owners", &[], &[])
};
const SIGNERS: Rule = plain(
    "provider_ingest_completion_authorities",
    &["completion_signer", "provider_owner"],
    &[],
);
const PINS: Rule = plain(
    "pin_manifests",
    &["paid_by", "submitted_by", "treasury_account_id"],
    &["metadata"],
);
const ORDERS: Rule = plain(
    "replication_orders",
    &[
        "completed_by",
        "completion_signer",
        "issued_by",
        "provider_owner",
    ],
    &[],
);
const CAPACITY: Rule = Rule {
    more: Some(declaration),
    ..plain("capacity_declarations", &[OWNER], &[])
};
/// The name of the owner in the metadata of a declared capacity.
const OWNER: &str = "sorafs.owner_account_id";

const PROGRAMS: Rule = Rule {
    key: Key::First,
    ..plain("fee_sponsor_programs", &["payout_account", "sponsor"], &[])
};
const REVISIONS: Rule = Rule {
    key: Key::Document,
    sets: &["account_ids"],
    ..plain(
        "fee_sponsor_program_revisions",
        &["account_ids", "sponsor"],
        &[],
    )
};
const VAULTS: Rule = sponsored("fee_sponsor_vaults");
const ENROLLMENTS: Rule = sponsored("fee_sponsor_enrollments");
const SPENT: Rule = sponsored("fee_sponsor_budget_counters");

const SEQUENCES: Rule = Rule {
    key: Key::Text,
    ..plain("tx_sequences", &[], &[])
};
/// The metadata of a balance. Its owner chose every word in it.
const NOTES: Rule = Rule {
    key: Key::Balance,
    ..plain("asset_metadata", &[], &[])
};

/// A table of sponsors. Its key is a document, and each row has the key once more.
const fn sponsored(table: &'static str) -> Rule {
    Rule {
        key: Key::Document,
        ..plain(table, &["beneficiary", "sponsor"], &[])
    }
}

/// The whole row is an address.
fn address(names: &Names<'_>, row: &mut Value) -> Option<()> {
    *row = Value::String(names.of(row.as_str()?)?);
    Some(())
}

/// The provider's own encoded declaration. The last of its ten members is a list of names and
/// texts, and one of them is the owner. Every other byte stays.
fn declaration(names: &Names<'_>, row: &mut Value) -> Option<()> {
    let entry = |entry: &[u8]| {
        let [name, text] = split(entry)?[..] else {
            return None;
        };
        if split(name)?[..] != [OWNER.as_bytes()] {
            return Some(entry.to_vec());
        }
        let [old] = split(text)?[..] else {
            return None;
        };
        let new = names.of(std::str::from_utf8(old).ok()?)?;
        Some(join(&[name.to_vec(), join(&[new])]))
    };
    let declaration = row.as_object_mut()?.get_mut("declaration")?;
    let old = STANDARD.decode(declaration.as_str()?).ok()?;
    let new = reframed(&old, |payload| {
        let members = split(payload)?;
        let (metadata, others) = members.split_last()?;
        if others.len() != 9 {
            return None;
        }
        let metadata = elements(metadata)?.into_iter().map(entry);
        let metadata = list(&metadata.collect::<Option<Vec<_>>>()?);
        let mut members: Vec<_> = others.iter().map(|member| member.to_vec()).collect();
        members.push(metadata);
        Some(join(&members))
    })?;
    *declaration = Value::String(STANDARD.encode(new));
    Some(())
}

/// How many rows of each table after A were compared.
pub(super) struct Found {
    pub(super) guardians: [usize; 2],
    pub(super) storage: [usize; 5],
    pub(super) sponsors: [usize; 5],
    pub(super) others: [usize; 2],
}

/// Compare the tables in both images.
///
/// # Errors
///
/// 1765: a row differs, is missing or is new. 1761: a table is missing or has another form.
pub(super) fn compare(
    old: &Parts<'_>,
    new: &Parts<'_>,
    names: &Names<'_>,
) -> Result<Found, Refusal> {
    fn count<const N: usize>(
        reader: &mut Reader<'_>,
        rules: [Rule; N],
    ) -> Result<[usize; N], Refusal> {
        let mut rows = [0; N];
        for (rows, rule) in rows.iter_mut().zip(rules) {
            let before = reader.found.carried;
            reader.table(&rule, &|_, _, _| Some(false))?;
            *rows = reader.found.carried - before;
        }
        Ok(rows)
    }
    let mut reader = Reader::new(old, new, names);
    Ok(Found {
        guardians: count(&mut reader, [GUARDIANS, REQUESTS])?,
        storage: count(&mut reader, [PROVIDERS, SIGNERS, PINS, ORDERS, CAPACITY])?,
        sponsors: count(
            &mut reader,
            [PROGRAMS, REVISIONS, VAULTS, ENROLLMENTS, SPENT],
        )?,
        others: count(&mut reader, [SEQUENCES, NOTES])?,
    })
}
