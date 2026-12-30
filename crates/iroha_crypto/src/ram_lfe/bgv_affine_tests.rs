//! Genuine encrypted affine normalization, fixed padding and refusal controls.

use super::*;
use crate::ram_lfe::{
    HiddenRamFheInstruction as Op, HiddenRamFheProgram, RamLfeReferenceInputV1,
    clearing::cleared_cells, ram_lfe_reference_execute_v1, ram_lfe_reference_normalize_v1,
};
use iroha_fhe::bgv::{
    BgvCandidate, BgvParameters, KeySet, Plaintext,
    fixtures::{self, FixtureEntropy},
};
use zeroize::Zeroizing;

fn arithmetic_profile(primes: usize) -> BgvProfile {
    BgvProfile::new(BgvParameters::derive(8, 257, 1, (40, primes), (41, 2), primes.min(2)).unwrap())
        .unwrap()
}

fn tape(instructions: impl IntoIterator<Item = Op>) -> HiddenRamFheProgram {
    let mut builder = HiddenRamFheProgram::builder().unwrap();
    for instruction in instructions {
        builder.push(instruction).unwrap();
    }
    builder.finish().unwrap()
}

fn prepared(
    plan: &RamLfeBgvAffinePlanV1,
    program: &HiddenRamFheProgram,
) -> RamLfeBgvAffineProgramV1 {
    let normal = ram_lfe_reference_normalize_v1(RamLfeClassV1::Affine, program).unwrap();
    RamLfeBgvAffineProgramV1::from_normal_form(&normal, plan).unwrap()
}

fn keys(profile: &BgvProfile, plan: &RamLfeBgvAffinePlanV1) -> KeySet {
    fixtures::key_set(
        profile,
        plan.galois_elements(),
        &mut FixtureEntropy::new([29; 64]),
    )
    .unwrap()
}

fn encrypted_input(
    profile: &BgvProfile,
    keys: &KeySet,
    input: &RamLfeReferenceInputV1,
) -> Ciphertext {
    let encoding = SlotEncoding::new(profile, profile.plaintext_precision(1).unwrap()).unwrap();
    let mut slots = Zeroizing::new([0_u64; SLOTS]);
    for (to, &from) in slots.iter_mut().zip(input.slots()) {
        *to = u64::from(from);
    }
    fixtures::encrypt(
        profile,
        &keys.public,
        &encoding.encode(profile, &*slots).unwrap(),
        &mut FixtureEntropy::new([31; 64]),
    )
    .unwrap()
}

fn assert_encrypted_matches_reference(
    profile: &BgvProfile,
    plan: &RamLfeBgvAffinePlanV1,
    keys: &KeySet,
    program: &HiddenRamFheProgram,
    input: &RamLfeReferenceInputV1,
    memory: &RamLfeInitialMemoryV1,
) -> CiphertextShape {
    let cipher = encrypted_input(profile, keys, input);
    let output = prepared(plan, program)
        .evaluate(profile, plan, memory, &cipher, &keys.evaluation)
        .unwrap();
    let opened = keys.secret.decrypt(profile, &output).unwrap();
    let slots = SlotEncoding::new(profile, profile.plaintext_precision(1).unwrap())
        .unwrap()
        .decode(&opened)
        .unwrap();
    let reference =
        ram_lfe_reference_execute_v1(RamLfeClassV1::Affine, program, memory, input).unwrap();
    let expected = reference.output().padded_for_opening();
    assert_eq!(
        crate::RamLfeOrderedOutputV1::from_bgv_plaintext(profile, &opened).unwrap(),
        expected
    );
    for (&actual, &expected) in slots[..RAM_LFE_V1_MAX_OUTPUTS]
        .iter()
        .zip(expected.scalars())
    {
        assert_eq!(actual, u64::from(expected));
    }
    assert!(slots[RAM_LFE_V1_MAX_OUTPUTS..].iter().all(|&x| x == 0));
    assert_eq!(&output.shape(), plan.output_shape());
    output.shape()
}

#[test]
fn encrypted_maximum_scale_chain_folds_without_sequential_noise_growth() {
    let profile = arithmetic_profile(3);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.plaintext_precision(1).unwrap())
            .unwrap();
    let keys = keys(&profile, &plan);
    let input = RamLfeReferenceInputV1::from_bytes(&[37; 63]).unwrap();
    let memory = RamLfeInitialMemoryV1::from_lanes(&[0; 32]).unwrap();
    let long = tape(
        [Op::LoadInput(0, 1)]
            .into_iter()
            .chain(std::iter::repeat_n(Op::MulPlain(0, 0, 128), 254))
            .chain([Op::Output(0)]),
    );
    let reduced = (0..254).fold(1_u64, |a, _| a * 128 % 257);
    let short = tape([
        Op::LoadInput(0, 1),
        Op::MulPlain(0, 0, reduced),
        Op::Output(0),
    ]);
    let normal_long = ram_lfe_reference_normalize_v1(RamLfeClassV1::Affine, &long).unwrap();
    let normal_short = ram_lfe_reference_normalize_v1(RamLfeClassV1::Affine, &short).unwrap();
    assert_eq!(normal_long.output_form(0), normal_short.output_form(0));
    let output = prepared(&plan, &long)
        .evaluate(
            &profile,
            &plan,
            &memory,
            &encrypted_input(&profile, &keys, &input),
            &keys.evaluation,
        )
        .unwrap();
    let reference = prepared(&plan, &short)
        .evaluate(
            &profile,
            &plan,
            &memory,
            &encrypted_input(&profile, &keys, &input),
            &keys.evaluation,
        )
        .unwrap();
    // Equal normalized programs and original ciphertext produce identical
    // complete output ciphertexts, not merely equal cleartext projections.
    assert_eq!(output, reference);
    assert_encrypted_matches_reference(&profile, &plan, &keys, &long, &input, &memory);
    let mut sequential = profile
        .plan_fresh(profile.plaintext_precision(1).unwrap())
        .unwrap();
    let mut rejected = false;
    for _ in 0..254 {
        match profile.plan_mul_plain(
            &sequential,
            Plaintext::constant_bound(&profile, profile.plaintext_precision(1).unwrap()),
        ) {
            Ok(next) => sequential = next,
            Err(BgvError::NoiseBudgetExceeded { .. }) => {
                rejected = true;
                break;
            }
            other => panic!("unexpected planning outcome: {other:?}"),
        }
    }
    assert!(
        rejected,
        "the instruction-by-instruction counterexample remains real"
    );
}

#[test]
fn encrypted_state_aliasing_output_snapshots_and_full_padding_match_reference() {
    let profile = arithmetic_profile(3);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.plaintext_precision(1).unwrap())
            .unwrap();
    let keys = keys(&profile, &plan);
    let input = RamLfeReferenceInputV1::from_bytes(&[0, 255, 1, 113]).unwrap();
    let memory = RamLfeInitialMemoryV1::from_lanes(&std::array::from_fn::<_, 32, _>(|i| {
        u16::try_from((i * 31 + 5) % 257).unwrap()
    }))
    .unwrap();
    let program = tape([
        Op::LoadInput(0, 2),
        Op::Output(0),
        Op::LoadState(1, 31),
        Op::Add(1, 1, 0),
        Op::StoreState(0, 1),
        Op::LoadConst(2, 256),
        Op::SubPlain(2, 2, 256),
        Op::AddPlain(2, 2, 256),
        Op::MulPlain(1, 1, 128),
        Op::LoadState(3, 0),
        Op::Add(3, 3, 1),
        Op::StoreState(31, 3),
        Op::LoadState(0, 31),
        Op::Output(0),
        Op::Output(2),
        Op::SubPlain(0, 0, 19),
        Op::Output(0),
    ]);
    let shape =
        assert_encrypted_matches_reference(&profile, &plan, &keys, &program, &input, &memory);
    let all_outputs = tape(
        [Op::LoadInput(0, 1)]
            .into_iter()
            .chain(std::iter::repeat_n(Op::Output(0), 64)),
    );
    assert_eq!(
        shape,
        assert_encrypted_matches_reference(&profile, &plan, &keys, &all_outputs, &input, &memory)
    );
    let zero = tape([Op::Output(0)]);
    assert_eq!(
        shape,
        assert_encrypted_matches_reference(&profile, &plan, &keys, &zero, &input, &memory)
    );
    assert_eq!(plan.galois_applications(), 22);
    assert_eq!(plan.galois_elements().len(), 7);
}

