//! Exact encrypted evaluation of a padded affine normal form.
//!
//! The public plan selects packed routing or a proof schedule with 64 public
//! input broadcasts. Both use the same normalized 64-by-64 map and one packed
//! plaintext for all constant and initial-memory contributions. Every input
//! column, output row and memory lane participates even for zero coefficients.
//! The schedule is fixed before preparation and cannot change during execution.
//!
//! The single-key opener accepts only the result of the policy-bound evaluator.
//! It checks the generated key relation, bounded decryption phase and full
//! plaintext locally before committing the 64 padded slots for derivation.
//! The client prover can borrow fresh encryption coins inside the local
//! encryption callback. Neither the evaluator nor the ciphertext retains them.
//! Local policy binding checks the exact public key and evaluation key bytes.
//! The separate [`RamLfeBgvAffineSanitizerV1`] candidate rerandomizes
//! and floods before releasing a local result. The ordinary and public
//! proof schedules omit that transformation. Local binding cannot prove
//! key or input well-formedness, normalization or circuit privacy.
//! A decoded ciphertext's claimed fresh bound is not an input proof.
//! Production RAM-LFE refusals remain unchanged. Preparation must occur outside
//! an observable request; fixed operation shapes do not prove constant time.

use super::{
    HiddenRamFheProgram, RAM_LFE_V1_INPUT_SLOTS, RAM_LFE_V1_MAX_OUTPUTS,
    RAM_LFE_V1_NORMAL_INPUT_COLUMN, RAM_LFE_V1_NORMAL_LANE_COLUMN, RAM_LFE_V1_PLAINTEXT_MODULUS,
    RAM_LFE_V1_STATE_LANES, RamLfeAssociatedDataHashV1, RamLfeBgvInputErrorV1, RamLfeClassV1,
    RamLfeEncryptionKeyCommitmentV1, RamLfeError, RamLfeEvaluationKeyCommitmentV1,
    RamLfeExecutionContextIdV1, RamLfeFunctionIdV1, RamLfeFunctionIdentityV1,
    RamLfeInitialMemoryV1, RamLfeInitializedMemoryCommitmentV1, RamLfeInputCiphertextCommitmentV1,
    RamLfeNormalFormV1, RamLfeOpeningKeyCommitmentV1, RamLfeOrderedOutputV1,
    RamLfeOutputBlindingV1, RamLfeOutputCiphertextCommitmentV1, RamLfeOutputCommitmentV1,
    RamLfePolicyCommitmentV1, RamLfePolicyV1, RamLfeProfileIdV1, RamLfeProgramKeyV1,
    RamLfeReferenceInputV1, bgv_input::pack_reference_input, clearing::ClearingArray,
    ram_lfe_reference_normalize_v1,
};
use iroha_fhe::bgv::{
    BgvCandidate, BgvError, BgvProfile, CenteredPhase, Ciphertext, CiphertextShape,
    DecryptionKeyWitness, EvaluationKeys, GaloisKeyErrors, KeySet, Plaintext, PlaintextPrecision,
    PublicKey, SecretKey, SlotEncoding, SlotLinearBudget, SlotLinearError, SlotLinearLayout,
    SlotLinearMap, SlotLinearPlan, SlotLinearSegment, SwitchingKeyKind, cost::CostModel,
};
use sha3::{Digest as _, Sha3_384};
use std::{borrow::Cow, fmt};
use thiserror::Error;

mod sanitization;
pub use sanitization::RamLfeBgvAffineSanitizerV1;

const SLOTS: usize = 128;
const TRACE_STEPS: usize = 7;
type BroadcastGenerators = [u32; TRACE_STEPS];
const INPUT_COEFFICIENTS: usize = RAM_LFE_V1_MAX_OUTPUTS * RAM_LFE_V1_INPUT_SLOTS;
// Each output has one constant coefficient followed by the initial lane coefficients.
const MEMORY_COLUMNS: usize = 1 + RAM_LFE_V1_STATE_LANES;
const MEMORY_COEFFICIENTS: usize = RAM_LFE_V1_MAX_OUTPUTS * MEMORY_COLUMNS;
// The optimal 1-input/1-output 8-baby/16-giant routing split has 8 cached images,
// four giant ancestors and three immutable-add temporaries. Tighter noise can
// select a smaller split inside this same public residue bound.
const ROUTING_SCRATCH_CIPHERTEXTS: usize = 15;

/// Refusal of the unqualified affine BGV evaluation algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RamLfeBgvAffineErrorV1 {
    /// Only the affine class has an encrypted normal-form implementation here.
    #[error("BGV affine evaluation requires affine.v1")]
    ClassNotAffine,
    /// The full ring, modulus chains, roots and decomposition must match the review profile.
    #[error("affine evaluation requires the exact N32768/q6 F257 review parameters")]
    UnreviewedParameters,
    /// The algorithm requires F257 with 128 scalar slots.
    #[error("BGV affine evaluation requires 128 F257 slots")]
    UnsupportedProfile,
    /// The input must have the exact planned shape of a fresh encryption switched to the source level.
    #[error("BGV affine input does not have the required encryption shape")]
    InputShape,
    /// The operation or prepared coefficients require another public schedule.
    #[error("BGV affine schedule mismatch")]
    ScheduleMismatch,
    /// A shared routing allocation, geometry or arithmetic check failed.
    #[error(transparent)]
    Routing(#[from] SlotLinearError),
    /// An underlying profile, key, arithmetic or noise admission check failed.
    #[error(transparent)]
    Bgv(#[from] BgvError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AffineSchedule {
    Packed(Box<SlotLinearPlan<1, 1>>),
    /// Exact output shape of one public input broadcast.
    Proof(CiphertextShape),
}

/// Public noise and operation shape of the complete padded affine evaluation.
///
/// The plan contains no program, initialized lanes, input plaintext or secret
/// coefficients. A successfully planned profile holds every affine normal form
/// on a well-formed fresh encryption under this arithmetic schedule. This does
/// not include a circuit-privacy sanitizer, proof or end-to-end resource claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RamLfeBgvAffinePlanV1 {
    identity: [u8; 32],
    input: CiphertextShape,
    output: CiphertextShape,
    galois: BroadcastGenerators,
    schedule: AffineSchedule,
}

impl RamLfeBgvAffinePlanV1 {
    // Compare all canonical parameters rather than trusting the supplied degree,
    // limb counts or a caller-provided estimate. This permits local evaluation
    // only. It cannot authorize an encrypted backend in the policy registry.
    fn require_review_parameters(profile: &BgvProfile) -> Result<(), RamLfeBgvAffineErrorV1> {
        let expected = BgvCandidate::AffineF257
            .review_parameters()
            .map_err(BgvError::from)?;
        if profile.parameters() != &expected {
            return Err(RamLfeBgvAffineErrorV1::UnreviewedParameters);
        }
        Ok(())
    }

