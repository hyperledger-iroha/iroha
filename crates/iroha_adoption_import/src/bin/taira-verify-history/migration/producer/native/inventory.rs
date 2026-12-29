//! Compare the finished converted State with the State that the old release wrote.
//!
//! `convert-state` makes this comparison before it writes the State, and the program for
//! operation 2 makes it again on the two files that the seats sign. It compares accounts,
//! balances, permissions, roles, domains, citizens, stakes and the offline ledger, and it returns
//! one digest over money and one over obligations. No prepared list of rows takes part.
//!
//! [`source`] reads the old State with the layouts of the old release and gives every account
//! its new ID by the published rule. [`target`] reads the converted State through the types of
//! this release. Neither calls a converter. They share two readers of the stored form: [`parts`],
//! which splits a JSON object into its members, and `reconstruct::decode_wallet`, which splits
//! the offline ledger into its rows. So a fault of the converter or of one reader makes them
//! differ.
//!
//! An account of the network itself has no key, so its ID does not follow from its old address.
//! [`network_accounts`] derives it from the old State without the converter. The converter gives
//! only the set of the accounts, and [`source::Names::new`] compares the ID of each.
//!
//! The cut pays the stakes of other accounts back and removes the validators that registered after
//! the genesis. [`old_stakes`] computes the balances, the stakes and the peers after that step
//! from the old State itself. Its result takes the place of the old balances here.
//!
//! Any account could leave rows of its own behind: an escrow, an item, a call, the storage of a
//! contract. [`old_rows`] and [`contract_rows`] compute these rows again. [`account_rows`] does it
//! for guardians, storage providers and sponsors, and [`native_rows`] for names, claims of the
//! faucet and the other rows of the release in the storage of the contracts. [`trigger_rows`]
//! does it for the triggers. A row that does not go on is in the list [`Rows::archived`].
//! [`ended_rows`] finds the work of Parliament and the programs that never go on.
//!
//! What both sides share: the library that reads JSON, and the seed of the gas account. A fault
//! of that library in the form of a number would stay hidden. The State at 22,508 has no number
//! where that could happen: no fraction, none of 2^64 or more, no key twice.

use super::{
    TAIRA_DISCRIMINANT, ledger,
    reconstruct::{self, Parts, parts},
};
use iroha_adoption_import::{
    genesis_stakes::reconcile_genesis_stakes, transition_consensus::SeatObligations,
};
use iroha_data_model::{
    account::{AccountId, address::ChainDiscriminantGuard},
    asset::AssetId,
    kagemusha::KagemushaWalletLedgerKeyV1,
    nexus::PublicLaneValidatorRecord,
};
use iroha_model_base::topology::LaneId;
use iroha_primitives::numeric::Quantity;
use norito::json;
use sha2::{Digest as _, Sha256};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fmt,
};

#[path = "inventory/account_rows.rs"]
mod account_rows;
#[path = "inventory/contract_rows.rs"]
mod contract_rows;
#[path = "inventory/ended_rows.rs"]
mod ended_rows;
#[path = "inventory/native_rows.rs"]
mod native_rows;
#[path = "inventory/network_accounts.rs"]
pub(super) mod network_accounts;
#[path = "inventory/old_forms.rs"]
mod old_forms;
#[path = "inventory/old_rows.rs"]
mod old_rows;
#[path = "inventory/old_stakes.rs"]
mod old_stakes;
#[path = "inventory/source.rs"]
mod source;
#[path = "inventory/target.rs"]
mod target;
#[path = "inventory/trigger_rows.rs"]
mod trigger_rows;
#[path = "inventory/wire.rs"]
mod wire;

/// The balances of a definition do not add up to its registered supply.
const SUPPLY: u32 = 1758;
/// A permission, a role, a member of a role, the owner of a domain or a citizen differs.
const AUTHORITY: u32 = 1759;
/// A stake, a validator, a row of their escrow or a registered peer differs. Also: the stake
/// tables of the old State do not add up, or its escrow holds less than it owes.
const STAKES: u32 = 1760;
/// A table has another form.
const FORM: u32 = 1761;
/// The conversion gave an account another ID than the second derivation. 1762 belongs to
/// `stakes`.
const IDENTITIES: u32 = 1763;
/// The payer of a load or the account that gets its charge differs.
const LOADS: u32 = 1764;
/// A row that any account could leave behind differs, or it is missing and still holds something.
const OPEN: u32 = 1765;

