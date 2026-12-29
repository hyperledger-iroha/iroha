//! The rows of the release itself in the storage of the contracts, read a second time.
//!
//! One table holds the storage of every contract and also rows of the release: names, claims of
//! the faucet, rules for the holders of an asset, the reserves of storage providers. Each row is
//! one encoded value. [`KINDS`] says for each kind where the old layout has an account, and
//! `wire` puts the new ID there. A row of a kind that is not in the list must be the same byte
//! for byte, with the same path.
//!
//! A path can hold the digest of an account. Then it changes with the ID. The digest is looked
//! up among the digests of all old accounts, so a row that kept its old path makes the two
//! States differ. Nobody would find such a row again.
//!
//! Some rows end with the cut, and each one is in the list of the archive: what somebody signed
//! for the old network ([`ENDED`]), an open multisig proposal with the approvals of its old
//! signers, a finished movement of a retail account, and the counter of an account that nothing
//! names any more. The other rows below `multisig/` have a reader in
//! `commission::second_multisig`.

use super::{
    ArchivedRow, OPEN, Parts, Refusal, Table,
    contract_rows::of_contract,
    each_row,
    old_stakes::decoded,
    parts, same,
    source::{Names, images},
    wire::{Accounts, Shape, counted, elements, join, payload, reframed, split},
};
use iroha_core::runtime::lifecycle_activation::taira_migration::CERTIFICATE_PATH;
use iroha_crypto::Hash;
use iroha_data_model::{
    isi::{InstructionBox, asset_fi::TransferToLinkedFiV1},
    sorafs::reserve::ReserveAuthorityPolicyV1,
};
use norito::{
    codec::Encode as _,
    json::{self, Value},
};
use std::collections::{BTreeMap, BTreeSet};

const TABLE: &str = "smart_contract_state";
const NAMES: &str = "sns/records/";
const CLAIMS: &str = "faucet_claim_consumed_v1/";
/// A claim in the path is this digest over the account and the request.
const CLAIM_DOMAIN: &[u8] = b"iroha.faucet.claim.consumed.key.v1\0";
/// The state of the reserves. It has the rules that every other reserve row names by a digest.
const RESERVES: &str = "sorafs_reserve_state_v1";
const ADMISSIONS: &str = "sorafs/provider_admission/";
const RECEIPTS: &str = "sc/native/asset_fi_transfer_receipt_v1/";
/// The rules of a daily limit. Another row names them by a digest.
const RETAIL: &str = "retail_day_policy_v1/";
/// The mints and burns under such a limit, and the movements of single accounts.
const MOVEMENTS: &str = "retail_day_monetary_operation_v1/";
/// The data that an account uploaded. The path has the digest of the framed account.
const UPLOADS: &str = "da_ingest_quota_v1/authority/";
/// What the old network signed for, or what begins again in this one.
const ENDED: [&str; 5] = [
    // A sealed transaction. It has the ID of the old network inside.
    "sealed_tx_commitment_",
    // The journal of repairs in SoraFS.
    "sorafs_repair_",
    // A part of a sponsor's vault, and what a data space used of it.
    "pkdeploy_verified_fee_sponsor_vault_allocation_",
    "pkdeploy_fee_sponsor_vault_allocation_",
    // The issuer signed the identity of an account over its old ID.
    "retail_day_identity_v1/",
];
const MULTISIG: &str = "multisig/";
const PROPOSALS: &str = "multisig/proposal/";