    /// Plan packed routing at the lowest admissible level for a fresh input.
    /// Each request switches to this public level once before routing.
    ///
    /// # Errors
    /// Returns the profile, layout or noise refusals of [`Self::at_level`].
    pub fn new(
        profile: &BgvProfile,
        precision: PlaintextPrecision,
    ) -> Result<Self, RamLfeBgvAffineErrorV1> {
        Self::require_review_parameters(profile)?;
        Self::plan_arithmetic(profile, precision)
    }

    fn plan_arithmetic(
        profile: &BgvProfile,
        precision: PlaintextPrecision,
    ) -> Result<Self, RamLfeBgvAffineErrorV1> {
        for level in 0..profile.top_level() {
            match Self::plan_arithmetic_at_level(profile, precision, level) {
                Ok(mut plan) => {
                    plan.input = profile.plan_fresh(precision)?;
                    return Ok(plan);
                }
                Err(
                    RamLfeBgvAffineErrorV1::Bgv(BgvError::NoiseBudgetExceeded { .. })
                    | RamLfeBgvAffineErrorV1::Routing(SlotLinearError::Bgv(
                        BgvError::NoiseBudgetExceeded { .. },
                    )),
                ) => {}
                Err(error) => return Err(error),
            }
        }
        Self::plan_arithmetic_at_level(profile, precision, profile.top_level())
    }

    /// Plan packed routing at a public source level, including the complete transfer
    /// from fresh encryption through modulus switching, routing and the memory sum.
    /// All tapes at this level share the same layout, bounds and key set.
    ///
    /// # Errors
    /// Rejects parameters outside the review profile, an incompatible encoding,
    /// an invalid source level or an
    /// intermediate noise bound that exceeds the available modulus.
    pub fn at_level(
        profile: &BgvProfile,
        precision: PlaintextPrecision,
        source_level: usize,
    ) -> Result<Self, RamLfeBgvAffineErrorV1> {
        Self::require_review_parameters(profile)?;
        Self::plan_arithmetic_at_level(profile, precision, source_level)
    }

    fn plan_arithmetic_at_level(
        profile: &BgvProfile,
        precision: PlaintextPrecision,
        source_level: usize,
    ) -> Result<Self, RamLfeBgvAffineErrorV1> {
        let (encoding, galois) = Self::encoding(profile, precision)?;
        let input = profile.plan_switch_to_level(&profile.plan_fresh(precision)?, source_level)?;
        Self::plan_packed(profile, input, encoding, galois)
    }

    fn encoding(
        profile: &BgvProfile,
        precision: PlaintextPrecision,
    ) -> Result<(SlotEncoding, BroadcastGenerators), RamLfeBgvAffineErrorV1> {
        if precision.modulus() != u64::from(RAM_LFE_V1_PLAINTEXT_MODULUS) {
            return Err(RamLfeBgvAffineErrorV1::UnsupportedProfile);
        }
        let encoding = SlotEncoding::new(profile, precision)?;
        if encoding.slots() != SLOTS {
            return Err(RamLfeBgvAffineErrorV1::UnsupportedProfile);
        }
        let galois = encoding
            .broadcast_elements()
            .try_into()
            .map_err(|_| RamLfeBgvAffineErrorV1::UnsupportedProfile)?;
        Ok((encoding, galois))
    }

    fn plan_packed(
        profile: &BgvProfile,
        input: CiphertextShape,
        encoding: SlotEncoding,
        galois: BroadcastGenerators,
    ) -> Result<Self, RamLfeBgvAffineErrorV1> {
        let source_level = input.level();
        let residue_bytes =
            usize::try_from(CostModel::new(profile).ciphertext_residue_bytes(source_level, 2)?)
                .map_err(|_| SlotLinearError::GeometryOverflow)?;
        let layout_bytes =
            SlotLinearLayout::<1, 1>::metadata_bytes_for(SLOTS, RAM_LFE_V1_MAX_OUTPUTS)?;
        let layout = SlotLinearLayout::new(
            SLOTS,
            (0..=SLOTS)
                .map(|row| row.min(RAM_LFE_V1_MAX_OUTPUTS))
                .collect(),
            vec![SlotLinearSegment::new(0, RAM_LFE_V1_INPUT_SLOTS, 1); RAM_LFE_V1_MAX_OUTPUTS],
            layout_bytes,
        )?;
        let routing = SlotLinearPlan::with_layout(
            profile,
            std::array::from_ref(&input),
            layout,
            SlotLinearBudget {
                coefficient_bytes: INPUT_COEFFICIENTS * std::mem::size_of::<u16>(),
                layout_metadata_bytes: layout_bytes,
                preparation_scratch_bytes: (SLOTS + 1) * std::mem::size_of::<u32>(),
                output_residue_bytes: residue_bytes,
                scratch_residue_bytes: residue_bytes
                    .checked_mul(ROUTING_SCRATCH_CIPHERTEXTS)
                    .ok_or(SlotLinearError::GeometryOverflow)?,
            },
        )?;
        let output =
            profile.plan_add_plain(&routing.output_shapes()[0], encoding.vector_bound())?;
        Ok(Self {
            identity: *profile.identity(),
            input,
            output,
            galois,
            schedule: AffineSchedule::Packed(Box::new(routing)),
        })
    }

    /// Plan the proof's 64 public broadcasts on the exact affine review profile.
    ///
    /// Accepts a fresh top-level ciphertext. The first level that admits all
    /// broadcasts, column products, accumulation and offset addition is fixed
    /// by the public profile. This plan grants no proof or admission authority.
    ///
    /// # Errors
    /// Rejects any other parameter set or a schedule that exceeds capacity.
    pub fn for_proof(profile: &BgvProfile) -> Result<Self, RamLfeBgvAffineErrorV1> {
        Self::require_review_parameters(profile)?;
        Self::plan_proof(profile)
    }

    fn plan_proof(profile: &BgvProfile) -> Result<Self, RamLfeBgvAffineErrorV1> {
        Self::plan_broadcasts(profile, 0)
    }

    fn plan_broadcasts(
        profile: &BgvProfile,
        minimum_level: usize,
    ) -> Result<Self, RamLfeBgvAffineErrorV1> {
        let precision = profile.master_plaintext();
        let (encoding, galois) = Self::encoding(profile, precision)?;
        let input = profile.plan_fresh(precision)?;
        let at_level = |level| -> Result<_, BgvError> {
            let lowered = profile.plan_switch_to_level(&input, level)?;
            let mut broadcast = profile.plan_mul_plain(&lowered, encoding.mask_bound())?;
            for _ in &galois {
                let image = profile.plan_galois(&broadcast)?;
                broadcast = profile.plan_add(&broadcast, &image)?;
            }
            let product = profile.plan_mul_plain(&broadcast, encoding.vector_bound())?;
            let mut sum = profile.plan_trivial(precision, level)?;
            for _ in 0..RAM_LFE_V1_INPUT_SLOTS {
                sum = profile.plan_add(&sum, &product)?;
            }
            Ok((
                broadcast,
                profile.plan_add_plain(&sum, encoding.vector_bound())?,
            ))
        };
        let mut level = minimum_level;
        let (broadcast, output) = loop {
            match at_level(level) {
                Err(BgvError::NoiseBudgetExceeded { .. }) if level < profile.top_level() => {
                    level += 1;
                }
                result => break result?,
            }
        };
        Ok(Self {
            identity: *profile.identity(),
            input,
            output,
            galois,
            schedule: AffineSchedule::Proof(broadcast),
        })
    }

