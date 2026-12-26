use super::*;
use iroha_crypto::KeyPair;

fn example() -> (Review, [KeyPair; 4]) {
    let keys =
        std::array::from_fn(|i| KeyPair::from_seed(vec![i as u8 + 1; 32], Algorithm::BlsNormal));
    let source = Cut {
        network: TAIRA_NETWORK_ID_V1,
        foundation_height: FOUNDATION_HEIGHT,
        foundation_block: FOUNDATION_BLOCK,
        height: 6001,
        block: [1; 32],
        result: [2; 32],
        consensus: [3; 32],
        execution_world: [4; 32],
        post_state: [5; 32],
        snapshot_sha256: [6; 32],
        npos_sha256: [7; 32],
        history: [[8; 32]; 4],
        committee: keys.each_ref().map(|key| key.public_key().clone()),
    };
    let reconciliation = Reconciliation {
        source_snapshot: [6; 32],
        published_source: [10; 32],
        monetary_rows: [11; 32],
        external_index: [8; 32],
        external_receipts: [8; 32],
        all_index: [8; 32],
        all_receipts: [8; 32],
        obligations: [12; 32],
        target_snapshot: [13; 32],
        published_target: [14; 32],
    };
    (
        Review {
            source,
            next_block: [15; 32],
            next_result: [16; 32],
            release_sha256: [17; 32],
            reconciliation,
        },
        keys,
    )
}

#[test]
fn exact_approval_roster_and_separate_domain() {
    let (mut review, keys) = example();
    let frame = norito::encode_canonical_with_prefix(&review, APPROVAL).unwrap();
    let sign = |bytes: &[u8]| {
        keys.each_ref()
            .map(|key| Signature::new(key.private_key(), bytes))
    };
    let signatures = sign(&frame);
    verify(&review, &signatures).unwrap();
    assert!(verify(&review, &sign(&norito::encode_canonical(&review).unwrap())).is_err());
    for index in 0..4 {
        let mut wrong = signatures.clone();
        wrong.swap(index, (index + 1) % 4);
        assert!(verify(&review, &wrong).is_err());
    }
    review.source.committee[3] = review.source.committee[0].clone();
    assert!(committee(&review.source.committee).is_err());
    review.source.committee[3] = KeyPair::from_seed(vec![99; 32], Algorithm::Ed25519)
        .public_key()
        .clone();
    assert!(committee(&review.source.committee).is_err());
}

#[test]
fn changing_the_release_cut_escrow_or_output_invalidates_approval() {
    let (review, keys) = example();
    let frame = norito::encode_canonical_with_prefix(&review, APPROVAL).unwrap();
    let signatures = keys
        .each_ref()
        .map(|key| Signature::new(key.private_key(), &frame));
    let record = norito::encode_canonical(&Approval { review, signatures }).unwrap();
    let mut restored: Approval = norito::decode_canonical(&record).unwrap();
    assert_eq!(norito::encode_canonical(&restored).unwrap(), record);
    verify(&restored.review, &restored.signatures).unwrap();
    macro_rules! change {
        ($($field:ident).+) => {{
            restored.review.$($field).+[0]^=1;
            assert!(verify(&restored.review,&restored.signatures).is_err());
            restored.review.$($field).+[0]^=1;
        }}
    }
    change!(source.block);
    change!(source.npos_sha256);
    change!(source.snapshot_sha256);
    change!(next_block);
    change!(next_result);
    change!(release_sha256);
    change!(reconciliation.obligations);
    change!(reconciliation.all_receipts);
    change!(reconciliation.monetary_rows);
    change!(reconciliation.target_snapshot);
    change!(reconciliation.published_target);
}

#[test]
fn detached_approval_directory_and_publication_are_exclusive() {
    let tmp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = tmp.path().canonicalize().unwrap().join("approvals");
    let (review, keys) = example();
    let frame = norito::encode_canonical_with_prefix(&review, APPROVAL).unwrap();
    let signatures = keys
        .each_ref()
        .map(|k| Signature::new(k.private_key(), &frame));
    let files = signatures
        .iter()
        .zip(["0.sig", "1.sig", "2.sig", "3.sig"])
        .map(|(s, name)| (name, s.payload()))
        .collect::<Vec<_>>();
    publish(&path, &files).unwrap();
    assert!(publish(&path, &files).is_err());
    verify(&review, &detached(&path).unwrap()).unwrap();
    std::fs::write(path.join("unreviewed"), b"x").unwrap();
    assert!(detached(&path).is_err());
    assert!(!accepts("commission-request", 6));
    assert!(!accepts("commission-approve", 5));
    assert!(accepts("commission-source", 1));
}

#[test]
fn authorization_actions_have_no_inline_signers_or_optional_source() {
    for (action, count) in [
        ("commission-author-request", 2),
        ("commission-author-verify", 3),
        ("commission-runtime-request", 3),
        ("commission-runtime-assemble", 4),
        ("commission-request", 5),
        ("commission-approve", 6),
    ] {
        for len in 0..=8 {
            assert_eq!(accepts(action, len), len == count);
        }
    }
    assert!(!accepts("commission-runtime-sign", 4));
    assert!(!accepts("commission-author-sign", 3));
}

#[test]
fn a_foreign_cut_cannot_obtain_a_runtime_request_even_with_four_validators() {
    let (review, _) = example();
    let donor = &review.source;
    let error = authorization::runtime(donor, "{}", &donor.committee, &[], Path::new("."))
        .err()
        .expect("wrong boundary");
    assert!(error.to_string().contains("electorate"));
}
