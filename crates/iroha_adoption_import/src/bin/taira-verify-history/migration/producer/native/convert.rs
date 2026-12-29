//! `convert-state`: write the complete State at A of one seat in the current encoding.
//!
//! Every input is the seat's own: its blocks 1 to A, the snapshot that the old release wrote at
//! A, and the signed objects of operations 1 and 3. No file is prepared by hand. The command
//! reads no clock, no random source and no key, so the same cut gives the same bytes on every
//! machine.

use super::{
    AllocationBudget, ChainDiscriminantGuard, Files, NativeNposRowsV1, NposRows, Path,
    PrivateDirectory, Result, StakeStoreV1, TAIRA_DISCRIMINANT, TransitionRecordsV1, archive,
    contracts::carry::Outcomes,
    hash, inventory, json, ledger, native_membership,
    offline_money::{self, Accepted, UnsignedList, accepted_digest},
    open_rows, reconstruct, refuse_cut, source_services, stage_world, stakes, triggers,
};
use crate::migration::{
    commission::{self, Approved},
    destination, digest, read,
};
use iroha_adoption_import::{
    OLD_SNAPSHOT_LIMIT,
    retained_history::RetainedHistory,
    taira_cut::{Choices, OfflineRemainder, SignedChoices, SourceCut},
};
use iroha_core::smartcontracts::isi::multisig::TairaReservationCommitment;
use iroha_crypto::PublicKey;
use iroha_data_model::sumeragi_finality::{ConsensusSchedule, taira_history::TairaSourceAnchorV1};
use std::{
    collections::{BTreeMap, BTreeSet},
    str,
};

const USAGE: &str = "convert-state [--node-directory FOLDER] ARCHIVE A A_BLOCK A_RESULT \
    SNAPSHOT_DIR LOCAL RELEASE NODE_CONFIG NEW_DIR [SIGNED_CHOICES]";
/// The folder in which the seat's node is started. The command `policy-sections` of the PQ
/// launcher has the same option, and `taira-cut-run` takes the folder as an argument.
const NODE_DIRECTORY: &str = "--node-directory";
/// The old release wrote its snapshot under this name.
const SNAPSHOT: &str = "snapshot.data";
/// The complete State at A in the current encoding. Its SHA-256 is value 2.
const CONVERTED: &str = "converted.snapshot";
/// The 32 raw bytes of value 3.
const WORLD: &str = "source.world";
/// The same values as text, for the comparison between the four seats.
const VALUES: &str = "values.json";
/// The list of accepted offline money and the replay records grow with the network, and anybody
/// can add to both for the fee alone.
const RELEASE_LIMIT: usize = OLD_SNAPSHOT_LIMIT;
const STAGING_BYTES: usize = OLD_SNAPSHOT_LIMIT;

/// What one seat supplies. Every path is local to that seat.
#[derive(Clone, Copy)]
pub(crate) struct Seat<'a> {
    /// Exported proofs `{height}.norito`, or the canonical block store of the old release.
    pub(crate) archive: &'a Path,
    /// Height of A.
    pub(crate) height: u64,
    /// Block hash of A.
    pub(crate) block: [u8; 32],
    /// Certified execution result of A.
    pub(crate) result: [u8; 32],
    /// Folder that holds the seat's own `snapshot.data` at A.
    pub(crate) snapshot: &'a Path,
    /// Private folder with the signed objects of operations 1 and 3.
    pub(crate) local: &'a Path,
    /// The release descriptor, a file.
    pub(crate) release: &'a Path,
}

/// The complete converted State at A and the values that describe it.
pub(crate) struct Converted {
    text: String,
    source_snapshot: [u8; 32],
    converted_state: [u8; 32],
    cut: SourceCut,
    reservations: TairaReservationCommitment,
    registry: reconstruct::Registry,
    compared: ledger::Compared,
    /// Digests of the money and of the obligations that [`inventory::compare`] compared.
    monetary_rows: [u8; 32],
    obligations: [u8; 32],
    offline: offline_money::Money,
    returned: stakes::Settlement,
    archived_proposals: Vec<String>,
    archived_rows: Vec<open_rows::Archived>,
    accepted: Vec<OfflineRemainder>,
    #[cfg(feature = "cut-run")]
    decisions: [TairaSourceAnchorV1; 2],
}

impl Converted {
    /// The exact bytes of `converted.snapshot`.
    pub(crate) fn bytes(&self) -> &[u8] {
        self.text.as_bytes()
    }

    /// Value 1: SHA-256 of the snapshot that the old release wrote.
    pub(crate) const fn source_snapshot(&self) -> [u8; 32] {
        self.source_snapshot
    }

