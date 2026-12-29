//! Refuse the cut while offline money is not back on the ledger.
//!
//! The credential of an offline wallet names its account by the old ID. The new release
//! refuses every claim under it, so money that is still loaded at the last old block A can
//! never be withdrawn after the cut. For each offline scheme, loads minus payouts must be 0
//! at A, and the reserve account must hold exactly that number.
//!
//! Working choice, owner decision 21: withdraw first, hard stop at 0. Only a remainder that
//! the owner accepted by its exact amount may stay. It is a field of the signed choices.
//!
//! The check runs more than once. The first conversion and the request for the signatures come
//! before anything is signed. They take the amounts from a file of the seat, as
//! [`Accepted::Unsigned`]. The cut run and operation 4 come after it. They call
//! [`check_signed`], which takes the amounts from the four signatures and from nowhere else.
//!
//! This reads the source tables and changes nothing. It decodes the old rows itself and is
//! therefore a second reader beside the converter in `wallet`.

use super::{Path, PrivateDirectory, Result, TAIRA_DISCRIMINANT, digest, hash, reconstruct::parts};
use crate::migration::read;
use iroha_adoption_import::{
    OLD_SNAPSHOT_LIMIT,
    predecessor::predecessor_id_bytes,
    retired_literal,
    taira_cut::{OfflineRemainder as Remainder, SignedChoices},
};
use iroha_data_model::{
    account::AccountController,
    asset::AssetBalanceScope,
    isi::kagemusha_wallet::KagemushaWalletLoadReceiptV1,
    kagemusha::{
        KagemushaWalletAssetScopeV1, KagemushaWalletChargeQuoteV1,
        KagemushaWalletLedgerKeyV1 as Key, KagemushaWalletPayoutRecordV1, KagemushaWalletSchemeV1,
    },
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_primitives::numeric::{Numeric, Quantity};
use norito::json::{self, JsonDeserialize, JsonKeyCodec as _, Value};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fmt,
};

type Digest = [u8; 32];
type Checked<T> = std::result::Result<T, Refusal>;

const REGISTRATION: u8 = 1;
const ISSUANCE: u8 = 3;
const UNLOAD: u8 = 4;
const FEE: u8 = 5;
const RECORD_LIMIT: usize = OLD_SNAPSHOT_LIMIT;
const NO_WORLD: &str = "the State has no world";
const USAGE: &str =
    "usage: taira-verify-history --migration offline-money SNAPSHOT SNAPSHOT_SHA256";

/// The private file that holds the accepted remainders before the choices are signed. An
/// absent file means none. For the first conversion this file alone decides. It has no effect
/// on the cut itself, because [`check_signed`] does not read it.
pub(crate) const RECORD: &str = "accepted-offline-money.txt";

/// Accepted remainders from the file of one seat. Nobody has signed them. Only [`on_file`] and
/// [`parse`] make a value of this type, so no caller can mistake it for the signed rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnsignedList(Vec<Remainder>);

impl UnsignedList {
    /// The rows for the choices that the validators are asked to sign.
    pub(crate) fn rows(&self) -> &[Remainder] {
        &self.0
    }
}

/// Where the accepted amounts come from. Every caller has to say it.
#[derive(Clone, Copy)]
pub(crate) enum Accepted<'a> {
    /// No list. Every open unit refuses.
    Nothing,
    /// The file of this seat, before the signatures.
    Unsigned(&'a UnsignedList),
    /// The choices with the four valid signatures.
    Signed(&'a SignedChoices),
}

impl<'a> Accepted<'a> {
    /// The accepted rows, for a caller that shows or stores them.
    pub(crate) fn rows(self) -> &'a [Remainder] {
        match self {
            Self::Nothing => &[],
            Self::Unsigned(list) => list.rows(),
            Self::Signed(choices) => &choices.choices().accepted_offline_remainders,
        }
    }
}

/// One line of [`RECORD`]. The signed choices hold the same row in canonical bytes.
///
/// An accepted remainder is offline money that the owner accepted as stuck, by its exact
/// amount: a phone is lost or broken. It stays in the reserve account, nobody can withdraw it
/// after the cut, and the bank pays its customer from its own account.
fn spelled(row: &Remainder) -> String {
    let [scheme, asset] = [row.scheme, row.asset].map(hex::encode);
    format!("{scheme} {asset} {}", row.units)
}

