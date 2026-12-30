//! Make A+1 and A+2, the first two blocks of the original Taira network in the current format.
//!
//! **A** is the last block of the old release. No node can start there: a node needs a
//! commissioned block after A, and that block does not exist yet. The four validators make it
//! with this program, once. It is not a mode of the node (working choice, owner decision 17).
//!
//! Steps, on every seat:
//!
//! - `records` runs before the freeze, on a private copy of the seat's store. It needs no signed
//!   choices and uses no key. It shows that this release can read every old record, and names the
//!   heights at which the old network must not stop.
//! - `check` uses no key. It proves that this seat's store, conversion, lanes and settings equal
//!   the choices that the four validators signed, and executes A+1 without a vote, also for the
//!   planned time of the vote.
//! - `vote` uses the seat's own key and its own live safety records. It runs the ordinary
//!   consensus code among the four seats until A+2 is final.
//! - `submit-first` is one command for the whole network. Before it, everything can be undone.
//!   After it there is only a way forward.
//! - `finish` uses no key. `finish facts` executes A+1 again and writes what the validators
//!   sign afterwards. `finish store` adds the signed result to the seat's own store.
//!
//! SEAT_CONFIG holds the key of the seat, so every step that reads this file first keeps its own
//! memory out of core files and refuses a file that others can read.
//!
//! The program contacts nobody except the three other seats during `vote`, on the private
//! addresses that the operator types. Every refusal is a sentence for the operator. None names
//! a key, the address of a holder or a setting of a seat.
//!
//! TODO: delete this program with the feature `cut-run` after the adoption.

use std::{
    error::Error,
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
    process::ExitCode,
};

use iroha_crypto::Hash;
use iroha_data_model::sumeragi_finality::{MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof};

#[cfg(test)]
use iroha_data_model::archive_fixture;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

// Diagnostics can fail after the order is given, even during shutdown or a panic.
// Prompts and required output use checked writes at the call site.
macro_rules! diagnostic {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr().lock(), $($arg)*);
    }};
}

#[path = "taira-cut-run/cutrun.rs"]
mod cutrun;
// The conversion, the check of the offline money and the settings reader of the importer. This
// program uses only these parts of the tree.
#[allow(dead_code, unused_imports)]
#[path = "taira-verify-history/migration.rs"]
mod migration;

const LIMIT: usize = MAX_FINALITY_BLOCK_BYTES + 1024 * 1024;

/// Read one exported proof. The module tree of the importer uses this function too.
fn proof(root: &Path, height: u64) -> Result<SumeragiFinalityProof> {
    proof_file(&root.join(format!("{height}.norito")), height)
}

/// Read one proof file with any name. It must be the proof of `height`.
fn proof_file(path: &Path, height: u64) -> Result<SumeragiFinalityProof> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || !(1..=LIMIT as u64).contains(&metadata.len()) {
        return Err("expected bounded regular proof file".into());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() {
        return Err("proof size changed".into());
    }
    let value: SumeragiFinalityProof =
        norito::decode_canonical_with_limits(&bytes, norito::canonical_decode_limits(bytes.len()))?;
    if value.height() != height {
        return Err("misdirected proof".into());
    }
    Ok(value)
}

fn digest(value: &str) -> Result<[u8; 32]> {
    let mut out = [0; 32];
    hex::decode_to_slice(value, &mut out)?;
    Ok(out)
}

fn main() -> ExitCode {
    // The default hook prints the panic text, which a library could build from its input.
    // A closed diagnostic pipe must not cause a second panic in the hook.
    std::panic::set_hook(Box::new(|_| {
        diagnostic!("refused: internal error");
    }));
    let args: Vec<_> = std::env::args().skip(1).collect();
    match cutrun::run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(refusal) => {
            diagnostic!("refused: {refusal}");
            ExitCode::FAILURE
        }
    }
}
