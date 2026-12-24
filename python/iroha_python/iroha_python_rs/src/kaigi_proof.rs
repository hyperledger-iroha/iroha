//! Private Kaigi proofs, media key IDs and usage vouchers for Python.
//!
//! A proof call takes one canonical `KaigiStatementV1` Norito frame, a voucher call
//! one `KaigiUsageVoucherBodyV1` or `KaigiUsageVoucherV1` frame. The logic lives in
//! [`iroha_core_zk::kaigi_client_v1`]. Secrets cross only as mutable byte arrays, so
//! their Python owner can clear them.

use iroha_core_zk::kaigi_client_v1::{
    KaigiClientErrorV1, derive_kaigi_outputs_bytes_v1, generate_kaigi_blinding_v1,
    kaigi_media_key_id_bytes_v1, kaigi_verifying_key_hashes_v1, kaigi_voucher_digest_bytes_v1,
    kaigi_voucher_key_bytes_v1, prove_kaigi_artifacts_bytes_v1, sign_kaigi_voucher_bytes_v1,
    verify_kaigi_artifacts_bytes_v1, verify_kaigi_voucher_bytes_v1,
};
use pyo3::{
    exceptions::PyRuntimeError,
    prelude::*,
    types::{PyByteArray, PyBytes},
};
use zeroize::Zeroizing;

pyo3::create_exception!(
    _crypto,
    KaigiProofNativeError,
    PyRuntimeError,
    "Kaigi refusal carrying a stable code and its text."
);

#[allow(clippy::needless_pass_by_value)] // Error adapters consume the failure at `map_err`.
fn refused(error: KaigiClientErrorV1) -> PyErr {
    KaigiProofNativeError::new_err((error.code() as i32, error.to_string()))
}

fn secret(bytes: &Bound<'_, PyByteArray>) -> Result<Zeroizing<Vec<u8>>, KaigiClientErrorV1> {
    if bytes.len() != 32 {
        return Err(KaigiClientErrorV1::Input(
            "a Kaigi secret must contain exactly 32 bytes",
        ));
    }
    Ok(Zeroizing::new(bytes.to_vec()))
}

/// Sample one canonical nonzero blinding into a mutable buffer its owner clears.
#[pyfunction]
#[pyo3(name = "generate_kaigi_blinding_v1")]
fn generate_blinding(py: Python<'_>) -> PyResult<Py<PyByteArray>> {
    let blinding = generate_kaigi_blinding_v1().map_err(refused)?;
    Ok(PyByteArray::new(py, blinding.as_slice()).unbind())
}

/// Return the authorization and usage verifying-key hashes of this build.
#[pyfunction]
#[pyo3(name = "kaigi_verifying_key_hashes_v1")]
fn verifying_key_hashes(py: Python<'_>) -> PyResult<(Py<PyBytes>, Py<PyBytes>)> {
    let [authorization, usage] = py.detach(kaigi_verifying_key_hashes_v1).map_err(refused)?;
    Ok((
        PyBytes::new(py, &authorization).unbind(),
        PyBytes::new(py, &usage).unbind(),
    ))
}

/// Derive the commitment, nullifier and pre-state digest of a statement.
#[pyfunction]
fn derive_kaigi_outputs_v1(
    py: Python<'_>,
    statement: &[u8],
    blinding: &Bound<'_, PyByteArray>,
) -> PyResult<Py<PyBytes>> {
    let mut blinding = secret(blinding).map_err(refused)?;
    let outputs = py
        .detach(|| derive_kaigi_outputs_bytes_v1(statement, &mut blinding))
        .map_err(refused)?;
    Ok(PyBytes::new(py, &outputs).unbind())
}

/// Prove and self-verify a statement. Returns its outputs and the proof envelope.
#[pyfunction]
fn prove_kaigi_artifacts_v1(
    py: Python<'_>,
    statement: &[u8],
    blinding: &Bound<'_, PyByteArray>,
) -> PyResult<Py<PyBytes>> {
    let mut blinding = secret(blinding).map_err(refused)?;
    let artifacts = py
        .detach(|| prove_kaigi_artifacts_bytes_v1(statement, &mut blinding))
        .map_err(refused)?;
    Ok(PyBytes::new(py, &artifacts).unbind())
}

