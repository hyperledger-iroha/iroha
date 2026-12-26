//! Shared exact native encodings, context commitments and full claim decisions.
//!
//! These helpers do not establish artifact authority or authenticate operation
//! semantics. Fixed source owners still bind every proposed context digest/result.

use super::{
    Error,
    artifact::{KeyArtifact, source_descriptor},
};
use crate::{
    a_relation::{
        context::{ContextObjectSpec, ContextPlan},
        split::WCircuit,
    },
    omega::OmegaWitness,
    operation_relation::objects::{ObjectKind, signed_message_native},
    original_admission::OriginalAdmission,
    private_fold::PrivateFoldBytes,
    q_sigma::{QSigmaPlan, native::IncomingMode},
};
use ff::{Field, PrimeField};
use iroha_pasta::{
    Ep, Eq, Fp, Fq, PastaCurve,
    msm::MemoryBudget,
    poseidon::{PoseidonField, hash_with_domain},
};
use iroha_plonk::{
    DescriptorBinding, Protocol, ProverConfig, ProverRandomness, VerifyingKey,
    cs::{CurveV1, InstanceModeV1, InstanceType, ProofSuffixV1, TranscriptV2},
    frontend::Circuit,
    keys::{SourceAdmissionSealV2, SourceBoundViewV2, pk::artifact::ReadConfig},
    pcs::ipa::PinnedParams,
};
use iroha_plonk_gadgets::{
    bytes::{le_value, p_bytes_native},
    statement::foreign_limbs,
};
use iroha_plonk_recursion::{AccumulatorT, FoldConfig, FoldInput, K};

/// Canonical one-hot Accept, Trivial and Corrected words.
pub(super) fn mode_words(mode: IncomingMode) -> [Fp; 3] {
    match mode {
        IncomingMode::Accept => [Fp::ONE, Fp::ZERO, Fp::ZERO],
        IncomingMode::Trivial => [Fp::ZERO, Fp::ONE, Fp::ZERO],
        IncomingMode::Corrected => [Fp::ZERO, Fp::ZERO, Fp::ONE],
    }
}

/// Select an obligation without dropping its original challenges.
fn selection<C: PastaCurve>(
    params: &PinnedParams<C>,
    original: &FoldInput<C>,
    mode: IncomingMode,
    correction: C::AffineExt,
    budget: MemoryBudget,
    cancellation: Option<&iroha_pasta::CancellationToken>,
) -> Result<FoldInput<C>, Error> {
    iroha_pasta::CancellationToken::checkpoint(cancellation)?;
    Ok(match mode {
        IncomingMode::Accept => original.clone(),
        IncomingMode::Trivial => {
            AccumulatorT::trivial_cancellable(params, budget, cancellation)?.as_input()
        }
        IncomingMode::Corrected => {
            if correction == *original.g() {
                return Err(Error::Input);
            }
            FoldInput::from_normalized(correction, original.source_k(), *original.challenges())
                .map_err(|_| Error::Input)?
        }
    })
}

/// Select an obligation, fully decide it and return it for the fold that consumes it.
///
/// # Errors
/// A correction equal to the original, an undecidable selection, or cancellation
/// without a partial verdict.
pub(super) fn decided_selection<C: PastaCurve>(
    params: &PinnedParams<C>,
    original: &FoldInput<C>,
    mode: IncomingMode,
    correction: C::AffineExt,
    budget: MemoryBudget,
    cancellation: Option<&iroha_pasta::CancellationToken>,
) -> Result<FoldInput<C>, Error> {
    let selected = selection(params, original, mode, correction, budget, cancellation)?;
    selected.decide_cancellable(params, budget, cancellation)?;
    Ok(selected)
}

