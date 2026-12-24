//! Simultaneous original owners, unchanged ceiling and every registration cache.

use super::*;

#[test]
fn late_replay_subphases_keep_exact_payload_and_phase_boundaries() {
    let layout = AggregateProofLayoutV1::for_full_profile_v1().unwrap();
    let plan = MainCaJointBufferPlanV1::new_v1(&layout).unwrap();
    assert_eq!(plan.common.replay_batch, 310_494_720);
    for phase in [
        MainCaBufferPhaseV1::PrivateLinks,
        MainCaBufferPhaseV1::Finalization,
    ] {
        plan.check_replay_subphase_v1(phase, plan.common.replay_batch)
            .unwrap();
        for oversized in [plan.common.replay_batch + 1, usize::MAX] {
            assert_eq!(
                plan.check_replay_subphase_v1(phase, oversized),
                Err(ZkX509StarkErrorV1::ProofTooLarge)
            );
        }
        let mut bad = plan;
        bad.common.maximum_live_buffers = plan.required_v1(phase).unwrap() - 1;
        assert_eq!(
            bad.check_replay_subphase_v1(phase, 0),
            Err(ZkX509StarkErrorV1::ProofTooLarge)
        );
    }
    for phase in [
        MainCaBufferPhaseV1::OriginalCommitments,
        MainCaBufferPhaseV1::Registration,
        MainCaBufferPhaseV1::ShaUnion,
    ] {
        assert_eq!(
            plan.check_replay_subphase_v1(phase, 0),
            Err(ZkX509StarkErrorV1::ProfileMismatch)
        );
    }
}

#[test]
fn joint_ca_owners_fit_only_after_registration_and_keep_the_existing_ceiling() {
    let layout = AggregateProofLayoutV1::for_full_profile_v1().unwrap();
    let plan = MainCaJointBufferPlanV1::new_v1(&layout).unwrap();
    assert_eq!(
        plan.common,
        MainProverBufferPlanV1::new_v1(&layout).unwrap()
    );
    assert_eq!(
        plan.common.maximum_live_buffers,
        super::super::main_resources::CURRENT_FULL_PROFILE_PEAK_V1
    );
    assert_eq!(
        plan.ca_originals,
        823 * (6196 * core::mem::size_of::<F>() + core::mem::size_of::<Vec<F>>())
            + core::mem::size_of::<CaAwaitingMainAuxiliaryV1>()
    );
    assert_eq!(
        plan.main_originals,
        MainCaOriginalAuxiliaryV1::payload_bound_v1()
    );
    assert_eq!(plan.metadata, 1 << 20);
    assert_eq!(plan.ca_work, 640 << 20);
    let request = ca::ca_accumulator_resource_request_v1(2, 1, 136).unwrap();
    let envelope = ca::checked_ca_accumulator_resource_envelope_v1(request).unwrap();
    assert_eq!(envelope.fri_degree_cap, 9_215);
    assert_eq!(envelope.fri_degree_cap + 1, 9_216);
    // The inclusive degree needs 9,216 coefficients in each of four lanes.
    // Include the final coefficient of every lane and both complete CA
    // envelopes, each with its ten-byte header.
    assert_eq!(ca::ZK_X509_CA_ACCUMULATOR_MAX_PROOF_BYTES_V1, 1_498_826);
    let ca_work = envelope.adapter_resident_payload_bytes
        + 7 * 2 * (1 << 16) * core::mem::size_of::<PrivacyOuterDigestV1>()
        + 4 * (1 << 16) * core::mem::size_of::<E>()
        + 4 * 9_216 * core::mem::size_of::<E>()
        + plan.metadata
        + 2 * ca::ZK_X509_CA_ACCUMULATOR_MAX_PROOF_BYTES_V1;
    assert_eq!(ca_work, 586_488_364);
    assert!(ca_work < plan.ca_work);
    assert!(MainCaJointBufferPlanV1::metadata_required_v1().unwrap() < plan.metadata);
    assert!(plan.common.selected_replay <= 64 << 20);
    assert_eq!(super::super::main_key_joins::OPENINGS_V1, 36);
    #[cfg(target_pointer_width = "64")]
    assert_eq!(
        core::mem::size_of::<aggregate::AggregateSupplementalDeepOpeningV1>(),
        120
    );
    let mut maximum = 0;
    for phase in [
        MainCaBufferPhaseV1::OriginalCommitments,
        MainCaBufferPhaseV1::Registration,
        MainCaBufferPhaseV1::ShaUnion,
        MainCaBufferPhaseV1::PrivateLinks,
        MainCaBufferPhaseV1::Finalization,
    ] {
        let bytes = plan.required_v1(phase).unwrap();
        assert!(bytes <= plan.common.maximum_live_buffers);
        maximum = maximum.max(bytes);
    }
    assert_eq!(
        maximum,
        plan.required_v1(MainCaBufferPhaseV1::Registration).unwrap()
    );
    assert!(
        plan.required_v1(MainCaBufferPhaseV1::Registration).unwrap() + plan.main_originals
            > plan.common.maximum_live_buffers,
        "creating all24 original MAIN columns during a registration exceeds the unchanged ceiling"
    );
}

