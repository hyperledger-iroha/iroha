//! The five lists on the page of operation 2, and the files with their complete rows.
//!
//! Any account of the old network could make such rows, so a list can have any length. The page
//! must not grow with it: a person reads the page before the signature. So the page has the rule
//! of a list, one line for each table and reason, and the rows of the few accounts that matter
//! to the signers. The number and the digest cover every row, and a file beside the page holds
//! them.
use super::{PrivateDirectory, Result, sha};
use iroha_adoption_import::{
    OLD_SNAPSHOT_LIMIT, decode_retired_literal, rekey_controller_id,
    taira_cut::{ADDRESS_PREFIX, SignedList},
};
use iroha_data_model::{
    account::AccountId,
    sumeragi_finality::{SumeragiFinalityProof, taira_history::TairaOriginV1},
};
use iroha_primitives::numeric::Quantity;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Most rows that stand on the page one by one, for each of the two groups. The same limit holds
/// for the contracts that have a line of their own.
const NAMED: usize = 20;
/// Longest row on the page, in signs. The file has the whole row.
const ROW_SIGNS: usize = 400;

/// What does not depend on the rows.
pub(super) struct Part {
    pub(super) title: &'static str,
    /// The rule in plain words, and that this seat applied it to its own State.
    pub(super) rule: &'static [&'static str],
    /// What stands in the place of the rows if there is none.
    pub(super) none: &'static str,
    /// What stands above the rows. It must be true for every one without [`Row::kept`].
    pub(super) some: &'static str,
    /// The first word of the line with the numbers.
    pub(super) name: &'static str,
    /// The file with every row.
    pub(super) file: &'static str,
}

/// One row, with what the page says about it.
///
/// The table and the reason are fixed texts, so their pairs are few, whatever a row holds.
pub(super) struct Row {
    /// The row as the file has it.
    pub(super) line: String,
    pub(super) table: &'static str,
    pub(super) reason: &'static str,
    /// The old addresses of the accounts whose row it is. A row without an owner has none.
    pub(super) owners: Vec<String>,
    /// The stake of the row. Only a returned stake has one.
    pub(super) sum: Option<Quantity>,
    /// Whether another account than the owner could write the owner into the row.
    pub(super) named_by_others: bool,
    /// The new State has the row too. Such rows stand under a heading of their own.
    pub(super) kept: Option<Kept>,
}

/// A row of the archive that goes on as well.
pub(super) enum Kept {
    Row,
    /// The row lies in the storage of the contract with this address, and no rule can convert it.
    Contract(String),
}

/// One list with every row.
pub(super) struct List {
    part: &'static Part,
    /// Sorted by the bytes of their lines.
    rows: Vec<Row>,
    /// One line for each table and reason, first of the rows that stand under the heading of the
    /// list and then of those that the new State keeps.
    groups: [Vec<String>; 2],
    /// How many rows of each contract no rule can convert.
    contracts: BTreeMap<String, usize>,
    /// The numbers of the list, without its digest.
    counts: String,
    /// The bytes of the file.
    text: String,
    signed: SignedList,
}

impl List {
    pub(super) fn new(part: &'static Part, rows: Vec<Row>) -> Result<Self> {
        let counts = format!("{}={}", part.name, rows.len());
        Self::counted(part, rows, counts)
    }

    /// A list with other numbers than its length alone. The caller has checked them.
    pub(super) fn counted(part: &'static Part, mut rows: Vec<Row>, counts: String) -> Result<Self> {
        rows.sort_by(|left, right| left.line.cmp(&right.line));
        // The digest and the file separate the rows by a line feed and by nothing else.
        if rows.iter().any(|row| row.line.contains('\n')) {
            return Err(format!("a row of the list {} has more than one line", part.name).into());
        }
        let text: String = rows
            .iter()
            .flat_map(|row| [row.line.as_str(), "\n"])
            .collect();
        let mut contracts = BTreeMap::new();
        for row in &rows {
            if let Some(Kept::Contract(address)) = &row.kept {
                *contracts.entry(address.clone()).or_default() += 1;
            }
        }
        Ok(Self {
            groups: [groups(&rows, false)?, groups(&rows, true)?],
            contracts,
            signed: SignedList {
                count: u32::try_from(rows.len())?,
                sha256: sha(text.as_bytes()),
            },
            part,
            rows,
            counts,
            text,
        })
    }

    /// What the validators sign of this list.
    pub(super) const fn signed(&self) -> SignedList {
        self.signed
    }

    /// The numbers and the digest, as `convert-state` prints them for the lists that it has.
    pub(super) fn numbers(&self) -> String {
        let Self { part, counts, .. } = self;
        let digest = hex::encode(self.signed.sha256);
        format!("{counts} {}_sha256={digest}", part.name)
    }

    /// The name and the bytes of the file with every row.
    pub(super) fn file(&self) -> (&'static str, &[u8]) {
        (self.part.file, self.text.as_bytes())
    }

    /// Every row, as the file has it.
    pub(super) fn lines(&self) -> impl Iterator<Item = &str> {
        self.rows.iter().map(|row| row.line.as_str())
    }

