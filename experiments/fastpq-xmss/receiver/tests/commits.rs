//! Receiver rejects malformed schedules before opening the proof.
use fastpq_xmss_receiver::{Batch, COMMIT_BYTES, MAX_PROOF_BYTES, MAX_QCS};

fn vote(height: u64) -> [u8; COMMIT_BYTES] {
    let mut p = [0x2b; COMMIT_BYTES];
    p[..13].copy_from_slice(b"sumeragi/sig\x03");
    p[85..93].copy_from_slice(&height.to_be_bytes());
    p
}

#[test]
fn checks_roster_prefix_quorum_and_height_before_verification() {
    let keys = [[1; 40], [2; 40], [3; 40], [4; 40]];
    assert!(Batch::new(&keys[..3]).is_none());
    assert!(Batch::new(&[[1; 40], [2; 40], [3; 40], [4; 40], [5; 40]]).is_none());
    assert!(Batch::new(&[[0; 40]; 4]).is_none());
    assert!(Batch::new(&[[1; 40]; 4]).is_none());
    let mut batch = Batch::new(&keys).unwrap();
    assert!(!batch.verify(&[1; 32]));
    for mask in [0, 3, 15, 19] {
        assert!(batch.push(&vote(2), mask).is_none());
    }
    for h in [0, 1, (1 << 31) + 1, u64::MAX] {
        assert!(batch.push(&vote(h), 7).is_none());
    }
    let mut wrong = vote(2);
    wrong[12] = 2;
    assert!(batch.push(&wrong, 7).is_none());
    batch.push(&vote(2), 7).unwrap();
    for h in [2, 4] {
        assert!(batch.push(&vote(h), 7).is_none());
    }
    for offset in [13, 45, 53] {
        let mut next = vote(3);
        next[offset] ^= 1;
        assert!(batch.push(&next, 7).is_none());
    }
    assert!(!batch.verify(&[]));
    assert!(!batch.verify(&[1; 16]));
    assert!(!batch.verify(&vec![0; MAX_PROOF_BYTES + 1]));
    for i in 1..MAX_QCS {
        batch.push(&vote(2 + i as u64), 14).unwrap();
    }
    assert!(batch.push(&vote(2 + MAX_QCS as u64), 7).is_none());
}

#[cfg(feature = "prover")]
#[test]
fn real_proof_binds_ordered_commits_and_roster() {
    use lean_xmss::{LeanXmssExpandedSecretKey as Secret, sign};
    parallel::set_num_threads(1);
    let private: Vec<_> = (1..=4)
        .map(|seat| Secret::pruned(&[seat; 32], 3).unwrap())
        .collect();
    let keys: Vec<_> = private
        .iter()
        .map(|sk| sk.public_key().to_bytes())
        .collect();
    let prepare = |keys: &[[u8; 40]], votes: &[[u8; COMMIT_BYTES]; 2], masks: [u32; 2]| {
        let mut b = Batch::new(keys).unwrap();
        for (v, m) in votes.iter().zip(masks) {
            b.push(v, m).unwrap();
        }
        b
    };
    let votes = [vote(2), vote(3)];
    let masks = [7, 14];
    let batch = prepare(&keys, &votes, masks);
    let mut sigs: Vec<_> = batch
        .attestations()
        .map(|(seat, index, msg)| sign(&private[seat], &msg, index))
        .collect();
    assert!(batch.prove(&sigs[..5]).is_none());
    sigs.swap(0, 1);
    assert!(batch.prove(&sigs).is_none());
    sigs.swap(0, 1);
    let mut proof = batch.prove(&sigs).expect("aggregate");
    assert!(prepare(&keys, &votes, masks).verify(&proof));
    assert!(!prepare(&keys, &votes, [11, 14]).verify(&proof));
    let mut reversed = keys.clone();
    reversed.reverse();
    assert!(!prepare(&reversed, &votes, masks).verify(&proof));
    for offset in [13, 45, 53, 93, 101, 133] {
        let mut wrong = votes;
        for v in &mut wrong {
            v[offset] ^= 1;
        }
        assert!(!prepare(&keys, &wrong, masks).verify(&proof));
    }
    assert!(!batch.verify(&proof[..proof.len() - 1]));
    proof.push(0);
    assert!(!batch.verify(&proof));
    proof.pop();
    if let Some(dir) = std::env::var_os("XMSS_TEST_OUTPUT") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::write(dir.join("keys.bin"), keys.as_flattened()).unwrap();
        std::fs::write(dir.join("commits.bin"), votes.as_flattened()).unwrap();
        std::fs::write(dir.join("proof.bin"), &proof).unwrap();
    }
    proof[3] ^= 1;
    assert!(!batch.verify(&proof));
}

