//! Akita dense q64 coefficient commitments and masked batched opening.
//! Adapted from the upstream akita-zk standalone test (Apache-2.0 OR MIT).
//! TODO: constrain canonical digits, carries, padding and source equality in the proof.
//! Both payment openings are checked outside of recursive verification.
use super::*;
use akita_config::proof_optimized::fp64::{ExtensionField as E, Field as F};
use akita_serialization::{AkitaDeserialize, AkitaSerialize, Compress, Validate};
use akita_zk::backend::StandaloneZkOpeningProof;
use akita_zk::completion::{AkitaCompletionCommitment, AkitaCompletionProof};
use akita_zk::{CompletionFp64Aux2, CompletionFp64Z26, ProfileSetup, Q64Ext2Profile};
use jolt_field::{ExtField, Field};
use jolt_zk::masking::ZkError;
use shake::{ExtendableOutput, Shake256, Update, XofReader};
use std::time::Instant;
type Proof = StandaloneZkOpeningProof<F, AkitaCompletionCommitment, AkitaCompletionProof, E>;
const GOLDILOCKS: u64 = 0xffff_ffff_0000_0001;
const Q64: u64 = 0xffff_ffff_ffff_ffc5;
type Q64Completion = RealAkitaCompletionHarness<CompletionFp64Aux2>;

fn q64_completion(nz: usize, na: usize) -> Arc<Q64Completion> {
    let chunking = ChunkedWitnessCfg::default_non_chunked();
    let z = test_catalog(&format!("q64-completion-z-{nz}"), chunking, || {
        plan_z_catalog::<CompletionFp64Z26>(nz, chunking)
    });
    let aux = test_catalog(&format!("q64-completion-aux-{nz}-{na}"), chunking, || {
        plan_aux_catalog(nz, na, chunking, &z)
    });
    Arc::new(RealAkitaCompletionHarness::new(nz, na, z, aux))
}

fn standalone_zk_proof_wire_bytes<B: Field + CanonicalEncoding, E: ExtField<B>>(
    p: &StandaloneZkOpeningProof<B, AkitaCompletionCommitment, AkitaCompletionProof, E>,
) -> (usize, usize, usize, usize, usize, usize) {
    let f_bytes = (B::MODULUS_BITS as usize).div_ceil(8);
    let e_bytes = f_bytes * E::DEGREE;
    let pad_cm_b = p.pad_commitment.run_salt.len() + p.pad_commitment.payload.len() * f_bytes;
    let masked_claims_b = (p.masked_evals.len() + p.masked_auxiliary.len()) * e_bytes;
    let prefix_b = p.masked_prefix_narg.len();
    let sigma_b = p.akita_zk_proof.sigma.cm_t_fm.len() * f_bytes
        + p.akita_zk_proof.sigma.attempt_nonce.len()
        + p.akita_zk_proof.sigma.lift.len()
        + usize::from(p.akita_zk_proof.sigma.rho_pow_nonce.is_some()) * 8;
    let c = &p.akita_zk_proof.completion;
    let prod_sc_b = c.product_sumcheck.as_ref().map_or(0, |(_, sc)| {
        e_bytes
            + sc.round_polys.len() * 2 * e_bytes
            + sc.round_nonces.iter().filter(|n| n.is_some()).count() * 8
            + 2 * e_bytes
    });
    let fused_sc_b = c.fused_sumcheck.round_polys.len() * 3 * e_bytes
        + c.fused_sumcheck
            .round_nonces
            .iter()
            .filter(|n| n.is_some())
            .count()
            * 8
        + 2 * e_bytes;
    let pow_nonces_b = [
        c.alpha_eval_nonce,
        c.lambda_nonce,
        c.eta_tau_pad_nonce,
        c.tau_aux_nonce,
        c.gamma_zeta_nonce,
    ]
    .iter()
    .filter(|n| n.is_some())
    .count()
        * 8;
    let proj_and_sc_b = c.packed_projection.len() + prod_sc_b + fused_sc_b + pow_nonces_b;
    let akita_comp_b = c.root_commitment.cm_z_bytes.len()
        + c.root_commitment.cm_aux_bytes.len()
        + c.opening_proof.proof_bytes.len();
    let total = pad_cm_b + masked_claims_b + prefix_b + sigma_b + proj_and_sc_b + akita_comp_b;
    (
        total,
        pad_cm_b + masked_claims_b,
        prefix_b,
        sigma_b,
        proj_and_sc_b,
        akita_comp_b,
    )
}

#[path = "lift.rs"]
mod coeff;
#[path = "reduce.rs"]
mod reduce;
type Cfg = TestZkDense64;
const DIMS: [usize; 4] = [25, 23, 23, 13];

