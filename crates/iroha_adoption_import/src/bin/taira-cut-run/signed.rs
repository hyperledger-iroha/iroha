//! The signed choices, and every file that they name.
//!
//! No step continues without [`Signed`]. Opening it verifies the four signatures, this
//! program's own digest, the chain of replaced choices, both transactions and the source
//! snapshot, and checks the open offline money with the list from the signed choices.
//!
//! Only `authorization.norito` in LOCAL itself is an order for this program. The files in
//! `LOCAL/replaced` prove what the choices replace, and choices that lie there are refused.

use super::{Path, Result, proof, raw, same_value, sha256, source::HISTORY};
use crate::migration::{directory, offline_money};
use iroha_adoption_import::OLD_SNAPSHOT_LIMIT;
use iroha_adoption_import::taira_cut::{
    AllowedTransactions, CHOICES_FILE, Choices, SignedChoices, SourceCut, TRANSACTION_FILES,
    release::Release,
    replaced::{Difference, EVIDENCE_FILE, EVIDENCE_LIMIT, Earlier, Programs},
    transactions::{self, Checked, Position},
};
pub(super) use iroha_adoption_import::taira_cut::{
    release::own_program, transactions::LIFETIME_LEFT_MS,
};
use iroha_data_model::{
    sumeragi_finality::taira_history::{TairaOriginV1, TairaSourceAnchorV1},
    transaction::SignedTransaction,
};
use iroha_fs::PrivateDirectory;

const RELEASE_FILE: &str = "release.norito";
const SOURCE_FILE: &str = "source.snapshot";
const OBJECT_LIMIT: usize = 16 << 20;
const TRANSACTION_LIMIT: usize = 64 << 10;

/// The signed choices after every check that needs no block store.
pub(super) struct Signed {
    choices: SignedChoices,
    /// SHA-256 of every earlier link of the chain, from the first to the last.
    replaced: Vec<[u8; 32]>,
    /// The transactions of the present choices and of every earlier link.
    allowed: AllowedTransactions,
    /// What these choices change against the last earlier link.
    changes: Vec<Difference>,
    wires: [Vec<u8>; 2],
    checked: [Checked; 2],
    source: SourceSnapshot,
    _archive: SameSource,
}

/// The choices name the last old block of this seat's own archive, and its four validators.
///
/// [`SignedChoices::open`] takes the four keys from the file itself, so four invented keys pass
/// there. Only [`same_source`] makes this value, and [`Signed`] cannot exist without it. So no
/// step can follow choices that the real validators did not sign.
#[derive(Debug)]
pub(super) struct SameSource(());

/// The old State at A that the choices name, without open offline money that nobody accepted.
///
/// Only [`source_snapshot`] makes this value, and [`Signed`] cannot exist without it. So no
/// path to a vote can leave the check out.
#[derive(Debug)]
pub(super) struct SourceSnapshot {
    bytes: Vec<u8>,
    money: Vec<String>,
}