/// Read [`RECORD`]: one line `SCHEME_HEX ASSET_HEX UNITS` for each accepted remainder. Every
/// line ends with one line feed, also the last.
///
/// # Errors
///
/// Refuses any other spelling, an amount of 0, and rows that repeat or do not ascend.
pub(crate) fn parse(text: &str) -> Checked<UnsignedList> {
    if !text.is_empty() && !text.ends_with('\n') {
        return Err(Refusal::List);
    }
    let mut rows = Vec::new();
    for line in text.split_terminator('\n') {
        let words: Vec<_> = line.split(' ').collect();
        let [scheme, asset, units] = words.as_slice() else {
            return Err(Refusal::List);
        };
        let row = Remainder {
            scheme: digest(scheme).map_err(|_| Refusal::List)?,
            asset: digest(asset).map_err(|_| Refusal::List)?,
            units: units.parse().map_err(|_| Refusal::List)?,
        };
        if spelled(&row) != line {
            return Err(Refusal::List);
        }
        rows.push(row);
    }
    ordered(&rows)?;
    Ok(UnsignedList(rows))
}

/// The accepted remainders in the private folder of one seat. An absent [`RECORD`] means none.
///
/// # Errors
///
/// Refuses unsafe file custody and everything that [`parse`] refuses.
pub(crate) fn on_file(local: &PrivateDirectory) -> Result<UnsignedList> {
    let Some(text) = local.read_optional(RECORD, RECORD_LIMIT)? else {
        return Ok(UnsignedList(Vec::new()));
    };
    Ok(parse(std::str::from_utf8(&text)?)?)
}

/// One list has one encoding: rows ascend, none repeats and none accepts nothing.
fn ordered(rows: &[Remainder]) -> Checked<()> {
    if rows.iter().any(|row| row.units == 0)
        || !rows.is_sorted_by(|a, b| (a.scheme, a.asset) < (b.scheme, b.asset))
    {
        return Err(Refusal::List);
    }
    Ok(())
}

/// Everything the ledger says about the money of one registered scheme and asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Scheme {
    scheme: Digest,
    asset: Digest,
    definition: String,
    name: String,
    scale: u32,
    loads: usize,
    /// Wallets that were loaded at least once. A payment between phones is not on the
    /// ledger, so nobody can tell from it which wallet holds the money now.
    wallets: BTreeSet<Digest>,
    loaded: u128,
    /// Payout rows of the whole scheme. Such a row does not name its asset.
    payouts: usize,
    /// Loaded and not paid out. The reserve account holds exactly this.
    open: u128,
}

impl Scheme {
    fn registered(
        row: &Registration,
        balances: &BTreeMap<String, Quantity>,
        definitions: &BTreeMap<String, Value>,
    ) -> Checked<Self> {
        let definition = row.asset.asset.to_string();
        let name = definitions
            .get(&definition)
            .and_then(|record| record.get("name"))
            .and_then(Value::as_str)
            .ok_or(Refusal::Source(1707))?
            .to_owned();
        let reserve = predecessor_id_bytes(&row.reserve)
            .and_then(|id| retired_literal(&id, TAIRA_DISCRIMINANT))
            .map_err(|_| Refusal::Source(1708))?;
        let bucket = match row.balance_scope {
            AssetBalanceScope::Global => format!("{definition}#{reserve}"),
            AssetBalanceScope::Dataspace(id) => {
                format!("{definition}#{reserve}#dataspace:{}", id.as_u64())
            }
        };
        let open = match balances.get(&bucket) {
            Some(balance) => units(balance, row.asset.scale).ok_or(Refusal::Source(1709))?,
            None => 0,
        };
        Ok(Self {
            scheme: row.scheme.scheme_id(),
            asset: row.asset.asset_digest(),
            definition,
            name,
            scale: row.asset.scale,
            loads: 0,
            wallets: BTreeSet::new(),
            loaded: 0,
            payouts: 0,
            open,
        })
    }

    fn amount(&self, units: u128) -> String {
        Numeric::try_new(units, self.scale).map_or_else(
            |_| format!("{units} units of scale {}", self.scale),
            |amount| amount.to_string(),
        )
    }
}

impl fmt::Display for Scheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "scheme={} asset={} name={:?} definition={} loads={} wallets={} loaded={} payouts={} open={} open_units={}",
            hex::encode(self.scheme),
            hex::encode(self.asset),
            self.name,
            self.definition,
            self.loads,
            self.wallets.len(),
            self.amount(self.loaded),
            self.payouts,
            self.amount(self.open),
            self.open,
        )
    }
}