#[test]
fn public_plan_matches_independent_closed_noise_recurrence_at_candidate_size() {
    let current = BgvProfile::candidate(BgvCandidate::AffineF257).unwrap();
    let proposed =
        BgvProfile::new(BgvParameters::derive(14, 257, 1, (50, 4), (60, 2), 2).unwrap()).unwrap();
    // The existing C.3 four-prime proposal is tested arithmetically only. It
    // is not selected, and the missing sanitizer has no noise allowance here.
    assert_eq!(current.top_level(), 5);
    assert_eq!(proposed.top_level(), 3);
    assert_ne!(current.identity(), proposed.identity());
    let review = BgvProfile::new(BgvCandidate::AffineF257.review_parameters().unwrap()).unwrap();
    assert_eq!(review.top_level(), current.top_level());
    assert_ne!(current.identity(), review.identity());
    for profile in [current, proposed, review] {
        let plan = RamLfeBgvAffinePlanV1::plan_arithmetic_at_level(
            &profile,
            profile.plaintext_precision(1).unwrap(),
            profile.top_level(),
        )
        .unwrap();
        let encoding =
            SlotEncoding::new(&profile, profile.plaintext_precision(1).unwrap()).unwrap();
        let AffineSchedule::Packed(routing) = &plan.schedule else {
            panic!("packed routing expected");
        };
        assert_eq!((routing.baby_count(), routing.giant_count()), (8, 16));
        assert_eq!(plan.galois_applications(), 22);
        assert_eq!(routing.plaintext_products(), 126);
        let l = encoding.vector_bound().l1;
        let k = profile.key_switch_noise(profile.top_level()).unwrap();
        // Of the 128 odd group elements, 129 and 255 do not map any lower-half
        // input slot to a lower-half output slot. Both use the identity baby
        // image, so neither removes a baby key-switch term. All 16 giant
        // leaves remain nonempty. The routing bias and memory offset add 128 each.
        let expected = profile
            .fresh_noise()
            .mul_u64(126)
            .add(&k.mul_u64(192))
            .mul_u64(l)
            .add(&k.mul_u64(15))
            .add_u64(256);
        assert_eq!(plan.output_shape().bound(), &expected);
        assert!(plan.output_shape().bound() < profile.capacity(profile.top_level()).unwrap());
        assert_eq!(plan.output_shape().level(), profile.top_level());
        assert_eq!(plan.output_shape().components(), 2);
    }
}

#[test]
fn non_affine_profiles_and_short_chains_refuse_before_private_evaluation() {
    let profile = arithmetic_profile(3);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.plaintext_precision(1).unwrap())
            .unwrap();
    let program = tape([Op::LoadInput(0, 1), Op::Mul(0, 0, 0), Op::Output(0)]);
    let bounded = ram_lfe_reference_normalize_v1(RamLfeClassV1::Bounded, &program).unwrap();
    let before = cleared_cells();
    assert_eq!(
        RamLfeBgvAffineProgramV1::from_normal_form(&bounded, &plan).unwrap_err(),
        RamLfeBgvAffineErrorV1::ClassNotAffine
    );
    assert_eq!(cleared_cells(), before);
    let small =
        BgvProfile::new(BgvParameters::derive(6, 257, 1, (40, 3), (41, 2), 2).unwrap()).unwrap();
    assert_eq!(
        RamLfeBgvAffinePlanV1::plan_arithmetic(&small, small.plaintext_precision(1).unwrap())
            .unwrap_err(),
        RamLfeBgvAffineErrorV1::UnsupportedProfile
    );
    let other =
        BgvProfile::new(BgvParameters::derive(8, 65537, 1, (40, 3), (41, 2), 2).unwrap()).unwrap();
    assert_eq!(
        RamLfeBgvAffinePlanV1::plan_arithmetic(&other, other.plaintext_precision(1).unwrap())
            .unwrap_err(),
        RamLfeBgvAffineErrorV1::UnsupportedProfile
    );
    assert!(matches!(
        {
            let short = arithmetic_profile(1);
            RamLfeBgvAffinePlanV1::plan_arithmetic(&short, short.plaintext_precision(1).unwrap())
        },
        Err(RamLfeBgvAffineErrorV1::Routing(SlotLinearError::Bgv(
            BgvError::NoiseBudgetExceeded { .. }
        )))
    ));
}

#[test]
fn wrong_input_shape_profile_and_missing_keys_refuse() {
    let profile = arithmetic_profile(3);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.plaintext_precision(1).unwrap())
            .unwrap();
    let keys = keys(&profile, &plan);
    let input = RamLfeReferenceInputV1::from_bytes(&[8]).unwrap();
    let cipher = encrypted_input(&profile, &keys, &input);
    let memory = RamLfeInitialMemoryV1::from_lanes(&[1; 32]).unwrap();
    let program = prepared(&plan, &tape([Op::LoadInput(0, 1), Op::Output(0)]));
    let doubled = profile.add(&cipher, &cipher).unwrap();
    assert_eq!(
        program
            .evaluate(&profile, &plan, &memory, &doubled, &keys.evaluation)
            .unwrap_err(),
        RamLfeBgvAffineErrorV1::InputShape
    );
    let empty = fixtures::evaluation_keys(
        &profile,
        &keys.secret,
        &[],
        &mut FixtureEntropy::new([41; 64]),
    )
    .unwrap();
    assert_eq!(
        program
            .evaluate(&profile, &plan, &memory, &cipher, &empty)
            .unwrap_err(),
        RamLfeBgvAffineErrorV1::Bgv(BgvError::WrongSwitchingKey)
    );
    let another = arithmetic_profile(4);
    assert_eq!(
        program
            .evaluate(&another, &plan, &memory, &cipher, &keys.evaluation)
            .unwrap_err(),
        RamLfeBgvAffineErrorV1::Bgv(BgvError::ProfileMismatch)
    );
}

#[test]
fn prepared_mapping_retains_only_public_support_and_clears_its_memory_coefficients() {
    let profile = arithmetic_profile(3);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.plaintext_precision(1).unwrap())
            .unwrap();
    let program = tape([Op::LoadConst(0, 197), Op::Output(0)]);
    let normal = ram_lfe_reference_normalize_v1(RamLfeClassV1::Affine, &program).unwrap();
    let before = cleared_cells();
    let owner = RamLfeBgvAffineProgramV1::from_normal_form(&normal, &plan).unwrap();
    assert_eq!(
        format!("{owner:?}"),
        "[REDACTED RAM-LFE affine BGV program]"
    );
    let AffineSchedule::Packed(routing) = &plan.schedule else {
        panic!("packed routing expected");
    };
    assert_eq!(routing.coefficient_count(), 64 * 64);
    assert_eq!(routing.coefficient_bytes(), 8_192);
    assert_eq!(routing.preparation_scratch_bytes(), 129 * size_of::<u32>());
    assert_eq!(owner.memory_coefficients.len(), 64 * 33);
    // The shared map populates its own clearing row scratch. The wrapper
    // allocates only the persistent memory coefficients before the request.
    assert_eq!(cleared_cells(), before);
    drop(owner);
    assert_eq!(cleared_cells() - before, MEMORY_COEFFICIENTS);
    let failure = || -> Result<(), RamLfeBgvAffineErrorV1> {
        let _owner = RamLfeBgvAffineProgramV1::from_normal_form(&normal, &plan)?;
        Err(RamLfeBgvAffineErrorV1::InputShape)
    };
    assert!(failure().is_err());
    assert_eq!(cleared_cells() - before, MEMORY_COEFFICIENTS * 2);
    assert!(
        std::panic::catch_unwind(|| {
            let _owner = RamLfeBgvAffineProgramV1::from_normal_form(&normal, &plan).unwrap();
            panic!("test private affine owner unwind");
        })
        .is_err()
    );
    assert_eq!(cleared_cells() - before, MEMORY_COEFFICIENTS * 3);
}

#[test]
fn dense_maximum_tape_uses_every_input_slot_and_reduced_lane_constants() {
    let profile = arithmetic_profile(3);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.plaintext_precision(1).unwrap())
            .unwrap();
    let keys = keys(&profile, &plan);
    let bytes = std::array::from_fn::<_, 63, _>(|i| u8::try_from((i * 43 + 7) % 256).unwrap());
    let input = RamLfeReferenceInputV1::from_bytes(&bytes).unwrap();
    let memory = RamLfeInitialMemoryV1::from_lanes(&std::array::from_fn::<_, 32, _>(|i| {
        u16::try_from((i * 19 + 197) % 257).unwrap()
    }))
    .unwrap();
    let mut instructions = vec![Op::LoadConst(0, 0)];
    let mut expected = 256_u64;
    for slot in 0..64_u16 {
        let coefficient = (u64::from(slot) * 37 + 256) % 257;
        instructions.extend([
            Op::LoadInput(1, slot),
            Op::MulPlain(1, 1, coefficient),
            Op::Add(0, 0, 1),
        ]);
        expected = (expected + coefficient * u64::from(input.slots()[usize::from(slot)])) % 257;
    }
    for lane in [0_u16, 1, 16, 31] {
        instructions.extend([Op::LoadState(2, lane), Op::Add(0, 0, 2)]);
        expected = (expected + u64::from(memory.lanes()[usize::from(lane)])) % 257;
    }
    instructions.extend([
        Op::AddPlain(0, 0, 256),
        Op::MulPlain(0, 0, 256),
        Op::MulPlain(0, 0, 256),
    ]);
    while instructions.len() < 255 {
        instructions.push(Op::AddPlain(0, 0, 0));
    }
    instructions.push(Op::Output(0));
    assert_eq!(instructions.len(), 256);
    let program = tape(instructions);
    let clear =
        ram_lfe_reference_execute_v1(RamLfeClassV1::Affine, &program, &memory, &input).unwrap();
    assert_eq!(
        clear.output().scalars(),
        &[u16::try_from(expected).unwrap()]
    );
    assert_encrypted_matches_reference(&profile, &plan, &keys, &program, &input, &memory);
}

