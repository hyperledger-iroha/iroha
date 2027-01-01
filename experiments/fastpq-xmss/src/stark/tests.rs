//! Honest and inconsistent traces for the dedicated XMSS proof.
use super::*;
use crate::fixture::generate;
use iroha_sumeragi::types::Bitmap;

#[test]
fn proof_only_needs_count_and_root_and_rejects_mutations() {
    let (batch, sigs) = generate(4, 2);
    let proof = prove(&batch, &sigs).unwrap();
    let statement = prepare(&batch).unwrap();
    assert!(proof.verify(&statement));
    assert_eq!(proof.payload_bytes(), proof.proof_bytes());
    for change in [
        (|b: &mut Batch| b.commits[0].result.0[0] ^= 1) as fn(&mut Batch),
        |b| b.commits[0].block.0[0] ^= 1,
        |b| b.commits[0].view += 1,
        |b| b.epoch.epoch += 1,
        |b| b.instance.0[0] ^= 1,
        |b| b.commits[0].signers = Bitmap::from_bytes(vec![0b1110]),
        |b| {
            b.commits.pop();
        },
    ] {
        let mut other = batch.clone();
        change(&mut other);
        assert!(!proof.verify(&prepare(&other).unwrap()));
    }
    for count in [0, 5, 7, 21 * 256 + 1, usize::MAX] {
        assert!(!proof.verify(&Statement { count, ..statement }));
    }
    for change in [
        (|p: &mut Proof| p.corrupt()) as fn(&mut Proof),
        |p| *p.bytes.last_mut().unwrap() ^= 1,
        |p| p.bytes[67] ^= 1,
        |p| p.bytes[1024] ^= 1,
        |p| {
            p.bytes.pop();
        },
        |p| p.bytes.push(0),
        |p| p.bytes.clear(),
        |p| p.bytes.resize(MAX_PROOF_BYTES + 1, 0),
    ] {
        let mut bad = proof.clone();
        change(&mut bad);
        assert!(!bad.verify(&statement));
    }
    assert!(prove(&batch, &sigs[..sigs.len() - 1]).is_none());
}

#[test]
fn valid_permutations_with_broken_private_links_fail_in_the_verifier() {
    let (batch, sigs) = generate(4, 1);
    let (statement, mut states) = witness::inputs(&batch, &sigs).unwrap();
    assert!(prove_states(&statement, &states[1..]).is_none());
    // Bypass all signer-side checks. Every permutation is genuine, but the
    // trace changes a randomizer, index, chain addresses and digest, sponge capacity,
    // XMSS parent, carry bit, public leaf or public path or opening.
    for (row, byte) in [
        (0, 0),
        (0, 123),
        (1, 34),
        (1, 37),
        (1, 41),
        (1, 42),
        (82, 160),
        (125, 42),
        (126, 1),
        (127, 82),
        (128, 2),
        (141, 0),
    ] {
        let word = byte / 8;
        let mask = 1 << (8 * (byte % 8));
        let offset = 2 * LOCAL + row;
        states[offset][word] ^= mask;
        let bytes = prove_states(&statement, &states).unwrap();
        assert!(
            !Proof { bytes }.verify(&statement),
            "accepted row {row}, byte {byte}"
        );
        states[offset][word] ^= mask;
    }
}