const MONEY_DOMAIN: &[u8] = b"iroha:taira:state-money:v1\0";
const OBLIGATIONS_DOMAIN: &[u8] = b"iroha:taira:state-obligations:v1\0";
const MONEY: [&str; 5] = [
    "accounts",
    "account_controllers",
    "account_aliases",
    "asset_definitions",
    "assets",
];
const PERMISSIONS: &str = "account_permissions";
const ROLES: &str = "roles";
const MEMBERS: &str = "account_roles";
const DOMAINS: &str = "domains";
const CITIZENS: &str = "citizens";
const VALIDATORS: &str = "public_lane_validators";
const SHARES: &str = "public_lane_stake_shares";
const CUSTODY: &str = "public_lane_stake_custody";
const RESERVES: &str = "public_lane_stake_reserves";
const OFFLINE: &str = "kagemusha_wallet_ledger";
/// The first byte in the key of a load in the offline ledger, in both releases.
const LOAD: u8 = 3;

/// Why the two States do not belong together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::migration) struct Refusal {
    code: u32,
    table: &'static str,
}

impl Refusal {
    const fn new(code: u32, table: &'static str) -> Self {
        Self { code, table }
    }

    const fn form(table: &'static str) -> Self {
        Self::new(FORM, table)
    }

    /// Name the table that a code of [`reconstruct::verify_balances`] is about.
    const fn of_balances(code: u32) -> Self {
        let table = match code {
            1743 => "accounts",
            1744 => "account_controllers",
            1745 => "assets",
            1746 => "asset_definitions",
            1747 => "account_aliases",
            1748 => "account_rekey_records",
            1740..=1742 => "accounts and balances",
            _ => OFFLINE,
        };
        Self::new(code, table)
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "state_comparison_refused={}: {}", self.code, self.table)
    }
}

impl std::error::Error for Refusal {}

/// What a finished comparison found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::migration) struct Rows {
    /// SHA-256 over accounts, controllers, aliases, definitions and balances.
    pub(in crate::migration) money: [u8; 32],
    /// SHA-256 over permissions, roles, stakes, the offline ledger and the consensus records.
    pub(in crate::migration) obligations: [u8; 32],
    /// For the operator: one line for each group of tables.
    pub(in crate::migration) lines: Vec<String>,
    pub(super) compared: ledger::Compared,
    /// The number of returned stakes, of their withdrawals and of removed validators, and the sum
    /// in the form of `stakes::Settlement::lines`. The list of the conversion must begin its last
    /// line with it.
    pub(super) returned: String,
    /// The rows of other accounts that the converted State does not hold. The list of the
    /// conversion and the page of operation 2 must name the same rows.
    pub(in crate::migration) archived: BTreeSet<ArchivedRow>,
}

/// A row in the list of the archive, as this comparison finds it by its own rules.
///
/// The list of the converter must have the same rows with the same members. So the converter
/// alone cannot decide under which heading of the page a row stands, or beside which contract.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::migration) struct ArchivedRow {
    pub(in crate::migration) table: &'static str,
    /// The key as the old text has it.
    pub(in crate::migration) key: String,
    /// Whether this is the row before A.
    pub(in crate::migration) undo: bool,
    /// SHA-256 of the text of the row in the old State.
    pub(in crate::migration) sha256: String,
    /// The converted State has the row as well.
    pub(in crate::migration) kept: bool,
    /// The address of the contract, if the row is one of its storage. Otherwise empty.
    pub(in crate::migration) contract: String,
}

impl ArchivedRow {
    /// A row that the converted State does not have. `text` is its text in the old State.
    fn gone(table: &'static str, key: impl Into<String>, undo: bool, text: &str) -> Self {
        Self {
            table,
            key: key.into(),
            undo,
            sha256: hex::encode(Sha256::digest(text)),
            kept: false,
            contract: String::new(),
        }
    }
}

/// One permission: its name and the text of its payload.
type Grant = (String, String);

/// One table after A, and the rows that A changed as they were before A.
#[derive(PartialEq, Eq)]
struct Table<K, V> {
    now: BTreeMap<K, V>,
    before: BTreeMap<K, Option<V>>,
}

/// Account, bond and the height of the bond.
type Citizen = (String, Quantity, u64);

/// Who may do what.
struct Authority {
    permissions: Table<String, BTreeSet<Grant>>,
    roles: Table<String, BTreeSet<Grant>>,
    /// Account and role.
    members: Table<(String, String), ()>,
    /// Domain and its owner. [`old_rows`] compares the other members of a domain.
    domains: Table<String, String>,
    citizens: Table<String, Citizen>,
}

/// The payer of each load of offline money, and the account that gets its charge.
type Loads = BTreeMap<KagemushaWalletLedgerKeyV1, (String, Option<String>)>;