const SIZE: usize = 32768;
const COLS: [usize; 3] = [53, 10, 16];
type Raw = [u8; 2944];
use std::io::{Read, Write};
fn read_coeff(n: usize) -> Vec<u64> {
    let mut bytes = zeroize::Zeroizing::new(vec![0u8; n * 8]);
    std::io::stdin()
        .read_exact(&mut bytes)
        .expect("all coefficients");
    bytes
        .chunks_exact(8)
        .map(|b| {
            let x = u64::from_le_bytes(b.try_into().unwrap());
            assert!(x < GOLDILOCKS);
            x
        })
        .collect()
}
fn public(raw: &Raw) -> ([[u64; 2]; 2], [[u64; 2]; 81]) {
    let mut w = raw.chunks_exact(8).map(|b| {
        let x = u64::from_le_bytes(b.try_into().unwrap());
        assert!(x < GOLDILOCKS);
        x
    });
    let mut pair = || [w.next().unwrap(), w.next().unwrap()];
    let z = [pair(), pair()];
    let y = std::array::from_fn(|_| pair());
    assert_eq!(w.count(), 202);
    (z, y)
}
fn catalog(i: usize) -> TrustedScheduleCatalog<Cfg> {
    let rows: [&[u8]; 4] = [
        include_bytes!("catalogs/25-23-23-13-0.json"),
        include_bytes!("catalogs/25-23-23-13-1.json"),
        include_bytes!("catalogs/25-23-23-13-2.json"),
        include_bytes!("catalogs/25-23-23-13-3.json"),
    ];
    TrustedScheduleCatalog::from_artifact_bytes(rows[i], ChunkedWitnessCfg::default_non_chunked())
        .expect("admit embedded schedule")
}
fn random_table(v: &[u64], nv: usize, digit: bool) -> Vec<F> {
    let mut bytes = zeroize::Zeroizing::new([0u8; 8192]);
    let mut os = std::fs::File::open("/dev/urandom").unwrap();
    let mut i = bytes.len();
    let mut random = || loop {
        if i == bytes.len() {
            os.read_exact(&mut bytes[..]).unwrap();
            i = 0;
        }
        let w = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        i += 8;
        if w < Q64 {
            break F::from_u64(w);
        }
    };
    let mut out = Vec::with_capacity(1 << nv);
    let n = if digit { 4 * v.len() } else { v.len() };
    assert!(4 * n <= 1 << nv);
    for j in 0..n {
        let word = if digit {
            (v[j / 4] >> (16 * (j % 4))) & 65535
        } else {
            v[j]
        };
        out.extend([F::from_u64(word), random(), random(), random()]);
    }
    out.resize(1 << nv, F::zero());
    out
}
pub(super) fn run(index: usize) {
    let begin = Instant::now();
    let perform = matches!(index, 6 | 8);
    let mut xs: [Vec<u64>; 3] = std::array::from_fn(|_| Vec::new());
    let catalogs: [_; 4] = std::array::from_fn(catalog);
    let catalog = catalogs[3].clone();
    let scheme = AkitaCommitmentScheme::<Cfg>::new(catalog.clone());
    let setup = scheme
        .setup_prover(DIMS[0], 4)
        .expect("full dimension joint setup");
    let backend = CpuBackend::<F, E>::new(setup.expanded.clone()).unwrap();
    let mut cm = Vec::new();
    let mut groups: Vec<akita_types::CommittedGroup<F>> = Vec::new();
    let mut handles = Vec::new();
    let mut tables = Vec::new();
    let mut raw = [0; 2944];
    let mut commit_ms = 0.;
    for i in 0..4 {
        let table = if i < 3 {
            xs[i] = read_coeff(COLS[i] * SIZE);
            random_table(&xs[i], DIMS[i], true)
        } else {
            std::io::stdin().read_exact(&mut raw).unwrap();
            assert_eq!(std::io::stdin().read(&mut [0]).unwrap(), 0);
            let (z, ys) = public(&raw);
            let helper = coeff::prepare(&xs, z, &ys).expect("honest lift");
            assert_eq!(helper.len(), 162 * 12);
            if !perform {
                eprintln!("index={index} coefficients_bound=3 evals_checked=81 lift_only=true");
                return;
            }
            random_table(&helper, DIMS[i], false)
        };
        let polys = vec![akita_cpu_backend::DensePoly::from_field_evals(DIMS[i], &table).unwrap()];
        let source = backend.import_source(polys).unwrap();
        let pre;
        let ctx = if i == 3 {
            pre = akita_params::PrecommittedGroupProfiles::from_profiles(
                groups.iter().map(|g| *g.profile()).collect(),
            )
            .unwrap();
            GroupContext::scheduler_with_precommitted_groups(&pre)
        } else {
            GroupContext::scheduler_without_precommitted_groups()
        };
        let start = Instant::now();
        let output = backend
            .commit(&catalogs[i], &source, ctx)
            .expect("commit exact original table");
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        commit_ms += elapsed;
        let mut bytes = Vec::new();
        output
            .committed_group
            .serialize_with_mode(&mut bytes, Compress::Yes)
            .unwrap();
        eprintln!(
            "index={index} phase={i} nv={} raw_cm={} self_cm={} commit_ms={elapsed:.2}",
            DIMS[i],
            8 * output.committed_group.rows().coeff_len(),
            bytes.len()
        );
        groups.push(output.committed_group);
        handles.push(output.private_handle);
        cm.push(bytes);
        tables.push(table);
        if i < 3 {
            let payload = &cm[i][215..];
            assert_eq!(payload.len(), 256);
            let mut out = std::io::stdout().lock();
            out.write_all(&[1]).unwrap();
            out.write_all(payload).unwrap();
            out.flush().unwrap();
        }
    }
    drop(xs);
    let t = Instant::now();
    let (messages, evaluations) = reduce::prove(&raw, &cm, tables);
    let (points, factors, expected, hash) = reduce::replay(&raw, &cm, &messages);
    assert!(
        evaluations
            .iter()
            .zip(&factors)
            .fold(E::zero(), |a, (&x, &y)| a + x * y)
            == expected
    );
    eprintln!(
        "index={index} private_reduction=ok equations=1296 rounds={} elapsed_ms={:.1}",
        DIMS[0],
        t.elapsed().as_secs_f64() * 1000.
    );
    type P = Q64Ext2Profile;
    const D: usize = 64;
    const D1: usize = 64;
    const D2: usize = 32;
    const N: usize = Q64Ext2Profile::CRT_NUM_PRIMES;
    const NS: usize = Q64Ext2Profile::FIRST_MSG_SLICES;
    let (pad_dim, pad_rank) = (256usize, 5usize);

    let domain = hash.as_slice();
    let num_polys = 4;
    let zk_cfg = AkitaZkConfig::new(2, 7, 256).unwrap();
    let source_contract = Cfg::committed_source_contract().unwrap();

    let public_groups = groups.clone();
    let opening_data = akita_prover::SelectedProverOpeningData::from_committed_claims::<Cfg>(
        OpeningClaims::from_groups(
            groups
                .into_iter()
                .enumerate()
                .map(|(i, g)| {
                    PolynomialGroupClaims::new(points[i].clone(), vec![evaluations[i]], g).unwrap()
                })
                .collect(),
        )
        .unwrap(),
        handles,
        &catalog,
    )
    .unwrap();
    let selection = opening_data.selection();
    let resolved = catalog.resolve_selection(selection).unwrap();
    let prefix_ids = akita_config::required_setup_prefix_slot_ids_for_schedule(
        resolved.schedule(),
        opening_data.opening_layout(),
    )
    .unwrap();
    let prefixes = backend
        .import_setup_prefixes(&setup.prefix_slots, &prefix_ids)
        .unwrap();
    let verifier = scheme
        .verifier(scheme.setup_verifier(&setup).unwrap())
        .unwrap();

    // Build real ResidualCommitmentSetup using TwoLevelBinaryCompression for cm(u_res)!
    let admitted =
        AdmittedZkSchedule::new(resolved.schedule(), source_contract, Cfg::EXT_DEGREE).unwrap();
    let geometry = ResidualGeometry::new(admitted, <F as CanonicalEncoding>::MODULUS_BITS).unwrap();
    let cut_level_idx = zk_cfg.cut_level() as usize;
    let w_k_len = resolved.schedule().recursive_folds[cut_level_idx - 1].output_witness_len;
    let count_compression = TwoLevelBinaryCompression::<F, D1, D2, N>::from_expanded(
        Arc::clone(&setup.expanded),
        geometry.commitment_len().unwrap(),
    )
    .unwrap();

    // 1. Count masked prefix pads & operand_pads using the REAL 2-level binary compressor!
    let mut count_view = CommittedPadsView::counting();
    let _ = count_view.take(num_polys).unwrap();
    let placeholder_openings: MaskedOpeningClaims<E> = (0..num_polys)
        .map(|idx| AffineRow::masked(E::zero(), PadIndex(idx)))
        .collect();

    let make_statement = || {
        GroupBatchStatement::new(
            selection,
            OpeningClaims::from_groups(
                public_groups
                    .iter()
                    .enumerate()
                    .map(|(i, g)| {
                        PolynomialGroupClaims::new(points[i].clone(), vec![E::zero()], g).unwrap()
                    })
                    .collect(),
            )
            .unwrap(),
        )
        .unwrap()
    };
    let count_layout = verifier
        .count_masked_prefix(
            &mut count_view,
            make_statement(),
            placeholder_openings,
            &count_compression,
            BasisMode::Lagrange,
        )
        .expect("count_masked_prefix");
    let mut shape = OperandShapeDomain::new(count_view.used());
    count_layout.shape(&mut shape).expect("shape");
    let pad_layout = shape.layout().expect("pad layout");

    // 2. Build Whiteout setups + real Akita completion harness.
    let pad_params =
        PadCommitmentParams::new(P::MODULUS_PROFILE, pad_dim, pad_rank, &pad_layout).unwrap();
    let first_msg_len = SigmaWitnessLayout::required_v_len(Some(&geometry), &pad_params).unwrap();
    let required =
        required_zk_shared_matrix_elements(Some(&geometry), &pad_params, first_msg_len).unwrap();
    let expanded = if setup.expanded.shared_matrix().num_field_elements() >= required {
        Arc::clone(&setup.expanded)
    } else {
        Arc::new(
            AkitaExpandedSetup::derive_stream(
                setup.expanded.descriptor().setup_seed.clone(),
                required,
            )
            .unwrap(),
        )
    };
    let residual_setup_p =
        ResidualCommitmentSetup::new(geometry.clone(), Arc::clone(&expanded), w_k_len).unwrap();
    let residual_setup_v =
        ResidualCommitmentSetup::new(geometry, Arc::clone(&expanded), w_k_len).unwrap();
    let pad_setup_p = PadCommitmentSetup::from_expanded(
        Arc::clone(&expanded),
        pad_params,
        pad_layout.operand_pads.clone(),
    )
    .unwrap();
    let pad_setup_v = PadCommitmentSetup::from_expanded(
        Arc::clone(&expanded),
        pad_params,
        pad_layout.operand_pads.clone(),
    )
    .unwrap();
    let first_msg =
        FirstMessageCommitSetup::<F, D, D1, D2, N, NS>::from_expanded(expanded, first_msg_len)
            .unwrap();
    let wit_layout =
        SigmaWitnessLayout::compute(Some(&residual_setup_p), &pad_setup_p, &first_msg).unwrap();
    let residual_dim = zk_cfg.residual_ring_dimension();
    assert_eq!(
        wit_layout.ring_layout().0,
        [
            (0..wit_layout.pad_offset, residual_dim),
            (wit_layout.pad_offset..wit_layout.n_z, pad_dim),
        ]
    );
    // Include all witness and outer digits. Each operand pad has one
    // live coefficient per R₆₄ digit, while its other 63 coefficients vanish.
    let w_half = 1u128 << (residual_setup_p.geometry().witness_log_basis - 1);
    let t_half = 1u128 << (residual_setup_p.outer_log_basis() - 1);
    let constant_operand_zeros =
        pad_params.num_operand_pads * P::PAD_DIGITS_PER_BASE * P::EXT_DEGREE * 63;
    let live_pad_digits = wit_layout.pad_len - constant_operand_zeros;
    let b_sq = (residual_setup_p.w_k_len() as u128) * (w_half * w_half)
        + (residual_setup_p.t_hat_res_len() as u128) * (t_half * t_half)
        + ((residual_setup_p.r_res_len() + live_pad_digits) as u128) * 64;
    let sigma_params = SigmaParams::from_bounds::<P>(wit_layout.n_z, b_sq).unwrap();

    let nu_z = sigma_params.projection_plan.nu_z() as usize;
    let nu_aux = wit_layout.nu_aux;

    eprintln!("Tail setup={required}, nu_z={nu_z}, nu_aux={nu_aux}");
    let comp_harness = q64_completion(nu_z, nu_aux);

    let zk_setup_p = ProfileSetup::<F, E, _, D, D1, D2, N, NS>::new(
        pad_setup_p,
        Some(residual_setup_p),
        sigma_params.clone(),
        comp_harness.prover_pcs(),
    )
    .unwrap();
    let zk_setup_v = ProfileSetup::<F, E, _, D, D1, D2, N, NS>::new(
        pad_setup_v,
        Some(residual_setup_v),
        sigma_params,
        comp_harness.verifier_pcs(),
    )
    .unwrap();

    // Exercise the prover's own preparation with a cold multi-block residual.
    assert!(zk_setup_p.residual_setup().unwrap().live_blocks() > 1);

    let mut seed = [0u8; 32];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom").unwrap(), &mut seed)
        .unwrap();
    let mut rng = ChaCha20Rng::from_seed(seed);
    seed.fill(0);
    let prove_start = Instant::now();
    let (proof, timings) =
        akita_zk_prover::prove_standalone_zk_opening::<Cfg, _, _, _, _, _, _, _, _>(
            domain,
            setup.expanded.descriptor(),
            &catalog,
            &verifier.setup().expanded().descriptor().setup_seed,
            &backend,
            &prefixes,
            opening_data,
            &evaluations,
            &pad_layout,
            &zk_setup_p,
            BasisMode::Lagrange,
            &mut rng,
            |prefix, proved_stage2| {
                let mut tr = new_verifier_channel(domain, prefix.masked_prefix_narg);
                let (mut relation, residual) = akita_zk_verifier::lower_proved_standalone_prefix(
                    &verifier,
                    make_statement(),
                    num_polys,
                    &pad_layout,
                    &zk_setup_p,
                    prefix,
                    BasisMode::Lagrange,
                    &mut tr,
                    proved_stage2,
                )?;
                tr.check_eof().map_err(|_| ZkError::TranscriptRejected)?;

                relation
                    .affine
                    .push(terminal(&prefix.masked_evals, &factors, expected));
                Ok((relation, residual))
            },
        )
        .expect("prove the opening with its public evaluation row");
    let prove_ms = prove_start.elapsed().as_secs_f64() * 1000.;
    assert!(timings.akita_zk.sigma_attempts >= 1);
    let verify = |proof: &Proof, want: E| -> Result<(), ZkError> {
        let mut tr = new_verifier_channel(domain, &proof.masked_prefix_narg);
        let (mut relation, residual) = akita_zk_verifier::replay_standalone_prefix(
            &verifier,
            make_statement(),
            num_polys,
            &pad_layout,
            &zk_setup_v,
            &proof.prefix(),
            BasisMode::Lagrange,
            &mut tr,
        )?;

        relation
            .affine
            .push(terminal(&proof.masked_evals, &factors, want));
        akita_zk_verifier::VerifierBackend::verify_residual_inner(
            &zk_setup_v,
            &relation,
            &pad_layout,
            &proof.pad_commitment.payload,
            Some(&residual),
            &proof.akita_zk_proof,
            &mut tr,
        )?;
        tr.check_eof().map_err(|_| ZkError::TranscriptRejected)
    };
    let verify_start = Instant::now();
    verify(&proof, expected).expect("verify the expected value");
    let verify_ms = verify_start.elapsed().as_secs_f64() * 1000.;
    // Keep the transcript domain identical, varying only the affine row.
    assert!(verify(&proof, expected + E::one()).is_err());
    let mut changed = proof.clone();
    changed.masked_evals[0] += E::one();
    assert!(verify(&changed, expected).is_err());
    let (total, pad_claims, prefix, sigma, projection_and_sc, completion) =
        standalone_zk_proof_wire_bytes(&proof);
    let bytes = materialize(&proof);
    assert_eq!(bytes.len(), total);

    let c = &proof.akita_zk_proof.completion;
    let len: Vec<_> = cm.iter().map(Vec::len).collect();
    eprintln!("index={index} proof={total} groups={len:?} rounds={} pad_claims={pad_claims} prefix={prefix} sigma={sigma} projection_sumcheck={projection_and_sc} completion={completion} components={}",messages.len(),total+len.iter().sum::<usize>()+messages.len());
    eprintln!("index={index} masked={} aux={} pad={} z={} aux_bytes={} projection={} prod={} fused={} nested={} sigma_words={}",proof.masked_evals.len(),proof.masked_auxiliary.len(),proof.pad_commitment.payload.len(),c.root_commitment.cm_z_bytes.len(),c.root_commitment.cm_aux_bytes.len(),c.packed_projection.len(),c.product_sumcheck.as_ref().unwrap().1.round_polys.len(),c.fused_sumcheck.round_polys.len(),c.opening_proof.proof_bytes.len(),proof.akita_zk_proof.sigma.cm_t_fm.len());
    eprintln!("index={index} expected_test=pass masked_test=pass commit_ms={commit_ms:.2} prove_ms={prove_ms:.2} verify_ms={verify_ms:.2} total_ms={:.2}",begin.elapsed().as_secs_f64()*1000.);
    persist(index, cm, messages, &proof, bytes);
}
fn terminal(evals: &[E], weights: &[E], value: E) -> AffineRow<E> {
    assert_eq!(evals.len(), 4);
    assert_eq!(weights.len(), 4);
    (0..4).fold(AffineRow::constant(-value), |a, i| {
        a.add_scaled(&AffineRow::masked(evals[i], PadIndex(i)), weights[i])
    })
}
// Materialize the payload actually counted by the upstream bench on this fixed
// schedule. This is an independent byte count. It has no transport framing.
fn materialize(p: &Proof) -> Vec<u8> {
    fn encode<T: AkitaSerialize>(b: &mut Vec<u8>, data: &[T]) {
        for x in data {
            x.serialize_with_mode(&mut *b, Compress::Yes).unwrap();
        }
    }
    fn nonce(b: &mut Vec<u8>, n: Option<u64>) {
        if let Some(n) = n {
            b.extend_from_slice(&n.to_le_bytes());
        }
    }
    let mut b = p.pad_commitment.run_salt.to_vec();
    encode(&mut b, &p.pad_commitment.payload);
    encode(&mut b, &p.masked_evals);
    b.extend_from_slice(&p.masked_prefix_narg);
    encode(&mut b, &p.masked_auxiliary);
    let sigma = &p.akita_zk_proof.sigma;
    nonce(&mut b, sigma.rho_pow_nonce);
    encode(&mut b, &sigma.cm_t_fm);
    b.extend_from_slice(&sigma.attempt_nonce);
    b.extend_from_slice(&sigma.lift);
    let c = &p.akita_zk_proof.completion;
    b.extend_from_slice(&c.root_commitment.cm_z_bytes);
    b.extend_from_slice(&c.root_commitment.cm_aux_bytes);
    b.extend_from_slice(&c.packed_projection);
    nonce(&mut b, c.alpha_eval_nonce);
    if let Some((value, sc)) = &c.product_sumcheck {
        encode(&mut b, &[*value]);
        assert_eq!(sc.round_polys.len(), sc.round_nonces.len());
        for (poly, &n) in sc.round_polys.iter().zip(&sc.round_nonces) {
            encode(&mut b, poly);
            nonce(&mut b, n);
        }
        encode(&mut b, &[sc.v_u, sc.v_w]);
    }
    for n in [
        c.lambda_nonce,
        c.eta_tau_pad_nonce,
        c.tau_aux_nonce,
        c.gamma_zeta_nonce,
    ] {
        nonce(&mut b, n);
    }
    let sc = &c.fused_sumcheck;
    assert_eq!(sc.round_polys.len(), sc.round_nonces.len());
    for (poly, &n) in sc.round_polys.iter().zip(&sc.round_nonces) {
        encode(&mut b, poly);
        nonce(&mut b, n);
    }
    encode(&mut b, &[sc.v_z, sc.v_aux]);
    b.extend_from_slice(&c.opening_proof.proof_bytes);
    b
}