    /// One line for each contract with rows that no rule can convert, sorted by its address.
    pub(super) fn contracts(&self) -> impl Iterator<Item = String> {
        self.contracts
            .iter()
            .map(|(address, rows)| format!("contract={address} rows={rows}"))
    }

    /// The part of the page about this list. Its length depends on the tables and reasons that
    /// occur, and up to a limit on the rows of the `known` accounts and on the contracts, but on
    /// no other number of rows.
    pub(super) fn page(&self, known: &Known) -> Vec<String> {
        let part = self.part;
        let mut lines = vec![part.title.to_owned()];
        lines.extend(part.rule.iter().map(|line| (*line).to_owned()));
        if self.rows.is_empty() {
            lines.push(part.none.to_owned());
        } else {
            let [only_here, kept] = &self.groups;
            if !only_here.is_empty() {
                lines.push(part.some.to_owned());
                lines.extend(only_here.iter().cloned());
            }
            if !kept.is_empty() {
                lines.push("  THE NEW STATE HOLDS THESE ROWS TOO:".to_owned());
                lines.extend(kept.iter().cloned());
            }
            lines.extend(self.one_by_contract(known));
            lines.extend(self.one_by_one(known));
        }
        lines.push(format!("  In numbers: {}", self.numbers()));
        lines.push(format!("  Complete list: {}", part.file));
        lines
    }

    /// The contracts with rows that no rule can convert. Those with an image of their author come
    /// first, because only they run after the cut. So nobody hides one behind other contracts.
    fn one_by_contract(&self, known: &Known) -> Vec<String> {
        if self.contracts.is_empty() {
            return Vec::new();
        }
        let line = |supplied: bool| {
            let rows = self.contracts.iter();
            let rows = rows
                .filter(move |(address, _)| known.supplied.contains(address.as_str()) == supplied);
            let end = if supplied {
                " (its author supplied a new program)"
            } else {
                ""
            };
            rows.map(move |(address, rows)| format!("    contract={address} rows={rows}{end}"))
        };
        let mut lines =
            vec!["  ROWS OF A CONTRACT THAT NO RULE CAN CONVERT, for each contract:".to_owned()];
        lines.extend(line(true).chain(line(false)).take(NAMED));
        if let Some(more) = more(self.contracts.len()) {
            lines.push(format!(
                "    and {more} more contracts. Read them in the file."
            ));
        }
        lines
    }

    /// The rows of the `known` accounts. The rows whose owner the old network checked come first.
    /// A stranger can make many rows that name a known account, but only in the second group.
    fn one_by_one(&self, known: &Known) -> Vec<String> {
        // One account can have many rows, and an address is slow to read.
        let owners = self.rows.iter().flat_map(|row| &row.owners);
        let owners: BTreeSet<_> = owners.map(String::as_str).collect();
        let shown: BTreeSet<_> = owners.into_iter().filter(|name| known.has(name)).collect();
        let rows = |named_by_others: bool| -> Vec<&Row> {
            self.rows
                .iter()
                .filter(|row| row.named_by_others == named_by_others)
                .filter(|row| row.owners.iter().any(|name| shown.contains(name.as_str())))
                .collect()
        };
        let (own, named) = (rows(false), rows(true));
        if own.is_empty() && named.is_empty() {
            return vec![
                "  No row names an account of the genesis or the paying account as its owner."
                    .to_owned(),
            ];
        }
        let mut lines = vec![
            "  THE ROWS OF THE ACCOUNTS OF THE GENESIS (the validators are among them) AND OF THE"
                .to_owned(),
            "  ACCOUNT THAT PAYS FOR A+1 AND A+2, one by one:".to_owned(),
        ];
        lines.extend(first(&own, ""));
        lines.extend(first(&named, " (named by somebody else)"));
        lines
    }
}

/// The first rows of one group, and how many more there are.
fn first(rows: &[&Row], end: &str) -> Vec<String> {
    let mut lines: Vec<_> = rows
        .iter()
        .take(NAMED)
        .map(|row| {
            let shown = match row.line.char_indices().nth(ROW_SIGNS) {
                None => row.line.clone(),
                Some((at, _)) => format!("{} (cut, read it in the file)", &row.line[..at]),
            };
            format!("    {shown}{end}")
        })
        .collect();
    if let Some(more) = more(rows.len()) {
        lines.push(format!(
            "    and {more} more of these rows. Read them in the file."
        ));
    }
    lines
}

/// How many of them do not stand on the page.
fn more(count: usize) -> Option<usize> {
    count.checked_sub(NAMED).filter(|more| *more > 0)
}