/// The registered supply of every definition, and the sum of its balances.
#[derive(Default)]
struct Supply {
    registered: BTreeMap<String, Quantity>,
    held: BTreeMap<String, Quantity>,
}

impl Supply {
    fn hold(&mut self, definition: &str, amount: &Quantity) -> Result<(), Refusal> {
        let held = self
            .held
            .entry(definition.to_owned())
            .or_insert_with(Quantity::zero);
        *held = held
            .checked_add(amount)
            .map_err(|_| Refusal::new(SUPPLY, "assets"))?;
        Ok(())
    }

    /// Require that every definition registers exactly what its holders have.
    ///
    /// Neither release checks this when it opens a State, so an error of the old release would
    /// stay hidden. It is checked for the rows after A. The undo rows are compared one by one.
    fn check(mut self) -> Result<usize, Refusal> {
        let definitions = self.registered.len();
        for (definition, registered) in self.registered {
            let held = self.held.remove(&definition).unwrap_or_else(Quantity::zero);
            if held != registered {
                return Err(Refusal::new(SUPPLY, "asset_definitions"));
            }
        }
        if !self.held.is_empty() {
            return Err(Refusal::new(SUPPLY, "assets"));
        }
        Ok(definitions)
    }
}

/// The stake tables without the shares.
struct Registrations {
    validators: BTreeMap<(LaneId, AccountId), PublicLaneValidatorRecord>,
    custody: BTreeMap<(LaneId, AccountId), (AssetId, Quantity)>,
    reserves: BTreeMap<AssetId, Quantity>,
}

/// Give the key and the exact text of each row of an image to `row`, in the stored order.
fn each_row(image: &str, mut row: impl FnMut(&str, &str) -> Option<()>) -> Option<()> {
    let mut parser = json::Parser::new(image);
    let mut rows = json::MapVisitor::new(&mut parser).ok()?;
    while let Some(key) = rows.next_key().ok()? {
        let text = rows
            .parse_value_with_parser(|p| {
                p.skip_ws();
                let start = p.position();
                p.skip_value_lexical()?;
                Ok(&image[start..p.position()])
            })
            .ok()?;
        row(key.as_str(), text)?;
    }
    rows.finish().ok()
}

fn same<T: PartialEq>(
    expected: &T,
    found: &T,
    code: u32,
    table: &'static str,
) -> Result<(), Refusal> {
    if expected == found {
        Ok(())
    } else {
        Err(Refusal::new(code, table))
    }
}

/// SHA-256 over the rows of a converted State.
///
/// A table gives its name, its number of rows and then the key and the value of each row, in
/// the stored order. Every length and every number is a big-endian `u64`. A value is its exact
/// text in the State. For the stake tables a key and a value are the stored bytes.
///
/// The rows are those after A. The undo rows are compared but are not in these digests. Value 2
/// is the digest of the whole file, so it covers them.
struct Listing(Sha256);

impl Listing {
    fn new(domain: &[u8]) -> Self {
        let mut hash = Sha256::new();
        hash.update(domain);
        Self(hash)
    }

    fn number(&mut self, number: usize) {
        self.0.update((number as u64).to_be_bytes());
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.number(bytes.len());
        self.0.update(bytes);
    }

    /// The rows of one table of the World after A. Returns their number.
    fn world(&mut self, world: &Parts<'_>, name: &'static str) -> Result<usize, Refusal> {
        let form = || Refusal::form(name);
        let images = parts(world.get(name).ok_or_else(form)?).map_err(|_| form())?;
        let input: &str = images.get("blocks").ok_or_else(form)?;
        let mut parser = json::Parser::new(input);
        let mut rows = json::MapVisitor::new(&mut parser).map_err(|_| form())?;
        let number = rows.total_entries();
        self.bytes(name.as_bytes());
        self.number(number);
        let mut read = 0;
        while let Some(key) = rows.next_key().map_err(|_| form())? {
            let value = rows
                .parse_value_with_parser(|p| {
                    p.skip_ws();
                    let start = p.position();
                    p.skip_value_lexical()?;
                    Ok(&input[start..p.position()])
                })
                .map_err(|_| form())?;
            self.bytes(key.as_str().as_bytes());
            self.bytes(value.as_bytes());
            read += 1;
        }
        rows.finish().map_err(|_| form())?;
        if read != number {
            return Err(form());
        }
        Ok(number)
    }

    /// The rows of one stake table. Returns their number.
    fn stakes(&mut self, state: &Parts<'_>, name: &'static str) -> Result<usize, Refusal> {
        let rows = target::stored(state, name)?;
        self.bytes(name.as_bytes());
        self.number(rows.len());
        for (key, value) in &rows {
            self.bytes(key);
            self.bytes(value);
        }
        Ok(rows.len())
    }

    fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

/// Compare the converted State with the old one and return the digests of what was compared.
///
/// `source` and `target` are the complete texts of both States. `required` and `npos` come from
/// the walk through the archive. The caller hashes both files itself and checks the height.
///
/// # Errors
///
/// 1740 to 1748, 1755 and 1756: the codes of [`ledger::verify`] and `wallet::verify_sums`.
/// 1758: the balances of a definition do not add up to its supply, in one of the States. The
/// undo rows are compared, but they are not added up. 1759: permissions, roles, members of roles,
/// owners of domains or citizens differ, now or in the undo rows. 1760: a stake, its first liable
/// height, a validator, the escrow or a registry of peers differs, or the stake tables of the old
/// State do not add up. 1745 also stands for a stake that was paid back wrongly. 1761: a table
/// has another form. 1763: the conversion gave an account another ID than the second derivation.
/// 1764: the payer of a load or the account that gets its charge differs. 1765: a row that any
/// account could leave behind, or a row in the storage of a contract, differs. Other codes come
/// from the conversion of the old account IDs.
pub(in crate::migration) fn compare(
    source: &str,
    target: &str,
    required: &SeatObligations,
    npos: &[u8],
) -> Result<Rows, Refusal> {
    // Account IDs are printed and read below. Their text depends on the network of the thread.
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let state = |text| parts(text).map_err(|_| Refusal::form("the State"));
    let (old, new) = (state(source)?, state(target)?);
    let old_world = world(&old)?;
    let new_world = world(&new)?;

    let addresses = reconstruct::source_accounts(&old_world)
        .map_err(|code| Refusal::new(code, "accounts"))?
        .addresses;
    let stakes = old_stakes::OldStakes::read(&old)?;
    let mut settled = old_world.clone();
    if let Some(balances) = stakes.balances(&old_world)? {
        settled.insert("assets", Cow::Owned(balances));
    }
    let compared = reconstruct::verify_balances(&settled, &new_world, &addresses)
        .map_err(Refusal::of_balances)?;
    source::supply(&old_world)?.check()?;
    let definitions = target::supply(&new_world)?.check()?;

    let names = source::Names::new(&old_world, &addresses)?;
    let triggers = trigger_rows::compare(&old_world, &new_world, &names)?;
    let (expected, found) = (
        source::authority(&old_world, &names, &triggers.ended)?,
        target::authority(&new_world)?,
    );
    same(
        &expected.permissions,
        &found.permissions,
        AUTHORITY,
        PERMISSIONS,
    )?;
    same(&expected.roles, &found.roles, AUTHORITY, ROLES)?;
    same(&expected.members, &found.members, AUTHORITY, MEMBERS)?;
    same(&expected.domains, &found.domains, AUTHORITY, DOMAINS)?;
    same(&expected.citizens, &found.citizens, AUTHORITY, CITIZENS)?;

    let ledger = |world: &Parts<'_>| {
        let rows = world.get(OFFLINE).ok_or(Refusal::form(OFFLINE))?;
        reconstruct::decode_wallet(rows).map_err(|_| Refusal::form(OFFLINE))
    };
    let loads = target::loads(&ledger(&new_world)?)?;
    let paid = source::loads(&ledger(&old_world)?, &names)?;
    same(&paid, &loads, LOADS, OFFLINE)?;

    let open = old_rows::compare(&old_world, &new_world, &names)?;
    let owned = account_rows::compare(&old_world, &new_world, &names)?;
    let native = native_rows::compare(&old_world, &new_world, &names)?;
    let storage = contract_rows::compare(&old_world, &new_world, &names, &native.named)?;

    stakes.peers(&old_world, &new_world)?;
    let mut archived = open.archived;
    archived.extend(native.archived);
    let unread = storage.archived.iter().filter(|row| !row.undo);
    let unread = unread.count();
    archived.extend(storage.archived);
    archived.extend(triggers.archived);
    archived.extend(stakes.ended(&old_world, &new_world)?);
    let programs = ended_rows::compare(&old_world, &new_world, &triggers.programs, &mut archived)?;
    let (principals, expected_rows) = stakes.kept(&names)?;
    let (shares, found_rows) = target::stakes(&new)?;
    reconcile_genesis_stakes(&principals, required, &shares)
        .map_err(|_| Refusal::new(STAKES, SHARES))?;
    same(
        &expected_rows.validators,
        &found_rows.validators,
        STAKES,
        VALIDATORS,
    )?;
    same(&expected_rows.custody, &found_rows.custody, STAKES, CUSTODY)?;
    same(
        &expected_rows.reserves,
        &found_rows.reserves,
        STAKES,
        RESERVES,
    )?;