/// Why the cut must not happen.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// A table, key or row is not what the old release writes. The number names the check.
    Source(u32),
    /// Loads, payouts and reserve accounts of one scheme do not agree. Smallest units.
    Unbalanced {
        /// Every registered asset of the scheme, with the balance of its reserve as `open`.
        rows: Vec<Scheme>,
        /// Sum of its loads.
        loaded: u128,
        /// Sum of its payouts.
        paid: u128,
        /// Balance of its reserve accounts.
        reserve: u128,
    },
    /// Schemes whose open amount is not the accepted one, with the accepted units.
    Open(Vec<(Scheme, u128)>),
    /// The accepted remainders are not one canonical list.
    List,
    /// An accepted remainder names a scheme or asset that is not registered.
    Unknown(Remainder),
}

impl Refusal {
    /// The number for a caller that can only pass a number on. It is part of the text too.
    pub(crate) fn code(&self) -> u32 {
        match self {
            Self::Source(code) => *code,
            Self::Unbalanced { .. } => 1710,
            Self::Open(_) => 1711,
            Self::List | Self::Unknown(_) => 1712,
        }
    }
}

impl std::error::Error for Refusal {}

/// A program that ends with an error prints this form. The operator must read the text.
impl fmt::Debug for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "offline_money_refused={}: ", self.code())?;
        match self {
            Self::Source(_) => {
                f.write_str("the offline wallet rows of the source are not readable")
            }
            Self::Unbalanced {
                rows,
                loaded,
                paid,
                reserve,
            } => unbalanced(f, rows, (*loaded, *paid, *reserve)),
            Self::Open(rows) => {
                f.write_str("offline money is not back on the ledger")?;
                for (row, accepted) in rows {
                    write!(
                        f,
                        "; scheme={} asset={} name={:?} wallets={} open={} open_units={} accepted_units={accepted}",
                        hex::encode(row.scheme),
                        hex::encode(row.asset),
                        row.name,
                        row.wallets.len(),
                        row.amount(row.open),
                        row.open,
                    )?;
                }
                Ok(())
            }
            Self::List => f.write_str(
                "the accepted remainders are not one canonical list. Each line is SCHEME_HEX ASSET_HEX UNITS and ends with one line feed. The rows ascend, none repeats and none is 0",
            ),
            Self::Unknown(row) => {
                let row = spelled(row);
                write!(f, "an accepted remainder names no registered scheme: {row}")
            }
        }
    }
}

/// The text for books that do not agree. It says in which direction, because a surplus and a
/// shortage need different actions.
fn unbalanced(
    f: &mut fmt::Formatter<'_>,
    rows: &[Scheme],
    (loaded, paid, reserve): (u128, u128, u128),
) -> fmt::Result {
    let amount = |units: u128| match rows {
        [row] => format!("{} {:?} ({units} units)", row.amount(units), row.name),
        _ => format!("{units} units of several assets"),
    };
    let what = match loaded.checked_sub(paid) {
        None => format!(
            "more was paid out than was ever loaded, by {}. The rows are wrong",
            amount(paid - loaded)
        ),
        Some(open) if reserve > open => format!(
            "the reserve account holds {} MORE than what is still loaded. Most likely somebody sent money to it. No instruction of the old release takes it out again, and an accepted remainder does not cover it",
            amount(reserve - open)
        ),
        Some(open) => format!(
            "the reserve account holds {} LESS than what is still loaded. The rows or the balances are wrong",
            amount(open - reserve)
        ),
    };
    f.write_str(&what)?;
    for row in rows {
        write!(
            f,
            "; scheme={} asset={} name={:?} wallets={} loaded={} reserve={}",
            hex::encode(row.scheme),
            hex::encode(row.asset),
            row.name,
            row.wallets.len(),
            row.amount(row.loaded),
            row.amount(row.open),
        )?;
    }
    write!(
        f,
        "; loaded_units={loaded} paid_units={paid} reserve_units={reserve}"
    )
}