    /// Reproduce all 64 public broadcasts in input-slot order.
    ///
    /// The caller binds the input and evaluation key frames to the receipt and
    /// policy. The iterator shares the encoding and lowered ciphertext across
    /// broadcasts. Each result repeats one scalar across all 128 slots without
    /// reading private program coefficients.
    ///
    /// # Errors
    /// Rejects packed routing, foreign profiles, mismatched input shapes,
    /// missing keys or failed setup. Each item reports any BGV error for its slot.
    pub fn proof_broadcasts(
        &self,
        profile: &BgvProfile,
        input: &Ciphertext,
        keys: &EvaluationKeys,
    ) -> Result<
        impl ExactSizeIterator<Item = Result<Ciphertext, RamLfeBgvAffineErrorV1>>,
        RamLfeBgvAffineErrorV1,
    > {
        let AffineSchedule::Proof(shape) = &self.schedule else {
            return Err(RamLfeBgvAffineErrorV1::ScheduleMismatch);
        };
        self.check_inputs(profile, input, keys)?;
        let encoding = SlotEncoding::new(profile, self.input.plaintext_precision())?;
        let lowered = self.lowered_input(profile, input)?;
        Ok((0..RAM_LFE_V1_INPUT_SLOTS).map(move |slot| {
            Self::broadcast_at_level(profile, &encoding, &lowered, keys, slot, shape)
        }))
    }

    fn lowered_input<'a>(
        &self,
        profile: &BgvProfile,
        input: &'a Ciphertext,
    ) -> Result<Cow<'a, Ciphertext>, BgvError> {
        if input.level() == self.output.level() {
            Ok(Cow::Borrowed(input))
        } else {
            profile
                .switch_to_level(input, self.output.level())
                .map(Cow::Owned)
        }
    }

    fn broadcast_at_level(
        profile: &BgvProfile,
        encoding: &SlotEncoding,
        lowered: &Ciphertext,
        keys: &EvaluationKeys,
        slot: usize,
        shape: &CiphertextShape,
    ) -> Result<Ciphertext, RamLfeBgvAffineErrorV1> {
        let broadcast = encoding.select_and_broadcast(profile, lowered, slot, keys)?;
        if broadcast.shape() != *shape {
            return Err(BgvError::Kernel.into());
        }
        Ok(broadcast)
    }

    /// Exact public shape of the output of every admitted evaluation.
    #[must_use]
    pub const fn output_shape(&self) -> &CiphertextShape {
        &self.output
    }

    /// Fixed Galois keys used by the selected public schedule.
    #[must_use]
    pub const fn galois_elements(&self) -> &[u32; TRACE_STEPS] {
        &self.galois
    }

    /// Galois applications per request, including all padded matrix work.
    #[must_use]
    pub const fn galois_applications(&self) -> usize {
        match &self.schedule {
            AffineSchedule::Packed(routing) => routing.galois_applications(),
            AffineSchedule::Proof(_) => RAM_LFE_V1_INPUT_SLOTS * TRACE_STEPS,
        }
    }

    fn check_inputs(
        &self,
        profile: &BgvProfile,
        input: &Ciphertext,
        keys: &EvaluationKeys,
    ) -> Result<(), RamLfeBgvAffineErrorV1> {
        if profile.identity() != &self.identity || input.profile_identity() != &self.identity {
            return Err(BgvError::ProfileMismatch.into());
        }
        if input.shape() != self.input {
            return Err(RamLfeBgvAffineErrorV1::InputShape);
        }
        // Validate the entire fixed key set before reading private coefficients.
        for &element in &self.galois {
            let key = keys.galois(element).ok_or(BgvError::WrongSwitchingKey)?;
            if key.profile_identity() != &self.identity {
                return Err(BgvError::ProfileMismatch.into());
            }
            if key.kind() != SwitchingKeyKind::Galois(element) {
                return Err(BgvError::WrongSwitchingKey.into());
            }
        }
        Ok(())
    }
}

enum AffineInputMap {
    Packed(SlotLinearMap<1, 1>),
    /// Column-major coefficients, including every padded row and column.
    Proof(ClearingArray<u16, INPUT_COEFFICIENTS>),
}

/// Private padded coefficients prepared from the canonical affine normalizer.
///
/// The selected map owns the complete 64-by-64 input coefficients. A second
/// clearing allocation retains each output's constant and 32 memory
/// coefficients. Neither owner has a wire encoding.
pub struct RamLfeBgvAffineProgramV1 {
    identity: [u8; 32],
    memory_coefficients: ClearingArray<u16, MEMORY_COEFFICIENTS>,
    inputs: AffineInputMap,
}

impl fmt::Debug for RamLfeBgvAffineProgramV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED RAM-LFE affine BGV program]")
    }
}

impl RamLfeBgvAffineProgramV1 {
    /// Prepare the full padded coefficient owner before serving requests.
    ///
    /// # Errors
    /// Rejects a non-affine normal form before allocating private storage, or
    /// a shared routing allocation/validation error. The public plan binds
    /// the prepared map to its encryption profile.
    pub fn from_normal_form(
        normal: &RamLfeNormalFormV1,
        plan: &RamLfeBgvAffinePlanV1,
    ) -> Result<Self, RamLfeBgvAffineErrorV1> {
        if normal.class() != RamLfeClassV1::Affine {
            return Err(RamLfeBgvAffineErrorV1::ClassNotAffine);
        }
        let mut memory_coefficients = ClearingArray::zeroed();
        for (row, coefficients) in memory_coefficients
            .chunks_exact_mut(MEMORY_COLUMNS)
            .enumerate()
        {
            if let Some(form) = normal.output_form(row) {
                coefficients[0] = form[0];
                coefficients[1..].copy_from_slice(&form[RAM_LFE_V1_NORMAL_LANE_COLUMN..]);
            }
        }
        let input_row = |row| {
            normal
                .output_form(row)
                .map(|form| &form[RAM_LFE_V1_NORMAL_INPUT_COLUMN..RAM_LFE_V1_NORMAL_LANE_COLUMN])
        };
        let inputs = match &plan.schedule {
            AffineSchedule::Packed(routing) => {
                AffineInputMap::Packed(SlotLinearMap::prepare_rows(routing, |row, input| {
                    if let Some(values) = input_row(row) {
                        for (to, &from) in input[..RAM_LFE_V1_INPUT_SLOTS].iter_mut().zip(values) {
                            *to = u32::from(from);
                        }
                    }
                    Ok(())
                })?)
            }
            AffineSchedule::Proof(_) => {
                let mut columns = ClearingArray::<u16, INPUT_COEFFICIENTS>::try_zeroed()
                    .map_err(|_| SlotLinearError::Allocation)?;
                for row in 0..RAM_LFE_V1_MAX_OUTPUTS {
                    if let Some(values) = input_row(row) {
                        for (column, &from) in
                            columns.chunks_exact_mut(RAM_LFE_V1_MAX_OUTPUTS).zip(values)
                        {
                            column[row] = from;
                        }
                    }
                }
                AffineInputMap::Proof(columns)
            }
        };
        Ok(Self {
            identity: plan.identity,
            inputs,
            memory_coefficients,
        })
    }