    let mut money = Listing::new(MONEY_DOMAIN);
    for name in MONEY {
        money.world(&new_world, name)?;
    }
    let mut obligations = Listing::new(OBLIGATIONS_DOMAIN);
    for name in [PERMISSIONS, ROLES, MEMBERS] {
        obligations.world(&new_world, name)?;
    }
    for name in [VALIDATORS, SHARES, CUSTODY, RESERVES] {
        obligations.stakes(&new, name)?;
    }
    let offline = obligations.world(&new_world, OFFLINE)?;
    obligations.0.update(Sha256::digest(npos));

    let returned = stakes.summary()?;
    let granted: usize = found.permissions.now.values().map(BTreeSet::len).sum();
    let lines = vec![
        format!(
            "Compared accounts: {}, {} of them multisig and {} without a key. ID histories: {}. Aliases: {}.",
            compared.accounts,
            compared.multisig_accounts,
            compared.protocol_accounts,
            compared.histories,
            compared.aliases,
        ),
        format!(
            "Compared balances: {}. The balances of each of the {definitions} assets add up to its supply.",
            compared.balances,
        ),
        format!(
            "Compared permissions: {granted} of {} accounts. Roles: {}. Members of roles: {}.",
            found.permissions.now.len(),
            found.roles.now.len(),
            found.members.now.len(),
        ),
        format!(
            "Compared stakes: {} shares, {} validators, {} escrow rows. Paid back: {returned}.",
            shares.len(),
            found_rows.validators.len(),
            found_rows.custody.len() + found_rows.reserves.len(),
        ),
        format!(
            "Compared offline money: {offline} rows of the ledger, by sums. Payers of loads: {}.",
            loads.len(),
        ),
        format!(
            "Compared owners of domains: {}. Citizens and their bonds: {}.",
            found.domains.now.len(),
            found.citizens.now.len(),
        ),
        format!(
            "Compared rows that any account can leave behind: {}, and {} in the list of the archive. Escrows that hold less than they owe: {}.",
            open.carried,
            archived.len(),
            open.short,
        ),
        format!(
            "Compared rows in the storage of contracts: {}. Unchanged, because no rule can convert them: {unread}.",
            storage.rows,
        ),
        format!(
            "Compared rows of the network in the same storage: {}, among them {} names and {} claims of the faucet.",
            native.rows, native.names, native.claims,
        ),
        {
            let [owners, signers, pins, orders, capacities] = owned.storage;
            format!(
                "Compared storage providers: {owners}, with {signers} signers, {capacities} capacities, {pins} pins and {orders} orders.",
            )
        },
        {
            let [programs, revisions, vaults, enrollments, spent] = owned.sponsors;
            format!(
                "Compared programs of sponsors: {programs}, with {revisions} revisions, {vaults} vaults, {enrollments} enrollments and {spent} counters.",
            )
        },
        {
            let [[policies, requests], [sequences, notes]] = [owned.guardians, owned.others];
            format!(
                "Compared rules of guardians: {policies}, and open requests: {requests}. Sequence numbers of accounts: {sequences}. Balances with metadata: {notes}.",
            )
        },
        format!(
            "Compared triggers: {}. Programs with a manifest: {programs}, and {} of them got another program from the author.",
            triggers.carried,
            triggers.programs.len(),
        ),
    ];
    Ok(Rows {
        money: money.finish(),
        obligations: obligations.finish(),
        lines,
        compared,
        returned,
        archived,
    })
}

fn world<'a>(state: &'a Parts<'_>) -> Result<Parts<'a>, Refusal> {
    let form = || Refusal::form("the World");
    parts(state.get("world").ok_or_else(form)?).map_err(|_| form())
}

#[cfg(test)]
#[path = "inventory/fixture.rs"]
pub(in crate::migration) mod fixture;
#[cfg(test)]
#[path = "inventory/office_acts.rs"]
mod office_acts;
#[cfg(test)]
#[path = "inventory/open_acts.rs"]
pub(in crate::migration) mod open_acts;
#[cfg(test)]
#[path = "inventory/stake_acts.rs"]
pub(in crate::migration) mod stake_acts;
#[cfg(test)]
#[path = "inventory/tests.rs"]
mod tests;
#[cfg(test)]
#[path = "inventory/work_acts.rs"]
pub(in crate::migration) mod work_acts;