/// What of a path changes with an account.
enum Moves {
    Nothing,
    /// These steps are the digest over the text of an address.
    Texts(&'static [usize]),
    /// This step is the digest over a framed account.
    Frame(usize),
    /// The path of a claim commits to the account in the row.
    Claim,
}

struct Kind {
    /// The beginning of the path.
    path: &'static str,
    framed: bool,
    shape: Shape,
    moves: Moves,
}

const fn kind(path: &'static str, framed: bool, shape: Shape, moves: Moves) -> Kind {
    Kind {
        path,
        framed,
        shape,
        moves,
    }
}

const ACCOUNT: Shape = Shape::Account;
/// An institution, or an account that the rules for holders do not count.
const OFFICE: Shape = Shape::Members(4, &[(1, ACCOUNT)]);
const ATTESTATION: Shape = Shape::Members(6, &[(1, ACCOUNT), (2, ACCOUNT)]);
const LINK: Shape = Shape::Members(11, &[(1, ACCOUNT), (2, ACCOUNT)]);
const RECEIPT: Shape = Shape::Members(
    16,
    &[
        (4, Shape::Members(5, &[(1, ACCOUNT)])),
        (5, ACCOUNT),
        (6, Shape::Maybe(&Shape::Members(3, &[(1, ACCOUNT)]))),
        (7, OFFICE),
        (8, ATTESTATION),
        (9, LINK),
    ],
);
/// The owner of a name, and the address that a controller of the name stands for.
const NAME: Shape = Shape::Members(
    13,
    &[
        (2, ACCOUNT),
        (
            4,
            Shape::Each(&Shape::Members(4, &[(1, Shape::Maybe(&Shape::Address))])),
        ),
    ],
);
/// The steward of a suffix, the accounts of reserved names, and the account that splits fees.
const SUFFIX: Shape = Shape::Members(
    16,
    &[
        (2, ACCOUNT),
        (
            9,
            Shape::Each(&Shape::Members(4, &[(1, Shape::Maybe(&ACCOUNT))])),
        ),
        (13, ACCOUNT),
    ],
);
/// Custody, treasury, operations and decision.
const RESERVE_RULES: Shape = Shape::Members(
    14,
    &[(5, ACCOUNT), (6, ACCOUNT), (7, ACCOUNT), (8, ACCOUNT)],
);
const RESERVE_STATE: Shape = Shape::Members(
    2,
    &[(
        0,
        Shape::Members(4, &[(0, RESERVE_RULES), (1, Shape::Rules), (2, ACCOUNT)]),
    )],
);
const RESERVE_PROVIDER: Shape = Shape::Members(
    14,
    &[(0, Shape::Members(6, &[(1, ACCOUNT)])), (1, Shape::Rules)],
);
const RESERVE_MOVEMENT: Shape = Shape::Members(
    12,
    &[(4, ACCOUNT), (6, Shape::Rules), (9, Shape::Maybe(&ACCOUNT))],
);
const RESERVE_EVENT: Shape = Shape::Members(
    4,
    &[(3, Shape::Members(8, &[(3, Shape::Rules), (6, ACCOUNT)]))],
);

/// The provider that appeals, and the account that decides.
const RESERVE_APPEAL: Shape = Shape::Members(12, &[(2, ACCOUNT), (9, Shape::Maybe(&ACCOUNT))]);
/// The issuer of identities, the issuer of the money, and the reserve.
const RETAIL_RULES: Shape = Shape::Members(9, &[(4, ACCOUNT), (6, ACCOUNT), (7, ACCOUNT)]);

/// Every kind of row with an account in its value or in its path.
static KINDS: [Kind; 22] = [
    kind(NAMES, false, NAME, Moves::Nothing),
    kind("sns/policies/", false, SUFFIX, Moves::Nothing),
    kind(
        "sns/auto_renew/",
        false,
        Shape::Members(8, &[(2, ACCOUNT)]),
        Moves::Nothing,
    ),
    kind(
        CLAIMS,
        false,
        Shape::Members(4, &[(1, ACCOUNT)]),
        Moves::Claim,
    ),
    kind(
        "asset_uid_policy_v1/",
        true,
        Shape::Members(8, &[(3, Shape::Accounts)]),
        Moves::Nothing,
    ),
    kind(
        "asset_uid_binding_v1/",
        true,
        Shape::Members(3, &[(1, ACCOUNT)]),
        Moves::Texts(&[2]),
    ),
    kind("asset_uid_system_v1/", true, OFFICE, Moves::Texts(&[2])),
    kind(
        "asset_uid_reader_v1/",
        true,
        Shape::Same,
        Moves::Texts(&[2]),
    ),
    kind("asset_fi_v1/", true, OFFICE, Moves::Texts(&[2])),
    kind(
        "asset_fi_link_attestation_v1/",
        true,
        ATTESTATION,
        Moves::Texts(&[2, 3]),
    ),
    kind("asset_fi_link_v1/", true, LINK, Moves::Texts(&[2])),
    kind(RECEIPTS, true, RECEIPT, Moves::Texts(&[4])),
    kind(RESERVES, true, RESERVE_STATE, Moves::Nothing),
    kind(
        "sorafs_reserve_provider_v1_",
        true,
        RESERVE_PROVIDER,
        Moves::Nothing,
    ),
    kind(
        "sorafs_reserve_movement_v1_",
        true,
        RESERVE_MOVEMENT,
        Moves::Nothing,
    ),
    kind(
        "sorafs_reserve_event_v1_",
        true,
        RESERVE_EVENT,
        Moves::Nothing,
    ),
    kind(
        "sorafs_reserve_appeal_v1_",
        true,
        RESERVE_APPEAL,
        Moves::Nothing,
    ),
    kind(RETAIL, true, RETAIL_RULES, Moves::Nothing),
    kind(
        "retail_day_activation_v1/",
        true,
        Shape::Members(5, &[(2, Shape::Rules)]),
        Moves::Nothing,
    ),
    kind(
        ADMISSIONS,
        true,
        Shape::Members(9, &[(6, Shape::Maybe(&ACCOUNT))]),
        Moves::Nothing,
    ),
    // The pins and the uploads of an account. The value counts them and names nobody.
    kind(
        "sorafs_pin_accounting_v1/authority/",
        true,
        Shape::Same,
        Moves::Frame(2),
    ),
    kind(UPLOADS, true, Shape::Same, Moves::Frame(2)),
];

/// The kind of a row. `None`: it names no account, so it stays as it is.
fn kind_of(path: &str) -> Option<&'static Kind> {
    let kind = KINDS.iter().find(|kind| path.starts_with(kind.path))?;
    // The two counters of the council are numbers. Only `head` and `history` hold a record.
    let (_, last) = path
        .strip_prefix(ADMISSIONS)
        .map_or(("", ""), |rest| rest.split_once('/').unwrap_or_default());
    let record = last == "head" || last.starts_with("history/");
    (kind.path != ADMISSIONS || record).then_some(kind)
}