    /// Value 2: SHA-256 of [`Self::bytes`].
    pub(crate) const fn converted_state(&self) -> [u8; 32] {
        self.converted_state
    }

    /// A as the signed choices name it.
    pub(crate) const fn cut(&self) -> &SourceCut {
        &self.cut
    }

    /// The reserved multisig proposals in the converted State.
    pub(crate) const fn reservations(&self) -> TairaReservationCommitment {
        self.reservations
    }

    /// Open and accepted offline money, for the operator and the signers.
    pub(crate) fn offline_money(&self) -> Vec<String> {
        offline_money::lines(&self.offline)
    }

    /// The stakes that the cut pays back and the validators that it removes, for the operator
    /// and the signers. The last line has the numbers, the sum and the digest of the others.
    pub(crate) fn returned_stakes(&self) -> Vec<String> {
        self.returned.lines()
    }

    /// The Parliament proposals that stay in the archive with the old State, for the operator
    /// and the signers. The last line has their number.
    pub(crate) fn archived_proposals(&self) -> Vec<String> {
        proposal_lines(&self.archived_proposals)
    }

    /// The rows of ordinary accounts that stay in the archive with the old State, for the
    /// operator and the signers. The last line has their number and the digest of the others.
    pub(crate) fn archived_rows(&self) -> Vec<String> {
        counted_rows(&self.archived_rows)
    }

    /// The present triggers that stay in the archive, as store, slash and ID.
    fn archived_triggers(&self) -> BTreeSet<String> {
        self.archived_rows
            .iter()
            .filter(|row| row.table == "triggers" && !row.undo)
            .map(|row| row.key.clone())
            .collect()
    }

    /// Value 3: the root that A+1 names as its parent World root.
    ///
    /// The converted State supplies its committed crypto and staking policies.
    ///
    /// # Errors
    ///
    /// Refuses a converted State that the node code cannot open at A.
    #[cfg(feature = "cut-run")]
    pub(crate) fn published_source(
        &self,
        config: &iroha_config::parameters::actual::Root,
    ) -> Result<[u8; 32]> {
        use iroha_core::{
            runtime::lifecycle_activation::taira_migration,
            state::taira_successor::source::{SourceConfig, SourcePins, published_source_of},
        };
        let pins = SourcePins {
            cut: taira_migration::SourceCut {
                height: self.cut.height,
                block: self.cut.block,
                snapshot_sha256: self.source_snapshot,
            },
            converted_sha256: self.converted_state,
            reservations: self.reservations,
            published_source: None,
        };
        let [previous, anchor] = &self.decisions;
        let root = published_source_of(
            self.bytes(),
            &pins,
            [previous, anchor],
            &SourceConfig::from_node(config),
        )
        .map_err(|error| format!("published_source_refused: {error}"))?;
        Ok(root.0)
    }
}

/// One line for each proposal, then their number.
fn proposal_lines(ids: &[String]) -> Vec<String> {
    ids.iter()
        .map(|id| format!("archived_proposal={id}"))
        .chain([format!("archived_proposals={}", ids.len())])
        .collect()
}

/// A key can be the free text of anybody. It is quoted and escaped, so it cannot look like
/// another line. Most rows end after the reason.
fn row_line(row: &open_rows::Archived) -> String {
    let mut line = format!(
        "archived_row table={} key=\"{}\" owner=\"{}\" image={} sha256={} reason=\"{}\"",
        row.table,
        row.key.escape_debug(),
        row.owner.escape_debug(),
        if row.undo { "before" } else { "present" },
        row.sha256,
        row.why
    );
    if row.kept {
        line.push_str(" also_in_the_new_state=yes");
    }
    if !row.detail.is_empty() {
        line.push_str(&format!(" detail=\"{}\"", row.detail.escape_debug()));
    }
    line
}

/// One line for each row, sorted, and the SHA-256 of these lines with a line feed after each.
fn row_lines(rows: &[open_rows::Archived]) -> (Vec<String>, String) {
    let mut lines: Vec<_> = rows.iter().map(row_line).collect();
    lines.sort_unstable();
    let text: String = lines
        .iter()
        .flat_map(|line| [line.as_str(), "\n"])
        .collect();
    (lines, hex::encode(hash(text.as_bytes())))
}

/// The lines of [`row_lines`], then their number and digest.
fn counted_rows(rows: &[open_rows::Archived]) -> Vec<String> {
    let (mut lines, sha256) = row_lines(rows);
    lines.push(format!(
        "archived_rows={} archived_rows_sha256={sha256}",
        lines.len()
    ));
    lines
}

/// A listed row as the comparison names it.
pub(super) fn place(row: &open_rows::Archived) -> inventory::ArchivedRow {
    let contract = row.detail.strip_prefix("contract=");
    inventory::ArchivedRow {
        table: row.table,
        key: row.key.clone(),
        undo: row.undo,
        sha256: row.sha256.clone(),
        kept: row.kept,
        contract: contract.unwrap_or_default().to_owned(),
    }
}