#[test]
fn joint_phase_forecasts_precede_admission_and_retain_two_cache_batches() {
    let layout = AggregateProofLayoutV1::for_full_profile_v1().unwrap();
    let plan = MainCaJointBufferPlanV1::new_v1(&layout).unwrap();
    let mut unadmitted = plan.common;
    unadmitted.maximum_live_buffers = 0;
    let forecast = MainCaJointBufferPlanV1::from_common_v1(unadmitted).unwrap();
    for phase in [
        MainCaBufferPhaseV1::OriginalCommitments,
        MainCaBufferPhaseV1::Registration,
        MainCaBufferPhaseV1::ShaUnion,
        MainCaBufferPhaseV1::PrivateLinks,
        MainCaBufferPhaseV1::Finalization,
    ] {
        assert_eq!(forecast.phase_payload_v1(phase), plan.required_v1(phase));
        assert_eq!(
            forecast.required_v1(phase),
            Err(ZkX509StarkErrorV1::ProofTooLarge)
        );
    }
    assert_eq!(
        plan.common.maximum_live_buffers,
        plan.common.masks
            + plan.common.retained_cuts
            + plan.ca_originals
            + plan.metadata
            + plan.common.quotient_stage
            + plan.common.replay_batch
            + plan.common.quotient_cache_reserve
    );
    let rfc = layout
        .registered_segment(SegmentAdapterIdV1::Rfc5280, 0)
        .unwrap();
    let cache = plan.quotient_cache_plan_v1(&layout, rfc).unwrap();
    assert_eq!(
        cache.base_columns + cache.aux_columns,
        2 * aggregate::MASKED_TRACE_LDE_COLUMN_BATCH_V1
    );
    // The complete maximum assembly is built and admitted by the resource
    // fixture test. Here exercise this forecast's exact allocation boundary.
    let assembly_limit = (12_usize << 30) - plan.common.check_before_sources_v1(0).unwrap();
    assert!(plan.common.check_before_sources_v1(assembly_limit).is_ok());
    assert_eq!(
        plan.common.check_before_sources_v1(assembly_limit + 1),
        Err(ZkX509StarkErrorV1::ProofTooLarge)
    );
}

#[test]
fn every_joint_registration_reserves_ca_and_metadata_without_spending_cut_slack_twice() {
    let layout = AggregateProofLayoutV1::for_full_profile_v1().unwrap();
    let plan = MainCaJointBufferPlanV1::new_v1(&layout).unwrap();
    let mut changed = 0;
    for registration in &layout.registered_segments {
        let ordinary = plan
            .common
            .quotient_cache_plan_v1(&layout, *registration)
            .unwrap();
        let joint = plan.quotient_cache_plan_v1(&layout, *registration).unwrap();
        let expected = ordinary
            .reserve_additional_v1(plan.ca_originals + plan.metadata)
            .unwrap()
            .prioritize_registration_v1(*registration)
            .unwrap();
        assert_eq!(
            (joint.base_columns, joint.aux_columns),
            (expected.base_columns, expected.aux_columns)
        );
        assert!(joint.base_columns <= ordinary.base_columns);
        assert!(
            joint.base_columns + joint.aux_columns <= ordinary.base_columns + ordinary.aux_columns
        );
        changed += usize::from(
            joint.base_columns + joint.aux_columns < ordinary.base_columns + ordinary.aux_columns,
        );
    }
    assert!(
        changed > 0,
        "joint owners must actually displace retained ordinary coefficients"
    );
    let mut foreign = plan;
    foreign.common.retained_cuts = 0;
    assert!(
        foreign
            .quotient_cache_plan_v1(&layout, layout.registered_segments[0])
            .is_err()
    );
}