// A private, disposable test corpus seed is generated before signing genesis.
// Never use one run's seed for two different histories.
#[cfg(feature = "prover")]
fn poll_keys() -> Vec<lean_xmss::LeanXmssExpandedSecretKey> {
    let run = std::env::var("XMSS_TEST_RUN").expect("missing test corpus seed");
    assert!(run.len() == 64 && run.bytes().all(|b| b.is_ascii_hexdigit()));
    (0..4)
        .map(|seat| {
            let mut seed = [0; 32];
            primitives::hash::shake256(&[b"public-poll-test/", &[seat], run.as_bytes()], &mut seed);
            // Exercise two actual enrollment subtrees before signing genesis.
            fastpq_xmss_receiver::enrollment::enrollment_key(&seed, 11, 2).unwrap()
        })
        .collect()
}

#[cfg(feature = "prover")]
#[test]
#[ignore = "requires a private poll fixture directory"]
fn register_export() {
    parallel::set_num_threads(1);
    let dir = std::path::PathBuf::from(std::env::var_os("XMSS_TEST_OUTPUT").unwrap());
    let keys: Vec<_> = poll_keys()
        .iter()
        .map(|sk| sk.public_key().to_bytes())
        .collect();
    std::fs::write(dir.join("poll-keys.bin"), keys.as_flattened()).unwrap();
}

#[cfg(feature = "prover")]
#[test]
#[ignore = "requires a native poll fixture export"]
fn replay_export() {
    use lean_xmss::sign;
    let path = std::env::var_os("XMSS_TEST_COMMITS").expect("missing poll fixture");
    let dir = std::path::PathBuf::from(std::env::var_os("XMSS_TEST_OUTPUT").unwrap());
    let data = std::fs::read(path).unwrap();
    let (rows, tail) = data.as_chunks::<{ COMMIT_BYTES + 5 }>();
    assert!(tail.is_empty() && rows.len() == 4);
    parallel::set_num_threads(1);
    let private = poll_keys();
    let keys: Vec<_> = private
        .iter()
        .map(|sk| sk.public_key().to_bytes())
        .collect();
    assert_eq!(
        std::fs::read(dir.join("poll-keys.bin")).unwrap(),
        keys.as_flattened()
    );
    let mut b = Batch::new(&keys).unwrap();
    for row in rows {
        assert_eq!(row[0], 4);
        b.push(
            row[5..].try_into().unwrap(),
            u32::from_be_bytes(row[1..5].try_into().unwrap()),
        )
        .unwrap();
    }
    let sigs: Vec<_> = b
        .attestations()
        .map(|(seat, index, msg)| sign(&private[seat], &msg, index))
        .collect();
    let proof = b.prove(&sigs).unwrap();
    assert!(b.verify(&proof));
    std::fs::write(dir.join("poll-proof.bin"), proof).unwrap();

    // The release check needs 2..=2 and the poll opens at 3. Prove each
    // exact prefix with the original shares, without signing any leaf twice.
    for (length, name) in [(1, "poll-startup.bin"), (2, "poll-opening.bin")] {
        let mut prefix = Batch::new(&keys).unwrap();
        for row in &rows[..length] {
            prefix
                .push(
                    row[5..].try_into().unwrap(),
                    u32::from_be_bytes(row[1..5].try_into().unwrap()),
                )
                .unwrap();
        }
        let bytes = prefix
            .prove(&sigs[..prefix.attestations().count()])
            .unwrap();
        assert!(prefix.verify(&bytes));
        assert!(!b.verify(&bytes));
        std::fs::write(dir.join(name), bytes).unwrap();
    }
}

#[cfg(feature = "prover")]
#[test]
fn receiver_checks_one_reduction_across_both_keccak_windows() {
    use lean_xmss::{LeanXmssExpandedSecretKey as Secret, sign};

    parallel::set_num_threads(1);
    let secrets: Vec<_> = (11..=14)
        .map(|seat| Secret::pruned(&[seat; 32], 5).unwrap())
        .collect();
    let keys: Vec<_> = secrets.iter().map(|s| s.public_key().to_bytes()).collect();
    let mut batch = Batch::new(&keys).unwrap();
    let mut receiver = Batch::new(&keys).unwrap();
    // 39 votes place the tail inside the head's last quarter.
    for height in 2..=14 {
        let mask = 15 ^ (1 << (height % 4));
        batch.push(&vote(height), mask).unwrap();
        receiver.push(&vote(height), mask).unwrap();
    }
    let signatures: Vec<_> = batch
        .attestations()
        .map(|(seat, index, msg)| sign(&secrets[seat], &msg, index))
        .collect();
    let proof = batch.prove(&signatures).unwrap();
    assert!(receiver.verify(&proof));
    assert!(!receiver.verify(&proof[..proof.len() - 32]));
    receiver.push(&vote(15), 7).unwrap();
    assert!(!receiver.verify(&proof));
}