/// The rows that the conversion lists must be those that the comparison found by its own rules:
/// the rows that the new State does not have, and the few that go on and that nobody can use
/// there. Both must also agree whether the new State has a row, and to which contract it belongs.
///
/// # Errors
///
/// Names one row that only one of the two has.
fn same_rows(
    listed: &[open_rows::Archived],
    found: &BTreeSet<inventory::ArchivedRow>,
) -> Result<()> {
    let rows: BTreeSet<_> = listed.iter().map(place).collect();
    let other = rows.symmetric_difference(found).next();
    if other.is_none() && rows.len() == listed.len() {
        return Ok(());
    }
    let about = other.map_or_else(String::new, |row| {
        format!(": {} \"{}\"", row.table, row.key.escape_debug())
    });
    Err(format!(
        "open_rows_refused=the comparison finds {} rows that stay in the archive, but the list \
         has {}{about}",
        found.len(),
        listed.len()
    )
    .into())
}

/// Give `read` the parts of the old State beside its World, its World and the returned stakes.
///
/// The stakes are settled as in the conversion, which reads every other table after that step.
fn settled<T>(
    source: &str,
    height: u64,
    read: impl FnOnce(reconstruct::Parts<'_>, reconstruct::Parts<'_>, stakes::Settlement) -> Result<T>,
) -> Result<T> {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let refused = |code: u32| format!("source_state_refused={code}");
    let mut state = reconstruct::parts(source).map_err(refused)?;
    let source_world = state.remove("world").ok_or("the snapshot has no World")?;
    let mut world = reconstruct::parts(&source_world).map_err(refused)?;
    let returned = stakes::settle(&mut state, &mut world, height)
        .map_err(|refusal| format!("stakes_refused={refusal}"))?;
    read(state, world, returned)
}

/// The lines of [`Converted::returned_stakes`], from the old State alone. No table is converted.
///
/// # Errors
///
/// Refuses a text that is no State, and everything that [`stakes::settle`] refuses.
pub(crate) fn returned_stakes(source: &str, height: u64) -> Result<Vec<String>> {
    settled(source, height, |_, _, returned| Ok(returned.lines()))
}

/// The lines of [`Converted::archived_proposals`], from the old State alone.
///
/// # Errors
///
/// Refuses as [`returned_stakes`] does, and refuses Parliament stores that cannot be closed.
pub(crate) fn archived_proposals(source: &str, height: u64) -> Result<Vec<String>> {
    settled(source, height, |state, world, _| {
        let sccp = state.get("sccp").ok_or("the snapshot has no bridge")?;
        let closed = reconstruct::historical_ballots(&world, sccp, height)
            .map_err(|refusal| format!("parliament_refused={refusal}"))?;
        Ok(proposal_lines(&closed.archived))
    })
}

/// One row of [`Converted::archived_rows`], for the page of operation 2.
pub(crate) struct ArchivedRow {
    pub(crate) line: String,
    pub(crate) table: &'static str,
    /// The accounts of the row in their old form, with a comma and a space between two.
    pub(crate) owner: String,
    /// One of the fixed reasons of its module. It holds nothing from the row.
    pub(crate) reason: &'static str,
    /// Whether the old network checked the signature of the owner for this row.
    pub(crate) signed: bool,
    /// The new State has this row too, and nobody can use it there.
    pub(crate) kept: bool,
    /// `name=value` for a person, or nothing. A row of a contract has `contract=ADDRESS`.
    pub(crate) detail: String,
    /// The same row as [`inventory::Rows::archived`] names it.
    pub(in crate::migration) place: inventory::ArchivedRow,
}

/// The rows of [`Converted::archived_rows`] and its last line, from the old State alone.
///
/// The conversion of this State takes its list from the same function with the same addresses.
///
/// # Errors
///
/// Refuses as [`returned_stakes`] does, and refuses a State with a row that stops the
/// conversion.
pub(crate) fn archived_rows(source: &str, height: u64) -> Result<(Vec<ArchivedRow>, String)> {
    settled(source, height, |_, world, returned| {
        let addresses = reconstruct::source_accounts(&world)
            .map_err(|code| format!("open_rows_refused={code}"))?
            .addresses;
        let rows = reconstruct::archived::collect(&reconstruct::archived::Old {
            world: &world,
            addresses: &addresses,
            settled: &returned,
        })
        .map_err(|causes| {
            let causes: Vec<_> = causes
                .iter()
                .map(|cause| cause.escape_debug().to_string())
                .collect();
            format!("open_rows_refused={}", causes.join("; "))
        })?;
        let numbers = counted_rows(&rows).pop().unwrap_or_default();
        let rows = rows.into_iter().map(|row| ArchivedRow {
            line: row_line(&row),
            table: row.table,
            reason: row.why,
            signed: row.signed,
            kept: row.kept,
            place: place(&row),
            owner: row.owner,
            detail: row.detail,
        });
        Ok((rows.collect(), numbers))
    })
}