    /// Evaluate the complete affine map with its prepared public schedule.
    ///
    /// The result contains all 64 padded outputs, followed by 64 zero slots.
    /// The evaluator knows the initialized lanes, but never obtains an input
    /// plaintext or decryption key. Arithmetic automatically uses the selected
    /// shared SIMD backend with its identical scalar fallback.
    ///
    /// # Errors
    /// Rejects a mismatched profile, input shape or required key before private
    /// work, or an underlying BGV operation error. A caller must separately
    /// authenticate input/key well-formedness; passing these checks is not proof
    /// that a ciphertext's claimed noise or scalar-subalgebra membership holds.
    pub fn evaluate(
        &self,
        profile: &BgvProfile,
        plan: &RamLfeBgvAffinePlanV1,
        memory: &RamLfeInitialMemoryV1,
        input: &Ciphertext,
        keys: &EvaluationKeys,
    ) -> Result<Ciphertext, RamLfeBgvAffineErrorV1> {
        if self.identity != plan.identity {
            return Err(BgvError::ProfileMismatch.into());
        }
        plan.check_inputs(profile, input, keys)?;
        self.evaluate_preflighted(profile, plan, memory, input, keys)
    }

    fn evaluate_preflighted(
        &self,
        profile: &BgvProfile,
        plan: &RamLfeBgvAffinePlanV1,
        memory: &RamLfeInitialMemoryV1,
        input: &Ciphertext,
        keys: &EvaluationKeys,
    ) -> Result<Ciphertext, RamLfeBgvAffineErrorV1> {
        let encoding = SlotEncoding::new(profile, plan.input.plaintext_precision())?;
        let lowered = plan.lowered_input(profile, input)?;
        let routed = match (&self.inputs, &plan.schedule) {
            (AffineInputMap::Packed(map), AffineSchedule::Packed(routing)) => {
                let [routed]: [Ciphertext; 1] = map
                    .evaluate(
                        profile,
                        routing,
                        std::array::from_ref(lowered.as_ref()),
                        keys,
                    )?
                    .try_into()
                    .map_err(|_| BgvError::Kernel)?;
                routed
            }
            (AffineInputMap::Proof(columns), AffineSchedule::Proof(shape)) => {
                let zero = Plaintext::constant(profile, plan.input.plaintext_precision(), 0)?;
                let mut sum = Ciphertext::trivial(profile, &zero, plan.output.level())?;
                let mut slots = ClearingArray::<u64, SLOTS>::zeroed();
                for (slot, column) in columns.chunks_exact(RAM_LFE_V1_MAX_OUTPUTS).enumerate() {
                    let broadcast = RamLfeBgvAffinePlanV1::broadcast_at_level(
                        profile, &encoding, &lowered, keys, slot, shape,
                    )?;
                    // Upper slots stay zero for every column, including the
                    // all-zero columns that still take the full public path.
                    for (to, &from) in slots.iter_mut().zip(column) {
                        *to = u64::from(from);
                    }
                    let vector = encoding.encode(profile, &*slots)?;
                    let term = profile.mul_plain(&broadcast, &vector)?;
                    sum = profile.add(&sum, &term)?;
                }
                sum
            }
            _ => return Err(RamLfeBgvAffineErrorV1::ScheduleMismatch),
        };
        let mut slots = ClearingArray::<u64, SLOTS>::zeroed();
        for (slot, coefficients) in slots
            .iter_mut()
            .zip(self.memory_coefficients.chunks_exact(MEMORY_COLUMNS))
        {
            let lanes = super::normal_form::dot(&coefficients[1..], memory.lanes());
            *slot = u64::from(super::reference::add(coefficients[0], lanes));
        }
        let offset = encoding.encode(profile, &*slots)?;
        let output = profile.add_plain(&routed, &offset)?;
        if output.shape() != plan.output {
            return Err(BgvError::Kernel.into());
        }
        Ok(output)
    }
}

/// A committed affine tape prepared for repeated local encrypted evaluation.
///
/// Preparation verifies the program-key opening and releases the normalized
/// tape. Each request derives fresh initial memory for its associated data.
/// The evaluator borrows the program key and its fixed arithmetic plan.
/// Receipt authorization, external input/key authentication and execution
/// proofs belong to the protocol that consumes the result.
pub struct RamLfeBgvAffineFunctionV1<'a> {
    function: RamLfeFunctionIdV1,
    key: &'a RamLfeProgramKeyV1,
    plan: &'a RamLfeBgvAffinePlanV1,
    program: RamLfeBgvAffineProgramV1,
}

