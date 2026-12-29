//! The steps of the cut and what they share.

use super::{Hash, Path, Result, digest, proof, proof_file};
use iroha_crypto::HashOf;
use iroha_data_model::{NetworkId, block::BlockHeader};
use sha2::{Digest as _, Sha256};

#[path = "again.rs"]
mod again;
#[path = "board.rs"]
mod board;
#[path = "check.rs"]
mod check;
#[path = "due.rs"]
mod due;
#[path = "engine.rs"]
mod engine;
#[path = "finish.rs"]
mod finish;
#[path = "fits.rs"]
mod fits;
#[path = "guard.rs"]
mod guard;
#[path = "leftovers.rs"]
mod leftovers;
#[path = "limits.rs"]
mod limits;
#[path = "locked.rs"]
mod locked;
#[path = "network.rs"]
mod network;
#[path = "order.rs"]
mod order;
#[path = "pair.rs"]
mod pair;
#[path = "records.rs"]
mod records;
#[path = "seat.rs"]
mod seat;
#[path = "signed.rs"]
mod signed;
#[path = "source.rs"]
mod source;
#[path = "store_copy.rs"]
mod store_copy;
#[path = "vote.rs"]
mod vote;
#[path = "watch.rs"]
mod watch;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

const USAGE: &str = "usage:\n  \
    taira-cut-run records ARCHIVE STORE_COPY SEAT_CONFIG NODE_DIRECTORY HEIGHT\n  \
    taira-cut-run check LOCAL ARCHIVE STORE SEAT_CONFIG NODE_DIRECTORY RUN SNAPSHOT_DIR SIGNATURES PROOF_OF_A VOTE_TIME\n  \
    taira-cut-run vote LOCAL ARCHIVE STORE SEAT_CONFIG NODE_DIRECTORY RUN SIGNATURES BOARD ADDRESS_1 ADDRESS_2 ADDRESS_3 ADDRESS_4\n  \
    taira-cut-run submit-first BOARD\n  \
    taira-cut-run finish facts LOCAL ARCHIVE STORE SEAT_CONFIG NODE_DIRECTORY RUN PAIR SIGNATURES NEW_DIR\n  \
    taira-cut-run finish store LOCAL ARCHIVE STORE SEAT_CONFIG NODE_DIRECTORY PAIR FACTS COMMISSION SNAPSHOT_STORE\n\
    LOCAL           private folder with the signed objects and the results of this seat\n\
    ARCHIVE         private folder `pq-finality` of this seat, with `taira-history`\n\
    STORE           block store of this seat (kura.store_dir)\n\
    STORE_COPY      private copy of STORE, made before the freeze. Never STORE itself. Never\n\
    \x20               copy the signing records with it\n\
    HEIGHT          last old block that ARCHIVE and STORE_COPY both hold\n\
    SEAT_CONFIG     configuration file of this seat's node in the new release, mode 0600. Only\n\
    \x20               `vote` uses the key in it\n\
    NODE_DIRECTORY  folder in which the service starts this seat's node (WorkingDirectory).\n\
    \x20               Absolute. ARCHIVE must be its `pq-finality`\n\
    RUN             private folder of this seat for the run, outside all other folders here\n\
    SNAPSHOT_DIR    folder with the seat's own `snapshot.data` at A\n\
    PROOF_OF_A      one proof file of the last old block. All four seats run `check` with the\n\
    \x20               same file. Compare `proof_a` first, and `trial` only if it is equal\n\
    VOTE_TIME       planned time of `vote` in UTC, for example 2026-12-28T06:30:00Z. The same for\n\
    \x20               all four seats\n\
    BOARD           private folder that the four seats share on this host\n\
    ADDRESS_n       IP:PORT of validator n, in the order of the signed choices\n\
    PAIR            folder with the proofs of A+1 and A+2, the same for all four seats\n\
    SIGNATURES      private folder with 1.sig to 4.sig: the files `snapshot.sig` that the old\n\
    \x20               release of the four validators wrote for A, in the order of the signed\n\
    \x20               choices. Collect them before `check`\n\
    FACTS           the folder that `finish facts` wrote\n\
    COMMISSION      folder with the request, the evidence and the certificate of operation 4\n\
    SNAPSHOT_STORE  snapshot folder of this seat (snapshot.store_dir)\n\
    The four seats share one host, and a step can need memory for the State and for three complete\n\
    texts of it. So start them one after another:\n\
    check           the next seat when this one says so or has ended. Before its trials it waits\n\
    \x20               for Return: press it on all four seats at the same moment, when all wait\n\
    vote            before `submit-first` the next seat when this one prints `waiting`. After\n\
    \x20               `submit-first` start a stopped seat at once and wait for no other\n\
    finish facts    the next seat when this one has ended";

