//! Python bindings for Connect key and exact-network session derivation.
use super::{
    PyNetworkId, fixed_array, parse_exact_i105_account_id, parse_permissions, parse_sign_in_proof,
    require_non_blank_unpadded,
};
use iroha_crypto::PublicKey;
use iroha_data_model::account::AccountId;
use iroha_torii_shared::connect::{Constraints, WalletSignatureV1};
use iroha_torii_shared::connect_sdk;
use pyo3::{
    Bound, Py, PyResult, Python,
    exceptions::{PyRuntimeError, PyValueError},
    types::{PyAny, PyBytes, PyModule, PyModuleMethods},
    wrap_pyfunction,
};
pub(super) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(generate_connect_keypair_py, module)?)?;
    module.add_function(wrap_pyfunction!(derive_connect_sid_py, module)?)?;
    module.add_function(wrap_pyfunction!(
        connect_public_key_from_private_py,
        module
    )?)?;
    module.add_function(wrap_pyfunction!(encapsulate_connect_keys_py, module)?)?;
    module.add_function(wrap_pyfunction!(decapsulate_connect_keys_py, module)?)?;
    module.add_function(wrap_pyfunction!(build_connect_approve_preimage_py, module)?)?;
    module.add_function(wrap_pyfunction!(connect_relay_auth_hash_py, module)?)?;
    module.add_function(wrap_pyfunction!(
        verify_connect_approval_signature_py,
        module
    )?)?;
    Ok(())
}
#[pyo3::pyfunction]
#[pyo3(name = "generate_connect_keypair")]
/// Generate an ML-KEM-768 keypair for Connect.
fn generate_connect_keypair_py(py: Python<'_>) -> PyResult<(Py<PyBytes>, Py<PyBytes>)> {
    let keys =
        connect_sdk::mlkem_keypair().map_err(|err| PyRuntimeError::new_err(err.to_string()))?;
    Ok((
        PyBytes::new(py, keys.secret_key()).unbind(),
        PyBytes::new(py, keys.public_key()).unbind(),
    ))
}
#[pyo3::pyfunction]
#[pyo3(name = "connect_public_key_from_private")]
/// Derive the public key corresponding to an ML-KEM-768 private key.
fn connect_public_key_from_private_py(py: Python<'_>, private_key: &[u8]) -> PyResult<Py<PyBytes>> {
    let public = connect_sdk::mlkem_public_key(private_key)
        .map_err(|err| PyValueError::new_err(err.to_string()))?;
    Ok(PyBytes::new(py, &public).unbind())
}
#[pyo3::pyfunction]
#[pyo3(name = "derive_connect_sid")]
/// Derive the exact-network Connect session identifier.
fn derive_connect_sid_py(
    py: Python<'_>,
    network_id: &PyNetworkId,
    app_public_key: &[u8],
    nonce: &[u8],
) -> PyResult<Py<PyBytes>> {
    let app_pk = fixed_array::<1184>(app_public_key, "app_public_key")?;
    connect_sdk::validate_app_public_key(&app_pk)
        .map_err(|err| PyValueError::new_err(err.to_string()))?;
    let nonce = fixed_array::<16>(nonce, "nonce")?;
    if app_pk.iter().all(|byte| *byte == 0) || nonce.iter().all(|byte| *byte == 0) {
        return Err(PyValueError::new_err(
            "Connect app_public_key and nonce must not be all zero",
        ));
    }
    let sid = connect_sdk::derive_session_id(network_id.as_inner(), &app_pk, &nonce);
    Ok(Py::from(PyBytes::new(py, &sid)))
}
#[pyo3::pyfunction]
#[pyo3(name = "encapsulate_connect_keys")]
/// Generate wallet ciphertext and both directional session keys.
fn encapsulate_connect_keys_py(
    py: Python<'_>,
    app_public_key: &[u8],
    sid: &[u8],
) -> PyResult<(Py<PyBytes>, Py<PyBytes>, Py<PyBytes>)> {
    let sid = fixed_array::<32>(sid, "sid")?;
    let (ct, app, wallet) = connect_sdk::mlkem_encapsulate_keys(app_public_key, &sid)
        .map_err(|err| PyValueError::new_err(err.to_string()))?;
    Ok((
        PyBytes::new(py, &ct).unbind(),
        PyBytes::new(py, &app).unbind(),
        PyBytes::new(py, &wallet).unbind(),
    ))
}
#[pyo3::pyfunction]
#[pyo3(name = "decapsulate_connect_keys")]
/// Recover directional session keys from the authenticated wallet ciphertext.
fn decapsulate_connect_keys_py(
    py: Python<'_>,
    private_key: &[u8],
    wallet_ciphertext: &[u8],
    sid: &[u8],
) -> PyResult<(Py<PyBytes>, Py<PyBytes>)> {
    let sid = fixed_array::<32>(sid, "sid")?;
    let (app, wallet) = connect_sdk::mlkem_decapsulate_keys(private_key, wallet_ciphertext, &sid)
        .map_err(|err| PyValueError::new_err(err.to_string()))?;
    Ok((
        PyBytes::new(py, &app).unbind(),
        PyBytes::new(py, &wallet).unbind(),
    ))
}
/// Decode the wallet's account key, one canonical Norito `PublicKey` frame, and
/// bind it to the single-key approval account before any preimage is built or
/// any signature is read (`specs/account_id_commitment.md` section 6.4).
pub(super) fn bound_connect_account_key(
    account: &AccountId,
    account_public_key: &[u8],
) -> PyResult<PublicKey> {
    let key = norito::decode_canonical::<PublicKey>(account_public_key).map_err(|_| {
        PyValueError::new_err("account_public_key must be one canonical Norito PublicKey frame")
    })?;
    account.bind_signer_key(&key).map_err(|err| {
        PyValueError::new_err(format!(
            "account_public_key does not control the Connect approval account: {err}"
        ))
    })?;
    Ok(key)
}
#[pyo3::pyfunction]
#[pyo3(name = "build_connect_approve_preimage")]
/// Build the canonical approval preimage for wallet signatures.
#[expect(
    clippy::too_many_arguments,
    reason = "PyO3 binding preserves the field-level Python approval API"
)]
fn build_connect_approve_preimage_py(
    py: Python<'_>,
    network_id: &PyNetworkId,
    sid: &[u8],
    app_public_key: &[u8],
    nonce: &[u8],
    wallet_ciphertext: &[u8],
    account_id: &str,
    account_public_key: &[u8],
    permissions: Option<&Bound<'_, PyAny>>,
    proof: Option<&Bound<'_, PyAny>>,
    relay_auth: &[u8],
) -> PyResult<Py<PyBytes>> {
    let sid_arr = fixed_array::<32>(sid, "sid")?;
    let app_pk = fixed_array::<1184>(app_public_key, "app_public_key")?;
    connect_sdk::validate_app_public_key(&app_pk)
        .map_err(|err| PyValueError::new_err(err.to_string()))?;
    let nonce = fixed_array::<16>(nonce, "nonce")?;
    let wallet_ct = fixed_array::<1088>(wallet_ciphertext, "wallet_ciphertext")?;
    let relay_auth = fixed_array::<32>(relay_auth, "relay_auth")?;
    if app_pk.iter().all(|byte| *byte == 0) {
        return Err(PyValueError::new_err("app_public_key must not be all zero"));
    }
    if wallet_ct.iter().all(|byte| *byte == 0) {
        return Err(PyValueError::new_err(
            "wallet_ciphertext must not be all zero",
        ));
    }
    if nonce.iter().all(|byte| *byte == 0) {
        return Err(PyValueError::new_err("nonce must not be all zero"));
    }
    if connect_sdk::derive_session_id(network_id.as_inner(), &app_pk, &nonce) != sid_arr {
        return Err(PyValueError::new_err(
            "sid does not match exact network_id, app_public_key, and nonce",
        ));
    }
    let account = parse_exact_i105_account_id(account_id, "account_id")?;
    if account.to_string() != account_id {
        return Err(PyValueError::new_err(
            "account_id must be an exact canonical I105 account id",
        ));
    }
    let account_public_key = bound_connect_account_key(&account, account_public_key)?;
    let permissions_parsed = parse_permissions(permissions.cloned(), "permissions")?;
    let proof_parsed = parse_sign_in_proof(proof.cloned())?;
    let preimage = connect_sdk::build_approve_preimage(
        &Constraints {
            network_id: *network_id.as_inner(),
        },
        &sid_arr,
        &app_pk,
        &wallet_ct,
        account_id,
        &account_public_key,
        permissions_parsed.as_ref(),
        proof_parsed.as_ref(),
        &relay_auth,
    );
    Ok(Py::from(PyBytes::new(py, &preimage)))
}
#[pyo3::pyfunction]
#[pyo3(name = "connect_relay_auth_hash")]
/// Hash the exact relay token binding used by Connect approvals.
fn connect_relay_auth_hash_py(
    py: Python<'_>,
    sid: &[u8],
    relay_token: &str,
) -> PyResult<Py<PyBytes>> {
    let sid = fixed_array::<32>(sid, "sid")?;
    require_non_blank_unpadded(relay_token, "relay_token")?;
    let relay_auth = connect_sdk::relay_auth_hash(&sid, relay_token);
    Ok(Py::from(PyBytes::new(py, &relay_auth)))
}
#[pyo3::pyfunction]
#[pyo3(name = "verify_connect_approval_signature")]
/// Verify one approval against the exact session identity and account key.
#[expect(
    clippy::too_many_arguments,
    reason = "PyO3 binding preserves the field-level Python verification API"
)]
fn verify_connect_approval_signature_py(
    network_id: &PyNetworkId,
    sid: &[u8],
    app_public_key: &[u8],
    nonce: &[u8],
    wallet_ciphertext: &[u8],
    account_id: &str,
    account_public_key: &[u8],
    permissions: Option<&Bound<'_, PyAny>>,
    proof: Option<&Bound<'_, PyAny>>,
    relay_token: &str,
    algorithm: &str,
    signature: &[u8],
) -> PyResult<bool> {
    let algorithm = iroha_crypto::Algorithm::ALL
        .iter()
        .copied()
        .find(|alg| alg.as_static_str() == algorithm)
        .ok_or_else(|| PyValueError::new_err("unknown Connect approval algorithm"))?;
    let sid = fixed_array::<32>(sid, "sid")?;
    let app_pk = fixed_array::<1184>(app_public_key, "app_public_key")?;
    connect_sdk::validate_app_public_key(&app_pk)
        .map_err(|err| PyValueError::new_err(err.to_string()))?;
    let nonce = fixed_array::<16>(nonce, "nonce")?;
    let wallet_ct = fixed_array::<1088>(wallet_ciphertext, "wallet_ciphertext")?;
    if wallet_ct.iter().all(|byte| *byte == 0) {
        return Err(PyValueError::new_err(
            "Connect wallet ciphertext must not be all zero",
        ));
    }
    if nonce.iter().all(|byte| *byte == 0) {
        return Err(PyValueError::new_err("nonce must not be all zero"));
    }
    if connect_sdk::derive_session_id(network_id.as_inner(), &app_pk, &nonce) != sid {
        return Err(PyValueError::new_err(
            "sid does not match exact network_id, app_public_key, and nonce",
        ));
    }
    let account = parse_exact_i105_account_id(account_id, "account_id")?;
    if account.to_string() != account_id {
        return Err(PyValueError::new_err(
            "account_id must be an exact canonical I105 account id",
        ));
    }
    let account_public_key = bound_connect_account_key(&account, account_public_key)?;
    let permissions = parse_permissions(permissions.cloned(), "permissions")?;
    let proof = parse_sign_in_proof(proof.cloned())?;
    require_non_blank_unpadded(relay_token, "relay_token")?;
    let relay_auth = connect_sdk::relay_auth_hash(&sid, relay_token);
    let signature = WalletSignatureV1::from_algorithm_bytes(algorithm, signature)
        .ok_or_else(|| PyValueError::new_err("invalid Connect approval signature"))?;
    Ok(connect_sdk::verify_wallet_approval_signature(
        &account_public_key,
        &Constraints {
            network_id: *network_id.as_inner(),
        },
        &sid,
        &app_pk,
        &wallet_ct,
        account_id,
        permissions.as_ref(),
        proof.as_ref(),
        &relay_auth,
        &signature,
    )
    .is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};

    #[test]
    fn connect_account_key_is_canonical_and_bound_before_any_signature() {
        let owner = KeyPair::try_from_seed(vec![0x64; 32], Algorithm::Ed25519).expect("seed");
        let other = KeyPair::try_from_seed(vec![0x73; 32], Algorithm::Ed25519).expect("seed");
        let account = AccountId::new(owner.public_key().clone());
        let own = norito::encode_canonical(owner.public_key()).expect("canonical key");
        assert_eq!(
            &bound_connect_account_key(&account, &own).expect("bound key"),
            owner.public_key()
        );
        let foreign = norito::encode_canonical(other.public_key()).expect("canonical key");
        assert!(bound_connect_account_key(&account, &foreign).is_err());
        let mut trailing = own.clone();
        trailing.push(0);
        assert!(bound_connect_account_key(&account, &trailing).is_err());
        assert!(bound_connect_account_key(&account, &[]).is_err());
    }
}