/// One line for each table and reason: how many rows, of how many accounts, how many without an
/// account, with which stake. Only the rows that the new State keeps, or only the others.
fn groups(rows: &[Row], kept: bool) -> Result<Vec<String>> {
    #[derive(Default)]
    struct Group<'a> {
        rows: usize,
        owners: BTreeSet<&'a str>,
        without_owner: usize,
        sum: Option<Quantity>,
    }
    let mut found: BTreeMap<_, Group<'_>> = BTreeMap::new();
    for row in rows.iter().filter(|row| row.kept.is_some() == kept) {
        let group = found.entry((row.table, row.reason)).or_default();
        group.rows += 1;
        group.without_owner += usize::from(row.owners.is_empty());
        group.owners.extend(row.owners.iter().map(String::as_str));
        if let Some(amount) = &row.sum {
            let sum = group.sum.take().unwrap_or_else(Quantity::zero);
            let sum = sum
                .checked_add(amount)
                .map_err(|_| "a sum of the returned stakes is out of range")?;
            group.sum = Some(sum);
        }
    }
    let line = |((table, reason), group): ((&str, &str), Group<'_>)| {
        let sum = group
            .sum
            .map_or_else(String::new, |sum| format!(" sum={sum}"));
        let nobody = match group.without_owner {
            0 => String::new(),
            rows => format!(" without_owner={rows}"),
        };
        format!(
            "    table={table} rows={} owners={}{nobody}{sum} reason=\"{reason}\"",
            group.rows,
            group.owners.len()
        )
    };
    Ok(found.into_iter().map(line).collect())
}

/// What the signers know. The page shows it one by one: the rows of the accounts of the genesis,
/// which include every validator of the genesis, and of those that pay for A+1 and A+2, and the
/// contracts that run a new program.
pub(super) struct Known {
    /// Every public key of an account in the genesis.
    genesis: BTreeSet<[u8; 32]>,
    /// The new IDs, as the two transactions have them.
    payers: BTreeSet<AccountId>,
    /// The addresses of every contract whose author supplied a program.
    supplied: BTreeSet<String>,
}

impl Known {
    pub(super) fn new(payers: BTreeSet<AccountId>, supplied: BTreeSet<String>) -> Result<Self> {
        Ok(Self {
            genesis: genesis_keys()?,
            payers,
            supplied,
        })
    }

    /// `owner` is an old address. Only an account with keys can sign, so the rule for these
    /// accounts gives the new ID of every payer.
    fn has(&self, owner: &str) -> bool {
        let Ok(id) = decode_retired_literal(owner, ADDRESS_PREFIX) else {
            return false;
        };
        key(&id).is_some_and(|key| self.genesis.contains(&key))
            || rekey_controller_id(&id)
                .is_ok_and(|id| self.payers.contains(&AccountId::from_id_bytes(id)))
    }
}

/// The key of an account that has one Ed25519 key, from its old ID.
fn key(id: &[u8]) -> Option<[u8; 32]> {
    /// One key, of this kind, with this length.
    const SINGLE: [u8; 4] = [2, 0, 1, 32];
    id.strip_prefix(&SINGLE)?.try_into().ok()
}

/// Every public key in the authenticated genesis of the old network.
///
/// Its encoding puts the length 1 before each byte of a key. So a key is a run of 64 bytes in
/// which every other byte is 1. A run that is no key does no harm: it is the key of nobody.
fn genesis_keys() -> Result<BTreeSet<[u8; 32]>> {
    let bytes: &[u8] = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/sumeragi/taira-adoption/1.norito"
    ));
    let proof: SumeragiFinalityProof =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))?;
    TairaOriginV1::authenticate(&proof).map_err(|_| "the genesis in this program is not valid")?;
    Ok(bytes
        .windows(64)
        .filter(|run| run.iter().step_by(2).all(|length| *length == 1))
        .map(|run| std::array::from_fn(|at| run[2 * at + 1]))
        .collect())
}

/// Read the files of these lists again and compare them with the finished page.
///
/// The page is the only thing that a person reads, so it decides: for each list it names the
/// file, and the line before has the digest.
pub(super) fn check_folder<'a>(
    folder: &Path,
    page: &str,
    lists: impl IntoIterator<Item = &'a List>,
) -> Result<()> {
    let folder = PrivateDirectory::open(folder)?;
    let lines: Vec<_> = page.lines().collect();
    for part in lists.into_iter().map(|list| list.part) {
        let (name, file) = (part.name, part.file);
        let wanted = format!("  Complete list: {file}");
        let start = format!("  In numbers: {name}=");
        let before = format!(" {name}_sha256=");
        let named: Vec<_> = lines
            .windows(2)
            .filter(|pair| pair[1] == wanted && pair[0].starts_with(&start))
            .filter_map(|pair| pair[0].rsplit_once(&before))
            .collect();
        let [(_, digest)] = named.as_slice() else {
            return Err(format!("the page does not name the file {file} exactly once").into());
        };
        let bytes = folder
            .read(file, OLD_SNAPSHOT_LIMIT)
            .map_err(|error| format!("the list {file} beside the page: {error}"))?;
        if hex::encode(sha(&bytes)) != *digest {
            return Err(format!("the file {file} is not the list that the page names").into());
        }
    }
    folder.revalidate()?;
    Ok(())
}

#[cfg(test)]
#[path = "lists/tests.rs"]
pub(super) mod tests;