/// Run one step.
pub(super) fn run(args: &[String]) -> Result<()> {
    source::prepare_process();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Some(config) = seat_config(&args) {
        // Every reader of this file has the key of the seat in memory, also if it uses none.
        seat::protect()?;
        seat::require_private(Path::new(config))?;
    }
    match args[..] {
        ["records", archive, copy, config, node, height] => records::run(&records::RecordsStep {
            archive: Path::new(archive),
            copy: Path::new(copy),
            config: Path::new(config),
            node: Path::new(node),
            height,
        }),
        [
            "check",
            local,
            archive,
            store,
            config,
            node,
            run,
            snapshot,
            signatures,
            proof_of_a,
            planned,
        ] => check::run(
            &source::Places::new([local, archive, store, config, node, run]),
            Path::new(snapshot),
            Path::new(signatures),
            Path::new(proof_of_a),
            planned,
        ),
        [
            "vote",
            local,
            archive,
            store,
            config,
            node,
            run,
            signatures,
            board,
            first,
            second,
            third,
            fourth,
        ] => vote::run(
            &source::Places::new([local, archive, store, config, node, run]),
            Path::new(signatures),
            Path::new(board),
            [first, second, third, fourth],
        ),
        ["submit-first", board] => order::run(Path::new(board)),
        [
            "finish",
            "facts",
            local,
            archive,
            store,
            config,
            node,
            run,
            pair,
            signatures,
            output,
        ] => finish::facts(
            &source::Places::new([local, archive, store, config, node, run]),
            Path::new(pair),
            Path::new(signatures),
            Path::new(output),
        ),
        [
            "finish",
            "store",
            local,
            archive,
            store,
            config,
            node,
            pair,
            facts,
            commission,
            snapshots,
        ] => finish::store(&finish::StoreStep {
            local: Path::new(local),
            archive: Path::new(archive),
            store: Path::new(store),
            config: Path::new(config),
            node: Path::new(node),
            pair: Path::new(pair),
            facts: Path::new(facts),
            commission: Path::new(commission),
            snapshots: Path::new(snapshots),
        }),
        _ => Err(USAGE.into()),
    }
}

/// The argument SEAT_CONFIG of a step that has one.
fn seat_config<'a>(args: &[&'a str]) -> Option<&'a str> {
    match *args {
        ["records", _, _, config, ..]
        | ["check" | "vote", _, _, _, config, ..]
        | ["finish", _, _, _, _, config, ..] => Some(config),
        _ => None,
    }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Whether two paths lead to the same existing folder or file.
fn same_folder(one: &Path, other: &Path) -> bool {
    matches!(
        (one.canonicalize(), other.canonicalize()),
        (Ok(one), Ok(other)) if one == other
    )
}

/// Compare one value with the signed one. The message names the value and what to do.
fn same_value(name: &str, signed: &[u8; 32], found: &[u8; 32], advice: &str) -> Result<()> {
    if signed == found {
        return Ok(());
    }
    Err(format!(
        "{name} differs from the signed choices: signed {}, this seat has {}. {advice}",
        hex::encode(signed),
        hex::encode(found)
    )
    .into())
}

/// A block hash as raw bytes, as every signed object stores it.
fn raw(hash: HashOf<BlockHeader>) -> [u8; 32] {
    Hash::from(hash).into()
}

/// A block hash from the raw bytes of a signed object.
fn block_hash(raw: [u8; 32]) -> HashOf<BlockHeader> {
    HashOf::from_untyped_unchecked(Hash::prehashed(raw))
}

/// The network that a signed object names by the hash of its genesis block.
fn network_id(raw: [u8; 32]) -> NetworkId {
    NetworkId::from_genesis_hash(block_hash(raw))
}