/// Convert the State at A from the seat's own files. Nothing is written.
///
/// `accepted` lists the offline remainders that may stay open. Before the four signatures it
/// can only come from [`accepted_on_file`]. It changes no byte of the result, only whether
/// there is one. [`reproduce`] takes the list from the signed choices.
///
/// # Errors
///
/// Returns the first refusal. The checks on open offline money and on deferred consents come
/// before any table is converted and before the archive is read.
pub(crate) fn convert(seat: &Seat<'_>, accepted: Accepted<'_>) -> Result<Converted> {
    verified(seat, accepted).map(|(made, _)| made)
}

/// [`convert`], with what it read.
fn verified(seat: &Seat<'_>, accepted: Accepted<'_>) -> Result<(Converted, Source)> {
    // The text of an account ID depends on the network that this thread has entered. Nothing
    // below may print or read one outside of it.
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let (made, source) = assemble(seat, accepted, |cut, input, committee| {
        let release = read(seat.release, RELEASE_LIMIT)?;
        commission::approved(seat.local, cut, input, &release, committee)
    })?;
    source.verify(&made)?;
    Ok((made, source))
}

/// What the second derivation of the target compares the converted State with.
struct Source {
    // Retain the seat's private directory for the independent second derivation.
    inputs: PrivateDirectory,
    snapshot: Vec<u8>,
    committee: Vec<PublicKey>,
    approved: Approved,
}

impl Source {
    /// Convert the lanes, the contract tables and the storage again from the source, check the
    /// runtime and the signed receipt, and compare all of them with the finished target.
    ///
    /// This finds a row that was changed or lost between a converter and the finished text. It
    /// runs the same converters, so it does not find a fault in one of them. The comparisons in
    /// [`assemble`] use other code.
    fn verify(&self, made: &Converted) -> Result<()> {
        let refused = |code: u32| format!("converted_state_refused={code}");
        let target = reconstruct::parts(&made.text).map_err(refused)?;
        let world = reconstruct::parts(
            target
                .get("world")
                .ok_or("the converted State has no World")?,
        )
        .map_err(refused)?;
        reconstruct::verify_carried(
            str::from_utf8(&self.snapshot)?,
            target
                .get("sccp")
                .ok_or("the converted State has no bridge records")?,
            &world,
            made.cut.height,
            &self.approved.request,
            &self.approved.outcomes,
            &self.committee,
            &self.inputs,
        )
        .map_err(|refusal| format!("carried_state_refused={refusal}").into())
    }
}