/// A refused commitment opening, initializer or encrypted affine operation.
#[derive(Debug, Error)]
pub enum RamLfeBgvAffineFunctionErrorV1 {
    /// A canonical identity, tape, initialization or commitment check failed.
    #[error(transparent)]
    Canonical(#[from] RamLfeError),
    /// Packing, encryption or modulus switching of a local input failed.
    #[error(transparent)]
    Input(#[from] RamLfeBgvInputErrorV1),
    /// The supplied class, profile, input or evaluation keys failed arithmetic admission.
    #[error(transparent)]
    Affine(#[from] RamLfeBgvAffineErrorV1),
}

/// Locally encrypted, canonically packed client input for one immutable policy.
///
/// Only the client needs the plaintext. No constructor imports a caller's
/// ciphertext or treats a decoded shape as evidence of honest encryption.
pub struct RamLfeBgvAffineInputV1 {
    policy: RamLfePolicyCommitmentV1,
    ciphertext: Ciphertext,
}

impl RamLfeBgvAffineInputV1 {
    /// Borrow the exact input for submission and receipt commitment.
    #[must_use]
    pub fn ciphertext(&self) -> &Ciphertext {
        &self.ciphertext
    }
}

impl RamLfeBgvAffinePlanV1 {
    fn bind_encryption_key(
        &self,
        policy: &RamLfePolicyV1,
        profile: &BgvProfile,
        public: &PublicKey,
    ) -> Result<RamLfePolicyCommitmentV1, RamLfeBgvAffineFunctionErrorV1> {
        let commitment = policy.commitment()?;
        if policy.function.class != RamLfeClassV1::Affine
            || profile.identity() != &self.identity
            || policy.profile
                != RamLfeProfileIdV1::from_descriptor(&profile.parameters().canonical_bytes())?
            || policy.encryption_key
                != RamLfeEncryptionKeyCommitmentV1::commit(
                    &public
                        .to_bytes(profile)
                        .map_err(RamLfeBgvAffineErrorV1::from)?,
                )?
        {
            return Err(RamLfeError::CommitmentMismatch.into());
        }
        Ok(commitment)
    }

    fn prepare_input(
        &self,
        policy: &RamLfePolicyV1,
        profile: &BgvProfile,
        public: &PublicKey,
        input: &RamLfeReferenceInputV1,
    ) -> Result<(RamLfePolicyCommitmentV1, Plaintext), RamLfeBgvAffineFunctionErrorV1> {
        let policy = self.bind_encryption_key(policy, profile, public)?;
        let encoding = SlotEncoding::new(profile, self.input.plaintext_precision())
            .map_err(RamLfeBgvInputErrorV1::from)?;
        Ok((policy, pack_reference_input(profile, &encoding, input)?))
    }

    /// Pack the admitted bytes, encrypt with fresh OS entropy and switch to
    /// this plan's source level. Requires only public material and local input.
    ///
    /// # Errors
    /// Refuses a different class, profile, plan or public key before packing.
    /// Propagates encoding, entropy and arithmetic failures.
    pub fn encrypt(
        &self,
        policy: &RamLfePolicyV1,
        profile: &BgvProfile,
        public: &PublicKey,
        input: &RamLfeReferenceInputV1,
    ) -> Result<RamLfeBgvAffineInputV1, RamLfeBgvAffineFunctionErrorV1> {
        let (policy, plaintext) = self.prepare_input(policy, profile, public, input)?;
        let encrypted = public
            .encrypt(profile, &plaintext)
            .map_err(RamLfeBgvInputErrorV1::from)?;
        drop(plaintext);
        let ciphertext = if encrypted.shape().level() == self.input.level() {
            encrypted
        } else {
            profile
                .switch_to_level(&encrypted, self.input.level())
                .map_err(RamLfeBgvInputErrorV1::from)?
        };
        if ciphertext.shape() != self.input {
            return Err(RamLfeBgvAffineErrorV1::InputShape.into());
        }
        Ok(RamLfeBgvAffineInputV1 { policy, ciphertext })
    }

    /// Encrypt a canonical input for [the affine proof schedule](Self::for_proof).
    ///
    /// The trusted client prover borrows the exact policy-bound ciphertext,
    /// ternary mask and both error polynomials from this encryption. The
    /// callback must keep the coins private and erase its own staging buffers.
    /// The encrypted input retains no coins. A fallible prover returns its
    /// own result as `T`, which the caller must check before submission.
    ///
    /// # Errors
    /// Rejects a packed schedule, non-fresh input shape, foreign profile
    /// or key, encoding error or encryption failure before invoking the prover.
    pub fn encrypt_for_proof<T>(
        &self,
        policy: &RamLfePolicyV1,
        profile: &BgvProfile,
        public: &PublicKey,
        input: &RamLfeReferenceInputV1,
        prove: impl FnOnce(&RamLfeBgvAffineInputV1, &[i64], &[i64], &[i64]) -> T,
    ) -> Result<(RamLfeBgvAffineInputV1, T), RamLfeBgvAffineFunctionErrorV1> {
        if !matches!(self.schedule, AffineSchedule::Proof(_)) {
            return Err(RamLfeBgvAffineErrorV1::ScheduleMismatch.into());
        }
        Self::require_review_parameters(profile)?;
        let fresh = profile
            .plan_fresh(profile.master_plaintext())
            .map_err(RamLfeBgvInputErrorV1::from)?;
        if self.input != fresh {
            return Err(RamLfeBgvAffineErrorV1::InputShape.into());
        }
        let (policy, plaintext) = self.prepare_input(policy, profile, public, input)?;
        public
            .encrypt_for_proof(profile, &plaintext, |ciphertext, mask, error0, error1| {
                if ciphertext.shape() != self.input {
                    return Err(RamLfeBgvAffineErrorV1::InputShape.into());
                }
                let encrypted = RamLfeBgvAffineInputV1 { policy, ciphertext };
                let result = prove(&encrypted, mask, error0, error1);
                Ok((encrypted, result))
            })
            .map_err(RamLfeBgvInputErrorV1::from)?
    }
}

impl<'a> RamLfeBgvAffineFunctionV1<'a> {
    /// Open the committed identity and prepare its exact affine forms once.
    ///
    /// # Errors
    /// Refuses a different class, key, tape or invalid function identity.
    pub fn prepare(
        identity: &RamLfeFunctionIdentityV1,
        key: &'a RamLfeProgramKeyV1,
        tape: &HiddenRamFheProgram,
        plan: &'a RamLfeBgvAffinePlanV1,
    ) -> Result<Self, RamLfeBgvAffineFunctionErrorV1> {
        if identity.class != RamLfeClassV1::Affine {
            return Err(RamLfeBgvAffineErrorV1::ClassNotAffine.into());
        }
        identity.verify_opening(key, tape)?;
        let normal = ram_lfe_reference_normalize_v1(identity.class, tape)?;
        Ok(Self {
            function: identity.id()?,
            key,
            plan,
            program: RamLfeBgvAffineProgramV1::from_normal_form(&normal, plan)?,
        })
    }

    /// Bind a prepared function to the policy and exact native BGV encodings once.
    ///
    /// The caller supplies the authoritative policy. The public keys must already
    /// be trusted locally. Matching their commitments establishes byte identity
    /// only and cannot establish the key generation or proof relation.
    ///
    /// # Errors
    /// Rejects another function, profile or key set and propagates encoding failures.
    pub fn bind_policy(
        self,
        policy: &RamLfePolicyV1,
        profile: &'a BgvProfile,
        public: &PublicKey,
        keys: &'a EvaluationKeys,
    ) -> Result<RamLfeBgvAffineEvaluatorV1<'a>, RamLfeBgvAffineFunctionErrorV1> {
        let commitment = self.plan.bind_encryption_key(policy, profile, public)?;
        if policy.function.id()? != self.function
            || policy.evaluation_key != evaluation_commitment(profile, keys)?
        {
            return Err(RamLfeError::CommitmentMismatch.into());
        }
        Ok(RamLfeBgvAffineEvaluatorV1 {
            function: self,
            policy: commitment,
            profile,
            keys,
        })
    }

    /// Evaluate encrypted input with the canonical per-request initializer.
    /// Returns the ciphertext and the commitment to the lanes actually used.
    ///
    /// # Errors
    /// Refuses an incompatible profile, input shape or key set before deriving
    /// the lanes. Also propagates canonical encoding and arithmetic failures.
    pub fn evaluate(
        &self,
        profile: &BgvProfile,
        input: &Ciphertext,
        keys: &EvaluationKeys,
        associated_data: &[u8],
        context: RamLfeExecutionContextIdV1,
    ) -> Result<(Ciphertext, RamLfeInitializedMemoryCommitmentV1), RamLfeBgvAffineFunctionErrorV1>
    {
        self.evaluate_at(profile, self.plan, input, keys, associated_data, context)
    }

    fn evaluate_at(
        &self,
        profile: &BgvProfile,
        plan: &RamLfeBgvAffinePlanV1,
        input: &Ciphertext,
        keys: &EvaluationKeys,
        associated_data: &[u8],
        context: RamLfeExecutionContextIdV1,
    ) -> Result<(Ciphertext, RamLfeInitializedMemoryCommitmentV1), RamLfeBgvAffineFunctionErrorV1>
    {
        plan.check_inputs(profile, input, keys)?;
        let ad = RamLfeAssociatedDataHashV1::commit(associated_data)?;
        let memory = RamLfeInitialMemoryV1::derive(self.key, self.function, ad)?;
        let commitment = RamLfeInitializedMemoryCommitmentV1::commit(
            self.key,
            self.function,
            ad,
            context,
            &memory,
        )?;
        let output = self
            .program
            .evaluate_preflighted(profile, plan, &memory, input, keys)?;
        Ok((output, commitment))
    }
}

/// Local evaluator bound to an immutable profile, policy commitment and key set.
pub struct RamLfeBgvAffineEvaluatorV1<'a> {
    function: RamLfeBgvAffineFunctionV1<'a>,
    policy: RamLfePolicyCommitmentV1,
    profile: &'a BgvProfile,
    keys: &'a EvaluationKeys,
}

/// Public statement derived from a local evaluation. It carries no execution proof.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RamLfeBgvAffineEvaluationV1 {
    /// Complete policy used when preparing the evaluator.
    pub policy: RamLfePolicyCommitmentV1,
    /// Network, program, replay scope and nonce used for initialization.
    pub context: RamLfeExecutionContextIdV1,
    /// Associated data used to derive the initial memory.
    pub associated_data: RamLfeAssociatedDataHashV1,
    /// Commitment to the actual input ciphertext.
    pub input_ciphertext: RamLfeInputCiphertextCommitmentV1,
    /// Commitment to the state lanes used by the evaluator.
    pub initialized_memory: RamLfeInitializedMemoryCommitmentV1,
    /// Commitment to the returned output ciphertext.
    pub output_ciphertext: RamLfeOutputCiphertextCommitmentV1,
}

