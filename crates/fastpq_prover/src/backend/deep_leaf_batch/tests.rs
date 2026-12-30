//! SHA3 bounded batches, exact shape errors and deterministic CPU parity.
use super::*;
use crate::backend::secret_polynomial::SecretPolynomial;
#[test]
fn bounded_leaf_batches_match_canonical_hashes_for_every_oracle_and_worker_count() {
    let binding = Context::new(b"SHA3 bounded leaf batch").unwrap();
    for threads in [1, 4] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                for oracle in [
                    Oracle::Row,
                    Oracle::QuotientAndMask,
                    Oracle::Fri(0),
                    Oracle::Fri(1),
                    Oracle::Fri(2),
                    Oracle::Fri(3),
                    Oracle::Fri(4),
                    Oracle::Terminal,
                ] {
                    let (_, _, leaves, width) = oracle.shape().unwrap();
                    for count in [1, leaves.min(CAPACITY)] {
                        let indices = (0..count).rev().collect::<Vec<_>>();
                        let mut payload = SecretPolynomial::<u8>::zeroed(count * width).unwrap();
                        for (i, word) in payload.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                            word.copy_from_slice(&(i as u64).to_le_bytes());
                        }
                        let mut outputs = SecretPolynomial::<[u8; 32]>::zeroed(count).unwrap();
                        hash(
                            &binding,
                            oracle,
                            &indices,
                            &payload,
                            width,
                            &mut outputs,
                            DigestExecutionV1::Cpu,
                        )
                        .unwrap();
                        for ((&i, bytes), actual) in indices
                            .iter()
                            .zip(payload.chunks_exact(width))
                            .zip(outputs.iter())
                        {
                            assert_eq!(
                                *actual,
                                binding
                                    .hash_leaf(
                                        oracle,
                                        u32::try_from(i).expect("bounded leaf index"),
                                        bytes
                                    )
                                    .unwrap()
                                    .into_bytes()
                            );
                        }
                        assert!(
                            payload_bytes(&binding, oracle, width, count, DigestExecutionV1::Cpu)
                                .unwrap()
                                > CAPACITY * (width + 32)
                        );
                    }
                }
            });
    }
}
#[test]
fn prepared_leaf_parent_and_shape_paths_have_the_same_canonical_hash() {
    let binding = Context::new(b"prepared SHA3 batch").unwrap();
    let left = Digest::from_bytes([0xff; 32]);
    let right = Digest::from_bytes([0x80; 32]);
    let frames = vec![
        binding
            .prepare_leaf(Oracle::QuotientAndMask, 3, &[0; 96])
            .unwrap(),
        binding
            .prepare_parent(Oracle::Row, 1, 7, left, right)
            .unwrap(),
    ];
    let mut output = SecretPolynomial::<[u8; 32]>::zeroed(2).unwrap();
    execute_prepared(&frames, &mut output, DigestExecutionV1::Cpu).unwrap();
    assert_eq!(
        output[0],
        binding
            .hash_leaf(Oracle::QuotientAndMask, 3, &[0; 96])
            .unwrap()
            .into_bytes()
    );
    assert_eq!(
        output[1],
        binding
            .hash_parent(Oracle::Row, 1, 7, left, right)
            .unwrap()
            .into_bytes()
    );
    assert!(execute_prepared(&[], &mut [], DigestExecutionV1::Cpu).is_err());
    assert!(execute_prepared(&frames, &mut output[..1], DigestExecutionV1::Cpu).is_err());
    for (indices, payload, width) in [
        (vec![], vec![], 96),
        (vec![0], vec![0; 95], 96),
        (vec![usize::MAX], vec![0; 96], 96),
        (vec![0], vec![], 0),
    ] {
        assert!(
            hash(
                &binding,
                Oracle::QuotientAndMask,
                &indices,
                &payload,
                width,
                &mut output[..1],
                DigestExecutionV1::Cpu
            )
            .is_err()
        );
    }
    let mut invalid = [0; 96];
    invalid[..8].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(
        hash(
            &binding,
            Oracle::QuotientAndMask,
            &[0],
            &invalid,
            96,
            &mut output[..1],
            DigestExecutionV1::Cpu
        )
        .is_err()
    );
}
#[cfg(feature = "fastpq-gpu")]
#[test]
fn device_planning_charges_the_live_submission_width() {
    let binding = Context::new(b"submission sizing").unwrap();
    let cpu = DigestExecutionV1::Cpu;
    let device = DigestExecutionV1::Device(crate::Digest384GpuBackendV1::Metal);
    let charge =
        |rows, mode| payload_bytes(&binding, Oracle::QuotientAndMask, 96, rows, mode).unwrap();
    let width = submission_capacity(device);
    assert_eq!(submission_capacity(cpu), CAPACITY);
    assert!(width > CAPACITY);
    assert_eq!(charge(1, device), charge(width, cpu));
    assert!(charge(width, device) > charge(CAPACITY, device));
    assert_eq!(charge(2 * width, device), charge(width, device));
}