/// Convert with the objects that `approve` returns for the authenticated cut.
///
/// [`inventory::compare`] compares the accounts, balances, permissions, stakes, sums of offline
/// money and all rows of ordinary accounts of the finished State with the source. No converter
/// takes part. [`Source::verify`] compares the lanes, the contracts, the triggers, the storage,
/// the runtime, the receipt and once more the balances. It does not make the other tables again.
fn assemble(
    seat: &Seat<'_>,
    accepted: Accepted<'_>,
    approve: impl FnOnce(&SourceCut, &str, &[PublicKey]) -> Result<Approved>,
) -> Result<(Converted, Source)> {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let local = PrivateDirectory::open(seat.local)?;
    let snapshot = read(&seat.snapshot.join(SNAPSHOT), OLD_SNAPSHOT_LIMIT)?;
    let source_snapshot = hash(&snapshot);
    let input = str::from_utf8(&snapshot)?;
    let refused = |code: u32| format!("source_state_refused={code}");
    let mut state = reconstruct::parts(input).map_err(refused)?;
    let source_world = state.remove("world").ok_or("the snapshot has no World")?;
    let mut world = reconstruct::parts(&source_world).map_err(refused)?;
    // Check the cut first. Still report any triggers to the operator on a refused cut,
    // but do not let a malformed account or trigger table mask the original refusal.
    let offline = refuse_cut(&world, accepted);
    let report = reconstruct::source_accounts(&world)
        .map_err(|code| {
            // One such account stops every conversion, and anybody can register it.
            let accounts = reconstruct::too_large(&world);
            if accounts.is_empty() {
                refused(code)
            } else {
                format!("{}: {}", refused(code), accounts.join("; "))
            }
        })
        .and_then(|watched| {
            triggers::report::lines(&state, &world, &watched.addresses)
                .map_err(|refusal| format!("source_state_refused={refusal}"))
        });
    if let Ok(lines) = &report {
        for line in lines {
            eprintln!("{line}");
        }
    }
    let offline = offline?;
    report?;
    // From here on `state` and `world` are the settled State. `input` stays the original text.
    let returned = stakes::settle(&mut state, &mut world, seat.height)
        .map_err(|refusal| format!("stakes_refused={refusal}"))?;

    let walked = archive::walk(
        &archive::Archive::open(seat.archive, seat.height)?,
        seat.height,
        seat.block,
        seat.result,
    )?;
    same_tip(
        state
            .get("native_execution_tip")
            .ok_or("the snapshot has no execution tip")?,
        &walked.previous,
        &walked.anchor,
    )?;
    same_schedule(
        world
            .get("consensus_schedule")
            .ok_or("the snapshot has no consensus schedule")?,
        walked.consensus.schedule(),
    )?;
    let committee: Vec<PublicKey> = walked
        .consensus
        .next()?
        .epoch
        .committee
        .iter()
        .map(|member| member.validator.public_key().clone())
        .collect();
    let cut = SourceCut::from_anchor(
        &walked.anchor,
        walked.inventory.commitments(),
        source_snapshot,
        &walked.consensus.projection_bytes()?,
    )?;
    let approved = approve(&cut, input, &committee)?;

    let addresses = reconstruct::source_accounts(&world)
        .map_err(refused)?
        .addresses;
    let (files, rows) = derived(&state, &world, &addresses, &walked)?;
    let mut held = rows.escrow_holdings.keys();
    let (Some(escrow), None) = (held.next(), held.next()) else {
        return Err("the stakes of the source need exactly one escrow balance".into());
    };
    let complete = reconstruct::complete(
        input,
        reconstruct::At {
            height: seat.height,
            block: seat.block,
            source_snapshot,
        },
        &files,
        escrow,
        &committee,
        reconstruct::Installed {
            receipt: &approved.receipt,
            outcomes: &approved.outcomes,
        },
        &local,
    )?;
    let found = inventory::compare(
        input,
        &complete.text,
        &walked.consensus.obligations()?,
        &walked.consensus.projection_bytes()?,
    )?;
    // The operators read this list before they sign. The comparison counted the old rows itself.
    let counts = returned.lines().pop().unwrap_or_default();
    if !counts.starts_with(&format!("{} ", found.returned)) {
        return Err(format!(
            "stakes_refused=the comparison finds {}, but the list says {counts}",
            found.returned
        )
        .into());
    }
    same_rows(&complete.archived_rows, &found.archived)?;
    local.revalidate()?;
    drop(world);
    drop(source_world);
    drop(state);
    Ok((
        Converted {
            source_snapshot,
            converted_state: hash(complete.text.as_bytes()),
            text: complete.text,
            cut,
            reservations: complete.reservations,
            registry: complete.registry,
            compared: found.compared,
            monetary_rows: found.money,
            obligations: found.obligations,
            offline,
            returned,
            archived_proposals: complete.archived_proposals,
            archived_rows: complete.archived_rows,
            accepted: accepted.rows().to_vec(),
            #[cfg(feature = "cut-run")]
            decisions: [walked.previous, walked.anchor],
        },
        Source {
            inputs: local,
            snapshot,
            committee,
            approved,
        },
    ))
}

/// The accepted remainders in the private folder of this seat, before anything is signed.
///
/// # Errors
///
/// Refuses unsafe file custody and a list in another form.
pub(crate) fn accepted_on_file(local: &Path) -> Result<UnsignedList> {
    offline_money::on_file(&PrivateDirectory::open(local)?)
}

/// Convert again and compare with the signed choices.
///
/// The accepted offline money comes from the signed choices. The file in the folder of the
/// seat is not read: one operator controls it alone.
///
/// # Errors
///
/// Refuses as [`convert`] does, and refuses another cut, another value 1, another value 2 or
/// another list of refused triggers or stopped sponsor rules.
pub(crate) fn reproduce(seat: &Seat<'_>, signed: &SignedChoices) -> Result<Converted> {
    let (made, source) = verified(seat, Accepted::Signed(signed))?;
    as_signed(
        &made,
        str::from_utf8(&source.snapshot)?,
        &source.approved.outcomes,
        signed.choices(),
    )?;
    Ok(made)
}

/// The comparisons of [`reproduce`]. The old State and the decisions give the two signed lists.
fn as_signed(made: &Converted, old: &str, outcomes: &Outcomes, choices: &Choices) -> Result<()> {
    if made.cut != choices.source {
        return Err("the signed choices name another cut than this seat's own files".into());
    }
    same_value(choices.carried.converted_state, made.converted_state)?;
    commission::same_lists(old, outcomes, choices, &made.archived_triggers())
}