#[test]
fn one_prepared_map_uses_current_lanes_and_ignores_unused_input_slots() {
    let profile = arithmetic_profile(3);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.plaintext_precision(1).unwrap())
            .unwrap();
    let keys = keys(&profile, &plan);
    let input = RamLfeReferenceInputV1::from_bytes(&[37, 255, 0]).unwrap();
    let program = tape([
        Op::LoadState(0, 31),
        Op::LoadInput(1, 1),
        Op::Add(0, 0, 1),
        Op::Output(0),
        Op::LoadState(0, 0),
        Op::Output(0),
        Op::LoadConst(0, 256),
        Op::Output(0),
    ]);
    let owner = prepared(&plan, &program);
    let mut slots = Zeroizing::new([0_u64; SLOTS]);
    for (slot, &value) in slots[..64].iter_mut().zip(input.slots()) {
        *slot = u64::from(value);
    }
    for (index, slot) in slots[64..].iter_mut().enumerate() {
        *slot = ((index * 29 + 256) % 257) as u64;
    }
    let encoding = SlotEncoding::new(&profile, profile.plaintext_precision(1).unwrap()).unwrap();
    let cipher = fixtures::encrypt(
        &profile,
        &keys.public,
        &encoding.encode(&profile, &*slots).unwrap(),
        &mut FixtureEntropy::new([149; 64]),
    )
    .unwrap();
    let memory_a = RamLfeInitialMemoryV1::from_lanes(&std::array::from_fn::<_, 32, _>(|i| {
        u16::try_from((i * 13 + 256) % 257).unwrap()
    }))
    .unwrap();
    let memory_b = RamLfeInitialMemoryV1::from_lanes(&std::array::from_fn::<_, 32, _>(|i| {
        u16::try_from((i * 31 + 17) % 257).unwrap()
    }))
    .unwrap();
    let mut first = None;
    for (run, memory) in [&memory_a, &memory_b, &memory_a].into_iter().enumerate() {
        let result = owner
            .evaluate(&profile, &plan, memory, &cipher, &keys.evaluation)
            .unwrap();
        let opened = keys.secret.decrypt(&profile, &result).unwrap();
        let actual = encoding.decode(&opened).unwrap();
        let reference =
            ram_lfe_reference_execute_v1(RamLfeClassV1::Affine, &program, memory, &input).unwrap();
        let padded = reference.output().padded_for_opening();
        for (&value, &expected) in actual[..64].iter().zip(padded.scalars()) {
            assert_eq!(value, u64::from(expected));
        }
        assert!(actual[64..].iter().all(|&x| x == 0));
        assert_eq!(actual[0], (u64::from(memory.lanes()[31]) + 37) % 257);
        assert_eq!(actual[1], u64::from(memory.lanes()[0]));
        assert_eq!(actual[2], 256);
        assert_eq!(&result.shape(), plan.output_shape());
        if run == 0 {
            first = Some(result);
        } else if run == 2 {
            assert_eq!(Some(result), first);
        }
    }
}

#[test]
fn prepared_map_profile_mismatch_refuses_before_reading_current_lanes() {
    let profile = arithmetic_profile(3);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.plaintext_precision(1).unwrap())
            .unwrap();
    let other = arithmetic_profile(4);
    let other_plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&other, other.plaintext_precision(1).unwrap())
            .unwrap();
    let program = tape([Op::LoadState(0, 31), Op::Output(0)]);
    let owner = prepared(&other_plan, &program);
    let keys = keys(&profile, &plan);
    let input = RamLfeReferenceInputV1::from_bytes(&[17]).unwrap();
    let cipher = encrypted_input(&profile, &keys, &input);
    let memory = RamLfeInitialMemoryV1::from_lanes(&[256; 32]).unwrap();
    let before = cleared_cells();
    assert_eq!(
        owner
            .evaluate(&profile, &plan, &memory, &cipher, &keys.evaluation)
            .unwrap_err(),
        RamLfeBgvAffineErrorV1::Bgv(BgvError::ProfileMismatch)
    );
    assert_eq!(
        cleared_cells(),
        before,
        "no request initialization buffer existed"
    );
}

#[test]
fn effective_f257_affine_under_prime_power_masters_matches_current_memory_and_reference() {
    let program = tape([
        Op::LoadInput(0, 1),
        Op::Output(0),
        Op::LoadState(1, 31),
        Op::Add(1, 1, 0),
        Op::StoreState(0, 1),
        Op::MulPlain(1, 1, 128),
        Op::LoadState(2, 0),
        Op::Add(2, 2, 1),
        Op::Output(2),
        Op::SubPlain(1, 1, 256),
        Op::Output(1),
    ]);
    let input = RamLfeReferenceInputV1::from_bytes(&[37, 255, 0, 128]).unwrap();
    for master_exponent in [2, 3] {
        let profile = BgvProfile::new(
            BgvParameters::derive(8, 257, master_exponent, (50, 4), (60, 2), 2).unwrap(),
        )
        .unwrap();
        let precision = profile.plaintext_precision(1).unwrap();
        let plan = RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, precision).unwrap();
        assert_eq!(plan.input.plaintext_precision(), precision);
        assert_eq!(
            plan.input.bound(),
            &iroha_fhe::natural::Natural::from_u64(
                128 + profile.master_plaintext_modulus() * 21 * (2 * profile.degree() as u64 + 1)
            )
        );
        let keys = keys(&profile, &plan);
        for seed in [7_u16, 191, 7] {
            let lanes =
                std::array::from_fn::<_, 32, _>(|i| (seed + u16::try_from(i).unwrap() * 3) % 257);
            let memory = RamLfeInitialMemoryV1::from_lanes(&lanes).unwrap();
            let shape = assert_encrypted_matches_reference(
                &profile, &plan, &keys, &program, &input, &memory,
            );
            assert_eq!(shape.plaintext_precision(), precision);
        }
        let before = cleared_cells();
        assert_eq!(
            RamLfeBgvAffinePlanV1::plan_arithmetic(
                &profile,
                profile.plaintext_precision(2).unwrap()
            )
            .unwrap_err(),
            RamLfeBgvAffineErrorV1::UnsupportedProfile
        );
        let other = arithmetic_profile(3);
        assert_eq!(
            RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, other.plaintext_precision(1).unwrap())
                .unwrap_err(),
            RamLfeBgvAffineErrorV1::Bgv(BgvError::ProfileMismatch)
        );
        assert_eq!(cleared_cells(), before);
    }
}

#[test]
fn public_source_levels_use_actual_switches_and_reject_substituted_shapes() {
    let profile = arithmetic_profile(4);
    let precision = profile.plaintext_precision(1).unwrap();
    let top = RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, precision).unwrap();
    let keys = keys(&profile, &top);
    let input = RamLfeReferenceInputV1::from_bytes(&[255; 63]).unwrap();
    let mut ciphertext = encrypted_input(&profile, &keys, &input);
    let memory = RamLfeInitialMemoryV1::from_lanes(&[256; 32]).unwrap();
    let program = tape([
        Op::LoadInput(0, 63),
        Op::LoadState(1, 31),
        Op::Add(0, 0, 1),
        Op::Output(0),
        Op::Output(1),
    ]);
    let prepared = prepared(&top, &program);
    let encoding = SlotEncoding::new(&profile, precision).unwrap();
    let automatic = prepared
        .evaluate(&profile, &top, &memory, &ciphertext, &keys.evaluation)
        .unwrap();
    let mut lowest = profile.top_level();
    let mut admitted = 0;
    for level in (0..=profile.top_level()).rev() {
        if ciphertext.level() > level {
            ciphertext = profile.switch_down(&ciphertext).unwrap();
        }
        if level != profile.top_level() {
            assert_eq!(
                prepared
                    .evaluate(&profile, &top, &memory, &ciphertext, &keys.evaluation)
                    .unwrap_err(),
                RamLfeBgvAffineErrorV1::InputShape
            );
        }
        match RamLfeBgvAffinePlanV1::plan_arithmetic_at_level(&profile, precision, level) {
            Ok(plan) => {
                lowest = level;
                let out = prepared
                    .evaluate(&profile, &plan, &memory, &ciphertext, &keys.evaluation)
                    .unwrap();
                assert_eq!(out.shape(), *plan.output_shape());
                assert_eq!(out.level(), level);
                if automatic.level() == level {
                    assert_eq!(
                        automatic, out,
                        "automatic and explicit transfers must agree word-for-word"
                    );
                }
                let plain = keys.secret.decrypt(&profile, &out).unwrap();
                let slots = encoding.decode(&plain).unwrap();
                assert_eq!(&slots[..2], &[254, 256]);
                assert!(slots[2..].iter().all(|&slot| slot == 0));
                admitted += 1;
            }
            Err(RamLfeBgvAffineErrorV1::Routing(SlotLinearError::Bgv(
                BgvError::NoiseBudgetExceeded { .. },
            )))
            | Err(RamLfeBgvAffineErrorV1::Bgv(BgvError::NoiseBudgetExceeded { .. })) => {}
            other => panic!("unexpected level {level} plan: {other:?}"),
        }
    }
    assert_eq!(automatic.level(), lowest);
    assert!(admitted >= 2, "fixture must execute at a reduced level");
    assert!(matches!(
        RamLfeBgvAffinePlanV1::plan_arithmetic_at_level(&profile, precision, usize::MAX),
        Err(RamLfeBgvAffineErrorV1::Bgv(BgvError::LevelMismatch { .. }))
    ));
}

