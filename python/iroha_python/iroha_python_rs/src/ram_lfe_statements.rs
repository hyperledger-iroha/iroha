//! Compare canonical RAM-LFE V1 statements to a caller's independently selected request.
//! The returned digests identify public statements. They confer no proof or ledger authority.

use iroha_crypto::RamLfePolicyV1;
use iroha_data_model::ram_lfe::{
    RamLfeExecutionContextV1, RamLfeOpeningV1, RamLfeReceiptV1, RamLfeRequestV1,
};
use pyo3::{
    exceptions::{PyTypeError, PyValueError},
    prelude::*,
    types::{PyBytes, PyInt},
};

use super::{ChainDiscriminantGuard, exact_chain_discriminant, parse_selected_account_id};

fn exact_u64(value: &Bound<'_, PyAny>) -> PyResult<u64> {
    if !value.is_exact_instance_of::<PyInt>() {
        return Err(PyTypeError::new_err(
            "timestamps and byte limits must be exact integers",
        ));
    }
    value.extract::<u64>()
}

/// Return the receipt and opening commitments for matching V1 public statements.
///
/// The policy and context must come from trusted sources. Success alone cannot
/// authorize a claim, prove encrypted execution or establish replay freshness.
#[pyfunction]
#[pyo3(name = "ram_lfe_statement_commitments_v1", signature = (*, policy_frame, context_frame, receipt_frame, opening_frame, beneficiary, requester, associated_data, input_ciphertext, expires_at_ms, now_ms, chain_discriminant, max_payload_bytes))]
#[allow(clippy::too_many_arguments)]
pub(super) fn commitments(
    py: Python<'_>,
    policy_frame: &[u8],
    context_frame: &[u8],
    receipt_frame: &[u8],
    opening_frame: &[u8],
    beneficiary: &str,
    requester: &str,
    associated_data: &[u8],
    input_ciphertext: &[u8],
    #[pyo3(from_py_with = exact_u64)] expires_at_ms: u64,
    #[pyo3(from_py_with = exact_u64)] now_ms: u64,
    #[pyo3(from_py_with = exact_chain_discriminant)] chain_discriminant: u16,
    #[pyo3(from_py_with = exact_u64)] max_payload_bytes: u64,
) -> PyResult<(Py<PyBytes>, Py<PyBytes>)> {
    // Bound the whole call before allocating a decoded object or computing any commitments.
    [
        policy_frame,
        context_frame,
        receipt_frame,
        opening_frame,
        beneficiary.as_bytes(),
        requester.as_bytes(),
        associated_data,
        input_ciphertext,
    ]
    .into_iter()
    .try_fold(max_payload_bytes, |remaining, bytes| {
        remaining
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| PyValueError::new_err("request and statements exceed max_payload_bytes"))
    })?;
    let _guard = ChainDiscriminantGuard::enter(chain_discriminant);
    let beneficiary = parse_selected_account_id(beneficiary, "beneficiary", chain_discriminant)?;
    let requester = parse_selected_account_id(requester, "requester", chain_discriminant)?;
    let decode_error = |error: norito::Error| PyValueError::new_err(error.to_string());
    let invalid = |error: iroha_crypto::RamLfeError| PyValueError::new_err(error.to_string());
    let policy: RamLfePolicyV1 = norito::decode_canonical(policy_frame).map_err(decode_error)?;
    let context: RamLfeExecutionContextV1 =
        norito::decode_canonical(context_frame).map_err(decode_error)?;
    let receipt: RamLfeReceiptV1 = norito::decode_canonical(receipt_frame).map_err(decode_error)?;
    let opening: RamLfeOpeningV1 = norito::decode_canonical(opening_frame).map_err(decode_error)?;
    let expected = RamLfeRequestV1::from_ciphertext(
        context,
        beneficiary,
        associated_data,
        input_ciphertext,
        expires_at_ms,
    )
    .map_err(invalid)?;
    receipt
        .verify_request(&policy, &expected, now_ms)
        .map_err(invalid)?;
    opening
        .verify_request(&policy, &receipt, &requester)
        .map_err(invalid)?;
    let receipt_hash = receipt.commitment().map_err(invalid)?;
    let opening_hash = opening.commitment().map_err(invalid)?;
    Ok((
        PyBytes::new(py, receipt_hash.as_hash()).unbind(),
        PyBytes::new(py, opening_hash.as_hash()).unbind(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{
        Algorithm, Hash, HashOf, HiddenRamFheInstruction as Op, HiddenRamFheProgram, KeyPair,
        RamLfeClassV1, RamLfeEncryptionKeyCommitmentV1, RamLfeEvaluationKeyCommitmentV1,
        RamLfeFunctionIdentityV1, RamLfeInitialMemoryV1, RamLfeInitializedMemoryCommitmentV1,
        RamLfeOpeningKeyCommitmentV1, RamLfeOrderedOutputV1, RamLfeOutputBlindingV1,
        RamLfeOutputCiphertextCommitmentV1, RamLfeOutputCommitmentV1, RamLfePrfKeyCommitmentV1,
        RamLfeProfileIdV1, RamLfeProgramKeyV1, RamLfeQueryLimitV1, RamLfeRelationIdV1,
    };
    use iroha_data_model::{
        NetworkId,
        account::AccountId,
        block::BlockHeader,
        ram_lfe::{RamLfeReplayDomainV1, RamLfeReplayV1},
    };
    use norito::encode_canonical;
    use pyo3::types::PyDict;

    fn account(seed: u8) -> AccountId {
        let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap();
        AccountId::new(key.public_key().clone())
    }

    // The fixture exercises public commitments only. No proof is involved.
    fn statements() -> (
        RamLfePolicyV1,
        RamLfeRequestV1,
        RamLfeReceiptV1,
        RamLfeOpeningV1,
    ) {
        let mut program = HiddenRamFheProgram::builder().unwrap();
        for op in [Op::LoadInput(0, 1), Op::MulPlain(0, 0, 5), Op::Output(0)] {
            program.push(op).unwrap();
        }
        let key = RamLfeProgramKeyV1::from_bytes([7; 32]).unwrap();
        let policy = RamLfePolicyV1 {
            function: RamLfeFunctionIdentityV1::commit(
                RamLfeClassV1::Affine,
                &key,
                &program.finish().unwrap(),
                RamLfeQueryLimitV1::new(1000, 3).unwrap(),
            )
            .unwrap(),
            profile: RamLfeProfileIdV1::from_descriptor(b"profile").unwrap(),
            encryption_key: RamLfeEncryptionKeyCommitmentV1::commit(b"encryption").unwrap(),
            evaluation_key: RamLfeEvaluationKeyCommitmentV1::commit(b"evaluation").unwrap(),
            opening_key: RamLfeOpeningKeyCommitmentV1::commit(b"opening").unwrap(),
            prf_key: RamLfePrfKeyCommitmentV1::commit(b"prf").unwrap(),
            relation: RamLfeRelationIdV1::from_descriptor(b"relation").unwrap(),
        };
        let context = RamLfeExecutionContextV1 {
            network: NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
                Hash::new(b"genesis"),
            )),
            program_id: "example".parse().unwrap(),
            replay: RamLfeReplayV1 {
                domain: RamLfeReplayDomainV1::Execution,
                nonce: [0x5a; 32],
            },
        };
        let request =
            RamLfeRequestV1::from_ciphertext(context, account(1), b"request", b"input", 110_000)
                .unwrap();
        let receipt = RamLfeReceiptV1 {
            policy: policy.commitment().unwrap(),
            network: request.context.network,
            program_id: request.context.program_id.clone(),
            beneficiary: request.beneficiary.clone(),
            associated_data: request.associated_data,
            initialized_memory: RamLfeInitializedMemoryCommitmentV1::commit(
                &key,
                policy.function.id().unwrap(),
                request.associated_data,
                request.context.id().unwrap(),
                &RamLfeInitialMemoryV1::from_lanes(&[9; 32]).unwrap(),
            )
            .unwrap(),
            input_ciphertext: request.input_ciphertext,
            output_ciphertext: RamLfeOutputCiphertextCommitmentV1::commit(b"output").unwrap(),
            expires_at_ms: request.expires_at_ms,
            replay: request.context.replay,
        };
        let output = RamLfeOutputCommitmentV1::commit(
            &RamLfeOrderedOutputV1::from_scalars(&[1, 2, 256]).unwrap(),
            &RamLfeOutputBlindingV1::from_bytes([3; 32]).unwrap(),
        )
        .unwrap();
        let opening = RamLfeOpeningV1::new(&policy, &receipt, output).unwrap();
        (policy, request, receipt, opening)
    }

    #[test]
    fn python_returns_only_matching_statement_digests() {
        Python::initialize();
        Python::attach(|py| {
            let call = pyo3::wrap_pyfunction!(commitments, py).unwrap();
            let (mut policy, mut request, mut receipt, mut opening) = statements();
            let args = PyDict::new(py);
            let who = request.beneficiary.to_i105_for_discriminant(753).unwrap();
            let fields = [
                ("policy_frame", encode_canonical(&policy).unwrap()),
                ("context_frame", encode_canonical(&request.context).unwrap()),
                ("receipt_frame", encode_canonical(&receipt).unwrap()),
                ("opening_frame", encode_canonical(&opening).unwrap()),
                ("associated_data", b"request".to_vec()),
                ("input_ciphertext", b"input".to_vec()),
            ];
            let mut budget = 2 * who.len();
            for (name, bytes) in &fields {
                budget += bytes.len();
                args.set_item(*name, PyBytes::new(py, bytes)).unwrap();
            }
            args.set_item("beneficiary", &who).unwrap();
            args.set_item("requester", &who).unwrap();
            args.set_item("expires_at_ms", request.expires_at_ms)
                .unwrap();
            args.set_item("now_ms", 100_000).unwrap();
            args.set_item("chain_discriminant", 753).unwrap();
            args.set_item("max_payload_bytes", budget).unwrap();
            let result = call.call((), Some(&args)).unwrap();
            let (r, o): (Vec<u8>, Vec<u8>) = result.extract().unwrap();
            assert_eq!(r.as_slice(), receipt.commitment().unwrap().as_hash());
            assert_eq!(o.as_slice(), opening.commitment().unwrap().as_hash());

            macro_rules! rejects {
                ($name:expr, $value:expr) => {{
                    let changed = args.copy().unwrap();
                    changed.set_item($name, $value).unwrap();
                    assert!(call.call((), Some(&changed)).is_err(), "accepted {}", $name);
                }};
            }
            rejects!("max_payload_bytes", budget - 1);
            args.set_item("max_payload_bytes", budget * 2).unwrap();
            for (name, mut bytes) in fields {
                bytes.push(0);
                rejects!(name, PyBytes::new(py, &bytes));
            }
            rejects!("max_payload_bytes", true);
            rejects!("now_ms", false);
            rejects!("now_ms", request.expires_at_ms);
            rejects!("expires_at_ms", request.expires_at_ms + 1);
            rejects!("chain_discriminant", 369);
            for name in ["requester", "beneficiary"] {
                rejects!(name, account(2).to_i105_for_discriminant(753).unwrap());
            }
            let rejects_frame = |name: &str, bytes: Vec<u8>| {
                rejects!(name, PyBytes::new(py, &bytes));
            };
            rejects_frame("receipt_frame", encode_canonical(&opening).unwrap());
            policy.prf_key = RamLfePrfKeyCommitmentV1::commit(b"other").unwrap();
            rejects_frame("policy_frame", encode_canonical(&policy).unwrap());
            request.context.replay.nonce[0] ^= 1;
            rejects_frame("context_frame", encode_canonical(&request.context).unwrap());
            receipt.output_ciphertext =
                RamLfeOutputCiphertextCommitmentV1::commit(b"other").unwrap();
            rejects_frame("receipt_frame", encode_canonical(&receipt).unwrap());
            opening.prf_key = policy.prf_key;
            rejects_frame("opening_frame", encode_canonical(&opening).unwrap());
        });
    }
}