impl RamLfeBgvAffineEvaluatorV1<'_> {
    /// Evaluate a locally encrypted input and bind the exact native ciphertext frames.
    /// This ordinary path omits the separate sanitization candidate.
    ///
    /// # Errors
    /// Rejects an invalid shape or associated data and propagates arithmetic and
    /// encoding failures. No opening or output authorization occurs here.
    pub fn evaluate(
        &self,
        input: &RamLfeBgvAffineInputV1,
        associated_data: &[u8],
        context: RamLfeExecutionContextIdV1,
    ) -> Result<RamLfeBgvAffineResultV1, RamLfeBgvAffineFunctionErrorV1> {
        if input.policy != self.policy {
            return Err(RamLfeError::CommitmentMismatch.into());
        }
        let (output, initialized_memory) = self.function.evaluate(
            self.profile,
            input.ciphertext(),
            self.keys,
            associated_data,
            context,
        )?;
        RamLfeBgvAffineResultV1::bind(
            self.profile,
            input,
            associated_data,
            context,
            initialized_memory,
            output,
        )
    }
}

impl RamLfeBgvAffineResultV1 {
    fn bind(
        profile: &BgvProfile,
        input: &RamLfeBgvAffineInputV1,
        associated_data: &[u8],
        context: RamLfeExecutionContextIdV1,
        initialized_memory: RamLfeInitializedMemoryCommitmentV1,
        output: Ciphertext,
    ) -> Result<Self, RamLfeBgvAffineFunctionErrorV1> {
        let evaluation = RamLfeBgvAffineEvaluationV1 {
            policy: input.policy,
            context,
            associated_data: RamLfeAssociatedDataHashV1::commit(associated_data)?,
            input_ciphertext: RamLfeInputCiphertextCommitmentV1::commit(
                &input
                    .ciphertext()
                    .to_bytes(profile)
                    .map_err(RamLfeBgvAffineErrorV1::from)?,
            )?,
            initialized_memory,
            output_ciphertext: RamLfeOutputCiphertextCommitmentV1::commit(
                &output
                    .to_bytes(profile)
                    .map_err(RamLfeBgvAffineErrorV1::from)?,
            )?,
        };
        Ok(RamLfeBgvAffineResultV1 {
            ciphertext: output,
            statement: evaluation,
        })
    }
}

/// Ciphertext produced by the policy-bound evaluator from locally encrypted input.
///
/// The ciphertext and statement can be borrowed for receipt construction.
/// No decoder or parts constructor can turn a submitted frame into this owner.
pub struct RamLfeBgvAffineResultV1 {
    ciphertext: Ciphertext,
    statement: RamLfeBgvAffineEvaluationV1,
}

impl RamLfeBgvAffineResultV1 {
    /// Exact evaluated ciphertext, with its complete public noise metadata.
    #[must_use]
    pub const fn ciphertext(&self) -> &Ciphertext {
        &self.ciphertext
    }

    /// Public commitments to this execution and both ciphertexts.
    #[must_use]
    pub const fn statement(&self) -> &RamLfeBgvAffineEvaluationV1 {
        &self.statement
    }
}

fn evaluation_commitment(
    profile: &BgvProfile,
    keys: &EvaluationKeys,
) -> Result<RamLfeEvaluationKeyCommitmentV1, RamLfeBgvAffineFunctionErrorV1> {
    let frame = keys
        .to_bytes(profile)
        .map_err(RamLfeBgvAffineErrorV1::from)?;
    Ok(RamLfeEvaluationKeyCommitmentV1::commit(&frame)?)
}

/// Local single-key opener for one generated affine BGV key set.
///
/// The secret stays in the clearing owner created by BGV key generation.
/// The encryption and opening commitments use the same canonical public frame
/// under distinct domains. Neither contains the secret's custody encoding.
/// The opener has no API for decrypting arbitrary ciphertexts.
pub struct RamLfeBgvAffineOpeningKeyV1 {
    secret: SecretKey,
    public: PublicKey,
    witness: DecryptionKeyWitness,
    profile: RamLfeProfileIdV1,
    encryption_key: RamLfeEncryptionKeyCommitmentV1,
    evaluation_key: RamLfeEvaluationKeyCommitmentV1,
    opening_key: RamLfeOpeningKeyCommitmentV1,
    shape: CiphertextShape,
}