#[cfg(all(feature = "fastpq-gpu", target_os = "macos"))]
#[test]
#[ignore = "requires actual Metal execution across a large commitment submission and its tail"]
fn actual_metal_leaf_and_parent_runs_preserve_indices_across_submissions() {
    let _lane = crate::backend::acquire_gpu_lane();
    let binding = Context::new(b"wide required-device runs").unwrap();
    let oracle = Oracle::QuotientAndMask;
    let execution = DigestExecutionV1::Device(crate::Digest384GpuBackendV1::Metal);
    let count = submission_capacity(execution) + 3;
    let mut right = SecretPolynomial::<[u8; 32]>::zeroed(count).unwrap();
    let index = |offset: usize| 3 + offset * 4;
    let pack = |offset: usize, bytes: &mut [u8]| {
        bytes.fill(0);
        bytes[..8].copy_from_slice(&(offset as u64).to_le_bytes());
        Ok(())
    };
    hash_run(&binding, oracle, 96, index, pack, &mut right, execution).unwrap();
    let left = [[7; 32]].repeat(count);
    let mut reference = Vec::with_capacity(count);
    for offset in 0..count {
        let mut body = [0; 96];
        pack(offset, &mut body).unwrap();
        let position = u32::try_from(index(offset)).unwrap();
        let leaf = binding.hash_leaf(oracle, position, &body).unwrap();
        assert_eq!(right[offset], leaf.into_bytes());
        reference.push(
            binding
                .hash_parent(oracle, 1, position, Digest::from_bytes(left[offset]), leaf)
                .unwrap()
                .into_bytes(),
        );
    }
    super::super::deep_parent_batch::hash_run_in_place(
        &binding, oracle, 1, 3, 4, &left, &mut right, execution,
    )
    .unwrap();
    assert_eq!(&right[..], reference);
}

