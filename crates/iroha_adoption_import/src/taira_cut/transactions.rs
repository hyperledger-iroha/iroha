//! The two ordinary transactions that the first two new blocks carry.
//!
//! The chain refuses a block without work, so A+1 and A+2 hold one transaction each, with one
//! log entry and nothing else. Working choice, owner decision 16: the owner signs both, after
//! the State is converted and before the choices are written. The choices bind their exact
//! bytes, so nobody can exchange, repeat or reorder them afterwards. [`draft`] makes the pair
//! that the owner signs. Choices can replace earlier choices. Their transactions are usually new
//! ones, and one that they name again keeps the commit of the choices that brought it: see
//! [`super::replaced`]. A certified old block is still finished with its old transaction: see
//! [`super::AllowedTransactions`].
//!
//! The text of the log entry cannot name the signed choices, because the choices contain the
//! digest of these transactions. It does not name A. It names the release commit and the block
//! for which the transaction is meant.
//!
//! The digest in the choices says nothing to a reader. So [`Checked::lines`] names who signs,
//! who pays, the fee limits and the lifetime, for the page that the validators read.
//!
//! [`draft`]: crate::taira_cut::transactions::draft
//! [`super::replaced`]: crate::taira_cut::replaced
//! [`super::AllowedTransactions`]: crate::taira_cut::AllowedTransactions
//! [`Checked::lines`]: crate::taira_cut::transactions::Checked::lines

use iroha_core::tx::DecodedVersionedSignedTransaction;
use iroha_data_model::{
    Level,
    account::AccountId,
    isi::Log,
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
    transaction::{Executable, FeePaymentIntent, TransactionDomain, TransactionPayload},
};
use sha2::{Digest, Sha256};

use super::{ADDRESS_PREFIX, CutError, readable_name, refuse, text::field};

/// The same pair before it is signed.
pub mod draft;

/// Longest accepted wire. One log entry of one account needs far less.
const WIRE_LIMIT: usize = 64 << 10;

/// The block for which a transaction is meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    /// A+1.
    First,
    /// A+2.
    Second,
}

/// One accepted transaction. Its lifetime against the clock is a check of the run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    /// SHA-256 of the exact wire bytes, as the choices name it.
    pub sha256: [u8; 32],
    /// Account that signed.
    pub authority: AccountId,
    /// Who pays the fees, and at most how much.
    pub fees: FeePaymentIntent,
    /// The number that tells equal transactions apart, if the account set one.
    pub nonce: Option<u32>,
    /// Creation time in Unix milliseconds.
    pub created_ms: u64,
    /// The first moment after the signed lifetime, in Unix milliseconds.
    pub expires_ms: u64,
}

impl Checked {
    /// The account that pays the fees.
    #[must_use]
    pub fn payer(&self) -> &AccountId {
        self.fees
            .sponsor_program()
            .map_or(&self.authority, |(program, _)| &program.sponsor)
    }

    /// Everything in this transaction that the signed digest alone does not tell a reader.
    #[must_use]
    pub fn lines(&self, position: Position) -> Vec<String> {
        let Self {
            sha256,
            authority,
            fees,
            nonce,
            created_ms,
            expires_ms,
        } = self;
        let block = position.block();
        let mut lines = vec![
            format!("Transaction in {block}"),
            field("  SHA-256", hex::encode(sha256)),
            field("  signed by", address(authority)),
        ];
        lines.extend(terms(fees, *nonce, *created_ms, *expires_ms));
        lines
    }
}

/// Who pays, how much at most, and how long. The owner and the validators read the same lines.
fn terms(
    fees: &FeePaymentIntent,
    nonce: Option<u32>,
    created_ms: u64,
    expires_ms: u64,
) -> Vec<String> {
    let mut lines = vec![match fees.sponsor_program() {
        None => field("  fees paid by", "the same account"),
        Some((program, revision)) => field(
            "  fees paid by",
            format!(
                "sponsor {} program {} revision {revision}",
                address(&program.sponsor),
                readable_name(program.name.as_ref())
            ),
        ),
    }];
    if fees.charge_limits().is_empty() {
        lines.push(field("  fee limit", "none named"));
    }
    for limit in fees.charge_limits() {
        let (kind, asset, most) = (
            limit.kind(),
            limit.asset_definition_id(),
            limit.max_amount(),
        );
        lines.push(field(
            "  fee limit",
            format!("{kind:?} at most {most} of {asset}"),
        ));
    }
    let or_none = |value: Option<u64>| value.map_or_else(|| "none".to_owned(), |n| n.to_string());
    lines.extend([
        field("  gas limit", or_none(fees.gas_limit().map(Into::into))),
        field("  nonce", or_none(nonce.map(Into::into))),
        field("  created", time(created_ms)),
        field("  valid until", time(expires_ms)),
    ]);
    lines
}

