//! Detached, offline approval for a reviewed host release and one exact transition.
//! The input committee is selected only by the authenticated predecessor walk.
//! Neither the review nor its signatures confer execution or voting authority.
use super::{
    HISTORY_LIMIT, Hash, HashOf, Path, Reconciliation, Result, Signature, Source,
    TairaMigrationPlanV1, digest, read, reconcile,
};
use iroha_crypto::{Algorithm, PublicKey};
use iroha_data_model::{
    parameter::system::ConsensusMode,
    sumeragi_finality::{
        pq::TAIRA_NETWORK_ID_V1,
        taira_history::migration::{FOUNDATION_BLOCK, FOUNDATION_HEIGHT},
    },
};
use iroha_fs::PrivateDirectory;
use sha2::{Digest, Sha256};

#[path = "commission/authorization.rs"]
mod authorization;
pub(super) use authorization::review_boundary;
#[path = "commission/release.rs"]
mod release;

const APPROVAL: &[u8] = b"iroha:taira:commission-release-and-transition:v1\0";

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaCommissionSourceV1")]
struct Cut {
    network: [u8; 32],
    foundation_height: u64,
    foundation_block: [u8; 32],
    height: u64,
    block: [u8; 32],
    result: [u8; 32],
    consensus: [u8; 32],
    execution_world: [u8; 32],
    post_state: [u8; 32],
    snapshot_sha256: [u8; 32],
    npos_sha256: [u8; 32],
    history: [[u8; 32]; 4],
    committee: [PublicKey; 4],
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaCommissionReviewV1")]
struct Review {
    source: Cut,
    next_block: [u8; 32],
    next_result: [u8; 32],
    release_sha256: [u8; 32],
    reconciliation: Reconciliation,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::TairaCommissionAuthorizationV1")]
struct Approval {
    review: Review,
    signatures: [Signature; 4],
}

fn committee(keys: &[PublicKey; 4]) -> Result<()> {
    for (index, key) in keys.iter().enumerate() {
        if key.try_algorithm().ok() != Some(Algorithm::BlsNormal) || keys[..index].contains(key) {
            return Err("invalid Taira release approval roster".into());
        }
    }
    Ok(())
}

fn cut(source: &Source, snapshot_sha256: [u8; 32], npos: &[u8]) -> Result<Cut> {
    let a = &source.anchor;
    let schedule = &a.commitment().schedule;
    if a.network_id().as_bytes() != &TAIRA_NETWORK_ID_V1
        || a.genesis_hash() != a.network_id().into_genesis_hash()
        || a.height() <= FOUNDATION_HEIGHT
        || a.committee().len() != 4
        || schedule.current.mode != ConsensusMode::Npos
        || schedule
            .boundary
            .as_ref()
            .is_some_and(|b| b.next.mode != ConsensusMode::Npos)
        || snapshot_sha256 == [0; 32]
        || npos.is_empty()
    {
        return Err("expected the original NPoS chain and independently pinned donor".into());
    }
    let keys = std::array::from_fn(|i| a.committee()[i].validator.public_key().clone());
    committee(&keys)?;
    Ok(Cut {
        network: TAIRA_NETWORK_ID_V1,
        foundation_height: FOUNDATION_HEIGHT,
        foundation_block: FOUNDATION_BLOCK,
        height: a.height(),
        block: Hash::from(a.block_hash()).into(),
        result: a.result(),
        consensus: a.core_hash(),
        execution_world: a.world_state_root().0,
        post_state: a.post_state_root().into(),
        snapshot_sha256,
        npos_sha256: Sha256::digest(npos).into(),
        history: source.inventory.commitments(),
        committee: keys,
    })
}

fn verify(review: &Review, signatures: &[Signature; 4]) -> Result<()> {
    committee(&review.source.committee)?;
    let message = norito::encode_canonical_with_prefix(review, APPROVAL)?;
    for (key, sig) in review.source.committee.iter().zip(signatures) {
        sig.verify(key, &message)
            .map_err(|_| "release approval missing, invalid or out of order")?;
    }
    Ok(())
}

fn detached(path: &Path) -> Result<[Signature; 4]> {
    let dir = PrivateDirectory::open(path)?;
    if dir.entries(5)?.len() != 4 {
        return Err("expected exactly four detached approvals".into());
    }
    let mut signatures = Vec::new();
    for i in 0..4 {
        let bytes = dir.read(format!("{i}.sig"), 96)?;
        if bytes.len() != 96 {
            return Err("expected a canonical BLS-normal approval".into());
        }
        signatures.push(Signature::try_from_bytes(&bytes)?);
    }
    dir.revalidate()?;
    signatures
        .try_into()
        .map_err(|_| "missing detached approvals".into())
}

fn publish(path: &Path, files: &[(&str, &[u8])]) -> Result<()> {
    let parent = PrivateDirectory::open(path.parent().ok_or("missing private output parent")?)?;
    let dir = parent.publish_private_child(
        path.file_name().ok_or("invalid approval destination")?,
        files,
    )?;
    let opened = PrivateDirectory::open(path)?;
    if opened.identity()? != dir.identity()?
        || opened.entries(files.len() + 1)?.len() != files.len()
    {
        return Err("approval directory changed".into());
    }
    for (name, expected) in files {
        let data = opened.read(name, expected.len())?;
        if data.as_slice() != *expected {
            return Err("approval readback mismatch".into());
        }
    }
    opened.revalidate()?;
    parent.revalidate()?;
    Ok(())
}

fn verify_target(
    local: &Path,
    review: &Review,
    release: &[u8],
    next_committee: &[PublicKey],
) -> Result<()> {
    use super::producer::native::reconstruct::{parts, verify_transition};
    use iroha_core::state::{AllocationBudget, taira_successor::cold};
    let raw = read(&local.join("target.snapshot"), 1 << 30)?;
    if <[u8; 32]>::from(Sha256::digest(&raw)) != review.reconciliation.target_snapshot {
        return Err("target snapshot changed during review".into());
    }
    let result = cold::inspect(
        &raw,
        review
            .source
            .height
            .checked_add(1)
            .ok_or("invalid height")?,
        review.next_block,
        &AllocationBudget::new(4usize << 30),
    )
    .map_err(|_| "candidate cold restore refused")?;
    if !result.keyed {
        return Err("candidate lost keyed State".into());
    }
    let parse = |code: u32| format!("missing or invalid target runtime record ({code})");
    let state = parts(std::str::from_utf8(&raw)?).map_err(parse)?;
    let world = parts(state.get("world").ok_or("missing target World")?).map_err(parse)?;
    {
        let source = read(&local.join("source.snapshot"), 1 << 30)?;
        if <[u8; 32]>::from(Sha256::digest(&source)) != review.source.snapshot_sha256 {
            return Err("source snapshot changed during lineage review".into());
        }
        let request = authorization::runtime(
            &review.source,
            std::str::from_utf8(&source)?,
            next_committee,
            release,
            local,
        )?;
        let approvals = read(&local.join("author-approvals.json"), 4 << 20)?;
        verify_transition(
            std::str::from_utf8(&source)?,
            state.get("sccp").ok_or("missing target SCCP history")?,
            &world,
            review.source.height,
            &request,
            std::str::from_utf8(&approvals)?,
            next_committee,
            &PrivateDirectory::open(local)?,
        )
        .map_err(parse)?;
    }
    let selection = parts(
        world
            .get("runtime_selection")
            .ok_or("missing runtime selection")?,
    )
    .map_err(parse)?;
    let definitions = parts(
        world
            .get("runtime_definitions")
            .ok_or("missing runtime definitions")?,
    )
    .map_err(parse)?;
    release::check_target(
        release,
        selection.get("blocks").ok_or("missing active selection")?,
        definitions
            .get("blocks")
            .ok_or("missing published definitions")?,
    )
}

pub(super) fn accepts(action: &str, count: usize) -> bool {
    matches!(
        (action, count),
        ("commission-source", 1)
            | ("commission-runtime-request", 3)
            | ("commission-runtime-assemble", 4)
            | ("commission-author-request", 2)
            | ("commission-author-verify", 3)
            | ("commission-request", 5)
            | ("commission-approve", 6)
    )
}

pub(super) fn run(source: &Source, action: &str, args: &[String], output: &Path) -> Result<()> {
    let npos = source.consensus.projection_bytes()?;
    let pinned = digest(args.first().ok_or("missing source pin")?)?;
    let donor = cut(source, pinned, &npos)?;
    let encoded = norito::encode_canonical(&donor)?;
    let height = donor.height;
    if action == "commission-source" {
        publish(
            output,
            &[
                ("source-review.norito", &encoded),
                ("pre-execution-npos.norito", &npos),
            ],
        )?;
        println!(
            "reviewed_source={height} sha256={} authorized=false",
            hex::encode(Sha256::digest(&encoded))
        );
        return Ok(());
    }
    if matches!(
        action,
        "commission-runtime-request"
            | "commission-runtime-assemble"
            | "commission-author-request"
            | "commission-author-verify"
    ) {
        return authorization::run(source, &donor, action, args, output);
    }
    let [_, local, release_path, block, execution, rest @ ..] = args else {
        return Err("missing review inputs".into());
    };
    let local = Path::new(local);
    let package = PrivateDirectory::open(Path::new(release_path))?;
    let executable = release::prepare(&package)?;
    let release_sha256 = Sha256::digest(&executable).into();
    if read(&local.join("pre-execution-npos.norito"), HISTORY_LIMIT)? != npos {
        return Err("approval NPoS projection differs from archive".into());
    }
    let reconciliation = reconcile(local, &source.inventory, &source.consensus)?;
    if reconciliation.source_snapshot != pinned {
        return Err("reviewed snapshot differs from pinned source".into());
    }
    let review = Review {
        source: donor,
        next_block: digest(block)?,
        next_result: digest(execution)?,
        release_sha256,
        reconciliation,
    };
    let next = HashOf::from_untyped_unchecked(
        Hash::from_marked_bytes(review.next_block).ok_or("invalid successor hash")?,
    );
    if review.next_result == [0; 32]
        || review.next_block == review.source.block
        || review.reconciliation.source_snapshot == review.reconciliation.target_snapshot
        || [
            review.reconciliation.published_source,
            review.reconciliation.published_target,
        ]
        .contains(&[0; 32])
    {
        return Err("incomplete transition, cannot request approval".into());
    }
    let next_committee = authorization::next(source)?;
    verify_target(local, &review, &executable, &next_committee)?;
    let message = norito::encode_canonical_with_prefix(&review, APPROVAL)?;
    match (action, rest) {
        ("commission-request", []) => {
            publish(
                output,
                &[
                    ("source-review.norito", &encoded),
                    ("release-candidate.norito", &executable),
                    ("commission-request.bin", &message),
                ],
            )?;
            println!(
                "approval_request={height} sha256={} authorized=false",
                hex::encode(Sha256::digest(&message))
            );
        }
        ("commission-approve", [signatures]) => {
            let signatures = detached(Path::new(signatures))?;
            verify(&review, &signatures)?;
            release::recheck(&package, &executable)?;
            let authorization = norito::encode_canonical(&Approval { review, signatures })?;
            let restored: Approval = norito::decode_canonical(&authorization)?;
            if norito::encode_canonical_with_prefix(&restored.review, APPROVAL)? != message {
                return Err("authorization changed on readback".into());
            }
            verify(&restored.review, &restored.signatures)?;
            let evidence = restored
                .review
                .reconciliation
                .bind(Sha256::digest(&authorization).into(), release_sha256);
            let plan = TairaMigrationPlanV1::prepare(
                &source.anchor,
                next,
                restored.review.next_result,
                evidence,
            )?;
            let evidence = norito::encode_canonical(&evidence)?;
            let migration_request = plan.signing_bytes()?;
            publish(
                output,
                &[
                    ("authorization.norito", &authorization),
                    ("release.norito", &executable),
                    ("taira-migration-evidence.norito", &evidence),
                    ("migration-request.bin", &migration_request),
                ],
            )?;
            println!("review_approvals=4 source={height} migration_certified=false");
        }
        _ => return Err("unexpected commissioning arguments".into()),
    }
    Ok(())
}

#[cfg(test)]
#[path = "commission/tests.rs"]
mod tests;
