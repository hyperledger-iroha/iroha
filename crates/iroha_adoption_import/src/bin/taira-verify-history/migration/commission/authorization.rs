//! Detached, private review. These actions never install a runtime, schedule a
//! Parliament motion, publish a contract, or manufacture a migration vote.
use super::{
    CHOICES_FILE, CUT_LIMIT, Chain, Cut, OLD_SNAPSHOT_LIMIT, Path, PrivateDirectory, Programs,
    RECEIPT, Result, Sha256, Source, archived, consent, decode_cut, detached, disposition,
    evidence::Evidence, own_program, page_head, publish, read, release,
};
use crate::migration::{HISTORY_LIMIT, producer::native::reconstruct};
use iroha_adoption_import::taira_cut::{
    OriginalAddresses, SignedChoices,
    replaced::{Earlier, Link},
    requests::{RuntimeCertificate, RuntimeRequest},
};
use iroha_core::runtime::lifecycle_activation::taira_migration::{Request, SourceCut};
use iroha_crypto::PublicKey;
use sha2::Digest;

/// No signed choices are longer. [`SignedChoices::open`] checks it again.
const CHOICES_LIMIT: usize = 16 << 20;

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

// The reviewed cut already fixes the snapshot digest. See `super::reviewed`.
pub(super) fn checked_source(local: &Path, donor: &Cut) -> Result<Vec<u8>> {
    let source = read(&local.join("source.snapshot"), OLD_SNAPSHOT_LIMIT)?;
    if <[u8; 32]>::from(Sha256::digest(&source)) != donor.snapshot_sha256 {
        return Err("authorization source readback differs".into());
    }
    Ok(source)
}

/// The cut that the authorization names, from this seat's own authenticated archive.
pub(super) fn source_cut(donor: &Cut) -> SourceCut {
    SourceCut {
        height: donor.height,
        block: donor.block,
        snapshot_sha256: donor.snapshot_sha256,
    }
}

/// Derive operation 1 from the State at A. Its accounts are read in the form of their network.
///
/// `first` are the programs of the first choices for this A, see [`Chain::first`]. The request
/// binds the exact bytes of the evidence about them, which prevents a replacement between
/// solicitation, assembly and admission. [`Chain::open`] and [`Earlier`] checked that the
/// evidence names these programs.
pub(super) fn runtime(
    donor: &Cut,
    source: &str,
    committee: &[PublicKey],
    first: Programs<'_>,
    _addresses: &OriginalAddresses,
) -> Result<Request> {
    if <[u8; 32]>::from(Sha256::digest(source.as_bytes())) != donor.snapshot_sha256
        || committee != donor.committee.as_slice()
    {
        return Err("runtime source, electorate or NPoS projection differs".into());
    }
    let (draft, root, definitions) = reconstruct::runtime_draft(source, donor.height, committee)
        .map_err(|c| format!("runtime reconstruction refused ({c})"))?;
    release::check_target(first.descriptor, &root, &definitions)?;
    let request = Request::for_cut(
        &draft,
        committee,
        source_cut(donor),
        release::runtime_digest(first.descriptor)?,
        Sha256::digest(first.descriptor).into(),
        Sha256::digest(first.evidence).into(),
    )?;
    if request.source() != source_cut(donor) {
        return Err("runtime authorization names another cut than the archive".into());
    }
    Ok(request)
}

/// Operations 1 and 3 can be made again for the same A until the first choices exist (ruling
/// 58). The choices name operation 1, and later choices keep both operations, so nobody needs a
/// new request after them.
///
/// This program knows only the files of this folder. Whether the validator signed choices that
/// never came here, only the records of the signing script say.
pub(super) fn before_any_choices(local: &Path, donor: &Cut) -> Result<()> {
    let earlier = Earlier::read(&PrivateDirectory::open(local)?)?;
    let path = local.join(CHOICES_FILE);
    let absent = std::fs::symlink_metadata(&path)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
    let present = (!absent)
        .then(|| -> Result<_> { Ok(SignedChoices::open(&read(&path, CHOICES_LIMIT)?)?) })
        .transpose()
        .map_err(|error| format!("LOCAL/{CHOICES_FILE}: {error}"))?;
    let found = earlier.links().iter().map(Link::signed).chain(&present);
    let mut exist = false;
    for signed in found {
        let (own, asked) = (&signed.choices().source, donor);
        if (own.height, own.block) != (asked.height, asked.block) {
            return Err(format!(
                "LOCAL holds signed choices for another last old block, in {CHOICES_FILE} or in \
                 the folder replaced: height {} hash {}. This cut ends with height {} hash {}. A \
                 new last old block gets a new LOCAL",
                own.height,
                hex::encode(own.block),
                asked.height,
                hex::encode(asked.block)
            )
            .into());
        }
        exist = true;
    }
    if exist {
        return Err(
            "the first choices for this last old block are signed already. Operations 1 and 3 \
             never change after them, so keep their signed files"
                .into(),
        );
    }
    Ok(())
}

