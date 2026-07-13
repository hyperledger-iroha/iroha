#![allow(missing_docs, missing_copy_implementations)]

use blake3::Hasher as Blake3Hasher;
use iroha_data_model::proof::VerifyingKeyBox;

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
use halo2_proofs::{
    circuit::{Layouter, SimpleFloorPlanner, Value},
    halo2curves::{
        ff::{Field as _, PrimeField as _},
        pasta::Fp as Scalar,
    },
    plonk::{Circuit, ConstraintSystem, Error as PlonkError, Selector},
    poly::Rotation,
};
#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
use iroha_crypto::Hash as CryptoHash;
#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
use iroha_data_model::{
    ChainId,
    confidential::ConfidentialStatus,
    proof::{ProofBox, VerifyingKeyRecord},
    zk::{BackendTag, OpenVerifyEnvelope, StarkFriOpenProofV1},
};
#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
use zeroize::{Zeroize, Zeroizing};
pub const CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID: &str =
    "halo2/pasta/ipa/anon-transfer-2x2-merkle16-poseidon-diversified";
pub const CONFIDENTIAL_UNSHIELD_V2_CIRCUIT_ID: &str =
    "halo2/pasta/ipa/anon-unshield-merkle16-poseidon-diversified";
pub const CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID: &str =
    "halo2/pasta/ipa/anon-unshield-2in-1change-merkle16-poseidon-diversified";
pub const KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID: &str =
    "halo2/pasta/ipa/kagemusha-topup-shield-merkle16-poseidon-diversified-v2";
pub const ASSET_HIDDEN_TRANSFER_V1_CIRCUIT_ID: &str =
    "halo2/pasta/ipa/asset-hidden-transfer-public-v1";
pub const CONFIDENTIAL_TRANSFER_V2_IPA_K: u32 = 7;
pub const CONFIDENTIAL_UNSHIELD_V2_IPA_K: u32 = 7;
pub const CONFIDENTIAL_UNSHIELD_V3_IPA_K: u32 = 7;
pub const KAGEMUSHA_TOPUP_SHIELD_V2_IPA_K: u32 = 7;
pub const ASSET_HIDDEN_TRANSFER_V1_IPA_K: u32 = 6;
pub const CONFIDENTIAL_TREE_DEPTH_V2: usize = 16;
pub const CONFIDENTIAL_TREE_CAPACITY_V2: usize = 1 << CONFIDENTIAL_TREE_DEPTH_V2;
pub const CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1: &[u8] = br#"{"schema":"confidential_transfer_v2","public_inputs":["input_commitment_0","input_commitment_1","nullifier_0","nullifier_1","output_commitment_0","output_commitment_1","root","asset_tag","chain_tag"]}"#;
pub const CONFIDENTIAL_UNSHIELD_V2_PUBLIC_INPUTS_SCHEMA_V1: &[u8] = br#"{"schema":"confidential_unshield_v2","public_inputs":["input_commitment_0","input_commitment_1","nullifier_0","nullifier_1","root","public_amount","asset_tag","chain_tag"]}"#;
pub const CONFIDENTIAL_UNSHIELD_V3_PUBLIC_INPUTS_SCHEMA_V1: &[u8] = br#"{"schema":"confidential_unshield_v3","public_inputs":["input_commitment_0","input_commitment_1","nullifier_0","nullifier_1","change_commitment_0","root","public_amount","asset_tag","chain_tag"]}"#;
pub const KAGEMUSHA_TOPUP_SHIELD_V2_PUBLIC_INPUTS_SCHEMA_V2: &[u8] = br#"{"schema":"kagemusha_topup_shield_v2","public_inputs":["output_commitment","spend_nullifier","initial_root","finalized_root","atomic_amount","asset_scale","leaf_index","asset_tag","chain_tag","payer_tag","operation_tag"]}"#;
pub const ASSET_HIDDEN_TRANSFER_V1_PUBLIC_INPUTS_SCHEMA_V1: &[u8] = br#"{"schema":"asset_hidden_transfer_v1","public_inputs":["pool_id","asset_set_root","input_commitment_0","input_commitment_1","nullifier_0","nullifier_1","output_commitment_0","output_commitment_1","root","chain_tag"]}"#;
pub const CONFIDENTIAL_V2_MAX_PROOF_BYTES: u32 = 192 * 1024;

#[derive(Debug, Clone)]
pub struct ConfidentialMerklePathV2 {
    pub siblings: Vec<[u8; 32]>,
    pub directions: Vec<u8>,
    pub witness_nodes: Vec<[u8; 32]>,
    pub root: [u8; 32],
}

impl ConfidentialMerklePathV2 {
    /// Consume the path without bypassing its zeroizing `Drop` implementation.
    ///
    /// Moving individual fields out of a type that implements `Drop` is not
    /// permitted.  Callers that need to translate the path into another typed
    /// wire representation use this method, which replaces every retained
    /// field with its zero/empty value before the original allocation drops.
    #[must_use]
    pub fn into_parts(mut self) -> (Vec<[u8; 32]>, Vec<u8>, Vec<[u8; 32]>, [u8; 32]) {
        (
            std::mem::take(&mut self.siblings),
            std::mem::take(&mut self.directions),
            std::mem::take(&mut self.witness_nodes),
            std::mem::take(&mut self.root),
        )
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Debug, Clone)]
pub struct ConfidentialTransferInputV2 {
    pub amount: u128,
    pub rho: [u8; 32],
    pub diversifier: [u8; 32],
    pub leaf_index: usize,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Debug, Clone)]
pub struct ConfidentialTransferOutputV2 {
    pub amount: u128,
    pub rho: [u8; 32],
    pub owner_tag: [u8; 32],
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Debug, Clone)]
pub struct ConfidentialTransferProofV2 {
    pub nullifiers: Vec<[u8; 32]>,
    pub output_commitments: Vec<[u8; 32]>,
    pub root: [u8; 32],
    pub proof: ProofBox,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Debug, Clone)]
pub struct KagemushaTopUpShieldProofV2 {
    pub output_commitment: [u8; 32],
    pub spend_nullifier: [u8; 32],
    pub initial_root: [u8; 32],
    pub finalized_root: [u8; 32],
    pub leaf_index: u32,
    pub proof: ProofBox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KagemushaTopUpShieldPublicInputsV2 {
    pub output_commitment: [u8; 32],
    pub spend_nullifier: [u8; 32],
    pub initial_root: [u8; 32],
    pub finalized_root: [u8; 32],
    pub atomic_amount: [u8; 32],
    pub asset_scale: [u8; 32],
    pub leaf_index: [u8; 32],
    pub asset_tag: [u8; 32],
    pub chain_tag: [u8; 32],
    pub payer_tag: [u8; 32],
    pub operation_tag: [u8; 32],
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Debug, Clone)]
pub struct ConfidentialUnshieldInputV2 {
    pub amount: u128,
    pub rho: [u8; 32],
    pub diversifier: [u8; 32],
    pub leaf_index: usize,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Debug, Clone)]
pub struct ConfidentialUnshieldProofV2 {
    pub nullifiers: Vec<[u8; 32]>,
    pub root: [u8; 32],
    pub proof: ProofBox,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Debug, Clone)]
pub struct ConfidentialUnshieldOutputV3 {
    pub amount: u128,
    pub rho: [u8; 32],
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Debug, Clone)]
pub struct ConfidentialUnshieldProofV3 {
    pub nullifiers: Vec<[u8; 32]>,
    pub output_commitments: Vec<[u8; 32]>,
    pub root: [u8; 32],
    pub proof: ProofBox,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Debug, Clone)]
