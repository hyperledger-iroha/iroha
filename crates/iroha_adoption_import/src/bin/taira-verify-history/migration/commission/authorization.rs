//! Detached, private review. These actions never install a runtime, schedule a
//! Parliament motion, publish a contract, or manufacture a migration vote.
use super::{
    Cut, Path, PrivateDirectory, Result, Sha256, Source, detached, publish, read, release,
};
use crate::migration::{
    HISTORY_LIMIT, file_digest,
    producer::native::{authenticated_origin, reconstruct},
};
use iroha_core::runtime::lifecycle_activation::taira_migration::Request;
use iroha_crypto::PublicKey;
use sha2::Digest;

const SOURCE: &str = "a89a9c8e4c06f67320e0383ff6514eb04c13f3f398c524d8fa57590fcf16e1b2";
const BLOCK: &str = "9cd4b5d8542d334a7e90e5db565ad9fa09397f457fbd4dfd60d3b29113dcccbb";

pub(super) fn next(source: &Source) -> Result<Vec<PublicKey>> {
    Ok(source
        .consensus
        .next()?
        .epoch
        .committee
        .iter()
        .map(|seat| seat.validator.public_key().clone())
        .collect())
}

fn checked_source(local: &Path, donor: &Cut) -> Result<Vec<u8>> {
    if donor.height != 22_483
        || hex::encode(donor.block) != BLOCK
        || hex::encode(donor.snapshot_sha256) != SOURCE
    {
        return Err("unreviewed authorization boundary".into());
    }
    let source = read(&local.join("source.snapshot"), 1 << 30)?;
    if <[u8; 32]>::from(Sha256::digest(&source)) != donor.snapshot_sha256 {
        return Err("authorization source readback differs".into());
    }
    Ok(source)
}

pub(super) fn runtime(
    donor: &Cut,
    source: &str,
    committee: &[PublicKey],
    release: &[u8],
    local: &Path,
) -> Result<Request> {
    if donor.height != 22_483
        || hex::encode(donor.block) != BLOCK
        || hex::encode(donor.snapshot_sha256) != SOURCE
        || <[u8; 32]>::from(Sha256::digest(source.as_bytes())) != donor.snapshot_sha256
        || committee != donor.committee.as_slice()
    {
        return Err("runtime source, electorate or NPoS projection differs".into());
    }
    let (draft, root, definitions) = reconstruct::runtime_draft(source, donor.height, committee)
        .map_err(|c| format!("runtime reconstruction refused ({c})"))?;
    release::check_target(release, &root, &definitions)?;
    // Qualification is reviewed by each ratifier. Binding the exact evidence
    // bytes prevents replacement between solicitation, assembly and admission.
    let qualification = file_digest(&local.join("runtime-qualification.evidence"), 64 << 20)?;
    Ok(Request::prepare(
        &draft,
        committee,
        release::runtime_digest(release)?,
        Sha256::digest(release).into(),
        qualification,
    )?)
}

