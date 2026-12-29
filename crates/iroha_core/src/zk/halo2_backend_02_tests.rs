// Lexically included by `zk::tests` to preserve the existing libtest paths.

// Chip-backed Poseidon circuits (IPA): commit-open and merkle2
#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2-ipa-poseidon",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_poseidon_commit_open_chip_ipa() {
    use halo2_proofs::{
        halo2curves::pasta::{EqAffine as Curve, Fp as Scalar},
        plonk::{VerifyingKey, keygen_pk, keygen_vk},
        poly::commitment::Params as _,
        transcript::{Blake2bWrite, Challenge255},
    };
    use rand_core_06::OsRng;

    // Params
    let k = 6u32;
    let params: PastaParams = pasta_params_new(k);

    // Keys for Poseidon-backed circuit
    let vk_h2: VerifyingKey<Curve> = keygen_vk(
        &params,
        &pasta_tiny::poseidon::CommitOpenPoseidon::default(),
    )
    .expect("vk");
    let pk = keygen_pk(
        &params,
        vk_h2.clone(),
        &pasta_tiny::poseidon::CommitOpenPoseidon::default(),
    )
    .expect("pk");

    // Create proof with 1 public instance (commitment)
    let mut transcript = Blake2bWrite::<_, Curve, Challenge255<Curve>>::init(vec![]);
    let insts: [&[&[Scalar]]; 1] = [&[&[{
        // Expected commitment as computed in-circuit
        // Constants must match the circuit: rc0=7, rc1=13; MDS [[2,3],[3,5]]; x^5 S-box
        let m = Scalar::from(11u64);
        let r = Scalar::from(31u64);
        let t0 = m + Scalar::from(7u64);
        let t1 = r + Scalar::from(13u64);
        let t0_2 = t0 * t0;
        let t0_4 = t0_2 * t0_2;
        let t0_5 = t0_4 * t0;
        let t1_2 = t1 * t1;
        let t1_4 = t1_2 * t1_2;
        let t1_5 = t1_4 * t1;
        let s0_v = Scalar::from(2u64) * t0_5 + Scalar::from(3u64) * t1_5;
        s0_v
    }][..]]];

    halo2_proofs::plonk::create_proof::<
        IPACommitmentScheme<Curve>,
        ProverIPA<'_, Curve>,
        Challenge255<Curve>,
        _,
        _,
        _,
    >(
        &params,
        &pk,
        &[pasta_tiny::poseidon::CommitOpenPoseidon::default()],
        &insts,
        OsRng,
        &mut transcript,
    )
    .expect("proof created");
    let proof_bytes = transcript.finalize();

    // ZK1 envelopes
    let mut vk_env = zk1::wrap_start();
    zk1::wrap_append_ipa_k(&mut vk_env, k);
    zk1::wrap_append_vk_pasta(&mut vk_env, &vk_h2);

    let mut proof_env = zk1::wrap_start();
    zk1::wrap_append_proof(&mut proof_env, &proof_bytes);
    zk1::wrap_append_instances_pasta_fp(insts[0][0], &mut proof_env);

    let backend = "halo2/pasta/ipa/tiny-commit-open";
    let vk_box = VerifyingKeyBox::new(backend.into(), vk_env);
    let prf_box = ProofBox::new(backend.into(), proof_env);
    assert!(super::verify_halo2_ipa(backend, &prf_box, Some(&vk_box)));
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2-ipa-poseidon",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_poseidon_merkle2_chip_ipa() {
    use halo2_proofs::{
        halo2curves::pasta::{EqAffine as Curve, Fp as Scalar},
        plonk::{VerifyingKey, keygen_pk, keygen_vk},
        poly::commitment::Params as _,
        transcript::{Blake2bWrite, Challenge255},
    };
    use rand_core_06::OsRng;

    let k = 6u32;
    let params: PastaParams = pasta_params_new(k);

    let vk_h2: VerifyingKey<Curve> =
        keygen_vk(&params, &pasta_tiny::poseidon::Merkle2Poseidon::default()).expect("vk");
    let pk = keygen_pk(
        &params,
        vk_h2.clone(),
        &pasta_tiny::poseidon::Merkle2Poseidon::default(),
    )
    .expect("pk");

    // Prepare expected root instance using the same poseidon path as circuit.
    let root = pasta_tiny::poseidon::merkle2_poseidon_sample_root();
    let insts: [&[&[Scalar]]; 1] = [&[&[root][..]]];

    let mut transcript = Blake2bWrite::<_, Curve, Challenge255<Curve>>::init(vec![]);
    halo2_proofs::plonk::create_proof::<
        IPACommitmentScheme<Curve>,
        ProverIPA<'_, Curve>,
        Challenge255<Curve>,
        _,
        _,
        _,
    >(
        &params,
        &pk,
        &[pasta_tiny::poseidon::Merkle2Poseidon::default()],
        &insts,
        OsRng,
        &mut transcript,
    )
    .expect("proof created");
    let proof_bytes = transcript.finalize();

    // ZK1 envelopes
    let mut vk_env = zk1::wrap_start();
    zk1::wrap_append_ipa_k(&mut vk_env, k);
    zk1::wrap_append_vk_pasta(&mut vk_env, &vk_h2);

    let mut proof_env = zk1::wrap_start();
    zk1::wrap_append_proof(&mut proof_env, &proof_bytes);
    zk1::wrap_append_instances_pasta_fp(insts[0][0], &mut proof_env);

    let backend = "halo2/pasta/ipa/tiny-merkle2";
    let vk_box = VerifyingKeyBox::new(backend.into(), vk_env);
    let prf_box = ProofBox::new(backend.into(), proof_env);
    assert!(super::verify_halo2_ipa(backend, &prf_box, Some(&vk_box)));
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
mod halo2_verify_matrix {
    use ff::PrimeField as _;
    use halo2_proofs::{
        halo2curves::pasta::{EqAffine as Curve, Fp as Scalar},
        plonk::{VerifyingKey, keygen_pk, keygen_vk},
        poly::ipa::{commitment::IPACommitmentScheme, multiopen::ProverIPA},
        transcript::{Blake2bWrite, Challenge255, TranscriptWriterBuffer as _},
    };
    use iroha_data_model::proof::{ProofBox, VerifyingKeyBox};
    use rand_core_06::OsRng;