#[test]
fn shared_parent_binds_retiring_digest_and_target() {
    use primitives::hash::{digest_of, keccak_f, truncate};

    let (batch, sigs) = generate(4, 2);
    let tree = public::Tree::new(&batch).unwrap();
    let (statement, mut states) = witness::inputs(&batch, &sigs).unwrap();
    let (slot, child) = tree
        .votes
        .iter()
        .enumerate()
        .find(|(_, v)| v.levels == 1)
        .unwrap();
    let owner = &tree.votes[child.target];
    assert_eq!(child.index & 1, 1);
    assert_eq!(child.merges, 0);
    assert_ne!(owner.merges & (1 << child.levels), 0);
    let last = slot * LOCAL + 94 + child.levels - 1;
    let receiver = states[child.target * LOCAL + 94 + child.levels].map(u64::to_le_bytes);
    let right = &receiver.as_flattened()[62..82];
    let exit = |mut state: [u64; 25]| {
        keccak_f(&mut state);
        truncate::<20>(digest_of(&state))
    };
    let accepts = |states: &[[u64; 25]]| {
        let bytes = prove_states(&statement, states).unwrap();
        Proof { bytes }.verify(&statement)
    };

    // The next parent belongs to the owner. Its unused slot here is padding.
    states[last + 1][0] ^= 1;
    assert!(accepts(&states));
    states[last + 1][0] ^= 1;

    // Only change the external left sibling at byte 42. The local right child
    // still matches the WOTS result, but the exit no longer feeds the owner.
    assert_eq!(exit(states[last]).as_slice(), right);
    states[last][42 / 8] ^= 1 << (8 * (42 % 8));
    assert_ne!(exit(states[last]).as_slice(), right);
    assert!(!accepts(&states));
    states[last][42 / 8] ^= 1 << (8 * (42 % 8));

    // Replace the target label at byte 102 with a different valid one-hot
    // ordinal, leaving the authenticated statement unchanged.
    let other = tree
        .votes
        .iter()
        .find(|v| v.levels == 1 && v.target != child.target)
        .unwrap();
    let mask = child.leaf()[102] ^ other.leaf()[102];
    assert_ne!(mask, 0);
    states[slot * LOCAL + 127][102 / 8] ^= u64::from(mask) << (8 * (102 % 8));
    assert!(!accepts(&states));
}

#[test]
fn genuine_signatures_and_paths_cannot_be_reordered_or_repeated() {
    let (batch, sigs) = generate(4, 1);
    let (statement, mut states) = witness::inputs(&batch, &sigs).unwrap();
    // The signatures and public authentication paths still check individually.
    // Only the ordinal selector distinguishes their positions under this root.
    states[..2 * LOCAL].rotate_left(LOCAL);
    let bytes = prove_states(&statement, &states).unwrap();
    assert!(!Proof { bytes }.verify(&statement));
    states.copy_within(0..LOCAL, LOCAL);
    let bytes = prove_states(&statement, &states).unwrap();
    assert!(!Proof { bytes }.verify(&statement));
}

#[test]
fn step_order_is_free_but_no_active_step_can_be_duplicated() {
    let (batch, sigs) = generate(4, 1);
    let (statement, mut states) = witness::inputs(&batch, &sigs).unwrap();
    states.swap(1, 80);
    let bytes = prove_states(&statement, &states).unwrap();
    assert!(Proof { bytes }.verify(&statement));
    states[1] = states[80];
    let bytes = prove_states(&statement, &states).unwrap();
    assert!(!Proof { bytes }.verify(&statement));
}

#[test]
fn packed_blocks_preserve_ordinals_and_cut_requested_shapes_fourfold() {
    for qcs in [1, 16, 64, 256] {
        let count = 21 * qcs;
        let dim = shape(&Statement {
            count,
            root: [0; 32],
        });
        assert_eq!(dim.n() * 4, count.next_power_of_two() * 512);
        let mut seen = vec![false; dim.n()];
        for v in 0..GROUPS * dim.n_blocks() {
            for row in 0..LOCAL {
                let offset = position(v, dim.n_blocks(), row);
                assert_eq!(offset % dim.n_blocks(), v % dim.n_blocks());
                assert!(!seen[offset]);
                seen[offset] = true;
            }
        }
    }
}

#[test]
fn padded_and_virtual_groups_bind_a_non_power_of_two_batch() {
    // Nine leaves use all four blocks in the first two groups
    // and one vote in the last physical group.
    let (batch, sigs) = generate(4, 3);
    let (statement, states) = witness::inputs(&batch, &sigs).unwrap();
    let dim = shape(&statement);
    let trace = pack(&states, dim);
    for (v, vote) in states.as_chunks::<LOCAL>().0.iter().enumerate() {
        for (row, state) in vote.iter().enumerate() {
            assert_eq!(&trace[position(v, dim.n_blocks(), row)], state);
        }
    }
    let bytes = prove_states(&statement, &states).unwrap();
    assert!(Proof { bytes }.verify(&statement));
}
