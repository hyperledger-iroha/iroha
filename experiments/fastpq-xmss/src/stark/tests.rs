//! Honest and inconsistent traces for the dedicated XMSS proof.
use super::*;
use crate::fixture::generate;
use iroha_sumeragi::types::Bitmap;

#[test]
fn proof_binds_the_prepared_statement_and_rejects_mutations() {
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
    // A changed but still monotone profile fits the same domain.
    // An invalid first width, increasing pair or missing root must fail too.
    for (level, width) in [(0, 5), (1, 5), (2, 6), (31, 0)] {
        let mut other = statement;
        other.widths[level] = width;
        assert_ne!(binding(&other), binding(&statement));
        assert!(!proof.verify(&other));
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
    let rank = |slot| tree.order.iter().position(|&s| s == slot).unwrap();
    let start = rank(slot) * LOCAL;
    let last = start + 94 + child.levels - 1;
    let receiver = states[rank(child.target) * LOCAL + 94 + child.levels].map(u64::to_le_bytes);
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
    states[start + 127][102 / 8] ^= u64::from(mask) << (8 * (102 % 8));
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
fn dense_intervals_have_no_internal_padding_at_requested_sizes() {
    for qcs in [1usize, 16, 64, 256] {
        let count = 21 * qcs;
        // Exercise full and sparse levels in each layout, independent
        // of fixture generation and of the Merkle planner.
        let widths = std::array::from_fn(|i| (count >> i).max(21) as u16);
        let statement = Statement {
            count,
            root: [0; 32],
            widths,
        };
        let layout = Layout::new(&statement).unwrap();
        let parents: usize = widths.into_iter().map(usize::from).sum();
        let (states, blocks, sizes) = statement.trace_counts();
        assert_eq!(
            states,
            count * (104 + count.next_power_of_two().ilog2() as usize) + parents
        );
        assert_eq!(blocks, states.div_ceil(512));
        assert_eq!(sizes, domains::plan(states));
        assert_eq!(1 << layout.log_n(), states.next_power_of_two());
        assert!(sizes.iter().sum::<usize>() >= states);
        assert_eq!(layout.offsets[126] - layout.offsets[94], parents);
        assert_eq!(layout.interval(148).end, states);
        assert!(layout.interval(149).is_empty());
    }
}

#[test]
fn dense_trace_binds_unaligned_runs_and_only_pads_the_suffix() {
    let (batch, sigs) = generate(4, 3);
    let (statement, states) = witness::inputs(&batch, &sigs).unwrap();
    let layout = Layout::new(&statement).unwrap();
    let trace = layout.pack(&states);
    let tree = public::Tree::new(&batch).unwrap();
    let mut pos = 0;
    for row in 0..LOCAL {
        let run = layout.interval(row);
        assert_eq!(pos, run.start);
        for (rank, &slot) in tree.order.iter().enumerate() {
            let active = match row {
                94..126 => row - 94 < tree.votes[slot].levels,
                128..141 => row - 128 < tree.parents.len(),
                149.. => false,
                _ => true,
            };
            assert_eq!(active, rank < run.len());
            if active {
                assert_eq!(trace[pos], states[rank * LOCAL + row]);
                pos += 1;
            }
        }
    }
    assert_eq!(pos, layout.written());
    assert!(trace[pos..].iter().all(|state| *state == [0; 25]));
    let bytes = prove_states(&statement, &states).unwrap();
    assert!(Proof { bytes }.verify(&statement));
}

#[test]
fn joint_opening_binds_both_sides_of_the_crossing_parent_row() {
    // A single full-committee QC places the split inside the fourth
    // XMSS parent row. Both domains must agree with one global vote proof.
    let (batch, sigs) = generate(31, 1);
    let (statement, mut states) = witness::inputs(&batch, &sigs).unwrap();
    let layout = Layout::new(&statement).unwrap();
    assert_eq!(layout.domains, [2048, 1024]);
    let boundary = layout.domains[0];
    let parents = layout.interval(97);
    assert!(parents.contains(&(boundary - 1)) && parents.contains(&boundary));
    let proof = Proof {
        bytes: prove_states(&statement, &states).unwrap(),
    };
    assert!(proof.verify(&statement));

    // One root and one OOD evaluation precede the common wiring and
    // both reductions. No second root, extra opening or suffix is allowed.
    for range in [0..32, 32..56, 56..80] {
        let mut missing = proof.clone();
        missing.bytes.drain(range);
        assert!(!missing.verify(&statement));
    }
    let mut extra = proof.clone();
    extra.bytes.extend_from_within(0..32);
    assert!(!extra.verify(&statement));
    for pos in [0, 32, 56, proof.proof_bytes() / 2, proof.proof_bytes() - 1] {
        let mut changed = proof.clone();
        changed.bytes[pos] ^= 1;
        assert!(!changed.verify(&statement));
    }
    // Bypass preflight. All permutations are recomputed correctly, but
    // a parent on either side has the wrong public parameter.
    for pos in [boundary - 1, boundary] {
        let rank = pos - parents.start;
        states[rank * LOCAL + 97][0] ^= 1;
        let bytes = prove_states(&statement, &states).unwrap();
        assert!(!Proof { bytes }.verify(&statement));
        states[rank * LOCAL + 97][0] ^= 1;
    }
}

#[test]
fn joint_opening_verifies_reversed_and_aligned_windows_inside_the_head() {
    // Four validators make it inexpensive to exercise both ways of fitting
    // a second reduction inside one block, including non-power-of-two votes.
    for (qcs, head) in [(13, 4096), (25, 8192)] {
        let (batch, signatures) = generate(4, qcs);
        let statement = prepare(&batch).unwrap();
        let layout = Layout::new(&statement).unwrap();
        assert_eq!(layout.domains, [head, 1024]);
        let stack = StackLayout::new(&layout.domain_logs()).unwrap();
        assert_eq!(1 << stack.log, 64 * head);
        let proof = prove(&batch, &signatures).unwrap();
        assert!(proof.verify(&statement));
        let mut truncated = proof.clone();
        truncated.bytes.truncate(proof.proof_bytes() - 32);
        assert!(!truncated.verify(&statement));
    }
}