/// The address of an account on the original network.
fn address(account: &AccountId) -> String {
    account
        .to_i105_for_discriminant(ADDRESS_PREFIX)
        .unwrap_or_else(|_| "an account without an address".to_owned())
}

/// A time in UTC and in Unix milliseconds.
fn time(ms: u64) -> String {
    let seconds = ms / 1000;
    let rest = seconds % 86_400;
    // Days since 1 March of the year 0. A year that begins in March has its leap day last.
    let days = seconds / 86_400 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    format!(
        "{}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC ({ms} ms)",
        year + era * 400 + next,
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

impl Position {
    const fn block(self) -> &'static str {
        match self {
            Self::First => "A+1",
            Self::Second => "A+2",
        }
    }
}

/// The exact text of the log entry at one position for a release commit.
#[must_use]
pub fn text(position: Position, commit: &str) -> String {
    format!("taira-cut:v1 {} {commit}", position.block())
}

/// Check both files in their order. `commit` is the release commit of the approved descriptor.
///
/// # Errors
/// Refuses any other bytes than one canonical signed transaction of the original network with
/// exactly one log entry, a wrong text or position, metadata, an attachment, a missing
/// lifetime, an invalid signature, and one transaction in both places.
pub fn check(files: [&[u8]; 2], commit: &str) -> Result<[Checked; 2], CutError> {
    check_each(files, [commit; 2])
}

/// [`check`], with a commit for each position. Only [`super::replaced`] knows two of them.
pub(super) fn check_each(files: [&[u8]; 2], commits: [&str; 2]) -> Result<[Checked; 2], CutError> {
    let first = one(files[0], &text(Position::First, commits[0]))?;
    let second = one(files[1], &text(Position::Second, commits[1]))?;
    if first.sha256 == second.sha256 {
        return refuse("both blocks would carry the same transaction");
    }
    Ok([first, second])
}

/// Life that a transaction must still have before the order: 6 hours. That leaves room for one
/// restart of the host and one repair of a program.
pub const LIFETIME_LEFT_MS: u64 = 6 * 60 * 60 * 1000;

/// Life that both transactions must still have when the request for the choices is written: 8
/// hours. After the request the four validators sign, and the order needs [`LIFETIME_LEFT_MS`].
const LIFETIME_TO_REQUEST_MS: u64 = 8 * 60 * 60 * 1000;

/// Below this the request is written, but the operator gets a warning.
const LIFETIME_ADVISED_MS: u64 = 18 * 60 * 60 * 1000;

/// The transaction that ends first, and when it ends.
fn first_end(checked: &[Checked; 2]) -> (Position, u64) {
    let [first, second] = checked;
    if second.expires_ms < first.expires_ms {
        (Position::Second, second.expires_ms)
    } else {
        (Position::First, first.expires_ms)
    }
}

/// The line for the page of operation 2 that says how long the run accepts this pair.
///
/// It does not depend on a clock, because the page must be equal on all four seats.
#[must_use]
pub fn deadline(checked: &[Checked; 2]) -> String {
    let (_, end) = first_end(checked);
    format!(
        "The run refuses both transactions from {} on, six hours before one of them ends.",
        time(end.saturating_sub(LIFETIME_LEFT_MS))
    )
}

/// Refuse to prepare choices with a pair that has little life left. Return a warning if it is
/// short but still enough.
///
/// Four signatures for a pair that the run then refuses would cost a second round of signatures.
/// The clock can only refuse or warn. No output of a program depends on it.
///
/// # Errors
/// Names the block of the transaction and what to do.
pub fn require_time_to_sign(checked: &[Checked; 2], now_ms: u64) -> Result<Option<String>, String> {
    let positions = [Position::First, Position::Second];
    for (transaction, position) in checked.iter().zip(positions) {
        if transaction.created_ms > now_ms {
            return Err(dated_after(position.block()));
        }
    }
    let (position, end) = first_end(checked);
    let left = end.saturating_sub(now_ms);
    let start = time(end.saturating_sub(LIFETIME_LEFT_MS));
    if left < LIFETIME_TO_REQUEST_MS {
        return Err(format!(
            "less than eight hours are left for the transaction for {}, and the run refuses it \
             from {start} on. No request is written: the owner signs a new pair first",
            position.block()
        ));
    }
    Ok((left < LIFETIME_ADVISED_MS).then(|| {
        format!(
            "WARNING: less than 18 hours are left for both transactions: the run refuses them \
             from {start} on. If the four signatures and the run do not fit before that, the \
             owner signs a new pair first."
        )
    }))
}

fn dated_after(block: &str) -> String {
    format!(
        "the transaction for {block} is dated after the clock of this host. Compare the clock with \
         a second source"
    )
}

/// Refuse a transaction that the run could outlive, or that is dated after now.
///
/// `last_final` is the last new block that is final already, and `None` before the order. No
/// lifetime is asked of a transaction whose block is final: its lifetime was judged by the time
/// of that block. The clock can only refuse. No output of a program depends on it.
///
/// # Errors
/// Names the block of the transaction and what to do.
pub fn require_lifetime(
    checked: &[Checked; 2],
    last_final: Option<Position>,
    now_ms: u64,
) -> Result<(), String> {
    let end = now_ms
        .checked_add(LIFETIME_LEFT_MS)
        .ok_or("the clock of this host is not usable")?;
    let done = match last_final {
        None => 0,
        Some(Position::First) => 1,
        Some(Position::Second) => 2,
    };
    let positions = [Position::First, Position::Second];
    for (transaction, position) in checked.iter().zip(positions).skip(done) {
        let block = position.block();
        if transaction.created_ms > now_ms {
            return Err(dated_after(block));
        }
        if transaction.expires_ms < end {
            return Err(format!(
                "the transaction for {block} is valid for less than six hours. The owner signs a \
                 new one, and the four validators sign new choices"
            ));
        }
    }
    Ok(())
}

fn one(wire: &[u8], wanted: &str) -> Result<Checked, CutError> {
    if wire.is_empty() || wire.len() > WIRE_LIMIT {
        return refuse("a transaction of the cut is missing or too long");
    }
    let decoded = DecodedVersionedSignedTransaction::decode_versioned(wire)
        .map_err(|_| CutError::Refused("a transaction of the cut is not one canonical wire"))?;
    let signed = decoded.signed();
    let payload = signed.payload();
    let expires_ms = content(payload, wanted)?;
    signed
        .verify_signature()
        .map_err(|_| CutError::Refused("a transaction of the cut has no valid signature"))?;
    Ok(Checked {
        sha256: Sha256::digest(wire).into(),
        authority: payload.authority.clone(),
        fees: payload.fee_payment.clone(),
        nonce: payload.nonce.map(Into::into),
        created_ms: payload.creation_time_ms,
        expires_ms,
    })
}

/// The log entry, if the transaction holds nothing else.
fn entry(instructions: &Executable) -> Result<&Log, CutError> {
    let only = match instructions {
        Executable::Instructions(all) => match &all[..] {
            [only] => only.as_any().downcast_ref::<Log>(),
            _ => None,
        },
        _ => None,
    };
    only.ok_or(CutError::Refused(
        "a transaction of the cut may hold one log entry only",
    ))
}

/// Require one log entry and nothing else. Return the end of the lifetime.
fn content(payload: &TransactionPayload, wanted: &str) -> Result<u64, CutError> {
    let TransactionDomain::Network(network) = &payload.domain else {
        return refuse("a transaction of the cut names no network");
    };
    if network.as_bytes() != &TAIRA_NETWORK_ID_V1 {
        return refuse("a transaction of the cut belongs to another network");
    }
    let log = entry(&payload.instructions)?;
    if log.level != Level::INFO || log.msg != wanted {
        return refuse("a transaction of the cut names another release or another block");
    }
    // Metadata can change the admission. A height limit in it would stop the run after A+1.
    if !payload.metadata.is_empty() {
        return refuse("a transaction of the cut may carry no metadata");
    }
    if payload.attachments.is_some() {
        return refuse("a transaction of the cut may carry no attachment");
    }
    payload
        .time_to_live_ms
        .and_then(|life| payload.creation_time_ms.checked_add(life.get()))
        .ok_or(CutError::Refused(
            "a transaction of the cut has no lifetime",
        ))
}

#[cfg(test)]
mod tests;