    use super::super::{PastaParams, depth, pasta_params_new, poseidon_depth, zk1};
    use super::{backend_tag_anon_transfer_merkle, backend_tag_vote_bool_commit_merkle};

    struct IpaFixture {
        backend: String,
        vk_envelope: Vec<u8>,
        proof: Vec<u8>,
        instances: Vec<Scalar>,
    }

    impl IpaFixture {
        fn valid_envelope(&self) -> Vec<u8> {
            let mut envelope = zk1::wrap_start();
            zk1::wrap_append_proof(&mut envelope, &self.proof);
            append_instance_columns(&mut envelope, &self.instances);
            envelope
        }

        fn verify(&self, envelope: Vec<u8>) -> bool {
            let vk = VerifyingKeyBox::new(self.backend.clone().into(), self.vk_envelope.clone());
            let proof = ProofBox::new(self.backend.clone().into(), envelope);
            super::super::verify_halo2_ipa(&self.backend, &proof, Some(&vk))
        }
    }

    fn pow5(value: Scalar) -> Scalar {
        let squared = value * value;
        let fourth = squared * squared;
        fourth * value
    }

    fn merkle_compress(left: Scalar, right: Scalar) -> Scalar {
        Scalar::from(2u64) * pow5(left + Scalar::from(7u64))
            + Scalar::from(3u64) * pow5(right + Scalar::from(13u64))
    }

    fn merkle_root(mut leaf: Scalar, depth: usize) -> Scalar {
        for level in 0..depth {
            leaf = merkle_compress(leaf, Scalar::from(20 + level as u64));
        }
        leaf
    }

    fn vote_instances(depth: usize) -> [Scalar; 2] {
        let commit = merkle_compress(Scalar::from(1u64), Scalar::from(12_345u64));
        [commit, merkle_root(commit, depth)]
    }

    fn anon_commit(value: u64, randomness: u64) -> Scalar {
        Scalar::from(2u64) * pow5(Scalar::from(value))
            + Scalar::from(3u64) * pow5(Scalar::from(randomness))
            + Scalar::from(7u64)
    }