#[test]
fn local_threshold_and_single_key_open_the_same_padded_affine_commitment() {
    use crate::{RamLfeOrderedOutputV1, RamLfeOutputBlindingV1, RamLfeOutputCommitmentV1};
    use iroha_fhe::bgv::threshold::{DealerKeyShares, ThresholdContext, ThresholdSelection};

    let profile = arithmetic_profile(4);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.master_plaintext()).unwrap();
    let keys = keys(&profile, &plan);
    let program = tape([
        Op::LoadInput(0, 1),
        Op::AddPlain(0, 0, 1),
        Op::Output(0),
        Op::Output(1),
    ]);
    let input = RamLfeReferenceInputV1::from_bytes(&[255]).unwrap();
    let memory = RamLfeInitialMemoryV1::from_lanes(&[0; 32]).unwrap();
    let output = prepared(&plan, &program)
        .evaluate(
            &profile,
            &plan,
            &memory,
            &encrypted_input(&profile, &keys, &input),
            &keys.evaluation,
        )
        .unwrap();
    let plain = keys.secret.decrypt(&profile, &output).unwrap();
    let single = RamLfeOrderedOutputV1::from_bgv_plaintext(&profile, &plain).unwrap();

    let context = ThresholdContext::new(&profile, [42; 32], 1, 2, vec![1, 2, 3]).unwrap();
    let budget = DealerKeyShares::required_secret_bytes(&profile, &context).unwrap();
    let mut dealer =
        DealerKeyShares::split(&profile, context.clone(), keys.secret, budget).unwrap();
    let subset = [1, 3];
    let selection =
        ThresholdSelection::new(&profile, &context, *dealer.instance(), &subset).unwrap();
    let shares = subset
        .into_iter()
        .map(|id| {
            dealer
                .take_share(id)
                .unwrap()
                .try_into_subset_additive(&profile, &selection)
                .unwrap()
        })
        .collect();
    let limit = selection
        .required_opening_secret_bytes(&profile, output.level())
        .unwrap();
    let threshold_plain = selection
        .open_local(&profile, &output, shares, limit)
        .unwrap();
    let opened = RamLfeOrderedOutputV1::from_bgv_plaintext(&profile, &threshold_plain).unwrap();
    let reference =
        ram_lfe_reference_execute_v1(RamLfeClassV1::Affine, &program, &memory, &input).unwrap();
    assert_eq!(reference.output().scalars(), &[256, 0]);
    assert_eq!(opened, reference.output().padded_for_opening());
    let blinding = RamLfeOutputBlindingV1::from_bytes([73; 32]).unwrap();
    assert_eq!(
        RamLfeOutputCommitmentV1::commit(&single, &blinding).unwrap(),
        RamLfeOutputCommitmentV1::commit(&opened, &blinding).unwrap()
    );
}

#[test]
fn committed_affine_execution_checks_the_opening_and_rederives_each_requests_memory() {
    use crate::{RamLfeOrderedOutputV1, RamLfeQueryLimitV1};
    let profile = arithmetic_profile(4);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.master_plaintext()).unwrap();
    let keys = keys(&profile, &plan);
    let input = RamLfeReferenceInputV1::from_bytes(&[77]).unwrap();
    let encrypted = encrypted_input(&profile, &keys, &input);
    let key = RamLfeProgramKeyV1::from_bytes([3; 32]).unwrap();
    let limit = RamLfeQueryLimitV1::new(30, 10).unwrap();
    let tape_a = tape([
        Op::LoadState(0, 31),
        Op::LoadInput(1, 1),
        Op::Add(0, 0, 1),
        Op::Output(0),
    ]);
    let identity =
        RamLfeFunctionIdentityV1::commit(RamLfeClassV1::Affine, &key, &tape_a, limit).unwrap();
    let prepared = RamLfeBgvAffineFunctionV1::prepare(&identity, &key, &tape_a, &plan).unwrap();
    let wrong = RamLfeProgramKeyV1::from_bytes([4; 32]).unwrap();
    assert!(matches!(
        RamLfeBgvAffineFunctionV1::prepare(&identity, &wrong, &tape_a, &plan),
        Err(RamLfeBgvAffineFunctionErrorV1::Canonical(
            RamLfeError::CommitmentMismatch
        ))
    ));
    let other = tape([Op::Output(1)]);
    assert!(matches!(
        RamLfeBgvAffineFunctionV1::prepare(&identity, &key, &other, &plan),
        Err(RamLfeBgvAffineFunctionErrorV1::Canonical(
            RamLfeError::CommitmentMismatch
        ))
    ));
    let bounded =
        RamLfeFunctionIdentityV1::commit(RamLfeClassV1::Bounded, &key, &tape_a, limit).unwrap();
    assert!(matches!(
        RamLfeBgvAffineFunctionV1::prepare(&bounded, &key, &tape_a, &plan),
        Err(RamLfeBgvAffineFunctionErrorV1::Affine(
            RamLfeBgvAffineErrorV1::ClassNotAffine
        ))
    ));
    let a = RamLfeExecutionContextIdV1::commit(b"a").unwrap();
    let b = RamLfeExecutionContextIdV1::commit(b"b").unwrap();
    let mut seen = Vec::new();
    for (associated, context) in [(b"x", a), (b"x", b), (b"y", a), (b"x", a)] {
        let (cipher, commitment) = prepared
            .evaluate(&profile, &encrypted, &keys.evaluation, associated, context)
            .unwrap();
        let digest = RamLfeAssociatedDataHashV1::commit(associated).unwrap();
        let memory = RamLfeInitialMemoryV1::derive(&key, identity.id().unwrap(), digest).unwrap();
        assert_eq!(
            commitment,
            RamLfeInitializedMemoryCommitmentV1::commit(
                &key,
                identity.id().unwrap(),
                digest,
                context,
                &memory
            )
            .unwrap()
        );
        let decrypted = keys.secret.decrypt(&profile, &cipher).unwrap();
        let reference =
            ram_lfe_reference_execute_v1(identity.class, &tape_a, &memory, &input).unwrap();
        assert_eq!(
            RamLfeOrderedOutputV1::from_bgv_plaintext(&profile, &decrypted).unwrap(),
            reference.output().padded_for_opening()
        );
        seen.push((cipher, commitment));
    }
    assert_eq!(seen[0].0, seen[1].0);
    assert_ne!(seen[0].1, seen[1].1);
    assert_ne!(seen[0].1, seen[2].1);
    assert_eq!(seen[0], seen[3]);
    let altered = profile.add(&encrypted, &encrypted).unwrap();
    let before = cleared_cells();
    assert!(matches!(
        prepared.evaluate(&profile, &altered, &keys.evaluation, b"x", a),
        Err(RamLfeBgvAffineFunctionErrorV1::Affine(
            RamLfeBgvAffineErrorV1::InputShape
        ))
    ));
    assert_eq!(cleared_cells(), before);
}