// The rows of the old release. It wrote an account as its complete controller.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::Registration")]
struct Registration {
    scheme: KagemushaWalletSchemeV1,
    asset: KagemushaWalletAssetScopeV1,
    reserve: AccountController,
    balance_scope: AssetBalanceScope,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::LoadCharge")]
struct Charge {
    quote: KagemushaWalletChargeQuoteV1,
    beneficiary: AccountController,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::LoadCommand")]
struct Command {
    scheme: Digest,
    wallet: Digest,
    asset: Digest,
    ordinal: u128,
    request_id: Digest,
    amount: u128,
    charge: Option<Charge>,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::Issuance")]
struct Load {
    command: Command,
    payer: AccountController,
    body: KagemushaWalletLoadReceiptV1,
}

/// The tables of the World at A that the check reads, as they stand in the source snapshot.
#[derive(Clone, Copy)]
pub(crate) struct Tables<'a> {
    ledger: &'a str,
    assets: &'a str,
    definitions: &'a str,
}

impl<'a> Tables<'a> {
    /// Select the tables from the members of the source World, before any is converted.
    ///
    /// # Errors
    ///
    /// Refuses a World without one of them.
    pub(crate) fn of(world: &'a BTreeMap<&str, Cow<'_, str>>) -> Checked<Self> {
        let table = |name: &str| -> Checked<&'a str> {
            world
                .get(name)
                .map(|raw| raw.as_ref())
                .ok_or(Refusal::Source(1700))
        };
        Ok(Self {
            ledger: table("kagemusha_wallet_ledger")?,
            assets: table("assets")?,
            definitions: table("asset_definitions")?,
        })
    }
}

/// The present rows of one stored table. Its undo rows describe the block before A.
fn current<T: JsonDeserialize>(table: &str) -> Checked<T> {
    let images = parts(table).map_err(|_| Refusal::Source(1701))?;
    if images.len() != 2 || !images.contains_key("revert") {
        return Err(Refusal::Source(1701));
    }
    let rows = images.get("blocks").ok_or(Refusal::Source(1701))?;
    json::from_str(rows).map_err(|_| Refusal::Source(1701))
}

/// Decode one row. Its bytes must be exactly what the type writes.
fn frame<T>(bytes: &[u8]) -> Checked<T>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    let limits = norito::canonical_decode_limits(bytes.len());
    let row: T =
        norito::decode_canonical_with_limits(bytes, limits).map_err(|_| Refusal::Source(1703))?;
    if norito::encode_canonical(&row).map_err(|_| Refusal::Source(1703))? != bytes {
        return Err(Refusal::Source(1703));
    }
    Ok(row)
}

/// A balance in the smallest unit. `None` if it has more decimals than the asset.
fn units(balance: &Quantity, scale: u32) -> Option<u128> {
    let balance = balance.as_numeric();
    let missing = scale.checked_sub(balance.scale())?;
    balance
        .try_mantissa_u128()?
        .checked_mul(10_u128.checked_pow(missing)?)
}

fn add(sum: u128, amount: u128) -> Checked<u128> {
    sum.checked_add(amount).ok_or(Refusal::Source(1709))
}

/// Add up the money of every registered scheme and compare it with the reserve accounts.
fn survey(source: Tables<'_>) -> Checked<Vec<Scheme>> {
    let rows: BTreeMap<String, Vec<u8>> = current(source.ledger)?;
    let balances: BTreeMap<String, Quantity> = current(source.assets)?;
    let definitions: BTreeMap<String, Value> = current(source.definitions)?;
    let mut schemes = BTreeMap::<(Digest, Digest), Scheme>::new();
    let mut paid = BTreeMap::<Digest, (usize, u128)>::new();
    // The key text ascends like the key bytes: all registrations come before the first load.
    for (text, bytes) in &rows {
        let key = Key::decode_json_key(text).map_err(|_| Refusal::Source(1702))?;
        let (kind, scheme, owner, entry) = key.components();
        match kind {
            REGISTRATION => {
                let row: Registration = frame(bytes)?;
                if row.scheme.network_id != TAIRA_NETWORK_ID_V1
                    || row.scheme.scheme_id() != scheme
                    || row.asset.asset_digest() != owner
                {
                    return Err(Refusal::Source(1705));
                }
                let row = Scheme::registered(&row, &balances, &definitions)?;
                schemes.insert((scheme, owner), row);
            }
            ISSUANCE => {
                let load: Load = frame(bytes)?;
                let body = &load.body;
                if (body.scheme_id, body.wallet_id, body.request_id) != (scheme, owner, entry)
                    || load.command.asset != body.asset_digest
                    || load.command.amount != body.amount
                {
                    return Err(Refusal::Source(1705));
                }
                // The online charge went to its beneficiary at once and never to the reserve.
                let row = schemes
                    .get_mut(&(scheme, body.asset_digest))
                    .ok_or(Refusal::Source(1706))?;
                row.loads += 1;
                row.loaded = add(row.loaded, body.amount)?;
                row.wallets.insert(body.wallet_id);
            }
            UNLOAD | FEE => {
                // The amount is what left the reserve, before any online charge is split off.
                let payout: KagemushaWalletPayoutRecordV1 = frame(bytes)?;
                if payout.key.ledger_key(scheme) != key {
                    return Err(Refusal::Source(1705));
                }
                let (count, sum) = paid.entry(scheme).or_default();
                *count += 1;
                *sum = add(*sum, payout.amount)?;
            }
            // Wallets, certificates, credentials, requests, reserve indexes, verifier packs,
            // event paths, and withdrawals in parts. The last step of one writes an UNLOAD row.
            2 | 6..=11 | 14..=18 => {}
            // The old release knows no other row. A new kind could hold money.
            _ => return Err(Refusal::Source(1704)),
        }
    }
    // Only a payout takes money out of a reserve, so a reserve never holds less than what is
    // open in its asset. If the sums over a scheme agree, each of its reserves therefore holds
    // exactly that, although a payout row does not name the asset.
    let registered: BTreeSet<Digest> = schemes.keys().map(|(scheme, _)| *scheme).collect();
    for scheme in registered {
        let (payouts, paid) = paid.remove(&scheme).unwrap_or_default();
        let (mut loaded, mut reserve) = (0, 0);
        for row in schemes.values_mut().filter(|row| row.scheme == scheme) {
            row.payouts = payouts;
            loaded = add(loaded, row.loaded)?;
            reserve = add(reserve, row.open)?;
        }
        if loaded.checked_sub(paid) != Some(reserve) {
            schemes.retain(|(named, _), _| *named == scheme);
            return Err(Refusal::Unbalanced {
                rows: schemes.into_values().collect(),
                loaded,
                paid,
                reserve,
            });
        }
    }
    if !paid.is_empty() {
        return Err(Refusal::Source(1706));
    }
    Ok(schemes.into_values().collect())
}

