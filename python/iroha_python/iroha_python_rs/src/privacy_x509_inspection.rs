//! Inspection of one signed X509 presentation action.
//!
//! Inspection authenticates the signed transaction, its original proof
//! occurrence and the public statement they bind. The SDK has no X509 prover or
//! verifier, so inspection never checks the proof itself and grants no execution
//! authority.
use crate::PyNetworkId;
use iroha_data_model::{
    isi::privacy::SubmitPrivacyZkX509CertificateV1,
    privacy::{IrohaZkX509StarkP256StatementV1, PrivacyConsensusLimitsV1, PrivacyStatementV1},
    transaction::{
        Executable, SignedTransaction,
        signed_attachments::{
            ActionAuthorityBindingV1, ActionInvocationBindingV1, ActionStatementDigestV1,
            OrderedIntentDigestV1,
        },
    },
};
use pyo3::{exceptions::PyValueError, prelude::*};

fn invalid(error: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(format!("invalid direct X509 transaction: {error}"))
}

/// Frozen Exact12 public statement bytes.
pub(crate) fn materialized_statement_wire(
    statement: &IrohaZkX509StarkP256StatementV1,
) -> PyResult<Vec<u8>> {
    norito::encode_canonical(&PrivacyStatementV1::IrohaZkX509StarkP256V1(
        statement.clone(),
    ))
    .map_err(invalid)
}

/// Authenticate only the sole direct current request/occurrence shape; no inline fallback.
pub(crate) fn inspect(
    signed: &SignedTransaction,
    expected: &PyNetworkId,
) -> PyResult<(
    IrohaZkX509StarkP256StatementV1,
    OrderedIntentDigestV1,
    ActionStatementDigestV1,
    usize,
)> {
    signed.verify_signature().map_err(invalid)?;
    let payload = signed.payload();
    if payload.network_id() != Some(&expected.inner) {
        return Err(invalid("signed transaction belongs to another network"));
    }
    payload.validate_signed_attachments_v1().map_err(invalid)?;
    let Executable::Instructions(instructions) = &payload.instructions else {
        return Err(invalid("one direct X509 instruction is required"));
    };
    let [instruction] = instructions.as_ref() else {
        return Err(invalid("one direct X509 instruction is required"));
    };
    let request = instruction
        .as_any()
        .downcast_ref::<SubmitPrivacyZkX509CertificateV1>()
        .ok_or_else(|| invalid("current proof-free X509 request is required"))?;
    let attachments = payload
        .attachments
        .as_ref()
        .ok_or_else(|| invalid("original occurrence is absent"))?;
    if attachments.actions().len() != 1
        || attachments.occurrences().len() != 1
        || request.proof_ref.action_index != 0
        || request.statement.context.action_index != 0
        || request.statement.wallet_account != payload.authority
        || request.statement.context.network_id != expected.inner
    {
        return Err(invalid(
            "X509 original network, authority, ordinal or occurrence count differs",
        ));
    }
    let action = &attachments.actions()[0];
    if action.authority != ActionAuthorityBindingV1::TransactionAuthority
        || action.invocation
            != (ActionInvocationBindingV1::Direct {
                instruction_index: 0,
            })
    {
        return Err(invalid("X509 original authority or invocation differs"));
    }
    let intent = payload.ordered_intent_digest_v1().map_err(invalid)?;
    let limits = PrivacyConsensusLimitsV1::taira_default();
    let statement = request
        .materialize_statement_v1(action, intent, &limits)
        .map_err(invalid)?;
    let proof = &attachments.occurrences()[0].bytes;
    if proof.is_empty() || proof.len() > limits.max_proof_bytes_per_action as usize {
        return Err(invalid("proof exceeds the committed bound"));
    }
    Ok((
        statement,
        intent,
        action.statement_digest_for_v1(intent).map_err(invalid)?,
        proof.len(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        isi::InstructionBox,
        privacy::{
            PrivacyExact12TypedFixtureRowV1, PrivacyRuntimeProtocolIdV1,
            privacy_exact12_fixture_bundle_v1,
        },
        transaction::{TransactionBuilder as ModelBuilder, TransactionPayload},
    };

    fn row() -> PrivacyExact12TypedFixtureRowV1 {
        privacy_exact12_fixture_bundle_v1()
            .expect("canonical model fixture")
            .rows
            .into_iter()
            .find(|row| row.protocol_id == PrivacyRuntimeProtocolIdV1::IrohaZkX509StarkP256V1)
            .expect("one X509 row")
    }

    fn payload() -> TransactionPayload {
        ModelBuilder::decode_payload(&row().unsigned_transaction_payload_norito)
            .expect("model payload")
            .payload()
            .clone()
    }

    fn sign(payload: TransactionPayload) -> SignedTransaction {
        // The data-model fixture owns this public deterministic test seed.
        let key = KeyPair::try_from_seed(vec![0xE7; 32], Algorithm::Ed25519).unwrap();
        ModelBuilder::from_payload(payload)
            .unwrap()
            .try_sign(key.private_key())
            .unwrap()
    }

    #[test]
    fn inspection_returns_the_statement_bound_by_the_original_occurrence() {
        let payload = payload();
        let network = PyNetworkId {
            inner: *payload.network_id().expect("network-bound payload"),
        };
        let proof_bytes = payload.attachments.as_ref().unwrap().occurrences()[0]
            .bytes
            .len();
        let signed = sign(payload);
        let (statement, intent, action_digest, inspected_proof_bytes) =
            inspect(&signed, &network).expect("inspect the model fixture");
        assert_eq!(
            materialized_statement_wire(&statement).unwrap(),
            row().statement_norito
        );
        assert_eq!(intent, signed.payload().ordered_intent_digest_v1().unwrap());
        assert_eq!(
            statement.context.transaction_intent_digest.as_bytes(),
            action_digest.as_bytes()
        );
        assert_eq!(inspected_proof_bytes, proof_bytes);
    }

    #[test]
    fn inspection_rejects_a_foreign_network_and_a_missing_request() {
        Python::initialize();
        let payload = payload();
        let network = PyNetworkId {
            inner: *payload.network_id().expect("network-bound payload"),
        };
        let foreign = PyNetworkId::from_exact_bytes(&[0xA7; 32]).unwrap();
        assert!(inspect(&sign(payload.clone()), &foreign).is_err());
        let mut empty = payload;
        empty.instructions = Executable::Instructions(Vec::<InstructionBox>::new().into());
        empty.attachments = None;
        assert!(inspect(&sign(empty), &network).is_err());
    }
}
