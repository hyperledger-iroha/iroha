//! Synthetic requests. No key here belongs to a live network.

use iroha_crypto::{Algorithm, KeyPair};

use super::*;

const A: u64 = 900_001;

fn keys() -> [KeyPair; 4] {
    std::array::from_fn(|i| KeyPair::from_seed(vec![i as u8 + 1; 32], Algorithm::BlsNormal))
}

fn committee() -> [PublicKey; 4] {
    keys().map(|key| key.public_key().clone())
}

fn runtime() -> RuntimeRequest {
    RuntimeRequest {
        scope: RuntimeScope {
            genesis: TAIRA_NETWORK_ID_V1,
            source_height: A,
            source_block: [1; 32],
            source_snapshot_sha256: [2; 32],
            closed_journal_sha256: [3; 32],
            first_height: A + 1,
            predecessor: [4; 32],
            successor: [5; 32],
            services: [6; 32],
            draft_sha256: [7; 32],
        },
        committee: committee(),
        runtime_release: [8; 32],
        package_sha256: [9; 32],
        qualification: [10; 32],
    }
}

fn successor() -> SuccessorRelease {
    SuccessorRelease {
        network: TAIRA_NETWORK_ID_V1,
        committee: committee(),
        predecessor_approval: [11; 32],
        predecessor_release: [12; 32],
        release: [13; 32],
        active: SelectionId([14; 32]),
        change: Some(SuccessorChange {
            id: ChangeSetId([15; 32]),
            sha256: [16; 32],
            effective_height: 900_900,
        }),
        after: 900_003,
    }
}

fn message<T: norito::NoritoSerialize>(value: &T, domain: &[u8]) -> Vec<u8> {
    norito::encode_canonical_with_prefix(value, domain).unwrap()
}

/// Require each value once in the text.
fn shown(lines: &[String], tags: std::ops::RangeInclusive<u8>, numbers: &[u64]) {
    let text = lines.join("\n");
    let mut values: Vec<_> = tags.map(|tag| hex::encode([tag; 32])).collect();
    values.push(hex::encode(TAIRA_NETWORK_ID_V1));
    values.extend(numbers.iter().map(ToString::to_string));
    values.extend(committee().iter().map(ToString::to_string));
    for value in values {
        assert_eq!(text.matches(&value).count(), 1, "{value}");
    }
}

#[test]
fn an_operator_reads_every_value_of_operation_1() {
    shown(&runtime().lines(), 1..=10, &[A, A + 1]);
    let changes: [fn(&mut RuntimeRequest); 14] = [
        |r| r.scope.genesis[0] ^= 1,
        |r| r.scope.source_height += 9,
        |r| r.scope.source_block[0] ^= 1,
        |r| r.scope.source_snapshot_sha256[0] ^= 1,
        |r| r.scope.closed_journal_sha256[0] ^= 1,
        |r| r.scope.first_height += 9,
        |r| r.scope.predecessor[0] ^= 1,
        |r| r.scope.successor[0] ^= 1,
        |r| r.scope.services[0] ^= 1,
        |r| r.scope.draft_sha256[0] ^= 1,
        |r| r.committee.swap(0, 1),
        |r| r.runtime_release[0] ^= 1,
        |r| r.package_sha256[0] ^= 1,
        |r| r.qualification[0] ^= 1,
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut request = runtime();
        change(&mut request);
        assert_ne!(request.lines(), runtime().lines(), "{index}");
    }
}

#[test]
fn operation_1_is_read_only_from_its_exact_bytes() {
    let good = message(&runtime(), RUNTIME_DOMAIN);
    let read = RuntimeRequest::from_signing_bytes(&good).unwrap();
    assert_eq!(read, runtime());
    assert_eq!(read.committee(), &committee());
    let changes: [fn(&mut RuntimeRequest); 5] = [
        |r| r.scope.genesis[0] ^= 1,
        |r| r.scope.first_height += 1,
        |r| r.scope.source_height = u64::MAX,
        |r| r.committee[1] = r.committee[0].clone(),
        |r| {
            r.committee[1] = KeyPair::from_seed(vec![9; 32], Algorithm::Ed25519)
                .public_key()
                .clone();
        },
    ];
    for change in changes {
        let mut request = runtime();
        change(&mut request);
        let bad = message(&request, RUNTIME_DOMAIN);
        assert!(RuntimeRequest::from_signing_bytes(&bad).is_err());
    }
    for bad in [
        message(&runtime(), SUCCESSOR_DOMAIN),
        message(&successor(), RUNTIME_DOMAIN),
        message(&runtime(), b""),
        [&good[..], &[0]].concat(),
        good[..good.len() - 1].to_vec(),
        Vec::new(),
    ] {
        assert!(RuntimeRequest::from_signing_bytes(&bad).is_err());
    }
}

fn sign(message: &[u8]) -> [Signature; 4] {
    keys()
        .each_ref()
        .map(|key| Signature::new(key.private_key(), message))
}

/// Files that are not exactly this approval: another type, a rest, a missing end, nothing.
fn damaged(file: &[u8], other: &[u8]) -> [Vec<u8>; 5] {
    [
        other.to_vec(),
        [file, &[0]].concat(),
        file[..file.len() - 1].to_vec(),
        file[1..].to_vec(),
        Vec::new(),
    ]
}