/// SHA-256 of the canonical bytes of accepted rows, also of an empty list. The four seats
/// compare it, so this is the only place that computes it. It binds the order of the rows.
///
/// # Errors
///
/// Refuses rows that have no canonical bytes.
pub(crate) fn accepted_digest(rows: &[Remainder]) -> Result<Digest> {
    Ok(hash(&norito::encode_canonical(&rows.to_vec())?))
}

/// The result of a check that passed: what was added up, and what was accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Money {
    schemes: Vec<Scheme>,
    /// [`accepted_digest`] of the accepted rows.
    accepted_sha256: Digest,
    signed: bool,
}

impl Money {
    /// [`accepted_digest`] of the accepted rows. A list that only one seat holds shows here and
    /// in no byte of the converted State.
    pub(crate) const fn accepted_sha256(&self) -> Digest {
        self.accepted_sha256
    }
}

/// Every scheme must have exactly the accepted amount open, and 0 if none is accepted.
fn judge(schemes: Vec<Scheme>, accepted: Accepted<'_>) -> Checked<Money> {
    let rows = accepted.rows();
    ordered(rows)?;
    let names =
        |row: &Scheme, given: &Remainder| (row.scheme, row.asset) == (given.scheme, given.asset);
    if let Some(given) = rows
        .iter()
        .find(|given| !schemes.iter().any(|row| names(row, given)))
    {
        return Err(Refusal::Unknown(*given));
    }
    let open: Vec<_> = schemes
        .iter()
        .map(|row| {
            let given = rows.iter().find(|given| names(row, given));
            (row, given.map_or(0, |given| given.units))
        })
        .filter(|(row, units)| row.open != *units)
        .map(|(row, units)| (row.clone(), units))
        .collect();
    if !open.is_empty() {
        return Err(Refusal::Open(open));
    }
    Ok(Money {
        schemes,
        accepted_sha256: accepted_digest(rows).map_err(|_| Refusal::List)?,
        signed: matches!(accepted, Accepted::Signed(_)),
    })
}

/// Refuse the cut unless all offline money is back on the ledger at A.
///
/// The accepted amounts lift the refusal only where they are exact. The result changes no
/// byte of the converted State.
///
/// # Errors
///
/// Names scheme, wallets and amount of all money that is still loaded.
pub(crate) fn check(source: Tables<'_>, accepted: Accepted<'_>) -> Checked<Money> {
    judge(survey(source)?, accepted)
}