    fn anon_instances(depth: usize) -> [Scalar; 6] {
        let cm_in0 = anon_commit(7, 11);
        let cm_in1 = anon_commit(5, 13);
        let cm_out0 = anon_commit(6, 17);
        let cm_out1 = anon_commit(6, 19);
        let nullifier = anon_commit(1_234_567, 42);
        [
            cm_in0,
            cm_in1,
            cm_out0,
            cm_out1,
            nullifier,
            merkle_root(cm_in0, depth),
        ]
    }

    fn vk_envelope(k: u32, vk: &VerifyingKey<Curve>) -> Vec<u8> {
        let mut envelope = zk1::wrap_start();
        zk1::wrap_append_ipa_k(&mut envelope, k);
        zk1::wrap_append_vk_pasta(&mut envelope, vk);
        envelope
    }

    fn append_instance_columns(envelope: &mut Vec<u8>, instances: &[Scalar]) {
        let columns: Vec<&[Scalar]> = instances.iter().map(std::slice::from_ref).collect();
        zk1::wrap_append_instances_pasta_fp_cols(&columns, envelope);
    }

    fn plain_vote_depth8_fixture() -> IpaFixture {
        let k = 6u32;
        let params: PastaParams = pasta_params_new(k);
        let circuit = depth::VoteBoolCommitMerkle::<8>::default();
        let vk = keygen_vk(&params, &circuit).expect("vk");
        let pk = keygen_pk(&params, vk.clone(), &circuit).expect("pk");
        let instances = vote_instances(8);
        let columns: [&[Scalar]; 1] = [instances.as_slice()];
        let proof_instances: [&[&[Scalar]]; 1] = [&columns];
        let mut transcript = Blake2bWrite::<_, Curve, Challenge255<Curve>>::init(Vec::new());
        halo2_proofs::plonk::create_proof::<
            IPACommitmentScheme<Curve>,
            ProverIPA<'_, Curve>,
            Challenge255<Curve>,
            _,
            _,
            _,
        >(
            &params,
            &pk,
            &[depth::VoteBoolCommitMerkle::<8>::default()],
            &proof_instances,
            OsRng,
            &mut transcript,
        )
        .expect("proof created");
        IpaFixture {
            backend: backend_tag_vote_bool_commit_merkle(8, false),
            vk_envelope: vk_envelope(k, &vk),
            proof: transcript.finalize(),
            instances: instances.to_vec(),
        }
    }

    fn plain_anon_depth8_fixture() -> IpaFixture {
        let k = 7u32;
        let params: PastaParams = pasta_params_new(k);
        let circuit = depth::AnonTransfer2x2CommitMerkle::<8>::default();
        let vk = keygen_vk(&params, &circuit).expect("vk");
        let pk = keygen_pk(&params, vk.clone(), &circuit).expect("pk");
        let instances = anon_instances(8);
        let columns: [&[Scalar]; 1] = [instances.as_slice()];
        let proof_instances: [&[&[Scalar]]; 1] = [&columns];
        let mut transcript = Blake2bWrite::<_, Curve, Challenge255<Curve>>::init(Vec::new());
        halo2_proofs::plonk::create_proof::<
            IPACommitmentScheme<Curve>,
            ProverIPA<'_, Curve>,
            Challenge255<Curve>,
            _,
            _,
            _,
        >(
            &params,
            &pk,
            &[depth::AnonTransfer2x2CommitMerkle::<8>::default()],
            &proof_instances,
            OsRng,
            &mut transcript,
        )
        .expect("proof created");
        IpaFixture {
            backend: backend_tag_anon_transfer_merkle(8, false),
            vk_envelope: vk_envelope(k, &vk),
            proof: transcript.finalize(),
            instances: instances.to_vec(),
        }
    }

    #[derive(Clone, Copy)]
    enum ProofInputs {
        Public,
        Empty,
    }