#[test]
fn policy_bound_affine_evaluation_uses_the_exact_keys_input_and_result() {
    use crate::{
        RamLfeOpeningKeyCommitmentV1, RamLfeOrderedOutputV1, RamLfePrfKeyCommitmentV1,
        RamLfeQueryLimitV1, RamLfeRelationIdV1,
    };

    let profile = arithmetic_profile(4);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.master_plaintext()).unwrap();
    let keys = keys(&profile, &plan);
    let input = RamLfeReferenceInputV1::from_bytes(&[17]).unwrap();
    let key = RamLfeProgramKeyV1::from_bytes([3; 32]).unwrap();
    let tape = tape([
        Op::LoadState(0, 31),
        Op::LoadInput(1, 1),
        Op::Add(0, 0, 1),
        Op::Output(0),
    ]);
    let function = RamLfeFunctionIdentityV1::commit(
        RamLfeClassV1::Affine,
        &key,
        &tape,
        RamLfeQueryLimitV1::new(30, 10).unwrap(),
    )
    .unwrap();
    let policy = RamLfePolicyV1 {
        function,
        profile: RamLfeProfileIdV1::from_descriptor(&profile.parameters().canonical_bytes())
            .unwrap(),
        encryption_key: RamLfeEncryptionKeyCommitmentV1::commit(
            &keys.public.to_bytes(&profile).unwrap(),
        )
        .unwrap(),
        evaluation_key: RamLfeEvaluationKeyCommitmentV1::commit(
            &keys.evaluation.to_bytes(&profile).unwrap(),
        )
        .unwrap(),
        opening_key: RamLfeOpeningKeyCommitmentV1::commit(b"opening").unwrap(),
        prf_key: RamLfePrfKeyCommitmentV1::commit(b"prf").unwrap(),
        relation: RamLfeRelationIdV1::from_descriptor(b"relation").unwrap(),
    };
    let prepare = || RamLfeBgvAffineFunctionV1::prepare(&function, &key, &tape, &plan).unwrap();
    let bind = |candidate: &RamLfePolicyV1| {
        prepare().bind_policy(candidate, &profile, &keys.public, &keys.evaluation)
    };
    let other_function = RamLfeFunctionIdentityV1::commit(
        RamLfeClassV1::Affine,
        &key,
        &tape,
        RamLfeQueryLimitV1::new(31, 10).unwrap(),
    )
    .unwrap();
    for mismatch in [
        RamLfePolicyV1 {
            function: other_function,
            ..policy
        },
        RamLfePolicyV1 {
            profile: RamLfeProfileIdV1::from_descriptor(b"another profile").unwrap(),
            ..policy
        },
        RamLfePolicyV1 {
            encryption_key: RamLfeEncryptionKeyCommitmentV1::commit(b"another key").unwrap(),
            ..policy
        },
        RamLfePolicyV1 {
            evaluation_key: RamLfeEvaluationKeyCommitmentV1::commit(b"another key").unwrap(),
            ..policy
        },
    ] {
        assert!(matches!(
            bind(&mismatch),
            Err(RamLfeBgvAffineFunctionErrorV1::Canonical(
                RamLfeError::CommitmentMismatch
            ))
        ));
    }
    let wrong_key = RamLfePolicyV1 {
        encryption_key: RamLfeEncryptionKeyCommitmentV1::commit(b"another key").unwrap(),
        ..policy
    };
    assert!(
        plan.encrypt(&wrong_key, &profile, &keys.public, &input)
            .is_err()
    );
    let encrypted = plan
        .encrypt(&policy, &profile, &keys.public, &input)
        .unwrap();
    let reduced = RamLfeBgvAffinePlanV1::plan_arithmetic_at_level(
        &profile,
        profile.master_plaintext(),
        plan.output_shape().level(),
    )
    .unwrap();
    let switched = reduced
        .encrypt(&policy, &profile, &keys.public, &input)
        .unwrap();
    assert!(switched.ciphertext().level() < encrypted.ciphertext().level());
    let packed = keys
        .secret
        .decrypt(&profile, switched.ciphertext())
        .unwrap();
    let slots = SlotEncoding::new(&profile, profile.master_plaintext())
        .unwrap()
        .decode(&packed)
        .unwrap();
    assert!(
        slots[..RAM_LFE_V1_INPUT_SLOTS].iter().copied().eq(input
            .slots()
            .iter()
            .copied()
            .map(u64::from))
    );
    assert!(
        slots[RAM_LFE_V1_INPUT_SLOTS..]
            .iter()
            .all(|&value| value == 0)
    );

    let evaluator = bind(&policy).unwrap();
    let context = RamLfeExecutionContextIdV1::commit(b"execution").unwrap();
    assert!(evaluator.evaluate(&switched, b"request", context).is_err());
    let other_policy = RamLfePolicyV1 {
        function: other_function,
        ..policy
    };
    let other = plan
        .encrypt(&other_policy, &profile, &keys.public, &input)
        .unwrap();
    assert!(evaluator.evaluate(&other, b"request", context).is_err());
    assert!(evaluator.evaluate(&encrypted, &[0; 513], context).is_err());
    let result = evaluator.evaluate(&encrypted, b"request", context).unwrap();
    let ciphertext = result.ciphertext();
    let statement = *result.statement();
    let ad = RamLfeAssociatedDataHashV1::commit(b"request").unwrap();
    let memory = RamLfeInitialMemoryV1::derive(&key, function.id().unwrap(), ad).unwrap();
    assert_eq!(
        statement,
        RamLfeBgvAffineEvaluationV1 {
            policy: policy.commitment().unwrap(),
            context,
            associated_data: ad,
            initialized_memory: RamLfeInitializedMemoryCommitmentV1::commit(
                &key,
                function.id().unwrap(),
                ad,
                context,
                &memory,
            )
            .unwrap(),
            input_ciphertext: RamLfeInputCiphertextCommitmentV1::commit(
                &encrypted.ciphertext().to_bytes(&profile).unwrap()
            )
            .unwrap(),
            output_ciphertext: RamLfeOutputCiphertextCommitmentV1::commit(
                &ciphertext.to_bytes(&profile).unwrap()
            )
            .unwrap(),
        }
    );
    let decrypted = keys.secret.decrypt(&profile, ciphertext).unwrap();
    let reference = ram_lfe_reference_execute_v1(function.class, &tape, &memory, &input).unwrap();
    assert_eq!(
        RamLfeOrderedOutputV1::from_bgv_plaintext(&profile, &decrypted).unwrap(),
        reference.output().padded_for_opening()
    );
}

#[test]
fn public_affine_planning_pins_the_exact_review_profile_before_private_work() {
    let review = BgvCandidate::AffineF257.review_parameters().unwrap();
    let profile = BgvProfile::new(review).unwrap();
    let precision = profile.master_plaintext();
    let plan = RamLfeBgvAffinePlanV1::new(&profile, precision).unwrap();
    let full = RamLfeBgvAffinePlanV1::at_level(&profile, precision, profile.top_level()).unwrap();
    assert!(plan.output_shape().level() <= full.output_shape().level());
    for parameters in [
        BgvCandidate::AffineF257.parameters(),
        BgvParameters::derive(14, 257, 1, (50, 4), (60, 2), 2).unwrap(),
        BgvParameters::derive(15, 257, 1, (50, 6), (60, 2), 1).unwrap(),
        BgvParameters::derive(15, 257, 1, (51, 6), (60, 2), 2).unwrap(),
    ] {
        let other = BgvProfile::new(parameters).unwrap();
        let precision = other.master_plaintext();
        assert_eq!(
            RamLfeBgvAffinePlanV1::new(&other, precision).unwrap_err(),
            RamLfeBgvAffineErrorV1::UnreviewedParameters
        );
        assert_eq!(
            RamLfeBgvAffinePlanV1::at_level(&other, precision, other.top_level()).unwrap_err(),
            RamLfeBgvAffineErrorV1::UnreviewedParameters
        );
        assert_eq!(
            RamLfeBgvAffinePlanV1::for_proof(&other).unwrap_err(),
            RamLfeBgvAffineErrorV1::UnreviewedParameters
        );
    }
}

#[test]
fn affine_proof_plan_pins_review_geometry_and_exact_schedule() {
    let profile = BgvProfile::new(BgvCandidate::AffineF257.review_parameters().unwrap()).unwrap();
    let plan = RamLfeBgvAffinePlanV1::for_proof(&profile).unwrap();
    let AffineSchedule::Proof(broadcast) = &plan.schedule else {
        panic!("broadcast schedule expected");
    };
    let precision = profile.master_plaintext();
    assert_eq!(plan.input, profile.plan_fresh(precision).unwrap());
    assert_eq!(plan.input.level(), 5);
    assert_eq!(plan.input.bound().to_u64(), Some(353_703_317));
    assert_eq!(plan.galois_elements().len(), 7);
    assert_eq!(plan.galois_applications(), 64 * 7);
    let encoding = SlotEncoding::new(&profile, precision).unwrap();
    let lowered = profile.plan_switch_to_level(&plan.input, 1).unwrap();
    // Seven doublings contribute 128 copies of the masked source and
    // 127 key-switch errors. Zero initialization and the offset add 128 each.
    let expected = lowered
        .bound()
        .mul_u64(encoding.mask_bound().l1 * 128)
        .add(&profile.key_switch_noise(1).unwrap().mul_u64(127));
    assert_eq!(broadcast.level(), 1);
    assert_eq!(broadcast.bound(), &expected);
    assert_eq!(broadcast.bound().to_u64(), Some(4_450_390_386_988));
    let output = plan.output_shape();
    assert_eq!(output.plaintext_precision(), precision);
    assert_eq!(output.level(), 1);
    assert_eq!(output.components(), 2);
    assert_eq!(
        output.bound(),
        &expected
            .mul_u64(encoding.vector_bound().l1 * 64)
            .add_u64(256)
    );
    assert_eq!(output.bound().to_u64(), Some(4_666_572_550_426_329_344));
    assert!(output.bound() < profile.capacity(1).unwrap());
    assert!(matches!(
        RamLfeBgvAffinePlanV1::plan_proof(&arithmetic_profile(1)),
        Err(RamLfeBgvAffineErrorV1::Bgv(
            BgvError::NoiseBudgetExceeded { .. }
        ))
    ));
}

