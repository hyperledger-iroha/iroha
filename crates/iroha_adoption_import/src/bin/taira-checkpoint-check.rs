//! Check a client checkpoint of the original Taira network before a client release ships it.
//!
//! The publisher of the release runs this on their own machine, not on the host that exported
//! the file. It reads three files, writes none and contacts nobody:
//!
//! 1. the checkpoint file;
//! 2. `migration-request.bin`, the statement of the handoff;
//! 3. `taira-migration-certificate.norito`, the four signatures over this statement.
//!
//! The statement names the last archived block A, the first current block A+1 and both results.
//! Its evidence names the one block A+2 that the four validators hold, with its result. The
//! program accepts it only with the signatures of the four validators that block 1 of the
//! network names. Block 1 is part of this program. The checkpoint must name exactly the same
//! encoding boundary, it must load as it does in a client, and it may hold no other A+2.
//!
//! The output gives the eight boundary values that the client release pins beside the file, and
//! the tip of the checkpoint. `boundary_norito` is the same boundary once more, as the hexadecimal
//! text of its canonical Norito frame. A client release takes over this one value. Nobody has to
//! type the eight values again. The node stores the same bytes as `taira-encoding.norito`.
//!
//! The first word of the last line and the exit code tell a script what was proven:
//!
//! | Last line | Exit code | Meaning |
//! |---|---|---|
//! | `PROVEN:` | 0 | The tip is A+1 or A+2 as the four signed it, or A+3 directly above the signed A+2, signed by the committee that the boundary fixes. |
//! | `COMPARE:` | 3 | The boundary is right, but the handoff does not prove the tip. The comparison with independent validators is the only proof. |
//! | none | 1 | Refused. Nothing is printed to standard output. |
//!
//! Every tip above A+3 ends with `COMPARE:`, because no signed header in the file ties it to the
//! signed A+2. Export the checkpoint of a release at A+2: all four signed that block, and it
//! exists before the network starts again. A+3 is allowed, but only a quorum of three signs it.
//!
//! `COMPARE:` is no success, because a caller that reads only the exit code would ship a tip
//! that nothing has proven. It is no refusal either. With `--tip-compared` the caller gives the
//! tip that two running validators named: its height, its block hash and its context. Other
//! values than the ones in the file are refused. With the same values the exit code is 0. The last
//! line stays, because the program did not see where the values came from. The block hash alone
//! is not enough: it does not cover the certificate, so an exporter could put a committee of its
//! own under an honest block. The context covers the consensus header and the result.
//!
//! `PROVEN:` does not show that this cut is the one in force. The four can also have signed the
//! handoff of a cut that was given up. Only running validators can exclude that.

use iroha_crypto::PublicKey;
use iroha_data_model::sumeragi_finality::{
    MAX_FINALITY_CHECKPOINT_BYTES, SumeragiFinalityProof, TairaCheckpointSummaryV1,
    taira_history::{
        TairaOriginV1,
        migration::{TairaMigrationCertificateV1, TairaMigrationPlanV1},
    },
};
use sha2::{Digest, Sha256};
use std::{
    error::Error, ffi::OsString, fmt::Write as _, fs::File, io::Read as _, path::Path,
    process::ExitCode,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const GENESIS: &[u8] = include_bytes!("../../../../fixtures/sumeragi/taira-adoption/1.norito");
/// Far above the statement and its certificate, which are a few kilobytes each.
const MAX_HANDOFF_BYTES: usize = 64 * 1024;
/// The caller compared the tip of this file with running validators and gives what they said.
const TIP_COMPARED: &str = "--tip-compared";
const USAGE: &str = "usage: taira-checkpoint-check [--tip-compared HEIGHT BLOCK_HASH CONTEXT_ID] \
                     CHECKPOINT migration-request.bin taira-migration-certificate.norito";
/// Exit code for a right boundary that does not prove the tip. A refusal is 1.
const COMPARISON_DECIDES: u8 = 3;
const PROVEN: &str = "PROVEN: all four validators signed the encoding boundary in this file. The \
                      tip is a block that they signed in the handoff, or its direct child, signed \
                      by the committee that the boundary fixes. This does not show that the cut is \
                      in force: they can also have signed the handoff of a cut that was given up. \
                      Before the release, ask two running validators of different operators for the \
                      hash of the block at this height. Both must give block_hash.";
const COMPARE: &str = "COMPARE: all four validators signed the encoding boundary in this file, but \
                       it does not prove the tip. Compare height, block_hash, result_hash and \
                       context_id with two independent validators. That comparison decides.";
const OTHER_SECOND_BLOCK: &str =
    "the checkpoint holds another block A+2 than the one that all four validators signed";

/// The tip that running validators named, as the caller wrote it down.
#[derive(Debug, PartialEq, Eq)]
struct ComparedTip {
    height: u64,
    block_hash: [u8; 32],
    context_id: [u8; 32],
}

/// The command line.
#[derive(Debug, PartialEq, Eq)]
struct Arguments {
    files: [OsString; 3],
    compared: Option<ComparedTip>,
}

fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|error| format!("{}: {error}", path.display()))?
        .take(u64::try_from(limit)? + 1)
        .read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > limit {
        return Err(format!("{}: empty or oversized file", path.display()).into());
    }
    Ok(bytes)
}