/// [`check`] for a caller that holds the complete source snapshot.
///
/// # Errors
///
/// Refuses what [`check`] refuses, and a snapshot without a readable World.
pub(crate) fn check_snapshot(snapshot: &[u8], accepted: Accepted<'_>) -> Result<Money> {
    let state = parts(std::str::from_utf8(snapshot)?).map_err(unreadable)?;
    let world = parts(state.get("world").ok_or(NO_WORLD)?).map_err(unreadable)?;
    Ok(check(Tables::of(&world)?, accepted)?)
}

/// [`check`] for the last programs before the cut. No file and no argument can add an amount
/// here: the rows come from the choices that the four validators signed.
///
/// The choices name their own four keys. So the caller must also compare `Choices::source` with
/// the last block and the committee of its own archive. This function cannot do that.
///
/// # Errors
///
/// Refuses what [`check_snapshot`] refuses, and a snapshot that the choices do not name.
pub(crate) fn check_signed(snapshot: &[u8], choices: &SignedChoices) -> Result<Money> {
    if hash(snapshot) != choices.choices().source.snapshot_sha256 {
        return Err("the signed choices name another source snapshot".into());
    }
    check_snapshot(snapshot, Accepted::Signed(choices))
}

fn unreadable(code: u32) -> String {
    format!("offline_money_snapshot_refused={code}")
}

/// What the operator and the signers read about offline money that passed the check.
pub(crate) fn lines(money: &Money) -> Vec<String> {
    let open: Vec<_> = money.schemes.iter().filter(|row| row.open != 0).collect();
    let head = if money.schemes.is_empty() {
        "Offline money      NO OFFLINE SCHEME IS REGISTERED. Nothing was added up, so this says nothing about money on phones."
    } else if open.is_empty() {
        "Offline money      all of it is back on the ledger."
    } else {
        "Offline money      NOT ALL IS BACK. This stays in the reserve account, and nobody can withdraw it after the cut:"
    };
    let mut lines = vec![head.to_owned()];
    lines.extend(open.iter().map(|row| {
        format!(
            "  {} {:?} ({} units), loaded through {} wallets, scheme {}",
            row.amount(row.open),
            row.name,
            row.open,
            row.wallets.len(),
            hex::encode(row.scheme),
        )
    }));
    // A payout row names only its scheme, so every asset of a scheme shows the same number.
    let payouts: BTreeMap<_, _> = money
        .schemes
        .iter()
        .map(|row| (row.scheme, row.payouts))
        .collect();
    lines.push(format!(
        "  added up         schemes {}, loads {}, payouts {}",
        payouts.len(),
        money.schemes.iter().map(|row| row.loads).sum::<usize>(),
        payouts.values().sum::<usize>(),
    ));
    let source = if open.is_empty() {
        "nothing".to_owned()
    } else if money.signed {
        "signed by the four validators".to_owned()
    } else {
        format!("NOT SIGNED YET, from the file {RECORD} of this seat")
    };
    lines.push(format!("  accepted         {source}"));
    lines.push(format!(
        "  accepted rows    SHA-256 {}",
        hex::encode(money.accepted_sha256())
    ));
    lines
}

/// Print the money of every scheme in one pinned State, and fail if any is open. No amount can
/// be accepted here. This writes, signs and authorizes nothing.
pub(crate) fn run(args: &[String]) -> Result<()> {
    let [snapshot, pin] = args else {
        return Err(USAGE.into());
    };
    let bytes = read(Path::new(snapshot), OLD_SNAPSHOT_LIMIT)?;
    if hash(&bytes) != digest(pin)? {
        return Err("the State snapshot differs from its independent pin".into());
    }
    let state = parts(std::str::from_utf8(&bytes)?).map_err(unreadable)?;
    let tip = state
        .get("native_execution_tip")
        .ok_or("the State names no last block")?;
    let tip = parts(tip).map_err(unreadable)?;
    let tip =
        parts(tip.get("blocks").ok_or("the State names no last block")?).map_err(unreadable)?;
    let height = tip.get("height").ok_or("the last block has no height")?;
    let world = parts(state.get("world").ok_or(NO_WORLD)?).map_err(unreadable)?;
    let schemes = survey(Tables::of(&world)?)?;
    for row in &schemes {
        println!("{row}");
    }
    println!(
        "height={height} schemes={} open_schemes={} signed=false",
        schemes.len(),
        schemes.iter().filter(|row| row.open != 0).count()
    );
    for line in lines(&judge(schemes, Accepted::Nothing)?) {
        println!("{line}");
    }
    Ok(())
}

#[cfg(test)]
#[path = "offline_money/fixture.rs"]
pub(crate) mod fixture;
#[cfg(test)]
#[path = "offline_money/tests.rs"]
mod tests;