fn same_value(expected: [u8; 32], found: [u8; 32]) -> Result<()> {
    if expected == found {
        return Ok(());
    }
    Err(format!(
        "converted_state differs: expected {}, this seat converts to {}",
        hex::encode(expected),
        hex::encode(found)
    )
    .into())
}

/// Value 3 depends on the settings of the seat's node. After the signatures they must still
/// give the signed value.
fn same_root(signed: Option<&SignedChoices>, found: [u8; 32]) -> Result<()> {
    let Some(signed) = signed else { return Ok(()) };
    let expected = signed.choices().carried.published_source;
    if expected == found {
        return Ok(());
    }
    Err(format!(
        "published_source differs: the signed choices name {}, this seat computes {}. Its State \
         is the signed one, so NODE_CONFIG or a policy file differs from what was signed for",
        hex::encode(expected),
        hex::encode(found)
    )
    .into())
}

/// Everything that the converter took from prepared files before. All of it comes from the
/// authenticated archive and from the source World.
fn derived(
    state: &reconstruct::Parts<'_>,
    world: &reconstruct::Parts<'_>,
    addresses: &BTreeMap<String, String>,
    walked: &archive::Walked,
) -> Result<(Files, NposRows)> {
    let anchor = &walked.anchor;
    let (principals, bindings) = stakes::derive(
        state,
        world,
        addresses,
        (anchor.height(), anchor.core_hash(), anchor.result()),
    )
    .map_err(|code| format!("stakes_refused={code}"))?;
    let records = TransitionRecordsV1::prepare(&walked.consensus, &principals)?;
    let escrow = StakeStoreV1::prepare(&walked.consensus, &principals, &bindings)?;
    let staged = NativeNposRowsV1::prepare(&records, &escrow, &principals, &bindings)?;
    let wire = staged.to_bytes()?;
    staged.verify_readback(&wire)?;
    let rows = decode!(NposRows, &wire);
    let services = source_services(world, &records)?;
    let budget = AllocationBudget::new(STAGING_BYTES);
    let staged_world = stage_world(&budget, None, &rows, Some(&services))?;
    let (before, last) = replay_entries(&walked.inventory);
    let mut files = Files::from([
        (
            "transactions.json".into(),
            native_membership(&budget, anchor.height(), &before, &last)?,
        ),
        ("world.json".into(), staged_world.field),
        ("target-history.norito".into(), walked.inventory.to_bytes()?),
    ]);
    for (name, bytes) in rows.stake_fields()? {
        files.insert(format!("{name}.json"), bytes);
    }
    Ok((files, rows))
}

/// The replay entries below A by height, and those of A in their order in the block.
fn replay_entries(source: &RetainedHistory) -> (BTreeMap<[u8; 32], u64>, Vec<[u8; 32]>) {
    let last = source.through();
    let before = source
        .external_index()
        .iter()
        .filter(|row| row.height < last)
        .map(|row| (row.entrypoint, row.height))
        .collect();
    let newest = (0..=u32::MAX)
        .map_while(|position| source.receipt(last, position))
        .filter(|receipt| !receipt.anonymous)
        .map(|receipt| receipt.entrypoint)
        .collect();
    (before, newest)
}

/// The snapshot must stand at the authenticated A, and its undo image at the block before.
fn same_tip(
    stored: &str,
    previous: &TairaSourceAnchorV1,
    anchor: &TairaSourceAnchorV1,
) -> Result<()> {
    let image = |decision: &TairaSourceAnchorV1| -> Result<String> {
        Ok(tip_image(
            decision.height(),
            u64::try_from(decision.header().creation_time().as_millis())?,
            &json::to_json(&decision.block_hash())?,
            &decision.core_hash(),
            &decision.result(),
        ))
    };
    if stored == tip_cell(&image(previous)?, &image(anchor)?) {
        return Ok(());
    }
    Err("the snapshot stands at another block than the archive's last block".into())
}

/// The voters and parameters that the snapshot plans for A, A+1 and A+2 must be those that the
/// blocks certify. The conversion keeps this field, and A+1 is voted under it.
fn same_schedule(stored: &str, certified: &ConsensusSchedule) -> Result<()> {
    let cell = reconstruct::parts(stored).map_err(|code| format!("source_state_refused={code}"))?;
    let current = cell
        .get("blocks")
        .ok_or("the consensus schedule has no current value")?;
    if json::from_str::<ConsensusSchedule>(current)? == *certified {
        return Ok(());
    }
    Err("the snapshot plans other voters or parameters than the archive certifies".into())
}