impl RamLfeBgvAffineOpeningKeyV1 {
    /// Generate the opener and return the public encryption and evaluation
    /// keys separately for the client and evaluator. Keep the opener private.
    ///
    /// # Errors
    /// Rejects a plan of another profile or a key generation or encoding failure.
    pub fn generate(
        profile: &BgvProfile,
        plan: &RamLfeBgvAffinePlanV1,
    ) -> Result<(Self, PublicKey, EvaluationKeys), RamLfeBgvAffineFunctionErrorV1> {
        if profile.identity() != &plan.identity {
            return Err(RamLfeBgvAffineErrorV1::Bgv(BgvError::ProfileMismatch).into());
        }
        let (keys, witness) =
            KeySet::generate_with_decryption_witness(profile, plan.galois_elements())
                .map_err(RamLfeBgvAffineErrorV1::from)?;
        Self::from_generated(profile, plan, keys, witness)
    }

    fn from_generated(
        profile: &BgvProfile,
        plan: &RamLfeBgvAffinePlanV1,
        KeySet {
            secret,
            public,
            evaluation,
        }: KeySet,
        witness: DecryptionKeyWitness,
    ) -> Result<(Self, PublicKey, EvaluationKeys), RamLfeBgvAffineFunctionErrorV1> {
        let frame = public
            .to_bytes(profile)
            .map_err(RamLfeBgvAffineErrorV1::from)?;
        let encryption_key = RamLfeEncryptionKeyCommitmentV1::commit(&frame)?;
        let opening_key = RamLfeOpeningKeyCommitmentV1::commit(&frame)?;
        drop(frame);
        let evaluation_key = evaluation_commitment(profile, &evaluation)?;
        let opener = Self {
            secret,
            public: public.clone(),
            witness,
            profile: RamLfeProfileIdV1::from_descriptor(&profile.parameters().canonical_bytes())?,
            encryption_key,
            evaluation_key,
            opening_key,
            shape: plan.output_shape().clone(),
        };
        Ok((opener, public, evaluation))
    }

    /// Commitment to the public encryption key generated with this secret.
    #[must_use]
    pub const fn encryption_key(&self) -> RamLfeEncryptionKeyCommitmentV1 {
        self.encryption_key
    }

    /// Commitment to the full evaluation key set generated with this secret.
    #[must_use]
    pub const fn evaluation_key(&self) -> RamLfeEvaluationKeyCommitmentV1 {
        self.evaluation_key
    }

    /// Public verification material for this local single-key opening.
    #[must_use]
    pub const fn opening_key(&self) -> RamLfeOpeningKeyCommitmentV1 {
        self.opening_key
    }

    /// Decrypt only a locally evaluated result for the exact expected statement.
    ///
    /// The caller supplies the authoritative policy, the execution fields of
    /// the checked request and receipt, and a fresh blinding. Before decryption
    /// this checks all generated keys, the complete policy, the output shape
    /// and the canonical frame. Before decoding slots it checks the generated
    /// key relation, bounded decryption phase and complete plaintext. The local
    /// witness retains the 64 padded slots for derivation. It grants no remote
    /// proof, authorization or replay clearance.
    ///
    /// # Errors
    /// Rejects any mismatch, decryption failure, noncanonical slot or
    /// commitment encoding failure.
    pub fn open(
        &self,
        profile: &BgvProfile,
        policy: &RamLfePolicyV1,
        expected: &RamLfeBgvAffineEvaluationV1,
        result: &RamLfeBgvAffineResultV1,
        blinding: &RamLfeOutputBlindingV1,
    ) -> Result<RamLfeBgvAffineOpeningWitnessV1, RamLfeBgvAffineFunctionErrorV1> {
        let plaintext = self.checked_plaintext(profile, policy, expected, result)?;
        self.witness
            .check(
                profile,
                &self.secret,
                &self.public,
                result.ciphertext(),
                &self.shape,
                &plaintext,
            )
            .map_err(RamLfeBgvAffineErrorV1::from)?;
        Self::opening_witness(profile, expected, &plaintext, blinding)
    }

    fn checked_plaintext(
        &self,
        profile: &BgvProfile,
        policy: &RamLfePolicyV1,
        expected: &RamLfeBgvAffineEvaluationV1,
        result: &RamLfeBgvAffineResultV1,
    ) -> Result<Plaintext, RamLfeBgvAffineFunctionErrorV1> {
        if result.statement() != expected
            || policy.function.class != RamLfeClassV1::Affine
            || self.secret.profile_identity() != profile.identity()
            || policy.profile != self.profile
            || policy.encryption_key != self.encryption_key
            || policy.evaluation_key != self.evaluation_key
            || policy.opening_key != self.opening_key
            || policy.commitment()? != expected.policy
            || result.ciphertext().shape() != self.shape
            || RamLfeOutputCiphertextCommitmentV1::commit(
                &result
                    .ciphertext()
                    .to_bytes(profile)
                    .map_err(RamLfeBgvAffineErrorV1::from)?,
            )? != expected.output_ciphertext
        {
            return Err(RamLfeError::CommitmentMismatch.into());
        }
        Ok(self
            .secret
            .decrypt(profile, result.ciphertext())
            .map_err(RamLfeBgvAffineErrorV1::from)?)
    }

    fn opening_witness(
        profile: &BgvProfile,
        expected: &RamLfeBgvAffineEvaluationV1,
        plaintext: &Plaintext,
        blinding: &RamLfeOutputBlindingV1,
    ) -> Result<RamLfeBgvAffineOpeningWitnessV1, RamLfeBgvAffineFunctionErrorV1> {
        let output = RamLfeOrderedOutputV1::from_bgv_plaintext(profile, plaintext)?;
        // The decoder above requires 128 scalar slots and zero off-stride
        // coefficients. Commit directly to the retained plaintext, before
        // dropping it, independently of the prover's slot interpolation.
        let mut packed = Sha3_384::new()
            .chain_update(RamLfeBgvAffineOpeningWitnessV1::PACKED_DOMAIN)
            .chain_update(blinding.expose());
        for &value in plaintext
            .coefficients()
            .iter()
            .step_by(profile.degree() / SLOTS)
        {
            packed.update((value as u16).to_le_bytes());
        }
        let packed = packed.finalize().into();
        let commitment = RamLfeOutputCommitmentV1::commit(&output, blinding)?;
        Ok(RamLfeBgvAffineOpeningWitnessV1 {
            statement: *expected,
            packed,
            output,
            commitment,
        })
    }
}

/// Single-key BGV prover with full custody of its generated secret.
///
/// Retain this move-only owner inside trusted proving code. Lend only
/// [`Self::opening_key`] for ordinary local openings. A borrowed opener has
/// no access to this owner's proving callback.
pub struct RamLfeBgvAffineProverV1 {
    opener: RamLfeBgvAffineOpeningKeyV1,
    galois_errors: GaloisKeyErrors,
}

