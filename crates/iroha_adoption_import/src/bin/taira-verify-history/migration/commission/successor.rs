//! Approval of a later validator release on the adopted network.
//!
//! The first release needed the migration objects. A later one needs none of them: no
//! source archive, runtime authorization, contract table or migration certificate. It
//! names the complete approval of the release that runs now, so every release leads back
//! to the first one and to the original chain.
//!
//! A release with the same rules only needs this approval. New rules also need an ordinary
//! on-chain change: governance schedules it, each running validator attests its support,
//! and the chain activates it. This review binds the exact change. It cannot schedule,
//! attest or activate anything. The new executable must run the present rules as well,
//! because it starts before the change takes effect.
//!
//! The roster is the four validators of the running release. After the voting change the
//! consensus keys differ. A release after that point needs a roster from the certified
//! chain, which this review does not read.
use super::{
    CHOICES_FILE as FIRST, PrivateDirectory, PublicKey, Result, SignedChoices, detached, digest,
    page_head, publish, release,
};
use iroha_adoption_import::taira_cut::requests::{
    SuccessorApproval, SuccessorChange as Change, SuccessorRelease as Review,
};
use iroha_data_model::{
    runtime::lifecycle::ChangeSetV1, sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use sha2::{Digest, Sha256};
use std::path::Path;

const LATER: &str = "successor-authorization.norito";
const RELEASE: &str = "release.norito";
/// Optional file of the package with the exact on-chain change that new rules need.
const CHANGE: &str = "runtime-change-set.norito";
const LIMIT: usize = 16 << 20;

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// The approval and descriptor of the release that runs now.
struct Running {
    committee: [PublicKey; 4],
    release: Vec<u8>,
    after: u64,
}

/// Verify the approval that the reviewer selected by its digest.
fn running(dir: &PrivateDirectory, pin: [u8; 32]) -> Result<Running> {
    let names = dir.entries(8)?;
    let has = |name: &str| names.iter().any(|found| found == name);
    let name = match (has(FIRST), has(LATER)) {
        (true, false) => FIRST,
        (false, true) => LATER,
        _ => return Err("expected the one approval of the running release".into()),
    };
    let bytes = dir.read(name, LIMIT)?;
    let release = dir.read(RELEASE, LIMIT)?.to_vec();
    dir.revalidate()?;
    if sha(&bytes) != pin {
        return Err("running approval differs from its independently reviewed digest".into());
    }
    let (committee, named, after) = if name == FIRST {
        let signed = SignedChoices::open(&bytes)?;
        let choices = signed.choices();
        // The first two blocks in the new encoding belong to the migration itself.
        let after = choices
            .source
            .height
            .checked_add(2)
            .ok_or("invalid height")?;
        (
            choices.source.committee.clone(),
            choices.release_sha256,
            after,
        )
    } else {
        // This also refuses another network.
        let approval = SuccessorApproval::open(&bytes)?;
        let review = approval.review();
        let after = review.change.map_or(review.after, |c| c.effective_height);
        (review.committee.clone(), review.release, after)
    };
    if sha(&release) != named {
        return Err("running release differs from its approval".into());
    }
    Ok(Running {
        committee,
        release,
        after,
    })
}

/// Check that `change` leads exactly from the present rules to the new ones.
fn step(
    old: &release::Rules,
    new: &release::Rules,
    change: Option<&[u8]>,
) -> Result<Option<(ChangeSetV1, Change)>> {
    let Some(bytes) = change else {
        if old != new {
            return Err("new rules need the exact on-chain change".into());
        }
        return Ok(None);
    };
    let set: ChangeSetV1 = release::decode(bytes)?;
    let applied = set.apply(&old.selection, &old.published)?;
    let mut published = old.published.clone();
    published.extend(applied.published);
    if applied.selection != new.selection
        || published != new.published
        || set.qualification == [0; 32]
    {
        return Err("the on-chain change does not lead to the reviewed rules".into());
    }
    let change = Change {
        id: set.id()?,
        sha256: sha(bytes),
        effective_height: set.effective_height,
    };
    Ok(Some((set, change)))
}

fn review(
    predecessor: &Path,
    pin: [u8; 32],
    old_package: &Path,
    package: &PrivateDirectory,
) -> Result<(Review, Vec<u8>)> {
    let running = running(&PrivateDirectory::open(predecessor)?, pin)?;
    let old = release::rules(&PrivateDirectory::open(old_package)?, &running.release)?;
    let candidate = release::prepare(package)?;
    if candidate == running.release {
        return Err("the running release is already approved".into());
    }
    let new = release::rules(package, &candidate)?;
    release::supports(&old)?;
    let change = if package.entries(16)?.iter().any(|name| name == CHANGE) {
        Some(package.read(CHANGE, LIMIT)?)
    } else {
        None
    };
    let change = match step(&old, &new, change.as_ref().map(|bytes| bytes.as_slice()))? {
        None => None,
        Some((set, change)) => {
            if set.network.as_bytes() != &TAIRA_NETWORK_ID_V1
                || change.effective_height <= running.after
            {
                return Err("on-chain change for another network or an earlier height".into());
            }
            Some(change)
        }
    };
    let review = Review {
        network: TAIRA_NETWORK_ID_V1,
        committee: running.committee,
        predecessor_approval: pin,
        predecessor_release: sha(&running.release),
        release: sha(&candidate),
        active: old.selection.id()?,
        change,
        after: running.after,
    };
    Ok((review, candidate))
}

/// The page beside the request: [`page_head`], then the same lines that the seat signer prints.
pub(super) fn explain(review: &Review, message: &[u8]) -> String {
    let request = sha(message);
    format!(
        "{}\n{}\n\nRequest SHA-256     {}\n",
        page_head("successor", request),
        review.lines().join("\n"),
        hex::encode(request)
    )
}

pub(in crate::migration) fn accepts(action: &str, count: usize) -> bool {
    matches!(
        (action, count),
        ("commission-successor-request", 5) | ("commission-successor-approve", 6)
    )
}

pub(in crate::migration) fn run(action: &str, args: &[String]) -> Result<()> {
    let [predecessor, pin, old_package, package, rest @ .., output] = args else {
        return Err("missing successor release inputs".into());
    };
    let output = Path::new(output);
    let package = PrivateDirectory::open(Path::new(package))?;
    let (review, candidate) = review(
        Path::new(predecessor),
        digest(pin)?,
        Path::new(old_package),
        &package,
    )?;
    let message = review.signing_bytes()?;
    match (action, rest) {
        ("commission-successor-request", []) => {
            let text = explain(&review, &message);
            publish(
                output,
                &[
                    ("release-candidate.norito", &candidate),
                    ("successor-request.bin", &message),
                    ("successor-request.txt", text.as_bytes()),
                ],
            )?;
            print!("{text}");
            println!(
                "successor_request_sha256={} on_chain_change={} authorized=false",
                hex::encode(sha(&message)),
                review.change.is_some()
            );
        }
        ("commission-successor-approve", [signatures]) => {
            let signatures = detached(Path::new(signatures))?;
            let approval = SuccessorApproval::assemble(review, signatures)?;
            release::recheck(&package, &candidate)?;
            let approval = approval.to_bytes()?;
            publish(output, &[(LATER, &approval), (RELEASE, &candidate)])?;
            println!(
                "successor_approvals=4 approval_sha256={} installed=false",
                hex::encode(sha(&approval))
            );
        }
        _ => return Err("unexpected successor release arguments".into()),
    }
    Ok(())
}

#[cfg(test)]
#[path = "successor/tests.rs"]
mod tests;
