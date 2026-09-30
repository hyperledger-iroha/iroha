//! Immutable inventory custody for a terminal predecessor, never executable input.
//!
//! A successor authenticates the original inventory bytes and their signed topology.
//! It must not interpret the predecessor's completed beacon protocol with its own
//! executor. The opaque payload remains covered by the exact inventory digest; no
//! field is translated, regenerated, or admitted to the current execution path.

#[cfg(any(target_os = "linux", test))]
use super::*;

#[cfg(any(target_os = "linux", test))]
/// A closed evidence projection, never an executable inventory or serialized authority.
#[derive(Clone, Debug, JsonDeserialize)]
#[norito(deny_unknown_fields, no_fast_from_json)]
pub(super) struct TerminalInventory {
    pub(super) schema: String,
    pub(super) qualification_scope: QualificationScopeV1,
    pub(super) deployment_id: String,
    pub(super) chain_id: String,
    pub(super) chain_discriminant: u16,
    pub(super) previous_genesis_hash: String,
    pub(super) next_genesis_hash: String,
    pub(super) authorization_nonce: String,
    pub(super) revision: RevisionV1,
    pub(super) validators: Vec<ValidatorV1>,
    pub(super) validator_clients: Vec<ValidatorClientV1>,
    pub(super) operator_public_key: String,
    pub(super) edge: EdgeV1,
    #[norito(required)]
    pub(super) inrou_canary: Option<InrouCanaryV1>,
    pub(super) canary_onboarding_request: AccountOnboardingPlanRequestV1,
    pub(super) faucet_policy: FaucetPolicyV1,
    pub(super) fee_intent: FeeIntentV1,
    pub(super) cleanup: CleanupV1,
    pub(super) timeouts: TimeoutsV1,
    pub(super) artifact_closure_sha256: String,
    pub(super) runtime_client_config_sha256: String,
    pub(super) onboarding_token_sha256: String,
    pub(super) validator_client_configs_sha256: String,
    #[norito(required)]
    pub(super) inrou_stage_tree_sha256: Option<String>,
    /// Opaque completed execution evidence, optional because it is never admitted to execution.
    #[norito(rename = "beacon_bootstrap")]
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "completed execution evidence is authenticated only through original inventory bytes"
        )
    )]
    completed_beacon_payload: Option<Value>,
}

#[cfg(any(target_os = "linux", test))]
impl InventoryCustody for TerminalInventory {
    fn custody(&self) -> InventoryCustodyRef<'_> {
        InventoryCustodyRef {
            schema: &self.schema,
            qualification_scope: self.qualification_scope,
            deployment_id: &self.deployment_id,
            chain_id: &self.chain_id,
            chain_discriminant: self.chain_discriminant,
            previous_genesis_hash: &self.previous_genesis_hash,
            next_genesis_hash: &self.next_genesis_hash,
            authorization_nonce: &self.authorization_nonce,
            revision: &self.revision,
            validators: &self.validators,
            validator_clients: &self.validator_clients,
            operator_public_key: &self.operator_public_key,
            edge: &self.edge,
            inrou_canary: &self.inrou_canary,
            canary_onboarding_request: &self.canary_onboarding_request,
            faucet_policy: &self.faucet_policy,
            fee_intent: &self.fee_intent,
            cleanup: &self.cleanup,
            timeouts: &self.timeouts,
            artifact_closure_sha256: &self.artifact_closure_sha256,
            runtime_client_config_sha256: &self.runtime_client_config_sha256,
            onboarding_token_sha256: &self.onboarding_token_sha256,
            validator_client_configs_sha256: &self.validator_client_configs_sha256,
            inrou_stage_tree_sha256: &self.inrou_stage_tree_sha256,
        }
    }
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn decode(
    bytes: &[u8],
    label: &str,
) -> Result<(TerminalInventory, ChainDiscriminantGuard)> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_JSON_BYTES {
        return Err(eyre!(
            "{label} is empty or exceeds the inventory custody bound"
        ));
    }
    let guard = ChainDiscriminantGuard::enter(CHAIN_DISCRIMINANT);
    let inventory: TerminalInventory = json::from_slice(bytes)
        .map_err(|_| eyre!("{label} is not exact inventory custody JSON"))?;
    validate_inventory_custody_with_revision(&inventory, |revision| {
        validate_revision_source_fields(revision)?;
        validate_revision_build_fields(revision)
    })?;
    Ok((inventory, guard))
}