#[path = "reader.rs"]
mod reader;
#[path = "transport.rs"]
mod transport;
fn persist(index: usize, cm: Vec<Vec<u8>>, messages: Vec<u8>, p: &Proof, bytes: Vec<u8>) {
    let proof = reader::encode(p);
    assert!(proof.len() == 6 + bytes.len() && proof[6..] == bytes);
    let frame = transport::Frame {
        version: 1,
        group: cm.concat(),
        rounds: messages,
        proof,
    };
    let bytes = transport::encode(&frame).unwrap();
    transport::persist(&format!("payment-{index}.nrt"), &bytes).unwrap();
    eprintln!("index={index} bounded_norito={}", bytes.len());
}
fn parse_groups(cm: &[Vec<u8>]) -> Option<Vec<akita_types::CommittedGroup<F>>> {
    let mut groups = Vec::new();
    let mut pre = Vec::new();
    for (i, bytes) in cm.iter().enumerate() {
        let lookup = ScheduleLookupKey {
            precommitteds: if i == 3 { pre.clone() } else { vec![] },
            ..ScheduleLookupKey::single(PolynomialGroupLayout::new(DIMS[i], 1))
        };
        let cat = catalog(i);
        let profile = cat.resolve_key(&lookup).ok()?.profiles().final_group;
        let mut row = bytes.get(215..)?;
        if row.len() != 256 {
            return None;
        }
        let value = akita_types::Commitment::<F>::deserialize_with_mode(
            &mut row,
            Compress::Yes,
            Validate::Yes,
            &32,
        )
        .ok()?;
        if !row.is_empty() {
            return None;
        }
        let group = akita_types::CommittedGroup::new(profile, value).ok()?;
        let mut encoded = Vec::new();
        group
            .serialize_with_mode(&mut encoded, Compress::Yes)
            .ok()?;
        if &encoded != bytes {
            return None;
        }
        pre.push(profile);
        groups.push(group);
    }
    Some(groups)
}
fn check(raw: &Raw, data: &[u8]) -> Option<()> {
    let frame = transport::decode(data)?;
    let proof = reader::decode(&frame.proof)?;
    let cm: Vec<Vec<u8>> = frame.group.chunks_exact(471).map(<[u8]>::to_vec).collect();
    if cm.len() != 4 {
        return None;
    }
    let public_groups = parse_groups(&cm)?;
    let key = ScheduleLookupKey {
        precommitteds: public_groups[..3].iter().map(|g| *g.profile()).collect(),
        ..ScheduleLookupKey::single(PolynomialGroupLayout::new(DIMS[3], 1))
    };
    let mut messages = frame.rounds.as_slice();
    for _ in 0..DIMS[0] * 2 {
        E::deserialize_with_mode(&mut messages, Compress::Yes, Validate::Yes, &()).ok()?;
    }
    if !messages.is_empty() {
        return None;
    }
    let (points, factors, expected, hash) = reduce::replay(raw, &cm, &frame.rounds);
    let catalog = catalog(3);
    let scheme = AkitaCommitmentScheme::<Cfg>::new(catalog.clone());
    let setup = scheme.setup_prover(DIMS[0], 4).ok()?;
    let resolved = catalog.resolve_key(&key).ok()?;
    let selection = resolved.selection();
    type P = Q64Ext2Profile;
    const D: usize = 64;
    const D1: usize = 64;
    const D2: usize = 32;
    const N: usize = Q64Ext2Profile::CRT_NUM_PRIMES;
    const NS: usize = Q64Ext2Profile::FIRST_MSG_SLICES;
    let (pad_dim, pad_rank) = (256usize, 5usize);

    let domain = hash.as_slice();
    let num_polys = 4;
    let zk_cfg = AkitaZkConfig::new(2, 7, 256).unwrap();
    let source_contract = Cfg::committed_source_contract().unwrap();
    let verifier = scheme
        .verifier(scheme.setup_verifier(&setup).unwrap())
        .unwrap();

    // Build real ResidualCommitmentSetup using TwoLevelBinaryCompression for cm(u_res)!
    let admitted =
        AdmittedZkSchedule::new(resolved.schedule(), source_contract, Cfg::EXT_DEGREE).unwrap();
    let geometry = ResidualGeometry::new(admitted, <F as CanonicalEncoding>::MODULUS_BITS).unwrap();
    let cut_level_idx = zk_cfg.cut_level() as usize;
    let w_k_len = resolved.schedule().recursive_folds[cut_level_idx - 1].output_witness_len;
    let count_compression = TwoLevelBinaryCompression::<F, D1, D2, N>::from_expanded(
        Arc::clone(&setup.expanded),
        geometry.commitment_len().unwrap(),
    )
    .unwrap();

    // 1. Count masked prefix pads & operand_pads using the REAL 2-level binary compressor!
    let mut count_view = CommittedPadsView::counting();
    let _ = count_view.take(num_polys).unwrap();
    let placeholder_openings: MaskedOpeningClaims<E> = (0..num_polys)
        .map(|idx| AffineRow::masked(E::zero(), PadIndex(idx)))
        .collect();

    let make_statement = || {
        GroupBatchStatement::new(
            selection,
            OpeningClaims::from_groups(
                public_groups
                    .iter()
                    .enumerate()
                    .map(|(i, g)| {
                        PolynomialGroupClaims::new(points[i].clone(), vec![E::zero()], g).unwrap()
                    })
                    .collect(),
            )
            .unwrap(),
        )
        .unwrap()
    };
    let count_layout = verifier
        .count_masked_prefix(
            &mut count_view,
            make_statement(),
            placeholder_openings,
            &count_compression,
            BasisMode::Lagrange,
        )
        .expect("count_masked_prefix");
    let mut shape = OperandShapeDomain::new(count_view.used());
    count_layout.shape(&mut shape).expect("shape");
    let pad_layout = shape.layout().expect("pad layout");

    // 2. Build Whiteout setups + real Akita completion harness.
    let pad_params =
        PadCommitmentParams::new(P::MODULUS_PROFILE, pad_dim, pad_rank, &pad_layout).unwrap();
    let first_msg_len = SigmaWitnessLayout::required_v_len(Some(&geometry), &pad_params).unwrap();
    let required =
        required_zk_shared_matrix_elements(Some(&geometry), &pad_params, first_msg_len).unwrap();
    let expanded = if setup.expanded.shared_matrix().num_field_elements() >= required {
        Arc::clone(&setup.expanded)
    } else {
        Arc::new(
            AkitaExpandedSetup::derive_stream(
                setup.expanded.descriptor().setup_seed.clone(),
                required,
            )
            .unwrap(),
        )
    };
    let residual_setup_p =
        ResidualCommitmentSetup::new(geometry.clone(), Arc::clone(&expanded), w_k_len).unwrap();
    let residual_setup_v =
        ResidualCommitmentSetup::new(geometry, Arc::clone(&expanded), w_k_len).unwrap();
    let pad_setup_v = PadCommitmentSetup::from_expanded(
        Arc::clone(&expanded),
        pad_params,
        pad_layout.operand_pads.clone(),
    )
    .unwrap();
    let first_msg =
        FirstMessageCommitSetup::<F, D, D1, D2, N, NS>::from_expanded(expanded, first_msg_len)
            .unwrap();
    let wit_layout =
        SigmaWitnessLayout::compute(Some(&residual_setup_p), &pad_setup_v, &first_msg).unwrap();
    let residual_dim = zk_cfg.residual_ring_dimension();
    assert_eq!(
        wit_layout.ring_layout().0,
        [
            (0..wit_layout.pad_offset, residual_dim),
            (wit_layout.pad_offset..wit_layout.n_z, pad_dim),
        ]
    );
    // Include all witness and outer digits. Each operand pad has one
    // live coefficient per R₆₄ digit, while its other 63 coefficients vanish.
    let w_half = 1u128 << (residual_setup_p.geometry().witness_log_basis - 1);
    let t_half = 1u128 << (residual_setup_p.outer_log_basis() - 1);
    let constant_operand_zeros =
        pad_params.num_operand_pads * P::PAD_DIGITS_PER_BASE * P::EXT_DEGREE * 63;
    let live_pad_digits = wit_layout.pad_len - constant_operand_zeros;
    let b_sq = (residual_setup_p.w_k_len() as u128) * (w_half * w_half)
        + (residual_setup_p.t_hat_res_len() as u128) * (t_half * t_half)
        + ((residual_setup_p.r_res_len() + live_pad_digits) as u128) * 64;
    let sigma_params = SigmaParams::from_bounds::<P>(wit_layout.n_z, b_sq).unwrap();

    let nu_z = sigma_params.projection_plan.nu_z() as usize;
    let nu_aux = wit_layout.nu_aux;

    eprintln!("Tail setup={required}, nu_z={nu_z}, nu_aux={nu_aux}");
    let comp_harness = q64_completion(nu_z, nu_aux);

    let zk_setup_v = ProfileSetup::<F, E, _, D, D1, D2, N, NS>::new(
        pad_setup_v,
        Some(residual_setup_v),
        sigma_params,
        comp_harness.verifier_pcs(),
    )
    .unwrap();

    let verify = |proof: &Proof, want: E| -> Result<(), ZkError> {
        let mut tr = new_verifier_channel(domain, &proof.masked_prefix_narg);
        let (mut relation, residual) = akita_zk_verifier::replay_standalone_prefix(
            &verifier,
            make_statement(),
            num_polys,
            &pad_layout,
            &zk_setup_v,
            &proof.prefix(),
            BasisMode::Lagrange,
            &mut tr,
        )?;

        relation
            .affine
            .push(terminal(&proof.masked_evals, &factors, want));
        akita_zk_verifier::VerifierBackend::verify_residual_inner(
            &zk_setup_v,
            &relation,
            &pad_layout,
            &proof.pad_commitment.payload,
            Some(&residual),
            &proof.akita_zk_proof,
            &mut tr,
        )?;
        tr.check_eof().map_err(|_| ZkError::TranscriptRejected)
    };

    verify(&proof, expected).ok()?;
    Some(())
}
pub(super) fn verify(input: &str, path: &str, name: &str) {
    let bytes = transport::load(path, transport::CAP).unwrap();
    {
        let chunks = transport::load(name, 768).unwrap();
        assert_eq!(chunks.len(), 768);
        let f = transport::decode(&bytes).expect("invalid frame");
        assert!(
            f.group
                .chunks_exact(471)
                .take(3)
                .zip(chunks.chunks_exact(256))
                .all(|(group, signed)| &group[215..] == signed),
            "phase payload differs from signed parent"
        );
        eprintln!("signed_phase_payloads=3 matched=true");
    }
    let raw: Raw = transport::load(input, 2944).unwrap().try_into().unwrap();
    assert!(raw
        .chunks_exact(8)
        .all(|b| u64::from_le_bytes(b.try_into().unwrap()) < GOLDILOCKS));
    let begin = Instant::now();
    assert!(check(&raw, &bytes).is_some(), "invalid joint opening");
    eprintln!(
        "replay=accepted bytes={} elapsed_ms={:.2}",
        bytes.len(),
        begin.elapsed().as_secs_f64() * 1000.
    );
    let frame = transport::decode(&bytes).unwrap();
    assert!(transport::encode(&frame).unwrap() == bytes);
    assert!(transport::decode(&bytes[1..]).is_none());
    assert!(transport::decode(&bytes[..bytes.len() - 1]).is_none());
    assert!(transport::decode(&[&bytes[..], &[0][..]].concat()).is_none());
    assert!(transport::decode(&vec![0; transport::CAP + 1]).is_none());
    assert!(reader::decode(&frame.proof[1..]).is_none());
    for i in 0..4 {
        let mut changed = transport::decode(&bytes).unwrap();
        changed.group[471 * i] ^= 1;
        assert!(check(&raw, &transport::encode(&changed).unwrap()).is_none());
    }
    eprintln!("roundtrip=ok truncate=reject extra=reject oversized=reject profiles=4_rejected");
}