#[test]
fn joint_phase_arithmetic_fails_closed_on_overflow_and_oversized_owners() {
    let layout = AggregateProofLayoutV1::for_full_profile_v1().unwrap();
    let original = MainCaJointBufferPlanV1::new_v1(&layout).unwrap();
    for phase in [
        MainCaBufferPhaseV1::OriginalCommitments,
        MainCaBufferPhaseV1::Registration,
        MainCaBufferPhaseV1::ShaUnion,
        MainCaBufferPhaseV1::PrivateLinks,
        MainCaBufferPhaseV1::Finalization,
    ] {
        for mutation in 0..4 {
            let mut bad = original;
            match mutation {
                0 => bad.ca_originals = usize::MAX,
                1 => bad.metadata = usize::MAX,
                2 => bad.common.retained_cuts = usize::MAX,
                _ => bad.common.maximum_live_buffers = original.required_v1(phase).unwrap() - 1,
            }
            assert!(bad.required_v1(phase).is_err());
        }
    }
    for payload in [original.common.maximum_live_buffers, usize::MAX] {
        let mut bad = original;
        bad.main_originals = payload;
        assert!(bad.required_v1(MainCaBufferPhaseV1::PrivateLinks).is_err());
        assert!(bad.required_v1(MainCaBufferPhaseV1::Finalization).is_err());
        let mut bad = original;
        bad.ca_work = payload;
        assert!(bad.required_v1(MainCaBufferPhaseV1::Finalization).is_err());
    }
    assert!(sum_v1(&[usize::MAX, 1]).is_err());
}

#[test]
fn phase_ownership_requires_actual_capacity_and_disallows_early_main24() {
    let layout = AggregateProofLayoutV1::for_full_profile_v1().unwrap();
    let plan = MainCaJointBufferPlanV1::new_v1(&layout).unwrap();
    for phase in [
        MainCaBufferPhaseV1::OriginalCommitments,
        MainCaBufferPhaseV1::Registration,
        MainCaBufferPhaseV1::ShaUnion,
        MainCaBufferPhaseV1::PrivateLinks,
        MainCaBufferPhaseV1::Finalization,
    ] {
        let late = matches!(
            phase,
            MainCaBufferPhaseV1::PrivateLinks | MainCaBufferPhaseV1::Finalization
        );
        let correct = late.then_some(plan.main_originals);
        plan.check_original_payloads_v1(phase, plan.ca_originals, correct)
            .unwrap();
        let wrong_phase = (!late).then_some(plan.main_originals);
        assert!(
            plan.check_original_payloads_v1(phase, plan.ca_originals, wrong_phase)
                .is_err()
        );
        for bad_ca in [0, plan.ca_originals - 1, plan.ca_originals + 1, usize::MAX] {
            assert!(
                plan.check_original_payloads_v1(phase, bad_ca, correct)
                    .is_err()
            );
        }
        for bad_main in [
            0,
            plan.main_originals - 1,
            plan.main_originals + 1,
            usize::MAX,
        ] {
            assert!(
                plan.check_original_payloads_v1(phase, plan.ca_originals, Some(bad_main))
                    .is_err()
            );
        }
    }
}

