//! Standalone proof body for the pinned q64 public host diagnostic.
//!
//! The outer Norito version identifies this one schedule. Two little-endian
//! lengths precede the upstream benchmark payload (prefix u16, opening u32).
//! Both NARG streams, the challenge lift and the packed projection are bytes
//! in the upstream proof. Always replay them in the original verifier.
use super::*;
use akita_zk::{
    AkitaZkPadCommitment, AkitaZkProof, CompletionProof, FusedSumcheckProof, ProductSumcheckProof,
    SigmaProofMessage,
};

// Local transport limits on the two variable-size transcripts.
const MAX_PREFIX: usize = 65535;
const MAX_OPENING: usize = 384 * 1024;
const LENGTHS: usize = 2 + 4;
const PAD_WORDS: usize = 32;
const MASKED_AUX: usize = 3;
const SIGMA_WORDS: usize = 32;
const FUSED_ROUNDS: usize = 21;
const GROUP_PROFILE: usize = 215;
const GROUP: usize = GROUP_PROFILE + 32 * 8;
const PRODUCT_ROUNDS: usize = 4;
const PROJECTION: usize = 707;

// Only the fixed 21-variable completion can be replayed here. Resolve
// both profiles from their admitted setup, independent of the wire bytes.
fn check_completion(z: &[u8], a: &[u8]) -> Option<()> {
    let chunk = ChunkedWitnessCfg::default_non_chunked();
    let layout = PolynomialGroupLayout::new(21, 1);
    let key = ScheduleLookupKey::single(layout);
    let cz = test_catalog::<CompletionFp64Z26>("q64-completion-z-21", chunk, || {
        plan_z_catalog::<CompletionFp64Z26>(21, chunk)
    });
    let p = cz.resolve_key(&key).ok()?.profiles().final_group;
    let ca = test_catalog::<CompletionFp64Aux2>("q64-completion-aux-21-21", chunk, || {
        plan_aux_catalog(21, 21, chunk, &cz)
    });
    let pre = ScheduleLookupKey {
        precommitteds: vec![p],
        ..key
    };
    let q = ca.resolve_key(&pre).ok()?.profiles().final_group;
    group(z, p)?;
    group(a, q)
}
const CLAIMS: usize = 32 + 8 * PAD_WORDS + 16 * (4 + MASKED_AUX);
const SIGMA: usize = 8 + 8 * SIGMA_WORDS + 32 + 32;
const PRODUCT: usize = 16 + 40 * PRODUCT_ROUNDS + 32;
const FUSED: usize = 56 * FUSED_ROUNDS + 32;
const FIXED: usize = LENGTHS + CLAIMS + SIGMA + 2 * GROUP + PROJECTION + 5 * 8 + PRODUCT + FUSED;
/// Maximum accepted proof body, including both length fields.
pub const MAX_BODY: usize = FIXED + MAX_PREFIX + MAX_OPENING;

fn size(prefix: usize, opening: usize) -> Option<usize> {
    if !(1..=MAX_PREFIX).contains(&prefix) || !(1..=MAX_OPENING).contains(&opening) {
        return None;
    }
    FIXED.checked_add(prefix)?.checked_add(opening)
}

fn take<'a>(s: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (v, rest) = s.split_at_checked(n)?;
    *s = rest;
    Some(v)
}

fn array<const N: usize>(s: &mut &[u8]) -> Option<[u8; N]> {
    take(s, N)?.try_into().ok()
}

fn read<T: AkitaDeserialize<Context = ()>>(s: &mut &[u8]) -> Option<T> {
    T::deserialize_with_mode(s, Compress::Yes, Validate::Yes, &()).ok()
}

fn write<T: AkitaSerialize>(out: &mut Vec<u8>, xs: &[T]) -> Option<()> {
    for x in xs {
        x.serialize_with_mode(&mut *out, Compress::Yes).ok()?;
    }
    Some(())
}

fn nonce(s: &mut &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(array(s)?))
}