#[cfg(feature = "fastpq-gpu")]
#[test]
fn unavailable_cuda_cannot_silently_use_poseidon_or_scalar_sha3() {
    assert!(
        preflight_execution(DigestExecutionV1::Device(
            crate::Digest384GpuBackendV1::Cuda
        ))
        .is_err()
    );
}
#[cfg(all(feature = "fastpq-gpu", target_os = "macos"))]
#[test]
#[ignore = "requires actual canonical SHA3 Metal execution for every proof oracle"]
fn actual_metal_leaf_batches_match_canonical_sha3_for_every_oracle() {
    let _lane = crate::backend::acquire_gpu_lane();
    let binding = Context::new(b"actual canonical Metal SHA3").unwrap();
    for oracle in [
        Oracle::Row,
        Oracle::QuotientAndMask,
        Oracle::Fri(0),
        Oracle::Fri(1),
        Oracle::Fri(2),
        Oracle::Fri(3),
        Oracle::Fri(4),
        Oracle::Terminal,
    ] {
        let (_, _, leaves, width) = oracle.shape().unwrap();
        for count in [1, 63, 64, 257, CAPACITY].map(|n| n.min(leaves)) {
            let indices = (0..count).rev().collect::<Vec<_>>();
            let mut bytes = SecretPolynomial::<u8>::zeroed(count * width).unwrap();
            for (i, chunk) in bytes.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                chunk.copy_from_slice(&(i as u64).to_le_bytes());
            }
            let mut actual = SecretPolynomial::<[u8; 32]>::zeroed(count).unwrap();
            hash(
                &binding,
                oracle,
                &indices,
                &bytes,
                width,
                &mut actual,
                DigestExecutionV1::Device(crate::Digest384GpuBackendV1::Metal),
            )
            .unwrap();
            for ((&index, body), actual) in indices
                .iter()
                .zip(bytes.chunks_exact(width))
                .zip(actual.iter())
            {
                assert_eq!(
                    *actual,
                    binding
                        .hash_leaf(
                            oracle,
                            u32::try_from(index).expect("bounded leaf index"),
                            body
                        )
                        .unwrap()
                        .into_bytes()
                );
            }
        }
    }
}

#[test]
fn overcapacity_leaf_and_prepared_batches_refuse_without_changing_outputs() {
    let binding = Context::new(b"SHA3 overcapacity original batch refusal").unwrap();
    let frames = (0..=CAPACITY)
        .map(|index| {
            binding
                .prepare_leaf(
                    Oracle::QuotientAndMask,
                    u32::try_from(index).expect("bounded leaf index"),
                    &[0; 96],
                )
                .unwrap()
        })
        .collect::<Vec<_>>();
    let mut output = SecretPolynomial::<[u8; 32]>::zeroed(CAPACITY + 1).unwrap();
    assert!(execute_prepared(&frames, &mut output, DigestExecutionV1::Cpu).is_err());
    assert!(output.iter().all(|bytes| *bytes == [0; 32]));
    assert!(
        hash(
            &binding,
            Oracle::QuotientAndMask,
            &[0; CAPACITY + 1],
            &vec![0; (CAPACITY + 1) * 96],
            96,
            &mut output,
            DigestExecutionV1::Cpu,
        )
        .is_err()
    );
    assert!(output.iter().all(|bytes| *bytes == [0; 32]));
}

#[test]
fn bounded_leaf_jobs_return_the_first_input_error_after_workers_finish() {
    let binding = Context::new(b"ordered SHA3 worker errors").unwrap();
    let mut malformed = [0; 96];
    malformed[..8].copy_from_slice(&u64::MAX.to_le_bytes());
    let malformed_error = binding
        .hash_leaf(Oracle::QuotientAndMask, 0, &malformed)
        .unwrap_err()
        .to_string();
    for threads in [1, 4] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                for malformed_first in [false, true] {
                    let indices = if malformed_first {
                        [0, usize::MAX]
                    } else {
                        [usize::MAX, 0]
                    };
                    let mut payload = SecretPolynomial::<u8>::zeroed(2 * 96).unwrap();
                    let offset = if malformed_first { 0 } else { 96 };
                    payload[offset..offset + 96].copy_from_slice(&malformed);
                    let mut output = SecretPolynomial::<[u8; 32]>::zeroed(2).unwrap();
                    let error = hash(
                        &binding,
                        Oracle::QuotientAndMask,
                        &indices,
                        &payload,
                        96,
                        &mut output,
                        DigestExecutionV1::Cpu,
                    )
                    .unwrap_err();
                    let expected = if malformed_first {
                        malformed_error.as_str()
                    } else {
                        "compact leaf index exceeds u32"
                    };
                    assert!(
                        matches!(error, Error::InvalidTraceShape { details } if details == expected)
                    );
                    assert!(output.iter().all(|value| *value == [0; 32]));
                }
            });
    }
}