/// The page beside the request for operation 1: [`page_head`], the lines of the seat signer, and
/// what people state about the tests.
pub(super) fn explain(statement: &[String], request: [u8; 32], evidence: &Evidence) -> String {
    let mut lines = vec![page_head("runtime", request)];
    lines.extend_from_slice(statement);
    lines.extend([
        String::new(),
        format!("Request SHA-256     {}", hex::encode(request)),
        String::new(),
    ]);
    lines.extend(evidence.lines());
    lines.join("\n") + "\n"
}

pub(super) fn run(
    source: &Source,
    donor: &Cut,
    action: &str,
    args: &[String],
    output: &Path,
    addresses: &OriginalAddresses,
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
            release::check_action(action, &release, own_program()?)?;
            before_any_choices(local, donor)?;
            let chain = Chain::open(local, &release)?;
            let request = runtime(donor, raw, &next(source)?, chain.own(), addresses)?;
            let frame = request.signing_bytes()?;
            let digest: [u8; 32] = Sha256::digest(&frame).into();
            let hash = hex::encode(digest);
            // The seat signer reads the request with this type. It must fit before anyone signs.
            let shown = RuntimeRequest::from_signing_bytes(&frame)?;
            if shown.committee() != &donor.committee {
                return Err("the runtime request reads back with another committee".into());
            }
            release::recheck(&package, &release)?;
            if let [_, signatures] = rest {
                let receipt = request.assemble(detached(Path::new(signatures))?)?;
                request.verify_stored(&receipt)?;
                // The fixed vectors and the programs in other languages use this second layout.
                if RuntimeCertificate::open(&receipt)?.request() != &shown {
                    return Err("the runtime certificate reads back with another request".into());
                }
                publish(output, &[(RECEIPT, &receipt)])?;
                println!("runtime_receipt=4 request_sha256={hash} migration_certified=false");
            } else {
                let text = explain(&shown.lines(), digest, &chain.stated);
                publish(
                    output,
                    &[
                        ("runtime-signing.bin", &frame),
                        ("runtime-signing.txt", text.as_bytes()),
                        ("release-candidate.norito", &release),
                    ],
                )?;
                print!("{text}");
                println!("runtime_request_sha256={hash} authorized=false");
            }
        }
        ("commission-consent-request", [package, tail @ ..])
        | ("commission-consent-assemble", [package, tail @ ..])
        | ("commission-consent-review", [package, tail @ ..])
        | ("commission-dispositions", [package, tail @ ..]) => {
            let package = PrivateDirectory::open(Path::new(package))?;
            let release = release::prepare(&package)?;
            release::check_action(action, &release, own_program()?)?;
            if matches!(
                action,
                "commission-consent-request" | "commission-consent-assemble"
            ) {
                before_any_choices(local, donor)?;
            }
            let contracts = consent::contracts(raw)?;
            let supplied = consent::supplied(local)?;
            let record = local.join(consent::RECORD);
            let local = consent::Local {
                donor,
                release: &release,
                contracts: &contracts,
                supplied: &supplied,
            };
            release::recheck(&package, &release)?;
            match (action, tail) {
                ("commission-consent-request", limits) => {
                    consent::request(&local, consent::Window::parse(limits, &contracts)?, output)?;
                }
                ("commission-consent-assemble", [limits @ .., signatures]) => {
                    let window = consent::Window::parse(limits, &contracts)?;
                    consent::assemble(&local, window, Path::new(signatures), output)?;
                }
                ("commission-consent-review", [consents]) => {
                    let rows = archived::rows(raw, donor.height).map(|rows| rows.list);
                    consent::review(&local, Path::new(consents), &rows, output)?;
                }
                ("commission-dispositions", []) => {
                    let consents = read(&record, consent::RECORD_LIMIT)?;
                    let local = disposition::Local {
                        consent: local,
                        source: raw,
                    };
                    let archived = archived::rows(raw, donor.height)?.triggers();
                    disposition::write(&local, &consents, &archived, output)?;
                }
                _ => return Err("unexpected consent arguments".into()),
            }
        }
        _ => return Err("unexpected authorization action".into()),
    }
    Ok(())
}

