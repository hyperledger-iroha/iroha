//! One-time, offline export of original Taira BLS finality proofs for adoption.
//!
//! `taira-proof-export NEW_DIRECTORY SOURCE FIRST LAST [SOURCE FIRST LAST ...]`
//! reads canonical `{height}.norito` files. Ranges are explicit so a partial cache
//! cannot masquerade as contiguous history. The output is untrusted. The current
//! verifier must still authenticate genesis, linkage, votes and availability
//! before using any result. Never use this program to change a ledger or snapshot.
//! Remove this predecessor decoder after adoption.

use std::{
    error::Error as StdError,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use iroha_crypto::Hash;
use iroha_data_model::{
    block::{CommitCertificate, MAX_PROPOSAL_PREFIX_BYTES, SignedBlock, parse_proposal_prefix},
    sumeragi_finality::{
        CertifiedResultScope, CertifiedResultV1, MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof,
    },
};
use iroha_sumeragi::{
    message::{Qc, VoteKind},
    types::{AggregateSignature, Bitmap, EpochId, Hash32},
};
use norito::{
    NoritoSchema,
    core::{self as codec, Encoder, SerializePayload},
};

type Result<T> = std::result::Result<T, Box<dyn StdError>>;
const MAX_PROOF: usize = 2 * MAX_FINALITY_BLOCK_BYTES;
const NETWORK: &str = "4978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d91";

#[derive(norito::Encode, norito::Decode)]
#[norito(decode_fields)]
struct FixedAggregate([u8; 96]);

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_sumeragi::Qc")]
#[norito(decode_fields, decode_from_slice)]
struct PredecessorCommit {
    kind: VoteKind,
    instance: Hash32,
    epoch: EpochId,
    height: u64,
    view: u64,
    block_hash: Hash32,
    result: Hash32,
    signers: Bitmap,
    agg_sig: FixedAggregate,
}

fn convert_qc(bytes: &[u8], height: u64, result: Hash32) -> Result<Vec<u8>> {
    let source: PredecessorCommit =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))?;
    if source.kind != VoteKind::Commit || source.height != height || source.result != result {
        return Err("wrong BLS commit phase, height or execution result".into());
    }
    let qc = Qc {
        kind: source.kind,
        instance: source.instance,
        epoch: source.epoch,
        height: source.height,
        view: source.view,
        block_hash: source.block_hash,
        result: source.result,
        signers: source.signers,
        agg_sig: AggregateSignature(source.agg_sig.0),
    };
    let target = norito::encode_canonical(&qc)?;
    if target == bytes {
        return Err("conversion did not change the fixed-width aggregate encoding".into());
    }
    Ok(target)
}

// The first three length-prefixed fields are original bytes, including all
// historical payload and result layouts. Only the last field is replaced.
struct Frame<'a> {
    original: &'a [u8],
    certificate: Option<CommitCertificate>,
}

impl NoritoSchema for Frame<'_> {
    fn nominal_name() -> String {
        SignedBlock::nominal_name()
    }
    fn frame_name() -> String {
        SignedBlock::frame_name()
    }
}

impl SerializePayload for Frame<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> std::result::Result<(), norito::Error> {
        writer.write_all(self.original)?;
        codec::write_len_prefixed(writer, &self.certificate)
    }
}

fn field(bytes: &[u8]) -> Result<(&[u8], &[u8])> {
    let (len, skip) =
        codec::inspect_raw_len_from_slice_with_flags(bytes, codec::default_encode_flags())?;
    let body = bytes.get(skip..).ok_or("truncated field length")?;
    Ok(body.split_at_checked(len).ok_or("truncated block field")?)
}

fn split_block(wire: &[u8]) -> Result<(&[u8], CommitCertificate)> {
    if wire.len() > MAX_FINALITY_BLOCK_BYTES {
        return Err("oversized block".into());
    }
    let framed = wire.get(1..).ok_or("missing block wire version")?;
    // Verify archive checksum and validate the four exact field extents.
    codec::from_bytes_view(framed)?;
    let payload = framed.get(codec::Header::SIZE..).ok_or("short archive")?;
    let mut remaining = payload;
    for _ in 0..3 {
        (_, remaining) = field(remaining)?;
    }
    let original = &payload[..payload.len() - remaining.len()];
    let (certificate, tail) = field(remaining)?;
    if !tail.is_empty() {
        return Err("trailing signed block fields".into());
    }
    let flags = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
    let (cert, used) = codec::decode_field_canonical::<Option<CommitCertificate>>(certificate)?;
    if used != certificate.len() {
        return Err("trailing certificate data".into());
    }
    drop(flags);
    Ok((original, cert.ok_or("missing certificate")?))
}

fn split(wire: &[u8]) -> Result<(&[u8], CommitCertificate)> {
    let result = split_block(wire);
    codec::reset_decode_state();
    result
}

