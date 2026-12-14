//! Exact encrypted evaluation of an affine normal form under one padded schedule.
//!
//! Owner-side preparation separates each output form into its encrypted input
//! columns and its known initial-memory/constant columns. Each request routes
//! the former through one fixed 64-by-64 map and adds the latter as one packed
//! plaintext. Only the public layout selects work. All output rows and all
//! memory lanes are processed even when their private coefficients are zero.
//!
//! This supplies an algorithm, not a qualified RAM-LFE backend. It does not
//! authenticate keys or inputs, prove normalization, sanitize ciphertext noise,
//! establish circuit privacy or complete bounded/refresh evaluation. In
//! particular, a decoded ciphertext's claimed fresh bound is not an input proof.
//! Production RAM-LFE refusals remain unchanged. Preparation must occur outside
//! an observable request; fixed operation shapes do not prove constant time.

use super::{
    HiddenRamFheProgram, RAM_LFE_V1_INPUT_SLOTS, RAM_LFE_V1_MAX_OUTPUTS,
    RAM_LFE_V1_NORMAL_INPUT_COLUMN, RAM_LFE_V1_NORMAL_LANE_COLUMN, RAM_LFE_V1_PLAINTEXT_MODULUS,
    RAM_LFE_V1_STATE_LANES, RamLfeAssociatedDataHashV1, RamLfeClassV1, RamLfeError,
    RamLfeExecutionContextIdV1, RamLfeFunctionIdV1, RamLfeFunctionIdentityV1,
    RamLfeInitialMemoryV1, RamLfeInitializedMemoryCommitmentV1, RamLfeNormalFormV1,
    RamLfeProgramKeyV1, clearing::ClearingArray, ram_lfe_reference_normalize_v1,
};
use iroha_fhe::bgv::{
    BgvCandidate, BgvError, BgvProfile, Ciphertext, CiphertextShape, EvaluationKeys,
    PlaintextPrecision, SlotEncoding, SlotLinearBudget, SlotLinearError, SlotLinearLayout,
    SlotLinearMap, SlotLinearPlan, SlotLinearSegment, SwitchingKeyKind, cost::CostModel,
};
use std::fmt;
use thiserror::Error;

const SLOTS: usize = 128;
const TRACE_STEPS: usize = 7;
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
    /// A shared routing allocation, geometry or arithmetic check failed.
    #[error(transparent)]
    Routing(#[from] SlotLinearError),
    /// An underlying profile, key, arithmetic or noise admission check failed.
    #[error(transparent)]
    Bgv(#[from] BgvError),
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
    galois: [u32; TRACE_STEPS],
    routing: SlotLinearPlan<1, 1>,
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

    /// Accept a fresh input on the affine review profile and select the lowest level that holds the complete
    /// padded evaluation. Selection sees only the public profile. Each request
    /// performs the admitted modulus switches before routing.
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

    /// Plan evaluation at a public source level, including the complete transfer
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
        let input = profile.plan_switch_to_level(&profile.plan_fresh(precision)?, source_level)?;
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
            routing,
        })
    }

    /// Exact public shape of the output of every admitted evaluation.
    #[must_use]
    pub const fn output_shape(&self) -> &CiphertextShape {
        &self.output
    }

    /// Fixed Galois keys used by the shared packed routing schedule.
    #[must_use]
    pub const fn galois_elements(&self) -> &[u32; TRACE_STEPS] {
        &self.galois
    }

    /// Galois applications per request, including all padded matrix work.
    #[must_use]
    pub const fn galois_applications(&self) -> usize {
        self.routing.galois_applications()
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

/// Private padded coefficients prepared from the canonical affine normalizer.
///
/// The routing map retains every input coefficient in the 64-by-64 public
/// support. A second clearing allocation retains each output's constant and
/// 32 memory coefficients. Neither owner has a wire encoding.
pub struct RamLfeBgvAffineProgramV1 {
    identity: [u8; 32],
    memory_coefficients: ClearingArray<u16, MEMORY_COEFFICIENTS>,
    routing: SlotLinearMap<1, 1>,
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
        let routing = SlotLinearMap::prepare_rows(&plan.routing, |row, input| {
            if let Some(form) = normal.output_form(row) {
                for (to, &from) in input[..RAM_LFE_V1_INPUT_SLOTS]
                    .iter_mut()
                    .zip(&form[RAM_LFE_V1_NORMAL_INPUT_COLUMN..RAM_LFE_V1_NORMAL_LANE_COLUMN])
                {
                    *to = u32::from(from);
                }
                let start = row * MEMORY_COLUMNS;
                memory_coefficients[start] = form[0];
                memory_coefficients[start + 1..start + MEMORY_COLUMNS]
                    .copy_from_slice(&form[RAM_LFE_V1_NORMAL_LANE_COLUMN..]);
            }
            Ok(())
        })?;
        Ok(Self {
            identity: plan.identity,
            routing,
            memory_coefficients,
        })
    }

    /// Evaluate the complete packed affine map through shared BGV routing.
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
        let lowered;
        let input = if input.level() == plan.output.level() {
            input
        } else {
            lowered = profile.switch_to_level(input, plan.output.level())?;
            &lowered
        };
        let [routed]: [Ciphertext; 1] = self
            .routing
            .evaluate(profile, &plan.routing, std::array::from_ref(input), keys)?
            .try_into()
            .map_err(|_| BgvError::Kernel)?;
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
        debug_assert_eq!(output.shape(), plan.output);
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
    /// The supplied class, profile, input or evaluation keys failed arithmetic admission.
    #[error(transparent)]
    Affine(#[from] RamLfeBgvAffineErrorV1),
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
        self.plan.check_inputs(profile, input, keys)?;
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
            .evaluate_preflighted(profile, self.plan, &memory, input, keys)?;
        Ok((output, commitment))
    }
}

#[cfg(test)]
#[path = "bgv_affine_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "bgv_affine_maximum_tests.rs"]
mod maximum_tests;