    fn poseidon_vote_fixture<const DEPTH: usize>(proof_inputs: ProofInputs) -> IpaFixture {
        let k = 6u32;
        let params: PastaParams = pasta_params_new(k);
        let circuit = poseidon_depth::VoteBoolCommitMerklePoseidon::<DEPTH>::default();
        let vk = keygen_vk(&params, &circuit).expect("vk");
        let pk = keygen_pk(&params, vk.clone(), &circuit).expect("pk");
        let instances = vote_instances(DEPTH);
        let columns: [&[Scalar]; 1] = [instances.as_slice()];
        let proof_instances: [&[&[Scalar]]; 1] = [&columns];
        let create = |proof_instances: &[&[&[Scalar]]]| {
            let mut transcript = Blake2bWrite::<_, Curve, Challenge255<Curve>>::init(Vec::new());
            halo2_proofs::plonk::create_proof::<
                IPACommitmentScheme<Curve>,
                ProverIPA<'_, Curve>,
                Challenge255<Curve>,
                _,
                _,
                _,
            >(
                &params,
                &pk,
                &[poseidon_depth::VoteBoolCommitMerklePoseidon::<DEPTH>::default()],
                proof_instances,
                OsRng,
                &mut transcript,
            )
            .expect("proof created");
            transcript.finalize()
        };
        let proof = match proof_inputs {
            ProofInputs::Public => create(&proof_instances),
            ProofInputs::Empty => {
                let no_instances: [&[&[Scalar]]; 1] = [&[]];
                create(&no_instances)
            }
        };
        IpaFixture {
            backend: backend_tag_vote_bool_commit_merkle(DEPTH, true),
            vk_envelope: vk_envelope(k, &vk),
            proof,
            instances: instances.to_vec(),
        }
    }

    fn poseidon_anon_fixture<const DEPTH: usize>(proof_inputs: ProofInputs) -> IpaFixture {
        let k = 7u32;
        let params: PastaParams = pasta_params_new(k);
        let circuit = poseidon_depth::AnonTransfer2x2CommitMerklePoseidon::<DEPTH>::default();
        let vk = keygen_vk(&params, &circuit).expect("vk");
        let pk = keygen_pk(&params, vk.clone(), &circuit).expect("pk");
        let instances = anon_instances(DEPTH);
        let columns: [&[Scalar]; 1] = [instances.as_slice()];
        let proof_instances: [&[&[Scalar]]; 1] = [&columns];
        let create = |proof_instances: &[&[&[Scalar]]]| {
            let mut transcript = Blake2bWrite::<_, Curve, Challenge255<Curve>>::init(Vec::new());
            halo2_proofs::plonk::create_proof::<
                IPACommitmentScheme<Curve>,
                ProverIPA<'_, Curve>,
                Challenge255<Curve>,
                _,
                _,
                _,
            >(
                &params,
                &pk,
                &[poseidon_depth::AnonTransfer2x2CommitMerklePoseidon::<DEPTH>::default()],
                proof_instances,
                OsRng,
                &mut transcript,
            )
            .expect("proof created");
            transcript.finalize()
        };
        let proof = match proof_inputs {
            ProofInputs::Public => create(&proof_instances),
            ProofInputs::Empty => {
                let no_instances: [&[&[Scalar]]; 1] = [&[]];
                create(&no_instances)
            }
        };
        IpaFixture {
            backend: backend_tag_anon_transfer_merkle(DEPTH, true),
            vk_envelope: vk_envelope(k, &vk),
            proof,
            instances: instances.to_vec(),
        }
    }

    #[derive(Clone, Copy)]
    enum EnvelopeStep {
        Proof,
        TruncatedProof,
        Instances,
        ShortInstances,
        Unknown { tag: [u8; 4], len: u32, fill: u8 },
    }

    struct EnvelopeCase {
        id: &'static str,
        steps: &'static [EnvelopeStep],
        expected: bool,
    }

    fn append_truncated_proof(envelope: &mut Vec<u8>, proof: &[u8]) {
        envelope.extend_from_slice(b"PROF");
        envelope.extend_from_slice(&(proof.len() as u32).to_le_bytes());
        envelope.extend_from_slice(&proof[..proof.len().saturating_sub(1)]);
    }

    fn append_short_instances(envelope: &mut Vec<u8>, column_count: usize) {
        envelope.extend_from_slice(b"I10P");
        envelope.extend_from_slice(&(column_count as u32).to_le_bytes());
        envelope.extend_from_slice(&(1u32).to_le_bytes());
        envelope.extend_from_slice(&vec![0u8; 32 * (column_count / 2)]);
    }