fn write_rounds<const N: usize>(
    out: &mut Vec<u8>,
    rounds: &[[E; N]],
    nonces: &[Option<u64>],
) -> Option<()> {
    for (p, n) in rounds.iter().zip(nonces) {
        write(out, p)?;
        out.extend_from_slice(&(*n)?.to_le_bytes());
    }
    Some(())
}

fn rounds<const N: usize>(s: &mut &[u8], n: usize) -> Option<(Vec<[E; N]>, Vec<Option<u64>>)> {
    let mut polys = Vec::with_capacity(n);
    let mut nonces = Vec::with_capacity(n);
    for _ in 0..n {
        let mut poly = [E::zero(); N];
        for c in &mut poly {
            *c = read(s)?;
        }
        polys.push(poly);
        nonces.push(Some(nonce(s)?));
    }
    Some((polys, nonces))
}

fn group(bytes: &[u8], profile: akita_params::GroupCommitPhaseParams) -> Option<()> {
    if bytes.len() != GROUP {
        return None;
    }
    let mut src = bytes.get(GROUP_PROFILE..)?;
    let payload = akita_types::Commitment::<F>::deserialize_with_mode(
        &mut src,
        Compress::Yes,
        Validate::Yes,
        &32,
    )
    .ok()?;
    let g = akita_types::CommittedGroup::new(profile, payload).ok()?;
    let mut buf = Vec::new();
    write(&mut buf, &[g])?;
    (src.is_empty() && buf == bytes).then_some(())
}

/// Invalid in-memory shapes produce an empty, always rejected body.
pub fn encode(proof: &Proof) -> Vec<u8> {
    checked_encode(proof).unwrap_or_default()
}

fn checked_encode(p: &Proof) -> Option<Vec<u8>> {
    let sig = &p.akita_zk_proof.sigma;
    let c = &p.akita_zk_proof.completion;
    let (v, prod) = c.product_sumcheck.as_ref()?;
    let fused = &c.fused_sumcheck;
    let prefix = p.masked_prefix_narg.len();
    let opening = c.opening_proof.proof_bytes.len();
    let total = size(prefix, opening)?;
    let z = &c.root_commitment.cm_z_bytes;
    let aux = &c.root_commitment.cm_aux_bytes;
    if p.pad_commitment.payload.len() != PAD_WORDS
        || p.masked_evals.len() != 4
        || p.masked_auxiliary.len() != MASKED_AUX
        || sig.cm_t_fm.len() != SIGMA_WORDS
        || z.len() != GROUP
        || aux.len() != GROUP
        || c.packed_projection.len() != PROJECTION
        || prod.round_polys.len() != PRODUCT_ROUNDS
        || prod.round_nonces.len() != PRODUCT_ROUNDS
        || fused.round_polys.len() != FUSED_ROUNDS
        || fused.round_nonces.len() != FUSED_ROUNDS
    {
        return None;
    }
    check_completion(z, aux)?;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&u16::try_from(prefix).ok()?.to_le_bytes());
    out.extend_from_slice(&u32::try_from(opening).ok()?.to_le_bytes());
    out.extend_from_slice(&p.pad_commitment.run_salt);
    write(&mut out, &p.pad_commitment.payload)?;
    write(&mut out, &p.masked_evals)?;
    out.extend_from_slice(&p.masked_prefix_narg);
    write(&mut out, &p.masked_auxiliary)?;
    out.extend_from_slice(&sig.rho_pow_nonce?.to_le_bytes());
    write(&mut out, &sig.cm_t_fm)?;
    out.extend_from_slice(&sig.attempt_nonce);
    out.extend_from_slice(&sig.lift);
    out.extend_from_slice(z);
    out.extend_from_slice(aux);
    out.extend_from_slice(&c.packed_projection);
    out.extend_from_slice(&c.alpha_eval_nonce?.to_le_bytes());
    write(&mut out, &[*v])?;
    write_rounds(&mut out, &prod.round_polys, &prod.round_nonces)?;
    write(&mut out, &[prod.v_u, prod.v_w])?;
    for n in [
        c.lambda_nonce,
        c.eta_tau_pad_nonce,
        c.tau_aux_nonce,
        c.gamma_zeta_nonce,
    ] {
        out.extend_from_slice(&n?.to_le_bytes());
    }
    write_rounds(&mut out, &fused.round_polys, &fused.round_nonces)?;
    write(&mut out, &[fused.v_z, fused.v_aux])?;
    out.extend_from_slice(&c.opening_proof.proof_bytes);
    (out.len() == total).then_some(out)
}

