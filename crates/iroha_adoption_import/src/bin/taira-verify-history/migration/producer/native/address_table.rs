//! `address-table`: the old and new text of every account address in one pinned State.
//!
//! The text comes from the same map that the importer applies to every store. An owner of
//! records outside the ledger converts them with this table. It must not apply the rule for
//! ordinary keys itself, because a protocol account looks like a single key in the old form.
//!
//! A seat's configuration file can name an account that the State does not know. Such addresses
//! come in lists, one address in each line, as `policy-sections --account-settings
//! --old-addresses` writes them. They go through the same map and into the same table.
//!
//! A listed account that the State does not know needs the eyes of a person. If it is a protocol
//! account that the map does not know, it looks like an ordinary key and gets a wrong address,
//! and nothing refuses. So the command prints each of them with the lists that name it, and
//! writes them to `not-in-state.tsv`. They have no mark in `addresses.tsv`: its readers accept
//! three columns and no other line.
//!
//! Supply the original `1.norito` in the private directory holding the snapshot.

use super::{
    AccountId, ChainDiscriminantGuard, Path, Result, TAIRA_DISCRIMINANT, digest, hash,
    reconstruct::{account_projection, listed_addresses, parts},
};
use crate::migration::{destination, read};
use iroha_adoption_import::OLD_SNAPSHOT_LIMIT;
use iroha_data_model::account::{
    AccountClass, AccountIdBytes, protocol_domains::LOCALNET_GAS_CUSTODY,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
};

const LIST_LIMIT: usize = 1 << 20;
const USAGE: &str = "usage: taira-verify-history --migration address-table SNAPSHOT SNAPSHOT_SHA256 NEW_DIR [ADDRESS_LIST...]";

/// The old text, the new text and the class of one account.
fn line(old: &str, new: &str) -> Result<String> {
    let class = match AccountIdBytes::from_i105_for_discriminant(new, TAIRA_DISCRIMINANT)
        .map_err(|_| "a converted address does not parse")?
        .class()
    {
        AccountClass::SingleKey => "single",
        AccountClass::Multisig => "multisig",
        AccountClass::Protocol => "protocol",
    };
    if old == new {
        return Err("an address keeps its old text".into());
    }
    Ok(format!("{old}\t{new}\t{class}"))
}

/// One line for each account, in the order of the old text.
fn text(addresses: &BTreeMap<String, String>) -> Result<String> {
    let mut out = "old\tnew\tclass\n".to_owned();
    for (old, new) in addresses {
        writeln!(out, "{}", line(old, new)?)?;
    }
    Ok(out)
}

/// One line for each listed account that is not in `state`. The last column has the numbers of
/// the lists that name it, in their order on the command line, from 1.
fn unknown(
    all: &BTreeMap<String, String>,
    state: &BTreeMap<String, String>,
    lists: &[BTreeSet<&str>],
) -> Result<Vec<String>> {
    all.iter()
        .filter(|(old, _)| !state.contains_key(*old))
        .map(|(old, new)| {
            let named: Vec<_> = (1..)
                .zip(lists)
                .filter(|(_, list)| list.contains(old.as_str()))
                .map(|(number, _): (usize, _)| number.to_string())
                .collect();
            Ok(format!("{}\t{}", line(old, new)?, named.join(",")))
        })
        .collect()
}

/// Convert every account of the pinned State, and every listed one, and write the table to a new private directory.
/// This signs and installs nothing.
pub(in crate::migration) fn run(args: &[String]) -> Result<()> {
    write_table(args, |snapshot| {
        let local = snapshot
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let inputs = super::PrivateDirectory::open(local)?;
        let origin = super::authenticated_origin(&inputs)?;
        Ok(origin.authority().to_string().into_bytes())
    })
}

/// Exercise the projection and publication with the fixture's pinned gas identity.
#[cfg(test)]
pub(super) fn write_fixture(args: &[String]) -> Result<()> {
    write_table(args, |_| super::genesis_escrow_seed())
}

fn write_table(args: &[String], escrow_seed: impl FnOnce(&Path) -> Result<Vec<u8>>) -> Result<()> {
    let [snapshot, pin, output, lists @ ..] = args else {
        return Err(USAGE.into());
    };
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let [snapshot, output] = [snapshot, output].map(Path::new);
    let (parent, name) = destination(output, &[snapshot.parent().ok_or(USAGE)?])?;
    if output.try_exists()? {
        return Err("expected a new output".into());
    }
    let bytes = read(snapshot, OLD_SNAPSHOT_LIMIT)?;
    if hash(&bytes) != digest(pin)? {
        return Err("the State snapshot differs from its independent pin".into());
    }
    let refused = |code: u32| format!("address_table_refused={code}");
    let state = parts(std::str::from_utf8(&bytes)?).map_err(refused)?;
    let world = parts(state.get("world").ok_or("the State has no world")?).map_err(refused)?;
    let seed = escrow_seed(snapshot)?;
    let escrow = AccountId::protocol(LOCALNET_GAS_CUSTODY, &[&seed]);
    let (_, mut addresses) = account_projection(&world, &escrow).map_err(refused)?;
    let mut files = Vec::new();
    if !lists.is_empty() {
        let texts = lists
            .iter()
            .map(|list| Ok(String::from_utf8(read(Path::new(list), LIST_LIMIT)?)?))
            .collect::<Result<Vec<_>>>()?;
        let named: Vec<BTreeSet<&str>> = texts.iter().map(|text| text.lines().collect()).collect();
        let listed: Vec<_> = named.iter().flatten().copied().collect();
        let all = listed_addresses(&world, &escrow, &listed).map_err(refused)?;
        let rows = unknown(&all, &addresses, &named)?;
        for ((number, path), list) in (1..).zip(lists).zip(&named) {
            let absent = list.iter().filter(|old| !addresses.contains_key(**old));
            println!(
                "list={number} addresses={} not_in_state={} file={path}",
                list.len(),
                absent.count()
            );
        }
        println!("not_in_state={}", rows.len());
        let mut table = "old\tnew\tclass\tlists\n".to_owned();
        for row in rows {
            println!("not_in_state\t{row}");
            writeln!(table, "{row}")?;
        }
        files.push(("not-in-state.tsv", table));
        addresses = all;
    }
    let table = text(&addresses)?;
    files.push(("addresses.tsv", table.clone()));
    let bytes: Vec<_> = files
        .iter()
        .map(|(name, text)| (*name, text.as_bytes()))
        .collect();
    parent.publish_private_child(name, &bytes)?;
    parent.revalidate()?;
    println!(
        "addresses={} table_sha256={} signed=false",
        addresses.len(),
        hex::encode(hash(table.as_bytes()))
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listed_account_that_the_state_does_not_know_is_named_with_its_lists() {
        let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let account = |field: &str| {
            let id = AccountId::protocol(LOCALNET_GAS_CUSTODY, &[field.as_bytes()]);
            (field.to_owned(), id.to_string())
        };
        let state = BTreeMap::from([account("in the State")]);
        let mut all = state.clone();
        all.extend([account("in two lists"), account("in the last list")]);
        let lists = [
            BTreeSet::from(["in the State", "in two lists"]),
            BTreeSet::from(["in the State"]),
            BTreeSet::from(["in the last list", "in two lists"]),
        ];
        let row = |old: &str, lists: &str| format!("{old}\t{}\tprotocol\t{lists}", all[old]);
        assert_eq!(
            unknown(&all, &state, &lists).unwrap(),
            [row("in the last list", "3"), row("in two lists", "1,3")]
        );
        assert!(unknown(&state, &state, &lists).unwrap().is_empty());
    }
}