    fn run_envelope_cases(label: &str, fixture: &IpaFixture, cases: &[EnvelopeCase]) {
        eprintln!("running {label}");
        for case in cases {
            let mut envelope = zk1::wrap_start();
            for step in case.steps {
                match *step {
                    EnvelopeStep::Proof => zk1::wrap_append_proof(&mut envelope, &fixture.proof),
                    EnvelopeStep::TruncatedProof => {
                        append_truncated_proof(&mut envelope, &fixture.proof);
                    }
                    EnvelopeStep::Instances => {
                        append_instance_columns(&mut envelope, &fixture.instances);
                    }
                    EnvelopeStep::ShortInstances => {
                        append_short_instances(&mut envelope, fixture.instances.len());
                    }
                    EnvelopeStep::Unknown { tag, len, fill } => {
                        envelope.extend_from_slice(&tag);
                        envelope.extend_from_slice(&len.to_le_bytes());
                        envelope.extend_from_slice(&vec![fill; len as usize]);
                    }
                }
            }
            assert_eq!(
                fixture.verify(envelope),
                case.expected,
                "{label} case {}",
                case.id
            );
        }
    }

    fn assert_valid(label: &str, fixture: &IpaFixture) {
        eprintln!("running {label}");
        assert!(fixture.verify(fixture.valid_envelope()), "{label}");
    }

    fn assert_rejected(label: &str, fixture: &IpaFixture, envelope: Vec<u8>) {
        eprintln!("running {label}");
        assert!(!fixture.verify(envelope), "{label}");
    }

    fn malformed_two_column_envelope(fixture: &IpaFixture) -> Vec<u8> {
        let mut envelope = zk1::wrap_start();
        zk1::wrap_append_proof(&mut envelope, &fixture.proof);
        envelope.extend_from_slice(b"I10P");
        envelope.extend_from_slice(&(2u32).to_le_bytes());
        envelope.extend_from_slice(&(1u32).to_le_bytes());
        envelope.extend_from_slice(&[0u8; 32]);
        envelope
    }

    fn truncated_empty_proof_envelope(fixture: &IpaFixture) -> Vec<u8> {
        let mut envelope = zk1::wrap_start();
        append_truncated_proof(&mut envelope, &fixture.proof);
        envelope
    }

    fn noncanonical_six_column_envelope(fixture: &IpaFixture) -> Vec<u8> {
        let mut envelope = zk1::wrap_start();
        zk1::wrap_append_proof(&mut envelope, &fixture.proof);
        envelope.extend_from_slice(b"I10P");
        envelope.extend_from_slice(&(6u32).to_le_bytes());
        envelope.extend_from_slice(&(1u32).to_le_bytes());
        for _ in 0..5 {
            envelope.extend_from_slice(Scalar::ZERO.to_repr().as_ref());
        }
        envelope.extend_from_slice(&[0xFFu8; 32]);
        envelope
    }

    fn invalid_instance_header_envelope(fixture: &IpaFixture) -> Vec<u8> {
        let mut envelope = zk1::wrap_start();
        zk1::wrap_append_proof(&mut envelope, &fixture.proof);
        envelope.extend_from_slice(b"I10P");
        envelope.extend_from_slice(&(0u32).to_le_bytes());
        envelope.extend_from_slice(&(1u32).to_le_bytes());
        envelope
    }