pub struct AssetHiddenTransferProofV1 {
    pub input_commitments: Vec<[u8; 32]>,
    pub nullifiers: Vec<[u8; 32]>,
    pub output_commitments: Vec<[u8; 32]>,
    pub root: [u8; 32],
    pub proof: ProofBox,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Zeroize for ConfidentialMerklePathV2 {
    fn zeroize(&mut self) {
        self.siblings.zeroize();
        self.directions.zeroize();
        self.witness_nodes.zeroize();
        self.root.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Drop for ConfidentialMerklePathV2 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Zeroize for ConfidentialTransferInputV2 {
    fn zeroize(&mut self) {
        self.amount.zeroize();
        self.rho.zeroize();
        self.diversifier.zeroize();
        self.leaf_index.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Drop for ConfidentialTransferInputV2 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Zeroize for ConfidentialTransferOutputV2 {
    fn zeroize(&mut self) {
        self.amount.zeroize();
        self.rho.zeroize();
        self.owner_tag.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Drop for ConfidentialTransferOutputV2 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Zeroize for ConfidentialUnshieldInputV2 {
    fn zeroize(&mut self) {
        self.amount.zeroize();
        self.rho.zeroize();
        self.diversifier.zeroize();
        self.leaf_index.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Drop for ConfidentialUnshieldInputV2 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Zeroize for ConfidentialUnshieldOutputV3 {
    fn zeroize(&mut self) {
        self.amount.zeroize();
        self.rho.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Drop for ConfidentialUnshieldOutputV3 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

pub fn normalize_confidential_circuit_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(rest) = trimmed.strip_prefix("halo2/pasta/ipa/") {
        return format!("halo2/pasta/ipa/{rest}");
    }
    if let Some(rest) = trimmed.strip_prefix("halo2/pasta/") {
        return format!("halo2/pasta/ipa/{rest}");
    }
    format!("halo2/pasta/ipa/{trimmed}")
}

pub fn is_confidential_transfer_v2_circuit_id(raw: &str) -> bool {
    normalize_confidential_circuit_id(raw) == CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID
}

pub fn is_kagemusha_topup_shield_v2_circuit_id(raw: &str) -> bool {
    normalize_confidential_circuit_id(raw) == KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID
}

pub fn is_confidential_unshield_v2_circuit_id(raw: &str) -> bool {
    normalize_confidential_circuit_id(raw) == CONFIDENTIAL_UNSHIELD_V2_CIRCUIT_ID
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
type ConfidentialV2ProvingKey = super::halo2_backend::ProvingKey;

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
type ConfidentialV2VerifyingKey = super::halo2_backend::VerifyingKey;

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn build_confidential_v2_vk_box<C>(
    k: u32,
    circuit_id: &str,
    circuit: &C,
) -> Result<VerifyingKeyBox, String>
where
    C: Circuit<Scalar>,
{
    let params = super::pasta_params_new(k);
    let vk = super::halo2_backend::keygen_vk(&params, circuit)
        .map_err(|err| format!("failed to generate confidential v2 verifying key: {err}"))?;
    let mut bytes = super::zk1::wrap_start();
    super::zk1::wrap_append_ipa_k(&mut bytes, k);
    super::zk1::wrap_append_circuit_id(&mut bytes, circuit_id);
    super::zk1::wrap_append_vk_pasta(&mut bytes, &vk);
    Ok(VerifyingKeyBox::new(
        super::ZK_BACKEND_HALO2_IPA.to_owned(),
        bytes,
    ))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn ensure_confidential_v2_vk_box_shape(
    vk_box: &VerifyingKeyBox,
    circuit_id: &str,
    ipa_k: u32,
    label: &str,
) -> Result<(), String> {
    let actual_ipa_k =
        super::zk1::ensure_halo2_ipa_vk_envelope_shape_any_k(&vk_box.bytes, circuit_id)
            .map_err(|err| format!("{label} verifier key {err}"))?;
    if actual_ipa_k != ipa_k {
        return Err(format!(
            "{label} verifier key IPAK `{actual_ipa_k}` is not `{ipa_k}`"
        ));
    }
    let h2vk = super::zk1::h2vk_payload(vk_box.bytes.as_slice())
        .map_err(|err| format!("{label} verifier key {err}"))?;
    let (h2vk_k, _compress_selectors, _fixed_columns) = super::zk1::halo2_pasta_vk_header(h2vk)
        .map_err(|err| format!("{label} verifier key {err}"))?;
    if h2vk_k != actual_ipa_k {
        return Err(format!(
            "{label} verifier key IPAK `{actual_ipa_k}` does not match H2VK domain `{h2vk_k}`"
        ));
    }
    Ok(())
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn confidential_transfer_v2_vk_box() -> Result<VerifyingKeyBox, String> {
    static CACHE: std::sync::OnceLock<Result<VerifyingKeyBox, String>> = std::sync::OnceLock::new();

    CACHE
        .get_or_init(|| {
            build_confidential_v2_vk_box(
                CONFIDENTIAL_TRANSFER_V2_IPA_K,
                CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
                &ConfidentialTransferCircuitV2::<CONFIDENTIAL_TREE_DEPTH_V2>::default(),
            )
        })
        .clone()
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn kagemusha_topup_shield_v2_vk_box() -> Result<VerifyingKeyBox, String> {
    static CACHE: std::sync::OnceLock<Result<VerifyingKeyBox, String>> = std::sync::OnceLock::new();

    CACHE
        .get_or_init(|| {
            build_confidential_v2_vk_box(
                KAGEMUSHA_TOPUP_SHIELD_V2_IPA_K,
                KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID,
                &KagemushaTopUpShieldCircuitV2::<CONFIDENTIAL_TREE_DEPTH_V2>::default(),
            )
        })
        .clone()
}

pub fn ensure_kagemusha_topup_shield_v2_canonical_vk_box(
    vk_box: &VerifyingKeyBox,
) -> Result<(), String> {
    if vk_box.backend.as_str() != super::ZK_BACKEND_HALO2_IPA {
        return Err(format!(
            "Kagemusha top-up shield v2 verifier key backend `{}` is not `{}`",
            vk_box.backend,
            super::ZK_BACKEND_HALO2_IPA
        ));
    }
    if vk_box.bytes.is_empty() {
        return Err("Kagemusha top-up shield v2 verifier key must be non-empty".to_owned());
    }
    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    {
        ensure_confidential_v2_vk_box_shape(
            vk_box,
            KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID,
            KAGEMUSHA_TOPUP_SHIELD_V2_IPA_K,
            "Kagemusha top-up shield v2",
        )?;
        let canonical = kagemusha_topup_shield_v2_vk_box()?;
        if super::hash_vk(vk_box) != super::hash_vk(&canonical) || vk_box.bytes != canonical.bytes {
            return Err(
                "Kagemusha top-up shield v2 verifier key must match the canonical issuance circuit key"
                    .to_owned(),
            );
        }
    }
    Ok(())
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn asset_hidden_transfer_v1_vk_box() -> Result<VerifyingKeyBox, String> {
    static CACHE: std::sync::OnceLock<Result<VerifyingKeyBox, String>> = std::sync::OnceLock::new();

    CACHE
        .get_or_init(|| {
            build_confidential_v2_vk_box(
                ASSET_HIDDEN_TRANSFER_V1_IPA_K,
                ASSET_HIDDEN_TRANSFER_V1_CIRCUIT_ID,
                &super::pasta_tiny::AssetHiddenTransferPublic::default(),
            )
        })
        .clone()
}

pub fn ensure_confidential_transfer_v2_canonical_vk_box(
    vk_box: &VerifyingKeyBox,
) -> Result<(), String> {
    if vk_box.backend.as_str() != super::ZK_BACKEND_HALO2_IPA {
        return Err(format!(
            "Confidential transfer v2 verifier key backend `{}` is not `{}`",
            vk_box.backend,
            super::ZK_BACKEND_HALO2_IPA
        ));
    }
    if vk_box.bytes.is_empty() {
        return Err("Confidential transfer v2 verifier key must be non-empty".to_owned());
    }
    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    {
        ensure_confidential_v2_vk_box_shape(
            vk_box,
            CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
            CONFIDENTIAL_TRANSFER_V2_IPA_K,
            "Confidential transfer v2",
        )?;
        let canonical = confidential_transfer_v2_vk_box()?;
        if super::hash_vk(vk_box) != super::hash_vk(&canonical) || vk_box.bytes != canonical.bytes {
            return Err(
                "Confidential transfer v2 verifier key must match the canonical semantic circuit key"
                    .to_owned(),
            );
        }
    }
    Ok(())
}

pub fn ensure_asset_hidden_transfer_v1_canonical_vk_box(
    vk_box: &VerifyingKeyBox,
) -> Result<(), String> {
    if vk_box.backend.as_str() != super::ZK_BACKEND_HALO2_IPA {
        return Err(format!(
            "Asset-hidden transfer v1 verifier key backend `{}` is not `{}`",
            vk_box.backend,
            super::ZK_BACKEND_HALO2_IPA
        ));
    }
    if vk_box.bytes.is_empty() {
        return Err("Asset-hidden transfer v1 verifier key must be non-empty".to_owned());
    }
    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    {
        ensure_confidential_v2_vk_box_shape(
            vk_box,
            ASSET_HIDDEN_TRANSFER_V1_CIRCUIT_ID,
            ASSET_HIDDEN_TRANSFER_V1_IPA_K,
            "Asset-hidden transfer v1",
        )?;
        let canonical = asset_hidden_transfer_v1_vk_box()?;
        if super::hash_vk(vk_box) != super::hash_vk(&canonical) || vk_box.bytes != canonical.bytes {
            return Err(
                "Asset-hidden transfer v1 verifier key must match the canonical public-input circuit key"
                    .to_owned(),
            );
        }
    }
    Ok(())
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn confidential_unshield_v2_vk_box() -> Result<VerifyingKeyBox, String> {
    static CACHE: std::sync::OnceLock<Result<VerifyingKeyBox, String>> = std::sync::OnceLock::new();

    CACHE
        .get_or_init(|| {
            build_confidential_v2_vk_box(
                CONFIDENTIAL_UNSHIELD_V2_IPA_K,
                CONFIDENTIAL_UNSHIELD_V2_CIRCUIT_ID,
                &ConfidentialUnshieldCircuitV2::<CONFIDENTIAL_TREE_DEPTH_V2>::default(),
            )
        })
        .clone()
}

pub fn ensure_confidential_unshield_v2_canonical_vk_box(
    vk_box: &VerifyingKeyBox,
) -> Result<(), String> {
    if vk_box.backend.as_str() != super::ZK_BACKEND_HALO2_IPA {
        return Err(format!(
            "Confidential unshield v2 verifier key backend `{}` is not `{}`",
            vk_box.backend,
            super::ZK_BACKEND_HALO2_IPA
        ));
    }
    if vk_box.bytes.is_empty() {
        return Err("Confidential unshield v2 verifier key must be non-empty".to_owned());
    }
    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    {
        ensure_confidential_v2_vk_box_shape(
            vk_box,
            CONFIDENTIAL_UNSHIELD_V2_CIRCUIT_ID,
            CONFIDENTIAL_UNSHIELD_V2_IPA_K,
            "Confidential unshield v2",
        )?;
        let canonical = confidential_unshield_v2_vk_box()?;
        if super::hash_vk(vk_box) != super::hash_vk(&canonical) || vk_box.bytes != canonical.bytes {
            return Err(
                "Confidential unshield v2 verifier key must match the canonical semantic circuit key"
                    .to_owned(),
            );
        }
    }
    Ok(())
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn confidential_unshield_v3_vk_box() -> Result<VerifyingKeyBox, String> {
    static CACHE: std::sync::OnceLock<Result<VerifyingKeyBox, String>> = std::sync::OnceLock::new();

    CACHE
        .get_or_init(|| {
            build_confidential_v2_vk_box(
                CONFIDENTIAL_UNSHIELD_V3_IPA_K,
                CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID,
                &ConfidentialUnshieldCircuitV3::<CONFIDENTIAL_TREE_DEPTH_V2>::default(),
            )
        })
        .clone()
}

pub fn ensure_confidential_unshield_v3_canonical_vk_box(
    vk_box: &VerifyingKeyBox,
) -> Result<(), String> {
    if vk_box.backend.as_str() != super::ZK_BACKEND_HALO2_IPA {
        return Err(format!(
            "Confidential unshield v3 verifier key backend `{}` is not `{}`",
            vk_box.backend,
            super::ZK_BACKEND_HALO2_IPA
        ));
    }
    if vk_box.bytes.is_empty() {
        return Err("Confidential unshield v3 verifier key must be non-empty".to_owned());
    }
    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    {
        ensure_confidential_v2_vk_box_shape(
            vk_box,
            CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID,
            CONFIDENTIAL_UNSHIELD_V3_IPA_K,
            "Confidential unshield v3",
        )?;
        let canonical = confidential_unshield_v3_vk_box()?;
        if super::hash_vk(vk_box) != super::hash_vk(&canonical) || vk_box.bytes != canonical.bytes {
            return Err(
                "Confidential unshield v3 verifier key must match the canonical semantic circuit key"
                    .to_owned(),
            );
        }
    }
    Ok(())
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn confidential_v2_vk_record(
    name: &str,
    version: u32,
    circuit_id: &str,
    public_inputs_schema: &[u8],
    vk_box: VerifyingKeyBox,
) -> Result<VerifyingKeyRecord, String> {
    let mut record = VerifyingKeyRecord::new(
        version,
        circuit_id,
        BackendTag::Halo2IpaPasta,
        "pallas",
        CryptoHash::new(public_inputs_schema).into(),
        super::hash_vk(&vk_box),
    );
    record.vk_len = u32::try_from(vk_box.bytes.len())
        .map_err(|_| "confidential v2 verifying key length overflowed u32".to_owned())?;
    record.max_proof_bytes = CONFIDENTIAL_V2_MAX_PROOF_BYTES;
    record.gas_schedule_id = Some("halo2_default".to_owned());
    record.key = Some(vk_box);
    record.status = ConfidentialStatus::Active;
    record.namespace = name.to_owned();
    Ok(record)
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn confidential_transfer_v2_vk_record(
    name: &str,
    version: u32,
) -> Result<VerifyingKeyRecord, String> {
    confidential_v2_vk_record(
        name,
        version,
        CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1,
        confidential_transfer_v2_vk_box()?,
    )
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn kagemusha_topup_shield_v2_vk_record(
    name: &str,
    version: u32,
) -> Result<VerifyingKeyRecord, String> {
    confidential_v2_vk_record(
        name,
        version,
        KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID,
        KAGEMUSHA_TOPUP_SHIELD_V2_PUBLIC_INPUTS_SCHEMA_V2,
        kagemusha_topup_shield_v2_vk_box()?,
    )
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn confidential_unshield_v2_vk_record(
    name: &str,
    version: u32,
) -> Result<VerifyingKeyRecord, String> {
    confidential_v2_vk_record(
        name,
        version,
        CONFIDENTIAL_UNSHIELD_V2_CIRCUIT_ID,
        CONFIDENTIAL_UNSHIELD_V2_PUBLIC_INPUTS_SCHEMA_V1,
        confidential_unshield_v2_vk_box()?,
    )
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn confidential_unshield_v3_vk_record(
    name: &str,
    version: u32,
) -> Result<VerifyingKeyRecord, String> {
    confidential_v2_vk_record(
        name,
        version,
        CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID,
        CONFIDENTIAL_UNSHIELD_V3_PUBLIC_INPUTS_SCHEMA_V1,
        confidential_unshield_v3_vk_box()?,
    )
}

pub fn is_confidential_unshield_v3_circuit_id(raw: &str) -> bool {
    normalize_confidential_circuit_id(raw) == CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID
}

pub fn is_asset_hidden_transfer_v1_circuit_id(raw: &str) -> bool {
    normalize_confidential_circuit_id(raw) == ASSET_HIDDEN_TRANSFER_V1_CIRCUIT_ID
}

pub fn parse_transfer_public_inputs(
    proof_bytes: &[u8],
) -> Result<
    (
        [[u8; 32]; 2],
        [[u8; 32]; 2],
        [[u8; 32]; 2],
        [u8; 32],
        [u8; 32],
        [u8; 32],
    ),
    String,
> {
    let columns = extract_confidential_public_columns(proof_bytes)
        .ok_or_else(|| "failed to decode transfer proof public inputs".to_owned())?;
    if columns.len() < 9 || columns.iter().take(9).any(|column| column.len() != 1) {
        return Err("transfer proof must expose 9 single-row instance columns".to_owned());
    }
    Ok((
        [columns[0][0], columns[1][0]],
        [columns[2][0], columns[3][0]],
        [columns[4][0], columns[5][0]],
        columns[6][0],
        columns[7][0],
        columns[8][0],
    ))
}

pub fn parse_kagemusha_topup_shield_public_inputs_v2(
    proof_bytes: &[u8],
) -> Result<KagemushaTopUpShieldPublicInputsV2, String> {
    let columns = extract_confidential_public_columns(proof_bytes)
        .ok_or_else(|| "failed to decode Kagemusha top-up shield public inputs".to_owned())?;
    if columns.len() != 11 || columns.iter().any(|column| column.len() != 1) {
        return Err(
            "Kagemusha top-up shield proof must expose exactly 11 single-row instance columns"
                .to_owned(),
        );
    }
    Ok(KagemushaTopUpShieldPublicInputsV2 {
        output_commitment: columns[0][0],
        spend_nullifier: columns[1][0],
        initial_root: columns[2][0],
        finalized_root: columns[3][0],
        atomic_amount: columns[4][0],
        asset_scale: columns[5][0],
        leaf_index: columns[6][0],
        asset_tag: columns[7][0],
        chain_tag: columns[8][0],
        payer_tag: columns[9][0],
        operation_tag: columns[10][0],
    })
}

pub fn parse_unshield_public_inputs(
    proof_bytes: &[u8],
) -> Result<
    (
        [[u8; 32]; 2],
        [[u8; 32]; 2],
        [u8; 32],
        [u8; 32],
        [u8; 32],
        [u8; 32],
    ),
    String,
> {
    let columns = extract_confidential_public_columns(proof_bytes)
        .ok_or_else(|| "failed to decode unshield proof public inputs".to_owned())?;
    if columns.len() < 8 || columns.iter().take(8).any(|column| column.len() != 1) {
        return Err("unshield proof must expose 8 single-row instance columns".to_owned());
    }
    Ok((
        [columns[0][0], columns[1][0]],
        [columns[2][0], columns[3][0]],
        columns[4][0],
        columns[5][0],
        columns[6][0],
        columns[7][0],
    ))
}

pub fn parse_unshield_public_inputs_v3(
    proof_bytes: &[u8],
) -> Result<
    (
        [[u8; 32]; 2],
        [[u8; 32]; 2],
        [u8; 32],
        [u8; 32],
        [u8; 32],
        [u8; 32],
        [u8; 32],
    ),
    String,
> {
    let columns = extract_confidential_public_columns(proof_bytes)
        .ok_or_else(|| "failed to decode unshield proof public inputs".to_owned())?;
    if columns.len() < 9 || columns.iter().take(9).any(|column| column.len() != 1) {
        return Err("unshield proof must expose 9 single-row instance columns".to_owned());
    }
    Ok((
        [columns[0][0], columns[1][0]],
        [columns[2][0], columns[3][0]],
        columns[4][0],
        columns[5][0],
        columns[6][0],
        columns[7][0],
        columns[8][0],
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssetHiddenTransferPublicInputsV1 {
    pub pool_id_tag: [u8; 32],
    pub asset_set_root: [u8; 32],
    pub input_commitments: [[u8; 32]; 2],
    pub nullifiers: [[u8; 32]; 2],
    pub outputs: [[u8; 32]; 2],
    pub root: [u8; 32],
    pub chain_tag: [u8; 32],
}

pub fn parse_asset_hidden_transfer_public_inputs(
    proof_bytes: &[u8],
) -> Result<AssetHiddenTransferPublicInputsV1, String> {
    let columns = extract_confidential_public_columns(proof_bytes)
        .ok_or_else(|| "failed to decode asset-hidden transfer proof public inputs".to_owned())?;
    if columns.len() < 10 || columns.iter().take(10).any(|column| column.len() != 1) {
        return Err(
            "asset-hidden transfer proof must expose 10 single-row instance columns".to_owned(),
        );
    }
    Ok(AssetHiddenTransferPublicInputsV1 {
        pool_id_tag: columns[0][0],
        asset_set_root: columns[1][0],
        input_commitments: [columns[2][0], columns[3][0]],
        nullifiers: [columns[4][0], columns[5][0]],
        outputs: [columns[6][0], columns[7][0]],
        root: columns[8][0],
        chain_tag: columns[9][0],
    })
}

fn extract_confidential_public_columns(proof_bytes: &[u8]) -> Option<Vec<Vec<[u8; 32]>>> {
    if let Ok(envelope) = norito::decode_from_bytes::<OpenVerifyEnvelope>(proof_bytes) {
        return match envelope.backend {
            BackendTag::Halo2IpaPasta => {
                super::extract_pasta_instance_columns_bytes(&envelope.proof_bytes)
            }
            BackendTag::Stark => {
                norito::decode_from_bytes::<StarkFriOpenProofV1>(&envelope.proof_bytes)
                    .ok()
                    .map(|proof| proof.public_inputs)
            }
            _ => None,
        };
    }
    super::extract_pasta_instance_columns_bytes(proof_bytes)
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn scalar_from_repr(bytes: [u8; 32]) -> Option<Scalar> {
    let mut repr = <Scalar as halo2_proofs::halo2curves::ff::PrimeField>::Repr::default();
    repr.as_mut().copy_from_slice(&bytes);
    Option::from(Scalar::from_repr(repr))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn scalar_to_repr_bytes(value: Scalar) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(value.to_repr().as_ref());
    out
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn hash_to_scalar(label: &[u8], parts: &[&[u8]]) -> Scalar {
    let mut counter = 0u64;
    loop {
        let mut hasher = Blake3Hasher::new();
        hasher.update(label);
        hasher.update(&counter.to_le_bytes());
        for part in parts {
            hasher.update(&u64::try_from(part.len()).unwrap_or(u64::MAX).to_le_bytes());
            hasher.update(part);
        }
        let digest = hasher.finalize();
        let mut candidate = [0u8; 32];
        candidate.copy_from_slice(digest.as_bytes());
        if let Some(value) = scalar_from_repr(candidate) {
            return value;
        }
        counter = counter.wrapping_add(1);
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn scalar_from_u128(amount: u128) -> Scalar {
    let mut repr = <Scalar as halo2_proofs::halo2curves::ff::PrimeField>::Repr::default();
    repr.as_mut()[..16].copy_from_slice(&amount.to_le_bytes());
    Scalar::from_repr(repr).expect("u128 always fits inside Pasta Fp")
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn poseidon_pair(lhs: Scalar, rhs: Scalar) -> Scalar {
    let lhs = lhs + Scalar::from(7u64);
    let rhs = rhs + Scalar::from(13u64);
    let lhs_sq = lhs * lhs;
    let lhs_fourth = lhs_sq * lhs_sq;
    let rhs_sq = rhs * rhs;
    let rhs_fourth = rhs_sq * rhs_sq;
    Scalar::from(2u64) * (lhs_fourth * lhs) + Scalar::from(3u64) * (rhs_fourth * rhs)
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn note_commitment_scalar(
    amount: Scalar,
    rho: Scalar,
    owner_tag: Scalar,
    asset_tag: Scalar,
) -> Scalar {
    poseidon_pair(
        amount,
        poseidon_pair(rho, poseidon_pair(owner_tag, asset_tag)),
    )
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn nullifier_scalar(sk: Scalar, rho: Scalar, asset_tag: Scalar, chain_tag: Scalar) -> Scalar {
    poseidon_pair(sk, poseidon_pair(rho, poseidon_pair(asset_tag, chain_tag)))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn leaf_scalar_from_commitment(commitment: [u8; 32]) -> Scalar {
    scalar_from_repr(commitment)
        .unwrap_or_else(|| hash_to_scalar(b"iroha.confidential.v2.legacy_leaf", &[&commitment]))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn derive_confidential_owner_tag_v2(spend_key: &[u8]) -> [u8; 32] {
    derive_confidential_owner_tag_v2_with_diversifier(
        spend_key,
        default_confidential_diversifier_v2(),
    )
    .expect("default confidential diversifier is canonical")
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn default_confidential_diversifier_v2() -> [u8; 32] {
    scalar_to_repr_bytes(Scalar::ONE)
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn derive_confidential_diversifier_v2(seed: &[u8]) -> [u8; 32] {
    scalar_to_repr_bytes(hash_to_scalar(
        b"iroha.confidential.v2.diversifier",
        &[seed],
    ))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn derive_confidential_owner_tag_v2_with_diversifier(
    spend_key: &[u8],
    diversifier: [u8; 32],
) -> Result<[u8; 32], String> {
    let spend_scalar = hash_to_scalar(b"iroha.confidential.v2.spend_scalar", &[spend_key]);
    let diversifier_scalar = scalar_from_repr(diversifier)
        .ok_or_else(|| "diversifier must be a canonical Pasta scalar".to_owned())?;
    Ok(scalar_to_repr_bytes(poseidon_pair(
        spend_scalar,
        diversifier_scalar,
    )))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn derive_confidential_asset_tag_v2(asset_definition_id: &str) -> [u8; 32] {
    scalar_to_repr_bytes(hash_to_scalar(
        b"iroha.confidential.v2.asset_tag",
        &[asset_definition_id.trim().as_bytes()],
    ))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn derive_confidential_chain_tag_v2(chain_id: &str) -> [u8; 32] {
    scalar_to_repr_bytes(hash_to_scalar(
        b"iroha.confidential.v2.chain_tag",
        &[chain_id.trim().as_bytes()],
    ))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn derive_kagemusha_topup_payer_tag_v2(payer: &str) -> [u8; 32] {
    scalar_to_repr_bytes(hash_to_scalar(
        b"iroha.kagemusha.topup.payer.v2",
        &[payer.as_bytes()],
    ))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn derive_kagemusha_topup_operation_tag_v2(operation_id: &[u8; 32]) -> [u8; 32] {
    scalar_to_repr_bytes(hash_to_scalar(
        b"iroha.kagemusha.topup.operation.v2",
        &[operation_id],
    ))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn encode_kagemusha_topup_u32_v2(value: u32) -> [u8; 32] {
    scalar_to_repr_bytes(Scalar::from(u64::from(value)))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn derive_asset_hidden_pool_id_tag_v1(pool_id: &str) -> [u8; 32] {
    scalar_to_repr_bytes(hash_to_scalar(
        b"iroha.confidential.asset_hidden.v1.pool_id",
        &[pool_id.trim().as_bytes()],
    ))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn derive_confidential_note_v2(
    asset_definition_id: &str,
    amount: u128,
    rho: [u8; 32],
    owner_tag: [u8; 32],
) -> Result<[u8; 32], String> {
    let owner_tag_scalar = scalar_from_repr(owner_tag)
        .ok_or_else(|| "owner_tag must be a canonical Pasta scalar".to_owned())?;
    let asset_tag_scalar =
        scalar_from_repr(derive_confidential_asset_tag_v2(asset_definition_id)).expect("asset tag");
    let rho_scalar = hash_to_scalar(b"iroha.confidential.v2.note_rho", &[&rho]);
    Ok(scalar_to_repr_bytes(note_commitment_scalar(
        scalar_from_u128(amount),
        rho_scalar,
        owner_tag_scalar,
        asset_tag_scalar,
    )))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn derive_confidential_nullifier_v2(
    chain_id: &str,
    asset_definition_id: &str,
    spend_key: &[u8],
    rho: [u8; 32],
) -> [u8; 32] {
    let spend_scalar = hash_to_scalar(b"iroha.confidential.v2.spend_scalar", &[spend_key]);
    let asset_tag_scalar =
        scalar_from_repr(derive_confidential_asset_tag_v2(asset_definition_id)).expect("asset tag");
    let chain_tag_scalar =
        scalar_from_repr(derive_confidential_chain_tag_v2(chain_id)).expect("chain tag");
    let rho_scalar = hash_to_scalar(b"iroha.confidential.v2.note_rho", &[&rho]);
    scalar_to_repr_bytes(nullifier_scalar(
        spend_scalar,
        rho_scalar,
        asset_tag_scalar,
        chain_tag_scalar,
    ))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn encode_confidential_amount_v2(amount: u128) -> [u8; 32] {
    scalar_to_repr_bytes(scalar_from_u128(amount))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn poseidon_empty_root_v2() -> [u8; 32] {
    let mut node = Scalar::ZERO;
    for _ in 0..CONFIDENTIAL_TREE_DEPTH_V2 {
        node = poseidon_pair(node, node);
    }
    scalar_to_repr_bytes(node)
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn build_padded_leaf_layer(commitments: &[[u8; 32]]) -> Result<Vec<Scalar>, String> {
    if commitments.len() > CONFIDENTIAL_TREE_CAPACITY_V2 {
        return Err(format!(
            "confidential v2 tree supports at most {} leaves",
            CONFIDENTIAL_TREE_CAPACITY_V2
        ));
    }
    let mut layer = Vec::with_capacity(CONFIDENTIAL_TREE_CAPACITY_V2);
    for commitment in commitments {
        layer.push(leaf_scalar_from_commitment(*commitment));
    }
    while layer.len() < CONFIDENTIAL_TREE_CAPACITY_V2 {
        layer.push(Scalar::ZERO);
    }
    Ok(layer)
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn compute_confidential_root_v2(commitments: &[[u8; 32]]) -> Result<[u8; 32], String> {
    let mut layer = build_padded_leaf_layer(commitments)?;
    for _ in 0..CONFIDENTIAL_TREE_DEPTH_V2 {
        layer = layer
            .chunks_exact(2)
            .map(|pair| poseidon_pair(pair[0], pair[1]))
            .collect();
    }
    Ok(scalar_to_repr_bytes(layer[0]))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn compute_confidential_merkle_path_v2(
    commitments: &[[u8; 32]],
    leaf_index: usize,
) -> Result<ConfidentialMerklePathV2, String> {
    if leaf_index >= CONFIDENTIAL_TREE_CAPACITY_V2 {
        return Err(format!(
            "leaf_index must be < {} for confidential v2 proofs",
            CONFIDENTIAL_TREE_CAPACITY_V2
        ));
    }
    let mut current_index = leaf_index;
    let mut layer = build_padded_leaf_layer(commitments)?;
    let mut siblings = Vec::with_capacity(CONFIDENTIAL_TREE_DEPTH_V2);
    let mut directions = Vec::with_capacity(CONFIDENTIAL_TREE_DEPTH_V2);
    let mut witness_nodes = Vec::with_capacity(CONFIDENTIAL_TREE_DEPTH_V2);
    for _ in 0..CONFIDENTIAL_TREE_DEPTH_V2 {
        let sibling_index = if current_index.is_multiple_of(2) {
            current_index + 1
        } else {
            current_index - 1
        };
        let direction = if current_index.is_multiple_of(2) {
            0
        } else {
            1
        };
        let lhs = if direction == 0 {
            layer[current_index]
        } else {
            layer[sibling_index]
        };
        let rhs = if direction == 0 {
            layer[sibling_index]
        } else {
            layer[current_index]
        };
        siblings.push(scalar_to_repr_bytes(layer[sibling_index]));
        directions.push(direction);
        witness_nodes.push(scalar_to_repr_bytes(poseidon_pair(lhs, rhs)));
        current_index /= 2;
        layer = layer
            .chunks_exact(2)
            .map(|pair| poseidon_pair(pair[0], pair[1]))
            .collect();
    }
    Ok(ConfidentialMerklePathV2 {
        siblings,
        directions,
        witness_nodes,
        root: scalar_to_repr_bytes(layer[0]),
    })
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn derive_confidential_next_zero_path_v2(
    previous_leaf_commitment: [u8; 32],
    previous_leaf_index: usize,
    previous_path: &ConfidentialMerklePathV2,
    root_hint: [u8; 32],
) -> Result<ConfidentialMerklePathV2, String> {
    let next_leaf_index = previous_leaf_index
        .checked_add(1)
        .ok_or_else(|| "next zero leaf_index overflowed usize".to_owned())?;
    if next_leaf_index >= CONFIDENTIAL_TREE_CAPACITY_V2 {
        return Err(format!(
            "next zero leaf_index must be < {CONFIDENTIAL_TREE_CAPACITY_V2}"
        ));
    }
    let previous_path = normalize_supplied_confidential_merkle_path_v2(
        previous_leaf_commitment,
        Some(previous_leaf_index),
        previous_path,
        root_hint,
        "previous latest confidential path",
    )?;
    let mut zero_subtrees = Vec::with_capacity(CONFIDENTIAL_TREE_DEPTH_V2);
    let mut zero_node = Scalar::ZERO;
    for _ in 0..CONFIDENTIAL_TREE_DEPTH_V2 {
        zero_subtrees.push(zero_node);
        zero_node = poseidon_pair(zero_node, zero_node);
    }

    let mut node = Scalar::ZERO;
    let mut previous_node = leaf_scalar_from_commitment(previous_leaf_commitment);
    let mut siblings = Vec::with_capacity(CONFIDENTIAL_TREE_DEPTH_V2);
    let mut directions = Vec::with_capacity(CONFIDENTIAL_TREE_DEPTH_V2);
    let mut witness_nodes = Vec::with_capacity(CONFIDENTIAL_TREE_DEPTH_V2);

    for level in 0..CONFIDENTIAL_TREE_DEPTH_V2 {
        let previous_subtree_index = previous_leaf_index >> level;
        let next_subtree_index = next_leaf_index >> level;
        let direction = if next_subtree_index.is_multiple_of(2) {
            0
        } else {
            1
        };
        let sibling = if next_subtree_index == previous_subtree_index {
            scalar_from_repr(previous_path.siblings[level]).ok_or_else(|| {
                format!(
                    "previous latest confidential path sibling[{level}] must be a canonical Pasta scalar"
                )
            })?
        } else if direction == 1 && next_subtree_index == previous_subtree_index + 1 {
            previous_node
        } else {
            zero_subtrees[level]
        };
        node = if direction == 0 {
            poseidon_pair(node, sibling)
        } else {
            poseidon_pair(sibling, node)
        };
        siblings.push(scalar_to_repr_bytes(sibling));
        directions.push(direction);
        witness_nodes.push(scalar_to_repr_bytes(node));
        previous_node = scalar_from_repr(previous_path.witness_nodes[level]).ok_or_else(|| {
            format!(
                "previous latest confidential path witness_nodes[{level}] must be a canonical Pasta scalar"
            )
        })?;
    }
    let computed_root = scalar_to_repr_bytes(node);
    if computed_root != root_hint {
        return Err("derived next zero confidential path does not prove root_hint".to_owned());
    }
    Ok(ConfidentialMerklePathV2 {
        siblings,
        directions,
        witness_nodes,
        root: computed_root,
    })
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub(super) fn normalize_supplied_confidential_merkle_path_v2(
    leaf_commitment: [u8; 32],
    leaf_index: Option<usize>,
    path: &ConfidentialMerklePathV2,
    root_hint: [u8; 32],
    context: &str,
) -> Result<ConfidentialMerklePathV2, String> {
    if let Some(index) = leaf_index
        && index >= CONFIDENTIAL_TREE_CAPACITY_V2
    {
        return Err(format!(
            "{context} leaf_index must be < {CONFIDENTIAL_TREE_CAPACITY_V2}"
        ));
    }
    if path.siblings.len() != CONFIDENTIAL_TREE_DEPTH_V2 {
        return Err(format!(
            "{context} must contain exactly {CONFIDENTIAL_TREE_DEPTH_V2} siblings"
        ));
    }
    if path.directions.len() != CONFIDENTIAL_TREE_DEPTH_V2 {
        return Err(format!(
            "{context} must contain exactly {CONFIDENTIAL_TREE_DEPTH_V2} directions"
        ));
    }
    if !path.witness_nodes.is_empty() && path.witness_nodes.len() != CONFIDENTIAL_TREE_DEPTH_V2 {
        return Err(format!(
            "{context} witness_nodes must be empty or contain exactly {CONFIDENTIAL_TREE_DEPTH_V2} nodes"
        ));
    }
    if path.root != root_hint {
        return Err(format!("{context} root does not match root_hint"));
    }

    let mut current_index = leaf_index;
    let mut node = leaf_scalar_from_commitment(leaf_commitment);
    let mut witness_nodes = Vec::with_capacity(CONFIDENTIAL_TREE_DEPTH_V2);
    for level in 0..CONFIDENTIAL_TREE_DEPTH_V2 {
        let direction = path.directions[level];
        if direction > 1 {
            return Err(format!("{context} direction[{level}] must be 0 or 1"));
        }
        if let Some(index) = current_index.as_mut() {
            let expected = if index.is_multiple_of(2) { 0 } else { 1 };
            if direction != expected {
                return Err(format!(
                    "{context} direction[{level}] does not match leaf_index"
                ));
            }
            *index /= 2;
        }
        let sibling = scalar_from_repr(path.siblings[level]).ok_or_else(|| {
            format!("{context} sibling[{level}] must be a canonical Pasta scalar")
        })?;
        node = if direction == 0 {
            poseidon_pair(node, sibling)
        } else {
            poseidon_pair(sibling, node)
        };
        witness_nodes.push(scalar_to_repr_bytes(node));
    }
    let computed_root = scalar_to_repr_bytes(node);
    if computed_root != root_hint {
        return Err(format!("{context} does not prove the supplied root_hint"));
    }
    if !path.witness_nodes.is_empty() && path.witness_nodes != witness_nodes {
        return Err(format!(
            "{context} witness_nodes do not match the recomputed path"
        ));
    }
    Ok(ConfidentialMerklePathV2 {
        siblings: path.siblings.clone(),
        directions: path.directions.clone(),
        witness_nodes,
        root: computed_root,
    })
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Clone, Debug)]
struct ConfidentialTransferWitnessV2 {
    include_input_1: bool,
    include_output_1: bool,
    input_0_amount: u128,
    input_1_amount: u128,
    output_0_amount: u128,
    output_1_amount: u128,
    input_0_rho: [u8; 32],
    input_1_rho: [u8; 32],
    output_0_rho: [u8; 32],
    output_1_rho: [u8; 32],
    spend_scalar: [u8; 32],
    input_0_diversifier: [u8; 32],
    input_1_diversifier: [u8; 32],
    output_0_owner_tag: [u8; 32],
    output_1_owner_tag: [u8; 32],
    asset_tag: [u8; 32],
    chain_tag: [u8; 32],
    input_0_path: ConfidentialMerklePathV2,
    input_1_path: ConfidentialMerklePathV2,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Zeroize for ConfidentialTransferWitnessV2 {
    fn zeroize(&mut self) {
        self.include_input_1.zeroize();
        self.include_output_1.zeroize();
        self.input_0_amount.zeroize();
        self.input_1_amount.zeroize();
        self.output_0_amount.zeroize();
        self.output_1_amount.zeroize();
        self.input_0_rho.zeroize();
        self.input_1_rho.zeroize();
        self.output_0_rho.zeroize();
        self.output_1_rho.zeroize();
        self.spend_scalar.zeroize();
        self.input_0_diversifier.zeroize();
        self.input_1_diversifier.zeroize();
        self.output_0_owner_tag.zeroize();
        self.output_1_owner_tag.zeroize();
        self.asset_tag.zeroize();
        self.chain_tag.zeroize();
        self.input_0_path.zeroize();
        self.input_1_path.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Drop for ConfidentialTransferWitnessV2 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Clone, Default)]
pub(super) struct ConfidentialTransferCircuitV2<const DEPTH: usize> {
    witness: Option<ConfidentialTransferWitnessV2>,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl<const DEPTH: usize> Zeroize for ConfidentialTransferCircuitV2<DEPTH> {
    fn zeroize(&mut self) {
        if let Some(witness) = &mut self.witness {
            witness.zeroize();
        }
        self.witness = None;
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl<const DEPTH: usize> Drop for ConfidentialTransferCircuitV2<DEPTH> {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl<const DEPTH: usize> Circuit<Scalar> for ConfidentialTransferCircuitV2<DEPTH> {
    type Config = (
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // include_input_1
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // include_output_1
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_0_amount
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_1_amount
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // output_0_amount
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // output_1_amount
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_0_rho
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_1_rho
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // output_0_rho
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // output_1_rho
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // spend_scalar
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_0_diversifier
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_1_diversifier
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // output_0_owner_tag
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // output_1_owner_tag
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_0_derived_owner_tag
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_1_derived_owner_tag
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; 4], // note_owner_asset
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; 4], // note_rho_owner_asset
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // nullifier_asset_chain
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // nullifier_0_rho_asset_chain
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // nullifier_1_rho_asset_chain
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Instance>; 9],
        Selector,
    );
    type FloorPlanner = SimpleFloorPlanner;
    type Params = ();

    fn without_witnesses(&self) -> Self {
        Self::default()
    }

    fn configure(meta: &mut ConstraintSystem<Scalar>) -> Self::Config {
        let include_input_1 = meta.advice_column();
        let include_output_1 = meta.advice_column();
        let input_0_amount = meta.advice_column();
        let input_1_amount = meta.advice_column();
        let output_0_amount = meta.advice_column();
        let output_1_amount = meta.advice_column();
        let input_0_rho = meta.advice_column();
        let input_1_rho = meta.advice_column();
        let output_0_rho = meta.advice_column();
        let output_1_rho = meta.advice_column();
        let spend_scalar = meta.advice_column();
        let input_0_diversifier = meta.advice_column();
        let input_1_diversifier = meta.advice_column();
        let output_0_owner_tag = meta.advice_column();
        let output_1_owner_tag = meta.advice_column();
        let input_0_derived_owner_tag = meta.advice_column();
        let input_1_derived_owner_tag = meta.advice_column();
        let note_owner_asset = std::array::from_fn(|_| meta.advice_column());
        let note_rho_owner_asset = std::array::from_fn(|_| meta.advice_column());
        let nullifier_asset_chain = meta.advice_column();
        let nullifier_0_rho_asset_chain = meta.advice_column();
        let nullifier_1_rho_asset_chain = meta.advice_column();
        let input_0_siblings = std::array::from_fn(|_| meta.advice_column());
        let input_0_directions = std::array::from_fn(|_| meta.advice_column());
        let input_0_witness_nodes = std::array::from_fn(|_| meta.advice_column());
        let input_1_siblings = std::array::from_fn(|_| meta.advice_column());
        let input_1_directions = std::array::from_fn(|_| meta.advice_column());
        let input_1_witness_nodes = std::array::from_fn(|_| meta.advice_column());
        let instances = std::array::from_fn(|_| meta.instance_column());
        let selector = meta.selector();
        meta.create_gate("confidential_transfer_v2", |meta| {
            let enabled = meta.query_selector(selector);
            let in1_present = meta.query_advice(include_input_1, Rotation::cur());
            let out1_present = meta.query_advice(include_output_1, Rotation::cur());
            let in0_amt = meta.query_advice(input_0_amount, Rotation::cur());
            let in1_amt = meta.query_advice(input_1_amount, Rotation::cur());
            let out0_amt = meta.query_advice(output_0_amount, Rotation::cur());
            let out1_amt = meta.query_advice(output_1_amount, Rotation::cur());
            let in0_rho = meta.query_advice(input_0_rho, Rotation::cur());
            let in1_rho = meta.query_advice(input_1_rho, Rotation::cur());
            let out0_rho = meta.query_advice(output_0_rho, Rotation::cur());
            let out1_rho = meta.query_advice(output_1_rho, Rotation::cur());
            let sk = meta.query_advice(spend_scalar, Rotation::cur());
            let in0_diversifier = meta.query_advice(input_0_diversifier, Rotation::cur());
            let in1_diversifier = meta.query_advice(input_1_diversifier, Rotation::cur());
            let out0_owner = meta.query_advice(output_0_owner_tag, Rotation::cur());
            let out1_owner = meta.query_advice(output_1_owner_tag, Rotation::cur());
            let in0_owner = meta.query_advice(input_0_derived_owner_tag, Rotation::cur());
            let in1_owner = meta.query_advice(input_1_derived_owner_tag, Rotation::cur());
            let note_owner_asset_exprs = note_owner_asset
                .iter()
                .map(|column| meta.query_advice(*column, Rotation::cur()))
                .collect::<Vec<_>>();
            let note_rho_owner_asset_exprs = note_rho_owner_asset
                .iter()
                .map(|column| meta.query_advice(*column, Rotation::cur()))
                .collect::<Vec<_>>();
            let asset_chain_expr = meta.query_advice(nullifier_asset_chain, Rotation::cur());
            let nf0_rho_asset_chain =
                meta.query_advice(nullifier_0_rho_asset_chain, Rotation::cur());
            let nf1_rho_asset_chain =
                meta.query_advice(nullifier_1_rho_asset_chain, Rotation::cur());
            let cm_in0 = meta.query_instance(instances[0], Rotation::cur());
            let cm_in1 = meta.query_instance(instances[1], Rotation::cur());
            let nf0 = meta.query_instance(instances[2], Rotation::cur());
            let nf1 = meta.query_instance(instances[3], Rotation::cur());
            let cm_out0 = meta.query_instance(instances[4], Rotation::cur());
            let cm_out1 = meta.query_instance(instances[5], Rotation::cur());
            let root = meta.query_instance(instances[6], Rotation::cur());
            let asset_tag = meta.query_instance(instances[7], Rotation::cur());
            let chain_tag = meta.query_instance(instances[8], Rotation::cur());
            let one = halo2_proofs::plonk::Expression::Constant(Scalar::ONE);
            let zero = halo2_proofs::plonk::Expression::Constant(Scalar::ZERO);
            let poseidon_pair_expr =
                |lhs: halo2_proofs::plonk::Expression<Scalar>,
                 rhs: halo2_proofs::plonk::Expression<Scalar>| {
                    let lhs = lhs + halo2_proofs::plonk::Expression::Constant(Scalar::from(7u64));
                    let rhs = rhs + halo2_proofs::plonk::Expression::Constant(Scalar::from(13u64));
                    let lhs_sq = lhs.clone() * lhs.clone();
                    let lhs_fourth = lhs_sq.clone() * lhs_sq;
                    let rhs_sq = rhs.clone() * rhs.clone();
                    let rhs_fourth = rhs_sq.clone() * rhs_sq;
                    halo2_proofs::plonk::Expression::Constant(Scalar::from(2u64))
                        * (lhs_fourth * lhs)
                        + halo2_proofs::plonk::Expression::Constant(Scalar::from(3u64))
                            * (rhs_fourth * rhs)
                };
            let in0_commit_expr =
                poseidon_pair_expr(in0_amt.clone(), note_rho_owner_asset_exprs[0].clone());
            let in1_commit_raw =
                poseidon_pair_expr(in1_amt.clone(), note_rho_owner_asset_exprs[1].clone());
            let out0_commit_expr =
                poseidon_pair_expr(out0_amt.clone(), note_rho_owner_asset_exprs[2].clone());
            let out1_commit_raw =
                poseidon_pair_expr(out1_amt.clone(), note_rho_owner_asset_exprs[3].clone());
            let nf0_expr = poseidon_pair_expr(sk.clone(), nf0_rho_asset_chain.clone());
            let nf1_raw = poseidon_pair_expr(sk.clone(), nf1_rho_asset_chain.clone());
            let mut constraints = vec![
                enabled.clone() * in1_present.clone() * (in1_present.clone() - one.clone()),
                enabled.clone() * out1_present.clone() * (out1_present.clone() - one.clone()),
                enabled.clone()
                    * (in0_amt.clone() + in1_present.clone() * in1_amt.clone()
                        - (out0_amt.clone() + out1_present.clone() * out1_amt.clone())),
                enabled.clone()
                    * (in0_owner.clone() - poseidon_pair_expr(sk.clone(), in0_diversifier)),
                enabled.clone()
                    * (in1_owner.clone() - poseidon_pair_expr(sk.clone(), in1_diversifier)),
                enabled.clone()
                    * (note_owner_asset_exprs[0].clone()
                        - poseidon_pair_expr(in0_owner.clone(), asset_tag.clone())),
                enabled.clone()
                    * (note_owner_asset_exprs[1].clone()
                        - poseidon_pair_expr(in1_owner.clone(), asset_tag.clone())),
                enabled.clone()
                    * (note_owner_asset_exprs[2].clone()
                        - poseidon_pair_expr(out0_owner, asset_tag.clone())),
                enabled.clone()
                    * (note_owner_asset_exprs[3].clone()
                        - poseidon_pair_expr(out1_owner, asset_tag.clone())),
                enabled.clone()
                    * (note_rho_owner_asset_exprs[0].clone()
                        - poseidon_pair_expr(in0_rho.clone(), note_owner_asset_exprs[0].clone())),
                enabled.clone()
                    * (note_rho_owner_asset_exprs[1].clone()
                        - poseidon_pair_expr(in1_rho.clone(), note_owner_asset_exprs[1].clone())),
                enabled.clone()
                    * (note_rho_owner_asset_exprs[2].clone()
                        - poseidon_pair_expr(out0_rho, note_owner_asset_exprs[2].clone())),
                enabled.clone()
                    * (note_rho_owner_asset_exprs[3].clone()
                        - poseidon_pair_expr(out1_rho, note_owner_asset_exprs[3].clone())),
                enabled.clone()
                    * (asset_chain_expr.clone()
                        - poseidon_pair_expr(asset_tag.clone(), chain_tag.clone())),
                enabled.clone()
                    * (nf0_rho_asset_chain.clone()
                        - poseidon_pair_expr(in0_rho.clone(), asset_chain_expr.clone())),
                enabled.clone()
                    * (nf1_rho_asset_chain.clone()
                        - poseidon_pair_expr(in1_rho.clone(), asset_chain_expr)),
                enabled.clone() * (in0_commit_expr.clone() - cm_in0.clone()),
                enabled.clone() * (cm_in1.clone() - in1_present.clone() * in1_commit_raw),
                enabled.clone() * (out0_commit_expr - cm_out0.clone()),
                enabled.clone() * (cm_out1.clone() - out1_present.clone() * out1_commit_raw),
                enabled.clone() * (nf0_expr - nf0.clone()),
                enabled.clone() * (nf1.clone() - in1_present.clone() * nf1_raw),
            ];
            let mut input_0_prev = cm_in0;
            for i in 0..DEPTH {
                let sibling = meta.query_advice(input_0_siblings[i], Rotation::cur());
                let direction = meta.query_advice(input_0_directions[i], Rotation::cur());
                let witness = meta.query_advice(input_0_witness_nodes[i], Rotation::cur());
                constraints
                    .push(enabled.clone() * direction.clone() * (direction.clone() - one.clone()));
                let forward = poseidon_pair_expr(input_0_prev.clone(), sibling.clone());
                let reverse = poseidon_pair_expr(sibling, input_0_prev.clone());
                constraints.push(
                    enabled.clone()
                        * (witness.clone()
                            - ((one.clone() - direction.clone()) * forward + direction * reverse)),
                );
                input_0_prev = witness;
            }
            constraints.push(enabled.clone() * (input_0_prev - root.clone()));
            let mut input_1_prev = cm_in1;
            for i in 0..DEPTH {
                let sibling = meta.query_advice(input_1_siblings[i], Rotation::cur());
                let direction = meta.query_advice(input_1_directions[i], Rotation::cur());
                let witness = meta.query_advice(input_1_witness_nodes[i], Rotation::cur());
                constraints
                    .push(enabled.clone() * direction.clone() * (direction.clone() - one.clone()));
                let forward = poseidon_pair_expr(input_1_prev.clone(), sibling.clone());
                let reverse = poseidon_pair_expr(sibling, input_1_prev.clone());
                constraints.push(
                    enabled.clone()
                        * (witness.clone()
                            - ((one.clone() - direction.clone()) * forward + direction * reverse)),
                );
                input_1_prev = witness;
            }
            constraints.push(enabled * (input_1_prev - root));
            constraints.push(zero);
            constraints
        });
        (
            include_input_1,
            include_output_1,
            input_0_amount,
            input_1_amount,
            output_0_amount,
            output_1_amount,
            input_0_rho,
            input_1_rho,
            output_0_rho,
            output_1_rho,
            spend_scalar,
            input_0_diversifier,
            input_1_diversifier,
            output_0_owner_tag,
            output_1_owner_tag,
            input_0_derived_owner_tag,
            input_1_derived_owner_tag,
            note_owner_asset,
            note_rho_owner_asset,
            nullifier_asset_chain,
            nullifier_0_rho_asset_chain,
            nullifier_1_rho_asset_chain,
            input_0_siblings,
            input_0_directions,
            input_0_witness_nodes,
            input_1_siblings,
            input_1_directions,
            input_1_witness_nodes,
            instances,
            selector,
        )
    }

    #[allow(clippy::too_many_lines)]
    fn synthesize(
        &self,
        cfg: Self::Config,
        mut layouter: impl Layouter<Scalar>,
    ) -> Result<(), PlonkError> {
        let (
            include_input_1,
            include_output_1,
            input_0_amount,
            input_1_amount,
            output_0_amount,
            output_1_amount,
            input_0_rho,
            input_1_rho,
            output_0_rho,
            output_1_rho,
            spend_scalar,
            input_0_diversifier,
            input_1_diversifier,
            output_0_owner_tag,
            output_1_owner_tag,
            input_0_derived_owner_tag,
            input_1_derived_owner_tag,
            note_owner_asset,
            note_rho_owner_asset,
            nullifier_asset_chain,
            nullifier_0_rho_asset_chain,
            nullifier_1_rho_asset_chain,
            input_0_siblings,
            input_0_directions,
            input_0_witness_nodes,
            input_1_siblings,
            input_1_directions,
            input_1_witness_nodes,
            _instances,
            selector,
        ) = cfg;
        let witness = self.witness.clone();
        layouter.assign_region(
            || "confidential_transfer_v2",
            |mut region| {
                selector.enable(&mut region, 0)?;
                let scalar_or_unknown = |value: Option<[u8; 32]>| {
                    value
                        .and_then(scalar_from_repr)
                        .map_or(Value::unknown(), Value::known)
                };
                let amount_or_unknown = |value: Option<u128>| {
                    value
                        .map(scalar_from_u128)
                        .map_or(Value::unknown(), Value::known)
                };
                let bool_or_unknown = |value: Option<bool>| {
                    value
                        .map(|flag| if flag { Scalar::ONE } else { Scalar::ZERO })
                        .map_or(Value::unknown(), Value::known)
                };
                let poseidon_bytes = |lhs: [u8; 32], rhs: [u8; 32]| {
                    let lhs = scalar_from_repr(lhs)?;
                    let rhs = scalar_from_repr(rhs)?;
                    Some(scalar_to_repr_bytes(poseidon_pair(lhs, rhs)))
                };
                let rho_scalar_bytes = |rho: [u8; 32]| {
                    scalar_to_repr_bytes(hash_to_scalar(b"iroha.confidential.v2.note_rho", &[&rho]))
                };
                let derived_owner_tag =
                    |value: &ConfidentialTransferWitnessV2, diversifier: [u8; 32]| {
                        poseidon_bytes(value.spend_scalar, diversifier)
                    };
                let owner_tag_for_note =
                    |value: &ConfidentialTransferWitnessV2, index: usize| match index {
                        0 => derived_owner_tag(value, value.input_0_diversifier),
                        1 => derived_owner_tag(value, value.input_1_diversifier),
                        2 => Some(value.output_0_owner_tag),
                        3 => Some(value.output_1_owner_tag),
                        _ => None,
                    };
                let rho_for_note =
                    |value: &ConfidentialTransferWitnessV2, index: usize| -> Option<[u8; 32]> {
                        match index {
                            0 => Some(value.input_0_rho),
                            1 => Some(value.input_1_rho),
                            2 => Some(value.output_0_rho),
                            3 => Some(value.output_1_rho),
                            _ => None,
                        }
                    };
                let note_owner_asset_value =
                    |value: &ConfidentialTransferWitnessV2, index: usize| {
                        poseidon_bytes(owner_tag_for_note(value, index)?, value.asset_tag)
                    };
                let note_rho_owner_asset_value =
                    |value: &ConfidentialTransferWitnessV2, index: usize| {
                        poseidon_bytes(
                            rho_scalar_bytes(rho_for_note(value, index)?),
                            note_owner_asset_value(value, index)?,
                        )
                    };
                let nullifier_asset_chain_value = |value: &ConfidentialTransferWitnessV2| {
                    poseidon_bytes(value.asset_tag, value.chain_tag)
                };
                super::assign_advice_compat(
                    &mut region,
                    || "include_input_1",
                    include_input_1,
                    0,
                    || bool_or_unknown(witness.as_ref().map(|value| value.include_input_1)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "include_output_1",
                    include_output_1,
                    0,
                    || bool_or_unknown(witness.as_ref().map(|value| value.include_output_1)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_0_amount",
                    input_0_amount,
                    0,
                    || amount_or_unknown(witness.as_ref().map(|value| value.input_0_amount)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_1_amount",
                    input_1_amount,
                    0,
                    || amount_or_unknown(witness.as_ref().map(|value| value.input_1_amount)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "output_0_amount",
                    output_0_amount,
                    0,
                    || amount_or_unknown(witness.as_ref().map(|value| value.output_0_amount)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "output_1_amount",
                    output_1_amount,
                    0,
                    || amount_or_unknown(witness.as_ref().map(|value| value.output_1_amount)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_0_rho",
                    input_0_rho,
                    0,
                    || {
                        scalar_or_unknown(witness.as_ref().map(|value| {
                            scalar_to_repr_bytes(hash_to_scalar(
                                b"iroha.confidential.v2.note_rho",
                                &[&value.input_0_rho],
                            ))
                        }))
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_1_rho",
                    input_1_rho,
                    0,
                    || {
                        scalar_or_unknown(witness.as_ref().map(|value| {
                            scalar_to_repr_bytes(hash_to_scalar(
                                b"iroha.confidential.v2.note_rho",
                                &[&value.input_1_rho],
                            ))
                        }))
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "output_0_rho",
                    output_0_rho,
                    0,
                    || {
                        scalar_or_unknown(witness.as_ref().map(|value| {
                            scalar_to_repr_bytes(hash_to_scalar(
                                b"iroha.confidential.v2.note_rho",
                                &[&value.output_0_rho],
                            ))
                        }))
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "output_1_rho",
                    output_1_rho,
                    0,
                    || {
                        scalar_or_unknown(witness.as_ref().map(|value| {
                            scalar_to_repr_bytes(hash_to_scalar(
                                b"iroha.confidential.v2.note_rho",
                                &[&value.output_1_rho],
                            ))
                        }))
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "spend_scalar",
                    spend_scalar,
                    0,
                    || scalar_or_unknown(witness.as_ref().map(|value| value.spend_scalar)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_0_diversifier",
                    input_0_diversifier,
                    0,
                    || scalar_or_unknown(witness.as_ref().map(|value| value.input_0_diversifier)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_1_diversifier",
                    input_1_diversifier,
                    0,
                    || scalar_or_unknown(witness.as_ref().map(|value| value.input_1_diversifier)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "output_0_owner_tag",
                    output_0_owner_tag,
                    0,
                    || scalar_or_unknown(witness.as_ref().map(|value| value.output_0_owner_tag)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "output_1_owner_tag",
                    output_1_owner_tag,
                    0,
                    || scalar_or_unknown(witness.as_ref().map(|value| value.output_1_owner_tag)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_0_derived_owner_tag",
                    input_0_derived_owner_tag,
                    0,
                    || {
                        scalar_or_unknown(
                            witness.as_ref().and_then(|value| {
                                derived_owner_tag(value, value.input_0_diversifier)
                            }),
                        )
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_1_derived_owner_tag",
                    input_1_derived_owner_tag,
                    0,
                    || {
                        scalar_or_unknown(
                            witness.as_ref().and_then(|value| {
                                derived_owner_tag(value, value.input_1_diversifier)
                            }),
                        )
                    },
                )?;
                for note_index in 0..4 {
                    super::assign_advice_compat(
                        &mut region,
                        || format!("note_owner_asset_{note_index}"),
                        note_owner_asset[note_index],
                        0,
                        || {
                            scalar_or_unknown(
                                witness
                                    .as_ref()
                                    .and_then(|value| note_owner_asset_value(value, note_index)),
                            )
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("note_rho_owner_asset_{note_index}"),
                        note_rho_owner_asset[note_index],
                        0,
                        || {
                            scalar_or_unknown(
                                witness.as_ref().and_then(|value| {
                                    note_rho_owner_asset_value(value, note_index)
                                }),
                            )
                        },
                    )?;
                }
                super::assign_advice_compat(
                    &mut region,
                    || "nullifier_asset_chain",
                    nullifier_asset_chain,
                    0,
                    || scalar_or_unknown(witness.as_ref().and_then(nullifier_asset_chain_value)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "nullifier_0_rho_asset_chain",
                    nullifier_0_rho_asset_chain,
                    0,
                    || {
                        scalar_or_unknown(witness.as_ref().and_then(|value| {
                            poseidon_bytes(
                                rho_scalar_bytes(value.input_0_rho),
                                nullifier_asset_chain_value(value)?,
                            )
                        }))
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "nullifier_1_rho_asset_chain",
                    nullifier_1_rho_asset_chain,
                    0,
                    || {
                        scalar_or_unknown(witness.as_ref().and_then(|value| {
                            poseidon_bytes(
                                rho_scalar_bytes(value.input_1_rho),
                                nullifier_asset_chain_value(value)?,
                            )
                        }))
                    },
                )?;
                for index in 0..DEPTH {
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_0_sibling_{index}"),
                        input_0_siblings[index],
                        0,
                        || {
                            scalar_or_unknown(
                                witness.as_ref().and_then(|value| {
                                    value.input_0_path.siblings.get(index).copied()
                                }),
                            )
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_0_direction_{index}"),
                        input_0_directions[index],
                        0,
                        || {
                            witness
                                .as_ref()
                                .and_then(|value| value.input_0_path.directions.get(index).copied())
                                .map(|flag| if flag == 0 { Scalar::ZERO } else { Scalar::ONE })
                                .map_or(Value::unknown(), Value::known)
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_0_witness_{index}"),
                        input_0_witness_nodes[index],
                        0,
                        || {
                            scalar_or_unknown(witness.as_ref().and_then(|value| {
                                value.input_0_path.witness_nodes.get(index).copied()
                            }))
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_1_sibling_{index}"),
                        input_1_siblings[index],
                        0,
                        || {
                            scalar_or_unknown(
                                witness.as_ref().and_then(|value| {
                                    value.input_1_path.siblings.get(index).copied()
                                }),
                            )
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_1_direction_{index}"),
                        input_1_directions[index],
                        0,
                        || {
                            witness
                                .as_ref()
                                .and_then(|value| value.input_1_path.directions.get(index).copied())
                                .map(|flag| if flag == 0 { Scalar::ZERO } else { Scalar::ONE })
                                .map_or(Value::unknown(), Value::known)
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_1_witness_{index}"),
                        input_1_witness_nodes[index],
                        0,
                        || {
                            scalar_or_unknown(witness.as_ref().and_then(|value| {
                                value.input_1_path.witness_nodes.get(index).copied()
                            }))
                        },
                    )?;
                }
                Ok(())
            },
        )
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Clone, Debug)]
struct KagemushaTopUpShieldWitnessV2 {
    amount: u128,
    asset_scale: u32,
    leaf_index: u32,
    rho: [u8; 32],
    spend_scalar: [u8; 32],
    diversifier: [u8; 32],
    asset_tag: [u8; 32],
    chain_tag: [u8; 32],
    payer_tag: [u8; 32],
    operation_tag: [u8; 32],
    zero_path: ConfidentialMerklePathV2,
    output_nodes: Vec<[u8; 32]>,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Zeroize for KagemushaTopUpShieldWitnessV2 {
    fn zeroize(&mut self) {
        self.amount.zeroize();
        self.asset_scale.zeroize();
        self.leaf_index.zeroize();
        self.rho.zeroize();
        self.spend_scalar.zeroize();
        self.diversifier.zeroize();
        self.asset_tag.zeroize();
        self.chain_tag.zeroize();
        self.payer_tag.zeroize();
        self.operation_tag.zeroize();
        self.zero_path.zeroize();
        self.output_nodes.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Drop for KagemushaTopUpShieldWitnessV2 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Clone, Default)]
struct KagemushaTopUpShieldCircuitV2<const DEPTH: usize> {
    witness: Option<KagemushaTopUpShieldWitnessV2>,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl<const DEPTH: usize> Zeroize for KagemushaTopUpShieldCircuitV2<DEPTH> {
    fn zeroize(&mut self) {
        if let Some(witness) = &mut self.witness {
            witness.zeroize();
        }
        self.witness = None;
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl<const DEPTH: usize> Drop for KagemushaTopUpShieldCircuitV2<DEPTH> {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Clone)]
struct KagemushaTopUpShieldConfigV2 {
    amount: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    amount_inverse: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    output_commitment_inverse: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    spend_nullifier_inverse: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    note_field_difference_inverse: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    initial_root_inverse: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    finalized_root_inverse: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    root_difference_inverse: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    asset_scale: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    leaf_index: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    rho: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    spend_scalar: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    diversifier: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    owner_tag: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    owner_asset: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    rho_owner_asset: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    asset_chain: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    rho_asset_chain: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    payer_tag: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    operation_tag: halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
    siblings: Vec<halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>>,
    directions: Vec<halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>>,
    zero_nodes: Vec<halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>>,
    output_nodes: Vec<halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>>,
    index_quotients: Vec<halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>>,
    selector: Selector,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl<const DEPTH: usize> Circuit<Scalar> for KagemushaTopUpShieldCircuitV2<DEPTH> {
    type Config = KagemushaTopUpShieldConfigV2;
    type FloorPlanner = SimpleFloorPlanner;
    type Params = ();

    fn without_witnesses(&self) -> Self {
        Self::default()
    }

    fn configure(meta: &mut ConstraintSystem<Scalar>) -> Self::Config {
        let amount = meta.advice_column();
        let amount_inverse = meta.advice_column();
        let output_commitment_inverse = meta.advice_column();
        let spend_nullifier_inverse = meta.advice_column();
        let note_field_difference_inverse = meta.advice_column();
        let initial_root_inverse = meta.advice_column();
        let finalized_root_inverse = meta.advice_column();
        let root_difference_inverse = meta.advice_column();
        let asset_scale = meta.advice_column();
        let leaf_index = meta.advice_column();
        let rho = meta.advice_column();
        let spend_scalar = meta.advice_column();
        let diversifier = meta.advice_column();
        let owner_tag = meta.advice_column();
        let owner_asset = meta.advice_column();
        let rho_owner_asset = meta.advice_column();
        let asset_chain = meta.advice_column();
        let rho_asset_chain = meta.advice_column();
        let payer_tag = meta.advice_column();
        let operation_tag = meta.advice_column();
        let siblings = (0..DEPTH).map(|_| meta.advice_column()).collect::<Vec<_>>();
        let directions = (0..DEPTH).map(|_| meta.advice_column()).collect::<Vec<_>>();
        let zero_nodes = (0..DEPTH).map(|_| meta.advice_column()).collect::<Vec<_>>();
        let output_nodes = (0..DEPTH).map(|_| meta.advice_column()).collect::<Vec<_>>();
        let index_quotients = (0..=DEPTH)
            .map(|_| meta.advice_column())
            .collect::<Vec<_>>();
        let instances: [halo2_proofs::plonk::Column<halo2_proofs::plonk::Instance>; 11] =
            std::array::from_fn(|_| meta.instance_column());
        let selector = meta.selector();

        let gate_siblings = siblings.clone();
        let gate_directions = directions.clone();
        let gate_zero_nodes = zero_nodes.clone();
        let gate_output_nodes = output_nodes.clone();
        let gate_index_quotients = index_quotients.clone();
        meta.create_gate("kagemusha_topup_shield_v2", move |meta| {
            let enabled = meta.query_selector(selector);
            let amount_value = meta.query_advice(amount, Rotation::cur());
            let amount_inverse_value = meta.query_advice(amount_inverse, Rotation::cur());
            let output_commitment_inverse_value =
                meta.query_advice(output_commitment_inverse, Rotation::cur());
            let spend_nullifier_inverse_value =
                meta.query_advice(spend_nullifier_inverse, Rotation::cur());
            let note_field_difference_inverse_value =
                meta.query_advice(note_field_difference_inverse, Rotation::cur());
            let initial_root_inverse_value =
                meta.query_advice(initial_root_inverse, Rotation::cur());
            let finalized_root_inverse_value =
                meta.query_advice(finalized_root_inverse, Rotation::cur());
            let root_difference_inverse_value =
                meta.query_advice(root_difference_inverse, Rotation::cur());
            let scale_value = meta.query_advice(asset_scale, Rotation::cur());
            let leaf_index_value = meta.query_advice(leaf_index, Rotation::cur());
            let rho_value = meta.query_advice(rho, Rotation::cur());
            let spend_value = meta.query_advice(spend_scalar, Rotation::cur());
            let diversifier_value = meta.query_advice(diversifier, Rotation::cur());
            let owner_value = meta.query_advice(owner_tag, Rotation::cur());
            let owner_asset_value = meta.query_advice(owner_asset, Rotation::cur());
            let rho_owner_asset_value = meta.query_advice(rho_owner_asset, Rotation::cur());
            let asset_chain_value = meta.query_advice(asset_chain, Rotation::cur());
            let rho_asset_chain_value = meta.query_advice(rho_asset_chain, Rotation::cur());
            let payer_value = meta.query_advice(payer_tag, Rotation::cur());
            let operation_value = meta.query_advice(operation_tag, Rotation::cur());
            let public = instances.map(|column| meta.query_instance(column, Rotation::cur()));
            let one = halo2_proofs::plonk::Expression::Constant(Scalar::ONE);
            let two = halo2_proofs::plonk::Expression::Constant(Scalar::from(2u64));
            let poseidon =
                |lhs: halo2_proofs::plonk::Expression<Scalar>,
                 rhs: halo2_proofs::plonk::Expression<Scalar>| {
                    let lhs = lhs + halo2_proofs::plonk::Expression::Constant(Scalar::from(7u64));
                    let rhs = rhs + halo2_proofs::plonk::Expression::Constant(Scalar::from(13u64));
                    let lhs_sq = lhs.clone() * lhs.clone();
                    let lhs_fourth = lhs_sq.clone() * lhs_sq;
                    let rhs_sq = rhs.clone() * rhs.clone();
                    let rhs_fourth = rhs_sq.clone() * rhs_sq;
                    halo2_proofs::plonk::Expression::Constant(Scalar::from(2u64))
                        * (lhs_fourth * lhs)
                        + halo2_proofs::plonk::Expression::Constant(Scalar::from(3u64))
                            * (rhs_fourth * rhs)
                };

            let mut constraints = vec![
                enabled.clone() * (amount_value.clone() * amount_inverse_value - one.clone()),
                enabled.clone()
                    * (public[0].clone() * output_commitment_inverse_value - one.clone()),
                enabled.clone() * (public[1].clone() * spend_nullifier_inverse_value - one.clone()),
                enabled.clone()
                    * ((public[0].clone() - public[1].clone())
                        * note_field_difference_inverse_value
                        - one.clone()),
                enabled.clone() * (public[2].clone() * initial_root_inverse_value - one.clone()),
                enabled.clone() * (public[3].clone() * finalized_root_inverse_value - one.clone()),
                enabled.clone()
                    * ((public[3].clone() - public[2].clone()) * root_difference_inverse_value
                        - one.clone()),
                enabled.clone() * (amount_value.clone() - public[4].clone()),
                enabled.clone() * (scale_value - public[5].clone()),
                enabled.clone() * (leaf_index_value - public[6].clone()),
                enabled.clone() * (payer_value - public[9].clone()),
                enabled.clone() * (operation_value - public[10].clone()),
                enabled.clone()
                    * (owner_value.clone() - poseidon(spend_value.clone(), diversifier_value)),
                enabled.clone()
                    * (owner_asset_value.clone() - poseidon(owner_value, public[7].clone())),
                enabled.clone()
                    * (rho_owner_asset_value.clone()
                        - poseidon(rho_value.clone(), owner_asset_value)),
                enabled.clone()
                    * (public[0].clone() - poseidon(amount_value, rho_owner_asset_value)),
                enabled.clone()
                    * (asset_chain_value.clone() - poseidon(public[7].clone(), public[8].clone())),
                enabled.clone()
                    * (rho_asset_chain_value.clone() - poseidon(rho_value, asset_chain_value)),
                enabled.clone()
                    * (public[1].clone() - poseidon(spend_value, rho_asset_chain_value)),
                enabled.clone()
                    * (meta.query_advice(gate_index_quotients[0], Rotation::cur())
                        - public[6].clone()),
            ];

            let mut zero_previous = halo2_proofs::plonk::Expression::Constant(Scalar::ZERO);
            let mut output_previous = public[0].clone();
            for level in 0..DEPTH {
                let sibling = meta.query_advice(gate_siblings[level], Rotation::cur());
                let direction = meta.query_advice(gate_directions[level], Rotation::cur());
                let zero_node = meta.query_advice(gate_zero_nodes[level], Rotation::cur());
                let output_node = meta.query_advice(gate_output_nodes[level], Rotation::cur());
                let index_current = meta.query_advice(gate_index_quotients[level], Rotation::cur());
                let index_next =
                    meta.query_advice(gate_index_quotients[level + 1], Rotation::cur());
                constraints
                    .push(enabled.clone() * direction.clone() * (direction.clone() - one.clone()));
                constraints.push(
                    enabled.clone()
                        * (index_current - direction.clone() - two.clone() * index_next),
                );
                let zero_forward = poseidon(zero_previous.clone(), sibling.clone());
                let zero_reverse = poseidon(sibling.clone(), zero_previous.clone());
                constraints.push(
                    enabled.clone()
                        * (zero_node.clone()
                            - ((one.clone() - direction.clone()) * zero_forward
                                + direction.clone() * zero_reverse)),
                );
                let output_forward = poseidon(output_previous.clone(), sibling.clone());
                let output_reverse = poseidon(sibling, output_previous.clone());
                constraints.push(
                    enabled.clone()
                        * (output_node.clone()
                            - ((one.clone() - direction.clone()) * output_forward
                                + direction * output_reverse)),
                );
                zero_previous = zero_node;
                output_previous = output_node;
            }
            constraints.push(
                enabled.clone() * meta.query_advice(gate_index_quotients[DEPTH], Rotation::cur()),
            );
            constraints.push(enabled.clone() * (zero_previous - public[2].clone()));
            constraints.push(enabled * (output_previous - public[3].clone()));
            constraints
        });

        KagemushaTopUpShieldConfigV2 {
            amount,
            amount_inverse,
            output_commitment_inverse,
            spend_nullifier_inverse,
            note_field_difference_inverse,
            initial_root_inverse,
            finalized_root_inverse,
            root_difference_inverse,
            asset_scale,
            leaf_index,
            rho,
            spend_scalar,
            diversifier,
            owner_tag,
            owner_asset,
            rho_owner_asset,
            asset_chain,
            rho_asset_chain,
            payer_tag,
            operation_tag,
            siblings,
            directions,
            zero_nodes,
            output_nodes,
            index_quotients,
            selector,
        }
    }

    fn synthesize(
        &self,
        config: Self::Config,
        mut layouter: impl Layouter<Scalar>,
    ) -> Result<(), PlonkError> {
        let witness = self.witness.clone();
        layouter.assign_region(
            || "kagemusha_topup_shield_v2",
            |mut region| {
                config.selector.enable(&mut region, 0)?;
                let scalar_value = |value: Option<[u8; 32]>| {
                    value
                        .and_then(scalar_from_repr)
                        .map_or(Value::unknown(), Value::known)
                };
                let amount_value = witness.as_ref().map(|value| scalar_from_u128(value.amount));
                let rho_value = witness
                    .as_ref()
                    .map(|value| hash_to_scalar(b"iroha.confidential.v2.note_rho", &[&value.rho]));
                let owner_value = witness.as_ref().and_then(|value| {
                    Some(poseidon_pair(
                        scalar_from_repr(value.spend_scalar)?,
                        scalar_from_repr(value.diversifier)?,
                    ))
                });
                let owner_asset_value = witness.as_ref().and_then(|value| {
                    Some(poseidon_pair(
                        owner_value?,
                        scalar_from_repr(value.asset_tag)?,
                    ))
                });
                let rho_owner_asset_value = witness
                    .as_ref()
                    .and_then(|_| Some(poseidon_pair(rho_value?, owner_asset_value?)));
                let asset_chain_value = witness.as_ref().and_then(|value| {
                    Some(poseidon_pair(
                        scalar_from_repr(value.asset_tag)?,
                        scalar_from_repr(value.chain_tag)?,
                    ))
                });
                let rho_asset_chain_value = witness
                    .as_ref()
                    .and_then(|_| Some(poseidon_pair(rho_value?, asset_chain_value?)));
                let output_commitment_value = witness
                    .as_ref()
                    .and_then(|_| Some(poseidon_pair(amount_value?, rho_owner_asset_value?)));
                let spend_nullifier_value = witness.as_ref().and_then(|value| {
                    Some(poseidon_pair(
                        scalar_from_repr(value.spend_scalar)?,
                        rho_asset_chain_value?,
                    ))
                });
                let note_field_difference_value = witness
                    .as_ref()
                    .and_then(|_| Some(output_commitment_value? - spend_nullifier_value?));
                let initial_root_value = witness
                    .as_ref()
                    .and_then(|value| scalar_from_repr(value.zero_path.root));
                let finalized_root_value = witness.as_ref().and_then(|value| {
                    value
                        .output_nodes
                        .last()
                        .copied()
                        .and_then(scalar_from_repr)
                });
                let root_difference_value = witness
                    .as_ref()
                    .and_then(|_| Some(finalized_root_value? - initial_root_value?));
                let inverse =
                    |value: Option<Scalar>| value.and_then(|value| Option::from(value.invert()));
                let assign_scalar = |region: &mut halo2_proofs::circuit::Region<'_, Scalar>,
                                     label: &'static str,
                                     column,
                                     value: Option<Scalar>|
                 -> Result<(), PlonkError> {
                    super::assign_advice_compat(
                        region,
                        || label,
                        column,
                        0,
                        || value.map_or(Value::unknown(), Value::known),
                    )
                    .map(|_| ())
                };
                assign_scalar(&mut region, "amount", config.amount, amount_value)?;
                assign_scalar(
                    &mut region,
                    "amount_inverse",
                    config.amount_inverse,
                    inverse(amount_value),
                )?;
                assign_scalar(
                    &mut region,
                    "output_commitment_inverse",
                    config.output_commitment_inverse,
                    inverse(output_commitment_value),
                )?;
                assign_scalar(
                    &mut region,
                    "spend_nullifier_inverse",
                    config.spend_nullifier_inverse,
                    inverse(spend_nullifier_value),
                )?;
                assign_scalar(
                    &mut region,
                    "note_field_difference_inverse",
                    config.note_field_difference_inverse,
                    inverse(note_field_difference_value),
                )?;
                assign_scalar(
                    &mut region,
                    "initial_root_inverse",
                    config.initial_root_inverse,
                    inverse(initial_root_value),
                )?;
                assign_scalar(
                    &mut region,
                    "finalized_root_inverse",
                    config.finalized_root_inverse,
                    inverse(finalized_root_value),
                )?;
                assign_scalar(
                    &mut region,
                    "root_difference_inverse",
                    config.root_difference_inverse,
                    inverse(root_difference_value),
                )?;
                assign_scalar(
                    &mut region,
                    "asset_scale",
                    config.asset_scale,
                    witness
                        .as_ref()
                        .map(|value| Scalar::from(u64::from(value.asset_scale))),
                )?;
                assign_scalar(
                    &mut region,
                    "leaf_index",
                    config.leaf_index,
                    witness
                        .as_ref()
                        .map(|value| Scalar::from(u64::from(value.leaf_index))),
                )?;
                assign_scalar(&mut region, "rho", config.rho, rho_value)?;
                super::assign_advice_compat(
                    &mut region,
                    || "spend_scalar",
                    config.spend_scalar,
                    0,
                    || scalar_value(witness.as_ref().map(|value| value.spend_scalar)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "diversifier",
                    config.diversifier,
                    0,
                    || scalar_value(witness.as_ref().map(|value| value.diversifier)),
                )?;
                assign_scalar(&mut region, "owner_tag", config.owner_tag, owner_value)?;
                assign_scalar(
                    &mut region,
                    "owner_asset",
                    config.owner_asset,
                    owner_asset_value,
                )?;
                assign_scalar(
                    &mut region,
                    "rho_owner_asset",
                    config.rho_owner_asset,
                    rho_owner_asset_value,
                )?;
                assign_scalar(
                    &mut region,
                    "asset_chain",
                    config.asset_chain,
                    asset_chain_value,
                )?;
                assign_scalar(
                    &mut region,
                    "rho_asset_chain",
                    config.rho_asset_chain,
                    rho_asset_chain_value,
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "payer_tag",
                    config.payer_tag,
                    0,
                    || scalar_value(witness.as_ref().map(|value| value.payer_tag)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "operation_tag",
                    config.operation_tag,
                    0,
                    || scalar_value(witness.as_ref().map(|value| value.operation_tag)),
                )?;

                for level in 0..DEPTH {
                    super::assign_advice_compat(
                        &mut region,
                        || format!("sibling_{level}"),
                        config.siblings[level],
                        0,
                        || {
                            scalar_value(
                                witness
                                    .as_ref()
                                    .and_then(|value| value.zero_path.siblings.get(level).copied()),
                            )
                        },
                    )?;
                    assign_scalar(
                        &mut region,
                        "direction",
                        config.directions[level],
                        witness.as_ref().and_then(|value| {
                            value
                                .zero_path
                                .directions
                                .get(level)
                                .map(|direction| Scalar::from(u64::from(*direction)))
                        }),
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("zero_node_{level}"),
                        config.zero_nodes[level],
                        0,
                        || {
                            scalar_value(witness.as_ref().and_then(|value| {
                                value.zero_path.witness_nodes.get(level).copied()
                            }))
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("output_node_{level}"),
                        config.output_nodes[level],
                        0,
                        || {
                            scalar_value(
                                witness
                                    .as_ref()
                                    .and_then(|value| value.output_nodes.get(level).copied()),
                            )
                        },
                    )?;
                }
                for level in 0..=DEPTH {
                    assign_scalar(
                        &mut region,
                        "index_quotient",
                        config.index_quotients[level],
                        witness
                            .as_ref()
                            .map(|value| Scalar::from(u64::from(value.leaf_index >> level))),
                    )?;
                }
                Ok(())
            },
        )
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Clone, Debug)]
struct ConfidentialUnshieldWitnessV2 {
    include_input_1: bool,
    input_0_amount: u128,
    input_1_amount: u128,
    input_0_rho: [u8; 32],
    input_1_rho: [u8; 32],
    spend_scalar: [u8; 32],
    input_0_diversifier: [u8; 32],
    input_1_diversifier: [u8; 32],
    input_0_path: ConfidentialMerklePathV2,
    input_1_path: ConfidentialMerklePathV2,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Zeroize for ConfidentialUnshieldWitnessV2 {
    fn zeroize(&mut self) {
        self.include_input_1.zeroize();
        self.input_0_amount.zeroize();
        self.input_1_amount.zeroize();
        self.input_0_rho.zeroize();
        self.input_1_rho.zeroize();
        self.spend_scalar.zeroize();
        self.input_0_diversifier.zeroize();
        self.input_1_diversifier.zeroize();
        self.input_0_path.zeroize();
        self.input_1_path.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Drop for ConfidentialUnshieldWitnessV2 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Clone, Default)]
pub(super) struct ConfidentialUnshieldCircuitV2<const DEPTH: usize> {
    witness: Option<ConfidentialUnshieldWitnessV2>,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl<const DEPTH: usize> Zeroize for ConfidentialUnshieldCircuitV2<DEPTH> {
    fn zeroize(&mut self) {
        if let Some(witness) = &mut self.witness {
            witness.zeroize();
        }
        self.witness = None;
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl<const DEPTH: usize> Drop for ConfidentialUnshieldCircuitV2<DEPTH> {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl<const DEPTH: usize> Circuit<Scalar> for ConfidentialUnshieldCircuitV2<DEPTH> {
    type Config = (
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>,
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Instance>; 8],
        Selector,
    );
    type FloorPlanner = SimpleFloorPlanner;
    type Params = ();

    fn without_witnesses(&self) -> Self {
        Self::default()
    }

    fn configure(meta: &mut ConstraintSystem<Scalar>) -> Self::Config {
        let include_input_1 = meta.advice_column();
        let input_0_amount = meta.advice_column();
        let input_1_amount = meta.advice_column();
        let input_0_rho = meta.advice_column();
        let input_1_rho = meta.advice_column();
        let spend_scalar = meta.advice_column();
        let input_0_diversifier = meta.advice_column();
        let input_1_diversifier = meta.advice_column();
        let input_0_siblings = std::array::from_fn(|_| meta.advice_column());
        let input_0_directions = std::array::from_fn(|_| meta.advice_column());
        let input_0_witness_nodes = std::array::from_fn(|_| meta.advice_column());
        let input_1_siblings = std::array::from_fn(|_| meta.advice_column());
        let input_1_directions = std::array::from_fn(|_| meta.advice_column());
        let input_1_witness_nodes = std::array::from_fn(|_| meta.advice_column());
        let instances = std::array::from_fn(|_| meta.instance_column());
        let selector = meta.selector();
        meta.create_gate("confidential_unshield_v2", |meta| {
            let enabled = meta.query_selector(selector);
            let in1_present = meta.query_advice(include_input_1, Rotation::cur());
            let in0_amt = meta.query_advice(input_0_amount, Rotation::cur());
            let in1_amt = meta.query_advice(input_1_amount, Rotation::cur());
            let in0_rho = meta.query_advice(input_0_rho, Rotation::cur());
            let in1_rho = meta.query_advice(input_1_rho, Rotation::cur());
            let sk = meta.query_advice(spend_scalar, Rotation::cur());
            let in0_diversifier = meta.query_advice(input_0_diversifier, Rotation::cur());
            let in1_diversifier = meta.query_advice(input_1_diversifier, Rotation::cur());
            let cm_in0 = meta.query_instance(instances[0], Rotation::cur());
            let cm_in1 = meta.query_instance(instances[1], Rotation::cur());
            let nf0 = meta.query_instance(instances[2], Rotation::cur());
            let nf1 = meta.query_instance(instances[3], Rotation::cur());
            let root = meta.query_instance(instances[4], Rotation::cur());
            let public_amount = meta.query_instance(instances[5], Rotation::cur());
            let asset_tag = meta.query_instance(instances[6], Rotation::cur());
            let chain_tag = meta.query_instance(instances[7], Rotation::cur());
            let one = halo2_proofs::plonk::Expression::Constant(Scalar::ONE);
            let poseidon_pair_expr =
                |lhs: halo2_proofs::plonk::Expression<Scalar>,
                 rhs: halo2_proofs::plonk::Expression<Scalar>| {
                    let lhs = lhs + halo2_proofs::plonk::Expression::Constant(Scalar::from(7u64));
                    let rhs = rhs + halo2_proofs::plonk::Expression::Constant(Scalar::from(13u64));
                    let lhs_sq = lhs.clone() * lhs.clone();
                    let lhs_fourth = lhs_sq.clone() * lhs_sq;
                    let rhs_sq = rhs.clone() * rhs.clone();
                    let rhs_fourth = rhs_sq.clone() * rhs_sq;
                    halo2_proofs::plonk::Expression::Constant(Scalar::from(2u64))
                        * (lhs_fourth * lhs)
                        + halo2_proofs::plonk::Expression::Constant(Scalar::from(3u64))
                            * (rhs_fourth * rhs)
                };
            let note_commit_expr =
                |amount: halo2_proofs::plonk::Expression<Scalar>,
                 rho: halo2_proofs::plonk::Expression<Scalar>,
                 owner_tag: halo2_proofs::plonk::Expression<Scalar>| {
                    poseidon_pair_expr(
                        amount,
                        poseidon_pair_expr(rho, poseidon_pair_expr(owner_tag, asset_tag.clone())),
                    )
                };
            let nullifier_expr = |rho: halo2_proofs::plonk::Expression<Scalar>| {
                poseidon_pair_expr(
                    sk.clone(),
                    poseidon_pair_expr(
                        rho,
                        poseidon_pair_expr(asset_tag.clone(), chain_tag.clone()),
                    ),
                )
            };
            let input_0_owner_tag = poseidon_pair_expr(sk.clone(), in0_diversifier);
            let input_1_owner_tag = poseidon_pair_expr(sk.clone(), in1_diversifier);
            let in0_commit_expr =
                note_commit_expr(in0_amt.clone(), in0_rho.clone(), input_0_owner_tag);
            let in1_commit_raw =
                note_commit_expr(in1_amt.clone(), in1_rho.clone(), input_1_owner_tag);
            let nf0_expr = nullifier_expr(in0_rho.clone());
            let nf1_raw = nullifier_expr(in1_rho.clone());
            let mut constraints = vec![
                enabled.clone() * in1_present.clone() * (in1_present.clone() - one.clone()),
                enabled.clone()
                    * (in0_amt.clone() + in1_present.clone() * in1_amt.clone()
                        - public_amount.clone()),
                enabled.clone() * (in0_commit_expr.clone() - cm_in0.clone()),
                enabled.clone() * (cm_in1.clone() - in1_present.clone() * in1_commit_raw),
                enabled.clone() * (nf0_expr - nf0.clone()),
                enabled.clone() * (nf1.clone() - in1_present.clone() * nf1_raw),
            ];
            let mut input_0_prev = cm_in0;
            for i in 0..DEPTH {
                let sibling = meta.query_advice(input_0_siblings[i], Rotation::cur());
                let direction = meta.query_advice(input_0_directions[i], Rotation::cur());
                let witness = meta.query_advice(input_0_witness_nodes[i], Rotation::cur());
                constraints
                    .push(enabled.clone() * direction.clone() * (direction.clone() - one.clone()));
                let forward = poseidon_pair_expr(input_0_prev.clone(), sibling.clone());
                let reverse = poseidon_pair_expr(sibling, input_0_prev.clone());
                constraints.push(
                    enabled.clone()
                        * (witness.clone()
                            - ((one.clone() - direction.clone()) * forward + direction * reverse)),
                );
                input_0_prev = witness;
            }
            constraints.push(enabled.clone() * (input_0_prev - root.clone()));
            let mut input_1_prev = cm_in1;
            for i in 0..DEPTH {
                let sibling = meta.query_advice(input_1_siblings[i], Rotation::cur());
                let direction = meta.query_advice(input_1_directions[i], Rotation::cur());
                let witness = meta.query_advice(input_1_witness_nodes[i], Rotation::cur());
                constraints
                    .push(enabled.clone() * direction.clone() * (direction.clone() - one.clone()));
                let forward = poseidon_pair_expr(input_1_prev.clone(), sibling.clone());
                let reverse = poseidon_pair_expr(sibling, input_1_prev.clone());
                constraints.push(
                    enabled.clone()
                        * (witness.clone()
                            - ((one.clone() - direction.clone()) * forward + direction * reverse)),
                );
                input_1_prev = witness;
            }
            constraints.push(enabled * (input_1_prev - root));
            constraints
        });
        (
            include_input_1,
            input_0_amount,
            input_1_amount,
            input_0_rho,
            input_1_rho,
            spend_scalar,
            input_0_diversifier,
            input_1_diversifier,
            input_0_siblings,
            input_0_directions,
            input_0_witness_nodes,
            input_1_siblings,
            input_1_directions,
            input_1_witness_nodes,
            instances,
            selector,
        )
    }

    #[allow(clippy::too_many_lines)]
    fn synthesize(
        &self,
        cfg: Self::Config,
        mut layouter: impl Layouter<Scalar>,
    ) -> Result<(), PlonkError> {
        let (
            include_input_1,
            input_0_amount,
            input_1_amount,
            input_0_rho,
            input_1_rho,
            spend_scalar,
            input_0_diversifier,
            input_1_diversifier,
            input_0_siblings,
            input_0_directions,
            input_0_witness_nodes,
            input_1_siblings,
            input_1_directions,
            input_1_witness_nodes,
            _instances,
            selector,
        ) = cfg;
        let witness = self.witness.clone();
        layouter.assign_region(
            || "confidential_unshield_v2",
            |mut region| {
                selector.enable(&mut region, 0)?;
                let scalar_or_unknown = |value: Option<[u8; 32]>| {
                    value
                        .and_then(scalar_from_repr)
                        .map_or(Value::unknown(), Value::known)
                };
                let amount_or_unknown = |value: Option<u128>| {
                    value
                        .map(scalar_from_u128)
                        .map_or(Value::unknown(), Value::known)
                };
                super::assign_advice_compat(
                    &mut region,
                    || "include_input_1",
                    include_input_1,
                    0,
                    || {
                        witness
                            .as_ref()
                            .map(|value| {
                                if value.include_input_1 {
                                    Scalar::ONE
                                } else {
                                    Scalar::ZERO
                                }
                            })
                            .map_or(Value::unknown(), Value::known)
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_0_amount",
                    input_0_amount,
                    0,
                    || amount_or_unknown(witness.as_ref().map(|value| value.input_0_amount)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_1_amount",
                    input_1_amount,
                    0,
                    || amount_or_unknown(witness.as_ref().map(|value| value.input_1_amount)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_0_rho",
                    input_0_rho,
                    0,
                    || {
                        scalar_or_unknown(witness.as_ref().map(|value| {
                            scalar_to_repr_bytes(hash_to_scalar(
                                b"iroha.confidential.v2.note_rho",
                                &[&value.input_0_rho],
                            ))
                        }))
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_1_rho",
                    input_1_rho,
                    0,
                    || {
                        scalar_or_unknown(witness.as_ref().map(|value| {
                            scalar_to_repr_bytes(hash_to_scalar(
                                b"iroha.confidential.v2.note_rho",
                                &[&value.input_1_rho],
                            ))
                        }))
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "spend_scalar",
                    spend_scalar,
                    0,
                    || scalar_or_unknown(witness.as_ref().map(|value| value.spend_scalar)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_0_diversifier",
                    input_0_diversifier,
                    0,
                    || scalar_or_unknown(witness.as_ref().map(|value| value.input_0_diversifier)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_1_diversifier",
                    input_1_diversifier,
                    0,
                    || scalar_or_unknown(witness.as_ref().map(|value| value.input_1_diversifier)),
                )?;
                for index in 0..DEPTH {
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_0_sibling_{index}"),
                        input_0_siblings[index],
                        0,
                        || {
                            scalar_or_unknown(
                                witness.as_ref().and_then(|value| {
                                    value.input_0_path.siblings.get(index).copied()
                                }),
                            )
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_0_direction_{index}"),
                        input_0_directions[index],
                        0,
                        || {
                            witness
                                .as_ref()
                                .and_then(|value| value.input_0_path.directions.get(index).copied())
                                .map(|flag| if flag == 0 { Scalar::ZERO } else { Scalar::ONE })
                                .map_or(Value::unknown(), Value::known)
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_0_witness_{index}"),
                        input_0_witness_nodes[index],
                        0,
                        || {
                            scalar_or_unknown(witness.as_ref().and_then(|value| {
                                value.input_0_path.witness_nodes.get(index).copied()
                            }))
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_1_sibling_{index}"),
                        input_1_siblings[index],
                        0,
                        || {
                            scalar_or_unknown(
                                witness.as_ref().and_then(|value| {
                                    value.input_1_path.siblings.get(index).copied()
                                }),
                            )
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_1_direction_{index}"),
                        input_1_directions[index],
                        0,
                        || {
                            witness
                                .as_ref()
                                .and_then(|value| value.input_1_path.directions.get(index).copied())
                                .map(|flag| if flag == 0 { Scalar::ZERO } else { Scalar::ONE })
                                .map_or(Value::unknown(), Value::known)
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_1_witness_{index}"),
                        input_1_witness_nodes[index],
                        0,
                        || {
                            scalar_or_unknown(witness.as_ref().and_then(|value| {
                                value.input_1_path.witness_nodes.get(index).copied()
                            }))
                        },
                    )?;
                }
                Ok(())
            },
        )
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Clone, Debug)]
struct ConfidentialUnshieldWitnessV3 {
    include_input_1: bool,
    include_output_0: bool,
    input_0_amount: u128,
    input_1_amount: u128,
    output_0_amount: u128,
    input_0_rho: [u8; 32],
    input_1_rho: [u8; 32],
    output_0_rho: [u8; 32],
    spend_scalar: [u8; 32],
    input_0_diversifier: [u8; 32],
    input_1_diversifier: [u8; 32],
    input_0_path: ConfidentialMerklePathV2,
    input_1_path: ConfidentialMerklePathV2,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Zeroize for ConfidentialUnshieldWitnessV3 {
    fn zeroize(&mut self) {
        self.include_input_1.zeroize();
        self.include_output_0.zeroize();
        self.input_0_amount.zeroize();
        self.input_1_amount.zeroize();
        self.output_0_amount.zeroize();
        self.input_0_rho.zeroize();
        self.input_1_rho.zeroize();
        self.output_0_rho.zeroize();
        self.spend_scalar.zeroize();
        self.input_0_diversifier.zeroize();
        self.input_1_diversifier.zeroize();
        self.input_0_path.zeroize();
        self.input_1_path.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl Drop for ConfidentialUnshieldWitnessV3 {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[derive(Clone, Default)]
pub(super) struct ConfidentialUnshieldCircuitV3<const DEPTH: usize> {
    witness: Option<ConfidentialUnshieldWitnessV3>,
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl<const DEPTH: usize> Zeroize for ConfidentialUnshieldCircuitV3<DEPTH> {
    fn zeroize(&mut self) {
        if let Some(witness) = &mut self.witness {
            witness.zeroize();
        }
        self.witness = None;
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl<const DEPTH: usize> Drop for ConfidentialUnshieldCircuitV3<DEPTH> {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
impl<const DEPTH: usize> Circuit<Scalar> for ConfidentialUnshieldCircuitV3<DEPTH> {
    type Config = (
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // include_input_1
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // include_output_0
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_0_amount
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_1_amount
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // output_0_amount
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_0_rho
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_1_rho
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // output_0_rho
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // spend_scalar
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_0_diversifier
        halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>, // input_1_diversifier
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Advice>; DEPTH],
        [halo2_proofs::plonk::Column<halo2_proofs::plonk::Instance>; 9],
        Selector,
    );
    type FloorPlanner = SimpleFloorPlanner;
    type Params = ();

    fn without_witnesses(&self) -> Self {
        Self::default()
    }

    fn configure(meta: &mut ConstraintSystem<Scalar>) -> Self::Config {
        let include_input_1 = meta.advice_column();
        let include_output_0 = meta.advice_column();
        let input_0_amount = meta.advice_column();
        let input_1_amount = meta.advice_column();
        let output_0_amount = meta.advice_column();
        let input_0_rho = meta.advice_column();
        let input_1_rho = meta.advice_column();
        let output_0_rho = meta.advice_column();
        let spend_scalar = meta.advice_column();
        let input_0_diversifier = meta.advice_column();
        let input_1_diversifier = meta.advice_column();
        let input_0_siblings = std::array::from_fn(|_| meta.advice_column());
        let input_0_directions = std::array::from_fn(|_| meta.advice_column());
        let input_0_witness_nodes = std::array::from_fn(|_| meta.advice_column());
        let input_1_siblings = std::array::from_fn(|_| meta.advice_column());
        let input_1_directions = std::array::from_fn(|_| meta.advice_column());
        let input_1_witness_nodes = std::array::from_fn(|_| meta.advice_column());
        let instances = std::array::from_fn(|_| meta.instance_column());
        let selector = meta.selector();
        meta.create_gate("confidential_unshield_v3", |meta| {
            let enabled = meta.query_selector(selector);
            let in1_present = meta.query_advice(include_input_1, Rotation::cur());
            let out0_present = meta.query_advice(include_output_0, Rotation::cur());
            let in0_amt = meta.query_advice(input_0_amount, Rotation::cur());
            let in1_amt = meta.query_advice(input_1_amount, Rotation::cur());
            let out0_amt = meta.query_advice(output_0_amount, Rotation::cur());
            let in0_rho = meta.query_advice(input_0_rho, Rotation::cur());
            let in1_rho = meta.query_advice(input_1_rho, Rotation::cur());
            let out0_rho = meta.query_advice(output_0_rho, Rotation::cur());
            let sk = meta.query_advice(spend_scalar, Rotation::cur());
            let in0_diversifier = meta.query_advice(input_0_diversifier, Rotation::cur());
            let in1_diversifier = meta.query_advice(input_1_diversifier, Rotation::cur());
            let cm_in0 = meta.query_instance(instances[0], Rotation::cur());
            let cm_in1 = meta.query_instance(instances[1], Rotation::cur());
            let nf0 = meta.query_instance(instances[2], Rotation::cur());
            let nf1 = meta.query_instance(instances[3], Rotation::cur());
            let cm_out0 = meta.query_instance(instances[4], Rotation::cur());
            let root = meta.query_instance(instances[5], Rotation::cur());
            let public_amount = meta.query_instance(instances[6], Rotation::cur());
            let asset_tag = meta.query_instance(instances[7], Rotation::cur());
            let chain_tag = meta.query_instance(instances[8], Rotation::cur());
            let one = halo2_proofs::plonk::Expression::Constant(Scalar::ONE);
            let poseidon_pair_expr =
                |lhs: halo2_proofs::plonk::Expression<Scalar>,
                 rhs: halo2_proofs::plonk::Expression<Scalar>| {
                    let lhs = lhs + halo2_proofs::plonk::Expression::Constant(Scalar::from(7u64));
                    let rhs = rhs + halo2_proofs::plonk::Expression::Constant(Scalar::from(13u64));
                    let lhs_sq = lhs.clone() * lhs.clone();
                    let lhs_fourth = lhs_sq.clone() * lhs_sq;
                    let rhs_sq = rhs.clone() * rhs.clone();
                    let rhs_fourth = rhs_sq.clone() * rhs_sq;
                    halo2_proofs::plonk::Expression::Constant(Scalar::from(2u64))
                        * (lhs_fourth * lhs)
                        + halo2_proofs::plonk::Expression::Constant(Scalar::from(3u64))
                            * (rhs_fourth * rhs)
                };
            let change_owner_tag = poseidon_pair_expr(sk.clone(), one.clone());
            let note_commit_expr =
                |amount: halo2_proofs::plonk::Expression<Scalar>,
                 rho: halo2_proofs::plonk::Expression<Scalar>,
                 owner_tag: halo2_proofs::plonk::Expression<Scalar>| {
                    poseidon_pair_expr(
                        amount,
                        poseidon_pair_expr(rho, poseidon_pair_expr(owner_tag, asset_tag.clone())),
                    )
                };
            let nullifier_expr = |rho: halo2_proofs::plonk::Expression<Scalar>| {
                poseidon_pair_expr(
                    sk.clone(),
                    poseidon_pair_expr(
                        rho,
                        poseidon_pair_expr(asset_tag.clone(), chain_tag.clone()),
                    ),
                )
            };
            let input_0_owner_tag = poseidon_pair_expr(sk.clone(), in0_diversifier);
            let input_1_owner_tag = poseidon_pair_expr(sk.clone(), in1_diversifier);
            let in0_commit_expr =
                note_commit_expr(in0_amt.clone(), in0_rho.clone(), input_0_owner_tag);
            let in1_commit_raw =
                note_commit_expr(in1_amt.clone(), in1_rho.clone(), input_1_owner_tag);
            let out0_commit_expr =
                note_commit_expr(out0_amt.clone(), out0_rho.clone(), change_owner_tag);
            let nf0_expr = nullifier_expr(in0_rho.clone());
            let nf1_raw = nullifier_expr(in1_rho.clone());
            let mut constraints = vec![
                enabled.clone() * in1_present.clone() * (in1_present.clone() - one.clone()),
                enabled.clone() * out0_present.clone() * (out0_present.clone() - one.clone()),
                enabled.clone()
                    * (in0_amt.clone() + in1_present.clone() * in1_amt.clone()
                        - (public_amount.clone() + out0_present.clone() * out0_amt.clone())),
                enabled.clone() * (in0_commit_expr.clone() - cm_in0.clone()),
                enabled.clone() * (cm_in1.clone() - in1_present.clone() * in1_commit_raw),
                enabled.clone() * (cm_out0.clone() - out0_present.clone() * out0_commit_expr),
                enabled.clone() * (nf0_expr - nf0.clone()),
                enabled.clone() * (nf1.clone() - in1_present.clone() * nf1_raw),
            ];
            let mut input_0_prev = cm_in0;
            for i in 0..DEPTH {
                let sibling = meta.query_advice(input_0_siblings[i], Rotation::cur());
                let direction = meta.query_advice(input_0_directions[i], Rotation::cur());
                let witness = meta.query_advice(input_0_witness_nodes[i], Rotation::cur());
                constraints
                    .push(enabled.clone() * direction.clone() * (direction.clone() - one.clone()));
                let forward = poseidon_pair_expr(input_0_prev.clone(), sibling.clone());
                let reverse = poseidon_pair_expr(sibling, input_0_prev.clone());
                constraints.push(
                    enabled.clone()
                        * (witness.clone()
                            - ((one.clone() - direction.clone()) * forward + direction * reverse)),
                );
                input_0_prev = witness;
            }
            constraints.push(enabled.clone() * (input_0_prev - root.clone()));
            let mut input_1_prev = cm_in1;
            for i in 0..DEPTH {
                let sibling = meta.query_advice(input_1_siblings[i], Rotation::cur());
                let direction = meta.query_advice(input_1_directions[i], Rotation::cur());
                let witness = meta.query_advice(input_1_witness_nodes[i], Rotation::cur());
                constraints
                    .push(enabled.clone() * direction.clone() * (direction.clone() - one.clone()));
                let forward = poseidon_pair_expr(input_1_prev.clone(), sibling.clone());
                let reverse = poseidon_pair_expr(sibling, input_1_prev.clone());
                constraints.push(
                    enabled.clone()
                        * (witness.clone()
                            - ((one.clone() - direction.clone()) * forward + direction * reverse)),
                );
                input_1_prev = witness;
            }
            constraints.push(enabled * (input_1_prev - root));
            constraints
        });
        (
            include_input_1,
            include_output_0,
            input_0_amount,
            input_1_amount,
            output_0_amount,
            input_0_rho,
            input_1_rho,
            output_0_rho,
            spend_scalar,
            input_0_diversifier,
            input_1_diversifier,
            input_0_siblings,
            input_0_directions,
            input_0_witness_nodes,
            input_1_siblings,
            input_1_directions,
            input_1_witness_nodes,
            instances,
            selector,
        )
    }

    #[allow(clippy::too_many_lines)]
    fn synthesize(
        &self,
        cfg: Self::Config,
        mut layouter: impl Layouter<Scalar>,
    ) -> Result<(), PlonkError> {
        let (
            include_input_1,
            include_output_0,
            input_0_amount,
            input_1_amount,
            output_0_amount,
            input_0_rho,
            input_1_rho,
            output_0_rho,
            spend_scalar,
            input_0_diversifier,
            input_1_diversifier,
            input_0_siblings,
            input_0_directions,
            input_0_witness_nodes,
            input_1_siblings,
            input_1_directions,
            input_1_witness_nodes,
            _instances,
            selector,
        ) = cfg;
        let witness = self.witness.clone();
        layouter.assign_region(
            || "confidential_unshield_v3",
            |mut region| {
                selector.enable(&mut region, 0)?;
                let scalar_or_unknown = |value: Option<[u8; 32]>| {
                    value
                        .and_then(scalar_from_repr)
                        .map_or(Value::unknown(), Value::known)
                };
                let amount_or_unknown = |value: Option<u128>| {
                    value
                        .map(scalar_from_u128)
                        .map_or(Value::unknown(), Value::known)
                };
                super::assign_advice_compat(
                    &mut region,
                    || "include_input_1",
                    include_input_1,
                    0,
                    || {
                        witness
                            .as_ref()
                            .map(|value| {
                                if value.include_input_1 {
                                    Scalar::ONE
                                } else {
                                    Scalar::ZERO
                                }
                            })
                            .map_or(Value::unknown(), Value::known)
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "include_output_0",
                    include_output_0,
                    0,
                    || {
                        witness
                            .as_ref()
                            .map(|value| {
                                if value.include_output_0 {
                                    Scalar::ONE
                                } else {
                                    Scalar::ZERO
                                }
                            })
                            .map_or(Value::unknown(), Value::known)
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_0_amount",
                    input_0_amount,
                    0,
                    || amount_or_unknown(witness.as_ref().map(|value| value.input_0_amount)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_1_amount",
                    input_1_amount,
                    0,
                    || amount_or_unknown(witness.as_ref().map(|value| value.input_1_amount)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "output_0_amount",
                    output_0_amount,
                    0,
                    || amount_or_unknown(witness.as_ref().map(|value| value.output_0_amount)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_0_rho",
                    input_0_rho,
                    0,
                    || {
                        scalar_or_unknown(witness.as_ref().map(|value| {
                            scalar_to_repr_bytes(hash_to_scalar(
                                b"iroha.confidential.v2.note_rho",
                                &[&value.input_0_rho],
                            ))
                        }))
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_1_rho",
                    input_1_rho,
                    0,
                    || {
                        scalar_or_unknown(witness.as_ref().map(|value| {
                            scalar_to_repr_bytes(hash_to_scalar(
                                b"iroha.confidential.v2.note_rho",
                                &[&value.input_1_rho],
                            ))
                        }))
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "output_0_rho",
                    output_0_rho,
                    0,
                    || {
                        scalar_or_unknown(witness.as_ref().map(|value| {
                            scalar_to_repr_bytes(hash_to_scalar(
                                b"iroha.confidential.v2.note_rho",
                                &[&value.output_0_rho],
                            ))
                        }))
                    },
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "spend_scalar",
                    spend_scalar,
                    0,
                    || scalar_or_unknown(witness.as_ref().map(|value| value.spend_scalar)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_0_diversifier",
                    input_0_diversifier,
                    0,
                    || scalar_or_unknown(witness.as_ref().map(|value| value.input_0_diversifier)),
                )?;
                super::assign_advice_compat(
                    &mut region,
                    || "input_1_diversifier",
                    input_1_diversifier,
                    0,
                    || scalar_or_unknown(witness.as_ref().map(|value| value.input_1_diversifier)),
                )?;
                for index in 0..DEPTH {
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_0_sibling_{index}"),
                        input_0_siblings[index],
                        0,
                        || {
                            scalar_or_unknown(
                                witness.as_ref().and_then(|value| {
                                    value.input_0_path.siblings.get(index).copied()
                                }),
                            )
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_0_direction_{index}"),
                        input_0_directions[index],
                        0,
                        || {
                            witness
                                .as_ref()
                                .and_then(|value| value.input_0_path.directions.get(index).copied())
                                .map(|flag| if flag == 0 { Scalar::ZERO } else { Scalar::ONE })
                                .map_or(Value::unknown(), Value::known)
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_0_witness_{index}"),
                        input_0_witness_nodes[index],
                        0,
                        || {
                            scalar_or_unknown(witness.as_ref().and_then(|value| {
                                value.input_0_path.witness_nodes.get(index).copied()
                            }))
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_1_sibling_{index}"),
                        input_1_siblings[index],
                        0,
                        || {
                            scalar_or_unknown(
                                witness.as_ref().and_then(|value| {
                                    value.input_1_path.siblings.get(index).copied()
                                }),
                            )
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_1_direction_{index}"),
                        input_1_directions[index],
                        0,
                        || {
                            witness
                                .as_ref()
                                .and_then(|value| value.input_1_path.directions.get(index).copied())
                                .map(|flag| if flag == 0 { Scalar::ZERO } else { Scalar::ONE })
                                .map_or(Value::unknown(), Value::known)
                        },
                    )?;
                    super::assign_advice_compat(
                        &mut region,
                        || format!("input_1_witness_{index}"),
                        input_1_witness_nodes[index],
                        0,
                        || {
                            scalar_or_unknown(witness.as_ref().and_then(|value| {
                                value.input_1_path.witness_nodes.get(index).copied()
                            }))
                        },
                    )?;
                }
                Ok(())
            },
        )
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn parse_vk_for_transfer(
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
) -> Result<(super::PastaParams, ConfidentialV2VerifyingKey), String> {
    if vk_box.backend.as_str() != super::ZK_BACKEND_HALO2_IPA {
        return Err("confidential v2 proving requires a halo2/ipa verifying key".to_owned());
    }
    if !is_confidential_transfer_v2_circuit_id(circuit_id) {
        return Err(format!(
            "unsupported confidential transfer verifier circuit `{circuit_id}`"
        ));
    }
    let params = super::zkparse::params_any(vk_box.bytes.as_slice())
        .ok_or_else(|| "missing/invalid IPAK parameters in verifying key envelope".to_owned())?;
    let parsed = super::zkparse::vk_from_bytes::<
        ConfidentialTransferCircuitV2<CONFIDENTIAL_TREE_DEPTH_V2>,
    >(vk_box.bytes.as_slice(), &params)
    .ok_or_else(|| {
        "missing/invalid H2VK payload for confidential transfer verifying key".to_owned()
    })?;
    Ok((params, parsed))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn parse_vk_for_kagemusha_topup_shield_v2(
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
) -> Result<(super::PastaParams, ConfidentialV2VerifyingKey), String> {
    if vk_box.backend.as_str() != super::ZK_BACKEND_HALO2_IPA {
        return Err(
            "Kagemusha top-up shield v2 proving requires a halo2/ipa verifying key".to_owned(),
        );
    }
    if !is_kagemusha_topup_shield_v2_circuit_id(circuit_id) {
        return Err(format!(
            "unsupported Kagemusha top-up shield verifier circuit `{circuit_id}`"
        ));
    }
    let params = super::zkparse::params_any(vk_box.bytes.as_slice())
        .ok_or_else(|| "missing/invalid IPAK parameters in verifying key envelope".to_owned())?;
    let parsed = super::zkparse::vk_from_bytes::<
        KagemushaTopUpShieldCircuitV2<CONFIDENTIAL_TREE_DEPTH_V2>,
    >(vk_box.bytes.as_slice(), &params)
    .ok_or_else(|| {
        "missing/invalid H2VK payload for Kagemusha top-up shield verifying key".to_owned()
    })?;
    Ok((params, parsed))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn parse_vk_for_unshield_v2(
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
) -> Result<(super::PastaParams, ConfidentialV2VerifyingKey), String> {
    if vk_box.backend.as_str() != super::ZK_BACKEND_HALO2_IPA {
        return Err("confidential v2 proving requires a halo2/ipa verifying key".to_owned());
    }
    if !is_confidential_unshield_v2_circuit_id(circuit_id) {
        return Err(format!(
            "unsupported confidential unshield verifier circuit `{circuit_id}`"
        ));
    }
    let params = super::zkparse::params_any(vk_box.bytes.as_slice())
        .ok_or_else(|| "missing/invalid IPAK parameters in verifying key envelope".to_owned())?;
    let parsed = super::zkparse::vk_from_bytes::<
        ConfidentialUnshieldCircuitV2<CONFIDENTIAL_TREE_DEPTH_V2>,
    >(vk_box.bytes.as_slice(), &params)
    .ok_or_else(|| {
        "missing/invalid H2VK payload for confidential unshield verifying key".to_owned()
    })?;
    Ok((params, parsed))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn parse_vk_for_unshield_v3(
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
) -> Result<(super::PastaParams, ConfidentialV2VerifyingKey), String> {
    if vk_box.backend.as_str() != super::ZK_BACKEND_HALO2_IPA {
        return Err("confidential v3 proving requires a halo2/ipa verifying key".to_owned());
    }
    if !is_confidential_unshield_v3_circuit_id(circuit_id) {
        return Err(format!(
            "unsupported confidential unshield verifier circuit `{circuit_id}`"
        ));
    }
    let params = super::zkparse::params_any(vk_box.bytes.as_slice())
        .ok_or_else(|| "missing/invalid IPAK parameters in verifying key envelope".to_owned())?;
    let parsed = super::zkparse::vk_from_bytes::<
        ConfidentialUnshieldCircuitV3<CONFIDENTIAL_TREE_DEPTH_V2>,
    >(vk_box.bytes.as_slice(), &params)
    .ok_or_else(|| {
        "missing/invalid H2VK payload for confidential unshield verifying key".to_owned()
    })?;
    Ok((params, parsed))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn parse_vk_for_asset_hidden_transfer_v1(
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
) -> Result<(super::PastaParams, ConfidentialV2VerifyingKey), String> {
    if vk_box.backend.as_str() != super::ZK_BACKEND_HALO2_IPA {
        return Err(
            "asset-hidden transfer v1 proving requires a halo2/ipa verifying key".to_owned(),
        );
    }
    if !is_asset_hidden_transfer_v1_circuit_id(circuit_id) {
        return Err(format!(
            "unsupported asset-hidden transfer verifier circuit `{circuit_id}`"
        ));
    }
    let params = super::zkparse::params_any(vk_box.bytes.as_slice())
        .ok_or_else(|| "missing/invalid IPAK parameters in verifying key envelope".to_owned())?;
    let parsed = super::zkparse::vk_from_bytes::<super::pasta_tiny::AssetHiddenTransferPublic>(
        vk_box.bytes.as_slice(),
        &params,
    )
    .ok_or_else(|| {
        "missing/invalid H2VK payload for asset-hidden transfer verifying key".to_owned()
    })?;
    Ok((params, parsed))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn derive_confidential_v2_proving_key<C>(
    params: &super::PastaParams,
    parsed_vk: ConfidentialV2VerifyingKey,
    empty_circuit: &C,
    context: &str,
) -> Result<ConfidentialV2ProvingKey, String>
where
    C: Circuit<Scalar>,
{
    super::halo2_backend::keygen_pk(params, parsed_vk, empty_circuit)
        .map_err(|err| format!("failed to derive confidential {context} proving key: {err}"))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn cached_confidential_transfer_v2_proving_key() -> Result<&'static ConfidentialV2ProvingKey, String>
{
    static CACHE: std::sync::OnceLock<Result<ConfidentialV2ProvingKey, String>> =
        std::sync::OnceLock::new();

    match CACHE.get_or_init(|| {
        let vk_box = confidential_transfer_v2_vk_box()?;
        let (params, parsed_vk) =
            parse_vk_for_transfer(CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID, &vk_box)?;
        derive_confidential_v2_proving_key(
            &params,
            parsed_vk,
            &ConfidentialTransferCircuitV2::<CONFIDENTIAL_TREE_DEPTH_V2>::default(),
            "transfer",
        )
    }) {
        Ok(proving_key) => Ok(proving_key),
        Err(err) => Err(err.clone()),
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn cached_kagemusha_topup_shield_v2_proving_key()
-> Result<&'static ConfidentialV2ProvingKey, String> {
    static CACHE: std::sync::OnceLock<Result<ConfidentialV2ProvingKey, String>> =
        std::sync::OnceLock::new();

    match CACHE.get_or_init(|| {
        let vk_box = kagemusha_topup_shield_v2_vk_box()?;
        let (params, parsed_vk) =
            parse_vk_for_kagemusha_topup_shield_v2(KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID, &vk_box)?;
        derive_confidential_v2_proving_key(
            &params,
            parsed_vk,
            &KagemushaTopUpShieldCircuitV2::<CONFIDENTIAL_TREE_DEPTH_V2>::default(),
            "Kagemusha top-up shield v2",
        )
    }) {
        Ok(proving_key) => Ok(proving_key),
        Err(err) => Err(err.clone()),
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn cached_confidential_unshield_v2_proving_key() -> Result<&'static ConfidentialV2ProvingKey, String>
{
    static CACHE: std::sync::OnceLock<Result<ConfidentialV2ProvingKey, String>> =
        std::sync::OnceLock::new();

    match CACHE.get_or_init(|| {
        let vk_box = confidential_unshield_v2_vk_box()?;
        let (params, parsed_vk) =
            parse_vk_for_unshield_v2(CONFIDENTIAL_UNSHIELD_V2_CIRCUIT_ID, &vk_box)?;
        derive_confidential_v2_proving_key(
            &params,
            parsed_vk,
            &ConfidentialUnshieldCircuitV2::<CONFIDENTIAL_TREE_DEPTH_V2>::default(),
            "unshield",
        )
    }) {
        Ok(proving_key) => Ok(proving_key),
        Err(err) => Err(err.clone()),
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn cached_confidential_unshield_v3_proving_key() -> Result<&'static ConfidentialV2ProvingKey, String>
{
    static CACHE: std::sync::OnceLock<Result<ConfidentialV2ProvingKey, String>> =
        std::sync::OnceLock::new();

    match CACHE.get_or_init(|| {
        let vk_box = confidential_unshield_v3_vk_box()?;
        let (params, parsed_vk) =
            parse_vk_for_unshield_v3(CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID, &vk_box)?;
        derive_confidential_v2_proving_key(
            &params,
            parsed_vk,
            &ConfidentialUnshieldCircuitV3::<CONFIDENTIAL_TREE_DEPTH_V2>::default(),
            "unshield",
        )
    }) {
        Ok(proving_key) => Ok(proving_key),
        Err(err) => Err(err.clone()),
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn cached_asset_hidden_transfer_v1_proving_key() -> Result<&'static ConfidentialV2ProvingKey, String>
{
    static CACHE: std::sync::OnceLock<Result<ConfidentialV2ProvingKey, String>> =
        std::sync::OnceLock::new();

    match CACHE.get_or_init(|| {
        let vk_box = asset_hidden_transfer_v1_vk_box()?;
        let (params, parsed_vk) =
            parse_vk_for_asset_hidden_transfer_v1(ASSET_HIDDEN_TRANSFER_V1_CIRCUIT_ID, &vk_box)?;
        derive_confidential_v2_proving_key(
            &params,
            parsed_vk,
            &super::pasta_tiny::AssetHiddenTransferPublic::default(),
            "asset-hidden transfer",
        )
    }) {
        Ok(proving_key) => Ok(proving_key),
        Err(err) => Err(err.clone()),
    }
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn create_confidential_v2_proof<C>(
    params: &super::PastaParams,
    proving_key: &ConfidentialV2ProvingKey,
    circuit: C,
    instance_wrapper: &[&[&[Scalar]]],
    context: &str,
) -> Result<Vec<u8>, String>
where
    C: Circuit<Scalar>,
{
    let proof_raw =
        super::halo2_backend::create_ipa_proof(params, proving_key, &[circuit], instance_wrapper)
            .map_err(|err| format!("failed to create confidential {context} proof: {err}"))?;
    Ok(proof_raw)
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn encode_halo2_envelope(
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
    schema_descriptor: Vec<u8>,
    instance_columns: &[Vec<Scalar>],
    proof_raw: Vec<u8>,
) -> Result<ProofBox, String> {
    let mut proof_payload = super::zk1::wrap_start();
    super::zk1::wrap_append_proof(&mut proof_payload, &proof_raw);
    let instance_refs: Vec<&[Scalar]> = instance_columns.iter().map(Vec::as_slice).collect();
    super::zk1::wrap_append_instances_pasta_fp_cols(instance_refs.as_slice(), &mut proof_payload);
    let envelope = OpenVerifyEnvelope {
        backend: BackendTag::Halo2IpaPasta,
        circuit_id: circuit_id.to_owned(),
        vk_hash: super::hash_vk(vk_box),
        public_inputs: schema_descriptor,
        proof_bytes: proof_payload,
        aux: Vec::new(),
    };
    let encoded = norito::to_bytes(&envelope)
        .map_err(|err| format!("failed to encode confidential proof envelope: {err}"))?;
    Ok(ProofBox::new(
        super::ZK_BACKEND_HALO2_IPA.to_owned(),
        encoded,
    ))
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn kagemusha_topup_output_path_nodes_v2(
    output_commitment: [u8; 32],
    path: &ConfidentialMerklePathV2,
) -> Result<Vec<[u8; 32]>, String> {
    let mut node = scalar_from_repr(output_commitment)
        .ok_or_else(|| "output commitment must be a canonical Pasta scalar".to_owned())?;
    let mut nodes = Vec::with_capacity(CONFIDENTIAL_TREE_DEPTH_V2);
    for level in 0..CONFIDENTIAL_TREE_DEPTH_V2 {
        let sibling = scalar_from_repr(path.siblings[level]).ok_or_else(|| {
            format!("top-up zero path sibling[{level}] must be a canonical Pasta scalar")
        })?;
        node = match path.directions[level] {
            0 => poseidon_pair(node, sibling),
            1 => poseidon_pair(sibling, node),
            _ => {
                return Err(format!(
                    "top-up zero path direction[{level}] must be 0 or 1"
                ));
            }
        };
        nodes.push(scalar_to_repr_bytes(node));
    }
    Ok(nodes)
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
fn validate_kagemusha_topup_shield_statement_v2(
    output_commitment: [u8; 32],
    spend_nullifier: [u8; 32],
    initial_root: [u8; 32],
    finalized_root: [u8; 32],
) -> Result<(), String> {
    if output_commitment == [0; 32] {
        return Err("Kagemusha top-up output commitment must be non-zero".to_owned());
    }
    if spend_nullifier == [0; 32] {
        return Err("Kagemusha top-up spend nullifier must be non-zero".to_owned());
    }
    if output_commitment == spend_nullifier {
        return Err(
            "Kagemusha top-up output commitment and spend nullifier must be distinct".to_owned(),
        );
    }
    if initial_root == [0; 32] {
        return Err("Kagemusha top-up initial root must be non-zero".to_owned());
    }
    if finalized_root == [0; 32] {
        return Err("Kagemusha top-up finalized root must be non-zero".to_owned());
    }
    if initial_root == finalized_root {
        return Err("Kagemusha top-up output must change the confidential root".to_owned());
    }
    Ok(())
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[allow(clippy::too_many_arguments)]
pub fn build_kagemusha_topup_shield_proof_v2(
    chain_id: &ChainId,
    asset_definition_id: &str,
    payer: &str,
    operation_id: [u8; 32],
    atomic_amount: u128,
    asset_scale: u32,
    spend_key: &[u8],
    rho: [u8; 32],
    diversifier: [u8; 32],
    leaf_index: u32,
    zero_path: &ConfidentialMerklePathV2,
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
) -> Result<KagemushaTopUpShieldProofV2, String> {
    if asset_definition_id.is_empty() || asset_definition_id.trim() != asset_definition_id {
        return Err("Kagemusha top-up asset definition must be exact and non-empty".to_owned());
    }
    if payer.is_empty() || payer.trim() != payer {
        return Err("Kagemusha top-up payer must be exact and non-empty".to_owned());
    }
    if operation_id == [0; 32] {
        return Err("Kagemusha top-up operation_id must be non-zero".to_owned());
    }
    if atomic_amount == 0 {
        return Err("Kagemusha top-up atomic amount must be positive".to_owned());
    }
    if asset_scale > iroha_data_model::offline::KAGEMUSHA_SCALED_AMOUNT_MAX_SCALE_V2 {
        return Err("Kagemusha top-up asset scale exceeds the protocol maximum".to_owned());
    }
    if spend_key.len() != 32 || spend_key.iter().all(|byte| *byte == 0) {
        return Err("Kagemusha top-up spend key must be exactly 32 non-zero bytes".to_owned());
    }
    if rho == [0; 32] {
        return Err("Kagemusha top-up rho must be non-zero".to_owned());
    }
    let diversifier_scalar = scalar_from_repr(diversifier)
        .filter(|value| *value != Scalar::ZERO)
        .ok_or_else(|| "Kagemusha top-up diversifier must be a non-zero Pasta scalar".to_owned())?;
    let leaf_index_usize = usize::try_from(leaf_index)
        .map_err(|_| "Kagemusha top-up leaf_index does not fit usize".to_owned())?;
    if leaf_index_usize >= CONFIDENTIAL_TREE_CAPACITY_V2 {
        return Err(format!(
            "Kagemusha top-up leaf_index must be < {CONFIDENTIAL_TREE_CAPACITY_V2}"
        ));
    }

    ensure_kagemusha_topup_shield_v2_canonical_vk_box(vk_box)?;
    let (params, parsed_vk) = parse_vk_for_kagemusha_topup_shield_v2(circuit_id, vk_box)?;
    let initial_root = zero_path.root;
    let normalized_zero_path = normalize_supplied_confidential_merkle_path_v2(
        [0; 32],
        Some(leaf_index_usize),
        zero_path,
        initial_root,
        "Kagemusha top-up zero path",
    )?;
    let spend_scalar = hash_to_scalar(b"iroha.confidential.v2.spend_scalar", &[spend_key]);
    let owner_tag = poseidon_pair(spend_scalar, diversifier_scalar);
    let asset_tag = derive_confidential_asset_tag_v2(asset_definition_id);
    let chain_tag = derive_confidential_chain_tag_v2(chain_id.as_str());
    let rho_scalar = hash_to_scalar(b"iroha.confidential.v2.note_rho", &[&rho]);
    let output_commitment = scalar_to_repr_bytes(note_commitment_scalar(
        scalar_from_u128(atomic_amount),
        rho_scalar,
        owner_tag,
        scalar_from_repr(asset_tag).expect("derived asset tag is canonical"),
    ));
    let spend_nullifier = scalar_to_repr_bytes(nullifier_scalar(
        spend_scalar,
        rho_scalar,
        scalar_from_repr(asset_tag).expect("derived asset tag is canonical"),
        scalar_from_repr(chain_tag).expect("derived chain tag is canonical"),
    ));
    let output_nodes =
        kagemusha_topup_output_path_nodes_v2(output_commitment, &normalized_zero_path)?;
    let finalized_root = output_nodes
        .last()
        .copied()
        .ok_or_else(|| "Kagemusha top-up path must not be empty".to_owned())?;
    validate_kagemusha_topup_shield_statement_v2(
        output_commitment,
        spend_nullifier,
        initial_root,
        finalized_root,
    )?;
    let payer_tag = derive_kagemusha_topup_payer_tag_v2(payer);
    let operation_tag = derive_kagemusha_topup_operation_tag_v2(&operation_id);
    let witness = KagemushaTopUpShieldWitnessV2 {
        amount: atomic_amount,
        asset_scale,
        leaf_index,
        rho,
        spend_scalar: scalar_to_repr_bytes(spend_scalar),
        diversifier,
        asset_tag,
        chain_tag,
        payer_tag,
        operation_tag,
        zero_path: normalized_zero_path,
        output_nodes,
    };
    let circuit = KagemushaTopUpShieldCircuitV2::<CONFIDENTIAL_TREE_DEPTH_V2> {
        witness: Some(witness),
    };
    let instance_columns = vec![
        vec![scalar_from_repr(output_commitment).expect("output commitment is canonical")],
        vec![scalar_from_repr(spend_nullifier).expect("spend nullifier is canonical")],
        vec![
            scalar_from_repr(initial_root)
                .ok_or_else(|| "initial root must be a canonical Pasta scalar".to_owned())?,
        ],
        vec![scalar_from_repr(finalized_root).expect("finalized root is canonical")],
        vec![scalar_from_u128(atomic_amount)],
        vec![Scalar::from(u64::from(asset_scale))],
        vec![Scalar::from(u64::from(leaf_index))],
        vec![scalar_from_repr(asset_tag).expect("asset tag is canonical")],
        vec![scalar_from_repr(chain_tag).expect("chain tag is canonical")],
        vec![scalar_from_repr(payer_tag).expect("payer tag is canonical")],
        vec![scalar_from_repr(operation_tag).expect("operation tag is canonical")],
    ];
    let instance_refs = instance_columns
        .iter()
        .map(Vec::as_slice)
        .collect::<Vec<_>>();
    let instance_wrapper = vec![instance_refs.as_slice()];
    let proof_raw = create_confidential_v2_proof(
        &params,
        cached_kagemusha_topup_shield_v2_proving_key()?,
        circuit,
        &instance_wrapper,
        "Kagemusha top-up shield v2",
    )?;
    {
        let proofs_instances = [&instance_refs[..]];
        super::halo2_backend::verify_ipa_proof(
            &params,
            &parsed_vk,
            proof_raw.as_slice(),
            &proofs_instances,
        )
        .map_err(|error| {
            format!(
                "generated Kagemusha top-up shield proof failed local self-verification: {error}"
            )
        })?;
    }
    let proof = encode_halo2_envelope(
        KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID,
        vk_box,
        KAGEMUSHA_TOPUP_SHIELD_V2_PUBLIC_INPUTS_SCHEMA_V2.to_vec(),
        &instance_columns,
        proof_raw,
    )?;
    Ok(KagemushaTopUpShieldProofV2 {
        output_commitment,
        spend_nullifier,
        initial_root,
        finalized_root,
        leaf_index,
        proof,
    })
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn build_asset_hidden_transfer_proof_v1(
    chain_id: &ChainId,
    pool_id: &str,
    asset_set_root: [u8; 32],
    input_commitments: &[[u8; 32]],
    nullifiers: &[[u8; 32]],
    output_commitments: &[[u8; 32]],
    root_hint: [u8; 32],
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
) -> Result<AssetHiddenTransferProofV1, String> {
    if pool_id.trim().is_empty() {
        return Err("asset-hidden transfer v1 pool_id must be non-empty".to_owned());
    }
    if asset_set_root == [0u8; 32] {
        return Err("asset-hidden transfer v1 asset_set_root must be nonzero".to_owned());
    }
    if input_commitments.is_empty() || input_commitments.len() > 2 {
        return Err("asset-hidden transfer v1 supports one or two input commitments".to_owned());
    }
    if nullifiers.is_empty() || nullifiers.len() > 2 {
        return Err("asset-hidden transfer v1 supports one or two nullifiers".to_owned());
    }
    if output_commitments.is_empty() || output_commitments.len() > 2 {
        return Err("asset-hidden transfer v1 supports one or two output commitments".to_owned());
    }
    if input_commitments.len() != nullifiers.len() {
        return Err(
            "asset-hidden transfer v1 input commitments must match nullifier count".to_owned(),
        );
    }
    for (index, nullifier) in nullifiers.iter().enumerate() {
        if *nullifier == [0u8; 32] {
            return Err(format!(
                "asset-hidden transfer v1 nullifier {index} must be nonzero"
            ));
        }
        if nullifiers[..index].iter().any(|seen| seen == nullifier) {
            return Err("asset-hidden transfer v1 duplicate nullifier".to_owned());
        }
    }
    for (index, commitment) in output_commitments.iter().enumerate() {
        if *commitment == [0u8; 32] {
            return Err(format!(
                "asset-hidden transfer v1 output commitment {index} must be nonzero"
            ));
        }
        if output_commitments[..index]
            .iter()
            .any(|seen| seen == commitment)
        {
            return Err("asset-hidden transfer v1 duplicate output commitment".to_owned());
        }
    }

    let (params, parsed_vk) = parse_vk_for_asset_hidden_transfer_v1(circuit_id, vk_box)?;
    let zero = [0u8; 32];
    let public_words = [
        derive_asset_hidden_pool_id_tag_v1(pool_id),
        asset_set_root,
        input_commitments.first().copied().unwrap_or(zero),
        input_commitments.get(1).copied().unwrap_or(zero),
        nullifiers.first().copied().unwrap_or(zero),
        nullifiers.get(1).copied().unwrap_or(zero),
        output_commitments.first().copied().unwrap_or(zero),
        output_commitments.get(1).copied().unwrap_or(zero),
        root_hint,
        derive_confidential_chain_tag_v2(chain_id.as_str()),
    ];
    let values = public_words
        .into_iter()
        .enumerate()
        .map(|(index, word)| {
            scalar_from_repr(word).ok_or_else(|| {
                format!(
                    "asset-hidden transfer v1 public input column {index} must be a canonical Pasta scalar"
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let values: [Scalar; 10] = values
        .try_into()
        .map_err(|_| "asset-hidden transfer v1 public input shape mismatch".to_owned())?;
    let circuit = super::pasta_tiny::AssetHiddenTransferPublic { values };
    let instance_columns: Vec<Vec<Scalar>> = values.iter().map(|value| vec![*value]).collect();
    let instance_refs: Vec<&[Scalar]> = instance_columns.iter().map(Vec::as_slice).collect();
    let instance_wrapper = vec![instance_refs.as_slice()];
    let proof_raw = if ensure_asset_hidden_transfer_v1_canonical_vk_box(vk_box).is_ok() {
        create_confidential_v2_proof(
            &params,
            cached_asset_hidden_transfer_v1_proving_key()?,
            circuit,
            &instance_wrapper,
            "asset-hidden transfer",
        )?
    } else {
        let proving_key = derive_confidential_v2_proving_key(
            &params,
            parsed_vk.clone(),
            &super::pasta_tiny::AssetHiddenTransferPublic::default(),
            "asset-hidden transfer",
        )?;
        create_confidential_v2_proof(
            &params,
            &proving_key,
            circuit,
            &instance_wrapper,
            "asset-hidden transfer",
        )?
    };
    {
        let proofs_instances = [&instance_refs[..]];
        super::halo2_backend::verify_ipa_proof(
            &params,
            &parsed_vk,
            proof_raw.as_slice(),
            &proofs_instances,
        )
        .map_err(|err| {
            format!("generated asset-hidden transfer proof failed local self-verification: {err}")
        })?;
    }
    let proof = encode_halo2_envelope(
        ASSET_HIDDEN_TRANSFER_V1_CIRCUIT_ID,
        vk_box,
        ASSET_HIDDEN_TRANSFER_V1_PUBLIC_INPUTS_SCHEMA_V1.to_vec(),
        &instance_columns,
        proof_raw,
    )?;
    Ok(AssetHiddenTransferProofV1 {
        input_commitments: input_commitments.to_vec(),
        nullifiers: nullifiers.to_vec(),
        output_commitments: output_commitments.to_vec(),
        root: root_hint,
        proof,
    })
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[allow(clippy::too_many_arguments)]
fn build_confidential_transfer_proof_v2_resolved_paths(
    chain_id: &ChainId,
    asset_definition_id: &str,
    spend_key: &[u8],
    inputs: &[ConfidentialTransferInputV2],
    outputs: &[ConfidentialTransferOutputV2],
    root_hint: [u8; 32],
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
    resolve_input_paths: impl FnOnce(
        &ConfidentialTransferInputV2,
        Option<&ConfidentialTransferInputV2>,
        [u8; 32],
        [u8; 32],
    ) -> Result<
        (ConfidentialMerklePathV2, ConfidentialMerklePathV2),
        String,
    >,
) -> Result<ConfidentialTransferProofV2, String> {
    if inputs.is_empty() || inputs.len() > 2 {
        return Err("confidential transfer v2 supports one or two inputs".to_owned());
    }
    if outputs.is_empty() || outputs.len() > 2 {
        return Err("confidential transfer v2 supports one or two outputs".to_owned());
    }
    let (params, parsed_vk) = parse_vk_for_transfer(circuit_id, vk_box)?;
    let spend_scalar = hash_to_scalar(b"iroha.confidential.v2.spend_scalar", &[spend_key]);
    let spend_scalar_bytes = Zeroizing::new(scalar_to_repr_bytes(spend_scalar));
    let asset_tag = derive_confidential_asset_tag_v2(asset_definition_id);
    let chain_tag = derive_confidential_chain_tag_v2(chain_id.as_str());
    let input_0 = inputs
        .first()
        .cloned()
        .ok_or_else(|| "missing transfer input".to_owned())?;
    let input_1 = inputs.get(1).cloned();
    let output_0 = outputs
        .first()
        .cloned()
        .ok_or_else(|| "missing transfer output".to_owned())?;
    let output_1 = outputs.get(1).cloned();
    let input_0_owner_tag =
        derive_confidential_owner_tag_v2_with_diversifier(spend_key, input_0.diversifier)?;
    let input_0_commitment = derive_confidential_note_v2(
        asset_definition_id,
        input_0.amount,
        input_0.rho,
        input_0_owner_tag,
    )?;
    let input_1_commitment = if let Some(note) = input_1.as_ref() {
        let owner_tag =
            derive_confidential_owner_tag_v2_with_diversifier(spend_key, note.diversifier)?;
        derive_confidential_note_v2(asset_definition_id, note.amount, note.rho, owner_tag)?
    } else {
        [0u8; 32]
    };
    let (input_0_path, input_1_path) = resolve_input_paths(
        &input_0,
        input_1.as_ref(),
        input_0_commitment,
        input_1_commitment,
    )?;
    let output_0_commitment = derive_confidential_note_v2(
        asset_definition_id,
        output_0.amount,
        output_0.rho,
        output_0.owner_tag,
    )?;
    let output_1_commitment = if let Some(note) = output_1.as_ref() {
        derive_confidential_note_v2(asset_definition_id, note.amount, note.rho, note.owner_tag)?
    } else {
        [0u8; 32]
    };
    let nullifier_0 = derive_confidential_nullifier_v2(
        chain_id.as_str(),
        asset_definition_id,
        spend_key,
        input_0.rho,
    );
    let nullifier_1 = input_1.as_ref().map_or([0u8; 32], |note| {
        derive_confidential_nullifier_v2(
            chain_id.as_str(),
            asset_definition_id,
            spend_key,
            note.rho,
        )
    });
    let witness = ConfidentialTransferWitnessV2 {
        include_input_1: input_1.is_some(),
        include_output_1: output_1.is_some(),
        input_0_amount: input_0.amount,
        input_1_amount: input_1.as_ref().map_or(0, |note| note.amount),
        output_0_amount: output_0.amount,
        output_1_amount: output_1.as_ref().map_or(0, |note| note.amount),
        input_0_rho: input_0.rho,
        input_1_rho: input_1.as_ref().map_or([0u8; 32], |note| note.rho),
        output_0_rho: output_0.rho,
        output_1_rho: output_1.as_ref().map_or([0u8; 32], |note| note.rho),
        spend_scalar: *spend_scalar_bytes,
        input_0_diversifier: input_0.diversifier,
        input_1_diversifier: input_1
            .as_ref()
            .map_or_else(default_confidential_diversifier_v2, |note| note.diversifier),
        output_0_owner_tag: output_0.owner_tag,
        output_1_owner_tag: output_1.as_ref().map_or([0u8; 32], |note| note.owner_tag),
        asset_tag,
        chain_tag,
        input_0_path,
        input_1_path,
    };
    let circuit = ConfidentialTransferCircuitV2::<CONFIDENTIAL_TREE_DEPTH_V2> {
        witness: Some(witness),
    };
    let instance_columns = vec![
        vec![scalar_from_repr(input_0_commitment).expect("v2 commitment scalar")],
        vec![scalar_from_repr(input_1_commitment).unwrap_or(Scalar::ZERO)],
        vec![scalar_from_repr(nullifier_0).expect("nullifier scalar")],
        vec![scalar_from_repr(nullifier_1).unwrap_or(Scalar::ZERO)],
        vec![scalar_from_repr(output_0_commitment).expect("v2 commitment scalar")],
        vec![scalar_from_repr(output_1_commitment).unwrap_or(Scalar::ZERO)],
        vec![
            scalar_from_repr(root_hint)
                .ok_or_else(|| "root_hint must be a canonical Pasta scalar".to_owned())?,
        ],
        vec![scalar_from_repr(asset_tag).expect("asset tag scalar")],
        vec![scalar_from_repr(chain_tag).expect("chain tag scalar")],
    ];
    let instance_refs: Vec<&[Scalar]> = instance_columns.iter().map(Vec::as_slice).collect();
    let instance_wrapper = vec![instance_refs.as_slice()];
    let proof_raw = if ensure_confidential_transfer_v2_canonical_vk_box(vk_box).is_ok() {
        create_confidential_v2_proof(
            &params,
            cached_confidential_transfer_v2_proving_key()?,
            circuit,
            &instance_wrapper,
            "transfer",
        )?
    } else {
        let proving_key = derive_confidential_v2_proving_key(
            &params,
            parsed_vk.clone(),
            &ConfidentialTransferCircuitV2::<CONFIDENTIAL_TREE_DEPTH_V2>::default(),
            "transfer",
        )?;
        create_confidential_v2_proof(
            &params,
            &proving_key,
            circuit,
            &instance_wrapper,
            "transfer",
        )?
    };
    {
        let proofs_instances = [&instance_refs[..]];
        super::halo2_backend::verify_ipa_proof(
            &params,
            &parsed_vk,
            proof_raw.as_slice(),
            &proofs_instances,
        )
        .map_err(|err| {
            format!("generated confidential transfer proof failed local self-verification: {err}")
        })?;
    }
    let proof = encode_halo2_envelope(
        CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        vk_box,
        CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1.to_vec(),
        &instance_columns,
        proof_raw,
    )?;
    Ok(ConfidentialTransferProofV2 {
        nullifiers: if input_1.is_some() {
            vec![nullifier_0, nullifier_1]
        } else {
            vec![nullifier_0]
        },
        output_commitments: if output_1.is_some() {
            vec![output_0_commitment, output_1_commitment]
        } else {
            vec![output_0_commitment]
        },
        root: root_hint,
        proof,
    })
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn build_confidential_transfer_proof_v2(
    chain_id: &ChainId,
    asset_definition_id: &str,
    spend_key: &[u8],
    tree_commitments: &[[u8; 32]],
    inputs: &[ConfidentialTransferInputV2],
    outputs: &[ConfidentialTransferOutputV2],
    root_hint: [u8; 32],
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
) -> Result<ConfidentialTransferProofV2, String> {
    let computed_root = compute_confidential_root_v2(tree_commitments)?;
    if computed_root != root_hint {
        return Err("tree commitments do not match the supplied root_hint".to_owned());
    }
    build_confidential_transfer_proof_v2_resolved_paths(
        chain_id,
        asset_definition_id,
        spend_key,
        inputs,
        outputs,
        root_hint,
        circuit_id,
        vk_box,
        |input_0, input_1, input_0_commitment, input_1_commitment| {
            if tree_commitments
                .get(input_0.leaf_index)
                .copied()
                .unwrap_or_default()
                != input_0_commitment
            {
                return Err(
                    "transfer input 0 does not match the current confidential tree".to_owned(),
                );
            }
            if let Some(note) = input_1
                && tree_commitments
                    .get(note.leaf_index)
                    .copied()
                    .unwrap_or_default()
                    != input_1_commitment
            {
                return Err(
                    "transfer input 1 does not match the current confidential tree".to_owned(),
                );
            }
            let input_0_path =
                compute_confidential_merkle_path_v2(tree_commitments, input_0.leaf_index)?;
            let input_1_path = compute_confidential_merkle_path_v2(
                tree_commitments,
                input_1
                    .as_ref()
                    .map_or(tree_commitments.len(), |note| note.leaf_index),
            )?;
            if input_0_path.root != root_hint || input_1_path.root != root_hint {
                return Err("computed confidential Merkle path does not match root_hint".to_owned());
            }
            Ok((input_0_path, input_1_path))
        },
    )
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn build_confidential_transfer_proof_v2_with_paths(
    chain_id: &ChainId,
    asset_definition_id: &str,
    spend_key: &[u8],
    input_paths: &[ConfidentialMerklePathV2],
    inputs: &[ConfidentialTransferInputV2],
    outputs: &[ConfidentialTransferOutputV2],
    root_hint: [u8; 32],
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
) -> Result<ConfidentialTransferProofV2, String> {
    build_confidential_transfer_proof_v2_resolved_paths(
        chain_id,
        asset_definition_id,
        spend_key,
        inputs,
        outputs,
        root_hint,
        circuit_id,
        vk_box,
        |input_0, input_1, input_0_commitment, input_1_commitment| {
            let expected_paths = 2;
            if input_paths.len() != expected_paths {
                return Err(format!(
                    "confidential transfer v2 path mode requires exactly {expected_paths} input paths"
                ));
            }
            let input_0_path = normalize_supplied_confidential_merkle_path_v2(
                input_0_commitment,
                Some(input_0.leaf_index),
                &input_paths[0],
                root_hint,
                "transfer input 0 path",
            )?;
            let input_1_path = if let Some(note) = input_1 {
                normalize_supplied_confidential_merkle_path_v2(
                    input_1_commitment,
                    Some(note.leaf_index),
                    &input_paths[1],
                    root_hint,
                    "transfer input 1 path",
                )?
            } else {
                normalize_supplied_confidential_merkle_path_v2(
                    [0u8; 32],
                    None,
                    &input_paths[1],
                    root_hint,
                    "transfer dummy input 1 path",
                )?
            };
            Ok((input_0_path, input_1_path))
        },
    )
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn build_confidential_unshield_proof_v2(
    chain_id: &ChainId,
    asset_definition_id: &str,
    spend_key: &[u8],
    tree_commitments: &[[u8; 32]],
    inputs: &[ConfidentialUnshieldInputV2],
    public_amount: u128,
    root_hint: [u8; 32],
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
) -> Result<ConfidentialUnshieldProofV2, String> {
    if inputs.is_empty() || inputs.len() > 2 {
        return Err("confidential unshield v2 supports one or two inputs".to_owned());
    }
    let computed_root = compute_confidential_root_v2(tree_commitments)?;
    if computed_root != root_hint {
        return Err("tree commitments do not match the supplied root_hint".to_owned());
    }
    let (params, parsed_vk) = parse_vk_for_unshield_v2(circuit_id, vk_box)?;
    let spend_scalar = hash_to_scalar(b"iroha.confidential.v2.spend_scalar", &[spend_key]);
    let spend_scalar_bytes = Zeroizing::new(scalar_to_repr_bytes(spend_scalar));
    let asset_tag = derive_confidential_asset_tag_v2(asset_definition_id);
    let chain_tag = derive_confidential_chain_tag_v2(chain_id.as_str());
    let input_0 = inputs
        .first()
        .cloned()
        .ok_or_else(|| "missing unshield input".to_owned())?;
    let input_1 = inputs.get(1).cloned();
    let input_0_owner_tag =
        derive_confidential_owner_tag_v2_with_diversifier(spend_key, input_0.diversifier)?;
    let input_0_commitment = derive_confidential_note_v2(
        asset_definition_id,
        input_0.amount,
        input_0.rho,
        input_0_owner_tag,
    )?;
    let input_1_commitment = if let Some(note) = input_1.as_ref() {
        let owner_tag =
            derive_confidential_owner_tag_v2_with_diversifier(spend_key, note.diversifier)?;
        derive_confidential_note_v2(asset_definition_id, note.amount, note.rho, owner_tag)?
    } else {
        [0u8; 32]
    };
    if tree_commitments
        .get(input_0.leaf_index)
        .copied()
        .unwrap_or_default()
        != input_0_commitment
    {
        return Err("unshield input 0 does not match the current confidential tree".to_owned());
    }
    if let Some(note) = input_1.as_ref()
        && tree_commitments
            .get(note.leaf_index)
            .copied()
            .unwrap_or_default()
            != input_1_commitment
    {
        return Err("unshield input 1 does not match the current confidential tree".to_owned());
    }
    let input_0_path = compute_confidential_merkle_path_v2(tree_commitments, input_0.leaf_index)?;
    let input_1_path = compute_confidential_merkle_path_v2(
        tree_commitments,
        input_1
            .as_ref()
            .map_or(tree_commitments.len(), |note| note.leaf_index),
    )?;
    if input_0_path.root != root_hint || input_1_path.root != root_hint {
        return Err("computed confidential Merkle path does not match root_hint".to_owned());
    }
    let nullifier_0 = derive_confidential_nullifier_v2(
        chain_id.as_str(),
        asset_definition_id,
        spend_key,
        input_0.rho,
    );
    let nullifier_1 = input_1.as_ref().map_or([0u8; 32], |note| {
        derive_confidential_nullifier_v2(
            chain_id.as_str(),
            asset_definition_id,
            spend_key,
            note.rho,
        )
    });
    let witness = ConfidentialUnshieldWitnessV2 {
        include_input_1: input_1.is_some(),
        input_0_amount: input_0.amount,
        input_1_amount: input_1.as_ref().map_or(0, |note| note.amount),
        input_0_rho: input_0.rho,
        input_1_rho: input_1.as_ref().map_or([0u8; 32], |note| note.rho),
        spend_scalar: *spend_scalar_bytes,
        input_0_diversifier: input_0.diversifier,
        input_1_diversifier: input_1
            .as_ref()
            .map_or_else(default_confidential_diversifier_v2, |note| note.diversifier),
        input_0_path,
        input_1_path,
    };
    let circuit = ConfidentialUnshieldCircuitV2::<CONFIDENTIAL_TREE_DEPTH_V2> {
        witness: Some(witness),
    };
    let instance_columns = vec![
        vec![scalar_from_repr(input_0_commitment).expect("v2 commitment scalar")],
        vec![scalar_from_repr(input_1_commitment).unwrap_or(Scalar::ZERO)],
        vec![scalar_from_repr(nullifier_0).expect("nullifier scalar")],
        vec![scalar_from_repr(nullifier_1).unwrap_or(Scalar::ZERO)],
        vec![
            scalar_from_repr(root_hint)
                .ok_or_else(|| "root_hint must be a canonical Pasta scalar".to_owned())?,
        ],
        vec![scalar_from_u128(public_amount)],
        vec![scalar_from_repr(asset_tag).expect("asset tag scalar")],
        vec![scalar_from_repr(chain_tag).expect("chain tag scalar")],
    ];
    let instance_refs: Vec<&[Scalar]> = instance_columns.iter().map(Vec::as_slice).collect();
    let instance_wrapper = vec![instance_refs.as_slice()];
    let proof_raw = if ensure_confidential_unshield_v2_canonical_vk_box(vk_box).is_ok() {
        create_confidential_v2_proof(
            &params,
            cached_confidential_unshield_v2_proving_key()?,
            circuit,
            &instance_wrapper,
            "unshield",
        )?
    } else {
        let proving_key = derive_confidential_v2_proving_key(
            &params,
            parsed_vk.clone(),
            &ConfidentialUnshieldCircuitV2::<CONFIDENTIAL_TREE_DEPTH_V2>::default(),
            "unshield",
        )?;
        create_confidential_v2_proof(
            &params,
            &proving_key,
            circuit,
            &instance_wrapper,
            "unshield",
        )?
    };
    let proof = encode_halo2_envelope(
        CONFIDENTIAL_UNSHIELD_V2_CIRCUIT_ID,
        vk_box,
        CONFIDENTIAL_UNSHIELD_V2_PUBLIC_INPUTS_SCHEMA_V1.to_vec(),
        &instance_columns,
        proof_raw,
    )?;
    Ok(ConfidentialUnshieldProofV2 {
        nullifiers: if input_1.is_some() {
            vec![nullifier_0, nullifier_1]
        } else {
            vec![nullifier_0]
        },
        root: root_hint,
        proof,
    })
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
#[allow(clippy::too_many_arguments)]
fn build_confidential_unshield_proof_v3_resolved_paths(
    chain_id: &ChainId,
    asset_definition_id: &str,
    spend_key: &[u8],
    inputs: &[ConfidentialUnshieldInputV2],
    outputs: &[ConfidentialUnshieldOutputV3],
    public_amount: u128,
    root_hint: [u8; 32],
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
    resolve_input_paths: impl FnOnce(
        &ConfidentialUnshieldInputV2,
        Option<&ConfidentialUnshieldInputV2>,
        [u8; 32],
        [u8; 32],
    ) -> Result<
        (ConfidentialMerklePathV2, ConfidentialMerklePathV2),
        String,
    >,
) -> Result<ConfidentialUnshieldProofV3, String> {
    if inputs.is_empty() || inputs.len() > 2 {
        return Err("confidential unshield v3 supports one or two inputs".to_owned());
    }
    if outputs.len() > 1 {
        return Err(
            "confidential unshield v3 supports at most one private change output".to_owned(),
        );
    }
    let (params, parsed_vk) = parse_vk_for_unshield_v3(circuit_id, vk_box)?;
    let change_owner_tag = derive_confidential_owner_tag_v2(spend_key);
    let spend_scalar = hash_to_scalar(b"iroha.confidential.v2.spend_scalar", &[spend_key]);
    let spend_scalar_bytes = Zeroizing::new(scalar_to_repr_bytes(spend_scalar));
    let asset_tag = derive_confidential_asset_tag_v2(asset_definition_id);
    let chain_tag = derive_confidential_chain_tag_v2(chain_id.as_str());
    let input_0 = inputs
        .first()
        .cloned()
        .ok_or_else(|| "missing unshield input".to_owned())?;
    let input_1 = inputs.get(1).cloned();
    let output_0 = outputs.first().cloned();
    let input_0_owner_tag =
        derive_confidential_owner_tag_v2_with_diversifier(spend_key, input_0.diversifier)?;
    let input_0_commitment = derive_confidential_note_v2(
        asset_definition_id,
        input_0.amount,
        input_0.rho,
        input_0_owner_tag,
    )?;
    let input_1_commitment = if let Some(note) = input_1.as_ref() {
        let owner_tag =
            derive_confidential_owner_tag_v2_with_diversifier(spend_key, note.diversifier)?;
        derive_confidential_note_v2(asset_definition_id, note.amount, note.rho, owner_tag)?
    } else {
        [0u8; 32]
    };
    let (input_0_path, input_1_path) = resolve_input_paths(
        &input_0,
        input_1.as_ref(),
        input_0_commitment,
        input_1_commitment,
    )?;
    let total_input_amount = input_0
        .amount
        .checked_add(input_1.as_ref().map_or(0, |note| note.amount))
        .ok_or_else(|| "confidential unshield v3 input amount sum overflows u128".to_owned())?;
    let expected_change_amount = total_input_amount
        .checked_sub(public_amount)
        .ok_or_else(|| "public amount exceeds the available confidential inputs".to_owned())?;
    let output_0_commitment = if let Some(note) = output_0.as_ref() {
        if note.amount != expected_change_amount {
            return Err("confidential unshield v3 change note amount mismatch".to_owned());
        }
        derive_confidential_note_v2(asset_definition_id, note.amount, note.rho, change_owner_tag)?
    } else if expected_change_amount == 0 {
        [0u8; 32]
    } else {
        return Err("confidential unshield v3 requires a private change output".to_owned());
    };
    let nullifier_0 = derive_confidential_nullifier_v2(
        chain_id.as_str(),
        asset_definition_id,
        spend_key,
        input_0.rho,
    );
    let nullifier_1 = input_1.as_ref().map_or([0u8; 32], |note| {
        derive_confidential_nullifier_v2(
            chain_id.as_str(),
            asset_definition_id,
            spend_key,
            note.rho,
        )
    });
    let witness = ConfidentialUnshieldWitnessV3 {
        include_input_1: input_1.is_some(),
        include_output_0: output_0.is_some(),
        input_0_amount: input_0.amount,
        input_1_amount: input_1.as_ref().map_or(0, |note| note.amount),
        output_0_amount: output_0.as_ref().map_or(0, |note| note.amount),
        input_0_rho: input_0.rho,
        input_1_rho: input_1.as_ref().map_or([0u8; 32], |note| note.rho),
        output_0_rho: output_0.as_ref().map_or([0u8; 32], |note| note.rho),
        spend_scalar: *spend_scalar_bytes,
        input_0_diversifier: input_0.diversifier,
        input_1_diversifier: input_1
            .as_ref()
            .map_or_else(default_confidential_diversifier_v2, |note| note.diversifier),
        input_0_path,
        input_1_path,
    };
    let circuit = ConfidentialUnshieldCircuitV3::<CONFIDENTIAL_TREE_DEPTH_V2> {
        witness: Some(witness),
    };
    let instance_columns = vec![
        vec![scalar_from_repr(input_0_commitment).expect("v2 commitment scalar")],
        vec![scalar_from_repr(input_1_commitment).unwrap_or(Scalar::ZERO)],
        vec![scalar_from_repr(nullifier_0).expect("nullifier scalar")],
        vec![scalar_from_repr(nullifier_1).unwrap_or(Scalar::ZERO)],
        vec![scalar_from_repr(output_0_commitment).unwrap_or(Scalar::ZERO)],
        vec![
            scalar_from_repr(root_hint)
                .ok_or_else(|| "root_hint must be a canonical Pasta scalar".to_owned())?,
        ],
        vec![scalar_from_u128(public_amount)],
        vec![scalar_from_repr(asset_tag).expect("asset tag scalar")],
        vec![scalar_from_repr(chain_tag).expect("chain tag scalar")],
    ];
    let instance_refs: Vec<&[Scalar]> = instance_columns.iter().map(Vec::as_slice).collect();
    let instance_wrapper = vec![instance_refs.as_slice()];
    let proof_raw = if ensure_confidential_unshield_v3_canonical_vk_box(vk_box).is_ok() {
        create_confidential_v2_proof(
            &params,
            cached_confidential_unshield_v3_proving_key()?,
            circuit,
            &instance_wrapper,
            "unshield",
        )?
    } else {
        let proving_key = derive_confidential_v2_proving_key(
            &params,
            parsed_vk.clone(),
            &ConfidentialUnshieldCircuitV3::<CONFIDENTIAL_TREE_DEPTH_V2>::default(),
            "unshield",
        )?;
        create_confidential_v2_proof(
            &params,
            &proving_key,
            circuit,
            &instance_wrapper,
            "unshield",
        )?
    };
    let proof = encode_halo2_envelope(
        CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID,
        vk_box,
        CONFIDENTIAL_UNSHIELD_V3_PUBLIC_INPUTS_SCHEMA_V1.to_vec(),
        &instance_columns,
        proof_raw,
    )?;
    Ok(ConfidentialUnshieldProofV3 {
        nullifiers: if input_1.is_some() {
            vec![nullifier_0, nullifier_1]
        } else {
            vec![nullifier_0]
        },
        output_commitments: if output_0.is_some() {
            vec![output_0_commitment]
        } else {
            Vec::new()
        },
        root: root_hint,
        proof,
    })
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn build_confidential_unshield_proof_v3(
    chain_id: &ChainId,
    asset_definition_id: &str,
    spend_key: &[u8],
    tree_commitments: &[[u8; 32]],
    inputs: &[ConfidentialUnshieldInputV2],
    outputs: &[ConfidentialUnshieldOutputV3],
    public_amount: u128,
    root_hint: [u8; 32],
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
) -> Result<ConfidentialUnshieldProofV3, String> {
    let computed_root = compute_confidential_root_v2(tree_commitments)?;
    if computed_root != root_hint {
        return Err("tree commitments do not match the supplied root_hint".to_owned());
    }
    build_confidential_unshield_proof_v3_resolved_paths(
        chain_id,
        asset_definition_id,
        spend_key,
        inputs,
        outputs,
        public_amount,
        root_hint,
        circuit_id,
        vk_box,
        |input_0, input_1, input_0_commitment, input_1_commitment| {
            if tree_commitments
                .get(input_0.leaf_index)
                .copied()
                .unwrap_or_default()
                != input_0_commitment
            {
                return Err(
                    "unshield input 0 does not match the current confidential tree".to_owned(),
                );
            }
            if let Some(note) = input_1
                && tree_commitments
                    .get(note.leaf_index)
                    .copied()
                    .unwrap_or_default()
                    != input_1_commitment
            {
                return Err(
                    "unshield input 1 does not match the current confidential tree".to_owned(),
                );
            }
            let input_0_path =
                compute_confidential_merkle_path_v2(tree_commitments, input_0.leaf_index)?;
            let input_1_path = compute_confidential_merkle_path_v2(
                tree_commitments,
                input_1
                    .as_ref()
                    .map_or(tree_commitments.len(), |note| note.leaf_index),
            )?;
            if input_0_path.root != root_hint || input_1_path.root != root_hint {
                return Err("computed confidential Merkle path does not match root_hint".to_owned());
            }
            Ok((input_0_path, input_1_path))
        },
    )
}

#[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
pub fn build_confidential_unshield_proof_v3_with_paths(
    chain_id: &ChainId,
    asset_definition_id: &str,
    spend_key: &[u8],
    input_paths: &[ConfidentialMerklePathV2],
    inputs: &[ConfidentialUnshieldInputV2],
    outputs: &[ConfidentialUnshieldOutputV3],
    public_amount: u128,
    root_hint: [u8; 32],
    circuit_id: &str,
    vk_box: &VerifyingKeyBox,
) -> Result<ConfidentialUnshieldProofV3, String> {
    build_confidential_unshield_proof_v3_resolved_paths(
        chain_id,
        asset_definition_id,
        spend_key,
        inputs,
        outputs,
        public_amount,
        root_hint,
        circuit_id,
        vk_box,
        |input_0, input_1, input_0_commitment, input_1_commitment| {
            let expected_paths = 2;
            if input_paths.len() != expected_paths {
                return Err(format!(
                    "confidential unshield v3 path mode requires exactly {expected_paths} input paths"
                ));
            }
            let input_0_path = normalize_supplied_confidential_merkle_path_v2(
                input_0_commitment,
                Some(input_0.leaf_index),
                &input_paths[0],
                root_hint,
                "unshield input 0 path",
            )?;
            let input_1_path = if let Some(note) = input_1 {
                normalize_supplied_confidential_merkle_path_v2(
                    input_1_commitment,
                    Some(note.leaf_index),
                    &input_paths[1],
                    root_hint,
                    "unshield input 1 path",
                )?
            } else {
                normalize_supplied_confidential_merkle_path_v2(
                    [0u8; 32],
                    None,
                    &input_paths[1],
                    root_hint,
                    "unshield dummy input 1 path",
                )?
            };
            Ok((input_0_path, input_1_path))
        },
    )
}

#[cfg(test)]
mod tests {
    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn generated_confidential_v2_vk_records_parse_as_matching_circuits() {
        let transfer = super::confidential_transfer_v2_vk_record("vk_transfer", 3)
            .expect("transfer vk record");
        let unshield = super::confidential_unshield_v2_vk_record("vk_unshield", 4)
            .expect("unshield vk record");
        let unshield_v3 = super::confidential_unshield_v3_vk_record("vk_unshield_v3", 5)
            .expect("unshield v3 vk record");

        assert_eq!(
            transfer.circuit_id,
            super::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID
        );
        assert_eq!(
            unshield.circuit_id,
            super::CONFIDENTIAL_UNSHIELD_V2_CIRCUIT_ID
        );
        assert_eq!(
            unshield_v3.circuit_id,
            super::CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID
        );
        assert!(transfer.is_active());
        assert!(unshield.is_active());
        assert!(unshield_v3.is_active());
        assert!(transfer.max_proof_bytes > 0);
        assert!(unshield.max_proof_bytes > 0);
        assert!(unshield_v3.max_proof_bytes > 0);

        let transfer_key = transfer.key.as_ref().expect("transfer key");
        let unshield_key = unshield.key.as_ref().expect("unshield key");
        let unshield_v3_key = unshield_v3.key.as_ref().expect("unshield v3 key");
        super::parse_vk_for_transfer(&transfer.circuit_id, transfer_key)
            .expect("transfer key must parse as confidential transfer v2");
        super::parse_vk_for_unshield_v2(&unshield.circuit_id, unshield_key)
            .expect("unshield key must parse as confidential unshield v2");
        super::parse_vk_for_unshield_v3(&unshield_v3.circuit_id, unshield_v3_key)
            .expect("unshield v3 key must parse as confidential unshield v3");
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn supplied_confidential_merkle_path_recomputes_witness_nodes() {
        let commitments = vec![[0x11; 32], [0x22; 32], [0x33; 32]];
        let path =
            super::compute_confidential_merkle_path_v2(&commitments, 2).expect("computed path");
        let mut supplied = path.clone();
        supplied.witness_nodes.clear();

        let normalized = super::normalize_supplied_confidential_merkle_path_v2(
            [0x33; 32],
            Some(2),
            &supplied,
            path.root,
            "test path",
        )
        .expect("supplied path should validate");

        assert_eq!(normalized.root, path.root);
        assert_eq!(normalized.witness_nodes, path.witness_nodes);

        let mut tampered = supplied;
        tampered.directions[0] ^= 1;
        assert!(
            super::normalize_supplied_confidential_merkle_path_v2(
                [0x33; 32],
                Some(2),
                &tampered,
                path.root,
                "test path",
            )
            .is_err()
        );
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn next_zero_confidential_path_matches_padded_tree_path() {
        for len in 1usize..12 {
            let commitments: Vec<[u8; 32]> = (0..len)
                .map(|index| {
                    let mut commitment = [0u8; 32];
                    commitment[0] = 0x40;
                    commitment[31] = u8::try_from(index + 1).expect("fixture index fits in u8");
                    commitment
                })
                .collect();
            let previous_index = commitments.len() - 1;
            let previous_path =
                super::compute_confidential_merkle_path_v2(&commitments, previous_index)
                    .expect("previous path");
            let expected_next_zero =
                super::compute_confidential_merkle_path_v2(&commitments, commitments.len())
                    .expect("expected zero path");
            let derived = super::derive_confidential_next_zero_path_v2(
                commitments[previous_index],
                previous_index,
                &previous_path,
                previous_path.root,
            )
            .expect("derived next zero path");

            assert_eq!(derived.root, expected_next_zero.root, "len={len}");
            assert_eq!(
                derived.siblings, expected_next_zero.siblings,
                "siblings len={len}"
            );
            assert_eq!(
                derived.directions, expected_next_zero.directions,
                "directions len={len}"
            );
            assert_eq!(
                derived.witness_nodes, expected_next_zero.witness_nodes,
                "witness nodes len={len}"
            );
        }
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn confidential_transfer_v2_canonical_vk_guard_rejects_self_consistent_key_substitution() {
        use iroha_data_model::proof::VerifyingKeyBox;

        let canonical = super::confidential_transfer_v2_vk_box().expect("canonical transfer vk");
        let cached = super::confidential_transfer_v2_vk_box().expect("cached transfer vk");
        assert_eq!(
            canonical, cached,
            "confidential transfer v2 verifier key generation should be cached and deterministic"
        );
        super::ensure_confidential_transfer_v2_canonical_vk_box(&canonical)
            .expect("canonical transfer verifier key should pass");
        let proving_key = super::cached_confidential_transfer_v2_proving_key()
            .expect("canonical transfer proving key");
        let cached_proving_key = super::cached_confidential_transfer_v2_proving_key()
            .expect("cached transfer proving key");
        assert!(
            std::ptr::eq(proving_key, cached_proving_key),
            "confidential transfer v2 proving key generation should be cached"
        );

        let mut mutated = canonical.clone();
        let last = mutated
            .bytes
            .last_mut()
            .expect("canonical transfer verifier key bytes");
        *last ^= 0x01;
        let err = super::ensure_confidential_transfer_v2_canonical_vk_box(&mutated)
            .expect_err("mutated self-consistent verifier key must reject");
        assert!(
            err.contains("canonical semantic circuit key"),
            "unexpected mutated-key error: {err}"
        );

        let wrong_backend =
            VerifyingKeyBox::new("halo2/ipa:kzg".to_owned(), canonical.bytes.clone());
        let err = super::ensure_confidential_transfer_v2_canonical_vk_box(&wrong_backend)
            .expect_err("wrong backend must reject before canonical bytes are considered");
        assert!(err.contains("backend"), "unexpected backend error: {err}");

        let empty = VerifyingKeyBox::new(crate::zk::ZK_BACKEND_HALO2_IPA.to_owned(), Vec::new());
        let err = super::ensure_confidential_transfer_v2_canonical_vk_box(&empty)
            .expect_err("empty verifier key must reject");
        assert!(
            err.contains("non-empty"),
            "unexpected empty-key error: {err}"
        );
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn confidential_transfer_v2_canonical_vk_guard_rejects_malformed_key_preflight() {
        use iroha_data_model::proof::VerifyingKeyBox;

        let malformed =
            VerifyingKeyBox::new(crate::zk::ZK_BACKEND_HALO2_IPA.to_owned(), vec![0xC9; 32]);
        let err = super::ensure_confidential_transfer_v2_canonical_vk_box(&malformed)
            .expect_err("malformed verifier key must reject before canonical key generation");
        assert!(
            err.contains("invalid CID1/Halo2 IPA verifier-key envelope"),
            "unexpected malformed-key error: {err}"
        );
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn confidential_unshield_v2_v3_canonical_caches_reject_key_substitution() {
        use iroha_data_model::proof::VerifyingKeyBox;

        let v2 = super::confidential_unshield_v2_vk_box().expect("canonical unshield v2 vk");
        let v2_cached = super::confidential_unshield_v2_vk_box().expect("cached unshield v2 vk");
        assert_eq!(v2, v2_cached);
        super::ensure_confidential_unshield_v2_canonical_vk_box(&v2)
            .expect("canonical unshield v2 verifier key should pass");

        let v3 = super::confidential_unshield_v3_vk_box().expect("canonical unshield v3 vk");
        let v3_cached = super::confidential_unshield_v3_vk_box().expect("cached unshield v3 vk");
        assert_eq!(v3, v3_cached);
        super::ensure_confidential_unshield_v3_canonical_vk_box(&v3)
            .expect("canonical unshield v3 verifier key should pass");

        let v2_pk = super::cached_confidential_unshield_v2_proving_key()
            .expect("canonical unshield v2 proving key");
        let v2_pk_cached = super::cached_confidential_unshield_v2_proving_key()
            .expect("cached unshield v2 proving key");
        assert!(
            std::ptr::eq(v2_pk, v2_pk_cached),
            "unshield v2 proving key should come from a process-local cache"
        );

        let v3_pk = super::cached_confidential_unshield_v3_proving_key()
            .expect("canonical unshield v3 proving key");
        let v3_pk_cached = super::cached_confidential_unshield_v3_proving_key()
            .expect("cached unshield v3 proving key");
        assert!(
            std::ptr::eq(v3_pk, v3_pk_cached),
            "unshield v3 proving key should come from a process-local cache"
        );

        fn assert_rejects_key_substitution(
            label: &str,
            canonical: &VerifyingKeyBox,
            ensure: fn(&VerifyingKeyBox) -> Result<(), String>,
        ) {
            let mut mutated = canonical.clone();
            *mutated
                .bytes
                .last_mut()
                .expect("canonical unshield verifier key bytes") ^= 0x01;
            let err = match ensure(&mutated) {
                Ok(()) => panic!("{label} mutated verifier key must reject"),
                Err(err) => err,
            };
            assert!(
                err.contains("canonical semantic circuit key"),
                "unexpected {label} mutated-key error: {err}"
            );

            let wrong_backend =
                VerifyingKeyBox::new("halo2/ipa:kzg".to_owned(), canonical.bytes.clone());
            let err = match ensure(&wrong_backend) {
                Ok(()) => panic!("{label} wrong backend must reject"),
                Err(err) => err,
            };
            assert!(
                err.contains("backend"),
                "unexpected {label} backend error: {err}"
            );
        }
        assert_rejects_key_substitution(
            "unshield v2",
            &v2,
            super::ensure_confidential_unshield_v2_canonical_vk_box,
        );
        assert_rejects_key_substitution(
            "unshield v3",
            &v3,
            super::ensure_confidential_unshield_v3_canonical_vk_box,
        );

        let err = super::ensure_confidential_unshield_v3_canonical_vk_box(&v2)
            .expect_err("unshield v2 key must not satisfy unshield v3 canonical guard");
        assert!(
            err.contains("CID1"),
            "unexpected v2-as-v3 canonical-guard error: {err}"
        );
        let err = super::ensure_confidential_unshield_v2_canonical_vk_box(&v3)
            .expect_err("unshield v3 key must not satisfy unshield v2 canonical guard");
        assert!(
            err.contains("CID1"),
            "unexpected v3-as-v2 canonical-guard error: {err}"
        );
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn generated_confidential_transfer_v2_one_input_one_output_verifies_against_generated_vk() {
        use halo2_proofs::halo2curves::{ff::Field as _, pasta::Fp};
        use iroha_data_model::ChainId;

        let chain_id: ChainId = "fc56984b-2be7-431d-840e-21514d1883f0"
            .parse()
            .expect("valid chain id");
        let asset_definition_id = "xor#universal";
        let spend_key = [0x11_u8; 32];
        let input_rho = [0x22_u8; 32];
        let input_diversifier = super::derive_confidential_diversifier_v2(b"input");
        let input_owner_tag =
            super::derive_confidential_owner_tag_v2_with_diversifier(&spend_key, input_diversifier)
                .expect("input owner tag");
        let input_commitment =
            super::derive_confidential_note_v2(asset_definition_id, 7, input_rho, input_owner_tag)
                .expect("input commitment");
        let tree_commitments = vec![input_commitment];
        let root = super::compute_confidential_root_v2(&tree_commitments).expect("root");

        let recipient_key = [0x33_u8; 32];
        let output_rho = [0x44_u8; 32];
        let output_diversifier = super::derive_confidential_diversifier_v2(b"recipient");
        let output_owner_tag = super::derive_confidential_owner_tag_v2_with_diversifier(
            &recipient_key,
            output_diversifier,
        )
        .expect("output owner tag");
        let transfer_vk =
            super::confidential_transfer_v2_vk_record("vk_transfer", 3).expect("transfer vk");
        let transfer_key = transfer_vk.key.as_ref().expect("inline transfer vk");
        let input_path =
            super::compute_confidential_merkle_path_v2(&tree_commitments, 0).expect("input path");
        let empty_path =
            super::compute_confidential_merkle_path_v2(&tree_commitments, tree_commitments.len())
                .expect("empty input path");
        let output_commitment = super::derive_confidential_note_v2(
            asset_definition_id,
            7,
            output_rho,
            output_owner_tag,
        )
        .expect("output commitment");
        let asset_tag = super::derive_confidential_asset_tag_v2(asset_definition_id);
        let chain_tag = super::derive_confidential_chain_tag_v2(chain_id.as_str());
        let nullifier = super::derive_confidential_nullifier_v2(
            chain_id.as_str(),
            asset_definition_id,
            &spend_key,
            input_rho,
        );
        let witness = super::ConfidentialTransferWitnessV2 {
            include_input_1: false,
            include_output_1: false,
            input_0_amount: 7,
            input_1_amount: 0,
            output_0_amount: 7,
            output_1_amount: 0,
            input_0_rho: input_rho,
            input_1_rho: [0u8; 32],
            output_0_rho: output_rho,
            output_1_rho: [0u8; 32],
            spend_scalar: super::scalar_to_repr_bytes(super::hash_to_scalar(
                b"iroha.confidential.v2.spend_scalar",
                &[&spend_key],
            )),
            input_0_diversifier: input_diversifier,
            input_1_diversifier: super::default_confidential_diversifier_v2(),
            output_0_owner_tag: output_owner_tag,
            output_1_owner_tag: [0u8; 32],
            asset_tag,
            chain_tag,
            input_0_path: input_path,
            input_1_path: empty_path,
        };
        let circuit = super::ConfidentialTransferCircuitV2::<{ super::CONFIDENTIAL_TREE_DEPTH_V2 }> {
            witness: Some(witness),
        };
        let instance_columns = vec![
            vec![super::scalar_from_repr(input_commitment).expect("input commitment")],
            vec![Fp::ZERO],
            vec![super::scalar_from_repr(nullifier).expect("nullifier")],
            vec![Fp::ZERO],
            vec![super::scalar_from_repr(output_commitment).expect("output commitment")],
            vec![Fp::ZERO],
            vec![super::scalar_from_repr(root).expect("root")],
            vec![super::scalar_from_repr(asset_tag).expect("asset tag")],
            vec![super::scalar_from_repr(chain_tag).expect("chain tag")],
        ];
        halo2_proofs::dev::MockProver::run(
            super::CONFIDENTIAL_TRANSFER_V2_IPA_K,
            &circuit,
            instance_columns,
        )
        .expect("mock prover")
        .assert_satisfied();

        let proof = super::build_confidential_transfer_proof_v2(
            &chain_id,
            asset_definition_id,
            &spend_key,
            &tree_commitments,
            &[super::ConfidentialTransferInputV2 {
                amount: 7,
                rho: input_rho,
                diversifier: input_diversifier,
                leaf_index: 0,
            }],
            &[super::ConfidentialTransferOutputV2 {
                amount: 7,
                rho: output_rho,
                owner_tag: output_owner_tag,
            }],
            root,
            &transfer_vk.circuit_id,
            transfer_key,
        )
        .expect("transfer proof");

        assert!(
            crate::zk::verify_backend(
                crate::zk::ZK_BACKEND_HALO2_IPA,
                &proof.proof,
                Some(transfer_key),
            ),
            "generated one-input one-output confidential transfer v2 proof should verify against the generated VK"
        );

        let wrong_cid_key = super::build_confidential_v2_vk_box(
            super::CONFIDENTIAL_TRANSFER_V2_IPA_K,
            super::CONFIDENTIAL_UNSHIELD_V2_CIRCUIT_ID,
            &super::ConfidentialTransferCircuitV2::<{ super::CONFIDENTIAL_TREE_DEPTH_V2 }>::default(
            ),
        )
        .expect("transfer-shaped verifier key with wrong CID1");
        assert_ne!(
            crate::zk::hash_vk(transfer_key),
            crate::zk::hash_vk(&wrong_cid_key)
        );
        let wrong_cid_proof = super::build_confidential_transfer_proof_v2(
            &chain_id,
            asset_definition_id,
            &spend_key,
            &tree_commitments,
            &[super::ConfidentialTransferInputV2 {
                amount: 7,
                rho: input_rho,
                diversifier: input_diversifier,
                leaf_index: 0,
            }],
            &[super::ConfidentialTransferOutputV2 {
                amount: 7,
                rho: output_rho,
                owner_tag: output_owner_tag,
            }],
            root,
            &transfer_vk.circuit_id,
            &wrong_cid_key,
        )
        .expect("transfer proof with wrong-CID verifier key");
        assert!(
            !crate::zk::verify_backend(
                crate::zk::ZK_BACKEND_HALO2_IPA,
                &wrong_cid_proof.proof,
                Some(&wrong_cid_key),
            ),
            "verifier must reject a cryptographically valid proof whose VK CID1 names another circuit"
        );
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn generated_confidential_transfer_v2_proof_verifies_against_generated_vk() {
        let chain_id = iroha_data_model::ChainId::from("confidential-transfer-v2-test");
        let asset_definition_id = "zcoin#wonderland";
        let spend_key = [0x11_u8; 32];
        let input_0_rho = [0x21_u8; 32];
        let input_1_rho = [0x22_u8; 32];
        let output_0_rho = [0x31_u8; 32];
        let output_1_rho = [0x32_u8; 32];
        let input_0_diversifier = super::default_confidential_diversifier_v2();
        let input_1_diversifier = super::derive_confidential_diversifier_v2(b"input-1");
        let output_0_owner_tag = super::derive_confidential_owner_tag_v2_with_diversifier(
            &spend_key,
            input_0_diversifier,
        )
        .expect("owner tag");
        let recipient_diversifier = super::derive_confidential_diversifier_v2(b"recipient");
        let output_1_owner_tag = super::derive_confidential_owner_tag_v2_with_diversifier(
            &[0x44_u8; 32],
            recipient_diversifier,
        )
        .expect("recipient owner tag");

        let input_0_commitment = super::derive_confidential_note_v2(
            asset_definition_id,
            7,
            input_0_rho,
            output_0_owner_tag,
        )
        .expect("input 0 commitment");
        let input_1_owner_tag = super::derive_confidential_owner_tag_v2_with_diversifier(
            &spend_key,
            input_1_diversifier,
        )
        .expect("input 1 owner tag");
        let input_1_commitment = super::derive_confidential_note_v2(
            asset_definition_id,
            5,
            input_1_rho,
            input_1_owner_tag,
        )
        .expect("input 1 commitment");

        let mut tree_commitments = Vec::new();
        tree_commitments.push(input_0_commitment);
        tree_commitments.push([0x99_u8; 32]);
        tree_commitments.push(input_1_commitment);
        let root_hint =
            super::compute_confidential_root_v2(&tree_commitments).expect("confidential root");

        let vk_record =
            super::confidential_transfer_v2_vk_record("vk_transfer", 3).expect("transfer vk");
        let vk_box = vk_record.key.clone().expect("inline transfer vk");
        let proof = super::build_confidential_transfer_proof_v2(
            &chain_id,
            asset_definition_id,
            &spend_key,
            &tree_commitments,
            &[
                super::ConfidentialTransferInputV2 {
                    amount: 7,
                    rho: input_0_rho,
                    diversifier: input_0_diversifier,
                    leaf_index: 0,
                },
                super::ConfidentialTransferInputV2 {
                    amount: 5,
                    rho: input_1_rho,
                    diversifier: input_1_diversifier,
                    leaf_index: 2,
                },
            ],
            &[
                super::ConfidentialTransferOutputV2 {
                    amount: 8,
                    rho: output_0_rho,
                    owner_tag: output_0_owner_tag,
                },
                super::ConfidentialTransferOutputV2 {
                    amount: 4,
                    rho: output_1_rho,
                    owner_tag: output_1_owner_tag,
                },
            ],
            root_hint,
            &vk_record.circuit_id,
            &vk_box,
        )
        .expect("build transfer proof");

        assert!(
            crate::zk::verify_backend(crate::zk::ZK_BACKEND_HALO2_IPA, &proof.proof, Some(&vk_box)),
            "generated confidential transfer v2 proof should verify against the generated VK"
        );
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn generated_confidential_transfer_v2_one_input_two_outputs_verifies_against_generated_vk() {
        let chain_id = iroha_data_model::ChainId::from("confidential-transfer-v2-one-input-test");
        let asset_definition_id = "zcoin#wonderland";
        let spend_key = [0x61_u8; 32];
        let input_rho = [0x71_u8; 32];
        let recipient_output_rho = [0x81_u8; 32];
        let change_output_rho = [0x82_u8; 32];
        let input_diversifier = super::default_confidential_diversifier_v2();
        let sender_owner_tag =
            super::derive_confidential_owner_tag_v2_with_diversifier(&spend_key, input_diversifier)
                .expect("sender owner tag");
        let recipient_diversifier = super::derive_confidential_diversifier_v2(b"recipient");
        let recipient_owner_tag = super::derive_confidential_owner_tag_v2_with_diversifier(
            &[0x72_u8; 32],
            recipient_diversifier,
        )
        .expect("recipient owner tag");
        let input_commitment =
            super::derive_confidential_note_v2(asset_definition_id, 2, input_rho, sender_owner_tag)
                .expect("input commitment");
        let tree_commitments = vec![input_commitment];
        let root_hint =
            super::compute_confidential_root_v2(&tree_commitments).expect("confidential root");
        let vk_record =
            super::confidential_transfer_v2_vk_record("vk_transfer", 3).expect("transfer vk");
        let vk_box = vk_record.key.clone().expect("inline transfer vk");
        let proof = super::build_confidential_transfer_proof_v2(
            &chain_id,
            asset_definition_id,
            &spend_key,
            &tree_commitments,
            &[super::ConfidentialTransferInputV2 {
                amount: 2,
                rho: input_rho,
                diversifier: input_diversifier,
                leaf_index: 0,
            }],
            &[
                super::ConfidentialTransferOutputV2 {
                    amount: 1,
                    rho: recipient_output_rho,
                    owner_tag: recipient_owner_tag,
                },
                super::ConfidentialTransferOutputV2 {
                    amount: 1,
                    rho: change_output_rho,
                    owner_tag: sender_owner_tag,
                },
            ],
            root_hint,
            &vk_record.circuit_id,
            &vk_box,
        )
        .expect("build transfer proof");

        assert!(
            crate::zk::verify_backend(crate::zk::ZK_BACKEND_HALO2_IPA, &proof.proof, Some(&vk_box)),
            "generated one-input confidential transfer v2 proof should verify against the generated VK"
        );
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn generated_asset_hidden_transfer_v1_proof_verifies_against_cached_canonical_vk() {
        let chain_id = iroha_data_model::ChainId::from("asset-hidden-transfer-v1-test");
        let pool_id = "boi-private-is-pool";
        let asset_set_root = super::scalar_to_repr_bytes(super::scalar_from_u128(0xA0));
        let input_commitment = super::scalar_to_repr_bytes(super::scalar_from_u128(0xA1));
        let nullifier = super::scalar_to_repr_bytes(super::scalar_from_u128(0xB1));
        let output_commitment = super::scalar_to_repr_bytes(super::scalar_from_u128(0xC1));
        let root_hint = super::scalar_to_repr_bytes(super::scalar_from_u128(0xD1));
        let vk_box = super::asset_hidden_transfer_v1_vk_box().expect("asset hidden vk");

        let proof = super::build_asset_hidden_transfer_proof_v1(
            &chain_id,
            pool_id,
            asset_set_root,
            &[input_commitment],
            &[nullifier],
            &[output_commitment],
            root_hint,
            super::ASSET_HIDDEN_TRANSFER_V1_CIRCUIT_ID,
            &vk_box,
        )
        .expect("build asset-hidden transfer proof");

        assert_eq!(proof.input_commitments, vec![input_commitment]);
        assert_eq!(proof.nullifiers, vec![nullifier]);
        assert_eq!(proof.output_commitments, vec![output_commitment]);
        assert_eq!(proof.root, root_hint);
        assert!(
            crate::zk::verify_backend(crate::zk::ZK_BACKEND_HALO2_IPA, &proof.proof, Some(&vk_box)),
            "generated asset-hidden transfer v1 proof should verify against the cached canonical VK"
        );

        let public_inputs = super::parse_asset_hidden_transfer_public_inputs(&proof.proof.bytes)
            .expect("asset-hidden public inputs");
        assert_eq!(
            public_inputs.pool_id_tag,
            super::derive_asset_hidden_pool_id_tag_v1(pool_id)
        );
        assert_eq!(public_inputs.asset_set_root, asset_set_root);
        assert_eq!(
            public_inputs.input_commitments,
            [input_commitment, [0u8; 32]]
        );
        assert_eq!(public_inputs.nullifiers, [nullifier, [0u8; 32]]);
        assert_eq!(public_inputs.outputs, [output_commitment, [0u8; 32]]);
        assert_eq!(public_inputs.root, root_hint);
        assert_eq!(
            public_inputs.chain_tag,
            super::derive_confidential_chain_tag_v2(chain_id.as_str())
        );

        let duplicate_nullifier = super::build_asset_hidden_transfer_proof_v1(
            &chain_id,
            pool_id,
            asset_set_root,
            &[
                input_commitment,
                super::scalar_to_repr_bytes(super::scalar_from_u128(0xA2)),
            ],
            &[nullifier, nullifier],
            &[output_commitment],
            root_hint,
            super::ASSET_HIDDEN_TRANSFER_V1_CIRCUIT_ID,
            &vk_box,
        )
        .expect_err("duplicate nullifiers must reject before proving");
        assert!(
            duplicate_nullifier.contains("duplicate nullifier"),
            "unexpected duplicate-nullifier error: {duplicate_nullifier}"
        );
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn kagemusha_topup_shield_v2_binds_every_public_field_and_rejects_substitution() {
        let chain_id = iroha_data_model::ChainId::from("kagemusha-topup-shield-test");
        let asset_definition_id = "pkr#sbp";
        let payer = "ed0120AABBCC@sbp";
        let operation_id = [0x41_u8; 32];
        let spend_key = [0x42_u8; 32];
        let rho = [0x43_u8; 32];
        let diversifier = super::derive_confidential_diversifier_v2(b"topup-owner");
        let atomic_amount = 10_750_000_000_u128;
        let asset_scale = 9;
        let tree_commitments = vec![
            super::scalar_to_repr_bytes(super::scalar_from_u128(0x51)),
            super::scalar_to_repr_bytes(super::scalar_from_u128(0x52)),
        ];
        let leaf_index = u32::try_from(tree_commitments.len()).expect("fixture index");
        let zero_path =
            super::compute_confidential_merkle_path_v2(&tree_commitments, leaf_index as usize)
                .expect("next-zero path");
        let vk_box = super::kagemusha_topup_shield_v2_vk_box().expect("canonical shield vk");
        let result = super::build_kagemusha_topup_shield_proof_v2(
            &chain_id,
            asset_definition_id,
            payer,
            operation_id,
            atomic_amount,
            asset_scale,
            &spend_key,
            rho,
            diversifier,
            leaf_index,
            &zero_path,
            super::KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID,
            &vk_box,
        )
        .expect("build Kagemusha top-up shield proof");
        assert!(crate::zk::verify_backend(
            crate::zk::ZK_BACKEND_HALO2_IPA,
            &result.proof,
            Some(&vk_box)
        ));
        let public = super::parse_kagemusha_topup_shield_public_inputs_v2(&result.proof.bytes)
            .expect("parse shield public inputs");
        assert_eq!(public.output_commitment, result.output_commitment);
        assert_eq!(public.spend_nullifier, result.spend_nullifier);
        assert_eq!(public.initial_root, result.initial_root);
        assert_eq!(public.finalized_root, result.finalized_root);
        assert_eq!(
            public.atomic_amount,
            super::encode_confidential_amount_v2(atomic_amount)
        );
        assert_eq!(
            public.asset_scale,
            super::encode_kagemusha_topup_u32_v2(asset_scale)
        );
        assert_eq!(
            public.leaf_index,
            super::encode_kagemusha_topup_u32_v2(leaf_index)
        );
        assert_eq!(
            public.asset_tag,
            super::derive_confidential_asset_tag_v2(asset_definition_id)
        );
        assert_eq!(
            public.chain_tag,
            super::derive_confidential_chain_tag_v2(chain_id.as_str())
        );
        assert_eq!(
            public.payer_tag,
            super::derive_kagemusha_topup_payer_tag_v2(payer)
        );
        assert_eq!(
            public.operation_tag,
            super::derive_kagemusha_topup_operation_tag_v2(&operation_id)
        );

        let envelope: iroha_data_model::zk::OpenVerifyEnvelope =
            norito::decode_from_bytes(&result.proof.bytes).expect("outer proof envelope");
        let (transcript, columns) =
            crate::zk::zkparse::strict_proof_and_instances(&envelope.proof_bytes)
                .expect("inner proof and instances");
        assert_eq!(columns.len(), 11);
        let spend_scalar =
            super::hash_to_scalar(b"iroha.confidential.v2.spend_scalar", &[&spend_key]);
        let output_nodes =
            super::kagemusha_topup_output_path_nodes_v2(result.output_commitment, &zero_path)
                .expect("output path nodes");
        let circuit = super::KagemushaTopUpShieldCircuitV2::<{ super::CONFIDENTIAL_TREE_DEPTH_V2 }> {
            witness: Some(super::KagemushaTopUpShieldWitnessV2 {
                amount: atomic_amount,
                asset_scale,
                leaf_index,
                rho,
                spend_scalar: super::scalar_to_repr_bytes(spend_scalar),
                diversifier,
                asset_tag: super::derive_confidential_asset_tag_v2(asset_definition_id),
                chain_tag: super::derive_confidential_chain_tag_v2(chain_id.as_str()),
                payer_tag: super::derive_kagemusha_topup_payer_tag_v2(payer),
                operation_tag: super::derive_kagemusha_topup_operation_tag_v2(&operation_id),
                zero_path: zero_path.clone(),
                output_nodes,
            }),
        };
        halo2_proofs::dev::MockProver::run(
            super::KAGEMUSHA_TOPUP_SHIELD_V2_IPA_K,
            &circuit,
            columns.clone(),
        )
        .expect("canonical Kagemusha top-up shield mock prover")
        .assert_satisfied();
        for substituted_column in 0..columns.len() {
            let mut substituted = columns.clone();
            substituted[substituted_column][0] += super::Scalar::from(1_u64);
            let substituted_mock = halo2_proofs::dev::MockProver::run(
                super::KAGEMUSHA_TOPUP_SHIELD_V2_IPA_K,
                &circuit,
                substituted.clone(),
            )
            .expect("substituted Kagemusha top-up shield mock prover");
            assert!(
                substituted_mock.verify().is_err(),
                "fixed witness must reject substituted public input column {substituted_column}"
            );
            let mut inner = crate::zk::zk1::wrap_start();
            crate::zk::zk1::wrap_append_proof(&mut inner, &transcript);
            let refs: Vec<&[super::Scalar]> = substituted.iter().map(Vec::as_slice).collect();
            crate::zk::zk1::wrap_append_instances_pasta_fp_cols(&refs, &mut inner);
            let mut substituted_envelope = envelope.clone();
            substituted_envelope.proof_bytes = inner;
            let substituted_proof = iroha_data_model::proof::ProofBox::new(
                crate::zk::ZK_BACKEND_HALO2_IPA.to_owned(),
                norito::to_bytes(&substituted_envelope).expect("encode substituted envelope"),
            );
            assert!(
                !crate::zk::verify_backend(
                    crate::zk::ZK_BACKEND_HALO2_IPA,
                    &substituted_proof,
                    Some(&vk_box),
                ),
                "substituting public input column {substituted_column} must invalidate the proof"
            );
        }
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn kagemusha_topup_shield_v2_statement_rejects_zero_and_colliding_fields() {
        let commitment = super::scalar_to_repr_bytes(super::scalar_from_u128(1));
        let nullifier = super::scalar_to_repr_bytes(super::scalar_from_u128(2));
        let initial_root = super::scalar_to_repr_bytes(super::scalar_from_u128(3));
        let finalized_root = super::scalar_to_repr_bytes(super::scalar_from_u128(4));

        for (output, nullifier, initial, finalized, expected) in [
            (
                [0; 32],
                nullifier,
                initial_root,
                finalized_root,
                "output commitment must be non-zero",
            ),
            (
                commitment,
                [0; 32],
                initial_root,
                finalized_root,
                "spend nullifier must be non-zero",
            ),
            (
                commitment,
                commitment,
                initial_root,
                finalized_root,
                "must be distinct",
            ),
            (
                commitment,
                nullifier,
                [0; 32],
                finalized_root,
                "initial root must be non-zero",
            ),
            (
                commitment,
                nullifier,
                initial_root,
                [0; 32],
                "finalized root must be non-zero",
            ),
            (
                commitment,
                nullifier,
                initial_root,
                initial_root,
                "must change the confidential root",
            ),
        ] {
            let error = super::validate_kagemusha_topup_shield_statement_v2(
                output, nullifier, initial, finalized,
            )
            .expect_err("invalid Kagemusha top-up statement must reject");
            assert!(
                error.contains(expected),
                "unexpected statement validation error `{error}`; expected `{expected}`"
            );
        }
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn kagemusha_topup_shield_v2_builder_rejects_zero_amount_bad_path_and_key_substitution() {
        let chain_id = iroha_data_model::ChainId::from("kagemusha-topup-negative-test");
        let commitments = vec![super::scalar_to_repr_bytes(super::scalar_from_u128(0x61))];
        let zero_path =
            super::compute_confidential_merkle_path_v2(&commitments, 1).expect("next-zero path");
        let vk_box = super::kagemusha_topup_shield_v2_vk_box().expect("canonical shield vk");
        let build = |amount, operation_id, path: &super::ConfidentialMerklePathV2, vk| {
            super::build_kagemusha_topup_shield_proof_v2(
                &chain_id,
                "pkr#sbp",
                "payer@sbp",
                operation_id,
                amount,
                9,
                &[0x62; 32],
                [0x63; 32],
                super::derive_confidential_diversifier_v2(b"negative-topup"),
                1,
                path,
                super::KAGEMUSHA_TOPUP_SHIELD_V2_CIRCUIT_ID,
                vk,
            )
        };
        assert!(
            build(0, [0x64; 32], &zero_path, &vk_box)
                .expect_err("zero amount")
                .contains("must be positive")
        );
        assert!(
            build(1, [0; 32], &zero_path, &vk_box)
                .expect_err("zero operation")
                .contains("operation_id must be non-zero")
        );

        let mut bad_direction = zero_path.clone();
        bad_direction.directions[0] ^= 1;
        assert!(
            build(1, [0x64; 32], &bad_direction, &vk_box)
                .expect_err("path/index substitution")
                .contains("direction[0] does not match leaf_index")
        );
        let mut bad_root = zero_path.clone();
        bad_root.root[0] ^= 1;
        assert!(
            build(1, [0x64; 32], &bad_root, &vk_box)
                .expect_err("root substitution")
                .contains("does not prove the supplied root_hint")
        );

        let transfer_vk = super::confidential_transfer_v2_vk_box().expect("transfer vk");
        let key_error = build(1, [0x64; 32], &zero_path, &transfer_vk)
            .expect_err("cross-circuit verifier substitution");
        assert!(
            key_error.contains("Kagemusha top-up shield v2 verifier key"),
            "unexpected key-substitution error: {key_error}"
        );
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn generated_confidential_unshield_v2_proof_verifies_against_cached_canonical_vk() {
        let chain_id = iroha_data_model::ChainId::from("confidential-unshield-v2-test");
        let asset_definition_id = "zcoin#wonderland";
        let spend_key = [0x91_u8; 32];
        let input_rho = [0x92_u8; 32];
        let input_diversifier = super::derive_confidential_diversifier_v2(b"unshield-v2-input");
        let input_owner_tag =
            super::derive_confidential_owner_tag_v2_with_diversifier(&spend_key, input_diversifier)
                .expect("input owner tag");
        let input_commitment =
            super::derive_confidential_note_v2(asset_definition_id, 9, input_rho, input_owner_tag)
                .expect("input commitment");
        let tree_commitments = vec![input_commitment];
        let root_hint =
            super::compute_confidential_root_v2(&tree_commitments).expect("confidential root");
        let vk_record =
            super::confidential_unshield_v2_vk_record("vk_unshield", 4).expect("unshield vk");
        let vk_box = vk_record.key.clone().expect("inline unshield vk");

        let proof = super::build_confidential_unshield_proof_v2(
            &chain_id,
            asset_definition_id,
            &spend_key,
            &tree_commitments,
            &[super::ConfidentialUnshieldInputV2 {
                amount: 9,
                rho: input_rho,
                diversifier: input_diversifier,
                leaf_index: 0,
            }],
            9,
            root_hint,
            &vk_record.circuit_id,
            &vk_box,
        )
        .expect("build unshield v2 proof");

        assert_eq!(proof.nullifiers.len(), 1);
        assert_eq!(proof.root, root_hint);
        assert!(
            crate::zk::verify_backend(crate::zk::ZK_BACKEND_HALO2_IPA, &proof.proof, Some(&vk_box)),
            "generated confidential unshield v2 proof should verify against the cached canonical VK"
        );

        let mut tampered = proof.proof.clone();
        let mut envelope: iroha_data_model::zk::OpenVerifyEnvelope =
            norito::decode_from_bytes(&tampered.bytes).expect("OpenVerifyEnvelope");
        envelope.vk_hash[0] ^= 0x80;
        tampered.bytes = norito::to_bytes(&envelope).expect("OpenVerifyEnvelope encode");
        assert!(
            !crate::zk::verify_backend(crate::zk::ZK_BACKEND_HALO2_IPA, &tampered, Some(&vk_box)),
            "unshield v2 proof must reject verifier-key hash substitution"
        );
    }

    #[cfg(any(feature = "zk-halo2", feature = "zk-halo2-ipa"))]
    #[test]
    fn generated_confidential_unshield_v3_proof_verifies_and_rejects_bad_change() {
        let chain_id = iroha_data_model::ChainId::from("confidential-unshield-v3-test");
        let asset_definition_id = "zcoin#wonderland";
        let spend_key = [0xA1_u8; 32];
        let input_rho = [0xA2_u8; 32];
        let change_rho = [0xA3_u8; 32];
        let input_diversifier = super::derive_confidential_diversifier_v2(b"unshield-v3-input");
        let input_owner_tag =
            super::derive_confidential_owner_tag_v2_with_diversifier(&spend_key, input_diversifier)
                .expect("input owner tag");
        let input_commitment =
            super::derive_confidential_note_v2(asset_definition_id, 9, input_rho, input_owner_tag)
                .expect("input commitment");
        let tree_commitments = vec![input_commitment];
        let root_hint =
            super::compute_confidential_root_v2(&tree_commitments).expect("confidential root");
        let vk_record =
            super::confidential_unshield_v3_vk_record("vk_unshield_v3", 5).expect("unshield v3 vk");
        let vk_box = vk_record.key.clone().expect("inline unshield v3 vk");

        let missing_change = super::build_confidential_unshield_proof_v3(
            &chain_id,
            asset_definition_id,
            &spend_key,
            &tree_commitments,
            &[super::ConfidentialUnshieldInputV2 {
                amount: 9,
                rho: input_rho,
                diversifier: input_diversifier,
                leaf_index: 0,
            }],
            &[],
            5,
            root_hint,
            &vk_record.circuit_id,
            &vk_box,
        )
        .expect_err("nonzero change must require a private change note");
        assert!(
            missing_change.contains("requires a private change output"),
            "unexpected missing-change error: {missing_change}"
        );

        let bad_change = super::build_confidential_unshield_proof_v3(
            &chain_id,
            asset_definition_id,
            &spend_key,
            &tree_commitments,
            &[super::ConfidentialUnshieldInputV2 {
                amount: 9,
                rho: input_rho,
                diversifier: input_diversifier,
                leaf_index: 0,
            }],
            &[super::ConfidentialUnshieldOutputV3 {
                amount: 3,
                rho: change_rho,
            }],
            5,
            root_hint,
            &vk_record.circuit_id,
            &vk_box,
        )
        .expect_err("incorrect private change amount must reject");
        assert!(
            bad_change.contains("change note amount mismatch"),
            "unexpected bad-change error: {bad_change}"
        );

        let overflow_input_0_rho = [0xB1_u8; 32];
        let overflow_input_1_rho = [0xB2_u8; 32];
        let overflow_input_0_diversifier =
            super::derive_confidential_diversifier_v2(b"unshield-v3-overflow-input-0");
        let overflow_input_1_diversifier =
            super::derive_confidential_diversifier_v2(b"unshield-v3-overflow-input-1");
        let overflow_input_0_owner_tag = super::derive_confidential_owner_tag_v2_with_diversifier(
            &spend_key,
            overflow_input_0_diversifier,
        )
        .expect("overflow input 0 owner tag");
        let overflow_input_1_owner_tag = super::derive_confidential_owner_tag_v2_with_diversifier(
            &spend_key,
            overflow_input_1_diversifier,
        )
        .expect("overflow input 1 owner tag");
        let overflow_tree_commitments = vec![
            super::derive_confidential_note_v2(
                asset_definition_id,
                u128::MAX,
                overflow_input_0_rho,
                overflow_input_0_owner_tag,
            )
            .expect("overflow input 0 commitment"),
            super::derive_confidential_note_v2(
                asset_definition_id,
                1,
                overflow_input_1_rho,
                overflow_input_1_owner_tag,
            )
            .expect("overflow input 1 commitment"),
        ];
        let overflow_root_hint = super::compute_confidential_root_v2(&overflow_tree_commitments)
            .expect("overflow confidential root");
        let overflow = super::build_confidential_unshield_proof_v3(
            &chain_id,
            asset_definition_id,
            &spend_key,
            &overflow_tree_commitments,
            &[
                super::ConfidentialUnshieldInputV2 {
                    amount: u128::MAX,
                    rho: overflow_input_0_rho,
                    diversifier: overflow_input_0_diversifier,
                    leaf_index: 0,
                },
                super::ConfidentialUnshieldInputV2 {
                    amount: 1,
                    rho: overflow_input_1_rho,
                    diversifier: overflow_input_1_diversifier,
                    leaf_index: 1,
                },
            ],
            &[],
            0,
            overflow_root_hint,
            &vk_record.circuit_id,
            &vk_box,
        )
        .expect_err("overflowing private input sum must reject");
        assert!(
            overflow.contains("input amount sum overflows u128"),
            "unexpected overflow error: {overflow}"
        );

        let proof = super::build_confidential_unshield_proof_v3(
            &chain_id,
            asset_definition_id,
            &spend_key,
            &tree_commitments,
            &[super::ConfidentialUnshieldInputV2 {
                amount: 9,
                rho: input_rho,
                diversifier: input_diversifier,
                leaf_index: 0,
            }],
            &[super::ConfidentialUnshieldOutputV3 {
                amount: 4,
                rho: change_rho,
            }],
            5,
            root_hint,
            &vk_record.circuit_id,
            &vk_box,
        )
        .expect("build unshield v3 proof");

        let expected_change_owner_tag = super::derive_confidential_owner_tag_v2(&spend_key);
        let expected_change_commitment = super::derive_confidential_note_v2(
            asset_definition_id,
            4,
            change_rho,
            expected_change_owner_tag,
        )
        .expect("expected change commitment");
        assert_eq!(proof.output_commitments, vec![expected_change_commitment]);
        assert_eq!(proof.nullifiers.len(), 1);
        assert_eq!(proof.root, root_hint);
        assert!(
            crate::zk::verify_backend(crate::zk::ZK_BACKEND_HALO2_IPA, &proof.proof, Some(&vk_box)),
            "generated confidential unshield v3 proof should verify against the cached canonical VK"
        );
    }
}