impl SourceSnapshot {
    pub(super) fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl Signed {
    /// Open the files of LOCAL. `program` is the SHA-256 of the running program.
    ///
    /// The last old block of the choices is compared with ARCHIVE before anything else of them
    /// is used.
    pub(super) fn open(
        local: &PrivateDirectory,
        archive: &Path,
        program: [u8; 32],
    ) -> Result<Self> {
        Self::open_with(local, program, |signed| {
            archived_source(signed, &archive.join(HISTORY))
        })
    }

    /// [`Self::open`], with the walk through the archive as a function. A test has no archive
    /// that ends at its own last old block.
    pub(super) fn open_with(
        local: &PrivateDirectory,
        program: [u8; 32],
        archived: impl FnOnce(&SourceCut) -> Result<SourceCut>,
    ) -> Result<Self> {
        let read = |name: &str, limit| {
            local
                .read(name, limit)
                .map(|bytes| bytes.to_vec())
                .map_err(|error| format!("cannot read {name} in LOCAL: {error}"))
        };
        let choices = SignedChoices::open(&read(CHOICES_FILE, OBJECT_LIMIT)?)
            .map_err(|refused| refused.reason())?;
        let source = &choices.choices().source;
        let same = same_source(source, &archived(source)?)?;
        let descriptor = read(RELEASE_FILE, OBJECT_LIMIT)?;
        let commit = own_release(choices.choices(), &descriptor, program)?;
        let earlier = Earlier::read(local)?;
        let programs = Programs {
            descriptor: &descriptor,
            evidence: &read(EVIDENCE_FILE, EVIDENCE_LIMIT)?,
        };
        let changes = earlier
            .admit(choices.choices(), programs)
            .map_err(|refused| refused.reason())?;
        let allowed = AllowedTransactions::of(choices.choices(), programs, &earlier)
            .map_err(|refused| refused.reason())?;
        let wires = [
            read(TRANSACTION_FILES[0], TRANSACTION_LIMIT)?,
            read(TRANSACTION_FILES[1], TRANSACTION_LIMIT)?,
        ];
        let checked = both_transactions(choices.choices(), &earlier, &wires, &commit)?;
        let source = source_snapshot(read(SOURCE_FILE, OLD_SNAPSHOT_LIMIT)?, &choices)?;
        local.revalidate()?;
        Ok(Self {
            choices,
            replaced: earlier
                .links()
                .iter()
                .map(|link| link.signed().sha256())
                .collect(),
            allowed,
            changes,
            wires,
            checked,
            source,
            _archive: same,
        })
    }

    pub(super) fn choices(&self) -> &Choices {
        self.choices.choices()
    }

    pub(super) const fn signed_choices(&self) -> &SignedChoices {
        &self.choices
    }

    /// SHA-256 of the complete file. The operator types it before the first transaction.
    pub(super) fn sha256(&self) -> [u8; 32] {
        self.choices.sha256()
    }

    /// SHA-256 of every earlier link of the chain, from the first to the last.
    pub(super) fn replaced(&self) -> &[[u8; 32]] {
        &self.replaced
    }

    /// Which transactions may stand in A+1 and in A+2. A block with a transaction of an earlier
    /// link is right only if it has a certificate.
    pub(super) const fn allowed(&self) -> &AllowedTransactions {
        &self.allowed
    }

    pub(super) const fn checked(&self) -> &[Checked; 2] {
        &self.checked
    }

    /// The two transactions, in the order of their blocks.
    pub(super) fn transactions(&self) -> Result<[SignedTransaction; 2]> {
        Ok([decode(&self.wires[0])?, decode(&self.wires[1])?])
    }

    pub(super) const fn source(&self) -> &SourceSnapshot {
        &self.source
    }

    /// Everything that the operator reads before the program goes on.
    pub(super) fn lines(&self) -> Vec<String> {
        let mut lines = self.choices().lines();
        if !self.changes.is_empty() {
            let changes: Vec<String> = self.changes.iter().map(ToString::to_string).collect();
            lines.push(format!("{:<20}{}", "Changed by these", changes.join(", ")));
        }
        for (transaction, position) in self.checked.iter().zip([Position::First, Position::Second])
        {
            lines.extend(transaction.lines(position));
        }
        for old in self.allowed.replaced() {
            lines.push(format!(
                "{:<20}{} {}. Only a block that three seats certified already carries it",
                "Replaced",
                old.block,
                hex::encode(old.sha256)
            ));
        }
        lines.extend(self.source.money.iter().cloned());
        lines.push(format!(
            "{:<20}{}",
            "Signed choices",
            hex::encode(self.sha256())
        ));
        lines
    }
}

/// Walk ARCHIVE from the signed genesis to the height of the choices, and return the A there.
///
/// Every step does this, `finish` too. The values that no proof of A holds are copied from
/// `signed`: [`source_snapshot`] compares the old snapshot, and `check` compares the consensus
/// records and the history.
pub(super) fn archived_source(signed: &SourceCut, history: &Path) -> Result<SourceCut> {
    let last = walk(history, signed.height, |height, block| {
        if height == signed.foundation_height && block != signed.foundation_block {
            return Err("ARCHIVE has another foundation block than the signed choices".into());
        }
        Ok(())
    })?;
    let mut found = SourceCut::from_anchor(
        &last,
        signed.history,
        signed.snapshot_sha256,
        b"compared by check",
    )
    .map_err(|refused| refused.reason())?;
    found.npos_sha256 = signed.npos_sha256;
    Ok(found)
}

/// Verify every original proof from the signed genesis to `end` and return the last decision.
///
/// `seen` gets the hash of every block between the first and the last one.
pub(super) fn walk(
    history: &Path,
    end: u64,
    mut seen: impl FnMut(u64, [u8; 32]) -> Result<()>,
) -> Result<TairaSourceAnchorV1> {
    diagnostic!("Reading ARCHIVE from block 1 to block {end}.");
    directory(history).map_err(|error| format!("ARCHIVE is not complete: {error}"))?;
    let unusable = |height: u64, error: &dyn std::fmt::Display| {
        format!("ARCHIVE is not usable at block {height}: {error}")
    };
    let read = |height| proof(history, height).map_err(|error| unusable(height, &error));
    let mut walk = TairaOriginV1::authenticate(&read(1)?)
        .map_err(|error| unusable(1, &error))?
        .into_history();
    for height in 2..end {
        let proof = read(height)?;
        walk.advance(&proof)
            .map_err(|error| unusable(height, &error))?;
        seen(height, raw(proof.block_header.hash()))?;
    }
    walk.advance_with_source_anchor(&read(end)?)
        .map_err(|error| unusable(end, &error).into())
}

/// Compare the signed A with the one of this seat's archive.
pub(super) fn same_source(signed: &SourceCut, found: &SourceCut) -> Result<SameSource> {
    for (name, signed, found) in [
        ("the last old block", &signed.block, &found.block),
        ("its result", &signed.result, &found.result),
        ("its consensus hash", &signed.consensus, &found.consensus),
        (
            "its World root",
            &signed.execution_world,
            &found.execution_world,
        ),
        ("its State root", &signed.post_state, &found.post_state),
    ] {
        same_value(
            name,
            signed,
            found,
            "ARCHIVE of this seat and the choices do not belong together. Do not go on",
        )?;
    }
    if signed.committee != found.committee {
        return Err(
            "the four keys of the signed choices are not the four validators of the last old \
             block in ARCHIVE. These choices were not signed by the network. Do not go on"
                .into(),
        );
    }
    if signed != found {
        return Err(
            "the signed choices name another network, foundation or height than ARCHIVE of this \
             seat"
                .into(),
        );
    }
    Ok(SameSource(()))
}

/// The release that the choices name must name this program. Returns its source commit.
fn own_release(choices: &Choices, release: &[u8], program: [u8; 32]) -> Result<String> {
    same_value(
        RELEASE_FILE,
        &choices.release_sha256,
        &sha256(release),
        "Copy the release descriptor of the signed choices into LOCAL",
    )?;
    let release = Release::open(release).map_err(|refused| refused.reason())?;
    same_value(
        "this program",
        &release.source.cut_run_sha256,
        &program,
        "Use taira-cut-run of the signed release",
    )?;
    Ok(release.source.commit)
}

/// A transaction that stays from an earlier link names the commit of that link.
fn both_transactions(
    choices: &Choices,
    earlier: &Earlier,
    wires: &[Vec<u8>; 2],
    commit: &str,
) -> Result<[Checked; 2]> {
    let checked = earlier
        .check_transactions([&wires[0], &wires[1]], commit)
        .map_err(|refused| refused.reason())?;
    for ((name, signed), found) in TRANSACTION_FILES
        .iter()
        .zip(&choices.transactions)
        .zip(&checked)
    {
        same_value(
            name,
            signed,
            &found.sha256,
            "Copy the transaction of the signed choices into LOCAL",
        )?;
    }
    Ok(checked)
}

/// Bind the old snapshot to the choices, and refuse open offline money.
///
/// The accepted amounts come from the signed choices only. The file
/// `accepted-offline-money.txt` is never read here, because one operator controls it alone.
/// Working choice, owner decision 21.
pub(super) fn source_snapshot(bytes: Vec<u8>, signed: &SignedChoices) -> Result<SourceSnapshot> {
    same_value(
        SOURCE_FILE,
        &signed.choices().carried.source_snapshot,
        &sha256(&bytes),
        "Copy the snapshot at A of the signed choices into LOCAL",
    )?;
    let money = offline_money::check_signed(&bytes, signed)?;
    Ok(SourceSnapshot {
        money: offline_money::lines(&money),
        bytes,
    })
}

/// Before the order both transactions need [`LIFETIME_LEFT_MS`]. The rule stands in the library.
///
/// The first `done` transactions are not asked, because their blocks are final here. The clock can
/// only refuse. No output of the program depends on it.
pub(super) fn require_lifetime(checked: &[Checked; 2], done: usize, now_ms: u64) -> Result<()> {
    let last_final = match done {
        0 => None,
        1 => Some(Position::First),
        _ => Some(Position::Second),
    };
    transactions::require_lifetime(checked, last_final, now_ms).map_err(|refused| {
        format!(
            "{refused}. New choices name these ones in `replaces`. They need a living transaction \
             for every new block that is not final on all four seats, also if only a program was \
             corrected. Never set the clock of this host back"
        )
        .into()
    })
}

/// Unix time of this host in milliseconds.
pub(super) fn now_ms() -> Result<u64> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "the clock of this host is not usable")?;
    Ok(u64::try_from(now.as_millis())?)
}

fn decode(wire: &[u8]) -> Result<SignedTransaction> {
    iroha_core::tx::DecodedVersionedSignedTransaction::decode_versioned(wire)
        .map(|decoded| decoded.signed().clone())
        .map_err(|_| "a transaction of the cut is not one canonical wire".into())
}
