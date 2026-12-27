//! Public, reproducible SoraCloud test vectors. Every validator can open them.
//! These keys are independent of the RAM-LFE program resolver and signing keys.

use super::{
    BfvBootstrapKey, BfvFullBootstrapCircuitArtifactBundleV1,
    BfvFullBootstrapExecutionProofBoundModeV1 as BoundMode, BfvFullBootstrapReleaseAuditPackageV1,
    BfvGaloisKey, BfvParameters,
};
use super::{
    BfvCiphertext, BfvError, BfvPublicKey, BfvRelinearizationKey, BfvSecretKey, encrypt_from_seed,
    keygen_from_seed, ram_lfe_bfv_parameters_v1,
};
use crate::Hash;
use crate::PublicKey;

/// Return the public Taira fixture key, including its publicly known opening.
/// Use only for synthetic data. Key possession confers no authority.
///
/// # Errors
/// Returns an error if the registered exact profile cannot produce its key material.
pub fn taira_public_test_keypair_v1()
-> Result<(BfvSecretKey, BfvPublicKey, BfvRelinearizationKey), BfvError> {
    keygen_from_seed(
        &ram_lfe_bfv_parameters_v1(),
        b"iroha:taira:soracloud:bfv:v1",
    )
}

/// Build a reproducible Taira input under the public fixture key.
/// The plaintext and encryption coins are public and provide no confidentiality.
///
/// # Errors
/// Rejects out-of-range coefficients, oversized polynomials or invalid fixture keys.
pub fn taira_public_test_ciphertext_v1(plaintext: &[u64]) -> Result<BfvCiphertext, BfvError> {
    let params = ram_lfe_bfv_parameters_v1();
    super::validate_plaintext(&params, plaintext)?;
    let (_, public, _) = taira_public_test_keypair_v1()?;
    let bytes: Vec<_> = plaintext.iter().flat_map(|c| c.to_le_bytes()).collect();
    let seed = Hash::new_from_chunks(&[b"iroha:taira:soracloud:bfv:input:v1", &bytes]);
    encrypt_from_seed(&params, &public, plaintext, seed.as_ref())
}

/// Public transcript seed for the one-round Taira encrypted-zero refresh.
pub const TAIRA_PUBLIC_TEST_REFRESH_SEED_V1: &[u8] = b"iroha:taira:soracloud:bfv:refresh:v1";

/// Generate the one-round encrypted-zero refresh under the public fixture key.
///
/// # Errors
/// Rejects invalid parameters, key material or transcript data.
pub fn taira_public_test_refresh_key_v1() -> Result<BfvBootstrapKey, BfvError> {
    let (_, public, _) = taira_public_test_keypair_v1()?;
    super::bootstrap_key_with_max_refresh_rounds_from_seed(
        &ram_lfe_bfv_parameters_v1(),
        &public,
        "taira.public.refresh.v1",
        1,
        TAIRA_PUBLIC_TEST_REFRESH_SEED_V1,
    )
}

/// Pinned audit evidence for a public Taira full-bootstrap test. Each operation
/// checks chain identity, material, artifacts, reviewer and package digest again.
#[derive(Clone, Copy, Debug)]
pub struct TairaBfvFullBootstrapAuditV1<'a> {
    /// Chain identity from the transaction's ledger.
    pub chain_id: &'a str,
    /// Governed review package.
    pub package: &'a BfvFullBootstrapReleaseAuditPackageV1,
    /// Digest pinned by the policy.
    pub expected_package_digest: Hash,
    /// Trusted reviewer identifier.
    pub trusted_reviewer_id: &'a str,
    /// Trusted reviewer signing key.
    pub trusted_reviewer_public_key: &'a PublicKey,
}