/// Decode only the exact q64 schedule. The caller must verify the result.
pub fn decode(input: &[u8]) -> Option<Proof> {
    if input.len() > MAX_BODY {
        return None;
    }
    let mut s = input;
    let prefix = usize::from(u16::from_le_bytes(array(&mut s)?));
    let opening = usize::try_from(u32::from_le_bytes(array(&mut s)?)).ok()?;
    if size(prefix, opening)? != input.len() {
        return None;
    }

    // All vector lengths except these two are compile-time constants.
    let pad_commitment = AkitaZkPadCommitment {
        run_salt: array(&mut s)?,
        payload: (0..PAD_WORDS)
            .map(|_| read(&mut s))
            .collect::<Option<Vec<F>>>()?,
    };
    let masked_evals = (0..4).map(|_| read(&mut s)).collect::<Option<Vec<E>>>()?;
    let masked_prefix_narg = take(&mut s, prefix)?.to_vec();
    let masked_auxiliary = (0..MASKED_AUX)
        .map(|_| read(&mut s))
        .collect::<Option<Vec<E>>>()?;
    let sigma = SigmaProofMessage {
        rho_pow_nonce: Some(nonce(&mut s)?),
        cm_t_fm: (0..SIGMA_WORDS)
            .map(|_| read(&mut s))
            .collect::<Option<Vec<F>>>()?,
        attempt_nonce: array(&mut s)?,
        lift: array(&mut s)?,
    };
    let root_commitment = AkitaCompletionCommitment {
        cm_z_bytes: take(&mut s, GROUP)?.to_vec(),
        cm_aux_bytes: take(&mut s, GROUP)?.to_vec(),
    };
    let packed_projection = take(&mut s, PROJECTION)?.to_vec();
    let alpha_eval_nonce = Some(nonce(&mut s)?);
    let value: E = read(&mut s)?;
    let (round_polys, round_nonces) = rounds(&mut s, PRODUCT_ROUNDS)?;
    let prod = ProductSumcheckProof {
        round_polys,
        round_nonces,
        v_u: read(&mut s)?,
        v_w: read(&mut s)?,
    };
    let lambda_nonce = Some(nonce(&mut s)?);
    let eta_tau_pad_nonce = Some(nonce(&mut s)?);
    let tau_aux_nonce = Some(nonce(&mut s)?);
    let gamma_zeta_nonce = Some(nonce(&mut s)?);
    let (round_polys, round_nonces) = rounds(&mut s, FUSED_ROUNDS)?;
    let fused_sumcheck = FusedSumcheckProof {
        round_polys,
        round_nonces,
        v_z: read(&mut s)?,
        v_aux: read(&mut s)?,
    };
    let completion = CompletionProof {
        root_commitment,
        packed_projection,
        alpha_eval_nonce,
        product_sumcheck: Some((value, prod)),
        lambda_nonce,
        eta_tau_pad_nonce,
        tau_aux_nonce,
        gamma_zeta_nonce,
        fused_sumcheck,
        opening_proof: AkitaCompletionProof {
            proof_bytes: take(&mut s, opening)?.to_vec(),
        },
    };
    let proof = Proof {
        pad_commitment,
        masked_evals,
        masked_prefix_narg,
        masked_auxiliary,
        akita_zk_proof: AkitaZkProof { sigma, completion },
    };
    if !s.is_empty() || checked_encode(&proof)? != input {
        return None;
    }
    Some(proof)
}