/// Public word pattern of the leaf at one run offset.
fn run_payload(offset: usize, payload: &mut [u8]) -> Result<()> {
    for (word, bytes) in payload.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        *bytes = ((offset * 131 + word) as u64).to_le_bytes();
    }
    Ok(())
}

#[test]
fn leaf_runs_match_canonical_hashes_across_job_boundaries_and_worker_counts() {
    let binding = Context::new(b"SHA3 ordered leaf run").unwrap();
    for threads in [1, 4] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                for oracle in [
                    Oracle::Row,
                    Oracle::QuotientAndMask,
                    Oracle::Fri(0),
                    Oracle::Fri(4),
                    Oracle::Terminal,
                ] {
                    let (_, _, leaves, width) = oracle.shape().unwrap();
                    // One leaf, one whole job, a ragged tail and several jobs.
                    for count in [
                        1,
                        RUN_JOB_LEAVES,
                        RUN_JOB_LEAVES + 7,
                        5 * RUN_JOB_LEAVES + 1,
                    ] {
                        let count = count.min(leaves);
                        // A stride-three index keeps offsets and indices distinct.
                        let index = |offset: usize| (3 * offset) % leaves;
                        let mut outputs = SecretPolynomial::<[u8; 32]>::zeroed(count).unwrap();
                        hash_run(
                            &binding,
                            oracle,
                            width,
                            index,
                            run_payload,
                            &mut outputs,
                            DigestExecutionV1::Cpu,
                        )
                        .unwrap();
                        let mut payload = vec![0; width];
                        for (offset, actual) in outputs.iter().enumerate() {
                            run_payload(offset, &mut payload).unwrap();
                            let expected = binding
                                .hash_leaf(oracle, u32::try_from(index(offset)).unwrap(), &payload)
                                .unwrap();
                            assert_eq!(
                                *actual,
                                expected.into_bytes(),
                                "{oracle:?} offset {offset}"
                            );
                        }
                    }
                }
            });
    }
}

#[test]
fn leaf_runs_refuse_other_shapes_and_return_the_earliest_offset_error() {
    let binding = Context::new(b"SHA3 ordered leaf run errors").unwrap();
    let mut none = [[0; 32]; 0];
    let mut one = [[0x5a; 32]; 1];
    let index = |offset: usize| offset;
    for (leaf_bytes, output) in [(96, &mut none[..]), (0, &mut one[..])] {
        assert!(
            hash_run(
                &binding,
                Oracle::QuotientAndMask,
                leaf_bytes,
                index,
                run_payload,
                output,
                DigestExecutionV1::Cpu
            )
            .is_err()
        );
    }
    let mut oversized = SecretPolynomial::<[u8; 32]>::zeroed(MAX_RUN_LEAVES + 1).unwrap();
    assert!(
        hash_run(
            &binding,
            Oracle::QuotientAndMask,
            96,
            index,
            |_, _| panic!("an overlong run is refused before any leaf is packed"),
            &mut oversized,
            DigestExecutionV1::Cpu
        )
        .is_err()
    );
    // Two failing offsets in different jobs: the earlier one is reported,
    // whichever worker finishes first.
    let count = 4 * RUN_JOB_LEAVES;
    for threads in [1, 4] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                let mut outputs = SecretPolynomial::<[u8; 32]>::zeroed(count).unwrap();
                let error = hash_run(
                    &binding,
                    Oracle::QuotientAndMask,
                    96,
                    index,
                    |offset, payload| {
                        if offset == RUN_JOB_LEAVES + 3 || offset == 3 * RUN_JOB_LEAVES {
                            return Err(Error::QueryIndexOverflow { index: offset });
                        }
                        run_payload(offset, payload)
                    },
                    &mut outputs,
                    DigestExecutionV1::Cpu,
                )
                .unwrap_err();
                assert!(
                    matches!(error, Error::QueryIndexOverflow { index } if index == RUN_JOB_LEAVES + 3)
                );
            });
    }
}