#[test]
fn affine_proof_input_binds_the_native_ciphertext_and_rejects_before_sampling() {
    use crate::{RamLfePrfKeyCommitmentV1, RamLfeQueryLimitV1, RamLfeRelationIdV1};

    let profile = BgvProfile::new(BgvCandidate::AffineF257.review_parameters().unwrap()).unwrap();
    let plan = RamLfeBgvAffinePlanV1::for_proof(&profile).unwrap();
    let secret = SecretKey::generate(&profile).unwrap();
    let public = PublicKey::generate(&profile, &secret).unwrap();
    let frame = public.to_bytes(&profile).unwrap();
    let policy = RamLfePolicyV1 {
        function: RamLfeFunctionIdentityV1::commit(
            RamLfeClassV1::Affine,
            &RamLfeProgramKeyV1::from_bytes([0x19; 32]).unwrap(),
            &tape([Op::LoadInput(0, 0), Op::Output(0)]),
            RamLfeQueryLimitV1::new(1, 1).unwrap(),
        )
        .unwrap(),
        profile: RamLfeProfileIdV1::from_descriptor(&profile.parameters().canonical_bytes())
            .unwrap(),
        encryption_key: RamLfeEncryptionKeyCommitmentV1::commit(&frame).unwrap(),
        opening_key: RamLfeOpeningKeyCommitmentV1::commit(&frame).unwrap(),
        evaluation_key: RamLfeEvaluationKeyCommitmentV1::commit(b"evaluation").unwrap(),
        prf_key: RamLfePrfKeyCommitmentV1::commit(b"prf").unwrap(),
        relation: RamLfeRelationIdV1::from_descriptor(b"input relation").unwrap(),
    };
    let encoding = SlotEncoding::new(&profile, profile.master_plaintext()).unwrap();
    for bytes in [&[][..], &[255; 63][..]] {
        let input = RamLfeReferenceInputV1::from_bytes(bytes).unwrap();
        let plaintext = pack_reference_input(&profile, &encoding, &input).unwrap();
        let (encrypted, replay) = plan
            .encrypt_for_proof(
                &policy,
                &profile,
                &public,
                &input,
                |encrypted, mask, e0, e1| {
                    assert_eq!(encrypted.policy, policy.commitment().unwrap());
                    assert_eq!(encrypted.ciphertext().shape(), plan.input);
                    fixtures::encrypt_from_coins(&profile, &public, &plaintext, mask, e0, e1)
                        .unwrap()
                },
            )
            .unwrap();
        assert_eq!(encrypted.ciphertext(), &replay);
        let decrypted = secret.decrypt(&profile, encrypted.ciphertext()).unwrap();
        assert_eq!(decrypted.coefficients(), plaintext.coefficients());
    }

    let input = RamLfeReferenceInputV1::from_bytes(&[1]).unwrap();
    let refuse = |candidate: &RamLfeBgvAffinePlanV1, policy: &RamLfePolicyV1| {
        let before = cleared_cells();
        let result =
            candidate.encrypt_for_proof(policy, &profile, &public, &input, |_, _, _, _| -> () {
                panic!("invalid input reached the prover")
            });
        assert!(result.is_err());
        assert_eq!(cleared_cells(), before, "rejected input reached packing");
    };
    refuse(
        &RamLfeBgvAffinePlanV1::new(&profile, profile.master_plaintext()).unwrap(),
        &policy,
    );
    let mut lowered = plan.clone();
    lowered.input = profile.plan_switch_to_level(&plan.input, 1).unwrap();
    refuse(&lowered, &policy);
    refuse(
        &plan,
        &RamLfePolicyV1 {
            encryption_key: RamLfeEncryptionKeyCommitmentV1::commit(b"wrong key").unwrap(),
            ..policy
        },
    );
    refuse(
        &plan,
        &RamLfePolicyV1 {
            profile: RamLfeProfileIdV1::from_descriptor(b"wrong profile").unwrap(),
            ..policy
        },
    );
}

#[test]
fn affine_proof_broadcasts_match_native_column_evaluation_and_reference() {
    let profile = arithmetic_profile(4);
    let plan = RamLfeBgvAffinePlanV1::plan_proof(&profile).unwrap();
    let keys = keys(&profile, &plan);
    let bytes = std::array::from_fn::<_, 63, _>(|i| u8::try_from((i * 29 + 5) % 256).unwrap());
    let input = RamLfeReferenceInputV1::from_bytes(&bytes).unwrap();
    let encrypted = encrypted_input(&profile, &keys, &input);
    let memory = RamLfeInitialMemoryV1::from_lanes(&[41; 32]).unwrap();
    let mut instructions = vec![Op::LoadState(0, 31)];
    let mut columns = [[0_u64; SLOTS]; RAM_LFE_V1_INPUT_SLOTS];
    for (slot, column) in (0_u16..).zip(&mut columns) {
        column[0] = (u64::from(slot) * 37 + 256) % 257;
        instructions.extend([
            Op::LoadInput(1, slot),
            Op::MulPlain(1, 1, column[0]),
            Op::Add(0, 0, 1),
        ]);
    }
    columns[63][1] = 1;
    instructions.extend([
        Op::Output(0),
        Op::LoadInput(2, 63),
        Op::SubPlain(2, 2, 1),
        Op::Output(2),
        Op::LoadConst(3, 19),
        Op::Output(3),
    ]);
    let program = tape(instructions);
    let actual = prepared(&plan, &program)
        .evaluate(&profile, &plan, &memory, &encrypted, &keys.evaluation)
        .unwrap();

    // Assemble the complete ciphertext directly from the public broadcasts
    // and the fixture columns, independent of preparation and normalization.
    let precision = profile.master_plaintext();
    let encoding = SlotEncoding::new(&profile, precision).unwrap();
    let zero = Plaintext::constant(&profile, precision, 0).unwrap();
    let mut sum = Ciphertext::trivial(&profile, &zero, 1).unwrap();
    let mut broadcasts = plan
        .proof_broadcasts(&profile, &encrypted, &keys.evaluation)
        .unwrap();
    assert_eq!(broadcasts.len(), columns.len());
    for (slot, column) in columns.iter().enumerate() {
        let broadcast = broadcasts.next().unwrap().unwrap();
        let selected = keys.secret.decrypt(&profile, &broadcast).unwrap();
        assert_eq!(selected.coefficients()[0], u64::from(input.slots()[slot]));
        assert!(selected.coefficients()[1..].iter().all(|&word| word == 0));
        let encoded = encoding.encode(&profile, column).unwrap();
        let term = profile.mul_plain(&broadcast, &encoded).unwrap();
        sum = profile.add(&sum, &term).unwrap();
    }
    assert!(broadcasts.next().is_none());
    let mut offset = [0_u64; SLOTS];
    offset[..3].copy_from_slice(&[41, 256, 19]);
    let offset = encoding.encode(&profile, &offset).unwrap();
    assert_eq!(actual, profile.add_plain(&sum, &offset).unwrap());
    assert_eq!(&actual.shape(), plan.output_shape());
    assert_eq!(
        actual.shape().bound().to_u64(),
        Some(36_621_342_752_112_896)
    );
    let opened = keys.secret.decrypt(&profile, &actual).unwrap();
    let reference =
        ram_lfe_reference_execute_v1(RamLfeClassV1::Affine, &program, &memory, &input).unwrap();
    assert_eq!(
        RamLfeOrderedOutputV1::from_bgv_plaintext(&profile, &opened).unwrap(),
        reference.output().padded_for_opening()
    );
}

#[test]
fn affine_proof_rejects_wrong_schedule_shape_and_keys_and_clears_columns() {
    let profile = arithmetic_profile(4);
    let plan = RamLfeBgvAffinePlanV1::plan_proof(&profile).unwrap();
    let packed =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.master_plaintext()).unwrap();
    let keys = keys(&profile, &plan);
    let input = RamLfeReferenceInputV1::from_bytes(&[8]).unwrap();
    let cipher = encrypted_input(&profile, &keys, &input);
    assert!(matches!(
        packed.proof_broadcasts(&profile, &cipher, &keys.evaluation),
        Err(RamLfeBgvAffineErrorV1::ScheduleMismatch)
    ));
    let lowered = profile.switch_to_level(&cipher, 1).unwrap();
    assert!(matches!(
        plan.proof_broadcasts(&profile, &lowered, &keys.evaluation),
        Err(RamLfeBgvAffineErrorV1::InputShape)
    ));
    let empty = fixtures::evaluation_keys(
        &profile,
        &keys.secret,
        &[],
        &mut FixtureEntropy::new([41; 64]),
    )
    .unwrap();
    assert!(matches!(
        plan.proof_broadcasts(&profile, &cipher, &empty),
        Err(RamLfeBgvAffineErrorV1::Bgv(BgvError::WrongSwitchingKey))
    ));
    let program = tape([Op::LoadInput(0, 0), Op::Output(0)]);
    let memory = RamLfeInitialMemoryV1::from_lanes(&[0; 32]).unwrap();
    let proof_owner = prepared(&plan, &program);
    let packed_owner = prepared(&packed, &program);
    for (owner, wrong_plan) in [(&proof_owner, &packed), (&packed_owner, &plan)] {
        assert_eq!(
            owner
                .evaluate(&profile, wrong_plan, &memory, &cipher, &keys.evaluation)
                .unwrap_err(),
            RamLfeBgvAffineErrorV1::ScheduleMismatch
        );
    }
    let before = cleared_cells();
    drop(proof_owner);
    assert_eq!(
        cleared_cells() - before,
        MEMORY_COEFFICIENTS + INPUT_COEFFICIENTS
    );
}