/// A diagnostic replay of four stores is intentionally separate from the
/// release request. It reads the exact output of an authenticated archive walk,
/// including the identities of the elected committee. The operator takes the pin from
/// their own `commission-source` run. This report approves nothing: every
/// authorization command repeats the archive walk instead of trusting this input.
pub(in crate::migration) fn review_boundary(
    path: &Path,
    review: &str,
    pin: &str,
) -> std::result::Result<String, u32> {
    if review.is_empty() || review.len() > 2 * CUT_LIMIT {
        return Err(1350);
    }
    let encoded = hex::decode(review).map_err(|_| 1350u32)?;
    if hex::encode(&encoded) != review || hex::encode(Sha256::digest(&encoded)) != pin {
        return Err(1350);
    }
    let cut = decode_cut(&encoded).map_err(|_| 1351u32)?;
    let donor = read(path, OLD_SNAPSHOT_LIMIT).map_err(|_| 1352u32)?;
    if <[u8; 32]>::from(Sha256::digest(&donor)) != cut.snapshot_sha256 {
        return Err(1353);
    }
    // The operator keeps the signed genesis beside the pinned donor.
    let local = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let inputs = PrivateDirectory::open(local).map_err(|_| 1313u32)?;
    crate::migration::producer::native::authenticated_origin(&inputs).map_err(|_| 1313u32)?;
    reconstruct::review_cut(
        std::str::from_utf8(&donor).map_err(|_| 1354u32)?,
        cut.height,
        &cut.committee,
        cut.snapshot_sha256,
    )
}

#[test]
fn the_page_for_operation_1_shows_what_did_not_run() {
    let release = release::example(0x1a, 2, 5);
    let evidence = super::evidence::example(&release);
    let evidence = Evidence::open(&evidence, &release).unwrap();
    let statement = ["Runtime rules at A+1", "second line"].map(str::to_owned);
    let text = explain(&statement, [77; 32], &evidence);
    let request = hex::encode([77; 32]);
    let head = format!(
        "{}\nRuntime rules at A+1\nsecond line\n\nRequest SHA-256     {request}\n\nStated by the \
         people who tested this release, not checked by this program\n  not-run ",
        page_head("runtime", [77; 32])
    );
    assert!(text.starts_with(&head), "{text}");
    assert!(text.ends_with(&(evidence.lines().join("\n") + "\n")));
    assert_eq!(
        page_head("runtime", [77; 32]),
        format!(
            "taira-page:v1 purpose=runtime \
             network=4978d0bd15fc32b834672b27bbd8a03653b1df060a1eee7e9374d29af3886d91 \
             request={request}"
        )
    );
}

#[test]
fn review_rejects_unpinned_committee_before_opening_a_donor() {
    let pin = "11".repeat(32);
    for raw in [
        String::new(),
        "00".repeat(1047),
        "FF".repeat(1047),
        "x".repeat(2094),
        "00".repeat(CUT_LIMIT + 1),
    ] {
        let path = Path::new("not-a-donor");
        assert_eq!(review_boundary(path, &raw, &pin), Err(1350));
    }
    // A matching pin alone does not make malformed bytes a reviewed cut.
    let raw = "00".repeat(1047);
    let own = hex::encode(Sha256::digest([0; 1047]));
    assert_eq!(
        review_boundary(Path::new("not-a-donor"), &raw, &own),
        Err(1351)
    );
}