/// One execution tip as the old release writes it. `block` is the quoted block hash.
fn tip_image(height: u64, time_ms: u64, block: &str, core: &[u8], result: &[u8]) -> String {
    format!(
        "{{\"root_scope\":{{\"kind\":\"global\",\"value\":null}},\"height\":{height},\
         \"creation_time_ms\":{time_ms},\"iroha_hash\":{block},\"core_hash\":\"{}\",\
         \"result\":\"{}\"}}",
        hex::encode_upper(core),
        hex::encode_upper(result)
    )
}

fn tip_cell(previous: &str, current: &str) -> String {
    format!("{{\"revert\":{{\"value\":{previous}}},\"blocks\":{current}}}")
}

/// Convert one seat's State, write it, and print values 1, 2 and 3.
///
/// With `SIGNED_CHOICES`, the file of operation 2, the command converts again and refuses
/// another value 2. It then takes the accepted offline money from that file.
///
/// `--node-directory` is needed only if `NODE_CONFIG` names a relative policy folder.
pub(in crate::migration) fn run(args: &[String]) -> Result<()> {
    let (node_directory, args) = match args {
        [option, folder, rest @ ..] if option == NODE_DIRECTORY => (Some(Path::new(folder)), rest),
        _ => (None, args),
    };
    let (args, signed) = match args {
        [args @ .., signed] if args.len() == 9 => (args, Some(Path::new(signed))),
        _ => (args, None),
    };
    let [
        archive,
        height,
        block,
        result,
        snapshot,
        local,
        release,
        config,
        output,
    ] = args
    else {
        return Err(USAGE.into());
    };
    let seat = Seat {
        archive: Path::new(archive),
        height: height.parse()?,
        block: digest(block)?,
        result: digest(result)?,
        snapshot: Path::new(snapshot),
        local: Path::new(local),
        release: Path::new(release),
    };
    let settings = settings(Path::new(config), node_directory)?;
    write(&seat, &settings, signed, Path::new(output))
}

/// The settings of the seat's node, for value 3.
#[cfg(feature = "cut-run")]
type Settings = Box<iroha_config::parameters::actual::Root>;

#[cfg(feature = "cut-run")]
fn settings(path: &Path, node_directory: Option<&Path>) -> Result<Settings> {
    crate::migration::node_settings::read(path, node_directory).map(Box::new)
}

/// Seat settings and missing policy folders that value 3 does not capture.
#[derive(Default)]
struct Terms {
    chain_discriminant: Option<u16>,
    missing_folders: Vec<&'static str>,
}

#[cfg(feature = "cut-run")]
fn terms(settings: &Settings) -> Result<Terms> {
    use iroha_core::state::taira_successor::node_folders;
    Ok(Terms {
        chain_discriminant: Some(*settings.common.chain_discriminant.value()),
        // The settings hold absolute folders by now, so no start folder is needed again.
        missing_folders: node_folders::resolve(&mut settings.nexus.clone(), None)?.missing,
    })
}

#[cfg(not(feature = "cut-run"))]
fn terms(_settings: &Settings) -> Result<Terms> {
    Ok(Terms::default())
}

#[cfg(feature = "cut-run")]
fn parent_root(made: &Converted, settings: &Settings) -> Result<Option<[u8; 32]>> {
    made.published_source(settings).map(Some)
}

/// A build without the feature `cut-run` cannot open a State at A. It converts and compares,
/// but it has no value 3, so it writes nothing.
#[cfg(not(feature = "cut-run"))]
struct Settings;

#[cfg(not(feature = "cut-run"))]
fn settings(_path: &Path, _node_directory: Option<&Path>) -> Result<Settings> {
    Ok(Settings)
}

#[cfg(not(feature = "cut-run"))]
fn parent_root(_made: &Converted, _settings: &Settings) -> Result<Option<[u8; 32]>> {
    Ok(None)
}