impl RamLfeBgvAffineProverV1 {
    /// Generate a fresh private prover and the client's and evaluator's keys.
    ///
    /// # Errors
    /// As for [`RamLfeBgvAffineOpeningKeyV1::generate`].
    pub fn generate(
        profile: &BgvProfile,
        plan: &RamLfeBgvAffinePlanV1,
    ) -> Result<(Self, PublicKey, EvaluationKeys), RamLfeBgvAffineFunctionErrorV1> {
        if profile.identity() != &plan.identity {
            return Err(RamLfeBgvAffineErrorV1::Bgv(BgvError::ProfileMismatch).into());
        }
        let (keys, witness, galois_errors) =
            KeySet::generate_for_key_proof(profile, plan.galois_elements())
                .map_err(RamLfeBgvAffineErrorV1::from)?;
        let (opener, public, evaluation) =
            RamLfeBgvAffineOpeningKeyV1::from_generated(profile, plan, keys, witness)?;
        Ok((
            Self {
                opener,
                galois_errors,
            },
            public,
            evaluation,
        ))
    }

    /// Lend the restricted opening interface without granting prover access.
    #[must_use]
    pub const fn opening_key(&self) -> &RamLfeBgvAffineOpeningKeyV1 {
        &self.opener
    }

    /// Lend the ternary secret, public-key error and all seven Galois keys'
    /// digit errors to a trusted prover. The callback must clear any copies.
    ///
    /// The complete evaluation frame is bound, including the unused
    /// relinearization key. Only the Galois key equations participate in the
    /// affine switching relation. Key equations alone cannot establish how
    /// the key generator sampled its coins.
    ///
    /// # Errors
    /// Rejects a different profile or evaluation frame, or any failed
    /// public or Galois key equation before invoking the callback.
    pub fn with_key_generation_witness<T>(
        &self,
        profile: &BgvProfile,
        evaluation: &EvaluationKeys,
        callback: impl FnOnce(&[i64], &[i64], &GaloisKeyErrors) -> T,
    ) -> Result<T, RamLfeBgvAffineFunctionErrorV1> {
        let owner = &self.opener;
        if owner.secret.profile_identity() != profile.identity()
            || evaluation_commitment(profile, evaluation)? != owner.evaluation_key
        {
            return Err(RamLfeError::CommitmentMismatch.into());
        }
        Ok(owner
            .witness
            .with_key_generation_witness(
                profile,
                (&owner.secret, &owner.public),
                evaluation,
                &self.galois_errors,
                callback,
            )
            .map_err(RamLfeBgvAffineErrorV1::from)?)
    }

    /// Lend a local opening, ternary secret, sampled public-key error and
    /// centered phase to trusted proving code for one exact affine result.
    ///
    /// The callback has secret-key privileges and is responsible for clearing
    /// any copies it creates. Its arguments cannot be borrowed beyond the call.
    /// Local checks do not by themselves produce a publicly verifiable proof.
    ///
    /// # Errors
    /// Refuses a different statement, policy, shape or ciphertext, a failed
    /// key or decryption equation, invalid scalar packing or nonzero upper
    /// padding before invoking the callback.
    pub fn with_decryption_witness<T>(
        &self,
        profile: &BgvProfile,
        policy: &RamLfePolicyV1,
        expected: &RamLfeBgvAffineEvaluationV1,
        result: &RamLfeBgvAffineResultV1,
        blinding: &RamLfeOutputBlindingV1,
        callback: impl FnOnce(&RamLfeBgvAffineOpeningWitnessV1, &[i64], &[i64], &CenteredPhase) -> T,
    ) -> Result<T, RamLfeBgvAffineFunctionErrorV1> {
        let owner = &self.opener;
        let plaintext = owner.checked_plaintext(profile, policy, expected, result)?;
        owner
            .witness
            .with_witness(
                profile,
                (&owner.secret, &owner.public),
                result.ciphertext(),
                &owner.shape,
                &plaintext,
                |secret, error, phase| {
                    let opening = RamLfeBgvAffineOpeningKeyV1::opening_witness(
                        profile, expected, &plaintext, blinding,
                    )?;
                    Ok(callback(&opening, secret, error, phase))
                },
            )
            .map_err(RamLfeBgvAffineErrorV1::from)?
    }
}

/// Private opening material derived from one exact local evaluation.
/// The output allocation clears on drop, including error and unwind paths.
/// Only the statement and commitments are public. This owner has no wire form.
pub struct RamLfeBgvAffineOpeningWitnessV1 {
    statement: RamLfeBgvAffineEvaluationV1,
    packed: [u8; 48],
    output: RamLfeOrderedOutputV1,
    commitment: RamLfeOutputCommitmentV1,
}

impl RamLfeBgvAffineOpeningWitnessV1 {
    /// Domain for the blinded SHA3-384 commitment to the 128 little-endian
    /// F257 coefficients in stride order. The policy fixes the ring degree.
    pub const PACKED_DOMAIN: &'static [u8] = b"iroha.ram_lfe.v1.affine_packed_plaintext";

    /// Hiding commitment to the decoded plaintext before slot extraction.
    /// A verifier still needs the decryption equation for this commitment.
    #[must_use]
    pub const fn packed_commitment(&self) -> &[u8; 48] {
        &self.packed
    }

    /// Evaluation whose ciphertext was decrypted.
    #[must_use]
    pub const fn statement(&self) -> &RamLfeBgvAffineEvaluationV1 {
        &self.statement
    }

    /// Borrow all 64 ordered F257 slots, including trailing zeros.
    #[must_use]
    pub const fn output(&self) -> &RamLfeOrderedOutputV1 {
        &self.output
    }

    /// Hiding commitment to the exact padded output.
    #[must_use]
    pub const fn commitment(&self) -> RamLfeOutputCommitmentV1 {
        self.commitment
    }

    /// Check a prover-held blinding against the same 64 decrypted slots.
    ///
    /// The prover retains its original clearing owner throughout opening.
    ///
    /// # Errors
    /// Rejects a different blinding or a canonical encoding failure.
    pub fn verify_blinding(&self, blinding: &RamLfeOutputBlindingV1) -> Result<(), RamLfeError> {
        self.verify_output(RamLfeOutputCommitmentV1::commit(self.output(), blinding)?)
    }

    /// Bind this private witness to the expected public opening commitment.
    ///
    /// # Errors
    /// Rejects a changed output, length, order or blinding.
    pub fn verify_output(&self, expected: RamLfeOutputCommitmentV1) -> Result<(), RamLfeError> {
        if self.commitment != expected {
            return Err(RamLfeError::CommitmentMismatch);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "bgv_affine_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "bgv_affine_maximum_tests.rs"]
mod maximum_tests;
