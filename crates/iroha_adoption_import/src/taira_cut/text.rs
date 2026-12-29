//! Everything that a seat signs for the cut, in plain words.
//!
//! A seat may not sign a value that it has not seen. So each function takes its object apart
//! without `..`: a new field does not compile before it has a line. The tests change every
//! field in turn and require another text.

use std::fmt::Display;

use iroha_crypto::PublicKey;
use iroha_data_model::sumeragi_finality::{
    pq::TAIRA_CHAIN_ID_V1,
    taira_history::{
        TairaEncodingBoundaryV1,
        migration::{TairaMigrationEvidenceV1, TairaMigrationPlanV1},
    },
};

use super::{
    CarriedState, Choices, OfflineRemainder, ReservationTable, RunBlock, RunFacts, SignedList,
    SourceCut, lanes, plain, sha,
};

/// Longest text of one name, in bytes. A person reads the lines in a terminal.
const NAME_LIMIT: usize = 1024;

/// A name that somebody chose on the old network, for one line of a list.
///
/// Every account can register a trigger or a sponsor program, so no name may stop the cut.
/// Printable ASCII stays. Every other sign becomes its number, for example `<U+202E>`, also a
/// Japanese letter: only the addresses need those, see [`readable_address`]. The two signs
/// that a line uses itself, the space and `<`, become numbers too. So two different names
/// never give the same text, and no name can add a value to its line.
///
/// A name whose text needs more than 1,024 bytes is cut, and the SHA-256 of all of it follows.
#[must_use]
pub fn readable_name(name: &str) -> String {
    readable(name, |sign| sign.is_ascii() && plain(sign))
}

/// An account address of the old network, for one line of a list.
///
/// Like [`readable_name`], but the Japanese letters of the addresses stay as they are.
#[must_use]
pub fn readable_address(address: &str) -> String {
    readable(address, plain)
}

fn readable(raw: &str, shown: impl Fn(char) -> bool) -> String {
    let mut text = String::new();
    for sign in raw.chars() {
        let piece = if shown(sign) && sign != ' ' && sign != '<' {
            String::from(sign)
        } else {
            format!("<U+{:04X}>", u32::from(sign))
        };
        if text.len() + piece.len() > NAME_LIMIT {
            // `<` stands in no name, so no other name can end like this.
            return format!("{text}<cut:sha256={}>", hex::encode(sha(raw.as_bytes())));
        }
        text.push_str(&piece);
    }
    text
}

/// The importer reads the root from the file of `convert-state` and does not compute it again.
const ROOT_TITLE: &str = "Root of the converted State, as convert-state wrote it";
/// The importer reads the rows of both complete States and compares them. Each digest covers
/// the compared rows as the converted State holds them.
const COMPARED_TITLE: &str = "Compared in the old and the converted State";
/// The importer computes these from the blocks of its own archive.
const HISTORY_TITLE: &str = "Transaction history, from the archive";

/// One name and its value.
pub(super) fn field(name: &str, value: impl Display) -> String {
    format!("{name:<20}{value}")
}

/// One name and its digest in lowercase hexadecimal.
pub(super) fn row(name: &str, value: &[u8; 32]) -> String {
    field(name, hex::encode(value))
}

/// The first lines of the two objects of the cut. Nothing comes before the last old block.
fn head(height: u64, block: &[u8; 32]) -> Vec<String> {
    vec![
        format!("Last old block (A)  height {height}"),
        format!("                    hash   {}", hex::encode(block)),
        String::new(),
    ]
}

/// Whether these choices are the first ones for their last old block.
fn replaced(choices: &[u8; 32]) -> Vec<String> {
    const NAME: &str = "Replaces choices";
    let mut lines = if choices == &[0; 32] {
        vec![field(NAME, "none, these are the first")]
    } else {
        vec![
            row(NAME, choices),
            field(
                "",
                "These take their place once four validators sign. A certified old block may still be finished.",
            ),
        ]
    };
    lines.push(String::new());
    lines
}

/// The four validators in the order of their signatures.
pub(super) fn validators(committee: &[PublicKey; 4]) -> [String; 4] {
    std::array::from_fn(|slot| field(&format!("Validator, slot {slot}"), &committee[slot]))
}

fn source(cut: &SourceCut) -> Vec<String> {
    let SourceCut {
        network,
        foundation_height,
        foundation_block,
        // These two are in the first lines.
        height: _,
        block: _,
        result,
        consensus,
        execution_world,
        post_state,
        snapshot_sha256,
        npos_sha256,
        history: [external_index, external_receipts, all_index, all_receipts],
        committee,
    } = cut;
    let mut lines = vec![
        row("Network", network),
        field("Foundation height", foundation_height),
        row("  its block", foundation_block),
        row("Result of A", result),
        row("  consensus hash", consensus),
        row("  World root", execution_world),
        row("  State root", post_state),
        row("  old snapshot", snapshot_sha256),
        row("  consensus records", npos_sha256),
        "Transaction history up to A".to_owned(),
        row("  external index", external_index),
        row("  external receipts", external_receipts),
        row("  complete index", all_index),
        row("  complete receipts", all_receipts),
    ];
    lines.extend(validators(committee));
    lines
}

fn carried(state: &CarriedState) -> [String; 13] {
    let CarriedState {
        source_snapshot,
        converted_state,
        published_source,
        monetary_rows,
        external_index,
        external_receipts,
        all_index,
        all_receipts,
        obligations,
    } = state;
    [
        "Converted State at A".to_owned(),
        row("  SHA-256", converted_state),
        row("  from snapshot", source_snapshot),
        ROOT_TITLE.to_owned(),
        row("  its root", published_source),
        COMPARED_TITLE.to_owned(),
        row("  money rows", monetary_rows),
        row("  obligations", obligations),
        HISTORY_TITLE.to_owned(),
        row("  external index", external_index),
        row("  external receipts", external_receipts),
        row("  complete index", all_index),
        row("  complete receipts", all_receipts),
    ]
}