/// Authenticate the original historical bytes, not a re-encoded projection.
/// Its finite signed lease was admitted by its executor. A successor does not
/// recalculate that lease using a different execution plan or authorize a replay.
#[cfg(any(target_os = "linux", test))]
pub(super) fn verify_authorization(
    inventory: &TerminalInventory,
    inventory_sha256: &str,
    envelope: &AuthorizationEnvelopeV1,
    trusted: &TrustedKeyV1,
) -> Result<()> {
    verify_authorization_claims(inventory, inventory_sha256, envelope, trusted)?;
    verify_authorization_signature(envelope, trusted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{KeyPair, Signature};

    fn opaque_inventory_bytes() -> Vec<u8> {
        let inventory = sample_inventory_fixture();
        let mut value: Value =
            json::from_slice(&canonical_inventory_bytes(&inventory).unwrap()).unwrap();
        value.as_object_mut().unwrap().insert(
            "beacon_bootstrap".into(),
            norito::json!({"uninterpreted_execution": {"round": 17}}),
        );
        json::to_vec(&value).unwrap()
    }

    fn sign(
        inventory: &TerminalInventory,
        bytes: &[u8],
    ) -> (AuthorizationEnvelopeV1, TrustedKeyV1) {
        let key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519).unwrap();
        let issued = 990_000;
        let claims = AuthorizationClaimsV1 {
            action: "reset_and_deploy".into(),
            qualification_scope: inventory.qualification_scope,
            deployment_id: inventory.deployment_id.clone(),
            inventory_sha256: sha256_hex(bytes),
            artifact_closure_sha256: inventory.artifact_closure_sha256.clone(),
            runtime_client_config_sha256: inventory.runtime_client_config_sha256.clone(),
            onboarding_token_sha256: inventory.onboarding_token_sha256.clone(),
            validator_client_configs_sha256: inventory.validator_client_configs_sha256.clone(),
            inrou_stage_tree_sha256: inventory.inrou_stage_tree_sha256.clone(),
            faucet_policy: inventory.faucet_policy.clone(),
            fee_intent: inventory.fee_intent.clone(),
            authorization_nonce: inventory.authorization_nonce.clone(),
            issued_at_unix_ms: issued,
            not_before_unix_ms: issued,
            expires_at_unix_ms: issued + MAX_AUTHORIZATION_LIFETIME_MS,
            // Historical custody does not imply the current executor's action count.
            execution_expires_at_unix_ms: issued + 2 * MAX_AUTHORIZATION_LIFETIME_MS,
        };
        let signature =
            Signature::try_new(key.private_key(), &authorization_message(&claims).unwrap())
                .unwrap();
        (
            AuthorizationEnvelopeV1 {
                schema: AUTHORIZATION_SCHEMA_V1.into(),
                claims,
                signature_hex: hex::encode(signature.payload()),
            },
            TrustedKeyV1 {
                schema: TRUSTED_KEY_SCHEMA_V1.into(),
                algorithm: "ed25519".into(),
                public_key: key.public_key().to_string(),
            },
        )
    }

    #[test]
    fn terminal_custody_does_not_admit_an_opaque_execution_payload() {
        let bytes = opaque_inventory_bytes();
        let (inventory, _guard) = decode(&bytes, "terminal").unwrap();
        let intent = inputs::ResetTopologyIntentV1::from(&inventory);
        assert!(!intent.sumeragi_assert_fresh_key);
        assert!(inputs::validate_topology_intent(&intent).is_err());
        assert!(decode_inventory(&bytes, "candidate").is_err());
        let (authorization, trusted) = sign(&inventory, &bytes);
        verify_authorization(&inventory, &sha256_hex(&bytes), &authorization, &trusted).unwrap();
    }

    #[test]
    fn completed_beacon_payload_is_optional_opaque_raw_custody() {
        let original: Value = json::from_slice(&opaque_inventory_bytes()).unwrap();
        for payload in [
            None,
            Some(norito::json!({"completed_execution": {"round": 17}})),
        ] {
            let mut value = original.clone();
            value.as_object_mut().unwrap().remove("beacon_bootstrap");
            if let Some(payload) = &payload {
                value
                    .as_object_mut()
                    .unwrap()
                    .insert("beacon_bootstrap".into(), payload.clone());
            }
            let bytes = json::to_vec(&value).unwrap();
            let (retained, _guard) = decode(&bytes, "completed beacon evidence").unwrap();
            assert_eq!(retained.completed_beacon_payload, payload);
            let (authorization, trusted) = sign(&retained, &bytes);
            verify_authorization(&retained, &sha256_hex(&bytes), &authorization, &trusted).unwrap();
            assert!(decode_inventory(&bytes, "current inventory").is_err());
            value.as_object_mut().unwrap().insert(
                "beacon_bootstrap".into(),
                norito::json!({"completed_execution": {"round": 18}}),
            );
            let changed = json::to_vec(&value).unwrap();
            let (changed_inventory, _changed_guard) =
                decode(&changed, "changed beacon evidence").unwrap();
            assert!(
                verify_authorization(
                    &changed_inventory,
                    &sha256_hex(&changed),
                    &authorization,
                    &trusted,
                )
                .is_err()
            );
        }
        for field in [
            "qualification_scope",
            "revision",
            "validators",
            "inrou_canary",
            "inrou_stage_tree_sha256",
        ] {
            let mut missing = original.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(
                decode(&json::to_vec(&missing).unwrap(), field).is_err(),
                "{field}"
            );
        }
    }

    #[test]
    fn completed_core_inrou_metadata_is_signed_custody_only() {
        let mut current = sample_inventory_fixture();
        current.qualification_scope = QualificationScopeV1::CoreTestnet;
        assert!(current.inrou_canary.is_some());
        assert!(current.inrou_stage_tree_sha256.is_some());
        let bytes = canonical_inventory_bytes(&current).unwrap();
        let (retained, _guard) = decode(&bytes, "completed core inventory").unwrap();
        let (authorization, trusted) = sign(&retained, &bytes);
        verify_authorization(&retained, &sha256_hex(&bytes), &authorization, &trusted).unwrap();
        assert_eq!(
            retained.inrou_stage_tree_sha256,
            current.inrou_stage_tree_sha256
        );
        assert_eq!(
            retained.inrou_canary.as_ref().unwrap().stage_tree_sha256,
            current.inrou_canary.as_ref().unwrap().stage_tree_sha256
        );
        let intent = inputs::ResetTopologyIntentV1::from(&retained);
        assert_eq!(
            intent.qualification_scope,
            QualificationScopeV1::CoreTestnet
        );
        assert!(!intent.sumeragi_assert_fresh_key);
        for error in [
            validate_inventory_structure(&current).unwrap_err(),
            super::super::verify_authorization_at_signed_instant(
                &current,
                &sha256_hex(&bytes),
                &authorization,
                &trusted,
            )
            .unwrap_err(),
        ] {
            assert!(
                error
                    .to_string()
                    .contains("core_testnet requires null Inrou fields")
            );
        }
        for (field, replacement) in [
            ("qualification_scope", Value::from("full_inrou")),
            ("inrou_stage_tree_sha256", Value::from("b".repeat(64))),
        ] {
            let mut changed: Value = json::from_slice(&bytes).unwrap();
            changed
                .as_object_mut()
                .unwrap()
                .insert(field.into(), replacement);
            let changed = json::to_vec(&changed).unwrap();
            let (changed_inventory, _changed_guard) = decode(&changed, "changed custody").unwrap();
            assert!(
                verify_authorization(
                    &changed_inventory,
                    &sha256_hex(&changed),
                    &authorization,
                    &trusted,
                )
                .is_err()
            );
        }
        for field in ["inrou_stage_tree_sha256", "canary_stage_tree_sha256"] {
            let mut malformed: Value = json::from_slice(&bytes).unwrap();
            if field == "inrou_stage_tree_sha256" {
                malformed
                    .as_object_mut()
                    .unwrap()
                    .insert(field.into(), Value::from("invalid digest"));
            } else {
                malformed
                    .get_mut("inrou_canary")
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .insert("stage_tree_sha256".into(), Value::from("invalid digest"));
            }
            assert!(
                decode(&json::to_vec(&malformed).unwrap(), field).is_err(),
                "{field}"
            );
        }
        let mut changed_claims = authorization.clone();
        changed_claims.claims.inrou_stage_tree_sha256 = Some("b".repeat(64));
        assert!(
            verify_authorization(&retained, &sha256_hex(&bytes), &changed_claims, &trusted,)
                .is_err()
        );
        let mut wrong_signer = trusted.clone();
        wrong_signer.public_key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .to_string();
        assert!(
            verify_authorization(
                &retained,
                &sha256_hex(&bytes),
                &authorization,
                &wrong_signer,
            )
            .is_err()
        );
    }

    #[test]
    fn completed_sparse_artifact_metadata_is_signed_custody_only() {
        let mut current = sample_inventory_fixture();
        for validator in &mut current.validators {
            validator
                .artifacts
                .retain(|artifact| !matches!(artifact.role.as_str(), "kagami" | "validator_unit"));
        }
        current.artifact_closure_sha256 = artifact_closure_sha256(&current);
        let bytes = canonical_inventory_bytes(&current).unwrap();
        let (retained, _guard) = decode(&bytes, "completed sparse artifacts").unwrap();
        let (authorization, trusted) = sign(&retained, &bytes);
        verify_authorization(&retained, &sha256_hex(&bytes), &authorization, &trusted).unwrap();
        assert_eq!(
            retained.artifact_closure_sha256,
            current.artifact_closure_sha256
        );
        assert!(
            validate_inventory_structure(&current)
                .unwrap_err()
                .to_string()
                .contains("exact V1 role closure")
        );
        let mut omitted = current.clone();
        omitted.validators[0].artifacts.remove(0);
        assert!(
            decode(
                &canonical_inventory_bytes(&omitted).unwrap(),
                "omitted artifact"
            )
            .is_err()
        );
        for mutation in [
            "duplicate",
            "unknown",
            "source",
            "target",
            "mode",
            "size",
            "path",
        ] {
            let mut changed = current.clone();
            let artifacts = &mut changed.validators[0].artifacts;
            match mutation {
                "duplicate" => artifacts.push(artifacts[0].clone()),
                "unknown" => artifacts[0].role = "unknown-role".into(),
                "source" => artifacts[0].source_commit = "b".repeat(40),
                "target" => artifacts[0].target = "unknown-target".into(),
                "mode" => artifacts[0].mode = 0o777,
                "size" => artifacts[0].size = 0,
                "path" => artifacts[0].remote_path.push_str("/../substitution"),
                _ => unreachable!(),
            }
            changed.artifact_closure_sha256 = artifact_closure_sha256(&changed);
            assert!(
                decode(&canonical_inventory_bytes(&changed).unwrap(), mutation).is_err(),
                "{mutation}"
            );
        }
        let mut substituted = current.clone();
        substituted.validators[0].artifacts[0].sha256 = "b".repeat(64);
        substituted.artifact_closure_sha256 = artifact_closure_sha256(&substituted);
        let substituted = canonical_inventory_bytes(&substituted).unwrap();
        let (substituted_inventory, _substituted_guard) =
            decode(&substituted, "substituted artifact").unwrap();
        assert!(
            verify_authorization(
                &substituted_inventory,
                &sha256_hex(&substituted),
                &authorization,
                &trusted,
            )
            .is_err()
        );
    }

    #[test]
    fn terminal_custody_still_binds_exact_raw_bytes_claims_and_signer() {
        let bytes = opaque_inventory_bytes();
        let (inventory, _guard) = decode(&bytes, "terminal").unwrap();
        let (authorization, trusted) = sign(&inventory, &bytes);
        let mut reformatted = bytes.clone();
        reformatted.push(b'\n');
        assert!(
            verify_authorization(
                &inventory,
                &sha256_hex(&reformatted),
                &authorization,
                &trusted
            )
            .is_err()
        );
        let mut changed: Value = json::from_slice(&bytes).unwrap();
        changed
            .as_object_mut()
            .unwrap()
            .insert("beacon_bootstrap".into(), Value::Null);
        let changed = json::to_vec(&changed).unwrap();
        let (changed_inventory, _changed_guard) = decode(&changed, "terminal").unwrap();
        assert!(
            verify_authorization(
                &changed_inventory,
                &sha256_hex(&changed),
                &authorization,
                &trusted
            )
            .is_err()
        );
        let mut altered = inventory.clone();
        altered.authorization_nonce = "9".repeat(32);
        assert!(
            verify_authorization(&altered, &sha256_hex(&bytes), &authorization, &trusted).is_err()
        );
        let mut wrong_signer = trusted.clone();
        wrong_signer.public_key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .unwrap()
            .public_key()
            .to_string();
        assert!(
            verify_authorization(
                &inventory,
                &sha256_hex(&bytes),
                &authorization,
                &wrong_signer
            )
            .is_err()
        );
    }

    #[test]
    fn terminal_custody_rejects_wrong_chain_roles_artifacts_and_unknown_metadata() {
        let bytes = opaque_inventory_bytes();
        for (field, replacement) in [
            ("schema", Value::from("unknown-schema")),
            ("chain_id", Value::from("wrong-chain")),
            ("chain_discriminant", Value::from(753_u16)),
            ("authorization_nonce", Value::from("bad")),
            ("artifact_closure_sha256", Value::from("0".repeat(64))),
            ("validators", Value::Array(Vec::new())),
            ("unrecognized_metadata", Value::Null),
        ] {
            let mut value: Value = json::from_slice(&bytes).unwrap();
            value
                .as_object_mut()
                .unwrap()
                .insert(field.into(), replacement);
            assert!(
                decode(&json::to_vec(&value).unwrap(), "terminal").is_err(),
                "{field}"
            );
        }
    }
}