/// Fully decide the selection of an obligation that no fold of this chain consumes.
///
/// The terminal exports the original claim with its mode and correction instead, and Omega
/// selects and folds it. This decision only refuses an unusable witness before any proof work.
///
/// # Errors
/// As [`decided_selection`].
pub(super) fn decide_exported_selection<C: PastaCurve>(
    params: &PinnedParams<C>,
    original: &FoldInput<C>,
    mode: IncomingMode,
    correction: C::AffineExt,
    budget: MemoryBudget,
    cancellation: Option<&iroha_pasta::CancellationToken>,
) -> Result<(), Error> {
    selection(params, original, mode, correction, budget, cancellation)?
        .decide_cancellable(params, budget, cancellation)
        .map_err(Error::from)
}

/// Decode the exact plan-shaped Q accumulator export; the caller verifies Q first.
/// The fixed plan owns the slot count, source k and normalized challenge interval.
/// An own sigma is hard, so its verdict must be true; an incoming-only plan's
/// verdict is the incoming soft result and either value decodes.
pub(super) fn q_sigma_part(columns: &[Vec<Fq>], plan: &QSigmaPlan) -> Result<FoldInput<Eq>, Error> {
    if columns.len() != plan.instance_lengths().len()
        || columns.iter().map(Vec::len).ne(plan.instance_lengths())
    {
        return Err(Error::Input);
    }
    let [bounded, point, _, verdicts, source] = columns else {
        return Err(Error::Input);
    };
    if (plan.has_own() && verdicts[0] != Fq::ONE)
        || source.as_slice() != [Fq::from(u64::from(plan.part_source_k()))]
    {
        return Err(Error::Input);
    }
    let g = iroha_plonk::transcript::generator_from_coordinates::<Eq>(point[0], point[1])
        .map_err(|_| Error::Input)?;
    let u = bounded[plan.challenge_range()]
        .iter()
        .map(|v| Option::<Fp>::from(Fp::from_repr(v.to_repr())).ok_or(Error::Input))
        .collect::<Result<Vec<_>, _>>()?;
    FoldInput::from_normalized(
        g,
        plan.part_source_k(),
        u.try_into().map_err(|_| Error::Input)?,
    )
    .map_err(|_| Error::Input)
}

/// Prefix the exact original bytes with their checked LE32 length.
pub(super) fn frame(raw: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = u32::try_from(raw.len())
        .map_err(|_| Error::Input)?
        .to_le_bytes()
        .to_vec();
    out.extend(raw);
    Ok(out)
}

/// Hash the fixed signed object with its original four signature limbs.
pub(super) fn object_digest(kind: ObjectKind, raw: &[u8]) -> Result<Fp, Error> {
    let end = kind.body_len();
    if raw.len() != end + 64 {
        return Err(Error::Input);
    }
    let mut words = vec![signed_message_native(kind, &raw[..end])];
    for offset in [16, 0, 48, 32] {
        words.push(Fp::from_u128(u128::from_be_bytes(
            raw[end + offset..end + offset + 16]
                .try_into()
                .map_err(|_| Error::Input)?,
        )));
    }
    Ok(hash_with_domain(kind.object_domain(), &words))
}

/// Bind the one hard own receipt tape to Q0's single slot under the predecessor
/// payment key. A lean route carries the credential and its certificate by
/// continuity, so no other own slot exists. This performs no proof verification
/// or semantic admission; the caller must still verify Q and every circuit owner.
pub(super) fn check_hard_own_receipt(
    receipt: &[u8],
    columns: &[Vec<Fq>],
    payment_key: [Fp; 4],
) -> Result<(), Error> {
    check_hard_own_receipt_slot(receipt, columns, 1, payment_key)
}

/// Bind the hard own receipt tape to slot 0 of a merged signature leaf with
/// `slots` slots under the predecessor payment key. The other slots are incoming
/// soft objects: their owners bind them to the original tapes in the circuit, and
/// this own-authorization interface deliberately leaves them untouched.
pub(super) fn check_hard_own_receipt_slot(
    receipt: &[u8],
    columns: &[Vec<Fq>],
    slots: usize,
    payment_key: [Fp; 4],
) -> Result<(), Error> {
    let kind = ObjectKind::Receipt;
    if receipt.len() != kind.body_len() + 64 || receipt[..2] != 1_u16.to_le_bytes() {
        return Err(Error::Input);
    }
    let [public] = columns else {
        return Err(Error::Input);
    };
    if slots == 0
        || slots
            .checked_mul(crate::q_signature::SLOT_WORDS)
            .is_none_or(|words| public.len() != words)
    {
        return Err(Error::Input);
    }
    check_hard_slot(
        kind,
        receipt,
        payment_key,
        &public[..crate::q_signature::SLOT_WORDS],
    )
}