fn offline(rows: &[OfflineRemainder]) -> Vec<String> {
    if rows.is_empty() {
        return vec!["Offline money given up: none".to_owned()];
    }
    let mut lines = vec!["OFFLINE MONEY GIVEN UP, in the smallest unit:".to_owned()];
    lines.extend(rows.iter().map(|row| {
        let OfflineRemainder {
            scheme,
            asset,
            units,
        } = row;
        let [scheme, asset] = [scheme, asset].map(hex::encode);
        format!("  scheme {scheme} asset {asset} units {units}")
    }));
    lines
}

/// The digest of a list that lies in a file beside the page, and its number of rows.
fn list(name: &str, list: &SignedList) -> [String; 2] {
    let SignedList { count, sha256 } = list;
    [row(name, sha256), field("  their number", count)]
}

impl Choices {
    /// Every signed value in plain words. The seat signer prints exactly these lines.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let Self {
            source: cut,
            chain,
            carried: converted,
            runtime_certificate_sha256,
            release_sha256,
            dispositions_sha256,
            refused_triggers,
            stopped_sponsorships,
            lanes: rows,
            lanes_sha256,
            reservations:
                ReservationTable {
                    count: reserved,
                    sha256: reservations_sha256,
                },
            accepted_offline_remainders,
            transactions: [first, second],
            evidence,
            replaces,
        } = self;
        let mut lines = head(cut.height, &cut.block);
        lines.extend(replaced(replaces));
        lines.extend(lanes::lines(rows));
        lines.push(row("Lane table", lanes_sha256));
        lines.push(String::new());
        lines.push(field("Chain", chain));
        lines.extend(source(cut));
        lines.extend(carried(converted));
        lines.extend([
            row("Operation 1", runtime_certificate_sha256),
            row("Release descriptor", release_sha256),
            row("Test evidence", evidence),
            row("Contract table", dispositions_sha256),
        ]);
        lines.extend(list("Refused triggers", refused_triggers));
        lines.extend(list("Sponsor rules ended", stopped_sponsorships));
        lines.extend([
            row("Multisig table", reservations_sha256),
            field("  reserved names", reserved),
            row("Transaction in A+1", first),
            row("Transaction in A+2", second),
        ]);
        lines.extend(offline(accepted_offline_remainders));
        lines
    }
}

impl RunFacts {
    /// The reported values in plain words.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let Self {
            choices_sha256,
            first,
            second,
            target_snapshot,
            published_target,
            target_context,
        } = self;
        let block = |name: &str, made: &RunBlock| {
            let RunBlock {
                height,
                block,
                result,
            } = made;
            [
                field(name, height),
                row("  hash", block),
                row("  result", result),
            ]
        };
        let mut lines = vec![row("Signed choices", choices_sha256)];
        lines.extend(block("First new block", first));
        lines.push(row("  snapshot", target_snapshot));
        lines.push(row("  root", published_target));
        lines.push(row("  context record", target_context));
        lines.extend(block("Second new block", second));
        lines
    }
}

/// Every value that a statement of operation 4 signs, in plain words.
///
/// The facts of the run come directly after the last old block. The rest repeats the signed
/// choices. The seat signer prints exactly these lines.
#[must_use]
pub fn statement_lines(plan: &TairaMigrationPlanV1) -> Vec<String> {
    let TairaEncodingBoundaryV1 {
        network,
        foundation_height,
        foundation_block,
        last_archived,
        archived_block,
        archived_result,
        // The facts of the run show these two.
        current_block: _,
        current_result: _,
    } = plan.boundary();
    let TairaMigrationEvidenceV1 {
        source_snapshot,
        published_source,
        monetary_rows,
        external_index,
        external_receipts,
        all_index,
        all_receipts,
        obligations,
        release,
        reservations_count,
        reservations_sha256,
        // The facts of the run show these six.
        authorization: _,
        target_snapshot: _,
        published_target: _,
        target_context: _,
        successor_block: _,
        successor_result: _,
    } = plan.evidence();
    let [consensus, world, state] = plan.source_commitments();
    let mut lines = head(*last_archived, archived_block.as_ref());
    lines.extend(RunFacts::of(plan).lines());
    lines.extend([
        String::new(),
        "Repeated from the signed choices".to_owned(),
        // The signed message names the chain in front of the statement. Reading the statement
        // back required exactly this chain.
        field("Chain", TAIRA_CHAIN_ID_V1),
        row("Network", network.as_bytes()),
        field("Foundation height", foundation_height),
        row("  its block", foundation_block.as_ref()),
        row("Result of A", archived_result),
        row("  consensus hash", &consensus),
        row("  World root", &world),
        row("  State root", &state),
        row("  old snapshot", source_snapshot),
        ROOT_TITLE.to_owned(),
        row("  its root", published_source),
        COMPARED_TITLE.to_owned(),
        row("  money rows", monetary_rows),
        row("  obligations", obligations),
        HISTORY_TITLE.to_owned(),
        row("  external index", external_index),
        row("  external receipts", external_receipts),
        row("  complete index", all_index),
        row("  complete receipts", all_receipts),
        row("Release descriptor", release),
        row("Multisig table", reservations_sha256),
        field("  reserved names", reservations_count),
    ]);
    lines.extend(validators(plan.committee()));
    lines
}