/// The four validators that block 1 of the original network names, in its order.
fn genesis_validators() -> Result<Vec<PublicKey>> {
    let genesis: SumeragiFinalityProof = norito::decode_canonical_with_limits(
        GENESIS,
        norito::canonical_decode_limits(GENESIS.len()),
    )?;
    Ok(TairaOriginV1::authenticate(&genesis)?
        .validators()
        .iter()
        .map(|validator| validator.public_key.clone())
        .collect())
}

/// The statement of the handoff that all four `validators` signed. It holds the encoding
/// boundary and the evidence, which names A+2.
fn signed_handoff(
    request: &[u8],
    certificate: &[u8],
    validators: &[PublicKey],
) -> Result<TairaMigrationPlanV1> {
    let statement = TairaMigrationPlanV1::from_signing_bytes(request)?;
    if statement.committee().as_slice() != validators {
        return Err("the handoff names other validators than block 1 of the network".into());
    }
    TairaMigrationCertificateV1::verify_bytes(certificate, &statement)?;
    Ok(statement)
}

/// 32 bytes as 64 hexadecimal digits, as this program prints them.
fn hash_value(text: &str) -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(text, &mut bytes).map_err(|_| USAGE)?;
    Ok(bytes)
}

/// The three input files, and the tip that the caller compared.
fn arguments(mut given: impl Iterator<Item = OsString>) -> Result<Arguments> {
    let mut files = Vec::new();
    let mut compared = None;
    while let Some(argument) = given.next() {
        if argument == TIP_COMPARED {
            let mut value = || given.next().and_then(|text| text.into_string().ok());
            let tip = ComparedTip {
                height: value().ok_or(USAGE)?.parse().map_err(|_| USAGE)?,
                block_hash: hash_value(&value().ok_or(USAGE)?)?,
                context_id: hash_value(&value().ok_or(USAGE)?)?,
            };
            if compared.replace(tip).is_some() {
                return Err(USAGE.into());
            }
        } else if argument.to_string_lossy().starts_with("--") {
            return Err(USAGE.into());
        } else {
            files.push(argument);
        }
    }
    let files = <[OsString; 3]>::try_from(files).map_err(|_| USAGE)?;
    Ok(Arguments { files, compared })
}

impl ComparedTip {
    /// Refuse values of another tip than the one in the file.
    fn check(&self, found: &TairaCheckpointSummaryV1) -> Result<()> {
        let differing = [
            ("height", self.height != found.height),
            ("block_hash", self.block_hash != *found.block_hash.as_ref()),
            ("context_id", self.context_id != *found.context_id.as_ref()),
        ]
        .into_iter()
        .filter_map(|(name, differs)| differs.then_some(name))
        .collect::<Vec<_>>();
        if differing.is_empty() {
            return Ok(());
        }
        Err(format!(
            "the checkpoint has another tip than the validators named: {}",
            differing.join(", ")
        )
        .into())
    }
}