/// One exported hard slot: body digest, authorized key, raw signature limbs, verdict.
fn check_hard_slot(
    kind: ObjectKind,
    raw: &[u8],
    authorized: [Fp; 4],
    proved: &[Fq],
) -> Result<(), Error> {
    let end = kind.body_len();
    let mut expected = vec![signed_message_native(kind, &raw[..end])];
    expected.extend(authorized);
    for offset in [16, 0, 48, 32] {
        expected.push(Fp::from_u128(u128::from_be_bytes(
            raw[end + offset..end + offset + 16]
                .try_into()
                .map_err(|_| Error::Input)?,
        )));
    }
    expected.push(Fp::ONE);
    // Compare canonical integer representations, never a reducing Fq -> Fp map.
    if proved.len() != expected.len()
        || proved
            .iter()
            .zip(expected)
            .any(|(a, b)| a.to_repr() != b.to_repr())
    {
        return Err(Error::Input);
    }
    Ok(())
}

/// Append the exact full-k16 Pallas claim in native context word order.
pub(super) fn push_pallas(words: &mut Vec<Fp>, claim: &FoldInput<Ep>) -> Result<(), Error> {
    if claim.source_k() != 16 {
        return Err(Error::Input);
    }
    let (x, y) = iroha_plonk::transcript::generator_coordinates::<Ep>(claim.g());
    words.extend([Fp::from(16), x, y]);
    for u in claim.challenges() {
        words.extend(foreign_limbs(u).map(Fp::from_u128));
    }
    Ok(())
}

/// Encode Vesta point limbs and all normalized challenges in context word order.
pub(super) fn vesta_words(claim: &FoldInput<Eq>) -> Vec<Fp> {
    let (x, y) = iroha_plonk::transcript::generator_coordinates::<Eq>(claim.g());
    let mut words = Vec::with_capacity(20);
    for v in [x, y] {
        words.extend(foreign_limbs(&v).map(Fp::from_u128));
    }
    words.extend(claim.challenges());
    words
}

/// Derive the exact `D_A` digest from public18 and the full-k16 Pallas claim.
pub(super) fn terminal_digest(public: &[Fp; 18], pallas: &FoldInput<Ep>) -> Result<Fp, Error> {
    let mut words = public.to_vec();
    let mut claim = vec![];
    push_pallas(&mut claim, pallas)?;
    words.extend(&claim[1..]);
    Ok(hash_with_domain(crate::a_relation::LINEAGE_DOMAIN, &words))
}

/// Encode the canonical three-column Omega or W public input.
pub(super) fn omega_instances(digest: Fp, vesta: &AccumulatorT<Eq>) -> Result<Vec<Vec<Fq>>, Error> {
    let (x, y) = iroha_plonk::transcript::generator_coordinates::<Eq>(vesta.g());
    Ok(vec![
        vec![Option::<Fq>::from(Fq::from_repr(digest.to_repr())).ok_or(Error::Input)?],
        vec![x, y],
        vesta
            .challenges()
            .iter()
            .map(|v| Option::<Fq>::from(Fq::from_repr(v.to_repr())).ok_or(Error::Input))
            .collect::<Result<Vec<_>, _>>()?,
    ])
}