/// Paths and the text of each row after A, then those that A changed as they were before A.
/// `None`: the row did not exist.
type Texts = [Vec<(String, Option<String>)>; 2];

/// The rows of the release. The storage of contracts is large, so its rows are not copied.
fn texts(world: &Parts<'_>) -> Option<Texts> {
    let images = parts(world.get(TABLE)?).ok()?;
    if images.len() != 2 {
        return None;
    }
    let read = |image: &str| {
        let mut rows = Vec::new();
        each_row(images.get(image)?, |path, row| {
            if !of_contract(path) {
                let row = match (image, row) {
                    ("blocks", row) => Some(row.to_owned()),
                    (_, "null") => None,
                    (_, row) => {
                        let row = parts(row).ok()?;
                        let (1, Some(value)) = (row.len(), row.get("value")) else {
                            return None;
                        };
                        Some(value.to_string())
                    }
                };
                rows.push((path.to_owned(), row));
            }
            Some(())
        })?;
        Some(rows)
    };
    Some([read("blocks")?, read("revert")?])
}

fn bytes(text: &str) -> Option<Vec<u8>> {
    json::from_str(text).ok()
}

/// The payment of a receipt has a digest beside it, and this release computes the digest again
/// when it opens a State. The digest of the call stays: it is a fact of the old network.
fn paid(receipt: &[u8]) -> Option<Vec<u8>> {
    let mut members: Vec<_> = split(receipt)?.iter().map(|part| part.to_vec()).collect();
    let payment: TransferToLinkedFiV1 = decoded(&members[4])?;
    let payment = norito::encode_canonical(&InstructionBox::from(payment)).ok()?;
    members[3] = Hash::new(payment).encode();
    Some(join(&members))
}

/// The path of a claim of the faucet.
fn claim(row: &[u8]) -> Option<String> {
    let [_, account, request, _] = split(row)?[..] else {
        return None;
    };
    let digest = Hash::new([CLAIM_DOMAIN, account, request].concat());
    Some(format!("{CLAIMS}{}", hex::encode(digest.as_ref())))
}

/// The entry of an open multisig proposal in the list. Its key also says until when it was open
/// and how many signers had approved it.
fn proposal(path: &str, row: &[u8]) -> Option<String> {
    let members = split(payload(row)?)?;
    let (10, [deadline, approvals]) = (members.len(), members.last_chunk::<2>()?) else {
        return None;
    };
    let (deadline, rest) = counted(deadline)?;
    let accounts = elements(approvals)?;
    let different: BTreeSet<_> = accounts.iter().collect();
    (rest.is_empty() && different.len() == accounts.len())
        .then(|| format!("{path} deadline_ms={deadline} approvals={}", accounts.len()))
}