/// Use an actual generated key set and encrypted tape at the bounded arithmetic
/// test degree. Public planning still requires the complete affine profile.
struct LocalOpening {
    profile: BgvProfile,
    prover: RamLfeBgvAffineProverV1,
    policy: RamLfePolicyV1,
    result: RamLfeBgvAffineResultV1,
    another: RamLfeBgvAffineResultV1,
}

fn local_opening() -> LocalOpening {
    use crate::{RamLfePrfKeyCommitmentV1, RamLfeQueryLimitV1, RamLfeRelationIdV1};
    let profile = arithmetic_profile(4);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.master_plaintext()).unwrap();
    let (prover, public, evaluation) = RamLfeBgvAffineProverV1::generate(&profile, &plan).unwrap();
    let opener = prover.opening_key();
    let frame = public.to_bytes(&profile).unwrap();
    assert_eq!(
        opener.encryption_key(),
        RamLfeEncryptionKeyCommitmentV1::commit(&frame).unwrap()
    );
    assert_eq!(
        opener.opening_key(),
        RamLfeOpeningKeyCommitmentV1::commit(&frame).unwrap()
    );
    assert_ne!(
        opener.encryption_key().as_hash(),
        opener.opening_key().as_hash()
    );
    assert_eq!(
        opener.evaluation_key(),
        RamLfeEvaluationKeyCommitmentV1::commit(&evaluation.to_bytes(&profile).unwrap()).unwrap()
    );

    let key = RamLfeProgramKeyV1::from_bytes([0x43; 32]).unwrap();
    let program = tape([
        Op::LoadInput(0, 1),
        Op::AddPlain(0, 0, 1),
        Op::Output(0),
        Op::Output(1),
    ]);
    let function = RamLfeFunctionIdentityV1::commit(
        RamLfeClassV1::Affine,
        &key,
        &program,
        RamLfeQueryLimitV1::new(2, 2).unwrap(),
    )
    .unwrap();
    let policy = RamLfePolicyV1 {
        function,
        profile: RamLfeProfileIdV1::from_descriptor(&profile.parameters().canonical_bytes())
            .unwrap(),
        encryption_key: opener.encryption_key(),
        evaluation_key: opener.evaluation_key(),
        opening_key: opener.opening_key(),
        prf_key: RamLfePrfKeyCommitmentV1::commit(b"local prf").unwrap(),
        relation: RamLfeRelationIdV1::from_descriptor(b"local relation").unwrap(),
    };
    let execute = |input: u8, context: &[u8]| {
        let encrypted = plan
            .encrypt(
                &policy,
                &profile,
                &public,
                &RamLfeReferenceInputV1::from_bytes(&[input]).unwrap(),
            )
            .unwrap();
        let evaluator = RamLfeBgvAffineFunctionV1::prepare(&function, &key, &program, &plan)
            .unwrap()
            .bind_policy(&policy, &profile, &public, &evaluation)
            .unwrap();
        evaluator
            .evaluate(
                &encrypted,
                context,
                RamLfeExecutionContextIdV1::commit(context).unwrap(),
            )
            .unwrap()
    };
    let result = execute(255, b"request one");
    let another = execute(11, b"request two");
    LocalOpening {
        profile,
        prover,
        policy,
        result,
        another,
    }
}

#[test]
fn affine_opening_binds_64_decrypted_slots_and_blinding() {
    let LocalOpening {
        profile,
        prover,
        policy,
        result,
        ..
    } = local_opening();
    let opener = prover.opening_key();
    let blinding = RamLfeOutputBlindingV1::from_bytes([0x41; 32]).unwrap();
    let witness = opener
        .open(&profile, &policy, result.statement(), &result, &blinding)
        .unwrap();
    assert_eq!(witness.statement(), result.statement());
    let mut slots = [0_u16; RAM_LFE_V1_MAX_OUTPUTS];
    slots[0] = 256;
    let expected = RamLfeOrderedOutputV1::from_scalars(&slots).unwrap();
    assert_eq!(witness.output(), &expected);
    let commitment = RamLfeOutputCommitmentV1::commit(&expected, &blinding).unwrap();
    assert_eq!(witness.commitment(), commitment);
    // The first slot holds -1. Its inverse transform is 2 * 3^(-i)
    // because 128^-1 = -2 and 3^-1 = 86 in F257.
    let mut digest = Sha3_384::new()
        .chain_update(RamLfeBgvAffineOpeningWitnessV1::PACKED_DOMAIN)
        .chain_update([0x41; 32]);
    let mut coefficient = 2u16;
    for _ in 0..128 {
        digest.update(coefficient.to_le_bytes());
        coefficient = coefficient * 86 % 257;
    }
    assert_eq!(&digest.finalize()[..], witness.packed_commitment());
    witness.verify_output(commitment).unwrap();
    witness.verify_blinding(&blinding).unwrap();

    let short = RamLfeOrderedOutputV1::from_scalars(&[256, 0]).unwrap();
    slots.swap(0, 1);
    let reordered = RamLfeOrderedOutputV1::from_scalars(&slots).unwrap();
    slots.swap(0, 1);
    slots[63] = 1;
    let changed = RamLfeOrderedOutputV1::from_scalars(&slots).unwrap();
    let other_blinding = RamLfeOutputBlindingV1::from_bytes([0x42; 32]).unwrap();
    assert!(matches!(
        witness.verify_blinding(&other_blinding),
        Err(RamLfeError::CommitmentMismatch)
    ));
    for other in [
        RamLfeOutputCommitmentV1::commit(&short, &blinding).unwrap(),
        RamLfeOutputCommitmentV1::commit(&reordered, &blinding).unwrap(),
        RamLfeOutputCommitmentV1::commit(&changed, &blinding).unwrap(),
        RamLfeOutputCommitmentV1::commit(&expected, &other_blinding).unwrap(),
    ] {
        assert!(matches!(
            witness.verify_output(other),
            Err(RamLfeError::CommitmentMismatch)
        ));
    }
}

#[test]
fn affine_opening_rejects_same_profile_key_swaps_and_exact_frame_substitution() {
    use crate::RamLfePrfKeyCommitmentV1;
    let LocalOpening {
        profile,
        prover,
        policy,
        mut result,
        mut another,
    } = local_opening();
    let mut opener = prover.opener;
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.master_plaintext()).unwrap();
    let other_profile = arithmetic_profile(3);
    assert!(RamLfeBgvAffineOpeningKeyV1::generate(&other_profile, &plan).is_err());
    let (mut other, _, _) = RamLfeBgvAffineOpeningKeyV1::generate(&profile, &plan).unwrap();
    let blinding = RamLfeOutputBlindingV1::from_bytes([11; 32]).unwrap();
    let statement = *result.statement();
    let second = *another.statement();
    let before = cleared_cells();
    // Keep the original policy, public commitments and frame intact. An
    // unrelated secret must fail the key equation before any slot is read.
    std::mem::swap(&mut opener.secret, &mut other.secret);
    assert!(matches!(
        opener.open(&profile, &policy, &statement, &result, &blinding),
        Err(RamLfeBgvAffineFunctionErrorV1::Affine(
            RamLfeBgvAffineErrorV1::Bgv(BgvError::DecryptionWitnessMismatch)
        ))
    ));
    std::mem::swap(&mut opener.secret, &mut other.secret);
    assert!(
        other
            .open(&profile, &policy, &statement, &result, &blinding)
            .is_err()
    );
    assert!(
        opener
            .open(&other_profile, &policy, &statement, &result, &blinding)
            .is_err()
    );
    assert!(
        opener
            .open(&profile, &policy, &statement, &another, &blinding)
            .is_err()
    );
    for changed in [
        RamLfePolicyV1 {
            encryption_key: other.encryption_key(),
            ..policy
        },
        RamLfePolicyV1 {
            evaluation_key: other.evaluation_key(),
            ..policy
        },
        RamLfePolicyV1 {
            opening_key: other.opening_key(),
            ..policy
        },
        RamLfePolicyV1 {
            prf_key: RamLfePrfKeyCommitmentV1::commit(b"other prf").unwrap(),
            ..policy
        },
    ] {
        assert!(
            opener
                .open(&profile, &changed, &statement, &result, &blinding)
                .is_err()
        );
    }
    for changed in [
        RamLfeBgvAffineEvaluationV1 {
            context: second.context,
            ..statement
        },
        RamLfeBgvAffineEvaluationV1 {
            associated_data: second.associated_data,
            ..statement
        },
        RamLfeBgvAffineEvaluationV1 {
            input_ciphertext: second.input_ciphertext,
            ..statement
        },
        RamLfeBgvAffineEvaluationV1 {
            initialized_memory: second.initialized_memory,
            ..statement
        },
        RamLfeBgvAffineEvaluationV1 {
            output_ciphertext: second.output_ciphertext,
            ..statement
        },
    ] {
        assert!(
            opener
                .open(&profile, &policy, &changed, &result, &blinding)
                .is_err()
        );
    }
    // Internal corruption with the correct metadata and shape. External callers
    // cannot construct or replace either part of the local result.
    std::mem::swap(&mut result.ciphertext, &mut another.ciphertext);
    assert_eq!(result.ciphertext().shape(), another.ciphertext().shape());
    assert!(
        opener
            .open(&profile, &policy, &statement, &result, &blinding)
            .is_err()
    );
    // Even a matching frame commitment cannot authorize a different output
    // noise shape than the one planned when generating the key set.
    let zero = Plaintext::constant(&profile, profile.master_plaintext(), 0).unwrap();
    result.ciphertext = Ciphertext::trivial(&profile, &zero, plan.output_shape().level()).unwrap();
    result.statement.output_ciphertext = RamLfeOutputCiphertextCommitmentV1::commit(
        &result.ciphertext().to_bytes(&profile).unwrap(),
    )
    .unwrap();
    assert_ne!(result.ciphertext().shape(), *plan.output_shape());
    assert!(
        opener
            .open(&profile, &policy, result.statement(), &result, &blinding)
            .is_err()
    );
    assert_eq!(
        cleared_cells(),
        before,
        "invalid public inputs reached the slot buffer"
    );
}