#[test]
fn the_certificate_of_operation_1_opens_only_with_its_four_signatures() {
    let signatures = sign(&message(&runtime(), RUNTIME_DOMAIN));
    let made = RuntimeCertificate::assemble(runtime(), signatures.clone()).unwrap();
    assert_eq!(made.request(), &runtime());
    let file = made.to_bytes().unwrap();
    assert!(file.len() <= CERTIFICATE_LIMIT);
    assert_eq!(RuntimeCertificate::open(&file).unwrap(), made);

    let forced = |request: RuntimeRequest, signatures: [Signature; 4]| {
        assert!(RuntimeCertificate::assemble(request.clone(), signatures.clone()).is_err());
        let file = encode(&RuntimeCertificate {
            request,
            signatures,
        });
        assert!(RuntimeCertificate::open(&file.unwrap()).is_err());
    };
    let mut swapped = signatures.clone();
    swapped.swap(0, 1);
    forced(runtime(), swapped);
    forced(runtime(), sign(&message(&runtime(), SUCCESSOR_DOMAIN)));
    let mut changed = runtime();
    changed.package_sha256[0] ^= 1;
    forced(changed, signatures);
    // Four good signatures do not help a request that breaks a rule.
    let mut later = runtime();
    later.scope.first_height += 1;
    let signatures = sign(&message(&later, RUNTIME_DOMAIN));
    forced(later, signatures);

    let other =
        SuccessorApproval::assemble(successor(), sign(&successor().signing_bytes().unwrap()));
    for bad in damaged(&file, &other.unwrap().to_bytes().unwrap()) {
        assert!(RuntimeCertificate::open(&bad).is_err());
    }
    assert!(RuntimeCertificate::open(&vec![0; CERTIFICATE_LIMIT + 1]).is_err());
}

#[test]
fn an_operator_reads_every_value_of_a_later_release() {
    shown(&successor().lines(), 11..=16, &[900_900, 900_003]);
    let changes: [fn(&mut SuccessorRelease); 11] = [
        |r| r.network[0] ^= 1,
        |r| r.committee.swap(0, 1),
        |r| r.predecessor_approval[0] ^= 1,
        |r| r.predecessor_release[0] ^= 1,
        |r| r.release[0] ^= 1,
        |r| r.active.0[0] ^= 1,
        |r| r.change = None,
        |r| r.change.as_mut().unwrap().id.0[0] ^= 1,
        |r| r.change.as_mut().unwrap().sha256[0] ^= 1,
        |r| r.change.as_mut().unwrap().effective_height += 1,
        |r| r.after += 1,
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut review = successor();
        change(&mut review);
        assert_ne!(review.lines(), successor().lines(), "{index}");
    }
}

#[test]
fn a_later_release_that_breaks_a_rule_cannot_be_signed() {
    let good = successor().signing_bytes().unwrap();
    assert_eq!(good, message(&successor(), SUCCESSOR_DOMAIN));
    assert_eq!(
        SuccessorRelease::from_signing_bytes(&good).unwrap(),
        successor()
    );
    let signatures = keys()
        .each_ref()
        .map(|key| Signature::new(key.private_key(), &good));
    successor().verify(&signatures).unwrap();
    let changes: [(fn(&mut SuccessorRelease), &str); 4] = [
        (|r| r.network[0] ^= 1, "original Taira network"),
        (|r| r.committee[1] = r.committee[0].clone(), "roster"),
        (|r| r.release = r.predecessor_release, "already approved"),
        (|r| r.after = 900_900, "too early"),
    ];
    for (change, reason) in changes {
        let mut review = successor();
        change(&mut review);
        let refused = review.signing_bytes().unwrap_err();
        assert!(refused.reason().contains(reason), "{refused}");
        let forced = message(&review, SUCCESSOR_DOMAIN);
        assert!(SuccessorRelease::from_signing_bytes(&forced).is_err());
        assert!(review.verify(&signatures).is_err());
    }
    for bad in [
        message(&successor(), RUNTIME_DOMAIN),
        message(&runtime(), SUCCESSOR_DOMAIN),
        [&good[..], &[0]].concat(),
    ] {
        assert!(SuccessorRelease::from_signing_bytes(&bad).is_err());
    }
}

#[test]
fn a_later_release_opens_only_with_its_four_signatures() {
    let signatures = sign(&successor().signing_bytes().unwrap());
    let made = SuccessorApproval::assemble(successor(), signatures.clone()).unwrap();
    assert_eq!(made.review(), &successor());
    let file = made.to_bytes().unwrap();
    assert_eq!(SuccessorApproval::open(&file).unwrap(), made);

    let forced = |review: SuccessorRelease, signatures: [Signature; 4]| {
        assert!(SuccessorApproval::assemble(review.clone(), signatures.clone()).is_err());
        let file = encode(&SuccessorApproval { review, signatures });
        assert!(SuccessorApproval::open(&file.unwrap()).is_err());
    };
    let mut swapped = signatures.clone();
    swapped.swap(2, 3);
    forced(successor(), swapped);
    forced(successor(), sign(&message(&successor(), RUNTIME_DOMAIN)));
    let mut changed = successor();
    changed.release[0] ^= 1;
    forced(changed, signatures);
    let mut early = successor();
    early.after = 900_900;
    let signatures = sign(&message(&early, SUCCESSOR_DOMAIN));
    forced(early, signatures);

    let other = sign(&message(&runtime(), RUNTIME_DOMAIN));
    let other = RuntimeCertificate::assemble(runtime(), other).unwrap();
    for bad in damaged(&file, &other.to_bytes().unwrap()) {
        assert!(SuccessorApproval::open(&bad).is_err());
    }
    assert!(SuccessorApproval::open(&vec![0; REQUEST_LIMIT + 1]).is_err());
}