/// Whether a movement under a daily limit names an account. Its new row would need the identity
/// of the account, and that ends with the cut.
fn of_an_account(row: &[u8]) -> Option<bool> {
    let [_, _, account, _, _] = split(payload(row)?)?[..] else {
        return None;
    };
    Some(account != [0])
}

struct Reader<'a> {
    accounts: Accounts<'a>,
    /// The digest in the path of a counter, and the same digest of the new ID. Only a registered
    /// account and one that pinned something has one.
    counters: BTreeMap<String, String>,
    archived: BTreeSet<ArchivedRow>,
}

impl<'a> Reader<'a> {
    /// Learn the digests of every account that can stand in a path.
    fn new(old: &Parts<'_>, names: &'a Names<'a>) -> Result<Self, Refusal> {
        const PINS: &str = "pin_manifests";
        let mut accounts = Accounts::new(names);
        for address in names.registered() {
            accounts.id(address).ok_or(Refusal::form("accounts"))?;
        }
        // An account can pin something and then remove itself. The count of its pins stays.
        for pin in images(old, PINS)?.iter().flat_map(|image| image.values()) {
            let pin = pin.get("value").unwrap_or(pin);
            if let Some(payer) = pin.get("submitted_by") {
                let id = payer.as_str().and_then(|payer| accounts.id(payer));
                id.ok_or(Refusal::form(PINS))?;
            } else if *pin != Value::Null {
                return Err(Refusal::form(PINS));
            }
        }
        Ok(Self {
            counters: accounts.frames.clone(),
            accounts,
            archived: BTreeSet::new(),
        })
    }

    /// Learn what the digest of the rules becomes, if other rows name the rules of this row.
    fn learn(&mut self, path: &str, row: &str) -> Option<()> {
        if path == RESERVES {
            self.learn_reserves(&bytes(row)?)?;
        } else if path.starts_with(RETAIL) {
            let old = bytes(row)?;
            let (_, new) = self.row(path, &old)?;
            let [old, new] = [old, new].map(|rules| <[u8; 32]>::from(Hash::new(rules)).to_vec());
            self.accounts.rules.insert(old, new);
        }
        Some(())
    }

    /// The state of the reserves has the digest beside the rules.
    fn learn_reserves(&mut self, state: &[u8]) -> Option<()> {
        let [record, _] = split(payload(state)?)?[..] else {
            return None;
        };
        let [rules, digest, _, _] = split(record)?[..] else {
            return None;
        };
        let new = RESERVE_RULES.renamed(rules, &mut self.accounts)?;
        let new: ReserveAuthorityPolicyV1 = decoded(&new)?;
        let new = new.digest().ok()?;
        self.accounts.rules.insert(digest.to_vec(), new.to_vec());
        Some(())
    }

    fn path(&self, kind: &Kind, path: &str, old: &[u8], new: &[u8]) -> Option<String> {
        let moved = |digests: &BTreeMap<String, String>, at: &[usize]| {
            let mut steps: Vec<_> = path.split('/').collect();
            for at in at {
                let step = steps.get_mut(*at)?;
                *step = digests.get(*step)?.as_str();
            }
            Some(steps.join("/"))
        };
        match kind.moves {
            Moves::Nothing => Some(path.to_owned()),
            Moves::Texts(at) => moved(&self.accounts.texts, at),
            Moves::Frame(at) => moved(&self.counters, &[at]),
            Moves::Claim => (claim(old)? == path).then(|| claim(new))?,
        }
    }

    /// The path and the bytes of an old row in the converted State.
    fn row(&mut self, path: &str, old: &[u8]) -> Option<(String, Vec<u8>)> {
        let Some(kind) = kind_of(path) else {
            return Some((path.to_owned(), old.to_vec()));
        };
        let accounts = &mut self.accounts;
        let new = if kind.framed {
            reframed(old, |payload| {
                let new = kind.shape.renamed(payload, accounts)?;
                if kind.path == RECEIPTS {
                    paid(&new)
                } else {
                    Some(new)
                }
            })?
        } else {
            kind.shape.renamed(old, accounts)?
        };
        Some((self.path(kind, path, old, &new)?, new))
    }