#[test]
fn affine_opening_clears_decoding_scratch_and_blinding_on_return_error_and_unwind() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    let LocalOpening {
        profile,
        prover,
        policy,
        result,
        ..
    } = local_opening();
    let wrong = RamLfeOutputCommitmentV1::commit(
        &RamLfeOrderedOutputV1::from_scalars(&[1]).unwrap(),
        &RamLfeOutputBlindingV1::from_bytes([0x41; 32]).unwrap(),
    )
    .unwrap();
    let exercise = |reject: bool, unwind: bool| {
        let blinding = RamLfeOutputBlindingV1::from_bytes([0x42; 32]).unwrap();
        prover
            .with_decryption_witness(
                &profile,
                &policy,
                result.statement(),
                &result,
                &blinding,
                |witness, _, _, _| {
                    assert_eq!(witness.output().scalars().len(), RAM_LFE_V1_MAX_OUTPUTS);
                    assert!(!unwind, "exercise unwind after decryption");
                    witness.verify_output(if reject { wrong } else { witness.commitment() })
                },
            )
            .unwrap()
    };
    for (reject, unwind) in [(false, false), (true, false), (false, true)] {
        let before = cleared_cells();
        let result = catch_unwind(AssertUnwindSafe(|| exercise(reject, unwind)));
        if unwind {
            assert!(result.is_err());
        } else {
            assert_eq!(result.unwrap().is_err(), reject);
        }
        assert!(cleared_cells() - before >= RAM_LFE_V1_MAX_OUTPUTS + 32);
    }
}

#[test]
fn key_generation_prover_binds_the_complete_evaluation_frame_before_lending_errors() {
    let profile = arithmetic_profile(6);
    let plan =
        RamLfeBgvAffinePlanV1::plan_arithmetic(&profile, profile.master_plaintext()).unwrap();
    let (prover, public, keys) = RamLfeBgvAffineProverV1::generate(&profile, &plan).unwrap();
    assert_eq!(public, prover.opening_key().public);
    let count = prover
        .with_key_generation_witness(&profile, &keys, |secret, error, errors| {
            assert_eq!(secret.len(), profile.degree());
            assert!(secret.iter().all(|s| s.unsigned_abs() <= 1));
            assert_eq!(error.len(), profile.degree());
            let mut count = 0;
            for &element in plan.galois_elements() {
                for digit in 0..profile.digit_count() {
                    let coefficients = errors.digit(element, digit).unwrap();
                    assert_eq!(coefficients.len(), profile.degree());
                    assert!(
                        coefficients
                            .iter()
                            .all(|e| e.unsigned_abs() <= profile.error_bound())
                    );
                    count += 1;
                }
            }
            assert!(errors.digit(0, 0).is_none());
            count
        })
        .unwrap();
    assert_eq!(count, 7 * 3);

    let refuse = |p: &BgvProfile, candidate: &EvaluationKeys| {
        assert!(matches!(
            prover.with_key_generation_witness(p, candidate, |_, _, _| true),
            Err(RamLfeBgvAffineFunctionErrorV1::Canonical(
                RamLfeError::CommitmentMismatch
            ))
        ));
    };
    let other_profile = arithmetic_profile(4);
    refuse(&other_profile, &keys);
    assert!(RamLfeBgvAffineProverV1::generate(&other_profile, &plan).is_err());
    let other = KeySet::generate(&profile, plan.galois_elements()).unwrap();
    refuse(&profile, &other.evaluation);
    // Relinearization is outside the affine proof. Changing even that
    // unused key must still invalidate the generated frame commitment.
    let replaced = EvaluationKeys::from_keys(
        &profile,
        other.evaluation.relinearization().clone(),
        plan.galois_elements()
            .iter()
            .map(|&k| keys.galois(k).unwrap().clone()),
    )
    .unwrap();
    refuse(&profile, &replaced);
}

#[test]
fn affine_opening_prover_binds_every_phase_coefficient_to_the_local_opening() {
    let LocalOpening {
        profile,
        prover,
        policy,
        result,
        ..
    } = local_opening();
    let blinding = RamLfeOutputBlindingV1::from_bytes([0x58; 32]).unwrap();
    let opener = prover.opening_key();
    let local = opener
        .open(&profile, &policy, result.statement(), &result, &blinding)
        .unwrap();
    let plain = opener
        .secret
        .decrypt(&profile, result.ciphertext())
        .unwrap();
    let commitment = prover
        .with_decryption_witness(
            &profile,
            &policy,
            result.statement(),
            &result,
            &blinding,
            |opened, secret, error, phase| {
                assert_eq!(opened.statement(), result.statement());
                assert_eq!(opened.output(), local.output());
                assert_eq!(opened.packed_commitment(), local.packed_commitment());
                assert_eq!(secret.len(), profile.degree());
                assert_eq!(error.len(), profile.degree());
                assert!(secret.iter().all(|s| s.unsigned_abs() <= 1));
                assert!(
                    error
                        .iter()
                        .all(|e| e.unsigned_abs() <= profile.error_bound())
                );
                assert_eq!(phase.stride(), result.ciphertext().level() + 1);
                assert_eq!(phase.negative().len(), profile.degree());
                assert_eq!(phase.magnitudes().len(), phase.stride() * profile.degree());
                for (i, words) in phase.magnitudes().chunks_exact(phase.stride()).enumerate() {
                    // 2^64 = 1 modulo 257, including across multiple words.
                    let magnitude = words.iter().fold(0, |sum, word| (sum + word % 257) % 257);
                    let sign = phase.negative()[i];
                    assert!(sign <= 1);
                    let value = if sign == 1 {
                        (257 - magnitude) % 257
                    } else {
                        magnitude
                    };
                    assert!(value == plain.coefficients()[i]);
                }
                opened.commitment()
            },
        )
        .unwrap();
    assert_eq!(commitment, local.commitment());
}

#[test]
fn affine_opening_prover_refuses_substitution_and_noncanonical_padding_before_callback() {
    let LocalOpening {
        profile,
        prover,
        policy,
        mut result,
        another,
    } = local_opening();
    let blinding = RamLfeOutputBlindingV1::from_bytes([0x59; 32]).unwrap();
    let refuse = |expected: &RamLfeBgvAffineEvaluationV1, supplied: &RamLfeBgvAffineResultV1| {
        assert!(
            prover
                .with_decryption_witness(
                    &profile,
                    &policy,
                    expected,
                    supplied,
                    &blinding,
                    |_, _, _, _| -> () { panic!("invalid opening reached the witness consumer") },
                )
                .is_err()
        );
    };
    refuse(result.statement(), &another);

    // Only this internal test can replace a locally produced ciphertext and
    // its commitment while retaining the exact admitted shape.
    let precision = profile.master_plaintext();
    let encoding = SlotEncoding::new(&profile, precision).unwrap();
    let mut invalid_slots = [0; SLOTS];
    invalid_slots[SLOTS - 1] = 1;
    let upper_padding = encoding.encode(&profile, &invalid_slots).unwrap();
    let mut malformed = vec![0; profile.degree()];
    assert!(profile.degree() > SLOTS);
    malformed[1] = 1;
    let off_stride = Plaintext::new(&profile, precision, malformed).unwrap();
    for plain in [upper_padding, off_stride] {
        let current = result.ciphertext();
        let fake = Ciphertext::trivial(&profile, &plain, current.level()).unwrap();
        let replacement = Ciphertext::from_canonical_words(
            &profile,
            precision,
            current.level(),
            current.component_count(),
            &fake.canonical_words(),
            current.noise_bound(),
        )
        .unwrap();
        assert_eq!(replacement.shape(), current.shape());
        result.ciphertext = replacement;
        result.statement.output_ciphertext = RamLfeOutputCiphertextCommitmentV1::commit(
            &result.ciphertext().to_bytes(&profile).unwrap(),
        )
        .unwrap();
        refuse(result.statement(), &result);
    }
}