/// Verify an original proof and fully decide its generator opening.
///
/// # Errors
/// A failed proof or opening, or cancellation without a partial verdict.
pub(super) fn decided_opening<C: PastaCurve>(
    params: &PinnedParams<C>,
    binding: &DescriptorBinding,
    key: &VerifyingKey<C>,
    instances: &[Vec<C::ScalarExt>],
    proof: &[u8],
    budget: MemoryBudget,
    cancellation: Option<&iroha_pasta::CancellationToken>,
) -> Result<FoldInput<C>, Error>
where
    C::ScalarExt: PoseidonField,
    C::Base: PoseidonField,
{
    iroha_pasta::CancellationToken::checkpoint(cancellation)?;
    let claim = iroha_plonk::verifier::accumulate_generator_cancellable(
        params,
        binding,
        key,
        instances,
        proof,
        budget,
        cancellation,
    )?;
    let input =
        FoldInput::from_opening(*claim.g(), claim.challenges()).map_err(|_| Error::Proof)?;
    input.decide_cancellable(params, budget, cancellation)?;
    Ok(input)
}

/// Verify a proof in full, then fully decide its generator opening.
///
/// # Errors
/// A failed proof or opening, or cancellation without a partial verdict.
pub(super) fn verified_opening<C: PastaCurve>(
    params: &PinnedParams<C>,
    binding: &DescriptorBinding,
    key: &VerifyingKey<C>,
    instances: &[Vec<C::ScalarExt>],
    proof: &[u8],
    budget: MemoryBudget,
    cancellation: Option<&iroha_pasta::CancellationToken>,
) -> Result<FoldInput<C>, Error>
where
    C::ScalarExt: PoseidonField,
    C::Base: PoseidonField,
{
    iroha_plonk::verifier::verify_full_cancellable(
        params,
        binding,
        key,
        instances,
        proof,
        budget,
        cancellation,
    )?;
    decided_opening(params, binding, key, instances, proof, budget, cancellation)
}

/// Match a fixed original byte tape's context commitment exactly.
pub(super) fn exact_context(
    spec: ContextObjectSpec,
    digest: Fp,
    raw: &[u8],
) -> Result<[Fp; 3], Error> {
    if spec.tag == 0 || usize::try_from(spec.capacity).ok() != Some(raw.len()) {
        return Err(Error::Input);
    }
    let mut words = vec![
        Fp::from(u64::from(spec.tag)),
        Fp::from(u64::from(spec.capacity)),
    ];
    for chunk in frame(raw)?.chunks(31) {
        words.push(le_value(chunk).ok_or(Error::Input)?);
    }
    Ok([
        digest,
        Fp::from(u64::from(spec.capacity)),
        hash_with_domain(u64::from_le_bytes(*b"kgwctap1"), &words),
    ])
}

/// Match an active original tape, preserving every admitted length and byte.
pub(super) fn active_context(
    spec: ContextObjectSpec,
    digest: Fp,
    raw: &[u8],
) -> Result<[Fp; 3], Error> {
    let length = u32::try_from(raw.len()).map_err(|_| Error::Input)?;
    if spec.tag == 0 || length > spec.capacity {
        return Err(Error::Input);
    }
    let domain = u64::from_le_bytes(*b"kgwcact1");
    let words = [
        Fp::from(u64::from(spec.tag)),
        Fp::from(u64::from(spec.capacity)),
        Fp::from(u64::from(length)),
        p_bytes_native(domain, &frame(raw)?),
    ];
    Ok([
        digest,
        Fp::from(u64::from(length)),
        hash_with_domain(domain, &words),
    ])
}

/// Match typed internal words; this commitment is not an original byte tape.
pub(super) fn internal_context(spec: ContextObjectSpec, values: &[Fp]) -> Result<[Fp; 3], Error> {
    let count = u32::try_from(values.len()).map_err(|_| Error::Input)?;
    if spec.tag == 0 || count == 0 || count.checked_mul(32) != Some(spec.capacity) {
        return Err(Error::Input);
    }
    let mut words = vec![Fp::from(u64::from(spec.tag)), Fp::from(u64::from(count))];
    words.extend_from_slice(values);
    let digest = hash_with_domain(u64::from_le_bytes(*b"kgwciw_1"), &words);
    Ok([digest, Fp::from(u64::from(spec.capacity)), digest])
}