/// The complete output for one loaded file, and the exit code. The caller only prints it.
///
/// What is proven follows from the file and the signed handoff alone. `compared` can refuse the
/// file and decides the exit code of an unproven tip, never the last line.
fn report(
    checkpoint: &[u8],
    handoff: &TairaMigrationPlanV1,
    found: &TairaCheckpointSummaryV1,
    compared: Option<&ComparedTip>,
) -> Result<(String, u8)> {
    if found.boundary != *handoff.boundary() {
        return Err("the checkpoint was read under another boundary than the signed one".into());
    }
    let proven = found
        .tip_proven_by(handoff.evidence())
        .map_err(|_| OTHER_SECOND_BLOCK)?;
    if let Some(tip) = compared {
        tip.check(found)?;
    }
    let (last_line, code) = match (proven, compared) {
        (true, _) => (PROVEN, 0),
        (false, Some(_)) => (COMPARE, 0),
        (false, None) => (COMPARE, COMPARISON_DECIDES),
    };
    let mut text = describe(checkpoint, found)?;
    writeln!(text, "{last_line}")?;
    Ok((text, code))
}

fn describe(checkpoint: &[u8], found: &TairaCheckpointSummaryV1) -> Result<String> {
    let boundary = &found.boundary;
    let mut text = String::new();
    for (name, value) in [
        ("network", hex::encode(boundary.network.as_bytes())),
        ("foundation_height", boundary.foundation_height.to_string()),
        (
            "foundation_block",
            hex::encode(boundary.foundation_block.as_ref()),
        ),
        ("last_archived", boundary.last_archived.to_string()),
        (
            "archived_block",
            hex::encode(boundary.archived_block.as_ref()),
        ),
        ("archived_result", hex::encode(boundary.archived_result)),
        (
            "current_block",
            hex::encode(boundary.current_block.as_ref()),
        ),
        ("current_result", hex::encode(boundary.current_result)),
        (
            "boundary_norito",
            hex::encode(norito::encode_canonical(boundary)?),
        ),
        ("height", found.height.to_string()),
        ("block_hash", hex::encode(found.block_hash.as_ref())),
        ("result_hash", hex::encode(found.result)),
        ("context_id", hex::encode(found.context_id.as_ref())),
        ("epoch", found.epoch.to_string()),
        ("epoch_last_height", found.epoch_last_height.to_string()),
        (
            "committee_fixed_by_boundary",
            found.committee_fixed_by_boundary.to_string(),
        ),
        (
            "holds_signed_second_block",
            found.second_current.is_some().to_string(),
        ),
        ("size", checkpoint.len().to_string()),
        ("sha256", hex::encode(Sha256::digest(checkpoint))),
    ] {
        writeln!(text, "{name}={value}")?;
    }
    for key in &found.committee {
        writeln!(text, "validator={key}")?;
    }
    Ok(text)
}

/// Everything that this program does before it prints.
fn run(given: impl Iterator<Item = OsString>) -> Result<(String, u8)> {
    let Arguments { files, compared } = arguments(given)?;
    let [checkpoint, request, certificate] = files;
    let checkpoint = read(Path::new(&checkpoint), MAX_FINALITY_CHECKPOINT_BYTES)?;
    let handoff = signed_handoff(
        &read(Path::new(&request), MAX_HANDOFF_BYTES)?,
        &read(Path::new(&certificate), MAX_HANDOFF_BYTES)?,
        &genesis_validators()?,
    )?;
    let found = TairaCheckpointSummaryV1::read(&checkpoint, handoff.boundary())?;
    report(&checkpoint, &handoff, &found, compared.as_ref())
}

fn main() -> Result<ExitCode> {
    let (text, code) = run(std::env::args_os().skip(1))?;
    print!("{text}");
    Ok(ExitCode::from(code))
}

#[cfg(test)]
#[path = "taira-checkpoint-check/tests.rs"]
mod tests;
