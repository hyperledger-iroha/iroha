macro_rules! bfv_logical_case {
    ($(#[$attr:meta])* sync $name:ident, $opening_name:literal, $ordinal:literal, $attr_sha:literal, $body_sha:literal, $assertion_sha:literal, $assertion_count:literal => $body:block) => {
        $(#[$attr])*
        fn $name() {
            let _logical_case_inventory = (
                $opening_name, $ordinal, $attr_sha, $body_sha, $assertion_sha,
                $assertion_count, "3b2e59543f21c9735a9957399ac0bc9b4c03baad6be2a0424edc0ea550493242",
                "2fb7548ec748656089af101057fecba8f880509c41d76614c66bfca05c02be85", "4228d315cb564e1bf9890658b25bbcf8c5c9a76c52840a3625a2492328b22b15",
                "fbccdd0e129e89fe226bd02fc7c06ef568b38740a237507d291a1e055ec8dfac", "24fe9c458e3b3bfdbe0095f6c511a59ff3180da59d48b9896b4f22285d3b0944",
                include_str!("fixtures/logical_case_inventory.v2.tsv"),
                "47ed15ac0bb0dcf8065ee8d0855dcb9b7e7e91243cb52c61f600516ebbd791f0",
            );
            $body
        }
    };
}

use super::*;
use super::{
    admit_bfv_full_bootstrap_material_proof_input_governance_bytes_v1 as admit_material_input,
    admit_bfv_full_bootstrap_release_audit_package_bytes_v1 as admit_audit_package_bytes,
    admit_bfv_full_bootstrap_release_audit_package_v1 as admit_audit_package,
    apply_bfv_full_bootstrap_blind_rotation_registered_rns_exact_v1 as apply_blind_rotation_registered_rns_exact,
    apply_bfv_full_bootstrap_execution_prefix_trace_bounded_noise_registered_rns_basis_extension_exact_v1 as bounded_execution_prefix_trace,
    apply_bfv_full_bootstrap_execution_prefix_trace_registered_rns_exact_v1 as apply_execution_prefix_trace_registered_rns_exact,
    apply_bfv_full_bootstrap_sample_extraction_bounded_noise_raw_lwe_v1 as apply_sample_extract_bounded_raw_lwe,
    apply_bfv_full_bootstrap_sample_extraction_bounded_noise_switch_key_registered_rns_basis_extension_exact_v1 as apply_sample_extract_bounded_switch_key_registered_rns_exact,
    apply_bfv_full_bootstrap_sample_extraction_switch_key_registered_rns_exact_v1 as apply_sample_extract_switch_key_registered_rns_exact,
    bfv_affine_circuit_bounded_noise_output_bounds as bounded_affine_output_bounds,
    bfv_affine_circuit_output_residual_multiple_bounds as bfv_affine_circuit_output_bounds,
    bfv_bootstrap_key_refresh_bounded_noise_output_bound as bounded_bootstrap_output_bound,
    bfv_bootstrap_key_refresh_output_residual_multiple_bound as bfv_bootstrap_key_refresh_output_bound,
    bfv_bootstrap_refresh_output_residual_multiple_bound as bfv_bootstrap_refresh_output_bound,
    bfv_bounded_noise_ciphertext_proof_input_material_v1 as bounded_ciphertext_proof_input,
    bfv_bounded_noise_ciphertext_proof_statement_and_digest_from_bytes_v1 as bounded_ciphertext_statement_and_digest,
    bfv_bounded_noise_ciphertext_proof_statement_digest as bounded_ciphertext_proof_statement_digest,
    bfv_bounded_noise_ciphertext_proof_statement_digest_from_bytes_v1 as bounded_ciphertext_statement_digest,
    bfv_bounded_noise_public_key_proof_input_material_v1 as bounded_public_key_proof_input,
    bfv_bounded_noise_public_key_proof_statement_and_digest_from_public_key_bytes_v1 as bounded_public_key_proof_statement_and_digest_from_public_key_bytes,
    bfv_bounded_noise_public_key_proof_statement_digest as bounded_public_key_proof_statement_digest,
    bfv_bounded_noise_public_key_proof_statement_digest_from_public_key_bytes_v1 as bounded_public_key_proof_statement_digest_from_public_key_bytes,
    bfv_ciphertext_exact_residual_proof_statement_and_digest_from_bytes_v1 as exact_ciphertext_statement_and_digest,
    bfv_ciphertext_exact_residual_proof_statement_digest as exact_proof_statement_digest,
    bfv_ciphertext_exact_residual_proof_statement_digest_from_bytes_v1 as exact_ciphertext_statement_digest,
    bfv_encrypted_zero_refresh_residual_multiple_bound as exact_fresh_bound,
    bfv_exact_residual_ciphertext_proof_input_material_v1 as bfv_exact_residual_ciphertext_proof_input,
    bfv_exact_residual_public_key_proof_input_material_v1 as bfv_exact_residual_public_key_proof_input,
    bfv_full_bootstrap_arithmetic_air_constraint_system_and_digest_from_bytes_v1 as air_constraints_and_digest_from_bytes,
    bfv_full_bootstrap_arithmetic_air_constraint_system_digest_from_bytes_v1 as air_constraints_digest_from_bytes,
    bfv_full_bootstrap_arithmetic_air_constraint_system_digest_from_material_v1 as air_constraints_digest_from_material,
    bfv_full_bootstrap_arithmetic_air_constraint_system_digest_v1 as air_constraints_digest,
    bfv_full_bootstrap_arithmetic_air_constraint_system_material_v1 as air_constraints_material,
    bfv_full_bootstrap_arithmetic_trace_canonical_opening_indices_from_transcript_v1 as canonical_trace_opening_indices,
    bfv_full_bootstrap_arithmetic_trace_profile_and_digest_from_bytes_v1 as trace_profile_and_digest_from_bytes,
    bfv_full_bootstrap_arithmetic_trace_profile_digest_from_bytes_v1 as trace_profile_digest_from_bytes,
    bfv_full_bootstrap_arithmetic_trace_profile_digest_from_profile_v1 as trace_profile_digest,
    bfv_full_bootstrap_arithmetic_trace_public_opening_material_digest_from_bytes_v1 as trace_public_openings_digest_from_bytes,
    bfv_full_bootstrap_arithmetic_trace_public_opening_material_digest_v1 as trace_public_openings_digest,
    bfv_full_bootstrap_arithmetic_trace_public_padding_row_v1 as trace_public_padding_row,
    bfv_full_bootstrap_blind_rotation_key_for_packed_left_rotation_v1 as blind_rotation_key_for_packed_left_rotation,
    bfv_full_bootstrap_bounded_noise_output_bound_v1 as bounded_output_bound,
    bfv_full_bootstrap_circuit_artifact_bundle_digest_from_bytes_v1 as artifact_bundle_digest_from_bytes,
    bfv_full_bootstrap_circuit_artifact_bundle_digest_from_material_v1 as artifact_bundle_digest_from_material,
    bfv_full_bootstrap_circuit_material_and_digest_from_bytes_v1 as circuit_material_and_digest_from_bytes,
    bfv_full_bootstrap_circuit_material_digest as circuit_material_digest,
    bfv_full_bootstrap_circuit_material_digest_from_bytes_v1 as circuit_material_digest_from_bytes,
    bfv_full_bootstrap_circuit_material_from_artifact_bundle_bytes_decoded_v1 as circuit_material_from_bundle_bytes_decoded,
    bfv_full_bootstrap_circuit_material_from_artifact_bundle_bytes_v1 as circuit_material_from_bundle_bytes,
    bfv_full_bootstrap_circuit_material_from_artifacts_v1 as circuit_material_from_artifacts,
    bfv_full_bootstrap_evaluator_artifact_set_digest_from_material_v1 as evaluator_artifacts_digest_from_material,
    bfv_full_bootstrap_evaluator_artifact_set_digest_v1 as evaluator_artifact_set_digest,
    bfv_full_bootstrap_execution_prefix_trace_bounded_noise_output_bounds_v1 as execution_prefix_trace_bounded_output_bounds,
    bfv_full_bootstrap_execution_proof_statement_digest_v1 as execution_statement_digest,
    bfv_full_bootstrap_execution_witness_digest_from_material_bytes_for_artifacts_v1 as execution_witness_digest_from_material_bytes_for_artifacts,
    bfv_full_bootstrap_execution_witness_digest_from_material_for_artifacts_v1 as execution_witness_digest_from_material_for_artifacts,
    bfv_full_bootstrap_execution_witness_digest_from_material_v1 as derive_execution_witness_digest,
    bfv_full_bootstrap_execution_witness_digest_material_and_digest_from_bytes_for_artifacts_v1 as execution_witness_and_digest_from_bytes_for_artifacts,
    bfv_full_bootstrap_material_proof_input_material_digest_v1 as material_proof_digest,
    bfv_full_bootstrap_material_proof_input_material_v1 as material_input,
    bfv_full_bootstrap_native_generated_circuit_body_v1 as native_generated_circuit_body,
    bfv_full_bootstrap_native_proof_circuit_fingerprint_v1 as native_proof_circuit_fingerprint,
    bfv_full_bootstrap_native_stark_air_domain_tag_v1 as native_stark_air_domain_tag,
    bfv_full_bootstrap_proof_key_artifact_and_digest_from_bytes_v1 as proof_key_artifact_and_digest_from_bytes,
    bfv_full_bootstrap_proof_key_artifact_digest_from_bytes_v1 as proof_key_artifact_digest_from_bytes,
    bfv_full_bootstrap_proof_key_material_commitment_from_artifact_v1 as artifact_key_commitment,
    bfv_full_bootstrap_proof_key_material_commitment_v1 as derive_key_material_commitment,
    bfv_full_bootstrap_proof_key_pair_commitment_from_artifacts_decoded_v1 as proof_key_pair_commitment_from_artifacts_decoded,
    bfv_full_bootstrap_proof_key_pair_commitment_from_artifacts_v1 as proof_key_pair_commitment_from_artifacts,
    bfv_full_bootstrap_proof_public_input_schema_and_payload_digest_from_bytes_v1 as proof_schema_and_payload_digest_from_bytes,
    bfv_full_bootstrap_proof_public_input_schema_payload_digest_from_bytes_v1 as proof_schema_payload_digest_from_bytes,
    bfv_full_bootstrap_proof_public_input_schema_payload_digest_from_schema_v1 as proof_schema_payload_digest_from_schema,
    bfv_full_bootstrap_proof_public_input_schema_v1 as proof_schema,
    bfv_full_bootstrap_raw_sample_coefficient_zero_repack_bounded_noise_output_bound_v1 as raw_sample_coefficient_zero_repack_bounded_output_bound,
    bfv_full_bootstrap_release_audit_archive_bytes_v1 as make_audit_archive,
    bfv_full_bootstrap_release_audit_artifact_body_v1 as audit_artifact_body,
    bfv_full_bootstrap_release_audit_artifact_digest_v1 as audit_artifact_digest,
    bfv_full_bootstrap_release_audit_evidence_v1 as audit_evidence,
    bfv_full_bootstrap_release_audit_external_review_marker_statement_v1 as validate_external_review_marker,
    bfv_full_bootstrap_release_audit_field_index_v1 as make_audit_field_index,
    bfv_full_bootstrap_release_audit_manifest_digest_v1 as audit_manifest_digest,
    bfv_full_bootstrap_release_audit_manifest_v1 as audit_manifest,
    bfv_full_bootstrap_release_audit_package_digest_v1 as audit_package_digest,
    bfv_full_bootstrap_release_audit_package_v1 as build_audit_package,
    bfv_full_bootstrap_release_audit_proof_profile_from_key_and_native_v1 as audit_proof_profile_from_key_and_native,
    bfv_full_bootstrap_release_audit_record_v1 as build_audit_record,
    bfv_full_bootstrap_release_audit_report_and_archive_bytes_for_artifacts_v1 as audit_report_and_archive_bytes_for_artifacts,
    bfv_full_bootstrap_release_audit_report_bytes_v1 as make_audit_report,
    bfv_full_bootstrap_sample_extraction_bounded_noise_switch_key_from_seed_v1 as sample_extract_bounded_switch_key_from_seed,
    bfv_full_bootstrap_sample_extraction_switch_key_bounded_noise_output_bound_v1 as sample_extract_switch_key_bounded_output_bound,
    bfv_full_bootstrap_sample_extraction_switch_key_from_seed_v1 as sample_extract_switch_key_from_seed,
    bfv_full_bootstrap_with_release_audited_artifacts_bounded_noise_output_bound_v1 as audited_bounded_output_bound,
    bfv_full_bootstrap_with_release_audited_artifacts_output_residual_multiple_bound_v1 as audited_exact_output_bound,
    bfv_galois_key_switch_output_residual_multiple_bound as bfv_galois_key_switch_output_bound,
    bfv_multiply_output_residual_multiple_bound as bfv_multiply_output_bound,
    bfv_multiply_plain_scalar_output_residual_multiple_bound as bfv_multiply_plain_scalar_output_bound,
    bfv_multiply_plaintext_polynomial_output_residual_multiple_bound as bfv_multiply_plaintext_polynomial_output_bound,
    bfv_packed_rotate_left_bounded_noise_output_bound as bounded_packed_rotate_output_bound,
    bfv_packed_rotate_left_output_residual_multiple_bound as bfv_packed_rotate_left_output_bound,
    bfv_rotate_slots_left_bounded_noise_output_bounds as bounded_rotate_output_bounds,
    bfv_rotate_slots_left_output_residual_multiple_bounds as bfv_rotate_slots_left_output_bounds,
    bootstrap_key_bounded_noise_with_max_refresh_rounds_from_seed as bounded_bootstrap_key_from_seed,
    bootstrap_key_bounded_noise_zero_refresh_proof_statement_digest as bounded_bootstrap_statement_digest,
    bootstrap_key_with_max_refresh_rounds_from_seed as exact_bootstrap_key_from_seed,
    bootstrap_key_zero_refresh_proof_statement_digest as exact_bootstrap_statement_digest,
    decode_bfv_full_bootstrap_accumulator_artifact_v1 as decode_accumulator_artifact,
    decode_bfv_full_bootstrap_arithmetic_air_constraint_system_material_bytes_v1 as decode_air_constraints_material_bytes,
    decode_bfv_full_bootstrap_arithmetic_trace_profile_bytes_v1 as decode_trace_profile_bytes,
    decode_bfv_full_bootstrap_arithmetic_trace_public_opening_material_bytes_v1 as decode_trace_public_openings_bytes,
    decode_bfv_full_bootstrap_blind_rotation_artifact_v1 as decode_blind_rotation_artifact,
    decode_bfv_full_bootstrap_circuit_artifact_bundle_bytes_v1 as decode_bundle_bytes,
    decode_bfv_full_bootstrap_circuit_material_bytes_v1 as decode_circuit_material_bytes,
    decode_bfv_full_bootstrap_galois_key_set_bytes_v1 as decode_galois_key_set_bytes,
    decode_bfv_full_bootstrap_linear_transform_artifact_v1 as decode_linear_transform_artifact,
    decode_bfv_full_bootstrap_material_proof_input_material_bytes_v1 as decode_material_input_bytes,
    decode_bfv_full_bootstrap_native_proof_key_material_v1 as decode_native_key_material,
    decode_bfv_full_bootstrap_proof_key_artifact_registered_profile_bytes_v1 as decode_proof_key_artifact_registered_profile_bytes,
    decode_bfv_full_bootstrap_proof_key_artifact_v1 as decode_proof_key_artifact,
    decode_bfv_full_bootstrap_proof_key_material_envelope_from_key_v1 as decode_key_material_envelope,
    decode_bfv_full_bootstrap_proof_public_input_schema_artifact_v1 as decode_proof_schema_artifact,
    decode_bfv_full_bootstrap_proof_public_input_schema_bytes_v1 as decode_proof_schema_bytes,
    decode_bfv_full_bootstrap_release_audit_evidence_bytes_v1 as decode_audit_evidence_bytes,
    decode_bfv_full_bootstrap_release_audit_manifest_bytes_v1 as decode_audit_manifest_bytes,
    decode_bfv_full_bootstrap_release_audit_package_bytes_v1 as decode_audit_package_bytes,
    decode_bfv_full_bootstrap_release_audit_record_bytes_v1 as decode_audit_record_bytes,
    decode_bfv_full_bootstrap_release_audit_signoff_bytes_v1 as decode_audit_signoff_bytes,
    decode_bfv_full_bootstrap_sample_extraction_artifact_v1 as decode_sample_extract_artifact,
    decode_bfv_full_bootstrap_sample_extraction_switch_key_artifact_v1 as decode_sample_extract_switch_key_artifact,
    encode_bfv_full_bootstrap_accumulator_artifact_v1 as encode_accumulator_artifact,
    encode_bfv_full_bootstrap_blind_rotation_artifact_v1 as encode_blind_rotation_artifact,
    encode_bfv_full_bootstrap_circuit_artifact_payload_v1 as encode_circuit_artifact_payload,
    encode_bfv_full_bootstrap_linear_transform_artifact_v1 as encode_linear_transform_artifact,
    encode_bfv_full_bootstrap_native_stark_fri_prover_key_material_v1 as encode_native_prover_key_material,
    encode_bfv_full_bootstrap_native_stark_fri_transparent_prover_payload_v1 as encode_native_prover_payload,
    encode_bfv_full_bootstrap_native_stark_fri_verifier_key_material_from_payload_v1 as encode_native_verifier_key,
    encode_bfv_full_bootstrap_native_stark_fri_verifier_key_material_v1 as encode_native_verifier_key_material,
    encode_bfv_full_bootstrap_native_stark_fri_verifier_key_payload_v1 as encode_native_verifier_payload,
    encode_bfv_full_bootstrap_proof_key_artifact_v1 as encode_proof_key_artifact,
    encode_bfv_full_bootstrap_proof_key_material_envelope_v1 as encode_key_material_envelope,
    encode_bfv_full_bootstrap_proof_public_input_schema_artifact_v1 as encode_proof_schema_artifact,
    encode_bfv_full_bootstrap_sample_extraction_switch_key_artifact_v1 as encode_sample_extract_switch_key_artifact,
    full_bootstrap_ciphertext_bounded_noise_registered_rns_basis_extension_exact_v1 as bounded_full_bootstrap,
    full_bootstrap_ciphertext_registered_rns_exact_v1 as exact_full_bootstrap,
    full_bootstrap_ciphertext_with_release_audited_artifacts_bounded_noise_registered_rns_basis_extension_exact_v1 as audited_bounded_execute,
    full_bootstrap_ciphertext_with_release_audited_artifacts_registered_rns_exact_v1 as audited_exact_execute,
    is_bfv_full_bootstrap_release_audit_placeholder_artifact_digest_v1 as is_placeholder_artifact_digest,
    registered_bfv_centered_scale_round_source_chain_digest as registered_source_chain_digest,
    registered_bfv_key_switch_decomposition_chain_digest as registered_key_switch_chain_digest,
    registered_bfv_parameter_digest as registered_parameter_digest,
    registered_bfv_rns_modulus_chain_digest as registered_rns_chain_digest,
    validate_bfv_bounded_noise_bootstrap_refresh_round_capacity as validate_bounded_bootstrap_refresh_round_capacity,
    validate_bfv_bounded_noise_ciphertext_proof_input_material_v1 as validate_bounded_ciphertext_proof_input,
    validate_bfv_bounded_noise_encryption_capacity as validate_bounded_encryption_capacity,
    validate_bfv_exact_residual_ciphertext_proof_input_material_v1 as validate_bfv_exact_residual_ciphertext_proof_input,
    validate_bfv_full_bootstrap_accumulator_v1 as validate_accumulator,
    validate_bfv_full_bootstrap_arithmetic_trace_canonical_opening_indices_v1 as validate_trace_canonical_opening_indices,
    validate_bfv_full_bootstrap_arithmetic_trace_opening_indices_v1 as validate_trace_opening_indices,
    validate_bfv_full_bootstrap_arithmetic_trace_public_opening_material_v1 as validate_trace_public_openings,
    validate_bfv_full_bootstrap_arithmetic_trace_transcript_opening_indices_v1 as validate_trace_transcript_opening_indices,
    validate_bfv_full_bootstrap_arithmetic_trace_transcript_public_padding_openings_v1 as validate_trace_padding_openings,
    validate_bfv_full_bootstrap_blind_rotation_key_v1 as validate_blind_rotation_key,
    validate_bfv_full_bootstrap_bytes_not_placeholder_text as validate_bytes_not_placeholder_text,
    validate_bfv_full_bootstrap_circuit_artifact_bundle_v1 as validate_artifact_bundle,
    validate_bfv_full_bootstrap_circuit_material_v1 as validate_circuit_material,
    validate_bfv_full_bootstrap_execution_artifacts_preflight_v1 as validate_execution_artifacts_preflight,
    validate_bfv_full_bootstrap_execution_preflight_v1 as validate_execution_preflight,
    validate_bfv_full_bootstrap_execution_witness_digest_material_bytes_for_artifacts_v1 as validate_execution_witness_bytes_for_artifacts,
    validate_bfv_full_bootstrap_execution_witness_digest_material_for_artifacts_v1 as validate_execution_witness_for_artifacts,
    validate_bfv_full_bootstrap_linear_transform_v1 as validate_linear_transform,
    validate_bfv_full_bootstrap_material_proof_input_material_for_artifacts_v1 as validate_material_input_for_artifacts,
    validate_bfv_full_bootstrap_material_proof_input_material_v1 as validate_material_proof_input,
    validate_bfv_full_bootstrap_material_proof_profile_v1 as validate_material_proof_profile,
    validate_bfv_full_bootstrap_native_proof_key_material_bytes_for_role_and_circuit_v1 as validate_native_key_material_for_role,
    validate_bfv_full_bootstrap_native_stark_fri_transparent_prover_payload_v1 as validate_native_prover_payload,
    validate_bfv_full_bootstrap_native_stark_fri_verifier_payload_v1 as validate_native_verifier_payload,
    validate_bfv_full_bootstrap_proof_key_material_envelope_bytes_for_key_v1 as validate_key_material_envelope_bytes_for_key,
    validate_bfv_full_bootstrap_proof_key_profile_v1 as validate_proof_key_profile,
    validate_bfv_full_bootstrap_proof_key_v1 as validate_proof_key,
    validate_bfv_full_bootstrap_proof_public_input_schema_v1 as validate_public_input_schema,
    validate_bfv_full_bootstrap_raw_extracted_sample_v1 as validate_raw_extracted_sample,
    validate_bfv_full_bootstrap_release_audit_archive_contains_artifact_hex_v1 as validate_audit_archive_contains_artifact_hex,
    validate_bfv_full_bootstrap_release_audit_archive_contains_generated_circuit_body_hex_v1 as validate_audit_archive_contains_generated_body_hex,
    validate_bfv_full_bootstrap_release_audit_archive_contains_generated_circuit_body_length_v1 as validate_audit_archive_contains_generated_body_length,
    validate_bfv_full_bootstrap_release_audit_archive_contains_native_payload_hex_v1 as validate_audit_archive_contains_native_payload_hex,
    validate_bfv_full_bootstrap_release_audit_evidence_bytes_for_artifact_bundle_bytes_decoded_v1 as validate_audit_evidence_bytes,
    validate_bfv_full_bootstrap_release_audit_evidence_v1 as validate_audit_evidence,
    validate_bfv_full_bootstrap_release_audit_external_artifact_digest_pair_v1 as validate_audit_external_artifact_digest_pair,
    validate_bfv_full_bootstrap_release_audit_external_artifact_digest_v1 as validate_external_artifact_digest,
    validate_bfv_full_bootstrap_release_audit_external_review_statement_reviewer_id_label_v1 as validate_external_reviewer_label,
    validate_bfv_full_bootstrap_release_audit_generated_circuit_body_digest_v1 as validate_audit_generated_body_digest,
    validate_bfv_full_bootstrap_release_audit_key_evidence_shape_v1 as validate_audit_key_evidence,
    validate_bfv_full_bootstrap_release_audit_manifest_bytes_for_artifact_bundle_and_record_bytes_trusted_reviewer_v1 as validate_pinned_manifest_bytes,
    validate_bfv_full_bootstrap_release_audit_manifest_bytes_for_record_bytes_v1 as validate_audit_manifest_bytes_for_record_bytes,
    validate_bfv_full_bootstrap_release_audit_manifest_v1 as validate_audit_manifest,
    validate_bfv_full_bootstrap_release_audit_native_payload_digest_v1 as validate_audit_native_payload_digest,
    validate_bfv_full_bootstrap_release_audit_package_bytes_for_artifact_bundle_bytes_trusted_reviewer_v1 as validate_pinned_package_bytes,
    validate_bfv_full_bootstrap_release_audit_package_bytes_for_artifacts_trusted_reviewer_v1 as validate_package_bytes_for_artifacts,
    validate_bfv_full_bootstrap_release_audit_package_v1 as validate_audit_package,
    validate_bfv_full_bootstrap_release_audit_record_bytes_for_artifact_bundle_bytes_trusted_reviewer_v1 as validate_pinned_record_bytes,
    validate_bfv_full_bootstrap_release_audit_signoff_bytes_for_artifact_bundle_bytes_trusted_reviewer_v1 as validate_audit_signoff_bytes_for_bundle_bytes_trusted_reviewer,
    validate_bfv_full_bootstrap_release_audit_signoff_payload_v1 as validate_audit_signoff_payload,
    validate_bfv_full_bootstrap_release_audit_signoff_v1 as validate_audit_signoff,
    validate_bfv_full_bootstrap_release_audit_trusted_reviewer_id_v1 as validate_audit_trusted_reviewer_id,
    validate_bfv_full_bootstrap_release_audit_trusted_reviewer_inputs_v1 as validate_audit_trusted_reviewer_inputs,
    validate_bfv_full_bootstrap_release_prover_contract_digest_v1 as validate_release_prover_contract_digest,
    validate_bfv_full_bootstrap_sample_extraction_switch_key_bounded_noise_secret_consistency_v1 as validate_sample_extract_switch_key_bounded_secret_consistency,
    validate_bfv_full_bootstrap_sample_extraction_switch_key_secret_consistency_v1 as validate_sample_extract_switch_key_secret_consistency,
    validate_bfv_full_bootstrap_sample_extraction_switch_key_v1 as validate_sample_extract_switch_key,
    validate_bfv_full_bootstrap_sample_extraction_v1 as validate_sample_extract,
    validate_bootstrap_key_bounded_noise_zero_refresh_transcript as validate_bounded_bootstrap_transcript,
    validate_bootstrap_key_zero_refresh_transcript as validate_exact_bootstrap_transcript,
    validate_ciphertext_exact_residual_multiple_bound as validate_exact_ciphertext,
};
type ArtifactRole = BfvFullBootstrapCircuitArtifactRoleV1;
type CircuitMaterial = BfvFullBootstrapCircuitMaterialV1;
type ExecutionClaim = BfvFullBootstrapExecutionProofClaimV1;
type ArtifactBundle = BfvFullBootstrapCircuitArtifactBundleV1;
type ArtifactPayload = BfvFullBootstrapCircuitArtifactPayloadV1;
type AuditPackage = BfvFullBootstrapReleaseAuditPackageV1;
type AuditSignoff = BfvFullBootstrapReleaseAuditSignoffV1;
type AuditSignoffPayload = BfvFullBootstrapReleaseAuditSignoffPayloadV1;
type NativeVerifierPayload = BfvFullBootstrapNativeStarkFriVerifyingKeyPayloadV1;
type GeneratedCircuitBody = BfvFullBootstrapNativeGeneratedCircuitBodyV1;
type ExecutionBoundMode = BfvFullBootstrapExecutionProofBoundModeV1;
type SampleExtraction = BfvFullBootstrapSampleExtractionV1;
type NativeProverPayload = BfvFullBootstrapNativeStarkFriTransparentProverPayloadV1;
type AuditRecord = BfvFullBootstrapReleaseAuditRecordV1;
type RawExtractedSample = BfvFullBootstrapRawExtractedSampleV1;
type AuditEvidence = BfvFullBootstrapReleaseAuditEvidenceV1;
type AirConstraintMaterial = BfvFullBootstrapArithmeticAirConstraintSystemMaterialV1;
type AuditManifest = BfvFullBootstrapReleaseAuditManifestV1;
type NativeKeyMaterial = BfvFullBootstrapNativeProofKeyMaterialV1;
type LinearTransform = BfvFullBootstrapLinearTransformV1;
type BootstrapTranscriptMaterial = BfvBootstrapKeyTranscriptDigestMaterial;
type ExecutionWitness = BfvFullBootstrapExecutionWitnessDigestMaterialV1;
type ProofSchema = BfvFullBootstrapProofPublicInputSchemaV1;
type ExtractionSwitchKey = BfvFullBootstrapSampleExtractionSwitchKeyV1;
type BootstrapProofStatement = BfvBootstrapKeyTranscriptProofStatementMaterial;
type BootstrapBlindRotationKey = BfvFullBootstrapBlindRotationKeyV1;
type MaterialProofInput = BfvFullBootstrapMaterialProofInputMaterialV1;
enum ExecutionClaimMutation {
    Slot(u32),
    Input(BfvCiphertext),
    Output(BfvCiphertext),
    OutputBound(u128),
    GaloisDigest(Hash),
    WitnessDigest(Hash),
    BoundedOutput(u128),
}
impl ExecutionClaimMutation {
    fn apply(self, claim: &mut ExecutionClaim) {
        match self {
            Self::Slot(value) => claim.slot_index = value,
            Self::Input(value) => claim.input_ciphertext = value,
            Self::Output(value) => claim.output_ciphertext = value,
            Self::OutputBound(value) => claim.output_bound = value,
            Self::GaloisDigest(value) => claim.galois_key_set_digest = value,
            Self::WitnessDigest(value) => claim.execution_witness_digest = value,
            Self::BoundedOutput(value) => {
                claim.bound_mode = ExecutionBoundMode::BoundedNoise;
                claim.output_bound = value;
            }
        }
    }
}
fn hash_chunks(chunks: &[&[u8]]) -> Hash {
    Hash::new_from_chunks(chunks)
}
fn hash_pair(first: &[u8], second: &[u8]) -> Hash {
    hash_chunks(&[first, second])
}
fn hash_triple(first: &[u8], second: &[u8], third: &[u8]) -> Hash {
    hash_chunks(&[first, second, third])
}
fn hash_quad(first: &[u8], second: &[u8], third: &[u8], fourth: &[u8]) -> Hash {
    hash_chunks(&[first, second, third, fourth])
}
fn hash_quint(first: &[u8], second: &[u8], third: &[u8], fourth: &[u8], fifth: &[u8]) -> Hash {
    hash_chunks(&[first, second, third, fourth, fifth])
}
/// Assert one diagnostic fragment across a uniform family of rejected APIs.
macro_rules! assert_errors_contain {
    ($expected:expr; $($result:expr),+ $(,)?) => {{
        $(($result).assert_err($expected);)+
    }};
}
/// Assert one diagnostic fragment across functions sharing an argument list.
macro_rules! assert_call_errors_contain {
    (@one $expected:expr; ($($argument:expr),* $(,)?); $function:path) => {
        ($function($($argument),*)).assert_err($expected);
    };
    ($expected:expr; $arguments:tt; $($function:path),+ $(,)?) => {{
        $(assert_call_errors_contain!(@one $expected; $arguments; $function);)+
    }};
}
type CircuitMaterialDigestSetter = (&'static str, fn(&mut CircuitMaterial, Hash));
const CIRCUIT_MATERIAL_PROFILE_DIGEST_SETTERS: [CircuitMaterialDigestSetter; 4] = [
    ("parameter digest", |material, digest| {
        material.parameter_digest = digest;
    }),
    ("RNS modulus-chain digest", |material, digest| {
        material.rns_modulus_chain_digest = digest;
    }),
    (
        "key-switch decomposition-chain digest",
        |material, digest| {
            material.key_switch_decomposition_chain_digest = digest;
        },
    ),
    (
        "centered scale-round source-chain digest",
        |material, digest| {
            material.centered_scale_round_source_chain_digest = digest;
        },
    ),
];
type ArtifactEnvelopeDigestSetter = (&'static str, fn(&mut ArtifactPayload, Hash));
const ARTIFACT_ENVELOPE_PROFILE_DIGEST_SETTERS: [ArtifactEnvelopeDigestSetter; 4] = [
    ("parameter digest", |artifact, digest| {
        artifact.parameter_digest = digest;
    }),
    ("RNS modulus-chain digest", |artifact, digest| {
        artifact.rns_modulus_chain_digest = digest;
    }),
    (
        "key-switch decomposition-chain digest",
        |artifact, digest| {
            artifact.key_switch_decomposition_chain_digest = digest;
        },
    ),
    (
        "centered scale-round source-chain digest",
        |artifact, digest| {
            artifact.centered_scale_round_source_chain_digest = digest;
        },
    ),
];
const RELEASE_AUDIT_REVIEWER_ID: &str = "sora-zk-audit-wg-2026";
#[derive(Clone, Copy)]
enum ReleaseAuditArtifactKind {
    Report,
    Archive,
}
impl ReleaseAuditArtifactKind {
    fn digest_metadata(self) -> (&'static str, &'static [u8], usize) {
        match self {
            Self::Report => (
                "BFV full-bootstrap release audit report digest",
                BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1,
                BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_BODY_MIN_BYTES,
            ),
            Self::Archive => (
                "BFV full-bootstrap release audit evidence archive digest",
                BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1,
                BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_BODY_MIN_BYTES,
            ),
        }
    }
    fn body_label(self) -> &'static str {
        match self {
            Self::Report => "BFV full-bootstrap release audit report body",
            Self::Archive => "BFV full-bootstrap release audit evidence archive body",
        }
    }
    fn marker(self) -> &'static [u8] {
        match self {
            Self::Report => BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_EXTERNAL_REVIEW_MARKER_V1,
            Self::Archive => BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_EXTERNAL_REVIEW_MARKER_V1,
        }
    }
    fn validate_marker<'a>(self, body: &'a [u8]) -> Result<&'a [u8], BfvError> {
        validate_external_review_marker(self.body_label(), body, self.marker())
    }
    fn validate_reviewer(self, body: &[u8]) -> Result<(), BfvError> {
        validate_external_reviewer_label(self.body_label(), body, RELEASE_AUDIT_REVIEWER_ID)
    }
}
fn signed_audit_payload(payload: AuditSignoffPayload, key_pair: &crate::KeyPair) -> AuditSignoff {
    let signature = SignatureOf::try_new(key_pair.private_key(), &payload).unwrap();
    AuditSignoff {
        version: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_SIGNOFF_VERSION_V1,
        field_count: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_SIGNOFF_FIELD_COUNT_V1,
        payload,
        signature,
    }
}
#[track_caller]
fn assert_signed_audit_payload_rejected(
    payload: AuditSignoffPayload,
    key_pair: &crate::KeyPair,
    expected: &str,
) -> AuditSignoff {
    validate_audit_signoff_payload(&payload).assert_err(expected);
    let signoff = signed_audit_payload(payload, key_pair);
    validate_audit_signoff(&signoff).assert_err(expected);
    signoff
}
/// Borrowed inputs shared by the release-audit admission tests.
struct ReleaseAuditFixture<'a> {
    params: &'a BfvParameters,
    material: &'a CircuitMaterial,
    artifacts: &'a ArtifactBundle,
    reviewer_key_pair: &'a crate::KeyPair,
}
impl<'a> ReleaseAuditFixture<'a> {
    fn new(
        params: &'a BfvParameters,
        material: &'a CircuitMaterial,
        artifacts: &'a ArtifactBundle,
        reviewer_key_pair: &'a crate::KeyPair,
    ) -> Self {
        Self {
            params,
            material,
            artifacts,
            reviewer_key_pair,
        }
    }
}
/// Canonical byte fixtures shared by raw release-audit admission checks.
struct ReleaseAuditByteHarness<'fixture, 'inputs> {
    audit: &'fixture ReleaseAuditFixture<'inputs>,
    package: &'fixture AuditPackage,
    artifact_bundle_bytes: &'fixture [u8],
    package_bytes: &'fixture [u8],
    record_bytes: &'fixture [u8],
    manifest_bytes: &'fixture [u8],
    signoff_bytes: &'fixture [u8],
    package_digest: Hash,
}
impl ReleaseAuditByteHarness<'_, '_> {
    #[track_caller]
    fn assert_evidence_rejected(
        &self,
        artifact_bundle_bytes: &[u8],
        evidence_bytes: &[u8],
        decoded_expected: &str,
        admission_expected: &str,
    ) {
        let audit = self.audit;
        decode_audit_evidence_bytes(evidence_bytes).assert_err(decoded_expected);
        validate_bfv_full_bootstrap_release_audit_evidence_bytes_for_artifact_bundle_bytes_v1(
            audit.params,
            audit.material,
            artifact_bundle_bytes,
            evidence_bytes,
        )
        .assert_err(admission_expected);
        validate_audit_evidence_bytes(
            audit.params,
            audit.material,
            artifact_bundle_bytes,
            evidence_bytes,
        )
        .assert_err(admission_expected);
    }
    #[track_caller]
    fn assert_record_rejected(&self, record_bytes: &[u8], expected: &str) {
        let audit = self.audit;
        decode_audit_record_bytes(record_bytes).assert_err(expected);
        validate_bfv_full_bootstrap_release_audit_record_bytes_for_artifact_bundle_bytes_v1(
            audit.params,
            audit.material,
            self.artifact_bundle_bytes,
            record_bytes,
        )
        .assert_err(expected);
        validate_pinned_record_bytes(
            audit.params,
            audit.material,
            self.artifact_bundle_bytes,
            record_bytes,
            RELEASE_AUDIT_REVIEWER_ID,
            audit.reviewer_key_pair.public_key(),
        )
        .assert_err(expected);
        validate_audit_manifest_bytes_for_record_bytes(self.manifest_bytes, record_bytes)
            .assert_err(expected);
        validate_pinned_manifest_bytes(
            audit.params,
            audit.material,
            self.artifact_bundle_bytes,
            self.manifest_bytes,
            record_bytes,
            RELEASE_AUDIT_REVIEWER_ID,
            audit.reviewer_key_pair.public_key(),
        )
        .assert_err(expected);
    }
    #[track_caller]
    fn assert_signoff_rejected(&self, signoff_bytes: &[u8], expected: &str) {
        let audit = self.audit;
        decode_audit_signoff_bytes(signoff_bytes).assert_err(expected);
        validate_bfv_full_bootstrap_release_audit_signoff_bytes_for_artifact_bundle_bytes_v1(
            audit.params,
            audit.material,
            self.artifact_bundle_bytes,
            signoff_bytes,
        )
        .assert_err(expected);
        validate_audit_signoff_bytes_for_bundle_bytes_trusted_reviewer(
            audit.params,
            audit.material,
            self.artifact_bundle_bytes,
            signoff_bytes,
            RELEASE_AUDIT_REVIEWER_ID,
            audit.reviewer_key_pair.public_key(),
        )
        .assert_err(expected);
    }
    #[track_caller]
    fn assert_manifest_rejected(&self, manifest_bytes: &[u8], expected: &str) {
        let audit = self.audit;
        decode_audit_manifest_bytes(manifest_bytes).assert_err(expected);
        validate_audit_manifest_bytes_for_record_bytes(manifest_bytes, self.record_bytes)
            .assert_err(expected);
        validate_pinned_manifest_bytes(
            audit.params,
            audit.material,
            self.artifact_bundle_bytes,
            manifest_bytes,
            self.record_bytes,
            RELEASE_AUDIT_REVIEWER_ID,
            audit.reviewer_key_pair.public_key(),
        )
        .assert_err(expected);
        bfv_full_bootstrap_release_audit_package_for_record_and_manifest_bytes_v1(
            self.record_bytes,
            manifest_bytes,
            self.package.audit_report_bytes.as_slice(),
            self.package.audit_evidence_archive_bytes.as_slice(),
        )
        .assert_err(expected);
    }
    #[track_caller]
    fn assert_package_rejected(&self, package_bytes: &[u8], expected: &str) {
        let audit = self.audit;
        decode_audit_package_bytes(package_bytes).assert_err(expected);
        validate_package_bytes_for_artifacts(
            audit.params,
            audit.material,
            audit.artifacts,
            package_bytes,
            RELEASE_AUDIT_REVIEWER_ID,
            audit.reviewer_key_pair.public_key(),
        )
        .assert_err(expected);
        validate_pinned_package_bytes(
            audit.params,
            audit.material,
            self.artifact_bundle_bytes,
            package_bytes,
            RELEASE_AUDIT_REVIEWER_ID,
            audit.reviewer_key_pair.public_key(),
        )
        .assert_err(expected);
        admit_audit_package_bytes(
            audit.params,
            audit.material,
            self.artifact_bundle_bytes,
            package_bytes,
            self.package_digest,
            RELEASE_AUDIT_REVIEWER_ID,
            audit.reviewer_key_pair.public_key(),
        )
        .assert_err(expected);
    }
    #[track_caller]
    fn assert_artifact_bundle_rejected(&self, artifact_bundle_bytes: &[u8], expected: &str) {
        let ReleaseAuditFixture {
            params,
            material,
            reviewer_key_pair,
            ..
        } = self.audit;
        bfv_full_bootstrap_circuit_artifact_bundle_and_digest_from_bytes_v1(
            params,
            material,
            artifact_bundle_bytes,
        )
        .assert_err(expected);
        bfv_full_bootstrap_release_audit_report_and_archive_bytes_for_artifact_bundle_bytes_decoded_v1(
                params,
                material,
                artifact_bundle_bytes,
            ).assert_err(expected);
        admit_audit_package_bytes(
            params,
            material,
            artifact_bundle_bytes,
            self.package_bytes,
            self.package_digest,
            RELEASE_AUDIT_REVIEWER_ID,
            reviewer_key_pair.public_key(),
        )
        .assert_err(expected);
        validate_pinned_record_bytes(
            params,
            material,
            artifact_bundle_bytes,
            self.record_bytes,
            RELEASE_AUDIT_REVIEWER_ID,
            reviewer_key_pair.public_key(),
        )
        .assert_err(expected);
        validate_pinned_manifest_bytes(
            params,
            material,
            artifact_bundle_bytes,
            self.manifest_bytes,
            self.record_bytes,
            RELEASE_AUDIT_REVIEWER_ID,
            reviewer_key_pair.public_key(),
        )
        .assert_err(expected);
        validate_audit_signoff_bytes_for_bundle_bytes_trusted_reviewer(
            params,
            material,
            artifact_bundle_bytes,
            self.signoff_bytes,
            RELEASE_AUDIT_REVIEWER_ID,
            reviewer_key_pair.public_key(),
        )
        .assert_err(expected);
    }
}
type AuditedBootstrapExecutor = fn(
    &BfvParameters,
    &BfvBootstrapKey,
    &ArtifactBundle,
    &[BfvGaloisKey],
    &BfvCiphertext,
    &AuditPackage,
    Hash,
    &str,
    &crate::PublicKey,
) -> Result<BfvCiphertext, BfvError>;
type AuditedBootstrapBounder = fn(
    &BfvParameters,
    &BfvBootstrapKey,
    &ArtifactBundle,
    &[BfvGaloisKey],
    u128,
    &AuditPackage,
    Hash,
    &str,
    &crate::PublicKey,
) -> Result<u128, BfvError>;
type BootstrapPrefixTracer = fn(
    &BfvParameters,
    &BfvBootstrapKey,
    &ArtifactBundle,
    &[BfvGaloisKey],
    &BfvCiphertext,
) -> Result<BfvFullBootstrapExecutionPrefixTraceV1, BfvError>;
type BootstrapExecutor = fn(
    &BfvParameters,
    &BfvBootstrapKey,
    &ArtifactBundle,
    &[BfvGaloisKey],
    &BfvCiphertext,
) -> Result<BfvCiphertext, BfvError>;
type BootstrapPrefixBounder = fn(
    &BfvParameters,
    &BfvBootstrapKey,
    &ArtifactBundle,
    &[BfvGaloisKey],
    u128,
) -> Result<BfvFullBootstrapExecutionPrefixTraceBoundsV1, BfvError>;
type BootstrapGaloisKeyGenerator =
    fn(&BfvParameters, &BfvSecretKey, u32, &[u8]) -> Result<BfvGaloisKey, BfvError>;
#[derive(Clone, Copy)]
struct AuditedBootstrapRuntimeLabels {
    malformed_key_execution_digest: &'static [u8],
    malformed_key_bound_digest: &'static [u8],
    stale_execution_package_digest: &'static [u8],
    stale_missing_galois_package_digest: &'static [u8],
    accumulator_tamper: &'static [u8],
    report_tamper: &'static [u8],
    archive_tamper: &'static [u8],
    generated_body_digest: &'static [u8],
    malformed_ciphertext_package_digest: &'static [u8],
    extra_galois_seed: &'static [u8],
}
const EXACT_AUDITED_BOOTSTRAP_RUNTIME_LABELS: AuditedBootstrapRuntimeLabels =
    AuditedBootstrapRuntimeLabels {
        malformed_key_execution_digest: b"stale audit package digest behind malformed key",
        malformed_key_bound_digest: b"stale audit package digest behind malformed key bound",
        stale_execution_package_digest: b"stale release audit execution package digest",
        stale_missing_galois_package_digest:
            b"stale audited exact package digest before galois preflight",
        accumulator_tamper: b"stale-release-audited-exact-execution-accumulator",
        report_tamper: b"; exact execution report byte tamper after signing",
        archive_tamper: b"; exact execution archive byte tamper after signing",
        generated_body_digest: b"stale exact runtime generated circuit body digest",
        malformed_ciphertext_package_digest:
            b"stale audited exact package digest before ciphertext preflight",
        extra_galois_seed: b"bfv-full-bootstrap-prefix-extra-galois",
    };
const BOUNDED_AUDITED_BOOTSTRAP_RUNTIME_LABELS: AuditedBootstrapRuntimeLabels =
    AuditedBootstrapRuntimeLabels {
        malformed_key_execution_digest: b"stale bounded audit package digest behind malformed key",
        malformed_key_bound_digest:
            b"stale bounded audit package digest behind malformed key bound",
        stale_execution_package_digest: b"stale bounded release audit execution package digest",
        stale_missing_galois_package_digest:
            b"stale audited bounded package digest before galois preflight",
        accumulator_tamper: b"stale-release-audited-bounded-execution-accumulator",
        report_tamper: b"; bounded execution report byte tamper after signing",
        archive_tamper: b"; bounded execution archive byte tamper after signing",
        generated_body_digest: b"stale bounded runtime generated circuit body digest",
        malformed_ciphertext_package_digest:
            b"stale audited bounded package digest before ciphertext preflight",
        extra_galois_seed: b"bfv-full-bootstrap-prefix-bounded-extra-galois",
    };
#[derive(Clone, Copy)]
struct AuditedBootstrapRuntimeCase<'a> {
    labels: AuditedBootstrapRuntimeLabels,
    bounded: bool,
    material: &'a CircuitMaterial,
    bootstrap_key: &'a BfvBootstrapKey,
    artifacts: &'a ArtifactBundle,
    galois_keys: &'a [BfvGaloisKey],
    ciphertext: &'a BfvCiphertext,
    input_bound: u128,
    expected_output: &'a BfvCiphertext,
    expected_output_bound: u128,
    reviewer_private_key: &'a crate::PrivateKey,
    secret_key: &'a BfvSecretKey,
    prefix_trace: BootstrapPrefixTracer,
    prefix_output_bounds: BootstrapPrefixBounder,
    execute_without_audit: BootstrapExecutor,
    galois_key_from_seed: BootstrapGaloisKeyGenerator,
}
#[derive(Clone, Copy)]
struct AuditedBootstrapApi<'a> {
    execute: AuditedBootstrapExecutor,
    output_bound: AuditedBootstrapBounder,
    params: &'a BfvParameters,
    reviewer_id: &'a str,
    reviewer_public_key: &'a crate::PublicKey,
}
impl AuditedBootstrapApi<'_> {
    #[allow(clippy::too_many_arguments)]
    #[track_caller]
    fn assert_error(
        &self,
        bootstrap_key: &BfvBootstrapKey,
        artifacts: &ArtifactBundle,
        execution_galois_keys: &[BfvGaloisKey],
        bound_galois_keys: &[BfvGaloisKey],
        ciphertext: &BfvCiphertext,
        input_bound: u128,
        package: &AuditPackage,
        execution_package_digest: Hash,
        bound_package_digest: Hash,
        expected: &str,
    ) {
        (self.execute)(
            self.params,
            bootstrap_key,
            artifacts,
            execution_galois_keys,
            ciphertext,
            package,
            execution_package_digest,
            self.reviewer_id,
            self.reviewer_public_key,
        )
        .assert_err(expected);
        (self.output_bound)(
            self.params,
            bootstrap_key,
            artifacts,
            bound_galois_keys,
            input_bound,
            package,
            bound_package_digest,
            self.reviewer_id,
            self.reviewer_public_key,
        )
        .assert_err(expected);
    }
    #[track_caller]
    fn assert_runtime_matrix(&self, case: AuditedBootstrapRuntimeCase<'_>) {
        let labels = case.labels;
        let built = sample_external_review_release_audit_package_and_digest(
            self.params,
            case.material,
            case.artifacts,
            self.reviewer_id,
            case.reviewer_private_key,
        );
        let package = built.package;
        let package_digest = built.digests.package_digest;
        let mut malformed_key = case.bootstrap_key.clone();
        malformed_key.max_refresh_rounds = 1;
        self.assert_error(
            &malformed_key,
            case.artifacts,
            case.galois_keys,
            case.galois_keys,
            case.ciphertext,
            u128::MAX,
            &package,
            Hash::new(labels.malformed_key_execution_digest),
            Hash::new(labels.malformed_key_bound_digest),
            "max_refresh_rounds to 0",
        );
        assert_eq!(
            (self.execute)(
                self.params,
                case.bootstrap_key,
                case.artifacts,
                case.galois_keys,
                case.ciphertext,
                &package,
                package_digest,
                self.reviewer_id,
                self.reviewer_public_key,
            )
            .unwrap(),
            *case.expected_output,
        );
        assert_eq!(
            (self.output_bound)(
                self.params,
                case.bootstrap_key,
                case.artifacts,
                case.galois_keys,
                case.input_bound,
                &package,
                package_digest,
                self.reviewer_id,
                self.reviewer_public_key,
            )
            .unwrap(),
            case.expected_output_bound,
        );
        let machine_generated_package = bfv_full_bootstrap_release_audit_package_for_artifacts_v1(
            self.params,
            case.material,
            case.artifacts,
            self.reviewer_id,
            case.reviewer_private_key,
        )
        .unwrap();
        let machine_generated_package_digest =
            bfv_full_bootstrap_release_audit_package_digest_v1(&machine_generated_package).unwrap();
        let assert_common_error = |artifacts: &ArtifactBundle,
                                   package: &AuditPackage,
                                   execution_package_digest: Hash,
                                   bound_package_digest: Hash,
                                   expected: &str| {
            self.assert_error(
                case.bootstrap_key,
                artifacts,
                &case.galois_keys[1..],
                case.galois_keys,
                case.ciphertext,
                u128::MAX,
                package,
                execution_package_digest,
                bound_package_digest,
                expected,
            );
        };
        assert_common_error(
            case.artifacts,
            &machine_generated_package,
            machine_generated_package_digest,
            machine_generated_package_digest,
            "machine-generated",
        );
        let mut stale_artifacts = case.artifacts.clone();
        stale_artifacts.accumulator = labels.accumulator_tamper.to_vec();
        assert_common_error(
            &stale_artifacts,
            &package,
            package_digest,
            package_digest,
            "accumulator artifact digest does not match governed full-bootstrap material",
        );
        assert_common_error(
            &stale_artifacts,
            &package,
            Hash::prehashed([0_u8; Hash::LENGTH]),
            Hash::prehashed([0_u8; Hash::LENGTH]),
            "accumulator artifact digest does not match governed full-bootstrap material",
        );
        for (galois_keys, digest_label) in [
            (case.galois_keys, labels.stale_execution_package_digest),
            (
                &case.galois_keys[1..],
                labels.stale_missing_galois_package_digest,
            ),
        ] {
            (self.execute)(
                self.params,
                case.bootstrap_key,
                case.artifacts,
                galois_keys,
                case.ciphertext,
                &package,
                Hash::new(digest_label),
                self.reviewer_id,
                self.reviewer_public_key,
            )
            .assert_err("package digest mismatch");
        }
        let mut report_tampered_package = package.clone();
        report_tampered_package
            .audit_report_bytes
            .extend_from_slice(labels.report_tamper);
        assert_common_error(
            case.artifacts,
            &report_tampered_package,
            package_digest,
            package_digest,
            "release audit report bytes digest mismatch",
        );
        let mut archive_tampered_package = package.clone();
        archive_tampered_package
            .audit_evidence_archive_bytes
            .extend_from_slice(labels.archive_tamper);
        assert_common_error(
            case.artifacts,
            &archive_tampered_package,
            package_digest,
            package_digest,
            "release audit evidence archive bytes digest mismatch",
        );
        let mut stale_payload = package.record.signoff.payload.clone();
        stale_payload.generated_circuit_body_digest = Hash::new(labels.generated_body_digest);
        let signature = SignatureOf::try_new(case.reviewer_private_key, &stale_payload).unwrap();
        let stale_generated_body_package = AuditPackage {
            record: AuditRecord {
                signoff: AuditSignoff {
                    payload: stale_payload,
                    signature,
                    ..package.record.signoff.clone()
                },
                ..package.record.clone()
            },
            ..package.clone()
        };
        assert_common_error(
            case.artifacts,
            &stale_generated_body_package,
            package_digest,
            package_digest,
            "generated circuit body digest mismatch",
        );
        let mut malformed_ciphertext = case.ciphertext.clone();
        malformed_ciphertext.c0.pop().unwrap();
        (self.execute)(
            self.params,
            case.bootstrap_key,
            case.artifacts,
            case.galois_keys,
            &malformed_ciphertext,
            &package,
            Hash::new(labels.malformed_ciphertext_package_digest),
            self.reviewer_id,
            self.reviewer_public_key,
        )
        .assert_err("package digest mismatch");
        let all_zero_ciphertext = zero_ciphertext(self.params);
        (case.prefix_trace)(
            self.params,
            case.bootstrap_key,
            case.artifacts,
            case.galois_keys,
            &all_zero_ciphertext,
        )
        .assert_err("all-zero ciphertext");
        (case.execute_without_audit)(
            self.params,
            case.bootstrap_key,
            case.artifacts,
            case.galois_keys,
            &all_zero_ciphertext,
        )
        .assert_err("all-zero ciphertext");
        for (galois_keys, input_bound) in [
            (case.galois_keys, case.input_bound),
            (&case.galois_keys[1..], case.input_bound),
            (case.galois_keys, u128::MAX),
        ] {
            (self.output_bound)(
                self.params,
                case.bootstrap_key,
                case.artifacts,
                galois_keys,
                input_bound,
                &package,
                package_digest,
                "sora-zk-audit-wg-2026-alt",
                self.reviewer_public_key,
            )
            .assert_err("reviewer id");
        }
        let missing_galois_error = format!(
            "automorphism power {}",
            case.galois_keys[0].automorphism_power
        );
        assert_errors_contain!(
            &missing_galois_error;
            (case.prefix_trace)(
                self.params,
                case.bootstrap_key,
                case.artifacts,
                &case.galois_keys[1..],
                case.ciphertext,
            ),
            (case.prefix_output_bounds)(
                self.params,
                case.bootstrap_key,
                case.artifacts,
                &case.galois_keys[1..],
                case.input_bound,
            ),
            (case.execute_without_audit)(
                self.params,
                case.bootstrap_key,
                case.artifacts,
                &case.galois_keys[1..],
                case.ciphertext,
            ),
        );
        let mut malformed_galois_keys = case.galois_keys.to_vec();
        let malformed_galois_error = if case.bounded {
            malformed_galois_keys[0].entries[0].a.pop().unwrap();
            "Galois key a[0]"
        } else {
            malformed_galois_keys[0].entries[0].b.pop().unwrap();
            "Galois key b[0]"
        };
        assert_errors_contain!(
            malformed_galois_error;
            (case.prefix_trace)(
                self.params,
                case.bootstrap_key,
                case.artifacts,
                &malformed_galois_keys,
                &malformed_ciphertext,
            ),
            (case.execute_without_audit)(
                self.params,
                case.bootstrap_key,
                case.artifacts,
                &malformed_galois_keys,
                &malformed_ciphertext,
            ),
            (case.prefix_output_bounds)(
                self.params,
                case.bootstrap_key,
                case.artifacts,
                &malformed_galois_keys,
                u128::MAX,
            ),
        );
        let required_powers = case
            .galois_keys
            .iter()
            .map(|key| key.automorphism_power)
            .collect::<std::collections::BTreeSet<_>>();
        let extra_power = canonical_galois_automorphism_powers(self.params)
            .unwrap()
            .into_iter()
            .find(|power| !required_powers.contains(power))
            .unwrap();
        let mut extra_galois_keys = case.galois_keys.to_vec();
        extra_galois_keys.push(
            (case.galois_key_from_seed)(
                self.params,
                case.secret_key,
                extra_power,
                labels.extra_galois_seed,
            )
            .unwrap(),
        );
        let extra_galois_error = format!(
            "unexpected BFV Galois key for full-bootstrap execution automorphism power {extra_power}"
        );
        assert_errors_contain!(
            &extra_galois_error;
            (case.prefix_trace)(
                self.params,
                case.bootstrap_key,
                case.artifacts,
                &extra_galois_keys,
                case.ciphertext,
            ),
            (case.prefix_output_bounds)(
                self.params,
                case.bootstrap_key,
                case.artifacts,
                &extra_galois_keys,
                case.input_bound,
            ),
        );
    }
}
fn run_large_stack_release_audit_test(test: fn()) {
    let handle = std::thread::Builder::new()
        .name("bfv-release-audit-heavy-test".to_owned())
        .stack_size(64 * 1024 * 1024)
        .spawn(test)
        .unwrap();
    if let Err(payload) = handle.join() {
        std::panic::resume_unwind(payload);
    }
}
fn test_params(degree: u16, modulus: u64, plaintext: u64, base_log: u8) -> BfvParameters {
    BfvParameters {
        polynomial_degree: degree,
        ciphertext_modulus: modulus,
        plaintext_modulus: plaintext,
        decomposition_base_log: base_log,
    }
}
fn test_ciphertext(c0: Vec<u64>, c1: Vec<u64>) -> BfvCiphertext {
    BfvCiphertext { c0, c1 }
}
fn test_public_key(b: Vec<u64>, a: Vec<u64>) -> BfvPublicKey {
    BfvPublicKey { b, a }
}
fn test_zero_public_key(params: &BfvParameters) -> BfvPublicKey {
    test_public_key(zero_poly(params), zero_poly(params))
}
fn test_relinearization_entry(b: Vec<u64>, a: Vec<u64>) -> BfvRelinearizationKeyEntry {
    BfvRelinearizationKeyEntry { b, a }
}
fn test_relinearization_key(entries: Vec<BfvRelinearizationKeyEntry>) -> BfvRelinearizationKey {
    BfvRelinearizationKey { entries }
}
fn test_galois_key(
    automorphism_power: u32,
    entries: Vec<BfvRelinearizationKeyEntry>,
) -> BfvGaloisKey {
    BfvGaloisKey {
        automorphism_power,
        entries,
    }
}
fn test_rotation_key(rotation_steps: u32, zero_refresh: BfvCiphertext) -> BfvRotationKey {
    BfvRotationKey {
        rotation_steps,
        zero_refresh,
    }
}
fn test_rns_chain(moduli: Vec<u64>) -> BfvRnsModulusChain {
    BfvRnsModulusChain { moduli }
}
fn test_rns_poly(residues_by_limb: Vec<Vec<u64>>) -> BfvRnsPolynomial {
    BfvRnsPolynomial { residues_by_limb }
}
fn test_evaluation_key_bundle(
    relinearization_key: BfvRelinearizationKey,
    rotation_keys: Vec<BfvRotationKey>,
    galois_keys: Vec<BfvGaloisKey>,
    bootstrap_key: Option<BfvBootstrapKey>,
) -> BfvEvaluationKeyBundle {
    BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys,
        galois_keys,
        bootstrap_key,
    }
}
fn test_relinearization_bundle(
    relinearization_key: BfvRelinearizationKey,
) -> BfvEvaluationKeyBundle {
    test_evaluation_key_bundle(relinearization_key, Vec::new(), Vec::new(), None)
}
fn test_bootstrap_bundle(
    relinearization_key: BfvRelinearizationKey,
    bootstrap_key: BfvBootstrapKey,
) -> BfvEvaluationKeyBundle {
    test_evaluation_key_bundle(
        relinearization_key,
        Vec::new(),
        Vec::new(),
        Some(bootstrap_key),
    )
}
fn test_affine_circuit(weights: Vec<Vec<u64>>, bias: Vec<u64>) -> BfvAffineCircuit {
    BfvAffineCircuit { weights, bias }
}
fn test_rotation_transcript(rotation_steps: u32, seed: &[u8]) -> BfvRotationKeyTranscriptSeed<'_> {
    BfvRotationKeyTranscriptSeed {
        rotation_steps,
        seed,
    }
}
fn test_bootstrap_transcript<'a>(
    key_id: &'a str,
    max_refresh_rounds: u16,
    seed: &'a [u8],
) -> BfvBootstrapKeyTranscriptSeed<'a> {
    BfvBootstrapKeyTranscriptSeed {
        key_id,
        max_refresh_rounds,
        seed,
    }
}
fn test_sample_extraction(
    source_slot_count: u16,
    source_ciphertext_component_count: u16,
    extracted_coefficient_index: u16,
    output_ciphertext_component_count: u16,
) -> SampleExtraction {
    SampleExtraction {
        source_slot_count,
        source_ciphertext_component_count,
        extracted_coefficient_index,
        output_ciphertext_component_count,
    }
}
fn test_raw_sample(
    source_coefficient_index: u16,
    constant_term: u64,
    secret_coefficients: Vec<u64>,
) -> RawExtractedSample {
    RawExtractedSample {
        source_coefficient_index,
        constant_term,
        secret_coefficients,
    }
}
fn test_linear_transform(
    input_slot_count: u16,
    output_slot_count: u16,
    diagonals: Vec<BfvFullBootstrapLinearTransformDiagonalV1>,
) -> LinearTransform {
    LinearTransform {
        input_slot_count,
        output_slot_count,
        diagonals,
    }
}
fn test_empty_artifacts() -> ArtifactBundle {
    ArtifactBundle {
        coefficient_to_slot_key: Vec::new(),
        slot_to_coefficient_key: Vec::new(),
        blind_rotation_key: Vec::new(),
        sample_extraction_key: Vec::new(),
        accumulator: Vec::new(),
        proof_public_input_schema: Vec::new(),
        arithmetic_air_constraint_system: Vec::new(),
        prover_key: Vec::new(),
        verifier_key: Vec::new(),
    }
}
fn test_identifier_parameters(
    parameters: BfvParameters,
    public_key: BfvPublicKey,
    max_input_bytes: u16,
) -> BfvIdentifierPublicParameters {
    BfvIdentifierPublicParameters {
        parameters,
        public_key,
        max_input_bytes,
    }
}
fn test_evaluation_plan(
    input_ciphertexts: u16,
    ciphertext_multiplication_depth: u16,
    bootstrap_refresh_rounds: u16,
) -> BfvEvaluationPlan {
    BfvEvaluationPlan {
        input_ciphertexts,
        ciphertext_multiplication_depth,
        bootstrap_refresh_rounds,
    }
}
#[track_caller]
fn assert_invalid_parameters(params: BfvParameters, expected: &str) {
    assert_eq!(
        params.validate(),
        Err(BfvError::InvalidParameters(expected.to_owned()))
    );
}
fn params() -> BfvParameters {
    test_params(8, 16_777_216, 256, 12)
}
fn bounded_multiply_params() -> BfvParameters {
    test_params(8, 4_294_967_296, 256, 12)
}
fn bounded_multiply_chain() -> BfvRnsModulusChain {
    test_rns_chain(vec![4_292_018_177, 4_292_149_249, 4_292_804_609])
}
fn encrypt_exact_slots(
    params: &BfvParameters,
    public_key: &BfvPublicKey,
    values: &[u64],
    seed_prefix: &str,
) -> Vec<BfvCiphertext> {
    values
        .iter()
        .enumerate()
        .map(|(index, &value)| {
            encrypt_from_seed(
                params,
                public_key,
                &[value],
                format!("{seed_prefix}-{index}").as_bytes(),
            )
            .unwrap()
        })
        .collect()
}
/// Assert that a BFV operation fails with the expected diagnostic.
///
/// The expected fragment, actual error, and tracked caller identify ordinary
/// cases without compiling a bespoke prose string into every assertion.
trait AssertBfvError {
    #[track_caller]
    fn assert_err(self, expected: &str);
    fn assert_err_all(self, expected: &[&str]);
    fn assert_fresh_capacity_err(self);
    fn assert_seeded_capacity_err(self);
}
impl<T> AssertBfvError for Result<T, BfvError> {
    #[track_caller]
    fn assert_err(self, expected: &str) {
        let Err(error) = self else {
            panic!("expected an error containing `{expected}`");
        };
        let message = error.to_string();
        assert!(
            message.contains(expected),
            "expected `{expected}` in `{message}`"
        );
    }
    #[track_caller]
    fn assert_err_all(self, expected: &[&str]) {
        let Err(error) = self else {
            panic!("expected an error containing {expected:?}")
        };
        let message = error.to_string();
        for fragment in expected {
            assert!(
                message.contains(fragment),
                "expected `{fragment}` in `{message}`"
            );
        }
    }
    #[track_caller]
    fn assert_fresh_capacity_err(self) {
        self.assert_err("fresh encryption noise bound");
    }
    #[track_caller]
    fn assert_seeded_capacity_err(self) {
        self.assert_err("seeded BFV encryption residual bound");
    }
}
trait AssertMalformedParameters {
    fn assert_malformed_params(self, context: &str);
}
impl AssertMalformedParameters for Result<(), BfvError> {
    #[track_caller]
    fn assert_malformed_params(self, context: &str) {
        let err = self.expect_err(context);
        assert!(
            err.to_string().contains("decomposition_base_log"),
            "unexpected error: {err}"
        );
    }
}
/// Compare the concrete digest representations used by BFV fixtures.
trait AssertDigest: Sized {
    fn assert_digest_eq(self, expected: Self);
    fn assert_digest_ne(self, unexpected: Self);
}
impl AssertDigest for Hash {
    #[track_caller]
    fn assert_digest_eq(self, expected: Self) {
        assert_eq!(self, expected);
    }
    #[track_caller]
    fn assert_digest_ne(self, unexpected: Self) {
        assert_ne!(self, unexpected);
    }
}
impl AssertDigest for [u8; Hash::LENGTH] {
    #[track_caller]
    fn assert_digest_eq(self, expected: Self) {
        assert_eq!(self, expected);
    }
    #[track_caller]
    fn assert_digest_ne(self, unexpected: Self) {
        assert_ne!(self, unexpected);
    }
}
impl AssertDigest for Option<Hash> {
    #[track_caller]
    fn assert_digest_eq(self, expected: Self) {
        assert_eq!(self, expected);
    }
    #[track_caller]
    fn assert_digest_ne(self, unexpected: Self) {
        assert_ne!(self, unexpected);
    }
}
fn statement_alias_cases(
    public_key_digest: Hash,
    ciphertext_digest: Hash,
) -> [(Hash, &'static str); 2] {
    [
        (public_key_digest, "must be distinct from public-key digest"),
        (ciphertext_digest, "must be distinct from ciphertext digest"),
    ]
}
#[derive(Clone, Copy)]
struct CiphertextStatementBytesHarness<'a> {
    params: &'a BfvParameters,
    public_key_bytes: &'a [u8],
    ciphertext_bytes: &'a [u8],
    declared_bound: u128,
}
impl<'a> CiphertextStatementBytesHarness<'a> {
    fn with_params(&self, params: &'a BfvParameters) -> Self {
        Self {
            params,
            public_key_bytes: self.public_key_bytes,
            ciphertext_bytes: self.ciphertext_bytes,
            declared_bound: self.declared_bound,
        }
    }
    fn with_public_key(&self, bytes: &'a [u8]) -> Self {
        Self {
            public_key_bytes: bytes,
            ..*self
        }
    }
    fn with_ciphertext(&self, bytes: &'a [u8]) -> Self {
        Self {
            ciphertext_bytes: bytes,
            ..*self
        }
    }
    fn with_bound(&self, declared_bound: u128) -> Self {
        Self {
            declared_bound,
            ..*self
        }
    }
    #[track_caller]
    fn exact_err(&self, expected: &str) {
        exact_ciphertext_statement_digest(
            self.params,
            self.public_key_bytes,
            self.ciphertext_bytes,
            self.declared_bound,
        )
        .assert_err(expected);
        exact_ciphertext_statement_and_digest(
            self.params,
            self.public_key_bytes,
            self.ciphertext_bytes,
            self.declared_bound,
        )
        .assert_err(expected);
    }
    #[track_caller]
    fn bounded_err(&self, expected: &str) {
        bounded_ciphertext_statement_digest(
            self.params,
            self.public_key_bytes,
            self.ciphertext_bytes,
            self.declared_bound,
        )
        .assert_err(expected);
        bounded_ciphertext_statement_and_digest(
            self.params,
            self.public_key_bytes,
            self.ciphertext_bytes,
            self.declared_bound,
        )
        .assert_err(expected);
    }
    #[track_caller]
    fn both_err(&self, expected: &str) {
        self.exact_err(expected);
        self.bounded_err(expected);
    }
}
type ProofSchemaU16Field = for<'a> fn(&'a mut ProofSchema) -> &'a mut u16;
type ProofSchemaBytesField = for<'a> fn(&'a mut ProofSchema) -> &'a mut Vec<u8>;
type ProofSchemaBoolField = for<'a> fn(&'a mut ProofSchema) -> &'a mut bool;
type ProofSchemaHashField = for<'a> fn(&'a mut ProofSchema) -> &'a mut Hash;
#[derive(Clone, Copy)]
enum ProofSchemaMutation {
    Increment(ProofSchemaU16Field),
    Bytes(ProofSchemaBytesField, &'static [u8]),
    Disable(ProofSchemaBoolField),
    Hash(ProofSchemaHashField, Hash),
    Custom(fn(&mut ProofSchema)),
}
impl ProofSchemaMutation {
    fn apply(self, schema: &mut ProofSchema) {
        match self {
            Self::Increment(field) => {
                let value = field(schema);
                *value = value.saturating_add(1);
            }
            Self::Bytes(field, value) => *field(schema) = value.to_vec(),
            Self::Disable(field) => *field(schema) = false,
            Self::Hash(field, value) => *field(schema) = value,
            Self::Custom(mutate) => mutate(schema),
        }
    }
}
#[track_caller]
fn assert_proof_schema_mutations_rejected(
    schema: &ProofSchema,
    cases: &[(&str, ProofSchemaMutation)],
) {
    for &(expected, mutation) in cases {
        let mut candidate = schema.clone();
        mutation.apply(&mut candidate);
        validate_public_input_schema(&candidate).assert_err(expected);
    }
}
trait AssertAuditObjectError {
    fn assert_audit_err(&self, expected: &str);
}
impl AssertAuditObjectError for AuditPackage {
    #[track_caller]
    fn assert_audit_err(&self, expected: &str) {
        assert_call_errors_contain!(expected; (self); validate_audit_package, audit_package_digest);
    }
}
impl AssertAuditObjectError for AuditManifest {
    #[track_caller]
    fn assert_audit_err(&self, expected: &str) {
        assert_call_errors_contain!(expected; (self); validate_audit_manifest, audit_manifest_digest);
    }
}
impl AssertAuditObjectError for AuditEvidence {
    #[track_caller]
    fn assert_audit_err(&self, expected: &str) {
        assert_call_errors_contain!(expected; (self); validate_audit_evidence, bfv_full_bootstrap_release_audit_evidence_digest_v1);
    }
}
impl AssertAuditObjectError for AuditRecord {
    #[track_caller]
    fn assert_audit_err(&self, expected: &str) {
        assert_call_errors_contain!(expected; (self); validate_bfv_full_bootstrap_release_audit_record_v1, bfv_full_bootstrap_release_audit_record_digest_v1);
    }
}
bfv_logical_case!(#[test] sync full_bootstrap_prover_input_digest_preflight_rejects_alias_matrix, "full_bootstrap_prover_input_digest_preflight_rejects_alias_matrix", 1, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "abe4f10d298315ce1837b2598f6a741c06cc4092991fe17166b551e404952961", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let labels = [ "arithmetic trace material digest", "arithmetic AIR constraint-system digest", "arithmetic AIR artifact digest", "arithmetic AIR evaluation material digest", "public opening material digest", ]; let distinct_digests = [ Hash::new(b"prover-input-alias-matrix-trace-material-digest"), Hash::new(b"prover-input-alias-matrix-air-constraint-digest"), Hash::new(b"prover-input-alias-matrix-air-artifact-digest"), Hash::new(b"prover-input-alias-matrix-air-evaluation-digest"), Hash::new(b"prover-input-alias-matrix-public-opening-digest"), ]; let entries = labels .iter() .copied() .zip(distinct_digests.iter()) .collect::<Vec<_>>(); validate_bfv_full_bootstrap_digest_material_hashes( "BFV full-bootstrap execution prover input material", &entries, ) .unwrap(); for copied_index in 1..labels.len() { for prior_index in 0..copied_index { let mut aliased_digests = distinct_digests; aliased_digests[copied_index] = aliased_digests[prior_index]; let aliased_entries = labels .iter() .copied() .zip(aliased_digests.iter()) .collect::<Vec<_>>(); let expected = format!( "{} must be distinct from {}", labels[copied_index], labels[prior_index] ); validate_bfv_full_bootstrap_digest_material_hashes( "BFV full-bootstrap execution prover input material", &aliased_entries, ) .assert_err(&expected); } } });
const RELEASE_AUDIT_CASE_FIXTURE_CONSUMERS: [&str; 1] =
    [include_str!("fixtures/release_audit_cases.v1.tsv")];
const RELEASE_AUDIT_CASE_FIXTURE: &str = RELEASE_AUDIT_CASE_FIXTURE_CONSUMERS[0];
const AUDIT_CASES_BYTE_LENGTH: usize = 62_618;
const AUDIT_CASES_ROWS: usize = 287;
const AUDIT_CASES_GROUPS: [&str; 24] = [
    "full_bootstrap_placeholder_text_guard_rejects_separator_variants",
    "release_audit_reviewer_id_rejects_separator_spelled_short_placeholders",
    "release_audit_reviewer_id_rejects_external_review_marker_token_separators",
    "release_audit_external_review_marker_statements_reject_same_statement_duplicates",
    "release_audit_external_review_marker_statements_reject_nonprintable_text",
    "release_audit_external_review_reviewer_labels_reject_case_drift",
    "release_audit_external_review_reviewer_labels_reject_separator_aliases",
    "release_audit_field_index_rejects_separator_alias_label_drift",
    "release_audit_placeholder_scan_prefilter_preserves_marker_detection",
    "release_audit_placeholder_artifact_digest_predicate_matches_known_shapes",
    "release_audit_external_artifact_digest_cache_preserves_inert_diagnostics",
    "release_audit_external_artifact_pair_rejects_full_bootstrap_placeholder_digests",
    "native_payload_inert_digest_predicate_matches_leading_whitespace_delayed_placeholder",
    "release_audit_commitment_fields_reject_standalone_digest_tokens",
    "release_audit_archive_generated_circuit_body_hex_requires_canonical_label_and_value",
    "release_audit_archive_generated_circuit_body_length_requires_exact_decimal",
    "release_audit_archive_governed_artifact_hex_requires_canonical_label_value_and_uniqueness",
    "full_bootstrap_material_placeholder_digest_predicate_matches_separator_obfuscation",
    "release_audit_generated_circuit_body_digest_matches_canonical_body",
    "release_audit_native_payload_digest_rejects_placeholder_before_mismatch",
    "separator_spelled_digest_sentinels",
    "full_bootstrap_release_audit_artifact_byte_builders_emit_canonical_headered_bytes",
    "full_bootstrap_release_audit_external_digests_reject_non_production_body_sentinels",
    "full_bootstrap_release_audit_artifact_digest_fails_fast_on_oversized_inputs",
];
const AUDIT_CASES_SHA256: &str = "2d35bac83dc4d06515778a2aa589cfea20a49400071a687daf60f6c0a01b0548";
const AUDIT_CASES_TRANSCRIPT_SHA256: &str =
    "3600f8c1741b236d1c9282c92ce92157da3284af49b8d6bae33256f69510169b";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReleaseAuditOperation {
    ArtifactBodyDelayed,
    ArtifactBodyNested,
    ArtifactDigestBlank,
    ArtifactDigestDelayed,
    ArtifactDigestDelayedSentinel,
    ArtifactDigestHeaderOnly,
    ArtifactDigestNested,
    ArtifactDigestOversizedZero,
    ArtifactDigestShort,
    ArtifactDigestUnheadered,
    ArtifactDigestValid,
    ArtifactDigestZero,
    AuditDigestBody,
    AuditDigestDelay,
    AuditDigestDelayBinary,
    AuditDigestWhitespaceDelay,
    AuditDigestWhitespaceDelayBinary,
    Builder,
    BuilderBlank,
    BuilderBoth,
    BuilderCanonical,
    BuilderDelayed,
    BuilderNested,
    CommitmentArchive,
    CommitmentReport,
    ExternalDigestBlank,
    ExternalDigestBody,
    ExternalDigestDelayedNestedOk,
    ExternalDigestHeader,
    ExternalDigestRaw,
    ExternalDigestWhitespaceNested,
    ExternalDigestZeroLengths,
    ExternalPair,
    FieldDigest,
    FieldHex,
    FieldLength,
    GeneratedDigestCanonical,
    GeneratedDigestHash,
    GeneratedDigestSha,
    GeneratedHex,
    GeneratedLength,
    GovernedHex,
    Marker,
    MaterialDigestCase,
    MaterialDigestInternal,
    MaterialDigestOk,
    MaterialDigestSeparator,
    NativeDigestBinary,
    NativeDigestBody,
    NativeDigestDelayBinary,
    NativeDigestWhitespaceDelay,
    NativeDigestWhitespaceDelayBinary,
    NativeDigestZero,
    PayloadDigestCanonical,
    PayloadDigestHash,
    PayloadDigestSha,
    PlaceholderBinary,
    PlaceholderPlain,
    Prefilter,
    ReviewerId,
    ReviewerInputsOk,
    ReviewerLabel,
    ReviewerPlaceholderBoth,
    SeparatorDigestSentinel,
}

impl ReleaseAuditOperation {
    fn parse(value: &str) -> Self {
        match value {
            "artifact_body_delayed" => Self::ArtifactBodyDelayed,
            "artifact_body_nested" => Self::ArtifactBodyNested,
            "artifact_digest_blank" => Self::ArtifactDigestBlank,
            "artifact_digest_delayed" => Self::ArtifactDigestDelayed,
            "artifact_digest_delayed_sentinel" => Self::ArtifactDigestDelayedSentinel,
            "artifact_digest_header_only" => Self::ArtifactDigestHeaderOnly,
            "artifact_digest_nested" => Self::ArtifactDigestNested,
            "artifact_digest_oversized_zero" => Self::ArtifactDigestOversizedZero,
            "artifact_digest_short" => Self::ArtifactDigestShort,
            "artifact_digest_unheadered" => Self::ArtifactDigestUnheadered,
            "artifact_digest_valid" => Self::ArtifactDigestValid,
            "artifact_digest_zero" => Self::ArtifactDigestZero,
            "audit_digest_body" => Self::AuditDigestBody,
            "audit_digest_delay" => Self::AuditDigestDelay,
            "audit_digest_delay_binary" => Self::AuditDigestDelayBinary,
            "audit_digest_ws_delay" => Self::AuditDigestWhitespaceDelay,
            "audit_digest_ws_delay_binary" => Self::AuditDigestWhitespaceDelayBinary,
            "builder" => Self::Builder,
            "builder_blank" => Self::BuilderBlank,
            "builder_both" => Self::BuilderBoth,
            "builder_canonical" => Self::BuilderCanonical,
            "builder_delayed" => Self::BuilderDelayed,
            "builder_nested" => Self::BuilderNested,
            "commitment_archive" => Self::CommitmentArchive,
            "commitment_report" => Self::CommitmentReport,
            "external_digest_blank" => Self::ExternalDigestBlank,
            "external_digest_body" => Self::ExternalDigestBody,
            "external_digest_delayed_nested_ok" => Self::ExternalDigestDelayedNestedOk,
            "external_digest_header" => Self::ExternalDigestHeader,
            "external_digest_raw" => Self::ExternalDigestRaw,
            "external_digest_ws_nested" => Self::ExternalDigestWhitespaceNested,
            "external_digest_zero_lengths" => Self::ExternalDigestZeroLengths,
            "external_pair" => Self::ExternalPair,
            "field_digest" => Self::FieldDigest,
            "field_hex" => Self::FieldHex,
            "field_length" => Self::FieldLength,
            "generated_digest_canonical" => Self::GeneratedDigestCanonical,
            "generated_digest_hash" => Self::GeneratedDigestHash,
            "generated_digest_sha" => Self::GeneratedDigestSha,
            "generated_hex" => Self::GeneratedHex,
            "generated_length" => Self::GeneratedLength,
            "governed_hex" => Self::GovernedHex,
            "marker" => Self::Marker,
            "material_digest_case" => Self::MaterialDigestCase,
            "material_digest_internal" => Self::MaterialDigestInternal,
            "material_digest_ok" => Self::MaterialDigestOk,
            "material_digest_separator" => Self::MaterialDigestSeparator,
            "native_digest_binary" => Self::NativeDigestBinary,
            "native_digest_body" => Self::NativeDigestBody,
            "native_digest_delay_binary" => Self::NativeDigestDelayBinary,
            "native_digest_ws_delay" => Self::NativeDigestWhitespaceDelay,
            "native_digest_ws_delay_binary" => Self::NativeDigestWhitespaceDelayBinary,
            "native_digest_zero" => Self::NativeDigestZero,
            "payload_digest_canonical" => Self::PayloadDigestCanonical,
            "payload_digest_hash" => Self::PayloadDigestHash,
            "payload_digest_sha" => Self::PayloadDigestSha,
            "placeholder_binary" => Self::PlaceholderBinary,
            "placeholder_plain" => Self::PlaceholderPlain,
            "prefilter" => Self::Prefilter,
            "reviewer_id" => Self::ReviewerId,
            "reviewer_inputs_ok" => Self::ReviewerInputsOk,
            "reviewer_label" => Self::ReviewerLabel,
            "reviewer_placeholder_both" => Self::ReviewerPlaceholderBoth,
            "separator_digest_sentinel" => Self::SeparatorDigestSentinel,
            _ => panic!("unknown release-audit fixture operation: {value}"),
        }
    }
}

struct ReleaseAuditCase {
    id: usize,
    operation: ReleaseAuditOperation,
    kind: Option<ReleaseAuditArtifactKind>,
    expected: &'static str,
    payload: Vec<u8>,
    auxiliary: Vec<u8>,
    number: Option<usize>,
}

fn release_audit_fixture_usize(value: &str, label: &str) -> usize {
    value.parse().expect(label)
}

fn release_audit_fixture_hex(value: &str) -> Vec<u8> {
    if value == "-" {
        return Vec::new();
    }
    for byte in value.bytes() {
        assert!(
            byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte),
            "release-audit fixture hex must be lowercase",
        );
    }
    hex::decode(value).expect("release-audit fixture hex must decode")
}

fn release_audit_fixture_kind(value: &str) -> Option<ReleaseAuditArtifactKind> {
    match value {
        "-" => None,
        "report" => Some(ReleaseAuditArtifactKind::Report),
        "archive" => Some(ReleaseAuditArtifactKind::Archive),
        _ => panic!("unknown release-audit fixture artifact kind: {value}"),
    }
}

fn release_audit_transcript_field(transcript: &mut Vec<u8>, value: &[u8]) {
    transcript.extend_from_slice(&(value.len() as u64).to_be_bytes());
    transcript.extend_from_slice(value);
}

fn release_audit_fixture_cases(group: &str) -> Vec<ReleaseAuditCase> {
    assert_eq!(RELEASE_AUDIT_CASE_FIXTURE_CONSUMERS.len(), 1);
    assert_eq!(RELEASE_AUDIT_CASE_FIXTURE.len(), AUDIT_CASES_BYTE_LENGTH);
    assert_eq!(
        hex::encode(sha256(RELEASE_AUDIT_CASE_FIXTURE.as_bytes())),
        AUDIT_CASES_SHA256,
        "release-audit fixture bytes changed",
    );
    let mut lines = RELEASE_AUDIT_CASE_FIXTURE.lines();
    assert_eq!(
        lines.next(),
        Some("iroha-bfv-release-audit-cases-v1\trows=287\tgroups=24"),
        "release-audit fixture header/version/count drift",
    );
    let mut cases = Vec::new();
    let mut transcript = Vec::new();
    let mut row_count = 0_usize;
    let mut observed_groups = Vec::with_capacity(AUDIT_CASES_GROUPS.len());
    let mut previous_group = None;
    for line in lines {
        assert!(!line.is_empty(), "release-audit fixture has a blank row");
        let mut fields = line.split('\t');
        let ordinal = release_audit_fixture_usize(fields.next().unwrap(), "fixture ordinal");
        let row_group = fields.next().unwrap();
        let operation = ReleaseAuditOperation::parse(fields.next().unwrap());
        let kind_text = fields.next().unwrap();
        let expected = fields.next().unwrap();
        let payload = release_audit_fixture_hex(fields.next().unwrap());
        let auxiliary = release_audit_fixture_hex(fields.next().unwrap());
        let number_text = fields.next().unwrap();
        assert!(
            fields.next().is_none(),
            "release-audit fixture row has extra fields"
        );
        row_count += 1;
        assert_eq!(ordinal, row_count, "release-audit fixture row order drift");
        if previous_group != Some(row_group) {
            observed_groups.push(row_group);
            previous_group = Some(row_group);
        }
        let number = if number_text == "-" {
            None
        } else {
            Some(release_audit_fixture_usize(number_text, "fixture number"))
        };
        release_audit_transcript_field(&mut transcript, &payload);
        release_audit_transcript_field(&mut transcript, &auxiliary);
        if row_group == group {
            cases.push(ReleaseAuditCase {
                id: ordinal,
                operation,
                kind: release_audit_fixture_kind(kind_text),
                expected,
                payload,
                auxiliary,
                number,
            });
        }
    }
    assert_eq!(row_count, AUDIT_CASES_ROWS);
    assert_eq!(observed_groups.as_slice(), AUDIT_CASES_GROUPS.as_slice());
    assert_eq!(
        hex::encode(sha256(&transcript)),
        AUDIT_CASES_TRANSCRIPT_SHA256,
        "release-audit decoded byte transcript/order drift",
    );
    assert!(
        !cases.is_empty(),
        "missing release-audit fixture group {group}"
    );
    assert!(
        cases.windows(2).all(|pair| pair[0].id < pair[1].id),
        "release-audit fixture IDs must stay strictly ordered within {group}",
    );
    cases
}

fn release_audit_case_kind(case: &ReleaseAuditCase) -> ReleaseAuditArtifactKind {
    match case.kind {
        Some(kind) => kind,
        None => panic!(
            "fixture case {} operation {:?} requires an artifact kind",
            case.id, case.operation
        ),
    }
}

fn release_audit_case_text(case: &ReleaseAuditCase) -> &str {
    match std::str::from_utf8(&case.payload) {
        Ok(text) => text,
        Err(_) => panic!(
            "fixture case {} operation {:?} requires UTF-8 payload",
            case.id, case.operation
        ),
    }
}

fn expand_release_audit_template(template: &[u8], value: &[u8]) -> Vec<u8> {
    let mut expanded = Vec::with_capacity(template.len() + value.len());
    for byte in template {
        if *byte == 0 {
            expanded.extend_from_slice(value);
        } else {
            expanded.push(*byte);
        }
    }
    expanded
}

fn build_release_audit_artifact(
    kind: ReleaseAuditArtifactKind,
    body: &[u8],
) -> Result<Vec<u8>, BfvError> {
    match kind {
        ReleaseAuditArtifactKind::Report => make_audit_report(body),
        ReleaseAuditArtifactKind::Archive => make_audit_archive(body),
    }
}

fn release_audit_artifact_max_bytes(kind: ReleaseAuditArtifactKind) -> usize {
    match kind {
        ReleaseAuditArtifactKind::Report => BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_MAX_BYTES,
        ReleaseAuditArtifactKind::Archive => BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_MAX_BYTES,
    }
}

fn release_audit_headered(header: &[u8], body: &[u8]) -> Vec<u8> {
    [header, body].concat()
}

fn release_audit_nested_body(case: &ReleaseAuditCase) -> Vec<u8> {
    let header = if case.number == Some(0) {
        BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1
    } else {
        BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1
    };
    [case.auxiliary.as_slice(), header, case.payload.as_slice()].concat()
}

fn release_audit_padded_body(case: &ReleaseAuditCase, prefix: &[u8], suffix: &[u8]) -> Vec<u8> {
    let mut body = vec![
        case.auxiliary[0];
        BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_PLACEHOLDER_BODY_TEST_PADDING_BYTES
            + case.number.unwrap()
    ];
    body.extend_from_slice(prefix);
    body.extend_from_slice(&case.payload);
    body.extend_from_slice(suffix);
    body
}

fn assert_release_audit_unit_result(result: Result<(), BfvError>, expected: &str) {
    if expected == "ok" {
        result.unwrap();
    } else {
        result.assert_err(expected);
    }
}

fn assert_placeholder_material_digest(label: &str, digest: Hash, expected: &str) {
    validate_no_full_bootstrap_placeholder_material_digest(label, &digest).assert_err(expected);
}

fn run_release_audit_fixture(group: &str) {
    use ReleaseAuditOperation as Op;

    let report_header = BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1;
    let archive_header = BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1;
    let audit_delay = BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_PLACEHOLDER_DIGEST_DELAY_PREFIXES[0];
    let native_delay = BFV_FULL_BOOTSTRAP_NATIVE_PAYLOAD_PLACEHOLDER_DIGEST_DELAY_PREFIXES[0];
    let body_padding = BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_PLACEHOLDER_BODY_TEST_PADDING_BYTES;
    let circuit_id = BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1;
    let generated_digest_aliases =
        BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_GENERATED_BODY_DIGEST_LABEL_ALIASES;
    let generated_length_aliases =
        BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_GENERATED_BODY_LENGTH_LABEL_ALIASES;
    let generated_hex_aliases =
        BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_GENERATED_BODY_HEX_LABEL_ALIASES;
    let accumulator_hex_aliases =
        BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_ACCUMULATOR_ARTIFACT_HEX_LABEL_ALIASES;
    for case in release_audit_fixture_cases(group) {
        match case.operation {
            Op::PlaceholderPlain => assert_release_audit_unit_result(
                validate_bytes_not_placeholder_text("BFV full-bootstrap artifact", &case.payload),
                case.expected,
            ),
            Op::PlaceholderBinary => assert_release_audit_unit_result(
                validate_bfv_full_bootstrap_binary_decorated_placeholder_text(
                    "BFV full-bootstrap artifact",
                    &case.payload,
                ),
                case.expected,
            ),
            Op::ReviewerInputsOk | Op::ReviewerPlaceholderBoth => {
                let key_pair = crate::KeyPair::try_from_seed(
                    vec![case.number.unwrap() as u8; 32],
                    crate::Algorithm::Ed25519,
                )
                .unwrap();
                let reviewer_id = release_audit_case_text(&case);
                if case.operation == Op::ReviewerInputsOk {
                    validate_audit_trusted_reviewer_inputs(reviewer_id, key_pair.public_key())
                        .unwrap();
                } else {
                    validate_audit_trusted_reviewer_id(reviewer_id).assert_err(case.expected);
                    validate_audit_trusted_reviewer_inputs(reviewer_id, key_pair.public_key())
                        .assert_err(case.expected);
                }
            }
            Op::ReviewerId => validate_audit_trusted_reviewer_id(release_audit_case_text(&case))
                .assert_err(case.expected),
            Op::Marker => {
                let result = release_audit_case_kind(&case).validate_marker(&case.payload);
                if case.expected == "ok" {
                    result.unwrap();
                } else {
                    result.assert_err(case.expected);
                }
            }
            Op::ReviewerLabel => assert_release_audit_unit_result(
                release_audit_case_kind(&case).validate_reviewer(&case.payload),
                case.expected,
            ),
            Op::FieldDigest => {
                let digest_hex = hex::encode(<[u8; Hash::LENGTH]>::from(Hash::new(
                    b"generated-body-digest",
                )));
                let body = expand_release_audit_template(&case.payload, digest_hex.as_bytes());
                let fields = make_audit_field_index(&body);
                assert_eq!(
                    bfv_full_bootstrap_release_audit_field_index_contains_labelled_value_v1(
                        &fields,
                        generated_digest_aliases,
                        &[digest_hex.as_bytes()],
                    ),
                    case.expected == "true",
                );
            }
            Op::FieldLength => {
                let fields = make_audit_field_index(&case.payload);
                assert_eq!(
                    bfv_full_bootstrap_release_audit_field_index_contains_exact_labelled_value_v1(
                        &fields,
                        generated_length_aliases,
                        b"4096",
                    ),
                    case.expected == "true",
                );
            }
            Op::FieldHex => {
                let value = hex::encode(&case.auxiliary);
                let body = expand_release_audit_template(&case.payload, value.as_bytes());
                let result =
                    bfv_full_bootstrap_release_audit_archive_artifact_hex_bytes_from_index_v1(
                        &make_audit_field_index(&body),
                        "generated circuit body",
                        generated_hex_aliases,
                    );
                if case.expected == "true" {
                    assert_eq!(result.unwrap(), case.auxiliary);
                } else {
                    result.assert_err("only canonical generated circuit body hex labels");
                }
            }
            Op::Prefilter => {
                let expected = case.expected == "true";
                assert_eq!(
                    bfv_full_bootstrap_release_audit_bytes_may_contain_placeholder_text_v1(
                        &case.payload,
                    ),
                    expected,
                );
                assert_eq!(
                    bfv_full_bootstrap_release_audit_bytes_contain_placeholder_text_v1(
                        &case.payload,
                    ),
                    expected,
                );
            }
            Op::AuditDigestBody
            | Op::AuditDigestDelay
            | Op::AuditDigestDelayBinary
            | Op::AuditDigestWhitespaceDelay
            | Op::AuditDigestWhitespaceDelayBinary => {
                let kind = release_audit_case_kind(&case);
                let header = kind.digest_metadata().1;
                let mut chunks: Vec<&[u8]> = vec![header];
                if matches!(
                    case.operation,
                    Op::AuditDigestWhitespaceDelay | Op::AuditDigestWhitespaceDelayBinary
                ) {
                    chunks.push(b" \n\t");
                }
                if case.operation != Op::AuditDigestBody {
                    chunks.push(audit_delay);
                }
                if matches!(
                    case.operation,
                    Op::AuditDigestDelayBinary | Op::AuditDigestWhitespaceDelayBinary
                ) {
                    chunks.push(b"\xff");
                }
                chunks.push(&case.payload);
                let digest = hash_chunks(&chunks);
                assert_eq!(
                    is_placeholder_artifact_digest(&digest, header),
                    case.expected == "true",
                );
            }
            Op::ExternalDigestHeader
            | Op::ExternalDigestRaw
            | Op::ExternalDigestWhitespaceNested
            | Op::ExternalDigestBlank
            | Op::ExternalDigestBody
            | Op::ExternalDigestDelayedNestedOk => {
                let kind = release_audit_case_kind(&case);
                let (label, header, min_body_bytes) = kind.digest_metadata();
                let digest = match case.operation {
                    Op::ExternalDigestHeader => Hash::new(header),
                    Op::ExternalDigestRaw => Hash::new(&case.payload),
                    Op::ExternalDigestWhitespaceNested => {
                        hash_triple(header, b" \n\t", report_header)
                    }
                    Op::ExternalDigestBlank => {
                        let body = vec![case.payload[0]; body_padding + case.number.unwrap()];
                        hash_pair(header, &body)
                    }
                    Op::ExternalDigestDelayedNestedOk => {
                        hash_triple(header, &case.payload, archive_header)
                    }
                    Op::ExternalDigestBody => hash_pair(header, &case.payload),
                    _ => unreachable!(),
                };
                assert_release_audit_unit_result(
                    validate_external_artifact_digest(label, &digest, header, min_body_bytes),
                    case.expected,
                );
            }
            Op::ExternalDigestZeroLengths => {
                let kind = release_audit_case_kind(&case);
                let (label, header, min_body_bytes) = kind.digest_metadata();
                for length in
                    bfv_full_bootstrap_release_audit_inert_body_digest_lengths_v1(min_body_bytes)
                {
                    let digest = hash_pair(header, &vec![0_u8; length]);
                    validate_external_artifact_digest(label, &digest, header, min_body_bytes)
                        .assert_err(case.expected);
                }
            }
            Op::ExternalPair => {
                let report_digest = if case.number == Some(1) {
                    Hash::new(&case.payload)
                } else {
                    hash_pair(report_header, &case.payload)
                };
                let archive_digest = if case.number == Some(2) {
                    Hash::new(&case.auxiliary)
                } else {
                    hash_pair(archive_header, &case.auxiliary)
                };
                assert_release_audit_unit_result(
                    validate_audit_external_artifact_digest_pair(
                        if case.number == Some(2) {
                            "manifest"
                        } else {
                            "signoff"
                        },
                        &report_digest,
                        &archive_digest,
                    ),
                    case.expected,
                );
            }
            Op::NativeDigestWhitespaceDelay
            | Op::NativeDigestDelayBinary
            | Op::NativeDigestWhitespaceDelayBinary
            | Op::NativeDigestBody
            | Op::NativeDigestBinary => {
                let mut prefixes: Vec<&[u8]> = Vec::new();
                if matches!(
                    case.operation,
                    Op::NativeDigestWhitespaceDelay | Op::NativeDigestWhitespaceDelayBinary
                ) {
                    prefixes.push(b" \n\t");
                }
                if matches!(
                    case.operation,
                    Op::NativeDigestWhitespaceDelay
                        | Op::NativeDigestDelayBinary
                        | Op::NativeDigestWhitespaceDelayBinary
                ) {
                    prefixes.push(native_delay);
                }
                if matches!(
                    case.operation,
                    Op::NativeDigestBinary
                        | Op::NativeDigestDelayBinary
                        | Op::NativeDigestWhitespaceDelayBinary
                ) {
                    prefixes.push(b"\xff");
                }
                let digest = sha256_chunks_with_optional_ascii_upper_body(
                    &prefixes,
                    &case.payload,
                    false,
                    &[],
                );
                assert_eq!(
                    is_bfv_full_bootstrap_native_payload_inert_digest_v1(&digest),
                    case.expected == "true",
                );
            }
            Op::NativeDigestZero => {
                let length = case.number.unwrap();
                assert!(
                    is_bfv_full_bootstrap_native_payload_inert_digest_v1(&sha256(vec![
                        0_u8;
                        length
                    ])),
                    "native payload predicate must reject all-zero payload digests for {length}-byte payloads",
                );
            }
            Op::CommitmentReport | Op::CommitmentArchive => {
                let digest = Hash::new(&case.auxiliary);
                let digest_hex = hex::encode(<[u8; Hash::LENGTH]>::from(digest));
                let body = expand_release_audit_template(&case.payload, digest_hex.as_bytes());
                if case.operation == Op::CommitmentReport {
                    let report = release_audit_headered(report_header, &body);
                    assert_release_audit_unit_result(
                        validate_bfv_full_bootstrap_release_audit_report_binds_release_evidence_digest_v1(
                            &report, &digest,
                        ),
                        case.expected,
                    );
                } else {
                    assert_release_audit_unit_result(
                        validate_bfv_full_bootstrap_release_audit_archive_field_index_contains_hash_v1(
                            &make_audit_field_index(&body),
                            "artifact bundle digest",
                            &digest,
                        ),
                        case.expected,
                    );
                }
            }
            Op::GeneratedHex => {
                let generated = native_generated_circuit_body(circuit_id).unwrap();
                let mut value = hex::encode(&generated).into_bytes();
                if case.number == Some(1) {
                    let canonical = value.clone();
                    value.make_ascii_uppercase();
                    assert_ne!(value, canonical);
                } else if case.number == Some(2) {
                    value = generated;
                }
                let body = expand_release_audit_template(&case.payload, &value);
                assert_release_audit_unit_result(
                    validate_audit_archive_contains_generated_body_hex(
                        &make_audit_field_index(&body),
                        circuit_id,
                    ),
                    case.expected,
                );
            }
            Op::GeneratedLength => {
                let length = native_generated_circuit_body(circuit_id)
                    .unwrap()
                    .len()
                    .to_string();
                let body = expand_release_audit_template(&case.payload, length.as_bytes());
                assert_release_audit_unit_result(
                    validate_audit_archive_contains_generated_body_length(
                        &make_audit_field_index(&body),
                        circuit_id,
                    ),
                    case.expected,
                );
            }
            Op::GovernedHex => {
                let digest = Hash::new(&case.auxiliary);
                let mut value = hex::encode(&case.auxiliary).into_bytes();
                if case.number == Some(1) {
                    let canonical = value.clone();
                    value.make_ascii_uppercase();
                    assert_ne!(value, canonical);
                } else if case.number == Some(2) {
                    value = [b"\x01".as_slice(), b"raw governed artifact bytes"].concat();
                }
                let body = expand_release_audit_template(&case.payload, &value);
                assert_release_audit_unit_result(
                    validate_audit_archive_contains_artifact_hex(
                        &make_audit_field_index(&body),
                        "accumulator artifact",
                        accumulator_hex_aliases,
                        &digest,
                    ),
                    case.expected,
                );
            }
            Op::MaterialDigestSeparator | Op::MaterialDigestCase | Op::MaterialDigestInternal => {
                if case.operation == Op::MaterialDigestInternal {
                    assert_placeholder_material_digest(
                        "internal transient full-bootstrap digest",
                        hash_pair(
                            BFV_FULL_BOOTSTRAP_EVALUATOR_ARTIFACT_SET_DIGEST_DOMAIN,
                            &case.payload,
                        ),
                        case.expected,
                    );
                    assert_placeholder_material_digest(
                        "binary-framed internal transient full-bootstrap digest",
                        hash_triple(
                            BFV_FULL_BOOTSTRAP_EVALUATOR_ARTIFACT_SET_DIGEST_DOMAIN,
                            b"\xff",
                            &case.payload,
                        ),
                        case.expected,
                    );
                } else {
                    let decorated = case.operation == Op::MaterialDigestCase;
                    let (direct_label, delayed_label, binary_label) = if decorated {
                        (
                            "case-decorated full-bootstrap digest",
                            "delayed case-decorated full-bootstrap digest",
                            "binary-framed case-decorated full-bootstrap digest",
                        )
                    } else {
                        (
                            "separator-obfuscated full-bootstrap digest",
                            "delayed separator-obfuscated full-bootstrap digest",
                            "binary-framed full-bootstrap digest",
                        )
                    };
                    assert_placeholder_material_digest(
                        direct_label,
                        Hash::new(&case.payload),
                        case.expected,
                    );
                    assert_placeholder_material_digest(
                        delayed_label,
                        hash_pair(
                            BFV_FULL_BOOTSTRAP_PLACEHOLDER_MATERIAL_DIGEST_DELAY_PREFIXES[0],
                            &case.payload,
                        ),
                        case.expected,
                    );
                    assert_placeholder_material_digest(
                        binary_label,
                        hash_pair(b"\xff", &case.payload),
                        case.expected,
                    );
                    if !decorated {
                        assert_placeholder_material_digest(
                            "delayed binary-framed full-bootstrap digest",
                            hash_triple(
                                BFV_FULL_BOOTSTRAP_PLACEHOLDER_MATERIAL_DIGEST_DELAY_PREFIXES[0],
                                b"\xff",
                                &case.payload,
                            ),
                            case.expected,
                        );
                    }
                }
            }
            Op::MaterialDigestOk => {
                validate_no_full_bootstrap_placeholder_material_digest(
                    "reviewed full-bootstrap digest",
                    &Hash::new(&case.payload),
                )
                .unwrap();
            }
            Op::GeneratedDigestCanonical | Op::GeneratedDigestHash | Op::GeneratedDigestSha => {
                let digest = match case.operation {
                    Op::GeneratedDigestCanonical => {
                        Hash::prehashed(sha256(native_generated_circuit_body(circuit_id).unwrap()))
                    }
                    Op::GeneratedDigestHash => Hash::new(&case.payload),
                    Op::GeneratedDigestSha => Hash::prehashed(sha256(&case.payload)),
                    _ => unreachable!(),
                };
                assert_release_audit_unit_result(
                    validate_audit_generated_body_digest(
                        if case.payload.first() == Some(&0xff) {
                            "BFV full-bootstrap release audit signoff generated circuit body digest"
                        } else {
                            "BFV full-bootstrap release audit manifest generated circuit body digest"
                        },
                        circuit_id,
                        &digest,
                    ),
                    case.expected,
                );
            }
            Op::PayloadDigestCanonical | Op::PayloadDigestHash | Op::PayloadDigestSha => {
                let digest = match case.operation {
                    Op::PayloadDigestCanonical => {
                        Hash::prehashed(sha256(encode_native_prover_payload(circuit_id).unwrap()))
                    }
                    Op::PayloadDigestHash => Hash::new(&case.payload),
                    Op::PayloadDigestSha => Hash::prehashed(sha256(&case.payload)),
                    _ => unreachable!(),
                };
                assert_release_audit_unit_result(
                    validate_audit_native_payload_digest(
                        "BFV full-bootstrap release audit manifest prover native payload digest",
                        circuit_id,
                        ArtifactRole::ProverKey,
                        &digest,
                    ),
                    case.expected,
                );
            }
            Op::BuilderCanonical => {
                let kind = release_audit_case_kind(&case);
                let bytes = build_release_audit_artifact(kind, &case.payload).unwrap();
                let (label, header, min_body_bytes) = kind.digest_metadata();
                assert!(bytes.starts_with(header));
                assert_eq!(&bytes[header.len()..], case.payload);
                if matches!(kind, ReleaseAuditArtifactKind::Report) {
                    assert_eq!(
                        audit_artifact_body(label, &bytes, min_body_bytes, header).unwrap(),
                        case.payload,
                    );
                }
                let digest = audit_artifact_digest(
                    label,
                    &bytes,
                    min_body_bytes,
                    release_audit_artifact_max_bytes(kind),
                    header,
                )
                .unwrap();
                digest.assert_digest_eq(Hash::new(&bytes));
                digest.assert_digest_ne(Hash::new(&case.payload));
            }
            Op::BuilderBoth => {
                make_audit_report(&case.payload).assert_err(case.expected);
                make_audit_archive(&case.payload).assert_err(case.expected);
            }
            Op::Builder => {
                build_release_audit_artifact(release_audit_case_kind(&case), &case.payload)
                    .assert_err(case.expected);
            }
            Op::BuilderBlank => {
                let kind = release_audit_case_kind(&case);
                let (_, _, min_body_bytes) = kind.digest_metadata();
                let body = vec![case.payload[0]; min_body_bytes + case.number.unwrap_or(0)];
                build_release_audit_artifact(kind, &body).assert_err(case.expected);
            }
            Op::BuilderDelayed | Op::ArtifactBodyDelayed => {
                let body = release_audit_padded_body(&case, b"", b"");
                if case.operation == Op::BuilderDelayed {
                    build_release_audit_artifact(release_audit_case_kind(&case), &body)
                        .assert_err(case.expected);
                } else {
                    let kind = release_audit_case_kind(&case);
                    let (label, header, min_body_bytes) = kind.digest_metadata();
                    let artifact = release_audit_headered(header, &body);
                    audit_artifact_body(label, &artifact, min_body_bytes, header)
                        .assert_err(case.expected);
                }
            }
            Op::BuilderNested | Op::ArtifactBodyNested => {
                let body = release_audit_nested_body(&case);
                if case.operation == Op::BuilderNested {
                    build_release_audit_artifact(release_audit_case_kind(&case), &body)
                        .assert_err(case.expected);
                } else {
                    let kind = release_audit_case_kind(&case);
                    let (label, header, min_body_bytes) = kind.digest_metadata();
                    let artifact = release_audit_headered(header, &body);
                    audit_artifact_body(label, &artifact, min_body_bytes, header)
                        .assert_err(case.expected);
                }
            }
            Op::ArtifactDigestValid
            | Op::ArtifactDigestOversizedZero
            | Op::ArtifactDigestUnheadered
            | Op::ArtifactDigestHeaderOnly
            | Op::ArtifactDigestZero
            | Op::ArtifactDigestShort
            | Op::ArtifactDigestBlank
            | Op::ArtifactDigestNested
            | Op::ArtifactDigestDelayed
            | Op::ArtifactDigestDelayedSentinel => {
                let header = report_header;
                let mut headered = true;
                let body = match case.operation {
                    Op::ArtifactDigestValid => {
                        vec![b'a'; BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_BODY_MIN_BYTES]
                    }
                    Op::ArtifactDigestOversizedZero => vec![0_u8; 8],
                    Op::ArtifactDigestUnheadered => {
                        headered = false;
                        case.payload.clone()
                    }
                    Op::ArtifactDigestHeaderOnly => Vec::new(),
                    Op::ArtifactDigestZero => vec![0_u8; case.number.unwrap()],
                    Op::ArtifactDigestShort => case.payload.clone(),
                    Op::ArtifactDigestBlank => vec![
                        case.payload[0];
                        BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_BODY_MIN_BYTES
                    ],
                    Op::ArtifactDigestNested => release_audit_nested_body(&case),
                    Op::ArtifactDigestDelayed => release_audit_padded_body(&case, b"", b""),
                    Op::ArtifactDigestDelayedSentinel => {
                        release_audit_padded_body(&case, b" delayed ", b" release audit text")
                    }
                    _ => unreachable!(),
                };
                let artifact = if headered {
                    release_audit_headered(header, &body)
                } else {
                    body
                };
                let max = match case.operation {
                    Op::ArtifactDigestOversizedZero | Op::ArtifactDigestHeaderOnly => header.len(),
                    Op::ArtifactDigestUnheadered => 1,
                    _ => artifact.len(),
                };
                let result = audit_artifact_digest(
                    "BFV full-bootstrap release audit test artifact bytes",
                    &artifact,
                    BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_BODY_MIN_BYTES,
                    max,
                    header,
                );
                if case.expected == "ok" {
                    result.unwrap();
                } else {
                    result.assert_err(case.expected);
                }
            }
            Op::SeparatorDigestSentinel => {
                panic!("separator digest fixture rows are consumed by manifest/signoff tests")
            }
        }
    }
}

bfv_logical_case!(#[test] sync full_bootstrap_placeholder_text_guard_rejects_separator_variants, "full_bootstrap_placeholder_text_guard_rejects_separator_variants", 2, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "666a30e938604fbfba975c947af6cb72e60c0a419eb8fed313ec6695e3dc133d", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture("full_bootstrap_placeholder_text_guard_rejects_separator_variants"); });
bfv_logical_case!(#[test] sync release_audit_reviewer_id_rejects_separator_spelled_short_placeholders, "release_audit_reviewer_id_rejects_separator_spelled_short_placeholders", 3, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a4a2b95a099d135f61ec37bbecce671b7f14ced7359f901be6e3470cae941a3d", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_reviewer_id_rejects_separator_spelled_short_placeholders", ); });
bfv_logical_case!(#[test] sync release_audit_reviewer_id_rejects_external_review_marker_token_separators, "release_audit_reviewer_id_rejects_external_review_marker_token_separators", 4, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "7411471e287121f008f27170f9a6fb49882683102deeb7a6dbab960a48efa935", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_reviewer_id_rejects_external_review_marker_token_separators", ); });
bfv_logical_case!(#[test] sync release_audit_external_review_marker_statements_reject_same_statement_duplicates, "release_audit_external_review_marker_statements_reject_same_statement_duplicates", 5, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "84164044f2acc68ea00a36ee61fa08a5d88629a207f2215d610d9e9fbd8ac1a4", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_external_review_marker_statements_reject_same_statement_duplicates", ); });
bfv_logical_case!(#[test] sync release_audit_external_review_marker_statements_reject_nonprintable_text, "release_audit_external_review_marker_statements_reject_nonprintable_text", 6, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4ef7373ca37b9b1355bcf7bd841c1a27752d6de07062f239e8bebaf7998c14d8", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_external_review_marker_statements_reject_nonprintable_text", ); });
bfv_logical_case!(#[test] sync release_audit_external_review_reviewer_labels_reject_case_drift, "release_audit_external_review_reviewer_labels_reject_case_drift", 7, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a4d241dbb0beadad903ec03427a425b444a1f4105c5a876e4aef8fc76a708dc4", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture("release_audit_external_review_reviewer_labels_reject_case_drift"); });
bfv_logical_case!(#[test] sync release_audit_external_review_reviewer_labels_reject_separator_aliases, "release_audit_external_review_reviewer_labels_reject_separator_aliases", 8, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "99f1fa56a009a89d971e34b9043838e70332d0a99338a9c960c77e52ae234d90", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_external_review_reviewer_labels_reject_separator_aliases", ); });
bfv_logical_case!(#[test] sync release_audit_field_index_rejects_separator_alias_label_drift, "release_audit_field_index_rejects_separator_alias_label_drift", 9, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c643ca83bb274a8fac3067803e996d26ae765c9875c530eb8affc3fd699ac9d4", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture("release_audit_field_index_rejects_separator_alias_label_drift"); });
bfv_logical_case!(#[test] sync sha256_chunks_with_optional_ascii_upper_body_matches_contiguous_hash, "sha256_chunks_with_optional_ascii_upper_body_matches_contiguous_hash", 10, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "850586c871167ac511cc6539bd1f46c05bee876ae7bddea614e7f7d7a87f3c0d", "4e739687d8dc5b3ba318cfab3d4a50531604456654179d99cc00081e2d07609d", 4 => { assert_eq!( sha256_chunks_with_optional_ascii_upper_body( &[b"prefix:"], b"native proof payload", false, &[b":suffix"], ), sha256(b"prefix:native proof payload:suffix") ); assert_eq!( sha256_chunks_with_optional_ascii_upper_body( &[b"prefix:"], b"native proof payload", true, &[b":suffix"], ), sha256(b"prefix:NATIVE PROOF PAYLOAD:suffix") ); assert_eq!( hash_chunks_with_optional_ascii_upper_body( &[b"prefix:"], b"audit body", false, &[b":suffix"], ), Hash::new(b"prefix:audit body:suffix") ); assert_eq!( hash_chunks_with_optional_ascii_upper_body( &[b"prefix:"], b"audit body", true, &[b":suffix"], ), Hash::new(b"prefix:AUDIT BODY:suffix") ); });
bfv_logical_case!(#[test] sync release_audit_placeholder_scan_prefilter_preserves_marker_detection, "release_audit_placeholder_scan_prefilter_preserves_marker_detection", 11, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "50b6340b94f1f80796827d9d97db5fb53e61b07760218a85febdd73ab7a26cd5", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_placeholder_scan_prefilter_preserves_marker_detection", ); });
bfv_logical_case!(#[test] sync release_audit_placeholder_artifact_digest_predicate_matches_known_shapes, "release_audit_placeholder_artifact_digest_predicate_matches_known_shapes", 12, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2651ba1c47421b811bb30e06ed7863627b549e820fb60b62ea3c8e102b04103d", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_placeholder_artifact_digest_predicate_matches_known_shapes", ); });
bfv_logical_case!(#[test] sync release_audit_external_artifact_digest_cache_preserves_inert_diagnostics, "release_audit_external_artifact_digest_cache_preserves_inert_diagnostics", 13, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c3a4efc50340db8fa1037606d26e54fc16d94aee01e397606af2069b651e5a05", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_external_artifact_digest_cache_preserves_inert_diagnostics", ); });
bfv_logical_case!(#[test] sync release_audit_external_artifact_pair_rejects_full_bootstrap_placeholder_digests, "release_audit_external_artifact_pair_rejects_full_bootstrap_placeholder_digests", 14, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "89b9c2103694a81a89f6a64de5c9e3adf5ddf68361292cad3ea195e0661a6873", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_external_artifact_pair_rejects_full_bootstrap_placeholder_digests", ); });
bfv_logical_case!(#[test] sync native_payload_inert_digest_predicate_matches_leading_whitespace_delayed_placeholder, "native_payload_inert_digest_predicate_matches_leading_whitespace_delayed_placeholder", 15, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "39b64bddecd8fbce94f915ea4c3d168dbb4b9d2324c78a1ed093caf698cf273b", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "native_payload_inert_digest_predicate_matches_leading_whitespace_delayed_placeholder", ); });
bfv_logical_case!(#[test] sync release_audit_key_evidence_rejects_separator_spelled_native_payload_digests, "release_audit_key_evidence_rejects_separator_spelled_native_payload_digests", 16, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5dfe3781163864b636c1eddd4bccea6b85c74a926c136651fd43d6ecaf4c9e2f", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let generated_circuit_body = native_generated_circuit_body(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let canonical_native_prover_payload = encode_native_prover_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let canonical_native_prover_payload_digest = sha256(&canonical_native_prover_payload); let mut key_evidence = BfvFullBootstrapReleaseAuditKeyEvidenceV1 { version: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_KEY_EVIDENCE_VERSION_V1, field_count: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_KEY_EVIDENCE_FIELD_COUNT_V1, key_role: ArtifactRole::ProverKey, key_digest: Hash::new(b"reviewed-release-audit-prover-key"), key_material_commitment: Hash::new(b"reviewed-release-audit-prover-key-material"), centered_scale_round_source_chain_digest: canonical_bfv_full_bootstrap_centered_scale_round_source_chain_digest_v1().unwrap(), native_payload_kind: BFV_FULL_BOOTSTRAP_NATIVE_PROVER_PAYLOAD_KIND_V1.to_owned(), native_payload_circuit_id: BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1.to_owned(), native_circuit_fingerprint: native_proof_circuit_fingerprint( BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, ) .unwrap(), native_payload_digest: canonical_native_prover_payload_digest, generated_circuit_body_digest: sha256(&generated_circuit_body), }; validate_audit_key_evidence( "BFV full-bootstrap release audit prover key", ArtifactRole::ProverKey, &key_evidence, ) .unwrap(); let decoded_generated_body: GeneratedCircuitBody = norito::decode_from_bytes(&generated_circuit_body).unwrap(); enum KeyEvidenceAlias { SourceChain, Fingerprint, NativePayload, GeneratedBody, SchemaPayload, ReleaseContract, } for (alias, expected) in [ ( KeyEvidenceAlias::SourceChain, "centered scale-round source-chain digest must be distinct from key digest", ), ( KeyEvidenceAlias::Fingerprint, "native circuit fingerprint must be distinct from key material commitment", ), ( KeyEvidenceAlias::NativePayload, "native payload digest must be distinct from key digest", ), ( KeyEvidenceAlias::GeneratedBody, "generated circuit body digest must be distinct from native payload digest", ), ( KeyEvidenceAlias::SchemaPayload, "native payload digest must be distinct from proof public-input schema payload digest", ), ( KeyEvidenceAlias::ReleaseContract, "generated circuit body digest must be distinct from release-prover contract digest", ), ] { let mut candidate = key_evidence.clone(); match alias { KeyEvidenceAlias::SourceChain => { candidate.centered_scale_round_source_chain_digest = candidate.key_digest } KeyEvidenceAlias::Fingerprint => { candidate.native_circuit_fingerprint = candidate.key_material_commitment } KeyEvidenceAlias::NativePayload => { candidate.native_payload_digest = candidate.key_digest.into() } KeyEvidenceAlias::GeneratedBody => { candidate.generated_circuit_body_digest = candidate.native_payload_digest } KeyEvidenceAlias::SchemaPayload => { candidate.native_payload_digest = decoded_generated_body .proof_public_input_schema_payload_digest .into() } KeyEvidenceAlias::ReleaseContract => { candidate.generated_circuit_body_digest = decoded_generated_body.release_prover_contract_digest.into() } } validate_audit_key_evidence( "BFV full-bootstrap release audit prover key", ArtifactRole::ProverKey, &candidate, ) .assert_err(expected); } for sentinel in [ b"t-o-d-o pending BFV full-bootstrap native proof key payload".as_slice(), b"f-a-k-e BFV full-bootstrap native proof key payload".as_slice(), b"s_t_u_b BFV full-bootstrap native proof key payload".as_slice(), b"m.o.c.k BFV full-bootstrap native proof key payload".as_slice(), ] { key_evidence.native_payload_digest = sha256(sentinel); validate_audit_key_evidence( "BFV full-bootstrap release audit prover key", ArtifactRole::ProverKey, &key_evidence, ) .assert_err("inert native payload digest"); } key_evidence.native_payload_digest = canonical_native_prover_payload_digest; for sentinel in [ b"p-l-a-c-e-h-o-l-d-e-r BFV full-bootstrap native proof key payload".as_slice(), b"t-o-d-o pending BFV full-bootstrap native proof key payload".as_slice(), b"f.i.x.t.u.r.e BFV full-bootstrap native proof key payload".as_slice(), ] { key_evidence.generated_circuit_body_digest = sha256(sentinel); validate_audit_key_evidence( "BFV full-bootstrap release audit prover key", ArtifactRole::ProverKey, &key_evidence, ) .assert_err("placeholder generated circuit body material"); } key_evidence.generated_circuit_body_digest = sha256_chunks_with_optional_ascii_upper_body( &[ b" \n\t", BFV_FULL_BOOTSTRAP_NATIVE_PAYLOAD_PLACEHOLDER_DIGEST_DELAY_PREFIXES[0], ], b"\x54\x4f\x44\x4f pending BFV full-bootstrap native proof key payload", false, &[], ); validate_audit_key_evidence( "BFV full-bootstrap release audit prover key", ArtifactRole::ProverKey, &key_evidence, ) .assert_err("placeholder generated circuit body material"); });
bfv_logical_case!(#[test] sync release_audit_archive_native_payload_hex_requires_canonical_label_and_value, "release_audit_archive_native_payload_hex_requires_canonical_label_and_value", 17, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "759507cefcb3ed865709cf61c20f885d2441fab63832ce159329958f0f473361", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { for (role, label, aliases, payload) in [ ( ArtifactRole::ProverKey, "native prover payload", BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_NATIVE_PROVER_PAYLOAD_HEX_LABEL_ALIASES, encode_native_prover_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(), ), ( ArtifactRole::VerifierKey, "native verifier payload", BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_NATIVE_VERIFIER_PAYLOAD_HEX_LABEL_ALIASES, encode_native_verifier_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(), ), ] { let canonical_label = aliases.first().copied().unwrap(); let payload_hex = hex::encode(&payload); let canonical_body = [canonical_label, b"=", payload_hex.as_bytes()].concat(); let canonical_fields = make_audit_field_index(&canonical_body); validate_audit_archive_contains_native_payload_hex( &canonical_fields, BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, role, ) .unwrap(); let uppercase_label = canonical_label.to_ascii_uppercase(); let uppercase_label_body = [uppercase_label.as_slice(), b"=", payload_hex.as_bytes()].concat(); let uppercase_label_fields = make_audit_field_index(&uppercase_label_body); validate_audit_archive_contains_native_payload_hex( &uppercase_label_fields, BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, role, ) .assert_err(label); let uppercase_payload_hex = payload_hex.to_ascii_uppercase(); let uppercase_value_body = [canonical_label, b"=", uppercase_payload_hex.as_bytes()].concat(); let uppercase_value_fields = make_audit_field_index(&uppercase_value_body); validate_audit_archive_contains_native_payload_hex( &uppercase_value_fields, BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, role, ) .assert_err(label); let raw_payload_body = [canonical_label, b"=", payload.as_slice()].concat(); let raw_payload_fields = make_audit_field_index(&raw_payload_body); validate_audit_archive_contains_native_payload_hex( &raw_payload_fields, BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, role, ) .assert_err(label); } });
bfv_logical_case!(#[test] sync release_audit_commitment_fields_reject_standalone_digest_tokens, "release_audit_commitment_fields_reject_standalone_digest_tokens", 18, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9490a79081fef518045b6ec164005609074cbca449ea93484dbc0158d1d6f847", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture("release_audit_commitment_fields_reject_standalone_digest_tokens"); });
bfv_logical_case!(#[test] sync release_audit_archive_generated_circuit_body_hex_requires_canonical_label_and_value, "release_audit_archive_generated_circuit_body_hex_requires_canonical_label_and_value", 19, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "435ba7a1c9aee75b15a7dd4390d18698f3efd6b5cabf712dfbcb1b434c2ca0b1", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_archive_generated_circuit_body_hex_requires_canonical_label_and_value", ); });
bfv_logical_case!(#[test] sync release_audit_archive_generated_circuit_body_length_requires_exact_decimal, "release_audit_archive_generated_circuit_body_length_requires_exact_decimal", 20, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "7e201706adba7fffd7108467994c78a3f0dc58c74c9c08b99cb2363a7c6b3051", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_archive_generated_circuit_body_length_requires_exact_decimal", ); });
bfv_logical_case!(#[test] sync release_audit_archive_governed_artifact_hex_requires_canonical_label_value_and_uniqueness, "release_audit_archive_governed_artifact_hex_requires_canonical_label_value_and_uniqueness", 21, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "04e94a2a372db363baaa43a3355b86485d32a0c6b706f15745c42b29008f3693", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_archive_governed_artifact_hex_requires_canonical_label_value_and_uniqueness", ); });
bfv_logical_case!(#[test] sync full_bootstrap_material_placeholder_digest_predicate_matches_separator_obfuscation, "full_bootstrap_material_placeholder_digest_predicate_matches_separator_obfuscation", 22, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f276817c12903c42e20928aa121a8e21575c3fa2d6b351b45983b30ecf63b47a", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "full_bootstrap_material_placeholder_digest_predicate_matches_separator_obfuscation", ); });
bfv_logical_case!(#[test] sync release_audit_generated_circuit_body_digest_matches_canonical_body, "release_audit_generated_circuit_body_digest_matches_canonical_body", 23, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "dee5b9db93cceaae31264a8c1e6b3008d23290f934ea1651238ad5417eafe13e", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture("release_audit_generated_circuit_body_digest_matches_canonical_body"); });
bfv_logical_case!(#[test] sync release_audit_native_payload_digest_rejects_placeholder_before_mismatch, "release_audit_native_payload_digest_rejects_placeholder_before_mismatch", 24, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "d39e5440ed1cd8f8e8d4772e978e43e03a7d9097c71e5d541810fdc7f3122c0e", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "release_audit_native_payload_digest_rejects_placeholder_before_mismatch", ); });
bfv_logical_case!(#[test] sync release_audit_manifest_validation_binds_canonical_generated_circuit_body_digest, "release_audit_manifest_validation_binds_canonical_generated_circuit_body_digest", 25, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e4eb639f3040afd9ad77c1e7728d69d08aeadedb45d53468d9cf3bf36998b3eb", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let reviewer_key_pair = crate::KeyPair::try_from_seed(vec![0xAC; 32], crate::Algorithm::Ed25519).unwrap(); let generated_circuit_body = native_generated_circuit_body(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let native_prover_payload = encode_native_prover_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let native_verifier_payload = encode_native_verifier_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let audit_report_body = b"reviewed BFV full-bootstrap release audit report body for v1 manifest binding"; let audit_archive_body = b"reviewed BFV full-bootstrap release audit archive body for v1 manifest binding"; let manifest = AuditManifest { version: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_MANIFEST_VERSION_V1, field_count: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_MANIFEST_FIELD_COUNT_V1, circuit_id: BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1.to_owned(), audit_scope: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_SCOPE_V1.to_owned(), verdict: BfvFullBootstrapReleaseAuditVerdictV1::ApprovedForRelease, package_version: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_PACKAGE_VERSION_V1, package_field_count: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_PACKAGE_FIELD_COUNT_V1, record_digest: Hash::new(b"reviewed bfv release audit manifest record digest v1"), release_audit_evidence_digest: Hash::new( b"reviewed bfv release audit manifest evidence digest v1", ), centered_scale_round_source_chain_digest: canonical_bfv_full_bootstrap_centered_scale_round_source_chain_digest_v1().unwrap(), artifact_bundle_digest: Hash::new( b"reviewed bfv release audit manifest artifact bundle digest v1", ), evaluator_artifact_set_digest: Hash::new( b"reviewed bfv release audit manifest evaluator artifact-set digest v1", ), proof_key_pair_commitment: Hash::new( b"reviewed bfv release audit manifest proof-key pair commitment v1", ), prover_key_digest: Hash::new(b"reviewed bfv release audit manifest prover-key digest v1"), verifier_key_digest: Hash::new( b"reviewed bfv release audit manifest verifier-key digest v1", ), prover_native_payload_digest: Hash::prehashed(sha256(&native_prover_payload)), verifier_native_payload_digest: Hash::prehashed(sha256(&native_verifier_payload)), native_circuit_fingerprint: native_proof_circuit_fingerprint( BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, ) .unwrap(), generated_circuit_body_digest: Hash::prehashed(sha256(&generated_circuit_body)), audit_report_digest: hash_pair( BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1, audit_report_body, ), audit_evidence_archive_digest: hash_pair( BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1, audit_archive_body, ), reviewer_id: "sora-zk-audit-wg-2026".to_owned(), reviewer_public_key: reviewer_key_pair.public_key().clone(), }; validate_audit_manifest(&manifest).unwrap(); audit_manifest_digest(&manifest).unwrap(); let decoded_generated_body: GeneratedCircuitBody = norito::decode_from_bytes(&generated_circuit_body).unwrap(); let mut aliased_verifier_native_payload_digest = manifest.clone(); aliased_verifier_native_payload_digest.verifier_native_payload_digest = aliased_verifier_native_payload_digest.prover_native_payload_digest; aliased_verifier_native_payload_digest.assert_audit_err( "verifier native payload digest must be distinct from prover native payload digest", ); let mut aliased_generated_body_digest = manifest.clone(); aliased_generated_body_digest.generated_circuit_body_digest = aliased_generated_body_digest.native_circuit_fingerprint; aliased_generated_body_digest.assert_audit_err( "generated circuit body digest must be distinct from native circuit fingerprint", ); let mut aliased_schema_payload_digest = manifest.clone(); aliased_schema_payload_digest.prover_native_payload_digest = decoded_generated_body.proof_public_input_schema_payload_digest; aliased_schema_payload_digest.assert_audit_err("prover native payload digest must be distinct from proof public-input schema payload digest"); let mut aliased_release_contract_digest = manifest.clone(); aliased_release_contract_digest.generated_circuit_body_digest = decoded_generated_body.release_prover_contract_digest; aliased_release_contract_digest.assert_audit_err( "generated circuit body digest must be distinct from release-prover contract digest", ); let mut stale_source_chain_manifest = manifest.clone(); stale_source_chain_manifest.centered_scale_round_source_chain_digest = Hash::new(b"stale-release-audit-manifest-centered-source-chain-digest"); stale_source_chain_manifest.assert_audit_err("centered scale-round source-chain digest"); let mut stale_generated_body_manifest = manifest.clone(); stale_generated_body_manifest.generated_circuit_body_digest = Hash::new(b"stale-release-audit-manifest-generated-circuit-body-digest"); stale_generated_body_manifest.assert_audit_err("generated circuit body digest mismatch"); let mut stale_native_payload_manifest = manifest.clone(); stale_native_payload_manifest.prover_native_payload_digest = Hash::new(b"stale-release-audit-manifest-native-prover-payload-digest"); stale_native_payload_manifest.assert_audit_err("prover native payload digest mismatch"); for case in release_audit_fixture_cases("separator_spelled_digest_sentinels") { let kind = release_audit_case_kind(&case); let sentinel = case.payload.as_slice(); let mut separator_spelled_manifest = manifest.clone(); let (_, header, _) = kind.digest_metadata(); let digest = hash_pair(header, sentinel); match kind { ReleaseAuditArtifactKind::Report => { separator_spelled_manifest.audit_report_digest = digest; } ReleaseAuditArtifactKind::Archive => { separator_spelled_manifest.audit_evidence_archive_digest = digest; } } validate_audit_manifest(&separator_spelled_manifest) .assert_err("placeholder audit artifact"); audit_manifest_digest(&separator_spelled_manifest).assert_err("placeholder audit artifact"); validate_bfv_full_bootstrap_release_audit_manifest_trusted_reviewer_v1( &separator_spelled_manifest, "sora-zk-audit-wg-2026", reviewer_key_pair.public_key(), ) .assert_err("placeholder audit artifact"); } });
bfv_logical_case!(#[test] sync release_audit_signoff_payload_validation_binds_canonical_generated_circuit_body_digest, "release_audit_signoff_payload_validation_binds_canonical_generated_circuit_body_digest", 26, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a66d4b740959b4a3e63e6c7b869168db6f0e006ebb2daef70cf3786ede697473", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let reviewer_key_pair = crate::KeyPair::try_from_seed(vec![0xAD; 32], crate::Algorithm::Ed25519).unwrap(); let generated_circuit_body = native_generated_circuit_body(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let native_prover_payload = encode_native_prover_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let native_verifier_payload = encode_native_verifier_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let audit_report_body = b"reviewed BFV full-bootstrap release audit report body for v1 signoff binding"; let audit_archive_body = b"reviewed BFV full-bootstrap release audit archive body for v1 signoff binding"; let payload = BfvFullBootstrapReleaseAuditSignoffPayloadV1 { version: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_SIGNOFF_PAYLOAD_VERSION_V1, field_count: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_SIGNOFF_PAYLOAD_FIELD_COUNT_V1, circuit_id: BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1.to_owned(), release_audit_evidence_digest: Hash::new( b"reviewed bfv release audit signoff evidence digest v1", ), centered_scale_round_source_chain_digest: canonical_bfv_full_bootstrap_centered_scale_round_source_chain_digest_v1().unwrap(), artifact_bundle_digest: Hash::new( b"reviewed bfv release audit signoff artifact bundle digest v1", ), evaluator_artifact_set_digest: Hash::new( b"reviewed bfv release audit signoff evaluator artifact-set digest v1", ), proof_key_pair_commitment: Hash::new( b"reviewed bfv release audit signoff proof-key pair commitment v1", ), prover_key_digest: Hash::new(b"reviewed bfv release audit signoff prover-key digest v1"), verifier_key_digest: Hash::new( b"reviewed bfv release audit signoff verifier-key digest v1", ), prover_native_payload_digest: Hash::prehashed(sha256(&native_prover_payload)), verifier_native_payload_digest: Hash::prehashed(sha256(&native_verifier_payload)), native_circuit_fingerprint: native_proof_circuit_fingerprint( BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, ) .unwrap(), generated_circuit_body_digest: Hash::prehashed(sha256(&generated_circuit_body)), audit_report_digest: hash_pair( BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1, audit_report_body, ), audit_evidence_archive_digest: hash_pair( BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1, audit_archive_body, ), reviewer_id: "sora-zk-audit-wg-2026".to_owned(), reviewer_public_key: reviewer_key_pair.public_key().clone(), }; validate_audit_signoff_payload(&payload).unwrap(); let decoded_generated_body: GeneratedCircuitBody = norito::decode_from_bytes(&generated_circuit_body).unwrap(); let mut aliased_verifier_native_payload_digest = payload.clone(); aliased_verifier_native_payload_digest.verifier_native_payload_digest = aliased_verifier_native_payload_digest.prover_native_payload_digest; assert_signed_audit_payload_rejected( aliased_verifier_native_payload_digest, &reviewer_key_pair, "verifier native payload digest must be distinct from prover native payload digest", ); let mut aliased_generated_body_digest = payload.clone(); aliased_generated_body_digest.generated_circuit_body_digest = aliased_generated_body_digest.native_circuit_fingerprint; validate_audit_signoff_payload(&aliased_generated_body_digest).assert_err( "generated circuit body digest must be distinct from native circuit fingerprint", ); let mut aliased_schema_payload_digest = payload.clone(); aliased_schema_payload_digest.verifier_native_payload_digest = decoded_generated_body.proof_public_input_schema_payload_digest; validate_audit_signoff_payload(&aliased_schema_payload_digest).assert_err("verifier native payload digest must be distinct from proof public-input schema payload digest"); let mut aliased_release_contract_digest = payload.clone(); aliased_release_contract_digest.generated_circuit_body_digest = decoded_generated_body.release_prover_contract_digest; validate_audit_signoff_payload(&aliased_release_contract_digest).assert_err( "generated circuit body digest must be distinct from release-prover contract digest", ); let mut stale_source_chain_payload = payload.clone(); stale_source_chain_payload.centered_scale_round_source_chain_digest = Hash::new(b"stale-release-audit-signoff-centered-source-chain-digest"); assert_signed_audit_payload_rejected( stale_source_chain_payload, &reviewer_key_pair, "centered scale-round source-chain digest", ); let mut stale_generated_body_payload = payload.clone(); stale_generated_body_payload.generated_circuit_body_digest = Hash::new(b"stale-release-audit-signoff-generated-circuit-body-digest"); assert_signed_audit_payload_rejected( stale_generated_body_payload, &reviewer_key_pair, "generated circuit body digest mismatch", ); let mut stale_native_payload_digest_payload = payload.clone(); stale_native_payload_digest_payload.verifier_native_payload_digest = Hash::new(b"stale-release-audit-signoff-native-verifier-payload-digest"); assert_signed_audit_payload_rejected( stale_native_payload_digest_payload, &reviewer_key_pair, "verifier native payload digest mismatch", ); for case in release_audit_fixture_cases("separator_spelled_digest_sentinels") { let kind = release_audit_case_kind(&case); let sentinel = case.payload.as_slice(); let mut separator_spelled_payload = payload.clone(); let (_, header, _) = kind.digest_metadata(); let digest = hash_pair(header, sentinel); match kind { ReleaseAuditArtifactKind::Report => { separator_spelled_payload.audit_report_digest = digest; } ReleaseAuditArtifactKind::Archive => { separator_spelled_payload.audit_evidence_archive_digest = digest; } } let separator_spelled_signoff = assert_signed_audit_payload_rejected( separator_spelled_payload, &reviewer_key_pair, "placeholder audit artifact", ); validate_bfv_full_bootstrap_release_audit_signoff_trusted_reviewer_v1( &separator_spelled_signoff, "sora-zk-audit-wg-2026", reviewer_key_pair.public_key(), ) .assert_err("placeholder audit artifact"); } let mut placeholder_generated_body_payload = payload; placeholder_generated_body_payload.generated_circuit_body_digest = Hash::new(b"placeholder BFV full-bootstrap native proof key payload"); validate_audit_signoff_payload(&placeholder_generated_body_payload).assert_err("placeholder"); });
bfv_logical_case!(#[test] sync release_audit_signoff_rejects_malformed_ed25519_signature_before_backend, "release_audit_signoff_rejects_malformed_ed25519_signature_before_backend", 27, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "469f1f63ecc301563220f64c56f6dd634407f12e5d80900ca9e0f4ced66de5e6", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { const NONCANONICAL_R: [u8; 32] = [ 0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f, ]; let reviewer_key_pair = crate::KeyPair::try_from_seed(vec![0xB4; 32], crate::Algorithm::Ed25519).unwrap(); let generated_circuit_body = native_generated_circuit_body(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let native_prover_payload = encode_native_prover_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let native_verifier_payload = encode_native_verifier_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let payload = BfvFullBootstrapReleaseAuditSignoffPayloadV1 { version: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_SIGNOFF_PAYLOAD_VERSION_V1, field_count: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_SIGNOFF_PAYLOAD_FIELD_COUNT_V1, circuit_id: BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1.to_owned(), release_audit_evidence_digest: Hash::new( b"malformed signature R release audit evidence digest", ), centered_scale_round_source_chain_digest: canonical_bfv_full_bootstrap_centered_scale_round_source_chain_digest_v1().unwrap(), artifact_bundle_digest: Hash::new(b"malformed signature R artifact bundle digest"), evaluator_artifact_set_digest: Hash::new( b"malformed signature R evaluator artifact set digest", ), proof_key_pair_commitment: Hash::new(b"malformed signature R proof key pair commitment"), prover_key_digest: Hash::new(b"malformed signature R prover key digest"), verifier_key_digest: Hash::new(b"malformed signature R verifier key digest"), prover_native_payload_digest: Hash::prehashed(sha256(&native_prover_payload)), verifier_native_payload_digest: Hash::prehashed(sha256(&native_verifier_payload)), native_circuit_fingerprint: native_proof_circuit_fingerprint( BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, ) .unwrap(), generated_circuit_body_digest: Hash::prehashed(sha256(&generated_circuit_body)), audit_report_digest: hash_pair( BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1, b"malformed signature R release audit report", ), audit_evidence_archive_digest: hash_pair( BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1, b"malformed signature R release audit archive", ), reviewer_id: "sora-zk-audit-wg-2026".to_owned(), reviewer_public_key: reviewer_key_pair.public_key().clone(), }; let signature = SignatureOf::try_new(reviewer_key_pair.private_key(), &payload).unwrap(); let signoff = AuditSignoff { version: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_SIGNOFF_VERSION_V1, field_count: BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_SIGNOFF_FIELD_COUNT_V1, payload, signature, }; validate_audit_signoff(&signoff).unwrap(); let mut small_order_r = [0_u8; 32]; small_order_r[0] = 1; let mut small_order_signature = signoff.signature.payload().to_vec(); small_order_signature[..small_order_r.len()].copy_from_slice(&small_order_r); let mut noncanonical_signature = signoff.signature.payload().to_vec(); noncanonical_signature[..NONCANONICAL_R.len()].copy_from_slice(&NONCANONICAL_R); for (_label, signature_payload) in [ ("all-zero", vec![0_u8; 64]), ("short", vec![0x42_u8; 32]), ("small-order", small_order_signature), ("noncanonical", noncanonical_signature), ] { let mut malformed = signoff.clone(); malformed.signature = SignatureOf::from_signature(crate::Signature::from_bytes(&signature_payload)); validate_audit_signoff(&malformed).assert_err("failed admission"); } });
fn bounded_noise_packed_params() -> BfvParameters {
    test_params(8, 17_u64 * (1_u64 << 40), 17, 12)
}
fn rns_exact_params() -> BfvParameters {
    test_params(2, 55, 5, 4)
}
fn rns_exact_chain() -> BfvRnsModulusChain {
    test_rns_chain(vec![73, 89, 97])
}
fn rns_poly_from_coefficients(
    chain: &BfvRnsModulusChain,
    coefficients: &[u128],
) -> BfvRnsPolynomial {
    test_rns_poly(
        chain
            .moduli
            .iter()
            .map(|&modulus| {
                coefficients
                    .iter()
                    .map(|&coefficient| u64::try_from(coefficient % u128::from(modulus)).unwrap())
                    .collect()
            })
            .collect(),
    )
}
#[derive(Clone, Copy)]
enum DeterministicBfvMode {
    Exact,
    Bounded,
}
impl DeterministicBfvMode {
    fn label(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Bounded => "bounded",
        }
    }
    fn keygen_domain(self) -> &'static [u8] {
        match self {
            Self::Exact => KEYGEN_DOMAIN,
            Self::Bounded => BOUNDED_NOISE_KEYGEN_DOMAIN,
        }
    }
    fn encryption_domain(self) -> &'static [u8] {
        match self {
            Self::Exact => BFV_ENCRYPT_SEED_DERIVATION_DOMAIN,
            Self::Bounded => BFV_BOUNDED_NOISE_ENCRYPT_SEED_DERIVATION_DOMAIN,
        }
    }
    fn key_switch_domain(self) -> &'static [u8] {
        match self {
            Self::Exact => b"bfv-key-switch-zero-a-regression",
            Self::Bounded => b"bfv-bounded-key-switch-zero-a-regression",
        }
    }
    fn keypair_from_seed(
        self,
        params: &BfvParameters,
        seed: &[u8],
    ) -> Result<(BfvSecretKey, BfvPublicKey), BfvError> {
        match self {
            Self::Exact => {
                keygen_from_seed(params, seed).map(|(secret, public, _)| (secret, public))
            }
            Self::Bounded => keygen_bounded_noise_from_seed(params, seed),
        }
    }
    fn key_switch_entries_from_seed(
        self,
        params: &BfvParameters,
        source_secret: &[u64],
        target_secret: &[u64],
        seed: &[u8],
    ) -> Result<Vec<BfvRelinearizationKeyEntry>, BfvError> {
        let mut rng = derive_rng(self.key_switch_domain(), seed);
        match self {
            Self::Exact => {
                key_switch_entries_from_rng(params, source_secret, target_secret, &mut rng)
            }
            Self::Bounded => key_switch_entries_bounded_noise_from_rng(
                params,
                source_secret,
                target_secret,
                &mut rng,
            ),
        }
    }
    fn encrypt_from_seed(
        self,
        params: &BfvParameters,
        public_key: &BfvPublicKey,
        plaintext: &[u64],
        seed: &[u8],
    ) -> Result<BfvCiphertext, BfvError> {
        match self {
            Self::Exact => encrypt_from_seed(params, public_key, plaintext, seed),
            Self::Bounded => encrypt_bounded_noise_from_seed(params, public_key, plaintext, seed),
        }
    }
    fn galois_key_from_seed(
        self,
        params: &BfvParameters,
        secret_key: &BfvSecretKey,
        automorphism_power: u32,
        seed: &[u8],
    ) -> Result<BfvGaloisKey, BfvError> {
        match self {
            Self::Exact => galois_key_from_seed(params, secret_key, automorphism_power, seed),
            Self::Bounded => {
                galois_key_bounded_noise_from_seed(params, secret_key, automorphism_power, seed)
            }
        }
    }
    fn rotation_key_from_seed(
        self,
        params: &BfvParameters,
        public_key: &BfvPublicKey,
        rotation_steps: u32,
        seed: &[u8],
    ) -> Result<BfvRotationKey, BfvError> {
        match self {
            Self::Exact => rotation_key_from_seed(params, public_key, rotation_steps, seed),
            Self::Bounded => {
                rotation_key_bounded_noise_from_seed(params, public_key, rotation_steps, seed)
            }
        }
    }
    fn bootstrap_key_from_seed(
        self,
        params: &BfvParameters,
        public_key: &BfvPublicKey,
        key_id: &str,
        max_refresh_rounds: u16,
        seed: &[u8],
    ) -> Result<BfvBootstrapKey, BfvError> {
        match self {
            Self::Exact => {
                exact_bootstrap_key_from_seed(params, public_key, key_id, max_refresh_rounds, seed)
            }
            Self::Bounded => bounded_bootstrap_key_from_seed(
                params,
                public_key,
                key_id,
                max_refresh_rounds,
                seed,
            ),
        }
    }
    fn fresh_bound(self, params: &BfvParameters) -> Result<u128, BfvError> {
        match self {
            Self::Exact => exact_fresh_bound(params),
            Self::Bounded => bfv_fresh_bounded_noise_ciphertext_bound(params),
        }
    }
    fn validate_bootstrap_capacity(
        self,
        params: &BfvParameters,
        rounds: u16,
        context: &str,
    ) -> Result<(), BfvError> {
        match self {
            Self::Exact => {
                validate_bfv_seeded_bootstrap_refresh_round_capacity(params, rounds, context)
            }
            Self::Bounded => {
                validate_bounded_bootstrap_refresh_round_capacity(params, rounds, context)
            }
        }
    }
    fn validate_bootstrap_transcript(
        self,
        params: &BfvParameters,
        public_key: &BfvPublicKey,
        bootstrap_key: &BfvBootstrapKey,
        seed: &[u8],
    ) -> Result<(), BfvError> {
        match self {
            Self::Exact => {
                validate_exact_bootstrap_transcript(params, public_key, bootstrap_key, seed)
            }
            Self::Bounded => {
                validate_bounded_bootstrap_transcript(params, public_key, bootstrap_key, seed)
            }
        }
    }
    fn bootstrap_round(
        self,
        params: &BfvParameters,
        bootstrap_key: &BfvBootstrapKey,
        ciphertext: &BfvCiphertext,
        round: u16,
    ) -> Result<BfvCiphertext, BfvError> {
        match self {
            Self::Exact => bootstrap_ciphertext_round(params, bootstrap_key, ciphertext, round),
            Self::Bounded => {
                bootstrap_ciphertext_bounded_noise_round(params, bootstrap_key, ciphertext, round)
            }
        }
    }
    fn bootstrap_statement_digest(
        self,
        params: &BfvParameters,
        public_key: &BfvPublicKey,
        bootstrap_key: &BfvBootstrapKey,
    ) -> Result<Hash, BfvError> {
        match self {
            Self::Exact => exact_bootstrap_statement_digest(params, public_key, bootstrap_key),
            Self::Bounded => bounded_bootstrap_statement_digest(params, public_key, bootstrap_key),
        }
    }
    fn validate_refresh_transcripts(
        self,
        bundle: &BfvEvaluationKeyBundle,
        params: &BfvParameters,
        public_key: &BfvPublicKey,
        rotations: &[BfvRotationKeyTranscriptSeed<'_>],
        bootstrap: Option<BfvBootstrapKeyTranscriptSeed<'_>>,
    ) -> Result<(), BfvError> {
        match self {
            Self::Exact => {
                bundle.validate_refresh_transcripts(params, public_key, rotations, bootstrap)
            }
            Self::Bounded => bundle.validate_bounded_noise_refresh_transcripts(
                params, public_key, rotations, bootstrap,
            ),
        }
    }
    fn refresh_transcript_digest(
        self,
        bundle: &BfvEvaluationKeyBundle,
        params: &BfvParameters,
        public_key: &BfvPublicKey,
        rotations: &[BfvRotationKeyTranscriptSeed<'_>],
        bootstrap: Option<BfvBootstrapKeyTranscriptSeed<'_>>,
    ) -> Result<Hash, BfvError> {
        match self {
            Self::Exact => {
                bundle.refresh_transcript_digest(params, public_key, rotations, bootstrap)
            }
            Self::Bounded => bundle
                .bounded_noise_refresh_transcript_digest(params, public_key, rotations, bootstrap),
        }
    }
    fn bootstrap_transcript_statement_digest(
        self,
        bundle: &BfvEvaluationKeyBundle,
        params: &BfvParameters,
        public_key: &BfvPublicKey,
        rotations: &[BfvRotationKeyTranscriptSeed<'_>],
        bootstrap: Option<BfvBootstrapKeyTranscriptSeed<'_>>,
    ) -> Result<Option<Hash>, BfvError> {
        match self {
            Self::Exact => bundle.bootstrap_key_zero_refresh_proof_statement_digest_for_transcript(
                params, public_key, rotations, bootstrap,
            ),
            Self::Bounded => bundle
                .bounded_noise_bootstrap_key_zero_refresh_proof_statement_digest_for_transcript(
                    params, public_key, rotations, bootstrap,
                ),
        }
    }
    fn refresh_transcript_domain(self) -> &'static [u8] {
        match self {
            Self::Exact => BFV_REFRESH_TRANSCRIPT_DIGEST_DOMAIN,
            Self::Bounded => BFV_BOUNDED_NOISE_REFRESH_TRANSCRIPT_DIGEST_DOMAIN,
        }
    }
    fn bootstrap_transcript_statement_domain(self) -> &'static [u8] {
        match self {
            Self::Exact => BFV_BOOTSTRAP_KEY_TRANSCRIPT_ZERO_REFRESH_PROOF_STATEMENT_DOMAIN,
            Self::Bounded => {
                BFV_BOUNDED_NOISE_BOOTSTRAP_KEY_TRANSCRIPT_ZERO_REFRESH_PROOF_STATEMENT_DOMAIN
            }
        }
    }
    fn decrypt(
        self,
        params: &BfvParameters,
        secret_key: &BfvSecretKey,
        ciphertext: &BfvCiphertext,
    ) -> Result<Vec<u64>, BfvError> {
        match self {
            Self::Exact => decrypt(params, secret_key, ciphertext),
            Self::Bounded => decrypt_bounded_noise(params, secret_key, ciphertext),
        }
    }
}
bfv_logical_case!(#[test] sync deterministic_bfv_keygen_resamples_inert_secret_candidates, "deterministic_bfv_keygen_resamples_inert_secret_candidates", 28, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "15544f036398cb77c89aa4cb1f4873d5b8f16fd2b50e85b6b68f1d8f2c049dce", "9c1a5ba1ec289aab24d9d5d88337fea989eb397eeaee219e31a2100eec1ef443", 1 => { let seed = b"bfv-rns-key-switch-chain-preflight-keygen"; let exact_params = rns_exact_params(); let bounded_params = test_params(2, 60, 5, 4); validate_bounded_encryption_capacity(&bounded_params).unwrap(); for (mode, params) in [ (DeterministicBfvMode::Exact, &exact_params), (DeterministicBfvMode::Bounded, &bounded_params), ] { let (secret_key, _) = mode.keypair_from_seed(params, seed).unwrap(); assert!(secret_key.s.iter().any(|&coefficient| coefficient != 0)); } });
bfv_logical_case!(#[test] sync deterministic_bfv_noise_samplers_resample_inert_candidates, "deterministic_bfv_noise_samplers_resample_inert_candidates", 29, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e6588bb48aa52723c83d68e2dffed40de6232055157b28b39cc879096f44dd35", "84656f58c9ad5b2ba6c9eb3faab72f63d01f5c286de26fe36cb6d3a1a687460e", 2 => { let exact_params = rns_exact_params(); let bounded_params = test_params(2, 60, 5, 4); validate_bounded_encryption_capacity(&bounded_params).unwrap(); for (mode, params, domain, seed_prefix) in [ ( DeterministicBfvMode::Exact, &exact_params, b"bfv-exact-zero-error-sampler-regression".as_slice(), "bfv-exact-zero-error-candidate", ), ( DeterministicBfvMode::Bounded, &bounded_params, b"bfv-bounded-zero-noise-sampler-regression".as_slice(), "bfv-bounded-zero-noise-candidate", ), ] { let mut case = None; for candidate in 0_u32..10_000 { let seed = format!("{seed_prefix}-{candidate}"); let mut raw_rng = derive_rng(domain, seed.as_bytes()); let raw_noise = match mode { DeterministicBfvMode::Exact => sample_error_poly(params, &mut raw_rng), DeterministicBfvMode::Bounded => sample_bounded_noise_poly(params, &mut raw_rng), }; if raw_noise.iter().any(|&coefficient| coefficient != 0) { continue; } let mut resampling_rng = derive_rng(domain, seed.as_bytes()); let nonzero_noise = match mode { DeterministicBfvMode::Exact => { sample_nonzero_error_poly(params, &mut resampling_rng) } DeterministicBfvMode::Bounded => { sample_nonzero_bounded_noise_poly(params, &mut resampling_rng) } }; case = Some((raw_noise, nonzero_noise)); break; } let (raw_noise, nonzero_noise) = case.unwrap(); assert!(raw_noise.iter().all(|&coefficient| coefficient == 0)); assert!(nonzero_noise.iter().any(|&coefficient| coefficient != 0)); } });
fn all_zero_public_key_a_candidate(
    mode: DeterministicBfvMode,
    params: &BfvParameters,
    seed: &[u8],
) -> Option<BfvPublicKey> {
    let mut rng = derive_rng(mode.keygen_domain(), seed);
    let secret = sample_nonzero_secret_poly(params, &mut rng);
    let a = sample_uniform_poly(params, &mut rng);
    if a.iter().any(|&coefficient| coefficient != 0) {
        return None;
    }
    let e = match mode {
        DeterministicBfvMode::Exact => sample_error_poly(params, &mut rng),
        DeterministicBfvMode::Bounded => sample_bounded_noise_poly(params, &mut rng),
    };
    let as_product = poly_mul_mod(params, &a, &secret);
    let b = poly_sub_mod(params, &poly_neg_mod(params, &as_product), &e);
    Some(BfvPublicKey { b, a })
}
bfv_logical_case!(#[test] sync deterministic_bfv_keygen_resamples_inert_public_key_a_components, "deterministic_bfv_keygen_resamples_inert_public_key_a_components", 30, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2fec8ca6cff8ebd44b5a7867c5dbbdd284a83908db1da1574bf8980772e495b9", "73b23f2caa3f57fbd07372f4422a64dfeed9b810ae3e80381049f72e4e4a980b", 4 => { let exact_params = rns_exact_params(); let bounded_params = test_params(2, 60, 5, 4); validate_bounded_encryption_capacity(&bounded_params).unwrap(); for (mode, params) in [ (DeterministicBfvMode::Exact, &exact_params), (DeterministicBfvMode::Bounded, &bounded_params), ] { let mut case = None; for candidate in 0_u32..200_000 { let seed = format!("bfv-{}-all-zero-public-a-{candidate}", mode.label()).into_bytes(); let Some(old_public_key) = all_zero_public_key_a_candidate(mode, params, &seed) else { continue; }; let (_, public_key) = mode.keypair_from_seed(params, &seed).unwrap(); case = Some((old_public_key, public_key)); break; } let (old_public_key, public_key) = case.unwrap(); assert!(old_public_key.a.iter().all(|&coefficient| coefficient == 0)); assert!(public_key.a.iter().any(|&coefficient| coefficient != 0)); assert!(public_key.b.iter().any(|&coefficient| coefficient != 0)); assert_ne!(public_key, old_public_key); } });
bfv_logical_case!(#[test] sync bounded_bfv_seed_domains_are_separate_from_exact_modes, "bounded_bfv_seed_domains_are_separate_from_exact_modes", 31, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "282f87f5a8ef836ddf3a166f007273c5221052030431a972a67ee7cc96a81a3a", "f6791d31adf5adca281cdcf563aba89f286d51aff77078cbae93cc7be3398fb5", 10 => { let params = bounded_noise_packed_params(); params.validate().unwrap(); validate_bfv_seeded_encryption_residual_capacity(&params).unwrap(); validate_bounded_encryption_capacity(&params).unwrap(); let seed = b"bfv-exact-bounded-domain-separation"; let (exact_secret_key, exact_public_key, exact_relinearization_key) = keygen_from_seed(&params, seed).unwrap(); let (bounded_secret_key, bounded_public_key, bounded_relinearization_key) = keygen_bounded_noise_with_relinearization_from_seed(&params, seed).unwrap(); assert_eq!( keygen_bounded_noise_with_relinearization_from_seed(&params, seed).unwrap(), ( Clone::clone(&(bounded_secret_key)), Clone::clone(&(bounded_public_key)), Clone::clone(&(bounded_relinearization_key)) ) ); assert_ne!(exact_public_key.a, bounded_public_key.a); assert_ne!( exact_relinearization_key.entries[0].a, bounded_relinearization_key.entries[0].a ); let exact_mask = { let mut rng = derive_rng(BFV_ENCRYPT_SEED_DERIVATION_DOMAIN, seed); sample_nonzero_small_poly(&params, &mut rng) }; let bounded_mask = { let mut rng = derive_rng(BFV_BOUNDED_NOISE_ENCRYPT_SEED_DERIVATION_DOMAIN, seed); sample_nonzero_small_poly(&params, &mut rng) }; assert_ne!(exact_mask, bounded_mask); let plaintext = [3, 5, 8, 13, 0, 1, 1, 2]; let exact_ciphertext = encrypt_from_seed(&params, &exact_public_key, &plaintext, seed).unwrap(); let exact_ciphertext_repeat = encrypt_from_seed(&params, &exact_public_key, &plaintext, seed).unwrap(); assert_eq!(exact_ciphertext_repeat, exact_ciphertext); let bounded_ciphertext = encrypt_bounded_noise_from_seed(&params, &bounded_public_key, &plaintext, seed).unwrap(); let bounded_ciphertext_repeat = encrypt_bounded_noise_from_seed(&params, &bounded_public_key, &plaintext, seed).unwrap(); assert_eq!(bounded_ciphertext_repeat, bounded_ciphertext); assert_eq!( decrypt(&params, &exact_secret_key, &exact_ciphertext).unwrap(), plaintext, ); assert_eq!( decrypt_bounded_noise(&params, &bounded_secret_key, &bounded_ciphertext).unwrap(), plaintext, ); let automorphism_power = 3; let exact_galois_key = galois_key_from_seed(&params, &exact_secret_key, automorphism_power, seed).unwrap(); let bounded_galois_key = galois_key_bounded_noise_from_seed(&params, &exact_secret_key, automorphism_power, seed) .unwrap(); let bounded_galois_key_repeat = galois_key_bounded_noise_from_seed(&params, &exact_secret_key, automorphism_power, seed) .unwrap(); assert_eq!(bounded_galois_key_repeat, bounded_galois_key); assert_ne!( exact_galois_key.entries[0].a, bounded_galois_key.entries[0].a ); validate_key_switch_entry_residuals( &params, &exact_secret_key.s, &apply_galois_automorphism_poly(&params, &exact_secret_key.s, automorphism_power).unwrap(), &exact_galois_key.entries, "domain-separated exact Galois key", ) .unwrap(); validate_bounded_noise_galois_key_secret_consistency( &params, &exact_secret_key, &bounded_galois_key, ) .unwrap(); });
bfv_logical_case!(#[test] sync bounded_bootstrap_refresh_round_seed_domain_is_separate_from_exact_mode, "bounded_bootstrap_refresh_round_seed_domain_is_separate_from_exact_mode", 32, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "789ed4bb5355091342902c3b660006136bec993a66ed724484ecd7b98cee6d17", "92deb2d9ccfb1e5d09d11e0ffe0aa11c83b71617b5118ad19d4fedba273bc72f", 3 => { let params = bounded_noise_packed_params(); params.validate().unwrap(); validate_bfv_seeded_bootstrap_refresh_round_capacity( &params, 2, "exact bootstrap domain-separation test", ) .unwrap(); validate_bounded_bootstrap_refresh_round_capacity( &params, 2, "bounded bootstrap domain-separation test", ) .unwrap(); let key_id = "bfv-bootstrap-round-domain-separation"; let seed = b"bfv-bootstrap-round-domain-separation-seed"; let exact_round_seed = bootstrap_refresh_round_seed( BFV_BOOTSTRAP_REFRESH_ROUND_SEED_DERIVATION_DOMAIN, key_id, 2, seed, 0, ); let bounded_round_seed = bootstrap_refresh_round_seed( BFV_BOUNDED_NOISE_BOOTSTRAP_REFRESH_ROUND_SEED_DERIVATION_DOMAIN, key_id, 2, seed, 0, ); let exact_round_seed_transcript: [u8; Hash::LENGTH] = hash_quint( BFV_BOOTSTRAP_REFRESH_ROUND_SEED_DERIVATION_DOMAIN, key_id.as_bytes(), &2_u16.to_le_bytes(), seed, &0_u16.to_le_bytes(), ) .into(); let bounded_round_seed_transcript: [u8; Hash::LENGTH] = hash_quint( BFV_BOUNDED_NOISE_BOOTSTRAP_REFRESH_ROUND_SEED_DERIVATION_DOMAIN, key_id.as_bytes(), &2_u16.to_le_bytes(), seed, &0_u16.to_le_bytes(), ) .into(); let exact_rotation_seed_transcript: [u8; Hash::LENGTH] = hash_pair(BFV_ENCRYPT_SEED_DERIVATION_DOMAIN, seed).into(); let bounded_rotation_seed_transcript: [u8; Hash::LENGTH] = hash_pair(BFV_BOUNDED_NOISE_ENCRYPT_SEED_DERIVATION_DOMAIN, seed).into(); exact_round_seed.assert_digest_eq(exact_round_seed_transcript); bounded_round_seed.assert_digest_eq(bounded_round_seed_transcript); exact_round_seed.assert_digest_ne(bounded_round_seed); exact_round_seed.assert_digest_ne(exact_rotation_seed_transcript); bounded_round_seed.assert_digest_ne(bounded_rotation_seed_transcript); let (_exact_secret_key, exact_public_key, _) = keygen_from_seed(&params, b"bfv-bootstrap-round-domain-exact-keygen").unwrap(); let (_bounded_secret_key, bounded_public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-bootstrap-round-domain-bounded-keygen") .unwrap(); let exact_key = exact_bootstrap_key_from_seed(&params, &exact_public_key, key_id, 2, seed).unwrap(); let bounded_key = bounded_bootstrap_key_from_seed(&params, &bounded_public_key, key_id, 2, seed).unwrap(); let bounded_key_repeat = bounded_bootstrap_key_from_seed(&params, &bounded_public_key, key_id, 2, seed).unwrap(); assert_eq!(bounded_key_repeat, bounded_key); let exact_key_for_bounded_public_key = exact_bootstrap_key_from_seed(&params, &bounded_public_key, key_id, 2, seed).unwrap(); exact_key_for_bounded_public_key .public_key_digest .assert_digest_eq(bounded_key.public_key_digest); assert_ne!(exact_key.round_refreshes[0], bounded_key.round_refreshes[0]); for (round_index, (exact_refresh, bounded_refresh)) in exact_key_for_bounded_public_key .round_refreshes .iter() .zip(&bounded_key.round_refreshes) .enumerate() { assert_ne!( exact_refresh, bounded_refresh, "bootstrap refresh round {round_index} must retain mode separation", ); } validate_exact_bootstrap_transcript(&params, &exact_public_key, &exact_key, seed).unwrap(); validate_bounded_bootstrap_transcript(&params, &bounded_public_key, &bounded_key, seed) .unwrap(); validate_exact_bootstrap_transcript( &params, &bounded_public_key, &exact_key_for_bounded_public_key, seed, ) .unwrap(); assert_errors_contain!( "deterministic encrypted-zero transcript"; validate_exact_bootstrap_transcript( &params, &bounded_public_key, &bounded_key, seed, ), validate_bounded_bootstrap_transcript( &params, &bounded_public_key, &exact_key_for_bounded_public_key, seed, ), ); });
fn all_zero_key_switch_a_candidate(
    mode: DeterministicBfvMode,
    params: &BfvParameters,
    source_secret: &[u64],
    target_secret: &[u64],
    seed: &[u8],
) -> Option<BfvRelinearizationKeyEntry> {
    let mut rng = derive_rng(mode.key_switch_domain(), seed);
    let key_a = sample_uniform_poly(params, &mut rng);
    if key_a.iter().any(|&coefficient| coefficient != 0) {
        return None;
    }
    let key_e = match mode {
        DeterministicBfvMode::Exact => sample_error_poly(params, &mut rng),
        DeterministicBfvMode::Bounded => sample_bounded_noise_poly(params, &mut rng),
    };
    let key_b = poly_add_mod(
        params,
        &poly_sub_mod(
            params,
            &poly_neg_mod(params, &poly_mul_mod(params, &key_a, source_secret)),
            &key_e,
        ),
        target_secret,
    );
    Some(test_relinearization_entry(key_b, key_a))
}
bfv_logical_case!(#[test] sync deterministic_key_switch_generation_resamples_inert_public_a_components, "deterministic_key_switch_generation_resamples_inert_public_a_components", 33, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4fd54e9bdbcdcf06875bc8d470e246b3d0b824a9be32ac6b4f2f76a78126ac1f", "f68ee96111056d8d01d11476dabddeb2a3d496c6e8583b6d43c4e48b2f185e4c", 4 => { let params = rns_exact_params(); let source_secret = vec![1, params.ciphertext_modulus - 1]; let target_secret = vec![2, 1]; for mode in [DeterministicBfvMode::Exact, DeterministicBfvMode::Bounded] { let mut case = None; for candidate in 0_u32..200_000 { let seed = format!("bfv-{}-key-switch-zero-a-{candidate}", mode.label()).into_bytes(); let Some(old_entry) = all_zero_key_switch_a_candidate( mode, &params, &source_secret, &target_secret, &seed, ) else { continue; }; let entries = mode .key_switch_entries_from_seed(&params, &source_secret, &target_secret, &seed) .unwrap(); case = Some((old_entry, entries)); break; } let (old_entry, entries) = case.unwrap(); let entry = &entries[0]; assert!(old_entry.a.iter().all(|&coefficient| coefficient == 0)); assert!(entry.a.iter().any(|&coefficient| coefficient != 0)); assert!(entry.b.iter().any(|&coefficient| coefficient != 0)); assert_ne!(entry, &old_entry); match mode { DeterministicBfvMode::Exact => validate_key_switch_entry_residuals( &params, &source_secret, &target_secret, &entries, "exact resampled key-switch entries", ), DeterministicBfvMode::Bounded => validate_bounded_noise_key_switch_entry_residuals( &params, &source_secret, &target_secret, &entries, "bounded resampled key-switch entries", ), } .unwrap(); } });
fn all_zero_ephemeral_ciphertext_candidate(
    mode: DeterministicBfvMode,
    params: &BfvParameters,
    plaintext: &[u64],
    seed: &[u8],
) -> Option<BfvCiphertext> {
    let mut rng = derive_rng(mode.encryption_domain(), seed);
    let u = sample_small_poly(params, &mut rng);
    if u.iter().any(|&coefficient| coefficient != 0) {
        return None;
    }
    let (e1, e2, encoded) = match mode {
        DeterministicBfvMode::Exact => (
            sample_error_poly(params, &mut rng),
            sample_error_poly(params, &mut rng),
            encode_plaintext(params, plaintext),
        ),
        DeterministicBfvMode::Bounded => (
            sample_bounded_noise_poly(params, &mut rng),
            sample_bounded_noise_poly(params, &mut rng),
            encode_rounded_plaintext(params, plaintext).unwrap(),
        ),
    };
    Some(test_ciphertext(poly_add_mod(params, &e1, &encoded), e2))
}
bfv_logical_case!(#[test] sync deterministic_bfv_encryption_resamples_inert_ephemeral_masks, "deterministic_bfv_encryption_resamples_inert_ephemeral_masks", 34, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8f956e1be938145caa99f570c6cd8f0f7c69f2ae06940a4c4afa661a44bd9cea", "2c79dee5bf6ee553419d5ad05fb5f38c00f3e6feee19c208431dbc2bb540681d", 4 => { let exact_params = rns_exact_params(); let bounded_params = test_params(2, 4_294_967_295, 5, 4); validate_bounded_encryption_capacity(&bounded_params).unwrap(); for (mode, params, plaintext, keygen_seed) in [ ( DeterministicBfvMode::Exact, &exact_params, [1, 4], b"bfv-exact-nonzero-u-keygen".as_slice(), ), ( DeterministicBfvMode::Bounded, &bounded_params, [2, 3], b"bfv-bounded-nonzero-u-keygen".as_slice(), ), ] { let (secret_key, public_key) = mode.keypair_from_seed(params, keygen_seed).unwrap(); let mut case = None; for candidate in 0_u16..4096 { let seed = format!("bfv-{}-all-zero-u-{candidate}", mode.label()).into_bytes(); let Some(old_ciphertext) = all_zero_ephemeral_ciphertext_candidate(mode, params, &plaintext, &seed) else { continue; }; let ciphertext = mode .encrypt_from_seed(params, &public_key, &plaintext, &seed) .unwrap(); if ciphertext != old_ciphertext { case = Some((seed, old_ciphertext, ciphertext)); break; } } let (seed, old_ciphertext, ciphertext) = case.unwrap(); let mut rng = derive_rng(mode.encryption_domain(), &seed); assert!( sample_small_poly(params, &mut rng) .iter() .all(|&coefficient| coefficient == 0) ); assert!( sample_nonzero_small_poly(params, &mut rng) .iter() .any(|&coefficient| coefficient != 0) ); assert_ne!(ciphertext, old_ciphertext); let decrypted = mode.decrypt(params, &secret_key, &ciphertext).unwrap(); assert_eq!(&decrypted[..plaintext.len()], plaintext.as_slice()); } });
struct EvaluationKeyAdversarialMaterial {
    params: BfvParameters,
    secret_key: BfvSecretKey,
    public_key: BfvPublicKey,
    relinearization_key: BfvRelinearizationKey,
    rotation_key: BfvRotationKey,
    galois_key: BfvGaloisKey,
    zero_refresh: BfvCiphertext,
}
fn adversarial_key_material() -> EvaluationKeyAdversarialMaterial {
    let params = params();
    let (secret_key, public_key, relinearization_key) =
        keygen_from_seed(&params, b"bfv-eval-key-adversarial-keygen").unwrap();
    let rotation_key =
        rotation_key_from_seed(&params, &public_key, 1, b"bfv-eval-key-rotation").unwrap();
    let galois_key = galois_key_from_seed(&params, &secret_key, 3, b"bfv-eval-key-galois").unwrap();
    let zero_refresh =
        encrypt_from_seed(&params, &public_key, &[0], b"bfv-eval-key-zero-refresh").unwrap();
    EvaluationKeyAdversarialMaterial {
        params,
        secret_key,
        public_key,
        relinearization_key,
        rotation_key,
        galois_key,
        zero_refresh,
    }
}
fn bundle_with_bootstrap(
    relinearization_key: BfvRelinearizationKey,
    bootstrap_key: BfvBootstrapKey,
) -> BfvEvaluationKeyBundle {
    test_bootstrap_bundle(relinearization_key, bootstrap_key)
}
fn refresh_transcript_fixture(
    material: &EvaluationKeyAdversarialMaterial,
) -> (
    BfvEvaluationKeyBundle,
    [BfvRotationKeyTranscriptSeed<'static>; 1],
    Option<BfvBootstrapKeyTranscriptSeed<'static>>,
) {
    const BOOTSTRAP_SEED: &[u8] = b"bfv-bundle-refresh-transcript-bootstrap";
    let bootstrap_key = exact_bootstrap_key_from_seed(
        &material.params,
        &material.public_key,
        "bootstrap-refresh-key",
        2,
        BOOTSTRAP_SEED,
    )
    .unwrap();
    (
        test_evaluation_key_bundle(
            material.relinearization_key.clone(),
            vec![material.rotation_key.clone()],
            vec![material.galois_key.clone()],
            Some(bootstrap_key),
        ),
        [test_rotation_transcript(
            material.rotation_key.rotation_steps,
            b"bfv-eval-key-rotation",
        )],
        Some(test_bootstrap_transcript(
            "bootstrap-refresh-key",
            2,
            BOOTSTRAP_SEED,
        )),
    )
}
struct RefreshTranscriptHarness<'a> {
    bundle: &'a BfvEvaluationKeyBundle,
    params: &'a BfvParameters,
    public_key: &'a BfvPublicKey,
    rotation_transcripts: &'a [BfvRotationKeyTranscriptSeed<'a>],
    bootstrap_transcript: Option<BfvBootstrapKeyTranscriptSeed<'a>>,
}
impl<'a> RefreshTranscriptHarness<'a> {
    fn new(
        bundle: &'a BfvEvaluationKeyBundle,
        params: &'a BfvParameters,
        public_key: &'a BfvPublicKey,
        rotation_transcripts: &'a [BfvRotationKeyTranscriptSeed<'a>],
        bootstrap_transcript: Option<BfvBootstrapKeyTranscriptSeed<'a>>,
    ) -> Self {
        Self {
            bundle,
            params,
            public_key,
            rotation_transcripts,
            bootstrap_transcript,
        }
    }
    #[track_caller]
    fn rotation_err(
        &self,
        rotation_transcripts: &[BfvRotationKeyTranscriptSeed<'_>],
        expected: &str,
    ) {
        self.exact_err(rotation_transcripts, self.bootstrap_transcript, expected);
    }
    #[track_caller]
    fn bootstrap_err(
        &self,
        bootstrap_transcript: Option<BfvBootstrapKeyTranscriptSeed<'_>>,
        expected: &str,
    ) {
        self.exact_err(self.rotation_transcripts, bootstrap_transcript, expected);
    }
    #[track_caller]
    fn exact_err(
        &self,
        rotation_transcripts: &[BfvRotationKeyTranscriptSeed<'_>],
        bootstrap_transcript: Option<BfvBootstrapKeyTranscriptSeed<'_>>,
        expected: &str,
    ) {
        self.bundle
            .validate_refresh_transcripts(
                self.params,
                self.public_key,
                rotation_transcripts,
                bootstrap_transcript,
            )
            .assert_err(expected);
    }
    #[track_caller]
    fn bounded_err(
        &self,
        rotation_transcripts: &[BfvRotationKeyTranscriptSeed<'_>],
        bootstrap_transcript: Option<BfvBootstrapKeyTranscriptSeed<'_>>,
        expected: &str,
    ) {
        self.bundle
            .validate_bounded_noise_refresh_transcripts(
                self.params,
                self.public_key,
                rotation_transcripts,
                bootstrap_transcript,
            )
            .assert_err(expected);
    }
    #[track_caller]
    fn all_modes_err(
        &self,
        rotation_transcripts: &[BfvRotationKeyTranscriptSeed<'_>],
        bootstrap_transcript: Option<BfvBootstrapKeyTranscriptSeed<'_>>,
        expected: &str,
    ) {
        self.exact_err(rotation_transcripts, bootstrap_transcript, expected);
        self.bundle
            .refresh_transcript_digest(
                self.params,
                self.public_key,
                rotation_transcripts,
                bootstrap_transcript,
            )
            .assert_err(expected);
        self.bounded_err(rotation_transcripts, bootstrap_transcript, expected);
        self.bundle
            .bounded_noise_refresh_transcript_digest(
                self.params,
                self.public_key,
                rotation_transcripts,
                bootstrap_transcript,
            )
            .assert_err(expected);
    }
}
#[derive(Clone, Copy)]
struct RefreshTranscriptBindingCase<'a> {
    mode: DeterministicBfvMode,
    bundle: &'a BfvEvaluationKeyBundle,
    params: &'a BfvParameters,
    public_key: &'a BfvPublicKey,
    rotations: &'a [BfvRotationKeyTranscriptSeed<'a>],
    bootstrap: BfvBootstrapKeyTranscriptSeed<'a>,
}
#[track_caller]
fn assert_refresh_transcript_binding(case: RefreshTranscriptBindingCase<'_>) -> Hash {
    let bootstrap = Some(case.bootstrap);
    case.mode
        .validate_refresh_transcripts(
            case.bundle,
            case.params,
            case.public_key,
            case.rotations,
            bootstrap,
        )
        .unwrap();
    let transcript_digest = case
        .mode
        .refresh_transcript_digest(
            case.bundle,
            case.params,
            case.public_key,
            case.rotations,
            bootstrap,
        )
        .unwrap();
    let transcript_material = BfvRefreshTranscriptDigestMaterial {
        version: BFV_REFRESH_TRANSCRIPT_DIGEST_MATERIAL_VERSION_V1,
        field_count: BFV_REFRESH_TRANSCRIPT_DIGEST_MATERIAL_FIELD_COUNT_V1,
        params: *case.params,
        public_key: case.public_key.clone(),
        evaluation_key_digest: case.bundle.digest(case.params).unwrap(),
        rotation_transcripts: case
            .rotations
            .iter()
            .map(|rotation| BfvRotationKeyTranscriptDigestMaterial {
                rotation_steps: rotation.rotation_steps,
                seed: rotation.seed.to_vec(),
            })
            .collect(),
        bootstrap_transcript: Some(BootstrapTranscriptMaterial {
            key_id: case.bootstrap.key_id.to_owned(),
            max_refresh_rounds: case.bootstrap.max_refresh_rounds,
            seed: case.bootstrap.seed.to_vec(),
        }),
    };
    let transcript_bytes = norito::to_bytes(&transcript_material).unwrap();
    transcript_digest.assert_digest_eq(Hash::new(
        [case.mode.refresh_transcript_domain(), &transcript_bytes].concat(),
    ));
    let other_mode = match case.mode {
        DeterministicBfvMode::Exact => DeterministicBfvMode::Bounded,
        DeterministicBfvMode::Bounded => DeterministicBfvMode::Exact,
    };
    transcript_digest.assert_digest_ne(Hash::new(
        [other_mode.refresh_transcript_domain(), &transcript_bytes].concat(),
    ));
    let statement_digest = case
        .mode
        .bootstrap_transcript_statement_digest(
            case.bundle,
            case.params,
            case.public_key,
            case.rotations,
            bootstrap,
        )
        .unwrap()
        .unwrap();
    statement_digest.assert_digest_eq(
        case.mode
            .bootstrap_transcript_statement_digest(
                case.bundle,
                case.params,
                case.public_key,
                case.rotations,
                bootstrap,
            )
            .unwrap()
            .unwrap(),
    );
    let bootstrap_key = case.bundle.bootstrap_key.as_ref().unwrap();
    let (bootstrap_round_count, zero_refresh_digest, bootstrap_round_digests) =
        bootstrap_key_refresh_digest_summary_v1(bootstrap_key).unwrap();
    assert_eq!(bootstrap_round_count, case.bootstrap.max_refresh_rounds);
    assert_eq!(
        bootstrap_round_digests.len(),
        usize::from(bootstrap_round_count)
    );
    let statement_material = BootstrapProofStatement {
        version: BFV_BOOTSTRAP_KEY_TRANSCRIPT_PROOF_STATEMENT_MATERIAL_VERSION_V1,
        field_count: BFV_BOOTSTRAP_KEY_TRANSCRIPT_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1,
        params: *case.params,
        public_key: case.public_key.clone(),
        evaluation_key_digest: case.bundle.digest(case.params).unwrap(),
        refresh_transcript_digest: transcript_digest,
        bootstrap_transcript: BootstrapTranscriptMaterial {
            key_id: case.bootstrap.key_id.to_owned(),
            max_refresh_rounds: case.bootstrap.max_refresh_rounds,
            seed: case.bootstrap.seed.to_vec(),
        },
        bootstrap_round_count,
        zero_refresh_digest,
        bootstrap_round_digests,
        bootstrap_key: bootstrap_key.clone(),
    };
    let statement_bytes = norito::to_bytes(&statement_material).unwrap();
    statement_digest.assert_digest_eq(hash_pair(
        case.mode.bootstrap_transcript_statement_domain(),
        &statement_bytes,
    ));
    statement_digest.assert_digest_ne(hash_pair(
        other_mode.bootstrap_transcript_statement_domain(),
        &statement_bytes,
    ));
    statement_digest.assert_digest_ne(
        case.mode
            .bootstrap_statement_digest(case.params, case.public_key, bootstrap_key)
            .unwrap(),
    );
    let mut drifted_bundle = case.bundle.clone();
    drifted_bundle.galois_keys.clear();
    statement_digest.assert_digest_ne(
        case.mode
            .bootstrap_transcript_statement_digest(
                &drifted_bundle,
                case.params,
                case.public_key,
                case.rotations,
                bootstrap,
            )
            .unwrap()
            .unwrap(),
    );
    statement_digest
}
trait AssertEvaluationKeyBundleError {
    fn assert_validation_err(&self, params: &BfvParameters, expected: &str, context: &str);
}
impl AssertEvaluationKeyBundleError for BfvEvaluationKeyBundle {
    #[track_caller]
    fn assert_validation_err(&self, params: &BfvParameters, expected: &str, context: &str) {
        let err = self.validate(params).expect_err(context);
        assert!(
            err.to_string().contains(expected),
            "expected `{expected}` in `{err}`"
        );
    }
}
fn bootstrap_key_with_rounds(
    key_id: &str,
    max_refresh_rounds: u16,
    zero_refresh: &BfvCiphertext,
    round_refreshes: Vec<BfvCiphertext>,
) -> BfvBootstrapKey {
    BfvBootstrapKey {
        mode: BfvBootstrapKeyMode::RefreshOnlyV1,
        key_id: key_id.to_owned(),
        max_refresh_rounds,
        public_key_digest: None,
        zero_refresh: zero_refresh.clone(),
        round_refreshes,
        full_bootstrap_material: None,
    }
}
fn bootstrap_key_without_material(
    params: &BfvParameters,
    public_key: &BfvPublicKey,
    key_id: &str,
) -> BfvBootstrapKey {
    BfvBootstrapKey {
        mode: BfvBootstrapKeyMode::FullBootstrapV1,
        key_id: key_id.to_owned(),
        max_refresh_rounds: 0,
        public_key_digest: Some(bfv_public_key_digest(params, public_key).unwrap()),
        zero_refresh: test_ciphertext(Vec::new(), Vec::new()),
        round_refreshes: Vec::new(),
        full_bootstrap_material: None,
    }
}
fn sample_bootstrap_material(params: &BfvParameters) -> CircuitMaterial {
    let artifacts = sample_bootstrap_artifacts(params);
    sample_material_for_artifacts(params, &artifacts)
}
fn sample_material_for_artifacts(
    params: &BfvParameters,
    artifacts: &ArtifactBundle,
) -> CircuitMaterial {
    let max_bootstrap_depth = 1;
    let prover_key_material_commitment = artifact_key_commitment(
        params,
        max_bootstrap_depth,
        ArtifactRole::ProverKey,
        &artifacts.prover_key,
    )
    .unwrap();
    let verifier_key_material_commitment = artifact_key_commitment(
        params,
        max_bootstrap_depth,
        ArtifactRole::VerifierKey,
        &artifacts.verifier_key,
    )
    .unwrap();
    let proof_key_pair_commitment = proof_key_pair_commitment_from_artifacts(
        params,
        max_bootstrap_depth,
        &artifacts.prover_key,
        &artifacts.verifier_key,
    )
    .unwrap();
    CircuitMaterial {
        circuit_id: BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1.to_owned(),
        parameter_digest: registered_parameter_digest(params).unwrap(),
        rns_modulus_chain_digest: registered_rns_chain_digest(params).unwrap(),
        key_switch_decomposition_chain_digest: registered_key_switch_chain_digest(params).unwrap(),
        centered_scale_round_source_chain_digest: registered_source_chain_digest(params).unwrap(),
        coefficient_to_slot_key_digest: Hash::new(&artifacts.coefficient_to_slot_key),
        slot_to_coefficient_key_digest: Hash::new(&artifacts.slot_to_coefficient_key),
        blind_rotation_key_digest: Hash::new(&artifacts.blind_rotation_key),
        sample_extraction_key_digest: Hash::new(&artifacts.sample_extraction_key),
        accumulator_digest: Hash::new(&artifacts.accumulator),
        proof_public_input_schema_digest: Hash::new(&artifacts.proof_public_input_schema),
        arithmetic_air_constraint_system_artifact_digest: Hash::new(
            &artifacts.arithmetic_air_constraint_system,
        ),
        proof_key_pair_commitment,
        prover_key_digest: Hash::new(&artifacts.prover_key),
        prover_key_material_commitment,
        verifier_key_digest: Hash::new(&artifacts.verifier_key),
        verifier_key_material_commitment,
        max_bootstrap_depth,
    }
}
fn sample_external_review_release_audit_package_and_digest(
    params: &BfvParameters,
    material: &CircuitMaterial,
    artifacts: &ArtifactBundle,
    reviewer_id: &str,
    reviewer_private_key: &PrivateKey,
) -> BfvFullBootstrapReleaseAuditPackageBuildV1 {
    let (generated_report_bytes, generated_archive_bytes) =
        audit_report_and_archive_bytes_for_artifacts(params, material, artifacts).unwrap();
    let generated_report_body = generated_report_bytes
        .strip_prefix(BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1)
        .unwrap();
    let generated_archive_body = generated_archive_bytes
        .strip_prefix(BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1)
        .unwrap();
    let report_suffix = generated_report_body
        .strip_prefix(b"machine-generated BFV full-bootstrap release audit report inventory v1")
        .unwrap();
    let archive_suffix = generated_archive_body
        .strip_prefix(b"machine-generated BFV full-bootstrap release evidence archive inventory v1")
        .unwrap();
    let report_marker = format!(
        "external-review-approved: reviewer-id={reviewer_id} independent BFV full-bootstrap release audit report v1"
    );
    let report_body = [report_marker.as_bytes(), report_suffix].concat();
    let archive_marker = format!(
        "external-review-evidence-archive: reviewer-id={reviewer_id} independent BFV full-bootstrap prover verifier evidence v1"
    );
    let archive_body = [archive_marker.as_bytes(), archive_suffix].concat();
    let report_bytes = make_audit_report(&report_body).unwrap();
    let archive_bytes = make_audit_archive(&archive_body).unwrap();
    build_bfv_full_bootstrap_release_audit_package_v1(
        params,
        material,
        artifacts,
        &report_bytes,
        &archive_bytes,
        reviewer_id,
        reviewer_private_key,
    )
    .unwrap()
}
#[track_caller]
#[inline(never)]
#[expect(
    clippy::too_many_arguments,
    reason = "test helper binds one package fixture across every byte-level production admission path"
)]
fn assert_machine_generated_package_bytes_rejected_by_production_admission(
    params: &BfvParameters,
    material: &CircuitMaterial,
    artifacts: &ArtifactBundle,
    artifact_bundle_bytes: &[u8],
    package_bytes: &[u8],
    package_digest: Hash,
    reviewer_id: &str,
    reviewer_public_key: &PublicKey,
) {
    let assertions = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("bfv-release-audit-machine-generated-byte-rejection".to_owned())
            .stack_size(32 * 1024 * 1024)
            .spawn_scoped(scope, || {
                assert_errors_contain!(
                    "machine-generated";
                    admit_audit_package(
                        params,
                        material,
                        artifacts,
                        &decode_audit_package_bytes(package_bytes)
                            .unwrap(),
                        package_digest,
                        reviewer_id,
                        reviewer_public_key,
                    ),
                    validate_package_bytes_for_artifacts(
                        params,
                        material,
                        artifacts,
                        package_bytes,
                        reviewer_id,
                        reviewer_public_key,
                    ),
                    admit_audit_package_bytes(
                        params,
                        material,
                        artifact_bundle_bytes,
                        package_bytes,
                        package_digest,
                        reviewer_id,
                        reviewer_public_key,
                    ),
                    validate_pinned_package_bytes(
                        params,
                        material,
                        artifact_bundle_bytes,
                        package_bytes,
                        reviewer_id,
                        reviewer_public_key,
                    ),
                );
            })
            .unwrap()
            .join()
    });
    if let Err(payload) = assertions {
        std::panic::resume_unwind(payload);
    }
}
bfv_logical_case!(#[test] sync release_audit_machine_generated_package_bytes_rejected_by_raw_byte_production_admission, "release_audit_machine_generated_package_bytes_rejected_by_raw_byte_production_admission", 35, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "d6aa7e575ecbda896e445c30cbc583f19d6cd580fcc7d0b0083fdb24e3ee69f2", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let artifacts = sample_bootstrap_artifacts(&params); let material = sample_material_for_artifacts(&params, &artifacts); let reviewer_key_pair = crate::KeyPair::try_from_seed(vec![0xA7; 32], crate::Algorithm::Ed25519).unwrap(); let reviewer_id = RELEASE_AUDIT_REVIEWER_ID; let (generated_report_bytes, generated_archive_bytes) = audit_report_and_archive_bytes_for_artifacts(&params, &material, &artifacts).unwrap(); let package = build_audit_package( &params, &material, &artifacts, &generated_report_bytes, &generated_archive_bytes, reviewer_id, reviewer_key_pair.private_key(), ) .unwrap(); let package_digest = audit_package_digest(&package).unwrap(); admit_audit_package( &params, &material, &artifacts, &package, package_digest, reviewer_id, reviewer_key_pair.public_key(), ) .assert_err("machine-generated"); let artifact_bundle_bytes = norito::to_bytes(&artifacts).unwrap(); let package_bytes = norito::to_bytes(&package).unwrap(); assert_machine_generated_package_bytes_rejected_by_production_admission( &params, &material, &artifacts, &artifact_bundle_bytes, &package_bytes, package_digest, reviewer_id, reviewer_key_pair.public_key(), ); });
bfv_logical_case!(#[test] sync release_audit_external_review_package_digest_pins_reviewed_bytes, "release_audit_external_review_package_digest_pins_reviewed_bytes", 36, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "881ddaacca234478c76bea4c31efce8d27117d046da902ec3f521f3ff2fb39c1", "276a161fa0b1bc42e017b5c5d37dcb100fc05fa357ef600a26e120c3469850f8", 15 => { let params = ram_lfe_bfv_parameters_v1(); let artifacts = sample_bootstrap_artifacts(&params); let material = sample_material_for_artifacts(&params, &artifacts); let reviewer_key_pair = crate::KeyPair::try_from_seed(vec![0xA7; 32], crate::Algorithm::Ed25519).unwrap(); let reviewer_id = RELEASE_AUDIT_REVIEWER_ID; let audit = ReleaseAuditFixture::new(&params, &material, &artifacts, &reviewer_key_pair); let built = sample_external_review_release_audit_package_and_digest( &params, &material, &artifacts, reviewer_id, reviewer_key_pair.private_key(), ); let package = built.package; let digests = built.digests; digests.artifact_bundle_digest.assert_digest_eq( bfv_full_bootstrap_circuit_artifact_bundle_digest(&params, &material, &artifacts).unwrap(), ); assert_eq!( digests.evidence_digest, bfv_full_bootstrap_release_audit_evidence_digest_v1(&package.record.evidence).unwrap() ); assert_eq!( digests.signoff_digest, bfv_full_bootstrap_release_audit_signoff_digest_v1(&package.record.signoff).unwrap() ); digests .record_digest .assert_digest_eq(package.record_digest); digests .manifest_digest .assert_digest_eq(package.manifest_digest); digests .package_digest .assert_digest_eq(audit_package_digest(&package).unwrap()); let typed_digests = admit_audit_package( &params, &material, &artifacts, &package, digests.package_digest, reviewer_id, reviewer_key_pair.public_key(), ) .unwrap(); assert_eq!(typed_digests, digests); let artifact_bundle_bytes = norito::to_bytes(&artifacts).unwrap(); let package_bytes = norito::to_bytes(&package).unwrap(); let record_bytes = norito::to_bytes(&package.record).unwrap(); let manifest_bytes = norito::to_bytes(&package.manifest).unwrap(); let signoff_bytes = norito::to_bytes(&package.record.signoff).unwrap(); let evidence_bytes = norito::to_bytes(&package.record.evidence).unwrap(); let admitted = admit_audit_package_bytes( &params, &material, &artifact_bundle_bytes, &package_bytes, digests.package_digest, reviewer_id, reviewer_key_pair.public_key(), ) .unwrap(); assert_eq!(admitted.artifacts, artifacts); assert_eq!(admitted.package, package); assert_eq!(admitted.digests, digests); assert_eq!( validate_pinned_package_bytes( &params, &material, &artifact_bundle_bytes, &package_bytes, reviewer_id, reviewer_key_pair.public_key(), ) .unwrap(), (artifacts.clone(), package.clone(), digests.package_digest) ); let byte_harness = ReleaseAuditByteHarness { audit: &audit, package: &package, artifact_bundle_bytes: &artifact_bundle_bytes, package_bytes: &package_bytes, record_bytes: &record_bytes, manifest_bytes: &manifest_bytes, signoff_bytes: &signoff_bytes, package_digest: digests.package_digest, }; assert_eq!( validate_audit_evidence_bytes(&params, &material, &artifact_bundle_bytes, &evidence_bytes,) .unwrap(), (artifacts.clone(), package.record.evidence.clone()) ); assert_eq!( validate_pinned_record_bytes( &params, &material, &artifact_bundle_bytes, &record_bytes, reviewer_id, reviewer_key_pair.public_key(), ) .unwrap(), (artifacts.clone(), package.record.clone()) ); assert_eq!( validate_pinned_manifest_bytes( &params, &material, &artifact_bundle_bytes, &manifest_bytes, &record_bytes, reviewer_id, reviewer_key_pair.public_key(), ) .unwrap(), ( artifacts.clone(), package.manifest.clone(), package.record.clone(), ) ); assert_eq!( validate_audit_signoff_bytes_for_bundle_bytes_trusted_reviewer( &params, &material, &artifact_bundle_bytes, &signoff_bytes, reviewer_id, reviewer_key_pair.public_key(), ) .unwrap(), ( artifacts.clone(), package.record.evidence.clone(), package.record.signoff.clone(), ) ); let (_, _, rebuilt_package) = bfv_full_bootstrap_release_audit_package_for_record_and_manifest_bytes_v1( &record_bytes, &manifest_bytes, &package.audit_report_bytes, &package.audit_evidence_archive_bytes, ) .unwrap(); assert_eq!(rebuilt_package, package); let (_, _, externally_reviewed_package) = bfv_full_bootstrap_release_audit_external_review_package_for_record_and_manifest_bytes_v1( &record_bytes, &manifest_bytes, &package.audit_report_bytes, &package.audit_evidence_archive_bytes, ) .unwrap(); assert_eq!(externally_reviewed_package, package); let compressed_bundle_bytes = norito::to_compressed_bytes(&artifacts, Some(norito::CompressionConfig::default())) .unwrap(); assert_ne!(compressed_bundle_bytes, artifact_bundle_bytes); byte_harness.assert_artifact_bundle_rejected(&compressed_bundle_bytes, "canonical v1 bytes"); let compressed_package_bytes = norito::to_compressed_bytes(&package, Some(norito::CompressionConfig::default())).unwrap(); assert_ne!(compressed_package_bytes, package_bytes); byte_harness.assert_package_rejected(&compressed_package_bytes, "canonical v1 bytes"); let compressed_evidence_bytes = norito::to_compressed_bytes( &package.record.evidence, Some(norito::CompressionConfig::default()), ) .unwrap(); byte_harness.assert_evidence_rejected( &artifact_bundle_bytes, &compressed_evidence_bytes, "canonical v1 bytes", "canonical v1 bytes", ); let compressed_record_bytes = norito::to_compressed_bytes(&package.record, Some(norito::CompressionConfig::default())) .unwrap(); byte_harness.assert_record_rejected(&compressed_record_bytes, "canonical v1 bytes"); let compressed_signoff_bytes = norito::to_compressed_bytes( &package.record.signoff, Some(norito::CompressionConfig::default()), ) .unwrap(); byte_harness.assert_signoff_rejected(&compressed_signoff_bytes, "canonical v1 bytes"); let compressed_manifest_bytes = norito::to_compressed_bytes( &package.manifest, Some(norito::CompressionConfig::default()), ) .unwrap(); byte_harness.assert_manifest_rejected(&compressed_manifest_bytes, "canonical v1 bytes"); let mut stale_record_digest = package.clone(); stale_record_digest.record_digest = Hash::new(b"stale external-review package record digest"); byte_harness.assert_package_rejected( &norito::to_bytes(&stale_record_digest).unwrap(), "record digest mismatch", ); let mut stale_manifest_digest = package.clone(); stale_manifest_digest.manifest_digest = Hash::new(b"stale external-review package manifest digest"); byte_harness.assert_package_rejected( &norito::to_bytes(&stale_manifest_digest).unwrap(), "manifest digest mismatch", ); let mut tampered_report_package = package.clone(); tampered_report_package .audit_report_bytes .extend_from_slice(b"; post-signature report byte tamper"); byte_harness.assert_package_rejected( &norito::to_bytes(&tampered_report_package).unwrap(), "release audit report bytes digest mismatch", ); let mut tampered_archive_package = package.clone(); tampered_archive_package .audit_evidence_archive_bytes .extend_from_slice(b"; post-signature archive byte tamper"); byte_harness.assert_package_rejected( &norito::to_bytes(&tampered_archive_package).unwrap(), "release audit evidence archive bytes digest mismatch", ); admit_audit_package( &params, &material, &artifacts, &package, Hash::new(b"stale external-review package digest"), reviewer_id, reviewer_key_pair.public_key(), ) .assert_err("package digest mismatch"); admit_audit_package_bytes( &params, &material, &artifact_bundle_bytes, &package_bytes, Hash::new(b"stale external-review raw package digest"), reviewer_id, reviewer_key_pair.public_key(), ) .assert_err("package digest mismatch"); for (alias_digest, expected) in [ (package.record_digest, "distinct from package record digest"), ( package.manifest_digest, "distinct from package manifest digest", ), ( package.record.signoff.payload.prover_native_payload_digest, "signed prover native payload digest", ), ( package .record .signoff .payload .verifier_native_payload_digest, "signed verifier native payload digest", ), ] { admit_audit_package( &params, &material, &artifacts, &package, alias_digest, reviewer_id, reviewer_key_pair.public_key(), ) .assert_err(expected); admit_audit_package_bytes( &params, &material, &artifact_bundle_bytes, &package_bytes, alias_digest, reviewer_id, reviewer_key_pair.public_key(), ) .assert_err(expected); } admit_audit_package_bytes( &params, &material, &artifact_bundle_bytes, &package_bytes, digests.package_digest, "sora-zk-audit-wg-2027", reviewer_key_pair.public_key(), ) .assert_err("reviewer id does not match trusted reviewer"); });
fn sample_artifact_payload(params: &BfvParameters, role: ArtifactRole, payload: &[u8]) -> Vec<u8> {
    encode_circuit_artifact_payload(params, 1, role, payload).unwrap()
}
fn unchecked_artifact_payload(
    params: &BfvParameters,
    role: ArtifactRole,
    payload: &[u8],
) -> Vec<u8> {
    let material = sample_bootstrap_material(params);
    norito::to_bytes(&ArtifactPayload {
        circuit_id: material.circuit_id,
        parameter_digest: material.parameter_digest,
        rns_modulus_chain_digest: material.rns_modulus_chain_digest,
        key_switch_decomposition_chain_digest: material.key_switch_decomposition_chain_digest,
        centered_scale_round_source_chain_digest: material.centered_scale_round_source_chain_digest,
        max_bootstrap_depth: material.max_bootstrap_depth,
        role,
        payload: payload.to_vec(),
    })
    .unwrap()
}
fn sample_proof_schema_artifact(params: &BfvParameters) -> Vec<u8> {
    encode_proof_schema_artifact(params, 1, &proof_schema()).unwrap()
}
fn sample_air_constraints_artifact(params: &BfvParameters) -> Vec<u8> {
    encode_bfv_full_bootstrap_arithmetic_air_constraint_system_artifact_v1(
        params,
        1,
        &air_constraints_material(),
    )
    .unwrap()
}
fn sample_proof_key_pair(
    params: &BfvParameters,
    public_input_schema_digest: Hash,
    evaluator_artifact_set_digest: Hash,
) -> (BfvFullBootstrapProofKeyV1, BfvFullBootstrapProofKeyV1) {
    let prover_key_material =
        sample_native_key_material(ArtifactRole::ProverKey, BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1);
    let verifier_key_material =
        sample_native_key_material(ArtifactRole::VerifierKey, BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1);
    bfv_full_bootstrap_proof_key_pair_from_key_material_v1(
        params,
        1,
        public_input_schema_digest,
        evaluator_artifact_set_digest,
        &prover_key_material,
        &verifier_key_material,
    )
    .unwrap()
}
fn with_key_material_commitment(mut key: BfvFullBootstrapProofKeyV1) -> BfvFullBootstrapProofKeyV1 {
    key.key_material_commitment = derive_key_material_commitment(&key).unwrap();
    key
}
fn with_prover_key_commitments(
    mut material: CircuitMaterial,
    prover_key: &BfvFullBootstrapProofKeyV1,
) -> CircuitMaterial {
    material.proof_key_pair_commitment = prover_key.proof_key_pair_commitment;
    material.prover_key_material_commitment = prover_key.key_material_commitment;
    material
}
fn sample_proof_key_artifacts(
    params: &BfvParameters,
    public_input_schema_digest: Hash,
    evaluator_artifact_set_digest: Hash,
) -> (Vec<u8>, Vec<u8>) {
    let (prover_key, verifier_key) = sample_proof_key_pair(
        params,
        public_input_schema_digest,
        evaluator_artifact_set_digest,
    );
    let prover_key =
        encode_proof_key_artifact(params, 1, ArtifactRole::ProverKey, &prover_key).unwrap();
    let verifier_key =
        encode_proof_key_artifact(params, 1, ArtifactRole::VerifierKey, &verifier_key).unwrap();
    (prover_key, verifier_key)
}
fn refresh_proof_key_artifacts(params: &BfvParameters, artifacts: &mut ArtifactBundle) {
    let evaluator_digest = evaluator_artifact_set_digest(
        params,
        1,
        &artifacts.coefficient_to_slot_key,
        &artifacts.slot_to_coefficient_key,
        &artifacts.blind_rotation_key,
        &artifacts.sample_extraction_key,
        &artifacts.accumulator,
        &artifacts.proof_public_input_schema,
        &artifacts.arithmetic_air_constraint_system,
    )
    .unwrap();
    (artifacts.prover_key, artifacts.verifier_key) = sample_proof_key_artifacts(
        params,
        Hash::new(&artifacts.proof_public_input_schema),
        evaluator_digest,
    );
}
fn sample_native_key_material(key_role: ArtifactRole, circuit_id: &str) -> Vec<u8> {
    match key_role {
        ArtifactRole::ProverKey => encode_native_prover_key_material(circuit_id).unwrap(),
        ArtifactRole::VerifierKey => encode_native_verifier_key_material(circuit_id).unwrap(),
        _ => panic!("sample proof-key material requires a proof-key role"),
    }
}
fn sample_key_material_envelope(
    params: &BfvParameters,
    public_input_schema_digest: Hash,
    evaluator_artifact_set_digest: Hash,
    key_role: ArtifactRole,
) -> Vec<u8> {
    let native_key_material =
        sample_native_key_material(key_role, BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1);
    encode_key_material_envelope(
        params,
        1,
        public_input_schema_digest,
        evaluator_artifact_set_digest,
        key_role,
        &native_key_material,
    )
    .unwrap()
}
fn noncanonical_key_envelope(key: &BfvFullBootstrapProofKeyV1, wrong_circuit_id: &str) -> Vec<u8> {
    let mut envelope = decode_key_material_envelope(key).unwrap();
    let mut native = decode_native_key_material(&envelope.native_key_material).unwrap();
    native.native_payload_circuit_id = wrong_circuit_id.to_owned();
    native.native_circuit_fingerprint =
        Hash::new(b"tampered-noncanonical-full-bootstrap-native-circuit");
    envelope.native_key_material = norito::to_bytes(&native).unwrap();
    norito::to_bytes(&envelope).unwrap()
}
fn decode_sample_proof_key_artifact(bytes: &[u8]) -> BfvFullBootstrapProofKeyV1 {
    let artifact = norito::decode_from_bytes::<ArtifactPayload>(bytes).unwrap();
    norito::decode_from_bytes::<BfvFullBootstrapProofKeyV1>(&artifact.payload).unwrap()
}
#[track_caller]
fn assert_sample_key_commitment(
    params: &BfvParameters,
    proof_key: &BfvFullBootstrapProofKeyV1,
    artifact: &[u8],
) {
    assert_eq!(
        artifact_key_commitment(params, 1, ArtifactRole::ProverKey, artifact,).unwrap(),
        proof_key.key_material_commitment
    );
    let (decoded_key, decoded_commitment) =
        bfv_full_bootstrap_proof_key_material_commitment_from_artifact_decoded_v1(
            params,
            1,
            ArtifactRole::ProverKey,
            artifact,
        )
        .unwrap();
    assert_eq!(&decoded_key, proof_key);
    decoded_commitment.assert_digest_eq(proof_key.key_material_commitment);
}
fn encode_alternate_layout<T: norito::NoritoSerialize>(value: &T) -> Vec<u8> {
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
    norito::to_bytes(value).unwrap()
}
bfv_logical_case!(#[test] sync full_bootstrap_canonical_encoders_ignore_ambient_norito_layout, "full_bootstrap_canonical_encoders_ignore_ambient_norito_layout", 37, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ae47e38c7c4e49c0d2a413d3147e5d90c841a42d00d89a87b3fc41587c1658da", "9784d5c109803c261753a2fbe80cbcd311654b9f9315603ecdaa4c731cc630f8", 6 => { let params = ram_lfe_bfv_parameters_v1(); let circuit_id = BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1; let schema = proof_schema(); let schema_artifact = sample_proof_schema_artifact(&params); let schema_digest = Hash::new(&schema_artifact); let evaluator_artifact_set_digest = Hash::new(b"BFV canonical codec evaluator artifact set digest"); let verifier_payload = encode_native_verifier_payload(circuit_id).unwrap(); let verifier_material = encode_native_verifier_key_material(circuit_id).unwrap(); let verifier_envelope = sample_key_material_envelope( &params, schema_digest, evaluator_artifact_set_digest, ArtifactRole::VerifierKey, ); let (prover_artifact, verifier_artifact) = sample_proof_key_artifacts(&params, schema_digest, evaluator_artifact_set_digest); let schema_payload_digest = proof_schema_payload_digest_from_schema(&schema).unwrap(); let alternate_flags = norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN; let ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags); let ambient_schema_artifact = sample_proof_schema_artifact(&params); let ambient_verifier_payload = encode_native_verifier_payload(circuit_id).unwrap(); let ambient_verifier_material = encode_native_verifier_key_material(circuit_id).unwrap(); let ambient_verifier_envelope = sample_key_material_envelope( &params, schema_digest, evaluator_artifact_set_digest, ArtifactRole::VerifierKey, ); let (ambient_prover_artifact, ambient_verifier_artifact) = sample_proof_key_artifacts(&params, schema_digest, evaluator_artifact_set_digest); let ambient_schema_payload_digest = proof_schema_payload_digest_from_schema(&schema).unwrap(); drop(ambient); assert_eq!(ambient_schema_artifact, schema_artifact); assert_eq!(ambient_verifier_payload, verifier_payload); assert_eq!(ambient_verifier_material, verifier_material); assert_eq!(ambient_verifier_envelope, verifier_envelope); assert_eq!(ambient_prover_artifact, prover_artifact); assert_eq!(ambient_verifier_artifact, verifier_artifact); ambient_schema_payload_digest.assert_digest_eq(schema_payload_digest); });
bfv_logical_case!(#[test] sync full_bootstrap_external_proof_boundaries_reject_alternate_norito_layout, "full_bootstrap_external_proof_boundaries_reject_alternate_norito_layout", 38, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "67e6f0cfec3f670f0659cad9a8fbd27e4e443a3da5d6eb4cdd90daaa94e19041", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let circuit_id = BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1; let schema = proof_schema(); let alternate_schema = encode_alternate_layout(&schema); let _: ProofSchema = norito::decode_from_bytes(&alternate_schema).unwrap(); decode_proof_schema_bytes(&alternate_schema).assert_err("canonical v1 bytes"); let verifier_payload = encode_native_verifier_payload(circuit_id).unwrap(); let verifier_payload_object: NativeVerifierPayload = norito::decode_from_bytes(&verifier_payload).unwrap(); let alternate_verifier_payload = encode_alternate_layout(&verifier_payload_object); let _: NativeVerifierPayload = norito::decode_from_bytes(&alternate_verifier_payload).unwrap(); validate_native_verifier_payload(circuit_id, &alternate_verifier_payload) .assert_err("canonical v1 bytes"); let verifier_material = encode_native_verifier_key_material(circuit_id).unwrap(); let verifier_material_object: NativeKeyMaterial = norito::decode_from_bytes(&verifier_material).unwrap(); let alternate_verifier_material = encode_alternate_layout(&verifier_material_object); let _: NativeKeyMaterial = norito::decode_from_bytes(&alternate_verifier_material).unwrap(); decode_native_key_material(&alternate_verifier_material).assert_err("canonical v1 bytes"); let mut nested_verifier_material = verifier_material_object; nested_verifier_material.native_payload = alternate_verifier_payload; nested_verifier_material.native_payload_digest = sha256(&nested_verifier_material.native_payload); let nested_verifier_material_bytes = norito::encode_canonical(&nested_verifier_material).unwrap(); decode_native_key_material(&nested_verifier_material_bytes).assert_err("canonical v1 bytes"); let schema_artifact = sample_proof_schema_artifact(&params); let schema_digest = Hash::new(&schema_artifact); let evaluator_artifact_set_digest = Hash::new(b"BFV alternate-layout evaluator artifact set digest"); let (prover_artifact, _) = sample_proof_key_artifacts(&params, schema_digest, evaluator_artifact_set_digest); let mut prover_artifact_object: ArtifactPayload = norito::decode_from_bytes(&prover_artifact).unwrap(); let alternate_prover_artifact = encode_alternate_layout(&prover_artifact_object); let _: ArtifactPayload = norito::decode_from_bytes(&alternate_prover_artifact).unwrap(); decode_proof_key_artifact_registered_profile_bytes( &params, 1, ArtifactRole::ProverKey, &alternate_prover_artifact, ) .assert_err("canonical v1 bytes"); let mut prover_key: BfvFullBootstrapProofKeyV1 = norito::decode_from_bytes(&prover_artifact_object.payload).unwrap(); prover_artifact_object.payload = encode_alternate_layout(&prover_key); let nested_prover_artifact = norito::encode_canonical(&prover_artifact_object).unwrap(); decode_proof_key_artifact_registered_profile_bytes( &params, 1, ArtifactRole::ProverKey, &nested_prover_artifact, ) .assert_err("canonical v1 bytes"); let envelope: BfvFullBootstrapProofKeyMaterialEnvelopeV1 = norito::decode_from_bytes(&prover_key.key_material).unwrap(); prover_key.key_material = encode_alternate_layout(&envelope); decode_key_material_envelope(&prover_key).assert_err("canonical v1 bytes"); });
bfv_logical_case!(#[test] sync full_bootstrap_galois_key_admission_bounds_forged_sequence_lengths, "full_bootstrap_galois_key_admission_bounds_forged_sequence_lengths", 39, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e1d3fda621c07388d903fc350f23566d59b2cc0667fc25041c305a3cb2924ec0", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { const FORGED_LENGTH: u64 = 1 << 40; let params = ram_lfe_bfv_parameters_v1(); let body = FORGED_LENGTH.to_le_bytes(); let bytes = norito::core::frame_bare_with_header_flags::<Vec<BfvGaloisKey>>( &body, norito::core::default_encode_flags(), ) .unwrap(); decode_galois_key_set_bytes(&params, &bytes).assert_err("exceed"); });
bfv_logical_case!(#[test] sync release_audit_key_evidence_from_key_rejects_placeholder_digest_before_decode, "release_audit_key_evidence_from_key_rejects_placeholder_digest_before_decode", 40, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c9accdbf7f3fb6f04823e0d58fc61a67cb57f928bb0e84936007c24940bf5e52", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let (mut prover_key, _) = sample_proof_key_pair( &params, Hash::new(b"release-key-evidence-placeholder-schema-digest-v1"), Hash::new(b"release-key-evidence-placeholder-evaluator-set-v1"), ); prover_key.key_material = b"not a Norito full-bootstrap proof-key envelope".to_vec(); bfv_full_bootstrap_release_audit_key_evidence_from_key_v1( Hash::new(b"placeholder full-bootstrap prover-key commitment"), &prover_key, ) .assert_err("placeholder full-bootstrap digest"); });
bfv_logical_case!(#[test] sync release_audit_proof_profile_binds_key_and_native_role, "release_audit_proof_profile_binds_key_and_native_role", 41, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8ceae24755ba6d6e0f3bc841e87993dbcdb40790fc13ba0141a0e36fb92baad4", "f807a31ab72c3948df0339211697c74398a4c6ecad18648225495907f3333b1b", 8 => { let params = ram_lfe_bfv_parameters_v1(); let (prover_key, verifier_key) = sample_proof_key_pair( &params, Hash::new(b"release-profile-role-schema-digest-v1"), Hash::new(b"release-profile-role-evaluator-set-v1"), ); let prover_envelope = decode_key_material_envelope(&prover_key).unwrap(); let verifier_envelope = decode_key_material_envelope(&verifier_key).unwrap(); let prover_native = decode_native_key_material(&prover_envelope.native_key_material).unwrap(); let verifier_native = decode_native_key_material(&verifier_envelope.native_key_material).unwrap(); let profile = audit_proof_profile_from_key_and_native(&prover_key, &prover_native).unwrap(); assert!(profile.validates_merkle_path_roots); assert_eq!( profile.public_opening_material_version, BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PUBLIC_OPENING_MATERIAL_VERSION_V1 ); assert_eq!( profile.public_opening_material_field_count, BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PUBLIC_OPENING_MATERIAL_FIELD_COUNT_V1 ); assert_eq!( profile.public_opening_material_digest_domain.as_slice(), BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PUBLIC_OPENING_MATERIAL_DIGEST_DOMAIN ); assert!(profile.validates_transcript_public_opening_material); assert!(profile.requires_verifier_owned_trace_material_digest); assert!(profile.requires_canonical_base_transcript_label); assert!(profile.rejects_suffixed_transcript_label_aliases); let expected_centered_source_digest = registered_source_chain_digest(&params).unwrap(); profile .centered_scale_round_source_chain_digest .assert_digest_eq(expected_centered_source_digest); type AuditProfileMutation = fn(&mut BfvFullBootstrapReleaseAuditProofProfileV1); let profile_mutations: &[(&str, AuditProfileMutation)] = &[ ("centered scale-round source-chain digest", |candidate| { candidate.centered_scale_round_source_chain_digest = Hash::new(b"stale-release-audit-profile-centered-source-chain") }), ("canonical base transcript-label", |candidate| { candidate.requires_canonical_base_transcript_label = false }), ("canonical base transcript-label", |candidate| { candidate.rejects_suffixed_transcript_label_aliases = false }), ("verifier-owned trace material digest", |candidate| { candidate.requires_verifier_owned_trace_material_digest = false }), ("public opening material layout", |candidate| { candidate.public_opening_material_version = candidate.public_opening_material_version.saturating_add(1) }), ("public opening material layout", |candidate| { candidate.public_opening_material_field_count = candidate .public_opening_material_field_count .saturating_add(1) }), ("canonical bytes", |candidate| { candidate.public_opening_material_digest_domain = BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_MATERIAL_DIGEST_DOMAIN.to_vec() }), ("typed public-opening material", |candidate| { candidate.validates_transcript_public_opening_material = false }), ]; for &(expected, mutate) in profile_mutations { let mut candidate = profile.clone(); mutate(&mut candidate); validate_bfv_full_bootstrap_release_audit_proof_profile_shape_v1(&candidate) .assert_err(expected); } let mut downgraded_key = prover_key.clone(); downgraded_key.requires_verifier_owned_trace_material_digest = false; audit_proof_profile_from_key_and_native(&downgraded_key, &prover_native) .assert_err("verifier-owned trace material digest"); let mut downgraded_key = prover_key.clone(); downgraded_key.requires_canonical_base_transcript_label = false; audit_proof_profile_from_key_and_native(&downgraded_key, &prover_native) .assert_err("canonical base transcript-label enforcement"); let mut downgraded_key = prover_key.clone(); downgraded_key.rejects_suffixed_transcript_label_aliases = false; audit_proof_profile_from_key_and_native(&downgraded_key, &prover_native) .assert_err("suffixed transcript-label alias rejection"); assert_errors_contain!( "native proof-key role"; audit_proof_profile_from_key_and_native( &prover_key, &verifier_native, ), audit_proof_profile_from_key_and_native( &verifier_key, &prover_native, ), ); });
bfv_logical_case!(#[test] sync full_bootstrap_native_generated_circuit_body_rejects_circuit_retarget, "full_bootstrap_native_generated_circuit_body_rejects_circuit_retarget", 42, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2334e97af649796e4a2daba4bb777c3c6d408932400e8a05ceea3e4e678571ad", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { fn verifier_payload_with_generated_body( base: &NativeVerifierPayload, body: &GeneratedCircuitBody, ) -> Vec<u8> { let generated_circuit_body = norito::to_bytes(body).unwrap(); let mut payload = base.clone(); payload.generated_circuit_body = generated_circuit_body; payload.generated_circuit_body_digest = sha256(&payload.generated_circuit_body); norito::to_bytes(&payload).unwrap() } fn prover_payload_with_generated_body( base: &NativeProverPayload, body: &GeneratedCircuitBody, ) -> Vec<u8> { let generated_circuit_body = norito::to_bytes(body).unwrap(); let mut payload = base.clone(); payload.generated_circuit_body = generated_circuit_body; payload.generated_circuit_body_digest = sha256(&payload.generated_circuit_body); norito::to_bytes(&payload).unwrap() } let circuit_id = BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1; let verifier_payload = encode_native_verifier_payload(circuit_id).unwrap(); let decoded_verifier_payload: NativeVerifierPayload = norito::decode_from_bytes(&verifier_payload).unwrap(); let prover_payload = encode_native_prover_payload(circuit_id).unwrap(); let decoded_prover_payload: NativeProverPayload = norito::decode_from_bytes(&prover_payload).unwrap(); let decoded_generated_body: GeneratedCircuitBody = norito::decode_from_bytes(&decoded_verifier_payload.generated_circuit_body).unwrap(); let wrong_circuit_id = "iroha_bfv_full_bootstrap_material_proof_circuit_v1"; let mut placeholder_body_circuit_id = decoded_generated_body.clone(); placeholder_body_circuit_id.circuit_id = "replace_before_production".to_owned(); assert_errors_contain!( "placeholder text"; encode_native_verifier_key( circuit_id, &verifier_payload_with_generated_body( &decoded_verifier_payload, &placeholder_body_circuit_id, ), ), validate_native_prover_payload( circuit_id, &prover_payload_with_generated_body( &decoded_prover_payload, &placeholder_body_circuit_id, ), ), ); let mut retargeted_body_circuit_id = decoded_generated_body.clone(); retargeted_body_circuit_id.circuit_id = wrong_circuit_id.to_owned(); assert_errors_contain!( "canonical"; encode_native_verifier_key( circuit_id, &verifier_payload_with_generated_body( &decoded_verifier_payload, &retargeted_body_circuit_id, ), ), validate_native_prover_payload( circuit_id, &prover_payload_with_generated_body( &decoded_prover_payload, &retargeted_body_circuit_id, ), ), ); let mut placeholder_body_payload_circuit_id = decoded_generated_body.clone(); placeholder_body_payload_circuit_id.native_payload_circuit_id = "replace_before_production".to_owned(); assert_errors_contain!( "placeholder text"; encode_native_verifier_key( circuit_id, &verifier_payload_with_generated_body( &decoded_verifier_payload, &placeholder_body_payload_circuit_id, ), ), validate_native_prover_payload( circuit_id, &prover_payload_with_generated_body( &decoded_prover_payload, &placeholder_body_payload_circuit_id, ), ), ); let mut retargeted_body_payload_circuit_id = decoded_generated_body; retargeted_body_payload_circuit_id.native_payload_circuit_id = wrong_circuit_id.to_owned(); assert_errors_contain!( "canonical"; encode_native_verifier_key( circuit_id, &verifier_payload_with_generated_body( &decoded_verifier_payload, &retargeted_body_payload_circuit_id, ), ), validate_native_prover_payload( circuit_id, &prover_payload_with_generated_body( &decoded_prover_payload, &retargeted_body_payload_circuit_id, ), ), ); });
bfv_logical_case!(#[test] sync full_bootstrap_native_generated_circuit_body_rejects_profile_drift, "full_bootstrap_native_generated_circuit_body_rejects_profile_drift", 43, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "bfbf5151dbf3d608e1328b4302216a2a59f1f6c8c02f9694a1158d2f56948819", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let circuit_id = BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1; let verifier_payload = encode_native_verifier_payload(circuit_id).unwrap(); let decoded_verifier_payload: NativeVerifierPayload = norito::decode_from_bytes(&verifier_payload).unwrap(); let prover_payload = encode_native_prover_payload(circuit_id).unwrap(); let decoded_prover_payload: NativeProverPayload = norito::decode_from_bytes(&prover_payload).unwrap(); let decoded_generated_body: GeneratedCircuitBody = norito::decode_from_bytes(&decoded_verifier_payload.generated_circuit_body).unwrap(); type GeneratedBodyMutation = fn(&mut GeneratedCircuitBody); const PROFILE_DRIFT_CASE_COUNT: usize = 16; let cases: [(&str, GeneratedBodyMutation); PROFILE_DRIFT_CASE_COUNT] = [ ("generated circuit body version mismatch", |body| { body.version += 1; }), ("canonical", |body| { body.backend = "stark/fri/sha256-wrong-backend".to_owned(); }), ("canonical", |body| { body.key_format = "transparent-stark-fri-generated-body-dev-only".to_owned(); }), ("canonical", |body| { body.proof_system = "fri-dev-only".to_owned(); }), ("canonical", |body| { body.field = "goldilocks-dev-only".to_owned(); }), ("SHA-256", |body| { body.hash_fn = BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_HASH_SHA256_V1 + 1; }), ("canonical", |body| { body.witness_digest_domain = b"iroha.crypto.fhe.bfv.full_bootstrap.wrong_witness.v1".to_vec(); }), ( "generated circuit body statement material version mismatch", |body| body.statement_material_version += 1, ), ( "generated circuit body witness trace bounds field count mismatch", |body| body.witness_trace_bounds_field_count += 1, ), ( "generated circuit body public-input hash byte length mismatch", |body| body.public_input_hash_bytes += 1, ), ("must support exact residual-multiple claims", |body| { body.supports_exact_residual_multiple = false; }), ("must support bounded-noise claims", |body| { body.supports_bounded_noise = false; }), ("verifier-owned trace material digest", |body| { body.requires_verifier_owned_trace_material_digest = false; }), ( "does not match canonical BFV full-bootstrap arithmetic trace profile", |body| { body.arithmetic_trace_profile_digest = Hash::new(b"stale generated body trace digest before malformed AIR"); body.arithmetic_air_constraint_system_body = b"malformed embedded AIR must not mask stale trace digest".to_vec(); }, ), ( "does not match canonical BFV full-bootstrap arithmetic AIR constraint system", |body| { body.arithmetic_air_constraint_system_digest = Hash::new(b"stale generated body AIR digest before malformed AIR"); body.arithmetic_air_constraint_system_body = b"malformed embedded AIR must not mask stale AIR digest".to_vec(); }, ), ( "does not match canonical BFV centered scale-round source chain", |body| { body.centered_scale_round_source_chain_digest = Hash::new(b"stale generated body centered source before malformed AIR"); body.arithmetic_air_constraint_system_body = b"malformed embedded AIR must not mask stale centered source".to_vec(); }, ), ]; for (expected, mutate) in cases { let mut generated_body = decoded_generated_body.clone(); mutate(&mut generated_body); let generated_circuit_body = norito::to_bytes(&generated_body).unwrap(); let mut verifier_payload = decoded_verifier_payload.clone(); verifier_payload.generated_circuit_body = generated_circuit_body.clone(); verifier_payload.generated_circuit_body_digest = sha256(&verifier_payload.generated_circuit_body); let verifier_payload = norito::to_bytes(&verifier_payload).unwrap(); encode_native_verifier_key(circuit_id, &verifier_payload).assert_err(expected); let mut prover_payload = decoded_prover_payload.clone(); prover_payload.generated_circuit_body = generated_circuit_body; prover_payload.generated_circuit_body_digest = sha256(&prover_payload.generated_circuit_body); let prover_payload = norito::to_bytes(&prover_payload).unwrap(); validate_native_prover_payload(circuit_id, &prover_payload).assert_err(expected); } });
bfv_logical_case!(#[test] sync full_bootstrap_proof_native_key_material_is_typed_and_profile_bound, "full_bootstrap_proof_native_key_material_is_typed_and_profile_bound", 44, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f43cc36894f38f36aedd178377137a2439d3ad84504bd6226ae83d0f3a6c4dab", "46ccc5b06195fd87b5e2efa4eb0f3c73edaf24600bfafab5e2405308643c66d4", 20 => { let circuit_id = BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1; let prover_material = encode_native_prover_key_material(circuit_id).unwrap(); let verifier_payload_bytes = encode_native_verifier_payload(circuit_id).unwrap(); let verifier_material = encode_native_verifier_key(circuit_id, &verifier_payload_bytes).unwrap(); let prover = decode_native_key_material(&prover_material).unwrap(); let verifier = decode_native_key_material(&verifier_material).unwrap(); assert_eq!( validate_native_key_material_for_role( ArtifactRole::ProverKey, circuit_id, &prover_material, ) .unwrap(), prover ); assert_eq!( validate_native_key_material_for_role( ArtifactRole::VerifierKey, circuit_id, &verifier_material, ) .unwrap(), verifier ); assert_eq!(prover.key_role, ArtifactRole::ProverKey); assert_eq!(verifier.key_role, ArtifactRole::VerifierKey); assert_eq!( prover.native_payload_kind, BFV_FULL_BOOTSTRAP_NATIVE_PROVER_PAYLOAD_KIND_V1 ); assert_eq!( verifier.native_payload_kind, BFV_FULL_BOOTSTRAP_NATIVE_VERIFIER_PAYLOAD_KIND_V1 ); assert_eq!(prover.native_payload_digest, sha256(&prover.native_payload)); assert_eq!( verifier.native_payload_digest, sha256(&verifier.native_payload) ); assert_eq!(norito::to_bytes(&prover).unwrap(), prover_material); assert_eq!(norito::to_bytes(&verifier).unwrap(), verifier_material); let expected_fingerprint = native_proof_circuit_fingerprint(circuit_id).unwrap(); let expected_source_digest = canonical_bfv_full_bootstrap_centered_scale_round_source_chain_digest_v1().unwrap(); prover .native_circuit_fingerprint .assert_digest_eq(expected_fingerprint); verifier .native_circuit_fingerprint .assert_digest_eq(expected_fingerprint); prover .centered_scale_round_source_chain_digest .assert_digest_eq(expected_source_digest); verifier .centered_scale_round_source_chain_digest .assert_digest_eq(expected_source_digest); let prover_payload: NativeProverPayload = norito::decode_from_bytes(&prover.native_payload).unwrap(); let verifier_payload: NativeVerifierPayload = norito::decode_from_bytes(&verifier.native_payload).unwrap(); validate_native_prover_payload(circuit_id, &prover.native_payload).unwrap(); validate_native_verifier_payload(circuit_id, &verifier.native_payload).unwrap(); assert_eq!(verifier.native_payload, verifier_payload_bytes); assert_eq!( prover_payload.generated_circuit_body, verifier_payload.generated_circuit_body ); assert_eq!( prover_payload.generated_circuit_body_digest, sha256(&prover_payload.generated_circuit_body) ); assert_eq!( verifier_payload.generated_circuit_body_digest, sha256(&verifier_payload.generated_circuit_body) ); let generated_body_bytes = native_generated_circuit_body(circuit_id).unwrap(); assert_eq!( verifier_payload.generated_circuit_body, generated_body_bytes ); let generated_body: GeneratedCircuitBody = norito::decode_from_bytes(&generated_body_bytes).unwrap(); assert_eq!( generated_body.field_count, BFV_FULL_BOOTSTRAP_NATIVE_GENERATED_CIRCUIT_BODY_FIELD_COUNT_V1 ); generated_body .centered_scale_round_source_chain_digest .assert_digest_eq(expected_source_digest); generated_body .proof_public_input_schema_payload_digest .assert_digest_eq( canonical_bfv_full_bootstrap_proof_public_input_schema_payload_digest_v1().unwrap(), ); generated_body .release_prover_contract_digest .assert_digest_eq(bfv_full_bootstrap_release_prover_contract_digest_v1().unwrap()); let embedded_air: AirConstraintMaterial = norito::decode_from_bytes(&generated_body.arithmetic_air_constraint_system_body).unwrap(); assert_eq!(embedded_air, air_constraints_material()); assert_eq!( generated_body.arithmetic_air_constraint_system_digest, air_constraints_digest_from_material(&embedded_air).unwrap() ); validate_native_key_material_for_role(ArtifactRole::VerifierKey, circuit_id, &prover_material) .assert_err("role"); validate_native_key_material_for_role( ArtifactRole::ProverKey, "iroha_bfv_full_bootstrap_material_proof_circuit_v1", &prover_material, ) .assert_err("canonical"); let compressed_material = norito::to_compressed_bytes(&prover, Some(norito::CompressionConfig::default())).unwrap(); assert_ne!(compressed_material, prover_material); let _: NativeKeyMaterial = norito::decode_from_bytes(&compressed_material).unwrap(); decode_native_key_material(&compressed_material).assert_err("canonical v1 bytes"); let compressed_payload = norito::to_compressed_bytes(&prover_payload, Some(norito::CompressionConfig::default())) .unwrap(); assert_ne!(compressed_payload, prover.native_payload); let _: NativeProverPayload = norito::decode_from_bytes(&compressed_payload).unwrap(); validate_native_prover_payload(circuit_id, &compressed_payload) .assert_err("canonical v1 bytes"); let assert_generated_body_rejected = |body_bytes: Vec<u8>, expected: &str| { let mut drifted_prover = prover_payload.clone(); drifted_prover.generated_circuit_body = body_bytes.clone(); drifted_prover.generated_circuit_body_digest = sha256(&drifted_prover.generated_circuit_body); validate_native_prover_payload(circuit_id, &norito::to_bytes(&drifted_prover).unwrap()) .assert_err(expected); let mut drifted_verifier = verifier_payload.clone(); drifted_verifier.generated_circuit_body = body_bytes; drifted_verifier.generated_circuit_body_digest = sha256(&drifted_verifier.generated_circuit_body); encode_native_verifier_key(circuit_id, &norito::to_bytes(&drifted_verifier).unwrap()) .assert_err(expected); }; let mut drifted_body = generated_body.clone(); drifted_body.arithmetic_trace_profile_digest = Hash::new(b"stale native generated-circuit trace profile"); assert_generated_body_rejected( norito::to_bytes(&drifted_body).unwrap(), "arithmetic trace profile", ); let mut downgraded_body = generated_body.clone(); downgraded_body.supports_bounded_noise = false; assert_generated_body_rejected( norito::to_bytes(&downgraded_body).unwrap(), "bounded-noise claims", ); let compressed_body = norito::to_compressed_bytes(&generated_body, Some(norito::CompressionConfig::default())) .unwrap(); let _: GeneratedCircuitBody = norito::decode_from_bytes(&compressed_body).unwrap(); assert_generated_body_rejected(compressed_body, "canonical v1 bytes"); assert_generated_body_rejected( vec![0_u8; generated_body_bytes.len()], "must not be all-zero", ); let mut wrong_backend = verifier_payload.clone(); wrong_backend.backend = "stark/fri/sha256-wrong-field".to_owned(); encode_native_verifier_key(circuit_id, &norito::to_bytes(&wrong_backend).unwrap()) .assert_err("canonical"); let mut stale_payload_digest = verifier.clone(); stale_payload_digest.native_payload_digest = sha256(b"stale native full-bootstrap verifier payload"); decode_native_key_material(&norito::to_bytes(&stale_payload_digest).unwrap()) .assert_err("payload digest mismatch"); let mut stale_fingerprint = verifier.clone(); stale_fingerprint.native_circuit_fingerprint = Hash::new(b"stale native full-bootstrap circuit fingerprint"); decode_native_key_material(&norito::to_bytes(&stale_fingerprint).unwrap()) .assert_err("circuit fingerprint mismatch"); let mut prover_with_verifier_payload = prover; prover_with_verifier_payload.native_payload = verifier.native_payload; prover_with_verifier_payload.native_payload_digest = sha256(&prover_with_verifier_payload.native_payload); decode_native_key_material(&norito::to_bytes(&prover_with_verifier_payload).unwrap()) .assert_err("payload is invalid"); validate_native_verifier_payload( circuit_id, b"PLACEHOLDER BFV FULL-BOOTSTRAP NATIVE PROOF KEY PAYLOAD", ) .assert_err("placeholder"); decode_native_key_material(b"TODO pending BFV full-bootstrap native proof key material") .assert_err("placeholder text"); });

fn sample_identity_transform(params: &BfvParameters) -> LinearTransform {
    test_linear_transform(
        params.polynomial_degree,
        params.polynomial_degree,
        vec![BfvFullBootstrapLinearTransformDiagonalV1 {
            rotation_steps: 0,
            plaintext: encode_packed_plaintext_slots(params, &vec![1; params.degree()]).unwrap(),
        }],
    )
}
fn sample_linear_transform_artifact(params: &BfvParameters, role: ArtifactRole) -> Vec<u8> {
    let transform = sample_identity_transform(params);
    encode_linear_transform_artifact(params, 1, role, &transform).unwrap()
}
fn sample_extraction(params: &BfvParameters) -> SampleExtraction {
    test_sample_extraction(
        params.polynomial_degree,
        BFV_FULL_BOOTSTRAP_CIPHERTEXT_COMPONENT_COUNT_V1,
        0,
        BFV_FULL_BOOTSTRAP_CIPHERTEXT_COMPONENT_COUNT_V1,
    )
}
fn sample_extraction_key_artifact(params: &BfvParameters, secret_key: &BfvSecretKey) -> Vec<u8> {
    let sample_extraction = sample_extraction(params);
    let switch_key = sample_extract_switch_key_from_seed(
        params,
        secret_key,
        sample_extraction,
        b"bfv-full-bootstrap-switch-artifact",
    )
    .unwrap();
    encode_sample_extract_switch_key_artifact(params, 1, &switch_key).unwrap()
}
fn sample_bounded_extraction_key_artifact(
    params: &BfvParameters,
    secret_key: &BfvSecretKey,
) -> Vec<u8> {
    let sample_extraction = sample_extraction(params);
    let switch_key = sample_extract_bounded_switch_key_from_seed(
        params,
        secret_key,
        sample_extraction,
        b"bfv-full-bootstrap-bounded-switch-artifact",
    )
    .unwrap();
    encode_sample_extract_switch_key_artifact(params, 1, &switch_key).unwrap()
}
fn sample_blind_rotation_artifact(params: &BfvParameters, accumulator_digest: Hash) -> Vec<u8> {
    let blind_rotation_key =
        blind_rotation_key_for_packed_left_rotation(params, accumulator_digest, 1).unwrap();
    encode_blind_rotation_artifact(params, 1, &blind_rotation_key).unwrap()
}
fn sample_accumulator(params: &BfvParameters) -> BfvFullBootstrapAccumulatorV1 {
    BfvFullBootstrapAccumulatorV1 {
        slot_count: params.polynomial_degree,
        test_vector: encode_packed_plaintext_slots(params, &vec![1; params.degree()]).unwrap(),
    }
}
fn sample_accumulator_artifact(params: &BfvParameters) -> Vec<u8> {
    let accumulator = sample_accumulator(params);
    encode_accumulator_artifact(params, 1, &accumulator).unwrap()
}
fn sample_bootstrap_artifacts(params: &BfvParameters) -> ArtifactBundle {
    let (secret_key, _public_key, _relinearization_key) =
        keygen_from_seed(params, b"bfv-full-bootstrap-artifact-keygen-a").unwrap();
    sample_artifacts_for_secret(params, &secret_key)
}
fn sample_artifacts_for_secret(
    params: &BfvParameters,
    secret_key: &BfvSecretKey,
) -> ArtifactBundle {
    let accumulator = sample_accumulator_artifact(params);
    let accumulator_digest = Hash::new(&accumulator);
    let proof_public_input_schema = sample_proof_schema_artifact(params);
    let arithmetic_air_constraint_system = sample_air_constraints_artifact(params);
    let coefficient_to_slot_key =
        sample_linear_transform_artifact(params, ArtifactRole::CoefficientToSlotKey);
    let slot_to_coefficient_key =
        sample_linear_transform_artifact(params, ArtifactRole::SlotToCoefficientKey);
    let blind_rotation_key = sample_blind_rotation_artifact(params, accumulator_digest);
    let sample_extraction_key = sample_extraction_key_artifact(params, secret_key);
    let mut artifacts = ArtifactBundle {
        coefficient_to_slot_key,
        slot_to_coefficient_key,
        blind_rotation_key,
        sample_extraction_key,
        accumulator,
        proof_public_input_schema,
        arithmetic_air_constraint_system,
        prover_key: Vec::new(),
        verifier_key: Vec::new(),
    };
    refresh_proof_key_artifacts(params, &mut artifacts);
    artifacts
}
fn sample_evaluator_digest(params: &BfvParameters) -> Hash {
    let artifacts = sample_bootstrap_artifacts(params);
    evaluator_artifact_set_digest(
        params,
        1,
        &artifacts.coefficient_to_slot_key,
        &artifacts.slot_to_coefficient_key,
        &artifacts.blind_rotation_key,
        &artifacts.sample_extraction_key,
        &artifacts.accumulator,
        &artifacts.proof_public_input_schema,
        &artifacts.arithmetic_air_constraint_system,
    )
    .unwrap()
}
fn sample_bounded_artifacts_for_secret(
    params: &BfvParameters,
    secret_key: &BfvSecretKey,
) -> ArtifactBundle {
    let mut artifacts = sample_artifacts_for_secret(params, secret_key);
    artifacts.sample_extraction_key = sample_bounded_extraction_key_artifact(params, secret_key);
    refresh_proof_key_artifacts(params, &mut artifacts);
    artifacts
}
bfv_logical_case!(#[test] sync encrypt_decrypt_roundtrip, "encrypt_decrypt_roundtrip", 45, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8cdeedea4d210fe3e61753b887aa82874a1e614769aa10beee9664475a0d60fb", "fe259e52cfc29c9c1955590818c8e90b448f9441afc45ae425db8727bee6a0b2", 1 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-roundtrip-keygen").unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &[13, 42, 99, 7], b"bfv-roundtrip-encrypt", ) .unwrap(); let plaintext = decrypt(&params, &secret_key, &ciphertext).unwrap(); assert_eq!(&plaintext[..4], &[13, 42, 99, 7]); });
bfv_logical_case!(#[test] sync decrypt_diagnostics_preflight_ciphertext_shape_before_secret_key_shape, "decrypt_diagnostics_preflight_ciphertext_shape_before_secret_key_shape", 46, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "6108f75289fa7d7a7540870598a0ad6437f7b4c199842690a107d68e3c6dd4db", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let malformed_secret_key = BfvSecretKey { s: Vec::new() }; let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); assert_call_errors_contain!( "ciphertext c0 length"; ( &params, &malformed_secret_key, &malformed_ciphertext, ); decrypt, decrypt_with_exact_residual_profile, ); assert_errors_contain!( "ciphertext c0 length"; validate_exact_ciphertext( &params, &malformed_secret_key, &malformed_ciphertext, 0, "malformed exact ciphertext", ), ); let oversized_exact_residual_bound = centered_residual_multiple_capacity(&params) + 1; validate_exact_ciphertext( &params, &malformed_secret_key, &malformed_ciphertext, oversized_exact_residual_bound, "malformed exact ciphertext", ) .assert_err("ciphertext c0 length"); let valid_shape_ciphertext = zero_ciphertext(&params); validate_exact_ciphertext( &params, &malformed_secret_key, &valid_shape_ciphertext, oversized_exact_residual_bound, "oversized exact ciphertext", ) .assert_err("residual bound"); assert_call_errors_contain!( "ciphertext c0 length"; ( &params, &malformed_secret_key, &malformed_ciphertext, ); decrypt_bounded_noise, decrypt_with_bounded_noise_profile, ); assert_errors_contain!( "ciphertext c0 length"; validate_ciphertext_bounded_noise( &params, &malformed_secret_key, &malformed_ciphertext, 0, "malformed rounded ciphertext", ), ); let oversized_bounded_noise_bound = rounded_plaintext_decoding_capacity(&params).unwrap() + 1; validate_ciphertext_bounded_noise( &params, &malformed_secret_key, &malformed_ciphertext, oversized_bounded_noise_bound, "malformed rounded ciphertext", ) .assert_err("ciphertext c0 length"); validate_ciphertext_bounded_noise( &params, &malformed_secret_key, &valid_shape_ciphertext, oversized_bounded_noise_bound, "oversized rounded ciphertext", ) .assert_err("rounded-noise bound"); });
bfv_logical_case!(#[test] sync bounded_noise_bfv_roundtrip_reports_centered_noise, "bounded_noise_bfv_roundtrip_reports_centered_noise", 47, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "fd3f01e8cba84cb969506ef66055869be379cac7a276fdc255d072db7194a992", "96d138b365c63daf4c76f8adf30c70257e167b60c48bc6ebfaa5d5de0b174d5d", 7 => { let params = params(); validate_bounded_encryption_capacity(&params).unwrap(); let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); assert_eq!(fresh_bound, 17); validate_bfv_bounded_noise_bound(&params, fresh_bound, "fresh rounded ciphertext").unwrap(); validate_bfv_bounded_noise_bound(&params, u128::MAX, "oversized rounded ciphertext") .assert_err("rounded decoding capacity"); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-rounded-keygen").unwrap(); validate_bounded_noise_public_key_secret_consistency(&params, &secret_key, &public_key) .unwrap(); let public_key_residual = poly_add_mod( &params, &public_key.b, &poly_mul_mod(&params, &public_key.a, &secret_key.s), ); assert!( public_key_residual .iter() .map(|&coefficient| center_lift(coefficient, params.ciphertext_modulus)) .any(|coefficient| coefficient != 0) ); let ciphertext = encrypt_bounded_noise_from_seed( &params, &public_key, &[13, 42, 255, 7], b"bfv-rounded-encrypt", ) .unwrap(); let plaintext = decrypt_bounded_noise(&params, &secret_key, &ciphertext).unwrap(); assert_eq!(&plaintext[..4], &[13, 42, 255, 7]); let profile = decrypt_with_bounded_noise_profile(&params, &secret_key, &ciphertext).unwrap(); assert_eq!(&profile.plaintext[..4], &[13, 42, 255, 7]); assert!(profile.max_abs_noise > 0); assert!(profile.max_abs_noise <= fresh_bound); assert!( profile .noise .iter() .any(|noise| noise % i128::from(params.plaintext_modulus) != 0) ); validate_ciphertext_bounded_noise( &params, &secret_key, &ciphertext, fresh_bound, "rounded ciphertext", ) .unwrap(); validate_ciphertext_bounded_noise( &params, &secret_key, &ciphertext, profile.max_abs_noise - 1, "rounded ciphertext", ) .assert_err("rounded noise"); });
bfv_logical_case!(#[test] sync bounded_noise_bfv_rejects_too_narrow_profiles, "bounded_noise_bfv_rejects_too_narrow_profiles", 48, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2f0a096ef17b92c3107fc555807122890f84500aad73e109b1614a9e9fda2501", "9b039c12eb62693b3c83045facfab30141cd190d46b9a565567a9b07d187e68b", 1 => { let insufficient = test_params(2, 15, 5, 4); insufficient.validate().unwrap(); assert_eq!( bfv_fresh_bounded_noise_ciphertext_bound(&insufficient).unwrap(), 5 ); assert_errors_contain!( "fresh encryption noise bound"; validate_bounded_encryption_capacity(&insufficient), validate_bfv_bounded_noise_bound(&insufficient, 1, "narrow rounded ciphertext"), keygen_bounded_noise_from_seed(&insufficient, b"bfv-rounded-narrow-keygen"), ); let public_key = test_zero_public_key(&insufficient); encrypt_bounded_noise_from_seed( &insufficient, &public_key, &[1], b"bfv-rounded-narrow-encrypt", ) .assert_err("fresh encryption noise bound"); let malformed_public_key = test_public_key(Vec::new(), Vec::new()); let malformed_secret_key = BfvSecretKey { s: Vec::new() }; keygen_bounded_noise_from_seed(&insufficient, b"").assert_err("must not be empty"); encrypt_bounded_noise_from_seed( &insufficient, &malformed_public_key, &[insufficient.plaintext_modulus], b"bfv-rounded-narrow-invalid-plaintext", ) .assert_err("exceeds plaintext modulus"); encrypt_bounded_noise_from_seed(&insufficient, &malformed_public_key, &[0], b"") .assert_err("must not be empty"); galois_key_bounded_noise_from_seed( &insufficient, &malformed_secret_key, 0, b"bfv-rounded-narrow-galois-keygen", ) .assert_err("automorphism power"); assert_errors_contain!( "must not be empty"; galois_key_bounded_noise_from_seed(&insufficient, &malformed_secret_key, 1, b""), rotation_key_bounded_noise_from_seed(&insufficient, &malformed_public_key, 1, b""), ); bounded_bootstrap_key_from_seed( &insufficient, &malformed_public_key, "", 1, b"bfv-rounded-narrow-bootstrap-keygen", ) .assert_err("bootstrap key id"); bounded_bootstrap_key_from_seed( &insufficient, &malformed_public_key, "bounded-noise-capacity-keygen", 0, b"bfv-rounded-narrow-bootstrap-keygen", ) .assert_err("greater than zero"); bounded_bootstrap_key_from_seed( &insufficient, &malformed_public_key, "bounded-noise-capacity-keygen", 1, b"", ) .assert_err("must not be empty"); let zero_refresh = zero_ciphertext(&insufficient); let key_switch_entry = test_relinearization_entry(zero_poly(&insufficient), zero_poly(&insufficient)); let relinearization_key = test_relinearization_key(vec![key_switch_entry.clone()]); let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); let malformed_rotation_key = test_rotation_key(1, malformed_ciphertext.clone()); let malformed_bootstrap_transcript_key = bootstrap_key_with_rounds( "bounded-noise-capacity-malformed-bootstrap", 1, &malformed_ciphertext, vec![malformed_ciphertext.clone()], ); let invalid_key_id_bootstrap = bootstrap_key_with_rounds("", 1, &zero_refresh, vec![zero_refresh.clone()]); bootstrap_ciphertext_bounded_noise_round( &insufficient, &invalid_key_id_bootstrap, &malformed_ciphertext, 0, ) .assert_err("bootstrap key id"); let round_request_bootstrap = bootstrap_key_with_rounds( "bounded-noise-capacity-bootstrap-rounds", 1, &zero_refresh, vec![zero_refresh.clone()], ); bootstrap_ciphertext_bounded_noise_round( &insufficient, &round_request_bootstrap, &malformed_ciphertext, 1, ) .assert_err("round index 1"); bootstrap_ciphertext_bounded_noise_rounds( &insufficient, &round_request_bootstrap, &malformed_ciphertext, 2, ) .assert_err("rounds 2"); validate_rotation_key_bounded_noise_zero_refresh_transcript( &insufficient, &malformed_public_key, &malformed_rotation_key, b"bfv-rounded-narrow-rotation-transcript", ) .assert_fresh_capacity_err(); validate_bounded_bootstrap_transcript( &insufficient, &malformed_public_key, &malformed_bootstrap_transcript_key, b"bfv-rounded-narrow-bootstrap-transcript", ) .assert_fresh_capacity_err(); let malformed_relinearization_key = test_relinearization_key(Vec::new()); let malformed_rns_chain = BfvRnsModulusChain { moduli: Vec::new() }; multiply_ciphertexts_bounded_noise( &insufficient, &malformed_relinearization_key, &malformed_ciphertext, &malformed_ciphertext, ) .assert_fresh_capacity_err(); multiply_ciphertexts_bounded_noise_rns_exact( &insufficient, &malformed_rns_chain, &malformed_relinearization_key, &malformed_ciphertext, &malformed_ciphertext, ) .assert_fresh_capacity_err(); multiply_ciphertexts_bounded_noise_rns_basis_extension_exact( &insufficient, &malformed_rns_chain, &malformed_rns_chain, &malformed_relinearization_key, &malformed_ciphertext, &malformed_ciphertext, ) .assert_fresh_capacity_err(); let malformed_bundle = test_relinearization_bundle(malformed_relinearization_key); malformed_bundle .validate_bounded_noise_refresh_transcripts(&insufficient, &public_key, &[], None) .assert_fresh_capacity_err(); let malformed_secret_key = BfvSecretKey { s: Vec::new() }; decrypt_bounded_noise(&insufficient, &malformed_secret_key, &malformed_ciphertext) .assert_err("ciphertext c0 length"); decrypt_bounded_noise(&insufficient, &malformed_secret_key, &zero_refresh) .assert_fresh_capacity_err(); decrypt_with_bounded_noise_profile(&insufficient, &malformed_secret_key, &zero_refresh) .assert_fresh_capacity_err(); validate_ciphertext_bounded_noise( &insufficient, &malformed_secret_key, &zero_refresh, 0, "narrow rounded ciphertext", ) .assert_fresh_capacity_err(); let bundle = test_relinearization_bundle(relinearization_key.clone()); bundle .validate_bounded_noise_zero_refreshes(&insufficient, &malformed_secret_key) .assert_fresh_capacity_err(); bundle .validate_bounded_noise_secret_key_consistency(&insufficient, &malformed_secret_key) .assert_fresh_capacity_err(); let galois_key = test_galois_key(3, vec![key_switch_entry.clone()]); let invalid_galois_metadata_key = test_galois_key(0, vec![key_switch_entry.clone()]); let duplicate_galois_keys = vec![ test_galois_key(1, vec![key_switch_entry.clone()]), test_galois_key(1, vec![key_switch_entry]), ]; assert_call_errors_contain!( "exceeds plaintext modulus"; ( &insufficient, &malformed_ciphertext, insufficient.plaintext_modulus, ); add_plain_scalar_bounded_noise, multiply_plain_scalar_bounded_noise, ); assert_errors_contain!( "exceeds plaintext modulus"; multiply_plaintext_polynomial_bounded_noise( &insufficient, &malformed_ciphertext, &[insufficient.plaintext_modulus], ), multiply_plaintext_polynomial_bounded_noise_rns_exact( &insufficient, &malformed_rns_chain, &malformed_ciphertext, &[insufficient.plaintext_modulus], ), bfv_multiply_plain_scalar_bounded_noise_output_bound( &insufficient, 0, insufficient.plaintext_modulus, ), bfv_multiply_plaintext_polynomial_bounded_noise_output_bound( &insufficient, 0, &[insufficient.plaintext_modulus], ), ); let invalid_relinearization_metadata_key = test_relinearization_key(Vec::new()); bfv_multiply_bounded_noise_output_bound( &insufficient, &invalid_relinearization_metadata_key, 0, 0, ) .assert_err("relinearization key"); bfv_galois_key_switch_bounded_noise_output_bound( &insufficient, &invalid_galois_metadata_key, 0, ) .assert_err("automorphism power"); bounded_packed_rotate_output_bound(&insufficient, &duplicate_galois_keys, 0, 0) .assert_err("non-zero rotation_steps"); bounded_packed_rotate_output_bound(&insufficient, &duplicate_galois_keys, 0, 1) .assert_err("duplicate Galois key"); assert_errors_contain!( "automorphism power"; apply_galois_automorphism_ciphertext_bounded_noise( &insufficient, &invalid_galois_metadata_key, &malformed_ciphertext, ), apply_galois_automorphism_ciphertext_bounded_noise_rns_exact( &insufficient, &malformed_rns_chain, &invalid_galois_metadata_key, &malformed_ciphertext, ), apply_galois_automorphism_ciphertext_bounded_noise_rns_basis_extension_exact( &insufficient, &malformed_rns_chain, &malformed_rns_chain, &invalid_galois_metadata_key, &malformed_ciphertext, ), ); rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise( &insufficient, &duplicate_galois_keys, &malformed_ciphertext, 0, ) .assert_err("non-zero rotation_steps"); assert_errors_contain!( "duplicate Galois key"; rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise( &insufficient, &duplicate_galois_keys, &malformed_ciphertext, 1, ), rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_rns_exact( &insufficient, &malformed_rns_chain, &duplicate_galois_keys, &malformed_ciphertext, 1, ), rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_rns_basis_extension_exact( &insufficient, &malformed_rns_chain, &malformed_rns_chain, &duplicate_galois_keys, &malformed_ciphertext, 1, ), ); apply_galois_automorphism_ciphertext_bounded_noise( &insufficient, &galois_key, &malformed_ciphertext, ) .assert_fresh_capacity_err(); let rotation_key = test_rotation_key(1, zero_refresh.clone()); assert_errors_contain!( "full slot cycle"; rotate_ciphertext_slots_left_bounded_noise( &insufficient, &rotation_key, std::slice::from_ref(&malformed_ciphertext), ), rotate_ciphertext_slots_left_bounded_noise_rns_exact( &insufficient, &malformed_rns_chain, &rotation_key, std::slice::from_ref(&malformed_ciphertext), ), bounded_rotate_output_bounds(&insufficient, &rotation_key, &[0]), ); rotate_ciphertext_slots_left_bounded_noise( &insufficient, &rotation_key, &[malformed_ciphertext.clone(), malformed_ciphertext.clone()], ) .assert_fresh_capacity_err(); let bootstrap_key = bootstrap_key_with_rounds( "bounded-noise-capacity-bootstrap", 1, &zero_refresh, vec![zero_refresh.clone()], ); bounded_output_bound(&insufficient, &bootstrap_key, 0).assert_err("FullBootstrapV1"); let malformed_full_bootstrap_artifacts = test_empty_artifacts(); assert_errors_contain!( "FullBootstrapV1"; execution_prefix_trace_bounded_output_bounds( &insufficient, &bootstrap_key, &malformed_full_bootstrap_artifacts, &[], 0, ), bounded_execution_prefix_trace( &insufficient, &bootstrap_key, &malformed_full_bootstrap_artifacts, &[], &malformed_ciphertext, ), ); validate_rotation_key_bounded_noise_zero_refresh( &insufficient, &malformed_secret_key, &rotation_key, ) .assert_fresh_capacity_err(); validate_bootstrap_key_bounded_noise_zero_refreshes( &insufficient, &malformed_secret_key, &bootstrap_key, ) .assert_fresh_capacity_err(); let full_bootstrap_material = CircuitMaterial { circuit_id: "wrong-bfv-full-bootstrap-circuit".to_owned(), parameter_digest: Hash::new(b"bounded-full-bootstrap-parameter-digest"), rns_modulus_chain_digest: Hash::new(b"bounded-full-bootstrap-rns-digest"), key_switch_decomposition_chain_digest: Hash::new( b"bounded-full-bootstrap-key-switch-digest", ), centered_scale_round_source_chain_digest: Hash::new( b"bounded-full-bootstrap-centered-scale-round-source", ), coefficient_to_slot_key_digest: Hash::new(b"bounded-full-bootstrap-coefficient-to-slot"), slot_to_coefficient_key_digest: Hash::new(b"bounded-full-bootstrap-slot-to-coefficient"), blind_rotation_key_digest: Hash::new(b"bounded-full-bootstrap-blind-rotation"), sample_extraction_key_digest: Hash::new(b"bounded-full-bootstrap-sample-extraction"), accumulator_digest: Hash::new(b"bounded-full-bootstrap-accumulator"), proof_public_input_schema_digest: Hash::new(b"bounded-full-bootstrap-proof-schema"), arithmetic_air_constraint_system_artifact_digest: Hash::new( b"bounded-full-bootstrap-air-constraint-system", ), proof_key_pair_commitment: Hash::new(b"bounded-full-bootstrap-proof-key-pair"), prover_key_digest: Hash::new(b"bounded-full-bootstrap-prover-key"), prover_key_material_commitment: Hash::new(b"bounded-full-bootstrap-prover-material"), verifier_key_digest: Hash::new(b"bounded-full-bootstrap-verifier-key"), verifier_key_material_commitment: Hash::new(b"bounded-full-bootstrap-verifier-material"), max_bootstrap_depth: 1, }; let wrong_circuit_full_bootstrap_key = BfvBootstrapKey { mode: BfvBootstrapKeyMode::FullBootstrapV1, key_id: "bounded-noise-capacity-full-bootstrap".to_string(), max_refresh_rounds: 0, public_key_digest: Some(Hash::new(b"bounded-full-bootstrap-public-key")), zero_refresh: test_ciphertext(Vec::new(), Vec::new()), round_refreshes: Vec::new(), full_bootstrap_material: Some(full_bootstrap_material), }; assert_errors_contain!( "circuit id"; bounded_output_bound( &insufficient, &wrong_circuit_full_bootstrap_key, 0, ), bounded_full_bootstrap( &insufficient, &wrong_circuit_full_bootstrap_key, &malformed_ciphertext, ), ); let affine = test_affine_circuit(vec![vec![1]], vec![0]); let invalid_affine = test_affine_circuit(vec![vec![insufficient.plaintext_modulus]], vec![0]); assert_errors_contain!( "exceeds plaintext modulus"; evaluate_affine_circuit_bounded_noise_rns_exact( &insufficient, &malformed_rns_chain, &invalid_affine, core::slice::from_ref(&malformed_ciphertext), ), bounded_affine_output_bounds(&insufficient, &invalid_affine, &[0]), ); bfv_bootstrap_refresh_bounded_noise_output_bound(&insufficient, 0, 0) .assert_err("at least one round"); bounded_bootstrap_output_bound(&insufficient, &invalid_key_id_bootstrap, 0, 1) .assert_err("bootstrap key id"); bounded_bootstrap_output_bound(&insufficient, &round_request_bootstrap, 0, 2) .assert_err("rounds 2"); let invalid_full_bootstrap_transform = test_linear_transform( insufficient.polynomial_degree, insufficient.polynomial_degree, Vec::new(), ); bfv_full_bootstrap_linear_transform_bounded_noise_output_bound_v1( &insufficient, &[], &invalid_full_bootstrap_transform, 0, ) .assert_err("requires at least one diagonal"); let valid_full_bootstrap_transform = test_linear_transform( insufficient.polynomial_degree, insufficient.polynomial_degree, vec![BfvFullBootstrapLinearTransformDiagonalV1 { rotation_steps: 0, plaintext: encode_packed_plaintext_slots( &insufficient, &vec![1; insufficient.degree()], ) .unwrap(), }], ); bfv_full_bootstrap_linear_transform_bounded_noise_output_bound_v1( &insufficient, &[], &valid_full_bootstrap_transform, 0, ) .assert_fresh_capacity_err(); let invalid_full_bootstrap_sample = test_sample_extraction( insufficient.polynomial_degree, BFV_FULL_BOOTSTRAP_CIPHERTEXT_COMPONENT_COUNT_V1, insufficient.polynomial_degree, BFV_FULL_BOOTSTRAP_CIPHERTEXT_COMPONENT_COUNT_V1, ); assert_errors_contain!( "less than polynomial_degree"; bfv_full_bootstrap_raw_sample_extraction_bounded_noise_output_bound_v1( &insufficient, invalid_full_bootstrap_sample, 0, ), apply_sample_extract_bounded_raw_lwe( &insufficient, &malformed_ciphertext, invalid_full_bootstrap_sample, ), ); let invalid_full_bootstrap_switch_key = ExtractionSwitchKey { sample_extraction: invalid_full_bootstrap_sample, coefficient_entries: Vec::new(), }; sample_extract_switch_key_bounded_output_bound( &insufficient, &invalid_full_bootstrap_switch_key, 0, ) .assert_err("less than polynomial_degree"); let valid_full_bootstrap_sample = SampleExtraction { extracted_coefficient_index: 0, ..invalid_full_bootstrap_sample }; apply_sample_extract_bounded_raw_lwe( &insufficient, &malformed_ciphertext, valid_full_bootstrap_sample, ) .assert_fresh_capacity_err(); let metadata_only_full_bootstrap_switch_key = ExtractionSwitchKey { sample_extraction: valid_full_bootstrap_sample, coefficient_entries: (0..insufficient.degree()) .map( |index| BfvFullBootstrapSampleExtractionSwitchKeyCoefficientV1 { secret_coefficient_index: u16::try_from(index).unwrap(), entries: Vec::new(), }, ) .collect(), }; sample_extract_switch_key_bounded_output_bound( &insufficient, &metadata_only_full_bootstrap_switch_key, 0, ) .assert_fresh_capacity_err(); let invalid_full_bootstrap_raw_sample = test_raw_sample( insufficient.polynomial_degree, 1, vec![1; insufficient.degree()], ); assert_errors_contain!( "less than polynomial_degree"; repack_bfv_full_bootstrap_raw_sample_as_bounded_noise_coefficient_zero_ciphertext_v1( &insufficient, &invalid_full_bootstrap_raw_sample, ), raw_sample_coefficient_zero_repack_bounded_output_bound( &insufficient, &invalid_full_bootstrap_raw_sample, 0, ), decrypt_bfv_full_bootstrap_raw_extracted_sample_with_bounded_noise_profile_v1( &insufficient, &malformed_secret_key, &invalid_full_bootstrap_raw_sample, ), apply_sample_extract_bounded_switch_key_registered_rns_exact( &insufficient, &metadata_only_full_bootstrap_switch_key, &invalid_full_bootstrap_raw_sample, ), ); let valid_full_bootstrap_raw_sample = RawExtractedSample { source_coefficient_index: 0, ..invalid_full_bootstrap_raw_sample }; let mismatched_full_bootstrap_raw_sample = RawExtractedSample { source_coefficient_index: 1, ..valid_full_bootstrap_raw_sample.clone() }; apply_sample_extract_bounded_switch_key_registered_rns_exact( &insufficient, &metadata_only_full_bootstrap_switch_key, &mismatched_full_bootstrap_raw_sample, ) .assert_err("does not match raw sample source_coefficient_index"); repack_bfv_full_bootstrap_raw_sample_as_bounded_noise_coefficient_zero_ciphertext_v1( &insufficient, &valid_full_bootstrap_raw_sample, ) .assert_fresh_capacity_err(); raw_sample_coefficient_zero_repack_bounded_output_bound( &insufficient, &valid_full_bootstrap_raw_sample, 0, ) .assert_fresh_capacity_err(); decrypt_bfv_full_bootstrap_raw_extracted_sample_with_bounded_noise_profile_v1( &insufficient, &malformed_secret_key, &valid_full_bootstrap_raw_sample, ) .assert_fresh_capacity_err(); apply_sample_extract_bounded_switch_key_registered_rns_exact( &insufficient, &metadata_only_full_bootstrap_switch_key, &valid_full_bootstrap_raw_sample, ) .assert_fresh_capacity_err(); bfv_add_bounded_noise_output_bound(&insufficient, &[0, 0]).assert_fresh_capacity_err(); bfv_subtract_bounded_noise_output_bound(&insufficient, 0, 0).assert_fresh_capacity_err(); bfv_add_plain_bounded_noise_output_bound(&insufficient, 0).assert_fresh_capacity_err(); bfv_multiply_plain_scalar_bounded_noise_output_bound(&insufficient, 0, 1) .assert_fresh_capacity_err(); bfv_multiply_plaintext_polynomial_bounded_noise_output_bound(&insufficient, 0, &[1]) .assert_fresh_capacity_err(); bfv_multiply_bounded_noise_output_bound(&insufficient, &relinearization_key, 0, 0) .assert_fresh_capacity_err(); bfv_galois_key_switch_bounded_noise_output_bound(&insufficient, &galois_key, 0) .assert_fresh_capacity_err(); bounded_packed_rotate_output_bound(&insufficient, &[galois_key], 0, 1) .assert_fresh_capacity_err(); bounded_affine_output_bounds(&insufficient, &affine, &[0]).assert_fresh_capacity_err(); bounded_rotate_output_bounds(&insufficient, &rotation_key, &[0, 0]).assert_fresh_capacity_err(); bfv_bootstrap_refresh_bounded_noise_output_bound(&insufficient, 0, 1) .assert_fresh_capacity_err(); bounded_bootstrap_output_bound(&insufficient, &bootstrap_key, 0, 1).assert_fresh_capacity_err(); let malformed_bootstrap_key = bootstrap_key_with_rounds( "malformed-bounded-noise-capacity-bootstrap", 1, &test_ciphertext(Vec::new(), Vec::new()), Vec::new(), ); bounded_bootstrap_output_bound(&insufficient, &malformed_bootstrap_key, 0, 1) .assert_fresh_capacity_err(); });
bfv_logical_case!(#[test] sync bounded_noise_bfv_addition_tracks_noise_bound, "bounded_noise_bfv_addition_tracks_noise_bound", 49, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "54a36663f1d81101035c7c9d5b8e9cedfa16281e2e8383b5807ef7337d78a980", "5be8fb9f5129a1947daa541523cfc79091303d45e37c2923520695957c6ff282", 1 => { let params = params(); let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let add_bound = bfv_add_bounded_noise_output_bound(&params, &[fresh_bound, fresh_bound]).unwrap(); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-rounded-add-keygen").unwrap(); let lhs = encrypt_bounded_noise_from_seed(&params, &public_key, &[13, 42], b"bfv-rounded-add-lhs") .unwrap(); let rhs = encrypt_bounded_noise_from_seed(&params, &public_key, &[250, 7], b"bfv-rounded-add-rhs") .unwrap(); let sum = add_ciphertexts(&params, &lhs, &rhs).unwrap(); let plaintext = decrypt_bounded_noise(&params, &secret_key, &sum).unwrap(); assert_eq!(&plaintext[..2], &[7, 49]); validate_ciphertext_bounded_noise(&params, &secret_key, &sum, add_bound, "rounded add output") .unwrap(); let capacity = rounded_plaintext_decoding_capacity(&params).unwrap(); bfv_add_bounded_noise_output_bound(&params, &[capacity + 1]) .assert_err("bounded-noise add input[0] bound"); bfv_add_bounded_noise_output_bound(&params, &[fresh_bound]) .assert_err("at least two input bounds"); bfv_add_bounded_noise_output_bound(&params, &[capacity, 1]) .assert_err("rounded decoding capacity"); });
bfv_logical_case!(#[test] sync bounded_noise_bfv_plain_operations_track_noise_bounds, "bounded_noise_bfv_plain_operations_track_noise_bounds", 50, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "98f579b8bbbdae09d7750a7b9e979bc6c7d26b334ecec8dceac87454b0b538f3", "f62506f1bdfccd3f42a1cde92d285c37946f9210df2840fc74cb19faa3fb1e22", 4 => { let params = params(); let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-rounded-plain-ops-keygen").unwrap(); let lhs = encrypt_bounded_noise_from_seed( &params, &public_key, &[13, 42], b"bfv-rounded-plain-ops-lhs", ) .unwrap(); let rhs = encrypt_bounded_noise_from_seed( &params, &public_key, &[250, 7], b"bfv-rounded-plain-ops-rhs", ) .unwrap(); let difference = subtract_ciphertexts(&params, &lhs, &rhs).unwrap(); let difference_bound = bfv_subtract_bounded_noise_output_bound(&params, fresh_bound, fresh_bound).unwrap(); assert_eq!( &decrypt_bounded_noise(&params, &secret_key, &difference).unwrap()[..2], &[19, 35] ); validate_ciphertext_bounded_noise( &params, &secret_key, &difference, difference_bound, "rounded subtract output", ) .unwrap(); let add_plain = add_plain_scalar_bounded_noise(&params, &difference, 5).unwrap(); let add_plain_bound = bfv_add_plain_bounded_noise_output_bound(&params, difference_bound).unwrap(); assert_eq!( &decrypt_bounded_noise(&params, &secret_key, &add_plain).unwrap()[..2], &[24, 35] ); validate_ciphertext_bounded_noise( &params, &secret_key, &add_plain, add_plain_bound, "rounded add-plain output", ) .unwrap(); let scaled = multiply_plain_scalar_bounded_noise(&params, &add_plain, 3).unwrap(); let scaled_bound = bfv_multiply_plain_scalar_bounded_noise_output_bound(&params, add_plain_bound, 3).unwrap(); assert_eq!( &decrypt_bounded_noise(&params, &secret_key, &scaled).unwrap()[..2], &[72, 105] ); validate_ciphertext_bounded_noise( &params, &secret_key, &scaled, scaled_bound, "rounded multiply-plain-scalar output", ) .unwrap(); let mask = [1, 1]; let polynomial_product = multiply_plaintext_polynomial(&params, &scaled, &mask).unwrap(); let polynomial_bound = bfv_multiply_plaintext_polynomial_bounded_noise_output_bound(&params, scaled_bound, &mask) .unwrap(); assert_eq!( &decrypt_bounded_noise(&params, &secret_key, &polynomial_product).unwrap()[..3], &[72, 177, 105] ); validate_ciphertext_bounded_noise( &params, &secret_key, &polynomial_product, polynomial_bound, "rounded multiply-plaintext-polynomial output", ) .unwrap(); let capacity = rounded_plaintext_decoding_capacity(&params).unwrap(); bfv_multiply_plain_scalar_bounded_noise_output_bound(&params, capacity, 2) .assert_err("rounded decoding capacity"); bfv_multiply_plain_scalar_bounded_noise_output_bound( &params, capacity + 1, params.plaintext_modulus, ) .assert_err("bounded-noise multiply-plain-scalar input bound"); bfv_multiply_plain_scalar_bounded_noise_output_bound( &params, scaled_bound, params.plaintext_modulus, ) .assert_err("exceeds plaintext modulus"); bfv_multiply_plaintext_polynomial_bounded_noise_output_bound( &params, capacity + 1, &[params.plaintext_modulus], ) .assert_err("multiply-plaintext-polynomial input bound"); bfv_multiply_plaintext_polynomial_bounded_noise_output_bound( &params, scaled_bound, &[params.plaintext_modulus], ) .assert_err("exceeds plaintext modulus"); let narrow_params = BfvParameters { ciphertext_modulus: params.plaintext_modulus * 3, ..params }; let narrow_ciphertext = zero_ciphertext(&narrow_params); assert_call_errors_contain!( "fresh encryption noise bound"; ( &narrow_params, &narrow_ciphertext, 1, ); add_plain_scalar_bounded_noise, multiply_plain_scalar_bounded_noise, ); });
bfv_logical_case!(#[test] sync bounded_noise_bfv_multiplication_relinearizes_after_scale_rounding, "bounded_noise_bfv_multiplication_relinearizes_after_scale_rounding", 51, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f224289f82b8221f1342ec74b1f7c63d0df5754b410216648ff1e47b070963d9", "e10fe3f462b487c77cd86afb391122d075ece3c59de226c3e5a0c0c44408a920", 1 => { let params = bounded_multiply_params(); let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let (secret_key, public_key, relinearization_key) = keygen_bounded_noise_with_relinearization_from_seed( &params, b"bfv-rounded-multiply-keygen", ) .unwrap(); validate_bounded_noise_relinearization_key_secret_consistency( &params, &secret_key, &relinearization_key, ) .unwrap(); let lhs = encrypt_bounded_noise_from_seed(&params, &public_key, &[3, 5], b"bfv-rounded-multiply-lhs") .unwrap(); let rhs = encrypt_bounded_noise_from_seed( &params, &public_key, &[7, 11], b"bfv-rounded-multiply-rhs", ) .unwrap(); let product = multiply_ciphertexts_bounded_noise(&params, &relinearization_key, &lhs, &rhs).unwrap(); let product_bound = bfv_multiply_bounded_noise_output_bound( &params, &relinearization_key, fresh_bound, fresh_bound, ) .unwrap(); let plaintext = decrypt_bounded_noise(&params, &secret_key, &product).unwrap(); assert_eq!(&plaintext[..3], &[21, 68, 55]); validate_ciphertext_bounded_noise( &params, &secret_key, &product, product_bound, "rounded multiply output", ) .unwrap(); let capacity = rounded_plaintext_decoding_capacity(&params).unwrap(); bfv_multiply_bounded_noise_output_bound(&params, &relinearization_key, capacity, fresh_bound) .assert_err("rounded decoding capacity"); let malformed_relinearization_key = test_relinearization_key(Vec::new()); bfv_multiply_bounded_noise_output_bound( &params, &malformed_relinearization_key, capacity, fresh_bound, ) .assert_err("rounded decoding capacity"); bfv_multiply_bounded_noise_output_bound( &params, &malformed_relinearization_key, fresh_bound, fresh_bound, ) .assert_err("bounded-noise relinearization key"); });
bfv_logical_case!(#[test] sync bounded_noise_bfv_multiplication_rns_exact_matches_scalar_raw_bridge, "bounded_noise_bfv_multiplication_rns_exact_matches_scalar_raw_bridge", 52, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9cccb4c871829f6c28e42d8ab5cc088ef306e68afe81056202b147eb9e7e6c98", "89d0e6e368526af02149374ab5dc3c947ec81b43569155ccb95a2b68ecfcf6b6", 8 => { let params = bounded_multiply_params(); let rns_chain = bounded_multiply_chain(); rns_chain .validate_exact_ciphertext_modulus_negacyclic_product_coverage(&params) .unwrap(); let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let (secret_key, public_key, relinearization_key) = keygen_bounded_noise_with_relinearization_from_seed( &params, b"bfv-rounded-rns-multiply-keygen", ) .unwrap(); let lhs_raw = vec![ params.ciphertext_modulus - 3, 5, 0, 11, params.ciphertext_modulus - 17, 0, 19, 23, ]; let rhs_raw = vec![ 7, params.ciphertext_modulus - 13, 29, 0, 31, params.ciphertext_modulus - 37, 0, 41, ]; assert_eq!( rns_chain .multiply_ciphertext_modulus_centered_polynomials_negacyclic_raw_exact( &params, &lhs_raw, &rhs_raw ) .unwrap(), poly_mul_centered_raw(&params, &lhs_raw, &rhs_raw, "test centered raw product").unwrap() ); let lhs_raw_rns = rns_chain .decompose_centered_ciphertext_modulus_polynomial(&params, &lhs_raw) .unwrap(); let rhs_raw_rns = rns_chain .decompose_centered_ciphertext_modulus_polynomial(&params, &rhs_raw) .unwrap(); let raw_product_rns = rns_chain .multiply_rns_polynomials_negacyclic(&params, &lhs_raw_rns, &rhs_raw_rns) .unwrap(); let reverse_raw_product_rns = rns_chain .multiply_rns_polynomials_negacyclic(&params, &rhs_raw_rns, &lhs_raw_rns) .unwrap(); assert_eq!( rns_chain .scale_round_centered_product_polynomial_exact(&params, &raw_product_rns) .unwrap(), scale_round_raw_product_polynomial( &params, &poly_mul_centered_raw(&params, &lhs_raw, &rhs_raw, "test scale-round product") .unwrap(), ) .unwrap() ); assert_eq!( rns_chain .multiply_ciphertext_modulus_centered_polynomials_negacyclic_scale_round_exact( &params, &lhs_raw, &rhs_raw, ) .unwrap(), rns_chain .scale_round_centered_product_polynomial_exact(&params, &raw_product_rns) .unwrap() ); let raw_product = poly_mul_centered_raw( &params, &lhs_raw, &rhs_raw, "test scale-round product sum a", ) .unwrap(); let reverse_raw_product = poly_mul_centered_raw( &params, &rhs_raw, &lhs_raw, "test scale-round product sum b", ) .unwrap(); assert_eq!( rns_chain .scale_round_add_centered_product_polynomials_exact( &params, &raw_product_rns, &reverse_raw_product_rns, ) .unwrap(), scale_round_raw_product_polynomial( &params, &poly_add_centered_raw( &raw_product, &reverse_raw_product, "test RNS scale-round product sum", ) .unwrap(), ) .unwrap() ); let lhs = encrypt_bounded_noise_from_seed( &params, &public_key, &[3, 5], b"bfv-rounded-rns-multiply-lhs", ) .unwrap(); let rhs = encrypt_bounded_noise_from_seed( &params, &public_key, &[7, 11], b"bfv-rounded-rns-multiply-rhs", ) .unwrap(); let scalar_product = multiply_ciphertexts_bounded_noise(&params, &relinearization_key, &lhs, &rhs).unwrap(); let scaled_c0 = scale_round_raw_product_polynomial( &params, &rns_chain .multiply_ciphertext_modulus_centered_polynomials_negacyclic_raw_exact( &params, &lhs.c0, &rhs.c0, ) .unwrap(), ) .unwrap(); let scaled_c1 = scale_round_raw_product_polynomial( &params, &poly_add_centered_raw( &rns_chain .multiply_ciphertext_modulus_centered_polynomials_negacyclic_raw_exact( &params, &lhs.c0, &rhs.c1, ) .unwrap(), &rns_chain .multiply_ciphertext_modulus_centered_polynomials_negacyclic_raw_exact( &params, &lhs.c1, &rhs.c0, ) .unwrap(), "test RNS raw c1", ) .unwrap(), ) .unwrap(); let scaled_c2 = scale_round_raw_product_polynomial( &params, &rns_chain .multiply_ciphertext_modulus_centered_polynomials_negacyclic_raw_exact( &params, &lhs.c1, &rhs.c1, ) .unwrap(), ) .unwrap(); assert_eq!( relinearize_rns_exact( &params, &rns_chain, &relinearization_key, &scaled_c0, &scaled_c1, &scaled_c2, ) .unwrap(), scalar_product ); let rns_product = multiply_ciphertexts_bounded_noise_rns_exact( &params, &rns_chain, &relinearization_key, &lhs, &rhs, ) .unwrap(); assert_eq!(rns_product, scalar_product); let decomposition_chain = test_rns_chain(rns_chain.moduli[..2].to_vec()); let basis_extension_product = multiply_ciphertexts_bounded_noise_rns_basis_extension_exact( &params, &decomposition_chain, &rns_chain, &relinearization_key, &lhs, &rhs, ) .unwrap(); assert_eq!(basis_extension_product, scalar_product); multiply_ciphertexts_bounded_noise_registered_rns_basis_extension_exact( &params, &relinearization_key, &lhs, &rhs, ) .assert_err("not registered"); let product_bound = bfv_multiply_bounded_noise_output_bound( &params, &relinearization_key, fresh_bound, fresh_bound, ) .unwrap(); let plaintext = decrypt_bounded_noise(&params, &secret_key, &rns_product).unwrap(); assert_eq!(&plaintext[..3], &[21, 68, 55]); validate_ciphertext_bounded_noise( &params, &secret_key, &rns_product, product_bound, "rounded RNS multiply output", ) .unwrap(); let too_narrow_chain = test_rns_chain(vec![4_292_018_177]); multiply_ciphertexts_bounded_noise_rns_exact( &params, &too_narrow_chain, &relinearization_key, &lhs, &rhs, ) .assert_err("does not cover"); multiply_ciphertexts_bounded_noise_registered_rns_basis_extension_exact( &params, &relinearization_key, &lhs, &rhs, ) .assert_err("not registered"); });
bfv_logical_case!(#[test] sync bounded_noise_bfv_galois_key_switch_matches_plaintext_automorphism, "bounded_noise_bfv_galois_key_switch_matches_plaintext_automorphism", 53, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "7c806a6a4fa4725d33ff8a302fb5a8d46cdc7a54d3e4d3184a0d066f288e9ecf", "53f00eb28731876da5f7cfc79fc97dab5ab74d4d9be1c8b37af7af163574151c", 4 => { let params = bounded_multiply_params(); let rns_chain = bounded_multiply_chain(); let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-rounded-galois-keygen").unwrap(); let plaintext = vec![1, 2, 3, 4, 5, 6, 7, 8]; let ciphertext = encrypt_bounded_noise_from_seed( &params, &public_key, &plaintext, b"bfv-rounded-galois-ciphertext", ) .unwrap(); let galois_key = galois_key_bounded_noise_from_seed( &params, &secret_key, 3, b"bfv-rounded-galois-switch-key", ) .unwrap(); validate_bounded_noise_galois_key_secret_consistency(&params, &secret_key, &galois_key) .unwrap(); let transformed = apply_galois_automorphism_ciphertext_bounded_noise(&params, &galois_key, &ciphertext) .unwrap(); assert_ne!(transformed, ciphertext); let rns_transformed = apply_galois_automorphism_ciphertext_bounded_noise_rns_exact( &params, &rns_chain, &galois_key, &ciphertext, ) .unwrap(); assert_eq!(rns_transformed, transformed); let decomposition_chain = test_rns_chain(rns_chain.moduli[..2].to_vec()); let basis_extension_transformed = apply_galois_automorphism_ciphertext_bounded_noise_rns_basis_extension_exact( &params, &decomposition_chain, &rns_chain, &galois_key, &ciphertext, ) .unwrap(); assert_eq!(basis_extension_transformed, transformed); apply_galois_automorphism_ciphertext_bounded_noise_registered_rns_basis_extension_exact( &params, &galois_key, &ciphertext, ) .assert_err("not registered"); let expected_encoded = apply_galois_automorphism_poly( &params, &encode_rounded_plaintext(&params, &plaintext).unwrap(), 3, ) .unwrap(); let expected_plaintext = decode_rounded_plaintext(&params, &expected_encoded).unwrap(); let decrypted = decrypt_bounded_noise(&params, &secret_key, &transformed).unwrap(); assert_eq!(decrypted, expected_plaintext); let output_bound = bfv_galois_key_switch_bounded_noise_output_bound(&params, &galois_key, fresh_bound) .unwrap(); validate_ciphertext_bounded_noise( &params, &secret_key, &transformed, output_bound, "rounded Galois output", ) .unwrap(); let malformed_galois_key = test_galois_key(3, Vec::new()); let capacity = rounded_plaintext_decoding_capacity(&params).unwrap(); bfv_galois_key_switch_bounded_noise_output_bound(&params, &malformed_galois_key, capacity + 1) .assert_err("bounded-noise Galois key-switch input bound"); bfv_galois_key_switch_bounded_noise_output_bound(&params, &malformed_galois_key, fresh_bound) .assert_err("Galois key"); let mut tampered = galois_key.clone(); tampered.entries[0].b[0] = add_mod_u64(tampered.entries[0].b[0], 2, params.ciphertext_modulus); validate_bounded_noise_galois_key_secret_consistency(&params, &secret_key, &tampered) .assert_err("bounded-noise Galois key"); });
bfv_logical_case!(#[test] sync bounded_noise_outer_rotate_left_refreshes_slots_and_tracks_bounds, "bounded_noise_outer_rotate_left_refreshes_slots_and_tracks_bounds", 54, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e9f13d8c0de98678bb3bbed68899633ff5705a7098bd0d4713c41cfebe5f68e0", "993071978b97b9127c6bf6a0450fd5a69f9de40d5ffd9829371c54578cacb4f3", 3 => { let params = bounded_multiply_params(); let rns_chain = bounded_multiply_chain(); rns_chain .validate_exact_ciphertext_modulus_addition_coverage(&params) .unwrap(); let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-rounded-outer-rotate-keygen").unwrap(); let slots = [10_u64, 20, 30] .iter() .enumerate() .map(|(index, &value)| { encrypt_bounded_noise_from_seed( &params, &public_key, &[value], format!("bfv-rounded-outer-rotate-slot-{index}").as_bytes(), ) .unwrap() }) .collect::<Vec<_>>(); let rotation_key = rotation_key_bounded_noise_from_seed( &params, &public_key, 1, b"bfv-rounded-outer-rotate-refresh", ) .unwrap(); validate_rotation_key_bounded_noise_zero_refresh(&params, &secret_key, &rotation_key).unwrap(); validate_rotation_key_bounded_noise_zero_refresh_transcript( &params, &public_key, &rotation_key, b"bfv-rounded-outer-rotate-refresh", ) .unwrap(); validate_rotation_key_bounded_noise_zero_refresh_transcript( &params, &public_key, &rotation_key, b"bfv-rounded-outer-rotate-wrong-refresh", ) .assert_err("bounded-noise rotation key"); let mut inert_rotation_key = rotation_key.clone(); inert_rotation_key.zero_refresh = zero_ciphertext(&params); validate_rotation_key(&params, &inert_rotation_key).unwrap(); validate_rotation_key_bounded_noise_zero_refresh(&params, &secret_key, &inert_rotation_key) .assert_err("rotation key zero_refresh must not be an all-zero ciphertext"); validate_rotation_key_bounded_noise_zero_refresh_transcript( &params, &public_key, &inert_rotation_key, b"bfv-rounded-outer-rotate-refresh", ) .assert_err("bounded-noise rotation key zero_refresh must not be an all-zero ciphertext"); assert_errors_contain!( "rotation key zero_refresh must not be an all-zero ciphertext"; rotate_ciphertext_slots_left_bounded_noise(&params, &inert_rotation_key, &slots), rotate_ciphertext_slots_left_bounded_noise_rns_exact( &params, &rns_chain, &inert_rotation_key, &slots, ), bounded_rotate_output_bounds( &params, &inert_rotation_key, &[fresh_bound; 3], ), ); let rotated = rotate_ciphertext_slots_left_bounded_noise(&params, &rotation_key, &slots).unwrap(); let rns_rotated = rotate_ciphertext_slots_left_bounded_noise_rns_exact( &params, &rns_chain, &rotation_key, &slots, ) .unwrap(); assert_eq!(rns_rotated, rotated); assert_ne!(rotated, slots); let output_bounds = bounded_rotate_output_bounds(&params, &rotation_key, &[fresh_bound; 3]).unwrap(); let plaintexts = rotated .iter() .zip(&output_bounds) .map(|(slot, &bound)| { validate_ciphertext_bounded_noise( &params, &secret_key, slot, bound, "bounded-noise outer rotation output", ) .unwrap() .plaintext[0] }) .collect::<Vec<_>>(); assert_eq!(plaintexts, vec![20, 30, 10]); let mut nonzero_rotation = rotation_key.clone(); nonzero_rotation.zero_refresh = add_plain_scalar_bounded_noise(&params, &nonzero_rotation.zero_refresh, 1).unwrap(); validate_rotation_key_bounded_noise_zero_refresh(&params, &secret_key, &nonzero_rotation) .assert_err("zero_refresh"); let malformed_rotation_key = test_rotation_key(1, test_ciphertext(Vec::new(), Vec::new())); let capacity = rounded_plaintext_decoding_capacity(&params).unwrap(); bounded_rotate_output_bounds( &params, &malformed_rotation_key, &[capacity + 1, fresh_bound, fresh_bound], ) .assert_err("bounded-noise RotateLeft input[0] bound"); let malformed_full_cycle_key = test_rotation_key(3, test_ciphertext(Vec::new(), Vec::new())); bounded_rotate_output_bounds(&params, &malformed_full_cycle_key, &[fresh_bound; 3]) .assert_err("full slot cycle"); bounded_rotate_output_bounds(&params, &malformed_rotation_key, &[fresh_bound; 3]) .assert_err("ciphertext"); let full_cycle_key = rotation_key_bounded_noise_from_seed( &params, &public_key, 3, b"bfv-rounded-outer-rotate-full-cycle", ) .unwrap(); bounded_rotate_output_bounds(&params, &full_cycle_key, &[fresh_bound; 3]) .assert_err("full slot cycle"); let too_narrow_chain = test_rns_chain(vec![4_292_018_177]); rotate_ciphertext_slots_left_bounded_noise_rns_exact( &params, &too_narrow_chain, &rotation_key, &slots, ) .assert_err("does not cover"); });
bfv_logical_case!(#[test] sync bounded_noise_packed_rotate_left_tracks_galois_schedule, "bounded_noise_packed_rotate_left_tracks_galois_schedule", 55, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "b571b012a4d3a578187ae51cc83e2135c1b9fb4e056ced6418447809558ede46", "39651de8a12f22421d1621d8ff96236331191fe16125c094e51d4d22a15f0d19", 5 => { let params = bounded_noise_packed_params(); let rns_chain = bounded_multiply_chain(); validate_rns_exact_evaluator_chain(&params, &rns_chain).unwrap(); let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-rounded-packed-keygen").unwrap(); let slots = (0..params.degree()) .map(|index| u64::try_from(index + 1).unwrap() % params.plaintext_modulus) .collect::<Vec<_>>(); let packed_plaintext = encode_packed_plaintext_slots(&params, &slots).unwrap(); let ciphertext = encrypt_bounded_noise_from_seed( &params, &public_key, &packed_plaintext, b"bfv-rounded-packed-ciphertext", ) .unwrap(); let identity_mask = encode_packed_plaintext_slots(&params, &vec![1; params.degree()]).unwrap(); let identity_masked = multiply_plaintext_polynomial_bounded_noise(&params, &ciphertext, &identity_mask).unwrap(); let identity_bound = bfv_multiply_plaintext_polynomial_bounded_noise_output_bound( &params, fresh_bound, &identity_mask, ) .unwrap(); let identity_profile = validate_ciphertext_bounded_noise( &params, &secret_key, &identity_masked, identity_bound, "rounded packed identity-mask output", ) .unwrap(); assert_eq!( decode_packed_plaintext_slots(&params, &identity_profile.plaintext).unwrap(), slots ); let powers = packed_left_rotation_galois_automorphism_powers(&params, 1).unwrap(); assert!(powers.len() > 1); let galois_keys = powers .iter() .map(|&power| { galois_key_bounded_noise_from_seed( &params, &secret_key, power, b"bfv-rounded-packed-galois-key", ) .unwrap() }) .collect::<Vec<_>>(); let rotated = rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise( &params, &galois_keys, &ciphertext, 1, ) .unwrap(); let rns_rotated = rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_rns_exact( &params, &rns_chain, &galois_keys, &ciphertext, 1, ) .unwrap(); assert_eq!(rns_rotated, rotated); let decomposition_chain = test_rns_chain(rns_chain.moduli[..2].to_vec()); let basis_extension_rotated = rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_rns_basis_extension_exact( &params, &decomposition_chain, &rns_chain, &galois_keys, &ciphertext, 1, ) .unwrap(); assert_eq!(basis_extension_rotated, rotated); rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_registered_rns_basis_extension_exact( &params, &galois_keys, &ciphertext, 1, ).assert_err("not registered"); let output_bound = bounded_packed_rotate_output_bound(&params, &galois_keys, fresh_bound, 1).unwrap(); let profile = validate_ciphertext_bounded_noise( &params, &secret_key, &rotated, output_bound, "rounded packed RotateLeft output", ) .unwrap(); let rotated_slots = decode_packed_plaintext_slots(&params, &profile.plaintext).unwrap(); let mut expected_slots = slots; expected_slots.rotate_left(1); assert_eq!(rotated_slots, expected_slots); let malformed_galois_key = test_galois_key(3, Vec::new()); let capacity = rounded_plaintext_decoding_capacity(&params).unwrap(); bounded_packed_rotate_output_bound( &params, core::slice::from_ref(&malformed_galois_key), capacity + 1, 1, ) .assert_err("bounded-noise packed RotateLeft input bound"); bounded_packed_rotate_output_bound( &params, core::slice::from_ref(&malformed_galois_key), fresh_bound, u32::from(params.polynomial_degree), ) .assert_err("full slot cycle"); bounded_packed_rotate_output_bound( &params, core::slice::from_ref(&malformed_galois_key), fresh_bound, 1, ) .assert_err("Galois key"); let missing_power = powers[0]; rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise( &params, &galois_keys[1..], &ciphertext, 1, ) .assert_err(&format!("automorphism power {missing_power}")); let too_narrow_chain = test_rns_chain(vec![4_292_018_177]); rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_rns_exact( &params, &too_narrow_chain, &galois_keys, &ciphertext, 1, ) .assert_err("does not cover"); bounded_packed_rotate_output_bound( &params, &galois_keys, fresh_bound, u32::from(params.polynomial_degree), ) .assert_err("full slot cycle"); });
bfv_logical_case!(#[test] sync bounded_noise_bootstrap_refresh_preserves_plaintext_and_tracks_bounds, "bounded_noise_bootstrap_refresh_preserves_plaintext_and_tracks_bounds", 56, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "91e9a9b44babea8d1ffa3623d19be5438841f81ae37184dad644c324d8d6d3bb", "b4d7bde815ecc5ec648b2ceca2dd586553acebf33c95ec3136b59f89a7410854", 5 => { let params = bounded_multiply_params(); let rns_chain = bounded_multiply_chain(); rns_chain .validate_exact_ciphertext_modulus_addition_coverage(&params) .unwrap(); let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-rounded-bootstrap-keygen").unwrap(); let ciphertext = encrypt_bounded_noise_from_seed( &params, &public_key, &[77, 19], b"bfv-rounded-bootstrap-input", ) .unwrap(); validate_ciphertext_bounded_noise( &params, &secret_key, &ciphertext, fresh_bound, "bounded-noise bootstrap input", ) .unwrap(); let bootstrap_key = bounded_bootstrap_key_from_seed( &params, &public_key, "bounded-bootstrap-refresh-key", 2, b"bfv-rounded-bootstrap-refresh", ) .unwrap(); validate_bootstrap_key_bounded_noise_zero_refreshes(&params, &secret_key, &bootstrap_key) .unwrap(); validate_bounded_bootstrap_transcript( &params, &public_key, &bootstrap_key, b"bfv-rounded-bootstrap-refresh", ) .unwrap(); let mut stale_public_key_digest = bootstrap_key.clone(); stale_public_key_digest.public_key_digest = Some(Hash::new(b"stale-bounded-bootstrap-public-key-digest")); validate_bounded_bootstrap_transcript( &params, &public_key, &stale_public_key_digest, b"bfv-rounded-bootstrap-refresh", ) .assert_err("public-key digest"); let mut placeholder_public_key_digest = bootstrap_key.clone(); placeholder_public_key_digest.public_key_digest = Some(Hash::new(b"replace before production")); bootstrap_ciphertext_bounded_noise_round( &params, &placeholder_public_key_digest, &ciphertext, 0, ) .assert_err("placeholder"); validate_bounded_bootstrap_transcript( &params, &public_key, &bootstrap_key, b"bfv-rounded-bootstrap-wrong-refresh", ) .assert_err("bounded-noise bootstrap key"); let all_zero_refresh = zero_ciphertext(&params); let mut inert_bootstrap_key = bootstrap_key.clone(); inert_bootstrap_key.zero_refresh = all_zero_refresh.clone(); inert_bootstrap_key.round_refreshes[0] = all_zero_refresh; validate_bounded_bootstrap_transcript( &params, &public_key, &inert_bootstrap_key, b"bfv-rounded-bootstrap-refresh", ) .assert_err("bootstrap key zero_refresh must not be an all-zero ciphertext"); let first = bootstrap_ciphertext_bounded_noise_round(&params, &bootstrap_key, &ciphertext, 0).unwrap(); let second = bootstrap_ciphertext_bounded_noise_round(&params, &bootstrap_key, &first, 1).unwrap(); let multi_round = bootstrap_ciphertext_bounded_noise_rounds(&params, &bootstrap_key, &ciphertext, 2).unwrap(); let rns_second = bootstrap_ciphertext_bounded_noise_rns_exact_round( &params, &rns_chain, &bootstrap_key, &first, 1, ) .unwrap(); let rns_multi_round = bootstrap_ciphertext_bounded_noise_rns_exact_rounds( &params, &rns_chain, &bootstrap_key, &ciphertext, 2, ) .unwrap(); assert_eq!(rns_second, second); assert_eq!(multi_round, second); assert_eq!(rns_multi_round, second); assert_ne!(second, ciphertext); let mut mismatched_zero_refresh = bootstrap_key.clone(); mismatched_zero_refresh.zero_refresh = mismatched_zero_refresh.round_refreshes[1].clone(); bootstrap_ciphertext_bounded_noise_round(&params, &mismatched_zero_refresh, &ciphertext, 0) .assert_err("zero_refresh must match round_refreshes[0]"); let mut duplicated_round_refresh = bootstrap_key.clone(); duplicated_round_refresh.round_refreshes[1] = duplicated_round_refresh.round_refreshes[0].clone(); assert_errors_contain!( "duplicate round refresh ciphertext"; bootstrap_ciphertext_bounded_noise_rns_exact_rounds( &params, &rns_chain, &duplicated_round_refresh, &ciphertext, 2, ), bounded_bootstrap_output_bound( &params, &duplicated_round_refresh, fresh_bound, 2, ), ); let all_zero_refresh = zero_ciphertext(&params); let mut inert_zero_refresh = bootstrap_key.clone(); inert_zero_refresh.zero_refresh = all_zero_refresh.clone(); inert_zero_refresh.round_refreshes[0] = all_zero_refresh.clone(); validate_bootstrap_key(&params, &inert_zero_refresh).unwrap(); assert_errors_contain!( "bootstrap key zero_refresh must not be an all-zero ciphertext"; validate_bootstrap_key_bounded_noise_zero_refreshes( &params, &secret_key, &inert_zero_refresh, ), bootstrap_ciphertext_bounded_noise_round(&params, &inert_zero_refresh, &ciphertext, 0), bounded_bootstrap_output_bound( &params, &inert_zero_refresh, fresh_bound, 1, ), ); let mut inert_second_round = bootstrap_key.clone(); inert_second_round.round_refreshes[1] = all_zero_refresh; validate_bootstrap_key(&params, &inert_second_round).unwrap(); assert_errors_contain!( "bootstrap key round_refreshes[1] must not be an all-zero ciphertext"; bootstrap_ciphertext_bounded_noise_rns_exact_rounds( &params, &rns_chain, &inert_second_round, &ciphertext, 2, ), bounded_bootstrap_output_bound( &params, &inert_second_round, fresh_bound, 2, ), ); let output_bound = bounded_bootstrap_output_bound(&params, &bootstrap_key, fresh_bound, 2).unwrap(); let profile = validate_ciphertext_bounded_noise( &params, &secret_key, &second, output_bound, "bounded-noise bootstrap output", ) .unwrap(); assert_eq!(&profile.plaintext[..2], &[77, 19]); bounded_bootstrap_output_bound(&params, &bootstrap_key, fresh_bound, 3) .assert_err("max_refresh_rounds"); bootstrap_ciphertext_bounded_noise_rounds(&params, &bootstrap_key, &ciphertext, 0) .assert_err("at least one round"); bootstrap_ciphertext_bounded_noise_rns_exact_rounds( &params, &rns_chain, &bootstrap_key, &ciphertext, 3, ) .assert_err("max_refresh_rounds"); bfv_bootstrap_refresh_bounded_noise_output_bound(&params, fresh_bound, 0) .assert_err("at least one round"); let capacity = rounded_plaintext_decoding_capacity(&params).unwrap(); bfv_bootstrap_refresh_bounded_noise_output_bound(&params, capacity + 1, 0) .assert_err("bounded-noise bootstrap input bound"); let mut invalid_key_id_bootstrap_key = bootstrap_key.clone(); invalid_key_id_bootstrap_key.key_id.clear(); bounded_bootstrap_output_bound(&params, &invalid_key_id_bootstrap_key, capacity + 1, 1) .assert_err("bootstrap key id"); bounded_bootstrap_output_bound(&params, &bootstrap_key, capacity + 1, 0) .assert_err("at least one round"); let mut malformed_bootstrap_key = bootstrap_key.clone(); malformed_bootstrap_key.round_refreshes.clear(); bounded_bootstrap_output_bound(&params, &malformed_bootstrap_key, capacity + 1, 1) .assert_err("bounded-noise bootstrap input bound"); bounded_bootstrap_output_bound(&params, &malformed_bootstrap_key, fresh_bound, 0) .assert_err("at least one round"); bounded_bootstrap_output_bound(&params, &malformed_bootstrap_key, fresh_bound, 1) .assert_err("round refresh ciphertexts"); let mut nonzero_bootstrap = bootstrap_key.clone(); nonzero_bootstrap.round_refreshes[1] = add_plain_scalar_bounded_noise(&params, &nonzero_bootstrap.round_refreshes[1], 1).unwrap(); validate_bootstrap_key_bounded_noise_zero_refreshes(&params, &secret_key, &nonzero_bootstrap) .assert_err("round_refreshes[1]"); let too_narrow_chain = test_rns_chain(vec![4_292_018_177]); bootstrap_ciphertext_bounded_noise_rns_exact_round( &params, &too_narrow_chain, &bootstrap_key, &ciphertext, 0, ) .assert_err("does not cover"); });
bfv_logical_case!(#[test] sync bounded_noise_refresh_key_zero_plaintext_validators_reject_inert_and_oversized_noise, "bounded_noise_refresh_key_zero_plaintext_validators_reject_inert_and_oversized_noise", 57, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "89f0a324ba9d202f3f45fe801839f69e0e0c85b1e2f060b5454da49d777024a3", "c74d7b40152711e4b8e75f8fb2482c482437492e511892c1fece758630f6dc48", 5 => { let params = params(); let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let capacity = rounded_plaintext_decoding_capacity(&params).unwrap(); let oversized_delta = u64::try_from( fresh_bound .checked_mul(2) .and_then(|value| value.checked_add(1)) .unwrap(), ) .unwrap(); assert!(u128::from(oversized_delta) < capacity); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-rounded-refresh-noise-keygen").unwrap(); let rotation_key = rotation_key_bounded_noise_from_seed( &params, &public_key, 1, b"bfv-rounded-refresh-noise-rotation", ) .unwrap(); let bootstrap_key = bounded_bootstrap_key_from_seed( &params, &public_key, "bounded-bootstrap-refresh-key", 2, b"bfv-rounded-refresh-noise-bootstrap", ) .unwrap(); validate_rotation_key_bounded_noise_zero_refresh(&params, &secret_key, &rotation_key).unwrap(); validate_bootstrap_key_bounded_noise_zero_refreshes(&params, &secret_key, &bootstrap_key) .unwrap(); let all_zero_refresh = zero_ciphertext(&params); validate_bounded_noise_zero_refresh_ciphertext( &params, &secret_key, &all_zero_refresh, fresh_bound, "direct bounded zero-refresh helper", ) .assert_err("direct bounded zero-refresh helper must not be an all-zero ciphertext"); let mut oversized_rotation = rotation_key; oversized_rotation.zero_refresh.c0[0] = add_mod_u64( oversized_rotation.zero_refresh.c0[0], oversized_delta, params.ciphertext_modulus, ); let rotation_profile = decrypt_with_bounded_noise_profile(&params, &secret_key, &oversized_rotation.zero_refresh) .unwrap(); assert!(rotation_profile.plaintext.iter().all(|&value| value == 0)); assert!( rotation_profile.max_abs_noise > fresh_bound, "tampered rotation refresh noise {} must exceed bound {fresh_bound}", rotation_profile.max_abs_noise ); validate_rotation_key_bounded_noise_zero_refresh(&params, &secret_key, &oversized_rotation) .assert_err_all(&["bounded-noise rotation key zero_refresh", "rounded noise"]); let mut oversized_bootstrap = bootstrap_key; oversized_bootstrap.round_refreshes[1].c0[0] = add_mod_u64( oversized_bootstrap.round_refreshes[1].c0[0], oversized_delta, params.ciphertext_modulus, ); let bootstrap_profile = decrypt_with_bounded_noise_profile( &params, &secret_key, &oversized_bootstrap.round_refreshes[1], ) .unwrap(); assert!(bootstrap_profile.plaintext.iter().all(|&value| value == 0)); assert!( bootstrap_profile.max_abs_noise > fresh_bound, "tampered bootstrap refresh noise {} must exceed bound {fresh_bound}", bootstrap_profile.max_abs_noise ); validate_bootstrap_key_bounded_noise_zero_refreshes(&params, &secret_key, &oversized_bootstrap) .assert_err_all(&["round_refreshes[1]", "rounded noise"]); });
bfv_logical_case!(#[test] sync seeded_encryption_rejects_insufficient_residual_capacity, "seeded_encryption_rejects_insufficient_residual_capacity", 58, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "fd23f60c952672b469d527d0241d8e6c547eb62fa5e4e16c7135cd853409b27c", "35675e660680460377cd9d5e815a139d9c926c375db719697844341ba4d153b8", 1 => { let insufficient = test_params(2, 45, 5, 4); insufficient.validate().unwrap(); assert_eq!(exact_fresh_bound(&insufficient).unwrap(), 5); assert_errors_contain!( "seeded BFV encryption residual bound"; validate_bfv_seeded_encryption_residual_capacity(&insufficient), keygen_from_seed(&insufficient, b"bfv-insufficient-capacity-keygen"), ); let public_key = test_zero_public_key(&insufficient); let malformed_public_key = test_public_key(Vec::new(), Vec::new()); encrypt_from_seed( &insufficient, &public_key, &[0], b"bfv-insufficient-capacity-encrypt", ) .assert_err("seeded BFV encryption residual bound"); keygen_from_seed(&insufficient, b"").assert_err("must not be empty"); encrypt_from_seed( &insufficient, &malformed_public_key, &[insufficient.plaintext_modulus], b"bfv-insufficient-capacity-invalid-plaintext", ) .assert_err("exceeds plaintext modulus"); encrypt_from_seed(&insufficient, &malformed_public_key, &[0], b"") .assert_err("must not be empty"); let malformed_secret_key = BfvSecretKey { s: Vec::new() }; let malformed_refresh = test_ciphertext(Vec::new(), Vec::new()); let malformed_rotation_key = test_rotation_key(1, malformed_refresh.clone()); validate_rotation_key_zero_refresh( &insufficient, &malformed_secret_key, &malformed_rotation_key, ) .assert_err("ciphertext c0 length"); validate_rotation_key_zero_refresh_transcript( &insufficient, &malformed_public_key, &malformed_rotation_key, b"bfv-insufficient-capacity-rotation-transcript", ) .assert_seeded_capacity_err(); let malformed_bootstrap_key = bootstrap_key_with_rounds( "seeded-capacity-malformed-bootstrap", 1, &malformed_refresh, vec![malformed_refresh.clone()], ); validate_exact_bootstrap_transcript( &insufficient, &malformed_public_key, &malformed_bootstrap_key, b"bfv-insufficient-capacity-bootstrap-transcript", ) .assert_seeded_capacity_err(); let malformed_bundle = test_evaluation_key_bundle( test_relinearization_key(Vec::new()), vec![malformed_rotation_key.clone()], Vec::new(), Some(malformed_bootstrap_key), ); let rotation_transcripts = [test_rotation_transcript( malformed_rotation_key.rotation_steps, b"bfv-insufficient-capacity-bundle-rotation", )]; let bootstrap_transcript = Some(test_bootstrap_transcript( "seeded-capacity-malformed-bootstrap", 1, b"bfv-insufficient-capacity-bundle-bootstrap", )); malformed_bundle .validate_refresh_transcripts( &insufficient, &malformed_public_key, &rotation_transcripts, bootstrap_transcript, ) .assert_seeded_capacity_err(); malformed_bundle .refresh_transcript_digest( &insufficient, &malformed_public_key, &rotation_transcripts, bootstrap_transcript, ) .assert_seeded_capacity_err(); let zero_refresh = zero_ciphertext(&insufficient); let rotation_key = test_rotation_key(1, zero_refresh.clone()); validate_rotation_key_zero_refresh(&insufficient, &malformed_secret_key, &rotation_key) .assert_seeded_capacity_err(); let bootstrap_key = bootstrap_key_with_rounds( "seeded-capacity-bootstrap", 1, &zero_refresh, vec![zero_refresh.clone()], ); bootstrap_ciphertext_round(&insufficient, &bootstrap_key, &zero_refresh, 0) .assert_seeded_capacity_err(); bootstrap_ciphertext_rounds(&insufficient, &bootstrap_key, &zero_refresh, 1) .assert_seeded_capacity_err(); let rns_chain = rns_exact_chain(); bootstrap_ciphertext_rns_exact_round( &insufficient, &rns_chain, &bootstrap_key, &zero_refresh, 0, ) .assert_seeded_capacity_err(); bootstrap_ciphertext_rns_exact_rounds( &insufficient, &rns_chain, &bootstrap_key, &zero_refresh, 1, ) .assert_seeded_capacity_err(); validate_bootstrap_key_zero_refreshes(&insufficient, &malformed_secret_key, &bootstrap_key) .assert_seeded_capacity_err(); let key_switch_entry = test_relinearization_entry(zero_poly(&insufficient), zero_poly(&insufficient)); let relinearization_key = test_relinearization_key(vec![ key_switch_entry; insufficient.decomposition_digits().unwrap() ]); let bundle = test_relinearization_bundle(relinearization_key); bundle .validate_zero_refreshes(&insufficient, &malformed_secret_key) .assert_seeded_capacity_err(); });
bfv_logical_case!(#[test] sync bootstrap_refresh_key_constructors_reject_all_zero_public_key_material, "bootstrap_refresh_key_constructors_reject_all_zero_public_key_material", 59, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5229d68ce996bbede59d7fe24f095b71489569e19fb468bb89f3c54db415f226", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let public_key = test_zero_public_key(&params); for (mode, key_id, seed) in [ ( DeterministicBfvMode::Exact, "exact-all-zero-public-key-refresh", b"bfv-exact-all-zero-public-key-refresh".as_slice(), ), ( DeterministicBfvMode::Bounded, "bounded-all-zero-public-key-refresh", b"bfv-bounded-all-zero-public-key-refresh".as_slice(), ), ] { mode.bootstrap_key_from_seed(&params, &public_key, key_id, 1, seed) .assert_err("all zero"); } });
bfv_logical_case!(#[test] sync bootstrap_refresh_keys_reject_overbudget_round_capacity, "bootstrap_refresh_keys_reject_overbudget_round_capacity", 60, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "fbd455851ce9175cca4fc2f4d8d1c38b060ed0c9663636e5061362eb193b32cc", "364bdf78d14485c00f1f17851c4853aa0acad3b89761d968ac4a1d931f693182", 1 => { for (mode, params, budget_kind) in [ ( DeterministicBfvMode::Exact, test_params(2, 50, 5, 4), "residual", ), ( DeterministicBfvMode::Bounded, test_params(2, 60, 5, 4), "noise", ), ] { params.validate().unwrap(); assert_eq!(mode.fresh_bound(&params).unwrap(), 5); let label = mode.label(); mode.validate_bootstrap_capacity(&params, 1, &format!("{label} one-round bootstrap key")) .unwrap(); let budget_error = format!("refresh-round {budget_kind} budget"); mode.validate_bootstrap_capacity(&params, 2, &format!("{label} two-round bootstrap key")) .assert_err(&budget_error); let keygen_seed = format!("bfv-{label}-one-round-capacity-keygen"); let (_, public_key) = mode .keypair_from_seed(&params, keygen_seed.as_bytes()) .unwrap(); let key_id = format!("{label}-one-round-refresh-key"); let key_seed = format!("bfv-{key_id}"); let key = mode .bootstrap_key_from_seed(&params, &public_key, &key_id, 1, key_seed.as_bytes()) .unwrap(); let overbudget_key_id = format!("{label}-two-round-refresh-key"); let overbudget_seed = format!("bfv-{overbudget_key_id}"); mode.bootstrap_key_from_seed( &params, &public_key, &overbudget_key_id, 2, overbudget_seed.as_bytes(), ) .assert_err(&budget_error); let ciphertext = mode .encrypt_from_seed( &params, &public_key, &[1], format!("bfv-{label}-one-round-refresh-input").as_bytes(), ) .unwrap(); let mut overbudget_key = key.clone(); overbudget_key.max_refresh_rounds = 2; overbudget_key .round_refreshes .push(key.zero_refresh.clone()); mode.validate_bootstrap_transcript( &params, &public_key, &overbudget_key, key_seed.as_bytes(), ) .assert_err(&budget_error); mode.bootstrap_round(&params, &overbudget_key, &ciphertext, 0) .assert_err(&budget_error); } });
bfv_logical_case!(#[test] sync deterministic_bfv_seeded_helpers_reject_empty_or_oversized_seeds, "deterministic_bfv_seeded_helpers_reject_empty_or_oversized_seeds", 61, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4c75b62800bfbe4def8fb1d163eee813302358e3edf491ea0ed8d4fcd739f8b3", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let all_zero = vec![0_u8; 32]; let binary_decorated = [ b"\0".as_slice(), b"replace_before_production".as_slice(), b"\0".as_slice(), ] .concat(); let delayed = [ b"bfv seed material before placeholder: ".as_slice(), b"replace before production".as_slice(), ] .concat(); let oversized = vec![0xA5; BFV_DETERMINISTIC_SEED_MAX_BYTES + 1]; let seed_cases = [ (b"".as_slice(), "must not be empty"), (all_zero.as_slice(), "all zero"), (b"replace_before_production".as_slice(), "placeholder text"), (binary_decorated.as_slice(), "placeholder text"), (delayed.as_slice(), "placeholder text"), (oversized.as_slice(), "maximum supported length"), ]; for mode in [DeterministicBfvMode::Exact, DeterministicBfvMode::Bounded] { let (secret_key, public_key) = mode .keypair_from_seed( &params, format!("bfv-{}-seed-keygen", mode.label()).as_bytes(), ) .unwrap(); for &(seed, expected) in &seed_cases { mode.keypair_from_seed(&params, seed).assert_err(expected); mode.encrypt_from_seed(&params, &public_key, &[1], seed) .assert_err(expected); mode.galois_key_from_seed(&params, &secret_key, 3, seed) .assert_err(expected); } } let identifier_params = ram_lfe_bfv_parameters_v1(); let (public_parameters, _, _) = derive_identifier_key_material_from_seed( &identifier_params, 8, b"bfv-identifier-valid-key-seed", b"test-associated", ) .unwrap(); for &(seed, expected) in &[ (b"".as_slice(), "must not be empty"), (all_zero.as_slice(), "all zero"), (delayed.as_slice(), "placeholder text"), (oversized.as_slice(), "maximum supported length"), ] { derive_identifier_key_material_from_seed(&identifier_params, 8, seed, b"test-associated") .assert_err(expected); encrypt_identifier_from_seed(&public_parameters, b"id", seed).assert_err(expected); } });
bfv_logical_case!(#[test] sync seeded_encryption_preflights_public_input_and_seed_before_public_key_shape, "seeded_encryption_preflights_public_input_and_seed_before_public_key_shape", 62, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "3e41bcd51a977e3c2bd3b6b4118b0528feb81462280a187661e804b08bf0488c", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let malformed_public_key = test_public_key(Vec::new(), Vec::new()); let params = params(); for mode in [DeterministicBfvMode::Exact, DeterministicBfvMode::Bounded] { mode.encrypt_from_seed( &params, &malformed_public_key, &[params.plaintext_modulus], format!("bfv-{}-invalid-plaintext-before-key", mode.label()).as_bytes(), ) .assert_err("exceeds plaintext modulus"); mode.encrypt_from_seed(&params, &malformed_public_key, &[0], b"") .assert_err("must not be empty"); let all_zero_public_key = test_zero_public_key(&params); mode.encrypt_from_seed( &params, &all_zero_public_key, &[0], format!("bfv-{}-all-zero-public-key", mode.label()).as_bytes(), ) .assert_err("all zero"); let single_zero_component = match mode { DeterministicBfvMode::Exact => { test_public_key(vec![1; params.degree()], zero_poly(&params)) } DeterministicBfvMode::Bounded => { test_public_key(zero_poly(&params), vec![1; params.degree()]) } }; mode.encrypt_from_seed( &params, &single_zero_component, &[0], format!( "bfv-{}-zero-{}-public-key", mode.label(), match mode { DeterministicBfvMode::Exact => "a", DeterministicBfvMode::Bounded => "b", } ) .as_bytes(), ) .assert_err(match mode { DeterministicBfvMode::Exact => "a component", DeterministicBfvMode::Bounded => "b component", }); } let identifier_params = ram_lfe_bfv_parameters_v1(); let identifier_public_parameters = test_identifier_parameters(identifier_params, malformed_public_key.clone(), 3); encrypt_identifier_from_seed( &identifier_public_parameters, b"abcd", b"bfv-identifier-input-before-key", ) .assert_err("identifier input exceeds"); encrypt_identifier_from_seed(&identifier_public_parameters, b"abc", b"") .assert_err("must not be empty"); let invalid_identifier_capacity = test_identifier_parameters(identifier_params, malformed_public_key, 0); assert_errors_contain!( "max_input_bytes must be at least 1"; invalid_identifier_capacity.validate(), encrypt_identifier_from_seed( &invalid_identifier_capacity, b"", b"bfv-identifier-capacity-before-key", ), ); });
bfv_logical_case!(#[test] sync galois_keygen_preflights_public_metadata_before_secret_key_shape, "galois_keygen_preflights_public_metadata_before_secret_key_shape", 63, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a3a0150dc3fc639a55d53a91876a654e60b2d7ecc59df557f2d73f95626ff3fb", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let malformed_secret_key = BfvSecretKey { s: Vec::new() }; galois_key_from_seed( &params, &malformed_secret_key, 0, b"bfv-galois-invalid-power-before-secret", ) .assert_err("automorphism power"); galois_key_from_seed(&params, &malformed_secret_key, 3, b"").assert_err("must not be empty"); galois_key_bounded_noise_from_seed( &params, &malformed_secret_key, 0, b"bfv-bounded-galois-invalid-power-before-secret", ) .assert_err("automorphism power"); galois_key_bounded_noise_from_seed(&params, &malformed_secret_key, 3, b"") .assert_err("must not be empty"); });
bfv_logical_case!(#[test] sync public_key_consistency_preflights_public_key_shape_before_secret_key_shape, "public_key_consistency_preflights_public_key_shape_before_secret_key_shape", 64, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ae824ace1fb210e2e5e3042f1a8aca9df2adf58388f2488d12ac7a083486fb94", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let malformed_secret_key = BfvSecretKey { s: Vec::new() }; let malformed_public_key = test_public_key(Vec::new(), Vec::new()); assert_call_errors_contain!( "public key"; ( &params, &malformed_secret_key, &malformed_public_key, ); validate_public_key_secret_consistency, validate_bounded_noise_public_key_secret_consistency, ); });
bfv_logical_case!(#[test] sync evaluation_key_consistency_preflights_public_key_shape_before_secret_key_shape, "evaluation_key_consistency_preflights_public_key_shape_before_secret_key_shape", 65, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "31713a0acf3f36521749552c3cde76fb3c6e1fbe375cfe99f39ed1d5418fd0ed", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let malformed_secret_key = BfvSecretKey { s: Vec::new() }; let malformed_relinearization_key = test_relinearization_key(Vec::new()); validate_bounded_noise_relinearization_key_secret_consistency( &params, &malformed_secret_key, &malformed_relinearization_key, ) .assert_err("relinearization key"); let invalid_metadata_galois_key = test_galois_key(0, Vec::new()); validate_bounded_noise_galois_key_secret_consistency( &params, &malformed_secret_key, &invalid_metadata_galois_key, ) .assert_err("automorphism power"); let malformed_galois_key = test_galois_key(3, Vec::new()); validate_bounded_noise_galois_key_secret_consistency( &params, &malformed_secret_key, &malformed_galois_key, ) .assert_err("Galois key"); });
bfv_logical_case!(#[test] sync bfv_decomposition_digits_are_checked, "bfv_decomposition_digits_are_checked", 66, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "db37372f7498c55bd465413e2255a0b7baca4d7c4a3335a3127d8fae24c88990", "1be006e4824543c7b0ac33355546a67d9bde597f72c6e777657cf33ec5dd2a4d", 2 => { let params = params(); assert_eq!(params.decomposition_digits().unwrap(), 2); assert_eq!( bfv_key_switch_extra_residual_multiple_bound(&params).unwrap(), 65_520 ); let invalid = BfvParameters { decomposition_base_log: 0, ..params }; assert_errors_contain!( "decomposition_base_log"; invalid.decomposition_digits(), bfv_key_switch_extra_residual_multiple_bound(&invalid), validate_key_switch_entries(&invalid, &[], "test key"), ); let mut rng = derive_rng(b"bfv-decomposition-digits-test", b"invalid-base"); let zero_secret = vec![0; params.degree()]; assert_errors_contain!( "decomposition_base_log"; key_switch_entries_from_rng(&invalid, &zero_secret, &zero_secret, &mut rng), decompose_poly(&invalid, &zero_secret), ); });
bfv_logical_case!(#[test] sync public_key_validator_rejects_malformed_components, "public_key_validator_rejects_malformed_components", 67, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f3a1324fdd54effe2ce276384d4bf1ec234bbb50ac29099295eb8a3b89445162", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let wrong_length = test_public_key(vec![0; params.degree() - 1], zero_poly(&params)); validate_public_key(&params, &wrong_length).assert_err("public key b length"); let mut out_of_modulus = test_zero_public_key(&params); out_of_modulus.a[0] = params.ciphertext_modulus; validate_public_key(&params, &out_of_modulus).assert_err("public key a contains"); let all_zero = test_zero_public_key(&params); validate_public_key(&params, &all_zero).unwrap(); bfv_public_key_digest(&params, &all_zero).assert_err("all zero"); { let malformed_key = test_public_key(zero_poly(&params), vec![1; params.degree()]); validate_public_key(&params, &malformed_key).unwrap(); bfv_public_key_digest(&params, &malformed_key).assert_err("b component"); } { let malformed_key = test_public_key(vec![1; params.degree()], zero_poly(&params)); validate_public_key(&params, &malformed_key).unwrap(); bfv_public_key_digest(&params, &malformed_key).assert_err("a component"); } });
bfv_logical_case!(#[test] sync key_switch_entries_reject_zero_public_components, "key_switch_entries_reject_zero_public_components", 68, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "adb24092eb346d46deaa87cc3a1ad95b8c37de73eba3f02a01fdca8c166d7313", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = rns_exact_params(); let valid_entry = test_relinearization_entry(vec![1; params.degree()], vec![1; params.degree()]); let expected_entries = params.decomposition_digits().unwrap(); let zero_b_entry = test_relinearization_entry(zero_poly(&params), vec![1; params.degree()]); let mut zero_b_entries = vec![valid_entry.clone(); expected_entries]; zero_b_entries[0] = zero_b_entry; validate_key_switch_entries(&params, &zero_b_entries, "test key-switch entry") .assert_err("b component"); let entry_without_a_component = test_relinearization_entry(vec![1; params.degree()], zero_poly(&params)); let mut entries_without_a_component = vec![valid_entry.clone(); expected_entries]; entries_without_a_component[0] = entry_without_a_component; validate_key_switch_entries( &params, &entries_without_a_component, "test key-switch entry", ) .assert_err("a component"); let all_zero_entry = test_relinearization_entry(zero_poly(&params), zero_poly(&params)); let mut all_zero_entries = vec![valid_entry; expected_entries]; all_zero_entries[0] = all_zero_entry; validate_key_switch_entries(&params, &all_zero_entries, "test key-switch entry") .assert_err("b component"); });
bfv_logical_case!(#[test] sync opaque_bfv_material_bytes_accept_marker_looking_coefficients, "opaque_bfv_material_bytes_accept_marker_looking_coefficients", 69, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f6dfa2cf37efaadf8c214c0ac27b3afa86417c22ce375a2228359ad6a24d8d65", "7c4c49b3b0b3ec9667e9ff5a18d68d0d22844611818adb6948a2ab891a20d7b1", 7 => { let params = ram_lfe_bfv_parameters_v1(); for marker in [b"fake".as_slice(), b"todo", b"draft", b"pending"] { let mut marker_bytes = [0_u8; size_of::<u64>()]; marker_bytes[..marker.len()].copy_from_slice(marker); let marker_coefficient = u64::from_le_bytes(marker_bytes); assert!(marker_coefficient < params.ciphertext_modulus); let mut marker_poly = vec![1; params.degree()]; marker_poly[0] = marker_coefficient; let public_key = test_public_key(marker_poly.clone(), vec![2; params.degree()]); let public_key_bytes = norito::to_bytes(&public_key).unwrap(); assert!(ascii_windows_contains(&public_key_bytes, marker)); assert_eq!( decode_bfv_public_key_bytes_v1(&params, &public_key_bytes).unwrap(), public_key, ); bfv_public_key_digest_from_bytes_v1(&params, &public_key_bytes).unwrap(); bfv_public_key_proof_statement_digest_from_public_key_bytes_v1(&params, &public_key_bytes) .unwrap(); let ciphertext = test_ciphertext(marker_poly.clone(), vec![3; params.degree()]); let ciphertext_bytes = norito::to_bytes(&ciphertext).unwrap(); assert!(ascii_windows_contains(&ciphertext_bytes, marker)); assert_eq!( decode_bfv_ciphertext_bytes_v1(&params, &ciphertext_bytes).unwrap(), ciphertext, ); bfv_ciphertext_digest_from_bytes_v1(&params, &ciphertext_bytes).unwrap(); let entry = test_relinearization_entry(marker_poly, vec![4; params.degree()]); let entries = vec![entry; params.decomposition_digits().unwrap()]; let bundle = test_evaluation_key_bundle( test_relinearization_key(entries), Vec::new(), Vec::new(), None, ); let bundle_bytes = norito::to_bytes(&bundle).unwrap(); assert!(ascii_windows_contains(&bundle_bytes, marker)); assert_eq!( decode_bfv_evaluation_key_bundle_bytes_v1(&params, &bundle_bytes).unwrap(), bundle, ); bfv_evaluation_key_bundle_digest_from_bytes_v1(&params, &bundle_bytes).unwrap(); } });
bfv_logical_case!(#[test] sync public_key_proof_statement_digest_binds_public_key_material, "public_key_proof_statement_digest_binds_public_key_material", 70, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "77f7c9d14c682b62c421676a42f72474be92c30b8e4794705d2d7967bfc08842", "a538ca8628725b266a3daabc1706cc0c69944adf772418691b4e46405b644f1f", 11 => { let params = params(); let (_, public_key, _) = keygen_from_seed(&params, b"bfv-public-key-proof-statement-keygen").unwrap(); let digest = bfv_public_key_proof_statement_digest(&params, &public_key).unwrap(); digest.assert_digest_eq(bfv_public_key_proof_statement_digest(&params, &public_key).unwrap()); let public_key_digest = bfv_public_key_digest(&params, &public_key).unwrap(); let public_key_bytes = norito::to_bytes(&public_key).unwrap(); assert_eq!( decode_bfv_public_key_bytes_v1(&params, &public_key_bytes).unwrap(), public_key ); assert_eq!( bfv_public_key_digest_from_bytes_v1(&params, &public_key_bytes).unwrap(), public_key_digest ); assert_eq!( bfv_public_key_and_digest_from_bytes_v1(&params, &public_key_bytes).unwrap(), ( Clone::clone(&(public_key)), Clone::clone(&(public_key_digest)) ) ); let compressed_public_key_bytes = norito::to_compressed_bytes(&public_key, Some(norito::CompressionConfig::default())) .unwrap(); assert_ne!(compressed_public_key_bytes, public_key_bytes); let structurally_decoded_public_key: BfvPublicKey = norito::decode_from_bytes(&compressed_public_key_bytes).unwrap(); assert_eq!(structurally_decoded_public_key, public_key); assert_call_errors_contain!( "canonical v1 bytes"; ( &params, &compressed_public_key_bytes, ); decode_bfv_public_key_bytes_v1, bfv_public_key_digest_from_bytes_v1, bfv_public_key_and_digest_from_bytes_v1, ); let split_placeholder_public_key_bytes = b"t\xffo\xffd\xffo pending BFV public-key bytes".to_vec(); assert_call_errors_contain!( "Norito-encoded BFV material"; ( &params, &split_placeholder_public_key_bytes, ); decode_bfv_public_key_bytes_v1, bfv_public_key_digest_from_bytes_v1, ); assert_errors_contain!( "Norito-encoded BFV material"; bfv_public_key_and_digest_from_bytes_v1( &params, &split_placeholder_public_key_bytes, ), ); let statement_material = BfvPublicKeyProofStatementMaterial { version: BFV_PUBLIC_KEY_PROOF_STATEMENT_MATERIAL_VERSION_V1, field_count: BFV_PUBLIC_KEY_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1, params, public_key: public_key.clone(), public_key_digest, }; let statement_bytes = norito::to_bytes(&statement_material).unwrap(); digest.assert_digest_eq(hash_pair( BFV_PUBLIC_KEY_PROOF_STATEMENT_DOMAIN, statement_bytes.as_slice(), )); let bounded_digest = bounded_public_key_proof_statement_digest(&params, &public_key).unwrap(); assert_eq!( bfv_public_key_proof_statement_digest_from_public_key_bytes_v1(&params, &public_key_bytes,) .unwrap(), digest ); assert_eq!( bounded_public_key_proof_statement_digest_from_public_key_bytes( &params, &public_key_bytes, ) .unwrap(), bounded_digest ); let (decoded_exact_statement_key, exact_statement_digest_from_bytes) = bfv_public_key_proof_statement_and_digest_from_public_key_bytes_v1( &params, &public_key_bytes, ) .unwrap(); assert_eq!(decoded_exact_statement_key, public_key); assert_eq!(exact_statement_digest_from_bytes, digest); let (decoded_bounded_statement_key, bounded_statement_digest_from_bytes) = bounded_public_key_proof_statement_and_digest_from_public_key_bytes( &params, &public_key_bytes, ) .unwrap(); assert_eq!(decoded_bounded_statement_key, public_key); assert_eq!(bounded_statement_digest_from_bytes, bounded_digest); assert_call_errors_contain!( "canonical v1 bytes"; ( &params, &compressed_public_key_bytes, ); bfv_public_key_proof_statement_digest_from_public_key_bytes_v1, bfv_public_key_proof_statement_and_digest_from_public_key_bytes_v1, bounded_public_key_proof_statement_digest_from_public_key_bytes, bounded_public_key_proof_statement_and_digest_from_public_key_bytes, ); let insufficient_statement_params = test_params(2, 45, 5, 4); insufficient_statement_params.validate().unwrap(); assert_call_errors_contain!( "seeded BFV encryption residual bound"; ( &insufficient_statement_params, &compressed_public_key_bytes, ); bfv_public_key_proof_statement_digest_from_public_key_bytes_v1, bfv_public_key_proof_statement_and_digest_from_public_key_bytes_v1, ); assert_call_errors_contain!( "fresh encryption noise bound"; ( &insufficient_statement_params, &compressed_public_key_bytes, ); bounded_public_key_proof_statement_digest_from_public_key_bytes, bounded_public_key_proof_statement_and_digest_from_public_key_bytes, ); assert_call_errors_contain!( "Norito-encoded BFV material"; ( &params, &split_placeholder_public_key_bytes, ); bfv_public_key_proof_statement_digest_from_public_key_bytes_v1, bfv_public_key_proof_statement_and_digest_from_public_key_bytes_v1, bounded_public_key_proof_statement_digest_from_public_key_bytes, bounded_public_key_proof_statement_and_digest_from_public_key_bytes, ); bounded_digest.assert_digest_eq(hash_pair( BFV_BOUNDED_NOISE_PUBLIC_KEY_PROOF_STATEMENT_DOMAIN, statement_bytes.as_slice(), )); digest.assert_digest_ne(bounded_digest); let mut stale_digest_material = statement_material; stale_digest_material.public_key_digest = Hash::new(b"stale-public-key-proof-digest"); let stale_statement_bytes = norito::to_bytes(&stale_digest_material).unwrap(); digest.assert_digest_ne(hash_pair( BFV_PUBLIC_KEY_PROOF_STATEMENT_DOMAIN, stale_statement_bytes.as_slice(), )); let mut tampered_public_key = public_key.clone(); tampered_public_key.a[0] = add_mod_u64(tampered_public_key.a[0], 1, params.ciphertext_modulus); let tampered_digest = bfv_public_key_proof_statement_digest(&params, &tampered_public_key).unwrap(); digest.assert_digest_ne(tampered_digest); let all_zero_public_key = test_zero_public_key(&params); assert_call_errors_contain!( "all zero"; ( &params, &all_zero_public_key, ); bfv_public_key_proof_statement_digest, bounded_public_key_proof_statement_digest, ); });
bfv_logical_case!(#[test] sync ciphertext_proof_statement_digest_binds_public_key_ciphertext_and_bound, "ciphertext_proof_statement_digest_binds_public_key_ciphertext_and_bound", 71, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4191c26bcad5c7df4f579ef27b8d24263716e042902cb6fe9ecac9109a77f3c9", "8f114b838d1794508d9296861c70d32e07bcb8a4934b63cc3469b2a48c2c432f", 11 => { let params = params(); let (_, public_key, _) = keygen_from_seed(&params, b"bfv-ciphertext-proof-statement-keygen").unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &[17, 88, 0, 144], b"bfv-ciphertext-proof-statement-encrypt", ) .unwrap(); let declared_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let ciphertext_digest = bfv_ciphertext_digest(&params, &ciphertext).unwrap(); ciphertext_digest.assert_digest_eq(bfv_ciphertext_digest(&params, &ciphertext).unwrap()); let ciphertext_bytes = norito::to_bytes(&ciphertext).unwrap(); assert_eq!( decode_bfv_ciphertext_bytes_v1(&params, &ciphertext_bytes).unwrap(), ciphertext ); assert_eq!( bfv_ciphertext_digest_from_bytes_v1(&params, &ciphertext_bytes).unwrap(), ciphertext_digest ); assert_eq!( bfv_ciphertext_and_digest_from_bytes_v1(&params, &ciphertext_bytes).unwrap(), ( Clone::clone(&(ciphertext)), Clone::clone(&(ciphertext_digest)) ) ); let compressed_ciphertext_bytes = norito::to_compressed_bytes(&ciphertext, Some(norito::CompressionConfig::default())) .unwrap(); assert_ne!(compressed_ciphertext_bytes, ciphertext_bytes); let structurally_decoded_ciphertext: BfvCiphertext = norito::decode_from_bytes(&compressed_ciphertext_bytes).unwrap(); assert_eq!(structurally_decoded_ciphertext, ciphertext); assert_call_errors_contain!( "canonical v1 bytes"; ( &params, &compressed_ciphertext_bytes, ); decode_bfv_ciphertext_bytes_v1, bfv_ciphertext_digest_from_bytes_v1, bfv_ciphertext_and_digest_from_bytes_v1, ); let split_placeholder_ciphertext_bytes = b"t\xffo\xffd\xffo pending BFV ciphertext bytes".to_vec(); assert_call_errors_contain!( "Norito-encoded BFV material"; ( &params, &split_placeholder_ciphertext_bytes, ); decode_bfv_ciphertext_bytes_v1, bfv_ciphertext_digest_from_bytes_v1, ); assert_errors_contain!( "Norito-encoded BFV material"; bfv_ciphertext_and_digest_from_bytes_v1( &params, &split_placeholder_ciphertext_bytes, ), ); let exact_digest = exact_proof_statement_digest(&params, &public_key, &ciphertext, declared_bound).unwrap(); exact_digest.assert_digest_eq( exact_proof_statement_digest(&params, &public_key, &ciphertext, declared_bound).unwrap(), ); let public_key_bytes = norito::to_bytes(&public_key).unwrap(); let compressed_public_key_bytes = norito::to_compressed_bytes(&public_key, Some(norito::CompressionConfig::default())) .unwrap(); let split_placeholder_public_key_bytes = b"t\xffo\xffd\xffo pending BFV public-key bytes".to_vec(); let statement_bytes_api = CiphertextStatementBytesHarness { params: &params, public_key_bytes: &public_key_bytes, ciphertext_bytes: &ciphertext_bytes, declared_bound, }; let public_key_digest = bfv_public_key_digest(&params, &public_key).unwrap(); let statement_material = BfvCiphertextProofStatementMaterial { version: BFV_CIPHERTEXT_PROOF_STATEMENT_MATERIAL_VERSION_V1, field_count: BFV_CIPHERTEXT_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1, params, public_key: public_key.clone(), public_key_digest, ciphertext: ciphertext.clone(), ciphertext_digest, declared_bound, }; let statement_bytes = norito::to_bytes(&statement_material).unwrap(); exact_digest.assert_digest_eq(hash_pair( BFV_CIPHERTEXT_PROOF_STATEMENT_DOMAIN, statement_bytes.as_slice(), )); let bounded_digest = bounded_ciphertext_proof_statement_digest( &params, &public_key, &ciphertext, declared_bound, ) .unwrap(); exact_ciphertext_statement_digest( &params, &public_key_bytes, &ciphertext_bytes, declared_bound, ) .unwrap() .assert_digest_eq(exact_digest); bounded_ciphertext_statement_digest( &params, &public_key_bytes, &ciphertext_bytes, declared_bound, ) .unwrap() .assert_digest_eq(bounded_digest); let (decoded_exact_statement_key, decoded_exact_statement_ciphertext, exact_digest_from_bytes) = exact_ciphertext_statement_and_digest( &params, &public_key_bytes, &ciphertext_bytes, declared_bound, ) .unwrap(); assert_eq!(decoded_exact_statement_key, public_key); assert_eq!(decoded_exact_statement_ciphertext, ciphertext); assert_eq!(exact_digest_from_bytes, exact_digest); let ( decoded_bounded_statement_key, decoded_bounded_statement_ciphertext, bounded_digest_from_bytes, ) = bounded_ciphertext_statement_and_digest( &params, &public_key_bytes, &ciphertext_bytes, declared_bound, ) .unwrap(); assert_eq!(decoded_bounded_statement_key, public_key); assert_eq!(decoded_bounded_statement_ciphertext, ciphertext); assert_eq!(bounded_digest_from_bytes, bounded_digest); statement_bytes_api .with_public_key(&compressed_public_key_bytes) .exact_err("canonical v1 bytes"); statement_bytes_api .with_ciphertext(&compressed_ciphertext_bytes) .exact_err("canonical v1 bytes"); statement_bytes_api .with_public_key(&compressed_public_key_bytes) .bounded_err("canonical v1 bytes"); statement_bytes_api .with_ciphertext(&compressed_ciphertext_bytes) .bounded_err("canonical v1 bytes"); statement_bytes_api .with_ciphertext(&compressed_ciphertext_bytes) .with_bound(u128::MAX) .both_err("caller-declared bound"); statement_bytes_api .with_public_key(&compressed_public_key_bytes) .with_ciphertext(&compressed_ciphertext_bytes) .with_bound(u128::MAX) .both_err("caller-declared bound"); let insufficient_ciphertext_statement_params = test_params(2, 45, 5, 4); insufficient_ciphertext_statement_params.validate().unwrap(); statement_bytes_api .with_params(&insufficient_ciphertext_statement_params) .with_public_key(&compressed_public_key_bytes) .with_ciphertext(&compressed_ciphertext_bytes) .with_bound(0) .exact_err("seeded BFV encryption residual bound"); statement_bytes_api .with_params(&insufficient_ciphertext_statement_params) .with_public_key(&compressed_public_key_bytes) .with_ciphertext(&compressed_ciphertext_bytes) .with_bound(0) .bounded_err("fresh encryption noise bound"); statement_bytes_api .with_public_key(&split_placeholder_public_key_bytes) .exact_err("Norito-encoded BFV material"); statement_bytes_api .with_ciphertext(&split_placeholder_ciphertext_bytes) .exact_err("Norito-encoded BFV material"); statement_bytes_api .with_public_key(&split_placeholder_public_key_bytes) .bounded_err("Norito-encoded BFV material"); statement_bytes_api .with_ciphertext(&split_placeholder_ciphertext_bytes) .bounded_err("Norito-encoded BFV material"); bounded_digest.assert_digest_eq(hash_pair( BFV_BOUNDED_NOISE_CIPHERTEXT_PROOF_STATEMENT_DOMAIN, statement_bytes.as_slice(), )); exact_digest.assert_digest_ne(bounded_digest); let mut tampered_ciphertext = ciphertext.clone(); tampered_ciphertext.c0[0] = add_mod_u64(tampered_ciphertext.c0[0], 1, params.ciphertext_modulus); let tampered_digest = exact_proof_statement_digest(&params, &public_key, &tampered_ciphertext, declared_bound) .unwrap(); exact_digest.assert_digest_ne(tampered_digest); let mut tampered_public_key = public_key.clone(); tampered_public_key.a[0] = add_mod_u64(tampered_public_key.a[0], 1, params.ciphertext_modulus); let tampered_key_digest = exact_proof_statement_digest(&params, &tampered_public_key, &ciphertext, declared_bound) .unwrap(); exact_digest.assert_digest_ne(tampered_key_digest); let wider_bound_digest = exact_proof_statement_digest(&params, &public_key, &ciphertext, declared_bound + 1) .unwrap(); exact_digest.assert_digest_ne(wider_bound_digest); let all_zero_ciphertext = zero_ciphertext(&params); assert_errors_contain!( "all-zero ciphertext"; bfv_ciphertext_digest(&params, &all_zero_ciphertext), ); assert_call_errors_contain!( "all-zero ciphertext"; ( &params, &public_key, &all_zero_ciphertext, 0, ); exact_proof_statement_digest, bounded_ciphertext_proof_statement_digest, ); exact_proof_statement_digest( &params, &public_key, &ciphertext, centered_residual_multiple_capacity(&params) + 1, ) .assert_err("exact residual bound"); let insufficient_exact_params = test_params(2, 45, 5, 4); insufficient_exact_params.validate().unwrap(); let insufficient_public_key = test_public_key(vec![1, 2], vec![3, 4]); let insufficient_ciphertext = test_ciphertext(vec![1, 0], vec![0, 1]); exact_proof_statement_digest( &insufficient_exact_params, &insufficient_public_key, &insufficient_ciphertext, 0, ) .assert_err("seeded BFV encryption residual bound"); bounded_ciphertext_proof_statement_digest( &params, &public_key, &ciphertext, rounded_plaintext_decoding_capacity(&params).unwrap() + 1, ) .assert_err("bounded-noise bound"); });
const COMPRESSION_SUPPORT_DISABLED: &str = "compression support disabled";
#[track_caller]
fn optional_compressed_fixture(
    result: Result<Vec<u8>, norito::Error>,
    context: &str,
) -> Option<Vec<u8>> {
    match result {
        Ok(bytes) => Some(bytes),
        Err(norito::Error::Io(error))
            if error.kind() == std::io::ErrorKind::Other
                && error.to_string() == COMPRESSION_SUPPORT_DISABLED =>
        {
            assert_eq!(error.to_string(), COMPRESSION_SUPPORT_DISABLED);
            None
        }
        Err(error) => panic!("failed to encode compressed {context}: {error}"),
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdmissionProofInputKind {
    ExactPublicKey,
    BoundedPublicKey,
    ExactCiphertext,
    BoundedCiphertext,
}
struct AdmissionProofInputFixture<'a> {
    label: &'static str,
    kind: AdmissionProofInputKind,
    params: &'a BfvParameters,
    public_key: &'a BfvPublicKey,
    public_key_bytes: &'a [u8],
    ciphertext: Option<&'a BfvCiphertext>,
    ciphertext_bytes: Option<&'a [u8]>,
    declared_bound: u128,
    proof_input_bytes: &'a [u8],
    proof_input_digest: Hash,
    mismatch_public_key_bytes: &'a [u8],
    mismatch_ciphertext_bytes: Option<&'a [u8]>,
}
impl AdmissionProofInputFixture<'_> {
    fn digest_domain(&self) -> &'static [u8] {
        match self.kind {
            AdmissionProofInputKind::ExactPublicKey => {
                BFV_EXACT_RESIDUAL_PUBLIC_KEY_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN
            }
            AdmissionProofInputKind::BoundedPublicKey => {
                BFV_BOUNDED_NOISE_PUBLIC_KEY_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN
            }
            AdmissionProofInputKind::ExactCiphertext => {
                BFV_EXACT_RESIDUAL_CIPHERTEXT_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN
            }
            AdmissionProofInputKind::BoundedCiphertext => {
                BFV_BOUNDED_NOISE_CIPHERTEXT_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN
            }
        }
    }
    fn capacity_error(&self) -> &'static str {
        match self.kind {
            AdmissionProofInputKind::ExactPublicKey | AdmissionProofInputKind::ExactCiphertext => {
                "seeded BFV encryption residual bound"
            }
            AdmissionProofInputKind::BoundedPublicKey
            | AdmissionProofInputKind::BoundedCiphertext => "fresh encryption noise bound",
        }
    }
    fn placeholder_bytes(&self) -> &'static [u8] {
        match self.kind {
            AdmissionProofInputKind::ExactPublicKey => {
                b"t\xffo\xffd\xffo pending exact BFV public-key proof input material bytes"
            }
            AdmissionProofInputKind::BoundedPublicKey => {
                b"t\xffo\xffd\xffo pending bounded BFV public-key proof input material bytes"
            }
            AdmissionProofInputKind::ExactCiphertext => {
                b"t\xffo\xffd\xffo pending exact BFV ciphertext proof input material bytes"
            }
            AdmissionProofInputKind::BoundedCiphertext => {
                b"t\xffo\xffd\xffo pending bounded BFV ciphertext proof input material bytes"
            }
        }
    }
    fn decode_proof_input(&self, bytes: &[u8]) -> Result<Vec<u8>, BfvError> {
        match self.kind {
            AdmissionProofInputKind::ExactPublicKey => {
                let material =
                    decode_bfv_exact_residual_public_key_proof_input_material_bytes_v1(bytes)?;
                Ok(norito::to_bytes(&material).unwrap())
            }
            AdmissionProofInputKind::BoundedPublicKey => {
                let material =
                    decode_bfv_bounded_noise_public_key_proof_input_material_bytes_v1(bytes)?;
                Ok(norito::to_bytes(&material).unwrap())
            }
            AdmissionProofInputKind::ExactCiphertext => {
                let material =
                    decode_bfv_exact_residual_ciphertext_proof_input_material_bytes_v1(bytes)?;
                Ok(norito::to_bytes(&material).unwrap())
            }
            AdmissionProofInputKind::BoundedCiphertext => {
                let material =
                    decode_bfv_bounded_noise_ciphertext_proof_input_material_bytes_v1(bytes)?;
                Ok(norito::to_bytes(&material).unwrap())
            }
        }
    }
    fn digest_proof_input(&self, bytes: &[u8]) -> Result<Hash, BfvError> {
        match self.kind {
            AdmissionProofInputKind::ExactPublicKey => {
                bfv_exact_residual_public_key_proof_input_material_digest_from_bytes_v1(bytes)
            }
            AdmissionProofInputKind::BoundedPublicKey => {
                bfv_bounded_noise_public_key_proof_input_material_digest_from_bytes_v1(bytes)
            }
            AdmissionProofInputKind::ExactCiphertext => {
                bfv_exact_residual_ciphertext_proof_input_material_digest_from_bytes_v1(bytes)
            }
            AdmissionProofInputKind::BoundedCiphertext => {
                bfv_bounded_noise_ciphertext_proof_input_material_digest_from_bytes_v1(bytes)
            }
        }
    }
    fn decode_and_digest_proof_input(&self, bytes: &[u8]) -> Result<(Vec<u8>, Hash), BfvError> {
        match self.kind {
            AdmissionProofInputKind::ExactPublicKey => {
                let (material, digest) =
                    bfv_exact_residual_public_key_proof_input_material_and_digest_from_bytes_v1(
                        bytes,
                    )?;
                Ok((norito::to_bytes(&material).unwrap(), digest))
            }
            AdmissionProofInputKind::BoundedPublicKey => {
                let (material, digest) =
                    bfv_bounded_noise_public_key_proof_input_material_and_digest_from_bytes_v1(
                        bytes,
                    )?;
                Ok((norito::to_bytes(&material).unwrap(), digest))
            }
            AdmissionProofInputKind::ExactCiphertext => {
                let (material, digest) =
                    bfv_exact_residual_ciphertext_proof_input_material_and_digest_from_bytes_v1(
                        bytes,
                    )?;
                Ok((norito::to_bytes(&material).unwrap(), digest))
            }
            AdmissionProofInputKind::BoundedCiphertext => {
                let (material, digest) =
                    bfv_bounded_noise_ciphertext_proof_input_material_and_digest_from_bytes_v1(
                        bytes,
                    )?;
                Ok((norito::to_bytes(&material).unwrap(), digest))
            }
        }
    }
    fn compressed_proof_input(&self) -> Option<Vec<u8>> {
        let result = match self.kind {
            AdmissionProofInputKind::ExactPublicKey => {
                let material: BfvExactResidualPublicKeyProofInputMaterialV1 =
                    norito::decode_from_bytes(self.proof_input_bytes).unwrap();
                norito::to_compressed_bytes(&material, Some(norito::CompressionConfig::default()))
            }
            AdmissionProofInputKind::BoundedPublicKey => {
                let material: BfvBoundedNoisePublicKeyProofInputMaterialV1 =
                    norito::decode_from_bytes(self.proof_input_bytes).unwrap();
                norito::to_compressed_bytes(&material, Some(norito::CompressionConfig::default()))
            }
            AdmissionProofInputKind::ExactCiphertext => {
                let material: BfvExactResidualCiphertextProofInputMaterialV1 =
                    norito::decode_from_bytes(self.proof_input_bytes).unwrap();
                norito::to_compressed_bytes(&material, Some(norito::CompressionConfig::default()))
            }
            AdmissionProofInputKind::BoundedCiphertext => {
                let material: BfvBoundedNoiseCiphertextProofInputMaterialV1 =
                    norito::decode_from_bytes(self.proof_input_bytes).unwrap();
                norito::to_compressed_bytes(&material, Some(norito::CompressionConfig::default()))
            }
        };
        optional_compressed_fixture(result, self.label)
    }
    fn structurally_decode_proof_input(&self, bytes: &[u8]) -> Vec<u8> {
        match self.kind {
            AdmissionProofInputKind::ExactPublicKey => {
                let material: BfvExactResidualPublicKeyProofInputMaterialV1 =
                    norito::decode_from_bytes(bytes).unwrap();
                norito::to_bytes(&material).unwrap()
            }
            AdmissionProofInputKind::BoundedPublicKey => {
                let material: BfvBoundedNoisePublicKeyProofInputMaterialV1 =
                    norito::decode_from_bytes(bytes).unwrap();
                norito::to_bytes(&material).unwrap()
            }
            AdmissionProofInputKind::ExactCiphertext => {
                let material: BfvExactResidualCiphertextProofInputMaterialV1 =
                    norito::decode_from_bytes(bytes).unwrap();
                norito::to_bytes(&material).unwrap()
            }
            AdmissionProofInputKind::BoundedCiphertext => {
                let material: BfvBoundedNoiseCiphertextProofInputMaterialV1 =
                    norito::decode_from_bytes(bytes).unwrap();
                norito::to_bytes(&material).unwrap()
            }
        }
    }
    fn admit(
        &self,
        params: &BfvParameters,
        public_key_bytes: &[u8],
        ciphertext_bytes: Option<&[u8]>,
        declared_bound: u128,
        proof_input_bytes: &[u8],
    ) -> Result<(), BfvError> {
        match self.kind {
            AdmissionProofInputKind::ExactPublicKey => {
                admit_bfv_exact_residual_public_key_proof_input_bytes_v1(
                    params,
                    public_key_bytes,
                    proof_input_bytes,
                )?;
            }
            AdmissionProofInputKind::BoundedPublicKey => {
                admit_bfv_bounded_noise_public_key_proof_input_bytes_v1(
                    params,
                    public_key_bytes,
                    proof_input_bytes,
                )?;
            }
            AdmissionProofInputKind::ExactCiphertext => {
                admit_bfv_exact_residual_ciphertext_proof_input_bytes_v1(
                    params,
                    public_key_bytes,
                    ciphertext_bytes.expect("exact ciphertext fixture"),
                    declared_bound,
                    proof_input_bytes,
                )?;
            }
            AdmissionProofInputKind::BoundedCiphertext => {
                admit_bfv_bounded_noise_ciphertext_proof_input_bytes_v1(
                    params,
                    public_key_bytes,
                    ciphertext_bytes.expect("bounded ciphertext fixture"),
                    declared_bound,
                    proof_input_bytes,
                )?;
            }
        }
        Ok(())
    }
    #[track_caller]
    fn assert_error(&self, result: Result<(), BfvError>, expected: &str) {
        let error = result.expect_err(self.label);
        assert!(
            error.to_string().contains(expected),
            "{}: expected {expected:?}, got {error}",
            self.label
        );
    }
    #[track_caller]
    fn assert_decode_error(&self, bytes: &[u8], expected: &str) {
        let error = self.decode_proof_input(bytes).expect_err(self.label);
        assert!(
            error.to_string().contains(expected),
            "{} decode: expected {expected:?}, got {error}",
            self.label
        );
        let error = self.digest_proof_input(bytes).expect_err(self.label);
        assert!(
            error.to_string().contains(expected),
            "{} digest: expected {expected:?}, got {error}",
            self.label
        );
        let error = self
            .decode_and_digest_proof_input(bytes)
            .expect_err(self.label);
        assert!(
            error.to_string().contains(expected),
            "{} decode-and-digest: expected {expected:?}, got {error}",
            self.label
        );
    }
    #[track_caller]
    fn assert_success(&self) {
        let public_key_digest =
            bfv_public_key_digest_from_bytes_v1(self.params, self.public_key_bytes).unwrap();
        let (
            public_key,
            ciphertext,
            proof_input_bytes,
            admitted_public_key_digest,
            admitted_ciphertext_digest,
            admitted_proof_input_digest,
        ) = match self.kind {
            AdmissionProofInputKind::ExactPublicKey => {
                let admission = admit_bfv_exact_residual_public_key_proof_input_bytes_v1(
                    self.params,
                    self.public_key_bytes,
                    self.proof_input_bytes,
                )
                .unwrap();
                (
                    admission.public_key,
                    None,
                    norito::to_bytes(&admission.proof_input).unwrap(),
                    admission.public_key_digest,
                    None,
                    admission.proof_input_digest,
                )
            }
            AdmissionProofInputKind::BoundedPublicKey => {
                let admission = admit_bfv_bounded_noise_public_key_proof_input_bytes_v1(
                    self.params,
                    self.public_key_bytes,
                    self.proof_input_bytes,
                )
                .unwrap();
                (
                    admission.public_key,
                    None,
                    norito::to_bytes(&admission.proof_input).unwrap(),
                    admission.public_key_digest,
                    None,
                    admission.proof_input_digest,
                )
            }
            AdmissionProofInputKind::ExactCiphertext => {
                let ciphertext_bytes = self
                    .ciphertext_bytes
                    .expect("exact ciphertext byte fixture");
                let admission = admit_bfv_exact_residual_ciphertext_proof_input_bytes_v1(
                    self.params,
                    self.public_key_bytes,
                    ciphertext_bytes,
                    self.declared_bound,
                    self.proof_input_bytes,
                )
                .unwrap();
                (
                    admission.public_key,
                    Some(admission.ciphertext),
                    norito::to_bytes(&admission.proof_input).unwrap(),
                    admission.public_key_digest,
                    Some(admission.ciphertext_digest),
                    admission.proof_input_digest,
                )
            }
            AdmissionProofInputKind::BoundedCiphertext => {
                let ciphertext_bytes = self
                    .ciphertext_bytes
                    .expect("bounded ciphertext byte fixture");
                let admission = admit_bfv_bounded_noise_ciphertext_proof_input_bytes_v1(
                    self.params,
                    self.public_key_bytes,
                    ciphertext_bytes,
                    self.declared_bound,
                    self.proof_input_bytes,
                )
                .unwrap();
                (
                    admission.public_key,
                    Some(admission.ciphertext),
                    norito::to_bytes(&admission.proof_input).unwrap(),
                    admission.public_key_digest,
                    Some(admission.ciphertext_digest),
                    admission.proof_input_digest,
                )
            }
        };
        assert_eq!(&public_key, self.public_key, "{}", self.label);
        if let Some(ciphertext) = ciphertext.as_ref() {
            assert_eq!(
                ciphertext,
                self.ciphertext.expect("ciphertext fixture"),
                "{}",
                self.label
            );
        }
        assert_eq!(proof_input_bytes, self.proof_input_bytes, "{}", self.label);
        assert_eq!(
            admitted_public_key_digest, public_key_digest,
            "{}",
            self.label
        );
        if let Some(ciphertext_digest) = admitted_ciphertext_digest {
            assert_eq!(
                ciphertext_digest,
                bfv_ciphertext_digest_from_bytes_v1(
                    self.params,
                    self.ciphertext_bytes.expect("ciphertext byte fixture"),
                )
                .unwrap(),
                "{}",
                self.label
            );
        }
        assert_eq!(
            admitted_proof_input_digest, self.proof_input_digest,
            "{}",
            self.label
        );
    }
    #[track_caller]
    fn assert_matrix(&self) {
        assert_eq!(
            self.proof_input_digest,
            hash_pair(self.digest_domain(), self.proof_input_bytes),
            "{}",
            self.label
        );
        assert_eq!(
            self.decode_proof_input(self.proof_input_bytes).unwrap(),
            self.proof_input_bytes,
            "{}",
            self.label
        );
        assert_eq!(
            self.digest_proof_input(self.proof_input_bytes).unwrap(),
            self.proof_input_digest,
            "{}",
            self.label
        );
        assert_eq!(
            self.decode_and_digest_proof_input(self.proof_input_bytes)
                .unwrap(),
            (self.proof_input_bytes.to_vec(), self.proof_input_digest),
            "{}",
            self.label
        );
        self.assert_success();
        let compressed_proof_input = self.compressed_proof_input();
        if let Some(compressed_proof_input) = compressed_proof_input.as_deref() {
            assert_ne!(
                compressed_proof_input, self.proof_input_bytes,
                "{}",
                self.label
            );
            assert_eq!(
                self.structurally_decode_proof_input(compressed_proof_input),
                self.proof_input_bytes,
                "{}",
                self.label
            );
            self.assert_decode_error(compressed_proof_input, "canonical v1 bytes");
            self.assert_error(
                self.admit(
                    self.params,
                    self.public_key_bytes,
                    self.ciphertext_bytes,
                    self.declared_bound,
                    compressed_proof_input,
                ),
                "canonical v1 bytes",
            );
        }
        self.assert_decode_error(
            self.placeholder_bytes(),
            "Norito-encoded BFV proof input material",
        );
        self.assert_error(
            self.admit(
                self.params,
                self.public_key_bytes,
                self.ciphertext_bytes,
                self.declared_bound,
                self.placeholder_bytes(),
            ),
            "Norito-encoded BFV proof input material",
        );
        let compressed_public_key = optional_compressed_fixture(
            norito::to_compressed_bytes(
                self.public_key,
                Some(norito::CompressionConfig::default()),
            ),
            self.label,
        );
        if let Some(compressed_public_key) = compressed_public_key.as_deref() {
            self.assert_error(
                self.admit(
                    self.params,
                    compressed_public_key,
                    self.ciphertext_bytes,
                    self.declared_bound,
                    self.proof_input_bytes,
                ),
                "canonical v1 bytes",
            );
        }
        let malformed_public_key = test_public_key(vec![1], self.public_key.a.clone());
        let malformed_public_key_bytes = norito::to_bytes(&malformed_public_key).unwrap();
        self.assert_error(
            self.admit(
                self.params,
                &malformed_public_key_bytes,
                self.ciphertext_bytes,
                self.declared_bound,
                self.placeholder_bytes(),
            ),
            "public key b",
        );
        self.assert_error(
            self.admit(
                self.params,
                self.mismatch_public_key_bytes,
                self.ciphertext_bytes,
                self.declared_bound,
                self.proof_input_bytes,
            ),
            "public key mismatch",
        );
        if let Some(ciphertext) = self.ciphertext {
            let ciphertext_bytes = self.ciphertext_bytes.expect("ciphertext byte fixture");
            let compressed_ciphertext = optional_compressed_fixture(
                norito::to_compressed_bytes(ciphertext, Some(norito::CompressionConfig::default())),
                self.label,
            );
            if let Some(compressed_ciphertext) = compressed_ciphertext.as_deref() {
                self.assert_error(
                    self.admit(
                        self.params,
                        self.public_key_bytes,
                        Some(compressed_ciphertext),
                        self.declared_bound,
                        compressed_proof_input
                            .as_deref()
                            .unwrap_or(self.proof_input_bytes),
                    ),
                    "BFV ciphertext bytes must use canonical v1 bytes",
                );
            }
            self.assert_error(
                self.admit(
                    self.params,
                    self.public_key_bytes,
                    Some(b"not canonical ciphertext"),
                    u128::MAX,
                    b"not canonical proof input",
                ),
                "caller-declared bound",
            );
            self.assert_error(
                self.admit(
                    self.params,
                    self.public_key_bytes,
                    Some(ciphertext_bytes),
                    self.declared_bound.saturating_sub(1),
                    self.proof_input_bytes,
                ),
                "declared bound mismatch",
            );
            if let Some(mismatch_ciphertext_bytes) = self.mismatch_ciphertext_bytes {
                self.assert_error(
                    self.admit(
                        self.params,
                        self.public_key_bytes,
                        Some(mismatch_ciphertext_bytes),
                        self.declared_bound,
                        self.proof_input_bytes,
                    ),
                    "ciphertext mismatch",
                );
            }
            let malformed_ciphertext = test_ciphertext(vec![1], ciphertext.c1.clone());
            let malformed_ciphertext_bytes = norito::to_bytes(&malformed_ciphertext).unwrap();
            self.assert_error(
                self.admit(
                    self.params,
                    self.public_key_bytes,
                    Some(&malformed_ciphertext_bytes),
                    self.declared_bound,
                    compressed_proof_input
                        .as_deref()
                        .unwrap_or(self.proof_input_bytes),
                ),
                "ciphertext c0",
            );
        }
        let insufficient_params = test_params(2, 45, 5, 4);
        insufficient_params.validate().unwrap();
        let insufficient_public_key = test_public_key(vec![1, 2], vec![3, 4]);
        let insufficient_ciphertext = test_ciphertext(vec![1, 0], vec![0, 1]);
        let insufficient_public_key_bytes = norito::to_bytes(&insufficient_public_key).unwrap();
        let insufficient_ciphertext_bytes = norito::to_bytes(&insufficient_ciphertext).unwrap();
        let insufficient_ciphertext_bytes = if self.ciphertext.is_some() {
            Some(insufficient_ciphertext_bytes.as_slice())
        } else {
            None
        };
        self.assert_error(
            self.admit(
                &insufficient_params,
                &insufficient_public_key_bytes,
                insufficient_ciphertext_bytes,
                0,
                b"not decoded because capacity validation runs first",
            ),
            self.capacity_error(),
        );
    }
}
bfv_logical_case!(#[test] sync exact_residual_public_key_proof_input_material_binds_secret_witness_and_statement, "exact_residual_public_key_proof_input_material_binds_secret_witness_and_statement", 72, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a6139ada14ffa5232054a6f54fafdf9ee251ae4c086839aa510f3e3ab58f1d59", "02acae0461455c1513fa9c20e3fc6aab0cb7bac6ef73f0e6c90b6880eef62bab", 2 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-exact-public-key-proof-input-keygen").unwrap(); let material = bfv_exact_residual_public_key_proof_input(&params, &secret_key, &public_key).unwrap(); assert_eq!( material.statement_hash, bfv_public_key_proof_statement_digest(&params, &public_key).unwrap() ); assert!(material.max_abs_residual_multiple <= u128::from(BFV_ERROR_MULTIPLE_BOUND)); validate_bfv_exact_residual_public_key_proof_input_material_v1(&material).unwrap(); let zero_residual_public_key = test_public_key( poly_neg_mod( &params, &poly_mul_mod(&params, &public_key.a, &secret_key.s), ), public_key.a.clone(), ); bfv_exact_residual_public_key_proof_input(&params, &secret_key, &zero_residual_public_key) .assert_err("nonzero residual"); type ExactPublicKeyMutation = fn(&mut BfvExactResidualPublicKeyProofInputMaterialV1); let mutations: &[(&str, ExactPublicKeyMutation)] = &[ ("statement hash mismatch", |candidate| { candidate.statement_hash = Hash::new(b"stale exact public-key statement") }), ("must be distinct from public-key digest", |candidate| { candidate.statement_hash = candidate.public_key_digest }), ("public-key digest mismatch", |candidate| { candidate.public_key_digest = Hash::new(b"stale exact public-key digest") }), ("residual mismatch", |candidate| { candidate.public_key_residual[0] = add_mod_u64( candidate.public_key_residual[0], candidate.params.plaintext_modulus, candidate.params.ciphertext_modulus, ) }), ("residual multiples mismatch", |candidate| { candidate.residual_multiples[0] += 1 }), ("max residual mismatch", |candidate| { candidate.max_abs_residual_multiple += 1 }), ]; for &(expected, mutate) in mutations { let mut candidate = material.clone(); mutate(&mut candidate); validate_bfv_exact_residual_public_key_proof_input_material_v1(&candidate) .assert_err(expected); } let (wrong_secret_key, _, _) = keygen_from_seed(&params, b"bfv-exact-public-key-proof-input-wrong-key").unwrap(); bfv_exact_residual_public_key_proof_input(&params, &wrong_secret_key, &public_key) .assert_err("public key"); });
bfv_logical_case!(#[test] sync exact_residual_ciphertext_proof_input_material_binds_witness_and_statement, "exact_residual_ciphertext_proof_input_material_binds_witness_and_statement", 73, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a96b64f784d7d255ba16f9f75e129f970cf2094eb8b90afecbce03f54aef17d3", "1274a96cf6c33472128e86d5495a3c071a1d1134b5c8d3761deb5a503058f615", 3 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-exact-ciphertext-proof-input-keygen").unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &[17, 88, 0, 144], b"bfv-exact-ciphertext-proof-input-encrypt", ) .unwrap(); let declared_bound = exact_fresh_bound(&params).unwrap(); let material = bfv_exact_residual_ciphertext_proof_input( &params, &public_key, &secret_key, &ciphertext, declared_bound, ) .unwrap(); assert_eq!( material.statement_hash, exact_proof_statement_digest(&params, &public_key, &ciphertext, declared_bound,).unwrap() ); assert!(material.actual_max_abs_residual_multiple > 0); assert!(material.actual_max_abs_residual_multiple <= declared_bound); validate_bfv_exact_residual_ciphertext_proof_input(&material).unwrap(); let zero_residual_ciphertext = test_ciphertext( encode_plaintext(&params, &[17, 88, 0, 144]), zero_poly(&params), ); bfv_exact_residual_ciphertext_proof_input( &params, &public_key, &secret_key, &zero_residual_ciphertext, declared_bound, ) .assert_err("nonzero residual"); let mut stale_statement = material.clone(); stale_statement.statement_hash = Hash::new(b"stale exact ciphertext statement"); validate_bfv_exact_residual_ciphertext_proof_input(&stale_statement) .assert_err("statement hash mismatch"); for (alias_digest, expected) in statement_alias_cases(material.public_key_digest, material.ciphertext_digest) { let mut aliased_statement = material.clone(); aliased_statement.statement_hash = alias_digest; validate_bfv_exact_residual_ciphertext_proof_input(&aliased_statement).assert_err(expected); } let mut aliased_public_ciphertext_digest = material.clone(); aliased_public_ciphertext_digest.public_key_digest = aliased_public_ciphertext_digest.ciphertext_digest; validate_bfv_exact_residual_ciphertext_proof_input(&aliased_public_ciphertext_digest) .assert_err("must be distinct from public-key digest"); type ExactCiphertextMutation = fn(&mut BfvExactResidualCiphertextProofInputMaterialV1); let mutations: &[(&str, ExactCiphertextMutation)] = &[ ("ciphertext digest mismatch", |candidate| { candidate.ciphertext_digest = Hash::new(b"stale exact ciphertext digest") }), ("plaintext mismatch", |candidate| { candidate.plaintext[0] = (candidate.plaintext[0] + 1) % candidate.params.plaintext_modulus }), ("scaled coefficients mismatch", |candidate| { candidate.scaled_coefficients[0] = add_mod_u64( candidate.scaled_coefficients[0], candidate.params.plaintext_modulus, candidate.params.ciphertext_modulus, ) }), ("residual multiples mismatch", |candidate| { candidate.residual_multiples[0] += 1 }), ("actual residual mismatch", |candidate| { candidate.actual_max_abs_residual_multiple += 1 }), ]; for &(expected, mutate) in mutations { let mut candidate = material.clone(); mutate(&mut candidate); validate_bfv_exact_residual_ciphertext_proof_input(&candidate).assert_err(expected); } bfv_exact_residual_ciphertext_proof_input( &params, &public_key, &secret_key, &ciphertext, material.actual_max_abs_residual_multiple - 1, ) .assert_err("exact residual bound"); let (wrong_secret_key, _, _) = keygen_from_seed(&params, b"bfv-exact-ciphertext-proof-input-wrong-key").unwrap(); bfv_exact_residual_ciphertext_proof_input( &params, &public_key, &wrong_secret_key, &ciphertext, declared_bound, ) .assert_err("public key"); });
bfv_logical_case!(#[test] sync bounded_noise_public_key_proof_input_material_binds_secret_witness_and_statement, "bounded_noise_public_key_proof_input_material_binds_secret_witness_and_statement", 74, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "1f94299009e34b9dfb2c7f29e04a5a6f17a92bb39c3c136c6954751a93c3ccd3", "7a3eb0f62796aba96615531dcde105961edd2b1be99c059c248e421ae8b70b1c", 1 => { let params = params(); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-bounded-public-key-proof-input-keygen") .unwrap(); let material = bounded_public_key_proof_input(&params, &secret_key, &public_key).unwrap(); assert_eq!( material.statement_hash, bounded_public_key_proof_statement_digest(&params, &public_key).unwrap() ); validate_centered_noise_bound( &params, &material.public_key_noise, u128::from(BFV_BOUNDED_NOISE_COEFFICIENT_BOUND), "test public-key proof input residual", ) .unwrap(); validate_bfv_bounded_noise_public_key_proof_input_material_v1(&material).unwrap(); let zero_noise_public_key = test_public_key( poly_neg_mod( &params, &poly_mul_mod(&params, &public_key.a, &secret_key.s), ), public_key.a.clone(), ); bounded_public_key_proof_input(&params, &secret_key, &zero_noise_public_key) .assert_err("nonzero noise"); type BoundedPublicKeyMutation = fn(&mut BfvBoundedNoisePublicKeyProofInputMaterialV1); let mutations: &[(&str, BoundedPublicKeyMutation)] = &[ ("statement hash mismatch", |candidate| { candidate.statement_hash = Hash::new(b"stale bounded public-key statement") }), ("must be distinct from public-key digest", |candidate| { candidate.statement_hash = candidate.public_key_digest }), ("public-key digest mismatch", |candidate| { candidate.public_key_digest = Hash::new(b"stale bounded public-key digest") }), ("residual mismatch", |candidate| { candidate.public_key_noise[0] = add_mod_u64( candidate.public_key_noise[0], 1, candidate.params.ciphertext_modulus, ) }), ("max noise mismatch", |candidate| { candidate.max_abs_noise += 1 }), ]; for &(expected, mutate) in mutations { let mut candidate = material.clone(); mutate(&mut candidate); validate_bfv_bounded_noise_public_key_proof_input_material_v1(&candidate) .assert_err(expected); } let (wrong_secret_key, _) = keygen_bounded_noise_from_seed(&params, b"bfv-bounded-public-key-proof-input-wrong-key") .unwrap(); bounded_public_key_proof_input(&params, &wrong_secret_key, &public_key) .assert_err("exceeds bound"); });
bfv_logical_case!(#[test] sync bounded_noise_ciphertext_proof_input_material_binds_witness_noise_and_statement, "bounded_noise_ciphertext_proof_input_material_binds_witness_noise_and_statement", 75, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "74172b548eafbc96fb70cbff58f68491969578a02b64418ce19850be67d9f0b5", "6d31cadcce045e79485e9126312631c72ccccfcfdfbc3095a0aee9c203e7451b", 3 => { let params = params(); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-bounded-ciphertext-proof-input-keygen") .unwrap(); let ciphertext = encrypt_bounded_noise_from_seed( &params, &public_key, &[17, 88, 0, 144], b"bfv-bounded-ciphertext-proof-input-encrypt", ) .unwrap(); let declared_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let material = bounded_ciphertext_proof_input( &params, &public_key, &secret_key, &ciphertext, declared_bound, ) .unwrap(); assert_eq!( material.statement_hash, bounded_ciphertext_proof_statement_digest( &params, &public_key, &ciphertext, declared_bound, ) .unwrap() ); assert!(material.actual_max_abs_noise > 0); assert!(material.actual_max_abs_noise <= declared_bound); validate_bounded_ciphertext_proof_input(&material).unwrap(); let zero_noise_ciphertext = test_ciphertext( encode_rounded_plaintext(&params, &[17, 88, 0, 144]).unwrap(), zero_poly(&params), ); bounded_ciphertext_proof_input( &params, &public_key, &secret_key, &zero_noise_ciphertext, declared_bound, ) .assert_err("nonzero noise"); let mut stale_statement = material.clone(); stale_statement.statement_hash = Hash::new(b"stale bounded ciphertext statement"); validate_bounded_ciphertext_proof_input(&stale_statement).assert_err("statement hash mismatch"); for (alias_digest, expected) in statement_alias_cases(material.public_key_digest, material.ciphertext_digest) { let mut aliased_statement = material.clone(); aliased_statement.statement_hash = alias_digest; validate_bounded_ciphertext_proof_input(&aliased_statement).assert_err(expected); } let mut aliased_public_ciphertext_digest = material.clone(); aliased_public_ciphertext_digest.public_key_digest = aliased_public_ciphertext_digest.ciphertext_digest; validate_bounded_ciphertext_proof_input(&aliased_public_ciphertext_digest) .assert_err("must be distinct from public-key digest"); type BoundedCiphertextMutation = fn(&mut BfvBoundedNoiseCiphertextProofInputMaterialV1); let mutations: &[(&str, BoundedCiphertextMutation)] = &[ ("ciphertext digest mismatch", |candidate| { candidate.ciphertext_digest = Hash::new(b"stale bounded ciphertext digest") }), ("plaintext mismatch", |candidate| { candidate.plaintext[0] = (candidate.plaintext[0] + 1) % candidate.params.plaintext_modulus }), ("scaled coefficients mismatch", |candidate| { candidate.scaled_coefficients[0] = add_mod_u64( candidate.scaled_coefficients[0], 1, candidate.params.ciphertext_modulus, ) }), ("noise polynomial mismatch", |candidate| { candidate.noise_polynomial[0] = add_mod_u64( candidate.noise_polynomial[0], 1, candidate.params.ciphertext_modulus, ) }), ("actual noise mismatch", |candidate| { candidate.actual_max_abs_noise += 1 }), ]; for &(expected, mutate) in mutations { let mut candidate = material.clone(); mutate(&mut candidate); validate_bounded_ciphertext_proof_input(&candidate).assert_err(expected); } bounded_ciphertext_proof_input( &params, &public_key, &secret_key, &ciphertext, material.actual_max_abs_noise - 1, ) .assert_err("rounded noise"); let (wrong_secret_key, _) = keygen_bounded_noise_from_seed(&params, b"bfv-bounded-ciphertext-proof-input-wrong-key") .unwrap(); bounded_ciphertext_proof_input( &params, &public_key, &wrong_secret_key, &ciphertext, declared_bound, ) .assert_err("exceeds bound"); });
bfv_logical_case!(#[test] sync admission_proof_input_material_digests_hash_self_describing_material, "admission_proof_input_material_digests_hash_self_describing_material", 76, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ee25ced78afb628c2af06a05b87f23d17c74e77bfb10bb2019a8e4b3db9c8996", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let (exact_secret_key, exact_public_key, _) = keygen_from_seed(&params, b"bfv-exact-admission-proof-input-digest-keygen").unwrap(); let exact_ciphertext = encrypt_from_seed( &params, &exact_public_key, &[1, 2, 3, 4], b"bfv-exact-admission-proof-input-digest-encrypt", ) .unwrap(); let exact_bound = exact_fresh_bound(&params).unwrap(); let exact_public_key_material = bfv_exact_residual_public_key_proof_input(&params, &exact_secret_key, &exact_public_key) .unwrap(); let exact_ciphertext_material = bfv_exact_residual_ciphertext_proof_input( &params, &exact_public_key, &exact_secret_key, &exact_ciphertext, exact_bound, ) .unwrap(); let (bounded_secret_key, bounded_public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-bounded-admission-proof-input-digest-keygen") .unwrap(); let bounded_ciphertext = encrypt_bounded_noise_from_seed( &params, &bounded_public_key, &[5, 6, 7, 8], b"bfv-bounded-admission-proof-input-digest-encrypt", ) .unwrap(); let bounded_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let bounded_public_key_material = bounded_public_key_proof_input(&params, &bounded_secret_key, &bounded_public_key).unwrap(); let bounded_ciphertext_material = bounded_ciphertext_proof_input( &params, &bounded_public_key, &bounded_secret_key, &bounded_ciphertext, bounded_bound, ) .unwrap(); let exact_public_key_bytes = norito::to_bytes(&exact_public_key).unwrap(); let bounded_public_key_bytes = norito::to_bytes(&bounded_public_key).unwrap(); let exact_ciphertext_bytes = norito::to_bytes(&exact_ciphertext).unwrap(); let bounded_ciphertext_bytes = norito::to_bytes(&bounded_ciphertext).unwrap(); let exact_public_key_material_bytes = norito::to_bytes(&exact_public_key_material).unwrap(); let bounded_public_key_material_bytes = norito::to_bytes(&bounded_public_key_material).unwrap(); let exact_ciphertext_material_bytes = norito::to_bytes(&exact_ciphertext_material).unwrap(); let bounded_ciphertext_material_bytes = norito::to_bytes(&bounded_ciphertext_material).unwrap(); let exact_public_key_digest = bfv_exact_residual_public_key_proof_input_material_digest_v1(&exact_public_key_material) .unwrap(); let bounded_public_key_digest = bfv_bounded_noise_public_key_proof_input_material_digest_v1(&bounded_public_key_material) .unwrap(); let exact_ciphertext_digest = bfv_exact_residual_ciphertext_proof_input_material_digest_v1(&exact_ciphertext_material) .unwrap(); let bounded_ciphertext_digest = bfv_bounded_noise_ciphertext_proof_input_material_digest_v1(&bounded_ciphertext_material) .unwrap(); for fixture in [ AdmissionProofInputFixture { label: "admission_proof_input_material_digests_hash_self_describing_material/exact_public_key", kind: AdmissionProofInputKind::ExactPublicKey, params: &params, public_key: &exact_public_key, public_key_bytes: &exact_public_key_bytes, ciphertext: None, ciphertext_bytes: None, declared_bound: 0, proof_input_bytes: &exact_public_key_material_bytes, proof_input_digest: exact_public_key_digest, mismatch_public_key_bytes: &bounded_public_key_bytes, mismatch_ciphertext_bytes: None, }, AdmissionProofInputFixture { label: "admission_proof_input_material_digests_hash_self_describing_material/bounded_public_key", kind: AdmissionProofInputKind::BoundedPublicKey, params: &params, public_key: &bounded_public_key, public_key_bytes: &bounded_public_key_bytes, ciphertext: None, ciphertext_bytes: None, declared_bound: 0, proof_input_bytes: &bounded_public_key_material_bytes, proof_input_digest: bounded_public_key_digest, mismatch_public_key_bytes: &exact_public_key_bytes, mismatch_ciphertext_bytes: None, }, AdmissionProofInputFixture { label: "admission_proof_input_material_digests_hash_self_describing_material/exact_ciphertext", kind: AdmissionProofInputKind::ExactCiphertext, params: &params, public_key: &exact_public_key, public_key_bytes: &exact_public_key_bytes, ciphertext: Some(&exact_ciphertext), ciphertext_bytes: Some(&exact_ciphertext_bytes), declared_bound: exact_bound, proof_input_bytes: &exact_ciphertext_material_bytes, proof_input_digest: exact_ciphertext_digest, mismatch_public_key_bytes: &bounded_public_key_bytes, mismatch_ciphertext_bytes: Some(&bounded_ciphertext_bytes), }, AdmissionProofInputFixture { label: "admission_proof_input_material_digests_hash_self_describing_material/bounded_ciphertext", kind: AdmissionProofInputKind::BoundedCiphertext, params: &params, public_key: &bounded_public_key, public_key_bytes: &bounded_public_key_bytes, ciphertext: Some(&bounded_ciphertext), ciphertext_bytes: Some(&bounded_ciphertext_bytes), declared_bound: bounded_bound, proof_input_bytes: &bounded_ciphertext_material_bytes, proof_input_digest: bounded_ciphertext_digest, mismatch_public_key_bytes: &exact_public_key_bytes, mismatch_ciphertext_bytes: Some(&exact_ciphertext_bytes), }, ] { fixture.assert_matrix(); } exact_public_key_digest.assert_digest_ne(bounded_public_key_digest); exact_ciphertext_digest.assert_digest_ne(bounded_ciphertext_digest); exact_public_key_digest.assert_digest_ne(exact_ciphertext_digest); bounded_public_key_digest.assert_digest_ne(bounded_ciphertext_digest); let mut stale_exact_public_key = exact_public_key_material.clone(); stale_exact_public_key.version += 1; bfv_exact_residual_public_key_proof_input_material_digest_v1(&stale_exact_public_key) .assert_err("version mismatch"); let mut stale_exact_ciphertext = exact_ciphertext_material.clone(); stale_exact_ciphertext.field_count += 1; bfv_exact_residual_ciphertext_proof_input_material_digest_v1(&stale_exact_ciphertext) .assert_err("field count mismatch"); let mut stale_bounded_public_key = bounded_public_key_material.clone(); stale_bounded_public_key.statement_hash = Hash::new(b"stale bounded public-key proof input digest"); bfv_bounded_noise_public_key_proof_input_material_digest_v1(&stale_bounded_public_key) .assert_err("statement hash mismatch"); let mut stale_bounded_ciphertext = bounded_ciphertext_material.clone(); stale_bounded_ciphertext.statement_hash = Hash::new(b"stale bounded proof input digest"); bfv_bounded_noise_ciphertext_proof_input_material_digest_v1(&stale_bounded_ciphertext) .assert_err("statement hash mismatch"); });
bfv_logical_case!(#[test] sync public_key_secret_consistency_rejects_tampered_key_material, "public_key_secret_consistency_rejects_tampered_key_material", 77, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "cbb7a686be1695d7945e173b2893099038f8fefece66446405988559852f91df", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-public-key-consistency-keygen").unwrap(); validate_public_key_secret_consistency(&params, &secret_key, &public_key).unwrap(); let all_zero_secret_key = BfvSecretKey { s: zero_poly(&params), }; assert_errors_contain!( "all zero"; validate_public_key_secret_consistency(&params, &all_zero_secret_key, &public_key), validate_bounded_noise_public_key_secret_consistency( &params, &all_zero_secret_key, &public_key, ), ); let mut non_ternary_secret = secret_key.clone(); non_ternary_secret.s[0] = (2..params.ciphertext_modulus) .find(|&coefficient| coefficient != params.ciphertext_modulus - 1) .unwrap(); assert_errors_contain!( "ternary"; validate_public_key_secret_consistency(&params, &non_ternary_secret, &public_key), validate_bounded_noise_public_key_secret_consistency( &params, &non_ternary_secret, &public_key, ), ); let all_zero_public_key = test_zero_public_key(&params); assert_errors_contain!( "all zero"; validate_public_key_secret_consistency(&params, &secret_key, &all_zero_public_key), validate_bounded_noise_public_key_secret_consistency( &params, &secret_key, &all_zero_public_key, ), ); let zero_a_public_key = test_public_key(vec![1; params.degree()], zero_poly(&params)); assert_errors_contain!( "a component"; validate_public_key_secret_consistency(&params, &secret_key, &zero_a_public_key), validate_bounded_noise_public_key_secret_consistency( &params, &secret_key, &zero_a_public_key, ), ); let mut non_plaintext_residue = public_key.clone(); non_plaintext_residue.b[0] = add_mod_u64(non_plaintext_residue.b[0], 1, params.ciphertext_modulus); validate_public_key_secret_consistency(&params, &secret_key, &non_plaintext_residue) .assert_err("non-plaintext-multiple"); let mut oversized_residual = public_key.clone(); oversized_residual.b[0] = add_mod_u64( oversized_residual.b[0], params.plaintext_modulus * (u64::from(BFV_ERROR_MULTIPLE_BOUND) + 2), params.ciphertext_modulus, ); validate_public_key_secret_consistency(&params, &secret_key, &oversized_residual) .assert_err("BFV error bound"); let (wrong_secret, _, _) = keygen_from_seed(&params, b"bfv-public-key-consistency-wrong-secret").unwrap(); validate_public_key_secret_consistency(&params, &wrong_secret, &public_key) .assert_err("residual"); });
bfv_logical_case!(#[test] sync refresh_key_transcripts_reject_tampered_public_material, "refresh_key_transcripts_reject_tampered_public_material", 78, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "35d5077947b7bbd916d2c44c473d6ea7d454978cbb5643342d98ee3bd689433b", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); validate_rotation_key_zero_refresh_transcript( &material.params, &material.public_key, &material.rotation_key, b"bfv-eval-key-rotation", ) .unwrap(); validate_rotation_key_zero_refresh_transcript( &material.params, &material.public_key, &material.rotation_key, b"bfv-eval-key-rotation-wrong-seed", ) .assert_err("deterministic encrypted-zero transcript"); validate_rotation_key_zero_refresh_transcript( &material.params, &material.public_key, &material.rotation_key, b"", ) .assert_err("must not be empty"); let all_zero_rotation_seed = vec![0_u8; 32]; validate_rotation_key_zero_refresh_transcript( &material.params, &material.public_key, &material.rotation_key, &all_zero_rotation_seed, ) .assert_err("all zero"); let oversized_rotation_seed = vec![0xA5; BFV_REFRESH_TRANSCRIPT_SEED_MAX_BYTES + 1]; validate_rotation_key_zero_refresh_transcript( &material.params, &material.public_key, &material.rotation_key, &oversized_rotation_seed, ) .assert_err("maximum supported length"); let mut tampered_rotation = material.rotation_key.clone(); tampered_rotation.zero_refresh.c0[0] = add_mod_u64( tampered_rotation.zero_refresh.c0[0], 1, material.params.ciphertext_modulus, ); validate_rotation_key_zero_refresh_transcript( &material.params, &material.public_key, &tampered_rotation, b"bfv-eval-key-rotation", ) .assert_err("deterministic encrypted-zero transcript"); let all_zero_refresh = zero_ciphertext(&material.params); let mut inert_rotation = material.rotation_key.clone(); inert_rotation.zero_refresh = all_zero_refresh.clone(); validate_rotation_key_zero_refresh_transcript( &material.params, &material.public_key, &inert_rotation, b"bfv-eval-key-rotation", ) .assert_err("rotation key zero_refresh must not be an all-zero ciphertext"); let bootstrap_seed = b"bfv-refresh-transcript-bootstrap"; let bootstrap_key = exact_bootstrap_key_from_seed( &material.params, &material.public_key, "bootstrap-refresh-key", 2, bootstrap_seed, ) .unwrap(); validate_exact_bootstrap_transcript( &material.params, &material.public_key, &bootstrap_key, bootstrap_seed, ) .unwrap(); let mut stale_public_key_digest = bootstrap_key.clone(); stale_public_key_digest.public_key_digest = Some(Hash::new(b"stale-bootstrap-public-key-digest")); validate_exact_bootstrap_transcript( &material.params, &material.public_key, &stale_public_key_digest, bootstrap_seed, ) .assert_err("public-key digest"); validate_exact_bootstrap_transcript( &material.params, &material.public_key, &bootstrap_key, b"bfv-refresh-transcript-wrong-seed", ) .assert_err("deterministic encrypted-zero transcript"); validate_exact_bootstrap_transcript( &material.params, &material.public_key, &bootstrap_key, b"", ) .assert_err("must not be empty"); let all_zero_bootstrap_seed = vec![0_u8; 32]; validate_exact_bootstrap_transcript( &material.params, &material.public_key, &bootstrap_key, &all_zero_bootstrap_seed, ) .assert_err("all zero"); let oversized_bootstrap_seed = vec![0x5A; BFV_REFRESH_TRANSCRIPT_SEED_MAX_BYTES + 1]; validate_exact_bootstrap_transcript( &material.params, &material.public_key, &bootstrap_key, &oversized_bootstrap_seed, ) .assert_err("maximum supported length"); let mut tampered_bootstrap_round = bootstrap_key.clone(); tampered_bootstrap_round.round_refreshes[1].c1[0] = add_mod_u64( tampered_bootstrap_round.round_refreshes[1].c1[0], 1, material.params.ciphertext_modulus, ); validate_exact_bootstrap_transcript( &material.params, &material.public_key, &tampered_bootstrap_round, bootstrap_seed, ) .assert_err("round_refreshes[1]"); let mut inert_bootstrap_key = bootstrap_key.clone(); inert_bootstrap_key.zero_refresh = all_zero_refresh.clone(); inert_bootstrap_key.round_refreshes[0] = all_zero_refresh; validate_exact_bootstrap_transcript( &material.params, &material.public_key, &inert_bootstrap_key, bootstrap_seed, ) .assert_err("bootstrap key zero_refresh must not be an all-zero ciphertext"); let mut drifted_key_id = bootstrap_key; drifted_key_id.key_id.push_str("-drift"); validate_exact_bootstrap_transcript( &material.params, &material.public_key, &drifted_key_id, bootstrap_seed, ) .assert_err("zero_refresh"); });
bfv_logical_case!(#[test] sync bootstrap_key_zero_refresh_proof_statement_digest_binds_public_material, "bootstrap_key_zero_refresh_proof_statement_digest_binds_public_material", 79, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4093bfe54f85ab74c2999f12d0dab9ab9eae03330a5eccc2221d4044b293cfa9", "83a282029d13bf2357b143bd19342fbf5d9618d59e1d62296957f6721d1a1f2c", 2 => { const MODES: [DeterministicBfvMode; 2] = [DeterministicBfvMode::Exact, DeterministicBfvMode::Bounded]; let material = adversarial_key_material(); let bootstrap_key = exact_bootstrap_key_from_seed( &material.params, &material.public_key, "bootstrap-proof-key", 2, b"bfv-bootstrap-proof-statement", ) .unwrap(); let digests = MODES.map(|mode| { mode.bootstrap_statement_digest(&material.params, &material.public_key, &bootstrap_key) .unwrap() }); for (mode, digest) in MODES.into_iter().zip(digests) { digest.assert_digest_eq( mode.bootstrap_statement_digest(&material.params, &material.public_key, &bootstrap_key) .unwrap(), ); } let (bootstrap_round_count, zero_refresh_digest, bootstrap_round_digests) = bootstrap_key_refresh_digest_summary_v1(&bootstrap_key).unwrap(); assert_eq!(bootstrap_round_count, 2); assert_eq!(bootstrap_round_digests.len(), 2); let statement_material = BfvBootstrapKeyProofStatementMaterial { version: BFV_BOOTSTRAP_KEY_PROOF_STATEMENT_MATERIAL_VERSION_V1, field_count: BFV_BOOTSTRAP_KEY_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1, params: material.params, public_key: material.public_key.clone(), bootstrap_round_count, zero_refresh_digest, bootstrap_round_digests, bootstrap_key: bootstrap_key.clone(), }; let statement_bytes = norito::to_bytes(&statement_material).unwrap(); for (digest, domain) in digests.into_iter().zip([ BFV_BOOTSTRAP_KEY_ZERO_REFRESH_PROOF_STATEMENT_DOMAIN, BFV_BOUNDED_NOISE_BOOTSTRAP_KEY_ZERO_REFRESH_PROOF_STATEMENT_DOMAIN, ]) { digest.assert_digest_eq(hash_pair(domain, &statement_bytes)); } digests[0].assert_digest_ne(digests[1]); let mut stale_public_key_digest = bootstrap_key.clone(); stale_public_key_digest.public_key_digest = Some(Hash::new(b"stale-bootstrap-proof-public-key-digest")); let mut placeholder_public_key_digest = bootstrap_key.clone(); placeholder_public_key_digest.public_key_digest = Some(Hash::new(b"not for production")); let all_zero_public_key = test_zero_public_key(&material.params); let mut omitted_public_key_digest = bootstrap_key.clone(); omitted_public_key_digest.public_key_digest = None; let all_zero_refresh = zero_ciphertext(&material.params); let mut all_zero_zero_refresh = bootstrap_key.clone(); all_zero_zero_refresh.zero_refresh = all_zero_refresh.clone(); all_zero_zero_refresh.round_refreshes[0] = all_zero_refresh.clone(); let mut all_zero_round_refresh = bootstrap_key.clone(); all_zero_round_refresh.round_refreshes[1] = all_zero_refresh; let mut mismatched_zero_refresh = bootstrap_key.clone(); mismatched_zero_refresh.zero_refresh = mismatched_zero_refresh.round_refreshes[1].clone(); bootstrap_key_refresh_digest_summary_v1(&mismatched_zero_refresh) .assert_err("zero_refresh must match round_refreshes[0]"); for (key, public_key, expected) in [ ( &stale_public_key_digest, &material.public_key, "public-key digest", ), ( &placeholder_public_key_digest, &material.public_key, "placeholder", ), (&omitted_public_key_digest, &all_zero_public_key, "all zero"), ( &all_zero_zero_refresh, &material.public_key, "all-zero refresh ciphertext", ), ( &all_zero_round_refresh, &material.public_key, "all-zero refresh ciphertext", ), ( &mismatched_zero_refresh, &material.public_key, "zero_refresh must match round_refreshes[0]", ), ] { for mode in MODES { mode.bootstrap_statement_digest(&material.params, public_key, key) .assert_err(expected); } } let mut duplicated_round_refresh = bootstrap_key.clone(); duplicated_round_refresh.round_refreshes[1] = duplicated_round_refresh.round_refreshes[0].clone(); bootstrap_key_refresh_digest_summary_v1(&duplicated_round_refresh) .assert_err("duplicate round refresh ciphertext"); let mut tampered_refresh = bootstrap_key.clone(); tampered_refresh.round_refreshes[1].c0[0] = add_mod_u64( tampered_refresh.round_refreshes[1].c0[0], 1, material.params.ciphertext_modulus, ); let three_round_key = exact_bootstrap_key_from_seed( &material.params, &material.public_key, "bootstrap-proof-key-three-rounds", 3, b"bfv-bootstrap-proof-statement-three-rounds", ) .unwrap(); let mut reordered_rounds = three_round_key.clone(); reordered_rounds.round_refreshes.swap(1, 2); for (mode, baseline) in MODES.into_iter().zip(digests) { baseline.assert_digest_ne( mode.bootstrap_statement_digest( &material.params, &material.public_key, &tampered_refresh, ) .unwrap(), ); let three_round_digest = mode .bootstrap_statement_digest(&material.params, &material.public_key, &three_round_key) .unwrap(); three_round_digest.assert_digest_ne( mode.bootstrap_statement_digest( &material.params, &material.public_key, &reordered_rounds, ) .unwrap(), ); } });
bfv_logical_case!(#[test] sync bootstrap_key_transcript_proof_statement_digest_binds_governance_inventory, "bootstrap_key_transcript_proof_statement_digest_binds_governance_inventory", 80, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a0dde83368bef49191566f0147d07aed72ccfe1bac271ad180f7c1de9cd1fe3d", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let bootstrap_seed = b"bfv-bootstrap-transcript-proof-statement"; let bootstrap_key = exact_bootstrap_key_from_seed( &material.params, &material.public_key, "bootstrap-transcript-proof-key", 2, bootstrap_seed, ) .unwrap(); let bundle = test_evaluation_key_bundle( material.relinearization_key.clone(), vec![material.rotation_key.clone()], vec![material.galois_key.clone()], Some(bootstrap_key.clone()), ); let rotation_transcripts = [test_rotation_transcript(1, b"bfv-eval-key-rotation")]; let bootstrap = test_bootstrap_transcript("bootstrap-transcript-proof-key", 2, bootstrap_seed); let digest = assert_refresh_transcript_binding(RefreshTranscriptBindingCase { mode: DeterministicBfvMode::Exact, bundle: &bundle, params: &material.params, public_key: &material.public_key, rotations: &rotation_transcripts, bootstrap, }); let bootstrap_transcript = Some(bootstrap); assert_errors_contain!( "deterministic encrypted-zero transcript"; bundle.validate_bounded_noise_refresh_transcripts( &material.params, &material.public_key, &rotation_transcripts, bootstrap_transcript, ), bundle.bounded_noise_refresh_transcript_digest( &material.params, &material.public_key, &rotation_transcripts, bootstrap_transcript, ), bundle.bounded_noise_bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &material.params, &material.public_key, &rotation_transcripts, bootstrap_transcript, ), ); let three_round_bootstrap_seed = b"bfv-bootstrap-transcript-proof-statement-three-rounds"; let three_round_bootstrap_key = exact_bootstrap_key_from_seed( &material.params, &material.public_key, "bootstrap-transcript-proof-key-three-rounds", 3, three_round_bootstrap_seed, ) .unwrap(); let three_round_bootstrap_transcript = Some(test_bootstrap_transcript( "bootstrap-transcript-proof-key-three-rounds", 3, three_round_bootstrap_seed, )); let three_round_bundle = BfvEvaluationKeyBundle { bootstrap_key: Some(three_round_bootstrap_key), ..bundle.clone() }; let three_round_digest = three_round_bundle .bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &material.params, &material.public_key, &rotation_transcripts, three_round_bootstrap_transcript, ) .unwrap() .unwrap(); digest.assert_digest_ne(three_round_digest); let mut reordered_round_bundle = three_round_bundle; reordered_round_bundle .bootstrap_key .as_mut() .unwrap() .round_refreshes .swap(1, 2); reordered_round_bundle .bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &material.params, &material.public_key, &rotation_transcripts, three_round_bootstrap_transcript, ) .assert_err("round_refreshes[1]"); let wrong_bootstrap_seed = Some(test_bootstrap_transcript( "bootstrap-transcript-proof-key", 2, b"bfv-bootstrap-transcript-proof-wrong-seed", )); bundle .bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &material.params, &material.public_key, &rotation_transcripts, wrong_bootstrap_seed, ) .assert_err("deterministic encrypted-zero transcript"); });
bfv_logical_case!(#[test] sync bootstrap_key_proof_statement_digest_preflights_public_metadata, "bootstrap_key_proof_statement_digest_preflights_public_metadata", 81, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e9a981645bc4076288a56b62fe69499fce0aca2a911df8a0226c2ebc2f0f0992", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let malformed_public_key = test_public_key(Vec::new(), Vec::new()); let malformed_refresh = test_ciphertext(Vec::new(), Vec::new()); let blank_key_id = bootstrap_key_with_rounds("", 1, &malformed_refresh, vec![malformed_refresh.clone()]); assert_call_errors_contain!( "bootstrap key id"; ( &params, &malformed_public_key, &blank_key_id, ); exact_bootstrap_statement_digest, bounded_bootstrap_statement_digest, ); let mut full_mode_blank_key_id = blank_key_id.clone(); full_mode_blank_key_id.mode = BfvBootstrapKeyMode::FullBootstrapV1; assert_call_errors_contain!( "bootstrap key id"; ( &params, &malformed_public_key, &full_mode_blank_key_id, ); exact_bootstrap_statement_digest, bounded_bootstrap_statement_digest, ); let missing_round = bootstrap_key_with_rounds( "bootstrap-proof-key", 2, &malformed_refresh, vec![malformed_refresh.clone()], ); exact_bootstrap_statement_digest(&params, &malformed_public_key, &missing_round) .assert_err("round refresh ciphertexts"); let malformed_shape = bootstrap_key_with_rounds( "bootstrap-proof-key", 1, &malformed_refresh, vec![malformed_refresh.clone()], ); exact_bootstrap_statement_digest(&params, &malformed_public_key, &malformed_shape) .assert_err("public key b length"); });
bfv_logical_case!(#[test] sync full_bootstrap_circuit_material_validation_binds_registered_profile, "full_bootstrap_circuit_material_validation_binds_registered_profile", 82, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "38c26484ae60c0b0ad6a8c649d9333290b3a5d8324a1c0a45c601cd09eefd741", "a8fd55ce9a8b7d70ef36ab21ec8f874aabb21be7943c3b41f667d07fee5655fe", 6 => { let params = ram_lfe_bfv_parameters_v1(); let material = sample_bootstrap_material(&params); validate_circuit_material(&params, &material).unwrap(); let digest = circuit_material_digest(&params, &material).unwrap(); digest.assert_digest_eq(circuit_material_digest(&params, &material).unwrap()); let material_bytes = norito::to_bytes(&material).unwrap(); assert_eq!( decode_circuit_material_bytes(&params, &material_bytes).unwrap(), material ); assert_eq!( circuit_material_digest_from_bytes(&params, &material_bytes).unwrap(), digest ); let (decoded_material_from_digest_helper, material_digest_from_bytes) = circuit_material_and_digest_from_bytes(&params, &material_bytes).unwrap(); assert_eq!(decoded_material_from_digest_helper, material); assert_eq!(material_digest_from_bytes, digest); let compressed_material_bytes = norito::to_compressed_bytes(&material, Some(norito::CompressionConfig::default())).unwrap(); assert_ne!(compressed_material_bytes, material_bytes); let structurally_decoded_material: CircuitMaterial = norito::decode_from_bytes(&compressed_material_bytes).unwrap(); assert_eq!(structurally_decoded_material, material); assert_errors_contain!( "canonical v1 bytes"; decode_circuit_material_bytes(&params, &compressed_material_bytes), ); assert_call_errors_contain!( "canonical v1 bytes"; ( &params, &compressed_material_bytes, ); circuit_material_digest_from_bytes, circuit_material_and_digest_from_bytes, ); let split_placeholder_material_bytes = b"t\xffo\xffd\xffo pending BFV full-bootstrap circuit material bytes".to_vec(); assert_call_errors_contain!( "Norito-encoded BFV material"; ( &params, &split_placeholder_material_bytes, ); decode_circuit_material_bytes, circuit_material_digest_from_bytes, circuit_material_and_digest_from_bytes, ); digest.assert_digest_eq(hash_pair( BFV_FULL_BOOTSTRAP_CIRCUIT_MATERIAL_DIGEST_DOMAIN, material_bytes.as_slice(), )); let mut wrong_circuit = material.clone(); wrong_circuit.circuit_id = "iroha_bfv_full_bootstrap_v2".to_owned(); validate_circuit_material(&params, &wrong_circuit).assert_err("canonical"); let mut wrong_parameter_digest = material.clone(); wrong_parameter_digest.parameter_digest = Hash::new(b"wrong-bfv-full-bootstrap-params"); validate_circuit_material(&params, &wrong_parameter_digest).assert_err("parameter digest"); for (_label, set_digest) in CIRCUIT_MATERIAL_PROFILE_DIGEST_SETTERS { let mut zero_profile_digest = material.clone(); set_digest( &mut zero_profile_digest, Hash::prehashed([0_u8; Hash::LENGTH]), ); validate_circuit_material(&params, &zero_profile_digest).assert_err("zero hash"); let mut placeholder_profile_digest = material.clone(); set_digest( &mut placeholder_profile_digest, Hash::new(b"replace before production"), ); validate_circuit_material(&params, &placeholder_profile_digest).assert_err("placeholder"); } let mut rns_digest_copied_from_parameter = material.clone(); rns_digest_copied_from_parameter.rns_modulus_chain_digest = rns_digest_copied_from_parameter.parameter_digest; assert_call_errors_contain!( "RNS modulus-chain digest must be distinct from parameter digest"; ( &params, &rns_digest_copied_from_parameter, ); validate_circuit_material, circuit_material_digest, ); type CircuitMaterialMutation = fn(&mut CircuitMaterial); let mutations: &[(&str, CircuitMaterialMutation)] = &[ ( "key-switch decomposition-chain digest must be distinct from RNS modulus-chain digest", |m| m.key_switch_decomposition_chain_digest = m.rns_modulus_chain_digest, ), ( "centered scale-round source-chain digest must be distinct from key-switch decomposition-chain digest", |m| { m.centered_scale_round_source_chain_digest = m.key_switch_decomposition_chain_digest }, ), ("zero hash", |m| { m.accumulator_digest = Hash::prehashed([0_u8; Hash::LENGTH]) }), ("zero hash", |m| { m.proof_public_input_schema_digest = Hash::prehashed([0_u8; Hash::LENGTH]) }), ("placeholder", |m| { m.proof_key_pair_commitment = Hash::new(b"pending BFV full-bootstrap proof-key pair commitment") }), ("placeholder", |m| { m.prover_key_material_commitment = Hash::new(b"placeholder full-bootstrap prover-key commitment") }), ("placeholder", |m| { m.accumulator_digest = Hash::new(b"draft") }), ("placeholder", |m| { m.prover_key_digest = Hash::new(b"not-production-ready") }), ("placeholder", |m| { m.proof_key_pair_commitment = Hash::new(b"mock") }), ("placeholder", |m| { m.verifier_key_material_commitment = Hash::new(b"fixture") }), ("placeholder", |m| { m.proof_key_pair_commitment = hash_pair( BFV_FULL_BOOTSTRAP_EVALUATOR_ARTIFACT_SET_DIGEST_DOMAIN, b"transient proof-key pair commitment outside evaluator artifact set digest v1", ) }), ("placeholder", |m| { m.verifier_key_material_commitment = hash_pair( BFV_FULL_BOOTSTRAP_EVALUATOR_ARTIFACT_SET_DIGEST_DOMAIN, b"transient verifier-key material commitment outside evaluator artifact set digest v1", ) }), ("placeholder", |m| { m.prover_key_digest = Hash::new(b"placeholder BFV full-bootstrap native proof key payload") }), ("placeholder", |m| { m.verifier_key_digest = Hash::new( [ BFV_FULL_BOOTSTRAP_PLACEHOLDER_MATERIAL_DIGEST_DELAY_PREFIXES[0], b"placeholder BFV full-bootstrap native proof key payload", ] .concat(), ) }), ("placeholder", |m| { m.verifier_key_material_commitment = hash_triple( b" \n\t", BFV_FULL_BOOTSTRAP_PLACEHOLDER_MATERIAL_DIGEST_DELAY_PREFIXES[0], b"placeholder BFV full-bootstrap native proof key payload", ) }), ("placeholder", |m| { m.verifier_key_material_commitment = Hash::new(b"replace before production") }), ("distinct from proof-key pair commitment", |m| { m.prover_key_material_commitment = m.proof_key_pair_commitment }), ("distinct from proof-key pair commitment", |m| { m.verifier_key_material_commitment = m.proof_key_pair_commitment }), ("distinct", |m| { m.blind_rotation_key_digest = m.coefficient_to_slot_key_digest }), ("distinct", |m| m.verifier_key_digest = m.prover_key_digest), ("distinct", |m| { m.coefficient_to_slot_key_digest = m.parameter_digest }), ("distinct", |m| { m.proof_public_input_schema_digest = m.rns_modulus_chain_digest }), ("greater than zero", |m| m.max_bootstrap_depth = 0), ("supported limit", |m| { m.max_bootstrap_depth = BFV_FULL_BOOTSTRAP_MAX_CIRCUIT_DEPTH + 1 }), ]; for &(expected, mutate) in mutations { let mut candidate = material.clone(); mutate(&mut candidate); validate_circuit_material(&params, &candidate).assert_err(expected); } for (_label, sentinel) in [ ( "dotted replace-before-production", b"replace.before.production".as_slice(), ), ("punctuated change-me", b"change.me".as_slice()), ( "dotted not-production-ready", b"not.production.ready".as_slice(), ), ("slash test-only", b"test/only".as_slice()), ("spaced your-audit", b"your audit".as_slice()), ("dotted your-proof", b"your.proof".as_slice()), ] { let mut separator_placeholder_material = material.clone(); separator_placeholder_material.verifier_key_material_commitment = Hash::new(sentinel); validate_circuit_material(&params, &separator_placeholder_material) .assert_err("placeholder"); } });
bfv_logical_case!(#[test] sync full_bootstrap_material_proof_profile_binds_expected_verifier_inputs, "full_bootstrap_material_proof_profile_binds_expected_verifier_inputs", 83, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "48f770454ff15d0dfb83cee41d9600b2430fe53c6868a330881517546dcecacf", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let material = sample_bootstrap_material(&params); let expected_schema_digest = material.proof_public_input_schema_digest; let expected_verifier_key_material_commitment = material.verifier_key_material_commitment; validate_material_proof_profile( &params, &material, &expected_schema_digest, Some(&expected_verifier_key_material_commitment), ) .unwrap(); validate_material_proof_profile(&params, &material, &expected_schema_digest, None).unwrap(); let wrong_schema_digest = Hash::new(b"wrong-bfv-full-bootstrap-proof-schema"); validate_material_proof_profile( &params, &material, &wrong_schema_digest, Some(&expected_verifier_key_material_commitment), ) .assert_err("public-input schema digest"); let placeholder_schema_digest = Hash::new(b"draft"); validate_material_proof_profile( &params, &material, &placeholder_schema_digest, Some(&expected_verifier_key_material_commitment), ) .assert_err("placeholder"); let wrong_verifier_key_material_commitment = Hash::new(b"wrong-bfv-full-bootstrap-verifier-key-material-commitment"); validate_material_proof_profile( &params, &material, &expected_schema_digest, Some(&wrong_verifier_key_material_commitment), ) .assert_err("verifier-key material commitment"); let placeholder_verifier_key_material_commitment = Hash::new(b"replace before production"); validate_material_proof_profile( &params, &material, &expected_schema_digest, Some(&placeholder_verifier_key_material_commitment), ) .assert_err("placeholder"); let zero_digest = Hash::prehashed([0_u8; Hash::LENGTH]); assert_errors_contain!( "zero hash"; validate_material_proof_profile( &params, &material, &zero_digest, Some(&expected_verifier_key_material_commitment), ), validate_material_proof_profile( &params, &material, &expected_schema_digest, Some(&zero_digest), ), ); });
bfv_logical_case!(#[test] sync full_bootstrap_release_audit_artifact_byte_builders_emit_canonical_headered_bytes, "full_bootstrap_release_audit_artifact_byte_builders_emit_canonical_headered_bytes", 84, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5004514a7242fbd450e52f3f1127ce8b029606059e54d498eaba83d045b35374", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "full_bootstrap_release_audit_artifact_byte_builders_emit_canonical_headered_bytes", ); });
bfv_logical_case!(#[test] sync full_bootstrap_release_audit_external_digests_reject_non_production_body_sentinels, "full_bootstrap_release_audit_external_digests_reject_non_production_body_sentinels", 85, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a2f69ccd904373084d6b0d4622a40f461b10e2863709285ce1b402d45c8b3358", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "full_bootstrap_release_audit_external_digests_reject_non_production_body_sentinels", ); });
bfv_logical_case!(#[test] sync full_bootstrap_release_audit_artifact_digest_fails_fast_on_oversized_inputs, "full_bootstrap_release_audit_artifact_digest_fails_fast_on_oversized_inputs", 86, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "48a7fffef4f936a193c64f2abcf460500ab7dab2da8b1e098edab01e95dcb01c", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_release_audit_fixture( "full_bootstrap_release_audit_artifact_digest_fails_fast_on_oversized_inputs", ); });
bfv_logical_case!(#[test] sync full_bootstrap_release_audit_evidence_binds_generated_artifacts, "full_bootstrap_release_audit_evidence_binds_generated_artifacts", 87, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9dc2ec2acd6e88ccd58ba9abbe67b2e987c2d669afbc3358adb2b73759894fc1", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { run_large_stack_release_audit_test( full_bootstrap_release_audit_evidence_binds_generated_artifacts_inner, ); });
fn full_bootstrap_release_audit_evidence_binds_generated_artifacts_inner() {
    let params = ram_lfe_bfv_parameters_v1();
    let artifacts = sample_bootstrap_artifacts(&params);
    let material = sample_material_for_artifacts(&params, &artifacts);
    let evidence = audit_evidence(&params, &material, &artifacts).unwrap();
    validate_audit_evidence(&evidence).unwrap();
    assert_eq!(
        evidence.version,
        BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_EVIDENCE_VERSION_V1
    );
    assert_eq!(
        evidence.field_count,
        BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_EVIDENCE_FIELD_COUNT_V1
    );
    assert_eq!(evidence.circuit_id, BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1);
    assert_eq!(evidence.max_bootstrap_depth, material.max_bootstrap_depth);
    assert_eq!(evidence.parameter_digest, material.parameter_digest);
    assert_eq!(
        evidence.artifact_bundle_digest,
        bfv_full_bootstrap_circuit_artifact_bundle_digest(&params, &material, &artifacts).unwrap()
    );
    assert_eq!(
        evidence.evaluator_artifact_set_digest,
        bfv_full_bootstrap_evaluator_artifact_set_digest_from_governed_material_v1(&material)
            .unwrap()
    );
    assert_eq!(evidence.prover_key.key_role, ArtifactRole::ProverKey);
    assert_eq!(evidence.verifier_key.key_role, ArtifactRole::VerifierKey);
    assert_ne!(
        evidence.prover_key.native_payload_digest,
        evidence.verifier_key.native_payload_digest
    );
    assert_eq!(
        evidence.prover_key.native_circuit_fingerprint,
        evidence.verifier_key.native_circuit_fingerprint
    );
    assert_eq!(
        evidence.prover_key.generated_circuit_body_digest,
        evidence.verifier_key.generated_circuit_body_digest
    );
    for (label, enabled) in [
        (
            "canonical base transcript label",
            evidence
                .proof_profile
                .requires_canonical_base_transcript_label,
        ),
        (
            "artifact-bound prover input",
            evidence.proof_profile.validates_artifact_bound_prover_input,
        ),
        (
            "transcript public openings",
            evidence
                .proof_profile
                .validates_transcript_public_opening_material,
        ),
        (
            "Merkle roots",
            evidence.proof_profile.validates_merkle_path_roots,
        ),
        (
            "FRI query chain",
            evidence.proof_profile.validates_fri_query_chain,
        ),
        (
            "AIR composition",
            evidence.proof_profile.requires_zero_air_composition_values,
        ),
    ] {
        assert!(enabled, "missing release-audit proof obligation: {label}");
    }
    let artifact_bundle_bytes = norito::to_bytes(&artifacts).unwrap();
    let evidence_bytes = norito::to_bytes(&evidence).unwrap();
    assert_eq!(
        norito::decode_from_bytes::<AuditEvidence>(&evidence_bytes).unwrap(),
        evidence
    );
    assert_eq!(
        decode_audit_evidence_bytes(&evidence_bytes).unwrap(),
        evidence
    );
    let digest = bfv_full_bootstrap_release_audit_evidence_digest_v1(&evidence).unwrap();
    assert_eq!(
        digest,
        hash_pair(
            BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_EVIDENCE_DIGEST_DOMAIN,
            &evidence_bytes,
        )
    );
    assert_eq!(
        digest,
        bfv_full_bootstrap_release_audit_evidence_digest_from_bytes_v1(&evidence_bytes).unwrap()
    );
    assert_eq!(
        digest,
        bfv_full_bootstrap_release_audit_evidence_digest(&params, &material, &artifacts).unwrap()
    );
    assert_eq!(
        validate_audit_evidence_bytes(&params, &material, &artifact_bundle_bytes, &evidence_bytes,)
            .unwrap(),
        (artifacts.clone(), evidence.clone())
    );
    let compressed_evidence =
        norito::to_compressed_bytes(&evidence, Some(norito::CompressionConfig::default())).unwrap();
    assert_ne!(compressed_evidence, evidence_bytes);
    assert_eq!(
        norito::decode_from_bytes::<AuditEvidence>(&compressed_evidence).unwrap(),
        evidence
    );
    decode_audit_evidence_bytes(&compressed_evidence).assert_err("canonical v1 bytes");
    let generated_circuit_body =
        native_generated_circuit_body(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap();
    assert_eq!(
        evidence.prover_key.generated_circuit_body_digest,
        sha256(&generated_circuit_body)
    );
    assert_eq!(
        evidence.prover_key.native_payload_digest,
        sha256(encode_native_prover_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap())
    );
    assert_eq!(
        evidence.verifier_key.native_payload_digest,
        sha256(encode_native_verifier_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap())
    );
    let (audit_report_bytes, audit_archive_bytes) =
        audit_report_and_archive_bytes_for_artifacts(&params, &material, &artifacts).unwrap();
    assert!(audit_report_bytes.starts_with(BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_REPORT_HEADER_V1));
    assert!(audit_archive_bytes.starts_with(BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_ARCHIVE_HEADER_V1));
    let evidence_digest_hex = hex::encode(<[u8; Hash::LENGTH]>::from(digest));
    for (label, bytes) in [
        ("report", audit_report_bytes.as_slice()),
        ("archive", audit_archive_bytes.as_slice()),
    ] {
        assert!(
            bytes
                .windows(evidence_digest_hex.len())
                .any(|window| window == evidence_digest_hex.as_bytes()),
            "generated audit {label} must bind the release-evidence digest"
        );
    }
    let mut stale_bundle_digest = evidence.clone();
    stale_bundle_digest.artifact_bundle_digest = Hash::new(b"stale artifact bundle digest");
    validate_audit_evidence(&stale_bundle_digest).assert_err("artifact bundle digest mismatch");
    let mut aliased_aggregate_digest = evidence.clone();
    aliased_aggregate_digest.evaluator_artifact_set_digest =
        aliased_aggregate_digest.artifact_bundle_digest;
    validate_audit_evidence(&aliased_aggregate_digest)
        .assert_err("evaluator artifact set digest must be distinct");
    let mut downgraded_profile = evidence.clone();
    downgraded_profile
        .proof_profile
        .requires_canonical_base_transcript_label = false;
    validate_audit_evidence(&downgraded_profile).assert_err("transcript-bound opening schedule");
    let mut wrong_key_role = evidence.clone();
    wrong_key_role.verifier_key.key_role = ArtifactRole::ProverKey;
    bfv_full_bootstrap_release_audit_evidence_digest_v1(&wrong_key_role).assert_err("role");
    let mut stale_artifacts = artifacts;
    stale_artifacts.accumulator[0] ^= 1;
    audit_evidence(&params, &material, &stale_artifacts).assert_err("accumulator artifact digest");
    audit_report_and_archive_bytes_for_artifacts(&params, &material, &stale_artifacts)
        .assert_err("accumulator artifact digest");
}
bfv_logical_case!(#[test] sync full_bootstrap_release_audit_evidence_rejects_registered_profile_digest_aliases, "full_bootstrap_release_audit_evidence_rejects_registered_profile_digest_aliases", 88, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "22b72d643df1ab8f2c39d092cdf507904a74a3b55814559edcd72eb8bd344793", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let artifacts = sample_bootstrap_artifacts(&params); let material = sample_material_for_artifacts(&params, &artifacts); let evidence = audit_evidence(&params, &material, &artifacts).unwrap(); let mut rns_digest_copied_from_parameter_evidence = evidence.clone(); rns_digest_copied_from_parameter_evidence.rns_modulus_chain_digest = rns_digest_copied_from_parameter_evidence.parameter_digest; assert_errors_contain!( "RNS modulus-chain digest must be distinct from parameter digest"; validate_audit_evidence(&rns_digest_copied_from_parameter_evidence), bfv_full_bootstrap_release_audit_evidence_digest_v1( &rns_digest_copied_from_parameter_evidence, ), ); let mut key_switch_digest_copied_from_rns_evidence = evidence; key_switch_digest_copied_from_rns_evidence.key_switch_decomposition_chain_digest = key_switch_digest_copied_from_rns_evidence.rns_modulus_chain_digest; validate_audit_evidence(&key_switch_digest_copied_from_rns_evidence).assert_err( "key-switch decomposition-chain digest must be distinct from RNS modulus-chain digest", ); });
bfv_logical_case!(#[test] sync full_bootstrap_release_audit_string_metadata_rejects_placeholders, "full_bootstrap_release_audit_string_metadata_rejects_placeholders", 89, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "645ea1f2aebd5a7cd814c1466df8561e46878fc60052237001bdef87bf0b822b", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let artifacts = sample_bootstrap_artifacts(&params); let material = sample_material_for_artifacts(&params, &artifacts); let evidence = audit_evidence(&params, &material, &artifacts).unwrap(); fn decorated_placeholder(text: &str) -> String { let mut value = "\0".to_owned(); value.push_str(text); value.push('\0'); value } type AuditEvidenceStringMutation = fn(&mut AuditEvidence); let mutations: &[(&str, &str, AuditEvidenceStringMutation)] = &[ ("proof profile backend", "placeholder text", |e| { e.proof_profile.backend = "replace_before_production".to_owned() }), ( "binary-decorated proof profile backend", "placeholder text", |e| e.proof_profile.backend = decorated_placeholder("replace_before_production"), ), ( "whitespace-prefixed proof profile backend", "placeholder text", |e| e.proof_profile.backend = " replace_before_production".to_owned(), ), ("proof profile key format", "placeholder text", |e| { e.proof_profile.key_format = "\x54\x4f\x44\x4f_release-audit_proof_profile_key_format".to_owned() }), ("proof profile proof system", "placeholder text", |e| { e.proof_profile.proof_system = "not-production-ready".to_owned() }), ("proof profile field", "placeholder text", |e| { e.proof_profile.field = "replace-me".to_owned() }), ("prover native payload kind", "placeholder text", |e| { e.prover_key.native_payload_kind = "draft".to_owned() }), ( "binary-decorated native payload kind", "placeholder text", |e| { e.verifier_key.native_payload_kind = decorated_placeholder("\x54\x4f\x44\x4f verifier native payload kind") }, ), ( "whitespace-prefixed native payload kind", "placeholder text", |e| { e.verifier_key.native_payload_kind = " \x54\x4f\x44\x4f verifier native payload kind".to_owned() }, ), ("proof profile backend", "canonical", |e| { e.proof_profile.backend = "stark-fri-v2".to_owned() }), ("proof profile key format", "canonical", |e| { e.proof_profile.key_format = "transparent-stark-fri-v2".to_owned() }), ("proof profile proof system", "canonical", |e| { e.proof_profile.proof_system = "plonk".to_owned() }), ("proof profile field", "canonical", |e| { e.proof_profile.field = "bn254".to_owned() }), ("prover native payload kind", "canonical", |e| { e.prover_key.native_payload_kind = BFV_FULL_BOOTSTRAP_NATIVE_VERIFIER_PAYLOAD_KIND_V1.to_owned() }), ]; for &(_field, expected, mutate) in mutations { let mut candidate = evidence.clone(); mutate(&mut candidate); validate_audit_evidence(&candidate).assert_err(expected); } let reviewer_key_pair = crate::KeyPair::try_from_seed(vec![0xA7; 32], crate::Algorithm::Ed25519).unwrap(); let audit_report_digest = Hash::new(b"bfv-release-audit-string-metadata-report"); let audit_evidence_archive_digest = Hash::new(b"bfv-release-audit-string-metadata-archive"); let payload = bfv_full_bootstrap_release_audit_signoff_payload_v1( &evidence, audit_report_digest, audit_evidence_archive_digest, "sora-zk-audit-wg-2026", reviewer_key_pair.public_key(), ) .unwrap(); type SignoffPayloadMutation = fn(&mut AuditSignoffPayload); let mutations: &[(&str, SignoffPayloadMutation)] = &[ ("placeholder text", |candidate| { candidate.circuit_id = "not-production-ready".to_owned() }), ("placeholder text", |candidate| { candidate.circuit_id = "\0\x54\x4f\x44\x4f release-audit signoff circuit id\0".to_owned() }), ("canonical", |candidate| { candidate.circuit_id = "soracloud_fhe_full_bootstrap_material_v1".to_owned() }), ]; for &(expected, mutate) in mutations { let mut candidate = payload.clone(); mutate(&mut candidate); validate_audit_signoff_payload(&candidate).assert_err(expected); } let record = build_audit_record( &params, &material, &artifacts, audit_report_digest, audit_evidence_archive_digest, "sora-zk-audit-wg-2026", reviewer_key_pair.private_key(), ) .unwrap(); let manifest = audit_manifest(&record).unwrap(); type AuditManifestMutation = fn(&mut AuditManifest); let mutations: &[(&str, AuditManifestMutation)] = &[ ("placeholder text", |candidate| { candidate.circuit_id = "\x54\x4f\x44\x4f_release-audit_manifest_circuit_id".to_owned() }), ("canonical", |candidate| { candidate.circuit_id = "soracloud_fhe_full_bootstrap_material_v1".to_owned() }), ("placeholder text", |candidate| { candidate.audit_scope = "replace_before_production".to_owned() }), ("canonical", |candidate| { candidate.audit_scope = "bfv-full-bootstrap-release-audit-dev-only".to_owned() }), ("placeholder text", |candidate| { candidate.audit_scope = "\0\x54\x4f\x44\x4f release-audit manifest scope\0".to_owned() }), ]; for &(expected, mutate) in mutations { let mut candidate = manifest.clone(); mutate(&mut candidate); validate_audit_manifest(&candidate).assert_err(expected); } });
bfv_logical_case!(#[test] sync full_bootstrap_artifact_bundle_binds_material_commitments_and_execution_preflight, "full_bootstrap_artifact_bundle_binds_material_commitments_and_execution_preflight", 90, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "81c07f71d3d00af7027c6315e913bbc3ff776dc781ccabdd015b8c5dd7304d60", "eeebe8ca8d6d5f44fe483a7b64abc919c70f62a7ce58d4648381325c0a10df33", 9 => { let params = ram_lfe_bfv_parameters_v1(); let (_, public_key, _) = keygen_from_seed(&params, b"bfv-full-bootstrap-artifact-keygen").unwrap(); let material = sample_bootstrap_material(&params); let artifacts = sample_bootstrap_artifacts(&params); let bootstrap_key = full_bootstrap_key_from_material_v1( &params, &public_key, "full-bootstrap-artifact-key", material.clone(), ) .unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &[7], b"bfv-full-bootstrap-artifact-input", ) .unwrap(); validate_artifact_bundle(&params, &material, &artifacts).unwrap(); validate_execution_artifacts_preflight(&params, &bootstrap_key, &ciphertext, &artifacts) .unwrap(); let digest = bfv_full_bootstrap_circuit_artifact_bundle_digest(&params, &material, &artifacts).unwrap(); assert_eq!( digest.to_string(), "6611fb2fefe992db66f31f64da77ca6c1f511d6d675bbd4df18ee63cbf84febb" ); let bundle_bytes = norito::to_bytes(&artifacts).unwrap(); assert_eq!( decode_bundle_bytes(&params, &material, &bundle_bytes).unwrap(), artifacts ); assert_eq!( artifact_bundle_digest_from_bytes(&params, &material, &bundle_bytes).unwrap(), digest ); assert_eq!( circuit_material_from_bundle_bytes(&params, material.max_bootstrap_depth, &bundle_bytes) .unwrap(), material ); assert_eq!( circuit_material_from_bundle_bytes_decoded( &params, material.max_bootstrap_depth, &bundle_bytes, ) .unwrap(), (artifacts.clone(), material.clone()) ); let compressed_bundle = norito::to_compressed_bytes(&artifacts, Some(norito::CompressionConfig::default())) .unwrap(); assert_ne!(compressed_bundle, bundle_bytes); assert_eq!( norito::decode_from_bytes::<ArtifactBundle>(&compressed_bundle).unwrap(), artifacts ); decode_bundle_bytes(&params, &material, &compressed_bundle).assert_err("canonical v1 bytes"); let evaluator_digest = evaluator_artifact_set_digest( &params, material.max_bootstrap_depth, &artifacts.coefficient_to_slot_key, &artifacts.slot_to_coefficient_key, &artifacts.blind_rotation_key, &artifacts.sample_extraction_key, &artifacts.accumulator, &artifacts.proof_public_input_schema, &artifacts.arithmetic_air_constraint_system, ) .unwrap(); assert_eq!( evaluator_digest, evaluator_artifacts_digest_from_material(&params, &material).unwrap() ); type ArtifactField = for<'a> fn(&'a mut ArtifactBundle) -> &'a mut Vec<u8>; let artifact_fields: [(&str, ArtifactField); 9] = [ ("coefficient-to-slot", |bundle| { &mut bundle.coefficient_to_slot_key }), ("slot-to-coefficient", |bundle| { &mut bundle.slot_to_coefficient_key }), ("blind rotation", |bundle| &mut bundle.blind_rotation_key), ("sample extraction", |bundle| { &mut bundle.sample_extraction_key }), ("accumulator", |bundle| &mut bundle.accumulator), ("proof schema", |bundle| { &mut bundle.proof_public_input_schema }), ("AIR constraints", |bundle| { &mut bundle.arithmetic_air_constraint_system }), ("prover key", |bundle| &mut bundle.prover_key), ("verifier key", |bundle| &mut bundle.verifier_key), ]; for (label, field) in artifact_fields { let mut drifted = artifacts.clone(); field(&mut drifted)[0] ^= 1; assert!( validate_artifact_bundle(&params, &material, &drifted).is_err(), "{label} drift must invalidate the governed bundle" ); } let mut missing = artifacts.clone(); missing.arithmetic_air_constraint_system.clear(); validate_artifact_bundle(&params, &material, &missing).assert_err("must not be empty"); let mut placeholder = artifacts.clone(); placeholder.coefficient_to_slot_key = b"replace_before_production".to_vec(); validate_artifact_bundle(&params, &material, &placeholder).assert_err("placeholder text"); let mut swapped_role = artifacts.clone(); swapped_role.coefficient_to_slot_key = sample_artifact_payload( &params, ArtifactRole::SlotToCoefficientKey, b"role-swapped coefficient-to-slot payload", ); validate_artifact_bundle(&params, &material, &swapped_role).assert_err("role"); validate_execution_artifacts_preflight( &params, &bootstrap_key, &zero_ciphertext(&params), &artifacts, ) .assert_err("all-zero"); let mut aliased_public_key_digest = bootstrap_key; aliased_public_key_digest.public_key_digest = Some(digest); validate_execution_artifacts_preflight( &params, &aliased_public_key_digest, &ciphertext, &artifacts, ) .assert_err("public-key digest must be distinct from artifact bundle digest"); });
bfv_logical_case!(#[test] sync full_bootstrap_circuit_material_derives_from_release_artifacts, "full_bootstrap_circuit_material_derives_from_release_artifacts", 91, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "cf8f6ba37ca2e40e87f374fc62c34c652650cee8bb55e7917ae8b285e4c7e174", "06d8ac96e917fea40d85586d158f325171886480619824bf1c91e9ea3c1b97eb", 3 => { let params = ram_lfe_bfv_parameters_v1(); let artifacts = sample_bootstrap_artifacts(&params); let material = circuit_material_from_artifacts(&params, 1, &artifacts).unwrap(); validate_circuit_material(&params, &material).unwrap(); validate_artifact_bundle(&params, &material, &artifacts).unwrap(); material .coefficient_to_slot_key_digest .assert_digest_eq(Hash::new(&artifacts.coefficient_to_slot_key)); material .slot_to_coefficient_key_digest .assert_digest_eq(Hash::new(&artifacts.slot_to_coefficient_key)); material .blind_rotation_key_digest .assert_digest_eq(Hash::new(&artifacts.blind_rotation_key)); material .sample_extraction_key_digest .assert_digest_eq(Hash::new(&artifacts.sample_extraction_key)); material .accumulator_digest .assert_digest_eq(Hash::new(&artifacts.accumulator)); material .proof_public_input_schema_digest .assert_digest_eq(Hash::new(&artifacts.proof_public_input_schema)); material .prover_key_digest .assert_digest_eq(Hash::new(&artifacts.prover_key)); material .verifier_key_digest .assert_digest_eq(Hash::new(&artifacts.verifier_key)); assert_eq!( material.prover_key_material_commitment, artifact_key_commitment(&params, 1, ArtifactRole::ProverKey, &artifacts.prover_key,) .unwrap() ); assert_eq!( material.verifier_key_material_commitment, artifact_key_commitment( &params, 1, ArtifactRole::VerifierKey, &artifacts.verifier_key, ) .unwrap() ); assert_eq!( material.proof_key_pair_commitment, proof_key_pair_commitment_from_artifacts( &params, 1, &artifacts.prover_key, &artifacts.verifier_key, ) .unwrap() ); let (decoded_prover_key, decoded_verifier_key, decoded_pair_commitment) = proof_key_pair_commitment_from_artifacts_decoded( &params, 1, &artifacts.prover_key, &artifacts.verifier_key, ) .unwrap(); decoded_pair_commitment.assert_digest_eq(material.proof_key_pair_commitment); decoded_prover_key .key_material_commitment .assert_digest_eq(material.prover_key_material_commitment); decoded_verifier_key .key_material_commitment .assert_digest_eq(material.verifier_key_material_commitment); let mut stale_pair_artifacts = artifacts.clone(); let mut stale_pair_prover_key = decode_sample_proof_key_artifact(&artifacts.prover_key); let mut stale_pair_verifier_key = decode_sample_proof_key_artifact(&artifacts.verifier_key); let stale_pair_commitment = Hash::new(b"stale-derived-full-bootstrap-proof-key-pair-commitment"); stale_pair_prover_key.proof_key_pair_commitment = stale_pair_commitment; stale_pair_verifier_key.proof_key_pair_commitment = stale_pair_commitment; stale_pair_prover_key.key_material_commitment = derive_key_material_commitment(&stale_pair_prover_key).unwrap(); stale_pair_verifier_key.key_material_commitment = derive_key_material_commitment(&stale_pair_verifier_key).unwrap(); let stale_pair_prover_payload = norito::to_bytes(&stale_pair_prover_key).unwrap(); let stale_pair_verifier_payload = norito::to_bytes(&stale_pair_verifier_key).unwrap(); stale_pair_artifacts.prover_key = encode_circuit_artifact_payload( &params, 1, ArtifactRole::ProverKey, &stale_pair_prover_payload, ) .unwrap(); stale_pair_artifacts.verifier_key = encode_circuit_artifact_payload( &params, 1, ArtifactRole::VerifierKey, &stale_pair_verifier_payload, ) .unwrap(); assert_errors_contain!( "proof-key pair commitment does not match"; circuit_material_from_artifacts(&params, 1, &stale_pair_artifacts), proof_key_pair_commitment_from_artifacts_decoded( &params, 1, &stale_pair_artifacts.prover_key, &stale_pair_artifacts.verifier_key, ), ); let mut malformed_artifacts = artifacts; malformed_artifacts.prover_key = b"malformed-release-prover-key-artifact".to_vec(); circuit_material_from_artifacts(&params, 1, &malformed_artifacts).assert_err("prover-key"); });
bfv_logical_case!(#[test] sync full_bootstrap_proof_profile_artifacts_are_typed_and_profile_bound, "full_bootstrap_proof_profile_artifacts_are_typed_and_profile_bound", 92, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "b0998dd4ddb0618fc7797bf2f3007fb082364e88be8c1e367931dc6807f88a4b", "60907ca3a42903044691520163876946fa88e5c03eb46e5e3f45d367bf969826", 10 => { let params = ram_lfe_bfv_parameters_v1(); let artifacts = sample_bootstrap_artifacts(&params); let material = sample_material_for_artifacts(&params, &artifacts); let schema = decode_proof_schema_artifact(&params, &material, &artifacts.proof_public_input_schema) .unwrap(); assert_eq!(schema, proof_schema()); validate_public_input_schema(&schema).unwrap(); let prover_key = decode_proof_key_artifact( &params, &material, ArtifactRole::ProverKey, &artifacts.prover_key, ) .unwrap(); let verifier_key = decode_proof_key_artifact( &params, &material, ArtifactRole::VerifierKey, &artifacts.verifier_key, ) .unwrap(); validate_proof_key(&material, ArtifactRole::ProverKey, &prover_key).unwrap(); validate_proof_key(&material, ArtifactRole::VerifierKey, &verifier_key).unwrap(); assert_eq!(prover_key.key_role, ArtifactRole::ProverKey); assert_eq!(verifier_key.key_role, ArtifactRole::VerifierKey); assert_eq!( prover_key.public_input_schema_digest, material.proof_public_input_schema_digest ); assert_eq!( prover_key.evaluator_artifact_set_digest, verifier_key.evaluator_artifact_set_digest ); assert_eq!( derive_key_material_commitment(&prover_key).unwrap(), material.prover_key_material_commitment ); assert_eq!( derive_key_material_commitment(&verifier_key).unwrap(), material.verifier_key_material_commitment ); assert_eq!( bfv_full_bootstrap_proof_key_pair_commitment_v1(&prover_key, &verifier_key).unwrap(), material.proof_key_pair_commitment ); assert_eq!( proof_key_artifact_digest_from_bytes( &params, 1, ArtifactRole::ProverKey, &artifacts.prover_key, ) .unwrap(), material.prover_key_digest ); assert_eq!( proof_key_artifact_and_digest_from_bytes( &params, 1, ArtifactRole::VerifierKey, &artifacts.verifier_key, ) .unwrap(), (verifier_key.clone(), material.verifier_key_digest) ); let compressed_schema = norito::to_compressed_bytes(&schema, Some(norito::CompressionConfig::default())).unwrap(); let compressed_schema_artifact = sample_artifact_payload( &params, ArtifactRole::ProofPublicInputSchema, &compressed_schema, ); let compressed_schema_material = CircuitMaterial { proof_public_input_schema_digest: Hash::new(&compressed_schema_artifact), ..material.clone() }; decode_proof_schema_artifact( &params, &compressed_schema_material, &compressed_schema_artifact, ) .assert_err("canonical v1 bytes"); let compressed_prover = norito::to_compressed_bytes(&prover_key, Some(norito::CompressionConfig::default())) .unwrap(); let compressed_prover_artifact = sample_artifact_payload(&params, ArtifactRole::ProverKey, &compressed_prover); proof_key_artifact_digest_from_bytes( &params, 1, ArtifactRole::ProverKey, &compressed_prover_artifact, ) .assert_err("canonical v1 bytes"); encode_proof_key_artifact(&params, 1, ArtifactRole::ProverKey, &verifier_key) .assert_err("payload role"); let wrong_schema_key = BfvFullBootstrapProofKeyV1 { public_input_schema_digest: Hash::new(b"wrong proof schema digest"), ..prover_key.clone() }; validate_proof_key(&material, ArtifactRole::ProverKey, &wrong_schema_key) .assert_err("public-input schema digest"); let wrong_evaluator_key = BfvFullBootstrapProofKeyV1 { evaluator_artifact_set_digest: Hash::new(b"wrong evaluator artifact digest"), ..prover_key.clone() }; validate_proof_key(&material, ArtifactRole::ProverKey, &wrong_evaluator_key) .assert_err("evaluator artifact-set digest"); let placeholder_key = BfvFullBootstrapProofKeyV1 { key_material: b"replace_before_production".to_vec(), ..prover_key.clone() }; validate_proof_key(&material, ArtifactRole::ProverKey, &placeholder_key) .assert_err("placeholder text"); let zero_commitment_key = BfvFullBootstrapProofKeyV1 { key_material_commitment: Hash::prehashed([0_u8; Hash::LENGTH]), ..prover_key }; validate_proof_key(&material, ArtifactRole::ProverKey, &zero_commitment_key) .assert_err("zero hash"); });
bfv_logical_case!(#[test] sync full_bootstrap_proof_key_pair_commitment_rejects_mismatched_pairs, "full_bootstrap_proof_key_pair_commitment_rejects_mismatched_pairs", 93, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c1fdf490e89787852e953dd9cb23d63a410b6d675a8f249db04b9b9850ffc96a", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let artifacts = sample_bootstrap_artifacts(&params); let material = sample_material_for_artifacts(&params, &artifacts); let mut wrong_advertised_pair_artifacts = artifacts.clone(); let mut wrong_advertised_verifier_key = decode_sample_proof_key_artifact(&artifacts.verifier_key); wrong_advertised_verifier_key.proof_key_pair_commitment = Hash::new(b"wrong advertised full-bootstrap proof-key pair commitment"); let wrong_advertised_payload = norito::to_bytes(&wrong_advertised_verifier_key).unwrap(); wrong_advertised_pair_artifacts.verifier_key = encode_circuit_artifact_payload( &params, 1, ArtifactRole::VerifierKey, &wrong_advertised_payload, ) .unwrap(); let wrong_advertised_pair_material = CircuitMaterial { verifier_key_digest: Hash::new(&wrong_advertised_pair_artifacts.verifier_key), ..material.clone() }; validate_artifact_bundle( &params, &wrong_advertised_pair_material, &wrong_advertised_pair_artifacts, ) .assert_err("proof-key pair commitment"); let mut asymmetric_pair_artifacts = artifacts.clone(); let mut asymmetric_verifier_key = decode_sample_proof_key_artifact(&artifacts.verifier_key); asymmetric_verifier_key.proof_key_pair_commitment = Hash::new(b"asymmetric verifier full-bootstrap proof-key pair commitment"); asymmetric_verifier_key.key_material_commitment = derive_key_material_commitment(&asymmetric_verifier_key).unwrap(); let asymmetric_verifier_payload = norito::to_bytes(&asymmetric_verifier_key).unwrap(); asymmetric_pair_artifacts.verifier_key = encode_circuit_artifact_payload( &params, 1, ArtifactRole::VerifierKey, &asymmetric_verifier_payload, ) .unwrap(); let asymmetric_pair_material = CircuitMaterial { verifier_key_digest: Hash::new(&asymmetric_pair_artifacts.verifier_key), verifier_key_material_commitment: asymmetric_verifier_key.key_material_commitment, ..material.clone() }; assert_call_errors_contain!( "differs between prover and verifier keys"; ( &params, 1, &asymmetric_pair_artifacts.prover_key, &asymmetric_pair_artifacts.verifier_key, ); proof_key_pair_commitment_from_artifacts, proof_key_pair_commitment_from_artifacts_decoded, ); validate_artifact_bundle( &params, &asymmetric_pair_material, &asymmetric_pair_artifacts, ) .assert_err("proof-key pair commitment"); let mut mismatched_native_pair_artifacts = artifacts.clone(); let mut mismatched_native_prover_key = decode_sample_proof_key_artifact(&artifacts.prover_key); let mut mismatched_native_verifier_key = decode_sample_proof_key_artifact(&artifacts.verifier_key); let mismatched_pair_commitment = Hash::new(b"mismatched-native-full-bootstrap-proof-key-pair-commitment"); mismatched_native_prover_key.proof_key_pair_commitment = mismatched_pair_commitment; mismatched_native_verifier_key.proof_key_pair_commitment = mismatched_pair_commitment; mismatched_native_prover_key.key_material_commitment = derive_key_material_commitment(&mismatched_native_prover_key).unwrap(); mismatched_native_verifier_key.key_material = noncanonical_key_envelope( &mismatched_native_verifier_key, "iroha_bfv_full_bootstrap_wrong_verifier_native_circuit_v1", ); derive_key_material_commitment(&mismatched_native_verifier_key).assert_err("canonical"); let mismatched_native_prover_payload = norito::to_bytes(&mismatched_native_prover_key).unwrap(); let mismatched_native_verifier_payload = norito::to_bytes(&mismatched_native_verifier_key).unwrap(); mismatched_native_pair_artifacts.prover_key = encode_circuit_artifact_payload( &params, 1, ArtifactRole::ProverKey, &mismatched_native_prover_payload, ) .unwrap(); mismatched_native_pair_artifacts.verifier_key = encode_circuit_artifact_payload( &params, 1, ArtifactRole::VerifierKey, &mismatched_native_verifier_payload, ) .unwrap(); let mismatched_native_pair_material = CircuitMaterial { proof_key_pair_commitment: mismatched_pair_commitment, prover_key_digest: Hash::new(&mismatched_native_pair_artifacts.prover_key), prover_key_material_commitment: mismatched_native_prover_key.key_material_commitment, verifier_key_digest: Hash::new(&mismatched_native_pair_artifacts.verifier_key), verifier_key_material_commitment: mismatched_native_verifier_key.key_material_commitment, ..material.clone() }; validate_artifact_bundle( &params, &mismatched_native_pair_material, &mismatched_native_pair_artifacts, ) .assert_err("canonical"); let mut stale_computed_pair_artifacts = artifacts.clone(); let mut stale_computed_verifier_key = decode_sample_proof_key_artifact(&artifacts.verifier_key); stale_computed_verifier_key.key_material = noncanonical_key_envelope( &stale_computed_verifier_key, "iroha_bfv_full_bootstrap_stale_computed_native_circuit_v1", ); derive_key_material_commitment(&stale_computed_verifier_key).assert_err("canonical"); let stale_computed_payload = norito::to_bytes(&stale_computed_verifier_key).unwrap(); stale_computed_pair_artifacts.verifier_key = encode_circuit_artifact_payload( &params, 1, ArtifactRole::VerifierKey, &stale_computed_payload, ) .unwrap(); let stale_computed_pair_material = CircuitMaterial { verifier_key_digest: Hash::new(&stale_computed_pair_artifacts.verifier_key), verifier_key_material_commitment: stale_computed_verifier_key.key_material_commitment, ..material }; validate_artifact_bundle( &params, &stale_computed_pair_material, &stale_computed_pair_artifacts, ) .assert_err("canonical"); });
bfv_logical_case!(#[test] sync full_bootstrap_proof_key_artifact_commitment_helper_rejects_adversarial_envelopes, "full_bootstrap_proof_key_artifact_commitment_helper_rejects_adversarial_envelopes", 94, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "62a4abf75d38c0c8d9e1e0991b9033706c1ea9bee3c7cfb337267d2885ac3f83", "38cdd8b15367198d0f8bb27d2a075c0f1160595a914659dd4bf1dbd2351b3391", 2 => { let params = ram_lfe_bfv_parameters_v1(); let schema = proof_schema(); let schema_artifact = encode_proof_schema_artifact(&params, 1, &schema).unwrap(); let schema_digest = Hash::new(&schema_artifact); let evaluator_artifact_set_digest = sample_evaluator_digest(&params); let (canonical_prover_key, _) = sample_proof_key_pair(&params, schema_digest, evaluator_artifact_set_digest); let prover_key = with_key_material_commitment(BfvFullBootstrapProofKeyV1 { key_material_commitment: Hash::new( b"placeholder full-bootstrap artifact-helper proof-key commitment", ), ..canonical_prover_key.clone() }); let prover_artifact = encode_proof_key_artifact(&params, 1, ArtifactRole::ProverKey, &prover_key).unwrap(); assert_sample_key_commitment(&params, &prover_key, &prover_artifact); let compressed_prover_key_payload = norito::to_compressed_bytes(&prover_key, Some(norito::CompressionConfig::default())) .unwrap(); assert_ne!( compressed_prover_key_payload, norito::to_bytes(&prover_key).unwrap() ); let _: BfvFullBootstrapProofKeyV1 = norito::decode_from_bytes(&compressed_prover_key_payload).unwrap(); let compressed_prover_artifact = encode_circuit_artifact_payload( &params, 1, ArtifactRole::ProverKey, &compressed_prover_key_payload, ) .unwrap(); assert_call_errors_contain!( "canonical v1 bytes"; ( &params, 1, ArtifactRole::ProverKey, &compressed_prover_artifact, ); artifact_key_commitment, bfv_full_bootstrap_proof_key_material_commitment_from_artifact_decoded_v1, ); let prover_artifact_envelope = norito::decode_from_bytes::<ArtifactPayload>(&prover_artifact).unwrap(); let compressed_prover_envelope = norito::to_compressed_bytes( &prover_artifact_envelope, Some(norito::CompressionConfig::default()), ) .unwrap(); assert_ne!(compressed_prover_envelope, prover_artifact); let _: ArtifactPayload = norito::decode_from_bytes(&compressed_prover_envelope).unwrap(); artifact_key_commitment( &params, 1, ArtifactRole::ProverKey, &compressed_prover_envelope, ) .assert_err("canonical v1 envelope bytes"); let mut binary_split_payload_artifact = prover_artifact_envelope.clone(); binary_split_payload_artifact.payload = b"t\xffo\xffd\xffo pending BFV full-bootstrap artifact-helper proof-key payload".to_vec(); let binary_split_payload_artifact = norito::to_bytes(&binary_split_payload_artifact).unwrap(); artifact_key_commitment( &params, 1, ArtifactRole::ProverKey, &binary_split_payload_artifact, ) .assert_err("placeholder text"); let mut placeholder_circuit_id_artifact = norito::decode_from_bytes::<ArtifactPayload>(&prover_artifact).unwrap(); placeholder_circuit_id_artifact.circuit_id = "replace_before_production".to_owned(); let placeholder_circuit_id_artifact = norito::to_bytes(&placeholder_circuit_id_artifact).unwrap(); artifact_key_commitment( &params, 1, ArtifactRole::ProverKey, &placeholder_circuit_id_artifact, ) .assert_err("placeholder text"); let mut wrong_circuit_artifact = norito::decode_from_bytes::<ArtifactPayload>(&prover_artifact).unwrap(); wrong_circuit_artifact.circuit_id = "soracloud_fhe_full_bootstrap_material_v1".to_owned(); let wrong_circuit_artifact = norito::to_bytes(&wrong_circuit_artifact).unwrap(); artifact_key_commitment(&params, 1, ArtifactRole::ProverKey, &wrong_circuit_artifact) .assert_err("canonical"); for (_label, set_digest) in ARTIFACT_ENVELOPE_PROFILE_DIGEST_SETTERS { let mut placeholder_profile_artifact = norito::decode_from_bytes::<ArtifactPayload>(&prover_artifact).unwrap(); set_digest( &mut placeholder_profile_artifact, Hash::new(b"replace before production"), ); let placeholder_profile_artifact = norito::to_bytes(&placeholder_profile_artifact).unwrap(); artifact_key_commitment( &params, 1, ArtifactRole::ProverKey, &placeholder_profile_artifact, ) .assert_err("placeholder"); } artifact_key_commitment(&params, 1, ArtifactRole::VerifierKey, &prover_artifact) .assert_err("role"); artifact_key_commitment(&params, 0, ArtifactRole::ProverKey, &prover_artifact) .assert_err("greater than zero"); artifact_key_commitment(&params, 2, ArtifactRole::ProverKey, &prover_artifact) .assert_err("max bootstrap depth"); artifact_key_commitment(&params, 1, ArtifactRole::ProverKey, &[0_u8; 16]) .assert_err("must not be all-zero"); let all_zero_inner_artifact = unchecked_artifact_payload(&params, ArtifactRole::ProverKey, &[0_u8; 16]); artifact_key_commitment( &params, 1, ArtifactRole::ProverKey, &all_zero_inner_artifact, ) .assert_err("payload must not be all-zero"); let wrong_parameter_key = BfvFullBootstrapProofKeyV1 { parameter_digest: Hash::new(b"wrong-full-bootstrap-proof-key-parameter-profile"), ..prover_key.clone() }; encode_proof_key_artifact(&params, 1, ArtifactRole::ProverKey, &wrong_parameter_key) .assert_err("parameter digest"); let wrong_parameter_payload = norito::to_bytes(&wrong_parameter_key).unwrap(); let wrong_parameter_artifact = encode_circuit_artifact_payload( &params, 1, ArtifactRole::ProverKey, &wrong_parameter_payload, ) .unwrap(); artifact_key_commitment( &params, 1, ArtifactRole::ProverKey, &wrong_parameter_artifact, ) .assert_err("parameter digest"); let wrong_depth_key = BfvFullBootstrapProofKeyV1 { max_bootstrap_depth: 2, ..prover_key.clone() }; encode_proof_key_artifact(&params, 1, ArtifactRole::ProverKey, &wrong_depth_key) .assert_err("max bootstrap depth"); let wrong_depth_payload = norito::to_bytes(&wrong_depth_key).unwrap(); let wrong_depth_artifact = encode_circuit_artifact_payload(&params, 1, ArtifactRole::ProverKey, &wrong_depth_payload) .unwrap(); artifact_key_commitment(&params, 1, ArtifactRole::ProverKey, &wrong_depth_artifact) .assert_err("max bootstrap depth"); let stale_commitment_key = BfvFullBootstrapProofKeyV1 { key_material_commitment: Hash::new( b"stale-full-bootstrap-artifact-helper-proof-key-commitment", ), ..prover_key.clone() }; encode_proof_key_artifact(&params, 1, ArtifactRole::ProverKey, &stale_commitment_key) .assert_err("material commitment"); let stale_commitment_payload = norito::to_bytes(&stale_commitment_key).unwrap(); let stale_commitment_artifact = encode_circuit_artifact_payload( &params, 1, ArtifactRole::ProverKey, &stale_commitment_payload, ) .unwrap(); artifact_key_commitment( &params, 1, ArtifactRole::ProverKey, &stale_commitment_artifact, ) .assert_err("material commitment"); let empty_key = BfvFullBootstrapProofKeyV1 { key_material: Vec::new(), ..prover_key.clone() }; derive_key_material_commitment(&empty_key).assert_err("must not be empty"); let empty_key_payload = norito::to_bytes(&empty_key).unwrap(); let empty_key_artifact = encode_circuit_artifact_payload(&params, 1, ArtifactRole::ProverKey, &empty_key_payload) .unwrap(); artifact_key_commitment(&params, 1, ArtifactRole::ProverKey, &empty_key_artifact) .assert_err("must not be empty"); let all_zero_key = BfvFullBootstrapProofKeyV1 { key_material: vec![0; 32], ..prover_key.clone() }; derive_key_material_commitment(&all_zero_key).assert_err("all-zero"); let all_zero_key_payload = norito::to_bytes(&all_zero_key).unwrap(); let all_zero_key_artifact = encode_circuit_artifact_payload(&params, 1, ArtifactRole::ProverKey, &all_zero_key_payload) .unwrap(); artifact_key_commitment(&params, 1, ArtifactRole::ProverKey, &all_zero_key_artifact) .assert_err("all-zero"); let blank_decorated_key = BfvFullBootstrapProofKeyV1 { key_material: b" \0\t\xff\n".to_vec(), ..prover_key.clone() }; derive_key_material_commitment(&blank_decorated_key).assert_err("blank text"); let blank_decorated_key_payload = norito::to_bytes(&blank_decorated_key).unwrap(); let blank_decorated_key_artifact = encode_circuit_artifact_payload( &params, 1, ArtifactRole::ProverKey, &blank_decorated_key_payload, ) .unwrap(); artifact_key_commitment( &params, 1, ArtifactRole::ProverKey, &blank_decorated_key_artifact, ) .assert_err("blank text"); });
bfv_logical_case!(#[test] sync full_bootstrap_arithmetic_air_contract_material_is_typed_and_adversarially_bound, "full_bootstrap_arithmetic_air_contract_material_is_typed_and_adversarially_bound", 95, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4b7000b588d60eaf995513b92ba52e1196b417c9601d00ab0fbca6d61d19b1c5", "d37b7b1cec8c734b2f95921481b4370b1ccc034af477d4f8b2ec65e03c658311", 8 => { let material = air_constraints_material(); validate_bfv_full_bootstrap_arithmetic_air_constraint_system_material_v1(&material).unwrap(); let encoded = norito::to_bytes(&material).unwrap(); let decoded: AirConstraintMaterial = norito::decode_from_bytes(&encoded).unwrap(); assert_eq!(decoded, material); let material_digest = air_constraints_digest_from_material(&material).unwrap(); assert_eq!(material_digest, air_constraints_digest().unwrap()); assert_eq!( decode_air_constraints_material_bytes(&encoded).unwrap(), material ); assert_eq!( air_constraints_digest_from_bytes(&encoded).unwrap(), material_digest ); let (decoded_material_from_digest_helper, material_digest_from_bytes) = air_constraints_and_digest_from_bytes(&encoded).unwrap(); assert_eq!(decoded_material_from_digest_helper, material); assert_eq!(material_digest_from_bytes, material_digest); let compressed_material_bytes = norito::to_compressed_bytes(&material, Some(norito::CompressionConfig::default())).unwrap(); assert_ne!(compressed_material_bytes, encoded); let structurally_decoded_material: AirConstraintMaterial = norito::decode_from_bytes(&compressed_material_bytes).unwrap(); assert_eq!(structurally_decoded_material, material); assert_call_errors_contain!( "canonical v1 bytes"; ( &compressed_material_bytes, ); decode_air_constraints_material_bytes, air_constraints_digest_from_bytes, air_constraints_and_digest_from_bytes, ); let split_placeholder_material_bytes = b"t\xffo\xffd\xffo pending BFV full-bootstrap arithmetic AIR material bytes".to_vec(); assert_call_errors_contain!( "Norito-encoded BFV material"; ( &split_placeholder_material_bytes, ); decode_air_constraints_material_bytes, air_constraints_digest_from_bytes, air_constraints_and_digest_from_bytes, ); type AirMaterialMutation = fn(&mut AirConstraintMaterial); let rejection_cases: &[(&str, AirMaterialMutation)] = &[ ("version", |m| m.version = m.version.saturating_add(1)), ("field count", |m| { m.field_count = m.field_count.saturating_add(1) }), ("placeholder text", |m| { m.circuit_id = "not-production-ready".to_owned() }), ("placeholder text", |m| { m.circuit_id = "\0not-production-ready\0".to_owned() }), ("canonical without surrounding whitespace", |m| { m.circuit_id = format!("{BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1}\n") }), ("canonical", |m| { m.circuit_id = "wrong-bfv-full-bootstrap-air-contract-circuit".to_owned() }), ("zero hash", |m| { m.arithmetic_trace_profile_digest = Hash::prehashed([0_u8; Hash::LENGTH]) }), ("trace profile", |m| { m.arithmetic_trace_profile_digest = Hash::new(b"wrong-bfv-full-bootstrap-air-trace-profile") }), ("placeholder text", |m| { m.composition_challenge_domain = [ b"\0".as_slice(), b"\x54\x4f\x44\x4f full-bootstrap composition challenge domain".as_slice(), b"\0".as_slice(), ] .concat() }), ("row width", |m| m.row_width = m.row_width.saturating_add(1)), ("padded row count", |m| { m.padded_row_count = m.padded_row_count.saturating_add(1) }), ("private row count", |m| { m.private_row_count = m.private_row_count.saturating_add(1) }), ("private row kind", |m| { m.private_row_kind = m.public_row_kind }), ("public row kind", |m| { m.public_row_kind = m.private_row_kind }), ("padding row kind", |m| { m.padding_row_kind = m.private_row_kind }), ("statement hash limb count", |m| { m.statement_hash_limb_count = m.statement_hash_limb_count.saturating_add(1) }), ("public-input hash count", |m| { m.public_input_hash_count = m.public_input_hash_count.saturating_add(1) }), ("public-input hash byte length", |m| { m.public_input_hash_bytes = m.public_input_hash_bytes.saturating_add(1) }), ("canonical opening count", |m| { m.canonical_opening_count = m.canonical_opening_count.saturating_add(1) }), ("placeholder text", |m| { m.composition_challenge_domain = b"replace_before_production".to_vec() }), ("canonical", |m| { m.composition_challenge_domain = b"wrong-bfv-full-bootstrap-air-composition-challenge-domain".to_vec() }), ("composition challenge digest byte length", |m| { m.composition_challenge_digest_bytes = m.composition_challenge_digest_bytes.saturating_sub(1) }), ("Goldilocks field canonicality", |m| { m.enforces_goldilocks_field_canonicality = false }), ("row-kind partition", |m| { m.enforces_row_kind_partition = false }), ("active rows", |m| { m.enforces_active_rows_match_witness_material = false }), ("full-bootstrap arithmetic constraints", |m| { m.enforces_full_bootstrap_arithmetic_constraints = false }), ("public padding rows", |m| { m.enforces_public_padding_rows_match_statement_header = false }), ("nonzero statement hashes", |m| { m.enforces_statement_hash_nonzero = false }), ("trace output claims", |m| { m.enforces_trace_output_matches_claim = false }), ("trace bound claims", |m| { m.enforces_trace_bound_matches_claim = false }), ("private-row openings", |m| { m.enforces_no_unmasked_private_row_openings = false }), ("duplicate-free openings", |m| { m.enforces_duplicate_free_openings = false }), ("opening schedules from statement hash", |m| { m.derives_opening_schedule_from_statement_hash = false }), ("opening schedules from trace material digest", |m| { m.derives_opening_schedule_from_trace_material_digest = false }), ("bounded opening-schedule rejection sampling", |m| { m.bounds_opening_schedule_rejection_sampling = false }), ("transcript public-padding opening replay", |m| { m.validates_transcript_public_padding_openings = false }), ("composition challenges to statement hash", |m| { m.binds_composition_challenges_to_statement_hash = false }), ("composition challenges", |m| { m.binds_composition_challenges_to_trace_material_digest = false }), ("composition challenges to row index", |m| { m.binds_composition_challenges_to_row_index = false }), ("composition challenges to column index", |m| { m.binds_composition_challenges_to_column_index = false }), ("nonzero composition challenges", |m| { m.maps_zero_composition_challenge_to_one = false }), ("exact residual-multiple", |m| { m.supports_exact_residual_multiple = false }), ("bounded-noise", |m| m.supports_bounded_noise = false), ]; for &(expected, mutate) in rejection_cases { let mut drifted = material.clone(); mutate(&mut drifted); validate_bfv_full_bootstrap_arithmetic_air_constraint_system_material_v1(&drifted) .assert_err(expected); air_constraints_digest_from_material(&drifted).assert_err(expected); } });
bfv_logical_case!(#[test] sync full_bootstrap_release_prover_contract_material_binds_public_opening_obligations, "full_bootstrap_release_prover_contract_material_binds_public_opening_obligations", 96, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4b19078b0099bb5bb978378fa4a844f66cce6431de2c77e3bb578e220c0492e3", "b4eb1e02c87bdee7185ffeac8a3f71454c63dd1d2e1465d6475b99dc3e6b45bf", 1 => { let material = bfv_full_bootstrap_release_prover_contract_material_v1(); validate_bfv_full_bootstrap_release_prover_contract_material_v1(&material).unwrap(); let encoded = norito::to_bytes(&material).unwrap(); let decoded: BfvFullBootstrapReleaseProverContractMaterialV1 = norito::decode_from_bytes(&encoded).unwrap(); assert_eq!(decoded, material); let digest = bfv_full_bootstrap_release_prover_contract_digest_v1().unwrap(); digest.assert_digest_eq(hash_pair( BFV_FULL_BOOTSTRAP_RELEASE_PROVER_CONTRACT_DIGEST_DOMAIN, encoded.as_slice(), )); validate_release_prover_contract_digest("test release-prover contract digest", &digest) .unwrap(); validate_release_prover_contract_digest( "test release-prover contract digest", &Hash::prehashed([0_u8; Hash::LENGTH]), ) .assert_err("zero hash"); validate_release_prover_contract_digest( "test release-prover contract digest", &Hash::new(b"stale-bfv-full-bootstrap-release-prover-contract"), ) .assert_err("mismatch"); type ReleaseContractMutation = fn(&mut BfvFullBootstrapReleaseProverContractMaterialV1); let rejection_cases: &[(&str, ReleaseContractMutation)] = &[ ("version", |m| m.version = m.version.saturating_add(1)), ("field count", |m| { m.field_count = m.field_count.saturating_add(1) }), ("public opening material version", |m| { m.public_opening_material_version = m.public_opening_material_version.saturating_add(1) }), ("public opening material field count", |m| { m.public_opening_material_field_count = m.public_opening_material_field_count.saturating_add(1) }), ("placeholder text", |m| { m.public_opening_material_digest_domain = b"replace_before_production".to_vec() }), ("canonical bytes", |m| { m.public_opening_material_digest_domain = BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_MATERIAL_DIGEST_DOMAIN.to_vec() }), ("separate material digest domains", |m| { m.separates_release_prover_material_domains = false }), ("arithmetic AIR evaluation trace material digest", |m| { m.binds_arithmetic_air_evaluation_trace_material_digest = false }), ("arithmetic trace material digest", |m| { m.binds_arithmetic_trace_material_digest = false }), ("transcript public opening material", |m| { m.validates_transcript_public_opening_material = false }), ("verifier-owned trace material digest", |m| { m.requires_verifier_owned_trace_material_digest = false }), ]; for &(expected, mutate) in rejection_cases { let mut drifted = material.clone(); mutate(&mut drifted); validate_bfv_full_bootstrap_release_prover_contract_material_v1(&drifted) .assert_err(expected); } });
bfv_logical_case!(#[test] sync full_bootstrap_arithmetic_trace_profile_digest_binds_schema_and_native_material, "full_bootstrap_arithmetic_trace_profile_digest_binds_schema_and_native_material", 97, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "cd07b6a20a2f52e6a808b841ed1a508fba4b1a9634d8215dc2d82d872d09b061", "71dd715660595b8cbc87df171b98992fd024e3f310269a76790f63bdcb81b21e", 55 => { let profile = bfv_full_bootstrap_arithmetic_trace_profile_v1(); assert_eq!(profile.field_count, 34); validate_bfv_full_bootstrap_arithmetic_trace_profile_v1(&profile).unwrap(); let profile_digest = bfv_full_bootstrap_arithmetic_trace_profile_digest_v1().unwrap(); trace_profile_digest(&profile) .unwrap() .assert_digest_eq(profile_digest); let profile_bytes = norito::to_bytes(&profile).unwrap(); profile_digest.assert_digest_eq(hash_pair( BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PROFILE_DIGEST_DOMAIN, profile_bytes.as_slice(), )); assert_eq!(decode_trace_profile_bytes(&profile_bytes).unwrap(), profile); assert_eq!( trace_profile_digest_from_bytes(&profile_bytes).unwrap(), profile_digest ); assert_eq!( trace_profile_and_digest_from_bytes(&profile_bytes).unwrap(), (Clone::clone(&(profile)), Clone::clone(&(profile_digest))) ); let compressed_profile_bytes = norito::to_compressed_bytes(&profile, Some(norito::CompressionConfig::default())).unwrap(); assert_ne!(compressed_profile_bytes, profile_bytes); let structurally_decoded_profile: BfvFullBootstrapArithmeticTraceProfileV1 = norito::decode_from_bytes(&compressed_profile_bytes).unwrap(); assert_eq!(structurally_decoded_profile, profile); assert_call_errors_contain!( "canonical v1 bytes"; ( &compressed_profile_bytes, ); decode_trace_profile_bytes, trace_profile_digest_from_bytes, ); assert_errors_contain!( "canonical v1 bytes"; trace_profile_and_digest_from_bytes( &compressed_profile_bytes, ), ); let binary_split_placeholder_profile_bytes = b"t\xffo\xffd\xffo pending BFV full-bootstrap arithmetic trace profile bytes".to_vec(); assert_call_errors_contain!( "Norito-encoded BFV material"; ( &binary_split_placeholder_profile_bytes, ); decode_trace_profile_bytes, trace_profile_digest_from_bytes, trace_profile_and_digest_from_bytes, ); let placeholder_profile_digest = Hash::new(b"pending BFV full-bootstrap execution witness digest"); validate_bfv_full_bootstrap_arithmetic_trace_profile_digest_v1( "test arithmetic trace profile digest", &placeholder_profile_digest, ) .assert_err("placeholder"); type TraceProfileMutation = fn(&mut BfvFullBootstrapArithmeticTraceProfileV1); let rejection_cases: &[(&str, TraceProfileMutation)] = &[ ("placeholder text", |candidate| { candidate.circuit_id = "replace_before_production".to_owned() }), ("placeholder text", |candidate| { candidate.circuit_id = "\0replace_before_production\0".to_owned() }), ("canonical", |candidate| { candidate.circuit_id = "soracloud_fhe_full_bootstrap_material_v1".to_owned() }), ("placeholder text", |candidate| { candidate.witness_digest_domain = b"\x54\x4f\x44\x4f_full-bootstrap_witness_digest_domain".to_vec() }), ("placeholder text", |candidate| { candidate.witness_digest_domain = [ b"\0".as_slice(), b"\x54\x4f\x44\x4f full-bootstrap witness digest domain".as_slice(), b"\0".as_slice(), ] .concat() }), ("canonical", |candidate| { candidate.witness_digest_domain = b"iroha.crypto.fhe.bfv.wrong_witness_digest.v1".to_vec() }), ("sample-switch output", |candidate| { candidate.binds_sample_switch_output = false }), ("private row count", |candidate| { candidate.arithmetic_trace_private_row_count = candidate .arithmetic_trace_private_row_count .saturating_add(1) }), ("private row kind", |candidate| { candidate.arithmetic_trace_private_row_kind = BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PUBLIC_ROW_KIND_V1 }), ("private row openings", |candidate| { candidate.forbids_unmasked_private_row_openings = false }), ("duplicate openings", |candidate| { candidate.forbids_duplicate_openings = false }), ("field count", |candidate| { candidate.field_count = candidate.field_count.saturating_add(1) }), ]; for &(expected, mutate) in rejection_cases { let mut candidate = profile.clone(); mutate(&mut candidate); trace_profile_digest(&candidate).assert_err(expected); } let params = ram_lfe_bfv_parameters_v1(); let schema = proof_schema(); schema .arithmetic_trace_profile_digest .assert_digest_eq(profile_digest); let air_contract_digest = air_constraints_digest().unwrap(); schema .arithmetic_air_constraint_system_digest .assert_digest_eq(air_contract_digest); let air_contract_material = air_constraints_material(); let air_contract_material_bytes = norito::to_bytes(&air_contract_material).unwrap(); air_contract_digest.assert_digest_eq(hash_pair( BFV_FULL_BOOTSTRAP_ARITHMETIC_AIR_CONSTRAINT_SYSTEM_DIGEST_DOMAIN, air_contract_material_bytes.as_slice(), )); let placeholder_air_contract_digest = Hash::new(b"pending BFV full-bootstrap execution witness digest"); validate_bfv_full_bootstrap_arithmetic_air_constraint_system_digest_v1( "test arithmetic AIR constraint-system digest", &placeholder_air_contract_digest, ) .assert_err("placeholder"); assert!(schema.binds_release_prover_verifier_key); assert!(schema.validates_artifact_bound_prover_input); assert!(schema.rejects_stale_galois_key_set_replay); assert!(schema.rejects_stale_proof_key_artifacts); assert!(schema.requires_verifier_owned_trace_material_digest); assert!(schema.derives_opening_schedule_from_statement_hash); assert!(schema.derives_opening_schedule_from_trace_material_digest); assert!(schema.bounds_opening_schedule_rejection_sampling); assert!(schema.validates_transcript_public_padding_openings); assert!(schema.validates_merkle_path_shape); assert!(schema.validates_merkle_path_roots); assert!(schema.validates_fri_query_chain); assert!(schema.binds_first_fri_values_to_opened_air_values); assert!(schema.binds_fri_queries_to_air_commitment_roots); assert!(schema.requires_canonical_base_transcript_label); assert!(schema.rejects_suffixed_transcript_label_aliases); let prover_fingerprint = native_proof_circuit_fingerprint(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let verifier_fingerprint = native_proof_circuit_fingerprint(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); prover_fingerprint.assert_digest_eq(verifier_fingerprint); let fingerprint_material = bfv_full_bootstrap_native_proof_circuit_fingerprint_material_v1( BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, ) .unwrap(); assert_eq!( fingerprint_material.field_count, BFV_FULL_BOOTSTRAP_NATIVE_PROOF_CIRCUIT_FINGERPRINT_MATERIAL_FIELD_COUNT_V1 ); let fingerprint_material_bytes = norito::to_bytes(&fingerprint_material).unwrap(); assert_eq!( prover_fingerprint, hash_pair( BFV_FULL_BOOTSTRAP_NATIVE_PROOF_CIRCUIT_FINGERPRINT_DOMAIN, fingerprint_material_bytes.as_slice() ) ); let expected_centered_source_digest = canonical_bfv_full_bootstrap_centered_scale_round_source_chain_digest_v1().unwrap(); let expected_schema_payload_digest = canonical_bfv_full_bootstrap_proof_public_input_schema_payload_digest_v1().unwrap(); let expected_release_prover_contract_digest = bfv_full_bootstrap_release_prover_contract_digest_v1().unwrap(); fingerprint_material .centered_scale_round_source_chain_digest .assert_digest_eq(expected_centered_source_digest); fingerprint_material .proof_public_input_schema_payload_digest .assert_digest_eq(expected_schema_payload_digest); fingerprint_material .release_prover_contract_digest .assert_digest_eq(expected_release_prover_contract_digest); assert!(fingerprint_material.validates_artifact_bound_prover_input); assert!(fingerprint_material.rejects_stale_galois_key_set_replay); assert!(fingerprint_material.rejects_stale_proof_key_artifacts); assert!(fingerprint_material.derives_opening_schedule_from_statement_hash); assert!(fingerprint_material.derives_opening_schedule_from_trace_material_digest); assert!(fingerprint_material.bounds_opening_schedule_rejection_sampling); assert!(fingerprint_material.validates_transcript_public_padding_openings); assert!(fingerprint_material.validates_transcript_public_opening_material); assert!(fingerprint_material.requires_verifier_owned_trace_material_digest); assert!(fingerprint_material.validates_merkle_path_shape); assert!(fingerprint_material.validates_merkle_path_roots); assert!(fingerprint_material.validates_fri_query_chain); assert!(fingerprint_material.binds_first_fri_values_to_opened_air_values); assert!(fingerprint_material.binds_fri_queries_to_air_commitment_roots); assert!(fingerprint_material.requires_canonical_base_transcript_label); assert!(fingerprint_material.rejects_suffixed_transcript_label_aliases); type FingerprintMutation = fn(&mut BfvFullBootstrapNativeProofCircuitFingerprintMaterialV1); let fingerprint_mutations: &[(&str, FingerprintMutation)] = &[ ("centered source chain", |material| { material.centered_scale_round_source_chain_digest = Hash::new(b"stale-native-fingerprint-centered-source-chain"); }), ("public input schema", |material| { material.proof_public_input_schema_payload_digest = Hash::new(b"stale-native-fingerprint-proof-public-input-schema-payload"); }), ("release prover contract", |material| { material.release_prover_contract_digest = Hash::new(b"stale-native-fingerprint-release-prover-contract"); }), ("artifact-bound prover input validation", |material| { material.validates_artifact_bound_prover_input = false; }), ("stale Galois-key set replay rejection", |material| { material.rejects_stale_galois_key_set_replay = false; }), ("stale proof-key artifact replay rejection", |material| { material.rejects_stale_proof_key_artifacts = false; }), ("statement-hash-derived opening schedules", |material| { material.derives_opening_schedule_from_statement_hash = false; }), ("trace-material-derived opening schedules", |material| { material.derives_opening_schedule_from_trace_material_digest = false; }), ("bounded opening-schedule rejection sampling", |material| { material.bounds_opening_schedule_rejection_sampling = false; }), ("public-padding opening replay", |material| { material.validates_transcript_public_padding_openings = false; }), ("typed public-opening material validation", |material| { material.validates_transcript_public_opening_material = false; }), ("verifier-owned trace material digest", |material| { material.requires_verifier_owned_trace_material_digest = false; }), ("Merkle path shape validation", |material| { material.validates_merkle_path_shape = false; }), ("Merkle path root validation", |material| { material.validates_merkle_path_roots = false; }), ("FRI query-chain validation", |material| { material.validates_fri_query_chain = false; }), ("first-FRI/opened-AIR replay", |material| { material.binds_first_fri_values_to_opened_air_values = false; }), ("AIR-root FRI query binding", |material| { material.binds_fri_queries_to_air_commitment_roots = false; }), ("canonical base transcript-label enforcement", |material| { material.requires_canonical_base_transcript_label = false; }), ("suffixed transcript-label alias rejection", |material| { material.rejects_suffixed_transcript_label_aliases = false; }), ]; for &(context, mutate) in fingerprint_mutations { let mut drifted = fingerprint_material.clone(); mutate(&mut drifted); let drifted_bytes = norito::to_bytes(&drifted).unwrap(); let drifted_fingerprint = hash_pair( BFV_FULL_BOOTSTRAP_NATIVE_PROOF_CIRCUIT_FINGERPRINT_DOMAIN, drifted_bytes.as_slice(), ); assert_ne!( prover_fingerprint, drifted_fingerprint, "native proof circuit fingerprint must bind {context}" ); } assert!(schema.binds_release_prover_arithmetic_air_constraint_system_digest); assert!(schema.binds_release_prover_arithmetic_air_constraint_system_artifact_digest); assert_eq!( schema.air_evaluation_material_version, BFV_FULL_BOOTSTRAP_ARITHMETIC_AIR_EVALUATION_MATERIAL_VERSION_V1 ); assert_eq!( schema.air_evaluation_material_field_count, BFV_FULL_BOOTSTRAP_ARITHMETIC_AIR_EVALUATION_MATERIAL_FIELD_COUNT_V1 ); assert!(schema.binds_release_prover_arithmetic_air_evaluation_material_digest); assert!(schema.binds_arithmetic_air_evaluation_trace_material_digest); assert!(schema.requires_zero_arithmetic_air_composition_values); assert_eq!( schema.composition_challenge_domain.as_slice(), BFV_FULL_BOOTSTRAP_ARITHMETIC_AIR_COMPOSITION_CHALLENGE_DOMAIN ); assert_eq!( schema.composition_challenge_digest_bytes, BFV_FULL_BOOTSTRAP_ARITHMETIC_AIR_COMPOSITION_CHALLENGE_DIGEST_BYTES_V1 ); assert!(schema.binds_composition_challenges_to_statement_hash); assert!(schema.binds_composition_challenges_to_trace_material_digest); assert!(schema.binds_composition_challenges_to_row_index); assert!(schema.binds_composition_challenges_to_column_index); assert!(schema.maps_zero_composition_challenge_to_one); use ProofSchemaMutation::Hash as SetSchemaHash; assert_proof_schema_mutations_rejected( &schema, &[ ( "arithmetic trace profile", SetSchemaHash( |s| &mut s.arithmetic_trace_profile_digest, Hash::new(b"stale-full-bootstrap-arithmetic-trace-profile-schema"), ), ), ( "placeholder", SetSchemaHash( |s| &mut s.arithmetic_trace_profile_digest, placeholder_profile_digest, ), ), ( "arithmetic AIR constraint-system", SetSchemaHash( |s| &mut s.arithmetic_air_constraint_system_digest, Hash::new(b"stale-full-bootstrap-arithmetic-air-schema"), ), ), ( "placeholder", SetSchemaHash( |s| &mut s.arithmetic_air_constraint_system_digest, placeholder_air_contract_digest, ), ), ], ); let schema_artifact = encode_proof_schema_artifact(&params, 1, &schema).unwrap(); let schema_digest = Hash::new(&schema_artifact); let (prover_key, _) = sample_proof_key_pair(&params, schema_digest, sample_evaluator_digest(&params)); let envelope = decode_key_material_envelope(&prover_key).unwrap(); envelope .arithmetic_trace_profile_digest .assert_digest_eq(profile_digest); envelope .arithmetic_air_constraint_system_digest .assert_digest_eq(air_contract_digest); let mut stale_envelope = envelope.clone(); stale_envelope.arithmetic_trace_profile_digest = Hash::new(b"stale-full-bootstrap-arithmetic-trace-profile-envelope"); let mut stale_envelope_key = prover_key.clone(); stale_envelope_key.key_material = norito::to_bytes(&stale_envelope).unwrap(); assert_call_errors_contain!( "arithmetic trace profile"; ( &stale_envelope_key, ); derive_key_material_commitment, validate_proof_key_profile, ); let mut stale_air_envelope = envelope; stale_air_envelope.arithmetic_air_constraint_system_digest = Hash::new(b"stale-full-bootstrap-arithmetic-air-envelope"); let mut stale_air_envelope_key = prover_key.clone(); stale_air_envelope_key.key_material = norito::to_bytes(&stale_air_envelope).unwrap(); assert_call_errors_contain!( "arithmetic AIR constraint-system"; ( &stale_air_envelope_key, ); derive_key_material_commitment, validate_proof_key_profile, ); let mut aliased_trace_envelope = decode_key_material_envelope(&prover_key).unwrap(); aliased_trace_envelope.arithmetic_trace_profile_digest = aliased_trace_envelope.parameter_digest; let mut aliased_trace_envelope_key = prover_key.clone(); aliased_trace_envelope_key.key_material = norito::to_bytes(&aliased_trace_envelope).unwrap(); assert_call_errors_contain!( "arithmetic trace profile digest must be distinct from parameter digest"; ( &aliased_trace_envelope_key, ); derive_key_material_commitment, validate_proof_key_profile, ); let mut aliased_air_envelope = decode_key_material_envelope(&prover_key).unwrap(); aliased_air_envelope.arithmetic_air_constraint_system_digest = aliased_air_envelope.arithmetic_trace_profile_digest; let mut aliased_air_envelope_key = prover_key.clone(); aliased_air_envelope_key.key_material = norito::to_bytes(&aliased_air_envelope).unwrap(); assert_call_errors_contain!( "arithmetic AIR constraint-system digest must be distinct from arithmetic trace profile digest"; ( &aliased_air_envelope_key, ); derive_key_material_commitment, validate_proof_key_profile, ); let verifier_payload_bytes = encode_native_verifier_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let mut verifier_payload: NativeVerifierPayload = norito::decode_from_bytes(&verifier_payload_bytes).unwrap(); verifier_payload .arithmetic_trace_profile_digest .assert_digest_eq(profile_digest); verifier_payload .arithmetic_air_constraint_system_digest .assert_digest_eq(air_contract_digest); verifier_payload.arithmetic_trace_profile_digest = Hash::new(b"stale-full-bootstrap-arithmetic-trace-profile-verifier"); let stale_verifier_payload = norito::to_bytes(&verifier_payload).unwrap(); validate_native_verifier_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, &stale_verifier_payload) .assert_err("arithmetic trace profile"); let mut verifier_air_payload: NativeVerifierPayload = norito::decode_from_bytes(&verifier_payload_bytes).unwrap(); verifier_air_payload.arithmetic_air_constraint_system_digest = Hash::new(b"stale-full-bootstrap-arithmetic-air-verifier"); let stale_verifier_air_payload = norito::to_bytes(&verifier_air_payload).unwrap(); validate_native_verifier_payload( BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, &stale_verifier_air_payload, ) .assert_err("arithmetic AIR constraint-system"); let prover_payload_bytes = encode_native_prover_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let mut prover_payload: NativeProverPayload = norito::decode_from_bytes(&prover_payload_bytes).unwrap(); prover_payload .arithmetic_trace_profile_digest .assert_digest_eq(profile_digest); prover_payload .arithmetic_air_constraint_system_digest .assert_digest_eq(air_contract_digest); prover_payload.arithmetic_trace_profile_digest = Hash::new(b"stale-full-bootstrap-arithmetic-trace-profile-prover"); let stale_prover_payload = norito::to_bytes(&prover_payload).unwrap(); validate_native_prover_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, &stale_prover_payload) .assert_err("arithmetic trace profile"); let mut prover_air_payload: NativeProverPayload = norito::decode_from_bytes(&prover_payload_bytes).unwrap(); prover_air_payload.arithmetic_air_constraint_system_digest = Hash::new(b"stale-full-bootstrap-arithmetic-air-prover"); let stale_prover_air_payload = norito::to_bytes(&prover_air_payload).unwrap(); validate_native_prover_payload(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1, &stale_prover_air_payload) .assert_err("arithmetic AIR constraint-system"); let verifier_material = encode_native_verifier_key_material(BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1).unwrap(); let verifier_material = decode_native_key_material(&verifier_material).unwrap(); verifier_material .arithmetic_trace_profile_digest .assert_digest_eq(profile_digest); verifier_material .arithmetic_air_constraint_system_digest .assert_digest_eq(air_contract_digest); });
bfv_logical_case!(#[test] sync full_bootstrap_arithmetic_trace_opening_indices_forbid_private_rows, "full_bootstrap_arithmetic_trace_opening_indices_forbid_private_rows", 98, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "367af875ee2fb7b4512b1833dbaad20c02a534c84525640d7b6b8682b6d119fe", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let public_start = u32::from(BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PRIVATE_ROW_COUNT_V1); let padded_rows = u32::from(canonical_bfv_full_bootstrap_arithmetic_trace_padded_row_count_v1()); validate_trace_opening_indices(&[public_start, public_start + 1]).unwrap(); let canonical_openings = (0..u32::from(BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_QUERIES_V1)) .map(|offset| public_start + offset) .collect::<Vec<_>>(); validate_trace_canonical_opening_indices(&canonical_openings).unwrap(); validate_trace_canonical_opening_indices(&canonical_openings[..canonical_openings.len() - 1]) .assert_err("canonical STARK/FRI query count"); let mut replayed_canonical_openings = canonical_openings; replayed_canonical_openings[1] = replayed_canonical_openings[0]; validate_trace_canonical_opening_indices(&replayed_canonical_openings).assert_err("duplicated"); validate_trace_opening_indices(&[]).assert_err("must not be empty"); validate_trace_opening_indices(&[0]).assert_err("unmasked private row"); validate_trace_opening_indices(&[public_start, public_start]).assert_err("duplicated"); assert_errors_contain!( "unmasked private row"; validate_trace_opening_indices(&[public_start - 1]), validate_trace_opening_indices(&[padded_rows - 1]), ); validate_trace_opening_indices(&[padded_rows]).assert_err("exceeds padded row count"); });
bfv_logical_case!(#[test] sync full_bootstrap_arithmetic_trace_opening_indices_bind_transcript, "full_bootstrap_arithmetic_trace_opening_indices_bind_transcript", 99, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "af61cd0d19acb620f88674a8ea46f2da797d1d6ba89d1454cc85be9402078f3a", "9f2cf732feb6b87958692e05b412263e978d69b3cfb69e416887d7db08dd9fba", 4 => { let statement_hash = Hash::new(b"BFV full-bootstrap opening transcript statement hash v1"); let trace_material_digest = Hash::new(b"BFV full-bootstrap opening transcript trace material digest v1"); let openings = canonical_trace_opening_indices(statement_hash, trace_material_digest).unwrap(); assert_eq!( openings.len(), usize::from(BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_QUERIES_V1) ); validate_trace_canonical_opening_indices(&openings).unwrap(); validate_trace_transcript_opening_indices(&openings, statement_hash, trace_material_digest) .unwrap(); assert_eq!( openings, canonical_trace_opening_indices(statement_hash, trace_material_digest,).unwrap() ); assert_ne!( openings, canonical_trace_opening_indices( Hash::new(b"alternate BFV full-bootstrap opening transcript statement hash v1"), trace_material_digest, ) .unwrap() ); assert_ne!( openings, canonical_trace_opening_indices( statement_hash, Hash::new(b"alternate BFV full-bootstrap opening transcript trace digest v1"), ) .unwrap() ); let mut reordered_openings = openings.clone(); reordered_openings.rotate_left(1); validate_trace_transcript_opening_indices( &reordered_openings, statement_hash, trace_material_digest, ) .assert_err("opening schedule"); let mut duplicated_openings = openings.clone(); duplicated_openings[1] = duplicated_openings[0]; validate_trace_transcript_opening_indices( &duplicated_openings, statement_hash, trace_material_digest, ) .assert_err("duplicated"); assert_errors_contain!( "zero hash"; canonical_trace_opening_indices( Hash::prehashed([0_u8; Hash::LENGTH]), trace_material_digest, ), canonical_trace_opening_indices( statement_hash, Hash::prehashed([0_u8; Hash::LENGTH]), ), ); canonical_trace_opening_indices(statement_hash, statement_hash).assert_err("distinct"); assert_errors_contain!( "placeholder"; canonical_trace_opening_indices( Hash::new(b"pending BFV full-bootstrap execution witness digest"), trace_material_digest, ), canonical_trace_opening_indices( statement_hash, Hash::new(b"pending BFV full-bootstrap execution witness digest"), ), ); let delayed_placeholder_digest = hash_pair( BFV_FULL_BOOTSTRAP_PLACEHOLDER_MATERIAL_DIGEST_DELAY_PREFIXES[0], b"pending BFV full-bootstrap execution witness digest", ); canonical_trace_opening_indices(statement_hash, delayed_placeholder_digest) .assert_err("placeholder"); let binary_framed_placeholder_digest = hash_pair( b"\xff", b"pending BFV full-bootstrap execution witness digest", ); canonical_trace_opening_indices(statement_hash, binary_framed_placeholder_digest) .assert_err("placeholder"); let delayed_binary_framed_placeholder_digest = hash_triple( BFV_FULL_BOOTSTRAP_PLACEHOLDER_MATERIAL_DIGEST_DELAY_PREFIXES[0], b"\xff", b"pending BFV full-bootstrap execution witness digest", ); canonical_trace_opening_indices(statement_hash, delayed_binary_framed_placeholder_digest) .assert_err("placeholder"); let leading_delayed_binary_framed_placeholder_digest = hash_quad( BFV_FULL_BOOTSTRAP_RELEASE_AUDIT_PLACEHOLDER_DIGEST_PREFIXES[0], BFV_FULL_BOOTSTRAP_PLACEHOLDER_MATERIAL_DIGEST_DELAY_PREFIXES[0], b"\xff", b"pending BFV full-bootstrap execution witness digest", ); canonical_trace_opening_indices( statement_hash, leading_delayed_binary_framed_placeholder_digest, ) .assert_err("placeholder"); for separator_spelled_preimage in [ b"p-e-n-d-i-n-g BFV full-bootstrap execution witness digest".as_slice(), b"p.e.n.d.i.n.g BFV full-bootstrap execution witness digest".as_slice(), b"p_e_n_d_i_n_g BFV full-bootstrap execution witness digest".as_slice(), ] { canonical_trace_opening_indices(statement_hash, Hash::new(separator_spelled_preimage)) .assert_err("placeholder"); } });
bfv_logical_case!(#[test] sync full_bootstrap_arithmetic_trace_public_openings_replay_transcript_schedule, "full_bootstrap_arithmetic_trace_public_openings_replay_transcript_schedule", 100, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f2b3bd8a160646c04ce050ea5ff5b5706cfa44b0337f1c072f858d624aecfab6", "f62ff7e0d58255d2dbc538407f8222374eb21a49c7f7d2e476842da57cde7b25", 16 => { let statement_hash = Hash::new(b"BFV full-bootstrap public opening statement transcript v1"); let trace_material_digest = Hash::new(b"BFV full-bootstrap public opening trace transcript v1"); let slot_index = 7; let bound_mode = ExecutionBoundMode::BoundedNoise; let opening_indices = canonical_trace_opening_indices(statement_hash, trace_material_digest).unwrap(); let padded_row_count = u32::from(canonical_bfv_full_bootstrap_arithmetic_trace_padded_row_count_v1()); let opened_rows = opening_indices .iter() .map(|&opening_index| { trace_public_padding_row(opening_index, statement_hash, slot_index, bound_mode).unwrap() }) .collect::<Vec<_>>(); let opened_next_rows = opening_indices .iter() .map(|&opening_index| { trace_public_padding_row( (opening_index + 1) % padded_row_count, statement_hash, slot_index, bound_mode, ) .unwrap() }) .collect::<Vec<_>>(); validate_trace_padding_openings( &opening_indices, &opened_rows, &opened_next_rows, statement_hash, trace_material_digest, slot_index, bound_mode, ) .unwrap(); let public_opening_material = bfv_full_bootstrap_arithmetic_trace_public_opening_material_from_transcript_v1( statement_hash, trace_material_digest, slot_index, bound_mode, ) .unwrap(); assert_eq!( public_opening_material.version, BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PUBLIC_OPENING_MATERIAL_VERSION_V1 ); assert_eq!( public_opening_material.field_count, BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PUBLIC_OPENING_MATERIAL_FIELD_COUNT_V1 ); public_opening_material .statement_hash .assert_digest_eq(statement_hash); public_opening_material .trace_material_digest .assert_digest_eq(trace_material_digest); assert_eq!(public_opening_material.slot_index, slot_index); assert_eq!(public_opening_material.bound_mode, bound_mode); assert_eq!( public_opening_material.query_count, BFV_FULL_BOOTSTRAP_NATIVE_STARK_FRI_QUERIES_V1 ); assert_eq!( public_opening_material.row_width, BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_ROW_WIDTH_V1 ); assert_eq!( public_opening_material.padded_row_count, canonical_bfv_full_bootstrap_arithmetic_trace_padded_row_count_v1() ); assert_eq!( public_opening_material.private_row_count, BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PRIVATE_ROW_COUNT_V1 ); assert_eq!(public_opening_material.opening_indices, opening_indices); assert_eq!(public_opening_material.opened_rows, opened_rows); assert_eq!(public_opening_material.opened_next_rows, opened_next_rows); validate_trace_public_openings(&public_opening_material).unwrap(); let public_opening_material_digest = trace_public_openings_digest(&public_opening_material).unwrap(); assert_eq!( public_opening_material_digest, trace_public_openings_digest(&public_opening_material,).unwrap() ); public_opening_material_digest.assert_digest_ne(Hash::prehashed([0_u8; Hash::LENGTH])); public_opening_material_digest.assert_digest_ne(trace_material_digest); let public_openings_bytes = norito::to_bytes(&public_opening_material).unwrap(); assert_eq!( decode_trace_public_openings_bytes(&public_openings_bytes,).unwrap(), public_opening_material ); assert_eq!( trace_public_openings_digest_from_bytes(&public_openings_bytes,).unwrap(), public_opening_material_digest ); public_opening_material_digest.assert_digest_eq(hash_pair( BFV_FULL_BOOTSTRAP_ARITHMETIC_TRACE_PUBLIC_OPENING_MATERIAL_DIGEST_DOMAIN, public_openings_bytes.as_slice(), )); let compressed_public_openings = norito::to_compressed_bytes( &public_opening_material, Some(norito::CompressionConfig::default()), ) .unwrap(); assert_ne!(compressed_public_openings, public_openings_bytes); let structurally_decoded_public_opening_material: BfvFullBootstrapArithmeticTracePublicOpeningMaterialV1 = norito::decode_from_bytes( &compressed_public_openings, ) .unwrap(); assert_eq!( structurally_decoded_public_opening_material, public_opening_material ); assert_call_errors_contain!( "canonical v1 bytes"; ( &compressed_public_openings, ); decode_trace_public_openings_bytes, trace_public_openings_digest_from_bytes, ); let mut reordered_indices = opening_indices.clone(); reordered_indices.rotate_left(1); validate_trace_padding_openings( &reordered_indices, &opened_rows, &opened_next_rows, statement_hash, trace_material_digest, slot_index, bound_mode, ) .assert_err("opening schedule"); validate_trace_padding_openings( &opening_indices, &opened_rows[..opened_rows.len() - 1], &opened_next_rows, statement_hash, trace_material_digest, slot_index, bound_mode, ) .assert_err("opened row count"); validate_trace_padding_openings( &opening_indices, &opened_rows, &opened_next_rows[..opened_next_rows.len() - 1], statement_hash, trace_material_digest, slot_index, bound_mode, ) .assert_err("opened next-row count"); let mut drifted_opened_rows = opened_rows.clone(); drifted_opened_rows[0][3] = drifted_opened_rows[0][3].saturating_add(1); validate_trace_padding_openings( &opening_indices, &drifted_opened_rows, &opened_next_rows, statement_hash, trace_material_digest, slot_index, bound_mode, ) .assert_err("public padding opening query 0 failed"); let mut drifted_next_rows = opened_next_rows.clone(); drifted_next_rows[0][4] = bfv_full_bootstrap_bound_mode_goldilocks_field_v1( ExecutionBoundMode::ExactResidualMultiple, ); assert_errors_contain!( "public padding opening query 0 failed"; validate_trace_padding_openings( &opening_indices, &opened_rows, &drifted_next_rows, statement_hash, trace_material_digest, slot_index, bound_mode, ), validate_trace_padding_openings( &opening_indices, &opened_rows, &opened_next_rows, statement_hash, trace_material_digest, slot_index.saturating_add(1), bound_mode, ), ); let alternate_bound_mode = match bound_mode { ExecutionBoundMode::ExactResidualMultiple => ExecutionBoundMode::BoundedNoise, ExecutionBoundMode::BoundedNoise => ExecutionBoundMode::ExactResidualMultiple, }; validate_trace_padding_openings( &opening_indices, &opened_rows, &opened_next_rows, statement_hash, trace_material_digest, slot_index, alternate_bound_mode, ) .assert_err("public padding opening query 0 failed"); let mut stale_material_query_count = public_opening_material.clone(); stale_material_query_count.query_count = stale_material_query_count.query_count.saturating_add(1); validate_trace_public_openings(&stale_material_query_count).assert_err("query count"); let mut stale_material_row_width = public_opening_material.clone(); stale_material_row_width.row_width = stale_material_row_width.row_width.saturating_add(1); validate_trace_public_openings(&stale_material_row_width).assert_err("row width"); let mut reordered_material = public_opening_material.clone(); reordered_material.opening_indices.rotate_left(1); validate_trace_public_openings(&reordered_material).assert_err("opening schedule"); let mut missing_material_row = public_opening_material.clone(); missing_material_row.opened_rows.pop(); validate_trace_public_openings(&missing_material_row).assert_err("opened row count"); let mut drifted_material_row = public_opening_material.clone(); drifted_material_row.opened_rows[0][3] = drifted_material_row.opened_rows[0][3].saturating_add(1); validate_trace_public_openings(&drifted_material_row) .assert_err("public padding opening query 0 failed"); let mut zero_statement_material = public_opening_material.clone(); zero_statement_material.statement_hash = Hash::prehashed([0_u8; Hash::LENGTH]); validate_trace_public_openings(&zero_statement_material).assert_err("zero hash"); });
bfv_logical_case!(#[test] sync full_bootstrap_proof_schema_and_key_commitments_reject_adversarial_drift, "full_bootstrap_proof_schema_and_key_commitments_reject_adversarial_drift", 101, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8505c75f86ca70c46c33a7f27dd9ce79e8794dc648998f95632574884eba3e1f", "101822bde4b69a38a0b1dec0f9dece23b0ae9fd19836018e180b2bbe53eb1c08", 6 => { let params = ram_lfe_bfv_parameters_v1(); let schema = proof_schema(); validate_public_input_schema(&schema).unwrap(); let release_prover_digest_domains = [ ( "proof input", schema.proof_input_material_digest_domain.as_slice(), ), ( "prover input", schema.prover_input_material_digest_domain.as_slice(), ), ( "AIR evaluation", schema.air_evaluation_material_digest_domain.as_slice(), ), ( "public opening", schema.public_opening_material_digest_domain.as_slice(), ), ( "arithmetic trace", schema.arithmetic_trace_material_digest_domain.as_slice(), ), ( "AIR constraints", schema .arithmetic_air_constraint_system_digest_domain .as_slice(), ), ]; for (left_index, (left_label, left_domain)) in release_prover_digest_domains.iter().enumerate() { for (right_label, right_domain) in release_prover_digest_domains.iter().skip(left_index + 1) { assert_ne!( left_domain, right_domain, "{left_label} and {right_label} domains must remain distinct" ); } } assert_ne!( schema.proof_key_material_commitment_domain, schema.proof_key_pair_commitment_domain ); use ProofSchemaMutation::{Bytes, Custom, Disable, Increment}; assert_proof_schema_mutations_rejected( &schema, &[ ( "statement material version", Increment(|schema| &mut schema.statement_material_version), ), ( "canonical", Bytes( |schema| &mut schema.statement_digest_domain, b"wrong-full-bootstrap-proof-statement-domain", ), ), ( "separate release-prover material digest domains", Disable(|schema| &mut schema.separates_release_prover_material_domains), ), ( "arithmetic AIR constraint-system digest must be distinct", Custom(|schema| { schema.arithmetic_air_constraint_system_digest = schema.arithmetic_trace_profile_digest; }), ), ( "proof input material field count", Increment(|schema| &mut schema.proof_input_material_field_count), ), ( "Merkle path root validation", Disable(|schema| &mut schema.validates_merkle_path_roots), ), ], ); let schema_artifact = encode_proof_schema_artifact(&params, 1, &schema).unwrap(); let schema_digest = Hash::new(&schema_artifact); let evaluator_digest = sample_evaluator_digest(&params); let (canonical_prover_key, canonical_verifier_key) = sample_proof_key_pair(&params, schema_digest, evaluator_digest); let material = CircuitMaterial { proof_public_input_schema_digest: schema_digest, ..sample_bootstrap_material(&params) }; let prover_key = with_key_material_commitment(BfvFullBootstrapProofKeyV1 { key_material_commitment: Hash::new(b"temporary proof-key commitment"), ..canonical_prover_key }); let material = with_prover_key_commitments(material, &prover_key); validate_proof_key(&material, ArtifactRole::ProverKey, &prover_key).unwrap(); assert_eq!( derive_key_material_commitment(&prover_key).unwrap(), prover_key.key_material_commitment ); assert_eq!( bfv_full_bootstrap_proof_key_pair_commitment_v1(&prover_key, &canonical_verifier_key) .unwrap(), material.proof_key_pair_commitment ); let envelope = decode_key_material_envelope(&prover_key).unwrap(); assert_eq!( validate_key_material_envelope_bytes_for_key(&prover_key, &prover_key.key_material) .unwrap(), envelope ); let compressed_envelope = norito::to_compressed_bytes(&envelope, Some(norito::CompressionConfig::default())).unwrap(); assert_ne!(compressed_envelope, prover_key.key_material); let compressed_key = BfvFullBootstrapProofKeyV1 { key_material: compressed_envelope, ..prover_key.clone() }; validate_proof_key(&material, ArtifactRole::ProverKey, &compressed_key) .assert_err("canonical v1 bytes"); let mut drifted_envelope = envelope.clone(); drifted_envelope.public_input_schema_digest = Hash::new(b"drifted proof schema digest"); let drifted_key = BfvFullBootstrapProofKeyV1 { key_material: norito::to_bytes(&drifted_envelope).unwrap(), ..prover_key.clone() }; derive_key_material_commitment(&drifted_key) .assert_err("material envelope public-input schema digest"); let placeholder_key = BfvFullBootstrapProofKeyV1 { key_material: b"replace_before_production".to_vec(), ..prover_key.clone() }; validate_proof_key(&material, ArtifactRole::ProverKey, &placeholder_key) .assert_err("placeholder text"); let mut downgraded_envelope = envelope; downgraded_envelope.validates_merkle_path_roots = false; let downgraded_key = BfvFullBootstrapProofKeyV1 { key_material: norito::to_bytes(&downgraded_envelope).unwrap(), ..prover_key.clone() }; decode_key_material_envelope(&downgraded_key).assert_err("Merkle path root validation"); let drifted_governance = CircuitMaterial { prover_key_material_commitment: Hash::new(b"drifted governed proof-key commitment"), ..material.clone() }; validate_proof_key(&drifted_governance, ArtifactRole::ProverKey, &prover_key) .assert_err("governed full-bootstrap material"); let duplicate_commitment = CircuitMaterial { verifier_key_material_commitment: material.prover_key_material_commitment, ..material }; validate_circuit_material(&params, &duplicate_commitment) .assert_err("distinct from prover-key material commitment"); });
bfv_logical_case!(#[test] sync full_bootstrap_proof_schema_artifact_digest_is_stable, "full_bootstrap_proof_schema_artifact_digest_is_stable", 102, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9ec671e5390b2b5c4cfaf3fc016d3f8dc57274cdbde13451a0516a49a41f3332", "dc658e17eb7b1b68905ceebc53e0fd6934f8dc398c999341092939af6d64312b", 11 => { let params = ram_lfe_bfv_parameters_v1(); let schema = proof_schema(); let schema_artifact = encode_proof_schema_artifact(&params, 1, &schema).unwrap(); let schema_digest = Hash::new(&schema_artifact); assert_eq!( schema_digest.to_string(), "a1354821e8d00ab90629e00a685827151076b813d132cb10e7684a4ab84b556b" ); let schema_payload_bytes = norito::to_bytes(&schema).unwrap(); let schema_payload_digest = proof_schema_payload_digest_from_schema(&schema).unwrap(); assert_eq!( canonical_bfv_full_bootstrap_proof_public_input_schema_payload_digest_v1().unwrap(), schema_payload_digest ); schema_payload_digest.assert_digest_eq(Hash::new(&schema_payload_bytes)); assert_eq!( decode_proof_schema_bytes(&schema_payload_bytes).unwrap(), schema ); assert_eq!( proof_schema_payload_digest_from_bytes(&schema_payload_bytes,).unwrap(), schema_payload_digest ); assert_eq!( proof_schema_and_payload_digest_from_bytes(&schema_payload_bytes,).unwrap(), ( Clone::clone(&(schema)), Clone::clone(&(schema_payload_digest)) ) ); let compressed_schema_bytes = norito::to_compressed_bytes(&schema, Some(norito::CompressionConfig::default())).unwrap(); assert_ne!(compressed_schema_bytes, schema_payload_bytes); let structurally_decoded_schema: ProofSchema = norito::decode_from_bytes(&compressed_schema_bytes).unwrap(); assert_eq!(structurally_decoded_schema, schema); assert_call_errors_contain!( "canonical v1 bytes"; ( &compressed_schema_bytes, ); decode_proof_schema_bytes, proof_schema_payload_digest_from_bytes, proof_schema_and_payload_digest_from_bytes, ); let binary_split_placeholder_schema_bytes = b"t\xffo\xffd\xffo pending BFV full-bootstrap proof public-input schema bytes".to_vec(); assert_call_errors_contain!( "placeholder text"; ( &binary_split_placeholder_schema_bytes, ); decode_proof_schema_bytes, proof_schema_payload_digest_from_bytes, proof_schema_and_payload_digest_from_bytes, ); let schema_artifact_payload = norito::decode_from_bytes::<ArtifactPayload>(&schema_artifact).unwrap(); assert_eq!( schema_artifact_payload, ArtifactPayload { circuit_id: BFV_FULL_BOOTSTRAP_CIRCUIT_ID_V1.to_owned(), parameter_digest: registered_parameter_digest(&params).unwrap(), rns_modulus_chain_digest: registered_rns_chain_digest(&params).unwrap(), key_switch_decomposition_chain_digest: registered_key_switch_chain_digest(&params) .unwrap(), centered_scale_round_source_chain_digest: registered_source_chain_digest(&params) .unwrap(), max_bootstrap_depth: 1, role: ArtifactRole::ProofPublicInputSchema, payload: schema_payload_bytes, } ); schema_digest.assert_digest_eq(Hash::new( norito::to_bytes(&schema_artifact_payload).unwrap(), )); let evaluator_artifact_set_digest = sample_evaluator_digest(&params); let (canonical_prover_key, canonical_verifier_key) = sample_proof_key_pair(&params, schema_digest, evaluator_artifact_set_digest); let proof_key_pair_commitment = canonical_prover_key.proof_key_pair_commitment; let canonical_pair_commitment = bfv_full_bootstrap_proof_key_pair_commitment_v1( &canonical_prover_key, &canonical_verifier_key, ) .unwrap(); proof_key_pair_commitment.assert_digest_eq(canonical_pair_commitment); let pair_parameter_digest: [u8; Hash::LENGTH] = canonical_prover_key.parameter_digest.into(); let pair_rns_modulus_chain_digest: [u8; Hash::LENGTH] = canonical_prover_key.rns_modulus_chain_digest.into(); let pair_key_switch_decomposition_chain_digest: [u8; Hash::LENGTH] = canonical_prover_key .key_switch_decomposition_chain_digest .into(); let pair_centered_scale_round_source_chain_digest: [u8; Hash::LENGTH] = canonical_prover_key .centered_scale_round_source_chain_digest .into(); let pair_max_bootstrap_depth = canonical_prover_key.max_bootstrap_depth.to_le_bytes(); let pair_schema_digest: [u8; Hash::LENGTH] = canonical_prover_key.public_input_schema_digest.into(); let pair_evaluator_artifact_set_digest: [u8; Hash::LENGTH] = canonical_prover_key.evaluator_artifact_set_digest.into(); let pair_statement_material_version = canonical_prover_key .statement_material_version .to_le_bytes(); let pair_statement_material_field_count = canonical_prover_key .statement_material_field_count .to_le_bytes(); let pair_claim_version = canonical_prover_key.claim_version.to_le_bytes(); let pair_claim_field_count = canonical_prover_key.claim_field_count.to_le_bytes(); let pair_witness_digest_material_version = canonical_prover_key .witness_digest_material_version .to_le_bytes(); let pair_witness_digest_material_field_count = canonical_prover_key .witness_digest_material_field_count .to_le_bytes(); let pair_witness_trace_field_count = canonical_prover_key.witness_trace_field_count.to_le_bytes(); let pair_witness_trace_bounds_field_count = canonical_prover_key .witness_trace_bounds_field_count .to_le_bytes(); let pair_public_input_hash_count = canonical_prover_key.public_input_hash_count.to_le_bytes(); let pair_public_input_hash_bytes = canonical_prover_key.public_input_hash_bytes.to_le_bytes(); let pair_supports_exact_residual_multiple = [u8::from( canonical_prover_key.supports_exact_residual_multiple, )]; let pair_supports_bounded_noise = [u8::from(canonical_prover_key.supports_bounded_noise)]; let pair_native_verifier_obligation_flags = bfv_full_bootstrap_proof_key_native_verifier_obligation_flags_v1(&canonical_prover_key); assert_eq!( proof_key_pair_commitment, hash_chunks(&[ BFV_FULL_BOOTSTRAP_PROOF_KEY_PAIR_COMMITMENT_DOMAIN, canonical_prover_key.backend.as_bytes(), canonical_prover_key.key_format.as_bytes(), canonical_prover_key.circuit_id.as_bytes(), pair_parameter_digest.as_slice(), pair_rns_modulus_chain_digest.as_slice(), pair_key_switch_decomposition_chain_digest.as_slice(), pair_centered_scale_round_source_chain_digest.as_slice(), pair_max_bootstrap_depth.as_slice(), pair_schema_digest.as_slice(), pair_evaluator_artifact_set_digest.as_slice(), pair_statement_material_version.as_slice(), pair_statement_material_field_count.as_slice(), pair_claim_version.as_slice(), pair_claim_field_count.as_slice(), canonical_prover_key.witness_digest_domain.as_slice(), pair_witness_digest_material_version.as_slice(), pair_witness_digest_material_field_count.as_slice(), pair_witness_trace_field_count.as_slice(), pair_witness_trace_bounds_field_count.as_slice(), pair_public_input_hash_count.as_slice(), pair_public_input_hash_bytes.as_slice(), pair_supports_exact_residual_multiple.as_slice(), pair_supports_bounded_noise.as_slice(), pair_native_verifier_obligation_flags.as_slice(), b"prover-key", canonical_prover_key.key_material.as_slice(), b"verifier-key", canonical_verifier_key.key_material.as_slice(), ]) ); let prover_key = BfvFullBootstrapProofKeyV1 { key_material_commitment: Hash::new( b"sentinel full-bootstrap proof-key commitment for stable digest test", ), ..canonical_prover_key.clone() }; let prover_commitment = derive_key_material_commitment(&prover_key).unwrap(); assert_eq!( prover_commitment.to_string(), "9d719e7217868f8a74adc155a3b6126a60e5b9a9a9b6c8ead528f4a0f59c8685" ); let material_role_label = full_bootstrap_proof_key_role_label(prover_key.key_role).unwrap(); let material_parameter_digest: [u8; Hash::LENGTH] = prover_key.parameter_digest.into(); let material_rns_modulus_chain_digest: [u8; Hash::LENGTH] = prover_key.rns_modulus_chain_digest.into(); let material_key_switch_decomposition_chain_digest: [u8; Hash::LENGTH] = prover_key.key_switch_decomposition_chain_digest.into(); let material_centered_scale_round_source_chain_digest: [u8; Hash::LENGTH] = prover_key.centered_scale_round_source_chain_digest.into(); let material_max_bootstrap_depth = prover_key.max_bootstrap_depth.to_le_bytes(); let material_schema_digest: [u8; Hash::LENGTH] = prover_key.public_input_schema_digest.into(); let material_evaluator_artifact_set_digest: [u8; Hash::LENGTH] = prover_key.evaluator_artifact_set_digest.into(); let material_proof_key_pair_commitment: [u8; Hash::LENGTH] = prover_key.proof_key_pair_commitment.into(); let material_statement_material_version = prover_key.statement_material_version.to_le_bytes(); let material_statement_material_field_count = prover_key.statement_material_field_count.to_le_bytes(); let material_claim_version = prover_key.claim_version.to_le_bytes(); let material_claim_field_count = prover_key.claim_field_count.to_le_bytes(); let material_witness_digest_material_version = prover_key.witness_digest_material_version.to_le_bytes(); let material_witness_digest_material_field_count = prover_key.witness_digest_material_field_count.to_le_bytes(); let material_witness_trace_field_count = prover_key.witness_trace_field_count.to_le_bytes(); let material_witness_trace_bounds_field_count = prover_key.witness_trace_bounds_field_count.to_le_bytes(); let material_public_input_hash_count = prover_key.public_input_hash_count.to_le_bytes(); let material_public_input_hash_bytes = prover_key.public_input_hash_bytes.to_le_bytes(); let material_supports_exact_residual_multiple = [u8::from(prover_key.supports_exact_residual_multiple)]; let material_supports_bounded_noise = [u8::from(prover_key.supports_bounded_noise)]; let material_native_verifier_obligation_flags = bfv_full_bootstrap_proof_key_native_verifier_obligation_flags_v1(&prover_key); assert_eq!( prover_commitment, hash_chunks(&[ BFV_FULL_BOOTSTRAP_PROOF_KEY_MATERIAL_COMMITMENT_DOMAIN, material_role_label, prover_key.backend.as_bytes(), prover_key.key_format.as_bytes(), prover_key.circuit_id.as_bytes(), material_parameter_digest.as_slice(), material_rns_modulus_chain_digest.as_slice(), material_key_switch_decomposition_chain_digest.as_slice(), material_centered_scale_round_source_chain_digest.as_slice(), material_max_bootstrap_depth.as_slice(), material_schema_digest.as_slice(), material_evaluator_artifact_set_digest.as_slice(), material_proof_key_pair_commitment.as_slice(), material_statement_material_version.as_slice(), material_statement_material_field_count.as_slice(), material_claim_version.as_slice(), material_claim_field_count.as_slice(), prover_key.witness_digest_domain.as_slice(), material_witness_digest_material_version.as_slice(), material_witness_digest_material_field_count.as_slice(), material_witness_trace_field_count.as_slice(), material_witness_trace_bounds_field_count.as_slice(), material_public_input_hash_count.as_slice(), material_public_input_hash_bytes.as_slice(), material_supports_exact_residual_multiple.as_slice(), material_supports_bounded_noise.as_slice(), material_native_verifier_obligation_flags.as_slice(), prover_key.key_material.as_slice(), ]) ); });
bfv_logical_case!(#[test] sync full_bootstrap_linear_transform_artifacts_are_typed_and_executable, "full_bootstrap_linear_transform_artifacts_are_typed_and_executable", 103, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "86ea5b9d997ed2c891a65b27211b542720fc7da87b97accfd03dbca10b3298d3", "e8ca5e11460db58b2def5fed51a8e3b3328966313898b10175fd7dddadb5b3a4", 4 => { let params = ram_lfe_bfv_parameters_v1(); let (secret_key, public_key, _relinearization_key) = keygen_from_seed(&params, b"bfv-full-bootstrap-linear-keygen").unwrap(); let transform = sample_identity_transform(&params); validate_linear_transform(&params, &transform).unwrap(); let artifact = encode_linear_transform_artifact( &params, 1, ArtifactRole::CoefficientToSlotKey, &transform, ) .unwrap(); let material = CircuitMaterial { coefficient_to_slot_key_digest: Hash::new(&artifact), ..sample_bootstrap_material(&params) }; let decoded = decode_linear_transform_artifact( &params, &material, ArtifactRole::CoefficientToSlotKey, &artifact, ) .unwrap(); assert_eq!(decoded, transform); let slots = (0..params.degree()) .map(|slot| u64::try_from((slot * 3 + 11) % 257).unwrap()) .collect::<Vec<_>>(); let packed_plaintext = encode_packed_plaintext_slots(&params, &slots).unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &packed_plaintext, b"bfv-full-bootstrap-linear-transform-input", ) .unwrap(); let output = apply_bfv_full_bootstrap_linear_transform_registered_rns_exact_v1( &params, &[], &ciphertext, &decoded, ) .unwrap(); let decrypted = decrypt(&params, &secret_key, &output).unwrap(); assert_eq!( decode_packed_plaintext_slots(&params, &decrypted).unwrap(), slots ); let bounded_output = apply_bfv_full_bootstrap_linear_transform_bounded_noise_registered_rns_basis_extension_exact_v1( &params, &[], &ciphertext, &decoded, ) .unwrap(); let bounded_decrypted = decrypt(&params, &secret_key, &bounded_output).unwrap(); assert_eq!( decode_packed_plaintext_slots(&params, &bounded_decrypted).unwrap(), slots ); assert!( bfv_full_bootstrap_linear_transform_output_residual_multiple_bound_v1( &params, &[], &decoded, 1, ) .unwrap() > 0 ); let opaque_payload = sample_artifact_payload( &params, ArtifactRole::CoefficientToSlotKey, b"opaque-coeff-to-slot-payload", ); let opaque_material = CircuitMaterial { coefficient_to_slot_key_digest: Hash::new(&opaque_payload), ..sample_bootstrap_material(&params) }; decode_linear_transform_artifact( &params, &opaque_material, ArtifactRole::CoefficientToSlotKey, &opaque_payload, ) .assert_err("linear transform"); let mut all_zero_diagonal = transform.clone(); all_zero_diagonal.diagonals[0].plaintext = encode_packed_plaintext_slots(&params, &vec![0; params.degree()]).unwrap(); assert_errors_contain!( "all-zero slots"; validate_linear_transform(&params, &all_zero_diagonal), encode_linear_transform_artifact( &params, 1, ArtifactRole::CoefficientToSlotKey, &all_zero_diagonal, ), ); let mut duplicate_rotation = transform; duplicate_rotation .diagonals .push(duplicate_rotation.diagonals[0].clone()); validate_linear_transform(&params, &duplicate_rotation).assert_err("duplicates rotation_steps"); });
bfv_logical_case!(#[test] sync full_bootstrap_blind_rotation_artifact_is_typed_and_profile_bound, "full_bootstrap_blind_rotation_artifact_is_typed_and_profile_bound", 104, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f29da49fb10fc7b07c426eccedb23163f6a8f41825516e11f5376b299e02690f", "139059f9a980b772dcb88d58b59955ca0f45c524a82e17877ef875ba2af0c5ed", 7 => { let params = ram_lfe_bfv_parameters_v1(); let accumulator_artifact = sample_accumulator_artifact(&params); let accumulator_digest = Hash::new(&accumulator_artifact); let key = blind_rotation_key_for_packed_left_rotation(&params, accumulator_digest, 1).unwrap(); validate_blind_rotation_key(&params, &key).unwrap(); let artifact = encode_blind_rotation_artifact(&params, 1, &key).unwrap(); let material = CircuitMaterial { blind_rotation_key_digest: Hash::new(&artifact), accumulator_digest, ..sample_bootstrap_material(&params) }; let decoded = decode_blind_rotation_artifact(&params, &material, &artifact).unwrap(); assert_eq!(decoded, key); let (secret_key, public_key, _relinearization_key) = keygen_from_seed(&params, b"bfv-full-bootstrap-blind-rotation-exec-keygen").unwrap(); let slots = (0..params.degree()) .map(|slot| u64::try_from((slot * 5 + 3) % 257).unwrap()) .collect::<Vec<_>>(); let packed_plaintext = encode_packed_plaintext_slots(&params, &slots).unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &packed_plaintext, b"bfv-full-bootstrap-blind-rotation-exec-input", ) .unwrap(); let galois_keys = key .steps .iter() .map(|step| { galois_key_from_seed( &params, &secret_key, step.automorphism_power, b"bfv-full-bootstrap-blind-rotation-exec-galois", ) .unwrap() }) .collect::<Vec<_>>(); let rotated = apply_blind_rotation_registered_rns_exact(&params, &galois_keys, &ciphertext, &key) .unwrap(); let baseline = rotate_packed_ciphertext_slots_left_with_galois_keys_registered_rns_exact( &params, &galois_keys, &ciphertext, key.rotation_steps, ) .unwrap(); assert_eq!(rotated, baseline); let rotated_plaintext = decrypt(&params, &secret_key, &rotated).unwrap(); let mut expected_slots = slots; expected_slots.rotate_left(usize::try_from(key.rotation_steps).unwrap()); assert_eq!( decode_packed_plaintext_slots(&params, &rotated_plaintext).unwrap(), expected_slots ); let input_bound = exact_fresh_bound(&params).unwrap(); let governed_bound = bfv_full_bootstrap_blind_rotation_output_residual_multiple_bound_v1( &params, &galois_keys, &key, input_bound, ) .unwrap(); let baseline_bound = bfv_packed_rotate_left_output_bound(&params, &galois_keys, input_bound, key.rotation_steps) .unwrap(); assert_eq!(governed_bound, baseline_bound); validate_exact_ciphertext( &params, &secret_key, &rotated, governed_bound, "full-bootstrap blind rotation output", ) .unwrap(); let missing_power = key.steps[0].automorphism_power; assert_errors_contain!( &format!("automorphism power {missing_power}"); apply_blind_rotation_registered_rns_exact( &params, &galois_keys[1..], &ciphertext, &key, ), bfv_full_bootstrap_blind_rotation_output_residual_multiple_bound_v1( &params, &galois_keys[1..], &key, input_bound, ), ); let (bounded_secret_key, bounded_public_key) = keygen_bounded_noise_from_seed( &params, b"bfv-full-bootstrap-blind-rotation-bounded-exec-keygen", ) .unwrap(); let bounded_ciphertext = encrypt_bounded_noise_from_seed( &params, &bounded_public_key, &packed_plaintext, b"bfv-full-bootstrap-blind-rotation-bounded-exec-input", ) .unwrap(); let bounded_galois_keys = key .steps .iter() .map(|step| { galois_key_bounded_noise_from_seed( &params, &bounded_secret_key, step.automorphism_power, b"bfv-full-bootstrap-blind-rotation-bounded-exec-galois", ) .unwrap() }) .collect::<Vec<_>>(); let bounded_rotated = apply_bfv_full_bootstrap_blind_rotation_bounded_noise_registered_rns_basis_extension_exact_v1( &params, &bounded_galois_keys, &bounded_ciphertext, &key, ) .unwrap(); let bounded_baseline = rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_registered_rns_basis_extension_exact( &params, &bounded_galois_keys, &bounded_ciphertext, key.rotation_steps, ) .unwrap(); assert_eq!(bounded_rotated, bounded_baseline); let bounded_rotated_plaintext = decrypt_bounded_noise(&params, &bounded_secret_key, &bounded_rotated).unwrap(); assert_eq!( decode_packed_plaintext_slots(&params, &bounded_rotated_plaintext).unwrap(), expected_slots ); let input_noise_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let governed_noise_bound = bfv_full_bootstrap_blind_rotation_bounded_noise_output_bound_v1( &params, &bounded_galois_keys, &key, input_noise_bound, ) .unwrap(); let baseline_noise_bound = bounded_packed_rotate_output_bound( &params, &bounded_galois_keys, input_noise_bound, key.rotation_steps, ) .unwrap(); assert_eq!(governed_noise_bound, baseline_noise_bound); validate_ciphertext_bounded_noise( &params, &bounded_secret_key, &bounded_rotated, governed_noise_bound, "bounded full-bootstrap blind rotation output", ) .unwrap(); bfv_full_bootstrap_blind_rotation_bounded_noise_output_bound_v1( &params, &bounded_galois_keys[1..], &key, input_noise_bound, ) .assert_err(&format!("automorphism power {missing_power}")); let opaque_payload = sample_artifact_payload( &params, ArtifactRole::BlindRotationKey, b"opaque-blind-rotation-payload", ); let opaque_material = CircuitMaterial { blind_rotation_key_digest: Hash::new(&opaque_payload), accumulator_digest, ..sample_bootstrap_material(&params) }; decode_blind_rotation_artifact(&params, &opaque_material, &opaque_payload) .assert_err("blind rotation"); let wrong_slot_count = BootstrapBlindRotationKey { slot_count: params.polynomial_degree.saturating_sub(1), ..key.clone() }; validate_blind_rotation_key(&params, &wrong_slot_count).assert_err("slot_count"); let zero_accumulator_digest = BootstrapBlindRotationKey { accumulator_digest: Hash::prehashed([0_u8; Hash::LENGTH]), ..key.clone() }; validate_blind_rotation_key(&params, &zero_accumulator_digest).assert_err("accumulator digest"); let mut duplicate_power = key.clone(); duplicate_power.steps.push(duplicate_power.steps[0].clone()); validate_blind_rotation_key(&params, &duplicate_power) .assert_err("duplicates automorphism_power"); let mut malformed_plaintext = key.clone(); malformed_plaintext.steps[0].selector_plaintext[0] = params.plaintext_modulus; validate_blind_rotation_key(&params, &malformed_plaintext).assert_err("plaintext coefficient"); let mut non_binary_selector = key.clone(); non_binary_selector.steps[0].selector_plaintext = encode_packed_plaintext_slots(&params, &vec![2; params.degree()]).unwrap(); validate_blind_rotation_key(&params, &non_binary_selector).assert_err("binary"); let mut all_zero_selector = key.clone(); all_zero_selector.steps[0].selector_plaintext = vec![0; params.degree()]; validate_blind_rotation_key(&params, &all_zero_selector).assert_err("all zero"); let mismatched_accumulator_digest = blind_rotation_key_for_packed_left_rotation( &params, Hash::new(b"other full-bootstrap accumulator artifact"), 1, ) .unwrap(); let mismatched_artifact = encode_blind_rotation_artifact(&params, 1, &mismatched_accumulator_digest).unwrap(); let mismatched_material = CircuitMaterial { blind_rotation_key_digest: Hash::new(&mismatched_artifact), accumulator_digest, ..sample_bootstrap_material(&params) }; decode_blind_rotation_artifact(&params, &mismatched_material, &mismatched_artifact) .assert_err("accumulator digest"); });
bfv_logical_case!(#[test] sync full_bootstrap_accumulator_artifact_is_typed_and_profile_bound, "full_bootstrap_accumulator_artifact_is_typed_and_profile_bound", 105, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "3481ce737ab96e1cb9ff717079c434b64babf77ee48105d3da866117e0ab5944", "c9f9098a616ed442320582c7c3914831fa0ca2555dabce72628ac93d993604d5", 1 => { let params = ram_lfe_bfv_parameters_v1(); let accumulator = sample_accumulator(&params); validate_accumulator(&params, &accumulator).unwrap(); let artifact = encode_accumulator_artifact(&params, 1, &accumulator).unwrap(); let material = CircuitMaterial { accumulator_digest: Hash::new(&artifact), ..sample_bootstrap_material(&params) }; let decoded = decode_accumulator_artifact(&params, &material, &artifact).unwrap(); assert_eq!(decoded, accumulator); let opaque_payload = sample_artifact_payload( &params, ArtifactRole::Accumulator, b"opaque-accumulator-payload", ); let opaque_material = CircuitMaterial { accumulator_digest: Hash::new(&opaque_payload), ..sample_bootstrap_material(&params) }; decode_accumulator_artifact(&params, &opaque_material, &opaque_payload) .assert_err("accumulator"); let wrong_slot_count = BfvFullBootstrapAccumulatorV1 { slot_count: params.polynomial_degree.saturating_sub(1), ..accumulator.clone() }; validate_accumulator(&params, &wrong_slot_count).assert_err("slot_count"); let mut malformed_plaintext = accumulator.clone(); malformed_plaintext.test_vector[0] = params.plaintext_modulus; validate_accumulator(&params, &malformed_plaintext).assert_err("plaintext coefficient"); let all_zero = BfvFullBootstrapAccumulatorV1 { test_vector: vec![0; params.degree()], ..accumulator }; validate_accumulator(&params, &all_zero).assert_err("all zero"); });
bfv_logical_case!(#[test] sync full_bootstrap_sample_extraction_artifact_is_typed_and_profile_bound, "full_bootstrap_sample_extraction_artifact_is_typed_and_profile_bound", 106, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "1e77c745ad151f64a85193dece5b84f513028c52f8e2302343ae9d78d7fd4f04", "6d36e4c6cfa916ed81c24a95f24297717161ad33928179dac4b9a9fc9c5a818b", 3 => { let params = ram_lfe_bfv_parameters_v1(); let sample_extraction = sample_extraction(&params); validate_sample_extract(&params, sample_extraction).unwrap(); let artifact = encode_bfv_full_bootstrap_sample_extraction_artifact_v1(&params, 1, sample_extraction) .unwrap(); let material = CircuitMaterial { sample_extraction_key_digest: Hash::new(&artifact), ..sample_bootstrap_material(&params) }; let decoded = decode_sample_extract_artifact(&params, &material, &artifact).unwrap(); assert_eq!(decoded, sample_extraction); let (secret_key, _public_key, _relinearization_key) = keygen_from_seed(&params, b"bfv-full-bootstrap-switch-artifact-keygen").unwrap(); let switch_key = sample_extract_switch_key_from_seed( &params, &secret_key, sample_extraction, b"bfv-full-bootstrap-switch-artifact-roundtrip", ) .unwrap(); let switch_artifact = encode_sample_extract_switch_key_artifact(&params, 1, &switch_key).unwrap(); let switch_material = CircuitMaterial { sample_extraction_key_digest: Hash::new(&switch_artifact), ..sample_bootstrap_material(&params) }; let decoded_switch = decode_sample_extract_switch_key_artifact(&params, &switch_material, &switch_artifact) .unwrap(); assert_eq!(decoded_switch, switch_key); let decoded_switch_metadata = decode_sample_extract_artifact(&params, &switch_material, &switch_artifact).unwrap(); assert_eq!(decoded_switch_metadata, sample_extraction); let mut inert_switch_key = switch_key.clone(); let zero_entry = test_relinearization_entry(zero_poly(&params), zero_poly(&params)); inert_switch_key.coefficient_entries[0].entries[0] = zero_entry; assert_errors_contain!( "all zero"; validate_sample_extract_switch_key(&params, &inert_switch_key), encode_sample_extract_switch_key_artifact( &params, 1, &inert_switch_key, ), ); { let mut malformed_switch_key = switch_key.clone(); malformed_switch_key.coefficient_entries[0].entries[0].b = zero_poly(&params); validate_sample_extract_switch_key(&params, &malformed_switch_key) .assert_err("b component must not be all zero"); } { let mut malformed_switch_key = switch_key.clone(); malformed_switch_key.coefficient_entries[0].entries[0].a = zero_poly(&params); encode_sample_extract_switch_key_artifact(&params, 1, &malformed_switch_key) .assert_err("a component must not be all zero"); } let opaque_payload = sample_artifact_payload( &params, ArtifactRole::SampleExtractionKey, b"opaque-sample-extraction-payload", ); let opaque_material = CircuitMaterial { sample_extraction_key_digest: Hash::new(&opaque_payload), ..sample_bootstrap_material(&params) }; decode_sample_extract_artifact(&params, &opaque_material, &opaque_payload) .assert_err("sample extraction"); let wrong_slot_count = SampleExtraction { source_slot_count: params.polynomial_degree.saturating_sub(1), ..sample_extraction }; validate_sample_extract(&params, wrong_slot_count).assert_err("source_slot_count"); let out_of_range_coefficient = SampleExtraction { extracted_coefficient_index: params.polynomial_degree, ..sample_extraction }; validate_sample_extract(&params, out_of_range_coefficient) .assert_err("extracted_coefficient_index"); let wrong_source_components = SampleExtraction { source_ciphertext_component_count: BFV_FULL_BOOTSTRAP_CIPHERTEXT_COMPONENT_COUNT_V1 + 1, ..sample_extraction }; validate_sample_extract(&params, wrong_source_components) .assert_err("source_ciphertext_component_count"); let wrong_output_components = SampleExtraction { output_ciphertext_component_count: BFV_FULL_BOOTSTRAP_CIPHERTEXT_COMPONENT_COUNT_V1 + 1, ..sample_extraction }; validate_sample_extract(&params, wrong_output_components) .assert_err("output_ciphertext_component_count"); });
bfv_logical_case!(#[test] sync full_bootstrap_evaluator_artifacts_reject_noncanonical_payload_framing, "full_bootstrap_evaluator_artifacts_reject_noncanonical_payload_framing", 107, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5c4df0d54edbdff6f6766803f7c6a40b862190759da5a8e73465cc5859b0ca97", "cf734d6943c7b4467a80774c649ffcafb91008c866a58ccc3023301a23095d9d", 5 => { let params = ram_lfe_bfv_parameters_v1(); let transform = sample_identity_transform(&params); let compressed_transform = norito::to_compressed_bytes(&transform, Some(norito::CompressionConfig::default())) .unwrap(); assert_ne!(compressed_transform, norito::to_bytes(&transform).unwrap()); let _: LinearTransform = norito::decode_from_bytes(&compressed_transform).unwrap(); let compressed_transform_artifact = sample_artifact_payload( &params, ArtifactRole::CoefficientToSlotKey, &compressed_transform, ); let compressed_transform_material = CircuitMaterial { coefficient_to_slot_key_digest: Hash::new(&compressed_transform_artifact), ..sample_bootstrap_material(&params) }; decode_linear_transform_artifact( &params, &compressed_transform_material, ArtifactRole::CoefficientToSlotKey, &compressed_transform_artifact, ) .assert_err("canonical v1 bytes"); let accumulator = sample_accumulator(&params); let compressed_accumulator = norito::to_compressed_bytes(&accumulator, Some(norito::CompressionConfig::default())) .unwrap(); assert_ne!( compressed_accumulator, norito::to_bytes(&accumulator).unwrap() ); let _: BfvFullBootstrapAccumulatorV1 = norito::decode_from_bytes(&compressed_accumulator).unwrap(); let compressed_accumulator_artifact = sample_artifact_payload(&params, ArtifactRole::Accumulator, &compressed_accumulator); let compressed_accumulator_material = CircuitMaterial { accumulator_digest: Hash::new(&compressed_accumulator_artifact), ..sample_bootstrap_material(&params) }; decode_accumulator_artifact( &params, &compressed_accumulator_material, &compressed_accumulator_artifact, ) .assert_err("canonical v1 bytes"); let accumulator_artifact = sample_accumulator_artifact(&params); let accumulator_digest = Hash::new(&accumulator_artifact); let blind_rotation_key = blind_rotation_key_for_packed_left_rotation(&params, accumulator_digest, 1).unwrap(); let compressed_rotation_payload = norito::to_compressed_bytes( &blind_rotation_key, Some(norito::CompressionConfig::default()), ) .unwrap(); assert_ne!( compressed_rotation_payload, norito::to_bytes(&blind_rotation_key).unwrap() ); let _: BootstrapBlindRotationKey = norito::decode_from_bytes(&compressed_rotation_payload).unwrap(); let compressed_blind_rotation_artifact = sample_artifact_payload( &params, ArtifactRole::BlindRotationKey, &compressed_rotation_payload, ); let compressed_blind_rotation_material = CircuitMaterial { blind_rotation_key_digest: Hash::new(&compressed_blind_rotation_artifact), accumulator_digest, ..sample_bootstrap_material(&params) }; decode_blind_rotation_artifact( &params, &compressed_blind_rotation_material, &compressed_blind_rotation_artifact, ) .assert_err("canonical v1 bytes"); let sample_extraction = sample_extraction(&params); let compressed_extraction_payload = norito::to_compressed_bytes( &sample_extraction, Some(norito::CompressionConfig::default()), ) .unwrap(); assert_ne!( compressed_extraction_payload, norito::to_bytes(&sample_extraction).unwrap() ); let _: SampleExtraction = norito::decode_from_bytes(&compressed_extraction_payload).unwrap(); let compressed_sample_extraction_artifact = sample_artifact_payload( &params, ArtifactRole::SampleExtractionKey, &compressed_extraction_payload, ); let compressed_sample_extraction_material = CircuitMaterial { sample_extraction_key_digest: Hash::new(&compressed_sample_extraction_artifact), ..sample_bootstrap_material(&params) }; decode_sample_extract_artifact( &params, &compressed_sample_extraction_material, &compressed_sample_extraction_artifact, ) .assert_err("canonical v1 bytes"); let (secret_key, _public_key, _relinearization_key) = keygen_from_seed(&params, b"bfv-full-bootstrap-canonical-switch-keygen").unwrap(); let switch_key = sample_extract_switch_key_from_seed( &params, &secret_key, sample_extraction, b"bfv-full-bootstrap-canonical-switch-key", ) .unwrap(); let compressed_switch_key_payload = norito::to_compressed_bytes(&switch_key, Some(norito::CompressionConfig::default())) .unwrap(); assert_ne!( compressed_switch_key_payload, norito::to_bytes(&switch_key).unwrap() ); let _: ExtractionSwitchKey = norito::decode_from_bytes(&compressed_switch_key_payload).unwrap(); let compressed_switch_key_artifact = sample_artifact_payload( &params, ArtifactRole::SampleExtractionKey, &compressed_switch_key_payload, ); let compressed_switch_key_material = CircuitMaterial { sample_extraction_key_digest: Hash::new(&compressed_switch_key_artifact), ..sample_bootstrap_material(&params) }; assert_call_errors_contain!( "canonical v1 bytes"; ( &params, &compressed_switch_key_material, &compressed_switch_key_artifact, ); decode_sample_extract_switch_key_artifact, decode_sample_extract_artifact, ); let split_placeholder_payload = b"t\xffo\xffd\xffo pending BFV full-bootstrap evaluator artifact payload".to_vec(); let binary_split_transform_artifact = unchecked_artifact_payload( &params, ArtifactRole::CoefficientToSlotKey, &split_placeholder_payload, ); let binary_split_transform_material = CircuitMaterial { coefficient_to_slot_key_digest: Hash::new(&binary_split_transform_artifact), ..sample_bootstrap_material(&params) }; decode_linear_transform_artifact( &params, &binary_split_transform_material, ArtifactRole::CoefficientToSlotKey, &binary_split_transform_artifact, ) .assert_err("placeholder text"); let binary_split_accumulator_artifact = unchecked_artifact_payload( &params, ArtifactRole::Accumulator, &split_placeholder_payload, ); let binary_split_accumulator_material = CircuitMaterial { accumulator_digest: Hash::new(&binary_split_accumulator_artifact), ..sample_bootstrap_material(&params) }; decode_accumulator_artifact( &params, &binary_split_accumulator_material, &binary_split_accumulator_artifact, ) .assert_err("placeholder text"); let binary_split_blind_rotation_artifact = unchecked_artifact_payload( &params, ArtifactRole::BlindRotationKey, &split_placeholder_payload, ); let binary_split_blind_rotation_material = CircuitMaterial { blind_rotation_key_digest: Hash::new(&binary_split_blind_rotation_artifact), ..sample_bootstrap_material(&params) }; decode_blind_rotation_artifact( &params, &binary_split_blind_rotation_material, &binary_split_blind_rotation_artifact, ) .assert_err("placeholder text"); let binary_split_sample_extraction_artifact = unchecked_artifact_payload( &params, ArtifactRole::SampleExtractionKey, &split_placeholder_payload, ); let binary_split_sample_extraction_material = CircuitMaterial { sample_extraction_key_digest: Hash::new(&binary_split_sample_extraction_artifact), ..sample_bootstrap_material(&params) }; assert_call_errors_contain!( "placeholder text"; ( &params, &binary_split_sample_extraction_material, &binary_split_sample_extraction_artifact, ); decode_sample_extract_artifact, decode_sample_extract_switch_key_artifact, ); });
bfv_logical_case!(#[test] sync sample_extraction_switch_key_domains_separate_exact_and_bounded_modes, "sample_extraction_switch_key_domains_separate_exact_and_bounded_modes", 108, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "44d0ad4f3898f9e78d48c631666ddc8a135e20ddf3950ec3bcdc2e050cb180c5", "f51afe6945922750366045e0a50002a179767772325dd24a1c18ee3c0358dcfe", 2 => { let params = test_params(2, 4_294_967_295, 5, 8); params.validate().unwrap(); validate_bounded_encryption_capacity(&params).unwrap(); let sample_extraction = sample_extraction(&params); let (secret_key, _public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-sample-extraction-domain-separation-keygen") .unwrap(); let seed = b"bfv-sample-extraction-domain-separation-switch-key"; let exact_switch_key = sample_extract_switch_key_from_seed(&params, &secret_key, sample_extraction, seed).unwrap(); let bounded_switch_key = sample_extract_bounded_switch_key_from_seed(&params, &secret_key, sample_extraction, seed) .unwrap(); let bounded_switch_key_repeat = sample_extract_bounded_switch_key_from_seed(&params, &secret_key, sample_extraction, seed) .unwrap(); assert_eq!(bounded_switch_key_repeat, bounded_switch_key); assert_ne!( exact_switch_key.coefficient_entries[0].entries[0].a, bounded_switch_key.coefficient_entries[0].entries[0].a ); validate_sample_extract_switch_key_secret_consistency(&params, &secret_key, &exact_switch_key) .unwrap(); validate_sample_extract_switch_key_bounded_secret_consistency( &params, &secret_key, &bounded_switch_key, ) .unwrap(); });
type RawSampleExtractor =
    fn(&BfvParameters, &BfvCiphertext, SampleExtraction) -> Result<RawExtractedSample, BfvError>;
type RawSampleBounder = fn(&BfvParameters, SampleExtraction, u128) -> Result<u128, BfvError>;
type RawSampleRepacker = fn(&BfvParameters, &RawExtractedSample) -> Result<BfvCiphertext, BfvError>;
type RawSampleRepackBounder =
    fn(&BfvParameters, &RawExtractedSample, u128) -> Result<u128, BfvError>;
type SampleSwitchKeyGenerator = fn(
    &BfvParameters,
    &BfvSecretKey,
    SampleExtraction,
    &[u8],
) -> Result<ExtractionSwitchKey, BfvError>;
type SampleSwitchKeyValidator =
    fn(&BfvParameters, &BfvSecretKey, &ExtractionSwitchKey) -> Result<(), BfvError>;
type SampleSwitchExecutor = fn(
    &BfvParameters,
    &ExtractionSwitchKey,
    &RawExtractedSample,
) -> Result<BfvCiphertext, BfvError>;
type SampleSwitchBounder = fn(&BfvParameters, &ExtractionSwitchKey, u128) -> Result<u128, BfvError>;
#[derive(Clone, Copy)]
struct RawSampleConfig {
    mode: DeterministicBfvMode,
    keygen_seed: &'static [u8],
    ciphertext_seed: &'static [u8],
    switch_key_seed: &'static [u8],
    wrong_keygen_seed: &'static [u8],
    wrong_switch_key_seed: &'static [u8],
    wrong_switch_key_error: &'static str,
    extract: RawSampleExtractor,
    sample_bound: RawSampleBounder,
    repack: RawSampleRepacker,
    repack_bound: RawSampleRepackBounder,
    switch_key_from_seed: SampleSwitchKeyGenerator,
    validate_switch_key: SampleSwitchKeyValidator,
    apply_switch_key: SampleSwitchExecutor,
    switch_bound: SampleSwitchBounder,
}
bfv_logical_case!(#[test] sync full_bootstrap_raw_sample_extraction_matches_source_decrypt_coefficient, "full_bootstrap_raw_sample_extraction_matches_source_decrypt_coefficient", 109, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "dd4431103d94b970060b0045ea19cfa17bc9fb884d09c6db1539d71234b9322b", "8cda632f88b9de9b62dd51e06b9be3f58fcf3331e0c310238fdd4f088876b863", 17 => { let params = ram_lfe_bfv_parameters_v1(); let coefficient_index = (params.polynomial_degree / 3).max(1); let sample_extraction = SampleExtraction { extracted_coefficient_index: coefficient_index, ..sample_extraction(&params) }; let plaintext = (0..params.degree()) .map(|index| u64::try_from((index * 7 + 11) % 251).unwrap() % params.plaintext_modulus) .collect::<Vec<_>>(); let configs = [ RawSampleConfig { mode: DeterministicBfvMode::Exact, keygen_seed: b"bfv-full-bootstrap-raw-extract-keygen", ciphertext_seed: b"bfv-full-bootstrap-raw-extract-input", switch_key_seed: b"bfv-full-bootstrap-switch-key", wrong_keygen_seed: b"bfv-full-bootstrap-wrong-switch-keygen", wrong_switch_key_seed: b"bfv-full-bootstrap-wrong-switch-key-material", wrong_switch_key_error: "residual", extract: apply_bfv_full_bootstrap_sample_extraction_raw_lwe_v1, sample_bound: bfv_full_bootstrap_raw_sample_extraction_output_residual_multiple_bound_v1, repack: repack_bfv_full_bootstrap_raw_sample_as_coefficient_zero_ciphertext_v1, repack_bound: bfv_full_bootstrap_raw_sample_coefficient_zero_repack_output_residual_multiple_bound_v1, switch_key_from_seed: sample_extract_switch_key_from_seed, validate_switch_key: validate_sample_extract_switch_key_secret_consistency, apply_switch_key: apply_sample_extract_switch_key_registered_rns_exact, switch_bound: bfv_full_bootstrap_sample_extraction_switch_key_output_residual_multiple_bound_v1, }, RawSampleConfig { mode: DeterministicBfvMode::Bounded, keygen_seed: b"bfv-full-bootstrap-bounded-raw-extract-keygen", ciphertext_seed: b"bfv-full-bootstrap-bounded-raw-extract-input", switch_key_seed: b"bfv-full-bootstrap-bounded-switch-key", wrong_keygen_seed: b"bfv-full-bootstrap-wrong-bounded-switch-keygen", wrong_switch_key_seed: b"bfv-full-bootstrap-wrong-bounded-switch-key-material", wrong_switch_key_error: "centered noise", extract: apply_sample_extract_bounded_raw_lwe, sample_bound: bfv_full_bootstrap_raw_sample_extraction_bounded_noise_output_bound_v1, repack: repack_bfv_full_bootstrap_raw_sample_as_bounded_noise_coefficient_zero_ciphertext_v1, repack_bound: raw_sample_coefficient_zero_repack_bounded_output_bound, switch_key_from_seed: sample_extract_bounded_switch_key_from_seed, validate_switch_key: validate_sample_extract_switch_key_bounded_secret_consistency, apply_switch_key: apply_sample_extract_bounded_switch_key_registered_rns_exact, switch_bound: sample_extract_switch_key_bounded_output_bound, }, ]; for config in configs { let (secret_key, public_key) = config .mode .keypair_from_seed(&params, config.keygen_seed) .unwrap(); let ciphertext = config .mode .encrypt_from_seed(&params, &public_key, &plaintext, config.ciphertext_seed) .unwrap(); let sample = (config.extract)(&params, &ciphertext, sample_extraction).unwrap(); validate_raw_extracted_sample(&params, &sample).unwrap(); let index = usize::from(coefficient_index); assert_eq!(sample.constant_term, ciphertext.c0[index]); assert_eq!(sample.secret_coefficients[0], ciphertext.c1[index]); assert_eq!( sample.secret_coefficients[index + 1], sub_mod_u64( 0, ciphertext.c1[params.degree() - 1], params.ciphertext_modulus ) ); let source_scaled = prefix_scaled_coefficients(config.mode, &params, &secret_key, &ciphertext).unwrap(); let sample_scaled = decrypt_bfv_full_bootstrap_raw_extracted_sample_scaled_v1( &params, &secret_key, &sample, ) .unwrap(); assert_eq!(sample_scaled, source_scaled[index]); let source_profile = prefix_ciphertext_diagnostic(config.mode, &params, &secret_key, &ciphertext, None) .unwrap(); let sample_profile = prefix_raw_sample_diagnostic(config.mode, &params, &secret_key, &sample).unwrap(); assert_eq!( sample_profile.plaintext, vec![source_profile.plaintext[index]] ); assert_eq!(sample_profile.error, vec![source_profile.error[index]]); let input_bound = config.mode.fresh_bound(&params).unwrap(); let sample_bound = (config.sample_bound)(&params, sample_extraction, input_bound).unwrap(); assert_eq!(sample_bound, input_bound); assert!( sample_profile.max_abs_error <= sample_bound, "raw {} sample error {} must fit propagated bound {sample_bound}", config.mode.label(), sample_profile.max_abs_error, ); let repacked = (config.repack)(&params, &sample).unwrap(); let repacked_scaled = prefix_scaled_coefficients(config.mode, &params, &secret_key, &repacked).unwrap(); assert_eq!(repacked_scaled[0], sample_scaled); let repacked_profile = prefix_ciphertext_diagnostic(config.mode, &params, &secret_key, &repacked, None) .unwrap(); assert_eq!(repacked_profile.plaintext[0], sample_profile.plaintext[0]); assert_eq!(repacked_profile.error[0], sample_profile.error[0]); let repacked_bound = (config.repack_bound)(&params, &sample, sample_bound).unwrap(); assert_eq!(repacked_bound, sample_bound); assert!(repacked_profile.max_abs_error >= repacked_profile.error[0].unsigned_abs()); assert!( sample_profile.max_abs_error <= repacked_bound, "{} coefficient-zero repack error {} must fit propagated bound {repacked_bound}", config.mode.label(), sample_profile.max_abs_error, ); let switch_key = (config.switch_key_from_seed)( &params, &secret_key, sample_extraction, config.switch_key_seed, ) .unwrap(); (config.validate_switch_key)(&params, &secret_key, &switch_key).unwrap(); let (wrong_secret_key, _) = config .mode .keypair_from_seed(&params, config.wrong_keygen_seed) .unwrap(); assert_ne!(wrong_secret_key, secret_key); let wrong_switch_key = (config.switch_key_from_seed)( &params, &wrong_secret_key, sample_extraction, config.wrong_switch_key_seed, ) .unwrap(); (config.validate_switch_key)(&params, &secret_key, &wrong_switch_key) .assert_err(config.wrong_switch_key_error); let switched = (config.apply_switch_key)(&params, &switch_key, &sample).unwrap(); let switched_bound = (config.switch_bound)(&params, &switch_key, sample_bound).unwrap(); let switched_profile = prefix_ciphertext_diagnostic( config.mode, &params, &secret_key, &switched, Some(( switched_bound, "full-bootstrap sample-extraction switch output", )), ) .unwrap(); assert_eq!(switched_profile.plaintext[0], sample_profile.plaintext[0]); assert!( switched_profile.plaintext[1..] .iter() .all(|&coefficient| coefficient == 0) ); let mismatched_sample = RawExtractedSample { source_coefficient_index: coefficient_index.saturating_sub(1), secret_coefficients: vec![0; params.degree()], ..sample.clone() }; (config.apply_switch_key)(&params, &switch_key, &mismatched_sample) .assert_err("does not match raw sample"); if matches!(config.mode, DeterministicBfvMode::Exact) { let wrong_index = RawExtractedSample { source_coefficient_index: params.polynomial_degree, ..sample.clone() }; validate_raw_extracted_sample(&params, &wrong_index) .assert_err("source_coefficient_index"); let wrong_coefficients = RawExtractedSample { secret_coefficients: Vec::new(), ..sample.clone() }; assert_errors_contain!( "secret_coefficients"; validate_raw_extracted_sample(&params, &wrong_coefficients), (config.repack)(&params, &wrong_coefficients), ); let all_zero_sample = test_raw_sample(coefficient_index, 0, zero_poly(&params)); assert_errors_contain!( "all zero"; validate_raw_extracted_sample(&params, &all_zero_sample), (config.repack)(&params, &all_zero_sample), ); let mut wrong_entry_index = switch_key; wrong_entry_index.coefficient_entries[0].secret_coefficient_index = 1; validate_sample_extract_switch_key(&params, &wrong_entry_index) .assert_err("secret_coefficient_index"); } } });
type BootstrapArtifactsBuilder = fn(&BfvParameters, &BfvSecretKey) -> ArtifactBundle;
type BootstrapBlindRotator = fn(
    &BfvParameters,
    &[BfvGaloisKey],
    &BfvCiphertext,
    &BfvFullBootstrapBlindRotationKeyV1,
) -> Result<BfvCiphertext, BfvError>;
type BootstrapOutputBounder = fn(
    &BfvParameters,
    &BfvBootstrapKey,
    &ArtifactBundle,
    &[BfvGaloisKey],
    u128,
) -> Result<u128, BfvError>;
#[derive(Clone, Copy)]
struct ExecutionPrefixConfig {
    mode: DeterministicBfvMode,
    labels: AuditedBootstrapRuntimeLabels,
    keygen_seed: &'static [u8],
    bootstrap_key_id: &'static str,
    ciphertext_seed: &'static [u8],
    galois_seed: &'static [u8],
    context: &'static str,
    artifacts_for_secret: BootstrapArtifactsBuilder,
    galois_key_from_seed: BootstrapGaloisKeyGenerator,
    prefix_trace: BootstrapPrefixTracer,
    prefix_output_bounds: BootstrapPrefixBounder,
    blind_rotate: BootstrapBlindRotator,
    execute: BootstrapExecutor,
    output_bound: BootstrapOutputBounder,
    audited_execute: AuditedBootstrapExecutor,
    audited_output_bound: AuditedBootstrapBounder,
}
struct ExecutionPrefixCase<'a> {
    config: ExecutionPrefixConfig,
    params: &'a BfvParameters,
    secret_key: &'a BfvSecretKey,
    bootstrap_key: &'a BfvBootstrapKey,
    artifacts: &'a ArtifactBundle,
    blind_rotation: &'a BfvFullBootstrapBlindRotationKeyV1,
    galois_keys: &'a [BfvGaloisKey],
    ciphertext: &'a BfvCiphertext,
    slots: &'a [u64],
    input_bound: u128,
}
struct PrefixDiagnostic {
    plaintext: Vec<u64>,
    error: Vec<i128>,
    max_abs_error: u128,
}
fn prefix_ciphertext_diagnostic(
    mode: DeterministicBfvMode,
    params: &BfvParameters,
    secret_key: &BfvSecretKey,
    ciphertext: &BfvCiphertext,
    bounded_by: Option<(u128, &str)>,
) -> Result<PrefixDiagnostic, BfvError> {
    match mode {
        DeterministicBfvMode::Exact => {
            let profile = match bounded_by {
                Some((bound, context)) => {
                    validate_exact_ciphertext(params, secret_key, ciphertext, bound, context)?
                }
                None => decrypt_with_exact_residual_profile(params, secret_key, ciphertext)?,
            };
            Ok(PrefixDiagnostic {
                plaintext: profile.plaintext,
                error: profile.residual_multiples,
                max_abs_error: profile.max_abs_residual_multiple,
            })
        }
        DeterministicBfvMode::Bounded => {
            let profile = match bounded_by {
                Some((bound, context)) => validate_ciphertext_bounded_noise(
                    params, secret_key, ciphertext, bound, context,
                )?,
                None => decrypt_with_bounded_noise_profile(params, secret_key, ciphertext)?,
            };
            Ok(PrefixDiagnostic {
                plaintext: profile.plaintext,
                error: profile.noise,
                max_abs_error: profile.max_abs_noise,
            })
        }
    }
}
fn prefix_raw_sample_diagnostic(
    mode: DeterministicBfvMode,
    params: &BfvParameters,
    secret_key: &BfvSecretKey,
    sample: &RawExtractedSample,
) -> Result<PrefixDiagnostic, BfvError> {
    match mode {
        DeterministicBfvMode::Exact => {
            let profile =
                decrypt_bfv_full_bootstrap_raw_extracted_sample_with_exact_residual_profile_v1(
                    params, secret_key, sample,
                )?;
            Ok(PrefixDiagnostic {
                plaintext: profile.plaintext,
                error: profile.residual_multiples,
                max_abs_error: profile.max_abs_residual_multiple,
            })
        }
        DeterministicBfvMode::Bounded => {
            let profile =
                decrypt_bfv_full_bootstrap_raw_extracted_sample_with_bounded_noise_profile_v1(
                    params, secret_key, sample,
                )?;
            Ok(PrefixDiagnostic {
                plaintext: profile.plaintext,
                error: profile.noise,
                max_abs_error: profile.max_abs_noise,
            })
        }
    }
}
fn prefix_scaled_coefficients(
    mode: DeterministicBfvMode,
    params: &BfvParameters,
    secret_key: &BfvSecretKey,
    ciphertext: &BfvCiphertext,
) -> Result<Vec<u64>, BfvError> {
    match mode {
        DeterministicBfvMode::Exact => decrypt_scaled_coefficients(params, secret_key, ciphertext),
        DeterministicBfvMode::Bounded => {
            decrypt_bounded_noise_scaled_coefficients(params, secret_key, ciphertext)
        }
    }
}
#[track_caller]
fn assert_execution_prefix_case(case: ExecutionPrefixCase<'_>) -> (BfvCiphertext, u128) {
    let config = case.config;
    let trace = (config.prefix_trace)(
        case.params,
        case.bootstrap_key,
        case.artifacts,
        case.galois_keys,
        case.ciphertext,
    )
    .unwrap();
    assert_eq!(&trace.coefficient_to_slot_output, case.ciphertext);
    let prefix_bounds = (config.prefix_output_bounds)(
        case.params,
        case.bootstrap_key,
        case.artifacts,
        case.galois_keys,
        case.input_bound,
    )
    .unwrap();
    validate_bfv_full_bootstrap_execution_prefix_trace_bounds_v1(
        case.params,
        match config.mode {
            DeterministicBfvMode::Exact => ExecutionBoundMode::ExactResidualMultiple,
            DeterministicBfvMode::Bounded => ExecutionBoundMode::BoundedNoise,
        },
        &prefix_bounds,
    )
    .unwrap();
    prefix_ciphertext_diagnostic(
        config.mode,
        case.params,
        case.secret_key,
        &trace.coefficient_to_slot_output,
        Some((
            prefix_bounds.coefficient_to_slot,
            "full-bootstrap prefix coefficient-to-slot output",
        )),
    )
    .unwrap();
    let baseline_blind_rotation = (config.blind_rotate)(
        case.params,
        case.galois_keys,
        case.ciphertext,
        case.blind_rotation,
    )
    .unwrap();
    assert_eq!(trace.blind_rotation_output, baseline_blind_rotation);
    let blind_rotation_profile = prefix_ciphertext_diagnostic(
        config.mode,
        case.params,
        case.secret_key,
        &trace.blind_rotation_output,
        Some((
            prefix_bounds.blind_rotation,
            "full-bootstrap prefix blind-rotation output",
        )),
    )
    .unwrap();
    let sample_scaled = decrypt_bfv_full_bootstrap_raw_extracted_sample_scaled_v1(
        case.params,
        case.secret_key,
        &trace.raw_extracted_sample,
    )
    .unwrap();
    let blind_rotation_scaled = prefix_scaled_coefficients(
        config.mode,
        case.params,
        case.secret_key,
        &trace.blind_rotation_output,
    )
    .unwrap();
    let sample_profile = prefix_raw_sample_diagnostic(
        config.mode,
        case.params,
        case.secret_key,
        &trace.raw_extracted_sample,
    )
    .unwrap();
    let sample_index = usize::from(trace.raw_extracted_sample.source_coefficient_index);
    assert_eq!(sample_scaled, blind_rotation_scaled[sample_index]);
    assert_eq!(
        sample_profile.plaintext,
        vec![blind_rotation_profile.plaintext[sample_index]],
    );
    let mut expected_rotated_slots = case.slots.to_vec();
    expected_rotated_slots
        .rotate_left(usize::try_from(case.blind_rotation.rotation_steps).unwrap());
    let expected_rotated_plaintext =
        encode_packed_plaintext_slots(case.params, &expected_rotated_slots).unwrap();
    assert_eq!(
        sample_profile.plaintext[0],
        expected_rotated_plaintext[sample_index]
    );
    assert!(
        sample_profile.max_abs_error <= prefix_bounds.raw_extracted_sample,
        "{} raw-sample error {} must fit propagated bound {}",
        config.context,
        sample_profile.max_abs_error,
        prefix_bounds.raw_extracted_sample,
    );
    let repack_scaled = prefix_scaled_coefficients(
        config.mode,
        case.params,
        case.secret_key,
        &trace.coefficient_zero_repack_output,
    )
    .unwrap();
    assert_eq!(repack_scaled[0], sample_scaled);
    let repack_profile = prefix_ciphertext_diagnostic(
        config.mode,
        case.params,
        case.secret_key,
        &trace.coefficient_zero_repack_output,
        None,
    )
    .unwrap();
    assert_eq!(repack_profile.plaintext[0], sample_profile.plaintext[0]);
    assert_eq!(repack_profile.error[0], sample_profile.error[0]);
    assert!(
        sample_profile.max_abs_error <= prefix_bounds.coefficient_zero_repack,
        "{} coefficient-zero repack error {} must fit propagated bound {}",
        config.context,
        sample_profile.max_abs_error,
        prefix_bounds.coefficient_zero_repack,
    );
    assert_eq!(
        trace.diagnostic_slot_to_coefficient_output,
        trace.coefficient_zero_repack_output
    );
    let sample_switch_profile = prefix_ciphertext_diagnostic(
        config.mode,
        case.params,
        case.secret_key,
        &trace.sample_switch_output,
        Some((
            prefix_bounds.sample_switch,
            "full-bootstrap prefix sample-switch output",
        )),
    )
    .unwrap();
    assert_eq!(
        sample_switch_profile.plaintext[0],
        sample_profile.plaintext[0]
    );
    assert!(
        sample_switch_profile.plaintext[1..]
            .iter()
            .all(|&coefficient| coefficient == 0)
    );
    assert_eq!(trace.slot_to_coefficient_output, trace.sample_switch_output);
    prefix_ciphertext_diagnostic(
        config.mode,
        case.params,
        case.secret_key,
        &trace.slot_to_coefficient_output,
        Some((
            prefix_bounds.slot_to_coefficient,
            "full-bootstrap slot-to-coefficient output",
        )),
    )
    .unwrap();
    let final_output = (config.execute)(
        case.params,
        case.bootstrap_key,
        case.artifacts,
        case.galois_keys,
        case.ciphertext,
    )
    .unwrap();
    assert_eq!(final_output, trace.slot_to_coefficient_output);
    let mut expected_final_plaintext = vec![0; case.params.degree()];
    expected_final_plaintext[0] = expected_rotated_plaintext[sample_index];
    assert_eq!(
        config
            .mode
            .decrypt(case.params, case.secret_key, &final_output)
            .unwrap(),
        expected_final_plaintext
    );
    let final_bound = (config.output_bound)(
        case.params,
        case.bootstrap_key,
        case.artifacts,
        case.galois_keys,
        case.input_bound,
    )
    .unwrap();
    assert_eq!(final_bound, prefix_bounds.slot_to_coefficient);
    (final_output, final_bound)
}
bfv_logical_case!(#[test] sync full_bootstrap_execution_prefix_trace_consumes_governed_artifacts, "full_bootstrap_execution_prefix_trace_consumes_governed_artifacts", 110, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ece1e202e77ac3c0d6ef93edb496087c3b397963b9789ca877b25191dc1b70e0", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let slots = (0..params.degree()) .map(|slot| u64::try_from((slot * 9 + 5) % 257).unwrap()) .collect::<Vec<_>>(); let packed_plaintext = encode_packed_plaintext_slots(&params, &slots).unwrap(); let reviewer_key_pair = crate::KeyPair::try_from_seed(vec![0xB7; 32], crate::Algorithm::Ed25519).unwrap(); let configs = [ ExecutionPrefixConfig { mode: DeterministicBfvMode::Exact, labels: EXACT_AUDITED_BOOTSTRAP_RUNTIME_LABELS, keygen_seed: b"bfv-full-bootstrap-prefix-keygen", bootstrap_key_id: "bfv-full-bootstrap-prefix-refresh-key", ciphertext_seed: b"bfv-full-bootstrap-prefix-input", galois_seed: b"bfv-full-bootstrap-prefix-galois", context: "exact full-bootstrap prefix", artifacts_for_secret: sample_artifacts_for_secret, galois_key_from_seed, prefix_trace: apply_execution_prefix_trace_registered_rns_exact, prefix_output_bounds: bfv_full_bootstrap_execution_prefix_trace_output_residual_multiple_bounds_v1, blind_rotate: apply_blind_rotation_registered_rns_exact, execute: full_bootstrap_ciphertext_with_artifacts_registered_rns_exact_v1, output_bound: bfv_full_bootstrap_with_artifacts_output_residual_multiple_bound_v1, audited_execute: audited_exact_execute, audited_output_bound: audited_exact_output_bound, }, ExecutionPrefixConfig { mode: DeterministicBfvMode::Bounded, labels: BOUNDED_AUDITED_BOOTSTRAP_RUNTIME_LABELS, keygen_seed: b"bfv-full-bootstrap-bounded-prefix-keygen", bootstrap_key_id: "bfv-full-bootstrap-bounded-prefix-refresh-key", ciphertext_seed: b"bfv-full-bootstrap-bounded-prefix-input", galois_seed: b"bfv-full-bootstrap-bounded-prefix-galois", context: "bounded full-bootstrap prefix", artifacts_for_secret: sample_bounded_artifacts_for_secret, galois_key_from_seed: galois_key_bounded_noise_from_seed, prefix_trace: bounded_execution_prefix_trace, prefix_output_bounds: execution_prefix_trace_bounded_output_bounds, blind_rotate: apply_bfv_full_bootstrap_blind_rotation_bounded_noise_registered_rns_basis_extension_exact_v1, execute: full_bootstrap_ciphertext_with_artifacts_bounded_noise_registered_rns_basis_extension_exact_v1, output_bound: bfv_full_bootstrap_with_artifacts_bounded_noise_output_bound_v1, audited_execute: audited_bounded_execute, audited_output_bound: audited_bounded_output_bound, }, ]; for config in configs { let (secret_key, public_key) = config .mode .keypair_from_seed(&params, config.keygen_seed) .unwrap(); let artifacts = (config.artifacts_for_secret)(&params, &secret_key); let material = sample_material_for_artifacts(&params, &artifacts); let blind_rotation = decode_blind_rotation_artifact(&params, &material, &artifacts.blind_rotation_key) .unwrap(); let bootstrap_key = full_bootstrap_key_from_material_v1( &params, &public_key, config.bootstrap_key_id, material.clone(), ) .unwrap(); let ciphertext = config .mode .encrypt_from_seed( &params, &public_key, &packed_plaintext, config.ciphertext_seed, ) .unwrap(); let galois_keys = blind_rotation .steps .iter() .map(|step| { (config.galois_key_from_seed)( &params, &secret_key, step.automorphism_power, config.galois_seed, ) .unwrap() }) .collect::<Vec<_>>(); let input_bound = config.mode.fresh_bound(&params).unwrap(); let (final_output, final_bound) = assert_execution_prefix_case(ExecutionPrefixCase { config, params: &params, secret_key: &secret_key, bootstrap_key: &bootstrap_key, artifacts: &artifacts, blind_rotation: &blind_rotation, galois_keys: &galois_keys, ciphertext: &ciphertext, slots: &slots, input_bound, }); let audit = AuditedBootstrapApi { execute: config.audited_execute, output_bound: config.audited_output_bound, params: &params, reviewer_id: RELEASE_AUDIT_REVIEWER_ID, reviewer_public_key: reviewer_key_pair.public_key(), }; audit.assert_runtime_matrix(AuditedBootstrapRuntimeCase { labels: config.labels, bounded: matches!(config.mode, DeterministicBfvMode::Bounded), material: &material, bootstrap_key: &bootstrap_key, artifacts: &artifacts, galois_keys: &galois_keys, ciphertext: &ciphertext, input_bound, expected_output: &final_output, expected_output_bound: final_bound, reviewer_private_key: reviewer_key_pair.private_key(), secret_key: &secret_key, prefix_trace: config.prefix_trace, prefix_output_bounds: config.prefix_output_bounds, execute_without_audit: config.execute, galois_key_from_seed: config.galois_key_from_seed, }); } });
/// Governed statement inputs shared by full-bootstrap claim-binding tests.
#[derive(Clone, Copy)]
struct ExecutionStatementHarness<'a> {
    params: &'a BfvParameters,
    public_key: &'a BfvPublicKey,
    bootstrap_key: &'a BfvBootstrapKey,
    artifacts: &'a ArtifactBundle,
}
impl<'a> ExecutionStatementHarness<'a> {
    fn new(
        params: &'a BfvParameters,
        public_key: &'a BfvPublicKey,
        bootstrap_key: &'a BfvBootstrapKey,
        artifacts: &'a ArtifactBundle,
    ) -> Self {
        Self {
            params,
            public_key,
            bootstrap_key,
            artifacts,
        }
    }
    fn with_public_key<'b>(
        &'b self,
        public_key: &'b BfvPublicKey,
    ) -> ExecutionStatementHarness<'b> {
        ExecutionStatementHarness {
            public_key,
            ..*self
        }
    }
    fn with_bootstrap_key<'b>(
        &'b self,
        bootstrap_key: &'b BfvBootstrapKey,
    ) -> ExecutionStatementHarness<'b> {
        ExecutionStatementHarness {
            bootstrap_key,
            ..*self
        }
    }
    fn with_bootstrap_key_and_artifacts<'b>(
        &'b self,
        bootstrap_key: &'b BfvBootstrapKey,
        artifacts: &'b ArtifactBundle,
    ) -> ExecutionStatementHarness<'b> {
        ExecutionStatementHarness {
            bootstrap_key,
            artifacts,
            ..*self
        }
    }
    fn digest(&self, claim: &ExecutionClaim) -> Result<Hash, BfvError> {
        execution_statement_digest(
            self.params,
            self.public_key,
            self.bootstrap_key,
            self.artifacts,
            claim,
        )
    }
    #[track_caller]
    fn assert_error(&self, claim: &ExecutionClaim, expected: &str) {
        self.digest(claim).assert_err(expected);
    }
}
/// Governed artifacts shared by execution-witness validation checks.
#[derive(Clone, Copy)]
struct ExecutionProofHarness<'a> {
    params: &'a BfvParameters,
    bootstrap_key: &'a BfvBootstrapKey,
    artifacts: &'a ArtifactBundle,
    galois_keys: &'a [BfvGaloisKey],
}
impl<'a> ExecutionProofHarness<'a> {
    fn new(
        params: &'a BfvParameters,
        bootstrap_key: &'a BfvBootstrapKey,
        artifacts: &'a ArtifactBundle,
        galois_keys: &'a [BfvGaloisKey],
    ) -> Self {
        Self {
            params,
            bootstrap_key,
            artifacts,
            galois_keys,
        }
    }
    fn with_artifacts<'b>(&'b self, artifacts: &'b ArtifactBundle) -> ExecutionProofHarness<'b> {
        ExecutionProofHarness { artifacts, ..*self }
    }
    fn validate_witness(&self, witness: &ExecutionWitness) -> Result<(), BfvError> {
        validate_execution_witness_for_artifacts(
            self.params,
            self.bootstrap_key,
            self.artifacts,
            self.galois_keys,
            witness,
        )
    }
    fn witness_digest(&self, witness: &ExecutionWitness) -> Result<Hash, BfvError> {
        execution_witness_digest_from_material_for_artifacts(
            self.params,
            self.bootstrap_key,
            self.artifacts,
            self.galois_keys,
            witness,
        )
    }
    #[track_caller]
    fn assert_witness_error(&self, witness: &ExecutionWitness, expected: &str) {
        assert_errors_contain!(expected; self.validate_witness(witness), self.witness_digest(witness));
    }
    #[track_caller]
    fn assert_witness_bytes_error(
        &self,
        bytes: &[u8],
        expected: &str,
        check_unbound_decoders: bool,
    ) {
        if check_unbound_decoders {
            assert_call_errors_contain!(
                expected;
                (bytes);
                decode_bfv_full_bootstrap_execution_witness_digest_material_bytes_v1,
                bfv_full_bootstrap_execution_witness_digest_from_material_bytes_v1,
                bfv_full_bootstrap_execution_witness_digest_material_and_digest_from_bytes_v1,
            );
        }
        assert_call_errors_contain!(
            expected;
            (
                self.params,
                self.bootstrap_key,
                self.artifacts,
                self.galois_keys,
                bytes,
            );
            execution_witness_digest_from_material_bytes_for_artifacts,
            execution_witness_and_digest_from_bytes_for_artifacts,
            validate_execution_witness_bytes_for_artifacts,
        );
    }
}
bfv_logical_case!(#[test] sync full_bootstrap_execution_witness_digest_binds_governed_trace, "full_bootstrap_execution_witness_digest_binds_governed_trace", 111, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "6bd27de2e4dcad12677c951ddedc6e866747fe19f357df7cbccfbebee103a9d3", "04023d5a9f333cb31d8f24345f932e8f47c8e8a1e38192fdb381af6e4e29de9a", 24 => { use super::{ bfv_full_bootstrap_execution_witness_digest_material_v1 as build_witness_material, bfv_full_bootstrap_execution_witness_digest_v1 as witness_digest_for_claim, bfv_full_bootstrap_galois_key_set_digest_v1 as galois_key_set_digest, validate_bfv_full_bootstrap_execution_witness_digest_material_v1 as validate_witness_material, }; let params = ram_lfe_bfv_parameters_v1(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-full-bootstrap-witness-keygen").unwrap(); let artifacts = sample_artifacts_for_secret(&params, &secret_key); let material = sample_material_for_artifacts(&params, &artifacts); let blind_rotation = decode_blind_rotation_artifact(&params, &material, &artifacts.blind_rotation_key).unwrap(); let bootstrap_key = full_bootstrap_key_from_material_v1( &params, &public_key, "bfv-full-bootstrap-witness-refresh-key", material.clone(), ) .unwrap(); let plaintext = encode_packed_plaintext_slots( &params, &(0..params.degree()) .map(|slot| u64::try_from((slot * 13 + 11) % 257).unwrap()) .collect::<Vec<_>>(), ) .unwrap(); let input = encrypt_from_seed( &params, &public_key, &plaintext, b"bfv-full-bootstrap-witness-input", ) .unwrap(); let galois_keys = blind_rotation .steps .iter() .map(|step| { galois_key_from_seed( &params, &secret_key, step.automorphism_power, b"bfv-full-bootstrap-witness-galois", ) .unwrap() }) .collect::<Vec<_>>(); let execution = ExecutionProofHarness::new(&params, &bootstrap_key, &artifacts, &galois_keys); let output = full_bootstrap_ciphertext_with_artifacts_registered_rns_exact_v1( &params, &bootstrap_key, &artifacts, &galois_keys, &input, ) .unwrap(); let input_bound = exact_fresh_bound(&params).unwrap(); let output_bound = bfv_full_bootstrap_with_artifacts_output_residual_multiple_bound_v1( &params, &bootstrap_key, &artifacts, &galois_keys, input_bound, ) .unwrap(); let claim = bfv_full_bootstrap_execution_proof_claim_with_witness_digest_v1( &params, &bootstrap_key, &artifacts, &galois_keys, 0, input.clone(), output.clone(), ExecutionBoundMode::ExactResidualMultiple, input_bound, output_bound, ) .unwrap(); let witness = build_witness_material(&params, &bootstrap_key, &artifacts, &galois_keys, &claim).unwrap(); validate_witness_material(&witness).unwrap(); execution.validate_witness(&witness).unwrap(); assert_eq!( witness.version, BFV_FULL_BOOTSTRAP_EXECUTION_WITNESS_DIGEST_MATERIAL_VERSION_V1 ); assert_eq!( witness.field_count, BFV_FULL_BOOTSTRAP_EXECUTION_WITNESS_DIGEST_MATERIAL_FIELD_COUNT_V1 ); assert_eq!(witness.params, params); assert_eq!(witness.bootstrap_key, bootstrap_key); assert_eq!(witness.input_ciphertext, input); assert_eq!(witness.output_ciphertext, output); assert_eq!(witness.input_bound, input_bound); assert_eq!(witness.output_bound, output_bound); assert_eq!(witness.trace.slot_to_coefficient_output, output); assert_eq!(witness.trace_bounds.slot_to_coefficient, output_bound); assert_eq!( witness.full_bootstrap_material_digest, circuit_material_digest(&params, &material).unwrap() ); assert_eq!( witness.artifact_bundle_digest, artifact_bundle_digest_from_material(&params, &material).unwrap() ); assert_eq!( witness.galois_key_set_digest, galois_key_set_digest(&params, &galois_keys).unwrap() ); assert_eq!(witness.galois_key_set_digest, claim.galois_key_set_digest); let witness_bytes = norito::to_bytes(&witness).unwrap(); assert_eq!( claim.execution_witness_digest, hash_pair( BFV_FULL_BOOTSTRAP_EXECUTION_WITNESS_DIGEST_DOMAIN, &witness_bytes, ) ); assert_eq!( claim.execution_witness_digest, derive_execution_witness_digest(&witness).unwrap() ); assert_eq!( claim.execution_witness_digest, witness_digest_for_claim(&params, &bootstrap_key, &artifacts, &galois_keys, &claim) .unwrap() ); assert_eq!( claim.execution_witness_digest, execution.witness_digest(&witness).unwrap() ); assert_eq!( decode_bfv_full_bootstrap_execution_witness_digest_material_bytes_v1(&witness_bytes) .unwrap(), witness ); assert_eq!( execution_witness_digest_from_material_bytes_for_artifacts( &params, &bootstrap_key, &artifacts, &galois_keys, &witness_bytes, ) .unwrap(), claim.execution_witness_digest ); let compressed_witness = norito::to_compressed_bytes(&witness, Some(norito::CompressionConfig::default())).unwrap(); assert_ne!(compressed_witness, witness_bytes); assert_eq!( norito::decode_from_bytes::<ExecutionWitness>(&compressed_witness).unwrap(), witness ); execution.assert_witness_bytes_error(&compressed_witness, "canonical v1 bytes", true); let mut reordered_galois_keys = galois_keys.clone(); reordered_galois_keys.reverse(); assert_eq!( galois_key_set_digest(&params, &reordered_galois_keys).unwrap(), witness.galois_key_set_digest ); let reordered_witness = build_witness_material( &params, &bootstrap_key, &artifacts, &reordered_galois_keys, &claim, ) .unwrap(); assert_eq!( execution_witness_digest_from_material_for_artifacts( &params, &bootstrap_key, &artifacts, &reordered_galois_keys, &reordered_witness, ) .unwrap(), claim.execution_witness_digest ); let all_zero_ciphertext = zero_ciphertext(&params); let all_zero_claim = ExecutionClaim { input_ciphertext: all_zero_ciphertext, ..claim.clone() }; build_witness_material( &params, &bootstrap_key, &artifacts, &galois_keys, &all_zero_claim, ) .assert_err("all-zero ciphertext"); let mut stale_artifact_digest = witness.clone(); stale_artifact_digest.artifact_bundle_digest = Hash::new(b"stale witness artifact digest"); execution.assert_witness_error(&stale_artifact_digest, "artifact bundle digest mismatch"); let mut stale_galois_digest = witness.clone(); stale_galois_digest.galois_key_set_digest = Hash::new(b"stale witness Galois digest"); execution.assert_witness_error(&stale_galois_digest, "Galois key-set digest mismatch"); let mut stale_trace = witness.clone(); stale_trace.trace.coefficient_to_slot_output.c0[0] = add_mod_u64( stale_trace.trace.coefficient_to_slot_output.c0[0], 1, params.ciphertext_modulus, ); execution.assert_witness_error(&stale_trace, "execution prefix trace"); let mut stale_artifacts = artifacts.clone(); stale_artifacts.accumulator[0] ^= 1; execution .with_artifacts(&stale_artifacts) .assert_witness_error(&witness, "artifact"); });
bfv_logical_case!(#[test] sync full_bootstrap_execution_proof_statement_binds_claim_and_artifacts, "full_bootstrap_execution_proof_statement_binds_claim_and_artifacts", 112, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2bb2b7bfc00ae9ee100d27e34d6d1c8cc8837e84359356894de4c7e0b2a07602", "93660addbfe120607aac337327439d241beca221d0603c3ec0a4ffcc086a744c", 9 => { let params = ram_lfe_bfv_parameters_v1(); let (_secret_key, public_key, _relinearization_key) = keygen_from_seed(&params, b"bfv-full-bootstrap-execution-proof-keygen").unwrap(); let material = sample_bootstrap_material(&params); let artifacts = sample_bootstrap_artifacts(&params); let bootstrap_key = full_bootstrap_key_from_material_v1( &params, &public_key, "full-bootstrap-execution-proof-key", material.clone(), ) .unwrap(); let input = encrypt_from_seed( &params, &public_key, &[7], b"bfv-full-bootstrap-execution-proof-input", ) .unwrap(); let output = encrypt_from_seed( &params, &public_key, &[7], b"bfv-full-bootstrap-execution-proof-output", ) .unwrap(); let exact_claim = ExecutionClaim { slot_index: 0, input_ciphertext: input.clone(), output_ciphertext: output.clone(), bound_mode: ExecutionBoundMode::ExactResidualMultiple, input_bound: 1, output_bound: 1, galois_key_set_digest: Hash::new( b"canonical synthetic full-bootstrap execution Galois key set digest", ), execution_witness_digest: Hash::new( b"canonical synthetic full-bootstrap execution witness digest", ), }; let statement = ExecutionStatementHarness::new(&params, &public_key, &bootstrap_key, &artifacts); let exact_statement = statement.digest(&exact_claim).unwrap(); assert_eq!(exact_statement, statement.digest(&exact_claim).unwrap()); assert_eq!( exact_statement.to_string(), "e0fb7248645497af2afada4e0b6e8cfd7e3134f40d19f870cbf0e1854afad6c7" ); let bounded_claim = ExecutionClaim { bound_mode: ExecutionBoundMode::BoundedNoise, ..exact_claim.clone() }; let bounded_statement = statement.digest(&bounded_claim).unwrap(); assert_ne!(exact_statement, bounded_statement); assert_eq!( bounded_statement.to_string(), "4d1cc75c22abadfcd967f526e0a58ac9df3432831f4cc389b0cc38bc08e4c133" ); let statement_material = BfvFullBootstrapExecutionProofStatementMaterial { version: BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_STATEMENT_MATERIAL_VERSION_V1, field_count: BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1, params, public_key: public_key.clone(), bootstrap_key: bootstrap_key.clone(), full_bootstrap_material_digest: circuit_material_digest(&params, &material).unwrap(), artifact_bundle_digest: bfv_full_bootstrap_circuit_artifact_bundle_digest( &params, &material, &artifacts, ) .unwrap(), claim: exact_claim.clone(), }; let statement_bytes = norito::to_bytes(&statement_material).unwrap(); assert_eq!( exact_statement, hash_pair( BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_STATEMENT_DOMAIN, statement_bytes.as_slice() ) ); let bounded_statement_material = BfvFullBootstrapExecutionProofStatementMaterial { claim: bounded_claim.clone(), ..statement_material }; let bounded_statement_bytes = norito::to_bytes(&bounded_statement_material).unwrap(); assert_eq!( bounded_statement, hash_pair( BFV_FULL_BOOTSTRAP_EXECUTION_PROOF_STATEMENT_DOMAIN, bounded_statement_bytes.as_slice() ) ); let mut alternate_artifacts = artifacts.clone(); let mut alternate_accumulator = sample_accumulator(&params); alternate_accumulator.test_vector = encode_packed_plaintext_slots(&params, &vec![2; params.degree()]).unwrap(); alternate_artifacts.accumulator = encode_accumulator_artifact(&params, 1, &alternate_accumulator).unwrap(); let alternate_accumulator_digest = Hash::new(&alternate_artifacts.accumulator); alternate_artifacts.blind_rotation_key = sample_blind_rotation_artifact(&params, alternate_accumulator_digest); refresh_proof_key_artifacts(&params, &mut alternate_artifacts); let alternate_material = sample_material_for_artifacts(&params, &alternate_artifacts); let mut alternate_bootstrap_key = bootstrap_key.clone(); alternate_bootstrap_key.full_bootstrap_material = Some(alternate_material); let alternate_artifact_statement = statement .with_bootstrap_key_and_artifacts(&alternate_bootstrap_key, &alternate_artifacts) .digest(&exact_claim) .unwrap(); assert_ne!(exact_statement, alternate_artifact_statement); let mut renamed_bootstrap_key = bootstrap_key.clone(); renamed_bootstrap_key.key_id = "full-bootstrap-execution-proof-renamed-key".to_owned(); let renamed_bootstrap_statement = statement .with_bootstrap_key(&renamed_bootstrap_key) .digest(&exact_claim) .unwrap(); assert_ne!(exact_statement, renamed_bootstrap_statement); let (_other_secret_key, other_public_key, _other_relinearization_key) = keygen_from_seed(&params, b"bfv-full-bootstrap-execution-proof-other-keygen").unwrap(); statement .with_public_key(&other_public_key) .assert_error(&exact_claim, "public-key digest"); let different_input = encrypt_from_seed( &params, &public_key, &[9], b"bfv-full-bootstrap-execution-proof-other-input", ) .unwrap(); let different_output = encrypt_from_seed( &params, &public_key, &[8], b"bfv-full-bootstrap-execution-proof-other-output", ) .unwrap(); for mutation in [ ExecutionClaimMutation::Slot(1), ExecutionClaimMutation::Input(different_input), ExecutionClaimMutation::Output(different_output), ExecutionClaimMutation::OutputBound(2), ExecutionClaimMutation::GaloisDigest(Hash::new( b"different synthetic full-bootstrap execution Galois key set digest", )), ExecutionClaimMutation::WitnessDigest(Hash::new( b"different synthetic full-bootstrap execution witness digest", )), ] { let mut changed_claim = exact_claim.clone(); mutation.apply(&mut changed_claim); assert_ne!(exact_statement, statement.digest(&changed_claim).unwrap()); } let input_ciphertext_digest = bfv_ciphertext_digest(&params, &exact_claim.input_ciphertext).unwrap(); let output_ciphertext_digest = bfv_ciphertext_digest(&params, &exact_claim.output_ciphertext).unwrap(); let statement_public_key_digest = bfv_public_key_digest(&params, &public_key).unwrap(); let statement_full_bootstrap_material_digest = circuit_material_digest(&params, &material).unwrap(); let statement_artifact_bundle_digest = bfv_full_bootstrap_circuit_artifact_bundle_digest(&params, &material, &artifacts).unwrap(); let statement_evaluator_artifact_set_digest = evaluator_artifacts_digest_from_material(&params, &material).unwrap(); for (alias_digest, expected) in [ ( statement_public_key_digest, "Galois key set digest must be distinct from public-key digest", ), ( statement_full_bootstrap_material_digest, "Galois key set digest must be distinct from full-bootstrap material digest", ), ( statement_artifact_bundle_digest, "Galois key set digest must be distinct from artifact bundle digest", ), ( statement_evaluator_artifact_set_digest, "Galois key set digest must be distinct from evaluator artifact set digest", ), ( input_ciphertext_digest, "Galois key set digest must be distinct from input ciphertext digest", ), ] { let mut aliased_galois_claim = exact_claim.clone(); aliased_galois_claim.galois_key_set_digest = alias_digest; statement.assert_error(&aliased_galois_claim, expected); } for (alias_digest, expected) in [ ( statement_public_key_digest, "execution witness digest must be distinct from public-key digest", ), ( statement_full_bootstrap_material_digest, "execution witness digest must be distinct from full-bootstrap material digest", ), ( statement_artifact_bundle_digest, "execution witness digest must be distinct from artifact bundle digest", ), ( statement_evaluator_artifact_set_digest, "execution witness digest must be distinct from evaluator artifact set digest", ), ( output_ciphertext_digest, "execution witness digest must be distinct from output ciphertext digest", ), ] { let mut aliased_witness_claim = exact_claim.clone(); aliased_witness_claim.execution_witness_digest = alias_digest; statement.assert_error(&aliased_witness_claim, expected); } let all_zero_ciphertext = zero_ciphertext(&params); for (mutation, expected) in [ ( ExecutionClaimMutation::GaloisDigest(Hash::prehashed([0_u8; Hash::LENGTH])), "zero hash", ), ( ExecutionClaimMutation::GaloisDigest(Hash::new( b"pending BFV full-bootstrap execution Galois key set digest", )), "placeholder", ), ( ExecutionClaimMutation::GaloisDigest(Hash::new( b"transient BFV full-bootstrap execution Galois key set digest before finalization v1", )), "placeholder", ), ( ExecutionClaimMutation::GaloisDigest(hash_pair( BFV_FULL_BOOTSTRAP_PLACEHOLDER_MATERIAL_DIGEST_DELAY_PREFIXES[0], b"pending BFV full-bootstrap execution Galois key set digest", )), "placeholder", ), ( ExecutionClaimMutation::WitnessDigest(Hash::prehashed([0_u8; Hash::LENGTH])), "zero hash", ), ( ExecutionClaimMutation::WitnessDigest(Hash::new( b"pending BFV full-bootstrap execution witness digest", )), "placeholder", ), ( ExecutionClaimMutation::WitnessDigest(Hash::new( b"transient BFV full-bootstrap execution witness digest before finalization v1", )), "placeholder", ), ( ExecutionClaimMutation::WitnessDigest(hash_pair( BFV_FULL_BOOTSTRAP_PLACEHOLDER_MATERIAL_DIGEST_DELAY_PREFIXES[0], b"pending BFV full-bootstrap execution witness digest", )), "placeholder", ), ( ExecutionClaimMutation::Input(all_zero_ciphertext.clone()), "all-zero ciphertext", ), ( ExecutionClaimMutation::Output(all_zero_ciphertext), "all-zero ciphertext", ), ( ExecutionClaimMutation::Input(test_ciphertext(Vec::new(), Vec::new())), "ciphertext c0 length", ), ( ExecutionClaimMutation::Output(test_ciphertext(Vec::new(), Vec::new())), "ciphertext c0 length", ), ( ExecutionClaimMutation::Slot(u32::from(params.polynomial_degree)), "slot index", ), ( ExecutionClaimMutation::BoundedOutput(u128::MAX), "output bounded-noise bound", ), ] { let mut invalid_claim = exact_claim.clone(); mutation.apply(&mut invalid_claim); statement.assert_error(&invalid_claim, expected); } for separator_spelled_execution_witness_preimage in [ b"p-e-n-d-i-n-g BFV full-bootstrap execution witness digest".as_slice(), b"p.e.n.d.i.n.g BFV full-bootstrap execution witness digest".as_slice(), b"p_e_n_d_i_n_g BFV full-bootstrap execution witness digest".as_slice(), ] { for execution_witness_digest in [ Hash::new(separator_spelled_execution_witness_preimage), hash_pair( BFV_FULL_BOOTSTRAP_PLACEHOLDER_MATERIAL_DIGEST_DELAY_PREFIXES[0], separator_spelled_execution_witness_preimage, ), ] { let mut invalid_claim = exact_claim.clone(); ExecutionClaimMutation::WitnessDigest(execution_witness_digest) .apply(&mut invalid_claim); statement.assert_error(&invalid_claim, "placeholder"); } } });
bfv_logical_case!(#[test] sync full_bootstrap_native_stark_air_domain_tag_binds_statement_hash, "full_bootstrap_native_stark_air_domain_tag_binds_statement_hash", 113, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "84efe8a438de729cea1f3f33ec6c4550ed052a4080160d570ee6a6557b41a43f", "886cb671fc60ccdaa080fea3ffb0dcc5b340beaece49f66eb8f173d7d6ba97b3", 7 => { let statement_hash = Hash::new(b"bfv-native-air-domain-tag-statement"); let alternate_statement_hash = Hash::new(b"bfv-native-air-domain-tag-alternate"); let tag = native_stark_air_domain_tag(statement_hash); let repeated_tag = native_stark_air_domain_tag(statement_hash); let alternate_tag = native_stark_air_domain_tag(alternate_statement_hash); assert_eq!(tag, repeated_tag); assert_ne!(tag, alternate_tag); assert_eq!(tag.len(), Hash::LENGTH * 2); assert!(tag.bytes().all(|byte| byte.is_ascii_hexdigit())); assert!( tag.bytes() .all(|byte| !byte.is_ascii_alphabetic() || byte.is_ascii_lowercase()) ); let statement_hash_bytes: [u8; Hash::LENGTH] = statement_hash.into(); let expected_digest: [u8; Hash::LENGTH] = hash_pair( BFV_FULL_BOOTSTRAP_NATIVE_STARK_AIR_DOMAIN_TAG_DOMAIN, &statement_hash_bytes, ) .into(); assert_eq!(tag, hex::encode(expected_digest)); assert_eq!( BFV_FULL_BOOTSTRAP_NATIVE_STARK_AIR_TRANSCRIPT_LABEL_V1, "IROHA-BFV-FULL-BOOTSTRAP-AIR-V1" ); });
bfv_logical_case!(#[test] sync refresh_key_generators_preflight_metadata_and_public_key_before_masks, "refresh_key_generators_preflight_metadata_and_public_key_before_masks", 114, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "3ec6452e6a949527d8b589f06e46fd23011afe9d957d7ad437e368ce76d8995d", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let malformed_public_key = test_public_key(Vec::new(), Vec::new()); for mode in [DeterministicBfvMode::Exact, DeterministicBfvMode::Bounded] { let rotation_seed = format!("bfv-{}-refresh-keygen-rotation", mode.label()); mode.rotation_key_from_seed(&params, &malformed_public_key, 0, rotation_seed.as_bytes()) .assert_err("greater than zero"); mode.rotation_key_from_seed(&params, &malformed_public_key, 1, b"") .assert_err("must not be empty"); mode.rotation_key_from_seed(&params, &malformed_public_key, 1, rotation_seed.as_bytes()) .assert_err("public key b length"); let bootstrap_seed = format!("bfv-{}-refresh-keygen-bootstrap", mode.label()); mode.bootstrap_key_from_seed( &params, &malformed_public_key, "", 1, bootstrap_seed.as_bytes(), ) .assert_err("bootstrap key id"); for key_id in [ "re\0place_before_production", " re\0place_before_production", " replace_before_production", ] { mode.bootstrap_key_from_seed( &params, &malformed_public_key, key_id, 1, bootstrap_seed.as_bytes(), ) .assert_err("placeholder text"); } mode.bootstrap_key_from_seed(&params, &malformed_public_key, "refresh-keygen", 1, b"") .assert_err("must not be empty"); mode.bootstrap_key_from_seed( &params, &malformed_public_key, "refresh-keygen", 1, bootstrap_seed.as_bytes(), ) .assert_err("public key b length"); } });
bfv_logical_case!(#[test] sync refresh_key_generators_reject_malformed_public_transcript_seeds, "refresh_key_generators_reject_malformed_public_transcript_seeds", 115, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "1b63cf17d6b5e58783afcfc2ecd142d41c32e45b19cf7a9bb49e559a6b782315", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let all_zero = vec![0_u8; 32]; let split_placeholder = b"re\xffplace_before_production".to_vec(); let oversized = vec![0xA5; BFV_REFRESH_TRANSCRIPT_SEED_MAX_BYTES + 1]; let cases = [ (b"".as_slice(), "must not be empty"), (all_zero.as_slice(), "all zero"), (split_placeholder.as_slice(), "placeholder text"), (oversized.as_slice(), "maximum supported length"), ]; for mode in [DeterministicBfvMode::Exact, DeterministicBfvMode::Bounded] { let (_, public_key) = mode .keypair_from_seed( &params, format!("bfv-{}-malformed-seed-keygen", mode.label()).as_bytes(), ) .unwrap(); for &(seed, expected) in &cases { mode.rotation_key_from_seed(&params, &public_key, 1, seed) .assert_err(expected); mode.bootstrap_key_from_seed(&params, &public_key, "bootstrap-refresh-key", 2, seed) .assert_err(expected); } } });
bfv_logical_case!(#[test] sync evaluation_key_bundle_refresh_transcripts_cover_all_public_masks, "evaluation_key_bundle_refresh_transcripts_cover_all_public_masks", 116, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8bf1f6d0aac509be0af28080f470e7d349fc19732df06f32f3e00f0e56e96e16", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let (bundle, rotation_transcripts, bootstrap_transcript) = refresh_transcript_fixture(&material); let bootstrap = bootstrap_transcript.unwrap(); assert_refresh_transcript_binding(RefreshTranscriptBindingCase { mode: DeterministicBfvMode::Exact, bundle: &bundle, params: &material.params, public_key: &material.public_key, rotations: &rotation_transcripts, bootstrap, }); let bootstrap_seed = bootstrap.seed; let mut stale_public_key_digest_bundle = bundle.clone(); stale_public_key_digest_bundle .bootstrap_key .as_mut() .unwrap() .public_key_digest = Some(Hash::new(b"stale-bundle-bootstrap-public-key-digest")); assert_errors_contain!( "public-key digest"; stale_public_key_digest_bundle.validate_refresh_transcripts( &material.params, &material.public_key, &rotation_transcripts, bootstrap_transcript, ), stale_public_key_digest_bundle.refresh_transcript_digest( &material.params, &material.public_key, &rotation_transcripts, bootstrap_transcript, ), stale_public_key_digest_bundle .bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &material.params, &material.public_key, &rotation_transcripts, bootstrap_transcript, ), ); assert_errors_contain!( "expected 1 rotation"; bundle.validate_refresh_transcripts( &material.params, &material.public_key, &[], bootstrap_transcript, ), bundle.refresh_transcript_digest( &material.params, &material.public_key, &[], bootstrap_transcript, ), bundle.bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &material.params, &material.public_key, &[], bootstrap_transcript, ), ); let wrong_rotation_transcripts = [test_rotation_transcript( material.rotation_key.rotation_steps + 1, b"bfv-eval-key-rotation", )]; assert_errors_contain!( "missing rotation key"; bundle.validate_refresh_transcripts( &material.params, &material.public_key, &wrong_rotation_transcripts, bootstrap_transcript, ), bundle.refresh_transcript_digest( &material.params, &material.public_key, &wrong_rotation_transcripts, bootstrap_transcript, ), bundle.bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &material.params, &material.public_key, &wrong_rotation_transcripts, bootstrap_transcript, ), ); let wrong_bootstrap_seed = Some(test_bootstrap_transcript( "bootstrap-refresh-key", 2, b"bfv-bundle-refresh-transcript-wrong-bootstrap", )); assert_errors_contain!( "deterministic encrypted-zero transcript"; bundle.validate_refresh_transcripts( &material.params, &material.public_key, &rotation_transcripts, wrong_bootstrap_seed, ), bundle.bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &material.params, &material.public_key, &rotation_transcripts, wrong_bootstrap_seed, ), ); let drifted_bootstrap_metadata = Some(test_bootstrap_transcript( "bootstrap-refresh-key-drift", 2, bootstrap_seed, )); assert_errors_contain!( "metadata"; bundle.validate_refresh_transcripts( &material.params, &material.public_key, &rotation_transcripts, drifted_bootstrap_metadata, ), bundle.bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &material.params, &material.public_key, &rotation_transcripts, drifted_bootstrap_metadata, ), ); assert_errors_contain!( "bootstrap key"; bundle.validate_refresh_transcripts( &material.params, &material.public_key, &rotation_transcripts, None, ), bundle.bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &material.params, &material.public_key, &rotation_transcripts, None, ), ); let bundle_without_bootstrap = BfvEvaluationKeyBundle { bootstrap_key: None, ..bundle }; bundle_without_bootstrap .validate_refresh_transcripts( &material.params, &material.public_key, &rotation_transcripts, bootstrap_transcript, ) .assert_err("no bootstrap key"); });
bfv_logical_case!(#[test] sync evaluation_key_bundle_refresh_transcripts_reject_malformed_public_metadata, "evaluation_key_bundle_refresh_transcripts_reject_malformed_public_metadata", 117, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "1211735c1ef45fa5183acb89bd82ca05d81391bc2489a04f6b0b8d1d3e4d3fe5", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let (bundle, rotations, bootstrap) = refresh_transcript_fixture(&material); let refresh = RefreshTranscriptHarness::new( &bundle, &material.params, &material.public_key, &rotations, bootstrap, ); let rotation_steps = material.rotation_key.rotation_steps; let bootstrap_seed = bootstrap.unwrap().seed; let oversized_seed = vec![0xA5; BFV_REFRESH_TRANSCRIPT_SEED_MAX_BYTES + 1]; let all_zero_seed = vec![0_u8; 32]; let binary_decorated_seed = [ b"\0".as_slice(), b"replace_before_production".as_slice(), b"\0".as_slice(), ] .concat(); let binary_split_seed = b"re\xffplace_before_production".to_vec(); let delayed_placeholder_seed = [ b"bfv transcript before placeholder: ".as_slice(), b"replace before production".as_slice(), ] .concat(); for (seed, expected, check_bootstrap) in [ (b"".as_slice(), "must not be empty", true), (oversized_seed.as_slice(), "maximum supported length", false), (all_zero_seed.as_slice(), "all zero", true), ( b"replace_before_production".as_slice(), "placeholder text", true, ), (binary_decorated_seed.as_slice(), "placeholder text", true), (binary_split_seed.as_slice(), "placeholder text", true), ( delayed_placeholder_seed.as_slice(), "placeholder text", true, ), ] { let candidate = [test_rotation_transcript(rotation_steps, seed)]; refresh.rotation_err(&candidate, expected); if check_bootstrap { refresh.bootstrap_err( Some(test_bootstrap_transcript("bootstrap-refresh-key", 2, seed)), expected, ); } } let zero_rotation_steps = [test_rotation_transcript(0, b"bfv-eval-key-rotation")]; refresh.rotation_err(&zero_rotation_steps, "greater than zero"); let duplicate_rotation_steps = [ test_rotation_transcript(rotation_steps, b"bfv-eval-key-rotation"), test_rotation_transcript(rotation_steps, b"bfv-eval-key-rotation-duplicate"), ]; refresh.rotation_err( &duplicate_rotation_steps, "duplicate rotation refresh transcript", ); let too_many_rotation_transcripts = [test_rotation_transcript(rotation_steps, b"bfv-eval-key-rotation"); BFV_EVALUATION_KEY_MAX_ROTATION_KEYS + 1]; refresh.rotation_err(&too_many_rotation_transcripts, "at most"); let oversized_key_id = "k".repeat(BFV_BOOTSTRAP_KEY_ID_MAX_BYTES + 1); for (key_id, expected) in [ ("replace_before_production", "placeholder text"), ("\0replace_before_production\0", "placeholder text"), ("re\0place_before_production", "placeholder text"), (oversized_key_id.as_str(), "maximum supported length"), ] { refresh.bootstrap_err( Some(test_bootstrap_transcript(key_id, 2, bootstrap_seed)), expected, ); } for (max_refresh_rounds, expected) in [ (0, "greater than zero"), (BFV_BOOTSTRAP_KEY_MAX_REFRESH_ROUNDS + 1, "supported limit"), ] { refresh.bootstrap_err( Some(test_bootstrap_transcript( "bootstrap-refresh-key", max_refresh_rounds, bootstrap_seed, )), expected, ); } });
bfv_logical_case!(#[test] sync evaluation_key_bundle_refresh_transcripts_preflight_public_key_before_bundle_shapes, "evaluation_key_bundle_refresh_transcripts_preflight_public_key_before_bundle_shapes", 118, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "d9e6dbec170c9fc64582a18190a18bb73f882225e73acc43ed3a975121e058e3", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let malformed_public_key = test_public_key(Vec::new(), Vec::new()); let malformed_bundle = test_evaluation_key_bundle( test_relinearization_key(Vec::new()), vec![material.rotation_key.clone()], Vec::new(), None, ); let rotation_transcripts = [test_rotation_transcript( material.rotation_key.rotation_steps, b"bfv-eval-key-public-key-preflight-rotation", )]; let malformed = RefreshTranscriptHarness::new( &malformed_bundle, &material.params, &malformed_public_key, &rotation_transcripts, None, ); malformed.all_modes_err(&rotation_transcripts, None, "public key b length"); let valid_bundle = test_evaluation_key_bundle( material.relinearization_key.clone(), vec![material.rotation_key.clone()], Vec::new(), None, ); let all_zero_public_key = test_zero_public_key(&material.params); let all_zero = RefreshTranscriptHarness::new( &valid_bundle, &material.params, &all_zero_public_key, &rotation_transcripts, None, ); all_zero.all_modes_err(&rotation_transcripts, None, "all zero"); let empty_rotation_seed = [test_rotation_transcript( material.rotation_key.rotation_steps, b"", )]; malformed.exact_err(&empty_rotation_seed, None, "must not be empty"); });
bfv_logical_case!(#[test] sync bounded_noise_evaluation_key_bundle_refresh_transcripts_are_mode_separated, "bounded_noise_evaluation_key_bundle_refresh_transcripts_are_mode_separated", 119, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "00d2cb25e83f0883b5158ab4c62e790ee8e536033964a15f8b2aaeca48597506", "344642e5e1e175522f65757ffc630b6a8881b2cbbc9a78ece9cd7ebb63c3fa88", 6 => { let params = bounded_multiply_params(); let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let oversized_delta = u64::try_from( fresh_bound .checked_mul(2) .and_then(|value| value.checked_add(1)) .unwrap(), ) .unwrap(); assert!(u128::from(oversized_delta) < rounded_plaintext_decoding_capacity(&params).unwrap()); let (secret_key, public_key, relinearization_key) = keygen_bounded_noise_with_relinearization_from_seed(&params, b"bfv-bounded-bundle-keygen") .unwrap(); let rotation_seed = b"bfv-bounded-bundle-rotation"; let rotation_key = rotation_key_bounded_noise_from_seed(&params, &public_key, 1, rotation_seed).unwrap(); let galois_key = galois_key_bounded_noise_from_seed(&params, &secret_key, 3, b"bfv-bounded-bundle-galois") .unwrap(); let bootstrap_seed = b"bfv-bounded-bundle-bootstrap"; let bootstrap_key = bounded_bootstrap_key_from_seed( &params, &public_key, "bounded-bootstrap-refresh-key", 2, bootstrap_seed, ) .unwrap(); let bundle = test_evaluation_key_bundle( relinearization_key, vec![rotation_key], vec![galois_key], Some(bootstrap_key), ); let rotation_transcripts = [test_rotation_transcript(1, rotation_seed)]; let bootstrap_transcript = Some(test_bootstrap_transcript( "bounded-bootstrap-refresh-key", 2, bootstrap_seed, )); let refresh = RefreshTranscriptHarness::new( &bundle, &params, &public_key, &rotation_transcripts, bootstrap_transcript, ); let delayed_placeholder_transcript_seed = [ b"bounded transcript before placeholder: ".as_slice(), b"replace before production".as_slice(), ] .concat(); let delayed_placeholder_rotation_transcripts = [test_rotation_transcript( 1, &delayed_placeholder_transcript_seed, )]; refresh.bounded_err( &delayed_placeholder_rotation_transcripts, bootstrap_transcript, "placeholder text", ); let split_placeholder_transcript_seed = b"re\xffplace_before_production".to_vec(); let binary_split_placeholder_rotation_transcripts = [test_rotation_transcript( 1, &split_placeholder_transcript_seed, )]; refresh.bounded_err( &binary_split_placeholder_rotation_transcripts, bootstrap_transcript, "placeholder text", ); let delayed_placeholder_bootstrap_transcript = Some(test_bootstrap_transcript( "bounded-bootstrap-refresh-key", 2, &delayed_placeholder_transcript_seed, )); refresh.bounded_err( &rotation_transcripts, delayed_placeholder_bootstrap_transcript, "placeholder text", ); let binary_split_placeholder_bootstrap_transcript = Some(test_bootstrap_transcript( "bounded-bootstrap-refresh-key", 2, &split_placeholder_transcript_seed, )); refresh.bounded_err( &rotation_transcripts, binary_split_placeholder_bootstrap_transcript, "placeholder text", ); let binary_split_placeholder_bootstrap_metadata = Some(test_bootstrap_transcript( "re\0place_before_production", 2, bootstrap_seed, )); refresh.bounded_err( &rotation_transcripts, binary_split_placeholder_bootstrap_metadata, "placeholder text", ); bundle .validate_bounded_noise_zero_refreshes(&params, &secret_key) .unwrap(); bundle .validate_bounded_noise_secret_key_consistency(&params, &secret_key) .unwrap(); let bounded_statement = assert_refresh_transcript_binding(RefreshTranscriptBindingCase { mode: DeterministicBfvMode::Bounded, bundle: &bundle, params: &params, public_key: &public_key, rotations: &rotation_transcripts, bootstrap: bootstrap_transcript.unwrap(), }); let three_round_bootstrap_seed = b"bfv-bounded-bundle-bootstrap-three-rounds"; let three_round_bootstrap_key = bounded_bootstrap_key_from_seed( &params, &public_key, "bounded-bootstrap-refresh-key-three-rounds", 3, three_round_bootstrap_seed, ) .unwrap(); let three_round_bootstrap_transcript = Some(test_bootstrap_transcript( "bounded-bootstrap-refresh-key-three-rounds", 3, three_round_bootstrap_seed, )); let three_round_bundle = BfvEvaluationKeyBundle { bootstrap_key: Some(three_round_bootstrap_key), ..bundle.clone() }; let three_round_statement = three_round_bundle .bounded_noise_bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &params, &public_key, &rotation_transcripts, three_round_bootstrap_transcript, ) .unwrap() .unwrap(); assert_ne!(bounded_statement, three_round_statement); let mut reordered_round_bundle = three_round_bundle; reordered_round_bundle .bootstrap_key .as_mut() .unwrap() .round_refreshes .swap(1, 2); reordered_round_bundle .bounded_noise_bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &params, &public_key, &rotation_transcripts, three_round_bootstrap_transcript, ) .assert_err("round_refreshes[1]"); assert_errors_contain!( "deterministic encrypted-zero transcript"; bundle.validate_refresh_transcripts( &params, &public_key, &rotation_transcripts, bootstrap_transcript, ), bundle.refresh_transcript_digest( &params, &public_key, &rotation_transcripts, bootstrap_transcript, ), bundle.bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &params, &public_key, &rotation_transcripts, bootstrap_transcript, ), ); let wrong_rotation_transcripts = [test_rotation_transcript( 1, b"bfv-bounded-bundle-wrong-rotation", )]; bundle .validate_bounded_noise_refresh_transcripts( &params, &public_key, &wrong_rotation_transcripts, bootstrap_transcript, ) .assert_err("bounded-noise rotation key"); let wrong_bootstrap_transcript = Some(test_bootstrap_transcript( "bounded-bootstrap-refresh-key", 2, b"bfv-bounded-bundle-wrong-bootstrap", )); bundle .bounded_noise_bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &params, &public_key, &rotation_transcripts, wrong_bootstrap_transcript, ) .assert_err("bounded-noise bootstrap key"); let mut stale_public_key_digest_bundle = bundle.clone(); let stale_public_key_digest = Hash::new(b"stale-bounded-bootstrap-proof-public-key-digest"); stale_public_key_digest_bundle .bootstrap_key .as_mut() .unwrap() .public_key_digest = Some(stale_public_key_digest); stale_public_key_digest_bundle .bounded_noise_bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &params, &public_key, &rotation_transcripts, bootstrap_transcript, ) .assert_err("public-key digest"); bundle .validate_bounded_noise_refresh_transcripts(&params, &public_key, &[], bootstrap_transcript) .assert_err("expected 1 rotation"); let mut tampered_refresh_bundle = bundle.clone(); tampered_refresh_bundle.rotation_keys[0].zero_refresh = add_plain_scalar_bounded_noise( &params, &tampered_refresh_bundle.rotation_keys[0].zero_refresh, 1, ) .unwrap(); tampered_refresh_bundle .validate_bounded_noise_zero_refreshes(&params, &secret_key) .assert_err("evaluation-key bundle rotation_keys[0].zero_refresh"); let mut tampered_bootstrap_refresh_bundle = bundle.clone(); let bootstrap_key = tampered_bootstrap_refresh_bundle .bootstrap_key .as_mut() .unwrap(); bootstrap_key.round_refreshes[1] = add_plain_scalar_bounded_noise(&params, &bootstrap_key.round_refreshes[1], 1).unwrap(); tampered_bootstrap_refresh_bundle .validate_bounded_noise_zero_refreshes(&params, &secret_key) .assert_err("evaluation-key bundle bootstrap_key round_refreshes[1]"); let mut oversized_rotation_bundle = bundle.clone(); oversized_rotation_bundle.rotation_keys[0].zero_refresh.c0[0] = add_mod_u64( oversized_rotation_bundle.rotation_keys[0].zero_refresh.c0[0], oversized_delta, params.ciphertext_modulus, ); let rotation_profile = decrypt_with_bounded_noise_profile( &params, &secret_key, &oversized_rotation_bundle.rotation_keys[0].zero_refresh, ) .unwrap(); assert!(rotation_profile.plaintext.iter().all(|&value| value == 0)); assert!(rotation_profile.max_abs_noise > fresh_bound); oversized_rotation_bundle .validate_bounded_noise_zero_refreshes(&params, &secret_key) .assert_err_all(&[ "evaluation-key bundle rotation_keys[0].zero_refresh", "rounded noise", ]); let mut oversized_bootstrap_bundle = bundle.clone(); let bootstrap_key = oversized_bootstrap_bundle.bootstrap_key.as_mut().unwrap(); bootstrap_key.round_refreshes[1].c0[0] = add_mod_u64( bootstrap_key.round_refreshes[1].c0[0], oversized_delta, params.ciphertext_modulus, ); let bootstrap_profile = decrypt_with_bounded_noise_profile(&params, &secret_key, &bootstrap_key.round_refreshes[1]) .unwrap(); assert!(bootstrap_profile.plaintext.iter().all(|&value| value == 0)); assert!(bootstrap_profile.max_abs_noise > fresh_bound); oversized_bootstrap_bundle .validate_bounded_noise_zero_refreshes(&params, &secret_key) .assert_err_all(&[ "evaluation-key bundle bootstrap_key round_refreshes[1]", "rounded noise", ]); let mut tampered_relinearization_bundle = bundle.clone(); tampered_relinearization_bundle.relinearization_key.entries[0].b[0] = add_mod_u64( tampered_relinearization_bundle.relinearization_key.entries[0].b[0], 3, params.ciphertext_modulus, ); tampered_relinearization_bundle .validate_bounded_noise_secret_key_consistency(&params, &secret_key) .assert_err("evaluation-key bundle relinearization_key"); let mut tampered_galois_bundle = bundle.clone(); tampered_galois_bundle.galois_keys[0].entries[0].b[0] = add_mod_u64( tampered_galois_bundle.galois_keys[0].entries[0].b[0], 3, params.ciphertext_modulus, ); tampered_galois_bundle .validate_bounded_noise_secret_key_consistency(&params, &secret_key) .assert_err("evaluation-key bundle galois_keys[0]"); });
bfv_logical_case!(#[test] sync exact_residual_profile_reports_centered_plaintext_multiple_decomposition, "exact_residual_profile_reports_centered_plaintext_multiple_decomposition", 120, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "7ad67622c1553a2507182de952f8e938be1364e0e7adf4d82ff45726b4e9dfad", "c8aae7ef5ac6fb572ab317ccfce12ac6c265fed2271f2ef1f54f33fdad8b00ee", 9 => { let params = params(); let (secret_key, _, _) = keygen_from_seed(&params, b"bfv-residual-profile-keygen").unwrap(); let mut c0 = zero_poly(&params); c0[0] = 13 + params.plaintext_modulus * 3; c0[1] = params.ciphertext_modulus - (params.plaintext_modulus * 2 - 42); let ciphertext = test_ciphertext(c0, zero_poly(&params)); let profile = decrypt_with_exact_residual_profile(&params, &secret_key, &ciphertext).unwrap(); assert_eq!(profile.plaintext[0], 13); assert_eq!(profile.plaintext[1], 42); assert_eq!( decrypt(&params, &secret_key, &ciphertext).unwrap(), profile.plaintext ); assert_eq!(profile.residual_multiples[0], 3); assert_eq!(profile.residual_multiples[1], -2); assert_eq!(profile.max_abs_residual_multiple, 3); assert_eq!( profile.centered_residual_multiple_capacity, centered_residual_multiple_capacity(&params) ); assert_eq!( profile.residual_multiple_headroom, centered_residual_multiple_capacity(&params) - 3 ); for (index, (&coefficient, &plaintext)) in ciphertext.c0.iter().zip(&profile.plaintext).enumerate() { assert_eq!( center_lift(coefficient, params.ciphertext_modulus), i128::from(plaintext) + i128::from(params.plaintext_modulus) * profile.residual_multiples[index] ); } });
bfv_logical_case!(#[test] sync evaluated_ciphertext_residual_bound_rejects_oversized_residual, "evaluated_ciphertext_residual_bound_rejects_oversized_residual", 121, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ab7c2d430ae2e29b2dc2afe371c04057bae617aafb5aaa4b60bf885a3e64f647", "ed8b020c8e09df02a053e0fffd0ba096a353706d57085c38aa142e27eafb4706", 4 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-evaluated-bound-keygen").unwrap(); let lhs = encrypt_from_seed(&params, &public_key, &[17], b"bfv-evaluated-bound-lhs").unwrap(); let rhs = encrypt_from_seed(&params, &public_key, &[25], b"bfv-evaluated-bound-rhs").unwrap(); let sum = add_ciphertexts(&params, &lhs, &rhs).unwrap(); let input_bound = exact_fresh_bound(&params).unwrap(); let addition_bound = bfv_add_output_residual_multiple_bound(&params, &[input_bound, input_bound]).unwrap(); let profile = validate_exact_ciphertext(&params, &secret_key, &sum, addition_bound, "add output") .unwrap(); assert_eq!(profile.plaintext[0], 42); assert!(profile.max_abs_residual_multiple <= addition_bound); validate_exact_ciphertext( &params, &secret_key, &sum, profile.centered_residual_multiple_capacity + 1, "add output", ) .assert_err("exceeds centered residual capacity"); let mut tampered = sum; let injected_multiple = addition_bound .checked_add(profile.residual_multiples[0].unsigned_abs()) .and_then(|value| value.checked_add(1)) .unwrap(); let injected_residual = u64::try_from( u128::from(params.plaintext_modulus) .checked_mul(injected_multiple) .unwrap(), ) .unwrap(); tampered.c0[0] = add_mod_u64(tampered.c0[0], injected_residual, params.ciphertext_modulus); let tampered_profile = decrypt_with_exact_residual_profile(&params, &secret_key, &tampered).unwrap(); assert_eq!(tampered_profile.plaintext[0], profile.plaintext[0]); assert!(tampered_profile.max_abs_residual_multiple > addition_bound); validate_exact_ciphertext( &params, &secret_key, &tampered, addition_bound, "tampered add output", ) .assert_err("exceeds exact residual bound"); });
bfv_logical_case!(#[test] sync exact_residual_bound_helpers_track_add_and_bootstrap_capacity, "exact_residual_bound_helpers_track_add_and_bootstrap_capacity", 122, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2839c769f0a50c20982e0539aaf88006d9b6189eaa30b53980c9d3038643e1c6", "5e646043a68b0892fdd3a59aca06881a844c23c1682a7da0e2bf23c6b87e31da", 3 => { let params = params(); let input_bound = exact_fresh_bound(&params).unwrap(); let add_bound = bfv_add_output_residual_multiple_bound(&params, &[input_bound, input_bound, input_bound]) .unwrap(); assert_eq!(add_bound, input_bound * 3); bfv_add_output_residual_multiple_bound(&params, &[input_bound]) .assert_err("at least two input bounds"); let capacity = centered_residual_multiple_capacity(&params); bfv_add_output_residual_multiple_bound(&params, &[capacity + 1]) .assert_err("BFV add input[0] residual bound"); bfv_add_output_residual_multiple_bound(&params, &[capacity, 1]) .assert_err("exceeds centered residual capacity"); bfv_add_output_residual_multiple_bound(&params, &[capacity + 1, 0]).assert_err("input[0]"); let refreshed_bound = bfv_bootstrap_refresh_output_bound(&params, add_bound, 2).unwrap(); assert_eq!(refreshed_bound, add_bound + input_bound * 2); let (_secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-bootstrap-bound-keygen").unwrap(); let bootstrap_key = exact_bootstrap_key_from_seed( &params, &public_key, "residual-bound-bootstrap-key", 1, b"bfv-bootstrap-bound-key", ) .unwrap(); let keyed_refreshed_bound = bfv_bootstrap_key_refresh_output_bound(&params, &bootstrap_key, add_bound, 1).unwrap(); assert_eq!(keyed_refreshed_bound, add_bound + input_bound); bfv_bootstrap_key_refresh_output_bound(&params, &bootstrap_key, add_bound, 2) .assert_err("max_refresh_rounds"); let mut invalid_key_id_bootstrap_key = bootstrap_key.clone(); invalid_key_id_bootstrap_key.key_id.clear(); bfv_bootstrap_key_refresh_output_bound(&params, &invalid_key_id_bootstrap_key, capacity + 1, 1) .assert_err("bootstrap key id"); bfv_bootstrap_key_refresh_output_bound(&params, &bootstrap_key, capacity + 1, 0) .assert_err("at least one round"); let mut malformed_bootstrap_key = bootstrap_key.clone(); malformed_bootstrap_key.round_refreshes.clear(); bfv_bootstrap_key_refresh_output_bound(&params, &malformed_bootstrap_key, capacity + 1, 1) .assert_err("bootstrap input residual bound"); bfv_bootstrap_key_refresh_output_bound(&params, &malformed_bootstrap_key, add_bound, 0) .assert_err("at least one round"); bfv_bootstrap_key_refresh_output_bound(&params, &malformed_bootstrap_key, add_bound, 1) .assert_err("round refresh ciphertexts"); bfv_bootstrap_refresh_output_bound(&params, add_bound, 0).assert_err("at least one round"); assert_errors_contain!( "bootstrap input residual bound"; bfv_bootstrap_refresh_output_bound(&params, capacity + 1, 0), bfv_bootstrap_refresh_output_bound(&params, capacity + 1, 1), ); bfv_bootstrap_refresh_output_bound(&params, capacity, 1) .assert_err("bootstrap refresh output residual bound"); });
bfv_logical_case!(#[test] sync exact_residual_bound_helpers_track_subtract_and_plaintext_operations, "exact_residual_bound_helpers_track_subtract_and_plaintext_operations", 123, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "fca400415541f978ccbb79f544105a5dca5aa1ed8efedf2d24ab2e9234858360", "5aee047f089270933d6b7de572ac007e4a194d033ca93130499c0a24ace4d075", 9 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-sub-plain-bound-keygen").unwrap(); let lhs = encrypt_from_seed(&params, &public_key, &[89], b"bfv-sub-plain-bound-lhs").unwrap(); let rhs = encrypt_from_seed(&params, &public_key, &[34], b"bfv-sub-plain-bound-rhs").unwrap(); let input_bound = exact_fresh_bound(&params).unwrap(); let difference = subtract_ciphertexts(&params, &lhs, &rhs).unwrap(); let subtract_bound = bfv_subtract_output_residual_multiple_bound(&params, input_bound, input_bound).unwrap(); assert_eq!(subtract_bound, input_bound * 2); let profile = validate_exact_ciphertext( &params, &secret_key, &difference, subtract_bound, "subtract output", ) .unwrap(); assert_eq!(profile.plaintext[0], 55); let plus_plain = add_plain_scalar(&params, &difference, 7).unwrap(); let add_plain_bound = bfv_add_plain_output_residual_multiple_bound(&params, subtract_bound).unwrap(); assert_eq!(add_plain_bound, subtract_bound); let profile = validate_exact_ciphertext( &params, &secret_key, &plus_plain, add_plain_bound, "add-plain output", ) .unwrap(); assert_eq!(profile.plaintext[0], 62); let scaled = multiply_plain_scalar(&params, &difference, 9).unwrap(); let scalar_bound = bfv_multiply_plain_scalar_output_bound(&params, subtract_bound, 9).unwrap(); assert_eq!(scalar_bound, subtract_bound * 9); let profile = validate_exact_ciphertext( &params, &secret_key, &scaled, scalar_bound, "multiply-plain-scalar output", ) .unwrap(); assert_eq!(profile.plaintext[0], (55 * 9) % params.plaintext_modulus); assert_eq!( bfv_multiply_plain_scalar_output_bound(&params, input_bound, 0).unwrap(), 0 ); let plaintext_mask = [1, 2, 0, 3]; let masked = multiply_plaintext_polynomial(&params, &lhs, &plaintext_mask).unwrap(); let polynomial_bound = bfv_multiply_plaintext_polynomial_output_bound(&params, input_bound, &plaintext_mask) .unwrap(); assert_eq!(polynomial_bound, input_bound * 6); validate_exact_ciphertext( &params, &secret_key, &masked, polynomial_bound, "multiply-plaintext-polynomial output", ) .unwrap(); assert_eq!( bfv_multiply_plaintext_polynomial_output_bound(&params, input_bound, &[0, 0, 0],).unwrap(), 0 ); let capacity = centered_residual_multiple_capacity(&params); bfv_subtract_output_residual_multiple_bound(&params, capacity, 1) .assert_err("subtract output residual bound"); bfv_add_plain_output_residual_multiple_bound(&params, capacity + 1) .assert_err("add-plain input residual bound"); bfv_multiply_plain_scalar_output_bound(&params, capacity, 2) .assert_err("multiply-plain-scalar output residual bound"); bfv_multiply_plain_scalar_output_bound(&params, capacity + 1, params.plaintext_modulus) .assert_err("multiply-plain-scalar input residual bound"); bfv_multiply_plain_scalar_output_bound(&params, input_bound, params.plaintext_modulus) .assert_err("exceeds plaintext modulus"); bfv_multiply_plaintext_polynomial_output_bound(&params, capacity, &[1, 1]) .assert_err("multiply-plaintext-polynomial output residual bound"); bfv_multiply_plaintext_polynomial_output_bound( &params, capacity + 1, &[params.plaintext_modulus], ) .assert_err("multiply-plaintext-polynomial input residual bound"); bfv_multiply_plaintext_polynomial_output_bound( &params, input_bound, &[params.plaintext_modulus], ) .assert_err("exceeds plaintext modulus"); });
bfv_logical_case!(#[test] sync public_term_execution_preflights_plaintext_metadata_before_ciphertext_shapes, "public_term_execution_preflights_plaintext_metadata_before_ciphertext_shapes", 124, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "3d37e29a155ae408b627258b4ce58ea5d971df81314fac508684f15bd0499902", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); let exact_params = params(); let invalid_exact_scalar = exact_params.plaintext_modulus; let invalid_exact_plaintext = [exact_params.plaintext_modulus]; assert_call_errors_contain!( "exceeds plaintext modulus"; ( &exact_params, &malformed_ciphertext, invalid_exact_scalar, ); add_plain_scalar, multiply_plain_scalar, ); assert_errors_contain!( "exceeds plaintext modulus"; multiply_plaintext_polynomial( &exact_params, &malformed_ciphertext, &invalid_exact_plaintext, ), ); let registered_params = ram_lfe_bfv_parameters_v1(); let registered_chain = registered_bfv_rns_modulus_chain(&registered_params).unwrap(); let invalid_registered_scalar = registered_params.plaintext_modulus; let invalid_registered_plaintext = [registered_params.plaintext_modulus]; assert_call_errors_contain!( "exceeds plaintext modulus"; ( &registered_params, &malformed_ciphertext, invalid_registered_scalar, ); add_plain_scalar_registered_rns_exact, add_plain_scalar_bounded_noise, add_plain_scalar_bounded_noise_registered_rns_exact, multiply_plain_scalar_registered_rns_exact, multiply_plain_scalar_bounded_noise, multiply_plain_scalar_bounded_noise_registered_rns_exact, ); assert_call_errors_contain!( "exceeds plaintext modulus"; ( &registered_params, &malformed_ciphertext, &invalid_registered_plaintext, ); multiply_plaintext_polynomial, multiply_plaintext_polynomial_bounded_noise, ); assert_errors_contain!( "exceeds plaintext modulus"; multiply_plaintext_polynomial_rns_exact( &registered_params, &registered_chain, &malformed_ciphertext, &invalid_registered_plaintext, ), multiply_plaintext_polynomial_registered_rns_exact( &registered_params, &malformed_ciphertext, &invalid_registered_plaintext, ), multiply_plaintext_polynomial_bounded_noise_rns_exact( &registered_params, &registered_chain, &malformed_ciphertext, &invalid_registered_plaintext, ), multiply_plaintext_polynomial_bounded_noise_registered_rns_exact( &registered_params, &malformed_ciphertext, &invalid_registered_plaintext, ), ); });
bfv_logical_case!(#[test] sync multiply_residual_bound_tracks_relinearized_output, "multiply_residual_bound_tracks_relinearized_output", 125, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "0919fb7a608cd2dca6504d42451bdc9e93fa48a918a0ec57ddfd3174f091ad64", "74c1a47b1e64ca59c15f3b4e6cc37c3b014268fe8e66857d787c75894588499e", 1 => { let registered_params = ram_lfe_bfv_parameters_v1(); let rns_chain = registered_bfv_rns_modulus_chain(&registered_params).unwrap(); let (secret_key, public_key, relinearization_key) = keygen_from_seed(&registered_params, b"bfv-multiply-bound-keygen").unwrap(); let lhs = encrypt_from_seed( &registered_params, &public_key, &[registered_params.plaintext_modulus - 1, 17, 29, 41], b"bfv-multiply-bound-lhs", ) .unwrap(); let rhs = encrypt_from_seed( &registered_params, &public_key, &[3, registered_params.plaintext_modulus - 1, 31, 43], b"bfv-multiply-bound-rhs", ) .unwrap(); let input_bound = exact_fresh_bound(&registered_params).unwrap(); let multiply_bound = bfv_multiply_output_bound( &registered_params, &relinearization_key, input_bound, input_bound, ) .unwrap(); let product = multiply_ciphertexts_rns_exact( &registered_params, &rns_chain, &relinearization_key, &lhs, &rhs, ) .unwrap(); let profile = validate_exact_ciphertext( &registered_params, &secret_key, &product, multiply_bound, "multiply output", ) .unwrap(); assert!( profile.max_abs_residual_multiple <= multiply_bound, "multiply residual {} must fit bound {multiply_bound}", profile.max_abs_residual_multiple ); let small_params = params(); let (_, _, small_relinearization_key) = keygen_from_seed(&small_params, b"bfv-small-multiply-bound-keygen").unwrap(); let small_input_bound = exact_fresh_bound(&small_params).unwrap(); bfv_multiply_output_bound( &small_params, &small_relinearization_key, small_input_bound, small_input_bound, ) .assert_err("multiply output residual bound"); let malformed_relinearization_key = test_relinearization_key(Vec::new()); bfv_multiply_output_bound( &small_params, &malformed_relinearization_key, small_input_bound, small_input_bound, ) .assert_err("multiply output residual bound"); bfv_multiply_output_bound( &registered_params, &malformed_relinearization_key, input_bound, input_bound, ) .assert_err("relinearization key"); });
bfv_logical_case!(#[test] sync affine_circuit_residual_bounds_track_weighted_public_rows, "affine_circuit_residual_bounds_track_weighted_public_rows", 126, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "87e77697bc3b1cc04344011e5aed0e1d8274fb242a9559c2363214a9e7f29eb2", "42557009bc4047abf24c73bc634ab4b1078e1acbfb6f88b68fddcd42c0fd4a93", 3 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-affine-bound-keygen").unwrap(); let inputs = vec![ encrypt_from_seed(&params, &public_key, &[5], b"bfv-affine-bound-input-a").unwrap(), encrypt_from_seed(&params, &public_key, &[11], b"bfv-affine-bound-input-b").unwrap(), ]; let input_bound = exact_fresh_bound(&params).unwrap(); let circuit = test_affine_circuit(vec![vec![3, 4], vec![7, 2], vec![0, 0]], vec![9, 1, 123]); let bounds = bfv_affine_circuit_output_bounds(&params, &circuit, &[input_bound, input_bound]).unwrap(); assert_eq!(bounds, vec![input_bound * 7, input_bound * 9, 0]); let outputs = evaluate_affine_circuit(&params, &circuit, &inputs).unwrap(); assert_eq!(outputs.len(), bounds.len()); let expected_plaintexts = [68, 58, 123]; for (index, (output, &bound)) in outputs.iter().zip(&bounds).enumerate() { let profile = validate_exact_ciphertext( &params, &secret_key, output, bound, &format!("affine output[{index}]"), ) .unwrap(); assert_eq!(profile.plaintext[0], expected_plaintexts[index]); } bfv_affine_circuit_output_bounds(&params, &circuit, &[input_bound]) .assert_err("expected 1 inputs"); let capacity = centered_residual_multiple_capacity(&params); bfv_affine_circuit_output_bounds(&params, &circuit, &[capacity + 1, input_bound]) .assert_err("affine input[0]"); let over_capacity_circuit = test_affine_circuit(vec![vec![2, 1]], vec![0]); bfv_affine_circuit_output_bounds(&params, &over_capacity_circuit, &[capacity, 0]) .assert_err("affine output[0]"); let invalid_weight = test_affine_circuit(vec![vec![params.plaintext_modulus]], vec![0]); bfv_affine_circuit_output_bounds(&params, &invalid_weight, &[capacity + 1]) .assert_err("affine input[0]"); bfv_affine_circuit_output_bounds(&params, &invalid_weight, &[0]) .assert_err("exceeds plaintext modulus"); });
bfv_logical_case!(#[test] sync bounded_noise_affine_circuit_tracks_weighted_public_rows, "bounded_noise_affine_circuit_tracks_weighted_public_rows", 127, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "01f2763565632aa1a8cbc8e871e420a912d23048044ca7c3712804f0a548eb97", "88adb1c92df19c0161f2fa7abeb8cc7612d5fb88d06754190cb45f895d7e12f5", 5 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-bounded-affine-bound-keygen").unwrap(); let inputs = vec![ encrypt_bounded_noise_from_seed( &params, &public_key, &[5], b"bfv-bounded-affine-bound-input-a", ) .unwrap(), encrypt_bounded_noise_from_seed( &params, &public_key, &[11], b"bfv-bounded-affine-bound-input-b", ) .unwrap(), ]; let input_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let circuit = test_affine_circuit(vec![vec![3, 4], vec![7, 2], vec![0, 0]], vec![9, 1, 123]); let bounds = bounded_affine_output_bounds(&params, &circuit, &[input_bound, input_bound]).unwrap(); assert_eq!(bounds, vec![input_bound * 7, input_bound * 9, 0]); let direct_outputs = evaluate_affine_circuit_bounded_noise_rns_exact(&params, &chain, &circuit, &inputs) .unwrap(); let outputs = evaluate_affine_circuit_bounded_noise_registered_rns_exact(&params, &circuit, &inputs) .unwrap(); assert_eq!(direct_outputs, outputs); let mut manual_registered_outputs = Vec::with_capacity(circuit.weights.len()); for (row, &bias) in circuit.weights.iter().zip(&circuit.bias) { let mut accumulator = zero_ciphertext(&params); for (ciphertext, &weight) in inputs.iter().zip(row) { let weighted = multiply_plain_scalar_bounded_noise_registered_rns_exact( &params, ciphertext, weight, ) .unwrap(); accumulator = add_ciphertexts_bounded_noise_registered_rns_exact( &params, &accumulator, &weighted, ) .unwrap(); } manual_registered_outputs.push( add_plain_scalar_bounded_noise_registered_rns_exact(&params, &accumulator, bias) .unwrap(), ); } assert_eq!(outputs, manual_registered_outputs); assert_eq!(outputs.len(), bounds.len()); let expected_plaintexts = [68, 58, 123]; for (index, (output, &bound)) in outputs.iter().zip(&bounds).enumerate() { let profile = validate_ciphertext_bounded_noise( &params, &secret_key, output, bound, &format!("bounded affine output[{index}]"), ) .unwrap(); assert_eq!(profile.plaintext[0], expected_plaintexts[index]); } bounded_affine_output_bounds(&params, &circuit, &[input_bound]).assert_err("expected 1 inputs"); let capacity = rounded_plaintext_decoding_capacity(&params).unwrap(); bounded_affine_output_bounds(&params, &circuit, &[capacity + 1, input_bound]) .assert_err("bounded-noise affine input[0]"); let over_capacity_circuit = test_affine_circuit(vec![vec![2, 1]], vec![0]); bounded_affine_output_bounds(&params, &over_capacity_circuit, &[capacity, 0]) .assert_err("bounded-noise affine output[0]"); let invalid_weight = test_affine_circuit(vec![vec![params.plaintext_modulus]], vec![0]); bounded_affine_output_bounds(&params, &invalid_weight, &[capacity + 1]) .assert_err("bounded-noise affine input[0]"); bounded_affine_output_bounds(&params, &invalid_weight, &[input_bound]) .assert_err("exceeds plaintext modulus"); let mut unregistered_params = params; unregistered_params.decomposition_base_log = unregistered_params.decomposition_base_log.saturating_add(1); let malformed_input = test_ciphertext(Vec::new(), Vec::new()); evaluate_affine_circuit_bounded_noise_registered_rns_exact( &unregistered_params, &circuit, &[malformed_input], ) .assert_err("not registered"); });
bfv_logical_case!(#[test] sync affine_execution_preflights_public_circuit_before_ciphertext_shapes, "affine_execution_preflights_public_circuit_before_ciphertext_shapes", 128, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "656fab901258447d4fb2a231f74877e735087214a7dac02ab1ae812d3e426699", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let malformed_input = test_ciphertext(Vec::new(), Vec::new()); let exact_params = params(); let invalid_exact_circuit = test_affine_circuit(vec![vec![exact_params.plaintext_modulus]], vec![0]); evaluate_affine_circuit( &exact_params, &invalid_exact_circuit, core::slice::from_ref(&malformed_input), ) .assert_err("exceeds plaintext modulus"); let registered_params = ram_lfe_bfv_parameters_v1(); let registered_chain = registered_bfv_rns_modulus_chain(&registered_params).unwrap(); let malformed_chain = BfvRnsModulusChain { moduli: Vec::new() }; let invalid_registered_circuit = test_affine_circuit(vec![vec![registered_params.plaintext_modulus]], vec![0]); assert_errors_contain!( "exceeds plaintext modulus"; evaluate_affine_circuit_registered_rns_exact( &registered_params, &invalid_registered_circuit, core::slice::from_ref(&malformed_input), ), evaluate_affine_circuit_bounded_noise_rns_exact( &registered_params, &registered_chain, &invalid_registered_circuit, core::slice::from_ref(&malformed_input), ), evaluate_affine_circuit_bounded_noise_rns_exact( &registered_params, &malformed_chain, &invalid_registered_circuit, core::slice::from_ref(&malformed_input), ), evaluate_affine_circuit_bounded_noise_registered_rns_exact( &registered_params, &invalid_registered_circuit, core::slice::from_ref(&malformed_input), ), ); });
bfv_logical_case!(#[test] sync error_sampler_uses_plaintext_modulus_multiples, "error_sampler_uses_plaintext_modulus_multiples", 129, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "cdd91fd0677d94857ffe215833bee6af7561409b075ee48f1bd25e1f4916e863", "01ead4d055ac19ea8f39d233cb03a6bd0c1f6b88fa21dece48a3b3ee38c856ce", 3 => { let params = params(); let mut rng = derive_rng(b"bfv-error-sampler", b"plaintext-multiple"); let error = sample_error_poly(&params, &mut rng); assert!(error.iter().any(|&coefficient| coefficient != 0)); for coefficient in error { assert!( [ 0, params.plaintext_modulus, params.ciphertext_modulus - params.plaintext_modulus ] .contains(&coefficient), "unexpected error coefficient {coefficient}" ); assert_eq!(coefficient % params.plaintext_modulus, 0); } });
bfv_logical_case!(#[test] sync homomorphic_addition_matches_plaintext, "homomorphic_addition_matches_plaintext", 130, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "99345a9a01df2365c61a35c9731a60d5bb7a8c028ae770edf9f9e108fa5373b0", "d2bf6b87d3611e62310d92fd76b7d15eaf28781027cdd751469df8077ee15fac", 1 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-add-keygen").unwrap(); let lhs = encrypt_from_seed(&params, &public_key, &[17], b"bfv-add-left").unwrap(); let rhs = encrypt_from_seed(&params, &public_key, &[29], b"bfv-add-right").unwrap(); let sum = add_ciphertexts(&params, &lhs, &rhs).unwrap(); let plaintext = decrypt(&params, &secret_key, &sum).unwrap(); assert_eq!(plaintext[0], 46); });
bfv_logical_case!(#[test] sync bootstrap_refresh_preserves_plaintext_and_changes_ciphertext, "bootstrap_refresh_preserves_plaintext_and_changes_ciphertext", 131, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a7aeabde0fe666f6b21a04fbc6edff7cd78beadf3cc07a0431d198934f7e26c8", "d7b2816fa3a2794ea0a84c87cb0d12623785d9a5e5cc922b4a0f949de722d811", 2 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-bootstrap-keygen").unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &[77], b"bfv-bootstrap-input-ciphertext", ) .unwrap(); let bootstrap_key = bootstrap_key_from_seed( &params, &public_key, "bootstrap-refresh-key", b"bfv-bootstrap-zero-refresh", ) .unwrap(); let refreshed = bootstrap_ciphertext(&params, &bootstrap_key, &ciphertext).unwrap(); assert_ne!(refreshed, ciphertext); let plaintext = decrypt(&params, &secret_key, &refreshed).unwrap(); assert_eq!(plaintext[0], 77); let mut placeholder_public_key_digest = bootstrap_key.clone(); placeholder_public_key_digest.public_key_digest = Some(Hash::new(b"replace before production")); bootstrap_ciphertext(&params, &placeholder_public_key_digest, &ciphertext) .assert_err("placeholder"); });
bfv_logical_case!(#[test] sync bootstrap_refresh_uses_round_specific_public_material, "bootstrap_refresh_uses_round_specific_public_material", 132, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "0fd9b4f832b2c59ac66d2d17567a1dd18bcd392c52e37ac1e097eb3d53a3b185", "930e800d56a571610539c5edc07d7c9b6c81ba1a11ac4456c70c2261eda4006f", 8 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-bootstrap-round-keygen").unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &[91], b"bfv-bootstrap-round-input-ciphertext", ) .unwrap(); let bootstrap_key = exact_bootstrap_key_from_seed( &params, &public_key, "bootstrap-refresh-key", 2, b"bfv-bootstrap-round-refresh", ) .unwrap(); assert_eq!(bootstrap_key.mode, BfvBootstrapKeyMode::RefreshOnlyV1); assert_eq!(bootstrap_key.round_refreshes.len(), 2); assert_eq!(bootstrap_key.zero_refresh, bootstrap_key.round_refreshes[0]); assert_ne!( bootstrap_key.round_refreshes[0], bootstrap_key.round_refreshes[1] ); let first = bootstrap_ciphertext_round(&params, &bootstrap_key, &ciphertext, 0).unwrap(); let second = bootstrap_ciphertext_round(&params, &bootstrap_key, &first, 1).unwrap(); let multi_round = bootstrap_ciphertext_rounds(&params, &bootstrap_key, &ciphertext, 2).unwrap(); let repeated_first = bootstrap_ciphertext_round(&params, &bootstrap_key, &first, 0).unwrap(); let err = bootstrap_ciphertext_round(&params, &bootstrap_key, &ciphertext, 2).unwrap_err(); assert_eq!(multi_round, second); assert_ne!(second, repeated_first); assert!(err.to_string().contains("round index 2")); bootstrap_ciphertext_rounds(&params, &bootstrap_key, &ciphertext, 0) .assert_err("at least one round"); bootstrap_ciphertext_rounds(&params, &bootstrap_key, &ciphertext, 3) .assert_err("max_refresh_rounds"); let mut mismatched_zero_refresh = bootstrap_key.clone(); mismatched_zero_refresh.zero_refresh = mismatched_zero_refresh.round_refreshes[1].clone(); bootstrap_ciphertext_round(&params, &mismatched_zero_refresh, &ciphertext, 0) .assert_err("zero_refresh must match round_refreshes[0]"); let mut duplicated_round_refresh = bootstrap_key.clone(); duplicated_round_refresh.round_refreshes[1] = duplicated_round_refresh.round_refreshes[0].clone(); assert_errors_contain!( "duplicate round refresh ciphertext"; bootstrap_ciphertext_rounds(&params, &duplicated_round_refresh, &ciphertext, 2), bfv_bootstrap_key_refresh_output_bound( &params, &duplicated_round_refresh, 0, 2, ), ); let all_zero_refresh = zero_ciphertext(&params); let mut inert_zero_refresh = bootstrap_key.clone(); inert_zero_refresh.zero_refresh = all_zero_refresh.clone(); inert_zero_refresh.round_refreshes[0] = all_zero_refresh.clone(); validate_bootstrap_key(&params, &inert_zero_refresh).unwrap(); assert_errors_contain!( "bootstrap key zero_refresh must not be an all-zero ciphertext"; validate_bootstrap_key_zero_refreshes(&params, &secret_key, &inert_zero_refresh), bootstrap_ciphertext_round(&params, &inert_zero_refresh, &ciphertext, 0), bfv_bootstrap_key_refresh_output_bound( &params, &inert_zero_refresh, 0, 1, ), ); let mut inert_second_round = bootstrap_key.clone(); inert_second_round.round_refreshes[1] = all_zero_refresh; validate_bootstrap_key(&params, &inert_second_round).unwrap(); bootstrap_ciphertext_rounds(&params, &inert_second_round, &ciphertext, 2) .assert_err("bootstrap key round_refreshes[1] must not be an all-zero ciphertext"); assert_eq!(decrypt(&params, &secret_key, &second).unwrap()[0], 91); });
bfv_logical_case!(#[test] sync bootstrap_full_mode_requires_circuit_material, "bootstrap_full_mode_requires_circuit_material", 133, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e4f91c3a081cf1155bdb7e97805209d30dba1d52f97fb39cc53c29e47116d6c9", "1c6b981686a8c17442a5c051a3e66fcd418151133f34cd6f7870fe222d66c7d0", 1 => { fn assert_full_mode_rejected<T>(result: Result<T, BfvError>, context: &str) { let Err(err) = result else { panic!("{context}"); }; assert!( err.to_string() .contains("full BFV bootstrap key mode requires bootstrapping circuit material"), "unexpected error: {err}" ); } let params = params(); let (_, public_key, _) = keygen_from_seed(&params, b"bfv-bootstrap-mode-keygen").unwrap(); let bootstrap_key = bootstrap_key_without_material(&params, &public_key, "bootstrap-mode-key"); let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); assert_full_mode_rejected( bootstrap_ciphertext_round(&params, &bootstrap_key, &malformed_ciphertext, 0), "full bootstrap mode must not run the refresh bridge", ); assert_full_mode_rejected( bootstrap_ciphertext_round(&params, &bootstrap_key, &malformed_ciphertext, 1), "full bootstrap mode must reject before invalid round index", ); assert_full_mode_rejected( bootstrap_ciphertext_rounds(&params, &bootstrap_key, &malformed_ciphertext, 0), "full bootstrap mode must reject before zero-round requests", ); assert_full_mode_rejected( bfv_bootstrap_key_refresh_output_bound( &params, &bootstrap_key, centered_residual_multiple_capacity(&params) + 1, 0, ), "full bootstrap mode must reject before exact bootstrap bound metadata", ); let rns_params = rns_exact_params(); let (_, rns_public_key, _) = keygen_from_seed(&rns_params, b"bfv-bootstrap-mode-rns-keygen").unwrap(); let rns_bootstrap_key = bootstrap_key_without_material(&rns_params, &rns_public_key, "bootstrap-mode-rns-key"); let rns_chain = rns_exact_chain(); assert_full_mode_rejected( bootstrap_ciphertext_rns_exact_round( &rns_params, &rns_chain, &rns_bootstrap_key, &malformed_ciphertext, 1, ), "full bootstrap mode must reject before invalid RNS round index", ); let bounded_params = bounded_multiply_params(); let (_, bounded_public_key) = keygen_bounded_noise_from_seed(&bounded_params, b"bfv-bootstrap-mode-bounded-keygen") .unwrap(); let bounded_bootstrap_key = bootstrap_key_without_material( &bounded_params, &bounded_public_key, "bootstrap-mode-bounded-key", ); assert_full_mode_rejected( bootstrap_ciphertext_bounded_noise_round( &bounded_params, &bounded_bootstrap_key, &malformed_ciphertext, 1, ), "full bounded bootstrap mode must reject before invalid round index", ); assert_full_mode_rejected( bounded_bootstrap_output_bound( &bounded_params, &bounded_bootstrap_key, rounded_plaintext_decoding_capacity(&bounded_params).unwrap() + 1, 0, ), "full bounded bootstrap mode must reject before bounded output-bound metadata", ); let bounded_chain = bounded_multiply_chain(); assert_full_mode_rejected( bootstrap_ciphertext_bounded_noise_rns_basis_extension_exact_rounds( &bounded_params, &bounded_chain, &bounded_chain, &bounded_bootstrap_key, &malformed_ciphertext, 0, ), "full bounded bootstrap mode must reject before basis-extension zero-round requests", ); assert_full_mode_rejected( exact_bootstrap_statement_digest(&params, &public_key, &bootstrap_key).map(|_| ()), "full bootstrap mode must not produce a refresh proof statement", ); assert_full_mode_rejected( bounded_bootstrap_statement_digest(&params, &public_key, &bootstrap_key).map(|_| ()), "full bootstrap mode must not produce a bounded-noise refresh proof statement", ); });
bfv_logical_case!(#[test] sync evaluation_key_bundle_rejects_full_bootstrap_mode, "evaluation_key_bundle_rejects_full_bootstrap_mode", 134, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "0a3b1910ac42736a1849ff3703a484eb27b44ae899100d2343edaeab722a11b0", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let bootstrap_seed = b"bfv-bootstrap-mode-bundle-refresh"; let bootstrap_key = bootstrap_key_without_material( &material.params, &material.public_key, "bootstrap-mode-bundle-key", ); let bundle = test_evaluation_key_bundle( material.relinearization_key.clone(), vec![material.rotation_key.clone()], vec![material.galois_key.clone()], Some(bootstrap_key), ); let expected = "full BFV bootstrap key mode requires bootstrapping circuit material"; assert_errors_contain!( expected; bundle.validate(&material.params), bundle.digest(&material.params), ); let rotation_transcripts = [test_rotation_transcript(1, b"bfv-eval-key-rotation")]; let bootstrap_transcript = Some(test_bootstrap_transcript( "bootstrap-mode-bundle-key", 1, bootstrap_seed, )); assert_errors_contain!( expected; bundle.bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &material.params, &material.public_key, &rotation_transcripts, bootstrap_transcript, ), bundle.bounded_noise_bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &material.params, &material.public_key, &rotation_transcripts, bootstrap_transcript, ), bundle .full_bootstrap_material_proof_statement_digest(&material.params, &material.public_key), ); let mut malformed_key_id_bundle = bundle; malformed_key_id_bundle .bootstrap_key .as_mut() .unwrap() .key_id .clear(); let metadata_expected = "bootstrap key id"; assert_errors_contain!( metadata_expected; malformed_key_id_bundle.validate(&material.params), malformed_key_id_bundle.digest(&material.params), ); });
bfv_logical_case!(#[test] sync full_bootstrap_material_proof_statement_digest_binds_governance_inventory, "full_bootstrap_material_proof_statement_digest_binds_governance_inventory", 135, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5eef8d09a92b8926ee49b18062481431715169b903a737a0c144c1b443b4cce3", "24402b257c1e00abb31676b419385b91237653a8e51f5ee950d6f33003908497", 21 => { let params = ram_lfe_bfv_parameters_v1(); let (_, public_key, relinearization_key) = keygen_from_seed(&params, b"bfv-full-bootstrap-proof-keygen").unwrap(); let artifacts = sample_bootstrap_artifacts(&params); let full_bootstrap_material = sample_material_for_artifacts(&params, &artifacts); let full_bootstrap_key = full_bootstrap_key_from_material_v1( &params, &public_key, "full-bootstrap-proof-key", full_bootstrap_material.clone(), ) .unwrap(); let bundle = test_bootstrap_bundle(relinearization_key.clone(), full_bootstrap_key.clone()); let statement_digest = bundle .full_bootstrap_material_proof_statement_digest(&params, &public_key) .unwrap() .unwrap(); statement_digest.assert_digest_eq( bundle .full_bootstrap_material_proof_statement_digest(&params, &public_key) .unwrap() .unwrap(), ); let evaluation_key_digest = bundle.digest(&params).unwrap(); let evaluation_key_bytes = norito::to_bytes(&bundle).unwrap(); assert_eq!( decode_bfv_evaluation_key_bundle_bytes_v1(&params, &evaluation_key_bytes).unwrap(), bundle ); assert_eq!( bfv_evaluation_key_bundle_digest_from_bytes_v1(&params, &evaluation_key_bytes).unwrap(), evaluation_key_digest ); assert_eq!( bfv_evaluation_key_bundle_and_digest_from_bytes_v1(&params, &evaluation_key_bytes).unwrap(), (bundle.clone(), evaluation_key_digest) ); let statement_material = BfvFullBootstrapMaterialProofStatementMaterial { version: BFV_FULL_BOOTSTRAP_MATERIAL_PROOF_STATEMENT_MATERIAL_VERSION_V1, field_count: BFV_FULL_BOOTSTRAP_MATERIAL_PROOF_STATEMENT_MATERIAL_FIELD_COUNT_V1, params, public_key: public_key.clone(), evaluation_key_digest, bootstrap_key_id: "full-bootstrap-proof-key".to_owned(), bootstrap_key_mode: BfvBootstrapKeyMode::FullBootstrapV1, max_refresh_rounds: 0, full_bootstrap_material_digest: circuit_material_digest(&params, &full_bootstrap_material) .unwrap(), }; statement_digest.assert_digest_eq(hash_pair( BFV_FULL_BOOTSTRAP_MATERIAL_PROOF_STATEMENT_DOMAIN, &norito::to_bytes(&statement_material).unwrap(), )); let proof_input = material_input(&params, &public_key, &bundle, &artifacts).unwrap(); assert_eq!( proof_input.version, BFV_FULL_BOOTSTRAP_MATERIAL_PROOF_INPUT_MATERIAL_VERSION_V1 ); assert_eq!( proof_input.field_count, BFV_FULL_BOOTSTRAP_MATERIAL_PROOF_INPUT_MATERIAL_FIELD_COUNT_V1 ); assert_eq!(proof_input.params, params); assert_eq!(proof_input.public_key, public_key); assert_eq!(proof_input.evaluation_keys, bundle); assert_eq!(proof_input.artifact_bundle, artifacts); assert_eq!(proof_input.statement_hash, statement_digest); validate_material_proof_input(&proof_input).unwrap(); validate_material_input_for_artifacts(&params, &public_key, &bundle, &artifacts, &proof_input) .unwrap(); let proof_input_bytes = norito::to_bytes(&proof_input).unwrap(); let proof_input_digest = material_proof_digest(&proof_input).unwrap(); proof_input_digest.assert_digest_eq(hash_pair( BFV_FULL_BOOTSTRAP_MATERIAL_PROOF_INPUT_MATERIAL_DIGEST_DOMAIN, &proof_input_bytes, )); assert_eq!( decode_material_input_bytes(&proof_input_bytes).unwrap(), proof_input ); let public_key_bytes = norito::to_bytes(&public_key).unwrap(); let artifact_bytes = norito::to_bytes(&artifacts).unwrap(); let public_key_digest = bfv_public_key_digest_from_bytes_v1(&params, &public_key_bytes).unwrap(); let artifact_digest = artifact_bundle_digest_from_bytes(&params, &full_bootstrap_material, &artifact_bytes) .unwrap(); let admitted = admit_material_input( &params, &public_key_bytes, &evaluation_key_bytes, &artifact_bytes, &proof_input_bytes, ) .unwrap(); assert_eq!(admitted.public_key, public_key); assert_eq!(admitted.evaluation_keys, bundle); assert_eq!(admitted.artifacts, artifacts); assert_eq!(admitted.proof_input, proof_input); assert_eq!(admitted.digests.public_key, public_key_digest); assert_eq!(admitted.digests.evaluation_keys, evaluation_key_digest); assert_eq!(admitted.digests.artifacts, artifact_digest); assert_eq!(admitted.digests.proof_input, proof_input_digest); let compressed_evaluation_keys = norito::to_compressed_bytes(&bundle, Some(norito::CompressionConfig::default())).unwrap(); let _: BfvEvaluationKeyBundle = norito::decode_from_bytes(&compressed_evaluation_keys).unwrap(); decode_bfv_evaluation_key_bundle_bytes_v1(&params, &compressed_evaluation_keys) .assert_err("canonical v1 bytes"); let compressed_input = norito::to_compressed_bytes(&proof_input, Some(norito::CompressionConfig::default())) .unwrap(); let _: MaterialProofInput = norito::decode_from_bytes(&compressed_input).unwrap(); decode_material_input_bytes(&compressed_input).assert_err("canonical v1 bytes"); admit_material_input( &params, &public_key_bytes, &evaluation_key_bytes, &artifact_bytes, &compressed_input, ) .assert_err("canonical v1 bytes"); let (_, wrong_public_key, _) = keygen_from_seed( &params, b"bfv-full-bootstrap-material-governance-wrong-public-key", ) .unwrap(); let wrong_public_key_bytes = norito::to_bytes(&wrong_public_key).unwrap(); admit_material_input( &params, &wrong_public_key_bytes, &evaluation_key_bytes, &artifact_bytes, &proof_input_bytes, ) .assert_err("public-key digest"); bundle .full_bootstrap_material_proof_statement_digest(&params, &wrong_public_key) .assert_err("public-key digest"); let mut aliased_statement = proof_input.clone(); aliased_statement.statement_hash = full_bootstrap_material.proof_key_pair_commitment; validate_material_proof_input(&aliased_statement) .assert_err("must be distinct from proof-key pair commitment"); material_proof_digest(&aliased_statement) .assert_err("must be distinct from proof-key pair commitment"); let mut stale_artifacts = proof_input.clone(); stale_artifacts .artifact_bundle .accumulator .extend_from_slice(b"stale artifact witness"); validate_material_proof_input(&stale_artifacts).assert_err("artifact bundle failed validation"); let mut placeholder_statement = proof_input.clone(); placeholder_statement.statement_hash = Hash::new(b"not for production"); validate_material_proof_input(&placeholder_statement).assert_err("placeholder"); let missing_material_bundle = test_relinearization_bundle(relinearization_key.clone()); validate_material_input_for_artifacts( &params, &public_key, &missing_material_bundle, &artifacts, &proof_input, ) .assert_err("requires governed FullBootstrapV1 material"); let refresh_key = exact_bootstrap_key_from_seed( &params, &public_key, "full-bootstrap-proof-key", 1, b"bfv-full-bootstrap-proof-refresh", ) .unwrap(); let refresh_bundle = test_bootstrap_bundle(relinearization_key.clone(), refresh_key); assert_eq!( refresh_bundle .full_bootstrap_material_proof_statement_digest(&params, &public_key) .unwrap(), None ); assert_eq!( missing_material_bundle .full_bootstrap_material_proof_statement_digest(&params, &public_key) .unwrap(), None ); let mut mixed_mode_key = full_bootstrap_key; mixed_mode_key.max_refresh_rounds = 1; validate_bootstrap_key_admission_shape_metadata(&params, &mixed_mode_key) .assert_err("max_refresh_rounds to 0"); let mut drifted_material_bundle = bundle.clone(); drifted_material_bundle .bootstrap_key .as_mut() .unwrap() .full_bootstrap_material .as_mut() .unwrap() .accumulator_digest = Hash::new(b"bfv-full-bootstrap-proof-drifted-accumulator"); statement_digest.assert_digest_ne( drifted_material_bundle .full_bootstrap_material_proof_statement_digest(&params, &public_key) .unwrap() .unwrap(), ); let mut drifted_evaluation_keys = bundle; drifted_evaluation_keys.relinearization_key.entries[0].b[0] = add_mod_u64( drifted_evaluation_keys.relinearization_key.entries[0].b[0], 1, params.ciphertext_modulus, ); statement_digest.assert_digest_ne( drifted_evaluation_keys .full_bootstrap_material_proof_statement_digest(&params, &public_key) .unwrap() .unwrap(), ); validate_material_input_for_artifacts( &params, &public_key, &drifted_evaluation_keys, &artifacts, &proof_input, ) .assert_err("caller artifacts"); });

bfv_logical_case!(#[test] sync evaluation_key_bundle_binds_full_bootstrap_material_but_direct_execution_requires_artifacts, "evaluation_key_bundle_binds_full_bootstrap_material_but_direct_execution_requires_artifacts", 136, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e23e534174bc2d15d507563e6eb35fe147e512536f45efd671104fe8b8226d0c", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let (_secret_key, public_key, relinearization_key) = keygen_from_seed(&params, b"bfv-full-bootstrap-material-keygen").unwrap(); let refresh_bootstrap_key = exact_bootstrap_key_from_seed( &params, &public_key, "full-bootstrap-material-key", 1, b"bfv-full-bootstrap-material-refresh", ) .unwrap(); let material = sample_bootstrap_material(&params); let bootstrap_key = full_bootstrap_key_from_material_v1( &params, &public_key, "full-bootstrap-material-key", material.clone(), ) .unwrap(); let bundle = test_bootstrap_bundle(relinearization_key, bootstrap_key.clone()); bundle.validate(&params).unwrap(); let mut missing_public_key_digest_bundle = bundle.clone(); missing_public_key_digest_bundle .bootstrap_key .as_mut() .unwrap() .public_key_digest = None; missing_public_key_digest_bundle .validate(&params) .assert_err("public-key digest"); let digest = bundle.digest(&params).unwrap(); bundle .refresh_transcript_digest(&params, &public_key, &[], None) .unwrap(); bundle .bounded_noise_refresh_transcript_digest(&params, &public_key, &[], None) .unwrap(); assert_errors_contain!( "full-bootstrap material proof statements"; bundle.bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &params, &public_key, &[], None, ), bundle.bounded_noise_bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &params, &public_key, &[], None, ), ); let (_, other_public_key, _) = keygen_from_seed(&params, b"bfv-full-bootstrap-material-other-public-key").unwrap(); assert_errors_contain!( "public-key digest"; bundle.refresh_transcript_digest(&params, &other_public_key, &[], None), bundle.bounded_noise_refresh_transcript_digest(&params, &other_public_key, &[], None), ); bundle .refresh_transcript_digest( &params, &public_key, &[], Some(test_bootstrap_transcript( "full-bootstrap-material-key", 1, b"bfv-full-bootstrap-material-refresh", )), ) .assert_err("must not carry deterministic zero-refresh transcript seeds"); let full_bootstrap_zero_refresh_transcript = Some(test_bootstrap_transcript( "full-bootstrap-material-key", 1, b"bfv-full-bootstrap-material-refresh", )); assert_errors_contain!( "must not carry deterministic zero-refresh transcript seeds"; bundle.bounded_noise_refresh_transcript_digest( &params, &public_key, &[], full_bootstrap_zero_refresh_transcript, ), bundle.bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &params, &public_key, &[], full_bootstrap_zero_refresh_transcript, ), bundle.bounded_noise_bootstrap_key_zero_refresh_proof_statement_digest_for_transcript( &params, &public_key, &[], full_bootstrap_zero_refresh_transcript, ), ); let mut drifted_bundle = bundle.clone(); drifted_bundle .bootstrap_key .as_mut() .unwrap() .full_bootstrap_material .as_mut() .unwrap() .accumulator_digest = Hash::new(b"drifted-full-bootstrap-accumulator"); digest.assert_digest_ne(drifted_bundle.digest(&params).unwrap()); let refresh_only_material = BfvEvaluationKeyBundle { bootstrap_key: Some(BfvBootstrapKey { mode: BfvBootstrapKeyMode::RefreshOnlyV1, full_bootstrap_material: Some(material.clone()), ..refresh_bootstrap_key.clone() }), ..bundle.clone() }; refresh_only_material .validate(&params) .assert_err("must not carry full bootstrapping circuit material"); let ciphertext = encrypt_from_seed( &params, &public_key, &[42], b"bfv-full-bootstrap-material-input", ) .unwrap(); validate_execution_preflight(&params, &bootstrap_key, &ciphertext).unwrap(); let all_zero_full_bootstrap_input = zero_ciphertext(&params); assert_call_errors_contain!( "all-zero"; ( &params, &bootstrap_key, &all_zero_full_bootstrap_input, ); validate_execution_preflight, exact_full_bootstrap, bounded_full_bootstrap, ); let mut missing_public_key_digest_key = bootstrap_key.clone(); missing_public_key_digest_key.public_key_digest = None; assert_call_errors_contain!( "requires public-key digest"; ( &params, &missing_public_key_digest_key, &ciphertext, ); validate_execution_preflight, exact_full_bootstrap, ); assert_errors_contain!( "requires public-key digest"; bfv_full_bootstrap_output_residual_multiple_bound_v1( &params, &missing_public_key_digest_key, 1, ), bounded_full_bootstrap( &params, &missing_public_key_digest_key, &ciphertext, ), bounded_output_bound( &params, &missing_public_key_digest_key, 1, ), ); let mut placeholder_public_key_digest_key = bootstrap_key.clone(); placeholder_public_key_digest_key.public_key_digest = Some(Hash::new(b"replace before production")); assert_call_errors_contain!( "placeholder"; ( &params, &placeholder_public_key_digest_key, &ciphertext, ); validate_execution_preflight, exact_full_bootstrap, ); assert_errors_contain!( "placeholder"; bfv_full_bootstrap_output_residual_multiple_bound_v1( &params, &placeholder_public_key_digest_key, 1, ), bounded_full_bootstrap( &params, &placeholder_public_key_digest_key, &ciphertext, ), bounded_output_bound( &params, &placeholder_public_key_digest_key, 1, ), ); let full_bootstrap_material = bootstrap_key.full_bootstrap_material.as_ref().unwrap(); let full_bootstrap_material_digest = circuit_material_digest(&params, full_bootstrap_material).unwrap(); let material_implied_artifact_bundle_digest = artifact_bundle_digest_from_material(&params, full_bootstrap_material).unwrap(); let governed_evaluator_artifact_set_digest = evaluator_artifacts_digest_from_material(&params, full_bootstrap_material).unwrap(); for (alias_digest, expected) in [ ( full_bootstrap_material.parameter_digest, "public-key digest must be distinct from parameter digest", ), ( full_bootstrap_material.proof_key_pair_commitment, "public-key digest must be distinct from proof-key pair commitment", ), ( full_bootstrap_material_digest, "public-key digest must be distinct from full-bootstrap material digest", ), ( material_implied_artifact_bundle_digest, "public-key digest must be distinct from artifact bundle digest", ), ( governed_evaluator_artifact_set_digest, "public-key digest must be distinct from evaluator artifact set digest", ), ] { let mut aliased_public_key_digest_key = bootstrap_key.clone(); aliased_public_key_digest_key.public_key_digest = Some(alias_digest); validate_execution_preflight(&params, &aliased_public_key_digest_key, &ciphertext) .assert_err(expected); } assert_errors_contain!( "requires governed full-bootstrap circuit artifacts"; exact_full_bootstrap(&params, &bootstrap_key, &ciphertext), ); assert_call_errors_contain!( "requires governed full-bootstrap circuit artifacts"; ( &params, &bootstrap_key, 1, ); bfv_full_bootstrap_output_residual_multiple_bound_v1, bounded_output_bound, ); let refresh_only_key = BfvBootstrapKey { mode: BfvBootstrapKeyMode::RefreshOnlyV1, full_bootstrap_material: None, ..bootstrap_key.clone() }; validate_execution_preflight(&params, &refresh_only_key, &ciphertext) .assert_err("requires FullBootstrapV1 bootstrap key"); let mut drifted_material_key = bootstrap_key.clone(); drifted_material_key .full_bootstrap_material .as_mut() .unwrap() .parameter_digest = Hash::new(b"wrong-full-bootstrap-execution-parameter"); assert_call_errors_contain!( "parameter digest"; ( &params, &drifted_material_key, &ciphertext, ); validate_execution_preflight, exact_full_bootstrap, ); assert_errors_contain!( "parameter digest"; bfv_full_bootstrap_output_residual_multiple_bound_v1(&params, &drifted_material_key, 1), bounded_full_bootstrap( &params, &drifted_material_key, &ciphertext, ), bounded_output_bound(&params, &drifted_material_key, 1), ); let malformed_ciphertext = test_ciphertext(Vec::new(), ciphertext.c1.clone()); validate_execution_preflight(&params, &bootstrap_key, &malformed_ciphertext) .assert_err("ciphertext c0 length"); bfv_full_bootstrap_output_residual_multiple_bound_v1( &params, &bootstrap_key, centered_residual_multiple_capacity(&params) + 1, ) .assert_err("input residual bound"); bounded_output_bound( &params, &bootstrap_key, rounded_plaintext_decoding_capacity(&params).unwrap() + 1, ) .assert_err("input bounded-noise bound"); assert_errors_contain!( "requires governed full-bootstrap circuit artifacts"; bootstrap_ciphertext_rounds(&params, &bootstrap_key, &ciphertext, 1), exact_bootstrap_statement_digest(&params, &public_key, &bootstrap_key), bounded_bootstrap_statement_digest( &params, &public_key, &bootstrap_key, ), ); });
bfv_logical_case!(#[test] sync full_bootstrap_execution_preflight_rejects_encrypted_zero_refresh_material, "full_bootstrap_execution_preflight_rejects_encrypted_zero_refresh_material", 137, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f4ad3fa58b1d87740d6f696b4638719e08b9039ede26d0cedf2a3648bee6ab63", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let (_, public_key, _) = keygen_from_seed(&params, b"bfv-full-bootstrap-invalid-refresh-keygen").unwrap(); let artifacts = sample_bootstrap_artifacts(&params); let material = sample_material_for_artifacts(&params, &artifacts); let bootstrap_key = full_bootstrap_key_from_material_v1( &params, &public_key, "full-bootstrap-invalid-refresh", material, ) .unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &[42], b"bfv-full-bootstrap-invalid-refresh-input", ) .unwrap(); let invalid_refresh = encrypt_from_seed( &params, &public_key, &[0], b"bfv-full-bootstrap-invalid-refresh-mask", ) .unwrap(); let assert_rejects_encrypted_zero_refresh = |bootstrap_key: &BfvBootstrapKey, expected: &str, _label: &str| { validate_execution_preflight(&params, bootstrap_key, &ciphertext).assert_err(expected); validate_execution_artifacts_preflight(&params, bootstrap_key, &ciphertext, &artifacts) .assert_err(expected); exact_full_bootstrap(&params, bootstrap_key, &ciphertext).assert_err(expected); bfv_full_bootstrap_output_residual_multiple_bound_v1(&params, bootstrap_key, 1) .assert_err(expected); bounded_full_bootstrap(&params, bootstrap_key, &ciphertext).assert_err(expected); bounded_output_bound(&params, bootstrap_key, 1).assert_err(expected); }; let mut invalid_zero_refresh_key = bootstrap_key.clone(); invalid_zero_refresh_key.zero_refresh = invalid_refresh.clone(); assert_rejects_encrypted_zero_refresh( &invalid_zero_refresh_key, "zero_refresh material", "full-bootstrap key with encrypted-zero zero_refresh material", ); let mut invalid_round_refresh_key = bootstrap_key; invalid_round_refresh_key.round_refreshes = vec![invalid_refresh]; assert_rejects_encrypted_zero_refresh( &invalid_round_refresh_key, "round refresh material", "full-bootstrap key with encrypted-zero round_refreshes material", ); });
bfv_logical_case!(#[test] sync full_bootstrap_material_serialization_roundtrips_and_digest_binds, "full_bootstrap_material_serialization_roundtrips_and_digest_binds", 138, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "57b1d262e44ee78d885f6d9225196a238d1978f2baef0b1c6da7969af118c7c3", "7c74ffb24045205edbe99f2b28c6e1d4e0bb0b4df4f27490c7e355281611ec3c", 7 => { let params = ram_lfe_bfv_parameters_v1(); let (secret_key, public_key, relinearization_key) = keygen_from_seed(&params, b"bfv-full-bootstrap-serialization-keygen").unwrap(); let bootstrap_key = exact_bootstrap_key_from_seed( &params, &public_key, "full-bootstrap-serialization", 1, b"bfv-full-bootstrap-serialization-refresh", ) .unwrap(); let refresh_bytes = norito::to_bytes(&bootstrap_key).unwrap(); let decoded_refresh = norito::decode_from_bytes::<BfvBootstrapKey>(&refresh_bytes).unwrap(); assert_eq!(decoded_refresh.full_bootstrap_material, None); assert_eq!(decoded_refresh, bootstrap_key); validate_bootstrap_key(&params, &decoded_refresh).unwrap(); let material = sample_bootstrap_material(&params); let full_bootstrap_key = full_bootstrap_key_from_material_v1( &params, &public_key, "full-bootstrap-serialization", material.clone(), ) .unwrap(); let encoded_full = norito::to_bytes(&full_bootstrap_key).unwrap(); let decoded_full = norito::decode_from_bytes::<BfvBootstrapKey>(&encoded_full).unwrap(); assert_eq!( decoded_full.full_bootstrap_material.as_ref(), Some(&material) ); assert_eq!(decoded_full.max_refresh_rounds, 0); assert!(decoded_full.zero_refresh.c0.is_empty()); assert!(decoded_full.zero_refresh.c1.is_empty()); assert!(decoded_full.round_refreshes.is_empty()); validate_bootstrap_key_admission_shape_metadata(&params, &decoded_full).unwrap(); validate_bootstrap_key_shape_metadata(&decoded_full) .assert_err("requires governed full-bootstrap circuit artifacts"); let refresh_bundle = test_bootstrap_bundle(relinearization_key.clone(), bootstrap_key); let full_bundle = test_bootstrap_bundle(relinearization_key, decoded_full); refresh_bundle .digest(&params) .unwrap() .assert_digest_ne(full_bundle.digest(&params).unwrap()); assert_errors_contain!( "requires governed full-bootstrap circuit artifacts"; full_bundle.validate_zero_refreshes(&params, &secret_key), full_bundle.validate_bounded_noise_zero_refreshes(&params, &secret_key), ); });
bfv_logical_case!(#[test] sync bootstrap_round_helpers_preflight_round_request_before_key_or_ciphertext_shape, "bootstrap_round_helpers_preflight_round_request_before_key_or_ciphertext_shape", 139, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "d934cec90b73af49c839dbc651857847daee36fb4c4fd13ed3a6ca3e4db5c5b3", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let exact_params = params(); let (_, exact_public_key, _) = keygen_from_seed(&exact_params, b"bfv-bootstrap-round-index-exact-keygen").unwrap(); let exact_key = exact_bootstrap_key_from_seed( &exact_params, &exact_public_key, "bootstrap-round-index-exact", 1, b"bfv-bootstrap-round-index-exact-key", ) .unwrap(); let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); let mut malformed_exact_key = exact_key.clone(); malformed_exact_key.round_refreshes.clear(); assert_errors_contain!( "BFV bootstrap refresh round index 1"; bootstrap_ciphertext_round(&exact_params, &exact_key, &malformed_ciphertext, 1), bootstrap_ciphertext_round( &exact_params, &malformed_exact_key, &malformed_ciphertext, 1, ), ); bootstrap_ciphertext_rounds( &exact_params, &malformed_exact_key, &malformed_ciphertext, 2, ) .assert_err("BFV bootstrap refresh rounds 2"); let bounded_params = bounded_multiply_params(); let (_, bounded_public_key) = keygen_bounded_noise_from_seed( &bounded_params, b"bfv-bootstrap-round-index-bounded-keygen", ) .unwrap(); let bounded_key = bounded_bootstrap_key_from_seed( &bounded_params, &bounded_public_key, "bootstrap-round-index-bounded", 1, b"bfv-bootstrap-round-index-bounded-key", ) .unwrap(); let mut malformed_bounded_key = bounded_key.clone(); malformed_bounded_key.round_refreshes.clear(); assert_errors_contain!( "BFV bounded-noise bootstrap refresh round index 1"; bootstrap_ciphertext_bounded_noise_round( &bounded_params, &bounded_key, &malformed_ciphertext, 1, ), bootstrap_ciphertext_bounded_noise_round( &bounded_params, &malformed_bounded_key, &malformed_ciphertext, 1, ), ); bootstrap_ciphertext_bounded_noise_rounds( &bounded_params, &malformed_bounded_key, &malformed_ciphertext, 2, ) .assert_err("bootstrap refresh rounds 2"); let rns_params = rns_exact_params(); let rns_chain = rns_exact_chain(); let (_, rns_public_key, _) = keygen_from_seed(&rns_params, b"bfv-bootstrap-round-index-rns-keygen").unwrap(); let rns_key = exact_bootstrap_key_from_seed( &rns_params, &rns_public_key, "bootstrap-round-index-rns", 1, b"bfv-bootstrap-round-index-rns-key", ) .unwrap(); let mut malformed_rns_key = rns_key.clone(); malformed_rns_key.round_refreshes.clear(); assert_errors_contain!( "BFV RNS bootstrap refresh round index 1"; bootstrap_ciphertext_rns_exact_round( &rns_params, &rns_chain, &rns_key, &malformed_ciphertext, 1, ), bootstrap_ciphertext_rns_exact_round( &rns_params, &rns_chain, &malformed_rns_key, &malformed_ciphertext, 1, ), ); bootstrap_ciphertext_rns_exact_rounds( &rns_params, &rns_chain, &malformed_rns_key, &malformed_ciphertext, 2, ) .assert_err("BFV bootstrap refresh rounds 2"); let malformed_rns_chain = BfvRnsModulusChain { moduli: Vec::new() }; bootstrap_ciphertext_rns_exact_round( &rns_params, &malformed_rns_chain, &rns_key, &malformed_ciphertext, 1, ) .assert_err("BFV RNS bootstrap refresh round index 1"); bootstrap_ciphertext_rns_exact_rounds( &rns_params, &malformed_rns_chain, &rns_key, &malformed_ciphertext, 2, ) .assert_err("BFV bootstrap refresh rounds 2"); let bounded_rns_chain = bounded_multiply_chain(); assert_errors_contain!( "bootstrap refresh round index 1"; bootstrap_ciphertext_bounded_noise_rns_exact_round( &bounded_params, &bounded_rns_chain, &bounded_key, &malformed_ciphertext, 1, ), bootstrap_ciphertext_bounded_noise_rns_exact_round( &bounded_params, &bounded_rns_chain, &malformed_bounded_key, &malformed_ciphertext, 1, ), ); bootstrap_ciphertext_bounded_noise_rns_exact_rounds( &bounded_params, &bounded_rns_chain, &malformed_bounded_key, &malformed_ciphertext, 2, ) .assert_err("bootstrap refresh rounds 2"); bootstrap_ciphertext_bounded_noise_rns_exact_round( &bounded_params, &malformed_rns_chain, &bounded_key, &malformed_ciphertext, 1, ) .assert_err("bootstrap refresh round index 1"); bootstrap_ciphertext_bounded_noise_rns_exact_rounds( &bounded_params, &malformed_rns_chain, &bounded_key, &malformed_ciphertext, 2, ) .assert_err("bootstrap refresh rounds 2"); bootstrap_ciphertext_bounded_noise_rns_basis_extension_exact_round( &bounded_params, &malformed_rns_chain, &malformed_rns_chain, &bounded_key, &malformed_ciphertext, 1, ) .assert_err("BFV bounded-noise basis-extension RNS bootstrap refresh round index 1"); bootstrap_ciphertext_bounded_noise_rns_basis_extension_exact_rounds( &bounded_params, &malformed_rns_chain, &malformed_rns_chain, &bounded_key, &malformed_ciphertext, 2, ) .assert_err("BFV bounded-noise basis-extension RNS bootstrap refresh rounds 2"); let registered_params = ram_lfe_bfv_parameters_v1(); let (_, registered_public_key, _) = keygen_from_seed( &registered_params, b"bfv-bootstrap-round-index-registered-keygen", ) .unwrap(); let registered_key = exact_bootstrap_key_from_seed( &registered_params, &registered_public_key, "bootstrap-round-index-registered", 1, b"bfv-bootstrap-round-index-registered-key", ) .unwrap(); let mut malformed_registered_key = registered_key.clone(); malformed_registered_key.round_refreshes.clear(); assert_errors_contain!( "BFV RNS bootstrap refresh round index 1"; bootstrap_ciphertext_registered_rns_exact_round( &registered_params, &registered_key, &malformed_ciphertext, 1, ), bootstrap_ciphertext_registered_rns_exact_round( &registered_params, &malformed_registered_key, &malformed_ciphertext, 1, ), ); bootstrap_ciphertext_registered_rns_exact_rounds( &registered_params, &malformed_registered_key, &malformed_ciphertext, 2, ) .assert_err("BFV bootstrap refresh rounds 2"); let (_, registered_bounded_public_key) = keygen_bounded_noise_from_seed( &registered_params, b"bfv-bootstrap-round-index-registered-bounded-keygen", ) .unwrap(); let registered_bounded_key = bounded_bootstrap_key_from_seed( &registered_params, &registered_bounded_public_key, "bootstrap-round-index-registered-bounded", 1, b"bfv-bootstrap-round-index-registered-bounded-key", ) .unwrap(); let mut malformed_registered_bounded_key = registered_bounded_key.clone(); malformed_registered_bounded_key.round_refreshes.clear(); assert_errors_contain!( "bootstrap refresh round index 1"; bootstrap_ciphertext_bounded_noise_registered_rns_exact_round( &registered_params, &registered_bounded_key, &malformed_ciphertext, 1, ), bootstrap_ciphertext_bounded_noise_registered_rns_exact_round( &registered_params, &malformed_registered_bounded_key, &malformed_ciphertext, 1, ), ); bootstrap_ciphertext_bounded_noise_registered_rns_exact_rounds( &registered_params, &malformed_registered_bounded_key, &malformed_ciphertext, 2, ) .assert_err("bootstrap refresh rounds 2"); });
bfv_logical_case!(#[test] sync refresh_key_zero_plaintext_validators_reject_inert_and_nonzero_masks, "refresh_key_zero_plaintext_validators_reject_inert_and_nonzero_masks", 140, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c5a153babf3779fd71da2cdf9f7e65de4b50dcb3232d5d545cbd748dfc88b635", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-refresh-zero-keygen").unwrap(); let rotation_key = rotation_key_from_seed(&params, &public_key, 1, b"bfv-refresh-zero-rotation").unwrap(); let bootstrap_key = exact_bootstrap_key_from_seed( &params, &public_key, "bootstrap-refresh-key", 2, b"bfv-refresh-zero-bootstrap", ) .unwrap(); validate_rotation_key_zero_refresh(&params, &secret_key, &rotation_key).unwrap(); validate_bootstrap_key_zero_refreshes(&params, &secret_key, &bootstrap_key).unwrap(); let all_zero_refresh = zero_ciphertext(&params); validate_refresh_ciphertext_decrypts_to_zero( &params, &secret_key, &all_zero_refresh, "direct exact zero-refresh helper", ) .assert_err("direct exact zero-refresh helper must not be an all-zero ciphertext"); let mut nonzero_rotation = rotation_key; nonzero_rotation.zero_refresh = add_plain_scalar(&params, &nonzero_rotation.zero_refresh, 1).unwrap(); validate_rotation_key_zero_refresh(&params, &secret_key, &nonzero_rotation) .assert_err("rotation key zero_refresh"); let mut nonzero_bootstrap = bootstrap_key; nonzero_bootstrap.round_refreshes[1] = add_plain_scalar(&params, &nonzero_bootstrap.round_refreshes[1], 1).unwrap(); validate_bootstrap_key_zero_refreshes(&params, &secret_key, &nonzero_bootstrap) .assert_err("round_refreshes[1]"); });
bfv_logical_case!(#[test] sync bounded_noise_zero_refresh_helper_rejects_inert_and_nonzero_masks, "bounded_noise_zero_refresh_helper_rejects_inert_and_nonzero_masks", 141, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "41281437085739511eb5f60cbcf8b65cd8f1faedc03ccda4127976d0958b71dd", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-bounded-refresh-zero-keygen").unwrap(); let refresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let zero_refresh = encrypt_bounded_noise_from_seed(&params, &public_key, &[0], b"bfv-bounded-zero-refresh") .unwrap(); validate_bounded_noise_zero_refresh_ciphertext( &params, &secret_key, &zero_refresh, refresh_bound, "direct bounded zero-refresh helper", ) .unwrap(); let all_zero_refresh = zero_ciphertext(&params); validate_bounded_noise_zero_refresh_ciphertext( &params, &secret_key, &all_zero_refresh, refresh_bound, "direct bounded zero-refresh helper", ) .assert_err("direct bounded zero-refresh helper must not be an all-zero ciphertext"); let nonzero_refresh = add_plain_scalar_bounded_noise(&params, &zero_refresh, 1).unwrap(); validate_bounded_noise_zero_refresh_ciphertext( &params, &secret_key, &nonzero_refresh, refresh_bound, "direct bounded zero-refresh helper", ) .assert_err("must decrypt to zero plaintext"); });
bfv_logical_case!(#[test] sync refresh_key_zero_plaintext_validators_reject_oversized_zero_residuals, "refresh_key_zero_plaintext_validators_reject_oversized_zero_residuals", 142, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "1e02acc44633914bb524b57e0bf42d25764dc40b9989da011c951b558b5e0482", "4a6ad267ebe9aa2a7202db6d0f6dacb01637820a75b49640acebe19640754472", 2 => { let params = params(); let residual_bound = exact_fresh_bound(&params).unwrap(); let oversized_multiple = residual_bound .checked_mul(2) .and_then(|value| value.checked_add(1)) .unwrap(); let oversized_delta = u64::try_from( oversized_multiple .checked_mul(u128::from(params.plaintext_modulus)) .unwrap(), ) .unwrap(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-refresh-zero-residual-keygen").unwrap(); let rotation_key = rotation_key_from_seed( &params, &public_key, 1, b"bfv-refresh-zero-residual-rotation", ) .unwrap(); let bootstrap_key = exact_bootstrap_key_from_seed( &params, &public_key, "bootstrap-refresh-key", 2, b"bfv-refresh-zero-residual-bootstrap", ) .unwrap(); let rotation_profile = decrypt_with_exact_residual_profile(&params, &secret_key, &rotation_key.zero_refresh) .unwrap(); assert!( rotation_profile.max_abs_residual_multiple <= residual_bound, "generated rotation refresh residual {} must fit bound {residual_bound}", rotation_profile.max_abs_residual_multiple ); let bootstrap_profile = decrypt_with_exact_residual_profile( &params, &secret_key, &bootstrap_key.round_refreshes[1], ) .unwrap(); assert!( bootstrap_profile.max_abs_residual_multiple <= residual_bound, "generated bootstrap refresh residual {} must fit bound {residual_bound}", bootstrap_profile.max_abs_residual_multiple ); let mut oversized_rotation = rotation_key; oversized_rotation.zero_refresh.c0[0] = add_mod_u64( oversized_rotation.zero_refresh.c0[0], oversized_delta, params.ciphertext_modulus, ); validate_rotation_key_zero_refresh(&params, &secret_key, &oversized_rotation) .assert_err("encrypted-zero refresh bound"); let mut oversized_bootstrap = bootstrap_key; oversized_bootstrap.round_refreshes[1].c0[0] = add_mod_u64( oversized_bootstrap.round_refreshes[1].c0[0], oversized_delta, params.ciphertext_modulus, ); validate_bootstrap_key_zero_refreshes(&params, &secret_key, &oversized_bootstrap) .assert_err_all(&["round_refreshes[1]", "encrypted-zero refresh bound"]); });
bfv_logical_case!(#[test] sync evaluation_key_bundle_zero_refresh_diagnostics_cover_all_public_masks, "evaluation_key_bundle_zero_refresh_diagnostics_cover_all_public_masks", 143, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8a125188c5df767b2bb2d4dd4f995b48efd3eee31791c8c74dbbeb25ab2e0b35", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let bootstrap_key = exact_bootstrap_key_from_seed( &material.params, &material.public_key, "bootstrap-refresh-key", 2, b"bfv-bundle-zero-refresh-bootstrap", ) .unwrap(); let bundle = test_evaluation_key_bundle( material.relinearization_key.clone(), vec![material.rotation_key.clone()], vec![material.galois_key.clone()], Some(bootstrap_key), ); bundle .validate_zero_refreshes(&material.params, &material.secret_key) .unwrap(); let mut nonzero_rotation = bundle.clone(); nonzero_rotation.rotation_keys[0].zero_refresh = add_plain_scalar( &material.params, &nonzero_rotation.rotation_keys[0].zero_refresh, 1, ) .unwrap(); nonzero_rotation .validate_zero_refreshes(&material.params, &material.secret_key) .assert_err("rotation_keys[0]"); let mut nonzero_bootstrap = bundle; let bootstrap_key = nonzero_bootstrap.bootstrap_key.as_mut().unwrap(); bootstrap_key.round_refreshes[1] = add_plain_scalar(&material.params, &bootstrap_key.round_refreshes[1], 1).unwrap(); nonzero_bootstrap .validate_zero_refreshes(&material.params, &material.secret_key) .assert_err("round_refreshes[1]"); });
bfv_logical_case!(#[test] sync evaluation_key_bundle_secret_consistency_rejects_tampered_key_switch_entries, "evaluation_key_bundle_secret_consistency_rejects_tampered_key_switch_entries", 144, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5fd8a955813b7f95bb7ae8bcab172445f5dbf256907b4f7967a5ed5046fbf2ca", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let bundle = test_evaluation_key_bundle( material.relinearization_key.clone(), vec![material.rotation_key.clone()], vec![material.galois_key.clone()], None, ); bundle .validate_secret_key_consistency(&material.params, &material.secret_key) .unwrap(); let mut non_plaintext_residue = bundle.clone(); non_plaintext_residue.relinearization_key.entries[0].b[0] = add_mod_u64( non_plaintext_residue.relinearization_key.entries[0].b[0], 1, material.params.ciphertext_modulus, ); non_plaintext_residue .validate_secret_key_consistency(&material.params, &material.secret_key) .assert_err("non-plaintext-multiple"); let mut oversized_error = bundle.clone(); oversized_error.relinearization_key.entries[0].b[0] = add_mod_u64( oversized_error.relinearization_key.entries[0].b[0], material.params.plaintext_modulus * 2, material.params.ciphertext_modulus, ); oversized_error .validate_secret_key_consistency(&material.params, &material.secret_key) .assert_err("BFV error bound"); let mut tampered_galois = bundle; tampered_galois.galois_keys[0].entries[0].b[0] = add_mod_u64( tampered_galois.galois_keys[0].entries[0].b[0], 1, material.params.ciphertext_modulus, ); tampered_galois .validate_secret_key_consistency(&material.params, &material.secret_key) .assert_err("galois_keys[0]"); });
bfv_logical_case!(#[test] sync bootstrap_refresh_rns_exact_matches_scalar_refresh, "bootstrap_refresh_rns_exact_matches_scalar_refresh", 145, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "dc38d61be2da2e8a3abe4d54c920d7f3a7a4d50a187de8279657840e2543f651", "e176a66e524ab5816a5ae2895b82c566c73159d9bb82c736160ca82d9f787250", 7 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-bootstrap-rns-keygen").unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &[77], b"bfv-bootstrap-rns-input-ciphertext", ) .unwrap(); let bootstrap_key = exact_bootstrap_key_from_seed( &params, &public_key, "bootstrap-refresh-key", 2, b"bfv-bootstrap-rns-zero-refresh", ) .unwrap(); let scalar_round_zero = bootstrap_ciphertext(&params, &bootstrap_key, &ciphertext).unwrap(); let rns_round_zero = bootstrap_ciphertext_rns_exact(&params, &chain, &bootstrap_key, &ciphertext).unwrap(); let registered_round_zero = bootstrap_ciphertext_registered_rns_exact(&params, &bootstrap_key, &ciphertext).unwrap(); assert_eq!(rns_round_zero, scalar_round_zero); assert_eq!(registered_round_zero, scalar_round_zero); let scalar_indexed = bootstrap_ciphertext_round(&params, &bootstrap_key, &ciphertext, 1).unwrap(); let rns_indexed = bootstrap_ciphertext_rns_exact_round(&params, &chain, &bootstrap_key, &ciphertext, 1) .unwrap(); let registered_indexed = bootstrap_ciphertext_registered_rns_exact_round(&params, &bootstrap_key, &ciphertext, 1) .unwrap(); assert_eq!(rns_indexed, scalar_indexed); assert_eq!(registered_indexed, scalar_indexed); let scalar = bootstrap_ciphertext_rounds(&params, &bootstrap_key, &ciphertext, 2).unwrap(); let rns = bootstrap_ciphertext_rns_exact_rounds(&params, &chain, &bootstrap_key, &ciphertext, 2) .unwrap(); let registered_rns = bootstrap_ciphertext_registered_rns_exact_rounds(&params, &bootstrap_key, &ciphertext, 2) .unwrap(); assert_eq!(rns, scalar); assert_eq!(registered_rns, scalar); assert_eq!(decrypt(&params, &secret_key, &rns).unwrap()[0], 77); let mut mismatched_zero_refresh = bootstrap_key.clone(); mismatched_zero_refresh.zero_refresh = mismatched_zero_refresh.round_refreshes[1].clone(); bootstrap_ciphertext_rns_exact_round(&params, &chain, &mismatched_zero_refresh, &ciphertext, 0) .assert_err("zero_refresh must match round_refreshes[0]"); let mut duplicated_round_refresh = bootstrap_key.clone(); duplicated_round_refresh.round_refreshes[1] = duplicated_round_refresh.round_refreshes[0].clone(); bootstrap_ciphertext_registered_rns_exact_rounds( &params, &duplicated_round_refresh, &ciphertext, 2, ) .assert_err("duplicate round refresh ciphertext"); bootstrap_ciphertext_rns_exact_rounds(&params, &chain, &bootstrap_key, &ciphertext, 0) .assert_err("at least one round"); bootstrap_ciphertext_rns_exact_rounds(&params, &chain, &bootstrap_key, &ciphertext, 3) .assert_err("max_refresh_rounds"); });
bfv_logical_case!(#[test] sync rotation_key_rotates_and_refreshes_ciphertext_slots, "rotation_key_rotates_and_refreshes_ciphertext_slots", 146, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2f01d2e521ba9d65391be34b08e54b305efce774bc688cd87f221c1de38ca556", "e50c4348dca2ce1b305c3b11637883bb6afbe69d7119b888fe0ab57fb7daac95", 3 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-rotation-keygen").unwrap(); let slots = encrypt_exact_slots(&params, &public_key, &[10, 20, 30], "bfv-rotation-slot"); let rotation_key = rotation_key_from_seed(&params, &public_key, 1, b"bfv-rotation-zero-refresh").unwrap(); let mut inert_rotation_key = rotation_key.clone(); inert_rotation_key.zero_refresh = zero_ciphertext(&params); validate_rotation_key(&params, &inert_rotation_key).unwrap(); assert_errors_contain!( "rotation key zero_refresh must not be an all-zero ciphertext"; validate_rotation_key_zero_refresh(&params, &secret_key, &inert_rotation_key), rotate_ciphertext_slots_left(&params, &inert_rotation_key, &slots), ); let rotated = rotate_ciphertext_slots_left(&params, &rotation_key, &slots).unwrap(); assert_eq!(rotated.len(), slots.len()); assert_ne!( rotated, vec![slots[1].clone(), slots[2].clone(), slots[0].clone()] ); let plaintexts = rotated .iter() .map(|slot| decrypt(&params, &secret_key, slot).unwrap()[0]) .collect::<Vec<_>>(); assert_eq!(plaintexts, vec![20, 30, 10]); });
bfv_logical_case!(#[test] sync rotation_slot_residual_bounds_track_public_refresh, "rotation_slot_residual_bounds_track_public_refresh", 147, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c88cf07200965fe0ab7b59dda7dd13a22c1b6a08ccd89ee13d7f854030f99f5b", "6486b55ec31c2b54df17a14ff4f7bf2f939d03844b581865bbd2fe191be89b51", 3 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-rotation-bound-keygen").unwrap(); let slots = encrypt_exact_slots( &params, &public_key, &[10, 20, 30], "bfv-rotation-bound-slot", ); let rotation_key = rotation_key_from_seed(&params, &public_key, 1, b"bfv-rotation-bound-refresh").unwrap(); let input_bound = exact_fresh_bound(&params).unwrap(); let mut inert_rotation_key = rotation_key.clone(); inert_rotation_key.zero_refresh = zero_ciphertext(&params); validate_rotation_key(&params, &inert_rotation_key).unwrap(); bfv_rotate_slots_left_output_bounds(&params, &inert_rotation_key, &[input_bound; 3]) .assert_err("rotation key zero_refresh must not be an all-zero ciphertext"); let bounds = bfv_rotate_slots_left_output_bounds( &params, &rotation_key, &[input_bound, input_bound * 2, input_bound * 3], ) .unwrap(); assert_eq!( bounds, vec![input_bound * 3, input_bound * 4, input_bound * 2] ); let rotated = rotate_ciphertext_slots_left(&params, &rotation_key, &slots).unwrap(); let expected_plaintexts = [20, 30, 10]; for (index, (slot, &bound)) in rotated.iter().zip(&bounds).enumerate() { let profile = validate_exact_ciphertext( &params, &secret_key, slot, bound, &format!("rotation output[{index}]"), ) .unwrap(); assert_eq!(profile.plaintext[0], expected_plaintexts[index]); } let capacity = centered_residual_multiple_capacity(&params); bfv_rotate_slots_left_output_bounds( &params, &rotation_key, &[capacity + 1, input_bound, input_bound], ) .assert_err("RotateLeft input[0]"); let error = bfv_rotate_slots_left_output_bounds(&params, &rotation_key, &[0, 0, capacity]).unwrap_err(); let message = error.to_string(); assert!( message.contains("add output residual bound") || message.contains("RotateLeft output"), "unexpected error: {error}", ); let malformed_rotation_key = test_rotation_key(1, test_ciphertext(Vec::new(), Vec::new())); bfv_rotate_slots_left_output_bounds( &params, &malformed_rotation_key, &[capacity + 1, input_bound, input_bound], ) .assert_err("RotateLeft input[0]"); let malformed_full_cycle_key = test_rotation_key(3, test_ciphertext(Vec::new(), Vec::new())); bfv_rotate_slots_left_output_bounds(&params, &malformed_full_cycle_key, &[input_bound; 3]) .assert_err("full slot cycle"); bfv_rotate_slots_left_output_bounds(&params, &malformed_rotation_key, &[input_bound; 3]) .assert_err("ciphertext"); bfv_rotate_slots_left_output_bounds(&params, &rotation_key, &[]) .assert_err("at least one ciphertext slot"); let full_cycle_key = rotation_key_from_seed(&params, &public_key, 3, b"bfv-rotation-bound-full-cycle").unwrap(); bfv_rotate_slots_left_output_bounds(&params, &full_cycle_key, &[input_bound; 3]) .assert_err("full slot cycle"); });
bfv_logical_case!(#[test] sync rotation_key_rns_exact_matches_scalar_refresh, "rotation_key_rns_exact_matches_scalar_refresh", 148, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a53fd6b207385fd5eeea8069204bd04aae1d4c16e289f590d76bfbcaf61a5dfc", "810d6ba10b3b3a1d32559a42c2a8757b36a55b81aac292b9b16d1befdf9c0896", 3 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-rotation-rns-keygen").unwrap(); let slots = encrypt_exact_slots(&params, &public_key, &[10, 20, 30], "bfv-rotation-rns-slot"); let rotation_key = rotation_key_from_seed(&params, &public_key, 1, b"bfv-rotation-rns-zero-refresh").unwrap(); let mut inert_rotation_key = rotation_key.clone(); inert_rotation_key.zero_refresh = zero_ciphertext(&params); validate_rotation_key(&params, &inert_rotation_key).unwrap(); assert_errors_contain!( "rotation key zero_refresh must not be an all-zero ciphertext"; rotate_ciphertext_slots_left_rns_exact(&params, &chain, &inert_rotation_key, &slots), rotate_ciphertext_slots_left_registered_rns_exact(&params, &inert_rotation_key, &slots), ); let scalar = rotate_ciphertext_slots_left(&params, &rotation_key, &slots).unwrap(); let rns = rotate_ciphertext_slots_left_rns_exact(&params, &chain, &rotation_key, &slots).unwrap(); let registered_rns = rotate_ciphertext_slots_left_registered_rns_exact(&params, &rotation_key, &slots).unwrap(); assert_eq!(rns, scalar); assert_eq!(registered_rns, scalar); let plaintexts = rns .iter() .map(|slot| decrypt(&params, &secret_key, slot).unwrap()[0]) .collect::<Vec<_>>(); assert_eq!(plaintexts, vec![20, 30, 10]); });
bfv_logical_case!(#[test] sync rotation_key_large_steps_use_u64_modulo, "rotation_key_large_steps_use_u64_modulo", 149, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a29668941e8f7a6b34728e48b84a224901603037a00c69c459669aa294c1fdd5", "cd90f96c18484d3742d48a59a1d4d808d9df22951b445baac76708e46150a4e4", 2 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-rotation-large-keygen").unwrap(); let slots = encrypt_exact_slots( &params, &public_key, &[10, 20, 30, 40, 50, 60, 70], "bfv-rotation-large-slot", ); let rotation_key = rotation_key_from_seed( &params, &public_key, u32::MAX, b"bfv-rotation-large-zero-refresh", ) .unwrap(); assert_eq!( rotation_steps_mod_slot_count(u32::MAX, slots.len()).unwrap(), 3 ); let rotated = rotate_ciphertext_slots_left(&params, &rotation_key, &slots).unwrap(); let plaintexts = rotated .iter() .map(|slot| decrypt(&params, &secret_key, slot).unwrap()[0]) .collect::<Vec<_>>(); assert_eq!(plaintexts, vec![40, 50, 60, 70, 10, 20, 30]); });
bfv_logical_case!(#[test] sync rotation_key_rejects_empty_and_full_cycle_slot_rotations, "rotation_key_rejects_empty_and_full_cycle_slot_rotations", 150, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f8078b216b2e0e52ea0eb33a421ccf1dd4788439311152514930b2bfc3601664", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let (_, public_key, _) = keygen_from_seed(&params, b"bfv-rotation-full-cycle-keygen").unwrap(); let slots = encrypt_exact_slots( &params, &public_key, &[10, 20, 30], "bfv-rotation-full-cycle-slot", ); let full_cycle_key = rotation_key_from_seed( &params, &public_key, u32::try_from(slots.len()).unwrap(), b"bfv-rotation-full-cycle-refresh", ) .unwrap(); rotate_ciphertext_slots_left(&params, &full_cycle_key, &slots).assert_err("full slot cycle"); rotate_ciphertext_slots_left_rns_exact(&params, &chain, &full_cycle_key, &slots) .assert_err("full slot cycle"); rotate_ciphertext_slots_left_registered_rns_exact(&params, &full_cycle_key, &slots) .assert_err("full slot cycle"); let non_empty_key = rotation_key_from_seed(&params, &public_key, 1, b"bfv-rotation-empty-refresh").unwrap(); rotate_ciphertext_slots_left(&params, &non_empty_key, &[]) .assert_err("at least one ciphertext slot"); });
bfv_logical_case!(#[test] sync outer_slot_rotation_execution_preflights_slot_metadata_before_shapes, "outer_slot_rotation_execution_preflights_slot_metadata_before_shapes", 151, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "24c177d217ab07019069e0d6d0a499a02645930e2ea6fafea27ffd881dc10b0f", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let exact_params = rns_exact_params(); let exact_chain = rns_exact_chain(); let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); let malformed_full_cycle_key = test_rotation_key(2, malformed_ciphertext.clone()); let malformed_non_empty_key = test_rotation_key(1, malformed_ciphertext.clone()); let malformed_slots = vec![malformed_ciphertext.clone(), malformed_ciphertext.clone()]; assert_errors_contain!( "full slot cycle"; rotate_ciphertext_slots_left(&exact_params, &malformed_full_cycle_key, &malformed_slots), rotate_ciphertext_slots_left_rns_exact( &exact_params, &exact_chain, &malformed_full_cycle_key, &malformed_slots, ), ); let registered_params = ram_lfe_bfv_parameters_v1(); rotate_ciphertext_slots_left_registered_rns_exact( &registered_params, &malformed_full_cycle_key, &malformed_slots, ) .assert_err("full slot cycle"); rotate_ciphertext_slots_left(&exact_params, &malformed_non_empty_key, &[]) .assert_err("at least one ciphertext slot"); let bounded_params = bounded_multiply_params(); let bounded_chain = bounded_multiply_chain(); assert_errors_contain!( "full slot cycle"; rotate_ciphertext_slots_left_bounded_noise( &bounded_params, &malformed_full_cycle_key, &malformed_slots, ), rotate_ciphertext_slots_left_bounded_noise_rns_exact( &bounded_params, &bounded_chain, &malformed_full_cycle_key, &malformed_slots, ), ); rotate_ciphertext_slots_left_bounded_noise(&bounded_params, &malformed_non_empty_key, &[]) .assert_err("at least one ciphertext slot"); });
bfv_logical_case!(#[test] sync rotation_key_rejects_zero_steps, "rotation_key_rejects_zero_steps", 152, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "3d58cd7a052932da04e747eae4a843f80d46849039e79230cf3f1916b2f8ae59", "a93eb563eeab1848aab3db9ee83ba436ec20f78835c39044f2b428ec03ff51a9", 1 => { let params = params(); let (_, public_key, _) = keygen_from_seed(&params, b"bfv-rotation-zero-keygen").unwrap(); let err = rotation_key_from_seed(&params, &public_key, 0, b"bfv-rotation-zero").unwrap_err(); assert_eq!( err, BfvError::InvalidParameters("rotation key steps must be greater than zero".to_owned()) ); });
bfv_logical_case!(#[test] sync galois_key_switch_matches_plaintext_automorphism, "galois_key_switch_matches_plaintext_automorphism", 153, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "060adb507e13bfc81411ec589f641cf69aaad278c826fa6ab715af3f830e7876", "93e95294261219da428434dc511259760768838c73a5907b29e0aae0cb659a06", 2 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-galois-keygen").unwrap(); let plaintext = vec![1, 2, 3, 4, 5, 6, 7, 8]; let ciphertext = encrypt_from_seed(&params, &public_key, &plaintext, b"bfv-galois-ciphertext").unwrap(); let galois_key = galois_key_from_seed(&params, &secret_key, 3, b"bfv-galois-switch-key").unwrap(); let transformed = apply_galois_automorphism_ciphertext(&params, &galois_key, &ciphertext).unwrap(); assert_ne!(transformed, ciphertext); let expected_encoded = apply_galois_automorphism_poly(&params, &encode_plaintext(&params, &plaintext), 3).unwrap(); let expected_plaintext = decode_plaintext(&params, &expected_encoded); let decrypted = decrypt(&params, &secret_key, &transformed).unwrap(); assert_eq!(decrypted, expected_plaintext); });
bfv_logical_case!(#[test] sync galois_key_switch_rns_exact_matches_scalar_baseline, "galois_key_switch_rns_exact_matches_scalar_baseline", 154, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "d99849b717365ff1d7c1bdeff14fd3fe66112fc2bb4308f8837b5cea1d283616", "d21be1aed629723d97cdb8dae56d1b7e3c291e5bf55409c8a7490c4ef874f093", 2 => { let params = rns_exact_params(); let chain = rns_exact_chain(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-galois-rns-exact-keygen").unwrap(); let plaintext = vec![1, 2]; let ciphertext = encrypt_from_seed( &params, &public_key, &plaintext, b"bfv-galois-rns-exact-ciphertext", ) .unwrap(); let galois_key = galois_key_from_seed(&params, &secret_key, 3, b"bfv-galois-rns-exact-switch-key").unwrap(); let scalar = apply_galois_automorphism_ciphertext(&params, &galois_key, &ciphertext).unwrap(); let rns = apply_galois_automorphism_ciphertext_rns_exact(&params, &chain, &galois_key, &ciphertext) .unwrap(); assert_eq!(rns, scalar); let expected_encoded = apply_galois_automorphism_poly(&params, &encode_plaintext(&params, &plaintext), 3).unwrap(); let expected_plaintext = decode_plaintext(&params, &expected_encoded); assert_eq!( decrypt(&params, &secret_key, &rns).unwrap(), expected_plaintext ); });
bfv_logical_case!(#[test] sync galois_key_switch_execution_preflights_public_metadata_before_ciphertext_shapes, "galois_key_switch_execution_preflights_public_metadata_before_ciphertext_shapes", 155, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e9d687853770b160f99d8288c8d7a57f96b574ece75be637eaff87f5d4cc285b", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); let invalid_galois_key = test_galois_key(0, Vec::new()); let exact_params = params(); apply_galois_automorphism_ciphertext(&exact_params, &invalid_galois_key, &malformed_ciphertext) .assert_err("1.."); let rns_params = rns_exact_params(); let rns_chain = rns_exact_chain(); apply_galois_automorphism_ciphertext_rns_exact( &rns_params, &rns_chain, &invalid_galois_key, &malformed_ciphertext, ) .assert_err("1.."); let registered_params = ram_lfe_bfv_parameters_v1(); let registered_chain = registered_bfv_rns_modulus_chain(&registered_params).unwrap(); let registered_decomposition_chain = registered_bfv_key_switch_decomposition_chain_for_evaluator( &registered_params, &registered_chain, ) .unwrap(); apply_galois_automorphism_ciphertext_registered_rns_exact( &registered_params, &invalid_galois_key, &malformed_ciphertext, ) .assert_err("1.."); let bounded_params = bounded_multiply_params(); let bounded_chain = bounded_multiply_chain(); assert_errors_contain!( "1.."; apply_galois_automorphism_ciphertext_bounded_noise( &bounded_params, &invalid_galois_key, &malformed_ciphertext, ), apply_galois_automorphism_ciphertext_bounded_noise_rns_exact( &bounded_params, &bounded_chain, &invalid_galois_key, &malformed_ciphertext, ), apply_galois_automorphism_ciphertext_bounded_noise_registered_rns_exact( &registered_params, &invalid_galois_key, &malformed_ciphertext, ), apply_galois_automorphism_ciphertext_bounded_noise_rns_basis_extension_exact( &registered_params, &registered_decomposition_chain, &registered_chain, &invalid_galois_key, &malformed_ciphertext, ), apply_galois_automorphism_ciphertext_bounded_noise_registered_rns_basis_extension_exact( &registered_params, &invalid_galois_key, &malformed_ciphertext, ), ); });
bfv_logical_case!(#[test] sync packed_plaintext_slots_roundtrip_registered_profile, "packed_plaintext_slots_roundtrip_registered_profile", 156, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "708f07df25eb9d797b82226e6e6901627c11e11c78f5210b5c78e59946ed3f2a", "1dcb75223e99ad69d5873642f306f0946bfd8307fd04654dac8973414111b35d", 3 => { let params = ram_lfe_bfv_parameters_v1(); let slots = (0..params.degree()) .map(|index| u64::try_from(index * 7 + 3).unwrap() % 257) .collect::<Vec<_>>(); let encoded = encode_packed_plaintext_slots(&params, &slots).unwrap(); assert_eq!(encoded.len(), params.degree()); assert!(encoded.iter().all(|&coefficient| coefficient < 257)); assert_eq!( decode_packed_plaintext_slots(&params, &encoded).unwrap(), slots ); });
bfv_logical_case!(#[test] sync packed_plaintext_slots_require_batchable_parameters, "packed_plaintext_slots_require_batchable_parameters", 157, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "35def862c12d73e54c966dca6b316455ccc7a89707e9e6941e0520d87a745a11", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let slots = vec![0; params.degree()]; encode_packed_plaintext_slots(&params, &slots).assert_err("packed plaintext slots require"); });
bfv_logical_case!(#[test] sync galois_key_switch_matches_packed_slot_permutation, "galois_key_switch_matches_packed_slot_permutation", 158, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "219ac14d4350db98cddfca230fc1e62c7b45dca14f8961b555dc90df68159b4c", "813da253b9b528e036bcab0c37c2fa5197ae968d522a39c4edc1bf975b810634", 1 => { let params = ram_lfe_bfv_parameters_v1(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-packed-galois-keygen").unwrap(); let slots = (0..params.degree()) .map(|index| u64::try_from(index + 1).unwrap()) .collect::<Vec<_>>(); let packed_plaintext = encode_packed_plaintext_slots(&params, &slots).unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &packed_plaintext, b"bfv-packed-galois-ciphertext", ) .unwrap(); let galois_key = galois_key_from_seed(&params, &secret_key, 3, b"bfv-packed-galois-switch-key").unwrap(); let transformed = apply_galois_automorphism_ciphertext(&params, &galois_key, &ciphertext).unwrap(); let transformed_plaintext = decrypt(&params, &secret_key, &transformed).unwrap(); let transformed_slots = decode_packed_plaintext_slots(&params, &transformed_plaintext).unwrap(); let permutation = packed_galois_slot_permutation(&params, 3).unwrap(); let expected_slots = permutation .into_iter() .map(|input_index| slots[input_index]) .collect::<Vec<_>>(); assert_eq!(transformed_slots, expected_slots); });
bfv_logical_case!(#[test] sync packed_rotate_left_uses_matching_galois_key_when_representable, "packed_rotate_left_uses_matching_galois_key_when_representable", 159, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ec0a747e2a33afae346a4de41068c0278831853d403a079d07b5c7c78b1131b6", "17c3c22584f2fca4adced762784cac5562d8b7a31d541b3e27ef0c2da556f4e5", 3 => { let params = ram_lfe_bfv_parameters_v1(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-packed-rotate-keygen").unwrap(); let half_rotation = u32::from(params.polynomial_degree) / 2; let power = packed_left_rotation_galois_automorphism_power(&params, half_rotation).unwrap(); assert_eq!(power, u32::from(params.polynomial_degree) + 1); assert_eq!( packed_left_rotation_galois_automorphism_powers(&params, half_rotation).unwrap(), vec![power] ); let slots = (0..params.degree()) .map(|index| u64::try_from(index + 1).unwrap()) .collect::<Vec<_>>(); let packed_plaintext = encode_packed_plaintext_slots(&params, &slots).unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &packed_plaintext, b"bfv-packed-rotate-ciphertext", ) .unwrap(); let galois_key = galois_key_from_seed(&params, &secret_key, power, b"bfv-packed-rotate-key").unwrap(); let rotated = rotate_packed_ciphertext_slots_left(&params, &galois_key, &ciphertext, half_rotation) .unwrap(); let rotated_plaintext = decrypt(&params, &secret_key, &rotated).unwrap(); let rotated_slots = decode_packed_plaintext_slots(&params, &rotated_plaintext).unwrap(); let mut expected_slots = slots; expected_slots.rotate_left(usize::try_from(half_rotation).unwrap()); assert_eq!(rotated_slots, expected_slots); });
bfv_logical_case!(#[test] sync packed_rotate_left_with_galois_schedule_supports_one_step_rotation, "packed_rotate_left_with_galois_schedule_supports_one_step_rotation", 160, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "d5256297fbdaa3c076f2c2bdfe6f9213ca15031c4b04956e5b1c716ccd951df6", "715a074668c69d9ff5a32611b9fbedb9cf434c47d0e2ab6d7c4fcf5b1cc7abf9", 4 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-packed-arbitrary-rotate-keygen").unwrap(); let powers = packed_left_rotation_galois_automorphism_powers(&params, 1).unwrap(); assert!(powers.len() > 1); let galois_keys = powers .iter() .map(|&power| { galois_key_from_seed( &params, &secret_key, power, b"bfv-packed-arbitrary-rotate-key", ) .unwrap() }) .collect::<Vec<_>>(); let slots = (0..params.degree()) .map(|index| u64::try_from(index + 1).unwrap()) .collect::<Vec<_>>(); let packed_plaintext = encode_packed_plaintext_slots(&params, &slots).unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &packed_plaintext, b"bfv-packed-arbitrary-rotate-ciphertext", ) .unwrap(); let rotated = rotate_packed_ciphertext_slots_left_with_galois_keys(&params, &galois_keys, &ciphertext, 1) .unwrap(); let rns_rotated = rotate_packed_ciphertext_slots_left_with_galois_keys_rns_exact( &params, &chain, &galois_keys, &ciphertext, 1, ) .unwrap(); let registered_rns_rotated = rotate_packed_ciphertext_slots_left_with_galois_keys_registered_rns_exact( &params, &galois_keys, &ciphertext, 1, ) .unwrap(); assert_eq!(rns_rotated, rotated); assert_eq!(registered_rns_rotated, rotated); let rotated_plaintext = decrypt(&params, &secret_key, &rns_rotated).unwrap(); let rotated_slots = decode_packed_plaintext_slots(&params, &rotated_plaintext).unwrap(); let mut expected_slots = slots; expected_slots.rotate_left(1); assert_eq!(rotated_slots, expected_slots); });
bfv_logical_case!(#[test] sync packed_rotate_left_execution_preflights_rotation_metadata_before_shapes, "packed_rotate_left_execution_preflights_rotation_metadata_before_shapes", 161, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c4faf28ec4b866447d534cf8ef8ae08c246e948f6d9ad160e5bb2a42ea2b5336", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let rns_chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let decomposition_chain = registered_bfv_key_switch_decomposition_chain(&params).unwrap(); let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); let malformed_galois_key = test_galois_key(3, Vec::new()); let malformed_galois_keys = core::slice::from_ref(&malformed_galois_key); let full_cycle = u32::from(params.polynomial_degree); assert_errors_contain!( "full slot cycle"; rotate_packed_ciphertext_slots_left_with_galois_keys( &params, malformed_galois_keys, &malformed_ciphertext, full_cycle, ), rotate_packed_ciphertext_slots_left_with_galois_keys_rns_exact( &params, &rns_chain, malformed_galois_keys, &malformed_ciphertext, full_cycle, ), rotate_packed_ciphertext_slots_left_with_galois_keys_registered_rns_exact( &params, malformed_galois_keys, &malformed_ciphertext, full_cycle, ), ); rotate_packed_ciphertext_slots_left_with_galois_keys( &params, malformed_galois_keys, &malformed_ciphertext, 0, ) .assert_err("non-zero rotation_steps"); assert_errors_contain!( "full slot cycle"; rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise( &params, malformed_galois_keys, &malformed_ciphertext, full_cycle, ), rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_rns_exact( &params, &rns_chain, malformed_galois_keys, &malformed_ciphertext, full_cycle, ), rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_registered_rns_exact( &params, malformed_galois_keys, &malformed_ciphertext, full_cycle, ), rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_rns_basis_extension_exact( &params, &decomposition_chain, &rns_chain, malformed_galois_keys, &malformed_ciphertext, full_cycle, ), rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_registered_rns_basis_extension_exact( &params, malformed_galois_keys, &malformed_ciphertext, full_cycle, ), ); });
bfv_logical_case!(#[test] sync galois_key_switch_application_preflights_key_entries_before_ciphertext_shapes, "galois_key_switch_application_preflights_key_entries_before_ciphertext_shapes", 162, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2cdc654994d85f0bcfae05c41590bda9768aa06cdb2cd5e2336e88c67c0f29bd", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let rns_chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let decomposition_chain = registered_bfv_key_switch_decomposition_chain(&params).unwrap(); let malformed_galois_key = test_galois_key(3, Vec::new()); let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); assert_errors_contain!( "Galois key"; apply_galois_automorphism_ciphertext(&params, &malformed_galois_key, &malformed_ciphertext), apply_galois_automorphism_ciphertext_rns_exact( &params, &rns_chain, &malformed_galois_key, &malformed_ciphertext, ), ); assert_call_errors_contain!( "Galois key"; ( &params, &malformed_galois_key, &malformed_ciphertext, ); apply_galois_automorphism_ciphertext_registered_rns_exact, apply_galois_automorphism_ciphertext_bounded_noise, ); assert_errors_contain!( "Galois key"; apply_galois_automorphism_ciphertext_bounded_noise_rns_exact( &params, &rns_chain, &malformed_galois_key, &malformed_ciphertext, ), apply_galois_automorphism_ciphertext_bounded_noise_registered_rns_exact( &params, &malformed_galois_key, &malformed_ciphertext, ), apply_galois_automorphism_ciphertext_bounded_noise_rns_basis_extension_exact( &params, &decomposition_chain, &rns_chain, &malformed_galois_key, &malformed_ciphertext, ), apply_galois_automorphism_ciphertext_bounded_noise_registered_rns_basis_extension_exact( &params, &malformed_galois_key, &malformed_ciphertext, ), ); });
bfv_logical_case!(#[test] sync packed_rotate_left_residual_bound_tracks_galois_schedule, "packed_rotate_left_residual_bound_tracks_galois_schedule", 163, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4eaef939a41c9ff26d45d42d34b00c9d821dcec4d2e5956ead64bd5874aef3a1", "7b1dd50dffb69fe07cf67a654737391da60e3c1255a8d2b198799ca2f1f4bd88", 1 => { let registered_params = ram_lfe_bfv_parameters_v1(); let (secret_key, public_key, _) = keygen_from_seed(&registered_params, b"bfv-packed-bound-keygen").unwrap(); let slots = (0..registered_params.degree()) .map(|index| u64::try_from(index + 1).unwrap()) .collect::<Vec<_>>(); let packed_plaintext = encode_packed_plaintext_slots(&registered_params, &slots).unwrap(); let ciphertext = encrypt_from_seed( &registered_params, &public_key, &packed_plaintext, b"bfv-packed-bound-ciphertext", ) .unwrap(); let input_bound = exact_fresh_bound(&registered_params).unwrap(); let powers = packed_left_rotation_galois_automorphism_powers(&registered_params, 1).unwrap(); let galois_keys = powers .iter() .map(|&power| { galois_key_from_seed( &registered_params, &secret_key, power, b"bfv-packed-bound-galois-key", ) .unwrap() }) .collect::<Vec<_>>(); let bound = bfv_packed_rotate_left_output_bound(&registered_params, &galois_keys, input_bound, 1) .unwrap(); let rotated = rotate_packed_ciphertext_slots_left_with_galois_keys( &registered_params, &galois_keys, &ciphertext, 1, ) .unwrap(); let profile = validate_exact_ciphertext( &registered_params, &secret_key, &rotated, bound, "packed RotateLeft output", ) .unwrap(); let rotated_slots = decode_packed_plaintext_slots(&registered_params, &profile.plaintext).unwrap(); let mut expected_slots = slots.clone(); expected_slots.rotate_left(1); assert_eq!(rotated_slots, expected_slots); let half_rotation = u32::from(registered_params.polynomial_degree) / 2; let half_power = packed_left_rotation_galois_automorphism_power(&registered_params, half_rotation).unwrap(); let half_key = galois_key_from_seed( &registered_params, &secret_key, half_power, b"bfv-packed-bound-half-key", ) .unwrap(); let half_bound = bfv_packed_rotate_left_output_bound( &registered_params, core::slice::from_ref(&half_key), input_bound, half_rotation, ) .unwrap(); let half_rotated = rotate_packed_ciphertext_slots_left( &registered_params, &half_key, &ciphertext, half_rotation, ) .unwrap(); validate_exact_ciphertext( &registered_params, &secret_key, &half_rotated, half_bound, "single-key packed RotateLeft output", ) .unwrap(); let missing_power = powers[0]; bfv_packed_rotate_left_output_bound(&registered_params, &galois_keys[1..], input_bound, 1) .assert_err(&format!("automorphism power {missing_power}")); bfv_packed_rotate_left_output_bound( &registered_params, &galois_keys, input_bound, u32::from(registered_params.polynomial_degree), ) .assert_err("full slot cycle"); let malformed_galois_key = test_galois_key(3, Vec::new()); let capacity = centered_residual_multiple_capacity(&registered_params); bfv_galois_key_switch_output_bound(&registered_params, &malformed_galois_key, capacity + 1) .assert_err("Galois key-switch input residual bound"); bfv_galois_key_switch_output_bound(&registered_params, &malformed_galois_key, input_bound) .assert_err("Galois key"); bfv_packed_rotate_left_output_bound( &registered_params, core::slice::from_ref(&malformed_galois_key), capacity + 1, 1, ) .assert_err("packed RotateLeft input residual bound"); bfv_packed_rotate_left_output_bound( &registered_params, core::slice::from_ref(&malformed_galois_key), input_bound, u32::from(registered_params.polynomial_degree), ) .assert_err("full slot cycle"); bfv_packed_rotate_left_output_bound( &registered_params, core::slice::from_ref(&malformed_galois_key), input_bound, 1, ) .assert_err("Galois key"); let small_params = params(); let (small_secret_key, _, _) = keygen_from_seed(&small_params, b"bfv-small-packed-bound-keygen").unwrap(); let small_galois_key = galois_key_from_seed( &small_params, &small_secret_key, 3, b"bfv-small-packed-bound-key", ) .unwrap(); let small_input_bound = exact_fresh_bound(&small_params).unwrap(); bfv_galois_key_switch_output_bound(&small_params, &small_galois_key, small_input_bound) .assert_err("Galois key-switch output residual bound"); });
bfv_logical_case!(#[test] sync packed_rotate_left_with_galois_schedule_rejects_missing_key, "packed_rotate_left_with_galois_schedule_rejects_missing_key", 164, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "adaf87ae3f14b4ec79590ad291e86e54ca14a96757bb4152cf7d43931e240b1f", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-packed-arbitrary-rotate-missing-keygen").unwrap(); let powers = packed_left_rotation_galois_automorphism_powers(&params, 1).unwrap(); let missing_power = powers[0]; let galois_keys = powers .iter() .skip(1) .map(|&power| { galois_key_from_seed( &params, &secret_key, power, b"bfv-packed-arbitrary-rotate-missing-key", ) .unwrap() }) .collect::<Vec<_>>(); let packed_plaintext = encode_packed_plaintext_slots(&params, &vec![0; params.degree()]).unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &packed_plaintext, b"bfv-packed-arbitrary-rotate-missing-ciphertext", ) .unwrap(); rotate_packed_ciphertext_slots_left_with_galois_keys(&params, &galois_keys, &ciphertext, 1) .assert_err(&format!("automorphism power {missing_power}")); });
bfv_logical_case!(#[test] sync packed_rotate_left_rejects_duplicate_and_malformed_extra_galois_keys, "packed_rotate_left_rejects_duplicate_and_malformed_extra_galois_keys", 165, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2f909a3064fad4b40632f951e9302ebf6fef08a6ed3d5a2a0f22a2c3dbcd01d2", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-packed-rotate-key-set-keygen").unwrap(); let one_step_powers = packed_left_rotation_galois_automorphism_powers(&params, 1).unwrap(); let galois_keys = one_step_powers .iter() .map(|&power| { galois_key_from_seed( &params, &secret_key, power, b"bfv-packed-rotate-key-set-key", ) .unwrap() }) .collect::<Vec<_>>(); let packed_plaintext = encode_packed_plaintext_slots(&params, &vec![0; params.degree()]).unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &packed_plaintext, b"bfv-packed-rotate-key-set-ciphertext", ) .unwrap(); let mut duplicate_keys = galois_keys.clone(); duplicate_keys.push(galois_keys[0].clone()); assert_errors_contain!( "duplicate Galois key"; rotate_packed_ciphertext_slots_left_with_galois_keys( &params, &duplicate_keys, &ciphertext, 1, ), rotate_packed_ciphertext_slots_left_with_galois_keys_rns_exact( &params, &chain, &duplicate_keys, &ciphertext, 1, ), ); let half_rotation = u32::from(params.polynomial_degree) / 2; let half_power = packed_left_rotation_galois_automorphism_power(&params, half_rotation).unwrap(); let half_key = galois_key_from_seed( &params, &secret_key, half_power, b"bfv-packed-rotate-key-set-half-key", ) .unwrap(); let mut malformed_extra_key = galois_key_from_seed( &params, &secret_key, 3, b"bfv-packed-rotate-malformed-extra", ) .unwrap(); malformed_extra_key.entries.pop(); let malformed_extra_keys = vec![half_key, malformed_extra_key]; assert_errors_contain!( "Galois key expected"; rotate_packed_ciphertext_slots_left_with_galois_keys( &params, &malformed_extra_keys, &ciphertext, half_rotation, ), rotate_packed_ciphertext_slots_left_with_galois_keys_rns_exact( &params, &chain, &malformed_extra_keys, &ciphertext, half_rotation, ), ); });
bfv_logical_case!(#[test] sync packed_rotate_left_preflights_galois_key_set_entries_before_shapes, "packed_rotate_left_preflights_galois_key_set_entries_before_shapes", 166, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9b812e128617f2a518275a5083b21342f45c829bbfaa6d3f49ef1de663f7c08b", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = bounded_noise_packed_params(); let rns_chain = bounded_multiply_chain(); let (secret_key, _, _) = keygen_from_seed(&params, b"bfv-packed-key-set-preflight-keygen").unwrap(); let valid_key = galois_key_from_seed( &params, &secret_key, 3, b"bfv-packed-key-set-preflight-galois", ) .unwrap(); let mut malformed_key = valid_key.clone(); malformed_key.entries.pop(); let duplicate_malformed_keys = vec![malformed_key.clone(), valid_key]; let malformed_keys = vec![malformed_key.clone()]; let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); assert_errors_contain!( "duplicate Galois key"; validate_galois_key_set(&params, &duplicate_malformed_keys, "packed RotateLeft"), rotate_packed_ciphertext_slots_left_with_galois_keys( &params, &duplicate_malformed_keys, &malformed_ciphertext, 1, ), rotate_packed_ciphertext_slots_left_with_galois_keys_rns_exact( &params, &rns_chain, &duplicate_malformed_keys, &malformed_ciphertext, 1, ), bfv_packed_rotate_left_output_bound( &params, &duplicate_malformed_keys, 0, 1, ), ); assert_errors_contain!( "Galois key expected"; rotate_packed_ciphertext_slots_left_with_galois_keys( &params, &malformed_keys, &malformed_ciphertext, 1, ), rotate_packed_ciphertext_slots_left_with_galois_keys_rns_exact( &params, &rns_chain, &malformed_keys, &malformed_ciphertext, 1, ), ); let bounded_params = bounded_noise_packed_params(); let bounded_rns_chain = bounded_multiply_chain(); let decomposition_chain = test_rns_chain(bounded_rns_chain.moduli[..2].to_vec()); let (bounded_secret_key, _) = keygen_bounded_noise_from_seed( &bounded_params, b"bfv-bounded-packed-key-set-preflight-keygen", ) .unwrap(); let bounded_valid_key = galois_key_bounded_noise_from_seed( &bounded_params, &bounded_secret_key, 3, b"bfv-bounded-packed-key-set-preflight-galois", ) .unwrap(); let mut bounded_malformed_key = bounded_valid_key.clone(); bounded_malformed_key.entries.pop(); let bounded_malformed_keys = vec![bounded_malformed_key.clone()]; let bounded_duplicate_keys = vec![bounded_malformed_key, bounded_valid_key]; let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&bounded_params).unwrap(); assert_errors_contain!( "duplicate Galois key"; rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise( &bounded_params, &bounded_duplicate_keys, &malformed_ciphertext, 1, ), rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_rns_exact( &bounded_params, &bounded_rns_chain, &bounded_duplicate_keys, &malformed_ciphertext, 1, ), rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_rns_basis_extension_exact( &bounded_params, &decomposition_chain, &bounded_rns_chain, &bounded_duplicate_keys, &malformed_ciphertext, 1, ), bounded_packed_rotate_output_bound( &bounded_params, &bounded_duplicate_keys, fresh_bound, 1, ), ); assert_errors_contain!( "Galois key expected"; rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise( &bounded_params, &bounded_malformed_keys, &malformed_ciphertext, 1, ), rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_rns_exact( &bounded_params, &bounded_rns_chain, &bounded_malformed_keys, &malformed_ciphertext, 1, ), rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_rns_basis_extension_exact( &bounded_params, &decomposition_chain, &bounded_rns_chain, &bounded_malformed_keys, &malformed_ciphertext, 1, ), ); let registered_params = ram_lfe_bfv_parameters_v1(); let (registered_secret_key, _, _) = keygen_from_seed( &registered_params, b"bfv-packed-registered-entry-preflight-keygen", ) .unwrap(); let mut registered_malformed_key = galois_key_from_seed( &registered_params, &registered_secret_key, 3, b"bfv-packed-registered-entry-preflight-galois", ) .unwrap(); registered_malformed_key.entries.pop(); let registered_malformed_keys = vec![registered_malformed_key]; rotate_packed_ciphertext_slots_left_with_galois_keys_registered_rns_exact( &registered_params, &registered_malformed_keys, &malformed_ciphertext, 1, ) .assert_err("Galois key expected"); let (registered_bounded_secret_key, _) = keygen_bounded_noise_from_seed( &registered_params, b"bfv-packed-registered-bounded-entry-preflight-keygen", ) .unwrap(); let mut registered_bounded_malformed_key = galois_key_bounded_noise_from_seed( &registered_params, &registered_bounded_secret_key, 3, b"bfv-packed-registered-bounded-entry-preflight-galois", ) .unwrap(); registered_bounded_malformed_key.entries.pop(); let registered_bounded_malformed_keys = vec![registered_bounded_malformed_key]; assert_call_errors_contain!( "Galois key expected"; ( &registered_params, &registered_bounded_malformed_keys, &malformed_ciphertext, 1, ); rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_registered_rns_exact, rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_registered_rns_basis_extension_exact, ); });
bfv_logical_case!(#[test] sync packed_rotate_left_rejects_unrepresentable_rotation, "packed_rotate_left_rejects_unrepresentable_rotation", 167, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4975de7899549e37391b05c6f9a01573dbc7a7444b5a8d276cb2279ae12626fd", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); packed_left_rotation_galois_automorphism_power(&params, 1).assert_err("not representable"); });
bfv_logical_case!(#[test] sync galois_keys_reject_noncanonical_powers_and_malformed_entries, "galois_keys_reject_noncanonical_powers_and_malformed_entries", 168, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "41350fb1646f8d41a3d2d435423ad187d68f681db3c4557b159e7bed096ca6ab", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-galois-invalid-keygen").unwrap(); for (power, message) in [(0, "1..16"), (2, "coprime"), (16, "1..16")] { galois_key_from_seed(&params, &secret_key, power, b"bfv-galois-invalid") .assert_err(message); } let ciphertext = encrypt_from_seed(&params, &public_key, &[1], b"bfv-galois-invalid-ciphertext").unwrap(); let mut malformed = galois_key_from_seed(&params, &secret_key, 3, b"bfv-galois-malformed").unwrap(); malformed.entries.pop(); apply_galois_automorphism_ciphertext(&params, &malformed, &ciphertext) .assert_err("Galois key expected"); });
bfv_logical_case!(#[test] sync galois_key_generation_self_checks_key_switch_residuals, "galois_key_generation_self_checks_key_switch_residuals", 169, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9c7fd68082b59ba4e0494990ce0d454ccf878498389456c008bfc4009d0d948e", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = params(); let (secret_key, _, _) = keygen_from_seed(&params, b"bfv-galois-self-check-keygen").unwrap(); let galois_key = galois_key_from_seed(&params, &secret_key, 3, b"bfv-galois-self-check-key").unwrap(); let target_secret = apply_galois_automorphism_poly(&params, &secret_key.s, galois_key.automorphism_power) .unwrap(); validate_key_switch_entry_residuals( &params, &secret_key.s, &target_secret, &galois_key.entries, "standalone generated Galois key", ) .unwrap(); let mut tampered = galois_key; tampered.entries[0].b[0] = add_mod_u64(tampered.entries[0].b[0], 1, params.ciphertext_modulus); validate_key_switch_entry_residuals( &params, &secret_key.s, &target_secret, &tampered.entries, "standalone generated Galois key", ) .assert_err("non-plaintext-multiple"); });
bfv_logical_case!(#[test] sync key_switch_primitives_reject_truncated_entries_before_digit_zip, "key_switch_primitives_reject_truncated_entries_before_digit_zip", 170, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "1f5d00cd328f16c2eef8872e5bebdead4336f324f77ebf8d2d7fbd1bae14c99e", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { fn malformed_key_with_expected_entry_count( params: &BfvParameters, ) -> Vec<BfvRelinearizationKeyEntry> { let entry_count = params.decomposition_digits().unwrap(); vec![test_relinearization_entry(Vec::new(), Vec::new()); entry_count] } let params = params(); let (_, _, relinearization_key) = keygen_from_seed(&params, b"bfv-key-switch-truncated-keygen").unwrap(); let mut truncated_entries = relinearization_key.entries.clone(); truncated_entries.pop().unwrap(); let zero = zero_poly(&params); let malformed_poly = Vec::new(); let malformed_entries = malformed_key_with_expected_entry_count(&params); key_switch(&params, &truncated_entries, &zero, &zero, &zero) .assert_err("key switch key expected"); key_switch( &params, &malformed_entries, &malformed_poly, &malformed_poly, &malformed_poly, ) .assert_err("key switch key b[0] length"); let rns_params = rns_exact_params(); let rns_chain = rns_exact_chain(); let (_, _, rns_relinearization_key) = keygen_from_seed(&rns_params, b"bfv-rns-key-switch-truncated-keygen").unwrap(); let mut rns_truncated_entries = rns_relinearization_key.entries.clone(); rns_truncated_entries.pop().unwrap(); let rns_zero = zero_poly(&rns_params); key_switch_rns_exact( &rns_params, &rns_chain, &rns_truncated_entries, &rns_zero, &rns_zero, &rns_zero, ) .assert_err("RNS exact key switch key expected"); let rns_malformed_entries = malformed_key_with_expected_entry_count(&rns_params); let rns_malformed_poly = Vec::new(); key_switch_rns_exact( &rns_params, &rns_chain, &rns_malformed_entries, &rns_malformed_poly, &rns_malformed_poly, &rns_malformed_poly, ) .assert_err("RNS exact key switch key b[0] length"); let bounded_params = bounded_multiply_params(); let evaluator_chain = bounded_multiply_chain(); let decomposition_chain = test_rns_chain(evaluator_chain.moduli[..2].to_vec()); let bounded_malformed_entries = malformed_key_with_expected_entry_count(&bounded_params); let bounded_malformed_poly = Vec::new(); key_switch_rns_exact_with_basis_extension( &bounded_params, &decomposition_chain, &evaluator_chain, &bounded_malformed_entries, &bounded_malformed_poly, &bounded_malformed_poly, &bounded_malformed_poly, ) .assert_err("RNS basis-extension key switch key b[0] length"); let malformed_digits = [test_rns_poly(Vec::new())]; key_switch_rns_exact_with_digit_polynomials( &rns_params, &rns_chain, &rns_malformed_entries, &rns_malformed_poly, &rns_malformed_poly, &malformed_digits, ) .assert_err("RNS exact key switch key b[0] length"); });
bfv_logical_case!(#[test] sync multiply_preflights_relinearization_entries_before_ciphertext_shapes, "multiply_preflights_relinearization_entries_before_ciphertext_shapes", 171, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "46d893b45814ed119140a1fe8370d619fc261ebbfe053a49fb63622e9981915f", "8c19401367d9c2340a27cf35592aefd4861ad2bf1d251b85db832acbb3a0f609", 1 => { fn malformed_key_with_expected_entry_count(params: &BfvParameters) -> BfvRelinearizationKey { let entry_count = params.decomposition_digits().unwrap(); test_relinearization_key(vec![ test_relinearization_entry(Vec::new(), Vec::new()); entry_count ]) } let params = params(); let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); let truncated_relinearization_key = test_relinearization_key(Vec::new()); let malformed_entry_relinearization_key = malformed_key_with_expected_entry_count(&params); let zero_ct = zero_ciphertext(&params); multiply_ciphertexts( &params, &truncated_relinearization_key, &malformed_ciphertext, &malformed_ciphertext, ) .assert_err("relinearization key expected"); assert_errors_contain!( "relinearization key b[0] length"; multiply_ciphertexts( &params, &malformed_entry_relinearization_key, &malformed_ciphertext, &malformed_ciphertext, ), multiply_ciphertexts( &params, &malformed_entry_relinearization_key, &zero_ct, &zero_ct, ), ); multiply_ciphertexts_bounded_noise( &params, &truncated_relinearization_key, &malformed_ciphertext, &malformed_ciphertext, ) .assert_err("bounded-noise relinearization key expected"); multiply_ciphertexts_bounded_noise( &params, &malformed_entry_relinearization_key, &malformed_ciphertext, &malformed_ciphertext, ) .assert_err("bounded-noise relinearization key b[0] length"); let rns_params = rns_exact_params(); let rns_chain = rns_exact_chain(); let rns_malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); let rns_zero_ciphertext = zero_ciphertext(&rns_params); let rns_truncated_relinearization_key = test_relinearization_key(Vec::new()); let rns_malformed_entry_relinearization_key = malformed_key_with_expected_entry_count(&rns_params); multiply_ciphertexts_rns_exact( &rns_params, &rns_chain, &rns_truncated_relinearization_key, &rns_malformed_ciphertext, &rns_malformed_ciphertext, ) .assert_err("RNS exact relinearization key expected"); assert_errors_contain!( "RNS exact relinearization key b[0] length"; multiply_ciphertexts_rns_exact( &rns_params, &rns_chain, &rns_malformed_entry_relinearization_key, &rns_malformed_ciphertext, &rns_malformed_ciphertext, ), multiply_ciphertexts_rns_exact( &rns_params, &rns_chain, &rns_malformed_entry_relinearization_key, &rns_zero_ciphertext, &rns_zero_ciphertext, ), ); let bounded_rns_params = bounded_multiply_params(); let bounded_rns_chain = bounded_multiply_chain(); let bounded_decomposition_chain = test_rns_chain(bounded_rns_chain.moduli[..2].to_vec()); let bounded_malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); let bounded_truncated_relinearization_key = test_relinearization_key(Vec::new()); let bounded_malformed_entry_relinearization_key = malformed_key_with_expected_entry_count(&bounded_rns_params); multiply_ciphertexts_bounded_noise_rns_exact( &bounded_rns_params, &bounded_rns_chain, &bounded_truncated_relinearization_key, &bounded_malformed_ciphertext, &bounded_malformed_ciphertext, ) .assert_err("bounded-noise RNS relinearization key expected"); multiply_ciphertexts_bounded_noise_rns_exact( &bounded_rns_params, &bounded_rns_chain, &bounded_malformed_entry_relinearization_key, &bounded_malformed_ciphertext, &bounded_malformed_ciphertext, ) .assert_err("bounded-noise RNS relinearization key b[0] length"); multiply_ciphertexts_bounded_noise_rns_basis_extension_exact( &bounded_rns_params, &bounded_decomposition_chain, &bounded_rns_chain, &bounded_truncated_relinearization_key, &bounded_malformed_ciphertext, &bounded_malformed_ciphertext, ) .assert_err("bounded-noise basis-extension RNS relinearization key expected"); multiply_ciphertexts_bounded_noise_rns_basis_extension_exact( &bounded_rns_params, &bounded_decomposition_chain, &bounded_rns_chain, &bounded_malformed_entry_relinearization_key, &bounded_malformed_ciphertext, &bounded_malformed_ciphertext, ) .assert_err("bounded-noise basis-extension RNS relinearization key b[0] length"); let non_prefix_scale_round_source_chain = test_rns_chain(vec![ bounded_rns_chain.moduli[0], bounded_rns_chain.moduli[1], 4_292_805_217, ]); validate_rns_centered_scale_round_source_chain( &bounded_rns_params, &non_prefix_scale_round_source_chain, "test non-prefix centered scale-round source", ) .unwrap(); assert!( !bounded_rns_chain .moduli .as_slice() .starts_with(non_prefix_scale_round_source_chain.moduli.as_slice()) ); multiply_ciphertexts_bounded_noise_rns_basis_extension_with_scale_round_source_exact( &bounded_rns_params, &non_prefix_scale_round_source_chain, &bounded_decomposition_chain, &bounded_rns_chain, &bounded_malformed_entry_relinearization_key, &bounded_malformed_ciphertext, &bounded_malformed_ciphertext, ) .assert_err("source chain must be a prefix of the evaluator chain"); let registered_params = ram_lfe_bfv_parameters_v1(); let registered_malformed_entry_relinearization_key = malformed_key_with_expected_entry_count(&registered_params); multiply_ciphertexts_registered_rns_exact( &registered_params, &registered_malformed_entry_relinearization_key, &malformed_ciphertext, &malformed_ciphertext, ) .assert_err("RNS exact relinearization key b[0] length"); assert_call_errors_contain!( "bounded-noise basis-extension RNS relinearization key b[0] length"; ( &registered_params, &registered_malformed_entry_relinearization_key, &malformed_ciphertext, &malformed_ciphertext, ); multiply_ciphertexts_bounded_noise_registered_rns_exact, multiply_ciphertexts_bounded_noise_registered_rns_basis_extension_exact, ); });
bfv_logical_case!(#[test] sync rns_key_switch_rejects_too_narrow_chain_before_key_material, "rns_key_switch_rejects_too_narrow_chain_before_key_material", 172, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8a6eb597ab410fd1ee9bebd0fde7e87976acfae2dc4d3fdd6f660a9145930008", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let rns_params = rns_exact_params(); let (_, _, rns_relinearization_key) = keygen_from_seed(&rns_params, b"bfv-rns-key-switch-chain-preflight-keygen").unwrap(); let mut truncated_entries = rns_relinearization_key.entries.clone(); truncated_entries.pop().unwrap(); let rns_zero = zero_poly(&rns_params); let addition_only_chain = test_rns_chain(vec![73, 89]); addition_only_chain .validate_exact_ciphertext_modulus_addition_coverage(&rns_params) .unwrap(); addition_only_chain .validate_exact_ciphertext_modulus_negacyclic_product_coverage(&rns_params) .unwrap_err(); key_switch_rns_exact( &rns_params, &addition_only_chain, &truncated_entries, &rns_zero, &rns_zero, &rns_zero, ) .assert_err("negacyclic product bound"); });
bfv_logical_case!(#[test] sync rns_exact_public_entrypoints_preflight_chain_before_late_operation_errors, "rns_exact_public_entrypoints_preflight_chain_before_late_operation_errors", 173, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "80bdb710f3aad73fb49649a991d938729f732ebe9d9508815981b4238f1020fd", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let rns_params = rns_exact_params(); let addition_too_narrow_chain = BfvRnsModulusChain { moduli: vec![73] }; addition_too_narrow_chain .validate_for_parameters(&rns_params) .unwrap(); addition_too_narrow_chain .validate_exact_ciphertext_modulus_addition_coverage(&rns_params) .unwrap_err(); let product_too_narrow_chain = test_rns_chain(vec![73, 89]); product_too_narrow_chain .validate_exact_ciphertext_modulus_addition_coverage(&rns_params) .unwrap(); product_too_narrow_chain .validate_exact_ciphertext_modulus_negacyclic_product_coverage(&rns_params) .unwrap_err(); let (secret_key, public_key, relinearization_key) = keygen_from_seed(&rns_params, b"bfv-rns-public-preflight-keygen").unwrap(); let ciphertext = encrypt_from_seed( &rns_params, &public_key, &[1, 2], b"bfv-rns-public-preflight-ciphertext", ) .unwrap(); let rhs = encrypt_from_seed( &rns_params, &public_key, &[3, 4], b"bfv-rns-public-preflight-rhs", ) .unwrap(); let bootstrap_key = exact_bootstrap_key_from_seed( &rns_params, &public_key, "rns-public-preflight", 1, b"bfv-rns-public-preflight-bootstrap", ) .unwrap(); let full_cycle_rotation_key = rotation_key_from_seed( &rns_params, &public_key, 2, b"bfv-rns-public-preflight-rotation", ) .unwrap(); let galois_key = galois_key_from_seed( &rns_params, &secret_key, 3, b"bfv-rns-public-preflight-galois", ) .unwrap(); assert_errors_contain!( "addition bound"; bootstrap_ciphertext_rns_exact_round( &rns_params, &addition_too_narrow_chain, &bootstrap_key, &ciphertext, 0, ), rotate_ciphertext_slots_left_rns_exact( &rns_params, &addition_too_narrow_chain, &full_cycle_rotation_key, &[ciphertext.clone(), rhs.clone()], ), ); assert_errors_contain!( "negacyclic product bound"; multiply_ciphertexts_rns_exact( &rns_params, &product_too_narrow_chain, &relinearization_key, &ciphertext, &rhs, ), multiply_plaintext_polynomial_rns_exact( &rns_params, &product_too_narrow_chain, &ciphertext, &[1, 0], ), apply_galois_automorphism_ciphertext_rns_exact( &rns_params, &product_too_narrow_chain, &galois_key, &ciphertext, ), rotate_packed_ciphertext_slots_left_with_galois_keys_rns_exact( &rns_params, &product_too_narrow_chain, &[], &ciphertext, 0, ), ); });
bfv_logical_case!(#[test] sync bounded_noise_basis_extension_public_entrypoints_preflight_corridors_before_late_errors, "bounded_noise_basis_extension_public_entrypoints_preflight_corridors_before_late_errors", 174, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "95977f5e6d75cf5082164276098bf05ff03e6c2d7b9d216d0c085801f4b32f56", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); let malformed_relinearization_key = test_relinearization_key(Vec::new()); let malformed_galois_key = test_galois_key(3, Vec::new()); validate_galois_key_metadata(&params, &malformed_galois_key).unwrap(); let malformed_rotation_key = test_rotation_key(1, malformed_ciphertext.clone()); let evaluator_chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let addition_too_narrow_chain = test_rns_chain(vec![RAM_LFE_BFV_RNS_MODULI_V1[0]]); multiply_ciphertexts_bounded_noise_rns_basis_extension_exact( &params, &addition_too_narrow_chain, &addition_too_narrow_chain, &malformed_relinearization_key, &malformed_ciphertext, &malformed_ciphertext, ) .assert_err("ciphertext modulus"); let non_prefix_decomposition_chain = test_rns_chain(evaluator_chain.moduli[4..].to_vec()); validate_rns_key_switch_decomposition_chain( &params, &non_prefix_decomposition_chain, "test non-prefix decomposition", ) .unwrap(); assert_errors_contain!( "prefix of the evaluator chain"; multiply_ciphertexts_bounded_noise_rns_basis_extension_exact( &params, &non_prefix_decomposition_chain, &evaluator_chain, &malformed_relinearization_key, &malformed_ciphertext, &malformed_ciphertext, ), apply_galois_automorphism_ciphertext_bounded_noise_rns_basis_extension_exact( &params, &non_prefix_decomposition_chain, &evaluator_chain, &malformed_galois_key, &malformed_ciphertext, ), rotate_ciphertext_slots_left_bounded_noise_rns_basis_extension_exact( &params, &non_prefix_decomposition_chain, &evaluator_chain, &malformed_rotation_key, &[malformed_ciphertext.clone(), malformed_ciphertext.clone()], ), bfv_rotate_slots_left_bounded_noise_rns_basis_extension_output_bounds( &params, &non_prefix_decomposition_chain, &evaluator_chain, &malformed_rotation_key, &[0, 0], ), rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_rns_basis_extension_exact( &params, &non_prefix_decomposition_chain, &evaluator_chain, std::slice::from_ref(&malformed_galois_key), &malformed_ciphertext, 1, ), ); });
bfv_logical_case!(#[test] sync shared_key_validators_reject_malformed_parameters_first, "shared_key_validators_reject_malformed_parameters_first", 175, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "139e977092d4b815f95aee8edf8cabe8755ebc4aee861fce4c8985b071b28be8", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let mut invalid_params = material.params; invalid_params.decomposition_base_log = 0; let bootstrap_key = bootstrap_key_with_rounds( "bootstrap-refresh-key", BFV_BOOTSTRAP_KEY_DEFAULT_MAX_REFRESH_ROUNDS, &material.zero_refresh, vec![material.zero_refresh.clone()], ); validate_secret_key(&invalid_params, &material.secret_key) .assert_malformed_params("secret-key validation must reject malformed parameters"); validate_public_key(&invalid_params, &material.public_key) .assert_malformed_params("public-key validation must reject malformed parameters"); validate_rotation_key(&invalid_params, &material.rotation_key) .assert_malformed_params("rotation-key validation must reject malformed parameters"); validate_relinearization_key(&invalid_params, &material.relinearization_key) .assert_malformed_params("relinearization-key validation must reject malformed parameters"); validate_galois_key(&invalid_params, &material.galois_key) .assert_malformed_params("Galois-key validation must reject malformed parameters"); validate_key_switch_entries( &invalid_params, &material.relinearization_key.entries, "direct key-switch entries", ) .assert_malformed_params("key-switch entry validation must reject malformed parameters"); validate_bootstrap_key(&invalid_params, &bootstrap_key) .assert_malformed_params("bootstrap-key validation must reject malformed parameters"); });
bfv_logical_case!(#[test] sync bfv_shape_validators_reject_malformed_parameters_first, "bfv_shape_validators_reject_malformed_parameters_first", 176, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a21a4f9f4b3e522853792f6086643428805b9a8e2ee39332a65742abc19ef6f8", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let mut invalid_params = material.params; invalid_params.decomposition_base_log = 0; let affine_circuit = test_affine_circuit(vec![vec![1]], vec![0]); let rns_polynomial = test_rns_poly(Vec::new()); validate_plaintext(&invalid_params, &[0]) .assert_malformed_params("plaintext validation must reject malformed parameters"); validate_ciphertext(&invalid_params, &material.zero_refresh) .assert_malformed_params("ciphertext validation must reject malformed parameters"); validate_poly( &invalid_params, &material.zero_refresh.c0, "direct polynomial", ) .assert_malformed_params("polynomial validation must reject malformed parameters"); validate_galois_automorphism_power(&invalid_params, 3) .map(|_| ()) .assert_malformed_params("Galois automorphism validation must reject malformed parameters"); affine_circuit .validate(&invalid_params, 1) .assert_malformed_params("affine circuit validation must reject malformed parameters"); validate_rns_polynomial(&invalid_params, &rns_exact_chain(), &rns_polynomial) .assert_malformed_params("RNS polynomial validation must reject malformed parameters"); });
bfv_logical_case!(#[test] sync evaluation_key_bundle_rejects_adversarial_rotation_metadata, "evaluation_key_bundle_rejects_adversarial_rotation_metadata", 177, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "553be0c5b9014f269b5ec7aa058ee54caa1756a3af532b41b87bb263d4d955bf", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let duplicate_rotation = test_evaluation_key_bundle( material.relinearization_key.clone(), vec![material.rotation_key.clone(), material.rotation_key.clone()], Vec::new(), None, ); duplicate_rotation.assert_validation_err( &material.params, "duplicate rotation key", "duplicate rotation keys must be rejected", ); let zero_step_rotation = test_evaluation_key_bundle( material.relinearization_key.clone(), vec![test_rotation_key(0, material.zero_refresh.clone())], Vec::new(), None, ); zero_step_rotation.assert_validation_err( &material.params, "greater than zero", "zero-step rotation keys must be rejected", ); let mut malformed_rotation_key = material.rotation_key; malformed_rotation_key.zero_refresh.c0.pop(); let malformed_rotation = test_evaluation_key_bundle( material.relinearization_key.clone(), vec![malformed_rotation_key], Vec::new(), None, ); malformed_rotation.assert_validation_err( &material.params, "ciphertext c0 length", "malformed rotation refresh ciphertext must be rejected", ); });
bfv_logical_case!(#[test] sync evaluation_key_bundle_digest_rejects_inert_refresh_material, "evaluation_key_bundle_digest_rejects_inert_refresh_material", 178, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "98b6c6d32a8ef89d3834b7b904414219402bb1b84b9b998832beaef17cf2e66a", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let all_zero_refresh = zero_ciphertext(&material.params); let all_zero_rotation = test_evaluation_key_bundle( material.relinearization_key.clone(), vec![test_rotation_key( material.rotation_key.rotation_steps, all_zero_refresh.clone(), )], Vec::new(), None, ); all_zero_rotation.validate(&material.params).unwrap(); all_zero_rotation.validate_zero_refreshes(&material.params, &material.secret_key).assert_err("evaluation-key bundle rotation_keys[0].zero_refresh must not be an all-zero ciphertext"); all_zero_rotation .digest(&material.params) .assert_err("all-zero refresh ciphertext"); let all_zero_bootstrap_descriptor = bundle_with_bootstrap( material.relinearization_key.clone(), bootstrap_key_with_rounds( "bootstrap-refresh-key", 1, &all_zero_refresh, vec![all_zero_refresh.clone()], ), ); all_zero_bootstrap_descriptor .validate(&material.params) .unwrap(); all_zero_bootstrap_descriptor .digest(&material.params) .assert_err("all-zero refresh ciphertext"); let all_zero_bootstrap_round = bundle_with_bootstrap( material.relinearization_key.clone(), bootstrap_key_with_rounds( "bootstrap-refresh-key", 2, &material.zero_refresh, vec![material.zero_refresh.clone(), all_zero_refresh], ), ); all_zero_bootstrap_round.validate(&material.params).unwrap(); all_zero_bootstrap_round .digest(&material.params) .assert_err("all-zero refresh ciphertext"); let bootstrap_key = exact_bootstrap_key_from_seed( &material.params, &material.public_key, "bundle-digest-refresh-key", 2, b"bfv-bundle-digest-refresh-helper", ) .unwrap(); let mut drifted_zero_refresh = bootstrap_key.clone(); drifted_zero_refresh.zero_refresh = drifted_zero_refresh.round_refreshes[1].clone(); let drifted_zero_refresh_bundle = bundle_with_bootstrap(material.relinearization_key.clone(), drifted_zero_refresh); validate_evaluation_key_bundle_digest_refresh_material_v1(&drifted_zero_refresh_bundle) .assert_err("zero_refresh must match round_refreshes[0]"); let mut duplicated_round_refresh = bootstrap_key; duplicated_round_refresh.round_refreshes[1] = duplicated_round_refresh.round_refreshes[0].clone(); let duplicated_round_refresh_bundle = bundle_with_bootstrap( material.relinearization_key.clone(), duplicated_round_refresh, ); validate_evaluation_key_bundle_digest_refresh_material_v1(&duplicated_round_refresh_bundle) .assert_err("duplicate round refresh ciphertext"); });
bfv_logical_case!(#[test] sync evaluation_key_bundle_rejects_adversarial_bootstrap_key_ids, "evaluation_key_bundle_rejects_adversarial_bootstrap_key_ids", 179, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ed34ad2e4759f0f0e15aeac18e29a2c19a5893aa4790b90f9a1c8eacaa920c8e", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); for (key_id, expected, context) in [ ( "   ", "bootstrap key id", "blank bootstrap key ids must be rejected", ), ( "replace_before_production", "placeholder text", "placeholder bootstrap key ids must be rejected", ), ( "\0replace_before_production\0", "placeholder text", "binary-decorated placeholder bootstrap key ids must be rejected", ), ( "re\0place_before_production", "placeholder text", "binary-split placeholder bootstrap key ids must be rejected", ), ( " re\0place_before_production", "placeholder text", "whitespace-prefixed binary-split placeholder bootstrap key ids must be rejected before canonicality", ), ( " replace_before_production", "placeholder text", "whitespace-prefixed placeholder bootstrap key ids must be rejected before canonicality", ), ] { let bundle = bundle_with_bootstrap( material.relinearization_key.clone(), bootstrap_key_with_rounds( key_id, BFV_BOOTSTRAP_KEY_DEFAULT_MAX_REFRESH_ROUNDS, &material.zero_refresh, vec![material.zero_refresh.clone()], ), ); bundle.assert_validation_err(&material.params, expected, context); } let padded_bootstrap_key = bundle_with_bootstrap( material.relinearization_key.clone(), bootstrap_key_with_rounds( " bootstrap-refresh-key", BFV_BOOTSTRAP_KEY_DEFAULT_MAX_REFRESH_ROUNDS, &material.zero_refresh, vec![material.zero_refresh.clone()], ), ); padded_bootstrap_key .digest(&material.params) .assert_err("canonical"); for key_id in ["bootstrap\nkey", "bootstrap/key"] { let bootstrap_key = bootstrap_key_with_rounds( key_id, BFV_BOOTSTRAP_KEY_DEFAULT_MAX_REFRESH_ROUNDS, &material.zero_refresh, vec![material.zero_refresh.clone()], ); bootstrap_ciphertext(&material.params, &bootstrap_key, &material.zero_refresh) .assert_err("ASCII alphanumeric"); } bootstrap_key_from_seed( &material.params, &material.public_key, "a".repeat(BFV_BOOTSTRAP_KEY_ID_MAX_BYTES + 1), b"bfv-oversized-bootstrap-key-id", ) .assert_err("maximum supported length"); });
bfv_logical_case!(#[test] sync evaluation_key_bundle_rejects_adversarial_bootstrap_round_metadata, "evaluation_key_bundle_rejects_adversarial_bootstrap_round_metadata", 180, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "cb6930079a35bc27d5468b6c988e4e38ae2f2955afabebf48d7682179cd8a972", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let zero_round_key = bundle_with_bootstrap( material.relinearization_key.clone(), bootstrap_key_with_rounds( "bootstrap-refresh-key", 0, &material.zero_refresh, Vec::new(), ), ); zero_round_key.assert_validation_err( &material.params, "max_refresh_rounds", "zero bootstrap refresh-round capacity must be rejected", ); exact_bootstrap_key_from_seed( &material.params, &material.public_key, "bootstrap-refresh-key", 0, b"bfv-zero-bootstrap-refresh-rounds", ) .assert_err("greater than zero"); bounded_bootstrap_key_from_seed( &material.params, &material.public_key, "bootstrap-refresh-key", 0, b"bfv-zero-bounded-noise-bootstrap-refresh-rounds", ) .assert_err("greater than zero"); exact_bootstrap_key_from_seed( &material.params, &material.public_key, "bootstrap-refresh-key", BFV_BOOTSTRAP_KEY_MAX_REFRESH_ROUNDS + 1, b"bfv-oversized-bootstrap-refresh-rounds", ) .assert_err("supported limit"); bounded_bootstrap_key_from_seed( &material.params, &material.public_key, "bootstrap-refresh-key", BFV_BOOTSTRAP_KEY_MAX_REFRESH_ROUNDS + 1, b"bfv-oversized-bounded-noise-bootstrap-refresh-rounds", ) .assert_err("supported limit"); let missing_round_refresh = bundle_with_bootstrap( material.relinearization_key.clone(), bootstrap_key_with_rounds( "bootstrap-refresh-key", 2, &material.zero_refresh, vec![material.zero_refresh.clone()], ), ); missing_round_refresh.assert_validation_err( &material.params, "round refresh ciphertexts", "missing per-round bootstrap refresh material must be rejected", ); let mut malformed_zero_refresh = material.zero_refresh.clone(); malformed_zero_refresh.c0.pop(); let malformed_missing_round_refresh = bundle_with_bootstrap( material.relinearization_key.clone(), bootstrap_key_with_rounds( "bootstrap-refresh-key", 2, &malformed_zero_refresh, vec![malformed_zero_refresh.clone()], ), ); malformed_missing_round_refresh.assert_validation_err( &material.params, "round refresh ciphertexts", "bootstrap round-count metadata must be rejected before malformed refresh shapes", ); let duplicate_round_refresh = bundle_with_bootstrap( material.relinearization_key.clone(), bootstrap_key_with_rounds( "bootstrap-refresh-key", 2, &material.zero_refresh, vec![material.zero_refresh.clone(), material.zero_refresh.clone()], ), ); duplicate_round_refresh.assert_validation_err( &material.params, "duplicate round refresh", "duplicate per-round bootstrap refresh material must be rejected", ); });
bfv_logical_case!(#[test] sync evaluation_key_bundle_rejects_adversarial_galois_and_bundle_metadata, "evaluation_key_bundle_rejects_adversarial_galois_and_bundle_metadata", 181, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "81b0699ae6bac8a5d8093d0cb5268f2c6344ff07e90a9c44c1e8a36e44197b1a", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let duplicate_galois = test_evaluation_key_bundle( material.relinearization_key.clone(), Vec::new(), vec![material.galois_key.clone(), material.galois_key.clone()], None, ); duplicate_galois.assert_validation_err( &material.params, "duplicate Galois key", "duplicate Galois keys must be rejected", ); let mut malformed_galois_key = material.galois_key.clone(); malformed_galois_key.entries.pop(); let malformed_galois = test_evaluation_key_bundle( material.relinearization_key.clone(), Vec::new(), vec![malformed_galois_key], None, ); malformed_galois.assert_validation_err( &material.params, "Galois key expected", "malformed Galois key entries must be rejected", ); let oversized_galois_bundle = test_evaluation_key_bundle( material.relinearization_key.clone(), Vec::new(), vec![material.galois_key; BFV_EVALUATION_KEY_MAX_GALOIS_KEYS + 1], None, ); oversized_galois_bundle.assert_validation_err( &material.params, "Galois keys", "oversized Galois-key bundles must be rejected", ); let oversized_rotation_bundle = test_evaluation_key_bundle( material.relinearization_key, (1..=u32::try_from(BFV_EVALUATION_KEY_MAX_ROTATION_KEYS + 1).unwrap()) .map(|rotation_steps| test_rotation_key(rotation_steps, material.zero_refresh.clone())) .collect(), Vec::new(), None, ); oversized_rotation_bundle.assert_validation_err( &material.params, "rotation keys", "oversized rotation-key bundles must be rejected", ); });
bfv_logical_case!(#[test] sync evaluation_key_bundle_preflights_public_metadata_before_key_shapes, "evaluation_key_bundle_preflights_public_metadata_before_key_shapes", 182, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "7a92ee1de74c6fa17e07535770264ca021ac89203151a5535054890d1b951aaa", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let material = adversarial_key_material(); let malformed_relinearization_key = test_relinearization_key(Vec::new()); let assert_bundle_error_contains = |bundle: &BfvEvaluationKeyBundle, expected: &str, context: &str| { bundle.assert_validation_err(&material.params, expected, context); }; let duplicate_rotation = test_evaluation_key_bundle( malformed_relinearization_key.clone(), vec![material.rotation_key.clone(), material.rotation_key.clone()], Vec::new(), None, ); assert_bundle_error_contains( &duplicate_rotation, "duplicate rotation key", "duplicate rotation metadata must be rejected before malformed relinearization shapes", ); let zero_step_rotation = test_evaluation_key_bundle( malformed_relinearization_key.clone(), vec![test_rotation_key( 0, test_ciphertext(Vec::new(), Vec::new()), )], Vec::new(), None, ); assert_bundle_error_contains( &zero_step_rotation, "greater than zero", "zero rotation metadata must be rejected before malformed relinearization shapes", ); let mut malformed_galois_key = material.galois_key.clone(); malformed_galois_key.entries.pop(); let duplicate_galois = test_evaluation_key_bundle( malformed_relinearization_key.clone(), Vec::new(), vec![malformed_galois_key, material.galois_key.clone()], None, ); assert_bundle_error_contains( &duplicate_galois, "duplicate Galois key", "duplicate Galois metadata must be rejected before malformed key shapes", ); let malformed_bootstrap_key_id = bundle_with_bootstrap( malformed_relinearization_key.clone(), bootstrap_key_with_rounds( " bootstrap-refresh-key", 1, &material.zero_refresh, vec![material.zero_refresh.clone()], ), ); assert_bundle_error_contains( &malformed_bootstrap_key_id, "canonical", "bootstrap key-id metadata must be rejected before malformed relinearization shapes", ); malformed_bootstrap_key_id .digest(&material.params) .assert_err("canonical"); let missing_bootstrap_round = bundle_with_bootstrap( malformed_relinearization_key.clone(), bootstrap_key_with_rounds( "bootstrap-refresh-key", 2, &material.zero_refresh, vec![material.zero_refresh.clone()], ), ); assert_bundle_error_contains( &missing_bootstrap_round, "round refresh ciphertexts", "bootstrap round-count metadata must be rejected before malformed relinearization shapes", ); let shape_only_relinearization_error = test_evaluation_key_bundle( malformed_relinearization_key, vec![test_rotation_key( 1, test_ciphertext(Vec::new(), Vec::new()), )], Vec::new(), None, ); assert_bundle_error_contains( &shape_only_relinearization_error, "relinearization key expected", "valid public metadata should still reach key-material shape validation", ); });
bfv_logical_case!(#[cfg(feature = "bfv-accel")] #[test] sync add_mod_prime_handles_large_modulus_without_overflow, "add_mod_prime_handles_large_modulus_without_overflow", 183, "0162600ac759f33d93bcc3b3b520084940632b5ccb972849ae4b992647de3fda", "1d5d3b5234963609d1516a9c8aed4a4bc0d943670f6657fe27577c8e0ee3d1bc", "1eb641d49f279622a01f885b0b0e6676e8a712c39597d54ed5802133860484f6", 3 => { let modulus = u64::MAX - 58; assert_eq!(add_mod_prime(modulus - 2, 10, modulus), 8); assert_eq!(add_mod_prime(u64::MAX, u64::MAX, modulus), 116); assert_eq!(add_mod_prime(1, 1, 0), 0); });
bfv_logical_case!(#[cfg(feature = "bfv-accel")] #[test] sync sub_mod_prime_handles_large_modulus_without_overflow, "sub_mod_prime_handles_large_modulus_without_overflow", 184, "0162600ac759f33d93bcc3b3b520084940632b5ccb972849ae4b992647de3fda", "2d8e48398ff13a325e2dc04f4fccb8f49391aa1e51a0fc7e9e2dddd9fdb794c9", "a061f8d30e38c0aaf3f48f5f584cd4acc866020c7f1788f3be3a2a0cdb9e21a9", 2 => { let modulus = u64::MAX - 58; let lhs = 7; let rhs = modulus - 11; assert_eq!(sub_mod_prime(lhs, rhs, modulus), 18); assert_eq!(sub_mod_prime(1, 1, 0), 0); });
bfv_logical_case!(#[cfg(feature = "bfv-accel")] #[test] sync sub_mod_prime_reduces_unbounded_rhs_before_subtracting, "sub_mod_prime_reduces_unbounded_rhs_before_subtracting", 185, "0162600ac759f33d93bcc3b3b520084940632b5ccb972849ae4b992647de3fda", "24412ea0bd3cbb622d2dec200b51eee370502d9fb10ab2b9d646f164b08587ac", "70448b3d9d615d2ec094d91a5b33a35b83a4822e81edff5e45a006e11664682a", 1 => { let modulus = 17; let lhs = 3; let rhs = 41; assert_eq!(sub_mod_prime(lhs, rhs, modulus), 13); });
bfv_logical_case!(#[test] sync scalar_modular_helpers_handle_max_width_values, "scalar_modular_helpers_handle_max_width_values", 186, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ba2620c9e9d3bd5da355290b69e184e410a5e83df73f6e366c244cab2b979ffa", "526c45bac04ada3ff17ffcbf61df5af9ff1bb7a811dbd59919d015aeab4960be", 4 => { let modulus = u64::MAX; assert_eq!(add_mod_u64(modulus - 1, modulus - 2, modulus), modulus - 3); assert_eq!(mul_mod_u64(modulus - 1, modulus - 2, modulus), 2); assert_eq!(sub_mod_u64(1, modulus - 1, modulus), 2); assert_eq!(mod_q(-1, modulus), modulus - 1); });
bfv_logical_case!(#[test] sync identifier_envelope_roundtrip, "identifier_envelope_roundtrip", 187, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c99643f0723177d79740cf5d8253c8169bdb447af4d1cf874523e7327e3810c3", "a8e74df177ebb6a23eb88646bbdd38d1c94849b0ee5fe165a69ad983181663f9", 1 => { let params = ram_lfe_bfv_parameters_v1(); let (public_parameters, secret_key, _) = derive_identifier_key_material_from_seed( &params, 63, b"identifier-envelope-seed", b"phone#retail", ) .unwrap(); let ciphertext = encrypt_identifier_from_seed( &public_parameters, b"+15551234567", b"identifier-envelope-ciphertext", ) .unwrap(); let plaintext = decrypt_identifier(&public_parameters, &secret_key, &ciphertext).unwrap(); assert_eq!(plaintext, b"+15551234567"); });
bfv_logical_case!(#[test] sync identifier_slot_encoding_and_seed_derivation_are_deterministic, "identifier_slot_encoding_and_seed_derivation_are_deterministic", 188, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f173ec31e41c31ba22f512bdc034cbc66a2167ca8108148852a07b2651a12a6b", "82096f56552f4761c3d13511dcf38fe945deeca192b305b99deb297623fbfd45", 4 => { let public_parameters = test_identifier_parameters( ram_lfe_bfv_parameters_v1(), test_public_key(Vec::new(), Vec::new()), 3, ); let slots = encode_identifier_slots(&public_parameters, b"abc").unwrap(); assert_eq!( identifier_slot_count(public_parameters.max_input_bytes).unwrap(), 4 ); assert_eq!( slots, vec![3, u64::from(b'a'), u64::from(b'b'), u64::from(b'c')] ); let first = derive_identifier_slot_seed(b"seed", 1).unwrap(); let second = derive_identifier_slot_seed(b"seed", 1).unwrap(); let other = derive_identifier_slot_seed(b"seed", 2).unwrap(); assert_eq!(first, second); assert_ne!(first, other); });
bfv_logical_case!(#[test] sync bfv_chunked_transcripts_match_canonical_contiguous_layout, "bfv_chunked_transcripts_match_canonical_contiguous_layout", 189, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2c33cfab45814ee9cbfb93f11a955b299746a9c8c9d4ac755191dccb473c38f4", "348f10d0e975e51c3f1009e034f4b4f62b2f05505c1ab80bb3b611eb535f4ae1", 3 => { let params = ram_lfe_bfv_parameters_v1(); let parameter_bytes = norito::to_bytes(&params).unwrap(); let canonical_parameter_digest = Hash::new([BFV_PARAMETER_DIGEST_DOMAIN, parameter_bytes.as_slice()].concat()); registered_parameter_digest(&params) .unwrap() .assert_digest_eq(canonical_parameter_digest); let (_, _, relinearization_key) = keygen_from_seed(&params, b"bfv-transcript-keygen").unwrap(); let evaluation_keys = test_relinearization_bundle(relinearization_key); let evaluation_bytes = norito::to_bytes(&evaluation_keys).unwrap(); let canonical_evaluation_digest = Hash::new( [ BFV_EVALUATION_KEY_DIGEST_DOMAIN, evaluation_bytes.as_slice(), ] .concat(), ); evaluation_keys .digest(&params) .unwrap() .assert_digest_eq(canonical_evaluation_digest); let mut chunked_rng = derive_rng(b"bfv-rng-domain", b"bfv-rng-seed"); let canonical_rng_seed: [u8; Hash::LENGTH] = Hash::new([b"bfv-rng-domain".as_slice(), b"bfv-rng-seed".as_slice()].concat()).into(); let mut canonical_rng = <ChaCha20Rng as rand::SeedableRng>::from_seed(canonical_rng_seed); assert_eq!( sample_uniform_poly(&params, &mut chunked_rng), sample_uniform_poly(&params, &mut canonical_rng) ); let (public_parameters, _, _) = derive_identifier_key_material_from_seed( &params, 63, b"bfv-identifier-seed", b"phone#retail", ) .unwrap(); let canonical_identifier_seed: [u8; Hash::LENGTH] = Hash::new( [ IDENTIFIER_KEYGEN_DOMAIN, b"phone#retail".as_slice(), b"bfv-identifier-seed".as_slice(), ] .concat(), ) .into(); let (_, canonical_public_key, _) = keygen_from_seed(&params, &canonical_identifier_seed).unwrap(); assert_eq!(public_parameters.public_key, canonical_public_key); let index = 7_u64; let index_bytes = index.to_le_bytes(); let canonical_slot_seed: [u8; Hash::LENGTH] = Hash::new( [ IDENTIFIER_SLOT_ENCRYPT_DOMAIN, b"bfv-slot-seed".as_slice(), index_bytes.as_slice(), ] .concat(), ) .into(); assert_eq!( derive_identifier_slot_seed(b"bfv-slot-seed", usize::try_from(index).unwrap(),).unwrap(), canonical_slot_seed ); });
bfv_logical_case!(#[test] sync identifier_public_parameters_reject_unregistered_bfv_profile, "identifier_public_parameters_reject_unregistered_bfv_profile", 190, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8dff581eb7434881c090ffd0a4e21446b7b66f9fc903b74e4e465cb32d4a8864", "49fa96b6e91d22b93fa6fe8837ef1894595c69567a3cc26822a3523e4fe0d760", 1 => { let params = sample_identifier_parameters(); params.validate().unwrap(); assert_ne!(params, ram_lfe_bfv_parameters_v1()); let (_, public_key, _) = keygen_from_seed(&params, b"bfv-unregistered-identifier-keygen").unwrap(); let public_parameters = test_identifier_parameters(params, public_key, 63); public_parameters.validate().assert_err("not registered"); encrypt_identifier_from_seed(&public_parameters, b"abc", b"bfv-unregistered-input") .assert_err("not registered"); });
bfv_logical_case!(#[test] sync identifier_public_parameters_reject_all_zero_public_key_material, "identifier_public_parameters_reject_all_zero_public_key_material", 191, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "1a235dff13d432f5ec096a3f159e45cd7989a96bd2ab5cb9ec5a35251e72ca24", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let public_parameters = test_identifier_parameters(params, test_zero_public_key(&params), 63); public_parameters.validate().assert_err("all zero"); let zero_a_public_parameters = test_identifier_parameters( params, test_public_key(vec![1; params.degree()], zero_poly(&params)), 63, ); zero_a_public_parameters .validate() .assert_err("a component"); encrypt_identifier_from_seed( &public_parameters, b"abc", b"bfv-identifier-all-zero-public-key", ) .assert_err("all zero"); });
bfv_logical_case!(#[test] sync identifier_public_parameters_reject_overwide_envelope_capacity, "identifier_public_parameters_reject_overwide_envelope_capacity", 192, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "11d071fd42dbeb2fd82fbcce1a4cde22bcb0bfeea55fa6a15dd6dd7398151205", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let (_, public_key, _) = keygen_from_seed(&params, b"bfv-overwide-identifier-keygen").unwrap(); let public_parameters = test_identifier_parameters( params, public_key, RAM_LFE_BFV_IDENTIFIER_MAX_INPUT_BYTES + 1, ); assert_errors_contain!( "registered RAM-LFE"; public_parameters.validate(), derive_identifier_key_material_from_seed( &params, RAM_LFE_BFV_IDENTIFIER_MAX_INPUT_BYTES + 1, b"bfv-overwide-identifier-seed", b"phone#retail", ), ); });
bfv_logical_case!(#[test] sync identifier_envelope_decryption_rejects_adversarial_plaintext_metadata, "identifier_envelope_decryption_rejects_adversarial_plaintext_metadata", 193, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8a03fbc4ddbb9c2b0927f3cb0118e95cb0b7913c49630236afc292cdb0e9a361", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let (public_parameters, secret_key, _) = derive_identifier_key_material_from_seed( &params, 3, b"identifier-envelope-negative-seed", b"email#retail", ) .unwrap(); let mut ciphertext = encrypt_identifier_from_seed(&public_parameters, b"a", b"identifier-envelope-valid") .unwrap(); let mut declared_too_long = ciphertext.clone(); declared_too_long.slots[0] = encrypt_from_seed( &params, &public_parameters.public_key, &[4], b"identifier-envelope-long-len", ) .unwrap(); decrypt_identifier(&public_parameters, &secret_key, &declared_too_long) .assert_err("exceeds max_input_bytes"); let mut non_zero_trailing = ciphertext.clone(); non_zero_trailing.slots[2] = encrypt_from_seed( &params, &public_parameters.public_key, &[1], b"identifier-envelope-trailing", ) .unwrap(); decrypt_identifier(&public_parameters, &secret_key, &non_zero_trailing) .assert_err("non-zero trailing slots"); let mut byte_out_of_range = ciphertext.clone(); byte_out_of_range.slots[1] = encrypt_from_seed( &params, &public_parameters.public_key, &[u64::from(u8::MAX) + 1], b"identifier-envelope-byte-out-of-range", ) .unwrap(); decrypt_identifier(&public_parameters, &secret_key, &byte_out_of_range) .assert_err("does not fit into u8"); let mut all_zero_slot = ciphertext.clone(); all_zero_slot.slots[0] = zero_ciphertext(&params); decrypt_identifier(&public_parameters, &secret_key, &all_zero_slot) .assert_err("all-zero ciphertext"); ciphertext.slots[0].c1.pop(); decrypt_identifier(&public_parameters, &secret_key, &ciphertext) .assert_err("ciphertext c1 length"); });
bfv_logical_case!(#[test] sync homomorphic_plain_multiplication_matches_plaintext, "homomorphic_plain_multiplication_matches_plaintext", 194, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ee94ad7afed6e4ef9d4f714a7ce13447e96ad8682bb578412e0938803a7f23f7", "6a8303e7790c1ee805ce9d02f9b1527011850f258226e2bcaa5cc79218616f1a", 1 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-plain-mul-keygen").unwrap(); let ciphertext = encrypt_from_seed(&params, &public_key, &[11], b"bfv-plain-mul-input").unwrap(); let product = multiply_plain_scalar(&params, &ciphertext, 9).unwrap(); let plaintext = decrypt(&params, &secret_key, &product).unwrap(); assert_eq!(plaintext[0], 99); });
bfv_logical_case!(#[test] sync homomorphic_plaintext_polynomial_multiplication_matches_packed_mask, "homomorphic_plaintext_polynomial_multiplication_matches_packed_mask", 195, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "d78a859729520a1715dcb4145935a5c2ccba0d9fe71e541a90ce14840e0e812d", "4beb47c421ee546066f27bfffacff6af4a1115f09be11d2f3ff65e068a10d6eb", 4 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-packed-mask-keygen").unwrap(); let slots = (0..params.degree()) .map(|index| u64::try_from(index + 1).unwrap()) .collect::<Vec<_>>(); let mask_slots = (0..params.degree()) .map(|index| u64::from(index % 3 == 0)) .collect::<Vec<_>>(); let packed_plaintext = encode_packed_plaintext_slots(&params, &slots).unwrap(); let mask_plaintext = encode_packed_plaintext_slots(&params, &mask_slots).unwrap(); let ciphertext = encrypt_from_seed( &params, &public_key, &packed_plaintext, b"bfv-packed-mask-input", ) .unwrap(); let masked = multiply_plaintext_polynomial(&params, &ciphertext, &mask_plaintext).unwrap(); let rns_masked = multiply_plaintext_polynomial_rns_exact(&params, &chain, &ciphertext, &mask_plaintext) .unwrap(); assert_eq!(rns_masked, masked); let masked_plaintext = decrypt(&params, &secret_key, &rns_masked).unwrap(); let masked_slots = decode_packed_plaintext_slots(&params, &masked_plaintext).unwrap(); let expected_slots = slots .iter() .copied() .zip(mask_slots.iter().copied()) .map(|(slot, mask)| slot * mask) .collect::<Vec<_>>(); assert_eq!(masked_slots, expected_slots); let (bounded_secret_key, bounded_public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-bounded-packed-mask-keygen").unwrap(); let bounded_ciphertext = encrypt_bounded_noise_from_seed( &params, &bounded_public_key, &packed_plaintext, b"bfv-bounded-packed-mask-input", ) .unwrap(); let bounded_masked = multiply_plaintext_polynomial_bounded_noise(&params, &bounded_ciphertext, &mask_plaintext) .unwrap(); let bounded_rns_masked = multiply_plaintext_polynomial_bounded_noise_rns_exact( &params, &chain, &bounded_ciphertext, &mask_plaintext, ) .unwrap(); assert_eq!(bounded_rns_masked, bounded_masked); let bounded_masked_plaintext = decrypt_bounded_noise(&params, &bounded_secret_key, &bounded_rns_masked).unwrap(); let bounded_masked_slots = decode_packed_plaintext_slots(&params, &bounded_masked_plaintext).unwrap(); assert_eq!(bounded_masked_slots, expected_slots); });
bfv_logical_case!(#[test] sync homomorphic_ciphertext_multiplication_matches_plaintext, "homomorphic_ciphertext_multiplication_matches_plaintext", 196, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "070f32f5c0b51c540b4a9db0dee4adc610b0ff913e78cb07c508c005e65f659b", "47ef3464ab1c38db2b92089d6b3095de9dd255bfb9b73021d446c9e2d86e7db0", 3 => { let params = params(); let (secret_key, public_key, relin_key) = keygen_from_seed(&params, b"bfv-ct-mul-keygen").unwrap(); let lhs = encrypt_from_seed(&params, &public_key, &[7], b"bfv-ct-mul-left").unwrap(); let rhs = encrypt_from_seed(&params, &public_key, &[9], b"bfv-ct-mul-right").unwrap(); let encoded_product = poly_mul_mod( &params, &encode_plaintext(&params, &[7]), &encode_plaintext(&params, &[9]), ); let encoded_plaintext = decode_plaintext(&params, &encoded_product); assert_eq!(encoded_plaintext[0], 63); let raw_c0 = poly_mul_mod(&params, &lhs.c0, &rhs.c0); let raw_c1 = poly_add_mod( &params, &poly_mul_mod(&params, &lhs.c0, &rhs.c1), &poly_mul_mod(&params, &lhs.c1, &rhs.c0), ); let raw_c2 = poly_mul_mod(&params, &lhs.c1, &rhs.c1); let raw_scaled = poly_add_mod( &params, &raw_c0, &poly_add_mod( &params, &poly_mul_mod(&params, &raw_c1, &secret_key.s), &poly_mul_mod( &params, &raw_c2, &poly_mul_mod(&params, &secret_key.s, &secret_key.s), ), ), ); let raw_plaintext = decode_plaintext(&params, &raw_scaled); assert_eq!(raw_plaintext[0], 63); let product = multiply_ciphertexts(&params, &relin_key, &lhs, &rhs).unwrap(); let plaintext = decrypt(&params, &secret_key, &product).unwrap(); assert_eq!(plaintext[0], 63); });
bfv_logical_case!(#[test] sync ram_lfe_zero_ciphertext_powers_remain_zero, "ram_lfe_zero_ciphertext_powers_remain_zero", 197, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ad1dca515c3ba4db26e9be7eb4b9f6d8fcaec75e35e71465915644d880f3312e", "71dd3a3404f500d9bbd08ea5a751b177e23b946f31eaa6f27d5ff97443879179", 1 => { let params = ram_lfe_bfv_parameters_v1(); let (secret_key, public_key, relin_key) = keygen_from_seed(&params, b"bfv-ram-zero-powers-keygen").unwrap(); let mut value = encrypt_from_seed(&params, &public_key, &[0], b"bfv-ram-zero-powers-input").unwrap(); for round in 0..10 { value = multiply_ciphertexts(&params, &relin_key, &value, &value).unwrap(); let plaintext = decrypt(&params, &secret_key, &value).unwrap(); assert_eq!(plaintext[0], 0, "zero ciphertext drifted at power {round}"); } });
bfv_logical_case!(#[test] sync affine_circuit_matches_plaintext, "affine_circuit_matches_plaintext", 198, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "7179362217d4894ba069048f6a5e2a15d53d9f1adad50001529161833a1519ee", "dd7a5f104c0ddbcf22ce0e78db87bd9c788d31ef6d8a4a5951cfd157d3d3a584", 2 => { let params = params(); let (secret_key, public_key, _) = keygen_from_seed(&params, b"bfv-affine-keygen").unwrap(); let inputs = vec![ encrypt_from_seed(&params, &public_key, &[5], b"bfv-affine-input-a").unwrap(), encrypt_from_seed(&params, &public_key, &[11], b"bfv-affine-input-b").unwrap(), ]; let circuit = test_affine_circuit(vec![vec![3, 4], vec![7, 2]], vec![9, 1]); let outputs = evaluate_affine_circuit(&params, &circuit, &inputs).unwrap(); let first = decrypt(&params, &secret_key, &outputs[0]).unwrap(); let second = decrypt(&params, &secret_key, &outputs[1]).unwrap(); assert_eq!(first[0], 68); assert_eq!(second[0], 58); });
bfv_logical_case!(#[test] sync reports_selected_convolution_backend, "reports_selected_convolution_backend", 199, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "787417e8d925dcba0dd2d13d1c2ea8aafe5f46f76aa30b25b243e3cd64c9d887", "736e83be52886963afdaa2297c03d206a91b1bad91dddd1d7fe43768d3b06753", 2 => { let params = params(); #[cfg(feature = "bfv-accel")] assert_eq!(params.convolution_backend(), BfvConvolutionBackend::CrtNtt); #[cfg(not(feature = "bfv-accel"))] assert_eq!( params.convolution_backend(), BfvConvolutionBackend::ScalarSchoolbook ); });
bfv_logical_case!(#[test] sync convolution_backend_handles_zero_degree_without_panic, "convolution_backend_handles_zero_degree_without_panic", 200, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "adba5ed5187ada2c62f7eb52e4e94d65d8453a7ec3cf9b02f75755ccaca03ef9", "f53d042c71e8b152a35301add854dbbbdf7bc7779e55bb55947343287d82d27c", 1 => { let params = test_params(0, 257 * (1_u64 << 20), 257, 8); assert_eq!( params.convolution_backend(), BfvConvolutionBackend::ScalarSchoolbook ); });
bfv_logical_case!(#[cfg(feature = "bfv-accel")] #[test] sync crt_ntt_helpers_reject_invalid_lengths_without_panic, "crt_ntt_helpers_reject_invalid_lengths_without_panic", 201, "0162600ac759f33d93bcc3b3b520084940632b5ccb972849ae4b992647de3fda", "6b44aa363ad08198ebfb3a35ff10ae4c8f198cc09eae8ada74c1f552292fd3bf", "8980a295e231f9ec4f6fa2e87fa855388cd1ed2863e31b596b90f1fe2744a587", 7 => { let params = sample_identifier_parameters(); let lhs = vec![1; params.degree() - 1]; let rhs = vec![1; params.degree()]; assert_eq!(try_poly_mul_raw_crt_ntt(&params, &lhs, &rhs), None); assert_eq!( poly_mul_raw_crt_ntt(&params, &lhs, &rhs), poly_mul_raw_scalar(&params, &lhs, &rhs) ); assert_eq!(convolve_linear_crt_ntt(&[], &[]), None); assert_eq!(convolve_linear_crt_ntt(&[1, 2, 3], &[4, 5, 6]), None); assert_eq!(root_for_length(CRT_NTT_PRIMES[0], 0), None); assert_eq!(root_for_length(CRT_NTT_PRIMES[0], 3), None); assert_eq!(root_for_length(CRT_NTT_PRIMES[1], 1_usize << 17), None); });
bfv_logical_case!(#[cfg(feature = "bfv-accel")] #[test] sync crt_reconstruction_overflow_returns_none, "crt_reconstruction_overflow_returns_none", 202, "0162600ac759f33d93bcc3b3b520084940632b5ccb972849ae4b992647de3fda", "b5bbab331325d2e4574b81b4ff2c05d079153391ee67f73d7edb88cdd4117263", "721a412907176a95f12c66cc0f5ae247a43f5692103258ff8802b9deb4b077b9", 1 => { let wide_prime = NttPrime { modulus: u64::MAX, primitive_root: 2, max_power_of_two: 1, }; assert_eq!( garner_reconstruct_u128( &[0, 0, 0, 0], &[wide_prime, wide_prime, wide_prime, wide_prime] ), None ); });
bfv_logical_case!(#[cfg(feature = "bfv-accel")] #[test] sync crt_ntt_negacyclic_product_matches_scalar_baseline, "crt_ntt_negacyclic_product_matches_scalar_baseline", 203, "0162600ac759f33d93bcc3b3b520084940632b5ccb972849ae4b992647de3fda", "d1c5725855ff734ac83f1809ce5856cbcd5947af0ace0008f24e26acc04b4b96", "3896ba172cba22c6a39cbee8af4aa183c9639cd8990727fc4a55dcb7c26bec39", 1 => { let params = sample_identifier_parameters(); let lhs = sample_uniform_poly(&params, &mut derive_rng(b"bfv-crt-ntt-lhs", b"lhs")); let rhs = sample_uniform_poly(&params, &mut derive_rng(b"bfv-crt-ntt-rhs", b"rhs")); assert_eq!( poly_mul_raw_crt_ntt(&params, &lhs, &rhs), poly_mul_raw_scalar(&params, &lhs, &rhs) ); });
bfv_logical_case!(#[test] sync rejects_parameter_sets_that_overflow_scalar_accumulators, "rejects_parameter_sets_that_overflow_scalar_accumulators", 204, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "1a56b9ff9afcf13585260652d3df487836be7bd6933dd5b1cec3b6ed47542fc1", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { assert_invalid_parameters( test_params(32_768, 1_u64 << 63, 256, 8), "parameter set exceeds the deterministic BFV exact-arithmetic raw coefficient bounds", ); });
bfv_logical_case!(#[test] sync rejects_parameter_sets_that_overflow_scaled_scalar_accumulators, "rejects_parameter_sets_that_overflow_scaled_scalar_accumulators", 205, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2e430c99d57d4d866a0334283d9f3fe36cad84c99e6512686cb561305a41db5c", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { assert_invalid_parameters( test_params(32_768, 1_u64 << 56, 4, 8), "parameter set exceeds the deterministic BFV exact-arithmetic scaled coefficient bounds", ); });
bfv_logical_case!(#[test] sync rejects_parameter_sets_above_i128_exact_arithmetic_ceiling, "rejects_parameter_sets_above_i128_exact_arithmetic_ceiling", 206, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "d6efd60bef51532a3f8055a83234e596f18d776b57315d3d82c3c79122c1a59d", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { assert_invalid_parameters( test_params(32_768, 1_u64 << 55, 4, 8), "parameter set exceeds the deterministic BFV exact-arithmetic overflow bounds", ); });
bfv_logical_case!(#[test] sync rejects_parameter_sets_without_error_profile_headroom, "rejects_parameter_sets_without_error_profile_headroom", 207, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2cb023b8d5957288ceb7f9f2f748d2b0e5d9c06e819ff64c95f7df62c7575e32", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = test_params(8, 512, 256, 8); assert_errors_contain!( "BFV error bound"; params.validate(), keygen_from_seed(&params, b"bfv-error-headroom-keygen"), ); });
bfv_logical_case!(#[test] sync registered_rns_modulus_chain_covers_ram_lfe_profile, "registered_rns_modulus_chain_covers_ram_lfe_profile", 208, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ec6cf89e001e2a1e5f67d7a79f77ad5410b6a1b196f4ccc4ed635a0e5cdf31c2", "eb5de446e0a5a7772d77aa67eb88ccd5060134a6446967f7932842ba8804706c", 4 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); assert_eq!(chain.moduli, RAM_LFE_BFV_RNS_MODULI_V1); assert_eq!( chain.product().unwrap(), 1_297_818_766_851_231_300_719_063_877_926_878_849 ); assert!(chain.product().unwrap() >= u128::from(params.ciphertext_modulus)); chain.validate_for_parameters(&params).unwrap(); chain.validate_negacyclic_ntt_support(&params).unwrap(); chain .validate_exact_ciphertext_modulus_addition_coverage(&params) .unwrap(); chain .validate_exact_ciphertext_modulus_negacyclic_product_coverage(&params) .unwrap(); chain .validate_exact_lift_compatibility(&params) .assert_err("exact-arithmetic"); let encoded_chain = norito::to_bytes(&chain).unwrap(); let canonical_digest = Hash::new( [ BFV_RNS_MODULUS_CHAIN_DIGEST_DOMAIN, encoded_chain.as_slice(), ] .concat(), ); assert_eq!( chain.digest_for_parameters(&params).unwrap(), canonical_digest ); registered_rns_chain_digest(&params) .unwrap() .assert_digest_eq(canonical_digest); });
bfv_logical_case!(#[test] sync registered_rns_negacyclic_roots_are_bound_to_moduli, "registered_rns_negacyclic_roots_are_bound_to_moduli", 209, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "fa327f13569a970d02a1f9a2770df319dad49610ebe04d99edd74b091090adb8", "440181b98f80e44b65ca5718d4e0104bccec6f18997e9363dddaf2001773ca59", 3 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let root_order = bfv_negacyclic_ntt_root_order(&params).unwrap(); assert_eq!( RAM_LFE_BFV_RNS_NEGACYCLIC_ROOTS_V1.len(), RAM_LFE_BFV_RNS_MODULI_V1.len() ); validate_registered_bfv_rns_negacyclic_roots(&params, &chain).unwrap(); for (&modulus, &root) in RAM_LFE_BFV_RNS_MODULI_V1 .iter() .zip(RAM_LFE_BFV_RNS_NEGACYCLIC_ROOTS_V1.iter()) { assert!( is_primitive_root_of_order(modulus, root, root_order), "registered root {root} must be primitive for RNS limb {modulus}" ); assert_eq!( negacyclic_ntt_root_for_order(modulus, root_order), Some(root) ); } let mut drifted_chain = chain; drifted_chain.moduli[0] = RAM_LFE_BFV_RNS_MODULI_V1[1]; validate_registered_bfv_rns_negacyclic_roots(&params, &drifted_chain) .assert_err("root metadata"); });
bfv_logical_case!(#[test] sync primitive_root_discovery_respects_candidate_limit, "primitive_root_discovery_respects_candidate_limit", 210, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4c27ca79f7e11f8172386bdd3ca03776d1a11b3c9415d64120e270e6ea2b82ab", "2cc14f74de8af84180c2fd7585648796d08d57c95c41100573ffab115ec55e9a", 3 => { let params = ram_lfe_bfv_parameters_v1(); let root_order = bfv_negacyclic_ntt_root_order(&params).unwrap(); let modulus = RAM_LFE_BFV_RNS_MODULI_V1[0]; let root = RAM_LFE_BFV_RNS_NEGACYCLIC_ROOTS_V1[0]; assert_eq!( primitive_root_of_order_with_candidate_limit(modulus, root_order, 2), None ); assert_eq!( primitive_root_of_order_with_candidate_limit(modulus, root_order, 3), Some(root) ); assert_eq!(primitive_root_of_order(modulus, root_order), Some(root)); });
bfv_logical_case!(#[test] sync rns_modulus_chain_validation_requires_bounded_root_support, "rns_modulus_chain_validation_requires_bounded_root_support", 211, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "34d1e3f28c30a9894fb7c64d1e33ed2641e24947b889b819fde195993647fd54", "c3e23ddf23bf010b45032fb9f5984d7452b38f28c851af07aaf35f5bd2625b5d", 2 => { let params = test_params(64, 20, 5, 4); let chain = test_rns_chain(vec![2_689]); let root_order = bfv_negacyclic_ntt_root_order(&params).unwrap(); assert_eq!( primitive_root_of_order_with_candidate_limit(2_689, root_order, 12), None ); assert_eq!( primitive_root_of_order_with_candidate_limit(2_689, root_order, 13), Some(491) ); validate_bfv_rns_modulus_chain_with_root_candidate_limit(&chain, &params, 12) .assert_err("supported primitive"); validate_bfv_rns_modulus_chain_with_root_candidate_limit(&chain, &params, 13).unwrap(); chain.validate_for_parameters(&params).unwrap(); });
bfv_logical_case!(#[test] sync registered_key_switch_decomposition_chain_uses_minimal_ram_lfe_prefix, "registered_key_switch_decomposition_chain_uses_minimal_ram_lfe_prefix", 212, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "4dce73ebd52b481d55a68f3f2a349b5fdfdfcfff0245648a0da754a7104753a3", "11022578e6c87eb3c90db64e5d8c429e6f88426dd44f49dc47b8e87d456808ef", 4 => { let params = ram_lfe_bfv_parameters_v1(); let evaluator_chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let decomposition_chain = registered_bfv_key_switch_decomposition_chain(&params).unwrap(); assert_eq!( decomposition_chain.moduli.as_slice(), &RAM_LFE_BFV_RNS_MODULI_V1[..4] ); assert!(decomposition_chain.moduli.len() < evaluator_chain.moduli.len()); decomposition_chain .validate_for_parameters(&params) .unwrap(); let required_product = u128::from(params.ciphertext_modulus).max(u128::from(params.decomposition_base())); let decomposition_product = decomposition_chain.product().unwrap(); assert!(decomposition_product >= required_product); let shorter_product = checked_rns_modulus_product( &decomposition_chain.moduli[..decomposition_chain.moduli.len() - 1], ) .unwrap(); assert!(shorter_product < required_product); });
bfv_logical_case!(#[test] sync registered_key_switch_decomposition_chain_rejects_noncanonical_evaluator_chain, "registered_key_switch_decomposition_chain_rejects_noncanonical_evaluator_chain", 213, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "7200460675a857e1f3baf3637c2e20b3a6fd404039ebc402311cd772c0796768", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let mut alias_evaluator_chain = registered_bfv_rns_modulus_chain(&params).unwrap(); alias_evaluator_chain.moduli.push(4_292_870_209); registered_bfv_key_switch_decomposition_chain_for_evaluator(&params, &alias_evaluator_chain) .assert_err("canonical production chain"); });
bfv_logical_case!(#[test] sync registered_key_switch_decomposition_chain_digest_is_role_separated, "registered_key_switch_decomposition_chain_digest_is_role_separated", 214, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2c940a6731e2939a2d3319067d62e7c322ec081a3ac7b34e74d84e988d1fdc76", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let decomposition_chain = registered_bfv_key_switch_decomposition_chain(&params).unwrap(); let encoded_chain = norito::to_bytes(&decomposition_chain).unwrap(); let expected_digest = hash_pair( BFV_RNS_KEY_SWITCH_DECOMPOSITION_CHAIN_DIGEST_DOMAIN, encoded_chain.as_slice(), ); registered_key_switch_chain_digest(&params) .unwrap() .assert_digest_eq(expected_digest); expected_digest.assert_digest_ne(registered_rns_chain_digest(&params).unwrap()); let mut unregistered = params; unregistered.decomposition_base_log = unregistered.decomposition_base_log.saturating_add(1); registered_key_switch_chain_digest(&unregistered).assert_err("not registered"); });
bfv_logical_case!(#[test] sync registered_centered_scale_round_source_chain_digest_is_role_separated, "registered_centered_scale_round_source_chain_digest_is_role_separated", 215, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "5eee863c76b55ddd7cfb6df22f665d06ab509dda45c6c89e77628badcf8c805b", "5f1c494c8ca54f65e603d8b96b4bdd30a499bd22b19f6302633f6a082bafce94", 5 => { let params = ram_lfe_bfv_parameters_v1(); let evaluator_chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let source_chain = registered_bfv_centered_scale_round_source_chain(&params).unwrap(); let direct_source_chain = bfv_centered_scale_round_source_chain_for_evaluator( &params, &evaluator_chain, "test centered scale-round source", ) .unwrap(); let decomposition_chain = registered_bfv_key_switch_decomposition_chain(&params).unwrap(); let required_product = exact_ciphertext_modulus_negacyclic_product_sum_rns_bound(&params, 2).unwrap(); let source_product = source_chain.product().unwrap(); assert_eq!(direct_source_chain, source_chain); assert!( evaluator_chain .moduli .as_slice() .starts_with(source_chain.moduli.as_slice()) ); assert!(source_product >= required_product); if source_chain.moduli.len() > 1 { let shorter_product = checked_rns_modulus_product(&source_chain.moduli[..source_chain.moduli.len() - 1]) .unwrap(); assert!(shorter_product < required_product); } assert!(source_product >= decomposition_chain.product().unwrap()); let encoded_chain = norito::to_bytes(&source_chain).unwrap(); let expected_digest = hash_pair( BFV_RNS_CENTERED_SCALE_ROUND_SOURCE_CHAIN_DIGEST_DOMAIN, encoded_chain.as_slice(), ); registered_source_chain_digest(&params) .unwrap() .assert_digest_eq(expected_digest); expected_digest.assert_digest_ne(registered_rns_chain_digest(&params).unwrap()); expected_digest.assert_digest_ne(registered_key_switch_chain_digest(&params).unwrap()); let mut alias_evaluator_chain = evaluator_chain; alias_evaluator_chain.moduli.push(4_292_870_209); registered_bfv_centered_scale_round_source_chain_for_evaluator(&params, &alias_evaluator_chain) .assert_err("canonical production chain"); let mut unregistered = params; unregistered.decomposition_base_log = unregistered.decomposition_base_log.saturating_add(1); registered_source_chain_digest(&unregistered).assert_err("not registered"); });
bfv_logical_case!(#[test] sync centered_scale_round_source_selector_uses_minimal_evaluator_prefix, "centered_scale_round_source_selector_uses_minimal_evaluator_prefix", 216, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "903c4e31eef3d662b683444a68cb96667324258a44624a92f6996ff0ba974086", "4014e9f973ae34fb38048c84473c47d726180b2bc3a47ebf8c0e081a7b57d57f", 4 => { let params = rns_exact_params(); let evaluator_chain = rns_exact_chain(); let source_chain = bfv_centered_scale_round_source_chain_for_evaluator( &params, &evaluator_chain, "test centered scale-round source", ) .unwrap(); let required_product = exact_ciphertext_modulus_negacyclic_product_sum_rns_bound(&params, 2).unwrap(); let source_product = source_chain.product().unwrap(); let shorter_product = checked_rns_modulus_product(&evaluator_chain.moduli[..source_chain.moduli.len() - 1]) .unwrap(); assert!(source_chain.moduli.len() < evaluator_chain.moduli.len()); assert!( evaluator_chain .moduli .as_slice() .starts_with(source_chain.moduli.as_slice()) ); assert!(source_product >= required_product); assert!(shorter_product < required_product); });
bfv_logical_case!(#[test] sync full_bootstrap_material_binds_centered_scale_round_source_chain_digest, "full_bootstrap_material_binds_centered_scale_round_source_chain_digest", 217, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9d17f0834cd7b415b0e648e2f999c363da51c6b8b0a9a7c1ffe8221e98afc218", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let expected_digest = registered_source_chain_digest(&params).unwrap(); let artifacts = sample_bootstrap_artifacts(&params); let material = sample_material_for_artifacts(&params, &artifacts); material .centered_scale_round_source_chain_digest .assert_digest_eq(expected_digest); let mut stale_material = material.clone(); stale_material.centered_scale_round_source_chain_digest = Hash::new(b"stale BFV centered scale-round source-chain digest"); validate_circuit_material(&params, &stale_material) .assert_err("centered scale-round source-chain"); let prover_key = decode_proof_key_artifact( &params, &material, ArtifactRole::ProverKey, &artifacts.prover_key, ) .unwrap(); prover_key .centered_scale_round_source_chain_digest .assert_digest_eq(expected_digest); let prover_envelope = decode_key_material_envelope(&prover_key).unwrap(); prover_envelope .centered_scale_round_source_chain_digest .assert_digest_eq(expected_digest); let mut stale_prover_artifact = norito::decode_from_bytes::<ArtifactPayload>(&artifacts.prover_key).unwrap(); stale_prover_artifact.centered_scale_round_source_chain_digest = Hash::new(b"stale BFV proof-key artifact source-chain digest"); let stale_prover_artifact = norito::to_bytes(&stale_prover_artifact).unwrap(); artifact_key_commitment(&params, 1, ArtifactRole::ProverKey, &stale_prover_artifact) .assert_err("centered scale-round source-chain"); let evidence = audit_evidence(&params, &material, &artifacts).unwrap(); evidence .centered_scale_round_source_chain_digest .assert_digest_eq(expected_digest); evidence .proof_profile .centered_scale_round_source_chain_digest .assert_digest_eq(expected_digest); let mut stale_profile_evidence = evidence.clone(); stale_profile_evidence .proof_profile .centered_scale_round_source_chain_digest = Hash::new(b"stale BFV release-audit proof profile source-chain digest"); validate_audit_evidence(&stale_profile_evidence) .assert_err("centered scale-round source-chain"); let mut stale_evidence = evidence; stale_evidence.centered_scale_round_source_chain_digest = Hash::new(b"stale BFV release-audit centered source-chain digest"); validate_audit_evidence(&stale_evidence).assert_err("centered scale-round source-chain"); });
bfv_logical_case!(#[test] sync bfv_evaluation_budget_plans_balanced_multiplication_depth, "bfv_evaluation_budget_plans_balanced_multiplication_depth", 218, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a72524b5f60e4ebc949a11073878940de9444184b5fbdff8b155f7368b7f2cac", "71f436c456c80578db233a9e8fc0bf1b7204f9ebdc4be94482d9da874def8925", 5 => { assert_eq!(bfv_balanced_multiplication_depth(1).unwrap(), 0); assert_eq!(bfv_balanced_multiplication_depth(2).unwrap(), 1); assert_eq!(bfv_balanced_multiplication_depth(3).unwrap(), 2); assert_eq!(bfv_balanced_multiplication_depth(4).unwrap(), 2); assert_eq!(bfv_balanced_multiplication_depth(5).unwrap(), 3); bfv_balanced_multiplication_depth(0).assert_err("at least one input"); });
bfv_logical_case!(#[test] sync bfv_evaluation_plan_constructors_validate_operation_shapes, "bfv_evaluation_plan_constructors_validate_operation_shapes", 219, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "de73f65883f2f0224e43414556a54220fc284e2bbdd62191c528204172567d09", "7e613a470fa92b71c0e274babfbaeffb391744c98e94ce51bfc4b00eeaee05bb", 4 => { assert_eq!( BfvEvaluationPlan::add(2).unwrap(), test_evaluation_plan(2, 0, 0) ); BfvEvaluationPlan::add(1).assert_err("at least two input ciphertexts"); assert_eq!( BfvEvaluationPlan::rotate_left(1).unwrap(), test_evaluation_plan(1, 0, 0) ); BfvEvaluationPlan::rotate_left(2).assert_err("exactly one input ciphertext"); BfvEvaluationPlan::bootstrap_refresh(1, 0).assert_err("at least one round"); BfvEvaluationPlan::bootstrap_refresh(2, 0).assert_err("at least one round"); BfvEvaluationPlan::bootstrap_refresh(2, 1).assert_err("exactly one input ciphertext"); let plan = BfvEvaluationPlan::balanced_multiply(4).unwrap(); assert_eq!(plan.input_ciphertexts, 4); assert_eq!(plan.ciphertext_multiplication_depth, 2); BfvEvaluationBudget::exact_evaluator_v1() .validate_plan(plan) .unwrap(); });
bfv_logical_case!(#[test] sync bfv_evaluation_budget_rejects_adversarial_plan_shapes, "bfv_evaluation_budget_rejects_adversarial_plan_shapes", 220, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "352ba5417fcb6ee154805af329c36e42bc20543a41226f7afcb99f2722165ae3", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let budget = BfvEvaluationBudget::exact_evaluator_v1(); let plan = BfvEvaluationPlan::balanced_multiply(4).unwrap(); budget.validate_plan(plan).unwrap(); for (candidate, expected) in [ ( test_evaluation_plan(0, 2, 0), "at least one input ciphertext", ), ( test_evaluation_plan(1, 1, 0), "at least two input ciphertexts", ), ( test_evaluation_plan(1, budget.max_multiplicative_depth + 1, 0), "exceeds budget", ), ( test_evaluation_plan(2, 0, 1), "exactly one input ciphertext", ), ( test_evaluation_plan(2, 0, budget.max_bootstrap_refresh_rounds + 1), "exceed budget", ), ( test_evaluation_plan(4, budget.max_multiplicative_depth + 1, 0), "multiplicative depth", ), ] { budget.validate_plan(candidate).assert_err(expected); } let too_many_refreshes = BfvEvaluationPlan::bootstrap_refresh( 1, budget.max_bootstrap_refresh_rounds.saturating_add(1), ) .unwrap(); budget .validate_plan(too_many_refreshes) .assert_err("bootstrap refresh rounds"); });
bfv_logical_case!(#[test] sync rns_modulus_chain_rejects_noncanonical_limb_shapes, "rns_modulus_chain_rejects_noncanonical_limb_shapes", 221, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "9b9a1879f00d39cbc3fba5b90ec7cbe402591ac5d48816b00473c81e495772cc", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let cases = [ (BfvRnsModulusChain { moduli: vec![] }, "must not be empty"), ( test_rns_chain(vec![358_273; BFV_RNS_MODULUS_CHAIN_MAX_LIMBS + 1]), "at most", ), ( test_rns_chain(vec![358_273, 448_768, 449_921]), "must be odd", ), ( test_rns_chain(vec![358_273, 358_273, 449_921]), "strictly increasing", ), (test_rns_chain(vec![385, 448_769, 449_921]), "must be prime"), (test_rns_chain(vec![263, 448_769, 449_921]), "1 mod"), ]; for (chain, expected_message) in cases { chain .validate_for_parameters(&params) .assert_err(expected_message); } });
bfv_logical_case!(#[test] sync rns_exact_coverage_guards_validate_parameters_first, "rns_exact_coverage_guards_validate_parameters_first", 222, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c85e4456250efa3dd9df86c2123a5b6358809d7fedeac46470ba823e42f81867", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let invalid_params = test_params(3, 45, 5, 4); let chain = rns_exact_chain(); for result in [ chain.validate_for_parameters(&invalid_params), chain.validate_exact_lift_compatibility(&invalid_params), chain.validate_exact_ciphertext_modulus_addition_coverage(&invalid_params), chain.validate_exact_ciphertext_modulus_negacyclic_product_coverage(&invalid_params), ] { result.assert_err("polynomial_degree"); } });
bfv_logical_case!(#[test] sync rns_modulus_chain_rejects_insufficient_and_overflowing_products, "rns_modulus_chain_rejects_insufficient_and_overflowing_products", 223, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "7a7914a19952aa3ef277530c300cde9f44019f87bd2633f920efd3ff31d6be7c", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let insufficient = test_rns_chain(vec![358_273, 448_769]); insufficient .validate_for_parameters(&params) .assert_err("does not cover"); let overflowing = test_rns_chain(vec![u64::MAX, u64::MAX, 2]); overflowing.product().assert_err("exceeds u128"); });
bfv_logical_case!(#[test] sync rns_modulus_chain_separates_rns_validity_from_exact_lift_bound, "rns_modulus_chain_separates_rns_validity_from_exact_lift_bound", 224, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "370ba695349d4a8a04e41cc77efdef4b4b23c3aaa0c89733f49da5dd55edd06f", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let wide_rns_chain = test_rns_chain(vec![4_292_018_177, 4_292_149_249]); wide_rns_chain.validate_for_parameters(&params).unwrap(); wide_rns_chain .validate_exact_lift_compatibility(&params) .assert_err("exact-arithmetic"); });
bfv_logical_case!(#[test] sync rns_product_sum_coverage_rejects_cross_term_aliasing, "rns_product_sum_coverage_rejects_cross_term_aliasing", 225, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ca3116ba3a6e33928ad0e503f06a1014755f698ee4c30023eb78a1e0329af275", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = rns_exact_params(); let single_product_chain = test_rns_chain(vec![2_953]); single_product_chain .validate_exact_ciphertext_modulus_negacyclic_product_sum_coverage(&params, 1) .unwrap(); single_product_chain .validate_exact_ciphertext_modulus_negacyclic_product_sum_coverage(&params, 2) .assert_err("product-sum"); rns_exact_chain() .validate_exact_ciphertext_modulus_negacyclic_product_sum_coverage(&params, 0) .assert_err("count"); rns_exact_chain() .validate_exact_ciphertext_modulus_negacyclic_product_sum_coverage(&params, 2) .unwrap(); });
bfv_logical_case!(#[test] sync registered_rns_chain_exact_ciphertext_evaluator_matches_scalar_baseline, "registered_rns_chain_exact_ciphertext_evaluator_matches_scalar_baseline", 226, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "6d096fea370401c1312d5293525a637287a70ae75f52911e03faba68d783a95a", "1babf9ddf70deb3eb265f3f460c07913060eb077681aad1077f2209bc0999069", 23 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let lhs_poly = (0..params.degree()) .map(|index| (u64::try_from(index + 11).unwrap() * 17) % params.ciphertext_modulus) .collect::<Vec<_>>(); let rhs_poly = (0..params.degree()) .map(|index| (u64::try_from(index + 23).unwrap() * 29) % params.ciphertext_modulus) .collect::<Vec<_>>(); assert_eq!( chain .add_ciphertext_modulus_polynomials_exact(&params, &lhs_poly, &rhs_poly) .unwrap(), poly_add_mod(&params, &lhs_poly, &rhs_poly) ); assert_eq!( chain .multiply_ciphertext_modulus_polynomials_negacyclic_exact(&params, &lhs_poly, &rhs_poly) .unwrap(), poly_mul_mod(&params, &lhs_poly, &rhs_poly) ); let (secret_key, public_key, relinearization_key) = keygen_from_seed(&params, b"bfv-registered-rns-exact-keygen").unwrap(); let galois_key = galois_key_from_seed(&params, &secret_key, 3, b"bfv-registered-rns-galois").unwrap(); let lhs = encrypt_from_seed( &params, &public_key, &[params.plaintext_modulus - 1, 7, 11, 13], b"bfv-registered-rns-exact-lhs", ) .unwrap(); let rhs = encrypt_from_seed( &params, &public_key, &[3, params.plaintext_modulus - 1, 19, 23], b"bfv-registered-rns-exact-rhs", ) .unwrap(); let scalar_sum = add_ciphertexts(&params, &lhs, &rhs).unwrap(); let rns_sum = add_ciphertexts_rns_exact(&params, &chain, &lhs, &rhs).unwrap(); let registered_rns_sum = add_ciphertexts_registered_rns_exact(&params, &lhs, &rhs).unwrap(); assert_eq!(rns_sum, scalar_sum); assert_eq!(registered_rns_sum, scalar_sum); assert_eq!( &decrypt(&params, &secret_key, &rns_sum).unwrap()[..4], &[2, 6, 30, 36] ); let scalar_difference = subtract_ciphertexts(&params, &lhs, &rhs).unwrap(); let rns_difference = subtract_ciphertexts_rns_exact(&params, &chain, &lhs, &rhs).unwrap(); let registered_rns_difference = subtract_ciphertexts_registered_rns_exact(&params, &lhs, &rhs).unwrap(); assert_eq!(rns_difference, scalar_difference); assert_eq!(registered_rns_difference, scalar_difference); assert_eq!( &decrypt(&params, &secret_key, &rns_difference).unwrap()[..4], &[253, 8, 249, 247] ); let scalar_plus_plain = add_plain_scalar(&params, &lhs, 42).unwrap(); let registered_plus_plain = add_plain_scalar_registered_rns_exact(&params, &lhs, 42).unwrap(); assert_eq!(registered_plus_plain, scalar_plus_plain); assert_eq!( &decrypt(&params, &secret_key, &registered_plus_plain).unwrap()[..4], &[41, 7, 11, 13] ); let scalar_plain_scaled = multiply_plain_scalar(&params, &lhs, 9).unwrap(); let registered_plain_scaled = multiply_plain_scalar_registered_rns_exact(&params, &lhs, 9).unwrap(); assert_eq!(registered_plain_scaled, scalar_plain_scaled); assert_eq!( &decrypt(&params, &secret_key, &registered_plain_scaled).unwrap()[..4], &[248, 63, 99, 117] ); let affine_circuit = test_affine_circuit(vec![vec![5, 7], vec![0, 0]], vec![9, 123]); let scalar_affine = evaluate_affine_circuit(&params, &affine_circuit, &[lhs.clone(), rhs.clone()]).unwrap(); let registered_affine = evaluate_affine_circuit_registered_rns_exact( &params, &affine_circuit, &[lhs.clone(), rhs.clone()], ) .unwrap(); assert_eq!(registered_affine, scalar_affine); let scalar_affine_plaintext = decrypt(&params, &secret_key, &scalar_affine[0]).unwrap(); let registered_affine_plaintext = decrypt(&params, &secret_key, &registered_affine[0]).unwrap(); assert_eq!( &registered_affine_plaintext[..4], &scalar_affine_plaintext[..4] ); assert_eq!(&registered_affine_plaintext[..4], &[25, 28, 188, 226]); assert_eq!( decrypt(&params, &secret_key, &registered_affine[1]).unwrap()[0], 123 ); let scalar_product = multiply_ciphertexts(&params, &relinearization_key, &lhs, &rhs).unwrap(); let rns_product = multiply_ciphertexts_rns_exact(&params, &chain, &relinearization_key, &lhs, &rhs).unwrap(); let registered_rns_product = multiply_ciphertexts_registered_rns_exact(&params, &relinearization_key, &lhs, &rhs) .unwrap(); assert_eq!(rns_product, scalar_product); assert_eq!(registered_rns_product, scalar_product); assert_eq!( &decrypt(&params, &secret_key, &rns_product).unwrap()[..4], &[254, 22, 7, 138] ); let plaintext_mask = vec![2, 3]; let scalar_masked = multiply_plaintext_polynomial(&params, &lhs, &plaintext_mask).unwrap(); let registered_rns_masked = multiply_plaintext_polynomial_registered_rns_exact(&params, &lhs, &plaintext_mask).unwrap(); assert_eq!(registered_rns_masked, scalar_masked); let scalar_masked_plaintext = decrypt(&params, &secret_key, &scalar_masked).unwrap(); let registered_masked_plaintext = decrypt(&params, &secret_key, &registered_rns_masked).unwrap(); assert_eq!( &registered_masked_plaintext[..4], &scalar_masked_plaintext[..4] ); let scalar_galois = apply_galois_automorphism_ciphertext(&params, &galois_key, &lhs).unwrap(); let rns_galois = apply_galois_automorphism_ciphertext_rns_exact(&params, &chain, &galois_key, &lhs).unwrap(); let registered_rns_galois = apply_galois_automorphism_ciphertext_registered_rns_exact(&params, &galois_key, &lhs) .unwrap(); assert_eq!(rns_galois, scalar_galois); assert_eq!(registered_rns_galois, scalar_galois); });
bfv_logical_case!(#[test] sync registered_rns_chain_bounded_noise_refresh_helpers_match_scalar_baseline, "registered_rns_chain_bounded_noise_refresh_helpers_match_scalar_baseline", 227, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "85e759847e99943d7132d088c53081b03b7a7a9947a7b8c42267e16b000615cf", "584e95ae787fe836b8d21e819de8ef0eac504a476344cc34a6666f2f1feaf11c", 28 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let decomposition_chain = registered_bfv_key_switch_decomposition_chain_for_evaluator(&params, &chain).unwrap(); let (secret_key, public_key) = keygen_bounded_noise_from_seed(&params, b"bfv-registered-bounded-refresh-keygen").unwrap(); let lhs = encrypt_bounded_noise_from_seed( &params, &public_key, &[17], b"bfv-registered-bounded-refresh-lhs", ) .unwrap(); let rhs = encrypt_bounded_noise_from_seed( &params, &public_key, &[29], b"bfv-registered-bounded-refresh-rhs", ) .unwrap(); let scalar_sum = add_ciphertexts(&params, &lhs, &rhs).unwrap(); let direct_sum = add_ciphertexts_bounded_noise_rns_exact(&params, &chain, &lhs, &rhs).unwrap(); let registered_sum = add_ciphertexts_bounded_noise_registered_rns_exact(&params, &lhs, &rhs).unwrap(); assert_eq!(direct_sum, scalar_sum); assert_eq!(registered_sum, scalar_sum); assert_eq!( decrypt_bounded_noise(&params, &secret_key, &registered_sum).unwrap()[0], 46 ); let scalar_difference = subtract_ciphertexts(&params, &lhs, &rhs).unwrap(); let direct_difference = subtract_ciphertexts_bounded_noise_rns_exact(&params, &chain, &lhs, &rhs).unwrap(); let registered_difference = subtract_ciphertexts_bounded_noise_registered_rns_exact(&params, &lhs, &rhs).unwrap(); assert_eq!(direct_difference, scalar_difference); assert_eq!(registered_difference, scalar_difference); assert_eq!( decrypt_bounded_noise(&params, &secret_key, &registered_difference).unwrap()[0], 245 ); let scalar_plus_plain = add_plain_scalar_bounded_noise(&params, &lhs, 31).unwrap(); let registered_plus_plain = add_plain_scalar_bounded_noise_registered_rns_exact(&params, &lhs, 31).unwrap(); assert_eq!(registered_plus_plain, scalar_plus_plain); assert_eq!( decrypt_bounded_noise(&params, &secret_key, &registered_plus_plain).unwrap()[0], 48 ); let scalar_plain_scaled = multiply_plain_scalar_bounded_noise(&params, &lhs, 7).unwrap(); let registered_plain_scaled = multiply_plain_scalar_bounded_noise_registered_rns_exact(&params, &lhs, 7).unwrap(); assert_eq!(registered_plain_scaled, scalar_plain_scaled); assert_eq!( decrypt_bounded_noise(&params, &secret_key, &registered_plain_scaled).unwrap()[0], 119 ); let slots = vec![lhs.clone(), rhs.clone()]; let fresh_bound = bfv_fresh_bounded_noise_ciphertext_bound(&params).unwrap(); let slot_bounds = vec![fresh_bound; slots.len()]; let rotation_key = rotation_key_bounded_noise_from_seed( &params, &public_key, 1, b"bfv-registered-bounded-refresh-rotation", ) .unwrap(); let scalar_rotated = rotate_ciphertext_slots_left_bounded_noise(&params, &rotation_key, &slots).unwrap(); let mut inert_rotation_key = rotation_key.clone(); inert_rotation_key.zero_refresh = zero_ciphertext(&params); validate_rotation_key(&params, &inert_rotation_key).unwrap(); assert_call_errors_contain!( "rotation key zero_refresh must not be an all-zero ciphertext"; ( &params, &inert_rotation_key, &slots, ); rotate_ciphertext_slots_left_bounded_noise_registered_rns_exact, rotate_ciphertext_slots_left_bounded_noise_registered_rns_basis_extension_exact, ); assert_errors_contain!( "rotation key zero_refresh must not be an all-zero ciphertext"; bfv_rotate_slots_left_bounded_noise_registered_rns_basis_extension_output_bounds( &params, &inert_rotation_key, &slot_bounds, ), ); let basis_rotated = rotate_ciphertext_slots_left_bounded_noise_rns_basis_extension_exact( &params, &decomposition_chain, &chain, &rotation_key, &slots, ) .unwrap(); let registered_rotated = rotate_ciphertext_slots_left_bounded_noise_registered_rns_exact( &params, &rotation_key, &slots, ) .unwrap(); let registered_basis_rotated = rotate_ciphertext_slots_left_bounded_noise_registered_rns_basis_extension_exact( &params, &rotation_key, &slots, ) .unwrap(); assert_eq!(basis_rotated, scalar_rotated); assert_eq!(registered_rotated, scalar_rotated); assert_eq!(registered_basis_rotated, scalar_rotated); let scalar_rotation_bounds = bounded_rotate_output_bounds(&params, &rotation_key, &slot_bounds).unwrap(); let basis_rotation_bounds = bfv_rotate_slots_left_bounded_noise_rns_basis_extension_output_bounds( &params, &decomposition_chain, &chain, &rotation_key, &slot_bounds, ) .unwrap(); let registered_basis_rotation_bounds = bfv_rotate_slots_left_bounded_noise_registered_rns_basis_extension_output_bounds( &params, &rotation_key, &slot_bounds, ) .unwrap(); assert_eq!(basis_rotation_bounds, scalar_rotation_bounds); assert_eq!(registered_basis_rotation_bounds, scalar_rotation_bounds); assert_eq!( decrypt_bounded_noise(&params, &secret_key, &registered_basis_rotated[0]).unwrap()[0], 29 ); let bootstrap_key = bounded_bootstrap_key_from_seed( &params, &public_key, "registered-bounded-bootstrap", 2, b"bfv-registered-bounded-refresh-bootstrap", ) .unwrap(); let scalar_round_zero = bootstrap_ciphertext_bounded_noise(&params, &bootstrap_key, &lhs).unwrap(); let registered_round_zero = bootstrap_ciphertext_bounded_noise_registered_rns_exact(&params, &bootstrap_key, &lhs) .unwrap(); let basis_round_zero = bootstrap_ciphertext_bounded_noise_rns_basis_extension_exact( &params, &decomposition_chain, &chain, &bootstrap_key, &lhs, ) .unwrap(); let registered_basis_round_zero = bootstrap_ciphertext_bounded_noise_registered_rns_basis_extension_exact( &params, &bootstrap_key, &lhs, ) .unwrap(); assert_eq!(registered_round_zero, scalar_round_zero); assert_eq!(basis_round_zero, scalar_round_zero); assert_eq!(registered_basis_round_zero, scalar_round_zero); assert_eq!( decrypt_bounded_noise(&params, &secret_key, &registered_round_zero).unwrap()[0], 17 ); let scalar_indexed = bootstrap_ciphertext_bounded_noise_round(&params, &bootstrap_key, &lhs, 1).unwrap(); let registered_indexed = bootstrap_ciphertext_bounded_noise_registered_rns_exact_round( &params, &bootstrap_key, &lhs, 1, ) .unwrap(); let basis_indexed = bootstrap_ciphertext_bounded_noise_rns_basis_extension_exact_round( &params, &decomposition_chain, &chain, &bootstrap_key, &lhs, 1, ) .unwrap(); let registered_basis_indexed = bootstrap_ciphertext_bounded_noise_registered_rns_basis_extension_exact_round( &params, &bootstrap_key, &lhs, 1, ) .unwrap(); assert_eq!(registered_indexed, scalar_indexed); assert_eq!(basis_indexed, scalar_indexed); assert_eq!(registered_basis_indexed, scalar_indexed); assert_eq!( decrypt_bounded_noise(&params, &secret_key, &registered_indexed).unwrap()[0], 17 ); let scalar_refreshed = bootstrap_ciphertext_bounded_noise_rounds(&params, &bootstrap_key, &lhs, 2).unwrap(); let registered_refreshed = bootstrap_ciphertext_bounded_noise_registered_rns_exact_rounds( &params, &bootstrap_key, &lhs, 2, ) .unwrap(); let basis_refreshed = bootstrap_ciphertext_bounded_noise_rns_basis_extension_exact_rounds( &params, &decomposition_chain, &chain, &bootstrap_key, &lhs, 2, ) .unwrap(); let registered_basis_refreshed = bootstrap_ciphertext_bounded_noise_registered_rns_basis_extension_exact_rounds( &params, &bootstrap_key, &lhs, 2, ) .unwrap(); assert_eq!(registered_refreshed, scalar_refreshed); assert_eq!(basis_refreshed, scalar_refreshed); assert_eq!(registered_basis_refreshed, scalar_refreshed); assert_eq!( decrypt_bounded_noise(&params, &secret_key, &registered_refreshed).unwrap()[0], 17 ); });
bfv_logical_case!(#[test] sync registered_rns_chain_bounded_noise_basis_extension_helpers_match_scalar_baseline, "registered_rns_chain_bounded_noise_basis_extension_helpers_match_scalar_baseline", 228, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "40a0aeda3c3567d5f2eff31eb858fbf65a37507036c1d8c406f28a4d69c237f5", "53e6658be3f7855eee9490087fda198ad1f1a2c47fc104d6c5c6d31a42e957b3", 12 => { let params = ram_lfe_bfv_parameters_v1(); let (secret_key, public_key, relinearization_key) = keygen_bounded_noise_with_relinearization_from_seed( &params, b"bfv-registered-bounded-basis-keygen", ) .unwrap(); let lhs_plaintext = vec![3, 5, 7, 11]; let rhs_plaintext = vec![13, 17, 19, 23]; let lhs = encrypt_bounded_noise_from_seed( &params, &public_key, &lhs_plaintext, b"bfv-registered-bounded-basis-lhs", ) .unwrap(); let rhs = encrypt_bounded_noise_from_seed( &params, &public_key, &rhs_plaintext, b"bfv-registered-bounded-basis-rhs", ) .unwrap(); let scalar_product = multiply_ciphertexts_bounded_noise(&params, &relinearization_key, &lhs, &rhs).unwrap(); let evaluator_chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let decomposition_chain = registered_bfv_key_switch_decomposition_chain_for_evaluator(&params, &evaluator_chain) .unwrap(); let direct_registered_product = multiply_ciphertexts_bounded_noise_rns_basis_extension_exact( &params, &decomposition_chain, &evaluator_chain, &relinearization_key, &lhs, &rhs, ) .unwrap(); let registered_default_product = multiply_ciphertexts_bounded_noise_registered_rns_exact( &params, &relinearization_key, &lhs, &rhs, ) .unwrap(); let registered_product = multiply_ciphertexts_bounded_noise_registered_rns_basis_extension_exact( &params, &relinearization_key, &lhs, &rhs, ) .unwrap(); assert_eq!(registered_default_product, scalar_product); assert_eq!(direct_registered_product, scalar_product); assert_eq!(registered_product, scalar_product); assert_eq!(direct_registered_product, registered_product); assert_eq!( &decrypt_bounded_noise(&params, &secret_key, &registered_product).unwrap()[..4], &[39, 116, 233, 169] ); let plaintext_mask = vec![2, 1]; let scalar_masked = multiply_plaintext_polynomial_bounded_noise(&params, &lhs, &plaintext_mask).unwrap(); let registered_masked = multiply_plaintext_polynomial_bounded_noise_registered_rns_exact( &params, &lhs, &plaintext_mask, ) .unwrap(); assert_eq!(registered_masked, scalar_masked); assert_eq!( &decrypt_bounded_noise(&params, &secret_key, &registered_masked).unwrap()[..4], &[6, 13, 19, 29] ); let galois_key = galois_key_bounded_noise_from_seed( &params, &secret_key, 3, b"bfv-registered-bounded-basis-galois", ) .unwrap(); let scalar_galois = apply_galois_automorphism_ciphertext_bounded_noise(&params, &galois_key, &lhs).unwrap(); let registered_default_galois = apply_galois_automorphism_ciphertext_bounded_noise_registered_rns_exact( &params, &galois_key, &lhs, ) .unwrap(); let registered_galois = apply_galois_automorphism_ciphertext_bounded_noise_registered_rns_basis_extension_exact( &params, &galois_key, &lhs, ) .unwrap(); assert_eq!(registered_default_galois, scalar_galois); assert_eq!(registered_galois, scalar_galois); let slots = (0..params.degree()) .map(|index| u64::try_from(index + 1).unwrap() % params.plaintext_modulus) .collect::<Vec<_>>(); let packed_plaintext = encode_packed_plaintext_slots(&params, &slots).unwrap(); let packed_ciphertext = encrypt_bounded_noise_from_seed( &params, &public_key, &packed_plaintext, b"bfv-registered-bounded-basis-packed", ) .unwrap(); let packed_powers = packed_left_rotation_galois_automorphism_powers(&params, 1).unwrap(); let packed_galois_keys = packed_powers .iter() .map(|&power| { galois_key_bounded_noise_from_seed( &params, &secret_key, power, b"bfv-registered-bounded-basis-packed-galois", ) .unwrap() }) .collect::<Vec<_>>(); let scalar_rotated = rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise( &params, &packed_galois_keys, &packed_ciphertext, 1, ) .unwrap(); let registered_default_rotated = rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_registered_rns_exact( &params, &packed_galois_keys, &packed_ciphertext, 1, ) .unwrap(); let registered_rotated = rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_registered_rns_basis_extension_exact( &params, &packed_galois_keys, &packed_ciphertext, 1, ) .unwrap(); assert_eq!(registered_default_rotated, scalar_rotated); assert_eq!(registered_rotated, scalar_rotated); let mut expected_slots = slots; expected_slots.rotate_left(1); let rotated_plaintext = decrypt_bounded_noise(&params, &secret_key, &registered_rotated).unwrap(); assert_eq!( decode_packed_plaintext_slots(&params, &rotated_plaintext).unwrap(), expected_slots ); });
bfv_logical_case!(#[test] sync bounded_noise_rns_add_sub_preflight_chain_before_ciphertext_shapes, "bounded_noise_rns_add_sub_preflight_chain_before_ciphertext_shapes", 229, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e5721deea6c21f5a17762bf76d0c7878ee17da4c46eaca281a78a8e933d4cca3", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let addition_too_narrow_chain = test_rns_chain(vec![RAM_LFE_BFV_RNS_MODULI_V1[0]]); addition_too_narrow_chain .validate_for_parameters(&params) .assert_err("ciphertext modulus"); let malformed_ciphertext = test_ciphertext(Vec::new(), Vec::new()); let malformed_bootstrap_key = bootstrap_key_with_rounds("", 0, &malformed_ciphertext, Vec::new()); let malformed_rotation_key = test_rotation_key(1, malformed_ciphertext.clone()); let malformed_relinearization_key = test_relinearization_key(Vec::new()); let dummy_affine_circuit = test_affine_circuit(vec![vec![1]], vec![0]); let multiply_params = rns_exact_params(); let addition_only_chain = BfvRnsModulusChain { moduli: vec![73] }; addition_only_chain .validate_for_parameters(&multiply_params) .unwrap(); multiply_ciphertexts_bounded_noise_rns_exact( &multiply_params, &addition_only_chain, &malformed_relinearization_key, &malformed_ciphertext, &malformed_ciphertext, ) .assert_err("addition bound"); multiply_plaintext_polynomial_bounded_noise_rns_exact( &multiply_params, &addition_only_chain, &malformed_ciphertext, &[1], ) .assert_err("negacyclic product bound"); assert_call_errors_contain!( "ciphertext modulus"; ( &params, &addition_too_narrow_chain, &malformed_ciphertext, &malformed_ciphertext, ); add_ciphertexts_bounded_noise_rns_exact, subtract_ciphertexts_bounded_noise_rns_exact, ); assert_errors_contain!( "ciphertext modulus"; bootstrap_ciphertext_bounded_noise_rns_exact( &params, &addition_too_narrow_chain, &malformed_bootstrap_key, &malformed_ciphertext, ), bootstrap_ciphertext_bounded_noise_rns_exact_round( &params, &addition_too_narrow_chain, &malformed_bootstrap_key, &malformed_ciphertext, 99, ), bootstrap_ciphertext_bounded_noise_rns_exact_rounds( &params, &addition_too_narrow_chain, &malformed_bootstrap_key, &malformed_ciphertext, 2, ), bootstrap_ciphertext_bounded_noise_rns_basis_extension_exact( &params, &addition_too_narrow_chain, &addition_too_narrow_chain, &malformed_bootstrap_key, &malformed_ciphertext, ), bootstrap_ciphertext_bounded_noise_rns_basis_extension_exact_round( &params, &addition_too_narrow_chain, &addition_too_narrow_chain, &malformed_bootstrap_key, &malformed_ciphertext, 99, ), bootstrap_ciphertext_bounded_noise_rns_basis_extension_exact_rounds( &params, &addition_too_narrow_chain, &addition_too_narrow_chain, &malformed_bootstrap_key, &malformed_ciphertext, 2, ), ); let evaluator_chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let non_prefix_decomposition_chain = test_rns_chain(evaluator_chain.moduli[4..].to_vec()); validate_rns_key_switch_decomposition_chain( &params, &non_prefix_decomposition_chain, "test non-prefix decomposition", ) .unwrap(); assert_errors_contain!( "prefix of the evaluator chain"; bootstrap_ciphertext_bounded_noise_rns_basis_extension_exact_round( &params, &non_prefix_decomposition_chain, &evaluator_chain, &malformed_bootstrap_key, &malformed_ciphertext, 0, ), bootstrap_ciphertext_bounded_noise_rns_basis_extension_exact_rounds( &params, &non_prefix_decomposition_chain, &evaluator_chain, &malformed_bootstrap_key, &malformed_ciphertext, 1, ), ); assert_errors_contain!( "ciphertext modulus"; rotate_ciphertext_slots_left_bounded_noise_rns_exact( &params, &addition_too_narrow_chain, &malformed_rotation_key, &[malformed_ciphertext.clone(), malformed_ciphertext.clone()], ), evaluate_affine_circuit_bounded_noise_rns_exact( &params, &addition_too_narrow_chain, &dummy_affine_circuit, &[malformed_ciphertext], ), ); });
bfv_logical_case!(#[test] sync rns_chain_exact_ciphertext_modulus_arithmetic_guards_accept_wide_small_profile, "rns_chain_exact_ciphertext_modulus_arithmetic_guards_accept_wide_small_profile", 230, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "397353c44c589538b6cc6f76355c467a9b518cbe03591f399df00702c4a71354", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = rns_exact_params(); let addition_only_chain = BfvRnsModulusChain { moduli: vec![73] }; addition_only_chain .validate_for_parameters(&params) .unwrap(); addition_only_chain .validate_exact_ciphertext_modulus_addition_coverage(&params) .assert_err("addition bound"); let wide_chain = test_rns_chain(vec![73, 89, 97]); wide_chain .validate_exact_ciphertext_modulus_addition_coverage(&params) .unwrap(); wide_chain .validate_exact_ciphertext_modulus_negacyclic_product_coverage(&params) .unwrap(); });
bfv_logical_case!(#[test] sync rns_exact_ciphertext_modulus_polynomial_ops_match_scalar_q_ring, "rns_exact_ciphertext_modulus_polynomial_ops_match_scalar_q_ring", 231, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "865505e406737cb0c8519255d306d49f8411a7fc72d9d4314cb553f5b6d0cfbc", "7d263a94d9f7a794d961a7bb0c75cfc0b9b0692acb5daf1b4a4761c146618a22", 3 => { let params = rns_exact_params(); let chain = rns_exact_chain(); chain .validate_exact_ciphertext_modulus_addition_coverage(&params) .unwrap(); chain .validate_exact_ciphertext_modulus_negacyclic_product_coverage(&params) .unwrap(); let lhs = vec![44, 7]; let rhs = vec![12, 39]; assert_eq!( chain .add_ciphertext_modulus_polynomials_exact(&params, &lhs, &rhs) .unwrap(), poly_add_mod(&params, &lhs, &rhs) ); assert_eq!( chain .multiply_ciphertext_modulus_polynomials_negacyclic_exact(&params, &lhs, &rhs) .unwrap(), poly_mul_mod(&params, &lhs, &rhs) ); let x = vec![0, 1]; assert_eq!( chain .multiply_ciphertext_modulus_polynomials_negacyclic_exact(&params, &x, &x) .unwrap(), vec![params.ciphertext_modulus - 1, 0] ); });
bfv_logical_case!(#[test] sync rns_exact_ciphertext_evaluator_matches_scalar_baseline, "rns_exact_ciphertext_evaluator_matches_scalar_baseline", 232, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "b546f06dffd16e86fc9f26c49133cc8fbad038a8b19470494b6e55d62852f406", "eae1918c5ca050322e7269075ed2719f8f3099cd154664e9deb3666d62a1ff2f", 6 => { let params = rns_exact_params(); let chain = rns_exact_chain(); let (secret_key, public_key, relinearization_key) = keygen_from_seed(&params, b"bfv-rns-exact-ciphertext-keygen").unwrap(); let lhs = encrypt_from_seed( &params, &public_key, &[params.plaintext_modulus - 1, 1], b"bfv-rns-exact-ciphertext-lhs", ) .unwrap(); let rhs = encrypt_from_seed( &params, &public_key, &[3, params.plaintext_modulus - 1], b"bfv-rns-exact-ciphertext-rhs", ) .unwrap(); let scalar_sum = add_ciphertexts(&params, &lhs, &rhs).unwrap(); let rns_sum = add_ciphertexts_rns_exact(&params, &chain, &lhs, &rhs).unwrap(); assert_eq!(rns_sum, scalar_sum); assert_eq!( &decrypt(&params, &secret_key, &rns_sum).unwrap()[..2], &[2, 0] ); let scalar_difference = subtract_ciphertexts(&params, &lhs, &rhs).unwrap(); let rns_difference = subtract_ciphertexts_rns_exact(&params, &chain, &lhs, &rhs).unwrap(); assert_eq!(rns_difference, scalar_difference); assert_eq!( &decrypt(&params, &secret_key, &rns_difference).unwrap()[..2], &[1, 2] ); let scalar_product = multiply_ciphertexts(&params, &relinearization_key, &lhs, &rhs).unwrap(); let rns_product = multiply_ciphertexts_rns_exact(&params, &chain, &relinearization_key, &lhs, &rhs).unwrap(); assert_eq!(rns_product, scalar_product); assert_eq!( &decrypt(&params, &secret_key, &rns_product).unwrap()[..2], &[3, 4] ); });
bfv_logical_case!(#[test] sync rns_polynomial_roundtrip_preserves_registered_ciphertext_coefficients, "rns_polynomial_roundtrip_preserves_registered_ciphertext_coefficients", 233, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "523606e87dd02a3b26553e28991e9f3aaa4d5cac74ff259e8937b223ddb14cf9", "c7dd3fefcfdf810a407a2fc3d9d93c461fc2dcdb085fe189beee1bff3699916c", 4 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let mut coefficients = (0..params.degree()) .map(|index| { let value = (u128::from(params.ciphertext_modulus - 1) * u128::try_from(index + 17).unwrap()) % u128::from(params.ciphertext_modulus); u64::try_from(value).unwrap() }) .collect::<Vec<_>>(); coefficients[0] = 0; coefficients[1] = 1; coefficients[2] = RAM_LFE_BFV_PLAINTEXT_MODULUS; coefficients[3] = params.ciphertext_modulus - 1; let rns = chain.decompose_polynomial(&params, &coefficients).unwrap(); assert_eq!(rns.residues_by_limb.len(), chain.moduli.len()); for (residues, &modulus) in rns.residues_by_limb.iter().zip(&chain.moduli) { assert_eq!(residues.len(), params.degree()); assert!(residues.iter().all(|&residue| residue < modulus)); } let reconstructed = chain.reconstruct_polynomial(&params, &rns).unwrap(); assert_eq!( reconstructed, coefficients .iter() .map(|&coefficient| u128::from(coefficient)) .collect::<Vec<_>>() ); });
bfv_logical_case!(#[test] sync rns_polynomial_rejects_malformed_shapes_and_residues, "rns_polynomial_rejects_malformed_shapes_and_residues", 234, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "fea4204bb1adeaa9ccced5c94d0616821b8382ed4a96d5be65c49c22021c4992", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let coefficients = vec![0; params.degree()]; let rns = chain.decompose_polynomial(&params, &coefficients).unwrap(); let mut wrong_limb_count = rns.clone(); wrong_limb_count.residues_by_limb.pop(); chain .reconstruct_polynomial(&params, &wrong_limb_count) .assert_err(&format!("expected {} limbs", chain.moduli.len())); let mut wrong_limb_len = rns.clone(); wrong_limb_len.residues_by_limb[0].pop(); chain .reconstruct_polynomial(&params, &wrong_limb_len) .assert_err("polynomial_degree"); let mut out_of_range = rns.clone(); out_of_range.residues_by_limb[0][0] = chain.moduli[0]; chain .reconstruct_polynomial(&params, &out_of_range) .assert_err("outside modulus"); let mut outside_ciphertext_modulus = coefficients; outside_ciphertext_modulus[0] = params.ciphertext_modulus; chain .decompose_polynomial(&params, &outside_ciphertext_modulus) .assert_err("outside ciphertext modulus"); });
bfv_logical_case!(#[test] sync rns_basis_extension_preserves_source_product_coefficients, "rns_basis_extension_preserves_source_product_coefficients", 235, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e17c0572d1dbbf26d6fa324126f3dfa68e5f1994c3138d44aa8a6b1a31afecfb", "a674f526ed7c652f8523f32530b80f57bad00bc19ccc11365b907e3dd039c224", 3 => { let params = rns_exact_params(); let source_chain = test_rns_chain(vec![73, 89]); let target_chain = rns_exact_chain(); let source_product = source_chain.product().unwrap(); let source_coefficients = vec![ u128::from(params.ciphertext_modulus) + 7, source_product - 1, ]; assert!( source_coefficients .iter() .any(|&coefficient| coefficient >= u128::from(params.ciphertext_modulus)) ); let source_rns = rns_poly_from_coefficients(&source_chain, &source_coefficients); let extended = source_chain .basis_extend_polynomial(&params, &source_rns, &target_chain) .unwrap(); validate_rns_polynomial(&params, &target_chain, &extended).unwrap(); assert_eq!(extended.residues_by_limb.len(), target_chain.moduli.len()); let reconstructed = target_chain .reconstruct_polynomial(&params, &extended) .unwrap(); assert_eq!(reconstructed, source_coefficients); target_chain .basis_extend_polynomial(&params, &extended, &source_chain) .assert_err("target product"); });
bfv_logical_case!(#[test] sync rns_target_limb_basis_extension_accepts_narrower_target_product, "rns_target_limb_basis_extension_accepts_narrower_target_product", 236, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "08add370e28f0398938e8539ea16e63981990b5d6cfb684b0b35664d73cc1405", "dfe05e9afacd59846807aa5cd6906e371cf006e0c11dae5ca5473e25022abcbc", 4 => { let params = rns_exact_params(); let source_chain = rns_exact_chain(); let target_chain = test_rns_chain(vec![73, 89]); let source_product = source_chain.product().unwrap(); let target_product = target_chain.product().unwrap(); assert!(source_product > target_product); let source_coefficients = vec![source_product - 1, target_product + 17]; let source_rns = rns_poly_from_coefficients(&source_chain, &source_coefficients); source_chain .basis_extend_polynomial(&params, &source_rns, &target_chain) .assert_err("target product"); let malformed_source_rns = test_rns_poly(vec![vec![0]]); source_chain .basis_extend_polynomial(&params, &malformed_source_rns, &target_chain) .assert_err("target product"); let extended = source_chain .basis_extend_polynomial_target_limbs(&params, &source_rns, &target_chain) .unwrap(); validate_rns_polynomial(&params, &target_chain, &extended).unwrap(); for (target_limb, &modulus) in extended.residues_by_limb.iter().zip(&target_chain.moduli) { let expected = source_coefficients .iter() .map(|&coefficient| u64::try_from(coefficient % u128::from(modulus)).unwrap()) .collect::<Vec<_>>(); assert_eq!(target_limb, &expected); } let reconstructed = target_chain .reconstruct_polynomial(&params, &extended) .unwrap(); let expected_mod_target = source_coefficients .iter() .map(|&coefficient| coefficient % target_product) .collect::<Vec<_>>(); assert_eq!(reconstructed, expected_mod_target); assert_ne!(reconstructed, source_coefficients); });
bfv_logical_case!(#[test] sync rns_centered_target_limb_basis_extension_preserves_negative_representatives, "rns_centered_target_limb_basis_extension_preserves_negative_representatives", 237, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f50894dfe7df34681e5b515456f052fa257f34aefb9f99db9a524329321871c3", "12df9d541691626337266847cf554e8cbeb8a694fcf34b937775bf226b463ba0", 3 => { let params = rns_exact_params(); let source_chain = rns_exact_chain(); let target_chain = test_rns_chain(vec![101, 113]); let source_product = source_chain.product().unwrap(); assert!(source_product > target_chain.product().unwrap()); let source_coefficients = [source_product - 1, source_product - 2]; let source_rns = rns_poly_from_coefficients(&source_chain, &source_coefficients); let canonical_extended = source_chain .basis_extend_polynomial_target_limbs(&params, &source_rns, &target_chain) .unwrap(); let centered_extended = source_chain .basis_extend_centered_polynomial_target_limbs(&params, &source_rns, &target_chain) .unwrap(); validate_rns_polynomial(&params, &target_chain, &centered_extended).unwrap(); assert_ne!(canonical_extended, centered_extended); for (target_limb, &modulus) in centered_extended .residues_by_limb .iter() .zip(&target_chain.moduli) { assert_eq!(target_limb.as_slice(), [modulus - 1, modulus - 2]); } });
bfv_logical_case!(#[test] sync rns_centered_target_limb_basis_extension_pins_half_product_boundary, "rns_centered_target_limb_basis_extension_pins_half_product_boundary", 238, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "d208c2c4929f6fbb515cd300eb971d77d2d3e53c2df5d4597392f4be446a588a", "8cc8fb7f40045cc3f1a81006213ea0f0c3451760691cd25e8c0cfadb2734283c", 3 => { let params = rns_exact_params(); let source_chain = rns_exact_chain(); let target_chain = test_rns_chain(vec![101, 113]); let source_product = source_chain.product().unwrap(); assert_eq!(source_product % 2, 1); let half = source_product / 2; let source_coefficients = [half, half + 1]; let source_rns = rns_poly_from_coefficients(&source_chain, &source_coefficients); let canonical_extended = source_chain .basis_extend_polynomial_target_limbs(&params, &source_rns, &target_chain) .unwrap(); let centered_extended = source_chain .basis_extend_centered_polynomial_target_limbs(&params, &source_rns, &target_chain) .unwrap(); validate_rns_polynomial(&params, &target_chain, &centered_extended).unwrap(); assert_ne!(canonical_extended, centered_extended); for (target_limb, &modulus) in centered_extended .residues_by_limb .iter() .zip(&target_chain.moduli) { let positive_half = reduce_u128_to_u64_mod(half, modulus).unwrap(); let negative_half = if positive_half == 0 { 0 } else { modulus - positive_half }; assert_eq!(target_limb.as_slice(), [positive_half, negative_half]); } });
bfv_logical_case!(#[test] sync rns_centered_target_limb_scale_round_bridge_matches_scalar_boundary, "rns_centered_target_limb_scale_round_bridge_matches_scalar_boundary", 239, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "b862a0205544af7ab61ab566e3c0e769db66b422b79879b4d3adde8100fe0d04", "73a2072fd59ac6d3489464b07c94d463e419ac4490f147af1ec59b1784b19627", 3 => { let params = rns_exact_params(); let source_chain = rns_exact_chain(); let target_chain = test_rns_chain(vec![97, 101]); assert!(source_chain.product().unwrap() > target_chain.product().unwrap()); target_chain .validate_exact_ciphertext_modulus_negacyclic_product_sum_coverage(&params, 2) .unwrap(); let lhs = vec![params.ciphertext_modulus - 1, 3]; let rhs = vec![2, params.ciphertext_modulus - 2]; let target_scaled = source_chain .multiply_ciphertext_modulus_centered_polynomials_negacyclic_scale_round_target_limbs_exact( &params, &lhs, &rhs, &target_chain, ) .unwrap(); let scalar_scaled = scale_round_raw_product_polynomial( &params, &poly_mul_centered_raw(&params, &lhs, &rhs, "target-limb scale-round product").unwrap(), ) .unwrap(); assert_eq!(target_scaled, scalar_scaled); let lhs_a_rns = source_chain .decompose_centered_ciphertext_modulus_polynomial(&params, &lhs) .unwrap(); let rhs_a_rns = source_chain .decompose_centered_ciphertext_modulus_polynomial(&params, &rhs) .unwrap(); let lhs_b = vec![params.ciphertext_modulus - 4, 5]; let rhs_b = vec![params.ciphertext_modulus - 6, 7]; let lhs_b_rns = source_chain .decompose_centered_ciphertext_modulus_polynomial(&params, &lhs_b) .unwrap(); let rhs_b_rns = source_chain .decompose_centered_ciphertext_modulus_polynomial(&params, &rhs_b) .unwrap(); let product_a = source_chain .multiply_rns_polynomials_negacyclic(&params, &lhs_a_rns, &rhs_a_rns) .unwrap(); let product_b = source_chain .multiply_rns_polynomials_negacyclic(&params, &lhs_b_rns, &rhs_b_rns) .unwrap(); let target_scaled_sum = source_chain .scale_round_add_centered_product_polynomials_target_limbs_exact( &params, &product_a, &product_b, &target_chain, ) .unwrap(); let scalar_sum = poly_add_centered_raw( &poly_mul_centered_raw(&params, &lhs, &rhs, "target-limb scale-round product a").unwrap(), &poly_mul_centered_raw(&params, &lhs_b, &rhs_b, "target-limb scale-round product b") .unwrap(), "target-limb scale-round product sum", ) .unwrap(); assert_eq!( target_scaled_sum, scale_round_raw_product_polynomial(&params, &scalar_sum).unwrap() ); });
bfv_logical_case!(#[test] sync rns_key_switch_digit_polynomials_survive_basis_extension, "rns_key_switch_digit_polynomials_survive_basis_extension", 240, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "3a334d74bfc90df1777af94276a34869749a859116e3368f60f35ab2aaa022f4", "b04364367c510d8460f53fe1b5fcc8b49c13504904a2e1c630fd47ff562f636a", 10 => { let params = rns_exact_params(); let source_chain = test_rns_chain(vec![73, 89]); let target_chain = rns_exact_chain(); let switching_component = vec![54, 37]; let source_digits = source_chain .decompose_key_switch_component_polynomial(&params, &switching_component) .unwrap(); let expected_digits: [Vec<u64>; 2] = [vec![6, 5], vec![3, 2]]; assert_eq!(source_digits.len(), expected_digits.len()); for (digit, expected) in source_digits.iter().zip(&expected_digits) { assert_eq!( source_chain.reconstruct_polynomial(&params, digit).unwrap(), expected .iter() .map(|&coefficient| u128::from(coefficient)) .collect::<Vec<_>>() ); } let target_digits = source_digits .iter() .map(|digit| { source_chain.basis_extend_key_switch_digit_polynomial(&params, digit, &target_chain) }) .collect::<Result<Vec<_>, BfvError>>() .unwrap(); for digit in &target_digits { validate_rns_polynomial(&params, &target_chain, digit).unwrap(); } let target_digits_from_target_limbs = source_digits .iter() .map(|digit| { source_chain.basis_extend_polynomial_target_limbs(&params, digit, &target_chain) }) .collect::<Result<Vec<_>, BfvError>>() .unwrap(); assert_eq!(target_digits_from_target_limbs, target_digits); validate_rns_key_switch_digit_polynomials( &params, &target_chain, &target_digits, "basis-extended key-switch digits", ) .unwrap(); let mut truncated_target_digits = target_digits.clone(); truncated_target_digits.pop(); validate_rns_key_switch_digit_polynomials( &params, &target_chain, &truncated_target_digits, "basis-extended key-switch digits", ) .assert_err("expected 2 decomposition digits"); let mut short_limb_target_digits = target_digits.clone(); short_limb_target_digits[0].residues_by_limb[0].pop(); validate_rns_key_switch_digit_polynomials( &params, &target_chain, &short_limb_target_digits, "basis-extended key-switch digits", ) .assert_err("expected polynomial_degree 2"); let mut missing_limb_target_digits = target_digits.clone(); missing_limb_target_digits[0].residues_by_limb.pop(); validate_rns_key_switch_digit_polynomials( &params, &target_chain, &missing_limb_target_digits, "basis-extended key-switch digits", ) .assert_err("expected 3 limbs"); let (_, _, relinearization_key) = keygen_from_seed(&params, b"bfv-rns-basis-key-switch-keygen").unwrap(); let c0 = vec![13, 21]; let c1 = vec![8, 34]; let scalar = key_switch( &params, &relinearization_key.entries, &c0, &c1, &switching_component, ) .unwrap(); let rns_from_component = key_switch_rns_exact( &params, &target_chain, &relinearization_key.entries, &c0, &c1, &switching_component, ) .unwrap(); let rns_from_digits = key_switch_rns_exact_with_digit_polynomials( &params, &target_chain, &relinearization_key.entries, &c0, &c1, &target_digits, ) .unwrap(); let rns_from_basis_extension = key_switch_rns_exact_with_basis_extension( &params, &source_chain, &target_chain, &relinearization_key.entries, &c0, &c1, &switching_component, ) .unwrap(); assert_eq!(rns_from_component, scalar); assert_eq!(rns_from_digits, scalar); assert_eq!(rns_from_basis_extension, scalar); let wide_source_chain = test_rns_chain(vec![73, 89, 97, 113]); assert!(wide_source_chain.product().unwrap() > target_chain.product().unwrap()); let wide_source_digits = wide_source_chain .decompose_key_switch_component_polynomial(&params, &switching_component) .unwrap(); wide_source_chain .basis_extend_polynomial(&params, &wide_source_digits[0], &target_chain) .assert_err("target product"); let target_digits_from_wide = wide_source_digits .iter() .map(|digit| { wide_source_chain.basis_extend_key_switch_digit_polynomial( &params, digit, &target_chain, ) }) .collect::<Result<Vec<_>, BfvError>>() .unwrap(); let target_limb_digits_from_wide = wide_source_digits .iter() .map(|digit| { wide_source_chain.basis_extend_polynomial_target_limbs(&params, digit, &target_chain) }) .collect::<Result<Vec<_>, BfvError>>() .unwrap(); assert_eq!(target_digits_from_wide, target_digits); assert_eq!(target_limb_digits_from_wide, target_digits); key_switch_rns_exact_with_basis_extension( &params, &wide_source_chain, &target_chain, &relinearization_key.entries, &c0, &c1, &switching_component, ) .assert_err("prefix of the evaluator chain"); let alien_source_chain = test_rns_chain(vec![73, 97]); alien_source_chain.validate_for_parameters(&params).unwrap(); key_switch_rns_exact_with_basis_extension( &params, &alien_source_chain, &target_chain, &relinearization_key.entries, &c0, &c1, &switching_component, ) .assert_err("prefix of the evaluator chain"); let digit_product = target_chain .multiply_rns_polynomial_by_ciphertext_modulus_polynomial_negacyclic_exact( &params, &target_digits[0], &relinearization_key.entries[0].b, ) .unwrap(); let scalar_digit_product = target_chain .multiply_ciphertext_modulus_polynomials_negacyclic_exact( &params, &expected_digits[0], &relinearization_key.entries[0].b, ) .unwrap(); assert_eq!(digit_product, scalar_digit_product); let mut noncanonical_digit = target_digits.clone(); let base = params.decomposition_base(); for (limb, &modulus) in noncanonical_digit[0] .residues_by_limb .iter_mut() .zip(&target_chain.moduli) { limb[0] = base % modulus; } validate_rns_key_switch_digit_polynomials( &params, &target_chain, &noncanonical_digit, "basis-extended key-switch digits", ) .assert_err("exceeds decomposition base"); let mut noncanonical_source_digit = wide_source_digits[0].clone(); for (limb, &modulus) in noncanonical_source_digit .residues_by_limb .iter_mut() .zip(&wide_source_chain.moduli) { limb[0] = base % modulus; } wide_source_chain .basis_extend_key_switch_digit_polynomial( &params, &noncanonical_source_digit, &target_chain, ) .assert_err("exceeds decomposition base"); });
bfv_logical_case!(#[test] sync rns_key_switch_basis_extension_rejects_digit_aliasing_source_chain, "rns_key_switch_basis_extension_rejects_digit_aliasing_source_chain", 241, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "a6c504434a84c6db41e1d3ead08b59fa68633a835d54c3c3d282d4b3d7a6ae98", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let params = test_params(2, 60, 5, 8); params.validate().unwrap(); let source_chain = BfvRnsModulusChain { moduli: vec![61] }; let target_chain = rns_exact_chain(); let zero = vec![0, 0]; let switching_component = vec![59, 17]; let malformed_component = vec![0]; source_chain .decompose_key_switch_component_polynomial(&params, &malformed_component) .assert_err("decomposition base"); let malformed_digit = test_rns_poly(Vec::new()); source_chain .basis_extend_key_switch_digit_polynomial(&params, &malformed_digit, &target_chain) .assert_err("key-switch digit source product"); let wide_source_chain = test_rns_chain(vec![61, 257]); wide_source_chain.validate_for_parameters(&params).unwrap(); wide_source_chain .basis_extend_key_switch_digit_polynomial(&params, &malformed_digit, &source_chain) .assert_err("key-switch digit target product"); key_switch_rns_exact_with_basis_extension( &params, &source_chain, &target_chain, &[], &zero, &zero, &switching_component, ) .assert_err("decomposition base"); });
bfv_logical_case!(#[test] sync rns_polynomial_ring_operations_match_scalar_mod_chain_product, "rns_polynomial_ring_operations_match_scalar_mod_chain_product", 242, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "438a8c57e929b15df857c7a60381084efaa397a782c6ab32f5f470b0be83f1c8", "2d7702211eb18a256c4414a97a373c797ee7e6cd5ac3166faef59abc1dd0973c", 2 => { let params = ram_lfe_bfv_parameters_v1(); let chain = registered_bfv_rns_modulus_chain(&params).unwrap(); let product = chain.product().unwrap(); let lhs_coefficients = (0..params.degree()) .map(|index| { let value = (u128::try_from(index + 3).unwrap() * u128::from(RAM_LFE_BFV_PLAINTEXT_MODULUS + 11)) % u128::from(params.ciphertext_modulus); u64::try_from(value).unwrap() }) .collect::<Vec<_>>(); let rhs_coefficients = (0..params.degree()) .map(|index| { let value = (u128::try_from(index + 5).unwrap() * u128::from(RAM_LFE_BFV_PLAINTEXT_MODULUS + 29)) % u128::from(params.ciphertext_modulus); u64::try_from(value).unwrap() }) .collect::<Vec<_>>(); let lhs = chain .decompose_polynomial(&params, &lhs_coefficients) .unwrap(); let rhs = chain .decompose_polynomial(&params, &rhs_coefficients) .unwrap(); let added = chain.add_rns_polynomials(&params, &lhs, &rhs).unwrap(); let reconstructed_add = chain.reconstruct_polynomial(&params, &added).unwrap(); let expected_add = lhs_coefficients .iter() .zip(&rhs_coefficients) .map(|(&left, &right)| (u128::from(left) + u128::from(right)) % product) .collect::<Vec<_>>(); assert_eq!(reconstructed_add, expected_add); let multiplied = chain .multiply_rns_polynomials_negacyclic(&params, &lhs, &rhs) .unwrap(); let reconstructed_product = chain.reconstruct_polynomial(&params, &multiplied).unwrap(); let mut expected_product = vec![0_u128; params.degree()]; for (lhs_index, &left) in lhs_coefficients.iter().enumerate() { for (rhs_index, &right) in rhs_coefficients.iter().enumerate() { let term = (u128::from(left) * u128::from(right)) % product; let raw_index = lhs_index + rhs_index; if raw_index >= params.degree() { let index = raw_index - params.degree(); expected_product[index] = (expected_product[index] + product - term) % product; } else { expected_product[raw_index] = (expected_product[raw_index] + term) % product; } } } assert_eq!(reconstructed_product, expected_product); });
bfv_logical_case!(#[test] sync rns_negacyclic_ntt_limb_products_match_scalar_baseline, "rns_negacyclic_ntt_limb_products_match_scalar_baseline", 243, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "57d29e8e517b7c0dd46ab8dc7d4f7eab41d27e7213c31d8c178ab96f7dad1e81", "368f3115d35301ab6bec2932b176d91a4f01ee6bc4e4d77a0383e4d29fc98581", 1 => { let params = ram_lfe_bfv_parameters_v1(); for &modulus in &RAM_LFE_BFV_RNS_MODULI_V1 { let lhs = (0..params.degree()) .map(|index| { let index = u64::try_from(index).unwrap(); ((index + 7) * (index + 11) * 17) % modulus }) .collect::<Vec<_>>(); let rhs = (0..params.degree()) .map(|index| { let index = u64::try_from(index).unwrap(); ((index + 5) * (index + 19) * 23) % modulus }) .collect::<Vec<_>>(); let ntt = try_multiply_rns_limb_negacyclic_ntt(&params, &lhs, &rhs, modulus).unwrap(); let scalar = multiply_rns_limb_negacyclic_scalar(&params, &lhs, &rhs, modulus); assert_eq!(ntt, scalar); } });
bfv_logical_case!(#[test] sync rns_negacyclic_multiplication_falls_back_for_non_ntt_limb, "rns_negacyclic_multiplication_falls_back_for_non_ntt_limb", 244, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "d6378943b18b295c716f31c52e52f914bd52da833769916082a8431ea8d5a4e4", "dc920a22b48f6cc2818194953e8452a5dcfd22a9e44f43f3cf11fc4e0ed27fc4", 2 => { let params = test_params(8, 45, 5, 4); let modulus = 19; let lhs = (0..params.degree()) .map(|index| u64::try_from(index + 3).unwrap() % modulus) .collect::<Vec<_>>(); let rhs = (0..params.degree()) .map(|index| (u64::try_from(index + 5).unwrap() * 3) % modulus) .collect::<Vec<_>>(); assert!(try_multiply_rns_limb_negacyclic_ntt(&params, &lhs, &rhs, modulus).is_none()); assert_eq!( multiply_rns_limb_negacyclic(&params, &lhs, &rhs, modulus), multiply_rns_limb_negacyclic_scalar(&params, &lhs, &rhs, modulus) ); });
bfv_logical_case!(#[test] sync registered_bfv_parameters_reject_structural_but_unregistered_sets, "registered_bfv_parameters_reject_structural_but_unregistered_sets", 245, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ed19ca27d32d592463130e947db2a4726c80224a107ea5c15542b07b4e60cf71", "4f53cda18c2baa0c0354bb5f9a3ecbe5ed12ab4d8e11ba873c2f11161202b945", 0 => { let registered = ram_lfe_bfv_parameters_v1(); validate_bfv_seeded_encryption_residual_capacity(&registered).unwrap(); validate_registered_bfv_parameters(&registered).unwrap(); let mut params = ram_lfe_bfv_parameters_v1(); params.decomposition_base_log = params.decomposition_base_log.saturating_add(1); params.validate().unwrap(); for rejection in [ validate_registered_bfv_parameters(&params).map(drop), registered_parameter_digest(&params).map(drop), registered_bfv_rns_modulus_chain(&params).map(drop), registered_rns_chain_digest(&params).map(drop), registered_bfv_key_switch_decomposition_chain(&params).map(drop), registered_key_switch_chain_digest(&params).map(drop), ] { rejection.assert_err("not registered"); } let dummy_ciphertext = test_ciphertext(Vec::new(), Vec::new()); let dummy_relinearization_key = test_relinearization_key(Vec::new()); let dummy_galois_key = test_galois_key(3, Vec::new()); let dummy_rotation_key = test_rotation_key(1, dummy_ciphertext.clone()); let dummy_bootstrap_key = bootstrap_key_with_rounds( "bootstrap-refresh-key", 1, &dummy_ciphertext, vec![dummy_ciphertext.clone()], ); let dummy_affine_circuit = test_affine_circuit(vec![vec![1]], vec![0]); let dummy_full_bootstrap_artifacts = test_empty_artifacts(); let dummy_sample_extraction_switch_key = ExtractionSwitchKey { sample_extraction: test_sample_extraction(0, 0, 0, 0), coefficient_entries: Vec::new(), }; let dummy_raw_sample = test_raw_sample(0, 0, Vec::new()); type BootstrapRoundOperation = fn( &BfvParameters, &BfvBootstrapKey, &BfvCiphertext, u16, ) -> Result<BfvCiphertext, BfvError>; let capacity_too_narrow_unregistered = test_params(2, 15, 5, 4); capacity_too_narrow_unregistered.validate().unwrap(); validate_bounded_encryption_capacity(&capacity_too_narrow_unregistered).unwrap_err(); for operation in [ add_ciphertexts_bounded_noise_registered_rns_exact, subtract_ciphertexts_bounded_noise_registered_rns_exact, ] { operation( &capacity_too_narrow_unregistered, &dummy_ciphertext, &dummy_ciphertext, ) .assert_err("not registered"); } for operation in [ rotate_ciphertext_slots_left_bounded_noise_registered_rns_exact, rotate_ciphertext_slots_left_bounded_noise_registered_rns_basis_extension_exact, ] { operation( &capacity_too_narrow_unregistered, &dummy_rotation_key, std::slice::from_ref(&dummy_ciphertext), ) .assert_err("not registered"); } bfv_rotate_slots_left_bounded_noise_registered_rns_basis_extension_output_bounds( &capacity_too_narrow_unregistered, &dummy_rotation_key, &[0], ) .assert_err("not registered"); for operation in [ bootstrap_ciphertext_bounded_noise_registered_rns_exact_rounds, bootstrap_ciphertext_bounded_noise_registered_rns_basis_extension_exact_rounds, ] { operation( &capacity_too_narrow_unregistered, &dummy_bootstrap_key, &dummy_ciphertext, 1, ) .assert_err("not registered"); } bounded_full_bootstrap( &capacity_too_narrow_unregistered, &dummy_bootstrap_key, &dummy_ciphertext, ) .assert_err("FullBootstrapV1"); bounded_output_bound(&capacity_too_narrow_unregistered, &dummy_bootstrap_key, 0) .assert_err("FullBootstrapV1"); for operation in [ add_ciphertexts_registered_rns_exact, add_ciphertexts_bounded_noise_registered_rns_exact, subtract_ciphertexts_registered_rns_exact, subtract_ciphertexts_bounded_noise_registered_rns_exact, ] { operation(&params, &dummy_ciphertext, &dummy_ciphertext).assert_err("not registered"); } for operation in [ add_plain_scalar_registered_rns_exact, add_plain_scalar_bounded_noise_registered_rns_exact, multiply_plain_scalar_registered_rns_exact, multiply_plain_scalar_bounded_noise_registered_rns_exact, ] { operation(&params, &dummy_ciphertext, 1).assert_err("not registered"); } for operation in [ multiply_plaintext_polynomial_registered_rns_exact, multiply_plaintext_polynomial_bounded_noise_registered_rns_exact, ] { operation(&params, &dummy_ciphertext, &[1]).assert_err("not registered"); } for operation in [ evaluate_affine_circuit_registered_rns_exact, evaluate_affine_circuit_bounded_noise_registered_rns_exact, ] { operation( &params, &dummy_affine_circuit, std::slice::from_ref(&dummy_ciphertext), ) .assert_err("not registered"); } for operation in [ multiply_ciphertexts_registered_rns_exact, multiply_ciphertexts_bounded_noise_registered_rns_exact, multiply_ciphertexts_bounded_noise_registered_rns_basis_extension_exact, ] { operation( &params, &dummy_relinearization_key, &dummy_ciphertext, &dummy_ciphertext, ) .assert_err("not registered"); } for operation in [ apply_galois_automorphism_ciphertext_registered_rns_exact, apply_galois_automorphism_ciphertext_bounded_noise_registered_rns_exact, apply_galois_automorphism_ciphertext_bounded_noise_registered_rns_basis_extension_exact, ] { operation(&params, &dummy_galois_key, &dummy_ciphertext).assert_err("not registered"); } for operation in [ rotate_packed_ciphertext_slots_left_with_galois_keys_registered_rns_exact, rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_registered_rns_exact, rotate_packed_ciphertext_slots_left_with_galois_keys_bounded_noise_registered_rns_basis_extension_exact, ] { operation( &params, std::slice::from_ref(&dummy_galois_key), &dummy_ciphertext, 1, ) .assert_err("not registered"); } for operation in [ rotate_ciphertext_slots_left_registered_rns_exact, rotate_ciphertext_slots_left_bounded_noise_registered_rns_exact, rotate_ciphertext_slots_left_bounded_noise_registered_rns_basis_extension_exact, ] { operation( &params, &dummy_rotation_key, std::slice::from_ref(&dummy_ciphertext), ) .assert_err("not registered"); } bfv_rotate_slots_left_bounded_noise_registered_rns_basis_extension_output_bounds( &params, &dummy_rotation_key, &[0], ) .assert_err("not registered"); bootstrap_ciphertext_registered_rns_exact(&params, &dummy_bootstrap_key, &dummy_ciphertext) .assert_err("not registered"); let exact_round_operations: [(BootstrapRoundOperation, u16); 2] = [ (bootstrap_ciphertext_registered_rns_exact_round, 0), (bootstrap_ciphertext_registered_rns_exact_rounds, 1), ]; for (operation, round) in exact_round_operations { operation(&params, &dummy_bootstrap_key, &dummy_ciphertext, round) .assert_err("not registered"); } bootstrap_ciphertext_bounded_noise_registered_rns_exact( &params, &dummy_bootstrap_key, &dummy_ciphertext, ) .assert_err("not registered"); let bounded_round_operations: [(BootstrapRoundOperation, u16); 3] = [ ( bootstrap_ciphertext_bounded_noise_registered_rns_exact_round, 0, ), ( bootstrap_ciphertext_bounded_noise_registered_rns_exact_rounds, 1, ), ( bootstrap_ciphertext_bounded_noise_registered_rns_basis_extension_exact_rounds, 1, ), ]; for (operation, round) in bounded_round_operations { operation(&params, &dummy_bootstrap_key, &dummy_ciphertext, round) .assert_err("not registered"); } apply_sample_extract_switch_key_registered_rns_exact( &params, &dummy_sample_extraction_switch_key, &dummy_raw_sample, ) .assert_err("not registered"); apply_sample_extract_bounded_switch_key_registered_rns_exact( &params, &dummy_sample_extraction_switch_key, &dummy_raw_sample, ) .assert_err("source_slot_count 0 does not match polynomial_degree 64"); apply_execution_prefix_trace_registered_rns_exact( &params, &dummy_bootstrap_key, &dummy_full_bootstrap_artifacts, std::slice::from_ref(&dummy_galois_key), &dummy_ciphertext, ) .assert_err("not registered"); bounded_execution_prefix_trace( &params, &dummy_bootstrap_key, &dummy_full_bootstrap_artifacts, std::slice::from_ref(&dummy_galois_key), &dummy_ciphertext, ) .assert_err("FullBootstrapV1"); full_bootstrap_ciphertext_with_artifacts_registered_rns_exact_v1( &params, &dummy_bootstrap_key, &dummy_full_bootstrap_artifacts, std::slice::from_ref(&dummy_galois_key), &dummy_ciphertext, ) .assert_err("not registered"); full_bootstrap_ciphertext_with_artifacts_bounded_noise_registered_rns_basis_extension_exact_v1( &params, &dummy_bootstrap_key, &dummy_full_bootstrap_artifacts, std::slice::from_ref(&dummy_galois_key), &dummy_ciphertext, ) .assert_err("FullBootstrapV1"); exact_full_bootstrap(&params, &dummy_bootstrap_key, &dummy_ciphertext) .assert_err("not registered"); bounded_full_bootstrap(&params, &dummy_bootstrap_key, &dummy_ciphertext) .assert_err("FullBootstrapV1"); bfv_full_bootstrap_output_residual_multiple_bound_v1(&params, &dummy_bootstrap_key, 0) .assert_err("not registered"); bounded_output_bound(&params, &dummy_bootstrap_key, 0).assert_err("FullBootstrapV1"); });
fn sample_identifier_parameters() -> BfvParameters {
    test_params(64, 1_u64 << 40, 256, 12)
}