/// Bind one internal stage and current Pallas claim to the immutable source context.
pub(super) fn stage_digest(
    plan: &ContextPlan,
    stage: usize,
    context: Fp,
    current: &AccumulatorT<Ep>,
) -> Result<Fp, Error> {
    let ordinal = stage.checked_add(1).ok_or(Error::Input)?;
    if ordinal >= plan.stage_count() {
        return Err(Error::Input);
    }
    let mut words = vec![
        Fp::ONE,
        *plan.schema().get(1).ok_or(Error::Input)?,
        Fp::from(u64::try_from(ordinal).map_err(|_| Error::Input)?),
        context,
    ];
    push_pallas(&mut words, &current.as_input())?;
    Ok(hash_with_domain(
        u64::from_le_bytes(crate::a_relation::context::STAGE_DOMAIN),
        &words,
    ))
}

/// Encode the fixed internal A frame, retaining its part and the prescribed trivial slots.
pub(super) fn internal_public(digest: Fp, part: &FoldInput<Eq>) -> Result<Vec<Fp>, Error> {
    let mut words = vec![digest, Fp::from(u64::from(part.source_k()))];
    words.extend(vesta_words(part));
    let trivial = trivial_vesta_words()?;
    words.extend(&trivial);
    words.extend(&trivial);
    words.extend([Fp::ZERO, Fp::ONE, Fp::ZERO]);
    words.extend(&trivial[..4]);
    if words.len() != 69 {
        return Err(Error::Input);
    }
    Ok(words)
}

pub(super) const DESCRIPTOR_MAX_BYTES: usize = 1 << 20;
pub(super) const VERIFYING_KEY_MAX_BYTES: usize = 1 << 18;

/// Require one installed key to have its stage's exact compiled profile.
pub(super) fn artifact_metadata<C: PastaCurve>(
    artifact: &KeyArtifact<C>,
    curve: CurveV1,
    lengths: &[u32],
    types: &[InstanceType],
) -> Result<(), Error> {
    let binding = artifact.binding();
    let d = binding.descriptor();
    if binding.encoded().len() > DESCRIPTOR_MAX_BYTES
        || artifact.key().to_bytes().len() > VERIFYING_KEY_MAX_BYTES
        || d.k != 16
        || d.curve != curve
        || d.transcript != TranscriptV2::KagemushaPoseidonRp57Base
        || d.instance_mode != InstanceModeV1::Direct
        || d.proof_suffix != ProofSuffixV1::FoldedGenerator
        || d.instance_lengths.as_slice() != lengths
        || d.instance_types.as_deref() != Some(types)
    {
        return Err(Error::Artifact);
    }
    Ok(())
}

/// Reconstruct the unknown W source bound to one stage's exact A verifier. `C` and
/// `params` name the family's compiled source profile for every nonterminal A.
///
/// # Errors
/// Terminal or out-of-range stage, foreign source profile or invalid A verifier.
pub(super) fn wrapper_source<C: Circuit<Fp>>(
    context: &ContextPlan,
    vesta: &PinnedParams<Eq>,
    params: C::Params,
    stage: usize,
    binding: &DescriptorBinding,
    key: &VerifyingKey<Eq>,
) -> Result<WCircuit, Error> {
    if stage >= context.stage_count().saturating_sub(1)
        || binding != &source_descriptor::<C>(params).ok_or(Error::Artifact)?
    {
        return Err(Error::Artifact);
    }
    let allowed = key.kagemusha_digest(binding).map_err(|_| Error::Artifact)?;
    let length = Protocol::new(binding.descriptor())
        .map_err(|_| Error::Artifact)?
        .proof_length();
    WCircuit::new(
        context,
        stage,
        binding.clone(),
        vesta.clone(),
        vec![allowed],
        OmegaWitness {
            key: key.clone(),
            instances: vec![Fp::ZERO; 69],
            proof: vec![0; length],
            length: u32::try_from(length).map_err(|_| Error::Artifact)?,
            fold: PrivateFoldBytes::unknown(),
        },
    )
    .map(|source| source.without_witnesses())
    .map_err(|_| Error::Artifact)
}