#[test]
fn complete_joint_ordinary_registration_work_counts_original_ca_reservations() {
    let layout = AggregateProofLayoutV1::for_full_profile_v1().unwrap();
    let plan = MainCaJointBufferPlanV1::new_v1(&layout).unwrap();
    assert_eq!(
        plan.common.maximum_live_buffers,
        super::super::main_resources::CURRENT_FULL_PROFILE_PEAK_V1
    );
    assert_eq!(plan.common.retained_cuts, 201_326_752);
    // Independent floor arithmetic is constant throughout this inline-owner
    // interval. The native type must remain in that interval for these pins.
    assert!(core::mem::size_of::<CaAwaitingMainAuxiliaryV1>() <= 65_536);
    assert_eq!(
        plan.ca_originals - core::mem::size_of::<CaAwaitingMainAuxiliaryV1>(),
        40_814_216
    );
    assert_eq!(plan.metadata, 1_048_576);
    let mut cached_columns = 0_u64;
    let mut ordinary_cached_columns = 0_u64;
    let mut native_iffts = 0_u64;
    let mut native_butterflies = 0_u64;
    let mut changed = 0;
    let mut columns = 0_u64;
    let mut native_cells = 0_u64;
    let mut masked_cells = 0_u64;
    let mut quotient_rows = 0_u64;
    for registration in &layout.registered_segments {
        let segment = registration.segment;
        let retained = registered_retained_prover_plan_v1(segment, layout.common_lde_log2).unwrap();
        let n = segment.trace_size() as u64;
        let m = retained.quotient_coset_rows as u64;
        let width = (segment.base_width + segment.aux_width) as u64;
        let stripe_rows = m.min(1 << 19);
        assert!(n <= stripe_rows);
        let stripes = m / stripe_rows;
        let ordinary = plan
            .common
            .quotient_cache_plan_v1(&layout, *registration)
            .unwrap();
        let cache = plan.quotient_cache_plan_v1(&layout, *registration).unwrap();
        let cached = (cache.base_columns + cache.aux_columns) as u64;
        if segment.adapter == SegmentAdapterIdV1::P256Arithmetic {
            assert_eq!((ordinary.base_columns, ordinary.aux_columns), (211, 72));
            assert_eq!((cache.base_columns, cache.aux_columns), (211, 72));
        }
        if segment.base_width == 285 && segment.aux_width == 280 {
            assert_eq!((ordinary.base_columns, ordinary.aux_columns), (25, 0));
            assert_eq!((cache.base_columns, cache.aux_columns), (16, 0));
        }
        let ordinary_cached = (ordinary.base_columns + ordinary.aux_columns) as u64;
        assert!(cache.base_columns <= segment.base_width);
        assert!(cache.aux_columns <= segment.aux_width);
        if segment.adapter == SegmentAdapterIdV1::P256Arithmetic {
            assert!(cache.base_columns == 0 || cache.aux_columns == segment.aux_width);
        } else {
            assert!(cache.aux_columns == 0 || cache.base_columns == segment.base_width);
        }
        assert!(cached <= ordinary_cached);
        if stripes == 1 {
            assert_eq!(cached, 0);
        }
        if cached != ordinary_cached {
            assert_eq!(ordinary_cached - cached, 9);
            assert_eq!(stripes, 4);
            changed += 1;
        }
        cached_columns += cached;
        ordinary_cached_columns += ordinary_cached;
        let replays = cached + (width - cached) * stripes;
        native_iffts += replays;
        native_butterflies += replays * (n / 2) * u64::from(segment.trace_log2);
        columns += width;
        native_cells += width * n;
        masked_cells += width * (n + MASK_DEGREE as u64 + 1);
        quotient_rows += m;
    }
    assert_eq!(layout.registered_segments.len(), 49);
    assert_eq!(columns, 5_831);
    assert_eq!(native_cells, 2_125_242_880);
    assert_eq!(masked_cells, 2_135_831_976);
    assert_eq!(quotient_rows, 53_215_232);
    assert_eq!(ordinary_cached_columns, 3_443);
    assert_eq!(changed, 1);
    // The five arithmetic registrations retain all their columns. Only RFC
    // loses nine cache columns, adding 9 * (4 - 1) = 27 native IFFTs.
    assert_eq!(cached_columns, 3_434);
    assert_eq!(native_iffts, 7_478);
    assert_eq!(native_butterflies, 28_301_242_880);
}