    const VOTE_DEPTH8_CASES: &[EnvelopeCase] = &[
        EnvelopeCase {
            id: "proof_instances",
            steps: &[EnvelopeStep::Proof, EnvelopeStep::Instances],
            expected: true,
        },
        EnvelopeCase {
            id: "instances_proof",
            steps: &[EnvelopeStep::Instances, EnvelopeStep::Proof],
            expected: true,
        },
        EnvelopeCase {
            id: "truncated_then_proof",
            steps: &[
                EnvelopeStep::TruncatedProof,
                EnvelopeStep::Proof,
                EnvelopeStep::Instances,
            ],
            expected: true,
        },
        EnvelopeCase {
            id: "proof_then_truncated",
            steps: &[
                EnvelopeStep::Proof,
                EnvelopeStep::TruncatedProof,
                EnvelopeStep::Instances,
            ],
            expected: false,
        },
        EnvelopeCase {
            id: "short_then_instances",
            steps: &[
                EnvelopeStep::Proof,
                EnvelopeStep::ShortInstances,
                EnvelopeStep::Instances,
            ],
            expected: true,
        },
        EnvelopeCase {
            id: "instances_then_short",
            steps: &[
                EnvelopeStep::Proof,
                EnvelopeStep::Instances,
                EnvelopeStep::ShortInstances,
            ],
            expected: false,
        },
        EnvelopeCase {
            id: "unknowns_around_proof",
            steps: &[
                EnvelopeStep::Unknown {
                    tag: *b"UKNW",
                    len: 0,
                    fill: 0xCC,
                },
                EnvelopeStep::Proof,
                EnvelopeStep::Unknown {
                    tag: *b"UKNW",
                    len: 3,
                    fill: 0xCC,
                },
                EnvelopeStep::Instances,
            ],
            expected: true,
        },
    ];

    const ANON_DEPTH8_CASES: &[EnvelopeCase] = &[
        EnvelopeCase {
            id: "proof_instances",
            steps: &[EnvelopeStep::Proof, EnvelopeStep::Instances],
            expected: true,
        },
        EnvelopeCase {
            id: "instances_proof",
            steps: &[EnvelopeStep::Instances, EnvelopeStep::Proof],
            expected: true,
        },
        EnvelopeCase {
            id: "truncated_then_proof",
            steps: &[
                EnvelopeStep::TruncatedProof,
                EnvelopeStep::Proof,
                EnvelopeStep::Instances,
            ],
            expected: true,
        },
        EnvelopeCase {
            id: "proof_then_truncated",
            steps: &[
                EnvelopeStep::Proof,
                EnvelopeStep::TruncatedProof,
                EnvelopeStep::Instances,
            ],
            expected: false,
        },
        EnvelopeCase {
            id: "short_then_instances",
            steps: &[
                EnvelopeStep::Proof,
                EnvelopeStep::ShortInstances,
                EnvelopeStep::Instances,
            ],
            expected: true,
        },
        EnvelopeCase {
            id: "instances_then_short",
            steps: &[
                EnvelopeStep::Proof,
                EnvelopeStep::Instances,
                EnvelopeStep::ShortInstances,
            ],
            expected: false,
        },
        EnvelopeCase {
            id: "unknowns_around_proof",
            steps: &[
                EnvelopeStep::Unknown {
                    tag: *b"UKNW",
                    len: 0,
                    fill: 0x99,
                },
                EnvelopeStep::Proof,
                EnvelopeStep::Unknown {
                    tag: *b"UKNW",
                    len: 3,
                    fill: 0x99,
                },
                EnvelopeStep::Instances,
            ],
            expected: true,
        },
    ];

    const VOTE_DEPTH16_CASES: &[EnvelopeCase] = &[
        EnvelopeCase {
            id: "proof_instances",
            steps: &[EnvelopeStep::Proof, EnvelopeStep::Instances],
            expected: true,
        },
        EnvelopeCase {
            id: "unknowns_around_proof",
            steps: &[
                EnvelopeStep::Unknown {
                    tag: *b"UNKN",
                    len: 3,
                    fill: 0xAD,
                },
                EnvelopeStep::Proof,
                EnvelopeStep::Unknown {
                    tag: *b"UNKN",
                    len: 7,
                    fill: 0xAD,
                },
                EnvelopeStep::Instances,
            ],
            expected: true,
        },
        EnvelopeCase {
            id: "truncated_unknown_proof_instances",
            steps: &[
                EnvelopeStep::TruncatedProof,
                EnvelopeStep::Unknown {
                    tag: *b"UNKN",
                    len: 2,
                    fill: 0xAD,
                },
                EnvelopeStep::Proof,
                EnvelopeStep::Instances,
            ],
            expected: true,
        },
        EnvelopeCase {
            id: "proof_short_instances",
            steps: &[EnvelopeStep::Proof, EnvelopeStep::ShortInstances],
            expected: false,
        },
        EnvelopeCase {
            id: "truncated_proof_instances",
            steps: &[EnvelopeStep::TruncatedProof, EnvelopeStep::Instances],
            expected: false,
        },
    ];

