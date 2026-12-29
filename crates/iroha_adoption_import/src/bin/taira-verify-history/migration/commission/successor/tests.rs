//! Synthetic validators and releases on the adopted network.
use super::super::tests::example;
use super::*;
use iroha_adoption_import::taira_cut::{
    CHOICES_DOMAIN, approved_by, requests::SUCCESSOR_DOMAIN as DOMAIN,
};
use iroha_crypto::{KeyPair, Signature};
use iroha_data_model::runtime::{definition::SelectionId, lifecycle::ChangeSetId};

const NOT_APPROVED: &str = "release approval missing, invalid or out of order";

fn verify(review: &Review, signatures: &[Signature; 4]) -> Result<()> {
    Ok(review.verify(signatures)?)
}

fn later(running: &Running, pin: [u8; 32], release: &[u8], change: Option<Change>) -> Review {
    Review {
        network: TAIRA_NETWORK_ID_V1,
        committee: running.committee.clone(),
        predecessor_approval: pin,
        predecessor_release: sha(&running.release),
        release: sha(release),
        active: SelectionId([5; 32]),
        change,
        after: running.after,
    }
}

fn sign(keys: &[KeyPair; 4], message: &[u8]) -> [Signature; 4] {
    keys.each_ref()
        .map(|key| Signature::new(key.private_key(), message))
}

fn open(path: &Path) -> PrivateDirectory {
    PrivateDirectory::open(path).unwrap()
}

#[cfg(unix)]
#[test]
fn every_later_release_leads_back_to_the_first_approval() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let [one, two, three] = [1, 2, 3].map(|image| release::example(image, 2, 5));

    let (mut first, keys) = example();
    first.release_sha256 = sha(&one);
    let height = first.source.height;
    let message = norito::encode_canonical_with_prefix(&first, CHOICES_DOMAIN).unwrap();
    let signatures = sign(&keys, &message);
    let first = SignedChoices::assemble(first, signatures).unwrap();
    let first = first.to_bytes().unwrap();
    publish(&root.join("first"), &[(FIRST, &first), (RELEASE, &one)]).unwrap();

    let running_first = running(&open(&root.join("first")), sha(&first)).unwrap();
    assert_eq!(running_first.after, height + 2);
    assert!(running(&open(&root.join("first")), [1; 32]).is_err());

    // The second release names the first approval. The third names the second.
    let change = Change {
        id: ChangeSetId([6; 32]),
        sha256: [7; 32],
        effective_height: height + 500,
    };
    let review = later(&running_first, sha(&first), &two, Some(change));
    let message = norito::encode_canonical_with_prefix(&review, DOMAIN).unwrap();
    let signatures = sign(&keys, &message);
    verify(&review, &signatures).unwrap();
    let second = SuccessorApproval::assemble(review, signatures).unwrap();
    let second = second.to_bytes().unwrap();
    publish(&root.join("second"), &[(LATER, &second), (RELEASE, &two)]).unwrap();
    let running_second = running(&open(&root.join("second")), sha(&second)).unwrap();
    assert_eq!(running_second.after, height + 500);
    assert_eq!(running_second.committee, running_first.committee);
    let third = later(&running_second, sha(&second), &three, None);
    assert_ne!(third.predecessor_approval, sha(&first));

    // Another release file, two approvals or none are refused.
    for (name, files) in [
        ("swapped", vec![(LATER, second.as_slice()), (RELEASE, &one)]),
        (
            "both",
            vec![(FIRST, first.as_slice()), (LATER, &second), (RELEASE, &two)],
        ),
        ("none", vec![(RELEASE, two.as_slice())]),
    ] {
        publish(&root.join(name), &files).unwrap();
        assert!(running(&open(&root.join(name)), sha(&second)).is_err());
    }
}

#[test]
fn a_successor_approval_has_its_own_domain_and_covers_every_field() {
    let (first, keys) = example();
    let running = Running {
        committee: first.source.committee,
        release: release::example(1, 2, 5),
        after: 7_000,
    };
    let review = || {
        let change = Change {
            id: ChangeSetId([6; 32]),
            sha256: [7; 32],
            effective_height: 7_001,
        };
        later(&running, [9; 32], &release::example(2, 2, 5), Some(change))
    };
    let message = norito::encode_canonical_with_prefix(&review(), DOMAIN).unwrap();
    let good = sign(&keys, &message);
    verify(&review(), &good).unwrap();
    for prefix in [&b""[..], CHOICES_DOMAIN] {
        let other = norito::encode_canonical_with_prefix(&review(), prefix).unwrap();
        assert!(verify(&review(), &sign(&keys, &other)).is_err());
    }
    let mut swapped = good.clone();
    swapped.swap(0, 1);
    assert!(verify(&review(), &swapped).is_err());
    let changes: [fn(&mut Review); 8] = [
        |r| r.network[0] ^= 1,
        |r| r.committee.swap(0, 1),
        |r| r.predecessor_approval[0] ^= 1,
        |r| r.predecessor_release[0] ^= 1,
        |r| r.release[0] ^= 1,
        |r| r.active.0[0] ^= 1,
        |r| r.change = None,
        |r| r.after += 1,
    ];
    for change in changes {
        let mut review = review();
        change(&mut review);
        assert!(verify(&review, &good).is_err());
        // The signatures themselves refuse it, not only a rule about the values.
        let other = norito::encode_canonical_with_prefix(&review, DOMAIN).unwrap();
        let refused = approved_by(&review.committee, &other, &good);
        assert_eq!(refused.unwrap_err().reason(), NOT_APPROVED);
    }
}

#[test]
fn new_rules_need_the_exact_on_chain_change() {
    let (old, new) = release::two_rules();
    assert!(step(&old, &old, None).unwrap().is_none());
    assert!(step(&old, &new.0, None).is_err());
    let bytes = norito::encode_canonical(&new.1).unwrap();
    let (_, change) = step(&old, &new.0, Some(&bytes)).unwrap().unwrap();
    assert_eq!(change.id, new.1.id().unwrap());
    // The change does not apply twice, or to rules that it does not produce.
    assert!(step(&new.0, &new.0, Some(&bytes)).is_err());
    assert!(step(&old, &old, Some(&bytes)).is_err());
    let mut unqualified = new.1.clone();
    unqualified.qualification = [0; 32];
    let unqualified = norito::encode_canonical(&unqualified).unwrap();
    assert!(step(&old, &new.0, Some(&unqualified)).is_err());
}

#[test]
fn the_request_text_repeats_the_lines_of_the_signer() {
    let (first, _) = example();
    let running = Running {
        committee: first.source.committee,
        release: release::example(1, 2, 5),
        after: 7_000,
    };
    let review = later(&running, [9; 32], &release::example(2, 2, 5), None);
    let message = review.signing_bytes().unwrap();
    let text = explain(&review, &message);
    let head = format!(
        "taira-page:v1 purpose=successor network={} request={}\n",
        hex::encode(TAIRA_NETWORK_ID_V1),
        hex::encode(sha(&message))
    );
    assert!(text.starts_with(&(head + &review.lines().join("\n") + "\n\n")));
    assert!(text.ends_with(&format!("{}\n", hex::encode(sha(&message)))));
}

#[test]
fn successor_actions_have_no_inline_signer() {
    assert!(accepts("commission-successor-request", 5));
    assert!(accepts("commission-successor-approve", 6));
    assert!(!accepts("commission-successor-approve", 5));
    assert!(!accepts("commission-successor-sign", 5));
}