    /// Whether a row ends with the cut. Then it is in the list from here on.
    fn ends(&mut self, path: &str, undo: bool, text: &str) -> Option<bool> {
        let without_account = || {
            let account = path.strip_prefix(UPLOADS)?;
            Some(!self.counters.contains_key(account))
        };
        let key = if path.starts_with(PROPOSALS) && !undo {
            proposal(path, &bytes(text)?)?
        } else if ENDED.iter().any(|kind| path.starts_with(kind))
            || path.starts_with(MOVEMENTS) && of_an_account(&bytes(text)?)?
            || without_account() == Some(true)
        {
            path.to_owned()
        } else {
            return Some(false);
        };
        let row = ArchivedRow::gone(TABLE, key, undo, text);
        self.archived.insert(row).then_some(true)
    }
}

type Rows = Table<String, Vec<u8>>;

/// The rows that the converted State must hold.
fn expected(old: &Texts, reader: &mut Reader<'_>) -> Option<Rows> {
    let [now, undo] = old;
    for (path, row) in now.iter().chain(undo) {
        if let Some(row) = row {
            reader.learn(path, row)?;
        }
    }
    let mut rows = Rows {
        now: BTreeMap::new(),
        before: BTreeMap::new(),
    };
    let mut moved = BTreeMap::new();
    for (path, row) in now {
        let row = row.as_ref()?;
        if reader.ends(path, false, row)? || path.starts_with(MULTISIG) {
            continue;
        }
        let (new, row) = reader.row(path, &bytes(row)?)?;
        moved.insert(path, new.clone());
        if rows.now.insert(new, row).is_some() {
            return None;
        }
    }
    for (path, row) in undo {
        let (new, row) = match row {
            Some(row) => {
                if reader.ends(path, true, row)? || path.starts_with(MULTISIG) {
                    continue;
                }
                let (new, row) = reader.row(path, &bytes(row)?)?;
                (new, Some(row))
            }
            // The row began in the last block. If its present row ended with the cut, or if there
            // is none, then nothing was there before and nothing is there now.
            None => match moved.get(path) {
                Some(new) => (new.clone(), None),
                None => continue,
            },
        };
        if rows.before.insert(new, row).is_some() {
            return None;
        }
    }
    Some(rows)
}

/// The rows of the converted State, without the receipt of the conversion itself.
fn converted(new: Texts) -> Option<Rows> {
    let own = |path: &str| path.starts_with(MULTISIG);
    let [now, undo] = new;
    let mut rows = Rows {
        now: BTreeMap::new(),
        before: BTreeMap::new(),
    };
    for (path, row) in now {
        if own(&path) || path == CERTIFICATE_PATH {
            continue;
        }
        let twice = rows.now.insert(path, bytes(&row?)?);
        twice.is_none().then_some(())?;
    }
    for (path, row) in undo {
        if own(&path) || row.is_none() && !rows.now.contains_key(&path) {
            continue;
        }
        let row = match row {
            Some(row) => Some(bytes(&row)?),
            None => None,
        };
        let twice = rows.before.insert(path, row);
        twice.is_none().then_some(())?;
    }
    Some(rows)
}

/// What the comparison found.
pub(super) struct Found {
    /// The rows after A that go on.
    pub(super) rows: usize,
    /// Names, and claims of the faucet, among them.
    pub(super) names: usize,
    pub(super) claims: usize,
    pub(super) archived: BTreeSet<ArchivedRow>,
    /// The old addresses of all accounts that the State registers or that one of the rows names.
    pub(super) named: BTreeSet<String>,
}

/// Compare the rows of the release itself in both images.
///
/// # Errors
///
/// 1765: a row differs, is missing or is new, or an old row has another form than its kind.
/// 1761: a table is missing or has another form.
pub(super) fn compare(
    old: &Parts<'_>,
    new: &Parts<'_>,
    names: &Names<'_>,
) -> Result<Found, Refusal> {
    let form = || Refusal::form(TABLE);
    let differs = || Refusal::new(OPEN, TABLE);
    let mut reader = Reader::new(old, names)?;
    let expected = expected(&texts(old).ok_or_else(form)?, &mut reader).ok_or_else(differs)?;
    let found = converted(texts(new).ok_or_else(form)?).ok_or_else(form)?;
    same(&expected, &found, OPEN, TABLE)?;
    let count = |kind: &str| {
        let paths = expected.now.keys();
        paths.filter(|path| path.starts_with(kind)).count()
    };
    Ok(Found {
        rows: expected.now.len(),
        names: count(NAMES),
        claims: count(CLAIMS),
        archived: reader.archived,
        named: reader.accounts.named(),
    })
}