    const ANON_DEPTH16_CASES: &[EnvelopeCase] = &[
        EnvelopeCase {
            id: "proof_instances",
            steps: &[EnvelopeStep::Proof, EnvelopeStep::Instances],
            expected: true,
        },
        EnvelopeCase {
            id: "unknowns_around_proof",
            steps: &[
                EnvelopeStep::Unknown {
                    tag: *b"UKN2",
                    len: 4,
                    fill: 0x5A,
                },
                EnvelopeStep::Proof,
                EnvelopeStep::Unknown {
                    tag: *b"UKN2",
                    len: 8,
                    fill: 0x5A,
                },
                EnvelopeStep::Instances,
            ],
            expected: true,
        },
        EnvelopeCase {
            id: "truncated_proof_instances",
            steps: &[EnvelopeStep::TruncatedProof, EnvelopeStep::Instances],
            expected: false,
        },
        EnvelopeCase {
            id: "proof_short_instances",
            steps: &[EnvelopeStep::Proof, EnvelopeStep::ShortInstances],
            expected: false,
        },
    ];

    pub(super) fn run_halo2_verify_vote_bool_commit_merkle8_ipa() {
        let plain = plain_vote_depth8_fixture();
        assert_valid("halo2_verify_vote_bool_commit_merkle8_ipa", &plain);
    }

    pub(super) fn run_halo2_verify_anon_transfer_2x2_merkle8_ipa() {
        let plain = plain_anon_depth8_fixture();
        assert_valid("halo2_verify_anon_transfer_2x2_merkle8_ipa", &plain);
    }

    pub(super) fn run_halo2_verify_vote_bool_commit_merkle8_poseidon_ipa() {
        let poseidon = poseidon_vote_fixture::<8>(ProofInputs::Public);
        assert_valid(
            "halo2_verify_vote_bool_commit_merkle8_poseidon_ipa",
            &poseidon,
        );
    }

    pub(super) fn run_halo2_verify_vote_bool_commit_merkle8_poseidon_ipa_zk1_permutation_harness() {
        let poseidon = poseidon_vote_fixture::<8>(ProofInputs::Public);
        run_envelope_cases(
            "halo2_verify_vote_bool_commit_merkle8_poseidon_ipa_zk1_permutation_harness",
            &poseidon,
            VOTE_DEPTH8_CASES,
        );
    }

    pub(super) fn run_halo2_verify_vote_bool_commit_merkle8_poseidon_ipa_zk1_malformed_inst() {
        let poseidon = poseidon_vote_fixture::<8>(ProofInputs::Empty);
        assert_rejected(
            "halo2_verify_vote_bool_commit_merkle8_poseidon_ipa_zk1_malformed_inst",
            &poseidon,
            malformed_two_column_envelope(&poseidon),
        );
    }

    pub(super) fn run_halo2_verify_vote_bool_commit_merkle8_poseidon_ipa_zk1_truncated_prof() {
        let poseidon = poseidon_vote_fixture::<8>(ProofInputs::Empty);
        assert_rejected(
            "halo2_verify_vote_bool_commit_merkle8_poseidon_ipa_zk1_truncated_prof",
            &poseidon,
            truncated_empty_proof_envelope(&poseidon),
        );
    }

    pub(super) fn run_halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1() {
        let fixture = poseidon_vote_fixture::<16>(ProofInputs::Public);
        assert_valid(
            "halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1",
            &fixture,
        );
    }

    pub(super) fn run_halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1() {
        let fixture = poseidon_anon_fixture::<16>(ProofInputs::Public);
        assert_valid(
            "halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1",
            &fixture,
        );
    }

    pub(super) fn run_halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1_malformed_inst() {
        let fixture = poseidon_vote_fixture::<16>(ProofInputs::Empty);
        assert_rejected(
            "halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1_malformed_inst",
            &fixture,
            malformed_two_column_envelope(&fixture),
        );
    }

    pub(super) fn run_halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1_truncated_prof() {
        let fixture = poseidon_vote_fixture::<16>(ProofInputs::Empty);
        assert_rejected(
            "halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1_truncated_prof",
            &fixture,
            truncated_empty_proof_envelope(&fixture),
        );
    }