fn write(seat: &Seat<'_>, settings: &Settings, signed: Option<&Path>, output: &Path) -> Result<()> {
    let (parent, name) = destination(output, &[seat.archive, seat.snapshot, seat.local])?;
    if output.symlink_metadata().is_ok() {
        return Err("the output folder exists already".into());
    }
    let signed = match signed {
        Some(file) => Some(SignedChoices::open(&read(file, RELEASE_LIMIT)?)?),
        None => None,
    };
    let made = match &signed {
        Some(signed) => reproduce(seat, signed)?,
        None => convert(seat, Accepted::Unsigned(&accepted_on_file(seat.local)?))?,
    };
    let terms = terms(settings)?;
    for line in made
        .offline_money()
        .iter()
        .chain(&made.returned_stakes())
        .chain(&made.archived_proposals())
        .chain(&made.archived_rows())
    {
        println!("{line}");
    }
    let Some(root) = parent_root(&made, settings)? else {
        eprintln!("{}", values(&made, None, &terms)?);
        return Err(
            "the conversion passed, but nothing was written: only a build of \
            taira-verify-history with the feature cut-run computes published_source"
                .into(),
        );
    };
    same_root(signed.as_ref(), root)?;
    let folder = parent.publish_private_child(
        name,
        &[
            (CONVERTED, made.bytes()),
            (WORLD, &root),
            (VALUES, values(&made, Some(root), &terms)?.as_bytes()),
        ],
    )?;
    if hash(&folder.read(CONVERTED, OLD_SNAPSHOT_LIMIT)?) != made.converted_state() {
        return Err("the written State differs on read-back".into());
    }
    println!(
        "source_snapshot={} converted_state={} published_source={} \
         accepted_offline_money_sha256={} multisig_registrations={} \
         multisig_registrations_sha256={}",
        hex::encode(made.source_snapshot()),
        hex::encode(made.converted_state()),
        hex::encode(root),
        hex::encode(accepted_digest(&made.accepted)?),
        made.registry.rows,
        hex::encode(made.registry.sha256)
    );
    Ok(())
}

/// The values that the four seats compare. The text has one fixed form.
#[derive(norito::derive::JsonSerialize)]
struct Values {
    height: u64,
    block: String,
    result: String,
    source_snapshot: String,
    converted_state: String,
    published_source: Option<String>,
    reservations_count: u32,
    reservations_sha256: String,
    /// Rows of the converted registry: one for each multisig account and one for each signer.
    multisig_registrations: u32,
    multisig_registrations_sha256: String,
    accounts: u64,
    /// Accounts with a multisig controller, and those of them that the registry names. If the
    /// second number is smaller, a registration is missing. That is no refusal.
    multisig_accounts: u64,
    registered_multisig_accounts: u64,
    protocol_accounts: u64,
    account_histories: u64,
    balances: u64,
    definitions: u64,
    aliases: u64,
    /// The two digests of the compared rows. The signed choices hold the same two values.
    monetary_rows: String,
    obligations: String,
    /// IDs of the Parliament proposals that the new State does not hold.
    archived_proposals: Vec<String>,
    /// Number and digest of the printed lines about rows that the new State does not hold.
    archived_rows: u64,
    archived_rows_sha256: String,
    accepted_offline_money: Vec<String>,
    accepted_offline_money_sha256: String,
    chain_discriminant: Option<u16>,
    missing_policy_folders: Vec<String>,
}

fn values(made: &Converted, published_source: Option<[u8; 32]>, terms: &Terms) -> Result<String> {
    let cut = made.cut();
    let reserved = made.reservations();
    let compared = &made.compared;
    let (archived_rows, archived_rows_sha256) = row_lines(&made.archived_rows);
    Ok(json::to_json(&Values {
        height: cut.height,
        block: hex::encode(cut.block),
        result: hex::encode(cut.result),
        source_snapshot: hex::encode(made.source_snapshot()),
        converted_state: hex::encode(made.converted_state()),
        published_source: published_source.map(hex::encode),
        reservations_count: reserved.count,
        reservations_sha256: hex::encode(reserved.sha256),
        multisig_registrations: made.registry.rows,
        multisig_registrations_sha256: hex::encode(made.registry.sha256),
        accounts: u64::try_from(compared.accounts)?,
        multisig_accounts: u64::try_from(compared.multisig_accounts)?,
        registered_multisig_accounts: u64::try_from(made.registry.accounts)?,
        protocol_accounts: u64::try_from(compared.protocol_accounts)?,
        account_histories: u64::try_from(compared.histories)?,
        balances: u64::try_from(compared.balances)?,
        definitions: u64::try_from(compared.definitions)?,
        aliases: u64::try_from(compared.aliases)?,
        monetary_rows: hex::encode(made.monetary_rows),
        obligations: hex::encode(made.obligations),
        archived_proposals: made.archived_proposals.clone(),
        archived_rows: u64::try_from(archived_rows.len())?,
        archived_rows_sha256,
        accepted_offline_money: made
            .accepted
            .iter()
            .map(|row| {
                format!(
                    "scheme={} asset={} units={}",
                    hex::encode(row.scheme),
                    hex::encode(row.asset),
                    row.units
                )
            })
            .collect(),
        accepted_offline_money_sha256: hex::encode(accepted_digest(&made.accepted)?),
        chain_discriminant: terms.chain_discriminant,
        missing_policy_folders: terms
            .missing_folders
            .iter()
            .map(|name| (*name).to_owned())
            .collect(),
    })?)
}

#[cfg(test)]
#[path = "convert/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "convert/changed_controller_tests.rs"]
mod changed_controller_tests;