/// Refuse an empty or over-limit original before decoding it.
fn original_bounds(original: &[u8], rows: usize, config: ReadConfig) -> Result<(), Error> {
    if original.is_empty() || original.len() > config.maximum_bytes || rows > config.maximum_rows {
        return Err(Error::Artifact);
    }
    Ok(())
}

/// Admit one original proving key against its compiled source and installed verifier.
/// The size bounds apply before `source` is built; only the compact seal survives.
///
/// # Errors
/// An empty or over-limit original, a changed source, another verifier, or cancellation.
pub(super) fn admit_original<C: PastaCurve, S: Circuit<C::ScalarExt>>(
    artifact: &KeyArtifact<C>,
    original: &[u8],
    params: &PinnedParams<C>,
    config: ReadConfig,
    admission: OriginalAdmission,
    cancellation: Option<&iroha_pasta::CancellationToken>,
    source: impl FnOnce() -> Result<S, Error>,
) -> Result<SourceAdmissionSealV2<C>, Error> {
    original_bounds(original, artifact.binding().n(), config)?;
    let key = admission.admit(
        original,
        artifact.binding(),
        artifact.key(),
        params,
        &source()?,
        config,
        cancellation,
    )?;
    artifact
        .require_source_bound(&key.view())
        .map_err(|_| Error::Artifact)?;
    let (_, _, seal) = key.into_parts();
    Ok(seal)
}

/// The pinned opening of the trivial Vesta accumulator.
pub(super) fn trivial_vesta_claim() -> Result<FoldInput<Eq>, Error> {
    let g = iroha_plonk::transcript::decode_point::<Eq>(
        &iroha_plonk_recursion::VESTA_TRIVIAL_GENERATOR,
    )
    .map_err(|_| Error::Artifact)?;
    FoldInput::<Eq>::from_normalized(g, 16, [Fp::ONE; K]).map_err(|_| Error::Artifact)
}

/// [`trivial_vesta_claim`] in native context word order.
pub(super) fn trivial_vesta_words() -> Result<Vec<Fp>, Error> {
    Ok(vesta_words(&trivial_vesta_claim()?))
}

/// Prove one A stage, verify the result in full and decide its opening.
pub(super) fn prove_a<Ci: Circuit<Fp>>(
    params: &PinnedParams<Eq>,
    key: &SourceBoundViewV2<'_, Eq>,
    circuit: &Ci,
    public: &[Fp],
    randomness: ProverRandomness,
    config: ProverConfig,
    budget: MemoryBudget,
) -> Result<(Vec<u8>, FoldInput<Eq>), Error> {
    let public = [public.to_vec()];
    let output = super::proving::prove(params, key, circuit, &public, randomness, config)?;
    let _self_verification = iroha_plonk::work_metrics::WorkTimer::start(
        iroha_plonk::work_metrics::WorkPhase::SelfVerify,
    );
    let opening = verified_opening(
        params,
        key.binding(),
        key.verifying_key(),
        &public,
        &output.proof,
        budget,
        config.cancellation,
    )?;
    Ok((output.proof, opening))
}

/// Give one stage's fold and proof the same signal: the proof's own, else the fold's.
pub(super) fn one_signal<'a>(
    fold: &'a FoldConfig,
    config: ProverConfig<'a>,
) -> (FoldConfig, ProverConfig<'a>) {
    let cancellation = config.cancellation.or(fold.cancellation.as_ref());
    let mut fold = fold.clone();
    fold.cancellation = cancellation.cloned();
    (
        fold,
        ProverConfig {
            cancellation,
            ..config
        },
    )
}

#[cfg(test)]
mod exact_original_tests;
#[cfg(test)]
mod tests;