    pub(super) fn run_halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1_noncanonical() {
        let fixture = poseidon_anon_fixture::<16>(ProofInputs::Empty);
        assert_rejected(
            "halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1_noncanonical",
            &fixture,
            noncanonical_six_column_envelope(&fixture),
        );
    }

    pub(super) fn run_halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1_invalid_header() {
        let fixture = poseidon_anon_fixture::<16>(ProofInputs::Empty);
        assert_rejected(
            "halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1_invalid_header",
            &fixture,
            invalid_instance_header_envelope(&fixture),
        );
    }

    pub(super) fn run_halo2_verify_anon_transfer_2x2_merkle8_poseidon_ipa_zk1_permutation_harness()
    {
        let poseidon = poseidon_anon_fixture::<8>(ProofInputs::Public);
        run_envelope_cases(
            "halo2_verify_anon_transfer_2x2_merkle8_poseidon_ipa_zk1_permutation_harness",
            &poseidon,
            ANON_DEPTH8_CASES,
        );
    }

    pub(super) fn run_halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1_randomized_min() {
        let fixture = poseidon_vote_fixture::<16>(ProofInputs::Public);
        run_envelope_cases(
            "halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1_randomized_min",
            &fixture,
            VOTE_DEPTH16_CASES,
        );
    }

    pub(super) fn run_halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1_permutation_harness()
    {
        let fixture = poseidon_anon_fixture::<16>(ProofInputs::Public);
        run_envelope_cases(
            "halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1_permutation_harness",
            &fixture,
            ANON_DEPTH16_CASES,
        );
    }
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_vote_bool_commit_merkle8_ipa() {
    halo2_verify_matrix::run_halo2_verify_vote_bool_commit_merkle8_ipa();
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_anon_transfer_2x2_merkle8_ipa() {
    halo2_verify_matrix::run_halo2_verify_anon_transfer_2x2_merkle8_ipa();
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_vote_bool_commit_merkle8_poseidon_ipa() {
    halo2_verify_matrix::run_halo2_verify_vote_bool_commit_merkle8_poseidon_ipa();
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_vote_bool_commit_merkle8_poseidon_ipa_zk1_permutation_harness() {
    halo2_verify_matrix::halo2_verify_vote_bool_commit_merkle8_poseidon_ipa_zk1_permutation_harness(
    );
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_vote_bool_commit_merkle8_poseidon_ipa_zk1_malformed_inst() {
    halo2_verify_matrix::run_halo2_verify_vote_bool_commit_merkle8_poseidon_ipa_zk1_malformed_inst(
    );
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_vote_bool_commit_merkle8_poseidon_ipa_zk1_truncated_prof() {
    halo2_verify_matrix::run_halo2_verify_vote_bool_commit_merkle8_poseidon_ipa_zk1_truncated_prof(
    );
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1() {
    halo2_verify_matrix::run_halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1();
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1() {
    halo2_verify_matrix::run_halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1();
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1_malformed_inst() {
    halo2_verify_matrix::run_halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1_malformed_inst(
    );
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1_truncated_prof() {
    halo2_verify_matrix::run_halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1_truncated_prof(
    );
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1_noncanonical() {
    halo2_verify_matrix::run_halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1_noncanonical(
    );
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1_invalid_header() {
    halo2_verify_matrix::run_halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1_invalid_header();
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_anon_transfer_2x2_merkle8_poseidon_ipa_zk1_permutation_harness() {
    halo2_verify_matrix::run_halo2_verify_anon_transfer_2x2_merkle8_poseidon_ipa_zk1_permutation_harness();
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1_randomized_min() {
    halo2_verify_matrix::run_halo2_verify_vote_bool_commit_merkle16_poseidon_ipa_zk1_randomized_min(
    );
}

#[cfg(all(
    feature = "zk-halo2-ipa",
    feature = "zk-halo2",
    feature = "zk-halo2-ipa-poseidon"
))]
#[test]
fn halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1_permutation_harness() {
    halo2_verify_matrix::run_halo2_verify_anon_transfer_2x2_merkle16_poseidon_ipa_zk1_permutation_harness();
}