impl TairaBfvFullBootstrapAuditV1<'_> {
    /// Validate the evidence for this exact bootstrap operation.
    ///
    /// # Errors
    /// Refuses other chains, invalid artifacts or incomplete audit evidence.
    pub fn validate(
        &self,
        params: &BfvParameters,
        key: &BfvBootstrapKey,
        artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
    ) -> Result<(), BfvError> {
        if self.chain_id != iroha_primitives::chain_id::TAIRA_CHAIN_ID {
            return Err(BfvError::InvalidParameters(
                "public BFV bootstrap tests require Taira".into(),
            ));
        }
        let material = super::validate_bfv_full_bootstrap_execution_artifact_bundle_preflight_v1(
            params, key, artifacts,
        )?;
        super::validate_bfv_full_bootstrap_release_audit_integrity_v1(
            params,
            material,
            artifacts,
            self.package,
            self.expected_package_digest,
            self.trusted_reviewer_id,
            self.trusted_reviewer_public_key,
        )
    }

    /// Bootstrap one public test input under the audited material.
    ///
    /// # Errors
    /// Rejects failed preflight, invalid keys, ciphertexts or arithmetic.
    pub fn evaluate(
        &self,
        params: &BfvParameters,
        key: &BfvBootstrapKey,
        artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
        galois_keys: &[BfvGaloisKey],
        mode: BoundMode,
        input: &BfvCiphertext,
    ) -> Result<BfvCiphertext, BfvError> {
        self.validate(params, key, artifacts)?;
        match mode {
            BoundMode::ExactResidualMultiple => super::full_bootstrap_ciphertext_with_artifacts_registered_rns_exact_v1(
                params, key, artifacts, galois_keys, input,
            ),
            BoundMode::BoundedNoise => super::full_bootstrap_ciphertext_with_artifacts_bounded_noise_registered_rns_basis_extension_exact_v1(
                params, key, artifacts, galois_keys, input,
            ),
        }
    }

    /// Propagate the bound using the same audited material as evaluation.
    ///
    /// # Errors
    /// Rejects failed preflight or any bound that exceeds the arithmetic budget.
    pub fn output_bound(
        &self,
        params: &BfvParameters,
        key: &BfvBootstrapKey,
        artifacts: &BfvFullBootstrapCircuitArtifactBundleV1,
        galois_keys: &[BfvGaloisKey],
        mode: BoundMode,
        input: u128,
    ) -> Result<u128, BfvError> {
        self.validate(params, key, artifacts)?;
        match mode {
            BoundMode::ExactResidualMultiple => {
                super::bfv_full_bootstrap_with_artifacts_output_residual_multiple_bound_v1(
                    params,
                    key,
                    artifacts,
                    galois_keys,
                    input,
                )
            }
            BoundMode::BoundedNoise => {
                super::bfv_full_bootstrap_with_artifacts_bounded_noise_output_bound_v1(
                    params,
                    key,
                    artifacts,
                    galois_keys,
                    input,
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taira_fhe_public_openings_are_reproducible() {
        let params = ram_lfe_bfv_parameters_v1();
        let (secret, public, _) = taira_public_test_keypair_v1().unwrap();
        assert_eq!(public, taira_public_test_keypair_v1().unwrap().1);
        let refresh = taira_public_test_refresh_key_v1().unwrap();
        super::super::validate_bootstrap_key_zero_refreshes(&params, &secret, &refresh).unwrap();
        super::super::validate_bootstrap_key_zero_refresh_transcript(
            &params,
            &public,
            &refresh,
            TAIRA_PUBLIC_TEST_REFRESH_SEED_V1,
        )
        .unwrap();
        let ciphertext = taira_public_test_ciphertext_v1(&[17, 23]).unwrap();
        assert_eq!(
            ciphertext,
            taira_public_test_ciphertext_v1(&[17, 23]).unwrap()
        );
        let opened = super::super::decrypt(&params, &secret, &ciphertext).unwrap();
        assert_eq!(&opened[..2], &[17, 23]);
        assert!(opened[2..].iter().all(|&value| value == 0));
        assert!(taira_public_test_ciphertext_v1(&[params.plaintext_modulus]).is_err());
    }
}