pub(super) fn run(
    source: &Source,
    donor: &Cut,
    action: &str,
    args: &[String],
    output: &Path,
) -> Result<()> {
    let [_, local, rest @ ..] = args else {
        return Err("missing private donor".into());
    };
    let local = Path::new(local);
    let bytes = checked_source(local, donor)?;
    let raw = std::str::from_utf8(&bytes)?;
    let npos = source.consensus.projection_bytes()?;
    if read(&local.join("pre-execution-npos.norito"), HISTORY_LIMIT)? != npos
        || <[u8; 32]>::from(Sha256::digest(&npos)) != donor.npos_sha256
    {
        return Err("changed NPoS projection".into());
    }
    match (action, rest) {
        ("commission-runtime-request", [_]) | ("commission-runtime-assemble", [_, _]) => {
            let package = PrivateDirectory::open(Path::new(&rest[0]))?;
            let release = release::prepare(&package)?;
            let request = runtime(donor, raw, &next(source)?, &release, local)?;
            let frame = request.signing_bytes()?;
            let hash = hex::encode(Sha256::digest(&frame));
            release::recheck(&package, &release)?;
            if let [_, signatures] = rest {
                let receipt = request.assemble(detached(Path::new(signatures))?)?;
                request.verify_stored(&receipt)?;
                publish(output, &[("runtime-certificate.norito", &receipt)])?;
                println!("runtime_receipt=4 request_sha256={hash} migration_certified=false");
            } else {
                publish(
                    output,
                    &[
                        ("runtime-signing.bin", &frame),
                        ("release-candidate.norito", &release),
                    ],
                )?;
                println!("runtime_request_sha256={hash} authorized=false");
            }
        }
        ("commission-author-request", []) | ("commission-author-verify", [_]) => {
            let approvals = rest
                .first()
                .map(|f| read(Path::new(f), 4 << 20))
                .transpose()?;
            let supplied = approvals.as_deref().map(std::str::from_utf8).transpose()?;
            let inputs = PrivateDirectory::open(local)?;
            let origin = authenticated_origin(&inputs)?;
            let result = reconstruct::author_review(raw, supplied, None, origin.authority())
                .map_err(|c| format!("contract author review refused ({c})"))?;
            let file = if supplied.is_some() {
                "author-review.json"
            } else {
                "author-requests.json"
            };
            publish(output, &[(file, result.as_bytes())])?;
            println!(
                "author_review_sha256={} verified={} installed=false",
                hex::encode(Sha256::digest(result.as_bytes())),
                supplied.is_some()
            );
        }
        _ => return Err("unexpected authorization action".into()),
    }
    Ok(())
}

/// A diagnostic replay of four stores is intentionally separate from the
/// release request. Its sole public input is the exact output of the pinned
/// 22,483 archive walk, including the identities of the elected committee.
pub(in crate::migration) fn review_boundary(
    path: &Path,
    review: &str,
) -> std::result::Result<String, u32> {
    const ARCHIVE: &str = "4d1763030c9a8732e009f64835dd3e07bf77c8d1f6cbb81448112c36ec911333";
    const BYTES: usize = 197_425_885;
    if review.len() != 2 * 1047 {
        return Err(1350);
    }
    let encoded = hex::decode(review).map_err(|_| 1350u32)?;
    if hex::encode(&encoded) != review || hex::encode(Sha256::digest(&encoded)) != ARCHIVE {
        return Err(1350);
    }
    let cut: Cut = norito::decode_canonical_with_limits(
        &encoded,
        norito::canonical_decode_limits(encoded.len()),
    )
    .map_err(|_| 1351u32)?;
    if norito::encode_canonical(&cut).map_err(|_| 1351u32)? != encoded
        || cut.height != 22_483
        || cut.network != super::TAIRA_NETWORK_ID_V1
        || hex::encode(cut.snapshot_sha256) != SOURCE
        || hex::encode(cut.block) != BLOCK
    {
        return Err(1351);
    }
    super::committee(&cut.committee).map_err(|_| 1351u32)?;
    let donor = read(path, BYTES).map_err(|_| 1352u32)?;
    if donor.len() != BYTES || <[u8; 32]>::from(Sha256::digest(&donor)) != cut.snapshot_sha256 {
        return Err(1353);
    }
    // The authenticated proof lives beside the donor in the operator's LOCAL.
    let local = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let inputs = PrivateDirectory::open(local).map_err(|_| 1313u32)?;
    let origin = authenticated_origin(&inputs).map_err(|_| 1313u32)?;
    reconstruct::review_cut(
        std::str::from_utf8(&donor).map_err(|_| 1354u32)?,
        cut.height,
        &cut.committee,
        cut.snapshot_sha256,
        origin.authority(),
    )
}

#[test]
fn review_rejects_unpinned_committee_before_opening_a_donor() {
    for raw in [
        String::new(),
        "00".repeat(1047),
        "FF".repeat(1047),
        "x".repeat(2094),
    ] {
        assert_eq!(review_boundary(Path::new("not-a-donor"), &raw), Err(1350));
    }
}