/// Verify artifacts against their statement and a pinned verifying-key hash.
#[pyfunction]
fn verify_kaigi_artifacts_v1(
    py: Python<'_>,
    statement: &[u8],
    artifacts: &[u8],
    verifying_key_hash: &[u8],
) -> PyResult<()> {
    py.detach(|| verify_kaigi_artifacts_bytes_v1(statement, artifacts, verifying_key_hash))
        .map_err(refused)
}

/// Identify a media key by the hash of its canonical multihash text.
#[pyfunction]
#[pyo3(name = "kaigi_media_key_id_v1")]
fn media_key_id(py: Python<'_>, public_key: &str) -> PyResult<Py<PyBytes>> {
    let id = kaigi_media_key_id_bytes_v1(public_key.as_bytes()).map_err(refused)?;
    Ok(PyBytes::new(py, &id).unbind())
}

/// Return the public half of a voucher key.
#[pyfunction]
#[pyo3(name = "kaigi_voucher_public_key_v1")]
fn voucher_public_key(py: Python<'_>, seed: &Bound<'_, PyByteArray>) -> PyResult<Py<PyBytes>> {
    let mut seed = secret(seed).map_err(refused)?;
    let key = kaigi_voucher_key_bytes_v1(&mut seed).map_err(refused)?;
    Ok(PyBytes::new(py, &key).unbind())
}

/// Return the digest that a voucher body frame is signed over.
#[pyfunction]
#[pyo3(name = "kaigi_voucher_digest_v1")]
fn voucher_digest(py: Python<'_>, body: &[u8]) -> PyResult<Py<PyBytes>> {
    let digest = kaigi_voucher_digest_bytes_v1(body).map_err(refused)?;
    Ok(PyBytes::new(py, &digest).unbind())
}

/// Sign a voucher body frame and return the canonical voucher frame.
#[pyfunction]
#[pyo3(name = "sign_kaigi_voucher_v1")]
fn sign_voucher(
    py: Python<'_>,
    body: &[u8],
    seed: &Bound<'_, PyByteArray>,
) -> PyResult<Py<PyBytes>> {
    let mut seed = secret(seed).map_err(refused)?;
    let voucher = sign_kaigi_voucher_bytes_v1(body, &mut seed).map_err(refused)?;
    Ok(PyBytes::new(py, &voucher).unbind())
}

/// Verify a voucher frame under the voucher key of a deposit.
#[pyfunction]
#[pyo3(name = "verify_kaigi_voucher_v1")]
fn verify_voucher(voucher: &[u8], voucher_key: &[u8]) -> PyResult<()> {
    verify_kaigi_voucher_bytes_v1(voucher, voucher_key).map_err(refused)
}

pub(super) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add(
        "KaigiProofNativeError",
        module.py().get_type::<KaigiProofNativeError>(),
    )?;
    module.add_function(wrap_pyfunction!(generate_blinding, module)?)?;
    module.add_function(wrap_pyfunction!(verifying_key_hashes, module)?)?;
    module.add_function(wrap_pyfunction!(derive_kaigi_outputs_v1, module)?)?;
    module.add_function(wrap_pyfunction!(prove_kaigi_artifacts_v1, module)?)?;
    module.add_function(wrap_pyfunction!(verify_kaigi_artifacts_v1, module)?)?;
    module.add_function(wrap_pyfunction!(media_key_id, module)?)?;
    module.add_function(wrap_pyfunction!(voucher_public_key, module)?)?;
    module.add_function(wrap_pyfunction!(voucher_digest, module)?)?;
    module.add_function(wrap_pyfunction!(sign_voucher, module)?)?;
    module.add_function(wrap_pyfunction!(verify_voucher, module)?)
}