#[test]
fn sha_union_admits_measured_maximum_assembly_with_all_original_joint_owners() {
    use super::super::main_sha_union::MainShaUnionPlanV1;
    let layout = AggregateProofLayoutV1::for_full_profile_v1().unwrap();
    let plan = MainCaJointBufferPlanV1::new_v1(&layout).unwrap();
    let phase = MainCaBufferPhaseV1::ShaUnion;
    let expected = plan.common.masks
        + plan.common.retained_cuts
        + plan.ca_originals
        + plan.metadata
        + plan.common.composition
        + plan.common.replay_batch
        + MainShaUnionPlanV1::private_owner_charge_v1();
    assert_eq!(plan.required_v1(phase).unwrap(), expected);
    assert!(expected < plan.required_v1(MainCaBufferPhaseV1::Registration).unwrap());
    assert_eq!(
        plan.common.maximum_live_buffers,
        super::super::main_resources::CURRENT_FULL_PROFILE_PEAK_V1
    );
    let measured_assembly = 215_244_730;
    let admitted = plan
        .common
        .check_before_sources_v1(measured_assembly)
        .unwrap();
    let ceiling = 12_usize << 30;
    assert!(admitted <= ceiling);
    // Device slack is outside the complete global arithmetic peak. No union
    // or CA owner is discharged from the6GiB/1GiB/1GiB source/scratch/runtime
    // reservation, and no registration cache survives into this phase.
    let phase_total = admitted - plan.common.maximum_live_buffers + expected;
    assert!(phase_total + (ceiling - admitted) <= ceiling);
    plan.check_original_payloads_v1(phase, plan.ca_originals, None)
        .unwrap();
    assert!(
        plan.check_original_payloads_v1(phase, plan.ca_originals, Some(plan.main_originals))
            .is_err()
    );
    assert!(
        plan.check_original_payloads_v1(phase, plan.ca_originals + 1, None)
            .is_err()
    );
    let mut exact = plan;
    exact.common.maximum_live_buffers = expected;
    assert_eq!(exact.required_v1(phase).unwrap(), expected);
    exact.common.maximum_live_buffers -= 1;
    assert_eq!(
        exact.required_v1(phase),
        Err(ZkX509StarkErrorV1::ProofTooLarge)
    );
    for oversized in [usize::MAX, plan.common.maximum_live_buffers] {
        let mut bad = plan;
        bad.common.composition = oversized;
        assert!(bad.required_v1(phase).is_err());
        let mut bad = plan;
        bad.common.replay_batch = oversized;
        assert!(bad.required_v1(phase).is_err());
    }
    let assembly_limit = ceiling - plan.common.check_before_sources_v1(0).unwrap();
    assert!(plan.common.check_before_sources_v1(assembly_limit).is_ok());
    assert_eq!(
        plan.common.check_before_sources_v1(assembly_limit + 1),
        Err(ZkX509StarkErrorV1::ProofTooLarge)
    );
}

#[test]
fn retained_scalar_cuts_are_charged_through_finalization_inside_the_original_cap() {
    let layout = AggregateProofLayoutV1::for_full_profile_v1().unwrap();
    let plan = MainCaJointBufferPlanV1::new_v1(&layout).unwrap();
    let expected = aggregate::retained_scalar_commitment::oracle_payload_bound_v1(
        AGGREGATE_PARAMETERS_V1,
        &layout.as_shared().unwrap(),
    )
    .unwrap();
    assert_eq!(plan.common.retained_oracle_cuts, expected);
    // Composition has 2^22 leaves. The twelve paired FRI layers have
    // 2^21..2^10 leaves. The last two retain only their empty option slots.
    type Cut = aggregate::retained_scalar_commitment::RetainedScalarCutV1;
    let roots = ((1usize << 23) - (1 << 12)) / 128;
    assert_eq!(roots * 48, 3_144_192);
    let headers = 13 * core::mem::size_of::<Option<Cut>>()
        + core::mem::size_of::<aggregate::AggregateRetainedStreamingFriLaneV1>()
        + 2 * core::mem::size_of::<Vec<usize>>();
    assert_eq!(expected, roots * 48 + headers);
    let finalization = plan.required_v1(MainCaBufferPhaseV1::Finalization).unwrap();
    let mut omitted = plan;
    omitted.common.retained_oracle_cuts = 0;
    assert_eq!(
        omitted
            .required_v1(MainCaBufferPhaseV1::Finalization)
            .unwrap()
            + expected,
        finalization
    );
    for phase in [
        MainCaBufferPhaseV1::OriginalCommitments,
        MainCaBufferPhaseV1::Registration,
        MainCaBufferPhaseV1::ShaUnion,
        MainCaBufferPhaseV1::PrivateLinks,
    ] {
        assert_eq!(omitted.required_v1(phase), plan.required_v1(phase));
    }
    let mut overflow = plan;
    overflow.common.retained_oracle_cuts = usize::MAX;
    assert!(
        overflow
            .required_v1(MainCaBufferPhaseV1::Finalization)
            .is_err()
    );
    assert_eq!(
        plan.common.maximum_live_buffers + plan.common.remaining_source_and_runtime_envelope,
        12usize << 30
    );
}