fn project(
    version: &[u8],
    original: &[u8],
    certificate: Option<CommitCertificate>,
) -> Result<Vec<u8>> {
    Ok(norito::encode_canonical_with_prefix(
        &Frame {
            original,
            certificate,
        },
        version,
    )?)
}

fn convert(bytes: &[u8], height: u64) -> Result<Vec<u8>> {
    if bytes.len() > MAX_PROOF || height == 0 {
        return Err("invalid proof size or height".into());
    }
    let mut proof: SumeragiFinalityProof =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))?;
    let wire = &proof.block_wire;
    let head = parse_proposal_prefix(
        &wire[..wire.len().min(MAX_PROPOSAL_PREFIX_BYTES)],
        wire.len(),
    )?
    .ok_or("incomplete block prefix")?;
    if head.header() != &proof.block_header || height != proof.height() {
        return Err("proof header or file height mismatch".into());
    }
    let (prefix, cert) = split(wire)?;
    let version = &wire[..1];
    let result =
        CertifiedResultV1::decode(cert.result_preimage(), CertifiedResultScope::TairaGlobal)?;
    if result.header().height() != height || hex::encode(result.header().network_id()) != NETWORK {
        return Err("foreign Taira result or height".into());
    }
    let execution = project(version, prefix, None)?;
    if Hash::new(&execution) != result.commitment().execution.executed_block_wire_hash {
        return Err("original execution projection disagrees with certified result".into());
    }
    if height == 1 {
        if !cert.commit_qc().is_empty()
            || !cert.availability().is_empty()
            || !cert.consensus_header().is_empty()
            || project(version, prefix, Some(cert))? != *wire
        {
            return Err("genesis requires an unmodified result-only certificate".into());
        }
        return Ok(bytes.to_vec());
    }
    let qc = convert_qc(cert.commit_qc(), height, result.result()?)?;
    let replacement = CommitCertificate::from_untrusted_parts(
        cert.consensus_header().to_vec(),
        qc,
        cert.result_preimage().to_vec(),
        cert.availability().to_vec(),
    );
    let updated = project(version, prefix, Some(replacement.clone()))?;
    let (retained, observed) = split(&updated)?;
    if prefix != retained
        || observed != replacement
        || project(&updated[..1], retained, None)? != execution
    {
        return Err("converted block changed protected fields or execution projection".into());
    }
    proof.block_wire = updated;
    let exported = norito::encode_canonical(&proof)?;
    if exported.len() > MAX_PROOF {
        return Err("export exceeds proof size limit".into());
    }
    Ok(exported)
}

struct Range {
    source: PathBuf,
    first: u64,
    last: u64,
}

fn read_proof(source: &Path) -> Result<Vec<u8>> {
    let meta = source.symlink_metadata()?;
    if !meta.is_file() || meta.len() > MAX_PROOF as u64 {
        return Err("input must be a bounded regular file".into());
    }
    let mut bytes = Vec::new();
    File::open(source)?
        .take(MAX_PROOF as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PROOF || bytes.len() as u64 != meta.len() {
        return Err("oversized or changing proof".into());
    }
    Ok(bytes)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)?;
    Ok(())
}

fn export(out: &Path, ranges: &[Range]) -> Result<()> {
    if ranges.is_empty() {
        return Err("at least one source range is required".into());
    }
    let parent = out
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()?;
    let mut previous = 0;
    for range in ranges {
        if range.first <= previous
            || range.last < range.first
            || !range.source.is_dir()
            || parent.starts_with(range.source.canonicalize()?)
        {
            return Err(
                "use ordered, nonoverlapping positive ranges and a separate destination".into(),
            );
        }
        previous = range.last;
    }
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(out)?;
    let marker = out.join("INCOMPLETE");
    write_new(&marker, b"Unverified partial proof export\n")?;
    for range in ranges {
        for height in range.first..=range.last {
            let name = format!("{height}.norito");
            let bytes =
                read_proof(&range.source.join(&name)).map_err(|e| format!("H{height}: {e}"))?;
            let exported = convert(&bytes, height).map_err(|e| format!("H{height}: {e}"))?;
            write_new(&out.join(name), &exported)?;
        }
        println!(
            "Exported untrusted proofs H{}..=H{}",
            range.first, range.last
        );
    }
    fs::remove_file(marker)?;
    Ok(())
}

fn main() -> Result<()> {
    let usage = "usage: taira-proof-export NEW_DIRECTORY SOURCE FIRST LAST [SOURCE FIRST LAST ...]";
    let mut args = std::env::args_os().skip(1);
    let out = PathBuf::from(args.next().ok_or(usage)?);
    let mut ranges = Vec::new();
    while let Some(source) = args.next() {
        let mut next =
            || -> Result<u64> { Ok(args.next().ok_or(usage)?.to_str().ok_or(usage)?.parse()?) };
        ranges.push(Range {
            source: source.into(),
            first: next()?,
            last: next()?,
        });
    }
    export(&out, &ranges)
}

#[cfg(test)]
#[path = "taira-proof-export/tests.rs"]
mod tests;
